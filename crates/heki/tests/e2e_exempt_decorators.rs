//! Decorators that exempt the functions they mark from an owner contract (`exempt-decorators`),
//! end to end through the real binary: which functions carry one, the reason it must state, the
//! report of one without (`exemption-without-reason`), and its use as an allowance.

mod common;

use common::Project;
use serde_json::Value;

const CALL_CONTRACT: &str = "\
[[tool.heki.call-owners]]
name = \"no-pytest-fail\"
targets = [\"pytest.fail\"]
forbidden-callers = [\"tests.*\"]
exempt-decorators = [{ name = \"pytest.mark.allow_fail\", reasons = \"required\" }]
";

/// A project with `contract` and `lint` (lines of `[tool.heki.lint]`), and `tests/test_x.py`
/// holding `source`.
fn project(name: &str, contract: &str, lint: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}\n\n{contract}"),
    )
    .write("tests/__init__.py", "")
    .write("tests/test_x.py", source);
    p
}

fn json_reports(stdout: &str) -> Vec<Value> {
    serde_json::from_str(stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// Each report as (line, rule code, function).
fn found(stdout: &str) -> Vec<(u64, String, String)> {
    json_reports(stdout)
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn check(p: &Project) -> (i32, Vec<(u64, String, String)>, String) {
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    (code, found(&stdout), stderr)
}

fn report(line: u64, code: &str, func: &str) -> (u64, String, String) {
    (line, code.to_owned(), func.to_owned())
}

#[test]
fn a_decorator_with_a_reason_exempts_and_one_without_is_reported() {
    let source = "\
import pytest


@pytest.mark.allow_fail(\"the plugin under test calls fail\")
def test_ok():
    pytest.fail(\"x\")


@pytest.mark.allow_fail
def test_bad():
    pytest.fail(\"x\")


@pytest.mark.allow_fail(\"\")
def test_empty():
    pytest.fail(\"x\")


@pytest.mark.allow_fail(\"why\", strict=True)
def test_keyword():
    pytest.fail(\"x\")


@pytest.mark.allow_fail(\"why\", \"and why\")
def test_two():
    pytest.fail(\"x\")
";
    let p = project("exempt_reason", CALL_CONTRACT, "", source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found(&stdout),
        [
            report(9, "exemption-without-reason", "test_bad"),
            report(11, "MUT204", "test_bad"),
            report(14, "exemption-without-reason", "test_empty"),
            report(16, "MUT204", "test_empty"),
            report(19, "exemption-without-reason", "test_keyword"),
            report(21, "MUT204", "test_keyword"),
            report(24, "exemption-without-reason", "test_two"),
            report(26, "MUT204", "test_two"),
        ],
        "{stdout}"
    );
    let reports = json_reports(&stdout);
    assert_eq!(reports[0]["rule_slug"], "exempt-decorators");
    assert_eq!(reports[0]["target"], "pytest.mark.allow_fail");
    assert_eq!(
        reports[0]["message"],
        "`pytest.mark.allow_fail` states no reason, so it exempts nothing"
    );
    assert_eq!(
        reports[0]["help"],
        "pass the reason as its one argument: `@pytest.mark.allow_fail(\"...\")`"
    );
    // The report is of no rule: the footer of the text output points to the contracts, where
    // `exempt-decorators` is listed.
    let (_, _, full) = p.heki(&["check", "--output-format", "full"]);
    assert!(
        full.contains("exemption-without-reason  exempt-decorators")
            && full.ends_with("https://heki.koxudaxi.dev/configuration/#contracts\n"),
        "{full}"
    );
}

/// pytest applies a class's marks to its methods, and a module's or a class's `pytestmark` to
/// the tests there; an alias of `pytest.mark` resolves as any value does. A mark on one case
/// (`pytest.param(..., marks=...)`) and a decorator heki cannot resolve exempt nothing.
#[test]
fn the_marks_pytest_applies_exempt_and_others_do_not() {
    let source = "\
import pytest
from tests.helpers import unknown_mark

mark = pytest.mark


@pytest.mark.allow_fail(\"the class tests the failure path\")
class TestDecorated:
    def test_a(self):
        pytest.fail(\"x\")


class TestMarked:
    pytestmark = [pytest.mark.slow, pytest.mark.allow_fail(\"marked in the body\")]

    def test_b(self):
        pytest.fail(\"x\")


@mark.allow_fail(\"through an alias\")
def test_alias():
    pytest.fail(\"x\")


@pytest.mark.parametrize(\"v\", [pytest.param(1, marks=pytest.mark.allow_fail(\"one case\"))])
def test_param(v):
    pytest.fail(\"x\")


@unknown_mark.allow_fail(\"not pytest's\")
def test_unknown():
    pytest.fail(\"x\")


def test_plain():
    def inner():
        pytest.fail(\"x\")

    inner()


class TestTupleMarked:
    pytestmark = (pytest.mark.slow, pytest.mark.allow_fail(\"a tuple of marks\"))

    def test_c(self):
        pytest.fail(\"x\")
";
    let p = project("exempt_applied", CALL_CONTRACT, "", source);
    p.write("tests/helpers.py", "unknown_mark = object()\n");
    let (_, found, stderr) = check(&p);
    assert_eq!(
        found,
        [
            report(27, "MUT204", "test_param"),
            report(32, "MUT204", "test_unknown"),
            report(37, "MUT204", "test_plain.<locals>.inner"),
        ],
        "{stderr}"
    );

    let module_mark = "\
import pytest

pytestmark = pytest.mark.allow_fail(\"the module tests the failure path\")


def test_m():
    pytest.fail(\"x\")


class TestM:
    def test_n(self):
        def inner():
            pytest.fail(\"x\")

        inner()
";
    let p = project("exempt_module_mark", CALL_CONTRACT, "", module_mark);
    let (code, found, stderr) = check(&p);
    assert_eq!((code, found), (0, Vec::new()), "{stderr}");

    let reasonless = module_mark.replace("(\"the module tests the failure path\")", "");
    let p = project("exempt_module_bare", CALL_CONTRACT, "", &reasonless);
    let (code, found, stderr) = check(&p);
    assert_eq!(code, 1, "{stderr}");
    // One report for the mark, however many tests it marks.
    assert_eq!(
        found,
        [
            report(3, "exemption-without-reason", "<module>"),
            report(7, "MUT204", "test_m"),
            report(13, "MUT204", "TestM.test_n.<locals>.inner"),
        ],
        "{stderr}"
    );
}

/// A `pytestmark` the body may or may not end with (assigned under a condition, or changed after
/// its assignment) exempts nothing; a later assignment of the body itself does.
#[test]
fn a_pytestmark_the_body_may_not_end_with_exempts_nothing() {
    let source = "\
import sys

import pytest

pytestmark = []
if sys.platform == \"win32\":
    pytestmark = pytest.mark.allow_fail(\"only on Windows\")


def test_m():
    pytest.fail(\"x\")


class TestLater:
    pytestmark = [pytest.mark.allow_fail(\"first\")]
    pytestmark += [pytest.mark.slow]

    def test_n(self):
        pytest.fail(\"x\")


class TestOverwritten:
    if sys.platform == \"win32\":
        pytestmark = []
    pytestmark = [pytest.mark.allow_fail(\"the body ends with it\")]

    def test_o(self):
        pytest.fail(\"x\")
";
    let p = project("exempt_conditional_mark", CALL_CONTRACT, "", source);
    let (_, found, stderr) = check(&p);
    assert_eq!(
        found,
        [
            report(11, "MUT204", "test_m"),
            report(19, "MUT204", "TestLater.test_n"),
        ],
        "{stderr}"
    );
}

/// A helper that only runs inside exempt functions is allowed, in another module too; one that
/// also runs in a function without the mark is reported.
#[test]
fn a_helper_called_only_from_exempt_functions_is_allowed() {
    let helpers = "\
import pytest


def fail_now():
    pytest.fail(\"x\")


def fail_too():
    pytest.fail(\"x\")
";
    let source = "\
import pytest
from tests.helpers import fail_now, fail_too


@pytest.mark.allow_fail(\"checks the failure report\")
def test_ok():
    fail_now()
    fail_too()


def test_plain():
    fail_too()
";
    let p = project("exempt_helper", CALL_CONTRACT, "", source);
    p.write("tests/helpers.py", helpers);
    let (_, found, stderr) = check(&p);
    assert_eq!(found, [report(9, "MUT204", "fail_too")], "{stderr}");
}

#[test]
fn reasons_optional_exempts_a_bare_decorator_without_a_report() {
    let source = "\
import pytest


@pytest.mark.allow_fail
def test_bare():
    pytest.fail(\"x\")
";
    let optional = CALL_CONTRACT.replace("\"required\"", "\"optional\"");
    let p = project("exempt_optional", &optional, "", source);
    let (code, found, stderr) = check(&p);
    assert_eq!((code, found), (0, Vec::new()), "{stderr}");

    // Another contract listing it with a reason required still reports it, and is not exempt.
    let both = format!(
        "{optional}\n{}",
        CALL_CONTRACT.replace("no-pytest-fail", "no-pytest-fail-strict")
    );
    let p = project("exempt_optional_and_required", &both, "", source);
    let (code, found, stderr) = check(&p);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found,
        [
            report(4, "exemption-without-reason", "test_bare"),
            report(6, "MUT204", "test_bare"),
        ],
        "{stderr}"
    );
}

#[test]
fn a_defaults_table_and_an_unknown_name() {
    let source = "\
import pytest


@pytest.mark.allow_fail(\"checks the failure report\")
def test_ok():
    pytest.fail(\"x\")
";
    let contract = "\
[tool.heki.call-owners-defaults]
exempt-decorators = [{ name = \"pytest.mark.allow_fail\" }]

[[tool.heki.call-owners]]
name = \"no-pytest-fail\"
targets = [\"pytest.fail\"]
forbidden-callers = [\"tests.*\"]
";
    let p = project("exempt_defaults", contract, "", source);
    let (code, found, stderr) = check(&p);
    assert_eq!((code, found), (0, Vec::new()), "{stderr}");

    // A name no decorator resolves to matches nothing.
    let unknown = CALL_CONTRACT.replace("pytest.mark.allow_fail", "pytest.mark.never_written");
    let p = project("exempt_unknown_name", &unknown, "", source);
    let (_, found, stderr) = check(&p);
    assert_eq!(found, [report(6, "MUT204", "test_ok")], "{stderr}");

    let typo = CALL_CONTRACT.replace("reasons = ", "reason = ");
    let p = project("exempt_bad_key", &typo, "", source);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("reason"), "{stderr}");
}

#[test]
fn write_and_read_owners_honor_the_decorator() {
    let model = "\
class Config:
    def __init__(self) -> None:
        self.debug = False
";
    let source = "\
import pytest
from pkg.config import Config


@pytest.mark.allow_writes(\"sets up a broken config\")
def test_write(cfg: Config):
    cfg.debug = True
    return cfg.debug


def test_plain(cfg: Config):
    cfg.debug = True
    return cfg.debug
";
    let contract = "\
[[tool.heki.write-owners]]
name = \"config-writes\"
targets = [\"pkg.config.Config.debug\"]
forbidden-writers = [\"tests.*\"]
exempt-decorators = [{ name = \"pytest.mark.allow_writes\" }]

[[tool.heki.read-owners]]
name = \"config-reads\"
targets = [\"pkg.config.Config.debug\"]
forbidden-readers = [\"tests.*\"]
exempt-decorators = [{ name = \"pytest.mark.allow_writes\" }]
";
    let p = project("exempt_owners", contract, "", source);
    p.write("pkg/__init__.py", "").write("pkg/config.py", model);
    let (_, found, stderr) = check(&p);
    assert_eq!(
        found,
        [
            report(12, "MUT201", "test_plain"),
            report(13, "MUT203", "test_plain"),
        ],
        "{stderr}"
    );
}

/// The report of a decorator without a reason is a suppression report: a comment cannot hide
/// it, a baseline can record it.
#[test]
fn the_report_is_not_suppressible_and_a_baseline_records_it() {
    let source = "\
import pytest


@pytest.mark.allow_fail  # heki: ignore
def test_bad():
    pytest.fail(\"x\")  # heki: ignore[MUT204]
";
    let p = project("exempt_suppressed", CALL_CONTRACT, "", source);
    let (code, reports, stderr) = check(&p);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        reports,
        [report(4, "exemption-without-reason", "test_bad")],
        "{stderr}"
    );

    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let baseline = p.read("b.toml");
    assert!(baseline.contains("exemption-without-reason"), "{baseline}");
    let (code, stdout, stderr) =
        p.heki(&["check", "--baseline", "b.toml", "--output-format", "json"]);
    assert_eq!((code, found(&stdout)), (0, Vec::new()), "{stderr}");
}

#[test]
fn an_unused_decorator_entry_is_an_unused_allowance() {
    let source = "\
import pytest


@pytest.mark.allow_fail(\"checks the failure report\")
def test_ok():
    pytest.fail(\"x\")
";
    let contract = format!(
        "{}unused-allowances = \"error\"\n",
        CALL_CONTRACT.replace(
            "reasons = \"required\" }]",
            "reasons = \"required\" }, { name = \"pytest.mark.allow_other\" }]"
        )
    );
    let p = project("exempt_unused", &contract, "", source);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    let unused: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{stderr}");
    assert!(
        unused[0].starts_with(
            "error: `exempt-decorators` entry `pytest.mark.allow_other` of call-owners `no-pytest-fail`"
        ),
        "{stderr}"
    );
}
