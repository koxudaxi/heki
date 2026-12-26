//! What the project's code does to the import system, by what a claim about imports needs of it:
//! that modules load in the order the import graph gives ([`ImportGraph::may_load_dynamically`]),
//! or only that an import finds what the installation has ([`ImportGraph::may_change_finds`]).

use super::ImportGraph;
use heki_ir::walk::{Answer, Budget};
use serde::{Deserialize, Serialize};

/// What code may do to the import system. Each change includes the one before.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ImportChange {
    /// Nothing: imports find the modules heki names, and run where it places them.
    #[default]
    None,
    /// It may load, reload or replace a module where the import graph shows no import: it calls or
    /// hands on a loader of `importlib`, `pkgutil` or `runpy`, hands on the import function, or
    /// stores an object's `__class__`, which gives a module object another class.
    Order,
    /// It may also make an import find another module, or run at another time: it uses a table of
    /// the import system (`sys.modules`, `sys.path`, ...) other than to read it, which includes
    /// handing it to any code heki does not know only reads it, replaces the import function,
    /// patches any of them, switches lazy imports on or filters them, or runs code heki does not
    /// see.
    Finds,
}

impl ImportChange {
    pub(crate) fn is_none(&self) -> bool {
        *self == Self::None
    }
}

impl std::ops::BitOrAssign for ImportChange {
    fn bitor_assign(&mut self, other: Self) {
        *self = (*self).max(other);
    }
}

impl ImportGraph<'_> {
    /// Whether code that loading any of the project modules `starts` runs may load modules in
    /// ways the graph does not follow ([`ImportChange::Order`]), in any module [`Self::any_run`]
    /// visits.
    pub fn may_load_dynamically(
        &self,
        starts: impl IntoIterator<Item = u32>,
        budget: &Budget,
    ) -> Answer<bool> {
        self.any_run(starts, true, budget, |m| self.may(m, ImportChange::Order))
    }

    /// Whether code of a project module that an installation may have (`installed`) may change what
    /// an import finds, or when it runs ([`ImportChange::Finds`]). A load by a name heki cannot
    /// read changes neither. It may run any of these modules, so all of them are asked.
    pub fn may_change_finds(&self, installed: impl Fn(u32) -> bool) -> bool {
        (0..self.module_count()).any(|m| installed(m) && self.may(m, ImportChange::Finds))
    }

    /// Whether code of the project module `m` may do `change`: one heki has no import facts of may.
    fn may(&self, m: u32, change: ImportChange) -> bool {
        self.facts(m).is_none_or(|facts| facts.change >= change)
    }
}
