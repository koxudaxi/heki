//! How the files of a project are named as modules: its source roots, and the module of a path
//! below them.

use super::{Distribution, ProjectTree, RootPackage, workspace};
use heki_env::HekiConfig;
use rustc_hash::FxHashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// How module names derive from project-relative paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleLayout {
    /// The source roots below the project root: project-relative POSIX directories whose files
    /// are named relative to them (`src/acme/io.py` is `acme.io` under `src`).
    pub source_roots: Vec<String>,
    /// The packages of the workspace members without a source root of their own (a flat
    /// layout: `packages/b/beta/__init__.py`), each named below its member (`beta.io`) as
    /// installing the member names it. The member's other files (`main.py`, `tests/`) keep their
    /// names below the project root, where the same files of other members do not clash.
    pub member_packages: Vec<String>,
    /// The project root as a package itself (`__init__.py`, and no other source root): heki names
    /// its modules top-level, relative imports may climb to it, and absolute ones may start with
    /// its own name.
    pub root_package: Option<Arc<RootPackage>>,
    /// The project root holds a `setup.py`: a build script heki does not read decides which
    /// files the distribution ships besides the packages heki knows
    /// ([`crate::code_kind::code_kind`]).
    pub build_script: bool,
    /// What decides the files the project's distribution ships, as far as heki reads it.
    pub distribution: Distribution,
}

impl ModuleLayout {
    /// The `pyproject.toml` of every workspace member of the project at `root`: the files that
    /// decide which packages the layout holds ([`Self::detect`]), besides the root's own.
    pub fn member_manifests(root: &Path, cfg: &HekiConfig) -> Vec<PathBuf> {
        (workspace::member_dirs(root, &cfg.workspaces, ProjectTree::disk()).into_iter())
            .map(|member| root.join(member).join("pyproject.toml"))
            .collect()
    }

    /// The layout of the project at `root`: the `src` setting's directories, else the ones ty
    /// detects ([`detect_source_roots`]) and those of the members of the project's uv, Hatch,
    /// and PDM workspaces (`HekiConfig::workspaces`).
    pub fn detect(root: &Path, cfg: &HekiConfig) -> Self {
        Self::detect_in(root, cfg, ProjectTree::disk())
    }

    /// [`Self::detect`] for a project that holds `files`.
    pub fn detect_in(root: &Path, cfg: &HekiConfig, files: &ProjectTree) -> Self {
        let (source_roots, member_packages) = match &cfg.src {
            Some(dirs) => (
                dirs.iter().filter(|d| !d.is_empty()).cloned().collect(),
                Vec::new(),
            ),
            None => {
                let mut roots = source_roots(root, cfg.project_name.as_deref(), files);
                let members = workspace::member_layout(root, &cfg.workspaces, files);
                roots.extend(members.source_roots);
                (roots, members.packages)
            }
        };
        let root_is_package = source_roots.is_empty()
            && member_packages.is_empty()
            && files.is_file(&root.join("__init__.py"));
        Self {
            root_package: root_is_package.then(|| Arc::new(root_package(root, files))),
            build_script: files.is_file(&root.join("setup.py")),
            distribution: Distribution::detect(root, cfg.build.as_ref(), files, &source_roots),
            source_roots,
            member_packages,
        }
    }

    /// Module name of `rel` (the normalized project-relative path `rel_posix` produces) below
    /// [`Self::named_below`], else below the project root ([`module_name_for_path`]).
    pub fn module_name(&self, rel: &Path) -> Option<(String, bool)> {
        let root = self.named_below(rel).unwrap_or(Path::new(""));
        module_name_for_path(rel.strip_prefix(root).unwrap_or(rel))
    }

    /// The directory [`Self::module_name`] names `rel` below: the deepest source root or member
    /// holding it, `None` for the project root.
    pub fn named_below(&self, rel: &Path) -> Option<&Path> {
        let packages = self.member_packages.iter().map(Path::new);
        let members = packages.filter(|package| rel.starts_with(package));
        (self.source_root_of(rel).map(Path::new).into_iter())
            .chain(members.filter_map(Path::parent))
            .max_by_key(|root| root.components().count())
            // pytest imports a `conftest.py` outside a package by the bare name `conftest`,
            // which the project root's and the one directly in each source root share: such a
            // file keeps its path below the project root (`src.conftest`), one module each.
            .filter(|root| rel != root.join("conftest.py"))
    }

    /// The deepest source root holding `rel` (a path as for [`Self::module_name`]), `None` when
    /// none does (a member's package or the project root names it).
    pub fn source_root_of(&self, rel: &Path) -> Option<&str> {
        self.source_roots
            .iter()
            .filter_map(|r| Some((r, rel.strip_prefix(r).ok()?)))
            .min_by_key(|(_, rest)| rest.components().count())
            .map(|(r, _)| r.as_str())
    }
}

