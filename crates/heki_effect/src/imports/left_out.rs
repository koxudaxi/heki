//! The modules of the project that no analyzed file defines, in the import graph an import contract
//! judges.

use super::{ImportForm, ImportGraph, ImportSite, ModuleRef, Named};
use crate::resolver::ProjectDecls;
use heki_ir::walk::Answer;
use rustc_hash::FxHashSet;
use std::borrow::Cow;
use std::collections::BTreeSet;

impl ImportGraph<'_> {
    /// This graph with the modules its imports name and the run leaves out
    /// ([`ProjectDecls::leaves_out`]): modules of the project without import facts, as one heki could
    /// not read, whose names are not known. `None` when they name none.
    pub fn with_left_out(&self, decls: &ProjectDecls) -> Option<Self> {
        let resolved: BTreeSet<u32> = self.targets.resolved.keys().copied().collect();
        let facts = resolved.iter().filter_map(|&m| self.imported(m));
        let sites = facts.flat_map(|facts| &facts.sites);
        let named: FxHashSet<Cow<'_, str>> = sites.flat_map(ImportSite::modules_named).collect();
        let along = named.iter().flat_map(|name| decls.left_out_along(name));
        let left_out: BTreeSet<String> = along.collect();
        (!left_out.is_empty()).then(|| {
            let mut graph = Self::unresolved(self.index, self.modules.clone());
            graph.targets.to_mut().left_out = left_out.into_iter().collect();
            resolved.into_iter().for_each(|m| graph.resolve(m, decls));
            graph
        })
    }

    /// Whether an analyzed file defines `m`, a module of the project.
    pub fn analyzes(&self, m: ModuleRef) -> bool {
        m.project().is_some_and(|m| m < self.module_count())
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
