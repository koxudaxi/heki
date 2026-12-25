//! What the disk has of the project that no analyzed file shows: the modules whose files the run
//! leaves out, which the imports of the analyzed files find all the same, and directories.

use super::{DeclKeys, KeyKind, ModuleFound, ModuleLayout, ProjectDecls, ProjectTree, Search};
use super::{dotted_prefixes, tables};
use heki_ir::walk::{Metered, Tallied};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Where the disk has each module asked for, by its path below the project root
/// ([`LeftOutModules::module_place`]).
pub type ModulePlaces = BTreeMap<String, Option<String>>;

/// The files the names of modules lead to below the source roots of a project. A name is looked up
/// at the first question and keeps its answer, so that every check of a state reads the same one and
/// a stored result can tell whether it stands.
pub struct LeftOutModules {
    root: PathBuf,
    layout: ModuleLayout,
    /// The source roots of `layout`, to find those above a file.
    source_roots: FxHashSet<PathBuf>,
    tree: ProjectTree,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    places: ModulePlaces,
    /// By package (`""` for the top level), what the directories hold in which an import looks for
    /// the modules directly below it: each entry with those directories, as the start of a path.
    entries: FxHashMap<String, FxHashMap<String, Vec<String>>>,
}

impl LeftOutModules {
    pub fn new(root: &Path, layout: &ModuleLayout, tree: &ProjectTree) -> Self {
        Self {
            root: root.to_path_buf(),
            layout: layout.clone(),
            source_roots: layout.source_roots.iter().map(PathBuf::from).collect(),
            tree: tree.clone(),
            seen: Mutex::default(),
        }
    }

    /// The file of the module `name`, the one Python imports before a stub, or without one the
    /// directory that may hold modules below it, which ends in `/`. A name with neither has no module
    /// of the project below it.
    pub fn module_place(&self, name: &str) -> Option<String> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = seen.places.get(name) {
            return known.clone();
        }
        let (package, last) = name.rsplit_once('.').unwrap_or(("", name));
        self.list_package(&mut seen, package);
        let entries = seen.entries.get(package);
        let held = |entry: &str| entries.and_then(|entries| entries.get(entry));
        let files = ["/__init__.py", ".py", "/__init__.pyi", ".pyi"].map(|end| {
            let entry = format!("{last}{end}");
            let directories = held(entry.split('/').next().unwrap_or(last));
            (directories.into_iter().flatten()).map(move |directory| format!("{directory}{entry}"))
        });
        let on_disk = |rel: &String| self.tree.is_file(&self.root.join(rel));
        let file = (files.into_iter().flatten().filter(on_disk)).find(|rel| {
            let mut above =
                (Path::new(rel).ancestors().skip(1)).inspect(|_| tables::RootsCompared::count(1));
            let root = above.find(|dir| self.source_roots.contains(*dir));
            let module = self.layout.module_name_below(root, Path::new(rel));
            module.is_some_and(|(module, _)| module == name)
        });
        let directory = || Some(format!("{}{last}/", held(last)?.first()?));
        let place = file.or_else(directory);
        seen.places.insert(name.to_owned(), place.clone());
        place
    }

    /// List the directories of `package` and of the packages above it, each once, up to the first
    /// package without any: nothing is below it.
    fn list_package(&self, seen: &mut Seen, package: &str) {
        for package in std::iter::once("").chain(dotted_prefixes(package)) {
            if seen.entries.contains_key(package) {
                continue;
            }
            let directories: Vec<String> = if package.is_empty() {
                let members = (self.layout.member_packages.iter())
                    .filter_map(|package| Some(package.rsplit_once('/')?.0));
                let roots = self.layout.source_roots.iter().map(String::as_str);
                let roots: BTreeSet<&str> = roots.chain(members).collect();
                let below_root = roots.into_iter().map(|root| format!("{root}/"));
                std::iter::once(String::new()).chain(below_root).collect()
            } else {
                let (above, last) = package.rsplit_once('.').unwrap_or(("", package));
                let held = seen.entries[above].get(last).into_iter().flatten();
                held.map(|above| format!("{above}{last}/")).collect()
            };
            tables::ListedPackages::count(package.len() + directories.len());
            if directories.is_empty() {
                return;
            }
            let mut entries: FxHashMap<String, Vec<String>> = FxHashMap::default();
            for directory in directories {
                for path in self.tree.entries(&self.root.join(&directory)) {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let held = entries.entry(name.into_owned()).or_default();
                    held.push(directory.clone());
                }
            }
            seen.entries.insert(package.to_owned(), entries);
        }
    }

    /// These modules as `tree` has them now, with those asked for so far that are at another place.
    pub fn again(&self, tree: &ProjectTree) -> (Self, DeclKeys) {
        let now = Self::new(&self.root, &self.layout, tree);
        let moved = now.moved_since(&self.asked());
        (now, moved)
    }

    /// The modules asked for so far.
    pub fn asked(&self) -> ModulePlaces {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.places.clone()
    }

    /// The modules `asked` for by an earlier run that are at another place now, which this run has
    /// then asked for too: what it leaves holds for the checks it takes of that run.
    pub fn moved_since(&self, asked: &ModulePlaces) -> DeclKeys {
        let mut moved = DeclKeys::default();
        for (name, _) in (asked.iter()).filter(|(name, place)| self.module_place(name) != **place) {
            moved.insert(KeyKind::Module, name);
        }
        moved
    }
}

