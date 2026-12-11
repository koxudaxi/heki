//! A lambda that a passed-to table of an effect boundary selects in a test an
//! `exempt-decorators` entry exempts, end to end through the real binary: the table selects the
//! calls of every module, tests included, so a test building a spec with its own condition is
//! exempted by its marker (on the test or on its class) when the marker states a reason. The
//! exempt lambda is not searched, and the marker is used where that lambda would break the
//! boundary.

mod common;

use common::Project;
use serde_json::Value;

const MODELS: &str = "\
class Order:
    def __init__(self, items):
        self.items = items
        self.total = 0
        self.status = \"new\"
";

const PASSES: &str = "\
from typing import Callable

from shop.models import Order


class PassSpec:
    def __init__(self, name: str, when: Callable[[Order], bool]):
        self.name, self.when = name, when


PASSES = [PassSpec(\"sort\", when=lambda order: order.status == \"new\")]
";

/// The tests: `test_tax` carries `MARKER` and builds the condition `TAX`, the methods of
/// `TestTotals` carry their class's marker and `test_small` builds `SMALL`, and `test_big`
/// carries none.
const TESTS: &str = "\
import pytest

from shop.models import Order
from shop.passes import PassSpec


MARKER
def test_tax():
    spec = PassSpec(\"tax\", when=TAX)
    assert not spec.when(Order([]))


def test_big():
    spec = PassSpec(\"big\", when=lambda order: order.total > 100)
    assert not spec.when(Order([]))


@pytest.mark.allow_reads(\"the totals are what these tests check\")
class TestTotals:
    def test_small(self):
        spec = PassSpec(\"small\", when=SMALL)
        assert spec.when(Order([]))
";

/// Conditions reading what the boundary forbids and what it does not.
const TOTAL: &str = "lambda order: order.total > 0";
const STATUS: &str = "lambda order: order.status == \"new\"";

fn project(name: &str, marker: &str, (tax, small): (&str, &str)) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"shop\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"conditions-read-no-total\"\n\
         scopes = [{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\" }]\n\
         forbid-reads = [\"Order.total\"]\n\
         exempt-decorators = [{ name = \"pytest.mark.allow_reads\" }]\n\
         unused-allowances = \"warning\"\n",
    )
    .write("shop/__init__.py", "")
    .write("shop/models.py", MODELS)
    .write("shop/passes.py", PASSES)
    .write("tests/__init__.py", "")
    .write(
        "tests/test_passes.py",
        &(TESTS.replace("MARKER", marker))
            .replace("TAX", tax)
            .replace("SMALL", small),
    );
    p
}

/// `line rule qualname` of every report of the tests, and the run's warnings.
fn reports(p: &Project) -> (Vec<String>, Vec<String>) {
    let (code, stdout, stderr) = p.check(&["--no-cache", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found = (diags.iter())
        .map(|d| {
            assert_eq!(d["path"], "tests/test_passes.py", "{d}");
            format!(
                "{} {} {}",
                d["line"],
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap()
            )
        })
        .collect();
    let warnings = (stderr.lines())
        .filter(|l| l.starts_with("warning: "))
        .map(str::to_owned)
        .collect();
    (found, warnings)
}

/// The report on the lambda of `test_big`, which no marker exempts.
const BIG: &str = "14 EFF201 test_big.<locals>.<lambda>";

const REASON: &str = "@pytest.mark.allow_reads(\"the tax condition is checked on a total\")";

/// Each marker is used where the lambda of its test reads what the boundary forbids: on the
/// test, and on the test's class.
#[test]
fn a_lambda_a_marked_test_passes_is_exempt_and_uses_the_marker() {
    for (name, conditions) in [
        ("passed_to_exempt_used_on_test", (TOTAL, STATUS)),
        ("passed_to_exempt_used_on_class", (STATUS, TOTAL)),
    ] {
        let (found, warnings) = reports(&project(name, REASON, conditions));
        assert_eq!(found, [BIG], "{name}: {warnings:?}");
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
    }
}

/// The exempt lambdas are judged as the boundary without its exemptions would judge them: a
/// marker whose lambdas read nothing the boundary forbids allowed nothing.
#[test]
fn a_marker_whose_lambdas_read_nothing_forbidden_is_unused() {
    let p = project("passed_to_exempt_unused", REASON, (STATUS, STATUS));
    let (found, warnings) = reports(&p);
    assert_eq!(found, [BIG], "{warnings:?}");
    assert_eq!(
        warnings,
        [
            "warning: `exempt-decorators` entry `pytest.mark.allow_reads` of effect-boundaries \
             `conditions-read-no-total` (contract at pyproject.toml:7) allowed no access in the \
             analyzed files"
        ]
    );
}

/// A marker stating no reason exempts nothing: its test's lambda is searched.
#[test]
fn a_marker_without_a_reason_leaves_the_lambda_searched() {
    let p = project(
        "passed_to_exempt_no_reason",
        "@pytest.mark.allow_reads",
        (TOTAL, STATUS),
    );
    let (found, _) = reports(&p);
    assert_eq!(
        found,
        [
            "7 exemption-without-reason test_tax",
            "9 EFF201 test_tax.<locals>.<lambda>",
            BIG,
        ]
    );
}
