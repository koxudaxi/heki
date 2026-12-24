//! What the `forbid` tokens of effect boundaries stand for, end to end through the real binary:
//! what a call does (`net`, `db`, `fs`, `subprocess`, `io`), awaited or not and on whichever
//! thread, beside whether it holds the calling thread (`blocking`).

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

/// A project whose module `app.core` is `core`, with one boundary over it whose keys are
/// `boundary`, and the configuration `rest` after it.
fn project(name: &str, boundary: &str, rest: &str, core: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "").write("app/core.py", core);
    configure(&p, boundary, rest);
    p
}

fn configure(p: &Project, boundary: &str, rest: &str) {
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
             [[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core.*\"]\n\
             {boundary}\n\n{rest}"
        ),
    );
}

/// The function of each `EFF201` report, with what its message says of it.
fn reports(p: &Project) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, String)> = (found.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let said = message.split_once("` ").unwrap().1;
            let said = said.split(", which effect boundary").next().unwrap();
            (d["qualname"].as_str().unwrap().to_owned(), said.to_owned())
        })
        .collect();
    out.sort();
    out
}

fn pairs(found: &[(String, String)]) -> Vec<(&str, &str)> {
    (found.iter())
        .map(|(f, m)| (f.as_str(), m.as_str()))
        .collect()
}

const CORE: &str = r#"import asyncio
import subprocess
import time
from pathlib import Path

import requests
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import Session


def fetch(url: str) -> object:
    return requests.get(url)


async def offloaded(url: str) -> object:
    return await asyncio.to_thread(requests.get, url)


async def queries(session: AsyncSession) -> None:
    await session.execute("select 1")


def queries_blocking(session: Session) -> None:
    session.execute("select 1")


def reads(path: Path) -> str:
    return path.read_text()


def runs() -> None:
    subprocess.run(["ls"])


def prints() -> None:
    print("x")


def sleeps() -> None:
    time.sleep(1)


def adds(a: int, b: int) -> int:
    return a + b
"#;

#[test]
fn a_category_names_what_a_call_does_on_any_thread() {
    let p = project("lattice_categories", "forbid = [\"net\"]", "", CORE);
    assert_eq!(
        pairs(&reports(&p)),
        [
            ("fetch", "reaches net (`requests.get`)"),
            ("offloaded", "reaches net (`requests.get`)"),
        ]
    );
    configure(&p, "forbid = [\"db\"]", "");
    assert_eq!(
        pairs(&reports(&p)),
        [
            (
                "queries",
                "reaches db (`sqlalchemy.ext.asyncio.AsyncSession.execute`)"
            ),
            (
                "queries_blocking",
                "reaches db (`sqlalchemy.orm.Session.execute`)"
            ),
        ]
    );
    configure(&p, "forbid = [\"fs\", \"subprocess\"]", "");
    assert_eq!(
        pairs(&reports(&p)),
        [
            ("reads", "reaches fs (`pathlib.Path.read_text`)"),
            ("runs", "reaches subprocess (`subprocess.run`)"),
        ]
    );
}

