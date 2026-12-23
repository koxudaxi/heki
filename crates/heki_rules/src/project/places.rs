//! Where the files of a project are: the path each is known by, and the ones a
//! [`ProjectTree`] holds that the disk does not.

use super::{
    CatalogInputs, DiscoveredFile, ExcludeSet, NestedTrees, ProjectEnv, ProjectError,
    ProjectSources, RulesRead, ScopeRules, canonical, canonical_or_given, ignore_rules,
    ignore_rules_above, ignore_scope, is_excluded, relative_path,
};
use heki_effect::{ModuleLayout, ProjectTree};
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
    /// The project of the run `run` as `tree` has it. The configuration is the one the run
    /// read: its file may be a pipe, which can be read only once.
    pub fn read_in(tree: &ProjectTree, run: &ProjectSources<()>) -> Result<Self, ProjectError> {
        let (root, cfg) = (&run.env.root, &run.env.cfg);
        let layout = ModuleLayout::detect_in(root, cfg, tree);
        let env = run.env.with(layout, CatalogInputs::new(root, cfg)?);
        Self::discover(env, &run.paths, None, tree)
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

/// The rules of the directory `scope`, kept in `read` for the next that asks them.
pub(super) fn rules_of(
    scope: &Path,
    in_working_tree: bool,
    hidden: bool,
    read: &mut RulesRead,
) -> Arc<Mutex<ScopeRules>> {
    let rules = read.entry(scope.to_path_buf()).or_insert_with(|| {
        Arc::new(Mutex::new(ScopeRules {
            rules: Some(ignore_rules(scope, in_working_tree, hidden)),
            nested: (!in_working_tree).then(|| NestedTrees::new(scope.to_path_buf(), hidden)),
        }))
    });
    Arc::clone(rules)
}

/// Those of `files` (relative to `top`) that a walk of the Git working tree at `top` finds by its
/// ignore files.
pub fn not_ignored<'a>(
    top: &Path,
    files: impl Iterator<Item = &'a Path>,
) -> impl Iterator<Item = &'a Path> {
    let mut rules = ignore_rules(top, true, true);
    files.filter(move |rel| !rules.matched(rel, false).is_ignore())
}

/// The Python files that `tree` holds and the disk does not, as a walk of `paths` would find
/// them, and those it keeps: one `exclude` names is left out, and one an ignore file names that
/// `tree` does not keep.
pub(super) fn restored_files(
    tree: &ProjectTree,
    paths: &[PathBuf],
    root: &Path,
    exclude: &ExcludeSet,
) -> Vec<DiscoveredFile> {
    let mut read = RulesRead::default();
    let mut found = Vec::new();
    for path in paths {
        let dir = canonical_or_given(path);
        let (scope, in_working_tree) = ignore_scope(&dir, root);
        let above = ignore_rules_above(&dir, scope, in_working_tree, true, &mut read);
        let (rules, on_the_way) = above.unwrap_or_else(|| {
            let own = rules_of(&dir, in_working_tree, true, &mut read);
            (own, PathBuf::new())
        });
        let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
        for place in tree.restored(&dir) {
            let below = place.strip_prefix(&dir).unwrap_or(place);
            let rel = relative_path(&path.join(below), place, root);
            let python = place.extension().is_some_and(|e| e == "py" || e == "pyi");
            if python
                && !is_excluded(&rel, exclude)
                && (tree.keeps(place) || !rules.ignores(&on_the_way.join(below), false))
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
