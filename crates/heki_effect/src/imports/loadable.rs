//! The modules the imports of a project may load, by name: what a run looks for among the files
//! it does not analyze.

use super::{ImportForm, ImportGraph, ModuleRef, Named, Target, Timing};
use crate::FileSummary;
use crate::resolver::ProjectDecls;
use heki_ir::walk::Answer;
use std::collections::BTreeSet;

impl ImportGraph<'_> {
    /// The module that a site of `target` imports and what loading it runs, outermost first: the
    /// packages above it, and the module itself unless no analyzed file defines it.
    pub fn loaded_by<'t>(&'t self, target: &'t Target) -> Option<(&'t str, Vec<ModuleRef>)> {
        if let Target::Missing(name) = target {
            let above = (name.match_indices('.')).filter_map(|(i, _)| self.module(&name[..i]));
            return Some((name, above.map(ModuleRef::Project).collect()));
        }
        let m = target.certain()?;
        let loaded = self.parents(m).into_iter().chain([m]);
        Some((self.name(m), loaded.collect()))
    }

    /// The modules each import of `files` that runs may load, deepest first, each list once:
    /// `a.b` and then `a` of a `from a import b` that may take the submodule, and `a` alone where
    /// the project says that `b` is a name of it ([`Self::target`]). An import of a name the code
    /// does not fix gives none: it may load any module.
    pub fn loadable<'i>(
        files: impl IntoIterator<Item = &'i FileSummary>,
        decls: &ProjectDecls,
    ) -> BTreeSet<Vec<String>> {
        let files: Vec<&FileSummary> = files.into_iter().collect();
        // Every file, also one that shares its module name with the owner of the module.
        let mut graph = ImportGraph::resolving(files.iter().copied(), decls, |_| false);
        let mut found = BTreeSet::new();
        for site in (files.iter().filter_map(|f| f.imports())).flat_map(|i| &i.sites) {
            let Answer::Known(named) = &site.modules else {
                continue;
            };
            if site.timing == Answer::Known(Timing::TypeChecking) {
                continue;
            }
            if let Target::Module(m @ ModuleRef::Project(_)) = graph.target(site, decls) {
                found.insert(vec![graph.name(m).to_owned()]);
                continue;
            }
            found.extend(named.iter().filter_map(|named| match (named, &site.form) {
                (Named::Under(_), _) => None,
                (Named::Module(root), ImportForm::From(name)) if root.is_empty() => {
                    Some(vec![name.clone()])
                }
                (Named::Module(module), ImportForm::From(name)) => {
                    Some(vec![format!("{module}.{name}"), module.clone()])
                }
                (Named::Module(module), _) => Some(vec![module.clone()]),
            }));
        }
        found
    }
}
