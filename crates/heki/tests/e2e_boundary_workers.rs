//! Effect boundaries, end to end through the real binary, on what runs on a worker and on the
//! accesses heki cannot tie to a class: a function handed to a thread or process pool, an
//! executor, or `asyncio.to_thread` is searched like a call of it (a process worker's changes stay
//! in its process); a worker function heki cannot resolve is a call the boundary cannot judge;
//! and an access on an object of unknown class that the allowances name for every class it may be
//! one of is allowed.

mod common;

use common::Project;
use serde_json::Value;

/// Line, qualname, and message of each `EFF201` report of `files` under the boundaries
/// `boundaries` (TOML tables of `[[tool.heki.effect-boundaries]]`).
fn reports(name: &str, boundaries: &str, files: &[(&str, &str)]) -> Vec<(u64, String, String)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n{boundaries}"
        ),
    )
    .write("app/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The qualname of each report, with the start of its message after the qualname.
fn summaries(found: &[(u64, String, String)]) -> Vec<(u64, &str, &str)> {
    found
        .iter()
        .map(|(line, qualname, message)| {
            let rest = message
                .split_once("` ")
                .map_or(message.as_str(), |(_, r)| r);
            let head = rest.split(" (").next().unwrap_or(rest);
            (*line, qualname.as_str(), head)
        })
        .collect()
}

const MODELS: &str = r#"class Model:
    def __init__(self) -> None:
        self.updated_at = 0
        self.n = 0


class Other:
    def __init__(self) -> None:
        self.updated_at = 0
"#;

const ACCESSES: &str = r#"from app.models import Model


def any_write(x, now: int) -> None:
    x.updated_at = now


def any_read(x) -> int:
    return x.updated_at


def any_other(x, now: int) -> None:
    x.n = now


def one_write(x, now: int) -> None:
    x.updated_at = now


def one_only(x, now: int) -> None:
    x.updated_at = now


def mixed_write(x, now: int) -> None:
    x.updated_at = now


def mixed_computed(m: Model, name: str) -> None:
    setattr(m, name, 1)


def mixed_unknown(x, name: str) -> None:
    setattr(x, name, 1)


def mixed_read(x, name: str) -> object:
    return getattr(x, name)
"#;

/// An unresolved write or read is allowed when, for each entry it may hit, the allowances name
/// the member for every class of the entry's family: `*.updated_at` names it for any class; a
/// pattern naming one class covers that class's family only; several patterns cover it
/// together; a bare `*` member covers a name computed at run time on a class it names. A
/// member no allowance names, or a family some allowance leaves out, stays unresolved.
#[test]
fn unresolved_accesses_every_allowance_covers_are_allowed() {
    let boundaries = r#"[[tool.heki.effect-boundaries]]
name = "any"
scopes = ["app.run.any_*"]
forbid-writes = ["Model.*", "Other.*"]
allow-writes = ["*.updated_at"]
forbid-reads = ["Model.*", "Other.*"]
allow-reads = ["*.updated_at"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "one"
scopes = ["app.run.one_write"]
forbid-writes = ["Model.*", "Other.*"]
allow-writes = ["Model.updated_at"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "one-family"
scopes = ["app.run.one_only"]
forbid-writes = ["Model.*"]
allow-writes = ["Model.updated_at"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "mixed"
scopes = ["app.run.mixed_*"]
forbid-writes = ["Model.*", "Other.*"]
allow-writes = ["Model.updated_at", "Other.updated_at", "Model.*"]
forbid-reads = ["Model.*", "Other.*"]
allow-reads = ["Model.*", "Other.n"]
unresolved = "report"
"#;
    let found = reports(
        "boundary_any_class_allowances",
        boundaries,
        &[("app/models.py", MODELS), ("app/run.py", ACCESSES)],
    );
    assert_eq!(
        summaries(&found),
        [
            (13, "any_other", "writes `n` on an object of unknown class"),
            (
                17,
                "one_write",
                "writes `updated_at` on an object of unknown class"
            ),
            (
                33,
                "mixed_unknown",
                "writes an attribute named at run time on an object of unknown class"
            ),
            (
                37,
                "mixed_read",
                "reads an attribute under a name heki cannot read"
            ),
        ],
        "{found:#?}"
    );
}

const WORK: &str = r#"import requests


class Model:
    def __init__(self) -> None:
        self.n = 0
        self.items: list[int] = []


class Step:
    def __init__(self, m: Model) -> None:
        self.m = m

    def execute(self, x: int) -> None:
        self.m.n = x


REGISTRY = Model()


def fetch(url: str) -> None:
    requests.get(url, timeout=5)


def grow(m: Model) -> None:
    m.items.append(1)
    m.n = 2
    REGISTRY.n = 3
    fetch("https://example.com/")


def nested(m: Model) -> None:
    grow_far(m)


def grow_far(m: Model) -> None:
    m.items.append(1)
    m.n = 2
    REGISTRY.n = 3
    fetch("https://example.com/")


def quiet(m: Model) -> None:
    m.n = 4
"#;

const WORKERS: &str = r#"import asyncio
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

from app.work import Model, Step, fetch, grow, nested, quiet


def threads(steps: list[Step], x: int) -> None:
    with ThreadPoolExecutor() as pool:
        for step in steps:
            pool.submit(step.execute, x)


def mapped(models: list[Model]) -> None:
    with ThreadPoolExecutor() as pool:
        list(pool.map(quiet, models))


def processes(m: Model) -> None:
    with ProcessPoolExecutor() as pool:
        pool.submit(nested, m)


async def offloaded(url: str) -> None:
    await asyncio.to_thread(fetch, url)


def unknown(job, x: int) -> None:
    with ThreadPoolExecutor() as pool:
        pool.submit(job, x)


def allowed(m: Model) -> None:
    with ThreadPoolExecutor() as pool:
        pool.submit(grow, m)
"#;

/// The search follows a function a worker runs like a call of it: what a thread pool's function
/// writes and mutates counts, but its blocking calls make the worker wait, not the scope; a
/// process pool's function changes copies of the arguments and module state of its own
/// process, so what it changes does not count either; a worker function heki cannot resolve is a call the boundary cannot judge; `allow-calls`
/// naming the worker function stops the search there.
#[test]
fn the_boundary_follows_functions_run_on_workers() {
    let boundaries = r#"[[tool.heki.effect-boundaries]]
name = "workers"
scopes = ["app.run.*"]
forbid = ["mutates-params", "blocking-net"]
forbid-writes = ["Model.*"]
allow-calls = ["app.work.grow"]
unresolved = "report"
"#;
    let found = reports(
        "boundary_workers",
        boundaries,
        &[("app/work.py", WORK), ("app/run.py", WORKERS)],
    );
    assert_eq!(
        summaries(&found),
        [
            (7, "threads", "mutates its parameters"),
            (10, "threads", "writes `Model.n`"),
            (15, "mapped", "writes `Model.n`"),
            (29, "unknown", "reaches a call heki cannot resolve"),
        ],
        "{found:#?}"
    );
}

/// A function handed to a pool that sleeps blocks the worker's thread, not the scope: no blocking
/// report. What else it runs still counts (a write of a forbid-writes target), and the same sleep
/// made by a direct call is reported.
#[test]
fn a_blocking_call_on_a_worker_is_no_blocking_effect_of_the_scope() {
    let boundaries = r#"[[tool.heki.effect-boundaries]]
name = "workers"
scopes = ["app.run.*"]
forbid = ["blocking"]
forbid-writes = ["Model.*"]
"#;
    let work = r#"import time


class Model:
    def __init__(self) -> None:
        self.n = 0


def nap() -> None:
    time.sleep(1)


def nap_and_write(m: Model) -> None:
    time.sleep(1)
    m.n = 1
"#;
    let run = r#"import asyncio
from concurrent.futures import ThreadPoolExecutor

from app.work import Model, nap, nap_and_write


def sleeps_on_a_worker() -> None:
    with ThreadPoolExecutor() as pool:
        pool.submit(nap)


async def sleeps_offloaded() -> None:
    await asyncio.to_thread(nap)


def writes_on_a_worker(m: Model) -> None:
    with ThreadPoolExecutor() as pool:
        pool.submit(nap_and_write, m)


def sleeps_here() -> None:
    nap()
"#;
    let found = reports(
        "boundary_workers_blocking",
        boundaries,
        &[("app/work.py", work), ("app/run.py", run)],
    );
    assert_eq!(
        summaries(&found),
        [
            (18, "writes_on_a_worker", "writes `Model.n`"),
            (22, "sleeps_here", "reaches sleep"),
        ],
        "{found:#?}"
    );
}

/// `asyncio.to_thread` and a function an offloading decorator wraps return a coroutine that
/// starts the worker once it runs: a scope that only builds it starts no worker, and neither
/// what the function writes nor a callable heki cannot resolve counts there. Returned (or a copy
/// of it), awaited, at once or later (also where branches join), gathered, or made a task, it
/// runs; a call of `run_in_executor` submits the function at once, awaited or not.
#[test]
fn a_worker_whose_coroutine_nothing_reads_never_starts() {
    let boundaries = r#"[[tool.heki.effect-boundaries]]
name = "workers"
scopes = ["app.run.*"]
forbid-writes = ["Model.*"]
unresolved = "report"
"#;
    let work = r#"from asgiref.sync import sync_to_async


class Model:
    def __init__(self) -> None:
        self.n = 0


def touch(m: Model) -> None:
    m.n = 1


@sync_to_async
def touch_later(m: Model) -> None:
    m.n = 2
"#;
    let run = r#"import asyncio

from app.work import Model, touch, touch_later


def builds(m: Model):
    return asyncio.to_thread(touch, m)


def drops(m: Model) -> None:
    asyncio.to_thread(touch, m)


async def awaits(m: Model) -> None:
    await asyncio.to_thread(touch, m)


async def awaits_later(m: Model) -> None:
    pending = asyncio.to_thread(touch, m)
    await pending


async def gathers(ms: list[Model]) -> None:
    await asyncio.gather(*[asyncio.to_thread(touch, m) for m in ms])


async def schedules(m: Model) -> None:
    task = asyncio.create_task(asyncio.to_thread(touch, m))
    await task


def builds_decorated(m: Model):
    return touch_later(m)


async def awaits_decorated(m: Model) -> None:
    await touch_later(m)


def submits_to_the_loop(m: Model) -> None:
    asyncio.get_running_loop().run_in_executor(None, touch, m)


def builds_unknown(job):
    return asyncio.to_thread(job)


async def awaits_unknown(job) -> None:
    await asyncio.to_thread(job)


async def awaits_either(m: Model, flag: bool) -> None:
    if flag:
        pending = asyncio.to_thread(touch, m)
    else:
        pending = asyncio.to_thread(touch, m)
    await pending


def returns_a_copy(m: Model):
    pending = asyncio.to_thread(touch, m)
    kept = pending
    return kept
"#;
    let found = reports(
        "boundary_workers_unstarted",
        boundaries,
        &[("app/work.py", work), ("app/run.py", run)],
    );
    assert_eq!(
        summaries(&found),
        [
            (7, "builds", "writes `Model.n`"),
            (15, "awaits", "writes `Model.n`"),
            (19, "awaits_later", "writes `Model.n`"),
            (24, "gathers", "writes `Model.n`"),
            (28, "schedules", "writes `Model.n`"),
            (33, "builds_decorated", "writes `Model.n`"),
            (37, "awaits_decorated", "writes `Model.n`"),
            (41, "submits_to_the_loop", "writes `Model.n`"),
            (45, "builds_unknown", "reaches a call heki cannot resolve"),
            (49, "awaits_unknown", "reaches a call heki cannot resolve"),
            (54, "awaits_either", "writes `Model.n`"),
            (61, "returns_a_copy", "writes `Model.n`"),
        ],
        "{found:#?}"
    );
}

/// A worker constructs the class it is handed once it runs: a contract on the callers of the class
/// takes no construction from a coroutine that nothing awaits.
#[test]
fn a_worker_that_never_starts_constructs_nothing() {
    let run = r#"import asyncio
from concurrent.futures import ThreadPoolExecutor


class Job:
    def __init__(self, n: int) -> None:
        self.n = n


async def drops() -> None:
    asyncio.to_thread(Job, 1)


async def awaits() -> None:
    await asyncio.to_thread(Job, 1)


def submits(pool: ThreadPoolExecutor) -> None:
    pool.submit(Job, 1)
"#;
    let p = Project::new("workers_unstarted_constructions");
    p.write("app/__init__.py", "").write("app/run.py", run).write(
        "heki.toml",
        "[lint]\nselect = [\"EFF201\", \"MUT204\"]\n\n[[call-owners]]\nname = \"jobs\"\ntargets = [\"app.run.Job\"]\nowner = \"app.jobs\"\n\n[[effect-boundaries]]\nname = \"run\"\nscopes = [\"app.run\"]\nforbid-calls = [\"app.run.Job\"]\n",
    );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    let mut reports: Vec<(&str, &str)> = (found.iter())
        .map(|d| {
            let [scope, code] = ["qualname", "rule_code"].map(|key| d[key].as_str().unwrap());
            (scope, code)
        })
        .collect();
    reports.sort_unstable();
    assert_eq!(
        reports,
        [
            ("awaits", "EFF201"),
            ("awaits", "MUT204"),
            ("submits", "EFF201"),
            ("submits", "MUT204"),
        ],
        "{stdout}"
    );
}

/// A callable a worker runs that heki resolves to no function is a call heki is blind to, named
/// by the variable or the method; run on a worker, it holds up no event loop. One a builtin
/// calls once per item runs on the caller's thread. A library function a worker runs that the
/// catalog says nothing of is a blind call too, off the event loop.
#[test]
fn a_worker_function_heki_cannot_resolve_is_a_blind_call_off_the_event_loop() {
    let p = Project::new("boundary_workers_blind_calls");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "app.py",
            r#"import asyncio

import thirdparty


async def offload(job, runner) -> None:
    await asyncio.to_thread(job)
    asyncio.get_running_loop().run_in_executor(None, runner.run)
    list(map(job, [1]))
    await asyncio.to_thread(thirdparty.run, 1)
"#,
        );
    let (code, out, err) = p.heki(&["dump-recommend-facts"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let facts: Value = serde_json::from_str(&out).unwrap();
    type Group = (String, Vec<String>, Vec<u64>, (u64, u64, u64, u64));
    let groups: Vec<Group> = facts["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            let names = g["names"].as_array().unwrap();
            let sites = g["sites"].as_array().unwrap();
            let n = |k: &str| g[k].as_u64().unwrap();
            (
                g["parameter"].as_str().unwrap_or("").to_owned(),
                names
                    .iter()
                    .map(|n| n.as_str().unwrap().to_owned())
                    .collect(),
                sites.iter().map(|s| s["line"].as_u64().unwrap()).collect(),
                (n("calls"), n("awaited"), n("on_event_loop"), n("in_loops")),
            )
        })
        .collect();
    // `(calls, awaited, on_event_loop, in_loops)`: the awaited worker and the builtin's call on
    // the event loop, then the worker that is not awaited.
    assert_eq!(
        groups,
        [
            (
                "job".to_owned(),
                vec!["job".to_owned()],
                vec![7, 9],
                (2, 1, 1, 0)
            ),
            (
                "runner".to_owned(),
                vec!["run".to_owned()],
                vec![8],
                (1, 0, 0, 0)
            ),
        ],
        "{facts:#}"
    );
    let uncatalogued = facts["blind_spots"]["uncatalogued"].as_array().unwrap();
    assert_eq!(uncatalogued.len(), 1, "{facts:#}");
    let symbol = &uncatalogued[0]["symbols"][0];
    assert_eq!(symbol["symbol"], "thirdparty.run");
    assert_eq!(symbol["sites"][0]["line"], 10);
    assert_eq!(
        (&symbol["awaited"], &symbol["on_event_loop"]),
        (&1.into(), &0.into())
    );
}
