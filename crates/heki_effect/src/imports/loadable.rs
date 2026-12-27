//! The modules the imports of a project may load, by name: what a run looks for among the files
//! it does not analyze.

use super::{ImportForm, ImportGraph, ModuleRef, Named, ProjectModules, Target, Timing};
use crate::ProjectIndex;
use crate::resolver::{ProjectDecls, packages_above};
use heki_ir::walk::Answer;
use std::borrow::Cow;
use std::collections::BTreeSet;

impl ImportGraph<'_> {
    /// The module that a site of `target` imports and what loading it runs, outermost first: the
    /// packages above it, and the module itself unless it is [`Target::Missing`].
    pub fn loaded_by<'t>(&'t self, target: &'t Target) -> Option<(&'t str, Vec<ModuleRef>)> {
        if let Target::Missing(name) = target {
            return Some((name, self.packages_above(name, false)));
        }
        let m = target.certain()?;
        let loaded = self.parents(m).into_iter().chain([m]);
        Some((self.name(m), loaded.collect()))
    }

    /// The parent packages importing the module `m` of a site loads first, outermost first:
    /// those of the project's that the project has, and every one outside it.
    pub fn parents(&self, m: ModuleRef) -> Vec<ModuleRef> {
        self.packages_above(self.name(m), matches!(m, ModuleRef::External(_)))
    }

    /// The packages above the module `name`, one of the project or `external`, outermost first.
    fn packages_above(&self, name: &str, external: bool) -> Vec<ModuleRef> {
        let module = |package| {
            if external {
                return (self.targets.external_id(package)).map(ModuleRef::External);
            }
            let analyzed = self.module(package).map(ModuleRef::Project);
            analyzed.or_else(|| self.left_out(package))
        };
        packages_above(name).filter_map(module).collect()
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
                    Some(vec![name.to_string()])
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
