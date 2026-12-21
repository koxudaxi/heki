//! Project discovery and parsing shared by `heki check`, `heki snapshot`, `--watch`, and the
//! LSP server: configuration lookup, file discovery (`.gitignore` / `.hekiignore` / `exclude`),
//! parallel parse → semantic model → IR, inline-suppression filtering, and the index the
//! commands that report from `heki check`'s analysis build.

use crate::allowance_uses::AllowanceUses;
use crate::allowance_uses::par;
use crate::{
    CheckExtras, ModuleUnit, ProjectLayout, RuleConfigError, RuleSelection, SummarySnapshot,
    check_project, find_rule,
};
use globset::{GlobSet, GlobSetBuilder};
use heki_ast::{LineIndex, Span};
use heki_diagnostics::{
    BaselineKey, Certainty, Diagnostic, InlineIgnores, RatchetBaseline, Suppression,
    SuppressionForm,
};
use heki_effect::library_types::store::EnvironmentStore;
use heki_effect::resolver::RootPackage;
use heki_effect::{
    Contracts, ModuleFound, ModuleInput, ModuleLayout, OptInFacts, ProjectDeclarations,
    ProjectDecls, ProjectIndex, TypedWrites, UnreadModule, analyze_declared_project,
    project_declarations,
};
use heki_env::environment::{self, Choices, Process, Selection};
use heki_env::problem::suppression_settings;
use heki_env::{
    ConfigError, ConfigLayout, Docs, Explain, HekiConfig, LintConfig, Problem, PythonVersion,
    RuntimeProfile, Setting, Severity,
};
use heki_ir::ModuleIr;
use heki_ir::walk::Answer;
use heki_kb::{EcosystemPatch, EffectiveEcosystemKb, EffectiveSoundnessKb, KbError};
use heki_semantic::SemanticModel;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use thiserror::Error;

/// Directories skipped during discovery unless `exclude` replaces this list (Ruff-style).
pub const DEFAULT_EXCLUDE: &[&str] = &[
    ".bzr",
    ".direnv",
    ".eggs",
    ".git",
    ".hg",
    ".mypy_cache",
    ".nox",
    ".pants.d",
    ".ruff_cache",
    ".svn",
    ".tox",
    ".venv",
    "__pypackages__",
    "_build",
    "buck-out",
    "build",
    "dist",
    "node_modules",
    "site-packages",
    "venv",
];

/// The files that hold a configuration and so mark the project root.
const CONFIG_MARKERS: &[&str] = &["heki.toml", ".heki.toml", "pyproject.toml"];

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Kb(#[from] KbError),
    #[error("unknown target version `{0}` (expected py311..py315)")]
    TargetVersion(String),
    #[error("invalid {what} glob `{pattern}`: {cause}")]
    Glob {
        pattern: String,
        what: &'static str,
        cause: heki_env::glob::Error,
    },
    #[error("path `{0}` does not exist")]
    MissingPath(PathBuf),
    #[error("failed to walk `{path}`: {cause}")]
    Walk { path: PathBuf, cause: ignore::Error },
    #[error("the Python environment of `[tool.heki.library-types]`: {0}")]
    Environment(String),
    /// Entries of the configuration written in forms heki no longer reads
    /// ([`crate::unmatched::old_forms`]).
    #[error("{0}")]
    RemovedForms(Box<Problem>),
}

impl Explain for ProjectError {
    fn explain(&self) -> Problem {
        let problem = Problem::new(self.to_string());
        match self {
            Self::Config(e) => e.explain(),
            Self::Kb(e) => e.explain(),
            Self::TargetVersion(version) => {
                let versions: Vec<String> =
                    PythonVersion::SUPPORTED.iter().map(|v| v.tag()).collect();
                problem
                    .one_of(version, &versions)
                    .help("heki checks Python 3.11 to 3.15: `target-version = \"py312\"`, or `--target-version py312`")
                    .docs(Docs::TargetVersion)
                    .setting(Setting {
                        key: Some("target-version".to_owned()),
                        value: Some(version.clone()),
                        ..Setting::default()
                    })
            }
            Self::Glob { pattern, .. } => problem
                .help("an entry of `exclude` and `extend-exclude` is a glob of project-relative paths, as `\"generated\"` or `\"tests/fixtures/*\"`")
                .docs(Docs::CheckedFiles)
                .setting(Setting {
                    value: Some(pattern.clone()),
                    ..Setting::default()
                }),
            Self::MissingPath(_) => problem
                .help("pass files or directories that exist, relative to the working directory: `heki check src tests`")
                .docs(Docs::CliCheck),
            Self::Walk { .. } => problem
                .help("make the directory readable, or exclude it with `extend-exclude`")
                .docs(Docs::CheckedFiles),
            Self::Environment(_) => problem
                .help("`python` and `--python` name a virtual environment, a prefix, or a Python executable inside one")
                .docs(Docs::LibraryTypes),
            Self::RemovedForms(removed) => (**removed).clone(),
        }
    }
}

/// A discovered source and, after parsing, the facts derived from its text.
pub struct ProjectFile<T> {
    /// Display path (`./pkg/a.py` -> `pkg/a.py`, absolute paths kept absolute).
    pub path: PathBuf,
    /// Project-relative POSIX path.
    pub rel: String,
    pub module_name: String,
    pub is_package: bool,
    /// [`ModuleLayout::root_package`] of the project.
    pub root_package: Option<Arc<RootPackage>>,
    /// [`heki_effect::code_kind::is_test_module`] of the file under the project's pytest settings.
    pub test_module: bool,
    pub source: String,
    pub analysis: T,
}

pub struct ParsedModule {
    pub semantic: SemanticModel,
    pub ir: ModuleIr,
    pub comments: Vec<Span>,
    /// [`heki_ast::ParsedModule::module_blocks`]: where a pylint range in the module body ends.
    pub blocks: Vec<heki_ast::ModuleBlock>,
}

pub type ParsedFile = ProjectFile<ParsedModule>;

impl std::ops::Deref for ParsedFile {
    type Target = ParsedModule;

    fn deref(&self) -> &Self::Target {
        &self.analysis
    }
}

impl<T> ProjectFile<T> {
    fn map_analysis<U>(self, map: impl FnOnce(T) -> U) -> ProjectFile<U> {
        ProjectFile {
            path: self.path,
            rel: self.rel,
            module_name: self.module_name,
            is_package: self.is_package,
            root_package: self.root_package,
            test_module: self.test_module,
            source: self.source,
            analysis: map(self.analysis),
        }
    }

    /// The analysis input of this file with `module`, its parse.
    pub fn input_of<'a>(&'a self, module: &'a ParsedModule) -> ModuleInput<'a> {
        ModuleInput {
            path: self.path.clone(),
            rel_path: self.rel.clone(),
            module_name: self.module_name.clone(),
            source: &self.source,
            is_package: self.is_package,
            root_package: self.root_package.clone(),
            test_module: self.test_module,
            content_hash: String::new(),
            semantic: &module.semantic,
            ir: &module.ir,
        }
    }
}

/// The module imports `builtins` or touches `__builtins__` when it runs: it may patch builtin
/// names, and then no module of the project can trust them (Assumption A1(b)). A typing stub
/// never runs (`import builtins` there only spells annotations).
pub fn runtime_patches_builtins(input: &ModuleInput<'_>) -> bool {
    !heki_effect::is_stub(&input.path) && heki_soundness::module_patches_builtins(input.ir)
}

impl ParsedFile {
    /// [`runtime_patches_builtins`] of this module.
    pub fn patches_builtins(&self) -> bool {
        runtime_patches_builtins(&self.input())
    }

    pub fn input(&self) -> ModuleInput<'_> {
        self.input_of(&self.analysis)
    }

    pub fn unit(&self) -> ModuleUnit<'_> {
        ModuleUnit::new(self.input(), &self.source)
    }
}

/// The absolute path of `path` with every symbolic link resolved: the one form in which heki
/// compares paths. On Windows it is written without the `\\?\` prefix that
/// `std::fs::canonicalize` adds, as editors and users write paths (`C:\...`, `\\server\share\...`);
/// Rust's file functions add that prefix again where a path needs it.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(without_verbatim_prefix)
}

/// [`canonical`] for a path that need not exist: the longest existing ancestor is resolved and
/// the missing rest is appended, so a place a configuration names (a generated file not yet
/// written) is in the same form as the files that exist.
pub fn canonical_allowing_missing(path: &Path) -> std::io::Result<PathBuf> {
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        match canonical(existing) {
            Ok(mut resolved) => {
                resolved.extend(missing.iter().rev());
                return Ok(resolved);
            }
            Err(error) => match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    missing.push(name);
                    existing = parent;
                }
                _ => return Err(error),
            },
        }
    }
}

#[cfg(windows)]
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    use std::ffi::OsString;
    use std::path::Prefix;
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let mut plain = OsString::new();
    match prefix.kind() {
        Prefix::VerbatimDisk(drive) => plain.push(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            plain.push(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
        }
        _ => return path,
    }
    let mut out = PathBuf::from(plain);
    out.push(components.as_path());
    out
}

#[cfg(not(windows))]
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

