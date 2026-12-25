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
             [tool.heki.groups]\nold = {{ reason = \"Kept for the 1.x data.\", entries = [\"pkg.setup.migrate\"] }}\n\n\
             [[tool.heki.write-owners]]\nname = \"config-writes\"\ntargets = [\"pkg.config.Config.debug\"]\n\
             allowed-writers = [\"pkg.setup.load\", \"pkg.setup.main\", \"@old\", \"pkg.setup.audit\", \
             {{ methods = \"reset\" }}, \"Config.reset\", {{ methods = \"__deepcopy__\" }}]\nfail = false\n{key}\n"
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
            "error: `allowed-writers` entry `pkg.setup.migrate` of write-owners `config-writes` allowed no access",
            "error: `allowed-writers` entry `pkg.setup.audit` of write-owners `config-writes` allowed no access",
            "error: `allowed-writers` entry `{ methods = \"__deepcopy__\" }` of write-owners `config-writes` allowed no access",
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
        .find(|l| l.contains("`pkg.setup.migrate`") && l.contains("allowed no access"))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert_eq!(
        line,
        "warning: `allowed-writers` entry `pkg.setup.migrate` of write-owners `config-writes` \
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
    let (code, _, stderr) = p.heki(&["check", "pkg/other"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert!(
        stderr.contains(
            "note: `unused-allowances` judged no entry: PATHS leave out project files (`pkg/__init__.py`, `pkg/config.py`, `pkg/setup.py`), and code there may use an entry."
        ),
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = p.heki(&["check", "--touched", "pkg/other/tool.py"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert!(
        !(stderr.lines()).any(|l| l.contains("`pkg.setup.load`") && !l.contains("will be removed")),
        "load writes in a file outside --touched: {stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

/// A run over some paths judges when the configuration excludes every other file of the
/// project, as a project that checks only `src` and keeps its tests and scripts out of heki
/// does. A run that leaves files out notes it, naming a few, and more files show as `...`.
#[test]
fn a_run_over_the_paths_left_after_exclude_judges() {
    let p = project(
        "unused_allowances_excluded",
        "unused-allowances = \"error\"",
        "",
    );
    for i in 0..4 {
        p.write(&format!("tools/t{i}.py"), "def run() -> None:\n    pass\n");
    }
    let (code, _, stderr) = p.heki(&["check", "pkg"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert!(
        stderr.contains(
            "PATHS leave out project files (`tools/t0.py`, `tools/t1.py`, `tools/t2.py`, ...)"
        ),
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("pyproject.toml");
    p.write(
        "pyproject.toml",
        &text.replace(
            "[tool.heki.lint]",
            "[tool.heki]\nextend-exclude = [\"tools\"]\n\n[tool.heki.lint]",
        ),
    );
    let (code, _, stderr) = p.heki(&["check", "pkg"]);
    assert_eq!(unused(&stderr).len(), 3, "{stderr}");
    assert!(!stderr.contains("judged no entry"), "{stderr}");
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
    let (code, _, stderr) = p.heki(&["check", "pkg"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
    assert!(!stderr.contains("`pkg.config.Config.gone`"), "{stderr}");
    assert!(
        stderr.contains("note: `unused-allowances` judged no entry: the count of the files below the root stopped before its end"),
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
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
        "ignore = [\"MUT201\"]",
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
         allowed-readers = [\"pkg.views.render\", \"pkg.views.stale\", { methods = \"show\" }]\n\
         allowed-protocols = [\"pkg.views.Debugs\"]\n\
         unused-allowances = \"error\"\n\n\
         [[tool.heki.call-owners]]\nname = \"config-calls\"\ntargets = [\"pkg.config.Config.show\"]\n\
         allowed-callers = [\"pkg.views.describe\", \"pkg.views.stale\"]\n\
         allowed-protocols = [\"pkg.views.Shows\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/config.py", CONFIG)
    .write("pkg/views.py", READS_AND_CALLS);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `allowed-readers` entry `pkg.views.stale` of read-owners `config-reads` allowed no access",
            "error: `allowed-protocols` entry `pkg.views.Debugs` of read-owners `config-reads` allowed no access",
            "error: `allowed-callers` entry `pkg.views.stale` of call-owners `config-calls` allowed no access",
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
             exclude = [\"pkg.cli\", \"@legacy\", {{ importer = \"pkg.core\", imported = \"pkg.db\" }}, {{ importer = \"pkg.web\", imported = \"pkg.db\" }}]\n\
             forbid-imports = [\"pkg.db\"]\nallow-imports = [\"pkg.core\", \"pkg.db\"]\n{reach}\n\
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
            "error: `allow-imports` entry `pkg.core` of import-boundaries `no-db` allowed no access",
            "error: `allow-imports` entry `pkg.db` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `pkg.cli` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `pkg.tools` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `{ importer = \"pkg.core\", imported = \"pkg.db\" }` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `{ importer = \"pkg.web\", imported = \"pkg.db\" }` of import-boundaries `no-db` allowed no access",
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
            "error: `allow-imports` entry `pkg.core` of import-boundaries `no-db` allowed no access",
            "error: `allow-imports` entry `pkg.db` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `pkg.tools` of import-boundaries `no-db` allowed no access",
            "error: `exclude` entry `{ importer = \"pkg.web\", imported = \"pkg.db\" }` of import-boundaries `no-db` allowed no access",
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
fn invalidation_judges_its_allowed_writers() {
    let p = Project::new("unused_allowances_invalidation");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [\"pkg.model.Store.changed\"]\n\
         allowed-writers = [\"pkg.ops.bulk_load\", \"pkg.ops.batch\", \"pkg.ops.reader\", \"pkg.ops.migrate\"]\n\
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
            "warning: `allowed-writers` entry `pkg.ops.batch` of invalidation `index` allowed no access",
            "warning: `allowed-writers` entry `pkg.ops.reader` of invalidation `index` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("MUT208"), "{stdout}");

    // An exempt caller of a public writer allowed the write only where its call leaves it
    // unannounced: not where an invalidator follows the call on every path, also of a caller
    // further up, or where it builds the object.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [\"pkg.model.Store.changed\"]\n\
         allowed-writers = [\"pkg.ops.bulk_load\", \"pkg.ops.migrate\", \"pkg.bulk.builds\", \"pkg.bulk.announces\", \"pkg.bulk.announces_one\", \"pkg.bulk.deep\"]\n\
         unused-allowances = \"warning\"\n",
    )
    .write("pkg/bulk.py", BULK);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allowed-writers` entry `pkg.bulk.builds` of invalidation `index` allowed no access",
            "warning: `allowed-writers` entry `pkg.bulk.announces` of invalidation `index` allowed no access",
            "warning: `allowed-writers` entry `pkg.bulk.deep` of invalidation `index` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("MUT208"), "{stdout}");
}

/// Exempt callers of the public writer `save`: `builds` builds the object, `announces`,
/// `deep` (through `middle`) and the decorated test announce after the call, and
/// `announces_one` leaves its second call unannounced.
const BULK: &str = "\
import pytest

from pkg.model import Model, Store


def save(m: Model) -> None:
    m.items = [4]


def builds() -> Model:
    m = Model()
    save(m)
    return m


def announces(m: Model, s: Store) -> None:
    save(m)
    s.changed()


def announces_one(m: Model, s: Store) -> None:
    save(m)
    s.changed()
    save(m)


def middle(m: Model) -> None:
    save(m)


def deep(m: Model, s: Store) -> None:
    middle(m)
    s.changed()


@pytest.mark.allow_write(\"bulk\")
def test_announces(m: Model, s: Store) -> None:
    save(m)
    s.changed()
";

/// A function table in `invalidators` names the announcing method, and one in `allowed-writers` is
/// an entry as well: a table whose functions allowed something is not reported, one whose
/// functions allowed nothing is.
#[test]
fn invalidation_judges_its_function_tables() {
    let p = Project::new("unused_allowances_invalidation_tables");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"pkg.model.Model.items\"]\n\
         invalidators = [{ subclasses-of = [\"pkg.model.Store\"], methods = \"changed\" }]\n\
         allowed-writers = [{ modules = [\"pkg.ops\"], names = [\"bulk_load\", \"migrate\"] }, { modules = [\"pkg.ops\"], names = [\"reader\"] }]\n\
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
            "warning: `allowed-writers` entry `{ modules = [\"pkg.ops\"], names = [\"reader\"] }` of invalidation `index` allowed no access",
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
    let importers = "importers = [\"pkg.api\"]\nforbid-imports = [\"pkg.db\"]\n";
    // The accepted import is one the contract forbids: used, in a statement check and in a walk.
    for reach in ["", "reach = \"all\"\n"] {
        let p = contract_project(
            "unused_allowances_ignored_used",
            &format!(
                "{importers}exclude = [{{ importer = \"pkg.api\", imported = \"pkg.db\" }}]\n{reach}"
            ),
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
        &format!("{importers}exclude = [{{ importer = \"pkg.api\", imported = \"pkg.rel\" }}]\n"),
        &[("pkg/api.py", "import pkg.rel\n")],
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `exclude` entry `{ importer = \"pkg.api\", imported = \"pkg.rel\" }` of import-boundaries `no-db` allowed no access"
        ],
        "{stderr}"
    );
    // The same pair written as a table, from a group with a reason: the report names the table.
    let p = contract_project(
        "unused_allowances_ignored_table",
        &format!(
            "{importers}exclude = [\"@moved\"]\n\n\
             [tool.heki.groups]\nmoved = {{ reason = \"Moved in 2.0.\", entries = [\
             {{ importer = \"pkg.api\", imported = \"pkg.rel\" }}] }}\n"
        ),
        &[("pkg/api.py", "import pkg.rel\n")],
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "error: `exclude` entry `{ importer = \"pkg.api\", imported = \"pkg.rel\" }` of import-boundaries `no-db` allowed no access"
        ],
        "{stderr}"
    );
    assert!(stderr.contains("reason \"Moved in 2.0.\""), "{stderr}");

    // A pair and an allowed entry both clearing one import of a forbidden module are both used,
    // however the import names it, and neither is where the module is not forbidden.
    let both = [
        "error: `allow-imports` entry `pkg.db` of import-boundaries `no-db` allowed no access",
        "error: `exclude` entry `{ importer = \"pkg.api\", imported = \"pkg.db\" }` of import-boundaries `no-db` allowed no access",
    ];
    for (forbidden, import, expected) in [
        ("pkg.db", "import pkg.db", &[][..]),
        ("pkg.db", "from pkg import db", &[][..]),
        ("pkg.db", "from . import db", &[][..]),
        ("pkg.db", "from .db import *", &[][..]),
        ("pkg.rel", "import pkg.db", &both[..]),
    ] {
        let p = contract_project(
            "unused_allowances_ignored_and_allowed",
            &format!(
                "importers = [\"pkg.api\"]\nforbid-imports = [\"{forbidden}\"]\n\
                 allow-imports = [\"pkg.db\"]\nexclude = [{{ importer = \"pkg.api\", imported = \"pkg.db\" }}]\n"
            ),
            &[("pkg/api.py", &format!("{import}\n"))],
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert!(!stdout.contains("IMP20"), "{import}: {stdout}");
        assert_eq!(unused(&stderr), expected, "{import}: {stderr}");
        assert_eq!(
            code,
            i32::from(!expected.is_empty()),
            "{import}: {stdout}{stderr}"
        );
    }
}

/// An entry naming a name a `from` import takes (`allow-imports = ["yaml.safe_load"]`, an
/// import pair of `exclude` with a name) is used only where the import breaks the contract without
/// it: not where the contract forbids another module.
#[test]
fn a_name_entry_is_used_only_where_the_import_breaks_the_contract_without_it() {
    let unused_entries = [
        "error: `allow-imports` entry `yaml.safe_load` of import-boundaries `no-db` allowed no access",
        "error: `exclude` entry `{ importer = \"pkg.api\", imported = \"yaml.dump\" }` of import-boundaries `no-db` allowed no access",
    ];
    for (forbidden, expected) in [("pkg.db", &unused_entries[..]), ("yaml", &[][..])] {
        let p = contract_project(
            "unused_allowances_name",
            &format!(
                "importers = [\"pkg.api\"]\nforbid-imports = [\"{forbidden}\"]\n\
                 allow-imports = [\"yaml.safe_load\"]\nexclude = [{{ importer = \"pkg.api\", imported = \"yaml.dump\" }}]\n"
            ),
            &[("pkg/api.py", "from yaml import dump, safe_load\n")],
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert!(!stdout.contains("IMP20"), "{forbidden}: {stdout}");
        assert_eq!(unused(&stderr), expected, "{forbidden}: {stderr}");
        assert_eq!(
            code,
            i32::from(!expected.is_empty()),
            "{forbidden}: {stdout}{stderr}"
        );
    }

    // A pair and an allowed entry naming the same name both clear it: both are used where the
    // import breaks the contract without them, in a statement check and in a walk, and neither
    // where it breaks nothing.
    let both = [
        "error: `allow-imports` entry `yaml.safe_load` of import-boundaries `no-db` allowed no access",
        "error: `exclude` entry `{ importer = \"pkg.api\", imported = \"yaml.safe_load\" }` of import-boundaries `no-db` allowed no access",
    ];
    for (forbidden, reach, expected) in [
        ("yaml", "", &[][..]),
        ("yaml", "reach = \"all\"\n", &[][..]),
        ("yaml.safe_load", "", &[][..]),
        ("yaml.safe_load", "reach = \"all\"\n", &[][..]),
        ("pkg.db", "", &both[..]),
        // The pair stops the step of the walk, whatever lies past it, and the name entry is
        // judged past the step, where nothing breaks the contract.
        ("pkg.db", "reach = \"all\"\n", &both[..1]),
    ] {
        let p = contract_project(
            "unused_allowances_name_twice",
            &format!(
                "importers = [\"pkg.api\"]\nforbid-imports = [\"{forbidden}\"]\n\
                 allow-imports = [\"yaml.safe_load\"]\n\
                 exclude = [{{ importer = \"pkg.api\", imported = \"yaml.safe_load\" }}]\n{reach}"
            ),
            &[("pkg/api.py", "from yaml import safe_load\n")],
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert!(!stdout.contains("IMP20"), "{forbidden} {reach}: {stdout}");
        assert_eq!(unused(&stderr), expected, "{forbidden} {reach}: {stderr}");
        assert_eq!(
            code,
            i32::from(!expected.is_empty()),
            "{forbidden} {reach}: {stdout}{stderr}"
        );
    }

    // A forbidden submodule that an allowed module pattern accepts breaks the contract with its
    // allowing keys empty, so the pattern and the name entries are all used.
    let p = contract_project(
        "unused_allowances_name",
        "importers = [\"pkg.api\"]\nforbid-imports = [\"yaml.*\"]\n\
         allow-imports = [\"yaml.*\", \"yaml.safe_load\"]\n\
         exclude = [{ importer = \"pkg.api\", imported = \"yaml.dump\" }]\n",
        &[("pkg/api.py", "from yaml import dump, safe_load\n")],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert!(!stdout.contains("IMP20"), "{stdout}");
    assert_eq!(unused(&stderr), Vec::<String>::new(), "{stderr}");
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// With `reach`, an `allow-imports` entry naming the name a step of the walk imports stops the
/// walk there, and is used only where the walk would go on past the step to an import the
/// contract breaks with its allowing keys empty: a module it forbids, also through a parent
/// package the step loads first, a forbidden name a module there takes, an open import with
/// `unresolved = "report"`, or the step's module itself where the importer imports it.
#[test]
fn a_name_entry_stopping_a_walk_is_used_only_where_the_walk_past_it_breaks_the_contract() {
    let helper = "def helper():\n    pass\n";
    let takes = "from pkg.util import helper\n";
    let with_helper = |head: &str| format!("{head}{helper}");
    let unused_entry = |entry: &str| {
        vec![format!(
            "error: `allow-imports` entry `{entry}` of import-boundaries `no-db` allowed no access"
        )]
    };
    let db_import = with_helper("import pkg.db\n");
    let in_function = with_helper("def load():\n    import pkg.db\n\n\n");
    let open_import = with_helper("def load(name):\n    return __import__(name)\n\n\n");
    let forbidden_name = with_helper("from pkg.db import secret\n");
    let fine_import = with_helper("from pkg.rel import thing\n");
    let back = with_helper("import pkg.api\n");
    let base = "forbid-imports = [\"pkg.db\"]\nallow-imports = [\"pkg.util.helper\"]\n";
    let all = "reach = \"all\"\n";
    let rel_import = with_helper("import pkg.rel\n");
    let two_importers = "importers = [\"pkg.api\", \"pkg.sub.x\"]\n";
    let three_importers = "importers = [\"pkg.api\", \"pkg.cli\", \"pkg.sub.x\"]\n";
    // The shape, the contract keys, the files (`pkg/api.py` takes the name unless given), and
    // whether the entry is used.
    type Case<'c> = (&'c str, String, Vec<(&'c str, &'c str)>, bool);
    let cases: [Case<'_>; 17] = [
        // Nothing past the step breaks the contract.
        (
            "nothing",
            format!("{base}{all}"),
            vec![("pkg/util.py", helper)],
            false,
        ),
        // A name taken from another project module, which the contract does not forbid.
        (
            "fine import",
            format!("{base}{all}"),
            vec![("pkg/util.py", &fine_import)],
            false,
        ),
        (
            "external",
            format!("forbid-imports = [\"pkg.db\"]\nallow-imports = [\"yaml.safe_load\"]\n{all}"),
            vec![("pkg/api.py", "from yaml import safe_load\n")],
            false,
        ),
        (
            "back",
            format!("{base}{all}"),
            vec![("pkg/util.py", &back)],
            false,
        ),
        (
            "relay",
            format!("{base}{all}"),
            vec![
                ("pkg/api.py", "import pkg.mid\n"),
                ("pkg/mid.py", takes),
                ("pkg/util.py", helper),
            ],
            false,
        ),
        (
            "function at import time",
            format!("{base}reach = \"import-time\"\n"),
            vec![("pkg/util.py", &in_function)],
            false,
        ),
        // The importer's package, which the walk does not enter, leads to the forbidden
        // module, from the module of the step and from that of a second step into it.
        (
            "the importer's package",
            format!("{base}{all}"),
            vec![
                ("pkg/__init__.py", "import pkg.db\n"),
                (
                    "pkg/api.py",
                    "from pkg.util import helper\nimport pkg.mid\n",
                ),
                ("pkg/mid.py", takes),
                ("pkg/util.py", &rel_import),
            ],
            false,
        ),
        (
            "open import not reported",
            format!("{base}{all}"),
            vec![("pkg/util.py", &open_import)],
            false,
        ),
        // A breach lies past the step.
        (
            "forbidden module",
            format!("{base}{all}"),
            vec![("pkg/util.py", &db_import)],
            true,
        ),
        (
            "relayed forbidden module",
            format!("{base}{all}"),
            vec![
                ("pkg/api.py", "import pkg.mid\n"),
                ("pkg/mid.py", takes),
                ("pkg/util.py", &db_import),
            ],
            true,
        ),
        (
            "function",
            format!("{base}{all}"),
            vec![("pkg/util.py", &in_function)],
            true,
        ),
        (
            "parent package",
            format!(
                "forbid-imports = [\"pkg.db\"]\nallow-imports = [\"other.util.helper\"]\n{all}"
            ),
            vec![
                ("pkg/api.py", "from other.util import helper\n"),
                ("other/__init__.py", "import pkg.db\n"),
                ("other/util.py", helper),
            ],
            true,
        ),
        (
            "open import reported",
            format!("{base}{all}unresolved = \"report\"\n"),
            vec![("pkg/util.py", &open_import)],
            true,
        ),
        (
            "forbidden name",
            format!(
                "forbid-imports = [\"pkg.db.secret\"]\nallow-imports = [\"pkg.util.helper\"]\n{all}"
            ),
            vec![
                ("pkg/db.py", "secret = 1\n"),
                ("pkg/util.py", &forbidden_name),
            ],
            true,
        ),
        // A package holding another importer, which the walk enters: through it to the
        // forbidden module, for each importer taking the name, or by an open import of its own.
        (
            "package of another importer",
            format!(
                "{three_importers}forbid-imports = [\"pkg.db\"]\nallow-imports = [\"pkg.sub.helper\"]\n{all}"
            ),
            vec![
                ("pkg/api.py", "from pkg.sub import helper\n"),
                ("pkg/cli.py", "from pkg.sub import helper\n"),
                ("pkg/sub/__init__.py", &db_import),
                ("pkg/sub/x.py", ""),
            ],
            true,
        ),
        (
            "open import of a package of another importer",
            format!(
                "{two_importers}forbid-imports = [\"pkg.db\"]\nallow-imports = [\"pkg.sub.helper\"]\n{all}unresolved = \"report\"\n"
            ),
            vec![
                ("pkg/api.py", "from pkg.sub import helper\n"),
                ("pkg/sub/__init__.py", &open_import),
                ("pkg/sub/x.py", ""),
            ],
            true,
        ),
        (
            "private module of the importer",
            format!(
                "forbid-imports = [\"<private>\"]\nallow-imports = [\"pkg.other._impl.helper\"]\n{all}"
            ),
            vec![
                ("pkg/api.py", "from pkg.other._impl import helper\n"),
                ("pkg/other/__init__.py", ""),
                ("pkg/other/_impl.py", helper),
            ],
            true,
        ),
    ];
    for (shape, contract, files, used) in cases {
        let mut files = files;
        if !files.iter().any(|(path, _)| *path == "pkg/api.py") {
            files.push(("pkg/api.py", takes));
        }
        let contract = if contract.starts_with("importers") {
            contract
        } else {
            format!("importers = [\"pkg.api\"]\n{contract}")
        };
        let p = contract_project("unused_allowances_name_walk", &contract, &files);
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert!(!stdout.contains("IMP20"), "{shape}: {stdout}");
        let entry = (contract.lines())
            .find_map(|l| l.strip_prefix("allow-imports = [\""))
            .and_then(|l| l.strip_suffix("\"]"))
            .unwrap();
        let expected = if used {
            Vec::new()
        } else {
            unused_entry(entry)
        };
        assert_eq!(unused(&stderr), expected, "{shape}: {stderr}");
        assert_eq!(code, i32::from(!used), "{shape}: {stdout}{stderr}");
        // Without the entry, the contract reports the import exactly where it was used.
        let bare = contract.replace(&format!("allow-imports = [\"{entry}\"]\n"), "");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP201\", \"IMP202\"]\n\n\
                 [[tool.heki.import-boundaries]]\nname = \"no-db\"\n{bare}\n"
            ),
        );
        let (_, stdout, _) = p.heki(&["check"]);
        assert_eq!(stdout.contains("IMP20"), used, "{shape}: {stdout}");
    }
}

/// What a module left out of the run loads is not known, so the entry that stops a walk at a name
/// of it is used, whatever the packages above it load.
#[test]
fn a_name_entry_that_stops_a_walk_at_a_module_left_out_is_used() {
    let keys = "importers = [\"pkg.api\"]\nforbid-imports = [\"pkg.db\"]\nallow-imports = [\"lib.made.run\"]\nreach = \"all\"\n";
    let takes = "from lib.made import run\n";
    for (api, init, is_used) in [
        (takes, "import pkg.db\n", true),
        (takes, "", true),
        ("import pkg.util\n", "import pkg.db\n", true),
        ("", "import pkg.db\n", false),
    ] {
        let p = contract_project(
            "name_of_a_module_left_out",
            keys,
            &[
                ("pkg/api.py", api),
                ("pkg/util.py", takes),
                ("lib/__init__.py", init),
                ("lib/made.py", "def run():\n    pass\n"),
                (".hekiignore", "made.py\n"),
            ],
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(stdout, "", "{stderr}");
        assert_eq!(unused(&stderr).is_empty(), is_used, "{api}{init}: {stderr}");
        assert_eq!(code, i32::from(!is_used), "{stderr}");
    }
}

/// A contract that only lists what it allows does not judge a module left out below a package, so an
/// entry allowing that module allows nothing.
#[test]
fn an_entry_of_a_module_the_contract_does_not_judge_is_unused() {
    for reach in ["", "reach = \"all\"\n"] {
        for (ignored, expected) in [("", 0), ("rel.py\n", 1)] {
            let p = contract_project(
                "unused_allowances_left_out",
                &format!(
                    "importers = [\"pkg.api\"]\nallow-imports = [\"pkg\", \"pkg.rel\"]\n{reach}"
                ),
                &[("pkg/api.py", "import pkg.rel\n"), (".hekiignore", ignored)],
            );
            let (_, stdout, stderr) = p.heki(&["check"]);
            assert_eq!(stdout, "", "{reach}{ignored}{stderr}");
            let of_module = |line: &&String| line.contains("`pkg.rel`");
            let told = unused(&stderr).iter().filter(of_module).count();
            assert_eq!(told, expected, "{reach}{ignored}{stderr}");
        }
    }
}

#[test]
fn an_accepted_import_of_a_relative_module_is_used_only_where_it_is_written_in_full() {
    let contract = "importers = [\"pkg.api\"]\nallow-imports = [\"<stdlib>\"]\n\
                    relative-imports = [\"pkg.rel\"]\nexclude = [{ importer = \"pkg.api\", imported = \"pkg.rel\" }]\n";
    for (import, used) in [("import pkg.rel", true), ("from . import rel", false)] {
        let p = contract_project(
            "unused_allowances_ignored_relative",
            contract,
            &[("pkg/api.py", &format!("{import}\n"))],
        );
        let (_, _, stderr) = p.heki(&["check"]);
        let ignored = unused(&stderr)
            .into_iter()
            .filter(|l| l.contains("`exclude`"))
            .count();
        assert_eq!(ignored, usize::from(!used), "{import}: {stderr}");
    }
}

#[test]
fn a_module_of_relative_imports_is_allowed_where_a_walk_reaches_it() {
    let p = contract_project(
        "unused_allowances_walk_relative",
        "importers = [\"pkg.api\"]\nallow-imports = [\"<stdlib>\"]\nrelative-imports = [\"pkg.rel\"]\n\
         reach = \"all\"\n",
        &[("pkg/api.py", "from . import rel\n")],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert!(!stdout.contains("IMP201"), "{stdout}");
    assert_eq!(
        unused(&stderr),
        ["error: `allow-imports` entry `<stdlib>` of import-boundaries `no-db` allowed no access"],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn an_allowed_pattern_covering_an_open_import_is_used_only_where_the_contract_may_break() {
    let by_name = "import importlib\n\n\ndef plugin(name: str) -> object:\n    \
                   return importlib.import_module(f\"pkg.plugins.{name}\")\n";
    let unused_entry = "error: `allow-imports` entry `pkg.plugins.*` of import-boundaries `no-db` allowed no access";
    for (contract, is_used) in [
        // Nothing forbidden: the open import may break the contract by not being allowed.
        (
            "allow-imports = [\"<stdlib>\", \"pkg.plugins.*\"]\nunresolved = \"report\"\n",
            true,
        ),
        // The open import is not reported without `unresolved = "report"`.
        ("allow-imports = [\"<stdlib>\", \"pkg.plugins.*\"]\n", false),
        // A forbidden pattern that may match under the head, or none that can.
        (
            "forbid-imports = [\"pkg.*\"]\nallow-imports = [\"pkg.plugins.*\"]\nunresolved = \"report\"\n",
            true,
        ),
        (
            "forbid-imports = [\"pkg.db\"]\nallow-imports = [\"pkg.plugins.*\"]\nunresolved = \"report\"\n",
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
                "importers = [\"pkg.*\"]\nforbid-imports = [\"pkg.db\"]\n\
                 exclude = [\"pkg.cli\"]\n{module_reads}"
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
            &["error: `exclude` entry `pkg.cli` of import-boundaries `no-db` allowed no access"]
        };
        assert_eq!(unused(&stderr), expected, "{module_reads}: {stderr}");
    }
}

#[test]
fn a_walk_past_its_budget_marks_every_allowance_of_its_contract() {
    // Importers in many distinct packages whose `__init__` modules are all reached by a shared
    // chain form distinct parent-package groups; their allowance walks share one budget, past
    // which the remaining importers cannot tell which entries they need.
    let packages = 300usize;
    let chain = 500usize;
    let p = contract_project(
        "unused_allowances_walk_budget",
        "importers = [\"p*.m\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n\
         allow-imports = [\"pkg.rel\"]\nexclude = [{ importer = \"c.m0\", imported = \"p0\" }]\n",
        &[("c/__init__.py", "")],
    );
    for i in 0..packages {
        let next = if i + 1 < packages {
            format!("import p{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("p{i}/__init__.py"), &next);
        p.write(&format!("p{i}/m.py"), "import c.m0\n");
    }
    for i in 0..chain {
        let next = if i + 1 < chain {
            format!("import c.m{}\n", i + 1)
        } else {
            "import p0\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

/// A project with one `effect-boundaries` contract over `pkg.render` (`contract` is the rest of
/// its keys, `forbid` among them) and the group `old` of `allow-reads` entries; `render` writes and reads
/// `Model.name` and calls `tidy`, which sleeps through `slow`, and `quiet`, which does nothing;
/// `warm` calls `slow`.
fn boundary_project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
             [tool.heki.groups]\nold = {{ reason = \"Read by the 1.x views.\", entries = [\"Model.size\"] }}\n\n\
             [[tool.heki.effect-boundaries]]\nname = \"pure-render\"\nscopes = [\"pkg.render\"]\n\
             forbid-writes = [\"Model.*\"]\nforbid-reads = [\"Model.*\"]\n{contract}\n"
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
    .write("pkg/helpers.py", "from pkg.log import slow\n\n\ndef tidy() -> None:\n    slow()\n")
    .write(
        "pkg/render.py",
        "from pkg.helpers import tidy\nfrom pkg.log import quiet, slow\n\
         from pkg.model import Model\n\n\ndef render(m: Model) -> str:\n    m.name = \"x\"\n    tidy()\n\
         \x20   quiet()\n    return m.name\n\n\ndef warm() -> None:\n    slow()\n",
    );
    p
}

const BOUNDARY_KEYS: &str = "\
forbid = [\"sleep\"]
allow-writes = [\"Model.name\", \"Model.size\"]
allow-reads = [\"Model.name\", \"@old\"]
allow-calls = [\"pkg.log.slow\", \"pkg.log.quiet\"]
unused-allowances = \"error\"
";

#[test]
fn effect_boundaries_judge_their_allowing_keys() {
    let p = boundary_project("unused_allowances_boundary", BOUNDARY_KEYS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    // `pkg.log.slow` is used through the helper `tidy` and in `warm`.
    assert_eq!(
        unused(&stderr),
        [
            "error: `allow-calls` entry `pkg.log.quiet` of effect-boundaries `pure-render` allowed no access",
            "error: `allow-writes` entry `Model.size` of effect-boundaries `pure-render` allowed no access",
            "error: `allow-reads` entry `Model.size` of effect-boundaries `pure-render` allowed no access",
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
        "forbid = [\"sleep\"]\nallow-calls = [\"pkg.log.slow\", \"pkg.log.quiet\", \"pkg.helpers.tidy\"]\n\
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
            "warning: `allow-calls` entry `pkg.log.slow` of effect-boundaries `pure-render` allowed no access",
            "warning: `allow-calls` entry `pkg.log.quiet` of effect-boundaries `pure-render` allowed no access",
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
        "forbid = [\"sleep\"]\nforbid-calls = [\"pkg.log.quiet\"]\n\
         allow-calls = [\"time.sleep\", \"time.monotonic\", \"pkg.log.quiet\", \"pkg.helpers.rename\"]\n\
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
            "warning: `allow-calls` entry `time.monotonic` of effect-boundaries `pure-render` allowed no access"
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
    // `retouch` changes an `Other`, which `forbid-writes` does not name: the boundary would not
    // report it without the entry.
    let p = boundary_project(
        "unused_allowances_helper_outside_universe",
        "forbid = [\"sleep\"]\nallow-calls = [\"pkg.helpers.retouch\"]\nunused-allowances = \"warning\"\n",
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
            "warning: `allow-calls` entry `pkg.helpers.retouch` of effect-boundaries `pure-render` allowed no access"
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
        "forbid = [\"sleep\"]\nallow-calls = [\"pkg.log.slow\"]\nunused-allowances = \"error\"\n",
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


def warm() -> None:
    f = lambda: slow()
    f()


def held():
    return lambda: slow()


def idle() -> None:
    pass
";

#[test]
fn effect_boundary_entries_are_used_where_they_stop_a_report() {
    // Each entry but `time.monotonic` (no forbidden effect) and `Other.flag` (outside the
    // universe) stops a report: a construction of a call target, an environment read, an item
    // write under a key heki cannot tell, a read on an object of unknown class, and a sleep in
    // a lambda through an allowed callee.
    let p = Project::new("unused_allowances_boundary_shapes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.render.build\", \"pkg.render.env\", \"pkg.render.clock\", \"pkg.render.put\", \"pkg.render.show\", \"pkg.render.flag\", \"pkg.render.warm\", \"pkg.render.idle\", \"pkg.render.spawn\", \"pkg.render.held\"]\n\
         forbid = [\"sleep\", \"reads-environment\"]\nforbid-calls = [\"pkg.log.Client\"]\n\
         forbid-writes = [\"Model.items[\\\"a\\\"]\"]\nallow-writes = [\"Model.items\"]\n\
         forbid-reads = [\"Model.*\"]\nallow-reads = [\"Model.name\", \"Other.flag\"]\n\
         allow-calls = [\"pkg.log.Client\", \"os.getenv\", \"time.monotonic\", \"subprocess.run\", \"pkg.log.slow\"]\n\
         unresolved = \"report\"\n\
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
    .write("pkg/render.py", BOUNDARY_SHAPES);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allow-calls` entry `time.monotonic` of effect-boundaries `b` allowed no access",
            "warning: `allow-calls` entry `subprocess.run` of effect-boundaries `b` allowed no access",
            "warning: `allow-reads` entry `Other.flag` of effect-boundaries `b` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 1, "{stderr}");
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
         [[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.scope\"]\nforbid = [\"sleep\"]\n\
         allow-calls = [\"pkg.helpers.h*\", \"pkg.helpers.quiet\"]\nunused-allowances = \"warning\"\n",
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
            "warning: `allow-calls` entry `pkg.helpers.quiet` of effect-boundaries `quiet` allowed no access"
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

#[test]
fn a_reference_in_a_lambda_no_scope_selects_allowed_nothing() {
    // The lambdas of the module body share one key. The one passed to `gate` hands `hook` on, a
    // call of it with `references = "calls"`. `OTHER`'s hands `sink` on, but no scope selects it.
    let p = Project::new("unused_allowances_lambda_references");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"gates\"\nscopes = [{ passed-to = \"pkg.gates.gate\", parameter = \"check\" }]\n\
         forbid-calls = [\"pkg.helpers.hook\", \"pkg.helpers.sink\"]\nreferences = \"calls\"\n\
         allow-calls = [\"pkg.helpers.hook\", \"pkg.helpers.sink\"]\nunused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/helpers.py",
        "def hook() -> None:\n    pass\n\n\ndef sink() -> None:\n    pass\n\n\ndef keep(f) -> None:\n    pass\n",
    )
    .write(
        "pkg/gates.py",
        "from pkg.helpers import hook, keep, sink\n\n\ndef gate(check):\n    return check\n\n\n\
         GATES = (gate(lambda: keep(hook)),)\nOTHER = (lambda: keep(sink),)\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allow-calls` entry `pkg.helpers.sink` of effect-boundaries `gates` allowed no access"
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("EFF201 ("), "{stdout}");
    // Without the entries, only the reference in the selected lambda is reported.
    let config = (p.read("pyproject.toml").lines())
        .filter(|l| !l.starts_with("allow-calls"))
        .collect::<Vec<_>>()
        .join("\n");
    p.write("pyproject.toml", &config);
    let (_, stdout, _) = p.heki(&["check"]);
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains("EFF201 (")).collect();
    assert_eq!(reports.len(), 1, "{stdout}");
    assert!(reports[0].contains("`pkg.helpers.hook`"), "{stdout}");
}

const PARAMETER_HELPERS: &str = "\
class Item:
    def __init__(self) -> None:
        self.n = 0


def fresh(xs: list[Item]) -> None:
    xs.append(Item())


def passed(xs: list[Item]) -> None:
    xs.append(Item())


def touch(items: list[Item]) -> None:
    items[0].n = 1


def grow(items: list[Item]) -> None:
    items.append(Item())


def deeper(xs: list[Item]) -> None:
    xs.append(Item())


def mid(ys: list[Item]) -> None:
    deeper(ys)
";

/// `root` hands `fresh` a new list, `other` its own, `deep` and `flat` a copy of theirs (`touch`
/// changes an item of it, `grow` only the copy), and `via` hands its own to `mid`, which hands it
/// to `deeper`.
const PARAMETER_SCOPES: &str = "\
from pkg.helpers import Item, fresh, grow, mid, passed, touch


def root() -> None:
    fresh([])


def other(xs: list[Item]) -> None:
    passed(xs)


def deep(xs: list[Item]) -> None:
    touch(xs.copy())


def flat(xs: list[Item]) -> None:
    grow(xs.copy())


def via(xs: list[Item]) -> None:
    mid(xs)
";

#[test]
fn an_allowed_callee_changing_a_parameter_is_used_where_the_scope_hands_it_its_own() {
    let p = Project::new("unused_allowances_mutates_params");
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
                  [[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.scope\"]\n\
                  forbid = [\"mutates-params\"]\nunused-allowances = \"warning\"\n";
    p.write(
        "pyproject.toml",
        &format!(
            "{config}allow-calls = [\"pkg.helpers.fresh\", \"pkg.helpers.passed\", \
             \"pkg.helpers.touch\", \"pkg.helpers.grow\", \"pkg.helpers.deeper\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/helpers.py", PARAMETER_HELPERS)
    .write("pkg/scope.py", PARAMETER_SCOPES);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        unused(&stderr),
        [
            "warning: `allow-calls` entry `pkg.helpers.fresh` of effect-boundaries `pure` allowed no access",
            "warning: `allow-calls` entry `pkg.helpers.grow` of effect-boundaries `pure` allowed no access",
        ],
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains("EFF201 ("), "{stdout}");
    // Without the entries, the scopes that hand their own are reported, the others are not.
    p.write("pyproject.toml", config);
    let (_, stdout, _) = p.heki(&["check"]);
    let reported: Vec<&str> = (stdout.lines())
        .filter(|l| l.contains("EFF201 ("))
        .filter_map(|l| l.split('`').nth(1))
        .collect();
    assert_eq!(reported, ["other", "deep", "via"], "{stdout}");
}

/// A file that ignores the rule reports nothing, and what its code needs stays allowed.
#[test]
fn an_entry_is_used_by_a_file_that_ignores_the_rule() {
    let p = Project::new("unused_allowances_ignored_file");
    let config = "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"app.run\"]\n\
                  forbid = [\"sleep\", \"mutates-params\"]\n\
                  allow-calls = [\"app.wait\", \"app.idle\"]\nunused-allowances = \"warning\"\n";
    p.write(
        "app.py",
        "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n\n\ndef idle() -> None:\n    pass\n\n\ndef run(xs: list[int]) -> None:\n    xs.append(1)\n    time.sleep(1)\n    wait()\n",
    );
    let ignores = "[lint.per-file-ignores]\n\"app.py\" = [\"EFF201\"]\n";
    for (more, reports) in [("", 2), (ignores, 0)] {
        p.write("heki.toml", &format!("{config}{more}"));
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(stdout.matches("EFF201 (").count(), reports, "{stdout}");
        assert_eq!(code, i32::from(reports > 0), "{stderr}");
        assert_eq!(
            unused(&stderr),
            [
                "warning: `allow-calls` entry `app.idle` of effect-boundaries `pure` allowed no access"
            ],
            "{stderr}"
        );
    }
}

#[test]
fn an_allowed_callee_changing_global_state_is_used_where_the_scope_hands_it_some() {
    let p = Project::new("unused_allowances_global_state");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"state\"\nscopes = [\"pkg.scope\"]\n\
         forbid = [\"global-state\"]\nunused-allowances = \"warning\"\n\
         allow-calls = [\"pkg.helpers.fill\", \"pkg.helpers.grow\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/helpers.py",
        "def fill(rows):\n    rows.append(1)\n\n\ndef grow(rows):\n    rows.append(1)\n",
    )
    .write(
        "pkg/scope.py",
        "from pkg.helpers import fill, grow\n\nKEPT = []\n\n\ndef kept():\n    fill(KEPT)\n\n\n\
         def own(xs):\n    grow([])\n    grow(xs)\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    let grow = "warning: `allow-calls` entry `pkg.helpers.grow` of effect-boundaries `state` allowed no access";
    assert_eq!(unused(&stderr), [grow], "{stderr}");
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn reach_contract_with_only_pair_exclusions_does_not_mark_unreachable_parent_exclusion() {
    // Only `p.m` imports `p`, which holds `p.m`, so no real importer walk enters `p`: the
    // package-holder probe must not mark `{ importer = "p", imported = "json" }` used (nor mark
    // outside a file judgment when the cache is enabled).
    let p = contract_project(
        "unused_allowances_pair_only_probe",
        "importers = [\"p.m\", \"q\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n\
         exclude = [{ importer = \"p\", imported = \"json\" }]\n",
        &[
            ("p/__init__.py", "import json\n"),
            ("p/m.py", "import p\n"),
            ("q.py", "x = 1\n"),
        ],
    );
    let expected = [
        "error: `exclude` entry `{ importer = \"p\", imported = \"json\" }` of import-boundaries `no-db` allowed no access",
    ];
    let (code, _, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(unused(&stderr), expected, "{stderr}");

    // Cached runs exercise `AllowanceUses::attributed` (`Judging::file` assertions).
    let (code1, _, stderr1) = p.heki(&["check"]);
    assert_eq!(code1, 1, "{stderr1}");
    assert_eq!(unused(&stderr1), expected, "{stderr1}");
    let (code2, _, stderr2) = p.heki(&["check"]);
    assert_eq!(code2, 1, "{stderr2}");
    assert_eq!(unused(&stderr2), expected, "{stderr2}");
}

/// A walk enters no package of its importer, so a pair for the import of one is used only where it
/// hides how the import names the package or what it takes of it.
#[test]
fn a_pair_for_the_importers_own_package_is_used_where_it_hides_a_name() {
    let pair = "{ importer = \"p.m\", imported = \"p\" }";
    for (keys, used) in [
        ("forbid-imports = [\"json\"]", false),
        ("forbid-imports = [\"p._secret\"]", true),
        ("forbid-imports = [\"p._other\"]", false),
        ("allow-imports = [\"q\"]\nrelative-imports = [\"p\"]", true),
    ] {
        for reach in ["statement", "all", "import-time"] {
            let contract = |exclude: &str| {
                contract_project(
                    "unused_allowances_own_package",
                    &format!(
                        "importers = [\"p.m\"]\n{keys}\nreach = \"{reach}\"\nexclude = [{exclude}]\n"
                    ),
                    &[
                        ("p/__init__.py", "_secret = 1\n_other = 2\n"),
                        ("p/m.py", "from p import _secret\n\nimport q\n"),
                        ("q.py", ""),
                    ],
                )
            };
            let (_, stdout, _) = contract("").heki(&["check"]);
            assert_eq!(stdout.contains("IMP201"), used, "{keys} {reach}: {stdout}");
            let (_, stdout, stderr) = contract(pair).heki(&["check"]);
            assert!(!stdout.contains("IMP201"), "{keys} {reach}: {stdout}");
            assert_eq!(unused(&stderr).is_empty(), used, "{keys} {reach}: {stderr}");
        }
    }
}

#[test]
fn named_cut_used_only_by_third_importer_beyond_two_cycle_witnesses() {
    // `a`, `b`, and `c` all import `s`, which takes `X` from `a`, while `a` imports forbidden `b`.
    // Neither `a` (holds `a`) nor `b` (holds `b`) can traverse `s -> a -> b`, so only `c` makes
    // `allow-imports = ["a.X"]` needed.
    let p = contract_project(
        "unused_allowances_third_importer_witness",
        "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"a.X\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import b\nimport s\n\nX = 1\n"),
            ("b.py", "import s\n"),
            ("c.py", "import s\n"),
            ("s.py", "from a import X\n"),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

#[test]
fn named_cut_third_importer_on_witness_chain_avoids_itself_via_alternate_path() {
    // `a`, `b`, and `c` all import `s`, which takes `X` from `a`. The shortest breach chain from
    // `a` passes through `c` to forbidden `b`, so `a`, `b`, and `c` all lie on `chain`; `b`
    // holds itself and cannot reach `b`, while `c` has the alternate breach path `a -> d -> b`
    // avoiding `c`, making `a.X` used exclusively through the third-importer self-avoiding path.
    let p = contract_project(
        "unused_allowances_third_importer_on_chain_alt",
        "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"a.X\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import c\nimport d\nimport s\n\nX = 1\n"),
            ("b.py", "import s\n"),
            ("c.py", "import b\nimport s\n"),
            ("d.py", "import b\n"),
            ("s.py", "from a import X\n"),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

#[test]
fn named_allowance_attribution_stays_stable_across_warm_comment_edit_with_test_importer() {
    // `z` imports `test_a`, `test_a` imports `pkg.impl.X`, and `pkg.impl` imports `test_a`.
    // Editing only a comment in `z` must still classify unchecked `test_a` as a test module so
    // `pkg.impl.X` remains attributed to `z` and is not falsely reported unused on warm checks.
    let p = contract_project(
        "unused_allowances_warm_test_importer_attribution",
        "importers = [\"test_a\", \"z\"]\nforbid-imports = [\"test_a\"]\n\
         entry-packages = [\"pkg\"]\nallow-imports = [\"pkg.impl.X\", \"test_a\"]\n\
         reach = \"all\"\n",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/impl.py", "import test_a\n\nX = 1\n"),
            ("test_a.py", "from pkg.impl import X\n"),
            ("z.py", "import test_a\n"),
        ],
    );
    let cache = p.dir.join(".heki_cache");
    let args = ["check"];
    let ((code_cold, stdout_cold, stderr_cold), _) = p.heki_incrementally(&cache, &args);
    assert_eq!(code_cold, 0, "{stdout_cold}{stderr_cold}");
    assert!(unused(&stderr_cold).is_empty(), "{stderr_cold}");

    p.write("z.py", "# comment edit\nimport test_a\n");
    let ((code_warm, stdout_warm, stderr_warm), way) = p.heki_incrementally(&cache, &args);
    assert!(
        way.starts_with("warm"),
        "expected warm cache run, got `{way}`"
    );
    assert_eq!(code_warm, 0, "{stdout_warm}{stderr_warm}");
    assert!(unused(&stderr_warm).is_empty(), "{stderr_warm}");
}

#[test]
fn named_allowance_attribution_stays_stable_on_warm_edit_of_earlier_importer() {
    // Importers `a, b, c, z` all reach `s -> a.X` where `a -> z -> json` is the witness chain.
    // A comment-only edit to `c.py` must compute the same group witnesses as a full run (not
    // truncated at `c`), so `a.X` stays attributed consistently and is never reported unused.
    let p = contract_project(
        "unused_allowances_warm_prefix_stability",
        "importers = [\"a\", \"b\", \"c\", \"z\"]\nforbid-imports = [\"json\"]\n\
         allow-imports = [\"a.X\", \"json\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import z\nimport s\n\nX = 1\n"),
            ("b.py", "import y\n"),
            ("c.py", "import x\n"),
            ("x.py", "import s\n"),
            ("y.py", "import s\n"),
            ("z.py", "import s\nimport json\n"),
            ("s.py", "from a import X\n"),
        ],
    );
    let cache = p.dir.join(".heki_cache");
    let args = ["check"];
    let ((code_cold, stdout_cold, stderr_cold), _) = p.heki_incrementally(&cache, &args);
    assert_eq!(code_cold, 0, "{stdout_cold}{stderr_cold}");
    assert!(unused(&stderr_cold).is_empty(), "{stderr_cold}");

    p.write("c.py", "# comment edit\nimport x\n");
    let ((code_warm, stdout_warm, stderr_warm), way) = p.heki_incrementally(&cache, &args);
    assert!(
        way.starts_with("warm"),
        "expected warm cache run, got `{way}`"
    );
    assert_eq!(code_warm, 0, "{stdout_warm}{stderr_warm}");
    assert!(unused(&stderr_warm).is_empty(), "{stderr_warm}");
}

#[test]
fn reverse_witness_cache_does_not_poison_later_cut_after_skipping_excluded_target() {
    // `a`, `b`, and `c` all import `s`; `a` imports forbidden `b`; `s` imports `c.X` then `a.X`
    // under `allow-imports = ["*.X", "b"]`. Searching `s -> c.X` skips `c == w` and must not
    // cache `s` as dead for `(a, b)`, so `s -> a.X` still discovers `c -> s -> a -> b`.
    let p = contract_project(
        "unused_allowances_reverse_cache_excluded_target",
        "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"*.X\", \"b\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import b\nimport s\n\nX = 1\n"),
            ("b.py", "import s\n"),
            ("c.py", "import s\n\nX = 1\n"),
            ("s.py", "from c import X as cx\nfrom a import X as ax\n"),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(unused(&stderr).is_empty(), "{stderr}");
}

#[test]
fn reach_allowances_skip_self_imports_and_judge_transitive_forbidden_names() {
    // Importer `a` (with a second importer `b` so `a` is not a universal holder) imports itself
    // (`import a`) and takes an allowed name from itself (`from a import X`), which is skipped
    // as self-held; `a` also reaches `mid`, which takes a forbidden name `secret.TOKEN` allowed
    // by `allow-imports`.
    let p = contract_project(
        "unused_allowances_self_and_transitive_name",
        "importers = [\"a\", \"b\"]\nforbid-imports = [\"secret.TOKEN\"]\n\
         allow-imports = [\"a.X\", \"secret.TOKEN\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import a\nfrom a import X\nimport mid\n\nX = 1\n"),
            ("b.py", "x = 1\n"),
            ("mid.py", "from secret import TOKEN\n"),
            ("secret.py", "TOKEN = 1\n"),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let entries = unused(&stderr);
    assert_eq!(entries.len(), 1, "{entries:#?}");
    assert!(entries[0].contains("`a.X`"), "{entries:#?}");
}

#[test]
fn shared_self_dead_subgraph_and_holder_prefix_chain_merge_preserve_verdicts() {
    // 1. Sole importer `sole` reaches `w0.X` and `w1.X`, both leading through `mid -> sole ->
    //    json`: `w0` caches `mid` in `sole`'s self-dead set and `w1` prunes on `mid`, reporting
    //    `w*.X` unused.
    // 2. Shared module `s` reached by `a` and `b` takes `u0.X` (establishing `group_chains[a]`)
    //    then `h.Y` where holder `h` leads into `a`, merging `h` with the cached chain at `a`
    //    and marking both `u0.X` and `h.Y` used via `b`.
    let p = contract_project(
        "unused_allowances_self_dead_and_chain_merge",
        "importers = [\"a\", \"b\", \"h\", \"sole\"]\nforbid-imports = [\"json\"]\n\
         allow-imports = [\"w*.X\", \"u0.X\", \"h.Y\", \"json\"]\nreach = \"all\"\n",
        &[
            (
                "sole.py",
                "from w0 import X as x0\nfrom w1 import X as x1\nimport json\n",
            ),
            ("a.py", "import s\nimport json\n"),
            ("b.py", "import s\n"),
            ("h.py", "import a\n\nY = 1\n"),
            ("mid.py", "import sole\n"),
            ("w0.py", "import mid\n\nX = 1\n"),
            ("w1.py", "import mid\n\nX = 1\n"),
            ("u0.py", "import a\n\nX = 1\n"),
            ("s.py", "from u0 import X\nfrom h import Y\n"),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let entries = unused(&stderr);
    assert_eq!(entries.len(), 1, "{entries:#?}");
    assert!(entries[0].contains("`w*.X`"), "{entries:#?}");
}

#[test]
fn many_reached_named_cuts_cover_cross_group_cache_dead_pruning_and_two_importer_fallback() {
    // 1. Cross-group `past.chains` reuse, empty-chain (`None`) and `root_set` membership in
    //    `ChainForest`, and group-dead pruning on `Many`-reached cuts:
    //    `p0.m` populates `past.chains[shared]` with holder `p1.a`; `p1.a` and `p1.b` (a distinct
    //    parent-package group) both reach `s1`, testing `root_set` containment on `p1.a` (while
    //    `p1.b` marks `shared.X` used), testing `None` chain containment on holder-free `pure.X`,
    //    and discovering `dead0.X`/`dead1.X` only reach `json` through blocked parent `p1`.
    let p = contract_project(
        "unused_allowances_many_group_cache_and_dead",
        "importers = [\"entry\", \"p0.m\", \"p1.a\", \"p1.b\"]\nforbid-imports = [\"json\"]\n\
         allow-imports = [\"shared.X\", \"pure.X\", \"dead*.X\", \"json\"]\nreach = \"all\"\n",
        &[
            ("entry.py", "import p0\nimport p1\n"),
            ("p0/__init__.py", ""),
            ("p0/m.py", "from shared import X\n"),
            ("p1/__init__.py", "import json\n"),
            ("p1/a.py", "import s1\nimport json\n"),
            ("p1/b.py", "import s1\n"),
            ("shared.py", "import p1.a\n\nX = 1\n"),
            ("pure.py", "import json\n\nX = 1\n"),
            ("dead_mid.py", "import p1\n"),
            ("dead0.py", "import dead_mid\n\nX = 1\n"),
            ("dead1.py", "import dead_mid\n\nX = 1\n"),
            (
                "s1.py",
                "from shared import X as sx\nfrom pure import X as px\n\
                 from dead0 import X as d0\nfrom dead1 import X as d1\n",
            ),
        ],
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let entries = unused(&stderr);
    assert_eq!(entries.len(), 1, "{entries:#?}");
    assert!(entries[0].contains("`dead*.X`"), "{entries:#?}");

    // 2. Two-importer group where both witnesses lie on `chain`: `alt_cut.X` succeeds via
    //    candidate `a`'s self-avoiding alternate path `alt_cut -> c1 -> c2 -> b`, while
    //    `only_cycle.X` has no alternate path and returns unused without a third importer.
    let p2 = contract_project(
        "unused_allowances_many_two_importer_alt_and_unused",
        "importers = [\"a\", \"b\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"alt_cut.X\", \"only_cycle.X\", \"b\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import b\nimport s\n"),
            ("b.py", "import s\n"),
            ("c1.py", "import c2\n"),
            ("c2.py", "import b\n"),
            ("alt_cut.py", "import a\nimport c1\n\nX = 1\n"),
            ("only_cycle.py", "import a\n\nX = 1\n"),
            (
                "s.py",
                "from alt_cut import X as ax\nfrom only_cycle import X as ox\n",
            ),
        ],
    );
    let (code2, stdout2, stderr2) = p2.heki(&["check"]);
    assert_eq!(code2, 1, "{stdout2}{stderr2}");
    let entries2 = unused(&stderr2);
    assert_eq!(entries2.len(), 1, "{entries2:#?}");
    assert!(entries2[0].contains("`only_cycle.X`"), "{entries2:#?}");

    // 3. Cached third importer `c` at `s` (populated by `a.X`) is rejected on a later target
    //    `c.Y` where `c == w`, falling through to the reverse BFS and reporting `c.Y` unused.
    let p3 = contract_project(
        "unused_allowances_cached_third_rejected_for_later_target",
        "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"a.X\", \"c.Y\", \"b\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import b\nimport s\n\nX = 1\n"),
            ("b.py", "import s\n"),
            ("c.py", "import s\n\nY = 1\n"),
            ("s.py", "from a import X\nfrom c import Y\n"),
        ],
    );
    let (code3, stdout3, stderr3) = p3.heki(&["check"]);
    assert_eq!(code3, 1, "{stdout3}{stderr3}");
    let entries3 = unused(&stderr3);
    assert_eq!(entries3.len(), 1, "{entries3:#?}");
    assert!(entries3[0].contains("`c.Y`"), "{entries3:#?}");

    // 4. Group `{a0}` runs first and caches `past.chains[shared] = {b}`; group `{}` (`b`, `c`,
    //    `z_entry`) then reuses that `root_set` for `s -> shared.X`, rejecting witness `b` via
    //    `root_set` containment and attributing `shared.X` to `c`.
    let p4 = contract_project(
        "unused_allowances_root_set_containment",
        "importers = [\"a0.m\", \"b\", \"c\", \"z_entry\"]\nforbid-imports = [\"json\"]\n\
         allow-imports = [\"shared.X\", \"json\"]\nreach = \"all\"\n",
        &[
            ("a0/__init__.py", ""),
            ("a0/m.py", "from shared import X\n"),
            ("b.py", "import s\nimport json\n"),
            ("c.py", "import s\n"),
            ("shared.py", "import b\n\nX = 1\n"),
            ("s.py", "from shared import X\n"),
            ("z_entry.py", "import a0\n"),
        ],
    );
    let (code4, stdout4, stderr4) = p4.heki(&["check"]);
    assert_eq!(code4, 0, "{stdout4}{stderr4}");
    assert!(unused(&stderr4).is_empty(), "{stderr4}");
}

#[test]
fn reverse_reaching_cache_keeps_per_node_provenance_order_independent() {
    // Importer `c` reaches `s` but not `r`, while `r` imports `s` and takes `a.X`. Searching
    // backwards from `s` must never cache `c` as reaching `r`, regardless of import order.
    for (suffix, a_src, b_src) in [
        (
            "s_then_r",
            "import b\nimport s\nimport r\n\nX = 1\nY = 2\n",
            "import s\nimport r\n",
        ),
        (
            "r_then_s",
            "import b\nimport r\nimport s\n\nX = 1\nY = 2\n",
            "import r\nimport s\n",
        ),
    ] {
        let p = contract_project(
            &format!("unused_allowances_rev_provenance_{suffix}"),
            "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"b\", \"*.Y\", \"a.X\"]\nreach = \"all\"\n",
            &[
                ("a.py", a_src),
                ("b.py", b_src),
                ("c.py", "from a import Y\nimport s\n\nY = 1\n"),
                ("s.py", "from c import Y\n"),
                ("r.py", "import s\nfrom a import X\n"),
            ],
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 1, "{suffix}: {stdout}{stderr}");
        let entries = unused(&stderr);
        assert_eq!(entries.len(), 1, "{suffix}: {entries:#?}");
        assert!(entries[0].contains("`a.X`"), "{suffix}: {entries:#?}");
    }

    // When `r` and `s` form a mutual cycle (`r <-> s`), `c` reaching `s` DOES reach `r` through
    // the SCC `{r, s}`, so `a.X` is used.
    let p_cycle = contract_project(
        "unused_allowances_rev_provenance_scc",
        "importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
         allow-imports = [\"b\", \"a.X\"]\nreach = \"all\"\n",
        &[
            ("a.py", "import b\nimport r\n\nX = 1\n"),
            ("b.py", "import r\n"),
            ("c.py", "import s\n"),
            ("r.py", "import s\nfrom a import X\n"),
            ("s.py", "import r\n"),
        ],
    );
    let (code_c, stdout_c, stderr_c) = p_cycle.heki(&["check"]);
    assert_eq!(code_c, 0, "{stdout_c}{stderr_c}");
    assert!(unused(&stderr_c).is_empty(), "{stderr_c}");
}

#[test]
fn many_reaching_importers_fallback_covers_sample_exact_and_cached_rev_bfs() {
    // Six importers (`m0..m3`, `z4`, `z5`) reach `hub_many` (> REACHING_CAP = 4), feeding `s1`
    // and `s2`. Naming `m0..m3` first ensures the `Many` sample is `[m0, m1, m2, m3]`, while
    // `z_hub_dead` (`Exact([m0, m1])`), `z_hub_ok` (`Exact([m0, z4])`), `h_only_m0` (`One(m0)`),
    // and `z5` sit after the sample.
    let common = [
        (
            "m0.py",
            "import m1\nimport h_only_m0\nimport hub_many\nimport y_hub_dead\nimport y_hub_ok\n",
        ),
        ("m1.py", "import hub_many\nimport y_hub_dead\n"),
        ("m2.py", "import m0\nimport hub_many\n"),
        ("m3.py", "import m2\nimport hub_many\n"),
        ("z4.py", "import m3\nimport y_hub_ok\n"),
        ("z5.py", "import z4\nimport hub_many\n"),
        ("h_only_m0.py", "import hub_many\n"),
        ("y_hub_dead.py", "import hub_many\n"),
        ("y_hub_ok.py", "import hub_many\n"),
        ("hub_many.py", "import s1\nimport s2\n"),
    ];
    let contract_base = "importers = [\"m0\", \"m1\", \"m2\", \"m3\", \"z4\", \"z5\"]\n\
                         forbid-imports = [\"m1\"]\nreach = \"all\"\n";

    // 1. `w_sample.X`: resolved directly from `ReachingSet::Many` sample (`m2` viable).
    let mut files1 = common.to_vec();
    files1.extend([
        ("w_sample.py", "import m0\n\nX = 1\n"),
        ("s1.py", "from w_sample import X\n"),
        ("s2.py", "x = 1\n"),
    ]);
    let p_sample = contract_project(
        "unused_allowances_many_reaching_sample",
        &format!("{contract_base}allow-imports = [\"m1\", \"w_sample.X\"]\n"),
        &files1,
    );
    let (code, stdout, stderr) = p_sample.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(unused(&stderr).is_empty(), "{stderr}");

    // 2. `w_exact.X`: `m0..m3` blocked -> enters reverse BFS (with `z4` and `z5` reaching
    //    `hub_many` only through `y_hub_ok`, so `y_hub_ok` is `Exact([z4, z5])`), skips
    //    `y_hub_dead`, finds `z4` via `y_hub_ok`, and reuses `rev_for_w[w_exact][hub_many]` on `s2`.
    let mut files2: Vec<(&str, &str)> = common
        .iter()
        .map(|&(name, src)| match name {
            "m0.py" => (
                name,
                "import m1\nimport h_only_m0\nimport hub_many\nimport y_hub_dead\n",
            ),
            "z4.py" | "z5.py" => (name, "import y_hub_ok\n"),
            _ => (name, src),
        })
        .collect();
    files2.extend([
        ("w_exact.py", "import m3\n\nX = 1\n"),
        ("s1.py", "from w_exact import X\n"),
        ("s2.py", "from w_exact import X\n"),
    ]);
    let p_exact = contract_project(
        "unused_allowances_many_reaching_exact",
        &format!("{contract_base}allow-imports = [\"m1\", \"w_exact.X\"]\n"),
        &files2,
    );
    let (code2, stdout2, stderr2) = p_exact.heki(&["check"]);
    assert_eq!(code2, 0, "{stdout2}{stderr2}");
    assert!(unused(&stderr2).is_empty(), "{stderr2}");

    // 3. `w_direct.X`: `m0..m3, z4` blocked -> enters reverse BFS, skips `z_hub_dead` and
    //    `z_hub_ok`, and finds `z5` directly in `rev[hub_many]`.
    let mut files3 = common.to_vec();
    files3.extend([
        ("w_direct.py", "import z4\n\nX = 1\n"),
        ("s1.py", "from w_direct import X\n"),
        ("s2.py", "from w_direct import X\n"),
    ]);
    let p_direct = contract_project(
        "unused_allowances_many_reaching_direct",
        &format!("{contract_base}allow-imports = [\"m1\", \"w_direct.X\"]\n"),
        &files3,
    );
    let (code3, stdout3, stderr3) = p_direct.heki(&["check"]);
    assert_eq!(code3, 0, "{stdout3}{stderr3}");
    assert!(unused(&stderr3).is_empty(), "{stderr3}");

    // 4. `w_dead.X`: all six importers blocked -> exhausts reverse BFS on `s1`, caches `None` on
    //    `hub_many` for `s2`, and reports `w_dead.X` unused.
    let mut files4 = common.to_vec();
    files4.extend([
        ("w_dead.py", "import z5\n\nX = 1\n"),
        ("s1.py", "from w_dead import X\n"),
        ("s2.py", "from w_dead import X\n"),
    ]);
    let p_dead = contract_project(
        "unused_allowances_many_reaching_dead",
        &format!("{contract_base}allow-imports = [\"m1\", \"w_dead.X\"]\n"),
        &files4,
    );
    let (code4, stdout4, stderr4) = p_dead.heki(&["check"]);
    assert_eq!(code4, 1, "{stdout4}{stderr4}");
    let entries4 = unused(&stderr4);
    assert_eq!(entries4.len(), 1, "{entries4:#?}");
    assert!(entries4[0].contains("`w_dead.X`"), "{entries4:#?}");
}
