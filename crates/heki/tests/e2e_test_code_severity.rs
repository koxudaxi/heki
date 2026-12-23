//! The default severity in test code (a `warning` for the default rules, an `error` for a file that
//! does not parse), what overrides it, and what such a warning never does: stand for an error of the
//! application, or let a run over an incomplete analysis replace saved records (end to end,
//! through the real binary and the real server).

mod common;

use common::Project;
use common::lsp::{Lsp, uri_in};
use serde_json::Value;

/// One report of each default rule.
const EVERY_DEFAULT_RULE: &str = r#"import sqlite3
import threading
import time
from collections.abc import Mapping
from functools import lru_cache

import pandas as pd
import requests


async def handler() -> None:
    time.sleep(1)


def fetch_all(urls: list[str]) -> list[str]:
    out = []
    for url in urls:
        out.append(requests.get(url).text)
    return out


def names(cursor: sqlite3.Cursor, ids: list[int]) -> list[str]:
    out = []
    for i in ids:
        cursor.execute("SELECT name FROM users WHERE id = ?", (i,))
        out.append(cursor.fetchone()[0])
    return out


class Registry:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._items: dict[str, int] = {}

    def size(self) -> int:
        with self._lock:
            return len(self._items)

    def add(self, key: str) -> int:
        with self._lock:
            self._items[key] = 1
            return self.size()


def lines(text: str):
    for line in text.splitlines():
        yield line.strip()


def run(text: str) -> None:
    lines(text)


def drop(table) -> None:
    if isinstance(table, dict):
        table.pop("secret", None)


def without(table: Mapping[str, int]) -> None:
    drop(table)


@lru_cache(maxsize=32)
def fields(name: str) -> list[str]:
    return [name, "id"]


def extended(name: str) -> list[str]:
    result = fields(name)
    result.append("extra")
    return result


def ordered(values: list[int]) -> list[int]:
    list(values).sort()
    return values


def squares(n: int) -> list[int]:
    out = []
    for i in range(n):
        out = out + [i * i]
    return out


def square_of(n: int) -> dict[int, int]:
    found = {}
    for i in range(n):
        found = {**found, i: i * i}
    return found


def load(chunks: list[pd.DataFrame]) -> pd.DataFrame:
    df = pd.DataFrame()
    for chunk in chunks:
        df = pd.concat([df, chunk])
    return df
"#;

const BLOCKING: &str = "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n";

/// An exact `MUT119` report, an `error` in application code.
const LOST: &str =
    "def ordered(values: list[int]) -> list[int]:\n    list(values).sort()\n    return values\n";

/// An exact `MUT101` report.
const SETTINGS: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, raw: dict[str, str]) -> None:
        self.raw = raw

    @cached_property
    def keys(self) -> tuple[str, ...]:
        return tuple(self.raw)

    def replace(self, raw: dict[str, str]) -> None:
        self.raw = raw
"#;

const BROKEN: &str = "def f(:\n";

/// The project with the lines `lint` in `[tool.heki.lint]`.
fn project(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}"),
    );
    p
}

