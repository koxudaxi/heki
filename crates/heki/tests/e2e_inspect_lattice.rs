//! `heki inspect` and an effect boundary that forbids `pure` judge a function alike, end to end
//! through the real binary.

mod common;

use common::{Project, heki_command};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Stdio;

/// The modules of the project.
const SOURCES: &[(&str, &str)] = &[
    ("app/calls.py", CALLS),
    ("app/objects.py", OBJECTS),
    ("app/state.py", STATE),
    ("app/changes.py", CHANGES),
    ("app/ports.py", PORTS),
    ("app/uses.py", USES),
    ("app/infra.py", INFRA),
    ("app/files.py", FILES),
];

/// Calls of libraries, one kind in each function.
const CALLS: &str = r#"import asyncio
import os
import socket
import subprocess
import threading
import time
import urllib.request
from pathlib import Path

import aiofiles
import aiohttp
import aiosqlite
import asyncpg
import httpx
import requests
import somelib
import websockets
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import Session

COUNT = 0
CACHE: dict[str, int] = {}


class Settings:
    debug = False


async def httpx_get(url: str) -> int:
    async with httpx.AsyncClient() as client:
        r = await client.get(url)
    return r.status_code


async def httpx_param(client: httpx.AsyncClient, url: str) -> int:
    r = await client.get(url)
    return r.status_code


async def session_execute(session: AsyncSession) -> None:
    await session.execute("select 1")


async def session_commit(session: AsyncSession) -> None:
    await session.commit()


async def aiohttp_get(url: str) -> str:
    async with aiohttp.ClientSession() as s:
        async with s.get(url) as r:
            return await r.text()


async def asyncpg_fetch(dsn: str) -> list:
    conn = await asyncpg.connect(dsn)
    return await conn.fetch("select 1")


async def aiosqlite_q() -> None:
    async with aiosqlite.connect("x.db") as db:
        await db.execute("select 1")


async def aiofiles_read(p: str) -> str:
    async with aiofiles.open(p) as f:
        return await f.read()


async def ws(url: str) -> None:
    async with websockets.connect(url) as w:
        await w.send("x")


async def aio_open(host: str) -> None:
    reader, writer = await asyncio.open_connection(host, 80)
    writer.write(b"x")
    await writer.drain()


async def aio_subprocess() -> None:
    p = await asyncio.create_subprocess_exec("ls")
    await p.wait()


async def aio_task() -> None:
    asyncio.create_task(aio_subprocess())


async def aio_sleep() -> None:
    await asyncio.sleep(1)


async def to_thread(p: str) -> str:
    return await asyncio.to_thread(sync_open, p)


def raw_socket(host: str) -> None:
    s = socket.socket()
    s.connect((host, 80))
    s.sendall(b"x")


def sync_open(p: str) -> str:
    with open(p) as f:
        return f.read()


def path_read(p: Path) -> str:
    return p.read_text()


def sync_requests(url: str) -> None:
    requests.get(url)


def sync_urllib(url: str) -> bytes:
    return urllib.request.urlopen(url).read()


def sync_db(s: Session) -> None:
    s.execute("select 1")
    s.commit()


def sync_sub() -> None:
    subprocess.run(["ls"])


def popen() -> None:
    subprocess.Popen(["ls"])


def set_global() -> None:
    global COUNT
    COUNT += 1


def set_item(k: str) -> None:
    CACHE[k] = 1


def set_class_attr() -> None:
    Settings.debug = True


def set_foreign() -> None:
    socket.timeout_default = 3


def start_thread() -> None:
    threading.Thread(target=sync_sub).start()


def unknown_lib(x: int) -> int:
    return somelib.compute(x)


def unresolved(cb, x: int) -> int:
    return cb(x)


def getenv() -> str | None:
    return os.getenv("HOME")


def now() -> float:
    return time.time()


def printing() -> None:
    print("x")


def pure_add(a: int, b: int) -> int:
    return a + b


def makes_client() -> httpx.AsyncClient:
    return httpx.AsyncClient()
"#;

/// Objects under construction, and effects that callees reach.
const OBJECTS: &str = r#"import io
import logging
import os
from dataclasses import dataclass

logger = logging.getLogger(__name__)


class Order:
    def __init__(self, items: list[int]) -> None:
        self.items = items
        self._link()

    def _link(self) -> None:
        self.total = sum(self.items)

    def touch(self) -> None:
        self.total = 0


@dataclass
class Point:
    x: int

    def __post_init__(self) -> None:
        self.x = abs(self.x)


def make(items: list[int]) -> Order:
    return Order(items)


def make_point() -> Point:
    return Point(1)


def helper() -> str | None:
    return os.getenv("A")


def reads_env_below() -> str | None:
    return helper()


def log_it() -> None:
    logger.info("x")


def save(text: str, target) -> None:
    if isinstance(target, str):
        with open(target, "w") as f:
            f.write(text)
    else:
        target.write(text)


def render(text: str) -> str:
    out = io.StringIO()
    save(text, out)
    return out.getvalue()


def local_list(n: int) -> list[int]:
    xs = []
    for i in range(n):
        xs.append(i)
    return xs


