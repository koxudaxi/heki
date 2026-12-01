//! Owner-contract targets naming attributes a library object serves through `__getattr__`
//! (`pytest.mark.skip`), end to end through the real binary: a load of such a name is a read
//! even where it is called (a decorator, an expression, `from pytest import mark`, module level
//! and class bodies), and the call stays a call. A `read-owners` target naming code outside the
//! project that the analyzed files only call is an unmatched entry under
//! `unmatched-contract-entries = "error"`, with the reason.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, function, target)` of every diagnostic, sorted, and the warnings.
fn found(p: &Project) -> (Vec<(u64, String, String, String)>, String) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String, String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let quoted: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                quoted[0].to_owned(),
                quoted[1].to_owned(),
            )
        })
        .collect();
    out.sort();
    (out, stderr)
}

fn at(line: u64, code: &str, func: &str, target: &str) -> (u64, String, String, String) {
    (line, code.to_owned(), func.to_owned(), target.to_owned())
}

fn project(name: &str, unmatched: &str, read_targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "g"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT203", "MUT204"]
unmatched-contract-entries = "{unmatched}"

[[tool.heki.read-owners]]
name = "raw-skip-marks"
targets = [{read_targets}]

[[tool.heki.call-owners]]
name = "raw-skip-calls"
targets = ["pytest.mark.skip", "pytest.mark._private"]
"#
        ),
    )
    .write("tests/__init__.py", "")
    .write(
        "tests/test_marks.py",
        r#"import pytest
from pytest import mark


@pytest.mark.skip(reason="x")
def test_skip() -> None: ...


@mark.skipif(True, reason="x")
def test_skipif() -> None: ...


def test_call() -> None:
    pytest.skip("x")


class TestGroup:
    pytestmark = pytest.mark.skip(reason="y")


pytestmark = [pytest.mark.skipif(False, reason="z")]
SKIP = mark.skip
pytest.mark._private()
"#,
    );
    p
}

/// The shape of the issue: none of the marks was a read, so the `read-owners` contract
/// reported nothing; the decorator call is also a call of `pytest.mark.skip`. A private name is
/// no name `MarkGenerator` serves: its call stays a call only.
#[test]
fn served_names_are_read_where_they_are_called() {
    let p = project(
        "getattr_targets_repro",
        "warning",
        r#""pytest.mark.skip", "pytest.mark.skipif", "pytest.mark._private""#,
    );
    let (diags, warnings) = found(&p);
    assert_eq!(
        diags,
        vec![
            at(5, "MUT203", "<module>", "pytest.mark.skip"),
            at(5, "MUT204", "<module>", "pytest.mark.skip"),
            at(9, "MUT203", "<module>", "pytest.mark.skipif"),
            at(18, "MUT203", "TestGroup", "pytest.mark.skip"),
            at(18, "MUT204", "TestGroup", "pytest.mark.skip"),
            at(21, "MUT203", "<module>", "pytest.mark.skipif"),
            at(22, "MUT203", "<module>", "pytest.mark.skip"),
            at(23, "MUT204", "<module>", "pytest.mark._private"),
        ]
    );
    assert!(warnings.is_empty(), "{warnings}");
}

/// A `read-owners` target naming a function outside the project that the files only call can
/// never match: under `"error"` the entry is reported with the reason, under `"warning"` it
/// stays a rule about any later use, as an unused one (`pytest.fail`) and a glob do.
#[test]
fn a_read_target_the_files_only_call_is_unmatched_under_error() {
    let targets =
        r#""pytest.skip", "pytest.mark._private", "pytest.mark.skip", "pytest.fail", "pytest.s*""#;
    let reason = "names no read outside the project (only calls of it, and no library \
                  `__getattr__` heki knows serves it) in the analyzed files";
    let p = project("getattr_targets_unmatched", "error", targets);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stderr}");
    let unmatched: Vec<&str> = stderr.lines().filter(|l| l.contains(reason)).collect();
    assert_eq!(unmatched.len(), 2, "{stderr}");
    assert!(unmatched[0].contains("`pytest.skip`"), "{stderr}");
    assert!(unmatched[1].contains("`pytest.mark._private`"), "{stderr}");
    let p = project("getattr_targets_unmatched_warning", "warning", targets);
    let (_, warnings) = found(&p);
    assert!(!warnings.contains("names no"), "{warnings}");
}
