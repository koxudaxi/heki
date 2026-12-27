//! The project files a run does not analyze although its files import them: the paths of the run
//! leave them out, or `exclude` and the ignore files do.

use super::places::RulesRead;
use super::{
    ExcludeSet, Project, ProjectEnv, ProjectError, canonical_allowing_missing, display_path,
    exclude_set, is_excluded, module_of, rel_posix, relative_path, walk_project,
};
use heki_effect::{ModuleFound, ProjectTree, is_stub};
use heki_ir::walk::Budget;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

/// The module an import finds in the file `name`, or in the extension module a build makes of it.
pub(super) fn module_in(name: &str) -> Option<&str> {
    let (module, suffixes) = name.split_once('.')?;
    let source = ["py", "pyc", "pyx", "c", "cc", "cpp", "cxx"].contains(&suffixes);
    // `fast.so`, `fast.abi3.so`, `fast.cp312-win_amd64.pyd`.
    let built = [".so", ".pyd"].iter().any(|s| name.ends_with(s));
    (source || built).then_some(module)
}

/// The modules in the directories of the packages among `files` (module names and paths) that no
/// file of them defines, whatever leaves them out: an import finds them there. The source of an
/// extension module is none until it is built.
pub(super) fn modules_beside(
    files: &[(&str, &Path)],
    tree: &ProjectTree,
) -> Vec<(String, ModuleFound)> {
    let analyzed: FxHashSet<&str> = files.iter().map(|&(module, _)| module).collect();
    let mut found = Vec::new();
    let packages = (files.iter()).filter(|(_, file)| file.ends_with("__init__.py"));
    for (package, file) in packages {
        let dir = Path::new(".").join(file.parent().unwrap_or(file));
        let entries = canonical_allowing_missing(&dir).map(|dir| tree.entries(&dir));
        for path in entries.unwrap_or_default() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let importable = |_: &&str| [".py", ".so", ".pyd"].iter().any(|s| name.ends_with(s));
            let (module, file) = match module_in(&name).filter(importable) {
                Some(module) => (module, path.clone()),
                None => (&*name, path.join("__init__.py")),
            };
            let named = !module.contains('.') && module != "__init__";
            let module = format!("{package}.{module}");
            if named && !analyzed.contains(module.as_str()) && tree.is_file(&file) {
                found.push((module, ModuleFound::LeftOut));
            }
        }
    }
    found
}

impl<T, C> Project<T, C> {
    /// Its modules and their files, those heki could not read among them.
    pub(super) fn modules(&self) -> impl Iterator<Item = (&str, &Path)> {
        let files = (self.files.iter()).map(|f| (f.module_name.as_str(), f.path.as_path()));
        let unread = (self.unread.iter()).map(|m| (m.module_name.as_str(), m.path.as_path()));
        files.chain(unread)
    }

    /// Note the modules that the run leaves out, for a run that tries import contracts the
    /// configuration does not declare.
    pub fn note_left_out(&mut self) {
        let found = modules_beside(&self.modules().collect::<Vec<_>>(), ProjectTree::disk());
        self.data_directories.extend(found);
    }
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
    let walked = walk_project(root, root, exclude, true, ProjectTree::disk());
    for (seen, entry) in walked.enumerate() {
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
/// [`super::import_candidates`] of the analysis: an import outside `if TYPE_CHECKING:`,
/// wherever it runs) and its paths leave out ([`paths_leave_out`], among the first
/// `max_entries` entries of the walk), sorted by name: code the run's own files run and the run
/// did not analyze. A run over a chosen set of files (`src` without `tests`) imports none of the
/// others. The walk is of the files on disk now, so imports stored with a result still meet a
/// file created since. Whether the walk saw every entry comes with them: a module past the
/// first `max_entries` entries is not among them.
pub fn imports_left_out<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[Vec<String>],
) -> Result<(Vec<LeftOutImport>, bool), ProjectError> {
    left_out_modules(project, max_entries, imports, false)
}

/// [`imports_left_out`] with the packages above each imported module too: importing `a.b.c`
/// runs `a/__init__.py` and `a/b/__init__.py` first, whatever the import binds.
pub fn loaded_left_out<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[Vec<String>],
) -> Result<(Vec<LeftOutImport>, bool), ProjectError> {
    left_out_modules(project, max_entries, imports, true)
}