/// The canonical form of `path`, or `path` itself when it cannot be resolved (it does not exist,
/// e.g. an unsaved document, or no longer exists).
fn canonical_or_given(path: &Path) -> PathBuf {
    canonical(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Project-relative POSIX path (falls back to the display path outside the root).
pub fn rel_posix(path: &Path, root: &Path) -> String {
    let abs = canonical_or_given(path);
    relative_path(path, &abs, root)
}

fn relative_path(path: &Path, resolved: &Path, root: &Path) -> String {
    resolved
        .strip_prefix(root)
        .unwrap_or(path)
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Display form of a discovered path (`./pkg/a.py` -> `pkg/a.py`).
pub fn display_path(path: &Path) -> PathBuf {
    path.strip_prefix(".")
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

/// The project root of a run from `working_dir` whose first path is `start` (a file or a
/// directory): the nearest directory at or above `start` holding a configuration file
/// ([`CONFIG_MARKERS`]), searched up to the top of the enclosing Git working tree
/// ([`working_tree_top`]; a configuration above it belongs to another project). Without one, the root is
/// `working_dir` when that holds `start`, as Ruff and ty take it, but never a directory above the
/// top of the working tree: then the top itself. Outside both, it is `start`'s own directory.
pub fn find_root(start: &Path, working_dir: &Path) -> PathBuf {
    locate_root(start, working_dir).dir
}

/// A project root [`find_root`] found.
struct FoundRoot {
    dir: PathBuf,
    /// A configuration file or the top of a Git working tree is at or above `start`: the root
    /// belongs to a project, not only to the place the run was started from.
    marked: bool,
}

/// Whether `dir` holds a repository as Git tells one: a `.git` directory with `HEAD`, `objects`,
/// and `refs`, or a `.git` file naming the repository of a worktree or a submodule. Git takes any
/// other `.git` for no repository, and so does heki.
fn holds_repository(dir: &Path) -> bool {
    let git = dir.join(".git");
    if git.is_file() {
        return std::fs::read(&git).is_ok_and(|text| text.starts_with(b"gitdir: "));
    }
    git.join("HEAD").is_file() && git.join("objects").is_dir() && git.join("refs").is_dir()
}

/// The top of the Git working tree that holds `dir`: the nearest directory at or above it that
/// holds a repository ([`holds_repository`]).
fn working_tree_top(dir: &Path) -> Option<&Path> {
    dir.ancestors().find(|d| holds_repository(d))
}

/// [`working_tree_top`] of `dir`, as an owned path.
pub fn working_tree_top_of(dir: &Path) -> Option<PathBuf> {
    working_tree_top(dir).map(Path::to_path_buf)
}

fn locate_root(start: &Path, working_dir: &Path) -> FoundRoot {
    let start = canonical_or_given(start);
    let dir = if start.is_dir() {
        start.clone()
    } else {
        start.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let git_top = working_tree_top(&dir);
    for d in dir.ancestors() {
        if CONFIG_MARKERS.iter().any(|m| d.join(m).exists()) {
            return FoundRoot {
                dir: d.to_path_buf(),
                marked: true,
            };
        }
        if Some(d) == git_top {
            break;
        }
    }
    let working_dir = canonical_or_given(working_dir);
    let holds_start = dir.starts_with(&working_dir);
    let marked = git_top.is_some();
    let dir = match git_top {
        Some(top) if !(holds_start && working_dir.starts_with(top)) => top.to_path_buf(),
        _ if holds_start => working_dir,
        _ => dir,
    };
    FoundRoot { dir, marked }
}

/// What the paths of a command line name: the paths it analyzes, and the files whose reports
/// `heki check` shows.
///
/// A file is checked in its project. Whether a report in it holds depends on its callers,
/// subclasses, and rebindings anywhere in the project, so a file given alone, or with other
/// files, names the project root [`find_root`] finds for the first of them: the run analyzes
/// that root and reports on the files. With directories, every path given is analyzed (a chosen
/// set of files, such as `src` without `tests`, and the files next to them) and every report of
/// them is shown: a file next to a directory names more to check, and hides none of the
/// directory's reports. A file outside any project, with no configuration file and no Git working
/// tree above it, is analyzed alone, as the whole program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPaths {
    pub analyzed: Vec<PathBuf>,
    /// Empty when the run shows the reports of everything it analyzes.
    pub files: Vec<PathBuf>,
}

impl CommandPaths {
    /// A file the command line names: one the run shows the reports of, or one analyzed alone
    /// because no project holds it.
    pub fn named_file(&self) -> Option<&Path> {
        let alone = self.analyzed.iter().find(|p| p.is_file());
        self.files.first().or(alone).map(PathBuf::as_path)
    }

    /// The meaning of `paths` (the working directory when empty) for a run from the current
    /// directory. A path that does not exist stays among the analyzed ones, where loading the
    /// project reports it.
    pub fn of(paths: &[PathBuf]) -> Self {
        let (files, dirs): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.iter().cloned().partition(|p| p.is_file());
        if paths.is_empty() {
            return Self {
                analyzed: vec![PathBuf::from(".")],
                files,
            };
        }
        if !dirs.is_empty() {
            // A file that is no Python source (a configuration or ignore file) changes no
            // report of its own, and every report is shown already. A path that does not exist
            // stays, where loading the project reports it.
            let python = |p: &PathBuf| {
                !p.is_file() || p.extension().is_some_and(|e| e == "py" || e == "pyi")
            };
            return Self {
                analyzed: paths.iter().filter(|p| python(p)).cloned().collect(),
                files: Vec::new(),
            };
        }
        let working_dir = std::env::current_dir().unwrap_or_default();
        let root = locate_root(&files[0], &working_dir);
        if !root.marked {
            return Self {
                analyzed: files,
                files: Vec::new(),
            };
        }
        // The working directory is written `.`, so that the paths the run prints are those of a
        // run from the root.
        let analyzed = if canonical_or_given(&working_dir) == root.dir {
            PathBuf::from(".")
        } else {
            root.dir
        };
        Self {
            analyzed: vec![analyzed],
            files,
        }
    }
}

fn glob_set(patterns: &[String], what: &'static str) -> Result<ExcludeSet, ProjectError> {
    let (mut any, mut anchored) = (GlobSetBuilder::new(), GlobSetBuilder::new());
    for p in patterns {
        // As in Ruff, a leading `./` anchors the pattern to the project root: it matches the
        // whole project-relative path and not a single component. A leading `/` is an absolute
        // path, which no project-relative path equals.
        let (builder, text) = match p.strip_prefix("./") {
            Some(rest) => (&mut anchored, rest),
            None => (&mut any, p.as_str()),
        };
        // `generated` also excludes everything below it.
        for pat in [text.to_owned(), format!("{text}/**")] {
            heki_env::glob::add_to_set(builder, &pat).map_err(|cause| ProjectError::Glob {
                pattern: p.clone(),
                what,
                cause,
            })?;
        }
    }
    let build = |b: GlobSetBuilder| {
        b.build().map_err(|cause| ProjectError::Glob {
            pattern: patterns.join(", "),
            what,
            cause: cause.into(),
        })
    };
    Ok(ExcludeSet {
        any: build(any)?,
        anchored: build(anchored)?,
    })
}

/// The compiled `exclude` / `extend-exclude` patterns.
#[derive(Clone, Debug)]
pub struct ExcludeSet {
    /// Patterns matched against the project-relative path and each of its components.
    any: GlobSet,
    /// Patterns written with a leading `./`, matched against the whole path only.
    anchored: GlobSet,
}

/// Excluded when the project-relative path or any of its components matches, or an anchored
/// pattern matches the path.
fn is_excluded(rel: &str, set: &ExcludeSet) -> bool {
    set.anchored.is_match(rel)
        || set.any.is_match(rel)
        || rel.split('/').any(|c| set.any.is_match(c))
}

/// The `exclude` / `extend-exclude` set of a configuration.
pub fn exclude_set(cfg: &HekiConfig) -> Result<ExcludeSet, ProjectError> {
    let mut exclude: Vec<String> = cfg
        .exclude
        .clone()
        .unwrap_or_else(|| DEFAULT_EXCLUDE.iter().map(|s| (*s).to_owned()).collect());
    exclude.extend(cfg.extend_exclude.iter().cloned());
    glob_set(&exclude, "exclude")
}

/// The files whose changes change which files discovery finds (`.hekiignore` and the ignore
/// files the walk reads besides it).
pub const IGNORE_FILES: &[&str] = &[".gitignore", ".ignore", ".hekiignore"];

/// Where the ignore files that apply to a walk of the directory `dir` (canonical) start, and
/// whether that is in a Git working tree: the top of the working tree that holds the project root
/// `root`, as Git reads the ignore files of a working tree up to its top, and outside one the root
/// itself (`dir` itself when it is outside the root).
fn ignore_scope(dir: &Path, root: &Path) -> (PathBuf, bool) {
    let base = if dir.starts_with(root) { root } else { dir };
    match working_tree_top(base) {
        Some(top) => (top.to_path_buf(), true),
        None => (base.to_path_buf(), false),
    }
}

/// The ignore files a walk of `dir` reads, from `dir` down: `.ignore` and `.hekiignore`, and in a
/// Git working tree (`in_working_tree`) `.gitignore`, `.git/info/exclude`, and the global
/// excludes file (`core.excludesFile`, whose patterns are relative to `dir`), as Git reads them.
/// A `.git` above `dir` does not make a working tree: [`working_tree_top`] decides.
fn read_ignore_files(builder: &mut ignore::WalkBuilder, dir: &Path, in_working_tree: bool) {
    builder
        .add_custom_ignore_filename(".hekiignore")
        .parents(false)
        .git_ignore(in_working_tree)
        .git_exclude(in_working_tree)
        .git_global(in_working_tree)
        .current_dir(dir);
}

/// What the ignore files of `scope` and below say of a path relative to it, as a walk of `scope`
/// judges it (the directories on the way included).
fn ignore_rules(scope: &Path, in_working_tree: bool, hidden: bool) -> ignore::IncrementalIgnore {
    let mut builder = ignore::WalkBuilder::new(scope);
    read_ignore_files(builder.hidden(hidden), scope, in_working_tree);
    builder.build_matchers().swap_remove(0)
}

/// What leaves an entry of a scope out: its ignore files (`None` when the walk reads them itself)
/// and the working trees below a scope outside any ([`NestedTrees`]).
struct ScopeRules {
    rules: Option<ignore::IncrementalIgnore>,
    nested: Option<NestedTrees>,
}

impl ScopeRules {
    /// Whether the entry `rel` (relative to the scope) is left out.
    fn ignores(&mut self, rel: &Path, is_dir: bool) -> bool {
        (self.rules.as_mut()).is_some_and(|r| r.matched(rel, is_dir).is_ignore())
            || (self.nested.as_mut()).is_some_and(|n| n.ignores(rel, is_dir))
    }
}

/// The rules of each scope that the walks given them read: one walk compiles the ignore files of a
/// scope, and the next ones ask the same rules.
type RulesRead = FxHashMap<PathBuf, Arc<Mutex<ScopeRules>>>;

/// The ignore files that apply to a walk of the directory `dir` (canonical) besides those of
/// `dir` and below: those of `scope` ([`ignore_scope`]) and of the directories on the way from it
/// to `dir`, with that way. A directory on the way, or `dir`, that those ignore files leave out (or
/// a hidden one) starts the scope itself: the walk was given what is below it. `None` when the
/// scope is `dir`.
fn ignore_rules_above(
    dir: &Path,
    mut scope: PathBuf,
    in_working_tree: bool,
    hidden: bool,
    read: &mut RulesRead,
) -> Option<(Arc<Mutex<ScopeRules>>, PathBuf)> {
    loop {
        let on_the_way = (dir.strip_prefix(&scope).ok())
            .filter(|way| !way.as_os_str().is_empty())?
            .to_path_buf();
        let rules = read.entry(scope.clone()).or_insert_with(|| {
            Arc::new(Mutex::new(ScopeRules {
                rules: Some(ignore_rules(&scope, in_working_tree, hidden)),
                nested: (!in_working_tree).then(|| NestedTrees::new(scope.clone(), hidden)),
            }))
        });
        let mut walked = PathBuf::new();
        let left_out = on_the_way.components().find_map(|c| {
            walked.push(c);
            let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
            rules.ignores(&walked, true).then(|| walked.clone())
        });
        match left_out {
            Some(left_out) => scope.push(left_out),
            None => return Some((Arc::clone(rules), on_the_way)),
        }
    }
}

/// The Git working trees below the scope of a walk that is outside any working tree. The ignore
/// crate takes a `.git` above the walk for a repository, so the walk itself reads no Git ignore
/// file; a working tree it enters ([`holds_repository`]) judges what is below it with its own
/// files, those of `.git/info/exclude` and the global excludes file included, as Git reads them.
/// Working trees inside it are the crate's to tell apart.
struct NestedTrees {
    scope: PathBuf,
    hidden: bool,
    /// The outermost working tree that holds each directory seen, relative to `scope` (empty for
    /// the scope itself).
    tree_of: FxHashMap<PathBuf, Option<PathBuf>>,
    /// The rules of a working tree, from its top.
    rules: FxHashMap<PathBuf, ignore::IncrementalIgnore>,
}

impl NestedTrees {
    fn new(scope: PathBuf, hidden: bool) -> Self {
        Self {
            scope,
            hidden,
            tree_of: FxHashMap::default(),
            rules: FxHashMap::default(),
        }
    }

    /// The outermost working tree holding the directory `dir` (relative to the scope).
    fn tree_holding(&mut self, dir: &Path) -> Option<PathBuf> {
        if let Some(known) = self.tree_of.get(dir) {
            return known.clone();
        }
        let tree = match dir.parent().and_then(|parent| self.tree_holding(parent)) {
            Some(outer) => Some(outer),
            None => holds_repository(&self.scope.join(dir)).then(|| dir.to_path_buf()),
        };
        self.tree_of.insert(dir.to_path_buf(), tree.clone());
        tree
    }

    /// Whether the working tree that holds the parent of `rel` (relative to the scope) leaves it
    /// out.
    fn ignores(&mut self, rel: &Path, is_dir: bool) -> bool {
        let parent = rel.parent().unwrap_or(Path::new(""));
        let Some(tree) = self.tree_holding(parent) else {
            return false;
        };
        let (scope, hidden) = (&self.scope, self.hidden);
        self.rules
            .entry(tree.clone())
            .or_insert_with(|| ignore_rules(&scope.join(&tree), true, hidden))
            .matched(rel.strip_prefix(&tree).unwrap_or(rel), is_dir)
            .is_ignore()
    }
}

/// The walk of the directory `dir` that `collect_files` makes (`root`: the project root), by name
/// when `sorted`: hidden files and directories (when `hidden`), the entries of the ignore files of
/// `dir` and below ([`read_ignore_files`]) and of those above it that apply
/// ([`ignore_rules_above`]), those of the working trees below a scope that is outside any
/// ([`NestedTrees`]), and the entries `keep` rejects are left out. `read` holds the rules that
/// other walks of the same look at the disk read.
fn walk<K: Fn(&ignore::DirEntry) -> bool + Send + Sync + 'static>(
    dir: &Path,
    root: &Path,
    sorted: bool,
    hidden: bool,
    read: &mut RulesRead,
    keep: K,
) -> impl Iterator<Item = Result<ignore::DirEntry, ignore::Error>> + use<K> {
    let mut builder = ignore::WalkBuilder::new(dir);
    builder.hidden(hidden);
    if sorted {
        builder.sort_by_file_name(|a, b| a.cmp(b));
    }
    let canonical_dir = canonical_or_given(dir);
    let (scope, in_working_tree) = ignore_scope(&canonical_dir, root);
    match ignore_rules_above(&canonical_dir, scope, in_working_tree, hidden, read) {
        None if in_working_tree => {
            read_ignore_files(&mut builder, dir, in_working_tree);
            builder.filter_entry(keep);
        }
        above => {
            let (rules, on_the_way) = if let Some(above) = above {
                // Every entry is judged as a walk of the scope judges it, the ignore files of the
                // directories on the way included.
                builder.standard_filters(false);
                above
            } else {
                read_ignore_files(&mut builder, dir, in_working_tree);
                let nested = Some(NestedTrees::new(canonical_dir, hidden));
                let rules = ScopeRules {
                    rules: None,
                    nested,
                };
                (Arc::new(Mutex::new(rules)), PathBuf::new())
            };
            let dir = dir.to_path_buf();
            builder.filter_entry(move |e| {
                let rel = on_the_way.join(e.path().strip_prefix(&dir).unwrap_or(e.path()));
                let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                let rules = || rules.lock().unwrap_or_else(PoisonError::into_inner);
                keep(e) && !rules().ignores(&rel, is_dir)
            });
        }
    }
    // Before its first entry, the walk reports the ignore files above `dir` it could not read;
    // none of them applies.
    let mut started = false;
    builder.build().filter(move |entry| {
        started |= entry.is_ok();
        started
    })
}

/// [`walk`] of `dir` that never enters a directory `exclude` leaves out (it may not even be
/// readable).
fn walk_project(
    dir: &Path,
    root: &Path,
    exclude: &ExcludeSet,
    sorted: bool,
) -> impl Iterator<Item = Result<ignore::DirEntry, ignore::Error>> {
    let (dir_root, dir_exclude) = (root.to_path_buf(), exclude.clone());
    walk(
        dir,
        root,
        sorted,
        true,
        &mut RulesRead::default(),
        move |e| {
            !e.file_type().is_some_and(|t| t.is_dir())
                || !is_excluded(&rel_posix(e.path(), &dir_root), &dir_exclude)
        },
    )
}

/// The module an import finds in the file `name`, or in the extension module a build makes of it.
fn module_in(name: &str) -> Option<&str> {
    let (module, suffixes) = name.split_once('.')?;
    let source = ["py", "pyc", "pyx", "c", "cc", "cpp", "cxx"].contains(&suffixes);
    // `fast.so`, `fast.abi3.so`, `fast.cp312-win_amd64.pyd`.
    let built = [".so", ".pyd"].iter().any(|s| name.ends_with(s));
    (source || built).then_some(module)
}

/// Of the modules and names `IMP107` compares with `snapshot` that no analyzed file (`files`:
/// module names and paths) has, those an import still finds: [`ModuleFound::File`] when a file
/// heki does not analyze gives the module ([`module_in`]), and [`ModuleFound::Namespace`] when
/// its directory holds a file that comes with the project: one no ignore file leaves out, hidden
/// or not, and no bytecode. `exclude` does not count: it leaves files out of the analysis, not
/// out of the project. What was a module is [`ModuleFound::Open`] when a `pyproject.toml` or a
/// `setup.py` above it builds extension modules ([`heki_env::builds_extension_modules`]): it may
/// be one of them. `gone` tells the files to take as deleted.
pub fn data_directories<'a>(
    root: &Path,
    selection: &RuleSelection,
    snapshot: Option<&SummarySnapshot>,
    files: impl Iterator<Item = (&'a str, &'a Path)>,
    gone: &dyn Fn(&Path) -> bool,
) -> BTreeMap<String, ModuleFound> {
    let mut read = RulesRead::default();
    let mut holds_file = |dir: &Path| {
        let source = |e: &ignore::DirEntry| e.file_name() != "__pycache__";
        walk(dir, root, false, false, &mut read, source)
            .flatten()
            .any(|e| !e.file_type().is_some_and(|t| t.is_dir()) && !gone(e.path()))
    };
    // Each directory is listed once for all the modules asked in it.
    let mut listed: FxHashMap<PathBuf, FxHashSet<String>> = FxHashMap::default();
    let mut has_file = |module: &Path| {
        let dir = module.parent().unwrap_or(module);
        let modules = listed.entry(dir.to_path_buf()).or_insert_with(|| {
            let files = (std::fs::read_dir(dir).into_iter().flatten().flatten())
                .filter(|e| !e.file_type().is_ok_and(|t| t.is_dir()));
            let module = |e: std::fs::DirEntry| {
                let name = e.file_name();
                let module = module_in(name.to_str()?).filter(|_| !gone(&e.path()))?;
                Some(module.to_owned())
            };
            files.filter_map(module).collect()
        });
        (module.file_name().and_then(|name| name.to_str()))
            .is_some_and(|name| modules.contains(name))
    };
    let mut builds: FxHashMap<PathBuf, bool> = FxHashMap::default();
    let mut may_be_built = |module: &Path| {
        // `root` is resolved, the path of a module as the run names it (`../p/pkg/fast`).
        let module = canonical_allowing_missing(module).unwrap_or_default();
        // A module outside `root` belongs to another project (`heki check a b`).
        let outside = module.parent().filter(|dir| !dir.starts_with(root));
        let own = outside.map(|dir| find_root(dir, dir));
        let root = own.as_deref().unwrap_or(root);
        let above = (module.ancestors().skip(1)).take_while(|dir| dir.starts_with(root));
        above.chain([root]).any(|dir| {
            *(builds.entry(dir.to_path_buf())).or_insert_with(|| {
                (["pyproject.toml", "setup.py"]
                    .map(|file| dir.join(file))
                    .iter())
                .filter(|file| !gone(file))
                .filter_map(|file| std::fs::read_to_string(file).ok())
                .any(|text| heki_env::builds_extension_modules(&text))
            })
        })
    };
    let was_module = |name: &str| snapshot.is_some_and(|s| s.api.modules.contains_key(name));
    let mut found = |name: &str, dir: &Path| {
        let init = dir.join("__init__.py");
        let is_dir = dir.is_dir();
        if has_file(dir) || (is_dir && init.is_file() && !gone(&init)) {
            Some(ModuleFound::File)
        } else if is_dir && holds_file(dir) {
            Some(ModuleFound::Namespace)
        } else if is_dir && has_file(&dir.join("__init__")) {
            // `fast/__init__.abi3.so`, where an ignore file leaves out what the build writes.
            Some(ModuleFound::File)
        } else {
            (was_module(name) && may_be_built(dir)).then_some(ModuleFound::Open)
        }
    };
    let asked = crate::snapshot::directories_asked(selection, snapshot, files);
    (asked.into_iter())
        .filter_map(|(name, dir)| {
            let found = found(&name, &dir)?;
            Some((name, found))
        })
        .collect()
}

/// A file the walk keeps when no ignore file or `exclude` leaves it out.
fn walked_python(path: &Path, root: &Path, exclude: &ExcludeSet) -> bool {
    path.extension().is_some_and(|e| e == "py" || e == "pyi")
        && !is_excluded(&rel_posix(path, root), exclude)
}

/// Python files under `paths` (explicitly named files are always included, Ruff semantics).
pub fn collect_files(
    paths: &[PathBuf],
    root: &Path,
    exclude: &ExcludeSet,
) -> Result<Vec<PathBuf>, ProjectError> {
    Ok(discovered_files(paths, root, exclude)?
        .into_iter()
        .map(|f| f.path)
        .collect())
}

struct DiscoveredFile {
    path: PathBuf,
    rel: String,
}

fn discovered_files(
    paths: &[PathBuf],
    root: &Path,
    exclude: &ExcludeSet,
) -> Result<Vec<DiscoveredFile>, ProjectError> {
    let mut candidates = Vec::new();
    for p in paths {
        if !p.exists() {
            return Err(ProjectError::MissingPath(p.clone()));
        }
        if p.is_file() {
            candidates.push((p.clone(), true));
            continue;
        }
        for entry in walk_project(p, root, exclude, false) {
            let entry = entry.map_err(|cause| ProjectError::Walk {
                path: p.clone(),
                cause,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "py" || e == "pyi")
                && (entry.file_type().is_some_and(|t| t.is_file()) || path.is_file())
            {
                candidates.push((path.to_owned(), false));
            }
        }
    }
    let resolved = par::each(candidates, |(path, explicit)| {
        let absolute = canonical_or_given(&path);
        let rel = relative_path(&path, &absolute, root);
        (explicit || !is_excluded(&rel, exclude))
            .then_some((absolute, DiscoveredFile { path, rel }))
    });
    // Keep the spelling of the first path that included each file, including a symlink.
    let mut seen = FxHashSet::default();
    let mut files: Vec<_> = resolved
        .into_iter()
        .flatten()
        .filter_map(|(path, file)| seen.insert(path).then_some(file))
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// The Python files below `root` that [`collect_files`] over it finds and `analyzed` does not
/// hold (by project-relative path), in the order of a walk sorted by name: at most `limit` of
/// them, among the first `max_entries` entries of the walk. Returns them with whether the walk
/// saw every entry: an entry it cannot read leaves them a lower bound.
/// Each comes with its project-relative path.
fn files_left_out(
    root: &Path,
    exclude: &ExcludeSet,
    analyzed: &dyn Fn(&str) -> bool,
    limit: usize,
    max_entries: usize,
) -> (Vec<(PathBuf, String)>, bool) {
    let mut found = Vec::new();
    let mut complete = true;
    for (seen, entry) in walk_project(root, root, exclude, true).enumerate() {
        if seen == max_entries || found.len() == limit {
            return (found, false);
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let path = entry.path();
        if !path.extension().is_some_and(|e| e == "py" || e == "pyi")
            || !(entry.file_type().is_some_and(|t| t.is_file()) || path.is_file())
        {
            continue;
        }
        let rel = walked_rel(&entry, root);
        if !is_excluded(&rel, exclude) && !analyzed(&rel) {
            found.push((path.to_path_buf(), rel));
        }
    }
    (found, complete)
}

/// [`rel_posix`] of an entry of a walk of `root`, which is canonical (the project root): the
/// walk follows no symbolic link, so an entry that is not one is its own canonical path and
/// needs no lookup in the file system.
fn walked_rel(entry: &ignore::DirEntry, root: &Path) -> String {
    let path = entry.path();
    if entry.path_is_symlink() || !path.starts_with(root) {
        return rel_posix(path, root);
    }
    relative_path(path, path, root)
}

/// The Python files that discovery from the root of `project` finds (with the same ignore files
/// and `exclude`) and the paths it was loaded from leave out ([`files_left_out`]: at most
/// `limit`, among the first `max_entries` entries of the walk, with whether it saw every entry).
/// Paths that hold the root leave nothing out.
pub fn paths_leave_out<T, C>(
    project: &Project<T, C>,
    limit: usize,
    max_entries: usize,
) -> Result<(Vec<PathBuf>, bool), ProjectError> {
    let (found, complete) = paths_left_out_rel(project, limit, max_entries)?;
    Ok((found.into_iter().map(|(path, _)| path).collect(), complete))
}

/// [`paths_leave_out`], each file with its project-relative path.
fn paths_left_out_rel<T, C>(
    project: &Project<T, C>,
    limit: usize,
    max_entries: usize,
) -> Result<(Vec<(PathBuf, String)>, bool), ProjectError> {
    let env = &project.env;
    if project.scope().covered()("") {
        return Ok((Vec::new(), true));
    }
    let analyzed: FxHashSet<String> = project
        .files
        .iter()
        .map(|f| f.rel.clone())
        .chain(project.errors.iter().map(|e| rel_posix(&e.path, &env.root)))
        .collect();
    let exclude = exclude_set(&env.cfg)?;
    let analyzed = |rel: &str| analyzed.contains(rel);
    Ok(files_left_out(
        &env.root,
        &exclude,
        &analyzed,
        limit,
        max_entries,
    ))
}

/// A project module that an analyzed file imports and the paths of the run leave out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOutImport {
    pub module: String,
    /// Keyed like [`ParsedFile::path`].
    pub path: PathBuf,
}

/// The project modules that the analyzed files of `project` import (`imports`, the
/// [`Project::import_candidates`] of the analysis: an import outside `if TYPE_CHECKING:`,
/// wherever it runs) and its paths leave out ([`paths_leave_out`], among the first
/// `max_entries` entries of the walk), sorted by name: code the run's own files run and the run
/// did not analyze. A run over a chosen set of files (`src` without `tests`) imports none of the
/// others. The walk is of the files on disk now, so imports stored with a result still meet a
/// file created since. Whether the walk saw every entry comes with them: a module past the
/// first `max_entries` entries is not among them.
pub fn imports_left_out<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[[Option<String>; 2]],
) -> Result<(Vec<LeftOutImport>, bool), ProjectError> {
    left_out_modules(project, max_entries, imports, false)
}

/// [`imports_left_out`] with the packages above each imported module too: importing `a.b.c`
/// runs `a/__init__.py` and `a/b/__init__.py` first, whatever the import binds.
pub fn loaded_left_out<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[[Option<String>; 2]],
) -> Result<(Vec<LeftOutImport>, bool), ProjectError> {
    left_out_modules(project, max_entries, imports, true)
}

fn left_out_modules<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[[Option<String>; 2]],
    with_packages: bool,
) -> Result<(Vec<LeftOutImport>, bool), ProjectError> {
    let (left_out, complete) = paths_left_out_rel(project, usize::MAX, max_entries)?;
    if left_out.is_empty() {
        return Ok((Vec::new(), complete));
    }
    let env = &project.env;
    let left_out: FxHashMap<String, PathBuf> = left_out
        .into_iter()
        .map(|(path, rel)| {
            let (module, _) = module_of(&rel, &path, &env.layout);
            (module, display_path(&path))
        })
        .collect();
    let analyzed: FxHashSet<&str> = project
        .files
        .iter()
        .map(|f| f.module_name.as_str())
        .collect();
    let mut found = std::collections::BTreeMap::new();
    for candidates in imports {
        // The deepest name that is a module of the project: `pkg.sub` of `from pkg import
        // sub` when it is a module, else `pkg`.
        let Some(module) = candidates
            .iter()
            .flatten()
            .map(String::as_str)
            .find(|&name| analyzed.contains(name) || left_out.contains_key(name))
        else {
            continue;
        };
        let packages: Vec<&str> = if with_packages {
            (module.match_indices('.'))
                .map(|(dot, _)| &module[..dot])
                .collect()
        } else {
            Vec::new()
        };
        for name in packages.into_iter().chain([module]) {
            if let Some((module, path)) = left_out.get_key_value(name) {
                found.entry(module).or_insert(path);
            }
        }
    }
    let found = (found.into_iter())
        .map(|(module, path)| LeftOutImport {
            module: module.clone(),
            path: path.clone(),
        })
        .collect();
    Ok((found, complete))
}

/// For each import of `file` that runs (not under `if TYPE_CHECKING:`), the modules it may
/// load, deepest first: `a.b` of `import a.b`, `m.name` then `m` of `from m import name`, with
/// relative imports resolved. `None` for a relative import climbing past the top-level package.
pub fn imported_modules(file: &ParsedFile) -> impl Iterator<Item = [Option<String>; 2]> + '_ {
    let base = |level: u32, module: Option<&str>| {
        heki_effect::resolver::loaded_module(
            &file.module_name,
            file.is_package,
            level,
            module,
            file.root_package.as_deref(),
        )
    };
    let semantic = &file.semantic;
    let imports = semantic
        .imports
        .iter()
        .filter(|i| !i.in_type_checking)
        .map(move |i| {
            let named = heki_semantic::imported_name(
                &file.module_name,
                file.is_package,
                i,
                file.root_package.as_deref(),
            );
            let from = (i.is_from).then(|| base(i.level, i.module.as_deref()));
            [named, from.flatten()]
        });
    let stars = semantic
        .star_imports
        .iter()
        .filter(|s| !s.in_type_checking)
        .map(move |s| [base(s.level, s.module.as_deref()), None]);
    imports.chain(stars)
}

