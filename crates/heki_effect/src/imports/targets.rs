//! What the import sites of a project resolved to, apart from the graph that resolved them: the
//! checks of one state of the index and the declarations share it.

use super::{ImportSite, ModuleRef, Target};
use rustc_hash::{FxHashMap, FxHashSet};

/// What the import sites of a project resolved to ([`super::ImportGraph::into_targets`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportTargets {
    /// How many project modules there are, those without targets here included.
    modules: usize,
    /// The modules outside the project, in the order the graph named them, and those that the run
    /// leaves out ([`ModuleRef::LeftOut`]).
    externals: Vec<String>,
    external_ids: FxHashMap<String, u32>,
    pub(super) left_out: FxHashSet<u32>,
    /// By project module, what its sites load; none for a module left without facts.
    resolved: FxHashMap<u32, Resolved>,
    /// How many sites are resolved.
    sites: usize,
}

/// What one project module imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Resolved {
    /// By import site.
    pub(super) targets: Vec<Target>,
    /// `targets` with the modules that the run leaves out, when a site loads one.
    pub(super) with_left_out: Option<Vec<Target>>,
    /// [`super::ImportGraph::loads`].
    pub(super) loads: Vec<ModuleRef>,
}

impl ImportTargets {
    pub(super) fn of_modules(modules: usize) -> Self {
        Self {
            modules,
            ..Self::default()
        }
    }

    pub(super) fn external_name(&self, id: u32) -> &str {
        &self.externals[id as usize]
    }

    pub(super) fn external_id(&self, name: &str) -> Option<u32> {
        self.external_ids.get(name).copied()
    }

    /// The id of the module `name` outside the project, a new one at its first import.
    pub(super) fn external(&mut self, name: &str) -> u32 {
        if let Some(id) = self.external_id(name) {
            return id;
        }
        let id = self.externals.len() as u32;
        self.externals.push(name.to_owned());
        self.external_ids.insert(name.to_owned(), id);
        id
    }

    pub(super) fn insert(&mut self, module: u32, resolved: Resolved) {
        self.sites += resolved.targets.len();
        self.resolved.insert(module, resolved);
    }

    /// What each site of `module` loads, with `left_out` also a module that the run leaves out;
    /// none when it was left without facts.
    pub(super) fn of(&self, module: u32, left_out: bool) -> Option<&[Target]> {
        let resolved = self.resolved.get(&module)?;
        let with_left_out = resolved.with_left_out.as_ref().filter(|_| left_out);
        Some(with_left_out.unwrap_or(&resolved.targets))
    }

    pub(super) fn loads(&self, module: u32) -> &[ModuleRef] {
        (self.resolved.get(&module)).map_or(&[], |resolved| &resolved.loads)
    }

    /// The nodes and edges of the graph these make, the size its walks are budgeted by.
    pub(super) fn size(&self) -> usize {
        self.modules + self.sites + self.externals.len() - self.left_out.len()
    }
}

/// The import sites of a module, each with what it loads ([`super::ImportGraph::sites`]).
#[derive(Debug, Clone, Copy)]
pub struct Sites<'g, 'i> {
    pub(super) sites: &'i [ImportSite],
    /// By site.
    pub(super) targets: &'g [Target],
}

impl<'g, 'i> Sites<'g, 'i> {
    pub(super) fn count(self) -> usize {
        self.sites.len()
    }

    /// Site `j` of the module, in the order of [`super::ModuleImports::sites`].
    pub fn at(self, j: usize) -> (&'i ImportSite, &'g Target) {
        (&self.sites[j], &self.targets[j])
    }
}

impl<'g, 'i> IntoIterator for Sites<'g, 'i> {
    type Item = (&'i ImportSite, &'g Target);
    type IntoIter = std::iter::Zip<std::slice::Iter<'i, ImportSite>, std::slice::Iter<'g, Target>>;

    fn into_iter(self) -> Self::IntoIter {
        self.sites.iter().zip(self.targets)
    }
}
