//! Resolved targets of import sites and strict-hook view over [`ImportGraph`].

use super::{ImportFailure, ImportForm, ImportGraph, ModuleRef};
use std::borrow::Cow;

/// How a package `__getattr__` hook leaves a resolved submodule target open for strict checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum HookOpen {
    /// The hook may intercept the import (or an earlier submodule import may bypass a plain hook).
    Ambiguous,
    /// A plain hook serves the name, but the package loads another project module before defining
    /// the hook so imports running during package load still take the submodule.
    BeforeHook,
}

/// Resolved targets of every module's import sites (`None` for a module left without facts), by
/// module in the graph's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportTargets {
    pub(super) externals: Vec<String>,
    pub(super) sites: Vec<Option<Vec<Target>>>,
    /// `(module, site, kind)` entries where a package `__getattr__` hook leaves the target open.
    pub(super) hook_open: Vec<(u32, usize, HookOpen)>,
}

/// What one import site loads ([`ImportGraph::target_with_hook`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// This module, after its parent packages.
    Module(ModuleRef),
    /// `from a import c` where heki cannot tell whether `c` is the submodule `a.c` (an
    /// external package, or a project package that binds `c` before the submodule is
    /// imported, `ProjectDecls::from_import`): `a` loads either way.
    PackageOrSubmodule {
        package: ModuleRef,
        submodule: String,
    },
    /// A by-name import of one of these.
    AnyOf(Vec<Target>),
    /// Some module whose name starts with this text.
    Under(String),
    /// A module below a project package that the project does not have (a type checker
    /// reports it), or, empty, a relative import climbing past its top-level package: the
    /// import fails.
    Missing(String),
    /// Nothing heki can name: a name the code does not fix, or a module the import may find
    /// inside or outside the project.
    Open,
}

impl Target {
    /// The module the site certainly loads: its module, or the package of a `from` import.
    pub fn certain(&self) -> Option<ModuleRef> {
        match self {
            Self::Module(m) | Self::PackageOrSubmodule { package: m, .. } => Some(*m),
            _ => None,
        }
    }

    /// The failure the site raises whenever it runs: of a module a project package does not
    /// have, `ModuleNotFoundError`; of a relative import climbing past its top-level package,
    /// a plain `ImportError`.
    pub fn failure(&self) -> Option<ImportFailure> {
        match self {
            Self::Missing(name) if name.is_empty() => Some(ImportFailure::AnyImportError),
            Self::Missing(_) => Some(ImportFailure::MissingModule),
            _ => None,
        }
    }
}

impl ImportGraph<'_> {
    /// Whether site `j` of module `m` targets a submodule whose package has a plain `__getattr__`
    /// serving that name, defined after the package may load another project module.
    pub fn hook_before(&self, m: u32, j: usize) -> bool {
        self.hook_open.get(&(m, j)) == Some(&HookOpen::BeforeHook)
    }

    /// What site `j` of module `m` loads with unproved package `__getattr__` hooks kept open:
    /// returns `PackageOrSubmodule` for nested packages or `Open` for the root package instead
    /// of assuming the submodule loads.
    pub fn strict_target(&self, m: u32, j: usize) -> Option<Cow<'_, Target>> {
        let (site, target) = self.sites(m)?.get(j)?;
        if self.hook_open.get(&(m, j)) != Some(&HookOpen::Ambiguous) {
            return Some(Cow::Borrowed(target));
        }
        let Target::Module(ModuleRef::Project(id)) = target else {
            return Some(Cow::Borrowed(target));
        };
        let mod_name = &self.modules[*id as usize];
        // When `hook_gives` returned the package itself, an earlier `import pkg.sub` can still
        // bind `sub` on `pkg.__dict__` and bypass `__getattr__`, so keep both alternatives open.
        if let ImportForm::From(name) = &site.form
            && self.module(&format!("{mod_name}.{name}")).is_some()
        {
            return Some(Cow::Owned(Target::PackageOrSubmodule {
                package: ModuleRef::Project(*id),
                submodule: format!("{mod_name}.{name}"),
            }));
        }
        let open = mod_name
            .rsplit_once('.')
            .and_then(|(pkg, _)| self.module(pkg))
            .map_or(Target::Open, |pkg| Target::PackageOrSubmodule {
                package: ModuleRef::Project(pkg),
                submodule: mod_name.clone(),
            });
        Some(Cow::Owned(open))
    }
}
