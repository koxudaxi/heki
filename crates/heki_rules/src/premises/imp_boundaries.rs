//! Premises of `IMP201` (`import-boundary-violation`).

use super::{Closer, OpenCause, Premise};

pub const JUDGED_IMPORTER: Premise = Premise {
    name: "Judged importer",
    states: "the module holding the import is one the contract's `importers` names (every module without the key) and no module pattern of `exclude` does",
    decided_in: &["heki_rules::imp_rules::ImportContracts::judging"],
};

pub const MODULE_LOADED: Premise = Premise {
    name: "Module loaded",
    states: "the import statically resolves to that module against the project's modules (or a read with `module-reads` resolves to that module), and with `reach`, a chain of counted imports leads to it",
    decided_in: &["heki_effect::imports::ImportGraph::target"],
};

pub const BREAKS_THE_CONTRACT: Premise = Premise {
    name: "Breaks the contract",
    states: "the module breaks `forbid-imports`, `allow-imports`, `entry-packages`, or `relative-imports` with no `exclude` import pair accepting it, and every resolved target of a by-name import breaks the contract",
    decided_in: &["heki_rules::imp_rules::ImportContracts::judge"],
};

pub const AMBIGUOUS_MODULE_READ: OpenCause = OpenCause {
    id: "ambiguous-module-read",
    premise: &MODULE_LOADED,
    states: "the expression read with `module-reads` may hold a value other than that module",
    closer: Closer::Code,
};

pub const AMBIGUOUS_PACKAGE_OR_SUBMODULE: OpenCause = OpenCause {
    id: "ambiguous-package-or-submodule",
    premise: &MODULE_LOADED,
    states: "the `from` import may resolve to an allowed submodule rather than the forbidden package alone",
    closer: Closer::Code,
};

pub const AMBIGUOUS_SPELLING: OpenCause = OpenCause {
    id: "ambiguous-spelling",
    premise: &BREAKS_THE_CONTRACT,
    states: "the by-name import has both an absolute spelling and an allowed relative spelling for that module",
    closer: Closer::Code,
};
