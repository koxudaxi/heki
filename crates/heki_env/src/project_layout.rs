//! Where the modules of a project are: its source roots, the module a file defines, and the files
//! a module name stands for. No Python runs for it.

use crate::declared::{Build, Declared, table_at};
use crate::pytest_settings::{Disk, ProjectFiles, resolve_pytest_settings};
use crate::settings_files;
use std::path::{Component, Path};
use toml::{Table, Value};

/// The source roots of the project at `root` besides `root` itself: the directories, as
/// project-relative POSIX paths, that its top-level modules are in (`["src"]`, `["python"]`). None
/// is listed that is not there or that is outside the project.
///
/// They are, in this order, the ones its `pyproject.toml` gives the build backend it names
/// (`[tool.maturin] python-source`, the `from` of `[tool.poetry] packages`, and what
/// [`Build::roots`] and the `where` of [`Declared::packages_find`] tell of setuptools, uv and
/// Hatch), the `pythonpath` of its pytest settings, and those its directories show
/// ([`standard_source_roots`]). `heki check` goes by the last ones alone, which keeps a directory of
/// a build setting from renaming modules, and adds those of the members of a workspace.
pub fn detect_project_source_roots(root: &Path) -> Vec<String> {
    let text = settings_files::read(&root.join("pyproject.toml")).unwrap_or_default();
    let table = toml::from_str::<Table>(&text).unwrap_or_default();
    let mut dirs = build_roots(&table);
    dirs.extend(resolve_pytest_settings(root, None).pythonpath());
    let name = table_at(&table, "project").and_then(|project| project.get("name")?.as_str());
    dirs.extend(standard_source_roots(root, name, &Disk));
    let mut roots = Vec::new();
    for dir in dirs.iter().filter_map(|dir| source_root(dir).ok()) {
        if !dir.is_empty() && !roots.contains(&dir) && root.join(&dir).is_dir() {
            roots.push(dir);
        }
    }
    roots
}

/// The directories the `pyproject.toml` parsed as `table` says the packages of its distribution are
/// in, as they are written.
fn build_roots(table: &Table) -> Vec<String> {
    let backend = table_at(table, "build-system").and_then(|s| s.get("build-backend")?.as_str());
    let settings = |package: &str, tool: &str| {
        let builds = backend.is_some_and(|backend| backend.split('.').next() == Some(package));
        table_at(table, tool).filter(|_| builds)
    };
    let maturin = settings("maturin", "tool.maturin").and_then(|t| t.get("python-source"));
    let poetry = settings("poetry", "tool.poetry").and_then(|t| t.get("packages")?.as_array());
    let below = (poetry.into_iter().flatten()).filter_map(|package| package.get("from"));
    let build = Build::of(table, None);
    let found = Declared::of(table).filter(|_| build.setuptools);
    let found = found.and_then(|declared| declared.packages_find);
    (maturin.into_iter().chain(below))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .chain(build.roots.into_iter().map(|(_, dir)| dir))
        .chain(found.into_iter().flat_map(|find| find.search))
        .collect()
}

/// The project-relative POSIX form of a directory of a project's settings (`./lib/` -> `lib`; `.`,
/// the project root itself, -> the empty string), or why it names no directory of the project: it
/// must be relative to the project root, stay inside it, and name directories, not globs.
pub fn source_root(entry: &str) -> Result<String, &'static str> {
    let mut parts: Vec<&str> = Vec::new();
    for c in Path::new(entry).components() {
        match c {
            Component::Normal(part) => {
                let part = part.to_str().ok_or("the path is not valid UTF-8")?;
                if part.contains(['*', '?', '[', ']', '{', '}']) {
                    return Err("globs are not accepted yet: list the directories");
                }
                parts.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir => return Err("the directory is outside the project root"),
            Component::RootDir | Component::Prefix(_) => {
                return Err("the path must be relative to the project root");
            }
        }
    }
    Ok(parts.join("/"))
}

