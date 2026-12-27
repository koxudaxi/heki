//! A contract rule and a default rule that report at one place (end to end, through the real
//! binary): each reports as it does alone, and the `full` output prints the two as one entry
//! where they show the same chain.

mod common;

use common::Project;
use serde_json::Value;

/// `line rule certainty severity` of every report in `file`, in order.
fn found(p: &Project, file: &str, args: &[&str]) -> Vec<String> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<String> = (diags.iter())
        .filter(|d| d["path"] == file)
        .map(|d| {
            let text = |k: &str| d[k].as_str().unwrap();
            let line = d["line"].as_u64().unwrap();
            let (rule, tier, severity) = (text("rule_code"), text("certainty"), text("severity"));
            format!("{line:02} {rule} {tier} {severity}")
        })
        .collect();
    found.sort_unstable();
    found
}

/// The reports in `file` of a run of every rule, which are those of a run without the contract
/// rule `contract` and those of a run without the default rules `defaults`.
fn as_alone(p: &Project, file: &str, contract: &str, defaults: &str) -> Vec<String> {
    let both = found(p, file, &[]);
    let mut alone = found(p, file, &["--ignore", contract]);
    alone.extend(found(p, file, &["--ignore", defaults]));
    alone.sort_unstable();
    assert_eq!(both, alone);
    both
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

/// An effect boundary and `EFF101` or `EFF105` each report a blocking call as they do alone, with
/// their own tier and severity, also under `fail = false`. A comment suppresses the report of the
/// rule it names.
#[test]
fn a_boundary_and_a_blocking_call_rule_each_report_as_alone() {
    let p = Project::new("pairs_effects");
    p.write("app/__init__.py", "")
        .write("app/util.py", UTIL)
        .write("app/handlers.py", HANDLERS);
    for (fail, severity) in [("", "error"), ("fail = false\n", "warning")] {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\nreport-unused-suppressions = true\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"app.handlers.*\"]\nforbid = [\"sleep\", \"blocking-fs\", \"blocking-net\"]\nallow-calls = [\"app.util.throttle\", \"app.util.paced\"]\n{fail}"
            ),
        );
        let both = as_alone(&p, "app/handlers.py", "EFF201", "EFF101,EFF105");
        let at = |line: &str| -> Vec<&str> {
            (both.iter().filter(|r| r.starts_with(line)))
                .map(|r| &r[3..])
                .collect()
        };
        let boundary = format!("EFF201 heuristic {severity}");
        assert_eq!(at("07"), ["EFF101 exact error", &boundary]);
        assert_eq!(at("15"), ["EFF105 exact warning", &boundary]);
        assert_eq!(at("20"), ["EFF101 exact error"]);
    }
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