/// `heki check` with JSON output and no option that changes what fails: its exit code, and
/// `path rule severity certainty` of each report.
fn check(p: &Project, args: &[&str]) -> (i32, Vec<String>) {
    let mut all = vec!["check", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.heki(&all);
    let diags: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    let text = |d: &Value, k: &str| d[k].as_str().unwrap().to_owned();
    let shown = |d: &Value| {
        ["path", "rule_code", "severity", "certainty"]
            .map(|k| text(d, k))
            .join(" ")
    };
    (code, diags.iter().map(shown).collect())
}

#[test]
fn a_default_rule_reports_a_warning_in_test_code_and_its_own_severity_beside_it() {
    let shown = "relax-async-in-tests = false\nrelax-slowdown-in-tests = false\n";
    let p = project("severity_every_rule", shown);
    p.write("app/api.py", EVERY_DEFAULT_RULE);
    let (code, application) = check(&p, &[]);
    assert_eq!(code, 1);
    assert_eq!(
        application,
        [
            "app/api.py EFF101 error exact",
            "app/api.py EFF102 warning exact",
            "app/api.py EFF103 warning exact",
            "app/api.py EFF109 error exact",
            "app/api.py EFF116 warning exact",
            "app/api.py MUT110 warning exact",
            "app/api.py MUT114 error exact",
            "app/api.py MUT119 error exact",
            "app/api.py OPT101 warning exact",
            "app/api.py OPT102 warning exact",
            "app/api.py DATA101 warning exact",
        ]
    );
    std::fs::rename(p.dir.join("app"), p.dir.join("tests")).unwrap();
    let (code, tests) = check(&p, &[]);
    assert_eq!(code, 0);
    let warned: Vec<String> = (application.iter())
        .map(|r| r.replace("app/", "tests/").replace(" error ", " warning "))
        .collect();
    assert_eq!(tests, warned);
}

#[test]
fn a_broken_test_file_fails_the_run_and_the_help_only_says_to_fix_it() {
    let broken = |name: &str, lint: &str| {
        let p = project(name, lint);
        p.write("tests/test_a.py", "def test_a(:\n");
        std::fs::write(p.dir.join("tests/latin.py"), b"x = '\xe9'\n").unwrap();
        p
    };
    let p = broken("severity_syntax", "");
    let reports = |severity: &str| {
        ["latin", "test_a"]
            .map(|file| format!("tests/{file}.py invalid-syntax {severity} exact"))
            .to_vec()
    };
    assert_eq!(check(&p, &[]), (1, reports("error")));
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("tests/test_a.py:1:12: invalid-syntax [error] syntax error")
            && stdout.contains("\n  = help: fix the syntax error\n")
            && stdout.contains("tests/latin.py:1:1: invalid-syntax [error] ")
            && stdout.contains(") that names another encoding\n"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("extend-exclude") && !stderr.contains("extend-exclude"),
        "{stdout}{stderr}"
    );
    // The commands that go on without the file name it at the same severity.
    let (code, _, stderr) = p.heki(&["snapshot"]);
    assert!(
        code == 0 && stderr.contains("invalid-syntax [error] syntax error"),
        "{stderr}"
    );
    // A project that keeps such files on purpose says so.
    let p = broken(
        "severity_syntax_kept",
        "severity = { invalid-syntax = \"warning\" }\n",
    );
    assert_eq!(check(&p, &[]), (0, reports("warning")));
}

#[test]
fn the_configuration_restores_the_failure() {
    let files = |lint: &str| {
        let p = project("severity_restored", lint);
        p.write("tests/test_api.py", LOST)
            .write("tests/broken.py", BROKEN);
        p
    };
    let run = |lint: &str, args: &[&str]| {
        let (code, reports) = check(&files(lint), args);
        let severity = |rule: &str| {
            let report = reports.iter().find(|r| r.contains(rule)).unwrap();
            report.split(' ').nth(2).unwrap().to_owned()
        };
        (code, severity("MUT119"), severity("invalid-syntax"))
    };
    let expect = |code: i32, rule: &str, syntax: &str| (code, rule.to_owned(), syntax.to_owned());
    let passing = "severity = { invalid-syntax = \"warning\" }\n";
    let failing = format!("fail-on = \"warning\"\n{passing}");
    assert_eq!(run("", &[]), expect(1, "warning", "error"));
    assert_eq!(run(passing, &[]), expect(0, "warning", "warning"));
    assert_eq!(run(&failing, &[]), expect(1, "warning", "warning"));
    assert_eq!(
        run(passing, &["--fail-on", "warning"]),
        expect(1, "warning", "warning")
    );
    for (lint, rule, syntax) in [
        ("fail = [\"MUT119\"]\n", "error", "error"),
        ("fail = [\"invalid-syntax\"]\n", "warning", "error"),
        // `ALL` and the prefixes name rules, and `invalid-syntax` is none.
        (
            "fail = [\"ALL\"]\nseverity = { Invalid-Syntax = \"warning\" }\n",
            "error",
            "warning",
        ),
        ("severity = { MUT119 = \"error\" }\n", "error", "error"),
        (
            "severity = { change-lost-on-new-object = \"error\" }\n",
            "error",
            "error",
        ),
        (
            "fail = [\"invalid-syntax\"]\nseverity = { invalid-syntax = \"warning\" }\n",
            "warning",
            "error",
        ),
    ] {
        assert_eq!(run(lint, &[]), expect(1, rule, syntax), "{lint}");
    }
}

#[test]
fn invalid_syntax_takes_a_severity_in_application_code_and_is_no_rule_elsewhere() {
    let p = project(
        "severity_syntax_configured",
        "severity = { invalid-syntax = \"warning\" }\n",
    );
    p.write("app/broken.py", BROKEN);
    let warned = vec!["app/broken.py invalid-syntax warning exact".to_owned()];
    assert_eq!(check(&p, &[]), (0, warned));
    for lint in [
        "ignore = [\"invalid-syntax\"]\n",
        "extend-select = [\"invalid-syntax\"]\n",
        "per-file-ignores = { \"app/**\" = [\"invalid-syntax\"] }\n",
        "severity = { invalid-sintax = \"warning\" }\n",
    ] {
        let p = project("severity_syntax_refused", lint);
        let (code, _, stderr) = p.heki(&["check"]);
        assert!(
            code == 2 && stderr.contains("unknown rule selector `invalid-"),
            "{lint}: {stderr}"
        );
    }
}

#[test]
fn a_contract_an_opt_in_rule_and_a_suppression_comment_fail_in_test_code_too() {
    let contract = "inline-suppressions = \"report\"\nrelax-async-in-tests = false\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"no-waits\"\nscopes = [\"tests.*\"]\nforbid = [\"blocking\"]\n";
    let p = project("severity_contract", contract);
    p.write("tests/__init__.py", "")
        .write("tests/test_api.py", BLOCKING);
    // The contract's report is an error beside the default rule's warning.
    let reports = vec![
        "tests/test_api.py EFF101 warning exact".to_owned(),
        "tests/test_api.py EFF201 error heuristic".to_owned(),
    ];
    assert_eq!(check(&p, &[]), (1, reports));
    // The comment that suppresses it is a report that fails the run.
    p.write(
        "tests/test_api.py",
        &BLOCKING.replace("sleep(1)", "sleep(1)  # heki: ignore[EFF201]"),
    );
    let (code, reports) = check(&p, &[]);
    assert_eq!(code, 1);
    assert_eq!(
        reports,
        [
            "tests/test_api.py EFF101 warning exact",
            "tests/test_api.py inline-suppression error exact",
        ]
    );
    // An opt-in rule runs because the project named it.
    let p = project("severity_opt_in", "extend-select = [\"MUT101\"]\n");
    p.write("tests/test_settings.py", SETTINGS);
    let (code, reports) = check(&p, &[]);
    assert_eq!(reports, ["tests/test_settings.py MUT101 error exact"]);
    assert_eq!(code, 1);
}

#[test]
fn a_contract_that_does_not_fail_leaves_the_severity_of_the_default_report_beside_it() {
    let boundary = "relax-async-in-tests = false\n\n[[tool.heki.effect-boundaries]]\nname = \"no-waits\"\nscopes = [\"*\"]\nforbid = [\"blocking\"]\nfail = false\n";
    let p = project("severity_contract_advisory", boundary);
    p.write("tests/test_api.py", BLOCKING)
        .write("app.py", BLOCKING);
    let reports = [
        "app.py EFF101 error exact",
        "app.py EFF201 warning heuristic",
        "tests/test_api.py EFF101 warning exact",
        "tests/test_api.py EFF201 warning heuristic",
    ];
    assert_eq!(check(&p, &[]), (1, reports.map(str::to_owned).to_vec()));
    assert_eq!(check(&p, &["tests"]).0, 0);
}

#[test]
fn a_baseline_holds_the_reports_of_test_code_as_before() {
    let p = project("severity_baseline", "");
    p.write("tests/test_api.py", LOST)
        .write("tests/broken.py", BROKEN);
    let with = ["--baseline", "base.toml"];
    let (code, _, stderr) = p.heki(&["check", with[0], with[1], "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let baseline = p.read("base.toml");
    assert!(
        baseline.contains("MUT119") && baseline.contains("invalid-syntax"),
        "{baseline}"
    );
    assert_eq!(check(&p, &with), (0, Vec::new()));
    // A new finding is shown at its severity: a warning in test code, an error beside it.
    p.write("tests/test_more.py", LOST);
    let more = "tests/test_more.py MUT119 warning exact".to_owned();
    assert_eq!(check(&p, &with), (0, vec![more.clone()]));
    p.write("app.py", LOST);
    let app = "app.py MUT119 error exact".to_owned();
    assert_eq!(check(&p, &with), (1, vec![app, more]));
}

#[test]
fn sarif_and_github_write_the_severity_of_test_code() {
    let p = Project::new("severity_formats");
    p.write("tests/broken.py", BROKEN)
        .write("tests/test_api.py", LOST)
        .write("app.py", LOST);
    let (code, stdout, _) = p.heki(&["check", "--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    let levels: Vec<[&str; 2]> = (results.iter())
        .map(|r| ["ruleId", "level"].map(|k| r[k].as_str().unwrap()))
        .collect();
    let expected = [
        ["MUT119", "error"],
        ["invalid-syntax", "error"],
        ["MUT119", "warning"],
    ];
    assert_eq!((code, levels), (1, expected.to_vec()));
    let (_, stdout, _) = p.heki(&["check", "--output-format", "github"]);
    for start in [
        "::error file=app.py,",
        "::error file=tests/broken.py,",
        "::warning file=tests/test_api.py,",
    ] {
        assert!(stdout.lines().any(|l| l.starts_with(start)), "{stdout}");
    }
}

/// `n` coroutines that each run `time.sleep`: exact `EFF101` reports of one root cause.
fn sleepers(n: usize) -> String {
    let coroutine = |i| format!("\n\nasync def wait_{i:02}() -> None:\n    time.sleep(1)\n");
    let coroutines: Vec<String> = (0..n).map(coroutine).collect();
    format!("import time\n{}", coroutines.concat())
}

/// A project with the reports of `application` and `tests` [`sleepers`] in a file each, whose
/// names put the test file first or last.
fn sleeping(name: &str, tests_first: bool, application: usize, tests: usize) -> Project {
    let p = project(name, "relax-async-in-tests = false\n");
    let (app_file, test_file) = if tests_first {
        ("z_app.py", "test_a.py")
    } else {
        ("app.py", "tests/test_z.py")
    };
    p.write(app_file, &sleepers(application))
        .write(test_file, &sleepers(tests));
    p
}

/// The exit code of `heki check` in `format` and how many errors and warnings it writes.
fn levels(p: &Project, format: &str) -> (i32, usize, usize) {
    let (code, stdout, _) = p.heki(&["check", "--output-format", format]);
    let written = |level: &str| {
        let mark = match format {
            "json" => format!("\"severity\": \"{level}\""),
            "sarif" => format!("\"level\": \"{level}\""),
            "github" => format!("::{level} file="),
            _ => format!(" [{level}] "),
        };
        stdout.matches(&mark).count()
    };
    (code, written("error"), written("warning"))
}

#[test]
fn a_warning_in_test_code_never_stands_for_errors_of_the_same_root_cause() {
    for tests_first in [true, false] {
        let p = sleeping("severity_fold", tests_first, 10, 1);
        for format in ["full", "concise", "json", "github", "sarif"] {
            assert_eq!(
                levels(&p, format),
                (1, 10, 1),
                "{format}, tests first: {tests_first}"
            );
        }
        // Each severity folds on its own, and the run exits with the worst code of its parts.
        for (application, tests, expected) in [
            (11, 1, (1, 1, 1)),
            (1, 11, (1, 1, 1)),
            (11, 11, (1, 1, 1)),
            (0, 11, (0, 0, 1)),
        ] {
            let p = sleeping("severity_fold_more", tests_first, application, tests);
            let case = format!("{application} and {tests}, tests first: {tests_first}");
            assert_eq!(levels(&p, "json"), expected, "{case}");
        }
    }
}

#[test]
fn the_other_commands_count_the_errors_beside_the_warnings_of_test_code() {
    let p = sleeping("severity_fold_commands", true, 10, 1);
    // The regressions against a baseline.
    p.write("base.toml", "version = 8\n");
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--baseline",
        "base.toml",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("Found 11 Ratchet regression(s) in 2 file(s): 10 error(s), 1 warning(s)"),
        "{stderr}"
    );
    // The watch.
    let watched = common::heki_command()
        .args(["check", "--watch", "--output-format", "json"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    let shown: Vec<Value> = serde_json::from_slice(&watched.stdout).unwrap();
    assert_eq!((watched.status.code(), shown.len()), (Some(1), 11));
    // The prompt.
    let (_, stdout, stderr) = p.heki(&["check", "--generate-prompt"]);
    let written = |level: &str| stdout.matches(&format!("EFF101 [{level}]")).count();
    assert_eq!(
        (written("error"), written("warning")),
        (10, 1),
        "{stdout}{stderr}"
    );
    // The advice.
    let (_, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    let advice: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    let now = &advice["reports_now"];
    assert_eq!((&now["shown"], &now["failing"]), (&11.into(), &10.into()));
}

#[test]
fn recommend_names_an_error_to_fix_before_a_warning_of_test_code() {
    let first = |p: &Project| {
        let (_, stdout, _) = p.heki(&["recommend"]);
        stdout.lines().nth(2).unwrap_or_default().to_owned()
    };
    // The report in test code names one place, and that of the application two.
    let p = project("severity_takeaway", "");
    p.write("tests/test_api.py", LOST);
    let fix = "1. Fix the bug heki is sure of at";
    let which = "the only one here, through 1 place(s). heki check shows it (Reports now)";
    assert_eq!(
        first(&p),
        format!("{fix} tests/test_api.py:2 in ordered (MUT119), {which}")
    );
    p.write("app.py", BLOCKING);
    let which = "the only one here of severity error, through 2 place(s). heki check shows it (Reports now)";
    assert_eq!(
        first(&p),
        format!("{fix} app.py:5 in handler (EFF101), {which}")
    );
    p.write("worker.py", LOST);
    let which = "of the 2 here of severity error the one through the fewest places (1). heki check shows it (Reports now)";
    assert_eq!(
        first(&p),
        format!("{fix} worker.py:2 in ordered (MUT119), {which}")
    );
}

#[test]
fn broken_files_collapse_into_one_line() {
    let p = project("severity_collapse", "");
    for i in 1..=3 {
        p.write(&format!("tests/data/bad_{i}.py"), BROKEN)
            .write(&format!("web/bad_{i}.py"), BROKEN);
    }
    let run = |args: &[&str]| p.heki(&[&["check", "--output-format", "concise"], args].concat());
    let note = |fails: &str| {
        format!(
            "\n6 file(s) do not parse{fails} (`tests/data/bad_1.py`, `tests/data/bad_2.py`, `tests/data/bad_3.py`, ...): fix them. `--show-parse-errors` lists each.\n"
        )
    };
    let (code, stdout, stderr) = run(&[]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains(&note(" and fail the run")), "{stderr}");
    p.write(
        "pyproject.toml",
        "[tool.heki.lint]\nseverity = { invalid-syntax = \"warning\" }\n",
    );
    let (code, stdout, stderr) = run(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains(&note("")), "{stderr}");
    let (code, _, stderr) = run(&["--fail-on", "warning"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains(&note(" and fail the run")), "{stderr}");
}

#[test]
fn a_broken_test_file_leaves_an_analysis_incomplete() {
    let p = project("severity_incomplete", "extend-select = [\"MUT103\"]\n");
    p.write("app.py", "def f() -> int:\n    return 1\n")
        .write("tests/test_api.py", LOST);
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let update = ["check", "--baseline", "base.toml", "--update-baseline"];
    assert_eq!(p.heki(&update).0, 0);
    // An older heki wrote the baseline: only such a file is upgraded.
    let older = (p.read("base.toml")).replace(env!("CARGO_PKG_VERSION"), "0.30.0");
    p.write("base.toml", &older);
    let saved = || {
        [".heki-summary-snapshot.json", "base.toml"]
            .map(|file| p.read(file))
            .join("\n")
    };
    let recorded = saved();
    assert!(
        recorded.contains("test_api") && recorded.contains("MUT119"),
        "{recorded}"
    );
    p.write("tests/test_api.py", BROKEN);
    let broken = ["tests/test_api.py invalid-syntax error exact"];
    assert_eq!(check(&p, &[]), (1, broken.map(str::to_owned).to_vec()));
    // Neither the snapshot nor the baseline loses the records of the file.
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("not written: 1 file(s) could not be analyzed"),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&update);
    assert_eq!(code, 1, "{stderr}");
    let (code, _, stderr) = p.heki(&["baseline", "upgrade", "--baseline", "base.toml"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("1 file(s) that do not parse or decode: `tests/test_api.py`"),
        "{stderr}"
    );
    assert_eq!(saved(), recorded);
    // `heki inspect` says that it does not know the whole project.
    assert_eq!(p.heki(&["inspect", "--project"]).0, 2);
    let (_, stdout, _) = p.heki(&["inspect", "app:f", "--output-format", "json"]);
    let inspected: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(inspected["complete"], false, "{stdout}");
}

#[test]
fn the_server_shows_the_severity_heki_check_shows() {
    let p = Project::new("severity_server");
    p.write("tests/broken.py", BROKEN)
        .write("tests/test_api.py", LOST)
        .write("app/broken.py", BROKEN)
        .write("app/api.py", LOST);
    let mut lsp = Lsp::start(&p.dir, &["server"]);
    let init = serde_json::json!({
        "processId": null,
        "rootUri": common::lsp::uri(&p.dir),
        "capabilities": {},
    });
    lsp.request("initialize", init);
    lsp.notify("initialized", serde_json::json!({}));
    lsp.ready();
    // 1 is an error and 2 a warning.
    let shows = |lsp: &mut Lsp, rel: &str, text: &str, severities: &[i64]| {
        let uri = uri_in(&p.dir, rel);
        lsp.open(&uri, text);
        lsp.diagnostics(&uri, |diags| {
            let shown: Vec<i64> = (diags.iter())
                .map(|d| d["severity"].as_i64().unwrap())
                .collect();
            shown == severities
        });
    };
    shows(&mut lsp, "tests/broken.py", BROKEN, &[1]);
    shows(&mut lsp, "tests/test_api.py", LOST, &[2]);
    shows(&mut lsp, "app/broken.py", BROKEN, &[1]);
    shows(&mut lsp, "app/api.py", LOST, &[1]);
    lsp.stop(true);
}
