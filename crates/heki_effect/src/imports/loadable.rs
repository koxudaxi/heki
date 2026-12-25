//! The modules the imports of a project may load, by name: what a run looks for among the files
//! it does not analyze.

use super::{ImportForm, ImportGraph, ModuleRef, ProjectModules, Target, Timing};
use crate::ProjectIndex;
use crate::resolver::ProjectDecls;
use heki_ir::walk::Answer;
use std::borrow::Cow;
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

    /// The modules each import of the files of `index` that runs may load, deepest first, each list once:
    /// `a.b` and then `a` of a `from a import b` that may take the submodule, and `a` alone where
    /// the project says that `b` is a name of it ([`Self::target`]). An import of a name the code
    /// does not fix gives none: it may load any module.
    pub fn loadable(index: &ProjectIndex, decls: &ProjectDecls) -> BTreeSet<Vec<String>> {
        let modules = Cow::Owned(ProjectModules::of(index));
        let mut graph = ImportGraph::unresolved(index, modules);
        let mut found = BTreeSet::new();
        // Every file, also one that shares its module name with the owner of the module.
        for site in (index.files.values().filter_map(|f| f.imports())).flat_map(|i| &i.sites) {
            if site.timing == Answer::Known(Timing::TypeChecking) {
                continue;
            }
            if let Target::Module(m @ ModuleRef::Project(_)) = graph.target(site, decls) {
                found.insert(vec![graph.name(m).to_owned()]);
                continue;
            }
            found.extend(site.modules_named().map(|name| {
                let above = name.rsplit_once('.').map(|(above, _)| above.to_owned());
                let above = above.filter(|_| matches!(site.form, ImportForm::From(_)));
                std::iter::once(name.into_owned()).chain(above).collect()
            }));
        }
        found
    }
}
