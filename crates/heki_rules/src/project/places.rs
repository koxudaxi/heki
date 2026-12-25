//! Where the files of a project are: the path each is known by, and the ones a
//! [`ProjectTree`] holds that the disk does not.

use super::{
    CatalogInputs, DiscoveredFile, ExcludeSet, NestedTrees, ProjectEnv, ProjectError,
    ProjectOptions, ProjectSources, ScopeRules, canonical, canonical_or_given, display_path,
    ignore_rules, ignore_scope, is_excluded, rel_posix, relative_path,
};
use heki_effect::{ModuleLayout, ProjectTree, UnreadModule};
use heki_env::HekiConfig;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

impl<C> ProjectEnv<C> {
    /// The settings of this environment with another `layout` and `catalogs`.
    pub(super) fn with<D>(&self, layout: ModuleLayout, catalogs: D) -> ProjectEnv<D> {
        ProjectEnv {
            root: self.root.clone(),
            config_file: self.config_file.clone(),
            cfg: self.cfg.clone(),
            runtime: self.runtime,
            layout,
            python: self.python.clone(),
            catalogs,
        }
    }
}

impl ProjectSources {
    /// The project of the run `run` as `tree` has it, with the settings `cfg` as they are
    /// written: the tables that hold names stand for the packages of `tree`. The caller has read
    /// them, as their file may be a pipe, which can be read only once.
    pub fn read_in(
        tree: &ProjectTree,
        run: &ProjectSources<()>,
        cfg: HekiConfig,
    ) -> Result<Self, ProjectError> {
        let root = &run.env.root;
        let layout = ModuleLayout::detect_in(root, &cfg, tree);
        let mut env = run.env.with(layout, CatalogInputs::new(root, &cfg)?);
        env.cfg = cfg;
        let opts = ProjectOptions {
            paths: &run.paths,
            tree: Some(tree),
            ..ProjectOptions::default()
        };
        Self::discover(env, &opts)
    }
}

/// The path a file is known by: its directory resolved (symbolic links, an 8.3 short name on
/// Windows) and its own name as that directory lists it, as discovery names the files it walks.
/// What the file resolves to is taken only for the spelling of that name (its case, where the
/// file system ignores case): a document's key must not follow the file elsewhere. A symbolic
/// link resolves to another file, and on Windows a file resolved while it is being deleted is
/// found in `\$Extend\$Deleted`, so a `didClose` racing the deletion would miss the document,
/// which then stays open and keeps the deleted module in the project. A path whose directory
/// does not exist is kept as it is.
pub fn own_path(path: &Path) -> PathBuf {
    let Some((dir, name)) = path
        .parent()
        .zip(path.file_name())
        .and_then(|(parent, name)| Some((canonical(parent).ok()?, name)))
    else {
        return path.to_path_buf();
    };
    let spelled = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    match canonical(path) {
        Ok(resolved)
            if !path.is_symlink()
                && resolved.parent() == Some(dir.as_path())
                && spelled(&resolved) == spelled(Path::new(name)) =>
        {
            resolved
        }
        _ => dir.join(name),
    }
}

/// The place of the file that `path` names, through links, when `tree` has both the entry at
/// `path` and that file: a link it lacks names nothing, and neither does one to a file it lacks.
pub(super) fn place_in(tree: &ProjectTree, path: &Path) -> Option<PathBuf> {
    let place = canonical_or_given(path);
    (!tree.lacks(&place) && !tree.lacks_as(|| own_path(path))).then_some(place)
}

/// The rules of each scope that the walks of `tree` given them read: one walk compiles the ignore
/// files of a scope, and the next ones ask the same rules.
pub(super) struct RulesRead<'t> {
    pub(super) tree: &'t ProjectTree,
    rules: FxHashMap<PathBuf, Arc<Mutex<ScopeRules>>>,
}

impl<'t> RulesRead<'t> {
    pub(super) fn of(tree: &'t ProjectTree) -> Self {
        let rules = FxHashMap::default();
        Self { tree, rules }
    }

    /// The rules of the directory `scope`.
    pub(super) fn of_scope(
        &mut self,
        scope: &Path,
        in_working_tree: bool,
        hidden: bool,
    ) -> Arc<Mutex<ScopeRules>> {
        let files = self.tree.ignore_files_of(scope);
        let files = files.as_deref().unwrap_or(scope);
        let rules = self.rules.entry(scope.to_path_buf()).or_insert_with(|| {
            Arc::new(Mutex::new(ScopeRules {
                rules: Some(ignore_rules(files, in_working_tree, hidden)),
                nested: (!in_working_tree).then(|| NestedTrees::new(scope.to_path_buf(), hidden)),
            }))
        });
        Arc::clone(rules)
    }

    /// The rules a walk of the directory `dir` (canonical) judges its entries by, `root` being
    /// the project root, with the way to `dir` from the scope they start at.
    pub(super) fn judging(&mut self, dir: &Path, root: &Path) -> (Arc<Mutex<ScopeRules>>, PathBuf) {
        let (scope, in_working_tree) = ignore_scope(dir, root);
        let above = self.above(dir, scope, in_working_tree, true);
        above.unwrap_or_else(|| (self.of_scope(dir, in_working_tree, true), PathBuf::new()))
    }

    /// The ignore files that apply to a walk of the directory `dir` (canonical) besides those of
    /// `dir` and below: those of `scope` ([`ignore_scope`]) and of the directories on the way from
    /// it to `dir`, with that way. A directory on the way, or `dir`, that those ignore files leave
    /// out (or a hidden one) starts the scope itself: the walk was given what is below it. `None`
    /// when the scope is `dir`.
    pub(super) fn above(
        &mut self,
        dir: &Path,
        mut scope: PathBuf,
        in_working_tree: bool,
        hidden: bool,
    ) -> Option<(Arc<Mutex<ScopeRules>>, PathBuf)> {
        loop {
            let on_the_way = (dir.strip_prefix(&scope).ok())
                .filter(|way| !way.as_os_str().is_empty())?
                .to_path_buf();
            let rules = self.of_scope(&scope, in_working_tree, hidden);
            let mut walked = PathBuf::new();
            let left_out = on_the_way.components().find_map(|c| {
                walked.push(c);
                let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
                rules.ignores(&walked, true).then(|| walked.clone())
            });
            match left_out {
                Some(left_out) => scope.push(left_out),
                None => return Some((rules, on_the_way)),
            }
        }
    }
}

/// The Python files that `tree` holds and the disk does not, as a walk of `paths` would find
/// them: one that `exclude` or an ignore file names is left out.
pub(super) fn restored_files(
    tree: &ProjectTree,
    paths: &[PathBuf],
    root: &Path,
    exclude: &ExcludeSet,
) -> Vec<DiscoveredFile> {
    let mut read = RulesRead::of(tree);
    let mut found = Vec::new();
    for path in paths {
        let dir = canonical_or_given(path);
        let (rules, on_the_way) = read.judging(&dir, root);
        let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
        for place in tree.restored(&dir) {
            let below = place.strip_prefix(&dir).unwrap_or(place);
            let rel = relative_path(&path.join(below), place, root);
            let python = place.extension().is_some_and(|e| e == "py" || e == "pyi");
            if python
                && !is_excluded(&rel, exclude)
                && !rules.ignores(&on_the_way.join(below), false)
            {
                found.push(DiscoveredFile {
                    path: path.join(below),
                    rel,
                    place: place.clone(),
                });
            }
        }
    }
    found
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
    let (module_name, is_package) = module_of(&rel_posix(path, root), path, layout);
    UnreadModule {
        path: display_path(path),
        module_name,
        is_package,
    }
}
