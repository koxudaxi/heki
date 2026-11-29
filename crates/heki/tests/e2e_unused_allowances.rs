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

/// The judgment needs the whole project: a file the paths leave out may hold the access an
/// entry allows. `--touched` analyzes the whole project, so an entry used outside the touched
/// files is used.
#[test]
fn only_a_run_over_the_whole_project_judges() {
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