def gen(n: int):
    yield open("x")


def calls_gen():
    return gen(1)


async def coro() -> None:
    open("x")


def makes_coro():
    return coro()
"#;

const STATE: &str = r#"class Settings:
    debug = False


settings = Settings()
REG: list[int] = []
NODES: list = []
COUNT = 0
"#;

/// Changes of state from before the call, and of objects the call makes.
const CHANGES: &str = r#"import os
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

const PORTS: &str = r#"from abc import ABC, abstractmethod
from typing import Protocol


class Orders(Protocol):
    def get(self, key: int) -> str: ...


class Clock(ABC):
    @abstractmethod
    def now(self) -> str: ...
"#;

/// Calls through ports no class implements.
const USES: &str = r#"from collections.abc import Callable

from app.ports import Clock, Orders


def total(orders: Orders, key: int) -> str:
    return orders.get(key).strip()


def stamp(clock: Clock) -> str:
    return clock.now().strip()


def with_callable(fetch: Callable[[int], str]) -> str:
    return fetch(1).strip()


def use() -> str:
    return with_callable(str)
"#;

const INFRA: &str = r#"import requests


async def load(url: str) -> object:
    return requests.get(url)
"#;

/// Library calls that do their work later.
const FILES: &str = r#"import logging
import os
import pathlib
import tarfile

from sqlalchemy.orm import Session

from app.infra import load


def walk(root: str) -> int:
    n = 0
    for _ in os.walk(root):
        n += 1
    return n


def globbed(p: pathlib.Path) -> list[pathlib.Path]:
    return [x for x in p.glob("*")]


def tar(name: str) -> object:
    return tarfile.open(name)


def handler(name: str) -> logging.Handler:
    return logging.FileHandler(name)


def begins(s: Session) -> None:
    with s.begin():
        pass


async def declared(url: str) -> object:
    return await load(url)
"#;

/// What `heki inspect` says of each function the pattern `names` selects.
fn inspected(p: &Project, names: &str) -> Vec<Value> {
    p.write("names.txt", names);
    let names = std::fs::File::open(p.dir.join("names.txt")).unwrap();
    let out = heki_command()
        .args(["inspect", "-", "--output-format", "json"])
        .current_dir(&p.dir)
        .stdin(Stdio::from(names))
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// The entries of `purity.because`, in order.
fn because(function: &Value) -> Vec<&str> {
    let because = function["purity"]["because"].as_array().unwrap();
    because.iter().map(text).collect()
}

/// One boundary for each function: `pure`, with the function as its only scope. The functions
/// nested in it are left out, as code its calls enter.
fn boundaries(functions: &[&str]) -> String {
    let mut config = String::from("[lint]\nselect = [\"EFF201\"]\n");
    for function in functions {
        let nested: Vec<String> = (functions.iter())
            .filter(|f| f.starts_with(&format!("{function}.<locals>.")))
            .map(|f| format!("\"{f}\""))
            .collect();
        let _ = write!(
            config,
            "\n[[effect-boundaries]]\nname = \"{function}\"\nscopes = [\"{function}\"]\n\
             exclude = [{}]\nforbid = [\"pure\"]\n",
            nested.join(", ")
        );
    }
    config
}

#[test]
fn inspect_agrees_with_a_pure_boundary() {
    let p = Project::new("inspect_agrees_with_a_pure_boundary");
    p.write("app/__init__.py", "");
    for (path, source) in SOURCES {
        p.write(path, source);
    }
    let functions = inspected(&p, "app.*\n");
    let names: Vec<&str> = (functions.iter())
        .map(|f| text(&f["function"]["fqn"]))
        .filter(|name| !name.ends_with(".<module>"))
        .collect();
    assert!(names.len() > 80, "{names:?}");
    p.write("heki.toml", &boundaries(&names));
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut targets: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for report in &reports {
        let (function, target) = text(&report["target"]).split_once(':').unwrap();
        targets.entry(function).or_default().push(target);
    }
    let mut verdicts: BTreeMap<&str, usize> = BTreeMap::new();
    for function in &functions {
        let name = text(&function["function"]["fqn"]);
        if name.ends_with(".<module>") {
            continue;
        }
        let mut reported = targets.remove(name).unwrap_or_default();
        reported.sort_unstable();
        let mut said = because(function);
        said.sort_unstable();
        let verdict = text(&function["purity"]["verdict"]);
        *verdicts.entry(verdict).or_default() += 1;
        if said == ["no-body"] {
            assert_eq!(verdict, "unknown", "{name}");
            continue;
        }
        assert_eq!(said, reported, "{name}");
        let unknown = |t: &&str| *t == "unresolved-calls" || t.starts_with("unknown:");
        let expected = match () {
            () if reported.is_empty() => "pure",
            () if reported.iter().all(unknown) => "unknown",
            () => "impure",
        };
        assert_eq!(verdict, expected, "{name}: {said:?}");
    }
    assert!(targets.is_empty(), "{targets:?}");
    assert!(verdicts.values().all(|n| *n > 2), "{verdicts:?}");
    assert_eq!(verdicts.len(), 3, "{verdicts:?}");
}
