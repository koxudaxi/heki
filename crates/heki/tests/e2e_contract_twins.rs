//! A contract rule and a default rule that report one finding at one site: the contract's report
//! takes the place of the default rule's where both run, with the stronger tier and severity of
//! the two, and the default rule's report stays where the contract's rule does not run or a
//! comment suppresses only the contract's report (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

/// `(line, rule, certainty, severity)` of every report in `file`.
fn found(p: &Project, file: &str, args: &[&str]) -> Vec<(u64, String, String, String)> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .filter(|d| d["path"] == file)
        .map(|d| {
            let text = |k: &str| d[k].as_str().unwrap().to_owned();
            let line = d["line"].as_u64().unwrap();
            (line, text("rule_code"), text("certainty"), text("severity"))
        })
        .collect()
}

fn r(line: u64, rule: &str, certainty: &str, severity: &str) -> (u64, String, String, String) {
    (
        line,
        rule.to_owned(),
        certainty.to_owned(),
        severity.to_owned(),
    )
}

const UTIL: &str = r#"import time

import requests


def wait_and_fetch() -> None:
    time.sleep(1)
    requests.get("https://example.com")
"#;

const HANDLERS: &str = r#"import time

from app.util import wait_and_fetch


async def sleeps() -> None:
    time.sleep(1)


async def through_helper() -> None:
    wait_and_fetch()


async def reads_file(path: str) -> str:
    with open(path) as f:
        return f.read()


async def suppressed() -> None:
    time.sleep(1)  # heki: ignore[EFF201]
"#;

/// An effect boundary's report of a blocking call takes the place of the `EFF101` or `EFF105`
/// report of the same call: one report, exact and an error where the default rule's is. A
/// blocking call of another effect at the same call stays the default rule's, and so do the
/// calls the boundary reports nowhere (`f.read()` after `open`, one report per effect).
#[test]
fn an_effect_boundary_report_takes_the_blocking_call_report_of_its_effect() {
    let p = Project::new("twins_effects");
    let config = |fail: &str| {
        format!(
            "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"app.handlers.*\"]\nforbid = [\"sleep\", \"blocking-fs\"]\n{fail}"
        )
    };
    p.write("pyproject.toml", &config(""))
        .write("app/__init__.py", "")
        .write("app/util.py", UTIL)
        .write("app/handlers.py", HANDLERS);
    let h = "app/handlers.py";
    let taken = vec![
        r(7, "EFF201", "exact", "error"),
        r(11, "EFF101", "exact", "error"),
        r(11, "EFF201", "exact", "error"),
        r(15, "EFF201", "exact", "error"),
        r(16, "EFF105", "heuristic", "warning"),
        // A comment suppressing the boundary's report leaves the default rule's.
        r(20, "EFF101", "exact", "error"),
    ];
    assert_eq!(found(&p, h, &[]), taken);
    // Where the boundary's rule does not run, the default rules report as with no contract.
    assert_eq!(
        found(&p, h, &["--ignore", "EFF201"]),
        vec![
            r(7, "EFF101", "exact", "error"),
            r(11, "EFF101", "exact", "error"),
            r(11, "EFF101", "exact", "error"),
            r(15, "EFF105", "exact", "warning"),
            r(16, "EFF105", "heuristic", "warning"),
            r(20, "EFF101", "exact", "error"),
        ]
    );
    // Where the default rules do not run, the boundary's reports are its own.
    assert_eq!(
        found(&p, h, &["--ignore", "EFF101,EFF105"]),
        vec![
            r(7, "EFF201", "heuristic", "error"),
            r(11, "EFF201", "heuristic", "error"),
            r(15, "EFF201", "heuristic", "error"),
        ]
    );
    // `fail = false` takes nothing away from the default rule's error.
    p.write("pyproject.toml", &config("fail = false\n"));
    assert_eq!(found(&p, h, &[]), taken);
}

const BOX: &str = r#"import functools


class Box:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.other: list[int] = []

    @functools.cached_property
    def total(self) -> int:
        return sum(self.items)

    @functools.cached_property
    def count(self) -> int:
        return len(self.items) + len(self.other)

    def reset(self) -> None:
        self.__dict__.pop("total", None)
        self.__dict__.pop("count", None)

    def add(self, x: int) -> None:
        self.items.append(x)

    def add_quietly(self, x: int) -> None:
        self.items.append(x)  # heki: ignore[MUT208]

    def add_other(self, x: int) -> None:
        self.other.append(x)


class Sub(Box):
    def push(self, x: int) -> None:
        self.items.append(x)
"#;

/// An `invalidation` report of a write takes the place of the `MUT101` reports of the write, one
/// per cached property the write leaves stale, also in a subclass's method. A write of a member
/// no contract names stays `MUT101`'s, and a comment suppressing `MUT208` shows every report it
/// took, as with no contract, and counts as used.
#[test]
fn an_invalidation_report_takes_the_stale_cache_reports_of_its_write() {
    let p = Project::new("twins_invalidation");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\"]\nreport-unused-suppressions = true\n\n[[tool.heki.invalidation]]\nname = \"items-index\"\ntargets = [\"app.box.Box.items\"]\ninvalidators = [\"app.box.Box.reset\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/box.py", BOX);
    let b = "app/box.py";
    let stale = |line: u64| r(line, "MUT101", "exact", "error");
    assert_eq!(
        found(&p, b, &[]),
        vec![
            r(22, "MUT208", "exact", "error"),
            stale(25),
            stale(25),
            stale(28),
            r(33, "MUT208", "exact", "error"),
        ]
    );
    assert_eq!(
        found(&p, b, &["--ignore", "MUT208"]),
        vec![
            stale(22),
            stale(22),
            stale(25),
            stale(25),
            stale(28),
            stale(33),
            stale(33),
        ]
    );
    assert_eq!(
        found(&p, b, &["--ignore", "MUT101"]),
        vec![
            r(22, "MUT208", "heuristic", "error"),
            r(33, "MUT208", "heuristic", "error"),
        ]
    );
}
