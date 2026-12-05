//! `EFF119` (`yield-in-cancel-scope`) end to end: a `yield` of a plain generator while a cancel
//! scope of the running task is open. Each arm of the rule and of its facts through the binary:
//! catalog scopes (task group, timeout, nursery, cancel scope in a sync generator, `yield from`),
//! a local copy and a module alias, project context managers holding a scope at every yield (two
//! levels, across modules), at some (`some-yields`), at none (a scope around it still open), a
//! scope made elsewhere, a project class entering one by hand (`class-enter`, closed by
//! `task-scope = true`), the Plain generator causes (`unknown-decorator`, `handed-on`,
//! `bound-twice`; another target of a call handing one to `lifespan=` stays `handed-on`), what
//! is not reported (context managers, fixtures, `as_safe_channel`, a generator handed to
//! `Depends` or `asynccontextmanager` by hand, a lock, a yield after the scope or in a handler
//! after it, test code), and that selecting the rule leaves the contract rules' output unchanged.

mod common;

use common::Project;
use serde_json::Value;

const SELECT: &[&str] = &["--select", "EFF119"];

/// Each `EFF119` report as `path:line [premise: cause, ...]` (`heki dump-open-premises`): a
/// report with none open has its premises established (the rule caps every report heuristic
/// until it is certified).
fn open_premises(p: &Project, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["dump-open-premises", "--select", "EFF119"];
    args.extend_from_slice(extra);
    args.push(".");
    let (code, stdout, stderr) = p.heki(&args);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<String> = (out["reports"].as_array().unwrap().iter())
        .filter(|r| r["rule_code"] == "EFF119" || r.get("rule_code").is_none())
        .map(|r| {
            let open: Vec<String> = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| {
                    format!(
                        "{}: {}",
                        o["premise"].as_str().unwrap(),
                        o["cause"].as_str().unwrap()
                    )
                })
                .collect();
            format!(
                "{}:{} [{}]",
                r["path"].as_str().unwrap(),
                r["line"],
                open.join(", ")
            )
        })
        .collect();
    found.sort();
    found
}

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn eff119(diags: &[Value]) -> Vec<&Value> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF119")
        .collect()
}

const CATALOG: &str = r#"import asyncio

import anyio
import trio


async def in_task_group(items):
    async with asyncio.TaskGroup() as tg:
        for item in items:
            tg.create_task(asyncio.sleep(0))
            yield item


async def in_timeout(stream):
    async with asyncio.timeout(30):
        async for event in stream:
            yield event


async def in_nursery():
    async with trio.open_nursery():
        yield 1


def sync_cancel_scope(rows):
    with anyio.CancelScope():
        yield from rows


async def timeout_via_local(stream):
    deadline = asyncio.timeout(5)
    async with deadline:
        async for event in stream:
            yield event
"#;

const ALIAS: &str = r#"import asyncio

_timeout = asyncio.timeout


async def pages(queue):
    while True:
        async with _timeout(15):
            page = await queue.get()
            yield page
"#;

const CMS: &str = r#"import asyncio
from contextlib import asynccontextmanager

import anyio


@asynccontextmanager
async def scoped():
    async with anyio.create_task_group() as tg:
        yield tg


@asynccontextmanager
async def maybe_timeout(seconds):
    if seconds is None:
        yield
    else:
        async with asyncio.timeout(seconds):
            yield


@asynccontextmanager
async def plain():
    yield


@asynccontextmanager
async def outer():
    async with scoped():
        yield
"#;

const USERS: &str = r#"from pkg.cms import maybe_timeout, outer, plain, scoped


async def use_scoped():
    async with scoped():
        yield 1


async def use_maybe(limit):
    async with maybe_timeout(limit):
        yield 1


async def use_plain():
    async with plain():
        yield 1


async def use_outer():
    async with outer():
        yield 1
"#;

const NOT_REPORTED: &str = r#"import asyncio
from contextlib import asynccontextmanager

