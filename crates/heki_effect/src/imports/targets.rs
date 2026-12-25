//! What the import sites of a project resolved to, apart from the graph that resolved them: the
//! checks of one state of the index and the declarations share it.

use super::{ImportSite, ModuleRef, Target};
use heki_ast::Span;
use rustc_hash::FxHashMap;

/// What the import sites of a project resolved to ([`super::ImportGraph::into_targets`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportTargets {
    /// How many project modules analyzed files define, those without targets here included.
    modules: usize,
    /// The modules the run leaves out, sorted ([`super::ImportGraph::left_out_targets`]): their ids come
    /// after those of the others.
    pub(super) left_out: Vec<String>,
    /// By module and span, the sites whose target they change ([`super::ImportGraph::shown_target`]).
    pub(super) shown: FxHashMap<(u32, Span), Target>,
    /// The modules outside the project, in the order the graph named them.
    externals: Vec<String>,
    external_ids: FxHashMap<String, u32>,
    /// By project module, what its sites load; none for a module left without facts.
    pub(super) resolved: FxHashMap<u32, Resolved>,
    /// How many sites are resolved.
    sites: usize,
}

/// What one project module imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Resolved {
    /// By import site.
    targets: Vec<Target>,
    /// [`super::ImportGraph::loads`].
    loads: Vec<ModuleRef>,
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

    pub(super) fn left_out_name(&self, id: u32) -> &str {
        &self.left_out[id as usize - self.modules]
    }

    pub(super) fn left_out_id(&self, name: &str) -> Option<u32> {
        let place = (self.left_out).binary_search_by(|held| held.as_str().cmp(name));
        Some((self.modules + place.ok()?) as u32)
    }

    /// Take `targets` and `loads` for what `module` imports, in place of what was known of it.
    pub(super) fn insert(&mut self, module: u32, targets: Vec<Target>, loads: Vec<ModuleRef>) {
        self.sites += targets.len();
        let before = self.resolved.insert(module, Resolved { targets, loads });
        self.sites -= before.map_or(0, |before| before.targets.len());
    }

    /// What each site of `module` loads; none when it was left without facts.
    pub(super) fn of(&self, module: u32) -> Option<&[Target]> {
        (self.resolved.get(&module)).map(|resolved| resolved.targets.as_slice())
    }

    pub(super) fn loads(&self, module: u32) -> &[ModuleRef] {
        (self.resolved.get(&module)).map_or(&[], |resolved| &resolved.loads)
    }

    /// The nodes and edges of the graph these make, the size its walks are budgeted by.
    pub(super) fn size(&self) -> usize {
        self.modules + self.left_out.len() + self.sites + self.externals.len()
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