/// The modules each by-name import of `imports` that runs (`importlib.import_module("a.b")`,
/// `__import__("a.b")`) names with constant text, made absolute, each as a candidate like an
/// `import a.b` statement's. A name the code does not fix (an f-string, a call heki cannot tell
/// is one) gives none: it may be any module, and naming each would refuse every partial write.
fn imported_by_name(
    imports: &heki_effect::imports::ModuleImports,
) -> impl Iterator<Item = [Option<String>; 2]> + '_ {
    use heki_effect::imports::{ImportForm, Named, Timing};
    imports
        .sites
        .iter()
        .filter(|site| site.form == ImportForm::ByName)
        .filter(|site| site.timing != Answer::Known(Timing::TypeChecking))
        .filter_map(|site| match &site.modules {
            Answer::Known(named) => Some(named),
            Answer::Open => None,
        })
        .flatten()
        .filter_map(|named| match named {
            Named::Module(module) => Some([Some(module.clone()), None]),
            Named::Under(_) => None,
        })
}

/// Whether [`collect_files`] over the directory `dir` finds `file` (both absolute): the same
/// walk, entering only the directories on the way to `file`. Of a file that does not exist (an
/// unsaved document, maybe in a directory that does not exist either), the walk judges the part
/// of the path on the disk; the rest only by its names (hidden ones are skipped) and `exclude`:
/// the ignore patterns naming it apply once it is on the disk.
pub fn discovers(dir: &Path, root: &Path, exclude: &ExcludeSet, file: &Path) -> bool {
    if !file.starts_with(dir) || !walked_python(file, root, exclude) {
        return false;
    }
    let Some(on_disk) = file
        .ancestors()
        .take_while(|a| a.starts_with(dir))
        .find(|a| a.exists())
        .map(Path::to_path_buf)
    else {
        return false;
    };
    let unsaved_hidden = file.strip_prefix(&on_disk).is_ok_and(|rest| {
        rest.components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    });
    if unsaved_hidden {
        return false;
    }
    if on_disk == dir {
        return true;
    }
    let target = on_disk.clone();
    let on_the_way = move |e: &ignore::DirEntry| target.starts_with(e.path());
    walk(
        dir,
        root,
        false,
        true,
        &mut RulesRead::default(),
        on_the_way,
    )
    .flatten()
    .any(|e| e.path() == on_disk && e.depth() > 0)
}

