//! The modules of the project that an import finds before the ones heki names for it. heki names a
//! file from its source root and follows a full name to it. Python searches the directory of the
//! script it runs first, and imports a package from the directory that holds it: `from store import
//! load` in `scripts/run.py` loads `scripts/store.py`, also where heki's `store` is `src/store.py`.
//! A run may put the source root before that directory, so such an import names no module for
//! certain.

use super::{ModuleLayout, member_fqn, module_name_for_path, module_prefix};
use crate::imports::module_part;
use crate::{ModuleInput, is_stub};
use heki_semantic::{ModuleImport, StarImport, resolve_relative_module};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// Which of the files sharing a module name defines it, the greatest winning: an
/// implementation before its `.pyi` stub, a package (`pkg/__init__.py`) before a module file of
/// the same name (`pkg.py`, which Python never imports next to it), then the greater path. Full
/// and incremental analysis both pick the owner this way, whatever order they meet the files in.
pub fn module_precedence(path: &Path) -> (bool, bool, &Path) {
    let package = path.file_stem().is_some_and(|s| s == "__init__");
    (!is_stub(path), package, path)
}

/// By directory (`scripts/`, empty for the project root), the full names that the imports of its
/// files may find another file by than heki.
pub type FoundFirst = BTreeMap<String, Arc<BTreeSet<String>>>;

/// The directories above the file `rel`, the project root first, each with its last slash.
fn directories(rel: &str) -> impl Iterator<Item = &str> {
    let ends = rel.match_indices('/').map(|(at, _)| at + 1);
    std::iter::once(0).chain(ends).map(|end| &rel[..end])
}

impl ModuleLayout {
    /// [`Self::found_first`] of a project of these files, by their project-relative paths.
    pub fn found_first_in<'f>(&self, files: impl Iterator<Item = &'f str>) -> FoundFirst {
        let files: Vec<(&str, String)> = files
            .filter_map(|rel| Some((rel, module_name_for_path(Path::new(rel))?.0)))
            .collect();
        // Of each of heki's modules, the file the index takes it from, and those that files at two
        // places define.
        let mut owners: FxHashMap<String, &(&str, String)> = FxHashMap::default();
        let mut shared: BTreeSet<String> = BTreeSet::new();
        for file in &files {
            if let Some((module, _)) = self.module_name(Path::new(file.0)) {
                if owners.get(&module).is_some_and(|owner| owner.1 != file.1) {
                    shared.insert(module.clone());
                }
                let owner = owners.entry(module).or_insert(file);
                if module_precedence(Path::new(file.0)) > module_precedence(Path::new(owner.0)) {
                    *owner = file;
                }
            }
        }
        let run = || files.iter().filter(|(rel, _)| !rel.ends_with(".pyi"));
        let packages: FxHashSet<&str> = (run())
            .filter_map(|(rel, _)| rel.strip_suffix("__init__.py"))
            .collect();
        let searched = |rel| directories(rel).filter(|directory| !packages.contains(directory));
        let regular: FxHashSet<&str> = run().map(|(_, place)| &**place).collect();
        // By directory, the names it is the first to find, and whether each file there is heki's.
        let mut below: FxHashMap<&str, FxHashMap<&str, bool>> = FxHashMap::default();
        for (rel, place) in run() {
            for directory in searched(rel) {
                let name = place.get(directory.len()..).unwrap_or_default();
                let Some(module) = module_prefix(name, |m| owners.contains_key(m)) else {
                    continue;
                };
                // A plain directory yields to a regular package that is found later.
                let first = name.split('.').next().unwrap_or(name);
                let end = directory.len() + first.len();
                if regular.contains(&place[..end]) || !owners.contains_key(first) {
                    let is_own = (module, &owners[module].1) == (name, place);
                    below.entry(directory).or_default().insert(name, is_own);
                }
            }
        }
        // pytest puts the directory holding a `conftest.py`, or its top-level package, on the path of
        // every file it runs.
        let of_conftests: FxHashSet<&str> = (run())
            .filter(|(rel, _)| rel.rsplit('/').next() == Some("conftest.py"))
            .filter_map(|(rel, _)| searched(rel).last())
            .collect();
        let importers: BTreeSet<&str> = (files.iter())
            .filter_map(|(rel, _)| directories(rel).last())
            .collect();
        let mut found = FoundFirst::new();
        for own in importers {
            let nearest = searched(own).last();
            let elsewhere = (searched(own))
                .filter(|directory| nearest == Some(*directory) || of_conftests.contains(directory))
                .filter_map(|directory| below.get(directory))
                .flatten()
                .filter_map(|(name, is_own)| (!is_own).then_some(*name));
            // Which of two source roots comes first is open where the nearest directory has neither.
            let near = nearest.and_then(|directory| below.get(directory));
            let is_near = |name: &str| near.is_some_and(|names| names.get(name) == Some(&true));
            let shared = (shared.iter().map(String::as_str)).filter(|name| !is_near(name));
            let names = BTreeSet::from_iter(elsewhere.chain(shared).map(str::to_owned));
            if !names.is_empty() {
                found.insert(own.to_owned(), Arc::new(names));
            }
        }
        found
    }

    /// The names of [`Self::found_first`] for the file `rel`.
    pub fn found_first_by(&self, rel: &str) -> Option<Arc<BTreeSet<String>>> {
        self.found_first.get(directories(rel).last()?).cloned()
    }
}

/// The module `module` that a statement of `input` at `level` names, or takes `name` from: `None`
/// when the import may find another file than heki's module of that name.
fn found(
    input: &ModuleInput<'_>,
    (level, module): (u32, Option<&str>),
    name: Option<&str>,
) -> Option<String> {
    let (current, is_package) = (&input.module_name, input.is_package);
    let root = input.root_package.is_some();
    let module = resolve_relative_module(current, is_package, level, module, root)?;
    let elsewhere = input.found_first.as_ref().filter(|_| level == 0);
    let is_open = elsewhere.is_some_and(|found| {
        found.contains(&module)
            || name.is_some_and(|name| found.contains(&member_fqn(&module, name)))
    });
    (!is_open).then_some(module)
}

/// The module the star import `star` of the module `input` names (`from ._utils import *`).
pub(super) fn star_import_module(input: &ModuleInput<'_>, star: &StarImport) -> Option<String> {
    found(input, (star.level, star.module.as_deref()), None)
}

/// Fully qualified symbol bound by one import.
pub(super) fn import_target(imp: &ModuleImport, input: &ModuleInput<'_>) -> Option<String> {
    let name = imp.is_from.then_some(&*imp.imported_name);
    let module = found(input, module_part(imp), name)?;
    Some(match module.split_once('.') {
        _ if imp.is_from && module.is_empty() => imp.imported_name.clone(),
        _ if imp.is_from => member_fqn(&module, &imp.imported_name),
        // `import a.b.c` binds `a`; `import a.b.c as x` binds `a.b.c`.
        Some((bound, _)) if !imp.has_alias => bound.to_owned(),
        _ => module,
    })
}
