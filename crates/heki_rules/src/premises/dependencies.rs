//! The premises of `IMP302`, a distribution of an extra loaded with the package, and what leaves
//! them open.

use super::{Closer, OpenCause, Premise};

pub const BASE_MODULE: Premise = Premise {
    name: "Base module",
    states: "the module whose load runs the import is a base module: a top-level package module of the package code, unless an entry point names it or a script entry point names a module in it, and it is not the project's own import package",
    decided_in: &["heki_rules::imp_rules::dependencies::starts"],
};

pub const OF_A_COMMAND: OpenCause = OpenCause {
    id: "command-module",
    premise: &BASE_MODULE,
    states: "only a module a script entry point names, or a package holding one that is not the project's own import package, runs the import as it loads: the command may be one of the extra, which `pyproject.toml` does not say",
    closer: Closer::None,
};

pub const LOAD_CHAIN: Premise = Premise {
    name: "Load chain",
    states: "the reported import, and each import leading to it from the base module, is in a module body (or a class body it runs, or a constant by-name import there), runs on every path through it, is no lazy import (assuming the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`), and loads the module shown, its parent packages first; the base module and each module entered is package code, which the build ships, and heki reads the build",
    decided_in: &[
        "heki_effect::imports::ImportGraph::loaded_from",
        "heki_effect::code_kind::code_kind",
    ],
};

pub const MAY_NOT_SHIP: OpenCause = OpenCause {
    id: "not-package-module",
    premise: &LOAD_CHAIN,
    states: "the base module or a module the chain enters is no package code heki can tell: the build leaves it out, it is a test module or a member of a workspace, or heki does not read the build, which may leave modules out or rename them (another backend, a `setup.py`, a `setup.cfg` that configures setuptools, or a setting that may add files to the wheel, rename them or take them out), so the installation may lack it",
    closer: Closer::None,
};

pub const UNHANDLED_FAILURE: Premise = Premise {
    name: "Unhandled failure",
    states: "no handler may take the `ModuleNotFoundError` of the reported import or of an import leading to it, which a module that is not installed raises, and no handler raises it again as the project's own failure (an install hint)",
    decided_in: &["heki_effect::imports::ImportSite::fails_unannounced"],
};

pub const NOT_REFUSED_BEFORE: Premise = Premise {
    name: "Not refused before",
    states: "nothing the load may run before the reported import may refuse what the project lacks: an import, in a module body, a class body or a function, below a handler that may take its failure and do more than let the code after it run on, a lazy one, or one heki cannot tell the module of; a clause that may name an import error and does such more, whatever its `try` runs; a call that looks for a module or a distribution (`importlib.util.find_spec`, `importlib.find_loader`, `pkgutil.find_loader`, `version` and `distribution` of `importlib.metadata` or `importlib_metadata`, `get_distribution` and `require` of `pkg_resources`); and a `raise`, an `assert`, or a call that ends the process, in a module or class body, or in any function of a module with a clause that may name an import error",
    decided_in: &["heki_effect::imports::ImportGraph::first_refusals"],
};

pub const MAY_REFUSE_BEFORE: OpenCause = OpenCause {
    id: "earlier-refusal",
    premise: &NOT_REFUSED_BEFORE,
    states: "the load may run such code first, where the project may end it with a message of its own: the reported import then never runs",
    closer: Closer::Code,
};

pub const EXTRA_DISTRIBUTION: Premise = Premise {
    name: "Distribution",
    states: "the project declares at least one of the distributions that may provide the imported module, and each of them in an extra: those `[tool.heki.imports] module-distributions` lists for it or a package holding it, else the catalog's and those named like it or a package holding it",
    decided_in: &[
        "heki_effect::imports::Distributions::providing",
        "heki_effect::imports::Distributions::declared_only",
    ],
};

pub const NO_COPY: Premise = Premise {
    name: "No copy",
    states: "without `module-distributions`, the project holds no module or package of the imported module's top-level name in a directory without `__init__.py`, which a `sys.path` entry may name",
    decided_in: &[
        "heki_effect::imports::ImportGraph::loose_names",
        "heki_effect::imports::Distributions::providing",
    ],
};

pub const KNOWN_DEPENDENCIES: Premise = Premise {
    name: "Known dependencies",
    states: "the project's `pyproject.toml` has a `[project]` or `[tool.poetry]` table, and `[project] dynamic` lists neither `dependencies` nor `optional-dependencies`",
    decided_in: &["heki_effect::imports::Distributions::of"],
};

pub const NOT_INSTALLED_OTHERWISE: Premise = Premise {
    name: "Not installed otherwise",
    states: "installing the package as the `uv.lock` beside its `pyproject.toml` resolves, without extras and development groups, installs no distribution that provides the imported module: none of its dependencies provides it, nor a distribution one of them installs with it (a requirement whose marker is false on every Python `requires-python` admits installs nothing); without dependencies no lock is needed",
    decided_in: &[
        "heki_env::HekiConfig::read_uv_lock",
        "heki_effect::imports::Distributions::declared_only",
    ],
};

pub const NO_LOCK: OpenCause = OpenCause {
    id: "no-lock",
    premise: &NOT_INSTALLED_OTHERWISE,
    states: "the project has dependencies and no `uv.lock` that goes with its `pyproject.toml`, so heki knows only some of what installing them installs (the catalog's `requires` rows): a distribution one of them installs with it may provide the imported module",
    closer: Closer::None,
};

pub const OTHER_BUILD: OpenCause = OpenCause {
    id: "other-build",
    premise: &NOT_INSTALLED_OTHERWISE,
    states: "a distribution installed with the package is named after the extra's (`tensorflow-cpu` for `tensorflow`): it may be another build of it, with the same modules",
    closer: Closer::None,
};

pub const UNCHANGED_IMPORTS: Premise = Premise {
    name: "Unchanged imports",
    states: "no code of a project module that an installation may have changes what an import finds, or when it runs: none uses the import system's tables (`sys.modules`, `sys.path`, `sys.meta_path`, `sys.path_hooks`, `sys.path_importer_cache`) but to read them, changes a package's `__path__`, replaces the import function, calls or hands on `site.addsitedir`, `sys.set_lazy_imports`, `sys.set_lazy_imports_filter`, `runpy.run_path` or a loader of `importlib.machinery` or `imp`, or runs code by `exec` or `eval`",
    decided_in: &["heki_effect::imports::ImportGraph::may_change_finds"],
};

pub const MAY_CHANGE_IMPORTS: OpenCause = OpenCause {
    id: "changed-imports",
    premise: &UNCHANGED_IMPORTS,
    states: "code of the project that an installation may have changes a table of the import system or hands it on, replaces the import function, adds a directory to search, switches lazy imports on or filters them, or runs code heki does not see: the import may find another module, or wait for the first use of its name",
    closer: Closer::Code,
};