import pytest
import trio


async def under_lock(lock: asyncio.Lock):
    async with asyncio.Lock():
        yield 1


async def after_scope():
    async with asyncio.timeout(1):
        await asyncio.sleep(0)
    yield 1


async def in_handler_after_scope():
    try:
        async with asyncio.timeout(1):
            await asyncio.sleep(0)
    except TimeoutError:
        yield 0


@asynccontextmanager
async def holding():
    async with asyncio.timeout(1):
        yield


@pytest.fixture
async def fixture_scope():
    async with asyncio.timeout(1):
        yield


@trio.as_safe_channel
async def channel():
    async with trio.open_nursery():
        yield 1
"#;

const OPEN: &str = r#"import asyncio
import sys


def traced(f):
    return f


@traced
async def decorated():
    async with asyncio.timeout(1):
        yield 1


async def registered():
    async with asyncio.timeout(1):
        yield 1


HANDLERS = [registered]


if sys.version_info >= (3, 11):
    async def twice():
        async with asyncio.timeout(1):
            yield 1
else:
    async def twice():
        async with asyncio.timeout(2):
            yield 2


class Runner:
    def __init__(self):
        self._tg = asyncio.TaskGroup()

    async def stream(self):
        async with self._tg:
            yield 1
"#;

const WRAPPED: &str = r#"import asyncio
from contextlib import asynccontextmanager

from fastapi import Depends


async def session():
    async with asyncio.timeout(10):
        yield "session"


def endpoint(s=Depends(session)):
    return s


async def by_hand():
    async with asyncio.timeout(10):
        yield 1


managed = asynccontextmanager(by_hand)
"#;

const CLASSES: &str = r#"import anyio


class Session:
    async def __aenter__(self):
        self._tg = anyio.create_task_group()
        await self._tg.__aenter__()
        return self

    async def __aexit__(self, *exc):
        return await self._tg.__aexit__(*exc)


class Quiet:
    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return None


async def in_session():
    async with Session():
        yield 1


async def in_quiet():
    async with Quiet():
        yield 1
"#;

/// A project context manager holding no scope inside a timeout: the timeout is still open at
/// the yield.
const NESTED: &str = r#"import asyncio
from contextlib import asynccontextmanager


@asynccontextmanager
async def plain():
    yield


async def gen():
    async with asyncio.timeout(1):
        async with plain():
            yield 1
"#;

/// Generators another module hands on in one call: `stream` to `lifespan=`, which makes a
/// context manager of it, and `other` elsewhere at the same span (`handed-on`).
const LIFESPAN_GENS: &str = r#"import asyncio


async def stream(app):
    yield


async def other():
    async with asyncio.timeout(1):
        yield 2
"#;

const LIFESPAN_APP: &str = r#"from fastapi import FastAPI

from .lifespan_gens import other, stream

app = FastAPI(lifespan=stream, on_startup=[other])
"#;

const TEST_MODULE: &str = r#"import asyncio


async def stream():
    async with asyncio.timeout(1):
        yield 1
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/catalog.py", CATALOG)
        .write("pkg/alias.py", ALIAS)
        .write("pkg/cms.py", CMS)
        .write("pkg/users.py", USERS)
        .write("pkg/not_reported.py", NOT_REPORTED)
        .write("pkg/open.py", OPEN)
        .write("pkg/wrapped.py", WRAPPED)
        .write("pkg/classes.py", CLASSES)
        .write("pkg/nested.py", NESTED)
        .write("pkg/lifespan_gens.py", LIFESPAN_GENS)
        .write("pkg/lifespan_app.py", LIFESPAN_APP)
        .write("tests/test_stream.py", TEST_MODULE);
    p
}

