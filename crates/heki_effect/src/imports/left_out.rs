//! The modules of the project that no analyzed file defines, in the import graph an import contract
//! judges.

use super::{ImportForm, ImportGraph, ImportSite, ImportTargets, ModuleRef, Named};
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
            naming.into_iter().for_each(|m| graph.resolve(m, decls));
            graph.into_targets()
        })
    }

    /// Whether an analyzed file defines `m`, a module of the project.
    pub fn analyzes(&self, m: ModuleRef) -> bool {
        m.project().is_some_and(|m| m < self.module_count())
    }

    /// Whether the run leaves out `m`, a module below a package that an analyzed file defines.
    pub fn leaves_out_below_package(&self, m: ModuleRef) -> bool {
        let analyzed = |m: &ModuleRef| self.analyzes(*m);
        m.project().is_some() && !analyzed(&m) && self.parents(m).iter().any(analyzed)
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