/// A directory that is not a package (no `__init__.py`, or a stub for one). As a source root it
/// holds the project's top-level packages, namespace packages, and modules (`src/` is the layout
/// packaging tools install from); a regular package is imported by its own name (`src.pkg`).
pub fn is_source_dir(dir: &Path, files: &ProjectTree) -> bool {
    files.is_dir(dir)
        && !["__init__.py", "__init__.pyi"]
            .iter()
            .any(|f| files.is_file(&dir.join(f)))
}

/// The source roots ty detects without a configured one: `src`, `<project-name>` when
/// `<project-name>/<project-name>` is a directory, and `python` (maturin), each a directory that
/// is not a package and holds a Python file ([`holds_python`]). `project_name` is `project.name`
/// of the `pyproject.toml`, else the root's own name.
pub fn detect_source_roots(root: &Path, project_name: Option<&str>) -> Vec<String> {
    source_roots(root, project_name, ProjectTree::disk())
}

/// [`detect_source_roots`] in a project that holds `files`.
pub(super) fn source_roots(
    root: &Path,
    project_name: Option<&str>,
    files: &ProjectTree,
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

/// Whether a `.py` or `.pyi` file is below `dir`, a link to a directory not followed. ty also
/// searches the project root beside a detected `src`, so a `src/` of other sources (the Rust
/// crate of a mixed project, its Python package at the root) changes no import there, while
/// heki's src layout would make the root package development code
/// ([`crate::code_kind::code_kind`]).
fn holds_python(dir: &Path, files: &ProjectTree) -> bool {
    let python = |path: &Path| path.extension().is_some_and(|e| e == "py" || e == "pyi");
    (files.entries(dir).iter()).any(|path| {
        python(path) && files.is_file(path)
            || !path.is_symlink() && files.is_dir(path) && holds_python(path, files)
    })
}

/// The project root `root`, a package, as the imports in it may name it.
fn root_package(root: &Path, files: &ProjectTree) -> RootPackage {
    let mut modules: Vec<String> = (files.entries(root).iter())
        .filter_map(|path| {
            let module = if files.is_dir(path) {
                path.file_name()
            } else {
                let python = path.extension().is_some_and(|e| e == "py" || e == "pyi");
                path.file_stem().filter(|_| python && files.is_file(path))
            };
            // A name an import can spell: neither a cache folder (`.heki_cache`) nor `my-data`.
            let spelled = |name: &&str| {
                *name != "__pycache__" && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            };
            module?.to_str().filter(spelled).map(str::to_owned)
        })
        .collect();
    modules.sort_unstable();
    modules.dedup();
    let mut parts: Vec<&str> = (root.ancestors())
        .take_while(|dir| files.is_file(&dir.join("__init__.py")))
        .filter_map(|dir| dir.file_name()?.to_str())
        .collect();
    parts.reverse();
    let taken = |first: &&str| {
        heki_env::is_stdlib_module(first) || modules.iter().any(|module| module == first)
    };
    let name = (parts.first())
        .filter(|first| !taken(first))
        .map(|_| parts.join("."));
    let children = match (&name, names_bound(&root.join("__init__.py"), files)) {
        (Some(_), Some(bound)) => (modules.iter())
            .filter(|module| !bound.contains(module.as_str()))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    RootPackage {
        name,
        modules,
        children,
    }
}

/// The names the package whose `__init__.py` is `init` binds itself, in its body or under a
/// `global` declaration. `None` when the file does not tell: a star import may bind any name, and
/// one heki cannot read or parse binds names it does not know.
fn names_bound(init: &Path, files: &ProjectTree) -> Option<FxHashSet<String>> {
    let source = files.read(init).ok()?;
    let parsed = heki_ast::parse_module(&source).ok()?;
    let profile = heki_env::RuntimeProfile::from(heki_env::PythonVersion::PY315);
    let semantic = heki_semantic::analyze_module(&parsed, &source, profile);
    if !semantic.star_imports.is_empty() {
        return None;
    }
    let declared = (semantic.scopes.iter()).flat_map(|scope| &scope.global_decls);
    let bound = (semantic.scopes[0].bindings.iter()).map(|binding| &binding.name);
    Some(bound.chain(declared).cloned().collect())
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

/// The longest dotted prefix of `name` (itself included) that `is_module` accepts: the module a
/// dotted name resolves into, the rest of the name naming something in it.
pub fn module_prefix(name: &str, mut is_module: impl FnMut(&str) -> bool) -> Option<&str> {
    let mut end = name.len();
    loop {
        if is_module(&name[..end]) {
            return Some(&name[..end]);
        }
        // The parts of a name are a few bytes long, where a search made for long text costs
        // more than it saves.
        end = name.as_bytes()[..end].iter().rposition(|b| *b == b'.')?;
    }
}