/// Parse `source` as the module at `path` (`Err`: its first syntax error).
pub fn parse_source(
    path: &Path,
    root: &Path,
    source: String,
    layout: &ModuleLayout,
    runtime: RuntimeProfile,
    tests: &heki_env::TestFiles,
) -> Result<ParsedFile, FileError> {
    ProjectFile::new(path, rel_posix(path, root), source, layout, tests).parse(runtime)
}

impl ProjectFile<()> {
    pub(crate) fn new(
        path: &Path,
        rel: String,
        source: String,
        layout: &ModuleLayout,
        tests: &heki_env::TestFiles,
    ) -> Self {
        let (module_name, is_package) = module_of(&rel, path, layout);
        Self {
            path: display_path(path),
            test_module: heki_effect::code_kind::is_test_module(&rel, tests),
            rel,
            module_name,
            is_package,
            root_package: layout.root_package.clone(),
            source,
            analysis: (),
        }
    }

    pub(crate) fn parse(self, runtime: RuntimeProfile) -> Result<ParsedFile, FileError> {
        let parsed = heki_ast::parse_module(&self.source)
            .map_err(|errs| FileError::syntax(&self.path, &self.source, &errs))?;
        let identity = heki_semantic::ModuleIdentity {
            name: &self.module_name,
            is_package: self.is_package,
            root_is_package: self.root_package.is_some(),
        };
        let semantic =
            heki_semantic::analyze_module_as(&parsed, &self.source, runtime, Some(identity));
        let ir = heki_ir::build_module_ir(&parsed, &self.source, &semantic, runtime);
        let blocks = parsed.module_blocks(&self.source);
        Ok(self.map_analysis(|()| ParsedModule {
            semantic,
            ir,
            comments: parsed.comment_spans(),
            blocks,
        }))
    }
}

/// The project-relative POSIX path of the file at `path`, the module it defines, and whether
/// that module is a package.
fn module_identity(path: &Path, root: &Path, layout: &ModuleLayout) -> (String, String, bool) {
    let rel = rel_posix(path, root);
    let (module_name, is_package) = module_of(&rel, path, layout);
    (rel, module_name, is_package)
}

/// The module the file at `path`, `rel` below the project root, defines under `layout`, and
/// whether it is a package. A file outside a module layout defines the module of its stem.
pub fn module_of(rel: &str, path: &Path, layout: &ModuleLayout) -> (String, bool) {
    layout.module_name(Path::new(rel)).unwrap_or_else(|| {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        (stem, false)
    })
}

/// The file at `path` that heki could not read or parse, as the module it would define.
pub fn unread_module(path: &Path, root: &Path, layout: &ModuleLayout) -> UnreadModule {
    let (_, module_name, is_package) = module_identity(path, root, layout);
    UnreadModule {
        path: display_path(path),
        module_name,
        is_package,
    }
}

/// Where a run looks for files and configuration.
#[derive(Default)]
pub struct ProjectOptions<'a> {
    /// The files and directories to analyze, at least one: the commands default to the working
    /// directory (`.`), and the language server names its workspace folder.
    pub paths: &'a [PathBuf],
    pub config: Option<&'a Path>,
    /// The text of the file `config` names, read in place of the disk's: `heki init` analyzes
    /// the project under the configuration it is about to write.
    pub config_text: Option<&'a str>,
    /// The directory the run works from, where a project without a configuration file is
    /// rooted ([`find_root`]): the workspace folder of the language server. `None`: the current
    /// directory.
    pub working_dir: Option<&'a Path>,
    pub target_version: Option<&'a str>,
    /// In-memory sources replacing files on disk (keyed like [`ParsedFile::path`]); one that is
    /// not on the disk is a file of the project when discovery would find it there.
    pub overrides: Option<&'a FxHashMap<PathBuf, String>>,
    /// Files the caller knows are gone although the disk may still list them (a deletion the
    /// editor reported; on Windows a deleted file stays listed until its last handle closes):
    /// discovery leaves them out, and the module layout counts them absent. An open document's
    /// path does not belong here: its text is in `overrides`.
    pub removed: Option<&'a FxHashSet<PathBuf>>,
    /// `--python` and `--discover-python` of the command line, or the editor's `python`
    /// initialization option.
    pub python: Choices<'a>,
}

impl ProjectOptions<'_> {
    /// The file the configuration is read from: `--config`, else the first configuration file
    /// at the project root.
    pub fn config_file(&self) -> Option<PathBuf> {
        self.config_file_at(&self.root())
    }

    /// The project root ([`find_root`]) of the first path.
    fn root(&self) -> PathBuf {
        let first = self
            .paths
            .first()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("."));
        let working_dir = match self.working_dir {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_dir().unwrap_or_else(|_| first.clone()),
        };
        find_root(&first, &working_dir)
    }

    fn config_file_at(&self, root: &Path) -> Option<PathBuf> {
        self.config
            .map(Path::to_path_buf)
            .or_else(|| HekiConfig::file_in(root))
    }

    /// The project root, the file its configuration is read from, and the configuration.
    pub fn settings(&self) -> Result<(PathBuf, Option<PathBuf>, HekiConfig), ProjectError> {
        let root = self.root();
        let config_file = self.config_file_at(&root);
        let cfg = match (&config_file, self.config_text) {
            (Some(path), Some(text)) => ConfigLayout::of(path).parse(path, text, &root)?,
            (Some(path), None) => HekiConfig::load_from_file(path, &root)?,
            (None, _) => HekiConfig::default(),
        };
        Ok((root, config_file, cfg))
    }
}

/// Configuration and knowledge bases of a project root.
pub struct ProjectEnv<C = Catalogs> {
    pub root: PathBuf,
    /// The file `cfg` was read from (`--config`, or the first configuration file at the root).
    pub config_file: Option<PathBuf>,
    pub cfg: HekiConfig,
    pub runtime: RuntimeProfile,
    pub layout: ModuleLayout,
    /// The Python environment library types are read from, chosen once per load so that
    /// `heki check`, the cache key and the language server see the same one.
    pub python: Selection,
    pub catalogs: C,
}

pub struct Catalogs {
    pub kb: EffectiveEcosystemKb,
    pub soundness_kb: EffectiveSoundnessKb,
}

impl std::ops::Deref for ProjectEnv {
    type Target = Catalogs;
    fn deref(&self) -> &Catalogs {
        &self.catalogs
    }
}

/// Inputs to catalog materialization apart from the embedded data and target runtime.
#[derive(Debug)]
pub struct CatalogInputs {
    overrides: Vec<EcosystemPatch>,
    pytest: heki_kb::PytestSetup,
}

impl CatalogInputs {
    fn new(root: &Path, cfg: &HekiConfig) -> Result<Self, ProjectError> {
        let overrides = cfg
            .ecosystem
            .iter()
            .map(EcosystemPatch::try_from)
            .collect::<Result<_, _>>()?;
        let pytest = heki_kb::PytestSetup {
            declared: cfg
                .declared
                .iter()
                .flat_map(heki_env::Declared::distributions)
                .cloned()
                .collect(),
            discovery_open: heki_env::pytest_discovery_open(root),
            skips_imported_tests: heki_env::pytest_skips_imported_tests(root),
        };
        Ok(Self { overrides, pytest })
    }

    fn ecosystem(&self) -> Result<EffectiveEcosystemKb, ProjectError> {
        Ok(EffectiveEcosystemKb::load_builtin(&self.overrides)?.with_pytest(&self.pytest))
    }
}

impl<C> ProjectEnv<C> {
    fn with_catalogs<D>(self, catalogs: D) -> ProjectEnv<D> {
        ProjectEnv {
            root: self.root,
            config_file: self.config_file,
            cfg: self.cfg,
            runtime: self.runtime,
            layout: self.layout,
            python: self.python,
            catalogs,
        }
    }
}

impl ProjectEnv<CatalogInputs> {
    fn read(opts: &ProjectOptions<'_>) -> Result<Self, ProjectError> {
        let (root, config_file, cfg) = opts.settings()?;
        let removed = crate::unmatched::old_forms(&cfg);
        if !removed.is_empty() {
            let problem = crate::unmatched::removed_forms(removed, &root, config_file.as_deref());
            return Err(ProjectError::RemovedForms(Box::new(problem)));
        }
        let cfg = HekiConfig {
            test_files: heki_env::TestFiles::read(&root),
            ..cfg
        };
        let runtime = match opts.target_version.or(cfg.target_version.as_deref()) {
            Some(t) => PythonVersion::parse_tag(t)
                .map(RuntimeProfile::from)
                .ok_or_else(|| ProjectError::TargetVersion(t.to_owned()))?,
            None => cfg.runtime_profile(),
        };
        let catalog_inputs = CatalogInputs::new(&root, &cfg)?;
        let python =
            environment::select(&root, &cfg.library_types, opts.python, &Process::current())
                .map_err(ProjectError::Environment)?;
        let removed = opts.removed;
        let layout = ModuleLayout::detect_without(&root, &cfg, &|p| {
            removed.is_some_and(|r| r.contains(&display_path(p)))
        });
        Ok(Self {
            root,
            config_file,
            cfg,
            runtime,
            catalogs: catalog_inputs,
            layout,
            python,
        })
    }

    /// The catalogs, the ecosystem catalog with the rows of the selected environment.
    fn catalogs(&self) -> Result<Catalogs, ProjectError> {
        let mut kb = self.catalogs.ecosystem()?;
        if let Selection::Found(environment) = &self.python {
            let store = EnvironmentStore::new(environment.clone(), &kb);
            kb.environment = Some(std::sync::Arc::new(store));
        }
        Ok(Catalogs {
            kb,
            soundness_kb: EffectiveSoundnessKb::load_builtin(self.runtime.python_version)?,
        })
    }
}

impl ProjectEnv {
    pub fn load(opts: &ProjectOptions<'_>) -> Result<Self, ProjectError> {
        let env = ProjectEnv::read(opts)?;
        let catalogs = env.catalogs()?;
        Ok(env.with_catalogs(catalogs))
    }

    /// The project's ecosystem overrides and pytest setup applied to the built-in catalog.
    pub fn catalog(root: &Path, cfg: &HekiConfig) -> Result<EffectiveEcosystemKb, ProjectError> {
        CatalogInputs::new(root, cfg)?.ecosystem()
    }
}

/// A file that could not be read or parsed. One that does not parse or decode is a report of
/// its own ([`Self::diagnostic`]); the others fail the run (the CLI exits with 2 after its
/// report).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileError {
    /// Keyed like [`ParsedFile::path`].
    pub path: PathBuf,
    /// The 1-based line and column of a syntax error.
    pub position: Option<(u32, u32)>,
    /// The byte span of a syntax error.
    pub span: Option<Span>,
    pub message: String,
    pub kind: FileErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileErrorKind {
    Syntax,
    Unreadable,
    /// The bytes of the file are not text in its declared encoding.
    Undecodable,
    /// The file changed on disk while `--fix` was fixing it: its fixes were not written.
    ChangedWhileFixing,
}

