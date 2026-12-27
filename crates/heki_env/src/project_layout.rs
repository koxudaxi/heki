//! Project source-root discovery and Python module-to-file / file-to-module mapping without
//! loading a Python interpreter.
//!
//! Combines declared build-backend layouts (`[tool.maturin] python-source`,
//! `[tool.setuptools] package-dir` / `packages.find.where`, `[tool.uv.build-backend] module-root`,
//! `[tool.hatch.build] packages`, `[tool.poetry] packages`), pytest's `pythonpath`, and standard
//! project layouts (`src`, `<project>/<project>`, `python`).

use crate::declared::Declared;
use crate::normalize_distribution;
use crate::pytest_settings::{Disk, ProjectFiles, resolve_pytest_settings};
use crate::settings_files;
use std::path::{Component, Path, PathBuf};
use toml::{Table, Value};

const SKIPPED_COMPONENT_DIRS: &[&str] = &[
    ".git",
    ".venv",
    "venv",
    "env",
    "node_modules",
    "__pycache__",
    "site-packages",
    "target",
    "dist",
    "build",
];

/// Normalize a relative POSIX directory path (`"./src/"` -> `"src"`, `"."` / `""` -> `"."`).
fn clean_rel_dir(raw: &str) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for comp in Path::new(&replaced).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(s) => parts.push(s.to_str()?),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        Some(".".to_owned())
    } else {
        Some(parts.join("/"))
    }
}

/// Discover the ordered Python source roots of the project at `root` on disk
/// (for example `["src"]` or `["python"]`), excluding `"."` unless explicitly configured via
/// `pythonpath` or build settings alongside sub-roots.
///
/// Always ordered longest-prefix-first for unambiguous [`module_of_path`] stripping, while
/// [`resolve_module_paths`] searches them in priority order followed by `"."`.
pub fn detect_project_source_roots(root: &Path) -> Vec<String> {
    detect_project_source_roots_in(root, &Disk)
}

/// [`detect_project_source_roots`] over an arbitrary [`ProjectFiles`] tree.
pub fn detect_project_source_roots_in(root: &Path, files: &dyn ProjectFiles) -> Vec<String> {
    let mut roots = Vec::new();
    let mut push = |candidate: &str| {
        if let Some(clean) = clean_rel_dir(candidate)
            && clean != "."
            && files.is_dir(&root.join(&clean))
            && !roots.contains(&clean)
        {
            roots.push(clean);
        }
    };

    let mut project_name: Option<String> = None;
    if let Ok(text) = settings_files::read(&root.join("pyproject.toml"))
        && let Ok(table) = toml::from_str::<Table>(&text)
    {
        project_name = table
            .get("project")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .or_else(|| {
                table
                    .get("tool")
                    .and_then(|t| t.get("poetry"))
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
            })
            .map(|n| normalize_distribution(n).replace('-', "_"));

        // `[tool.maturin] python-source`
        if let Some(py_src) = table
            .get("tool")
            .and_then(|t| t.get("maturin"))
            .and_then(|m| m.get("python-source"))
            .and_then(Value::as_str)
        {
            push(py_src);
        }

        // `[tool.uv.build-backend] module-root`
        if let Some(uv_root) = table
            .get("tool")
            .and_then(|t| t.get("uv"))
            .and_then(|u| u.get("build-backend"))
            .and_then(|b| b.get("module-root"))
            .and_then(Value::as_str)
        {
            push(uv_root);
        }

        // `[tool.hatch.build.targets.wheel] packages` or `[tool.hatch.build] packages`
        if let Some(hatch) = table.get("tool").and_then(|t| t.get("hatch")) {
            let pkgs = hatch
                .get("build")
                .and_then(|b| {
                    b.get("targets")
                        .and_then(|t| t.get("wheel"))
                        .and_then(|w| w.get("packages"))
                        .or_else(|| b.get("packages"))
                })
                .and_then(Value::as_array);
            for item in pkgs.into_iter().flatten().filter_map(Value::as_str) {
                let trimmed = item.trim_end_matches('/');
                if let Some((parent, _)) = trimmed.rsplit_once('/') {
                    push(parent);
                }
            }
        }

        // `[tool.poetry] packages = [{ include = "...", from = "src" }]`
        if let Some(poetry_pkgs) = table
            .get("tool")
            .and_then(|t| t.get("poetry"))
            .and_then(|p| p.get("packages"))
            .and_then(Value::as_array)
        {
            for entry in poetry_pkgs {
                if let Some(from) = entry.get("from").and_then(Value::as_str) {
                    push(from);
                }
            }
        }

        if let Some(declared) = Declared::of(&table) {
            if let Some(root_dir) = declared.package_dirs.get("") {
                push(root_dir);
            }
            if let Some(ref find) = declared.packages_find {
                for dir in &find.search {
                    push(dir);
                }
            }
        }
    }

    let pytest = resolve_pytest_settings(root, None);
    for entry in pytest.pythonpath() {
        push(&entry);
    }

    // Standard heuristic layouts (`src`, `<project>/<project>`, `python`) when non-package
    // directories hold Python files.
    let fallback_name = project_name.or_else(|| {
        root.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.replace('-', "_"))
    });
    for std_dir in ["src", "python"] {
        let candidate = root.join(std_dir);
        if is_non_package_python_root(&candidate, files) {
            push(std_dir);
        }
    }
    if let Some(ref name) = fallback_name
        && files.is_dir(&root.join(name).join(name))
        && is_non_package_python_root(&root.join(name), files)
    {
        push(name);
    }

    roots
}