/// What [`ProjectDecls`] asks the disk.
#[derive(Default)]
pub(super) struct OnDisk {
    /// The names a caller asks about whose directories hold files of the project but no
    /// `__init__.py` ([`ProjectDecls::set_data_directories`]).
    pub(super) directories: Metered<FxHashMap<String, ModuleFound>, tables::DataDirectories>,
    left_out: Option<Arc<LeftOutModules>>,
}

impl crate::ProjectDeclarations {
    /// These, with [`ProjectDecls::set_data_directories`] of `found` and `left_out`.
    pub fn with_data_directories(
        mut self,
        found: BTreeMap<String, ModuleFound>,
        left_out: &Arc<LeftOutModules>,
    ) -> Self {
        let decls = Arc::get_mut(&mut self.decls).expect("no analysis shares them yet");
        decls.set_data_directories(found, left_out);
        self
    }
}

impl ProjectDecls {
    /// Take `found` as what the disk has of module names no analyzed file has: the module's own
    /// file, or a directory that holds files of the project. [`Self::module_found`] reads it.
    /// Returns what changed. [`Self::leaves_out`] asks `left_out`.
    pub fn set_data_directories(
        &mut self,
        found: BTreeMap<String, ModuleFound>,
        left_out: &Arc<LeftOutModules>,
    ) -> DeclKeys {
        let mut changed = DeclKeys::default();
        let held = &self.on_disk.directories;
        for name in (found.keys().chain(held.keys())).filter(|n| found.get(*n) != held.get(*n)) {
            changed.insert(KeyKind::Module, name);
        }
        self.on_disk = OnDisk {
            directories: found.into_iter().collect(),
            left_out: Some(Arc::clone(left_out)),
        };
        changed
    }

    /// Whether `name` is a module of the project whose file the run leaves out.
    pub fn leaves_out(&self, name: &str) -> bool {
        (self.left_out_along(name).last()).is_some_and(|last| last == name)
    }

    /// The modules the run leaves out among `name` and the packages above it, outermost first. A
    /// module that is no package ends them, and so does a name the project has nothing of.
    pub(crate) fn left_out_along(&self, name: &str) -> Vec<String> {
        let mut found = Vec::new();
        for name in dotted_prefixes(name) {
            let place = |modules: &Arc<LeftOutModules>| modules.module_place(name);
            let holds_modules = match self.module(name) {
                Some(module) => module.is_package,
                None => {
                    let place =
                        (self.on_disk.left_out.as_ref().and_then(place)).unwrap_or_default();
                    let is_file = !place.is_empty() && !place.ends_with('/');
                    found.extend(is_file.then(|| name.to_owned()));
                    place.ends_with('/') || place.contains("/__init__.py")
                }
            };
            if !holds_modules {
                break;
            }
        }
        found
    }

    /// Whether an import of `name` looks for it in the project before any directory outside it
    /// ([`Self::search_under`] its package).
    pub(crate) fn finds_in_project(&self, name: &str) -> bool {
        name.rsplit_once('.')
            .is_none_or(|(package, _)| self.search_under(package) != Search::Anywhere)
    }
}
