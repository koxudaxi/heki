//! Allowance entries that allowed no access (`unused-allowances`), end to end through the real
//! binary: which entries of the owner contracts' allowing keys count as used, what a report
//! says, and which runs judge them.

mod common;

use common::Project;

const CONFIG: &str = "\
class Config:
    def __init__(self) -> None:
        self.debug = False

    def reset(self) -> None:
        self.debug = False

    def show(self) -> str:
        return str(self.debug)
";

/// `load` writes through a private helper, `main` only calls `apply`, which writes, and
/// `migrate` calls `patch`, which `handler` calls too: `patch` is reported, so `migrate`
/// allows nothing. `audit` writes nothing at all.
const SETUP: &str = "\
from pkg.config import Config


def _set(cfg: Config) -> None:
    cfg.debug = True


def load(cfg: Config) -> None:
    _set(cfg)


def apply(cfg: Config) -> None:
    cfg.debug = True


def main() -> None:
    apply(Config())


def patch(cfg: Config) -> None:
    cfg.debug = False


def migrate(cfg: Config) -> None:
    patch(cfg)


def handler(cfg: Config) -> None:
    patch(cfg)


def audit(cfg: Config) -> str:
    return cfg.show()
";

/// The project, with `key` (the `unused-allowances` line, or nothing) in the contract and
/// `lint` in `[tool.heki.lint]`.
fn project(name: &str, key: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n{lint}\n\
             [tool.heki.groups]\nold = {{ reason = \"Kept for the 1.x data.\", entries = [\"pkg.setup:migrate\"] }}\n\n\
             [[tool.heki.write-owners]]\nname = \"config-writes\"\ntargets = [\"pkg.config.Config.debug\"]\n\
             allowed-writers = [\"pkg.setup:load\", \"pkg.setup:main\", \"@old\", \"pkg.setup:audit\"]\n\
             exempt-methods = [\"reset\", \"Config.reset\", \"__deepcopy__\"]\n{key}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/config.py", CONFIG)
    .write("pkg/setup.py", SETUP);
    p
}

/// The reports of unused allowances in `stderr`, without the places.
fn unused(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter(|l| l.ends_with("allowed no access in the analyzed files"))
        .map(|l| match l.find(" (from ") {
            Some(start) => format!("{} allowed no access", &l[..start]),
            None => l.to_owned(),
        })
        .collect()
}

#[test]
fn an_entry_that_allowed_no_access_is_reported() {
    let p = project(
        "unused_allowances_error",
        "unused-allowances = \"error\"",
        "",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-writers` entry `pkg.setup:migrate` of write-owners `config-writes` allowed no access",
            "error: `allowed-writers` entry `pkg.setup:audit` of write-owners `config-writes` allowed no access",
            "error: `exempt-methods` entry `__deepcopy__` of write-owners `config-writes` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
    // `patch` runs outside the allowed writers, so it stays reported.
    assert!(stdout.contains("`patch` writes"), "{stdout}");
}

#[test]
fn a_report_names_the_group_its_reason_and_the_contract() {
    let p = project(
        "unused_allowances_places",
        "unused-allowances = \"warning\"",
        "",
    );
    let (_, _, stderr) = p.heki(&["check"]);
    let line = stderr
        .lines()
        .find(|l| l.contains("`pkg.setup:migrate`") && l.contains("allowed no access"))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert_eq!(
        line,
        "warning: `allowed-writers` entry `pkg.setup:migrate` of write-owners `config-writes` \
         (from group `old` at pyproject.toml:8, reason \"Kept for the 1.x data.\"; contract at \
         pyproject.toml:10) allowed no access in the analyzed files"
    );
}

#[test]
fn a_warning_does_not_fail_the_run_and_the_default_reports_nothing() {
    let p = project(
        "unused_allowances_warning",
        "unused-allowances = \"warning\"",
        "fail-on = \"error\"",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert_eq!(code, 0, "{stderr}");

    let p = project("unused_allowances_default", "", "fail-on = \"error\"");
    let (code, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_defaults_table_turns_it_on() {
    let p = project("unused_allowances_defaults", "", "");
    let text = p.read("pyproject.toml");
    p.write(
        "pyproject.toml",
        &format!("{text}\n[tool.heki.write-owners-defaults]\nunused-allowances = \"error\"\n"),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert_eq!(code, 1, "{stderr}");
}

/// A file the paths leave out may hold the access an entry allows: a run that leaves out the
/// module an entry names does not judge it. `--touched` analyzes the whole project, so an entry
/// used outside the touched files is used.
#[test]
fn a_run_that_leaves_out_an_entrys_module_does_not_judge_it() {
    let p = project(
        "unused_allowances_partial",
        "unused-allowances = \"error\"",
        "",
    );
    p.write("pkg/other/__init__.py", "")
        .write("pkg/other/tool.py", "def run() -> None:\n    pass\n");
    let (_, _, stderr) = p.heki(&["check", "pkg/other"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    let (code, _, stderr) = p.heki(&["check", "--touched", "pkg/other/tool.py"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert!(
        !stderr.contains("`pkg.setup:load`"),
        "load writes in a file outside --touched: {stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

/// A run over some paths judges the entries naming code only in the modules the paths hold:
/// `tests` is left out, so a glob module part matching it (`*:audit`), an entry without
/// a module part (`setup.audit`, a dotted suffix of a name in any module), a bare method name, and
/// with `include-overrides` a method (its overrides may lie anywhere) stay unjudged. A run whose
/// files import a module left out judges nothing: a function they call may lie there.
#[test]
fn a_partial_run_judges_the_entries_naming_code_it_analyzes() {
    let p = project(
        "unused_allowances_partial_decided",
        "unused-allowances = \"error\"",
        "",
    );
    let text = (p.read("pyproject.toml"))
        .replace(
            "\"pkg.setup:audit\"]",
            "\"pkg.setup:audit\", \"pkg.*:audit\", \"*:audit\", \"setup.audit\"]",
        )
        .replace(
            "\"__deepcopy__\"]",
            "\"__deepcopy__\", \"pkg.config:Config.__copy__\"]",
        );
    p.write("pyproject.toml", &text)
        .write("tests/__init__.py", "")
        .write("tests/test_setup.py", "from pkg.setup import load\n");
    let entry = |key: &str, entry: &str| {
        format!("error: `{key}` entry `{entry}` of write-owners `config-writes` allowed no access")
    };
    let (code, _, stderr) = p.heki(&["check", "pkg"]);
    assert_eq!(
        unused(&stderr),
        [
            entry("allowed-writers", "pkg.setup:migrate"),
            entry("allowed-writers", "pkg.setup:audit"),
            entry("allowed-writers", "pkg.*:audit"),
            entry("exempt-methods", "pkg.config:Config.__copy__"),
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(unused(&stderr).len(), 7, "{stderr}");

    let overrides = text.replace(
        "unused-allowances = \"error\"",
        "unused-allowances = \"error\"\ninclude-overrides = true",
    );
    p.write("pyproject.toml", &overrides);
    let (_, _, stderr) = p.heki(&["check", "pkg"]);
    assert_eq!(
        unused(&stderr),
        [
            entry("allowed-writers", "pkg.setup:migrate"),
            entry("allowed-writers", "pkg.setup:audit"),
            entry("allowed-writers", "pkg.*:audit"),
        ],
        "{stderr}"
    );

    p.write("pkg/tools.py", "import tests.test_setup\n");
    let (_, _, stderr) = p.heki(&["check", "pkg"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

/// An analyzed file that names a module left out only under `if TYPE_CHECKING:` reaches the
/// target through its class: the partial run does not judge the entry, the whole run finds it
/// used.
#[test]
fn a_partial_run_naming_a_left_out_module_for_types_only_does_not_judge() {
    let p = Project::new("unused_allowances_partial_type_checking");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"items\"\ntargets = [\"core.model.Model.items\"]\n\
         allowed-writers = [\"pkg.ops:edit\"]\nunused-allowances = \"error\"\n",
    )
    .write("core/__init__.py", "")
    .write(
        "core/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/ops.py",
        "from __future__ import annotations\n\nfrom typing import TYPE_CHECKING\n\n\
         if TYPE_CHECKING:\n    from core.model import Model\n\n\n\
         def edit(m: Model) -> None:\n    m.items = [3]\n",
    );
    for paths in [&["check", "pkg"][..], &["check"]] {
        let (code, _, stderr) = p.heki(paths);
        assert!(unused(&stderr).is_empty(), "{paths:?}: {stderr}");
        assert_eq!(code, 0, "{paths:?}: {stderr}");
    }
}

/// `run` calls `edit` on a `Base`, and a left-out module may supply the override dispatch
/// reaches. A subclass in a module importing `pkg` (directly or through another left-out
/// module), or a class implementing an analyzed protocol, leaves the entry unjudged. Classes
/// whose bases lie outside the project, modules without classes, and test classes, which
/// production code never dispatches to, leave it judged.
#[test]
fn a_partial_run_does_not_judge_what_a_left_out_override_may_use() {
    let p = Project::new("unused_allowances_partial_dispatch");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"guarded\"\ntargets = [\"pkg.base.Base.guarded\"]\n\
         allowed-writers = [\"pkg.ops:run\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/base.py",
        "class Base:\n    def __init__(self) -> None:\n        self.guarded = 0\n\n\
         \x20   def edit(self, cfg: int) -> None:\n        pass\n",
    )
    .write(
        "pkg/ops.py",
        "from pkg.base import Base\n\n\ndef run(base: Base, cfg: int) -> None:\n    base.edit(cfg)\n",
    )
    .write("ext/__init__.py", "");
    let entry =
        "error: `allowed-writers` entry `pkg.ops:run` of write-owners `guarded` allowed no access";
    let judged = |p: &Project, used: bool| {
        let (code, _, stderr) = p.heki(&["check", "pkg"]);
        let expected: Vec<String> = if used { vec![] } else { vec![entry.to_owned()] };
        assert_eq!(unused(&stderr), expected, "{stderr}");
        assert_eq!(code, i32::from(!used), "{stderr}");
        let (code, _, stderr) = p.heki(&["check"]);
        assert_eq!(unused(&stderr).is_empty(), used, "{stderr}");
        code
    };
    let sub =
        "class Sub(Base):\n    def edit(self, cfg: int) -> None:\n        self.guarded = cfg\n";
    p.write(
        "ext/sub.py",
        &format!("from pkg.base import Base\n\n\n{sub}"),
    );
    assert_eq!(judged(&p, true), 0);
    p.write("ext/sub.py", "");
    p.write("ext/a.py", "from pkg.base import Base\n")
        .write("ext/b.py", &format!("from ext.a import Base\n\n\n{sub}"));
    assert_eq!(judged(&p, true), 0);
    p.write("ext/b.py", "");
    p.write(
        "ext/cases.py",
        "import unittest\n\nfrom pkg.ops import run\n\n\nclass Case(unittest.TestCase):\n    pass\n",
    )
    .write("tests/test_sub.py", &format!("from pkg.base import Base\n\n\n{sub}"));
    assert_eq!(judged(&p, false), 1);

    p.write(
        "pkg/base.py",
        "from typing import Protocol\n\n\nclass Base:\n    def __init__(self) -> None:\n        self.guarded = 0\n\n\n\
         class Editor(Protocol):\n    def edit(self, base: Base) -> None: ...\n",
    )
    .write(
        "pkg/ops.py",
        "from pkg.base import Base, Editor\n\n\ndef run(e: Editor, base: Base) -> None:\n    e.edit(base)\n",
    )
    .write(
        "ext/impl.py",
        "from pkg.base import Base\n\n\nclass Impl:\n    def edit(self, base: Base) -> None:\n        base.guarded = 1\n",
    );
    assert_eq!(judged(&p, true), 0);

    // A protocol whose `Protocol` base comes through a project module under another name.
    p.write("pkg/compat.py", "from typing import Protocol as P\n").write(
        "pkg/base.py",
        "from pkg.compat import P\n\n\nclass Base:\n    def __init__(self) -> None:\n        self.guarded = 0\n\n\n\
         class Editor(P):\n    def edit(self, base: Base) -> None: ...\n",
    );
    assert_eq!(judged(&p, true), 0);
}

/// How a partial run reads the bases of the classes of a left-out module importing `pkg`: a
/// base through an aliased import, a plain import, a star import, or an expression may be a
/// project class and leaves the entry unjudged, as does a file heki cannot parse. A builtin base,
/// a class of the module deriving from one, and a base from outside the project leave it judged.
/// With a pytest fixture among the analyzed functions, a left-out file that may define fixtures
/// leaves it unjudged.
#[test]
fn a_partial_run_reads_the_bases_of_left_out_classes() {
    let p = Project::new("unused_allowances_partial_bases");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"guarded\"\ntargets = [\"pkg.base.Base.guarded\"]\n\
         allowed-writers = [\"pkg.ops:run\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/base.py",
        "class Base:\n    def __init__(self) -> None:\n        self.guarded = 0\n\n\
         \x20   def edit(self, cfg: int) -> None:\n        pass\n",
    )
    .write(
        "pkg/ops.py",
        "from pkg.base import Base\n\n\ndef run(base: Base, cfg: int) -> None:\n    base.edit(cfg)\n",
    )
    .write("ext/__init__.py", "");
    let reported = |p: &Project| {
        let (_, _, stderr) = p.heki(&["check", "pkg"]);
        !unused(&stderr).is_empty()
    };
    let shapes = [
        (
            "import pkg.base as b\n\n\nclass S(b.Base):\n    pass\n",
            false,
        ),
        (
            "import pkg.base\n\n\nclass S(pkg.base.Base):\n    pass\n",
            false,
        ),
        (
            "from pkg.base import *\n\n\nclass S(Base):\n    pass\n",
            false,
        ),
        ("import pkg\n\n\nclass S(pkg.make()):\n    pass\n", false),
        ("import pkg\n\n\nclass S(Unknown):\n    pass\n", false),
        ("import pkg\n\nclass S(:\n", false),
        (
            "import pkg\nfrom collections import OrderedDict\n\n\n\
             class E(Exception):\n    pass\n\n\nclass F(E):\n    pass\n\n\n\
             class D(OrderedDict):\n    pass\n",
            true,
        ),
    ];
    for (source, judged) in shapes {
        p.write("ext/x.py", source);
        assert_eq!(reported(&p), judged, "{source}");
    }
    p.write("ext/x.py", "");
    assert!(reported(&p));

    p.write(
        "pkg/fixtures.py",
        "import pytest\n\n\n@pytest.fixture\ndef cfg() -> int:\n    return 1\n",
    );
    assert!(reported(&p));
    p.write("ext/x.py", "# A fixture could live here.\n");
    assert!(!reported(&p));
}

/// A run over some paths whose count of the files below the root stops early cannot tell
/// whether the paths leave a file out, so it judges neither unused allowances nor entries that
/// match nothing.
#[test]
fn a_run_whose_count_of_files_stops_early_does_not_judge() {
    let p = project(
        "unused_allowances_census",
        "unused-allowances = \"error\"",
        "",
    );
    let text = p.read("pyproject.toml");
    p.write(
        "pyproject.toml",
        &format!(
            "{text}\n[[tool.heki.write-owners]]\nname = \"gone-writes\"\n\
             targets = [\"pkg.config.Config.gone\"]\n"
        ),
    );
    for i in 0..10_000 {
        p.write(&format!("aa/f{i:05}.txt"), "");
    }
    let (_, _, stderr) = p.heki(&["check", "pkg"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert!(!stderr.contains("`pkg.config.Config.gone`"), "{stderr}");
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert!(stderr.contains("`pkg.config.Config.gone`"), "{stderr}");
    assert_eq!(code, 1, "{stderr}");
}

/// A contract whose rule does not run allows nothing, so it is not judged.
#[test]
fn a_contract_whose_rule_does_not_run_is_not_judged() {
    let p = project(
        "unused_allowances_unselected",
        "unused-allowances = \"error\"",
        "",
    );
    let text = p.read("pyproject.toml").replace(
        "select = [\"MUT201\", \"MUT203\", \"MUT204\"]",
        "select = [\"MUT203\"]",
    );
    p.write("pyproject.toml", &text);
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

const READS_AND_CALLS: &str = "\
from typing import Protocol

from pkg.config import Config


class Shows(Protocol):
    def show(self) -> str: ...


class Debugs(Protocol):
    debug: bool


def render(cfg: Config) -> str:
    return str(cfg.debug)


def describe(cfg: Config) -> str:
    return cfg.show()


def through(value: Shows) -> str:
    return value.show()


def stale(cfg: Config) -> None:
    pass
";

#[test]
fn read_and_call_contracts_judge_their_allowing_keys() {
    let p = Project::new("unused_allowances_reads_calls");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\"]\n\n\
         [[tool.heki.read-owners]]\nname = \"config-reads\"\ntargets = [\"pkg.config.Config.debug\"]\n\
         allowed-readers = [\"pkg.views:render\", \"pkg.views:stale\"]\n\
         exempt-methods = [\"show\"]\nallowed-protocols = [\"pkg.views.Debugs\"]\n\
         unused-allowances = \"error\"\n\n\
         [[tool.heki.call-owners]]\nname = \"config-calls\"\ntargets = [\"pkg.config.Config.show\"]\n\
         allowed-callers = [\"pkg.views:describe\", \"pkg.views:stale\"]\n\
         allowed-protocols = [\"pkg.views.Shows\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/config.py", CONFIG)
    .write("pkg/views.py", READS_AND_CALLS);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-readers` entry `pkg.views:stale` of read-owners `config-reads` allowed no access",
            "error: `allowed-protocols` entry `pkg.views.Debugs` of read-owners `config-reads` allowed no access",
            "error: `allowed-callers` entry `pkg.views:stale` of call-owners `config-calls` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

const STRICT_MODEL: &str = "\
class Config:
    debug = False

    def show(self) -> str:
        return \"\"


class Other:
    other = 0

    def ping(self) -> None:
        pass
";

/// `Host` declares the members of both classes. Through a class object typed `type[Host]` the
/// class is unknown, so the accesses are the strict rules' (`MUT205`, `MUT206`, `MUT207`).
const STRICT_HOSTS: &str = "\
from typing import Protocol


class Host(Protocol):
    debug: bool
    other: int

    def show(self) -> str: ...

    def ping(self) -> None: ...


def reads_debug(cls: type[Host]) -> bool:
    return cls.debug


def reads_other(cls: type[Host]) -> int:
    return cls.other


def writes_other(cls: type[Host]) -> None:
    cls.other = 1


def calls_ping(cls: type[Host]) -> None:
    cls.ping()
";

/// An access through a protocol marks its `allowed-protocols` entry only in a contract whose
/// target it accesses: `Host` allowed the read of `Config.debug`, and no write or call of a
/// `Config` target, although it declares the members `Other` has, which other strict contracts
/// guard.
#[test]
fn an_access_through_a_protocol_marks_only_the_contracts_whose_target_it_accesses() {
    let contracts = |kind: &str, config: &str, other: &str| {
        format!(
            "[[tool.heki.{kind}]]\nname = \"config-{kind}\"\ntargets = [\"pkg.model.Config.{config}\"]\n\
             allowed-protocols = [\"pkg.hosts.Host\"]\nunresolved = \"report\"\nunused-allowances = \"error\"\n\n\
             [[tool.heki.{kind}]]\nname = \"other-{kind}\"\ntargets = [\"pkg.model.Other.{other}\"]\n\
             unresolved = \"report\"\n\n"
        )
    };
    let p = Project::new("unused_allowances_strict_protocols");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\
             select = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT205\", \"MUT206\", \"MUT207\"]\n\n{}{}{}",
            contracts("read-owners", "debug", "other"),
            contracts("write-owners", "debug", "other"),
            contracts("call-owners", "show", "ping"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", STRICT_MODEL)
    .write("pkg/hosts.py", STRICT_HOSTS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-protocols` entry `pkg.hosts.Host` of write-owners `config-write-owners` allowed no access",
            "error: `allowed-protocols` entry `pkg.hosts.Host` of call-owners `config-call-owners` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
    for code in ["MUT205", "MUT206", "MUT207"] {
        assert!(stdout.contains(code), "{code}: {stdout}");
    }
}

/// An `import-boundaries` project: `pkg.api` imports `pkg.core`, which imports the forbidden
/// `pkg.db`; `pkg.cli` (exempt) imports `pkg.core` too, and `pkg.tools` (exempt) only `os`.
fn import_project(name: &str, reach: &str, paths: &[&str]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP201\"]\n\n\
             [tool.heki.groups]\nlegacy = {{ reason = \"The old CLI loads the store.\", entries = [\"pkg.tools\"] }}\n\n\
             [[tool.heki.import-boundaries]]\nname = \"no-db\"\nimporters = [\"pkg.api\", \"pkg.cli\", \"pkg.tools\"]\n\
             exempt-importers = [\"pkg.cli\", \"@legacy\"]\nforbidden-imports = [\"pkg.db\"]\n\
             allowed-imports = [\"pkg.core\", \"pkg.db\"]\n\
             ignored-imports = [\"pkg.core -> pkg.db\", \"pkg.web -> pkg.db\"]\n{reach}\n\
             unused-allowances = \"error\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", "import pkg.db\n")
    .write("pkg/db.py", "")
    .write("pkg/web.py", "")
    .write("pkg/api.py", "import pkg.core\n")
    .write("pkg/cli.py", "import pkg.core\n")
    .write("pkg/tools.py", "import os\n");
    for path in paths {
        p.write(path, "");
    }
    p
}

#[test]
fn import_boundaries_judge_their_allowing_keys() {
    // Each import judged by itself: `pkg.core` is no importer, so its pair accepts nothing, and
    // `pkg.core` is no forbidden module, so its allowed entry allows nothing.
    let p = import_project("unused_allowances_imports", "", &[]);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-imports` entry `pkg.core` of import-boundaries `no-db` allowed no access",
            "error: `allowed-imports` entry `pkg.db` of import-boundaries `no-db` allowed no access",
            "error: `exempt-importers` entry `pkg.cli` of import-boundaries `no-db` allowed no access",
            "error: `exempt-importers` entry `pkg.tools` of import-boundaries `no-db` allowed no access",
            "error: `ignored-imports` entry `pkg.core -> pkg.db` of import-boundaries `no-db` allowed no access",
            "error: `ignored-imports` entry `pkg.web -> pkg.db` of import-boundaries `no-db` allowed no access",
        ],
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "(from group `legacy` at pyproject.toml:8, reason \"The old CLI loads the store.\""
        ),
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
    // A run that leaves out `scripts` judges the exempt importers it analyzes, and not the
    // imports and pairs, which an importer left out may hold.
    p.write("scripts/run.py", "import pkg.db\n");
    let (code, _, stderr) = p.heki(&["check", "pkg"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `exempt-importers` entry `pkg.cli` of import-boundaries `no-db` allowed no access",
            "error: `exempt-importers` entry `pkg.tools` of import-boundaries `no-db` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn a_walk_marks_the_entries_on_its_chains() {
    // `pkg.cli` reaches `pkg.db` through `pkg.core` once its exemption is gone, and the walk
    // from `pkg.api` stops at the accepted pair.
    let p = import_project("unused_allowances_import_walk", "reach = \"all\"", &[]);
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-imports` entry `pkg.core` of import-boundaries `no-db` allowed no access",
            "error: `allowed-imports` entry `pkg.db` of import-boundaries `no-db` allowed no access",
            "error: `exempt-importers` entry `pkg.tools` of import-boundaries `no-db` allowed no access",
            "error: `ignored-imports` entry `pkg.web -> pkg.db` of import-boundaries `no-db` allowed no access",
        ],
        "{stderr}"
    );
    // An allowed module the contract forbids is used; a partial run judges nothing.
    p.write("pkg/api.py", "import pkg.core\nimport pkg.db\n");
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(!stderr.contains("entry `pkg.db` of"), "{stderr}");
    p.write("pkg/other/__init__.py", "");
    let (_, _, stderr) = p.heki(&["check", "pkg/other"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

/// An `invalidation` project: `bulk_load` writes and announces nothing, `batch` announces
/// what its helper writes, `reader` writes nothing, and `edit` writes only when `migrate`, an
/// exempt writer, calls it.
const OPS: &str = "\
from pkg.model import Model, Store


def bulk_load(m: Model) -> None:
    m.items = [1]


def _fill(m: Model) -> None:
    m.items = [2]


def batch(m: Model, s: Store) -> None:
    _fill(m)
    s.changed()


def reader(m: Model) -> int:
    return len(m.items)


def edit(m: Model) -> None:
    m.items = [3]


def migrate(m: Model) -> None:
    edit(m)
";

#[test]
fn invalidation_judges_its_exempt_writers() {
    let p = Project::new("unused_allowances_invalidation");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [\"pkg.model:Store.changed\"]\n\
         exempt-writers = [\"pkg.ops:bulk_load\", \"pkg.ops:batch\", \"pkg.ops:reader\", \"pkg.ops:migrate\"]\n\
         unused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\n\
         class Store:\n    def changed(self) -> None:\n        pass\n",
    )
    .write("pkg/ops.py", OPS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `exempt-writers` entry `pkg.ops:batch` of invalidation `index` allowed no access",
            "warning: `exempt-writers` entry `pkg.ops:reader` of invalidation `index` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("MUT208"), "{stdout}");
}

/// A function table in `invalidators` names the announcing method, and one in `exempt-writers` is
/// an entry as well: a table whose functions allowed something is not reported, one whose
/// functions allowed nothing is.
#[test]
fn invalidation_judges_its_function_tables() {
    let p = Project::new("unused_allowances_invalidation_tables");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [{ classes = \"pkg.model.Store\", methods = \"changed\" }]\n\
         exempt-writers = [{ modules = [\"pkg.ops\"], names = [\"bulk_load\", \"migrate\"] }, { modules = [\"pkg.ops\"], names = [\"reader\"] }]\n\
         unused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\n\
         class Store:\n    def changed(self) -> None:\n        pass\n",
    )
    .write("pkg/ops.py", OPS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `exempt-writers` entry `{ modules = [\"pkg.ops\"], names = [\"reader\"] }` of invalidation `index` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("MUT208"), "{stdout}");
}

/// With `include-overrides`, an `exempt-writers` method entry also names the overrides in the
/// project subclasses, which may lie in a module a partial run leaves out, so such a run does
/// not judge it: `Sub.edit` in `ext` writes through the entry `pkg.base:Base.edit`. While `ext`
/// holds that override, the partial run judges no entry at all.
#[test]
fn a_partial_run_leaves_an_invalidation_method_entry_with_overrides_unjudged() {
    let p = Project::new("unused_allowances_invalidation_overrides");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [\"pkg.model:Store.changed\"]\n\
         exempt-writers = [\"pkg.ops:bulk_load\", \"pkg.ops:batch\", \"pkg.ops:reader\", \"pkg.ops:migrate\", \"pkg.base:Base.edit\"]\n\
         include-overrides = true\nunused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\n\
         class Store:\n    def changed(self) -> None:\n        pass\n",
    )
    .write("pkg/ops.py", OPS)
    .write(
        "pkg/base.py",
        "from pkg.model import Model\n\n\nclass Base:\n    def edit(self, m: Model) -> None:\n        pass\n",
    )
    .write("ext/__init__.py", "")
    .write(
        "ext/sub.py",
        "from pkg.base import Base\nfrom pkg.model import Model\n\n\n\
         class Sub(Base):\n    def edit(self, m: Model) -> None:\n        m.items = [4]\n",
    );
    let expected = [
        "warning: `exempt-writers` entry `pkg.ops:batch` of invalidation `index` allowed no access",
        "warning: `exempt-writers` entry `pkg.ops:reader` of invalidation `index` allowed no access",
    ];
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(unused(&stderr), expected, "{stderr}");
    assert!(!stdout.contains("MUT208"), "{stdout}");
    let (_, _, stderr) = p.heki(&["check", "pkg"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    p.write("ext/sub.py", "");
    let (_, _, stderr) = p.heki(&["check", "pkg"]);
    assert_eq!(unused(&stderr), expected, "{stderr}");
}

/// A project with one `import-boundaries` contract (`contract` is the rest of its keys), the
/// empty modules `pkg.db` and `pkg.rel`, and `files` written next to them.
fn contract_project(name: &str, contract: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP201\", \"IMP202\"]\n\n\
             [[tool.heki.import-boundaries]]\nname = \"no-db\"\nunused-allowances = \"error\"\n{contract}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/db.py", "")
    .write("pkg/rel.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

#[test]
fn an_ignored_import_is_used_where_the_contract_breaks_without_it() {
    let importers = "importers = [\"pkg.api\"]\nforbidden-imports = [\"pkg.db\"]\n";
    // The accepted import is one the contract forbids: used, in a statement check and in a walk.
    for reach in ["", "reach = \"all\"\n"] {
        let p = contract_project(
            "unused_allowances_ignored_used",
            &format!("{importers}ignored-imports = [\"pkg.api -> pkg.db\"]\n{reach}"),
            &[("pkg/api.py", "import pkg.db\n")],
        );
        let (code, _, stderr) = p.heki(&["check"]);
        assert!(unused(&stderr).is_empty(), "{reach}: {stderr}");
        assert_eq!(code, 0, "{reach}: {stderr}");
    }
    // The accepted import is one the contract allows anyway: unused. A walk marks the pair
    // that cuts it without asking, so only the statement check judges it.
    let p = contract_project(
        "unused_allowances_ignored_unused",
        &format!("{importers}ignored-imports = [\"pkg.api -> pkg.rel\"]\n"),
        &[("pkg/api.py", "import pkg.rel\n")],
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `ignored-imports` entry `pkg.api -> pkg.rel` of import-boundaries `no-db` allowed no access"
        ],
        "{stderr}"
    );
}

#[test]
fn an_accepted_import_of_a_relative_module_is_used_only_where_it_is_written_in_full() {
    let contract = "importers = [\"pkg.api\"]\nallowed-imports = [\"<stdlib>\"]\n\
                    relative-imports = [\"pkg.rel\"]\nignored-imports = [\"pkg.api -> pkg.rel\"]\n";
    for (import, used) in [("import pkg.rel", true), ("from . import rel", false)] {
        let p = contract_project(
            "unused_allowances_ignored_relative",
            contract,
            &[("pkg/api.py", &format!("{import}\n"))],
        );
        let (_, _, stderr) = p.heki(&["check"]);
        let ignored = unused(&stderr)
            .into_iter()
            .filter(|l| l.contains("`ignored-imports`"))
            .count();
        assert_eq!(ignored, usize::from(!used), "{import}: {stderr}");
    }
}

#[test]
fn a_module_of_relative_imports_is_allowed_where_a_walk_reaches_it() {
    let p = contract_project(
        "unused_allowances_walk_relative",
        "importers = [\"pkg.api\"]\nallowed-imports = [\"<stdlib>\"]\nrelative-imports = [\"pkg.rel\"]\n\
         reach = \"all\"\n",
        &[("pkg/api.py", "from . import rel\n")],
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert!(!stderr.contains("IMP201"), "{stderr}");
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-imports` entry `<stdlib>` of import-boundaries `no-db` allowed no access"
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn an_allowed_pattern_covering_an_open_import_is_used_only_where_the_contract_may_break() {
    let by_name = "import importlib\n\n\ndef plugin(name: str) -> object:\n    \
                   return importlib.import_module(f\"pkg.plugins.{name}\")\n";
    let unused_entry = "error: `allowed-imports` entry `pkg.plugins.*` of import-boundaries `no-db` allowed no access";
    for (contract, is_used) in [
        // Nothing forbidden: the open import may break the contract by not being allowed.
        (
            "allowed-imports = [\"<stdlib>\", \"pkg.plugins.*\"]\nunresolved = \"report\"\n",
            true,
        ),
        // The open import is not reported without `unresolved = "report"`.
        (
            "allowed-imports = [\"<stdlib>\", \"pkg.plugins.*\"]\n",
            false,
        ),
        // A forbidden pattern that may match under the head, or none that can.
        (
            "forbidden-imports = [\"pkg.*\"]\nallowed-imports = [\"pkg.plugins.*\"]\nunresolved = \"report\"\n",
            true,
        ),
        (
            "forbidden-imports = [\"pkg.db\"]\nallowed-imports = [\"pkg.plugins.*\"]\nunresolved = \"report\"\n",
            false,
        ),
    ] {
        let p = contract_project(
            "unused_allowances_open_import",
            &format!("importers = [\"app\"]\n{contract}"),
            &[("pkg/plugins/__init__.py", ""), ("app.py", by_name)],
        );
        let (_, _, stderr) = p.heki(&["check"]);
        assert_eq!(
            unused(&stderr).iter().any(|l| l == unused_entry),
            !is_used,
            "{contract}: {stderr}"
        );
    }
}

#[test]
fn an_exempt_importer_reading_a_forbidden_module_by_value_is_used_with_module_reads() {
    let reads = "import pkg\n\n\ndef run():\n    return pkg.db\n";
    for (module_reads, is_used) in [("module-reads = \"report\"\n", true), ("", false)] {
        let p = contract_project(
            "unused_allowances_exempt_module_read",
            &format!(
                "importers = [\"pkg.*\"]\nforbidden-imports = [\"pkg.db\"]\n\
                 exempt-importers = [\"pkg.cli\"]\n{module_reads}"
            ),
            &[
                ("pkg/__init__.py", "from . import db\n"),
                ("pkg/cli.py", reads),
            ],
        );
        let (_, _, stderr) = p.heki(&["check"]);
        let expected: &[&str] = if is_used {
            &[]
        } else {
            &[
                "error: `exempt-importers` entry `pkg.cli` of import-boundaries `no-db` allowed no access",
            ]
        };
        assert_eq!(unused(&stderr), expected, "{module_reads}: {stderr}");
    }
}

/// A chain of `modules` project modules, each importing the next, the last one `json`, under
/// a contract judging every module of it.
fn long_chain(name: &str, modules: usize, contract: &str) -> Project {
    let p = contract_project(name, contract, &[("c/__init__.py", "")]);
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import c.m{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }
    p
}

#[test]
fn a_walk_past_its_budget_marks_every_allowance_of_its_contract() {
    // Each of the 2,000 modules walks the rest of the chain: the walks share one budget, so
    // the later ones cannot tell which entries they need.
    let p = long_chain(
        "unused_allowances_walk_budget",
        2_000,
        "importers = [\"c.*\"]\nforbidden-imports = [\"json\"]\nreach = \"all\"\n\
         allowed-imports = [\"pkg.rel\"]\nignored-imports = [\"c.m1 -> c.m2\"]\n",
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

/// A project with one `effect-boundaries` contract over `pkg.render` (`contract` is the rest of
/// its keys, `forbid` among them) and the group `old` of `allow-reads` entries; `render` writes and reads
/// `Model.name` and calls `tidy`, which sleeps through `slow`, and `quiet`, which does nothing;
/// `warm`, which `allow_sleep` marks, calls `slow`.
fn boundary_project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
             [tool.heki.groups]\nold = {{ reason = \"Read by the 1.x views.\", entries = [\"Model.size\"] }}\n\n\
             [[tool.heki.effect-boundaries]]\nname = \"pure-render\"\nscopes = [\"pkg.render:*\"]\n\
             write-universe = [\"Model.*\"]\nread-universe = [\"Model.*\"]\n{contract}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.name = \"\"\n        self.size = 0\n",
    )
    .write(
        "pkg/log.py",
        "import time\n\n\ndef slow() -> None:\n    time.sleep(1)\n\n\ndef quiet() -> None:\n    pass\n",
    )
    .write(
        "pkg/marks.py",
        "def allow_sleep(reason):\n    return lambda f: f\n\n\ndef unused_mark(reason):\n    return lambda f: f\n",
    )
    .write("pkg/helpers.py", "from pkg.log import slow\n\n\ndef tidy() -> None:\n    slow()\n")
    .write(
        "pkg/render.py",
        "from pkg.helpers import tidy\nfrom pkg.log import quiet, slow\nfrom pkg.marks import allow_sleep\n\
         from pkg.model import Model\n\n\ndef render(m: Model) -> str:\n    m.name = \"x\"\n    tidy()\n\
         \x20   quiet()\n    return m.name\n\n\n@allow_sleep(\"warms the cache\")\ndef warm() -> None:\n    slow()\n",
    );
    p
}

const BOUNDARY_KEYS: &str = "\
forbid = [\"sleep\"]
allow-writes = [\"Model.name\", \"Model.size\"]
allow-reads = [\"Model.name\", \"@old\"]
allowed-callees = [\"pkg.log:slow\", \"pkg.log:quiet\"]
exempt-decorators = [{ name = \"pkg.marks.allow_sleep\" }, { name = \"pkg.marks.unused_mark\" }]
unused-allowances = \"error\"
";

#[test]
fn effect_boundaries_judge_their_allowing_keys() {
    let p = boundary_project("unused_allowances_boundary", BOUNDARY_KEYS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    // `pkg.log:slow` is used through the helper `tidy` and in the exempt `warm`.
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-callees` entry `pkg.log:quiet` of effect-boundaries `pure-render` allowed no access",
            "error: `allow-writes` entry `Model.size` of effect-boundaries `pure-render` allowed no access",
            "error: `allow-reads` entry `Model.size` of effect-boundaries `pure-render` allowed no access",
            "error: `exempt-decorators` entry `pkg.marks.unused_mark` of effect-boundaries `pure-render` \
             (contract at pyproject.toml:10) allowed no access in the analyzed files",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
    assert!(!stdout.contains("EFF201"), "{stdout}");
    let line = (stderr.lines())
        .find(|l| l.contains("`allow-reads` entry `Model.size`"))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert!(
        line.contains("(from group `old` at pyproject.toml:")
            && line.contains("reason \"Read by the 1.x views.\""),
        "{line}"
    );
    // Without the key nothing is judged, and a run over some paths does not judge.
    let p = boundary_project(
        "unused_allowances_boundary_off",
        &BOUNDARY_KEYS.replace("unused-allowances = \"error\"\n", ""),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert_eq!(code, 0, "{stderr}");
    let p = boundary_project("unused_allowances_boundary_paths", BOUNDARY_KEYS);
    p.write("pkg/other/__init__.py", "")
        .write("pkg/other/tool.py", "def run() -> None:\n    pass\n");
    let (_, _, stderr) = p.heki(&["check", "pkg/other"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

#[test]
fn an_allowed_callee_is_used_only_where_the_boundary_reaches_it() {
    // `slow` is reached only from a caller outside the scopes: unused. `quiet` is a project
    // function the scope calls that does nothing: unused too.
    let p = boundary_project(
        "unused_allowances_callee_outside",
        "forbid = [\"sleep\"]\nallowed-callees = [\"pkg.log:slow\", \"pkg.log:quiet\", \"pkg.helpers:tidy\"]\n\
         unused-allowances = \"warning\"\n",
    );
    p.write(
        "pkg/render.py",
        "from pkg.helpers import tidy\nfrom pkg.log import quiet\n\n\ndef render() -> None:\n    tidy()\n    quiet()\n\n\n\
         def again() -> None:\n    tidy()\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    // The boundary stops at `tidy` first: `slow` below it allowed nothing.
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-callees` entry `pkg.log:slow` of effect-boundaries `pure-render` allowed no access",
            "warning: `allowed-callees` entry `pkg.log:quiet` of effect-boundaries `pure-render` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn an_allowed_callee_is_used_where_it_stops_a_symbol_a_call_or_a_helper_write() {
    // `time.sleep` sleeps, `quiet` is a call target, and `rename` writes `Model.name` for
    // `render` (its parameter has no type): each would be reported without its entry.
    let p = boundary_project(
        "unused_allowances_callee_stops",
        "forbid = [\"sleep\", \"calls\"]\ncall-targets = [\"pkg.log.quiet\"]\n\
         allowed-callees = [\"time.sleep\", \"time.monotonic\", \"pkg.log:quiet\", \"pkg.helpers:rename\"]\n\
         unused-allowances = \"warning\"\n",
    );
    p.write("pkg/helpers.py", "def rename(m) -> None:\n    m.name = \"y\"\n")
        .write(
            "pkg/render.py",
            "import time\n\nfrom pkg.helpers import rename\nfrom pkg.log import quiet\nfrom pkg.model import Model\n\n\n\
             def render(m: Model) -> None:\n    time.sleep(1)\n    quiet()\n    rename(m)\n",
        );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-callees` entry `time.monotonic` of effect-boundaries `pure-render` allowed no access"
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("EFF201"), "{stdout}");
    // Without the key the same entries stop the same reports.
    let config = p
        .read("pyproject.toml")
        .replace("unused-allowances = \"warning\"\n", "");
    p.write("pyproject.toml", &config);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!((code, unused(&stderr).len()), (0, 0), "{stderr}");
    assert!(!stdout.contains("EFF201"), "{stdout}");
}

#[test]
fn an_allowed_helper_changing_an_object_outside_the_universe_allowed_nothing() {
    // `retouch` changes an `Other`, which `write-universe` does not name: the boundary would not
    // report it without the entry.
    let p = boundary_project(
        "unused_allowances_helper_outside_universe",
        "forbid = [\"sleep\"]\nallowed-callees = [\"pkg.helpers:retouch\"]\nunused-allowances = \"warning\"\n",
    );
    p.write(
        "pkg/helpers.py",
        "class Other:\n    def __init__(self) -> None:\n        self.flag = 0\n\n\ndef retouch(o) -> None:\n    o.flag = 1\n",
    )
    .write(
        "pkg/render.py",
        "from pkg.helpers import Other, retouch\n\n\ndef render(o: Other) -> None:\n    retouch(o)\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-callees` entry `pkg.helpers:retouch` of effect-boundaries `pure-render` allowed no access"
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn an_allowed_callee_below_a_helper_is_used() {
    // `render` reaches `slow` through `tidy`, which the boundary follows.
    let p = boundary_project(
        "unused_allowances_callee_below_helper",
        "forbid = [\"sleep\"]\nallowed-callees = [\"pkg.log:slow\"]\nunused-allowances = \"error\"\n",
    );
    p.write(
        "pkg/render.py",
        "from pkg.helpers import tidy\n\n\ndef render() -> None:\n    tidy()\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert_eq!(code, 0, "{stderr}");
}

const BOUNDARY_SHAPES: &str = "\
import os
import subprocess
import time

from pkg.log import Client, slow
from pkg.marks import allow_lambda, allow_sleep
from pkg.model import Model, Other


def build() -> Client:
    return Client()


def env() -> str | None:
    return os.getenv(\"X\")


def clock() -> float:
    return time.monotonic()


def put(m: Model, k: str) -> None:
    m.items[k] = 1


def spawn() -> None:
    subprocess.run([\"true\"])


def show(x) -> str:
    return x.name


def flag(o: Other) -> int:
    return o.flag


@allow_sleep(\"warms the cache\")
def warm() -> None:
    f = lambda: slow()
    f()


@allow_lambda(\"holds a callback\")
def held():
    return lambda: slow()


@allow_sleep(\"waits for nothing\")
def idle() -> None:
    pass
";

#[test]
fn effect_boundary_entries_are_used_where_they_stop_a_report() {
    // Each entry but `time.monotonic` (no forbidden effect) and `Other.flag` (outside the
    // universe) stops a report: a construction of a call target, an environment read, an item
    // write under a key heki cannot tell, a read on an object of unknown class, and a sleep in
    // a lambda of an exempt function.
    let p = Project::new("unused_allowances_boundary_shapes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.render:build\", \"pkg.render:env\", \"pkg.render:clock\", \"pkg.render:put\", \"pkg.render:show\", \"pkg.render:flag\", \"pkg.render:warm\", \"pkg.render:idle\", \"pkg.render:spawn\", \"pkg.render:<lambda>\"]\n\
         forbid = [\"sleep\", \"calls\", \"reads-environment\"]\ncall-targets = [\"pkg.log.Client\"]\n\
         write-universe = [\"Model.items[\\\"a\\\"]\"]\nallow-writes = [\"Model.items\"]\n\
         read-universe = [\"Model.*\"]\nallow-reads = [\"Model.name\", \"Other.flag\"]\n\
         allowed-callees = [\"pkg.log.Client\", \"os.getenv\", \"time.monotonic\", \"subprocess.run\"]\n\
         exempt-decorators = [{ name = \"pkg.marks.allow_sleep\" }, { name = \"pkg.marks.allow_lambda\" }]\nunresolved = \"report\"\n\
         unused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Model:\n    def __init__(self) -> None:\n        self.name = \"\"\n        \
         self.items: dict[str, int] = {}\n\n\nclass Other:\n    def __init__(self) -> None:\n        self.flag = 1\n",
    )
    .write(
        "pkg/log.py",
        "import time\n\n\nclass Client:\n    pass\n\n\ndef slow() -> None:\n    time.sleep(1)\n",
    )
    .write("pkg/marks.py", "def allow_sleep(reason):\n    return lambda f: f\n\n\ndef allow_lambda(reason):\n    return lambda f: f\n")
    .write("pkg/render.py", BOUNDARY_SHAPES);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-callees` entry `time.monotonic` of effect-boundaries `b` allowed no access",
            "warning: `allowed-callees` entry `subprocess.run` of effect-boundaries `b` allowed no access",
            "warning: `allow-reads` entry `Other.flag` of effect-boundaries `b` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    // Only the read of the container itself, which no entry allows, is reported.
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains("EFF201 (")).collect();
    assert_eq!(reports.len(), 1, "{stdout}");
    assert!(reports[0].contains("`put` reads `Model.items`"), "{stdout}");
}

/// A scope calling `helpers` helpers, each calling the next, the last one sleeping, and then
/// `quiet`, which does nothing. The contract allows the chain and `quiet` by separate entries.
fn allowed_helper_chain(name: &str, helpers: usize) -> Project {
    let p = Project::new(name);
    let mut chain = String::from("import time\n\n\ndef quiet() -> None:\n    pass\n");
    for i in 0..helpers {
        let call = if i + 1 < helpers {
            format!("h{}()", i + 1)
        } else {
            "time.sleep(1)".to_owned()
        };
        chain.push_str(&format!("\n\ndef h{i}() -> None:\n    {call}\n"));
    }
    let mut names: Vec<String> = (0..helpers).map(|i| format!("h{i}")).collect();
    names.push("quiet".to_owned());
    let calls: String = names.iter().map(|h| format!("    {h}()\n")).collect();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.scope:*\"]\nforbid = [\"sleep\"]\n\
         allowed-callees = [\"pkg.helpers:h*\", \"pkg.helpers:quiet\"]\nunused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/helpers.py", &chain)
    .write(
        "pkg/scope.py",
        &format!(
            "from pkg.helpers import {}\n\n\ndef entry() -> None:\n{calls}",
            names.join(", ")
        ),
    );
    p
}

#[test]
fn searches_past_allowed_helpers_share_a_budget_past_which_their_entries_are_used() {
    // `quiet` stops nothing: its entry is reported while the searches past the helpers before it
    // fit the budget, and counts as used where they do not (the search it would need is skipped).
    let few = allowed_helper_chain("unused_allowances_helpers_few", 20);
    let (_, _, stderr) = few.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-callees` entry `pkg.helpers:quiet` of effect-boundaries `quiet` allowed no access"
        ],
        "{stderr}"
    );
    // Each of the 600 helpers is searched past, down the rest of the chain: more than the
    // boundary's budget.
    let many = allowed_helper_chain("unused_allowances_helpers_many", 600);
    let (code, _, stderr) = many.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert_eq!(code, 0, "{stderr}");
}