/// The source roots ty detects without a configured one: `src`, `<project-name>` when
/// `<project-name>/<project-name>` is a directory, and `python` (maturin), each a directory that
/// is not a package and holds a Python file ([`holds_python`]). `project_name` is `project.name`
/// of the `pyproject.toml`, else the root's own name.
pub fn standard_source_roots(
    root: &Path,
    project_name: Option<&str>,
    files: &dyn ProjectFiles,
) -> Vec<String> {
    let own_name = root.file_name().and_then(|n| n.to_str());
    let named = project_name
        .or(own_name)
        .filter(|name| files.is_dir(&root.join(name).join(name)));
    let mut roots: Vec<String> = Vec::new();
    for dir in ["src"].into_iter().chain(named).chain(["python"]) {
        let path = root.join(dir);
        if is_source_dir(&path, files)
            && holds_python(&path, files)
            && !roots.iter().any(|r| r == dir)
        {
            roots.push(dir.to_owned());
        }
    }
    roots
}

/// A directory that is not a package (no `__init__.py`, or a stub for one). As a source root it
/// holds the project's top-level packages, namespace packages, and modules (`src/` is the layout
/// packaging tools install from); a regular package is imported by its own name (`src.pkg`).
pub fn is_source_dir(dir: &Path, files: &dyn ProjectFiles) -> bool {
    files.is_dir(dir)
        && !["__init__.py", "__init__.pyi"]
            .iter()
            .any(|f| files.is_file(&dir.join(f)))
}

/// Whether a `.py` or `.pyi` file is below `dir`, a link to a directory not followed. ty also
/// searches the project root beside a detected `src`, so a `src/` of other sources (the Rust
/// crate of a mixed project, its Python package at the root) changes no import there, while
/// heki's src layout would make the root package development code.
fn holds_python(dir: &Path, files: &dyn ProjectFiles) -> bool {
    let python = |path: &Path| path.extension().is_some_and(|e| e == "py" || e == "pyi");
    (files.entries(dir).iter()).any(|path| {
        python(path) && files.is_file(path)
            || !path.is_symlink() && files.is_dir(path) && holds_python(path, files)
    })
}

/// The deepest of `source_roots` holding `rel`, a project-relative path, `None` when none does.
pub fn source_root_of<'r>(source_roots: &'r [String], rel: &Path) -> Option<&'r str> {
    (source_roots.iter())
        .filter_map(|root| Some((root, rel.strip_prefix(root).ok()?)))
        .min_by_key(|(_, rest)| rest.components().count())
        .map(|(root, _)| root.as_str())
}

/// The module the file `rel_path`, a project-relative POSIX path, defines below the deepest of
/// `source_roots` holding it, else below the project root, and whether it is a package:
/// `src/acme/io.py` is `acme.io` below `src`, and an `__init__.py` directly in one of them the
/// package without a name. `None` for a path that is no Python file's.
pub fn module_of_path(rel_path: &str, source_roots: &[String]) -> Option<(String, bool)> {
    let path = Path::new(rel_path);
    let path = path.strip_prefix(".").unwrap_or(path);
    let root = source_root_of(source_roots, path).unwrap_or_default();
    let below = path.strip_prefix(root).unwrap_or(path);
    let nameless = ["__init__.py", "__init__.pyi"].map(Path::new);
    module_name_for_path(below).or_else(|| nameless.contains(&below).then(|| (String::new(), true)))
}

/// Module name of `rel`, a normalized path below a source root (or the project root):
/// `pkg/mod.py` -> `pkg.mod`, `pkg/__init__.py` -> `pkg` (package). Returns
/// `(module_name, is_package)`.
pub fn module_name_for_path(rel: &Path) -> Option<(String, bool)> {
    let mut parts: Vec<String> = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_owned()),
            _ => return None,
        }
    }
    let file = parts.pop()?;
    let stem = file
        .strip_suffix(".py")
        .or_else(|| file.strip_suffix(".pyi"))?;
    let is_package = stem == "__init__";
    if !is_package {
        parts.push(stem.to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join("."), is_package))
}