fn is_non_package_python_root(dir: &Path, files: &dyn ProjectFiles) -> bool {
    if !files.is_dir(dir)
        || files.exists(&dir.join("__init__.py"))
        || files.exists(&dir.join("__init__.pyi"))
    {
        return false;
    }
    holds_python_file(dir, files, 4)
}

fn holds_python_file(dir: &Path, files: &dyn ProjectFiles, depth_left: usize) -> bool {
    for path in files.entries(dir) {
        if path.extension().is_some_and(|e| e == "py" || e == "pyi") && !files.is_dir(&path) {
            return true;
        }
        if depth_left > 0
            && !path.is_symlink()
            && files.is_dir(&path)
            && holds_python_file(&path, files, depth_left - 1)
        {
            return true;
        }
    }
    false
}

/// Compute `(dotted_module_name, is_package)` for a project-relative POSIX path (`rel_path`),
/// stripping the longest matching directory in `source_roots` first.
///
/// For example, with `source_roots = ["python"]`, `"python/ryjin/pydantic_ai.py"` maps to
/// `Some(("ryjin.pydantic_ai", false))` and `"python/ryjin/__init__.py"` to
/// `Some(("ryjin", true))`.
pub fn module_of_path(rel_path: &str, source_roots: &[String]) -> Option<(String, bool)> {
    let norm = rel_path.trim().replace('\\', "/");
    let norm = norm.trim_start_matches("./");
    let mut best_stripped = norm;
    let mut best_len = 0usize;
    for sr in source_roots {
        let clean = sr.trim_matches('/');
        if clean.is_empty() || clean == "." {
            continue;
        }
        if clean.len() > best_len
            && let Some(rest) = norm.strip_prefix(clean).and_then(|r| r.strip_prefix('/'))
        {
            best_stripped = rest;
            best_len = clean.len();
        }
    }

    let no_ext = best_stripped
        .strip_suffix(".py")
        .or_else(|| best_stripped.strip_suffix(".pyi"))?;
    if no_ext.is_empty() {
        return None;
    }
    if let Some(pkg) = no_ext.strip_suffix("/__init__") {
        Some((pkg.replace('/', "."), true))
    } else if no_ext == "__init__" {
        Some((String::new(), true))
    } else {
        Some((no_ext.replace('/', "."), false))
    }
}

