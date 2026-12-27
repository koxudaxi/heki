//! The modules of the project whose files the run leaves out, as modules that imports load. The
//! import contracts judge them. For the rules that follow what a module runs, whose file heki must
//! have read, they stay names that no analyzed file defines.

use super::{ImportGraph, ModuleRef, Target};
use crate::resolver::{FromImport, ProjectDecls, packages_above};

impl ImportGraph<'_> {
    /// The graph with the modules that the run leaves out ([`ModuleRef::LeftOut`]): what an import
    /// of one loads, and the packages it loads first.
    pub fn with_left_out(mut self) -> Self {
        self.left_out = true;
        self
    }

    /// What each site of the project module `m` loads, without the modules that the run leaves out.
    pub fn analyzed_targets(&self, m: u32) -> &[Target] {
        self.targets.of(m, false).unwrap_or_default()
    }

    /// `targets` with the modules that the run leaves out; `None` without one.
    pub(super) fn finding_left_out(
        &mut self,
        targets: &[Target],
        decls: &ProjectDecls,
    ) -> Option<Vec<Target>> {
        let mut with_left_out = None;
        for (place, target) in targets.iter().enumerate() {
            if let Some(left_out) = self.left_out_target(target, decls) {
                with_left_out.get_or_insert_with(|| targets.to_vec())[place] = left_out;
            }
        }
        with_left_out
    }

    /// `target` when the run leaves out the module it names, having named the packages above it that
    /// the run leaves out for [`Self::parents`].
    fn left_out_target(&mut self, target: &Target, decls: &ProjectDecls) -> Option<Target> {
        let name = match target {
            Target::AnyOf(targets) => {
                return self.finding_left_out(targets, decls).map(Target::AnyOf);
            }
            Target::Module(module) => self.name(ModuleRef::Project(module.project()?)).to_owned(),
            Target::Missing(name)
            | Target::PackageOrSubmodule {
                package: ModuleRef::Project(_),
                submodule: name,
            } => name.clone(),
            _ => return None,
        };
        for package in packages_above(&name) {
            self.left_out_module(package, decls);
        }
        // The package may give the name otherwise.
        if let Target::PackageOrSubmodule { .. } = target
            && let Some((package, taken)) = name.rsplit_once('.')
            && (decls.from_import(package, taken) != FromImport::Submodule
                || self.hook_gives(package, taken, decls))
        {
            return None;
        }
        self.left_out_module(&name, decls).map(Target::Module)
    }

    /// The module `name`, when the run leaves it out.
    fn left_out_module(&mut self, name: &str, decls: &ProjectDecls) -> Option<ModuleRef> {
        let left_out = self.module(name).is_none() && decls.is_left_out(name);
        left_out.then(|| {
            let targets = self.targets.to_mut();
            let id = targets.external(name);
            targets.left_out.insert(id);
            ModuleRef::LeftOut(id)
        })
    }

    /// The module `name` that the run leaves out, once an import has named it.
    pub(super) fn left_out(&self, name: &str) -> Option<ModuleRef> {
        (self.targets.external_id(name))
            .filter(|id| self.left_out && self.targets.left_out.contains(id))
            .map(ModuleRef::LeftOut)
    }
}