/// The calls of asynchronous libraries and of the standard library that hold no thread the
/// default rules know of, under the token naming what each does.
#[test]
fn calls_the_blocking_tokens_miss_have_a_category() {
    let core = r#"import asyncio
import http.client
import smtplib
import socket
import ssl
import subprocess
import tarfile

import aiofiles
import aiohttp
import aiosqlite
import asyncpg
import httpx
import websockets
from motor.motor_asyncio import AsyncIOMotorCollection
from redis.asyncio import Redis
from sqlalchemy.ext.asyncio import AsyncSession


async def n_httpx(client: httpx.AsyncClient, url: str) -> int:
    return (await client.get(url)).status_code


async def n_aiohttp(url: str) -> str:
    async with aiohttp.ClientSession() as s:
        async with s.get(url) as r:
            return await r.text()


async def n_messages(ws: aiohttp.ClientWebSocketResponse) -> None:
    async for message in ws:
        assert message


async def n_collected(ws: aiohttp.ClientWebSocketResponse) -> list[object]:
    return [m async for m in ws]


async def n_websocket(url: str) -> None:
    async with websockets.connect(url) as w:
        await w.send("x")


async def n_streams(host: str) -> None:
    await asyncio.open_connection(host, 80)


def n_socket(host: str) -> None:
    s = socket.socket()
    s.connect((host, 80))


def n_http(host: str) -> None:
    c = http.client.HTTPSConnection(host)
    c.request("GET", "/")


def n_mail(host: str) -> None:
    with smtplib.SMTP(host) as m:
        m.sendmail("a", "b", "c")


def n_tls(s: socket.socket) -> None:
    w = ssl.create_default_context().wrap_socket(s)
    w.sendall(b"x")


async def d_session(session: AsyncSession) -> None:
    await session.commit()


async def d_asyncpg(dsn: str) -> list:
    conn = await asyncpg.connect(dsn)
    return await conn.fetch("select 1")


async def d_sqlite() -> None:
    async with aiosqlite.connect("x.db") as db:
        await db.execute("select 1")


async def f_aiofiles(p: str) -> str:
    async with aiofiles.open(p) as f:
        return await f.read()


def f_tar(name: str) -> object:
    return tarfile.open(name)


async def s_asyncio() -> None:
    p = await asyncio.create_subprocess_exec("ls")
    await p.wait()


def s_popen() -> None:
    subprocess.Popen(["ls"])


def quiet_pipeline(client: Redis) -> object:
    return client.pipeline().set("a", 1)


def quiet_cursor(coll: AsyncIOMotorCollection) -> object:
    return coll.find({}).sort("a")
"#;
    let p = project("lattice_libraries", "forbid = [\"net\"]", "", core);
    for (token, prefix) in [
        ("net", "n_"),
        ("db", "d_"),
        ("fs", "f_"),
        ("subprocess", "s_"),
    ] {
        configure(&p, &format!("forbid = [\"{token}\"]"), "");
        let found = reports(&p);
        let mut functions: Vec<&str> = found.iter().map(|(f, _)| f.as_str()).collect();
        functions.dedup();
        let expected: BTreeSet<&str> = (core.split("def ").skip(1))
            .map(|f| f.split('(').next().unwrap())
            .filter(|f| f.starts_with(prefix))
            .collect();
        assert_eq!(functions, Vec::from_iter(expected), "{token}: {found:?}");
    }
}

/// Entering an asynchronous context manager awaits its `__aenter__`: a lock waits there.
#[test]
fn entering_an_asynchronous_context_manager_does_what_its_row_says() {
    let core = r#"import anyio
from playwright.async_api import async_playwright


async def waits(lock: anyio.Lock) -> None:
    async with lock:
        pass


async def browses() -> None:
    async with async_playwright():
        pass
"#;
    let p = project("lattice_enter", "forbid = [\"io\"]", "", core);
    let playwright = "playwright.async_api._context_manager.PlaywrightContextManager.__aenter__";
    assert_eq!(
        pairs(&reports(&p)),
        [
            (
                "browses",
                format!("reaches subprocess (`{playwright}`)").as_str()
            ),
            ("waits", "waits (`anyio.Lock.__aenter__`)"),
        ]
    );
}

/// `io` holds the categories, the output, and the waits. Each call is reported once.
#[test]
fn io_is_every_category_with_the_output_and_the_waits() {
    let p = project("lattice_io", "forbid = [\"io\", \"blocking\"]", "", CORE);
    let found = reports(&p);
    assert_eq!(
        pairs(&found),
        [
            ("fetch", "reaches net (`requests.get`)"),
            ("offloaded", "reaches net (`requests.get`)"),
            ("prints", "writes output (`builtins.print`)"),
            (
                "queries",
                "reaches db (`sqlalchemy.ext.asyncio.AsyncSession.execute`)"
            ),
            (
                "queries_blocking",
                "reaches db (`sqlalchemy.orm.Session.execute`)"
            ),
            ("reads", "reaches fs (`pathlib.Path.read_text`)"),
            ("runs", "reaches subprocess (`subprocess.run`)"),
            ("sleeps", "reaches sleep (`time.sleep`)"),
        ]
    );
}

/// The blocking tokens ask whether the call holds the calling thread, as before.
#[test]
fn a_worker_thread_hides_that_a_call_blocks() {
    let p = project("lattice_axes", "forbid = [\"blocking-net\"]", "", CORE);
    assert_eq!(
        pairs(&reports(&p)),
        [("fetch", "reaches blocking-net (`requests.get`)")]
    );
    configure(&p, "forbid = [\"blocking\", \"net\"]", "");
    let found = reports(&p);
    let of_fetch: Vec<&str> = (found.iter())
        .filter(|(f, _)| f == "fetch")
        .map(|(_, m)| m.as_str())
        .collect();
    assert_eq!(of_fetch, ["reaches net (`requests.get`)"]);
}

