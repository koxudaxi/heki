//! Resolved targets of import sites and strict-hook view over [`ImportGraph`].

use super::{ImportFailure, ImportGraph, ModuleRef};
use std::borrow::Cow;

/// How a package `__getattr__` hook leaves a resolved submodule target open for strict checks.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum HookOpen {
    /// `from <pkg> import <name>` where an unproved hook (or already-bound submodule) leaves
    /// whether the package or its submodule is taken open (`None` for the root package).
    Ambiguous {
        package: Option<u32>,
        submodule: String,
    },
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
        let (_, target) = self.sites(m)?.get(j)?;
        match self.hook_open.get(&(m, j)) {
            Some(HookOpen::Ambiguous {
                package: Some(pkg),
                submodule,
            }) => Some(Cow::Owned(Target::PackageOrSubmodule {
                package: ModuleRef::Project(*pkg),
                submodule: submodule.clone(),
            })),
            Some(HookOpen::Ambiguous { package: None, .. }) => Some(Cow::Owned(Target::Open)),
            _ => Some(Cow::Borrowed(target)),
        }
    }
}