#[test]
fn reports_each_yield_inside_a_task_scope_with_its_open_premises() {
    let p = project("eff119_arms");
    assert_eq!(
        open_premises(&p, &[]),
        vec![
            "pkg/alias.py:10 []",
            "pkg/catalog.py:11 []",
            "pkg/catalog.py:17 []",
            "pkg/catalog.py:22 []",
            "pkg/catalog.py:27 []",
            "pkg/catalog.py:34 []",
            "pkg/classes.py:24 [Holds across its yield: class-enter]",
            "pkg/lifespan_gens.py:10 [Plain generator: handed-on]",
            "pkg/nested.py:13 []",
            "pkg/open.py:12 [Plain generator: unknown-decorator]",
            "pkg/open.py:17 [Plain generator: handed-on]",
            "pkg/open.py:26 [Plain generator: bound-twice]",
            "pkg/open.py:30 [Plain generator: bound-twice]",
            "pkg/open.py:39 [Scope held: made-elsewhere]",
            "pkg/users.py:11 [Holds across its yield: some-yields]",
            "pkg/users.py:21 []",
            "pkg/users.py:6 []",
        ]
    );
}

#[test]
fn reports_are_heuristic_and_name_the_scope_and_the_with() {
    let p = project("eff119_message");
    let diags = diagnostics(&p, SELECT);
    let found = eff119(&diags);
    assert!(
        found.iter().all(|d| d["certainty"] == "heuristic"),
        "{found:#?}"
    );
    let timeout = found
        .iter()
        .find(|d| d["path"] == "pkg/catalog.py" && d["line"] == 17)
        .unwrap();
    assert_eq!(
        timeout["message"],
        "`in_timeout` yields while the `asyncio.timeout` scope, entered at line 15, is open: a \
         cancellation of the scope while the generator is suspended lands in the code iterating it"
    );
    assert_eq!(timeout["related"][0]["line"], 15);
    // Through two project context managers: the `with` here, then `outer`'s `with scoped()`.
    let outer = found
        .iter()
        .find(|d| d["path"] == "pkg/users.py" && d["line"] == 21)
        .unwrap();
    let related: Vec<(String, u64)> = (outer["related"].as_array().unwrap().iter())
        .map(|r| {
            (
                r["path"].as_str().unwrap().to_owned(),
                r["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        related,
        vec![("pkg/users.py".into(), 20), ("pkg/cms.py".into(), 29)]
    );
    assert!(
        outer["message"]
            .as_str()
            .unwrap()
            .contains("the task scope `outer` holds across its `yield`"),
        "{outer:#?}"
    );
}

#[test]
fn runs_only_when_selected() {
    let p = project("eff119_selection");
    assert!(eff119(&diagnostics(&p, &[])).is_empty());
    assert!(eff119(&diagnostics(&p, &["--extend-select", "EFF119"])).len() > 5);
}

#[test]
fn task_scope_on_a_project_class_closes_class_enter() {
    let p = project("eff119_config_class");
    p.write(
        "heki.toml",
        "[[ecosystem]]\nsymbol = \"pkg.classes.Session\"\ntask-scope = true\n",
    );
    let found = open_premises(&p, &["--config", "heki.toml"]);
    assert!(
        found.contains(&"pkg/classes.py:24 []".to_owned()),
        "{found:#?}"
    );
}

const SCOPES: &str = r#"import asyncio
import contextlib


def deadline(seconds):
    return asyncio.timeout(seconds)


async def with_deadline(items):
    async with deadline(1):
        for item in items:
            yield item


class Session:
    def __init__(self, first):
        self._first = first
        self._a = asyncio.TaskGroup()
        self._b = asyncio.TaskGroup()

    async def __aenter__(self):
        tg = asyncio.TaskGroup()
        await tg.__aenter__()
        return self

    async def __aexit__(self, *exc):
        return None


class Picked:
    def __init__(self, first, a, b):
        self._first = first
        self._a = a
        self._b = b

    async def __aenter__(self):
        scope = self._a if self._first else self._b
        await scope.__aenter__()
        return self

    async def __aexit__(self, *exc):
        return None


class Exits(contextlib.AsyncExitStack):
    pass


async def twice(items):
    async with Session(True):
        yield 1
    async with Session(False):
        yield 2


async def picked(items):
    async with Picked(True, None, None):
        yield 1


async def exits(items):
    async with Exits():
        async with asyncio.timeout(1):
            yield 1


class Feed:
    @staticmethod
    async def rows(items):
        async with asyncio.timeout(1):
            for item in items:
                yield item



def scoped(factory):
    return factory()


async def with_scoped(items, make):
    async with scoped(make):
        yield 1
"#;

/// Context managers entering each other while a flag says so, the inner one holding a scope at
/// every yield through `deadline` and back through `outer`.
const RING: &str = r#"import asyncio
from contextlib import asynccontextmanager


@asynccontextmanager
async def outer(nested):
    async with inner(nested):
        async with deadline():
            yield


@asynccontextmanager
async def inner(nested):
    if nested:
        async with outer(False):
            yield
    else:
        async with deadline():
            yield


@asynccontextmanager
async def deadline():
    async with asyncio.timeout(1):
        yield


async def stream():
    async with outer(True):
        yield 1
"#;

/// `task-scope = true` on a project function makes a `with` over its result a task scope, whose
/// name the report takes from the class of the result when heki types it (`deadline`) and gives
/// as `task` when not (`scoped`). Also: a project class entered twice in one generator, one whose
/// enter method enters a scope it makes (and one entering a value heki does not know), a
/// subclass of a library context manager, a `staticmethod` generator, and a chain of context
/// managers entering each other, whose related locations stop where the chain comes back.
#[test]
fn task_scope_on_a_project_function_and_other_scope_holders() {
    let p = Project::new("eff119_holders");
    p.write("pkg/__init__.py", "")
        .write("pkg/scopes.py", SCOPES)
        .write("pkg/ring.py", RING)
        .write(
            "scopes.toml",
            "[[ecosystem]]\nsymbol = \"pkg.scopes.deadline\"\ntask-scope = true\n\n[[ecosystem]]\n\
             symbol = \"pkg.scopes.scoped\"\ntask-scope = true\n",
        );
    let always = [
        "pkg/ring.py:30 []",
        "pkg/scopes.py:51 [Holds across its yield: class-enter]",
        "pkg/scopes.py:53 [Holds across its yield: class-enter]",
        "pkg/scopes.py:64 []",
        "pkg/scopes.py:72 []",
    ];
    assert_eq!(open_premises(&p, &[]), always);
    let mut configured = always.to_vec();
    configured.extend(["pkg/scopes.py:12 []", "pkg/scopes.py:82 []"]);
    configured.sort_unstable();
    assert_eq!(open_premises(&p, &["--config", "scopes.toml"]), configured);
    let diags = diagnostics(&p, &["--select", "EFF119", "--config", "scopes.toml"]);
    let at = |path: &str, line: u64| {
        (eff119(&diags).into_iter())
            .find(|d| d["path"] == path && d["line"] == line)
            .unwrap_or_else(|| panic!("{diags:#?}"))
    };
    let message = |d: &Value| d["message"].as_str().unwrap().to_owned();
    assert!(
        message(at("pkg/scopes.py", 12)).contains("the `asyncio.timeouts.Timeout` scope"),
        "{diags:#?}"
    );
    assert!(
        message(at("pkg/scopes.py", 82)).contains("the `task` scope, entered at line 81"),
        "{diags:#?}"
    );
    let related: Vec<u64> = (at("pkg/ring.py", 30)["related"].as_array().unwrap().iter())
        .map(|r| r["line"].as_u64().unwrap())
        .collect();
    assert_eq!(related, [29, 7, 15, 7]);
}

#[test]
fn a_generator_handed_to_a_configured_wrapper_is_no_report() {
    let p = Project::new("eff119_config_wrapper");
    p.write("pkg/__init__.py", "").write(
        "pkg/chat.py",
        "import asyncio\n\nimport gradio\n\n\nasync def respond(message):\n    async with \
         asyncio.timeout(10):\n        yield message\n\n\napp = gradio.ChatInterface(fn=respond)\n",
    );
    assert_eq!(
        open_premises(&p, &[]),
        vec!["pkg/chat.py:8 [Plain generator: handed-on]"]
    );
    p.write(
        "heki.toml",
        "[[ecosystem]]\nsymbol = \"gradio.ChatInterface\"\nwraps-generator = { param \
         = \"fn\" }\n",
    );
    assert!(open_premises(&p, &["--config", "heki.toml"]).is_empty());
}

/// Selecting `EFF119` turns on the reference sites of every module, which the contract rules read
/// too: their reports stay the same.
#[test]
fn selecting_the_rule_leaves_contract_reports_unchanged() {
    let p = project("eff119_contracts");
    p.write(
        "pkg/state.py",
        "COUNTS = {}\n\n\ndef bump(key):\n    COUNTS[key] = COUNTS.get(key, 0) + 1\n\n\ndef \
         handler(key):\n    bump(key)\n\n\nCALLBACKS = [bump]\n",
    )
    .write(
        "heki.toml",
        "[[write-owners]]\nname = \"counts\"\ntargets = [\"pkg.state.COUNTS\"]\n\
         allowed-writers = [\"pkg.state.handler\"]\n\n[[call-owners]]\nname = \"bump\"\n\
         targets = [\"pkg.state.bump\"]\nallowed-callers = [\"pkg.state.other\"]\n",
    );
    let contracts = |extra: &[&str]| -> Vec<String> {
        let mut args = vec!["--config", "heki.toml"];
        args.extend_from_slice(extra);
        let mut out: Vec<String> = diagnostics(&p, &args)
            .iter()
            .filter(|d| d["rule_code"] != "EFF119")
            .map(|d| {
                format!(
                    "{} {}:{} {}",
                    d["rule_code"], d["path"], d["line"], d["message"]
                )
            })
            .collect();
        out.sort();
        out
    };
    let without = contracts(&[]);
    assert!(
        without.iter().any(|r| r.starts_with("\"MUT2")),
        "{without:#?}"
    );
    assert_eq!(without, contracts(&["--extend-select", "EFF119"]));
}

const LIBRARY_ROWS: &str = r#"import trio_websocket
from mcp import ClientSession, StdioServerParameters, stdio_client
from mcp.client import session, sse, streamable_http
from pydantic_ai import Agent
from pydantic_ai.agent import Agent as InnerAgent

agent = Agent("test")


async def agent_iter(prompt):
    async with agent.iter(prompt) as run:
        async for node in run:
            yield node


async def agent_run_stream(prompt):
    async with agent.run_stream(prompt) as result:
        async for text in result.stream_text():
            yield text


async def inner_agent(prompt):
    async with InnerAgent("test").iter(prompt) as run:
        yield run


async def stdio(params):
    async with stdio_client(params) as (read, write):
        yield read


async def client_session(read, write):
    async with ClientSession(read, write) as opened:
        yield opened


async def client_session_module(read, write):
    async with session.ClientSession(read, write) as opened:
        yield opened


async def sse_transport(url):
    async with sse.sse_client(url) as (read, write):
        yield read


async def http_transport(url):
    async with streamable_http.streamablehttp_client(url) as (read, write, _):
        yield read


async def http_transport_renamed(url):
    async with streamable_http.streamable_http_client(url) as streams:
        yield streams


async def websocket_url(url):
    async with trio_websocket.open_websocket_url(url) as connection:
        yield await connection.get_message()


async def websocket(host):
    async with trio_websocket.open_websocket(host, 80, "/") as connection:
        yield connection
"#;

const LIBRARY_THROUGH_CMS: &str = r#"from contextlib import asynccontextmanager

from mcp import stdio_client
from pydantic_ai import Agent

agent = Agent("test")


@asynccontextmanager
async def transport(params):
    async with stdio_client(params) as streams:
        yield streams


@asynccontextmanager
async def after_the_run(prompt):
    async with agent.iter(prompt) as run:
        pass
    yield run


async def through_a_manager(params):
    async with transport(params) as streams:
        yield streams


async def after_the_scope(prompt):
    async with after_the_run(prompt) as run:
        yield run


async def closed_before_the_yield(prompt):
    async with agent.iter(prompt) as run:
        node = await run.next()
    yield node
"#;

/// The library context managers of the catalog (`pydantic_ai.Agent.iter` and `run_stream`, the MCP
/// clients and `ClientSession`, `trio_websocket.open_websocket*`) hold a scope across their
/// `yield` (their sentinel: `tests/sentinel/task_scope_rows.py`), by every name the catalog lists,
/// and a project context manager entering one holds it too.
#[test]
fn library_context_managers_hold_a_scope_across_their_yields() {
    let p = Project::new("eff119_library_rows");
    p.write("pkg/__init__.py", "")
        .write("pkg/rows.py", LIBRARY_ROWS)
        .write("pkg/through.py", LIBRARY_THROUGH_CMS);
    let diags = diagnostics(&p, SELECT);
    let found: Vec<(String, u64, String)> = eff119(&diags)
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let scope = message.split('`').nth(3).unwrap().to_owned();
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                scope,
            )
        })
        .collect();
    let rows = |line: u64, scope: &str| ("pkg/rows.py".to_owned(), line, scope.to_owned());
    assert_eq!(
        found
            .iter()
            .filter(|f| f.0 == "pkg/rows.py")
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            rows(13, "pydantic_ai.Agent.iter"),
            rows(19, "pydantic_ai.Agent.run_stream"),
            rows(24, "pydantic_ai.agent.Agent.iter"),
            rows(29, "mcp.stdio_client"),
            rows(34, "mcp.ClientSession"),
            rows(39, "mcp.client.session.ClientSession"),
            rows(44, "mcp.client.sse.sse_client"),
            rows(49, "mcp.client.streamable_http.streamablehttp_client"),
            rows(54, "mcp.client.streamable_http.streamable_http_client"),
            rows(59, "trio_websocket.open_websocket_url"),
            rows(64, "trio_websocket.open_websocket"),
        ],
        "{found:#?}"
    );
    // Through a project context manager that enters `stdio_client` (`transport`), and not through
    // one that leaves the run before its `yield` or a `with` closed before the `yield`.
    assert_eq!(
        found
            .iter()
            .filter(|f| f.0 == "pkg/through.py")
            .map(|f| f.1)
            .collect::<Vec<_>>(),
        vec![24],
        "{found:#?}"
    );
}

const DECORATED: &str = r#"import functools

import anyio
from opentelemetry.util._decorator import _agnosticcontextmanager


@_agnosticcontextmanager
def shielded():
    with anyio.CancelScope():
        yield


def rows():
    with shielded():
        yield 1


def traced(fn):
    @functools.wraps(fn)
    def wrapper(*args):
        with anyio.CancelScope():
            yield from fn(*args)

    return wrapper
"#;

/// OpenTelemetry's `_agnosticcontextmanager` makes a context manager of the generator function
/// it decorates, as `contextmanager` does: its own yield is no report, and a generator yielding
/// inside it holds the scope it holds. `functools.wraps` keeps the call: the wrapper is a
/// generator function the rule judges as written.
#[test]
fn the_agnostic_context_manager_wraps_a_generator_and_wraps_keeps_one() {
    let p = Project::new("eff119_decorator_rows");
    p.write("pkg/__init__.py", "")
        .write("pkg/decorated.py", DECORATED);
    assert_eq!(
        open_premises(&p, &[]),
        vec![
            "pkg/decorated.py:15 []",
            "pkg/decorated.py:22 [Plain generator: handed-on]"
        ]
    );
}