impl FileErrorKind {
    /// A file that does not parse or decode: heki cannot analyze it, and no setting of the
    /// machine changes that, so it is a report of its own ([`FileError::diagnostic`]), and
    /// `heki init` may exclude it. An unreadable file may be readable on the next run: the run
    /// failed there.
    pub fn is_report(self) -> bool {
        matches!(self, Self::Syntax | Self::Undecodable)
    }
}

impl FileError {
    /// A read error of the file at `path`: bytes that are not text in the file's encoding
    /// (`InvalidData`) make it undecodable, any other error leaves it unreadable.
    pub fn unreadable(path: &Path, cause: &std::io::Error) -> Self {
        let kind = if cause.kind() == std::io::ErrorKind::InvalidData {
            FileErrorKind::Undecodable
        } else {
            FileErrorKind::Unreadable
        };
        Self {
            path: display_path(path),
            position: None,
            span: None,
            message: cause.to_string(),
            kind,
        }
    }

    /// The first of the syntax errors `errs` of `source`, the text of the file at `path`.
    pub fn syntax(path: &Path, source: &str, errs: &[heki_ast::ParseError]) -> Self {
        let first = &errs[0];
        Self {
            path: display_path(path),
            position: Some(LineIndex::from_source(source).line_col(first.span.start)),
            span: Some(first.span),
            message: format!("syntax error: {} ({} error(s))", first.message, errs.len()),
            kind: FileErrorKind::Syntax,
        }
    }

    /// The file at `path` changed on disk while `--fix` was fixing it.
    pub fn changed_while_fixing(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            position: None,
            span: None,
            message: "changed on disk while heki was fixing it; its fixes were not written"
                .to_owned(),
            kind: FileErrorKind::ChangedWhileFixing,
        }
    }

    /// The report of a file that does not parse or decode: an exact error of no rule
    /// ([`heki_env::problem::INVALID_SYNTAX`]), at the first syntax error, or at the start of a
    /// file that is not text in its encoding, as Python sees both. A Ratchet baseline records it
    /// by the file, so data kept broken on purpose can be recorded and a module that breaks
    /// later is a new report. `None` for a file that cannot be read or changed while fixing:
    /// the run failed there.
    pub fn diagnostic(&self) -> Option<Diagnostic> {
        let help = match self.kind {
            FileErrorKind::Syntax => {
                "fix the syntax error, or exclude the file with `extend-exclude`"
            }
            // Saved as UTF-8, a file still decodes as its encoding declaration says.
            FileErrorKind::Undecodable => {
                "save the file as UTF-8 text and change or remove an encoding declaration (`# -*- coding: ... -*-`) that names another encoding, or exclude the file with `extend-exclude`"
            }
            FileErrorKind::Unreadable | FileErrorKind::ChangedWhileFixing => return None,
        };
        let message = match self.kind {
            FileErrorKind::Undecodable => {
                format!("the file is not text in its encoding: {}", self.message)
            }
            _ => self.message.clone(),
        };
        let (line, column) = self.position.unwrap_or((1, 1));
        let name = heki_env::problem::INVALID_SYNTAX;
        Some(Diagnostic {
            path: self.path.clone(),
            line,
            column,
            span: self.span.unwrap_or(Span { start: 0, end: 0 }),
            qualname: String::new(),
            rule_code: name.to_owned(),
            rule_slug: name.to_owned(),
            target: Default::default(),
            severity: Severity::Error,
            certainty: Certainty::Exact,
            consequence: None,
            message: message.into(),
            help: Some(help.into()),
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        })
    }

    /// `path:line:col: message` (`path: message` without a position), with the path written as
    /// `path_text` (the caller's choice: `heki check` writes it relative to the working directory).
    pub fn report(&self, path_text: &str) -> String {
        let at = self
            .position
            .map_or_else(String::new, |(line, col)| format!(":{line}:{col}"));
        format!("{path_text}{at}: {}", self.message)
    }
}

impl Explain for FileError {
    fn explain(&self) -> Problem {
        let message = match self.kind {
            FileErrorKind::Unreadable | FileErrorKind::Undecodable => {
                format!("cannot read the file: {}", self.message)
            }
            _ => self.message.clone(),
        };
        let problem = Problem::new(message);
        let problem = match self.position {
            Some((line, column)) => problem.at(&self.path, line, column),
            None => problem.at_file(&self.path),
        };
        match self.kind {
            FileErrorKind::Syntax => problem
                .help("fix the syntax error, or exclude the file with `extend-exclude`")
                .docs(Docs::CheckedFiles),
            FileErrorKind::Unreadable | FileErrorKind::Undecodable => problem
                .help("make the file readable UTF-8 text, or exclude it with `extend-exclude`")
                .docs(Docs::CheckedFiles),
            FileErrorKind::ChangedWhileFixing => problem
                .help("run `heki check --fix` again")
                .docs(Docs::Fixes),
        }
    }
}

impl std::error::Error for FileError {}

/// With the path as reports write it ([`heki_diagnostics::path_text`]).
impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.report(&heki_diagnostics::path_text(&self.path)))
    }
}

/// The sources a run discovered and the data it holds for each.
pub struct Project<T = ParsedModule, C = Catalogs> {
    pub env: ProjectEnv<C>,
    /// The paths discovery walked ([`ProjectOptions::paths`]).
    pub paths: Vec<PathBuf>,
    pub files: Vec<ProjectFile<T>>,
    pub errors: Vec<FileError>,
    /// The files of `errors` that heki could not read or parse: modules it knows nothing about.
    pub unread: Vec<UnreadModule>,
    /// [`data_directories`], once [`Self::note_data_directories`] looked for them.
    pub data_directories: BTreeMap<String, ModuleFound>,
    // A later parse error must interleave with read errors in discovery order. Display paths
    // lose a leading "./", so sorting those paths would change the CLI's error order.
    error_order: FxHashMap<PathBuf, usize>,
}

/// Decoded sources and their settings. Analysis materializes the catalog inputs on a miss.
pub type ProjectSources<C = CatalogInputs> = Project<(), C>;

impl ProjectSources {
    /// Discover and decode the inputs once, before deciding whether they need analysis.
    pub fn read(opts: &ProjectOptions<'_>) -> Result<Self, ProjectError> {
        let env = ProjectEnv::read(opts)?;
        let exclude = exclude_set(&env.cfg)?;
        let paths = opts.paths.to_vec();
        let mut found = discovered_files(&paths, &env.root, &exclude)?;
        if let Some(removed) = opts.removed {
            found.retain(|f| !removed.contains(&display_path(&f.path)));
        }
        // An open document that is not on the disk yet belongs to the project as it will once
        // saved (`discovers`); its text is in `overrides`.
        if let Some(overrides) = opts.overrides {
            let unsaved = overrides.keys().filter(|p| {
                !p.exists() && paths.iter().any(|d| discovers(d, &env.root, &exclude, p))
            });
            found.extend(unsaved.map(|p| DiscoveredFile {
                path: p.clone(),
                rel: rel_posix(p, &env.root),
            }));
            found.sort_by(|a, b| a.path.cmp(&b.path));
        }
        let results: Vec<Result<ProjectFile<()>, FileError>> = par::each(found, |f| {
            let path = f.path;
            let source = match opts.overrides.and_then(|o| o.get(&display_path(&path))) {
                Some(text) => Ok(text.clone()),
                None => heki_ast::read_source(&path).map_err(|e| FileError::unreadable(&path, &e)),
            };
            source.map(|source| {
                ProjectFile::new(&path, f.rel, source, &env.layout, &env.cfg.test_files)
            })
        });
        let error_order = if results.iter().any(Result::is_err) {
            results
                .iter()
                .enumerate()
                .map(|(i, result)| {
                    let path = match result {
                        Ok(f) => &f.path,
                        Err(e) => &e.path,
                    };
                    (path.clone(), i)
                })
                .collect()
        } else {
            FxHashMap::default()
        };
        let mut files = Vec::new();
        let mut errors = Vec::new();
        let mut unread = Vec::new();
        for result in results {
            match result {
                Ok(file) => files.push(file),
                Err(e) => {
                    unread.push(unread_module(&e.path, &env.root, &env.layout));
                    errors.push(e);
                }
            }
        }
        Ok(Self {
            env,
            paths,
            files,
            errors,
            unread,
            data_directories: BTreeMap::new(),
            error_order,
        })
    }

    /// Look for the directories [`data_directories`] tells, for the rules `selection` runs
    /// comparing with `snapshot`.
    pub fn note_data_directories(
        &mut self,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
    ) {
        let files = (self.files.iter()).map(|f| (f.module_name.as_str(), f.path.as_path()));
        let unread = (self.unread.iter()).map(|m| (m.module_name.as_str(), m.path.as_path()));
        let files = files.chain(unread);
        self.data_directories =
            data_directories(&self.env.root, selection, snapshot, files, &|_| false);
    }

    /// The project's configuration with its catalogs, as [`Self::parse`] gives the project it
    /// parses, without parsing a file.
    pub fn env_with_catalogs(&self) -> Result<ProjectEnv, ProjectError> {
        let env = &self.env;
        Ok(ProjectEnv {
            root: env.root.clone(),
            config_file: env.config_file.clone(),
            cfg: env.cfg.clone(),
            runtime: env.runtime,
            layout: env.layout.clone(),
            python: env.python.clone(),
            catalogs: env.catalogs()?,
        })
    }

    /// Parse the captured text, including when a file on disk has since changed.
    pub fn parse(self) -> Result<Project, ProjectError> {
        let catalogs = self.env.catalogs()?;
        let runtime = self.env.runtime;
        let mut syntax = Vec::new();
        let mut project = self.with_catalogs(catalogs).map_files(|files| {
            let parsed = par::each(files, |f| f.parse(runtime));
            parsed
                .into_iter()
                .filter_map(|result| match result {
                    Ok(file) => Some(file),
                    Err(error) => {
                        syntax.push(error);
                        None
                    }
                })
                .collect()
        });
        project.add_errors(syntax);
        Ok(project)
    }

    /// Restore the syntax errors of these exact inputs. Decoding and read errors came from disk.
    pub fn restore_syntax_errors(&mut self, syntax: &[FileError]) {
        if !syntax.is_empty() {
            let failed: FxHashSet<&Path> = syntax.iter().map(|e| e.path.as_path()).collect();
            self.files.retain(|f| !failed.contains(f.path.as_path()));
        }
        self.add_errors(syntax.to_vec());
    }
}

impl<T, C> Project<T, C> {
    fn with_catalogs<D>(self, catalogs: D) -> Project<T, D> {
        Project {
            env: self.env.with_catalogs(catalogs),
            files: self.files,
            paths: self.paths,
            errors: self.errors,
            unread: self.unread,
            data_directories: self.data_directories,
            error_order: self.error_order,
        }
    }

    /// Only configuration, paths and source text are needed once the findings are known.
    pub fn without_catalogs(self) -> Project<T, ()> {
        self.with_catalogs(())
    }

    fn map_files<U>(
        self,
        map: impl FnOnce(Vec<ProjectFile<T>>) -> Vec<ProjectFile<U>>,
    ) -> Project<U, C> {
        Project {
            env: self.env,
            paths: self.paths,
            files: map(self.files),
            errors: self.errors,
            unread: self.unread,
            data_directories: self.data_directories,
            error_order: self.error_order,
        }
    }

    fn add_errors(&mut self, errors: Vec<FileError>) {
        let order = std::mem::take(&mut self.error_order);
        if !errors.is_empty() {
            self.errors.extend(errors);
            if !order.is_empty() {
                self.errors
                    .sort_by_key(|e| order.get(&e.path).copied().unwrap_or(usize::MAX));
            }
            self.unread = self
                .errors
                .iter()
                .map(|e| unread_module(&e.path, &self.env.root, &self.env.layout))
                .collect();
        }
    }

    /// The path a Ratchet baseline keys a report by ([`baseline_key`]): project-relative, for
    /// the reports of the files that do not parse or decode too ([`FileError::diagnostic`]).
    pub fn baseline_key(&self) -> impl Fn(&Path) -> String + '_ {
        let files = baseline_key(&self.files);
        let unparsed: FxHashMap<&Path, String> = (self.errors.iter())
            .map(|e| (e.path.as_path(), rel_posix(&e.path, &self.env.root)))
            .collect();
        move |p: &Path| unparsed.get(p).cloned().unwrap_or_else(|| files(p))
    }

    /// What the run covers ([`RunScope`]).
    pub fn scope(&self) -> RunScope<'_> {
        let files = (self.files.iter()).map(|f| (f.rel.as_str(), f.module_name.as_str()));
        RunScope::new(&self.env.root, &self.paths, files)
    }
}

/// What a run covers: the project root, the paths the run was given, and the analyzed files as
/// project-relative path and module. It decides which baseline entries and summary snapshot
/// records the run alone judges, for `heki check` ([`Project::scope`]) and a watch alike.
pub struct RunScope<'a> {
    root: &'a Path,
    paths: &'a [PathBuf],
    files: Vec<(&'a str, &'a str)>,
}

impl<'a> RunScope<'a> {
    pub fn new(
        root: &'a Path,
        paths: &'a [PathBuf],
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        Self {
            root,
            paths,
            files: files.into_iter().collect(),
        }
    }

