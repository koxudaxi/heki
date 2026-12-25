//! What the import graph takes from the project's files alone, whatever their imports load: the
//! same for every graph over one state of the index, so the checks of the state share it.

use crate::{ProjectIndex, module_precedence};
use heki_semantic::RootPackage;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The modules of a project, by the ids every [`super::ImportGraph`] over them uses.
#[derive(Debug, Clone)]
pub struct ProjectModules {
    /// The names of the modules, sorted: the id of a module is its place here.
    names: Vec<String>,
    ids: FxHashMap<String, u32>,
    /// Per module, the file defining it.
    paths: Vec<PathBuf>,
    /// The module names that several files have, a stub beside its module among them.
    shared: FxHashSet<String>,
    /// Some file may make the imports of every module lazy.
    lazy_imports: bool,
    /// Where an import may find something of the project: the place of each file ([`place_of`])
    /// and each directory above one, up to the directory that holds them all.
    places: OnceLock<FxHashSet<PathBuf>>,
}

impl ProjectModules {
    /// The modules of the files of `index`. A module several files define is the one of its
    /// owner, the greatest of them ([`module_precedence`]).
    pub fn of(index: &ProjectIndex) -> Self {
        let mut owners: FxHashMap<&str, &Path> = FxHashMap::default();
        let mut shared = FxHashSet::default();
        let mut lazy_imports = false;
        for file in index.files.values() {
            lazy_imports |= (file.imports()).is_some_and(|facts| facts.switches_lazy_imports);
            match owners.entry(&file.module_name) {
                Entry::Vacant(owner) => {
                    owner.insert(&file.path);
                }
                Entry::Occupied(mut owner) => {
                    shared.insert(file.module_name.clone());
                    if module_precedence(owner.get()) < module_precedence(&file.path) {
                        owner.insert(&file.path);
                    }
                }
            }
        }
        owners.remove("");
        let mut modules: Vec<(&str, &Path)> = owners.into_iter().collect();
        modules.sort_unstable_by_key(|(name, _)| *name);
        Self {
            names: modules.iter().map(|(name, _)| (*name).to_owned()).collect(),
            ids: (modules.iter().enumerate())
                .map(|(id, (name, _))| ((*name).to_owned(), id as u32))
                .collect(),
            paths: modules.iter().map(|(_, path)| path.to_path_buf()).collect(),
            shared,
            lazy_imports,
            places: OnceLock::new(),
        }
    }

    pub(super) fn names(&self) -> &[String] {
        &self.names
    }

    pub(super) fn id(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }

    pub(super) fn path(&self, id: u32) -> &Path {
        (self.paths.get(id as usize)).map_or(Path::new(""), |path| path)
    }

    /// Whether several files have the module name `name`.
    pub(super) fn is_shared(&self, name: &str) -> bool {
        self.shared.contains(name)
    }

    /// Whether some file may make the imports of every module lazy.
    pub(super) fn may_switch_lazy_imports(&self) -> bool {
        self.lazy_imports
    }

    /// Whether an import may find something of the project at `place`, `index` being the one
    /// these modules are of.
    pub(super) fn holds_place(&self, index: &ProjectIndex, place: &Path) -> bool {
        let places = self.places.get_or_init(|| {
            let files = || index.files.values().map(|file| file.path.as_path());
            let directories = files().filter_map(Path::parent);
            let top = directories.reduce(|top, directory| {
                (top.ancestors().find(|above| directory.starts_with(above))).unwrap_or(top)
            });
            let mut places = FxHashSet::default();
            for file in files() {
                let place = place_of(file);
                (place.ancestors().take_while(|above| Some(*above) != top))
                    .take_while(|above| places.insert(above.to_path_buf()))
                    .for_each(drop);
            }
            places
        });
        places.contains(place)
    }
}

/// Where an import finds the file at `path`: its path without the suffix, and for an `__init__`
/// file its directory.
pub(super) fn place_of(path: &Path) -> PathBuf {
    let place = path.with_extension("");
    match place.parent() {
        Some(directory) if place.ends_with(RootPackage::FILE) => directory.to_path_buf(),
        _ => place,
    }
}