/// The `.py` files an import of `module` may run, as project-relative POSIX paths: the
/// `__init__.py` of each package on the way and the file of the module. They are looked for below
/// each of `source_roots`, then below the project root, then in the directory of `importer_rel`, the
/// project-relative path of the file that imports it, and the first of these places that has any
/// tells them. A part that is missing after some that are there ends the list: the rest may be a
/// name the package binds. A directory without an `__init__.py` counts as a package only when
/// `allow_namespaces` says so, and then also before a package of its name in a later place, which
/// Python prefers. `importer_rel` itself is not listed.
pub fn resolve_module_paths(
    root: &Path,
    module: &str,
    source_roots: &[String],
    importer_rel: Option<&str>,
    allow_namespaces: bool,
    files: &dyn ProjectFiles,
) -> Vec<String> {
    let parts: Vec<&str> = module.split('.').collect();
    if parts.contains(&"") {
        return Vec::new();
    }
    let beside = importer_rel.and_then(|rel| Path::new(rel).parent()?.to_str());
    let places = (source_roots.iter().map(String::as_str)).chain([""]);
    let mut found = (places.chain(beside))
        .map(|place| {
            let dir = place.trim_end_matches('/');
            files_on_the_way(root, dir, &parts, allow_namespaces, files)
        })
        .find(|found| !found.is_empty())
        .unwrap_or_default();
    found.retain(|path| importer_rel != Some(path));
    found
}