    /// The project-relative paths of the analyzed files, the files a run checked.
    pub fn checked(&self) -> FxHashSet<&'a str> {
        self.files.iter().map(|(rel, _)| *rel).collect()
    }

    /// Whether the file at a project-relative path (one that exists or not) is in what the
    /// paths of the run cover: below one of its directories, or one of its files. A run over
    /// part of the project says nothing about the other files.
    pub fn covered(&self) -> impl Fn(&str) -> bool + 'a {
        let root = self.root;
        let mut whole = false;
        // A file outside the root is keyed by the path as the run was given it ([`rel_posix`]):
        // each walked path takes the form of the keys of the files below it.
        let mut dirs: Vec<String> = Vec::new();
        let resolved = (self.paths.iter()).filter_map(|path| Some((path, canonical(path).ok()?)));
        for (path, resolved) in resolved {
            if root.starts_with(&resolved) {
                whole = true;
            } else {
                dirs.push(relative_path(path, &resolved, root));
            }
        }
        move |rel| {
            whole
                || dirs.iter().any(|dir| {
                    !dir.is_empty()
                        && rel
                            .strip_prefix(dir.as_str())
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
        }
    }

    /// The analyzed files a baseline entry or report is about: the file of a key, and for a
    /// group key, which is of no one file, the files of the modules its target lists. Also
    /// whether every module of the group is one of them: one that is not is deleted, or left
    /// out of a run over part of the project.
    pub fn entry_files<'k>(&self, key: &'k BaselineKey) -> (Vec<&'k str>, bool)
    where
        'a: 'k,
    {
        if !key.is_group() {
            return (vec![key.path.as_str()], true);
        }
        let members = key.members();
        let listed: Vec<_> = (self.files.iter())
            .filter(|(_, module)| members.contains(module))
            .collect();
        let found: FxHashSet<&str> = listed.iter().map(|(_, module)| *module).collect();
        let files = listed.into_iter().map(|(rel, _)| *rel).collect();
        (files, found.len() == members.len())
    }

    /// Whether the run alone decides what a file keeps per module (a baseline group's member, a
    /// summary snapshot record): the run covers every analyzed file of `module`, and there is
    /// one. A module that is no analyzed file is deleted, or left out of a run over part of the
    /// project: only a run over the whole project decides it.
    pub fn covers_module(&self) -> impl Fn(&str) -> bool + 'a {
        let covered = self.covered();
        let whole = covered("");
        let mut files_of: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for &(rel, module) in &self.files {
            files_of.entry(module).or_default().push(rel);
        }
        move |module| {
            let files = files_of.get(module).map_or(&[][..], Vec::as_slice);
            (whole || !files.is_empty()) && files.iter().copied().all(&covered)
        }
    }

    /// Whether the run covers every file of the entry `key`: it alone decides the entry. A
    /// group, which is of no one file, is decided module by module ([`Self::covers_module`]).
    pub fn covers_entry(&self) -> impl Fn(&BaselineKey) -> bool + 'a {
        let covered = self.covered();
        let covers_module = self.covers_module();
        move |key| {
            if key.is_group() {
                key.members().into_iter().all(&covers_module)
            } else {
                covered(&key.path)
            }
        }
    }
}

impl Project {
    pub fn load(opts: &ProjectOptions<'_>) -> Result<Self, ProjectError> {
        Project::read(opts)?.parse()
    }

    /// Split off the analysis payloads when only the source text is needed for reporting.
    pub fn into_sources(self) -> (ProjectSources<()>, Vec<ParsedModule>) {
        let (sources, parsed) = self.split_parses();
        (sources.without_catalogs(), parsed)
    }

    /// The project without its files' parses, and the parses in file order: a caller can drop
    /// each parse once it is done with it.
    pub fn split_parses(self) -> (ProjectSources<Catalogs>, Vec<ParsedModule>) {
        let mut parsed = Vec::with_capacity(self.files.len());
        let sources = self.map_files(|files| {
            files
                .into_iter()
                .map(|f| f.map_analysis(|data| parsed.push(data)))
                .collect()
        });
        (sources, parsed)
    }

    /// Distinct runtime imports whose possible targets a partial-project check must look up:
    /// the import statements of each file, and the by-name imports of `index`
    /// ([`imported_by_name`]) when it holds the import facts ([`OptInFacts::imports`]).
    pub fn import_candidates(&self, index: &ProjectIndex) -> Vec<[Option<String>; 2]> {
        let files = (self.files.iter()).map(|file| (file.path.as_path(), imported_modules(file)));
        import_candidates_of(files, index)
    }

    pub fn inputs(&self) -> Vec<ModuleInput<'_>> {
        self.files.iter().map(ParsedFile::input).collect()
    }

    pub fn units(&self) -> Vec<ModuleUnit<'_>> {
        self.files.iter().map(ParsedFile::unit).collect()
    }

    /// Analyze the files with `cfg` from now on, as `heki check` would with that configuration
    /// in the same file: its catalog is rebuilt from its `[[ecosystem]]` entries. Returns the
    /// configuration it replaces. `src`, `target-version` and the pytest settings must stay as
    /// they were: the module names, the parse and which files are test modules
    /// ([`ParsedFile::test_module`]) follow them.
    pub fn set_config(&mut self, cfg: HekiConfig) -> Result<HekiConfig, ProjectError> {
        debug_assert!(
            cfg.src == self.env.cfg.src
                && cfg.target_version == self.env.cfg.target_version
                && cfg.test_files == self.env.cfg.test_files,
            "the module names, the parse and the test modules follow `src`, `target-version` and the pytest settings"
        );
        self.env.catalogs.kb = ProjectEnv::catalog(&self.env.root, &cfg)?;
        Ok(std::mem::replace(&mut self.env.cfg, cfg))
    }

    /// The project with `src` set to `roots`, its files named as `heki check` names them under
    /// that setting. Each file is parsed again: a module's name decides what its relative imports
    /// name. A file that parsed parses again, as its text is the same.
    pub fn with_src(self, roots: Vec<String>) -> Project {
        let runtime = self.env.runtime;
        let (mut sources, parses) = self.split_parses();
        drop(parses);
        sources.env.cfg.src = Some(roots);
        sources.env.layout = ModuleLayout::detect(&sources.env.root, &sources.env.cfg);
        let env = &sources.env;
        let renamed: Vec<ProjectFile<()>> = (std::mem::take(&mut sources.files).into_iter())
            .map(|f| ProjectFile::new(&f.path, f.rel, f.source, &env.layout, &env.cfg.test_files))
            .collect();
        sources.unread = (sources.errors.iter())
            .map(|e| unread_module(&e.path, &env.root, &env.layout))
            .collect();
        let mut syntax = Vec::new();
        let project = sources.map_files(|_| {
            (par::each(renamed, |f| f.parse(runtime)).into_iter())
                .filter_map(|parsed| parsed.map_err(|e| syntax.push(e)).ok())
                .collect()
        });
        debug_assert!(syntax.is_empty(), "a file that parsed parses again");
        project
    }

    /// The declarations of the project's files under its catalog: they stay those of the
    /// project while its files and catalog do ([`Self::index_declared`]).
    pub fn declarations(&self) -> ProjectDeclarations {
        project_declarations(&self.inputs(), &self.unread, &self.env.kb)
            .with_data_directories(self.data_directories.clone())
    }

    /// [`Self::declarations`], with what their pass 1 holds besides the completed ones
    /// ([`ProjectDeclarations::take_pass1`]).
    pub fn declarations_keeping_pass1(&self) -> ProjectDeclarations {
        heki_effect::project_declarations_keeping_pass1(&self.inputs(), &self.unread, &self.env.kb)
            .with_data_directories(self.data_directories.clone())
    }

    /// The index of the project's files with `facts`.
    pub fn index(&self, facts: IndexFacts) -> ProjectIndex {
        self.index_declared(facts, &self.declarations())
    }

    /// [`Self::index`] against `declarations`, made by [`Self::declarations`] of these files:
    /// under another catalog than the project's now, it makes its own.
    pub fn index_declared(
        &self,
        facts: IndexFacts,
        declarations: &ProjectDeclarations,
    ) -> ProjectIndex {
        if !declarations.made_under(&self.env.kb) {
            return self.index(facts);
        }
        analyze_declared_project(
            &self.inputs(),
            declarations,
            &self.env.kb,
            Some(&self.env.soundness_kb),
            facts.contracts,
            facts.typed_writes,
            facts.opt_in,
        )
    }
}

