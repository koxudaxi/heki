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


def wait_and_fetch(retry: bool) -> None:
    if retry:
        time.sleep(1)
    requests.get("https://example.com")


def fetch(url: str, *, probe: bool = False) -> None:
    if probe:
        requests.head(url)
    requests.get(url)


def throttle() -> None:
    time.sleep(1)


def work(*, retry: bool = False) -> None:
    if retry:
        time.sleep(5)
    throttle()


def pause() -> None:
    time.sleep(1)


def paced() -> None:
    pause()


def step(*, retry: bool = False) -> None:
    if retry:
        pause()
    paced()
"#;

const HANDLERS: &str = r#"import time

from app.util import fetch, step, wait_and_fetch, work


async def sleeps() -> None:
    time.sleep(1)


async def through_helper(retry: bool) -> None:
    wait_and_fetch(retry)


async def reads_file(path: str) -> str:
    with open(path) as f:
        return f.read()


async def suppressed() -> None:
    time.sleep(1)  # heki: ignore[EFF201]


async def probes(url: str) -> None:
    fetch(url, probe=False)


async def retries() -> None:
    work(retry=False)


async def steps() -> None:
    step(retry=False)
"#;

/// An effect boundary's report of a blocking call takes the place of the `EFF101` or `EFF105`
/// report of the same call through the same calls: one report, exact where the default rule's
/// is for a call the `async def` makes itself, heuristic through a helper, and an error where
/// either is. An exact report through a helper stays beside the boundary's (`requests.get` in
/// `wait_and_fetch`, the call `fetch` always runs beside the one the boundary's chain shows, the
/// allowed `throttle`'s `time.sleep` beside the one `work` makes only on a retry, the allowed
/// `paced` beside `step`'s retry), and so do the calls the boundary reports nowhere (`f.read()`
/// after `open`, one report per effect).
#[test]
fn an_effect_boundary_report_takes_the_blocking_call_report_of_its_effect() {
    let p = Project::new("twins_effects");
    let config = |fail: &str| {
        format!(
            "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"app.handlers.*\"]\nforbid = [\"sleep\", \"blocking-fs\", \"blocking-net\"]\nallow-calls = [\"app.util.throttle\", \"app.util.paced\"]\n{fail}"
        )
    };
    p.write("pyproject.toml", &config(""))
        .write("app/__init__.py", "")
        .write("app/util.py", UTIL)
        .write("app/handlers.py", HANDLERS);
    let h = "app/handlers.py";
    let taken = |line: u64, severity: &str| r(line, "EFF201", "exact", severity);
    let own = |line: u64, severity: &str| r(line, "EFF201", "heuristic", severity);
    let blocking = |line: u64| r(line, "EFF101", "exact", "error");
    let read = r(16, "EFF105", "heuristic", "warning");
    assert_eq!(
        found(&p, h, &[]),
        vec![
            taken(7, "error"),
            blocking(11),
            own(11, "error"),
            own(11, "error"),
            taken(15, "error"),
            read.clone(),
            // A comment suppressing the boundary's report leaves the default rule's.
            blocking(20),
            blocking(24),
            own(24, "error"),
            blocking(28),
            own(28, "error"),
            blocking(32),
            own(32, "error"),
        ]
    );
    // Where the boundary's rule does not run, the default rules report as with no contract.
    assert_eq!(
        found(&p, h, &["--ignore", "EFF201"]),
        vec![
            blocking(7),
            blocking(11),
            r(11, "EFF101", "heuristic", "warning"),
            r(15, "EFF105", "exact", "warning"),
            read.clone(),
            blocking(20),
            blocking(24),
            blocking(28),
            blocking(32),
        ]
    );
    // Where the default rules do not run, the boundary's reports are its own.
    assert_eq!(
        found(&p, h, &["--ignore", "EFF101,EFF105"]),
        vec![
            own(7, "error"),
            own(11, "error"),
            own(11, "error"),
            own(15, "error"),
            own(24, "error"),
            own(28, "error"),
            own(32, "error"),
        ]
    );
    // Under `fail = false` the report is an error where the default rule's is, and a warning
    // where both are.
    p.write("pyproject.toml", &config("fail = false\n"));
    assert_eq!(
        found(&p, h, &[]),
        vec![
            taken(7, "error"),
            blocking(11),
            own(11, "warning"),
            own(11, "warning"),
            taken(15, "warning"),
            read,
            blocking(20),
            blocking(24),
            own(24, "warning"),
            blocking(28),
            own(28, "warning"),
            blocking(32),
            own(32, "warning"),
        ]
    );
}

const BOX: &str = r#"import functools

from vendor import Model


class Box(Model):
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


class Plain:
    def __init__(self) -> None:
        self.items: list[int] = []

    @functools.cached_property
    def total(self) -> int:
        return sum(self.items)

    def notify(self) -> None:
        print("changed")

    def add(self, x: int) -> None:
        self.items.append(x)
"#;