/// The files [`resolve_module_paths`] finds below the project-relative directory `dir`.
fn files_on_the_way(
    root: &Path,
    dir: &str,
    parts: &[&str],
    allow_namespaces: bool,
    files: &dyn ProjectFiles,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = dir.to_owned();
    for (i, part) in parts.iter().enumerate() {
        if !at.is_empty() {
            at.push('/');
        }
        at.push_str(part);
        let is_last = i + 1 == parts.len();
        let init = format!("{at}/__init__.py");
        let is_package = files.is_file(&root.join(&init));
        // The package hides a module beside it.
        let file = match is_package {
            true => Some(init),
            false => is_last.then(|| format!("{at}.py")),
        };
        found.extend(file.filter(|file| is_package || files.is_file(&root.join(file))));
        if !is_package && !(allow_namespaces && files.is_dir(&root.join(&at))) {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[&str]) -> Self {
            let folder = format!("heki_layout_{name}_{}", std::process::id());
            let project = Self(std::env::temp_dir().join(folder).join("acme"));
            project.write("pyproject.toml", "");
            files.iter().for_each(|file| project.write(file, ""));
            project
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.0.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn roots(&self, pyproject: &str) -> Vec<String> {
            self.write("pyproject.toml", pyproject);
            detect_project_source_roots(&self.0)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn the_settings_of_a_build_name_its_source_roots() {
        let project = Project::new("build", &["lib/a/__init__.py", "more/b.py", "tools/c.py"]);
        for (pyproject, expected) in [
            ("", vec![]),
            (
                "[build-system]\nbuild-backend = \"maturin\"\n[tool.maturin]\npython-source = \"./lib/\"\n",
                vec!["lib"],
            ),
            (
                "[build-system]\nbuild-backend = \"poetry.core.masonry.api\"\n[tool.poetry]\npackages = [{ include = \"a\", from = \"lib\" }, { include = \"x\" }]\n",
                vec!["lib"],
            ),
            (
                "[build-system]\nbuild-backend = \"uv_build\"\n[tool.uv.build-backend]\nmodule-root = \"lib\"\n",
                vec!["lib"],
            ),
            (
                "[build-system]\nbuild-backend = \"hatchling.build\"\n[tool.hatch.build]\npackages = [\"lib/a\"]\n",
                vec!["lib"],
            ),
            (
                "[project]\nname = \"x\"\n[tool.setuptools]\npackage-dir = {\"\" = \"lib\"}\n[tool.setuptools.packages.find]\nwhere = [\"lib\", \"more\"]\n",
                vec!["lib", "more"],
            ),
            // What another backend would read, a directory that is not there, one outside the
            // project, and the project root are no source roots.
            (
                "[build-system]\nbuild-backend = \"uv_build\"\n[tool.hatch.build]\npackages = [\"lib/a\"]\n",
                vec![],
            ),
            (
                "[build-system]\nbuild-backend = \"uv_build\"\n[tool.maturin]\npython-source = \"lib\"\n[tool.poetry]\npackages = [{ include = \"b\", from = \"more\" }]\n",
                vec![],
            ),
            (
                "[project]\nname = \"x\"\n[build-system]\nbuild-backend = \"maturin\"\n[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n",
                vec![],
            ),
            (
                "[tool.pytest.ini_options]\npythonpath = [\"gone\", \"..\", \".\", \"tools\", \"more\"]\n",
                vec!["tools", "more"],
            ),
            ("not TOML", vec![]),
        ] {
            assert_eq!(project.roots(pyproject), expected, "{pyproject}");
        }
    }

    #[test]
    fn the_directories_of_a_project_show_its_source_roots() {
        let project = Project::new("shown", &["src/lib.rs", "acme/acme/__init__.py"]);
        assert_eq!(project.roots(""), ["acme"]);
        project.write("src/deep/er/mod.py", "");
        project.write("python/a.pyi", "");
        assert_eq!(project.roots(""), ["src", "acme", "python"]);
        assert_eq!(
            project.roots("[project]\nname = \"other\"\n"),
            ["src", "python"]
        );
        project.write("src/__init__.py", "");
        assert_eq!(project.roots(""), ["acme", "python"]);
    }

    #[test]
    fn a_file_is_the_module_below_its_deepest_source_root() {
        let roots = ["src", "src/vendor", "python/"].map(str::to_owned);
        for (path, expected) in [
            ("src/acme/io.py", Some(("acme.io", false))),
            ("./src/acme/__init__.py", Some(("acme", true))),
            ("src/vendor/six.pyi", Some(("six", false))),
            ("python/a.py", Some(("a", false))),
            ("srcs/a.py", Some(("srcs.a", false))),
            ("tests/conftest.py", Some(("tests.conftest", false))),
            ("src/__init__.py", Some(("", true))),
            ("__init__.py", Some(("", true))),
            ("notes.txt", None),
            ("", None),
        ] {
            let found = module_of_path(path, &roots);
            let expected = expected.map(|(name, package)| (name.to_owned(), package));
            assert_eq!(found, expected, "{path}");
        }
    }

    #[test]
    fn a_module_is_looked_up_below_the_source_roots_then_beside_its_importer() {
        let project = Project::new(
            "lookup",
            &[
                "src/acme/__init__.py",
                "src/acme/build/__init__.py",
                "src/acme/build.py",
                "src/acme/io.py",
                "plain/deep/mod.py",
                "tests/helper.py",
                "tests/acme/__init__.py",
                "tests/test_a.py",
            ],
        );
        let found = |module: &str, namespaces: bool| {
            let roots = ["src/".to_owned()];
            let importer = Some("tests/test_a.py");
            resolve_module_paths(&project.0, module, &roots, importer, namespaces, &Disk)
        };
        let init = "src/acme/__init__.py";
        assert_eq!(found("acme", false), [init]);
        assert_eq!(found("acme.io", false), [init, "src/acme/io.py"]);
        assert_eq!(
            found("acme.build", false),
            [init, "src/acme/build/__init__.py"]
        );
        // A name of the package, or a module that is not there.
        assert_eq!(found("acme.io.read", false), [init]);
        assert_eq!(found("plain.deep.mod", true), ["plain/deep/mod.py"]);
        assert!(found("plain.deep.mod", false).is_empty());
        assert_eq!(found("helper", false), ["tests/helper.py"]);
        for module in ["test_a", "gone", "", "acme..io"] {
            assert!(found(module, true).is_empty(), "{module}");
        }
    }
}