/// [`Project::import_candidates`] of the files `imported` lists, each with the modules its import
/// statements may load ([`imported_modules`]).
pub fn import_candidates_of<'f, I>(
    imported: impl IntoIterator<Item = (&'f Path, I)>,
    index: &ProjectIndex,
) -> Vec<[Option<String>; 2]>
where
    I: IntoIterator<Item = [Option<String>; 2]>,
{
    let by_name = |path: &Path| {
        (index.files.get(path))
            .and_then(heki_effect::FileSummary::imports)
            .into_iter()
            .flat_map(imported_by_name)
    };
    imported
        .into_iter()
        .flat_map(|(path, modules)| modules.into_iter().chain(by_name(path)))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Which facts an index holds besides those the selected rules read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facts {
    /// None: `heki check` and its `--watch` engine.
    Check,
    /// Also what `heki inspect` shows ([`crate::inspect_facts`]): `heki inspect` and the language
    /// server.
    Inspect,
    /// Also what `heki recommend` reads ([`crate::recommend_facts`]).
    Recommend,
    /// Also the import facts ([`crate::import_facts`]): `heki inspect --imports`, and a `heki
    /// check` that leaves files out, whose by-name imports may load them
    /// ([`Project::import_candidates`]).
    Imports,
    /// Also every access a contract could name, and the typed writes each function reaches
    /// through its callees ([`crate::contracts::observing_contracts`]): `heki inspect
    /// --project`.
    Project,
}

/// What an index is built with: the contracts its summaries depend on, whether typed writes
/// propagate, and the opt-in facts it extracts.
pub struct IndexFacts {
    pub contracts: Option<Arc<dyn Contracts>>,
    pub typed_writes: TypedWrites,
    pub opt_in: OptInFacts,
}

impl IndexFacts {
    /// The facts the rules `selection` runs on `config`, comparing with `snapshot`, read, with
    /// `facts`.
    pub fn of(
        facts: Facts,
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
    ) -> Result<Self, RuleConfigError> {
        let mut opt_in = match facts {
            Facts::Check => crate::opt_in_facts(selection),
            Facts::Inspect => crate::inspect_facts(selection),
            Facts::Recommend => crate::recommend_facts(selection),
            Facts::Imports => crate::import_facts(selection),
            Facts::Project => crate::opt_in_facts(selection),
        };
        // The calls an effect boundary reporting what it cannot judge names (`EFF201`).
        opt_in.blind_spots |= selection.is_enabled("EFF201")
            && config
                .effect_boundaries
                .iter()
                .any(|b| b.unresolved.as_deref() == Some("report"));
        // A scope can supply a method's receiver even when the boundary skips unknown calls.
        opt_in.parameter_methods =
            selection.is_enabled("EFF201") && !config.effect_boundaries.is_empty();
        // `IMP201` and `IMP202` read the import facts of every file once a contract is declared.
        // `IMP107` reads them for the modules the snapshot records and the project lacks.
        opt_in.imports |= crate::judges_imports(config, selection)
            || crate::snapshot::compares_interface(selection, snapshot);
        // A `write-owners` or `read-owners` contract naming a lock reads the locks held at writes/calls.
        opt_in.guards_writes |= crate::mut_rules::guards_writes(config, selection);
        opt_in.guarded |= opt_in.guards_writes || crate::mut_rules::guards_reads(config, selection);
        // Contracts, effect boundaries, and recommend judge class-statement code in its class.
        opt_in.class_owners |= matches!(facts, Facts::Recommend)
            || crate::declares_ownership(config)
            || !config.call_owners.is_empty()
            || crate::eff_rules::judges_effect_boundaries(config, selection);

        // The census of `heki recommend` reads the writes private helpers hand their callers.
        let typed_writes = match facts {
            Facts::Recommend | Facts::Project => TypedWrites::Propagated,
            _ => crate::typed_writes(config, selection),
        };
        let contracts = match facts {
            Facts::Project => Some(crate::contracts::observing_contracts(config, kb)?),
            _ => crate::summary_contracts(config, kb)?,
        };
        Ok(Self {
            contracts,
            typed_writes,
            opt_in,
        })
    }

    /// Every fact, with no contract: what a summary snapshot records (`MUT103`; its entries
    /// leave the writes to the output out).
    pub fn snapshot() -> Self {
        Self {
            contracts: None,
            typed_writes: TypedWrites::Propagated,
            opt_in: OptInFacts::ALL,
        }
    }
}

/// A loaded project with the analysis `heki check` runs on it: the rule selection, the saved
/// summary snapshot `MUT103` compares with, and the index built with the configuration's
/// contracts and the selection's typed-write mode.
pub struct Indexed {
    pub project: Project,
    pub selection: RuleSelection,
    pub snapshot: Option<SummarySnapshot>,
    pub index: ProjectIndex,
    /// The declarations of `index` ([`ProjectIndex::project_decls`]), built once with it. Code
    /// that puts an index of other files in `index` puts their declarations here (`heki
    /// recommend`'s trial of edited files).
    pub decls: Arc<ProjectDecls>,
    /// Where the rules mark the allowance entries that allow an access, when a contract judges
    /// its allowances (`unused-allowances`).
    pub allowance_uses: Option<AllowanceUses>,
    /// What a run keeps of the analysis besides the index for later runs
    /// ([`Self::build_kept`]).
    pub kept: Option<KeptState>,
}

/// What [`Indexed::build_kept`] keeps besides the index: the judgments over the whole index the
/// checks share.
pub struct KeptState {
    /// The judgments the checks of this index share, kept past them.
    pub shared: crate::ProjectShared,
    /// Pass 1 of the declarations where it is not the projection of the completed ones
    /// ([`ProjectDeclarations::take_pass1`]).
    pub pass1: Vec<(String, Arc<heki_effect::resolver::ModuleDecls>)>,
    /// The indexes both passes of the declarations derive from their modules
    /// ([`ProjectDeclarations::take_derived`]).
    pub derived: Option<heki_effect::resolver::DerivedPasses>,
}

impl Indexed {
    /// Index `project` for the rules `selection` runs, with `facts`.
    pub fn build(
        project: Project,
        selection: RuleSelection,
        snapshot: Option<SummarySnapshot>,
        facts: Facts,
    ) -> Result<Self, RuleConfigError> {
        let declarations = project.declarations();
        Self::build_declared(project, selection, snapshot, facts, &declarations)
    }

    /// [`Self::build`] against `declarations`, made by [`Project::declarations`] of the
    /// project's files under its catalog.
    pub fn build_declared(
        project: Project,
        selection: RuleSelection,
        snapshot: Option<SummarySnapshot>,
        facts: Facts,
        declarations: &ProjectDeclarations,
    ) -> Result<Self, RuleConfigError> {
        let env = &project.env;
        let facts = IndexFacts::of(facts, &env.cfg, &env.kb, &selection, snapshot.as_ref())?;
        let index = project.index_declared(facts, declarations);
        // Declarations made under another catalog are not those of the index
        // ([`Project::index_declared`]).
        let decls = if declarations.made_under(&env.kb) {
            Arc::clone(declarations.decls())
        } else {
            Arc::new(index.project_decls())
        };
        let allowance_uses = AllowanceUses::of(&env.cfg, &selection);
        Ok(Self {
            project,
            selection,
            snapshot,
            index,
            decls,
            allowance_uses,
            kept: None,
        })
    }

    /// [`Self::build`] for a run that keeps its analysis for later runs (`heki check` writing
    /// its cache): the checks share one kept judgment of the whole index, and each allowance
    /// mark notes the judgment that made it. The summaries and declarations are those of
    /// [`Self::build`]: what a summary read of the declarations is not recorded. What the
    /// checks report is the same.
    pub fn build_kept(
        project: Project,
        selection: RuleSelection,
        snapshot: Option<SummarySnapshot>,
        facts: Facts,
    ) -> Result<Self, RuleConfigError> {
        let mut declarations = project.declarations_keeping_pass1();
        let pass1 = declarations.take_pass1();
        let derived = declarations.take_derived();
        let built = Self::build_declared(project, selection, snapshot, facts, &declarations)?;
        Ok(Self {
            allowance_uses: built.allowance_uses.map(AllowanceUses::attributed),
            kept: Some(KeptState {
                shared: crate::ProjectShared::default(),
                pass1,
                derived,
            }),
            ..built
        })
    }

    /// What the checks of this index run.
    pub fn rules_run(&self) -> RulesRun<'_> {
        RulesRun {
            selection: &self.selection,
            snapshot: self.snapshot.is_some(),
            lint: &self.project.env.cfg.lint,
        }
    }

    /// The diagnostics of every enabled rule in the project's files, after inline suppressions
    /// and with the reports on suppression comments the configuration asks for, without the
    /// heuristic reports the selection withholds, and those.
    pub fn diagnose(&self) -> Result<(Vec<Diagnostic>, Vec<Diagnostic>), RuleConfigError> {
        self.diagnose_units(&self.project.units(), false)
    }

    /// [`Self::diagnose`], and the reports of the selected rules that inline suppressions hid
    /// (not the heuristic reports the selection withholds), each with the suppression that hid
    /// it, from the same analysis.
    pub fn diagnose_recording_hidden(&self) -> Result<Diagnosed, RuleConfigError> {
        let units = self.project.units();
        let mut diags = self.reports(&units, false)?;
        let mut hidden = Vec::new();
        self.retain_unsuppressed_in(&units, &mut diags, Some(&mut hidden));
        hidden.retain(|h| !self.selection.withholds(&h.report));
        let withheld = self.selection.take_heuristic(&mut diags);
        Ok(Diagnosed {
            diags,
            withheld,
            hidden,
        })
    }

    /// [`Self::diagnose`] in `units` (some or all of the project's files): the rules read the
    /// other files through the index only. `open_premises`: the heuristic reports of exact
    /// claims record the premises they left open ([`CheckExtras::open_premises`]).
    pub fn diagnose_units(
        &self,
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<(Vec<Diagnostic>, Vec<Diagnostic>), RuleConfigError> {
        let mut diags = self.reports(units, open_premises)?;
        self.retain_unsuppressed_in(units, &mut diags, None);
        let withheld = self.selection.take_heuristic(&mut diags);
        Ok((diags, withheld))
    }

    /// [`Self::diagnose`], with the reports inline suppressions drop apart, as
    /// `(kept, suppressed)`.
    pub fn diagnose_with_suppressed(
        &self,
    ) -> Result<(Vec<Diagnostic>, Vec<Diagnostic>), RuleConfigError> {
        let units = self.project.units();
        let mut kept = self.reports(&units, false)?;
        let mut hidden = Vec::new();
        self.retain_unsuppressed_in(&units, &mut kept, Some(&mut hidden));
        let mut suppressed: Vec<Diagnostic> = hidden.into_iter().map(|h| h.report).collect();
        heki_diagnostics::sort_diagnostics(&mut suppressed);
        self.selection.take_heuristic(&mut kept);
        self.selection.take_heuristic(&mut suppressed);
        Ok((kept, suppressed))
    }

    /// Drop the reports on `units` that inline suppressions suppress, and add the reports on
    /// suppression comments the configuration asks for.
    fn retain_unsuppressed_in(
        &self,
        units: &[ModuleUnit<'_>],
        diags: &mut Vec<Diagnostic>,
        hidden: Option<&mut Vec<Hidden>>,
    ) {
        // The reports of a unit are on its own file.
        let checked: FxHashSet<&Path> = units.iter().map(|u| u.input.path.as_path()).collect();
        let files = self.project.files.iter();
        retain_unsuppressed_recording(
            diags,
            files.filter(|f| checked.contains(f.path.as_path())),
            &self.rules_run(),
            hidden,
        );
    }

    /// Every report of the selected rules in `units`, before inline suppressions and the
    /// heuristic reports the selection withholds.
    fn reports(
        &self,
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<Vec<Diagnostic>, RuleConfigError> {
        let env = &self.project.env;
        let uses = self.allowance_uses.as_ref();
        let shared = self.kept.as_ref().map(|kept| &kept.shared);
        self.reports_with(&env.cfg, &self.index, (uses, shared), units, open_premises)
    }

    /// [`Self::reports`] with the contracts of `cfg` over `index` (built with them), marking
    /// the allowances in `allowance_uses`, and with the judgments of `index` kept in
    /// `project_shared` when given. The declarations are [`Self::decls`]: an index of the same
    /// files under the same catalog has the same ones, whatever its contracts.
    fn reports_with(
        &self,
        cfg: &HekiConfig,
        index: &ProjectIndex,
        (allowance_uses, project_shared): (Option<&AllowanceUses>, Option<&crate::ProjectShared>),
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<Vec<Diagnostic>, RuleConfigError> {
        let env = &self.project.env;
        let sources: FxHashMap<&Path, &str> = self
            .project
            .files
            .iter()
            .map(|f| (f.path.as_path(), f.source.as_str()))
            .collect();
        let text_of = |p: &Path| sources.get(p).map(|t| (*t).to_owned());
        let texts = crate::RunTexts::new(&text_of);
        let scope = self.project.scope();
        let run_covers = scope.covered();
        let part = !run_covers("");
        let extras = CheckExtras {
            soundness_kb: &env.soundness_kb,
            snapshot: self.snapshot.as_ref(),
            covered: part.then_some(&run_covers as &(dyn Fn(&str) -> bool + Sync)),
            decls: Some(&self.decls),
            project_patches_builtins: Some(
                self.project.files.iter().any(ParsedFile::patches_builtins),
            ),
            texts: Some(&texts),
            open_premises,
            layout: ProjectLayout {
                root: &env.root,
                modules: &env.layout,
            },
            runtime: env.runtime,
            allowance_uses,
            project_shared,
            sites: None,
        };
        check_project(units, cfg, &env.kb, index, &self.selection, &extras)
    }
}

/// The path a baseline entry names for a file of `files`: relative to the project root.
pub fn baseline_key<T>(files: &[ProjectFile<T>]) -> impl Fn(&Path) -> String + '_ {
    let rel: FxHashMap<&Path, &str> = files
        .iter()
        .map(|f| (f.path.as_path(), f.rel.as_str()))
        .collect();
    move |p: &Path| {
        rel.get(p)
            .map_or_else(|| heki_diagnostics::path_text(p), |r| (*r).to_owned())
    }
}

/// For each of `diags` (reports on `files`), whether `baseline` counts it among the regressions,
/// the reports `heki check` prints with the baseline.
pub fn regressed(
    baseline: &RatchetBaseline,
    diags: &[Diagnostic],
    files: &[ParsedFile],
) -> Vec<bool> {
    let mut regressions = diags.to_vec();
    baseline.keep_regressions(&mut regressions, &baseline_key(files));
    // `keep_regressions` keeps the regressions in their order, so one pass pairs them up.
    let mut next = regressions.iter().peekable();
    diags
        .iter()
        .map(|d| next.next_if(|r| *r == d).is_some())
        .collect()
}

/// The code of a report that a suppression comment named a rule that ran and suppressed none of
/// its reports (`lint.report-unused-suppressions`).
pub const UNUSED_SUPPRESSION: &str = "unused-suppression";
/// The code of a report that a `# heki: ignore` comment names no rule
/// (`lint.require-suppression-codes`).
pub const SUPPRESSION_WITHOUT_CODE: &str = "suppression-without-code";
/// The code of a report that an inline suppression comment, heki's or another tool's, is one
/// `lint.inline-suppressions` denies where it is.
pub const INLINE_SUPPRESSION: &str = "inline-suppression";

/// Whether `code` is the code of a report on a suppression comment, which no rule makes and no
/// suppression comment hides.
pub fn is_suppression_report(code: &str) -> bool {
    on_suppression_comment(code)
}

/// Whether `code` is the code of a report on a suppression comment, which the suppressions add
/// after the rules ran ([`retain_unsuppressed`]).
fn on_suppression_comment(code: &str) -> bool {
    code == UNUSED_SUPPRESSION || code == SUPPRESSION_WITHOUT_CODE || code == INLINE_SUPPRESSION
}

/// What a check ran: what suppressions and baseline entries are judged by.
#[derive(Clone, Copy)]
pub struct RulesRun<'a> {
    pub selection: &'a RuleSelection,
    /// Whether the check compared with a summary snapshot.
    pub snapshot: bool,
    pub lint: &'a LintConfig,
}

impl RulesRun<'_> {
    /// Whether `lint.report-unused-suppressions` asks for the unused suppressions.
    pub fn unused_reported(&self) -> bool {
        self.lint.report_unused_suppressions.unwrap_or(false)
    }

    fn codes_required(&self) -> bool {
        self.lint.require_suppression_codes.unwrap_or(false)
    }

    fn inline_reported(&self) -> bool {
        self.selection.inline_policy().denies_any()
    }

    fn baseline_exact(&self) -> bool {
        self.lint.baseline_exact.unwrap_or(false)
    }

    /// Whether the check ran what reports `code` on the file at the project-relative
    /// `rel_path`: the rule ([`crate::runs_on`]), or the setting of a suppression report. A
    /// rule that did not run (a heuristic rule left off, a rule `per-file-ignores` turns off
    /// there) reported nothing that a suppression or a baseline entry could match.
    pub fn reports(&self, code: &str, rel_path: &str) -> bool {
        match code {
            UNUSED_SUPPRESSION => self.unused_reported(),
            SUPPRESSION_WITHOUT_CODE => self.codes_required(),
            INLINE_SUPPRESSION => self.inline_reported(),
            // Reported for every file the run reads, whatever the rules that run.
            heki_env::problem::INVALID_SYNTAX => true,
            _ => find_rule(code)
                .is_some_and(|r| crate::runs_on(self.selection, self.snapshot, r.code, rel_path)),
        }
    }

    /// Whether the check ran the rule of the baseline entry `key` on every one of `files`, the
    /// files of the entry ([`Project::entry_files`]).
    pub fn runs_entry_rule(&self, key: &BaselineKey, files: &[&str]) -> bool {
        files.iter().all(|f| self.reports(&key.rule_code, f))
    }

    /// Whether the check judged the baseline entry `key`: its files were checked (`checked`
    /// holds the project-relative paths) and its rule ran there. `files` are the files of the
    /// entry ([`Project::entry_files`]): every one must be checked and run the rule.
    fn judges_entry(&self, key: &BaselineKey, files: &[&str], checked: &FxHashSet<&str>) -> bool {
        files.iter().all(|f| checked.contains(f)) && self.runs_entry_rule(key, files)
    }

    /// Whether the baseline entry `key`, which `found` reports of this check matched (the
    /// heuristic reports the selection withholds among them), is reported for matching none:
    /// with `lint.report-unused-suppressions` or `lint.baseline-exact`, when the check judged
    /// it ([`Self::judges_entry`]).
    pub fn unused_entry(
        &self,
        key: &BaselineKey,
        found: u32,
        files: &[&str],
        checked: &FxHashSet<&str>,
    ) -> bool {
        (self.unused_reported() || self.baseline_exact())
            && found == 0
            && self.judges_entry(key, files, checked)
    }

    /// Whether the baseline entry `key`, which allows more than the check found, fails the run:
    /// with `lint.baseline-exact`, when the check judged it ([`Self::judges_entry`]).
    pub fn shrinking_entry_fails(
        &self,
        key: &BaselineKey,
        files: &[&str],
        checked: &FxHashSet<&str>,
    ) -> bool {
        self.baseline_exact() && self.judges_entry(key, files, checked)
    }
}

/// The result of [`Indexed::diagnose_recording_hidden`].
pub struct Diagnosed {
    /// The reports after inline suppressions ([`Indexed::diagnose`]).
    pub diags: Vec<Diagnostic>,
    /// The heuristic reports the selection withholds.
    pub withheld: Vec<Diagnostic>,
    /// The reports inline suppressions hid, in the order of the reports.
    pub hidden: Vec<Hidden>,
}

/// A report that an inline suppression hid.
pub struct Hidden {
    pub report: Diagnostic,
    pub by: HiddenBy,
}

/// What hid a report.
pub enum HiddenBy {
    /// An inline suppression, in the report's file: the first of them in the source when
    /// several do.
    Comment(Suppression),
}

/// Drop diagnostics suppressed by `# heki: ignore[...]` / `# noqa` comments of their file
/// (`files` holds every file the diagnostics are on), then add the reports on those comments
/// that `run`'s settings ask for.
pub fn retain_unsuppressed<'f>(
    diags: &mut Vec<Diagnostic>,
    files: impl IntoIterator<Item = &'f ParsedFile>,
    run: &RulesRun<'_>,
) {
    retain_unsuppressed_recording(diags, files, run, None);
}

