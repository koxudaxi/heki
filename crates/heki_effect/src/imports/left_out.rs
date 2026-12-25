//! The modules of the project that no analyzed file defines, in the import graph an import contract
//! judges.

use super::{ImportForm, ImportGraph, ImportSite, ImportTargets, ModuleRef, Named, Target};
use crate::resolver::ProjectDecls;
use heki_ir::walk::Answer;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::collections::BTreeSet;

impl ImportGraph<'_> {
    /// This graph with the modules left out ([`Self::left_out_targets`]).
    pub fn with_left_out(mut self, decls: &ProjectDecls) -> Self {
        if let Some(targets) = self.left_out_targets(decls) {
            self.targets = Cow::Owned(targets);
        }
        self
    }

    /// What the imports of this graph load with the modules they name and the run leaves out
    /// ([`ProjectDecls::leaves_out`]): modules of the project without import facts, as one heki could
    /// not read, whose names are not known. `None` when they name none.
    pub fn left_out_targets(&self, decls: &ProjectDecls) -> Option<ImportTargets> {
        // Many statements import a module: what is left out along a name is asked once.
        let mut asked: FxHashMap<Cow<'_, str>, Vec<String>> = FxHashMap::default();
        let mut naming = Vec::new();
        for &m in self.targets.resolved.keys() {
            let sites = self.imported(m).map_or(&[][..], |facts| &facts.sites);
            let mut names_one = false;
            for name in sites.iter().flat_map(ImportSite::modules_named) {
                let left_out = asked.entry(name);
                let left_out = left_out.or_insert_with_key(|name| decls.left_out_along(name));
                names_one |= !left_out.is_empty();
            }
            naming.extend(names_one.then_some(m));
        }
        let left_out: BTreeSet<String> = asked.into_values().flatten().collect();
        (!left_out.is_empty()).then(|| {
            let mut graph = ImportGraph::with_targets(self.index, &self.modules, &self.targets);
            graph.targets.to_mut().left_out = left_out.into_iter().collect();
            let mut shown = FxHashMap::default();
            for m in naming {
                graph.resolve(m, decls);
                let found = graph.targets.of(m).into_iter().flatten();
                let sites = (self.sites(m).into_iter().flatten()).zip(found);
                let changed = sites.filter(|((_, shown), found)| shown != found);
                shown.extend(changed.map(|((site, shown), _)| ((m, site.span), shown.clone())));
            }
            graph.targets.to_mut().shown = shown;
            graph.into_targets()
        })
    }

    /// What `site` of the module `m` loads as far as the analyzed files show, when a module left out
    /// changes it: `from a.b import c` loads `a.b`, of which `c` may be a name.
    pub fn shown_target(&self, m: u32, site: &ImportSite) -> Option<&Target> {
        self.targets.shown.get(&(m, site.span))
    }

    /// Whether an analyzed file defines `m`, a module of the project.
    pub fn analyzes(&self, m: ModuleRef) -> bool {
        m.project().is_some_and(|m| m < self.module_count())
    }

    /// Whether an analyzed file defines a package above the module `name`.
    pub fn is_below_package(&self, name: &str) -> bool {
        let mut above = (name.match_indices('.')).filter_map(|(dot, _)| self.module(&name[..dot]));
        above.any(|package| self.analyzes(ModuleRef::Project(package)))
    }

    /// Whether `name` is a module of this graph that the run leaves out.
    pub(super) fn is_left_out(&self, name: &str) -> bool {
        self.targets.left_out_id(name).is_some()
    }

    /// Whether importing `name` loads the module of that name of this graph
    /// ([`ProjectDecls::holds_module`]).
    pub(super) fn holds_module(&self, name: &str, decls: &ProjectDecls) -> bool {
        decls.holds_module(name) || self.is_left_out(name) && decls.finds_in_project(name)
    }
}

impl ImportSite {
    /// The modules the site names, as far as the code fixes them: `a.b` of `from a import b`.
    pub(super) fn modules_named(&self) -> impl Iterator<Item = Cow<'_, str>> {
        let named = match &self.modules {
            Answer::Known(named) => &named[..],
            Answer::Open => &[],
        };
        named.iter().filter_map(|named| match (named, &self.form) {
            (Named::Under(_), _) => None,
            (Named::Module(root), ImportForm::From(name)) if root.is_empty() => Some(name.into()),
            (Named::Module(m), ImportForm::From(name)) => Some(format!("{m}.{name}").into()),
            (Named::Module(module), _) => Some(module.into()),
        })
    }
}
