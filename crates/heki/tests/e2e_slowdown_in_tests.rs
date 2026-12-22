//! The rules that report slower code skip test code as pytest finds it (`relax-slowdown-in-tests`,
//! on by default): the functions of a `test_*.py` file, a `conftest.py`, a file under `tests/`, and
//! a file the project's pytest settings name. A `test_*` function in any other file is production
//! code. `relax-slowdown-in-tests = false` reports them there too, a
//! rule that reports a bug is not affected, and production code is reported either way.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

const SLOW_BODY: &str =
    "    out = []\n    for x in items:\n        out = out + [x]\n    return out\n";

const BUG: &str = "def scan(text):\n    yield text\n\n\ndef helper():\n    scan(1)\n";

fn slow(function: &str) -> String {
    format!("def {function}(items):\n{SLOW_BODY}")
}

/// The files `code` is reported in, for a project written with `lint` as its `[tool.heki.lint]`.
fn reported_files(name: &str, lint: &str, code: &str) -> BTreeSet<String> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.pytest.ini_options]\npython_files = [\"checks_*.py\"]\n\n[tool.heki.lint]\nextend-select = [\"EFF116\", \"OPT101\"]\n{lint}\n"
        ),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/prod.py", &format!("{}\n\n{BUG}", slow("concat")));
    p.write("pkg/test_prod.py", &format!("{}\n\n{BUG}", slow("concat")));
    p.write("pkg/conftest.py", &format!("{}\n\n{BUG}", slow("concat")));
    p.write(
        "pkg/checks_prod.py",
        &format!("{}\n\n{BUG}", slow("concat")),
    );
    p.write(
        "pkg/in_function.py",
        &format!("{}\n\n{BUG}", slow("test_concat")),
    );
    p.write(
        "pkg/stats.py",
        &format!(
            "class Series:\n    def test_causality(self, items):\n{}",
            SLOW_BODY.replace("    ", "        ")
        ),
    );
    p.write("tests/test_x.py", &slow("test_concat"));
    p.write("examples/bench.py", &slow("test_concat"));
    let (status, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(status == 0 || status == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .filter(|d| d["rule_code"] == code)
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn a_slowdown_rule_is_silent_in_test_code_by_default() {
    assert_eq!(
        reported_files("slowdown_tests_default", "", "OPT101"),
        set(&[
            "examples/bench.py",
            "pkg/in_function.py",
            "pkg/prod.py",
            "pkg/stats.py"
        ])
    );
}

#[test]
fn the_setting_reports_slowdown_in_test_code_too() {
    assert_eq!(
        reported_files(
            "slowdown_tests_kept",
            "relax-slowdown-in-tests = false",
            "OPT101"
        ),
        set(&[
            "examples/bench.py",
            "pkg/checks_prod.py",
            "pkg/conftest.py",
            "pkg/in_function.py",
            "pkg/prod.py",
            "pkg/stats.py",
            "pkg/test_prod.py",
            "tests/test_x.py"
        ])
    );
}

#[test]
fn a_bug_rule_still_reports_in_test_code() {
    assert_eq!(
        reported_files("slowdown_tests_bug", "", "EFF116"),
        set(&[
            "pkg/checks_prod.py",
            "pkg/conftest.py",
            "pkg/in_function.py",
            "pkg/prod.py",
            "pkg/test_prod.py"
        ])
    );
}