/// [`retain_unsuppressed`], pushing each report it drops onto `hidden` with the suppression
/// that dropped it.
fn retain_unsuppressed_recording<'f>(
    diags: &mut Vec<Diagnostic>,
    files: impl IntoIterator<Item = &'f ParsedFile>,
    run: &RulesRun<'_>,
    mut hidden: Option<&mut Vec<Hidden>>,
) {
    // For each file, its suppressions and the rules each one suppressed reports of.
    let mut ignores: FxHashMap<&Path, (&ParsedFile, InlineIgnores, Vec<FxHashSet<String>>)> = files
        .into_iter()
        .map(|p| {
            let ignores = InlineIgnores::from_comments(&p.source, &p.comments, |word| {
                find_rule(word).is_some()
            });
            let suppressed = vec![FxHashSet::default(); ignores.suppressions().len()];
            (p.path.as_path(), (p, ignores, suppressed))
        })
        .collect();
    let judged = run.unused_reported() || run.codes_required() || run.inline_reported();
    // A contract report that a comment suppresses gives back the default rule's reports it took
    // the place of ([`Diagnostic::takes_report_of`]) where no comment suppresses them: a
    // suppression of the contract's rule leaves the default rule's reports as with no contract.
    // They are of one rule and line, so one comment suppresses all of them or none.
    let mut given_back = Vec::new();
    for d in diags.iter_mut() {
        let (Some(first), Some((_, ign, suppressed))) =
            (d.takes_report_of.first(), ignores.get_mut(d.path.as_path()))
        else {
            continue;
        };
        let by: Vec<usize> = ign
            .suppressing(d.line, &d.rule_code, &d.rule_slug)
            .collect();
        if by.is_empty() || ign.is_suppressed(first.line, &first.rule_code, &first.rule_slug) {
            continue;
        }
        for &i in &by {
            suppressed[i].insert(d.rule_code.clone());
        }
        let mut taken = d.takes_report_of.clone().into_iter();
        let first = taken.next().expect("a first report taken");
        given_back.extend(taken);
        if let Some(hidden) = hidden.as_deref_mut() {
            let by = HiddenBy::Comment(ign.suppressions()[by[0]].clone());
            hidden.push(Hidden {
                report: std::mem::replace(d, first),
                by,
            });
        } else {
            *d = first;
        }
    }
    if !given_back.is_empty() {
        diags.append(&mut given_back);
        heki_diagnostics::sort_diagnostics(diags);
    }
    diags.retain(|d| {
        let mut kept = true;
        // A diagnostic on a path without a checked source has no suppressions: no iteration.
        // A report on an exemption is no rule's to suppress.
        let ignoring = ignores.get_mut(d.path.as_path());
        let ignoring = ignoring.filter(|_| !is_suppression_report(&d.rule_code));
        for (_, ign, suppressed) in ignoring.into_iter() {
            for i in ign.suppressing(d.line, &d.rule_code, &d.rule_slug) {
                if judged {
                    suppressed[i].insert(d.rule_code.clone());
                }
                if kept && let Some(hidden) = hidden.as_deref_mut() {
                    hidden.push(Hidden {
                        report: d.clone(),
                        by: HiddenBy::Comment(ign.suppressions()[i].clone()),
                    });
                }
                kept = false;
            }
            // The reports a contract report took the place of are hidden with it: the comments
            // that suppress them on their line count as used.
            if let Some(taken) = d.takes_report_of.first().filter(|_| judged && !kept) {
                for i in ign.suppressing(taken.line, &taken.rule_code, &taken.rule_slug) {
                    suppressed[i].insert(taken.rule_code.clone());
                }
            }
        }
        kept
    });
    if !judged {
        return;
    }
    for (file, ign, suppressed) in ignores.values() {
        let lines = LineIndex::from_source(&file.source);
        let functions = std::cell::LazyCell::new(|| FunctionLines::of(&file.ir, &lines));
        let at = |report: SuppressionReport, s: &Suppression| {
            let qualname = functions.innermost(lines.line_col(s.span.start).0);
            report.at(&file.path, &lines, s.span, qualname)
        };
        if run.inline_reported() {
            for (report, span, qualname) in run.selection.inline_policy().reports(file, ign, &lines)
            {
                diags.push(report.at(&file.path, &lines, span, &qualname));
            }
        }
        for (s, suppressed) in ign.suppressions().iter().zip(suppressed) {
            if let Some(report) = suppression_report(file, s, suppressed, run) {
                diags.push(at(report, s));
            }
        }
    }
    heki_diagnostics::sort_diagnostics(diags);
}

/// The report on suppression `s` of `file`, which suppressed reports of the rules `suppressed`,
/// if `run`'s settings ask for one: the codes naming a rule that ran and suppressed none of its
/// reports, or a `# heki: ignore` naming no rule. A bare `# noqa` belongs to Ruff as much as to
/// heki, and a code that names no heki rule (`F401` in `# noqa: F401, EFF101`) is another
/// tool's; neither is reported.
fn suppression_report(
    file: &ParsedFile,
    s: &Suppression,
    suppressed: &FxHashSet<String>,
    run: &RulesRun<'_>,
) -> Option<SuppressionReport> {
    let (code, setting, target, message, help, fix) = if s.codes.is_empty() {
        if s.form != SuppressionForm::Heki || !run.codes_required() {
            return None;
        }
        let mut names: Vec<&str> = suppressed.iter().map(String::as_str).collect();
        names.sort_unstable();
        let help = if names.is_empty() {
            "name the rules it is for: `# heki: ignore[CODE]`".to_owned()
        } else {
            format!(
                "name the rules it suppresses here: `# heki: ignore[{}]`",
                names.join(", ")
            )
        };
        (
            SUPPRESSION_WITHOUT_CODE,
            suppression_settings::REQUIRE_CODES,
            "# heki: ignore".to_owned(),
            "`# heki: ignore` names no rule: it suppresses every rule on this line".to_owned(),
            help,
            None,
        )
    } else {
        if !run.unused_reported() {
            return None;
        }
        let unused: Vec<usize> = (0..s.codes.len())
            .filter(|&i| {
                find_rule(&s.codes[i])
                    .is_some_and(|r| run.reports(r.code, &file.rel) && !suppressed.contains(r.code))
            })
            .collect();
        let names: Vec<&str> = unused.iter().map(|&i| s.codes[i].as_str()).collect();
        let listed: Vec<String> = names.iter().map(|c| format!("`{c}`")).collect();
        let (last, others) = listed.split_last()?;
        let either = if others.is_empty() {
            last.clone()
        } else {
            format!("{} or {last}", others.join(", "))
        };
        let help = if unused.len() == s.codes.len() {
            "remove the suppression".to_owned()
        } else {
            format!("remove {} from the suppression", listed.join(", "))
        };
        (
            UNUSED_SUPPRESSION,
            suppression_settings::REPORT_UNUSED,
            names.join(", "),
            format!("No {either} report on this line to suppress"),
            help,
            Some(vec![s.without(&file.source, &unused)]),
        )
    };
    Some(SuppressionReport {
        code,
        setting,
        target,
        message,
        help,
        fix,
    })
}

/// A report on a suppression comment or an exempting decorator, which no rule makes.
pub(crate) struct SuppressionReport {
    pub(crate) code: &'static str,
    /// The setting or the key that asks for it (`require-suppression-codes`).
    pub(crate) setting: &'static str,
    pub(crate) target: String,
    pub(crate) message: String,
    pub(crate) help: String,
    pub(crate) fix: Option<Vec<heki_diagnostics::TextEdit>>,
}

impl SuppressionReport {
    /// The report at `span` of the file at `path` (whose lines are `lines`), in the function
    /// `qualname`.
    fn at(self, path: &Path, lines: &LineIndex, span: Span, qualname: &str) -> Diagnostic {
        let (line, column) = lines.line_col(span.start);
        let Self {
            code,
            setting,
            target,
            message,
            help,
            fix,
        } = self;
        Diagnostic {
            path: path.to_path_buf(),
            line,
            column,
            span,
            qualname: qualname.to_owned(),
            rule_code: code.to_owned(),
            rule_slug: setting.to_owned(),
            target: target.into(),
            severity: Severity::Error,
            certainty: Certainty::Exact,
            consequence: None,
            message: message.into(),
            help: Some(help.into()),
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        }
    }
}

/// The qualified name of the innermost function of a module at a line, from one range per
/// function built once per file. Of the functions whose lines hold a line, the one with the
/// shortest span wins; the first listed wins a tie.
pub struct FunctionLines<'f> {
    ranges: Vec<FunctionRange<'f>>,
}

struct FunctionRange<'f> {
    first: u32,
    last: u32,
    len: u32,
    name: &'f str,
}

impl<'f> FunctionLines<'f> {
    pub fn of(ir: &'f ModuleIr, lines: &LineIndex) -> Self {
        let ranges = ir
            .functions
            .iter()
            .map(|f| FunctionRange {
                first: lines.line(f.span.start),
                last: lines.line(f.span.end),
                len: f.span.end - f.span.start,
                name: heki_effect::func_qualname(f),
            })
            .collect();
        Self { ranges }
    }

    pub fn innermost(&self, line: u32) -> &'f str {
        // `min_by_key` keeps the first of equal keys.
        self.ranges
            .iter()
            .filter(|r| r.first <= line && line <= r.last)
            .min_by_key(|r| r.len)
            .map_or("<module>", |r| r.name)
    }

    /// [`Self::innermost`] of each of `lines`, in their order, found in one sweep over the
    /// lines in order: the functions that start at or above a line wait in a heap by their
    /// length, and those that end above it leave from its top. The work grows with the
    /// functions and the lines, not with their product.
    pub fn innermost_each(&self, lines: &[u32]) -> Vec<&'f str> {
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by_key(|&i| lines[i]);
        let mut starts: Vec<usize> = (0..self.ranges.len()).collect();
        starts.sort_by_key(|&r| self.ranges[r].first);
        let mut starts = starts.into_iter().peekable();
        // The shortest first, and of equal lengths the first, as `innermost` takes them.
        let mut open = std::collections::BinaryHeap::new();
        let mut out = vec!["<module>"; lines.len()];
        for i in order {
            let line = lines[i];
            while let Some(r) = starts.next_if(|&r| self.ranges[r].first <= line) {
                open.push(std::cmp::Reverse((self.ranges[r].len, r)));
            }
            while open
                .peek()
                .is_some_and(|std::cmp::Reverse((_, r))| self.ranges[*r].last < line)
            {
                open.pop();
            }
            if let Some(std::cmp::Reverse((_, r))) = open.peek() {
                out[i] = self.ranges[*r].name;
            }
        }
        out
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::without_verbatim_prefix;
    use std::path::PathBuf;

    #[test]
    fn verbatim_drive_and_unc_paths_lose_the_prefix_and_others_stay() {
        for (given, plain) in [
            (r"\\?\C:\Users\me\pkg\a.py", r"C:\Users\me\pkg\a.py"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\UNC\server\share\pkg\a.py", r"\\server\share\pkg\a.py"),
            (r"C:\Users\me\pkg\a.py", r"C:\Users\me\pkg\a.py"),
            (
                r"\\?\GLOBALROOT\Device\X\a.py",
                r"\\?\GLOBALROOT\Device\X\a.py",
            ),
        ] {
            assert_eq!(
                without_verbatim_prefix(PathBuf::from(given)),
                PathBuf::from(plain),
                "{given}"
            );
        }
    }
}

#[cfg(test)]
mod canonical_tests {
    #[test]
    fn a_missing_path_is_resolved_through_its_existing_ancestor() {
        let dir =
            std::env::temp_dir().join(format!("heki_canonical_missing_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let base = super::canonical(&dir).unwrap();
        let missing = dir.join("gen").join("tables.py");
        assert_eq!(
            super::canonical_allowing_missing(&missing).unwrap(),
            base.join("gen").join("tables.py")
        );
        assert_eq!(super::canonical_allowing_missing(&dir).unwrap(), base);
        assert!(super::canonical_allowing_missing(std::path::Path::new("")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