/// Resolve a dotted Python module name (such as `"pkg.sub"`) to all matching project-relative
/// POSIX `.py` files (including intermediate package `__init__.py` files along the path) across
/// `source_roots`, the project root, and optionally `importer_rel`'s parent directory.
pub fn resolve_module_paths(
    root: &Path,
    module: &str,
    source_roots: &[String],
    importer_rel: Option<&str>,
    allow_namespaces: bool,
    files: &dyn ProjectFiles,
) -> Vec<String> {
    let parts: Vec<&str> = module.split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|p| SKIPPED_COMPONENT_DIRS.contains(p) || p.starts_with('.'))
    {
        return Vec::new();
    }

    let mut search_bases: Vec<PathBuf> = source_roots.iter().map(PathBuf::from).collect();
    search_bases.push(PathBuf::new());
    if let Some(imp) = importer_rel
        && let Some(parent) = Path::new(imp).parent()
        && !parent.as_os_str().is_empty()
    {
        let pb = parent.to_path_buf();
        if !search_bases.contains(&pb) {
            search_bases.push(pb);
        }
    }

    let mut out = Vec::new();
    for base in search_bases {
        let mut cur = base;
        let mut matched_here = false;
        for (idx, part) in parts.iter().enumerate() {
            cur.push(part);
            let abs = root.join(&cur);
            let rel = cur.to_string_lossy().replace('\\', "/");
            let init_abs = abs.join("__init__.py");
            let has_init = files.exists(&init_abs) && !files.is_dir(&init_abs);
            if has_init {
                let init_rel = format!("{rel}/__init__.py");
                if !out.contains(&init_rel) {
                    out.push(init_rel);
                }
                matched_here = true;
            } else if idx + 1 < parts.len() && (!allow_namespaces || !files.is_dir(&abs)) {
                break;
            }
            if idx + 1 == parts.len() {
                let py_abs = abs.with_extension("py");
                if files.exists(&py_abs) && !files.is_dir(&py_abs) {
                    let py_rel = format!("{rel}.py");
                    if !out.contains(&py_rel) {
                        out.push(py_rel);
                    }
                    matched_here = true;
                }
            }
        }
        if matched_here {
            break;
        }
    }
    if let Some(imp) = importer_rel {
        out.retain(|p| p != imp);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn detects_maturin_and_pytest_pythonpath_roots_and_resolves_modules() {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("heki_env_layout_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("python/ryjin")).unwrap();
        std::fs::create_dir_all(dir.join("extra_lib/helper_ns")).unwrap();
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"ryjin\"\nversion = \"0.1.0\"\n\n[tool.maturin]\npython-source = \"python\"\n\n[tool.pytest.ini_options]\npythonpath = [\"extra_lib\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("python/ryjin/__init__.py"), "").unwrap();
        std::fs::write(dir.join("python/ryjin/agent.py"), "X = 1\n").unwrap();
        std::fs::write(dir.join("extra_lib/helper_ns/tool.py"), "Y = 2\n").unwrap();

        let roots = detect_project_source_roots(&dir);
        assert_eq!(roots, vec!["python", "extra_lib"]);
        assert_eq!(
            module_of_path("python/ryjin/agent.py", &roots),
            Some(("ryjin.agent".to_owned(), false))
        );
        assert_eq!(
            module_of_path("python/ryjin/__init__.py", &roots),
            Some(("ryjin".to_owned(), true))
        );
        assert_eq!(
            resolve_module_paths(&dir, "ryjin.agent", &roots, None, false, &Disk),
            vec!["python/ryjin/__init__.py", "python/ryjin/agent.py"]
        );
        assert_eq!(
            resolve_module_paths(&dir, "helper_ns.tool", &roots, None, true, &Disk),
            vec!["extra_lib/helper_ns/tool.py"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_uv_hatch_poetry_setuptools_and_nested_project_layouts() {
        assert_eq!(clean_rel_dir("./src/"), Some("src".to_owned()));
        assert_eq!(clean_rel_dir("."), Some(".".to_owned()));
        assert_eq!(clean_rel_dir("../outside"), None);
        assert_eq!(clean_rel_dir("/abs"), None);

        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("heki_env_backends_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [
            "uv_src",
            "packages",
            "hlib",
            "poetry_lib",
            "set_root",
            "find_root",
            "src",
            "empty_dir",
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        // `src` with `__init__.py` is a package itself, not a source root container.
        std::fs::write(dir.join("src/__init__.py"), "").unwrap();
        std::fs::write(
            dir.join("pyproject.toml"),
            concat!(
                "[tool.poetry]\nname = \"my-pkg\"\n",
                "packages = [{ include = \"my_pkg\", from = \"poetry_lib\" }]\n",
                "[tool.uv.build-backend]\nmodule-root = \"uv_src\"\n",
                "[tool.hatch.build.targets.wheel]\npackages = [\"packages/my_pkg/\"]\n",
                "[tool.setuptools]\npackage-dir = {\"\" = \"set_root\"}\n",
                "[tool.setuptools.packages.find]\nwhere = [\"find_root\"]\n",
            ),
        )
        .unwrap();
        let roots = detect_project_source_roots(&dir);
        assert_eq!(
            roots,
            vec!["uv_src", "packages", "poetry_lib", "set_root", "find_root"]
        );

        // Hatch fallback `[tool.hatch.build] packages` without `targets.wheel`.
        std::fs::write(
            dir.join("pyproject.toml"),
            "[tool.hatch.build]\npackages = [\"hlib/core\"]\n",
        )
        .unwrap();
        assert_eq!(detect_project_source_roots(&dir), vec!["hlib"]);

        // Without `pyproject.toml`, falls back to directory basename `<name>/<name>/mod.py`.
        let _ = std::fs::remove_dir_all(&dir);
        let named = std::env::temp_dir().join(format!("demo-proj-{id}"));
        let _ = std::fs::remove_dir_all(&named);
        let pkg_name = format!("demo_proj_{id}");
        std::fs::create_dir_all(named.join(&pkg_name).join(&pkg_name)).unwrap();
        std::fs::create_dir_all(named.join("python/empty_only")).unwrap();
        std::fs::write(
            named.join(&pkg_name).join(&pkg_name).join("mod.py"),
            "X = 1\n",
        )
        .unwrap();
        std::fs::write(
            named
                .join("sub/peer.py")
                .parent()
                .unwrap()
                .join("..")
                .join("root_mod.py"),
            "",
        )
        .ok();
        std::fs::create_dir_all(named.join("sub")).unwrap();
        std::fs::write(named.join("sub/peer.py"), "P = 1\n").unwrap();
        std::fs::write(named.join("sub/caller.py"), "import peer\n").unwrap();
        let fallback_roots = detect_project_source_roots(&named);
        assert_eq!(fallback_roots, vec![pkg_name.clone()]);

        let roots_with_dot = vec![".".to_owned(), pkg_name];
        assert_eq!(module_of_path("notes.txt", &roots_with_dot), None);
        assert_eq!(module_of_path(".py", &roots_with_dot), None);
        assert_eq!(
            module_of_path("__init__.py", &roots_with_dot),
            Some((String::new(), true))
        );
        assert!(resolve_module_paths(&named, "", &roots_with_dot, None, false, &Disk).is_empty());
        assert!(
            resolve_module_paths(&named, ".git.cfg", &roots_with_dot, None, false, &Disk)
                .is_empty()
        );
        assert!(
            resolve_module_paths(&named, "sub.peer", &[], None, false, &Disk).is_empty(),
            "sub lacks __init__.py when allow_namespaces is false"
        );
        assert_eq!(
            resolve_module_paths(&named, "peer", &[], Some("sub/caller.py"), false, &Disk),
            vec!["sub/peer.py"]
        );
        assert!(
            resolve_module_paths(&named, "caller", &[], Some("sub/caller.py"), false, &Disk)
                .is_empty(),
            "self-import path is filtered out"
        );
        let _ = std::fs::remove_dir_all(&named);
    }
}