/// An `invalidation` report of a write takes the place of the heuristic `MUT101` reports of the
/// write, one per cached property the write may leave stale, also in a subclass's method. An
/// exact `MUT101` report stays beside it: that the cache stays stale does not establish that no
/// invalidator of the contract runs (`notify` clears nothing). A write of a member no contract
/// names stays `MUT101`'s, and a comment suppressing `MUT208` shows every report it took, as
/// with no contract, and counts as used.
#[test]
fn an_invalidation_report_takes_the_stale_cache_reports_of_its_write() {
    let p = Project::new("twins_invalidation");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\"]\nreport-unused-suppressions = true\n\n[[tool.heki.invalidation]]\nname = \"items-index\"\ntargets = [\"app.box.Box.items\", \"app.box.Plain.items\"]\ninvalidators = [\"app.box.Box.reset\", \"app.box.Plain.notify\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/box.py", BOX);
    let b = "app/box.py";
    let stale = |line: u64| r(line, "MUT101", "heuristic", "warning");
    let contract = |line: u64| r(line, "MUT208", "heuristic", "error");
    let exact_stale = r(50, "MUT101", "exact", "error");
    assert_eq!(
        found(&p, b, &[]),
        vec![
            contract(24),
            stale(27),
            stale(27),
            stale(30),
            contract(35),
            exact_stale.clone(),
            contract(50),
        ]
    );
    assert_eq!(
        found(&p, b, &["--ignore", "MUT208"]),
        vec![
            stale(24),
            stale(24),
            stale(27),
            stale(27),
            stale(30),
            stale(35),
            stale(35),
            exact_stale,
        ]
    );
    assert_eq!(
        found(&p, b, &["--ignore", "MUT101"]),
        vec![contract(24), contract(35), contract(50)]
    );
}

/// A boundary report that `per-file-ignores` turns off in the file takes no report: the `EFF101`
/// report of the same call shows, as where the boundary's rule does not run.
#[test]
fn a_boundary_report_a_file_ignores_leaves_the_blocking_call_report() {
    let p = Project::new("twins_per_file_ignores");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.heki.lint]\nper-file-ignores = { \"app/handlers.py\" = [\"EFF201\"] }\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"app.handlers.*\"]\nforbid = [\"sleep\"]\n",
    )
    .write("app/__init__.py", "")
    .write(
        "app/handlers.py",
        "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
    );
    assert_eq!(
        found(&p, "app/handlers.py", &[]),
        vec![r(5, "EFF101", "exact", "error")]
    );
}

/// A client that is a `requests` session or, stored only where a browser is set, a `curl_cffi`
/// one, with the body of the call that `run` makes on it in each module.
const CLIENT: &str = r#"import requests
from curl_cffi import requests as curl


class Worker:
    def __init__(self, browser: str | None):
        self.browser = browser
        self.client = requests.Session()

    def configure(self):
        if self.browser is not None:
            self.client = curl.Session(impersonate=self.browser)

    async def run(self, url):
"#;

/// A boundary report stands for the exact `EFF101` report of a call running one of two sessions
/// only where the boundary forbids both: with neither tested, both forbidden, it is exact
/// (`offline`), and with the `curl_cffi` session allowed it stays heuristic beside the exact
/// `EFF101` (`partial`). An `isinstance` test of the client runs only the session it admits: the
/// allowed `curl_cffi` one gives no boundary report (`narrowed`), the forbidden `requests` one an
/// exact one (`plain`).
#[test]
fn a_boundary_report_stands_for_a_call_of_one_of_two_sessions_only_where_it_forbids_both() {
    let p = Project::new("twins_one_of_sessions");
    let boundary = |name: &str, allows: &str| {
        format!(
            "\n[[tool.heki.effect-boundaries]]\nname = \"{name}\"\nscopes = [\"app.{name}.*\"]\nforbid = [\"blocking-net\"]\n{allows}"
        )
    };
    let curl = "allow-calls = [\"curl_cffi.requests.Session.get\"]\n";
    let config = String::from("[project]\nname = \"app\"\n")
        + &boundary("offline", "")
        + &boundary("partial", curl)
        + &boundary("narrowed", curl)
        + &boundary("plain", curl);
    let admits = |class: &str| {
        format!(
            "        if not isinstance(self.client, {class}):\n            raise RuntimeError(\"another session\")\n        return self.client.get(url)\n"
        )
    };
    p.write("pyproject.toml", &config)
        .write("app/__init__.py", "")
        .write(
            "app/offline.py",
            &format!("{CLIENT}        return self.client.get(url)  # heki: ignore[EFF101]\n"),
        )
        .write(
            "app/partial.py",
            &format!("{CLIENT}        return self.client.get(url)\n"),
        )
        .write(
            "app/narrowed.py",
            &format!("{CLIENT}{}", admits("curl.Session")),
        )
        .write(
            "app/plain.py",
            &format!("{CLIENT}{}", admits("requests.Session")),
        );
    assert_eq!(
        found(&p, "app/offline.py", &[]),
        vec![r(15, "EFF201", "exact", "error")]
    );
    assert_eq!(
        found(&p, "app/partial.py", &[]),
        vec![
            r(15, "EFF101", "exact", "error"),
            r(15, "EFF201", "heuristic", "error")
        ]
    );
    assert_eq!(
        found(&p, "app/narrowed.py", &[]),
        vec![r(17, "EFF101", "exact", "error")]
    );
    assert_eq!(
        found(&p, "app/plain.py", &[]),
        vec![r(17, "EFF201", "exact", "error")]
    );
}