/// The baseline keys: a category has its own, and the blocking effects keep theirs.
#[test]
fn a_report_is_keyed_by_the_effect() {
    let p = project(
        "lattice_keys",
        "forbid = [\"db\", \"blocking-net\"]",
        "",
        CORE,
    );
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut targets: Vec<&str> = (found.iter())
        .map(|d| d["target"].as_str().unwrap())
        .collect();
    targets.sort_unstable();
    assert_eq!(targets, ["core:blocking_net", "core:db", "core:db"]);
}

/// A library function an API runs does what it does when the code calls it: in a thread, in a
/// process, and once per item. Handing a function on is no call of it.
#[test]
fn a_library_function_an_api_runs_is_a_call_of_it() {
    let core = r#"import asyncio
import os
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

import requests


def in_pool(pool: ThreadPoolExecutor, url: str) -> object:
    return pool.submit(requests.get, url)


def in_process(pool: ProcessPoolExecutor, url: str) -> object:
    return pool.submit(requests.get, url)


def per_item(urls: list[str]) -> list[object]:
    return list(map(requests.get, urls))


async def in_executor(url: str) -> object:
    loop = asyncio.get_running_loop()
    return await loop.run_in_executor(None, requests.get, url)


async def names(paths: list[str]) -> object:
    return await asyncio.to_thread(os.path.join, *paths)


def hands_on(run: list[object]) -> None:
    run.append(requests.get)
"#;
    let p = project("lattice_handed", "forbid = [\"net\"]", "", core);
    let net = "reaches net (`requests.get`)";
    assert_eq!(
        pairs(&reports(&p)),
        [
            ("in_executor", net),
            ("in_pool", net),
            ("in_process", net),
            ("per_item", net),
        ]
    );
    // What the catalog tags of the function counts too.
    let core = "import os\n\n\ndef names(keys: list[str]) -> list[str | None]:\n    \
                return list(map(os.getenv, keys))\n";
    let p = project(
        "lattice_handed_access",
        "forbid = [\"reads-environment\"]",
        "",
        core,
    );
    let found = reports(&p);
    assert_eq!(
        pairs(&found),
        [("names", "reads the environment (calls `os.getenv`)")]
    );
    configure(&p, "forbid = [\"net\"]\nforbid-calls = [\"os.getenv\"]", "");
    assert_eq!(reports(&p).len(), 1);
}

