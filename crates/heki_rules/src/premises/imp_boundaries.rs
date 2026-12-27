//! Premises of `IMP201` (`import-boundary-violation`).

use super::{Closer, OpenCause, Premise};

pub const JUDGED_IMPORTER: Premise = Premise {
    name: "Judged importer",
    states: "the module holding the import is one the contract's `importers` names (every module without the key) and no module pattern of `exclude` does",
    decided_in: &["heki_rules::imp_rules::ImportContracts::judging"],
};

pub const MODULE_LOADED: Premise = Premise {
    name: "Module loaded",
    states: "an `import` or `from` statement loads the one file of the project that has the module's name, wherever the code reaches it, and with `reach`, so does each step of the chain of counted imports that leads to it",
    decided_in: &[
        "heki_effect::imports::ImportGraph::target",
        "heki_effect::imports::ImportGraph::unproved",
        "heki_rules::imp_rules::tier",
    ],
};

pub const BREAKS_THE_CONTRACT: Premise = Premise {
    name: "Breaks the contract",
    states: "the module breaks `forbid-imports`, `allow-imports`, `entry-packages`, or `relative-imports` with no `exclude` import pair accepting it",
    decided_in: &["heki_rules::imp_rules::ImportContracts::judge"],
};

pub const IMPORT_BY_NAME: OpenCause = OpenCause {
    id: "import-by-name",
    premise: &MODULE_LOADED,
    states: "a call on the way imports by a name",
    closer: Closer::Code,
};

pub const MODULE_READ: OpenCause = OpenCause {
    id: "module-read",
    premise: &MODULE_LOADED,
    states: "the report is of a value read with `module-reads`, which is no import",
    closer: Closer::Code,
};

pub const NO_ONE_FILE: OpenCause = OpenCause {
    id: "no-one-file",
    premise: &MODULE_LOADED,
    states: "Python may find another file under the name of an import on the way than the one heki takes: two files have it, a directory above the importer or the standard library does, a package above it is in another directory, the project root is a package, the importer may change the import system, a file of the project names `sys.set_lazy_imports`, or a class changes the name",
    closer: Closer::Code,
};

pub const OUTSIDE_THE_PROJECT: OpenCause = OpenCause {
    id: "outside-the-project",
    premise: &MODULE_LOADED,
    states: "an import on the way names a module that no analyzed file of the project defines",
    closer: Closer::None,
};

pub const PACKAGE_OR_SUBMODULE: OpenCause = OpenCause {
    id: "package-or-submodule",
    premise: &MODULE_LOADED,
    states: "`from package import name` on the way may take the submodule or a value of the package",
    closer: Closer::Code,
};

pub const CONDITIONAL_IMPORT: OpenCause = OpenCause {
    id: "conditional-import",
    premise: &MODULE_LOADED,
    states: "an import on the way stands in an `if`, `try`, `match`, loop, or `with` statement, in a class body, or after a statement that may return from the function, is lazy, or is a later step in a function",
    closer: Closer::Code,
};

pub const ALLOWED_SUBMODULE: OpenCause = OpenCause {
    id: "allowed-submodule",
    premise: &BREAKS_THE_CONTRACT,
    states: "the report names the submodule of a `from` import, which the contract allows, for its package, which breaks it and is loaded first",
    closer: Closer::None,
};
