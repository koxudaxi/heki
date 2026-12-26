//! What the import graph takes from the project's files alone, whatever their imports load: the
//! same for every graph over one state of the index, so the checks of the state share it.

use super::{ANY_NAME, Answer, ImportForm, ImportGraph, ImportSite, Named, ReadTime, Timing};
use crate::{ExternalAccess, FuncKey, ProjectIndex, module_precedence};
use heki_semantic::{RootPackage, SemanticModel};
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
    /// What the modules read of each other, made at the first question.
    read_by_others: OnceLock<NamesRead>,
}

/// What the modules of a project read of each other ([`super::ImportGraph::read_elsewhere`]).
#[derive(Debug, Clone, Default)]
pub(super) struct NamesRead {
    /// Per module and name of it (`*`: every public name, [`ANY_NAME`]: any name), the earliest
    /// time another module reads it.
    names: FxHashMap<u32, FxHashMap<String, ReadTime>>,
    /// The modules that may read any name of any module ([`ANY_NAME`]), each with the earliest
    /// time.
    anything: Vec<(u32, ReadTime)>,
}

impl NamesRead {
    /// The earliest time a module other than `m` reads the name `name` of `m`.
    pub(super) fn of(&self, m: u32, name: &str) -> Option<ReadTime> {
        let of = |name: &str| self.names.get(&m)?.get(name).copied();
        let public = !name.starts_with('_');
        let anything = (self.anything.iter()).filter(|&&(reader, _)| reader != m);
        (of(name).into_iter())
            .chain(of("*").filter(|_| public))
            .chain(of(ANY_NAME))
            .chain(anything.map(|&(_, time)| time))
            .min()
    }
}

impl<'i> ImportGraph<'i> {
    /// Whether the project module `m` is a test module ([`crate::ModuleDecls::test_module`]).
    pub fn is_test(&self, m: u32) -> bool {
        let file = self.index.files.get(self.path(m));
        file.is_some_and(|file| file.decls.test_module)
    }

    /// What each function of the project module `m` accesses outside the project
    /// ([`crate::FileSummary::external_accesses`]).
    pub fn accesses(
        &self,
        m: u32,
    ) -> impl Iterator<Item = (&'i FuncKey, &'i ExternalAccess)> + use<'i> {
        let file = self.index.files.get(self.path(m));
        (file.into_iter().flat_map(|file| &file.external_accesses))
            .flat_map(|(func, accesses)| accesses.iter().map(move |access| (func, access)))
    }
}

/// `sites` as a file keeps them, in source order and one next to the other sharing its texts: the
/// names one statement takes come from one module, and most sites of a file are in its body.
pub(super) fn stored(mut sites: Vec<ImportSite>, semantic: &SemanticModel) -> Vec<ImportSite> {
    let renames_flag = (semantic.imports.iter())
        .any(|imp| imp.imported_name == "TYPE_CHECKING" && imp.bound_name != "TYPE_CHECKING");
    for site in &mut sites {
        let guarded = site.timing == Answer::Known(Timing::TypeChecking);
        site.under_renamed_flag = renames_flag && guarded;
    }
    sites.sort_by_key(|s| s.span.start);
    for i in 1..sites.len() {
        let (before, rest) = sites.split_at_mut(i);
        let (last, site) = (&before[i - 1], &mut rest[0]);
        if last.qualname == site.qualname {
            site.qualname = last.qualname.clone();
        }
        if last.modules == site.modules {
            site.modules = last.modules.clone();
        }
    }
    sites.shrink_to_fit();
    sites
}

impl ImportSite {
    /// The module the site names, where it names one, as each statement does.
    pub fn named_module(&self) -> Option<&str> {
        match self.modules.as_ref().map(|named| &**named) {
            Answer::Known([Named::Module(module)]) => Some(module),
            _ => None,
        }
    }

    /// The module a `from` statement names, and the name it takes from it.
    pub fn name_taken(&self) -> Option<(&str, &str)> {
        match &self.form {
            ImportForm::From(name) => self.named_module().zip(Some(name)),
            _ => None,
        }
    }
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
            read_by_others: OnceLock::new(),
        }
    }

    /// What the modules read of each other, `index` being the one these modules are of.
    pub(super) fn read_by_others(&self, index: &ProjectIndex) -> &NamesRead {
        self.read_by_others.get_or_init(|| {
            let mut read = NamesRead::default();
            for (reader, path) in (0..).zip(&self.paths) {
                let Some(facts) = index.files.get(path.as_path()).and_then(|f| f.imports()) else {
                    continue;
                };
                let mut add = |module: &str, name: &str, time| {
                    if let Some(of) = self.id(module).filter(|of| *of != reader) {
                        let names = read.names.entry(of).or_default();
                        let earliest = names.entry(name.to_owned()).or_insert(time);
                        *earliest = (*earliest).min(time);
                    }
                };
                // What the statements the module body runs take is left to their sites
                // ([`super::ModuleImports::names_read`]).
                let in_body = |site: &&ImportSite| site.timing == Answer::Known(Timing::Body);
                for (module, name) in
                    (facts.sites.iter().filter(in_body)).filter_map(ImportSite::name_taken)
                {
                    add(module, name, ReadTime::Loading);
                }
                for (dotted, &time) in &facts.names_read {
                    if let Some((module, name)) = dotted.rsplit_once('.') {
                        add(module, name, time);
                    } else {
                        debug_assert_eq!(dotted, ANY_NAME);
                        read.anything.push((reader, time));
                    }
                }
            }
            read
        })
    }

    pub(super) fn names(&self) -> &[String] {
        &self.names
    }

    pub(super) fn id(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }

    pub(super) fn path(&self, id: u32) -> &Path {
        &self.paths[id as usize]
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