/// The default rules judge the calls the code writes: a library function an API runs gives them
/// nothing new.
#[test]
fn the_default_rules_do_not_see_what_an_api_runs() {
    let core = r#"import requests


async def loads(urls: list[str]) -> list[object]:
    return list(map(requests.get, urls))
"#;
    let p = project("lattice_defaults", "forbid = [\"io\"]", "", core);
    let (_, stdout, stderr) = p.check(&["--select", "EFF1", "--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let rules: Vec<_> = found.iter().map(|d| d["rule_code"].as_str()).collect();
    assert_eq!(rules, [Some("EFF201")], "{stderr}");
}

/// A row of the configuration names the category, and a call its `async-safe` row says nothing
/// else of still does what the built-in row says.
#[test]
fn a_configured_row_names_its_category() {
    let core = r#"import requests
import somelib


async def waits() -> None:
    await somelib.tick()


async def loads(url: str) -> object:
    return await somelib.load(url)


async def gets(url: str) -> object:
    return await requests.get(url)
"#;
    let rows = "[[tool.heki.ecosystem]]\nsymbol = \"somelib.tick\"\neffects = [\"wait\"]\n\
                async-safe = true\n\n\
                [[tool.heki.ecosystem]]\nsymbol = \"somelib.load\"\neffects = [\"blocking_net\"]\n\
                async-safe = true\n\n\
                [[tool.heki.ecosystem]]\nsymbol = \"requests.get\"\nasync-safe = true\n";
    let p = project(
        "lattice_rows",
        "forbid = [\"io\", \"blocking\"]",
        rows,
        core,
    );
    assert_eq!(
        pairs(&reports(&p)),
        [
            ("gets", "reaches net (`requests.get`)"),
            ("loads", "reaches net (`somelib.load`)"),
            ("waits", "waits (`somelib.tick`)"),
        ]
    );
}

/// `excluded` on a function of the project keeps its categories from its callers in `heki
/// inspect`, and `async-safe` keeps only that it blocks.
#[test]
fn a_declared_function_hides_its_categories_when_excluded() {
    let core = "from app.infra import load\n\n\ndef declared(url: str) -> object:\n    \
                return load(url)\n";
    let effects = |setting: &str| -> Vec<String> {
        let rows = format!("[[tool.heki.ecosystem]]\nsymbol = \"app.infra.load\"\n{setting}\n");
        let p = project(
            &format!("lattice_declared_{}", &setting[..5]),
            "forbid = [\"net\"]",
            &rows,
            core,
        );
        p.write(
            "app/infra.py",
            "import requests\n\n\ndef load(url: str) -> object:\n    return requests.get(url)\n",
        );
        let (_, stdout, stderr) =
            p.heki(&["inspect", "app.core.declared", "--output-format", "json"]);
        let shown: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}{stderr}"));
        let shown = shown.get(0).unwrap_or(&shown).clone();
        (shown["effects"].as_array().unwrap().iter())
            .map(|e| e["effect"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(effects("excluded = true"), Vec::<String>::new());
    assert_eq!(
        effects("async-safe = true"),
        ["unpooled_client_alloc", "net"]
    );
}

#[test]
fn an_unknown_token_names_the_new_ones() {
    let p = project("lattice_unknown", "forbid = [\"network\"]", "", CORE);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("expected one of `io`, `net`, `db`, `fs`, `subprocess`, `spawns`, `global-state`, `unknown`, `pure`"),
        "{stderr}"
    );
}

/// The state of `app.state`, and functions of `app.core` changing it and other state.
const STATE: &str = r#"class Settings:
    debug = False


settings = Settings()
REG: list[int] = []
NODES: list = []
COUNT = 0
"#;

const CHANGES: &str = r#"import locale
import os
import socket
import sys

import app.state as state
from app.state import REG, settings


class Conf:
    level = 1
    seen: list[int] = []

    @classmethod
    def bump(cls) -> None:
        cls.level += 1


class Node:
    def __init__(self) -> None:
        self.done = False


def find() -> Node:
    return state.NODES[0]


def fresh() -> Node:
    return Node()


def writes_found() -> None:
    find().done = True


def writes_fresh() -> Node:
    n = fresh()
    n.done = True
    return n


def class_attr() -> None:
    Conf.level = 2


def class_list() -> None:
    Conf.seen.append(1)


def instance_global() -> None:
    settings.debug = True


def imported_list() -> None:
    REG.append(1)


def module_attr() -> None:
    state.COUNT = 3


def foreign_attr() -> None:
    socket.has_ipv6 = False


def sys_path() -> None:
    sys.path.append("x")


def chdir() -> None:
    os.chdir("/")


def reads_locale() -> str:
    return locale.setlocale(locale.LC_ALL)


def sets_locale() -> str:
    return locale.setlocale(locale.LC_ALL, "C")


def environ() -> None:
    os.environ["A"] = "1"


def closure() -> int:
    n = 0

    def inc() -> None:
        nonlocal n
        n += 1

    inc()
    return n


def captured() -> list[int]:
    out: list[int] = []

    def add(x: int) -> None:
        out.append(x)

    add(1)
    return out


def add_to(xs: list[int]) -> None:
    xs.append(1)


def hands_global() -> None:
    add_to(REG)


def hands_new() -> list[int]:
    xs: list[int] = []
    add_to(xs)
    return xs


def memo(k: int, _c: dict[int, int] = {}) -> int:
    _c[k] = 1
    return _c[k]
"#;

/// The reports of `app.core` under `forbid = ["global-state"]`, and of `app.state`'s changes.
#[test]
fn global_state_is_every_state_older_than_the_call() {
    let p = project("lattice_state", "forbid = [\"global-state\"]", "", CHANGES);
    p.write("app/state.py", STATE);
    let says = [
        ("Conf.bump", "`Conf`"),
        ("chdir", "`os.chdir`"),
        ("class_attr", "`Conf`"),
        ("class_list", "`Conf`"),
        ("environ", "`os.environ`"),
        ("foreign_attr", "`socket`"),
        ("hands_global", "`REG` via `app.core.add_to`"),
        ("imported_list", "`REG`"),
        ("instance_global", "`settings`"),
        ("module_attr", "`state`"),
        ("sets_locale", "`locale.setlocale`"),
        ("sys_path", "`sys.path`"),
        ("writes_found", "an object it neither makes nor is passed"),
    ]
    .map(|(f, what)| (f.to_owned(), format!("changes global state ({what})")));
    assert_eq!(reports(&p), says);
    // The token naming the variables reports their change.
    configure(
        &p,
        "forbid = [\"global-state\", \"writes-environment-variables\"]",
        "",
    );
    let found = reports(&p);
    let environ: Vec<&str> = (found.iter())
        .filter(|(f, _)| f == "environ")
        .map(|(_, m)| m.as_str())
        .collect();
    assert_eq!(
        environ,
        ["writes the environment (changes `os.environ[\"A\"]`)"]
    );
    // A callee the boundary allows answers for what it is handed, and a call for its state.
    configure(
        &p,
        "forbid = [\"global-state\"]\nallow-calls = [\"app.core.add_to\", \"os.chdir\"]",
        "",
    );
    let found = reports(&p);
    assert!(
        !(found.iter()).any(|(f, _)| f == "hands_global" || f == "chdir"),
        "{found:?}"
    );
    assert_eq!(found.len(), says.len() - 2);
}

/// An object the function made, or got from a function that makes one, is no global state:
/// neither what it holds nor what an inner function changes of it.
#[test]
fn an_object_made_in_the_call_is_no_global_state() {
    let core = r#"from dataclasses import dataclass, field


class Child:
    def __init__(self) -> None:
        self.done = False
        self.items: list[int] = []

    def finish(self) -> None:
        self.done = True


class Order:
    def __init__(self) -> None:
        self.child = Child()


KEPT = Order()


def one() -> Child:
    return Child()


def kept() -> Order:
    return KEPT


def child_of_new() -> Order:
    o = Order()
    o.child.done = True
    o.child.items.append(1)
    return o


def items_of_new() -> list[Child]:
    nodes = [Child(), Child()]
    for n in nodes:
        n.done = True
    nodes[0].done = False
    return nodes


def entry_of_new() -> dict[str, Child]:
    c = {"x": Child()}
    c["x"].done = True
    return c


def of_a_call() -> Child:
    c = one()
    c.done = True
    c.finish()
    return c


@dataclass
class Data:
    child: Child = field(default_factory=Child)


def of_a_factory() -> Data:
    d = Data()
    d.child.done = True
    return d


def by_an_inner_function() -> Child:
    o = Child()

    def inner() -> None:
        o.done = True

    inner()
    return o


def of_a_parameter(o: Order) -> None:
    o.child.done = True


def of_a_kept_one() -> None:
    kept().child.done = True


def through_a_method() -> None:
    kept().child.finish()


def passes_class(cls: type[Order]) -> None:
    type(kept()).size = 1
"#;
    let p = project("lattice_made", "forbid = [\"global-state\"]", "", core);
    assert_eq!(
        pairs(&reports(&p)),
        [
            (
                "of_a_kept_one",
                "changes global state (an object it neither makes nor is passed)"
            ),
            ("passes_class", "changes global state (`Order`)"),
            (
                "through_a_method",
                "changes global state (an object it neither makes nor is passed via `app.core.Child.finish`)"
            ),
        ]
    );
}

/// `spawns` is code that runs on beside the function: a task, a thread, or a process. An awaited
/// coroutine ends with the call.
#[test]
fn spawns_is_every_party_that_runs_beside_the_function() {
    let core = r#"import asyncio
import multiprocessing
import subprocess
import threading
from concurrent.futures import Executor

import anyio
import trio
from starlette.background import BackgroundTasks


async def work() -> None:
    pass


async def a_task() -> None:
    await asyncio.create_task(work())


async def a_loop() -> None:
    asyncio.get_running_loop().create_task(work())


async def a_group() -> None:
    async with asyncio.TaskGroup() as tg:
        tg.create_task(work())


async def an_anyio_group() -> None:
    async with anyio.create_task_group() as tg:
        tg.start_soon(work)


async def a_nursery() -> None:
    async with trio.open_nursery() as nursery:
        nursery.start_soon(work)


def background(tasks: BackgroundTasks) -> None:
    tasks.add_task(work)


async def a_worker(n: list[int]) -> int:
    return await asyncio.to_thread(len, n)


def an_executor(pool: Executor) -> None:
    pool.submit(len, [])


def a_thread() -> None:
    threading.Thread(target=len).start()


def a_child() -> None:
    subprocess.Popen(["ls"])


def a_manager() -> None:
    multiprocessing.get_context("spawn").Manager()


def in_a_context() -> None:
    multiprocessing.get_context("spawn").Process(target=len).start()


async def quiet_gather() -> None:
    await asyncio.gather(work(), work())


async def quiet_wait() -> None:
    await asyncio.wait_for(work(), 1)


async def quiet_await() -> None:
    await work()
"#;
    let p = project("lattice_spawns", "forbid = [\"spawns\"]", "", core);
    let task = |call: &str| format!("starts a background task (`{call}`)");
    let thread = |call: &str| format!("starts a thread (`{call}`)");
    let process = |call: &str| format!("starts a process (`{call}`)");
    let expected = [
        ("a_child", process("subprocess.Popen")),
        ("a_group", task("asyncio.TaskGroup.create_task")),
        ("a_loop", task("asyncio.AbstractEventLoop.create_task")),
        (
            "a_manager",
            process("multiprocessing.context.BaseContext.Manager"),
        ),
        ("a_nursery", task("trio.Nursery.start_soon")),
        ("a_task", task("asyncio.create_task")),
        ("a_thread", thread("threading.Thread.start")),
        ("a_worker", thread("asyncio.to_thread")),
        ("an_anyio_group", task("anyio.abc.TaskGroup.start_soon")),
        ("an_executor", thread("concurrent.futures.Executor.submit")),
        (
            "background",
            task("starlette.background.BackgroundTasks.add_task"),
        ),
        (
            "in_a_context",
            process("multiprocessing.context.BaseContext.Process.start"),
        ),
    ]
    .map(|(f, says)| (f.to_owned(), says));
    assert_eq!(reports(&p), expected);
    // `subprocess` stands for the start of the process.
    configure(&p, "forbid = [\"spawns\", \"subprocess\"]", "");
    let found = reports(&p);
    let child: Vec<&str> = (found.iter())
        .filter(|(f, _)| f == "a_child")
        .map(|(_, m)| m.as_str())
        .collect();
    assert_eq!(child, ["reaches subprocess (`subprocess.Popen`)"]);
}

const UNKNOWN: &str = r#"import asyncio
import gzip
import textwrap

import jinja2
import somelib
import sqlalchemy

from app import views


def shows(t: jinja2.Template) -> str:
    return views.show(t)


def shows_twice(t: jinja2.Template) -> str:
    return views.show(t) + t.render(a=1)


def columns() -> object:
    return sqlalchemy.Column("a", sqlalchemy.Integer)


def zipped(b: bytes) -> bytes:
    return gzip.compress(b)


def plain(s: str) -> str:
    return textwrap.dedent(s)


def per_item(xs: list[int]) -> list[int]:
    return list(map(somelib.compute, xs))


async def in_a_thread(x: int) -> int:
    return await asyncio.to_thread(somelib.compute, x)


def a_silent_row() -> object:
    return somelib.typed()


def a_row_saying_nothing_happens() -> object:
    return somelib.quiet()


def own() -> str:
    return views.local()
"#;

const UNKNOWN_ROWS: &str = r#"[[tool.heki.ecosystem]]
symbol = "somelib.typed"
return-type = "somelib.T"

[[tool.heki.ecosystem]]
symbol = "somelib.quiet"
effects = []

[[tool.heki.ecosystem]]
symbol = "app.views.local"
async-safe = true
"#;

/// `unknown` is a call of a library function no row says anything of: one report for each
/// library a scope function reaches, with every call listed.
#[test]
fn unknown_is_a_library_call_the_catalog_says_nothing_of() {
    let p = project(
        "lattice_unknown_calls",
        "forbid = [\"unknown\"]",
        UNKNOWN_ROWS,
        UNKNOWN,
    );
    p.write(
        "app/views.py",
        "import jinja2\n\n\ndef show(t: jinja2.Template) -> str:\n    return t.render()\n\n\n\
         def local() -> str:\n    return \"a\"\n",
    );
    let says = |library: &str, call: &str| {
        format!(
            "reaches a call of `{library}` whose effects the ecosystem catalog does not give \
             ({call})"
        )
    };
    let expected = [
        ("a_silent_row", says("somelib", "`somelib.typed`")),
        ("columns", says("sqlalchemy", "`sqlalchemy.Column`")),
        ("in_a_thread", says("somelib", "`somelib.compute`")),
        ("per_item", says("somelib", "`somelib.compute`")),
        (
            "shows",
            says("jinja2", "`jinja2.Template.render` via `app.views.show`"),
        ),
        ("shows_twice", says("jinja2", "`jinja2.Template.render`")),
        ("zipped", says("gzip", "`gzip.compress`")),
    ]
    .map(|(f, says)| (f.to_owned(), says));
    assert_eq!(reports(&p), expected);

    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of = |function: &str| found.iter().find(|d| d["qualname"] == function).unwrap();
    let twice = of("shows_twice");
    assert_eq!(twice["target"], "core:unknown:jinja2");
    let sites = twice["unresolved_sites"].as_array().unwrap();
    let listed: Vec<(&str, &str)> = (sites.iter())
        .map(|s| (s["path"].as_str().unwrap(), s["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(
        listed,
        [
            ("app/core.py", "uncatalogued"),
            ("app/views.py", "uncatalogued")
        ]
    );
    let help = |function: &str| of(function)["help"].as_str().unwrap().to_owned();
    let row = "say what it does in `[[tool.heki.ecosystem]]` (`effects = []` for nothing)";
    assert_eq!(
        help("shows"),
        format!("{row}, or allow the library with `allow-calls = [\"jinja2.*\"]`")
    );
    // The library also does I/O, which that would allow as well.
    assert_eq!(help("columns"), row);

    configure(
        &p,
        "forbid = [\"unknown\"]\nmessage = \"ask the core team\"\nallow-calls = [\"jinja2.*\", \"somelib.*\", \"gzip.*\"]",
        UNKNOWN_ROWS,
    );
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let left: Vec<(&str, &str)> = (found.iter())
        .map(|d| (d["qualname"].as_str().unwrap(), d["help"].as_str().unwrap()))
        .collect();
    assert_eq!(
        left,
        [("columns", format!("ask the core team; {row}").as_str())]
    );
}

const PORTS: &str = r#"from abc import ABC, abstractmethod
from typing import Protocol


class Orders(Protocol):
    def get(self, key: int) -> str: ...


class Load(Protocol):
    def __call__(self, key: int) -> str: ...


class Clock(ABC):
    @abstractmethod
    def now(self) -> str: ...
"#;

const PORT_USERS: &str = r#"from collections.abc import Callable

from app.ports import Clock, Load, Orders


def total(orders: Orders, key: int) -> str:
    return orders.get(key).strip()


def loads(load: Load) -> str:
    return load(1).strip()


def stamp(clock: Clock) -> str:
    return clock.now().strip()


def with_callable(fetch: Callable[[int], str]) -> str:
    return fetch(1).strip()
"#;

/// A port nothing in the project implements: a call of it runs code heki does not see, unless
/// `allow-calls` names it.
#[test]
fn a_port_without_an_implementation_is_judged_by_its_name() {
    let p = project("lattice_ports", "forbid = [\"pure\"]", "", PORT_USERS);
    p.write("app/ports.py", PORTS);
    let unresolved = |call: &str| {
        format!(
            "reaches a call heki cannot resolve (`{call}`), so effect boundary `core` cannot tell what it does there"
        )
    };
    let clock = "reaches a method no project class implements (`app.ports.Clock.now`), so effect boundary `core` cannot tell what it does there";
    assert_eq!(
        reports(&p),
        [
            ("loads", unresolved("load")),
            ("stamp", clock.to_owned()),
            ("total", unresolved("get")),
            ("with_callable", unresolved("fetch")),
        ]
        .map(|(f, says)| (f.to_owned(), says))
    );
    configure(
        &p,
        "forbid = [\"pure\"]\nallow-calls = [\"app.ports.Orders.get\", \"app.ports.Load.__call__\", \"app.ports.Clock.now\"]",
        "",
    );
    let found = reports(&p);
    assert_eq!(
        pairs(&found),
        [("with_callable", unresolved("fetch").as_str())]
    );
    // The reports end where the project implements the class.
    p.write(
        "app/clocks.py",
        "from app.ports import Clock\n\n\nclass Fixed(Clock):\n    def now(self) -> str:\n        \
         return \"noon\"\n",
    );
    configure(&p, "forbid = [\"pure\"]", "");
    assert!(!reports(&p).iter().any(|(f, _)| f == "stamp"));
}

/// `pure` holds every other token and what heki cannot resolve. The boundary may leave the last
/// out, and an initializer builds its own object.
#[test]
fn pure_is_every_effect_a_caller_can_see() {
    let core = r#"import os
import random
import time

import httpx


class Order:
    def __init__(self, size: int) -> None:
        self.size = size
        self._link()

    def _link(self) -> None:
        self.next = None

    def grow(self) -> None:
        self.size += 1


def makes_a_client() -> object:
    return httpx.AsyncClient()


async def client_and_call(url: str) -> object:
    return await httpx.AsyncClient().get(url)


def configured() -> str | None:
    return os.getenv("A")


def now() -> float:
    return time.time()


def picks() -> float:
    return random.random()


def orders() -> list[Order]:
    made = [Order(1), Order(2)]
    made.reverse()
    return made


def unresolved(cb) -> object:
    return cb()
"#;
    let p = project("lattice_pure", "forbid = [\"pure\"]", "", core);
    let targets = |p: &Project| -> Vec<(String, String)> {
        let (_, stdout, _) = p.check(&["--output-format", "json"]);
        let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        (found.iter())
            .map(|d| {
                let text = |k: &str| d[k].as_str().unwrap().to_owned();
                (text("qualname"), text("target").replacen("core:", "", 1))
            })
            .collect()
    };
    let all = [
        ("Order._link", "mutates-params"),
        ("Order.grow", "mutates-params"),
        ("makes_a_client", "unpooled_client_alloc"),
        ("client_and_call", "net"),
        ("client_and_call", "unpooled_client_alloc"),
        ("configured", "reads-environment"),
        ("now", "nondeterminism"),
        ("picks", "nondeterminism"),
        ("unresolved", "unresolved-calls"),
    ];
    let own = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
        (rows.iter())
            .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
            .collect()
    };
    assert_eq!(targets(&p), own(&all));
    configure(&p, "forbid = [\"pure\"]\nunresolved = \"ignore\"", "");
    assert_eq!(targets(&p), own(&all[..8]));
    configure(
        &p,
        "forbid = [\"mutates-params\"]\nfresh-objects = \"report\"",
        "",
    );
    let found = targets(&p);
    let functions: Vec<&str> = found.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(functions, ["Order.__init__", "Order._link", "Order.grow"]);
}

/// Every change of one state is a site of its own: a scope reports the one made in it, and a
/// Ratchet baseline the second beside a recorded one.
#[test]
fn each_change_of_a_state_counts() {
    let core = r#"import sys

KEPT = []


def add(xs):
    xs.append(1)


class A:
    sys.path.append("a")


class B:
    sys.path.append("b")


def once():
    KEPT.append(1)


def handed():
    add(KEPT)
"#;
    let p = project("lattice_sites", "forbid = [\"global-state\"]", "", core);
    let configure = |scopes: &str| {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
                 [[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [{scopes}]\n\
                 forbid = [\"global-state\"]\n"
            ),
        );
    };
    for class in ["A", "B"] {
        configure(&format!("\"app.core.{class}\""));
        let found = reports(&p);
        assert_eq!(
            pairs(&found),
            [(class, "changes global state (`sys.path`)")],
            "{class}"
        );
    }
    configure("\"app.core.once\", \"app.core.handed\"");
    let check = |args: &[&str]| p.check(&[&["--baseline", "base.toml"], args].concat());
    let (code, stdout, stderr) = check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stdout, stderr) = check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let twice = |line: &str| core.replacen(line, &format!("{line}{line}"), 1);
    for (function, line) in [
        ("once", "    KEPT.append(1)\n"),
        ("add", "    xs.append(1)\n"),
    ] {
        p.write("app/core.py", &twice(line));
        let (code, stdout, stderr) = check(&[]);
        assert_eq!(code, 1, "{function}: {stdout}{stderr}");
    }
}