fn left_out_modules<T, C>(
    project: &Project<T, C>,
    max_entries: usize,
    imports: &[Vec<String>],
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
    let mut found = BTreeMap::new();
    for candidates in imports {
        // The deepest name that is a module of the project: `pkg.sub` of `from pkg import
        // sub` when it is a module, else `pkg`.
        let Some(module) = candidates
            .iter()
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

/// A project file that an analyzed file imports and that a run over the whole project leaves out
/// too, so no contract is checked in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredImport {
    pub module: String,
    /// The project-relative path.
    pub rel: String,
    pub by: IgnoredBy,
}

/// What leaves an [`IgnoredImport`] out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoredBy {
    /// `exclude` or `extend-exclude`.
    Exclude,
    /// An ignore file, which leaves out this path: the file, or a directory above it with a `/`
    /// at its end. No pattern brings a file back whose directory stays left out.
    IgnoreFile(String),
}

/// The files that the analyzed files import (`imports`, the [`super::import_candidates`]) and that
/// `exclude` or an ignore file leaves out, sorted by module, with whether every import was looked
/// up. `analyzed` are the files of the run with their modules. Discovery never lists the files
/// left out, so each imported module without an analyzed implementation is looked up below the
/// source roots: imports stored with a result still meet a file created or ignored since.
pub fn ignored_imports<'f, C>(
    env: &ProjectEnv<C>,
    analyzed: impl IntoIterator<Item = (&'f Path, &'f str)>,
    imports: &[Vec<String>],
) -> Result<(Vec<IgnoredImport>, bool), ProjectError> {
    let (layout, tree) = (&env.layout, ProjectTree::disk());
    let members = (layout.member_packages.iter())
        .map(|package| package.rsplit_once('/').map_or("", |(member, _)| member));
    let roots: BTreeSet<&str> = (layout.source_roots.iter().map(String::as_str))
        .chain(members)
        .chain([""])
        .collect();
    // The source roots that hold each first part of a module name: none for most imports, which
    // name a library.
    let mut holding: FxHashMap<String, Vec<&str>> = FxHashMap::default();
    for &root in roots.iter().filter(|_| !imports.is_empty()) {
        let entries = tree.entries(&env.root.join(root));
        let first =
            |entry: &PathBuf| Some(entry.file_name()?.to_str()?.split('.').next()?.to_owned());
        for first in entries.iter().filter_map(first).collect::<BTreeSet<_>>() {
            holding.entry(first).or_default().push(root);
        }
    }
    let units = imports.iter().map(Vec::len).sum::<usize>() + roots.len();
    let budget = Budget::of_graph("heki_rules::project::ignored_imports", units);
    let file_of = |name: &str| {
        let path = name.replace('.', "/");
        let holding = holding.get(name.split('.').next()?)?.iter();
        // The one Python imports first, then the stubs.
        (holding.take_while(|_| budget.take(1)))
            .flat_map(|root| {
                ["/__init__.py", ".py", "/__init__.pyi", ".pyi"].map(|end| {
                    format!("{root}/{path}{end}")
                        .trim_start_matches('/')
                        .to_owned()
                })
            })
            .find(|rel| {
                tree.is_file(&env.root.join(rel))
                    && module_of(rel, Path::new(rel), layout).0 == name
            })
    };
    let analyzed: FxHashSet<&str> = (analyzed.into_iter())
        .filter(|(path, _)| !is_stub(path))
        .map(|(_, module)| module)
        .collect();
    let mut looked_up: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for candidates in imports {
        // The deepest name that is a module of the project, as in [`imports_left_out`].
        for name in candidates.iter().map(String::as_str) {
            if analyzed.contains(name)
                || (looked_up.entry(name))
                    .or_insert_with(|| file_of(name))
                    .is_some()
            {
                break;
            }
        }
    }
    if looked_up.values().all(Option::is_none) {
        return Ok((Vec::new(), !budget.spent()));
    }
    let exclude = exclude_set(&env.cfg)?;
    let mut read = RulesRead::of(ProjectTree::disk());
    let (rules, on_the_way) = read.judging(&env.root, &env.root);
    let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
    let mut left_out_by = |rel: &str| {
        let directories = rel.match_indices('/').map(|(end, _)| (&rel[..end], true));
        (directories.chain([(rel, false)])).find_map(|(path, is_dir)| {
            if is_excluded(path, &exclude) {
                return Some(IgnoredBy::Exclude);
            }
            let slash = if is_dir { "/" } else { "" };
            (rules.ignores(&on_the_way.join(path), is_dir))
                .then(|| IgnoredBy::IgnoreFile(format!("{path}{slash}")))
        })
    };
    let found = (looked_up.into_iter())
        .filter_map(|(module, rel)| {
            let rel = rel?;
            // A file that only the paths of the run leave out has none ([`imports_left_out`]).
            let by = left_out_by(&rel)?;
            let module = module.to_owned();
            Some(IgnoredImport { module, rel, by })
        })
        .collect();
    Ok((found, !budget.spent()))
}