/// `MUT101` reports each cached property a write may leave stale, beside the `MUT208` report of
/// the write, also in a subclass's method and with an exact claim.
#[test]
fn an_invalidation_contract_and_the_stale_cache_rule_each_report_as_alone() {
    let p = Project::new("pairs_invalidation");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\"]\nreport-unused-suppressions = true\n\n[[tool.heki.invalidation]]\nname = \"items-index\"\ntargets = [\"app.box.Box.items\", \"app.box.Plain.items\"]\ninvalidators = [\"app.box.Box.reset\", \"app.box.Plain.notify\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/box.py", BOX);
    let both = as_alone(&p, "app/box.py", "MUT208", "MUT101");
    let stale = |line: u64| format!("{line} MUT101 heuristic warning");
    let contract = |line: u64| format!("{line} MUT208 heuristic error");
    assert_eq!(
        both,
        [
            stale(24),
            stale(24),
            contract(24),
            stale(27),
            stale(27),
            stale(30),
            stale(35),
            stale(35),
            contract(35),
            "50 MUT101 exact error".to_owned(),
            contract(50),
        ]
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

/// A call running one of two sessions has an exact `EFF101` report, and the boundary's stays
/// heuristic, whether it forbids both sessions or allows one of them, also where an `isinstance`
/// test of the client comes before the call.
#[test]
fn a_boundary_reports_a_call_of_one_of_two_sessions_beside_the_exact_claim() {
    let p = Project::new("pairs_one_of_sessions");
    let mut config = String::from("[project]\nname = \"app\"\n");
    let plain = "        return self.client.get(url)\n".to_owned();
    let admits = |class: &str| {
        format!(
            "        if not isinstance(self.client, {class}):\n            raise RuntimeError(\"another session\")\n{plain}"
        )
    };
    let curl = "allow-calls = [\"curl_cffi.requests.Session.get\"]\n";
    let modules = [
        ("offline", "", &plain, 15),
        ("partial", curl, &plain, 15),
        ("narrowed", curl, &admits("curl.Session"), 17),
        ("other", curl, &admits("requests.Session"), 17),
    ];
    for (name, allows, call, _) in &modules {
        config.push_str(&format!(
            "\n[[tool.heki.effect-boundaries]]\nname = \"{name}\"\nscopes = [\"app.{name}.*\"]\nforbid = [\"blocking-net\"]\n{allows}"
        ));
        p.write(&format!("app/{name}.py"), &format!("{CLIENT}{call}"));
    }
    p.write("pyproject.toml", &config)
        .write("app/__init__.py", "");
    for (name, _, _, line) in modules {
        assert_eq!(
            found(&p, &format!("app/{name}.py"), &[]),
            [
                format!("{line} EFF101 exact error"),
                format!("{line} EFF201 heuristic error")
            ]
        );
    }
}

const HELPERS: &str = r#"import functools
import time


def pause(retry: bool) -> None:
    if retry:
        time.sleep(1)


def pause_twice(retry: bool) -> None:
    if retry:
        time.sleep(5)
    time.sleep(1)


@functools.lru_cache
def tags(key: str) -> list[str]:
    return [key]


def tagged(key: str | None) -> list[str]:
    return [] if key is None else tags(key)


class Box:
    def __init__(self) -> None:
        self.items: list[int] = []

    @functools.cached_property
    def total(self) -> int:
        return sum(self.items)

    def reset(self) -> None:
        self.__dict__.pop("total", None)

    def add(self, x: int) -> None:
        self.items.append(x)
"#;

const CALLERS: &str = r#"import requests

from app.helpers import pause, pause_twice, tagged


async def waits(retry: bool) -> None:
    pause(retry)


async def waits_twice(retry: bool) -> None:
    pause_twice(retry)


async def fetches(urls: list[str]) -> None:
    for url in urls:
        requests.get(url)


def change(key: str | None) -> None:
    tagged(key).append("b")
"#;

const CONTRACTS: &str = r#"[lint]
extend-select = ["MUT101"]
heuristic = true

[[effect-boundaries]]
name = "no-sleep"
scopes = ["app.callers.*"]
forbid = ["sleep"]

[[readonly-returns]]
name = "tags"
producers = ["app.helpers.tags"]

[[invalidation]]
name = "box"
targets = ["app.helpers.Box.items"]
invalidators = ["app.helpers.Box.reset"]
"#;

const FULL: &str = r#"app/callers.py:7:5: EFF101 (async-blocking-call) [warning, heuristic] `waits` reaches the blocking call `time.sleep` on the event loop
  = why heuristic: Every return (not made on every return)
  = help: use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`
app/callers.py:7:5: EFF201 (effect-boundary-violation) [error, heuristic] `waits` reaches sleep (`time.sleep` via `app.helpers.pause`), which effect boundary `no-sleep` forbids
  |
7 |     pause(retry)
  |     ^
  = related: app/callers.py:7:5: `waits` calls `app.helpers.pause`
  = related: app/helpers.py:7:9: `pause` calls `time.sleep`

app/callers.py:11:5: EFF101 (async-blocking-call) [error] `app.helpers.pause_twice` always runs the waiting call `time.sleep` on the event loop (1 call down, on every path)
   |
11 |     pause_twice(retry)
   |     ^
  = related: app/callers.py:11:5: `waits_twice` calls `app.helpers.pause_twice`
  = related: app/helpers.py:13:5: `pause_twice` calls `time.sleep`
  = help: use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`

app/callers.py:11:5: EFF201 (effect-boundary-violation) [error, heuristic] `waits_twice` reaches sleep (`time.sleep` via `app.helpers.pause_twice`), which effect boundary `no-sleep` forbids
   |
11 |     pause_twice(retry)
   |     ^
  = related: app/callers.py:11:5: `waits_twice` calls `app.helpers.pause_twice`
  = related: app/helpers.py:12:9: `pause_twice` calls `time.sleep`

app/callers.py:16:9: EFF101 (async-blocking-call) [error] `fetches` runs the waiting call `requests.get` on the event loop
   |
16 |         requests.get(url)
   |         ^
  = related: app/callers.py:16:9: `fetches` calls `requests.get`
  = help: offload it with `asyncio.to_thread`, or use an async client

app/callers.py:16:9: EFF102 (loop-unpooled-client) [warning] every iteration over parameter `urls` allocates an unpooled client: `requests.get`
   |
16 |         requests.get(url)
   |         ^
  = related: app/callers.py:16:9: `fetches` calls `requests.get`
  = help: create one client or session before the loop and reuse it (a reused client keeps state such as cookies from call to call)

app/callers.py:20:5: MUT114 (cached-result-mutation) [warning, heuristic] `change` mutates the shared object returned by cached function `app.helpers.tags` through `app.helpers.tagged`
  = why heuristic: Same object (returned through a function: `app.helpers.tagged`)
  = help: change a copy (`copy.deepcopy(...)`) instead
app/callers.py:20:5: MUT202 (readonly-return-mutation) [error, heuristic] `change` mutates the shared object returned by read-only producer `app.helpers.tags` through `app.helpers.tagged`, which `readonly-returns` contract `tags` forbids
  = help: change a copy (`copy.deepcopy(...)`) instead
   |
20 |     tagged(key).append("b")
   |     ^
  = related: app/callers.py:20:5: `change` calls `app.helpers.tagged`
  = related: app/helpers.py:22:35: `tagged` calls `app.helpers.tags`

app/helpers.py:37:9: MUT101 (cached-property-stale-mutation) [error] `Box.add` mutates `self.items`, read by `@cached_property` `total`, without invalidating it
  = help: invalidate it after the change with `del self.total`, or `self.__dict__.pop("total", None)` when it may not be computed yet
app/helpers.py:37:9: MUT208 (write-without-invalidation) [error, heuristic] `Box.add` writes `app.helpers.Box.items` (in place) and returns on some path without calling an invalidator of `box`
   |
37 |         self.items.append(x)
   |         ^

"#;

/// Reports at one place that show the same chain, or none, are one entry of the `full` output
/// when one of them is of a contract: the heading of each with what it says of its own, then the
/// source line and the chain once. Reports showing another chain (`waits_twice`) and reports of
/// default rules (`fetches`) are entries of their own. The summary and the `concise` output have
/// every report.
#[test]
fn the_full_output_prints_reports_of_one_place_and_chain_as_one_entry() {
    let p = Project::new("pairs_full");
    p.write("heki.toml", CONTRACTS)
        .write("app/__init__.py", "")
        .write("app/helpers.py", HELPERS)
        .write("app/callers.py", CALLERS);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!((code, stdout.as_str()), (1, FULL), "{stderr}");
    assert!(
        stderr.contains("Found 7 error(s) and 3 warning(s)"),
        "{stderr}"
    );
    let (_, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(stdout.lines().count(), 10, "{stdout}");
}

/// A boundary's `message` stands under the report of that boundary, also where two of them
/// report one call and only one has a message.
#[test]
fn a_help_stands_under_the_report_it_belongs_to() {
    let p = Project::new("pairs_help");
    p.write(
        "app.py",
        "import time\n\n\nasync def wait() -> None:\n    time.sleep(1)\n",
    );
    let message = "message = \"use the queue\"\n";
    let blocking = "app.py:5:5: EFF101 (async-blocking-call) [error] `wait` runs the waiting call `time.sleep` on the event loop\n  = help: use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`\n";
    let by_call = "app.py:5:5: EFF201 (effect-boundary-violation) [error, heuristic] `wait` calls `time.sleep`, which effect boundary `by-call` forbids\n";
    let by_effect = "app.py:5:5: EFF201 (effect-boundary-violation) [error, heuristic] `wait` reaches sleep (`time.sleep`), which effect boundary `by-effect` forbids\n";
    let shared = "  |\n5 |     time.sleep(1)\n  |     ^\n  = related: app.py:5:5: `wait` calls `time.sleep`\n\n";
    let help = "  = help: use the queue\n";
    for (call_message, effect_message, call_help, effect_help) in
        [(message, "", help, ""), ("", message, "", help)]
    {
        p.write(
            "heki.toml",
            &format!(
                "[[effect-boundaries]]\nname = \"by-call\"\nscopes = [\"app\"]\nforbid-calls = [\"time.sleep\"]\n{call_message}\n[[effect-boundaries]]\nname = \"by-effect\"\nscopes = [\"app\"]\nforbid = [\"sleep\"]\n{effect_message}"
            ),
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 1, "{stderr}");
        assert_eq!(
            stdout,
            format!("{blocking}{by_call}{call_help}{by_effect}{effect_help}{shared}")
        );
    }
}

/// A baseline of an older heki may hold one exact entry of the contract for a call that both
/// rules report. The default rule's report is new for it and prints as it does alone, the
/// contract's entry can shrink, and `heki baseline upgrade` records both.
#[test]
fn a_baseline_entry_that_held_both_reports_is_upgraded_to_one_for_each() {
    let p = Project::new("pairs_baseline");
    p.write(
        "heki.toml",
        "baseline = \"base.toml\"\n\n[[effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"app\"]\nforbid = [\"sleep\"]\n",
    )
    .write("app.py", "import time\n\n\nasync def wait() -> None:\n    time.sleep(1)\n")
    .write(
        "base.toml",
        "version = 8\nwritten-by = \"0.34.0\"\ngroups = [{ name = \"old\", reason = \"waits\" }]\nentries = [\n  { rule_code = \"EFF201\", path = \"app.py\", qualname = \"wait\", target = \"sleep\", contracts = [\"no-sleep\"], group = \"old\" },\n]\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "app.py:5:5: EFF101 (async-blocking-call) [error] `wait` runs the waiting call `time.sleep` on the event loop\n  |\n5 |     time.sleep(1)\n  |     ^\n  = related: app.py:5:5: `wait` calls `time.sleep`\n  = help: use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`\n\n"
    );
    assert!(
        stderr.contains("EFF201 `sleep` can shrink 1 (1 exact) -> 1 (0 exact)"),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["baseline", "upgrade"]);
    assert_eq!(code, 0, "{stderr}");
    let upgraded = p.read("base.toml");
    for entry in [
        "{ rule_code = \"EFF101\", path = \"app.py\", qualname = \"wait\", target = \"time.sleep\", group = \"heki-",
        "{ rule_code = \"EFF201\", path = \"app.py\", qualname = \"wait\", target = \"sleep\", heuristic = 1, contracts = [\"no-sleep\"], group = \"old\" }",
    ] {
        assert!(upgraded.contains(entry), "{upgraded}");
    }
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
}
