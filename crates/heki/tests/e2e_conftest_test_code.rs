//! A `conftest.py` is test code wherever it sits, the project root included, as `tests/conftest.py`
//! is: the rules that skip test code (`EFF101`, `EFF105`, `EFF106` under `relax-async-in-tests`,
//! `EFF117`, `EFF118`) and the split `heki recommend` makes treat both alike. A module whose name
//! only starts with `conftest` is no test code.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

/// The places the same source is written: the project root, a test directory, a package
/// directory, and a module that is not a `conftest.py`.
const PLACES: [&str; 4] = [
    "conftest.py",
    "tests/conftest.py",
    "pkg/conftest.py",
    "conftest_utils.py",
];

/// The places of [`PLACES`] a run of `args` reports `code` in, when `source` is written at each.
fn reported_places(name: &str, code: &str, source: &str, args: &[&str]) -> Vec<&'static str> {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "");
    for place in PLACES {
        p.write(place, source);
    }
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (status, stdout, stderr) = p.check(&all);
    assert!(status == 0 || status == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let paths: BTreeSet<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == code)
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    PLACES.into_iter().filter(|x| paths.contains(x)).collect()
}

/// Only the module that is no `conftest.py` is reported.
fn assert_only_the_plain_module_reported(name: &str, code: &str, source: &str, args: &[&str]) {
    assert_eq!(
        reported_places(name, code, source, args),
        ["conftest_utils.py"],
        "{code}"
    );
}

#[test]
fn eff101_skips_a_conftest_at_any_depth() {
    let source = "import time\n\n\nasync def fixture():\n    time.sleep(1)\n";
    assert_only_the_plain_module_reported("conftest_eff101", "EFF101", source, &[]);
    // `relax-async-in-tests = false` checks them all.
    let p = Project::new("conftest_eff101_unrelaxed");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    );
    for place in PLACES {
        p.write(place, source);
    }
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let paths: BTreeSet<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths.len(), PLACES.len(), "{paths:?}");
}

#[test]
fn eff105_skips_a_conftest_at_any_depth() {
    let source = "async def fixture(path: str):\n    return open(path).read()\n";
    assert_only_the_plain_module_reported(
        "conftest_eff105",
        "EFF105",
        source,
        &["--extend-select", "EFF105"],
    );
}

#[test]
fn eff106_skips_a_conftest_at_any_depth() {
    let source = "import asyncio\nimport threading\n\n_lock = threading.Lock()\n\n\n\
                  async def fixture():\n    with _lock:\n        await asyncio.sleep(1)\n";
    assert_only_the_plain_module_reported(
        "conftest_eff106",
        "EFF106",
        source,
        &["--select", "EFF106"],
    );
}

#[test]
fn eff117_skips_a_conftest_at_any_depth() {
    let source = "import threading


class Stats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        with self._lock:
            self.received += 1

    def reset(self) -> None:
        self.received = 0
";
    assert_only_the_plain_module_reported(
        "conftest_eff117",
        "EFF117",
        source,
        &["--extend-select", "EFF117"],
    );
}

#[test]
fn eff118_skips_a_conftest_at_any_depth() {
    let source = "import anyio


def _delete(name: str) -> None:
    print(\"deleting\", name)


async def run(name: str) -> None:
    try:
        await anyio.sleep(10)
    finally:
        await anyio.to_thread.run_sync(_delete, name)
";
    assert_only_the_plain_module_reported(
        "conftest_eff118",
        "EFF118",
        source,
        &["--extend-select", "EFF118"],
    );
}

#[test]
fn recommend_lists_a_conftest_with_the_test_code() {
    let p = Project::new("conftest_recommend");
    p.write("pkg/__init__.py", "")
        .write("app.py", "async def poll(client):\n    client.run()\n");
    for place in PLACES {
        p.write(
            place,
            "async def fixture(client):\n    client.run()\n    client.stop()\n",
        );
    }
    let (_, out, err) = p.heki(&["recommend", "--all"]);
    // The project's own functions are table rows; every conftest, at any depth, is test code on
    // the line after them.
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .collect();
    assert_eq!(rows.len(), 3, "{out}{err}");
    assert_eq!(
        rows[..2]
            .iter()
            .map(|l| l.split_whitespace().next().unwrap())
            .collect::<Vec<_>>(),
        ["conftest_utils.fixture", "app.poll"],
        "{out}{err}"
    );
    assert_eq!(
        rows[2],
        "    3 row(s) in tests, samples or vendored code \
         (conftest.fixture, pkg.conftest.fixture, tests.conftest.fixture)",
        "{out}{err}"
    );
}
