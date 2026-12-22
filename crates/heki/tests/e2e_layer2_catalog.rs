//! The Layer 2 ecosystem catalog end to end, one library family per test: the synchronous APIs
//! reached from an `async def` (directly and through a helper) and the queries and clients
//! created in loops are reported; the async counterparts (awaited directly or not), clients
//! built outside loops, offloaded calls, and APIs that do no I/O are not. The libraries are not
//! installed: heki resolves imports by name.

mod common;

use common::Project;
use serde_json::Value;

/// The family-2 rules the catalog feeds (the opt-in ones are selected where a test needs them).
const RULES: &str = "EFF101,EFF102,EFF103,DATA101";

/// `(line, rule, qualname, target)` of every diagnostic of `heki check` on the one-file project
/// `rel` holding `source`.
fn check(name: &str, rel: &str, source: &str, rules: &str) -> Vec<(u64, String, String, String)> {
    let p = Project::new(name);
    p.write(rel, source);
    check_in(&p, rel, rules)
}

/// [`check`] of the project `p`, whose diagnostics are all in the file `rel`.
fn check_in(p: &Project, rel: &str, rules: &str) -> Vec<(u64, String, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            assert_eq!(d["path"], rel, "{d:#}");
            (
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// [`check`] of `source` at `rel` with the `[tool.heki]` table `config` in `pyproject.toml`.
fn check_configured(
    name: &str,
    config: &str,
    rel: &str,
    source: &str,
    rules: &str,
) -> Vec<(u64, String, String, String)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{config}"),
    );
    p.write(rel, source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(line: u64, rule: &str, qualname: &str, target: &str) -> (u64, String, String, String) {
    (line, rule.into(), qualname.into(), target.into())
}

const HTTP: &str = r#"import asyncio

import aiohttp
import httpx
import requests
import urllib3

http = urllib3.PoolManager()


def download(url):
    return requests.get(url)


def fetch(url):
    return httpx.get(url)


async def tp_requests(url):
    download(url)
    with requests.Session() as session:
        session.options(url)


async def tp_httpx(url):
    fetch(url)
    with httpx.Client() as client:
        client.head(url)
    with httpx.stream("GET", url) as response:
        response.read()


async def tp_urllib3(url):
    http.request("GET", url)
    urllib3.request("GET", url)
    urllib3.HTTPConnectionPool("example.com").urlopen("GET", "/")


def tp_clients_in_loops(urls):
    for u in urls:
        requests.session().get(u)
        httpx.Client().get(u)
        urllib3.PoolManager().request("GET", u)


async def tp_async_clients_in_loops(urls):
    for u in urls:
        async with httpx.AsyncClient() as client:
            await client.get(u)
        async with aiohttp.ClientSession() as session:
            await session.get(u)
        async with aiohttp.request("GET", u) as resp:
            await resp.text()


async def tn_httpx_async(url, urls):
    async with httpx.AsyncClient() as client:
        await client.get(url)
        await client.head(url)
        await asyncio.wait_for(client.post(url), 5)
        await asyncio.gather(*[client.get(u) for u in urls])
        async with client.stream("GET", url) as response:
            await response.aread()
        for u in urls:
            await client.get(u)


async def tn_aiohttp(url):
    async with aiohttp.ClientSession() as session:
        async with session.get(url) as resp:
            await resp.text()
        async with session.ws_connect(url) as ws:
            await ws.receive()
        await session.post(url)


def tn_clients_reused(urls):
    with requests.Session() as session, httpx.Client() as client:
        for u in urls:
            session.get(u)
            client.get(u)
"#;

#[test]
fn http_clients_block_only_through_their_sync_apis() {
    assert_eq!(
        check("catalog_http", "app/http.py", HTTP, RULES),
        vec![
            d(20, "EFF101", "tp_requests", "requests.get"),
            d(22, "EFF101", "tp_requests", "requests.Session.options"),
            d(26, "EFF101", "tp_httpx", "httpx.get"),
            d(28, "EFF101", "tp_httpx", "httpx.Client.head"),
            d(29, "EFF101", "tp_httpx", "httpx.stream"),
            d(34, "EFF101", "tp_urllib3", "urllib3.PoolManager.request"),
            d(35, "EFF101", "tp_urllib3", "urllib3.request"),
            d(
                36,
                "EFF101",
                "tp_urllib3",
                "urllib3.HTTPConnectionPool.urlopen"
            ),
            d(41, "EFF102", "tp_clients_in_loops", "requests.session"),
            d(42, "EFF102", "tp_clients_in_loops", "httpx.Client"),
            d(43, "EFF102", "tp_clients_in_loops", "urllib3.PoolManager"),
            d(
                48,
                "EFF102",
                "tp_async_clients_in_loops",
                "httpx.AsyncClient"
            ),
            d(
                50,
                "EFF102",
                "tp_async_clients_in_loops",
                "aiohttp.ClientSession"
            ),
            d(52, "EFF102", "tp_async_clients_in_loops", "aiohttp.request"),
        ]
    );
}

const HTTPX_TRANSPORTS: &str = r#"import httpx
import openai

from app.clients import MOCKED


def handler(request):
    return httpx.Response(200)


class Local(httpx.BaseTransport):
    def handle_request(self, request):
        return httpx.Response(200)


async def default_transport(u):
    client = httpx.Client()
    client.get(u)


async def http_transport(u):
    httpx.Client(transport=httpx.HTTPTransport(retries=2)).get(u)


async def mock(u):
    client = httpx.Client(transport=httpx.MockTransport(handler))
    client.get(u)
    with client.stream("GET", u) as r:
        r.read()


async def wsgi(u, app):
    with httpx.Client(transport=httpx.WSGITransport(app=app)) as client:
        client.post(u)


async def asgi(u, app):
    httpx.Client(transport=httpx.ASGITransport(app=app)).get(u)


async def custom(u):
    httpx.Client(transport=Local()).get(u)


async def branch(u, test):
    t = httpx.MockTransport(handler) if test else httpx.HTTPTransport()
    httpx.Client(transport=t).get(u)


async def param(u, t):
    httpx.Client(transport=t).get(u)


async def mounted(u):
    httpx.Client(mounts={"all://": httpx.MockTransport(handler)}).get(u)


async def mounted_with_transport(u):
    httpx.Client(transport=httpx.MockTransport(handler), mounts={"all://x": httpx.HTTPTransport()}).get(u)


async def proxied(u):
    httpx.Client(transport=httpx.MockTransport(handler), proxy="http://127.0.0.1:8080").get(u)


async def proxy_unknown(u, p):
    httpx.Client(transport=httpx.MockTransport(handler), proxy=p).get(u)



async def reassigned(u):
    client = httpx.Client(transport=httpx.MockTransport(handler))
    client = httpx.Client()
    client.get(u)


async def annotated(client: httpx.Client, u):
    client.get(u)


def fetch(client: httpx.Client, u):
    return client.get(u)


async def through_helper_default(u):
    fetch(httpx.Client(), u)


async def through_helper_mock(u):
    fetch(httpx.Client(transport=httpx.MockTransport(handler)), u)


async def imported(u):
    MOCKED.get(u)


class Api:
    def __init__(self):
        self.client = httpx.Client(transport=httpx.MockTransport(handler))

    async def call(self, u):
        self.client.get(u)


def shared_local(items):
    for _ in items:
        openai.OpenAI(http_client=httpx.Client(transport=httpx.MockTransport(handler)))


def shared_other(items, t):
    for _ in items:
        openai.OpenAI(http_client=httpx.Client(transport=t))
"#;

const HTTPX_SHARED_CLIENT: &str = r#"import httpx


def handler(request):
    return httpx.Response(200)


MOCKED = httpx.Client(transport=httpx.MockTransport(handler))
"#;

/// A request through an `httpx.Client` waits on the network for certain only through the default
/// transport: a client built with a WSGI, ASGI or mock transport hands it to the process, and
/// a `proxy` string takes the requests from a local transport (HTTPX builds a proxy transport for it), one that heki cannot read is heuristic, and
/// one built with a transport heki cannot tell (a project class, a parameter, a join, `mounts`)
/// may, so its requests support heuristic reports only. The client keeps its transport through
/// `with`, `self`, a helper's parameter and an imported module variable, a client built anew
/// replaces it, and either kind is still the `http_client` an SDK client shares; a constructor
/// in a loop is reported whatever its transport.
#[test]
fn httpx_requests_wait_for_certain_through_the_default_transport_only() {
    let p = Project::new("catalog_httpx_transports");
    p.write("app/__init__.py", "");
    p.write("app/clients.py", HTTPX_SHARED_CLIENT);
    p.write("app/http.py", HTTPX_TRANSPORTS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101,EFF102"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<_> = diags
        .iter()
        .map(|x| {
            assert_eq!(x["path"], "app/http.py", "{x:#}");
            d(
                x["line"].as_u64().unwrap(),
                common::tiered_code(x),
                x["qualname"].as_str().unwrap(),
                x["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            d(18, "EFF101", "default_transport", "httpx.Client.get"),
            d(22, "EFF101", "http_transport", "httpx.Client.get"),
            d(42, "EFF101 [heuristic]", "custom", "httpx.Client.get"),
            d(47, "EFF101 [heuristic]", "branch", "httpx.Client.get"),
            d(51, "EFF101 [heuristic]", "param", "httpx.Client.get"),
            d(55, "EFF101 [heuristic]", "mounted", "httpx.Client.get"),
            d(
                59,
                "EFF101 [heuristic]",
                "mounted_with_transport",
                "httpx.Client.get"
            ),
            d(63, "EFF101", "proxied", "httpx.Client.get"),
            d(
                67,
                "EFF101 [heuristic]",
                "proxy_unknown",
                "httpx.Client.get"
            ),
            d(74, "EFF101", "reassigned", "httpx.Client.get"),
            d(78, "EFF101", "annotated", "httpx.Client.get"),
            d(86, "EFF101", "through_helper_default", "httpx.Client.get"),
            d(107, "EFF102", "shared_local", "httpx.Client"),
            d(112, "EFF102", "shared_other", "httpx.Client"),
        ]
    );
}

const OFFLOAD: &str = r#"import asyncio
import functools

import anyio
import anyio.to_process
import anyio.to_thread
import fastapi.concurrency
import requests
import trio
from starlette.concurrency import run_in_threadpool


def fetch(url):
    return requests.get(url)


async def tn_offloaded(url):
    loop = asyncio.get_running_loop()
    await asyncio.to_thread(fetch, url)
    await asyncio.to_thread(requests.get, url)
    await loop.run_in_executor(None, fetch, url)
    await loop.run_in_executor(None, functools.partial(fetch, url))
    await anyio.to_thread.run_sync(fetch, url)
    await anyio.to_process.run_sync(fetch, url)
    await run_in_threadpool(fetch, url)
    await fastapi.concurrency.run_in_threadpool(fetch, url)
    await trio.to_thread.run_sync(fetch, url)


async def in_thread(fn, *args):
    return await anyio.to_thread.run_sync(fn, *args)


async def tn_through_a_wrapper(url):
    return await in_thread(fetch, url)


async def tp_not_offloaded(url):
    return fetch(url)
"#;

#[test]
fn offload_wrappers_run_the_callable_off_the_event_loop() {
    assert_eq!(
        check("catalog_offload", "app/offload.py", OFFLOAD, RULES),
        // Every offload API (and a project wrapper around one) takes the callable off the
        // loop: only the direct call is reported.
        vec![d(39, "EFF101", "tp_not_offloaded", "requests.get")]
    );
}

const SQLALCHEMY: &str = r#"import asyncio

import requests
import sqlalchemy
from sqlalchemy import create_engine, select, text
from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker, create_async_engine
from sqlalchemy.orm import Session, sessionmaker
from sqlmodel import Session as ModelSession
from sqlmodel import create_engine as create_model_engine

engine = create_engine("postgresql://db")
SessionLocal = sessionmaker(bind=engine)
async_engine = create_async_engine("postgresql+asyncpg://db")
AsyncSessionLocal = async_sessionmaker(async_engine, expire_on_commit=False)
LegacyAsyncSession = sessionmaker(async_engine, class_=AsyncSession)


def load(session: Session, model):
    return session.scalars(select(model)).all()


async def tn_engines_connect_lazily(url):
    sqlalchemy.create_engine(url)
    create_async_engine(url)
    create_model_engine(url)


async def tp_engine(stmt):
    with engine.connect() as conn:
        conn.execute(stmt)
    with engine.begin() as conn:
        conn.exec_driver_sql("SELECT 1")


async def tp_session(session: Session, model):
    load(session, model)
    with ModelSession(engine) as model_session:
        model_session.exec(select(model))


def tp_queries_in_loops(session: Session, model, ids):
    for i in ids:
        session.get(model, i)
        session.refresh(i)


async def tn_async_session(model, stmt):
    async with AsyncSessionLocal() as session:
        await session.execute(stmt)
        await session.get(model, 1)
        await asyncio.wait_for(session.scalars(stmt), 5)
        await session.commit()
    async with AsyncSessionLocal.begin() as session:
        await session.execute(stmt)
    async with async_engine.connect() as conn:
        await conn.execute(stmt)
        async with conn.stream(stmt) as result:
            await result.fetchall()
    async with async_engine.begin() as conn:
        await conn.execute(stmt)
    await AsyncSession(async_engine).refresh(model)


async def tn_sessionmaker_with_async_class(stmt):
    # `sessionmaker()` sessions stay untyped: `class_=AsyncSession` makes them async.
    async with LegacyAsyncSession() as session:
        await asyncio.wait_for(session.execute(stmt), 5)


async def tp_async_queries_and_engines_in_loops(model, ids, urls):
    async with AsyncSessionLocal() as session:
        for i in ids:
            await session.get(model, i)
    async with async_engine.connect() as conn:
        for i in ids:
            await conn.execute(text("SELECT 1"), {"i": i})
    for u in urls:
        create_async_engine(u)


def tp_transactions_held_across_io(url):
    with SessionLocal.begin() as session:
        requests.post(url)
    with engine.begin() as conn:
        requests.post(url)


async def tp_savepoints(conn: sqlalchemy.engine.Connection, session: Session, model):
    with conn.begin_nested():
        pass
    with session.begin_nested():
        session.add(model)


async def tn_begin_sends_nothing(session: Session):
    with session.begin():
        pass
"#;

#[test]
fn sqlalchemy_sync_apis_block_and_async_ones_only_count_queries() {
    assert_eq!(
        check("catalog_sqlalchemy", "app/db.py", SQLALCHEMY, RULES),
        vec![
            // `Engine.connect()` / `begin()` connect; `begin()` types its connection.
            d(
                29,
                "EFF101 [heuristic]",
                "tp_engine",
                "sqlalchemy.engine.Engine.connect"
            ),
            d(
                30,
                "EFF101",
                "tp_engine",
                "sqlalchemy.engine.Connection.execute"
            ),
            d(
                31,
                "EFF101 [heuristic]",
                "tp_engine",
                "sqlalchemy.engine.Engine.begin"
            ),
            d(
                32,
                "EFF101",
                "tp_engine",
                "sqlalchemy.engine.Connection.exec_driver_sql"
            ),
            // Through a helper, and a SQLModel session.
            d(36, "EFF101", "tp_session", "sqlalchemy.orm.Session.scalars"),
            d(38, "EFF101", "tp_session", "sqlmodel.Session.exec"),
            d(
                43,
                "EFF103 [heuristic]",
                "tp_queries_in_loops",
                "sqlalchemy.orm.Session.get"
            ),
            d(
                44,
                "EFF103",
                "tp_queries_in_loops",
                "sqlalchemy.orm.Session.refresh"
            ),
            // Awaited async queries still count in loops, and so do new engines.
            d(
                73,
                "EFF103 [heuristic]",
                "tp_async_queries_and_engines_in_loops",
                "sqlalchemy.ext.asyncio.AsyncSession.get"
            ),
            d(
                76,
                "EFF103",
                "tp_async_queries_and_engines_in_loops",
                "sqlalchemy.ext.asyncio.AsyncConnection.execute"
            ),
            d(
                78,
                "EFF102",
                "tp_async_queries_and_engines_in_loops",
                "sqlalchemy.ext.asyncio.create_async_engine"
            ),
            // `SAVEPOINT` is sent at the call; the session flushes its pending changes first.
            d(
                89,
                "EFF101",
                "tp_savepoints",
                "sqlalchemy.engine.Connection.begin_nested"
            ),
            d(
                91,
                "EFF101",
                "tp_savepoints",
                "sqlalchemy.orm.Session.begin_nested"
            ),
        ]
    );
    // `EFF106` (opt-in): a sync transaction from `sessionmaker.begin()` / `Engine.begin()`.
    assert_eq!(
        check("catalog_sqlalchemy_tx", "app/db.py", SQLALCHEMY, "EFF106"),
        vec![
            d(
                83,
                "EFF106",
                "tp_transactions_held_across_io",
                "sqlalchemy.orm.sessionmaker.begin->requests.post"
            ),
            d(
                85,
                "EFF106",
                "tp_transactions_held_across_io",
                "sqlalchemy.engine.Engine.begin->requests.post"
            ),
        ]
    );
}

const DRIVERS: &str = r#"import asyncio
import sqlite3

import psycopg
import psycopg2
import pymysql
from psycopg_pool import AsyncConnectionPool, ConnectionPool

pool = ConnectionPool("dbname=app")
async_pool = AsyncConnectionPool("dbname=app")


def run(conn: psycopg.Connection, sql):
    conn.execute(sql)


def count(conn: sqlite3.Connection):
    return conn.execute("SELECT count(*) FROM t").fetchone()


async def tp_psycopg(dsn, conn: psycopg.Connection):
    run(conn, "SELECT 1")
    with psycopg.connect(dsn) as fresh:
        cur = fresh.cursor()
        cur.executemany("INSERT INTO t VALUES (%s)", [(1,)])
        fresh.commit()
    with pool.connection() as pooled:
        pooled.execute("SELECT 1")


async def tp_psycopg2_and_pymysql(dsn):
    pg = psycopg2.connect(dsn)
    pg.cursor().execute("SELECT 1")
    my = pymysql.connect(host="db")
    with my.cursor() as cur:
        cur.execute("SELECT 1")
    my.commit()


async def tp_sqlite(path, conn: sqlite3.Connection):
    count(conn)
    cur = sqlite3.connect("app.db").execute("SELECT 1")
    cur.fetchall()


def tp_queries_in_loops(conn: psycopg.Connection, my: pymysql.connections.Connection, lite: sqlite3.Connection, ids):
    cur = conn.cursor()
    with my.cursor() as my_cur:
        for i in ids:
            cur.execute("SELECT * FROM t WHERE id = %s", (i,))
            my_cur.execute("SELECT * FROM t WHERE id = %s", (i,))
            lite.execute("SELECT * FROM t WHERE id = ?", (i,)).fetchone()


def tn_fetch_loops(cur: sqlite3.Cursor):
    cur.execute("SELECT * FROM t")
    while True:
        row = cur.fetchone()
        if row is None:
            break


async def tn_client_side_rows(conn: psycopg.Connection):
    cur = conn.cursor()
    await asyncio.to_thread(cur.execute, "SELECT 1")
    return cur.fetchall()


async def tn_async_psycopg(dsn):
    async with await psycopg.AsyncConnection.connect(dsn) as conn:
        await conn.execute("SELECT 1")
        cur = conn.cursor()
        await cur.execute("SELECT 2")
        await cur.fetchall()
        async with conn.transaction():
            await conn.execute("SELECT 3")
    async with async_pool.connection() as pooled:
        await pooled.execute("SELECT 4")


async def tp_async_queries_and_connections_in_loops(dsn, ids):
    conn = await psycopg.AsyncConnection.connect(dsn)
    for i in ids:
        await conn.execute("SELECT * FROM t WHERE id = %s", (i,))
    for d in ids:
        await psycopg.AsyncConnection.connect(d)


def tp_pools_in_loops(dsns):
    for dsn in dsns:
        with ConnectionPool(dsn) as per_dsn:
            per_dsn.check()


async def tp_async_pools_in_loops(dsns):
    for dsn in dsns:
        async with AsyncConnectionPool(dsn) as per_dsn:
            await per_dsn.check()


def tp_cursors_from_execute_in_loops(conn: psycopg.Connection, ids):
    cur = conn.execute("SELECT 1")
    for i in ids:
        cur.execute("SELECT %s", (i,))
        cur.execute("SELECT %s", (i,)).execute("SELECT 2")


async def tp_async_cursors_from_execute_in_loops(conn: psycopg.AsyncConnection, ids):
    cur = await conn.execute("SELECT 1")
    for i in ids:
        await cur.execute("SELECT %s", (i,))


async def tp_named_cursors_fetch_from_the_server(conn: psycopg.Connection, name):
    with conn.cursor("export") as cur:
        cur.execute("SELECT 1")
    named = conn.cursor(name="export")
    named.fetchall()
    for row in named:
        pass
    conn.cursor(name).fetchall()


async def tn_async_named_cursors(conn: psycopg.AsyncConnection):
    cur = conn.cursor(name="export")
    await cur.execute("SELECT 1")
    await cur.fetchall()
"#;

#[test]
fn dbapi_drivers_block_on_connect_and_statements_but_not_on_row_reads() {
    assert_eq!(
        check("catalog_drivers", "app/sql.py", DRIVERS, RULES),
        vec![
            // psycopg: through a helper, the connection, its statements, and a pool.
            d(22, "EFF101", "tp_psycopg", "psycopg.Connection.execute"),
            d(23, "EFF101", "tp_psycopg", "psycopg.connect"),
            d(25, "EFF101", "tp_psycopg", "psycopg.Cursor.executemany"),
            d(
                26,
                "EFF101 [heuristic]",
                "tp_psycopg",
                "psycopg.Connection.commit"
            ),
            d(
                27,
                "EFF101 [heuristic]",
                "tp_psycopg",
                "psycopg_pool.ConnectionPool.connection"
            ),
            d(28, "EFF101", "tp_psycopg", "psycopg.Connection.execute"),
            d(32, "EFF101", "tp_psycopg2_and_pymysql", "psycopg2.connect"),
            d(
                33,
                "EFF101",
                "tp_psycopg2_and_pymysql",
                "psycopg2.extensions.cursor.execute"
            ),
            d(34, "EFF101", "tp_psycopg2_and_pymysql", "pymysql.connect"),
            d(
                36,
                "EFF101",
                "tp_psycopg2_and_pymysql",
                "pymysql.cursors.Cursor.execute"
            ),
            d(
                37,
                "EFF101",
                "tp_psycopg2_and_pymysql",
                "pymysql.connections.Connection.commit"
            ),
            // sqlite3 reads the database file when it steps a statement (`fetch*`).
            d(
                41,
                "EFF101 [heuristic]",
                "tp_sqlite",
                "sqlite3.Cursor.fetchone"
            ),
            d(42, "EFF101", "tp_sqlite", "sqlite3.Connection.execute"),
            d(42, "EFF101", "tp_sqlite", "sqlite3.connect"),
            d(43, "EFF101", "tp_sqlite", "sqlite3.Cursor.fetchall"),
            // One query per iteration; the `fetchone()` of the executed statement is not one.
            d(
                50,
                "EFF103",
                "tp_queries_in_loops",
                "psycopg.Cursor.execute"
            ),
            d(
                51,
                "EFF103",
                "tp_queries_in_loops",
                "pymysql.cursors.Cursor.execute"
            ),
            d(
                52,
                "EFF103",
                "tp_queries_in_loops",
                "sqlite3.Connection.execute"
            ),
            d(
                84,
                "EFF103",
                "tp_async_queries_and_connections_in_loops",
                "psycopg.AsyncConnection.execute"
            ),
            d(
                86,
                "EFF102",
                "tp_async_queries_and_connections_in_loops",
                "psycopg.AsyncConnection.connect"
            ),
            // A pool per iteration (the module-level pools are built once).
            d(
                91,
                "EFF102",
                "tp_pools_in_loops",
                "psycopg_pool.ConnectionPool"
            ),
            d(
                97,
                "EFF102",
                "tp_async_pools_in_loops",
                "psycopg_pool.AsyncConnectionPool"
            ),
            // `execute()` returns the cursor holding the result.
            d(
                104,
                "EFF103",
                "tp_cursors_from_execute_in_loops",
                "psycopg.Cursor.execute"
            ),
            // Both statements of the chain.
            d(
                105,
                "EFF103",
                "tp_cursors_from_execute_in_loops",
                "psycopg.Cursor.execute"
            ),
            d(
                105,
                "EFF103",
                "tp_cursors_from_execute_in_loops",
                "psycopg.Cursor.execute"
            ),
            d(
                111,
                "EFF103",
                "tp_async_cursors_from_execute_in_loops",
                "psycopg.AsyncCursor.execute"
            ),
            // A named cursor is a server-side one: its fetches block, an unknown name does
            // not make one.
            d(
                116,
                "EFF101",
                "tp_named_cursors_fetch_from_the_server",
                "psycopg.ServerCursor.execute"
            ),
            d(
                118,
                "EFF101",
                "tp_named_cursors_fetch_from_the_server",
                "psycopg.ServerCursor.fetchall"
            ),
            d(
                119,
                "EFF101 [heuristic]",
                "tp_named_cursors_fetch_from_the_server",
                "psycopg.ServerCursor.__iter__"
            ),
        ]
    );
}

const KEY_VALUE: &str = r#"import asyncio

import pymongo
import redis
import redis.asyncio as aioredis
from pymongo import AsyncMongoClient, MongoClient
from pymongo.collection import Collection


def cached(r: redis.Redis, key):
    return r.get(key)


def lookup(coll: Collection, key):
    return coll.find_one({"_id": key})


def build(r: redis.Redis):
    return r.pipeline()


async def tn_clients_connect_lazily(url):
    r = redis.Redis()
    redis.from_url(url)
    MongoClient(url)
    pipe = build(r)
    await asyncio.to_thread(r.get, "k")
    await asyncio.to_thread(pipe.execute)


async def tp_redis(r: redis.Redis, url):
    cached(r, "k")
    redis.from_url(url).set("k", 1)
    pipe = r.pipeline()
    pipe.set("a", 1)
    pipe.execute()


async def tp_mongo(coll: Collection, url):
    lookup(coll, 1)
    users = MongoClient(url).get_database("app").get_collection("users")
    users.insert_many([{"a": 1}])
    pymongo.MongoClient(url).get_default_database().get_collection("x").count_documents({})


def tp_queries_and_clients_in_loops(r: redis.Redis, coll: Collection, keys, urls):
    for k in keys:
        r.hgetall(k)
        coll.update_many({"_id": k}, {"$set": {"a": 1}})
    for u in urls:
        redis.Redis.from_url(u)
        MongoClient(u)


async def tn_async_clients(url):
    r = aioredis.from_url(url)
    await r.get("k")
    await asyncio.gather(r.get("a"), r.get("b"))
    async with r.pipeline() as pipe:
        pipe.set("a", 1)
        await pipe.execute()
    await aioredis.Redis.from_url(url).publish("c", "m")
    coll = AsyncMongoClient(url).get_database("app").get_collection("users")
    await coll.find_one({})
    await asyncio.wait_for(coll.insert_one({}), 5)
    async for doc in coll.find({}):
        pass


async def tp_async_queries_and_clients_in_loops(url, keys):
    r = aioredis.Redis.from_url(url)
    coll = AsyncMongoClient(url).get_database("app").get_collection("users")
    for k in keys:
        await r.get(k)
        await coll.find_one({"_id": k})
        aioredis.Redis()


def tn_scan_cursor_loop(r: redis.Redis):
    # `SCAN` is iterated with its cursor by design: no N+1 query.
    cursor = 0
    while True:
        cursor, keys = r.scan(cursor)
        if cursor == 0:
            break


async def tp_scan_blocks(r: redis.Redis):
    return r.scan(0)


async def tp_pipeline_chains(r: redis.Redis):
    r.pipeline().set("k", "v").incr("n").execute()


async def tp_watching_pipeline(r: redis.Redis):
    with r.pipeline() as pipe:
        pipe.watch("k")
        pipe.multi()
        pipe.set("k", "v")
        pipe.execute()


async def tn_async_pipelines(r: aioredis.Redis):
    await r.pipeline().set("k", "v").execute()
    async with r.pipeline() as pipe:
        await pipe.watch("k")
        pipe.multi()
        pipe.set("k", "v")
        await pipe.execute()
"#;

#[test]
fn redis_and_pymongo_block_on_commands_not_on_clients_or_pipelines() {
    assert_eq!(
        check("catalog_kv", "app/kv.py", KEY_VALUE, RULES),
        vec![
            d(32, "EFF101", "tp_redis", "redis.Redis.get"),
            d(33, "EFF101", "tp_redis", "redis.Redis.set"),
            // The pipeline sends its buffered commands in `execute()` only.
            d(36, "EFF101", "tp_redis", "redis.client.Pipeline.execute"),
            d(
                40,
                "EFF101",
                "tp_mongo",
                "pymongo.collection.Collection.find_one"
            ),
            // `MongoClient` -> `Database` -> `Collection` factories.
            d(
                42,
                "EFF101",
                "tp_mongo",
                "pymongo.collection.Collection.insert_many"
            ),
            d(
                43,
                "EFF101",
                "tp_mongo",
                "pymongo.collection.Collection.count_documents"
            ),
            d(
                48,
                "EFF103",
                "tp_queries_and_clients_in_loops",
                "redis.Redis.hgetall"
            ),
            d(
                49,
                "EFF103",
                "tp_queries_and_clients_in_loops",
                "pymongo.collection.Collection.update_many"
            ),
            d(
                51,
                "EFF102",
                "tp_queries_and_clients_in_loops",
                "redis.Redis.from_url"
            ),
            d(
                52,
                "EFF102",
                "tp_queries_and_clients_in_loops",
                "pymongo.MongoClient"
            ),
            d(
                74,
                "EFF103",
                "tp_async_queries_and_clients_in_loops",
                "redis.asyncio.Redis.get"
            ),
            d(
                75,
                "EFF103",
                "tp_async_queries_and_clients_in_loops",
                "pymongo.asynchronous.collection.AsyncCollection.find_one"
            ),
            d(
                76,
                "EFF102",
                "tp_async_queries_and_clients_in_loops",
                "redis.asyncio.Redis"
            ),
            // `SCAN` blocks, though its cursor loop is no N+1 query.
            d(89, "EFF101", "tp_scan_blocks", "redis.Redis.scan"),
            // Buffered commands return the pipeline; `WATCH` is sent at once.
            d(
                93,
                "EFF101",
                "tp_pipeline_chains",
                "redis.client.Pipeline.execute"
            ),
            d(
                98,
                "EFF101",
                "tp_watching_pipeline",
                "redis.client.Pipeline.watch"
            ),
            d(
                101,
                "EFF101",
                "tp_watching_pipeline",
                "redis.client.Pipeline.execute"
            ),
        ]
    );
}

const CLOUD_AND_DJANGO: &str = r#"import asyncio

import boto3
from django.db import connection
from django.db.models.query import QuerySet


def read(key):
    return boto3.client("s3").get_object(Bucket="b", Key=key)


def raw(sql):
    with connection.cursor() as cursor:
        cursor.execute(sql)


async def tp_boto3(key):
    read(key)
    boto3.Session().client("sqs").send_message(QueueUrl="q", MessageBody="m")
    boto3.resource("dynamodb").Table("t").get_item(Key={"id": key})
    boto3.resource("s3").Bucket("b").upload_file("f", key)


async def tn_boto3_local_and_offloaded(key):
    s3 = boto3.client("s3")
    s3.generate_presigned_url("get_object", Params={"Bucket": "b", "Key": key})
    await asyncio.to_thread(s3.get_object, Bucket="b", Key=key)


def tp_boto3_in_loops(keys):
    table = boto3.resource("dynamodb").Table("t")
    s3 = boto3.client("s3")
    for k in keys:
        boto3.client("s3")
        table.get_item(Key={"id": k})
        s3.get_object(Bucket="b", Key=k)


async def tp_django(qs: QuerySet, sql):
    raw(sql)
    qs.filter(active=True).first()


def tp_django_in_loops(qs: QuerySet, sql, ids):
    with connection.cursor() as cursor:
        for i in ids:
            cursor.execute(sql, [i])
            qs.get(pk=i)


async def tn_django_lazy_querysets(qs: QuerySet, ids):
    async for obj in qs.filter(active=True):
        pass
    await qs.all().afirst()
    await qs.exclude(active=False).order_by("pk").acount()
    for i in ids:
        qs.filter(pk=i)


async def tp_django_async_queries_in_loops(qs: QuerySet, ids):
    for i in ids:
        await qs.aget(pk=i)


def tn_dynamodb_pagination(name):
    # `query` / `scan` page through results with `LastEvaluatedKey` by design.
    table = boto3.resource("dynamodb").Table(name)
    client = boto3.client("dynamodb")
    start = None
    while True:
        page = table.query(ExclusiveStartKey=start)
        client.scan(TableName=name, ExclusiveStartKey=start)
        start = page.get("LastEvaluatedKey")
        if not start:
            break


def tp_sessions_in_loops(profiles):
    for name in profiles:
        # A session only reads configuration; its clients are what is allocated.
        print(boto3.Session(profile_name=name).region_name)
        boto3.Session(profile_name=name).client("s3")
"#;

#[test]
fn boto3_and_django_block_on_their_calls_and_lazy_querysets_do_not() {
    assert_eq!(
        check("catalog_cloud", "app/cloud.py", CLOUD_AND_DJANGO, RULES),
        vec![
            d(18, "EFF101", "tp_boto3", "boto3.client.get_object"),
            d(19, "EFF101", "tp_boto3", "boto3.client.send_message"),
            d(20, "EFF101", "tp_boto3", "boto3.resource.Table.get_item"),
            d(
                21,
                "EFF101",
                "tp_boto3",
                "boto3.resource.Bucket.upload_file"
            ),
            d(34, "EFF102", "tp_boto3_in_loops", "boto3.client"),
            // A DynamoDB read per item; an S3 download per key is no database query.
            d(
                35,
                "EFF103",
                "tp_boto3_in_loops",
                "boto3.resource.Table.get_item"
            ),
            d(
                40,
                "EFF101",
                "tp_django",
                "django.db.backends.utils.CursorWrapper.execute"
            ),
            // Reported at the call that runs the query, not at the lazy `filter()`.
            d(
                41,
                "EFF101 [heuristic]",
                "tp_django",
                "django.db.models.query.QuerySet.first"
            ),
            d(
                47,
                "EFF103",
                "tp_django_in_loops",
                "django.db.backends.utils.CursorWrapper.execute"
            ),
            d(
                48,
                "EFF103",
                "tp_django_in_loops",
                "django.db.models.query.QuerySet.get"
            ),
            d(
                62,
                "EFF103",
                "tp_django_async_queries_in_loops",
                "django.db.models.query.QuerySet.aget"
            ),
            d(82, "EFF102", "tp_sessions_in_loops", "boto3.Session.client"),
        ]
    );
}

const BULK: &str = r#"from django.db.models.query import QuerySet
from pymongo.asynchronous.collection import AsyncCollection
from pymongo.collection import Collection


def tn_bulk_apis_per_batch(qs: QuerySet, coll: Collection, batches):
    for batch in batches:
        qs.bulk_create(batch)
        qs.in_bulk(batch)
        coll.insert_many(batch)
        coll.bulk_write(batch)


async def tn_async_bulk_apis_per_batch(qs: QuerySet, coll: AsyncCollection, batches):
    for batch in batches:
        await qs.abulk_create(batch)
        await qs.ain_bulk(batch)
        await coll.insert_many(batch)
        await coll.bulk_write(batch)


async def tp_bulk_apis_block(qs: QuerySet, coll: Collection, rows):
    qs.bulk_create(rows)
    coll.insert_many(rows)
"#;

/// The bulk APIs send many rows in one statement: a loop over batches is no N+1, but the
/// synchronous ones still block.
#[test]
fn bulk_apis_per_batch_are_no_n_plus_one() {
    assert_eq!(
        check("catalog_bulk", "app/bulk.py", BULK, RULES),
        vec![
            d(
                23,
                "EFF101",
                "tp_bulk_apis_block",
                "django.db.models.query.QuerySet.bulk_create"
            ),
            d(
                24,
                "EFF101",
                "tp_bulk_apis_block",
                "pymongo.collection.Collection.insert_many"
            ),
        ]
    );
}

const DATA: &str = r#"import numpy as np
import pandas as pd


def load(path):
    return pd.read_csv(path)


async def tp_pandas_io(path, con):
    load(path)
    pd.read_parquet(path)
    pd.read_sql("SELECT 1", con)
    pd.DataFrame({"a": [1]}).to_sql("t", con)


def tp_queries_in_loops(con, ids):
    for i in ids:
        pd.read_sql_query("SELECT * FROM t WHERE id = %s", con, params=[i])


def tp_self_accumulation(parts, rows, cols):
    df = pd.DataFrame()
    for part in parts:
        df = pd.concat([df, part])
    arr = np.zeros((0, 3))
    for row in rows:
        arr = np.vstack([arr, row])
    grid = np.zeros((3, 0))
    for col in cols:
        grid = np.column_stack([grid, col])
    flat = np.zeros(0)
    for row in rows:
        flat = np.append(flat, row)
    return df, arr, grid, flat


def tn_concatenated_once(parts):
    chunks = []
    for part in parts:
        chunks.append(part)
    return pd.concat(chunks), np.vstack(chunks)
"#;

#[test]
fn pandas_io_and_quadratic_concatenation() {
    assert_eq!(
        check(
            "catalog_data",
            "app/frames.py",
            DATA,
            "EFF101,EFF103,EFF105,DATA101"
        ),
        vec![
            // File readers are `EFF105` (opt-in); SQL readers and writers block on the database.
            d(10, "EFF105", "tp_pandas_io", "pandas.read_csv"),
            d(11, "EFF105", "tp_pandas_io", "pandas.read_parquet"),
            d(12, "EFF101", "tp_pandas_io", "pandas.read_sql"),
            d(13, "EFF101", "tp_pandas_io", "pandas.DataFrame.to_sql"),
            d(18, "EFF103", "tp_queries_in_loops", "pandas.read_sql_query"),
            d(24, "DATA101", "tp_self_accumulation", "df"),
            d(27, "DATA101", "tp_self_accumulation", "arr"),
            d(30, "DATA101", "tp_self_accumulation", "grid"),
            d(33, "DATA101", "tp_self_accumulation", "flat"),
        ]
    );
}

const METADATA: &str = r#"import asyncio
import os
import socket
from pathlib import Path

from starlette.staticfiles import StaticFiles


async def tp_metadata(p: str):
    os.stat(p)
    os.path.exists(p)
    os.path.isfile(p)
    os.path.isdir(p)
    return os.path.realpath(p)


async def tp_paths(p: Path):
    p.exists()
    p.stat()
    p.is_file()
    p.is_dir()
    return p.resolve()


async def tp_lookups(host: str):
    socket.getaddrinfo(host, 443)
    socket.gethostbyname(host)
    return socket.getfqdn(host)


async def tn_offloaded(p: str, host: str):
    await asyncio.to_thread(os.stat, p)
    loop = asyncio.get_running_loop()
    return await loop.getaddrinfo(host, 443)


def tn_sync(p: str):
    return os.path.exists(p)


class Frontend(StaticFiles):
    def _exists(self, path: str) -> bool:
        full_path, stat_result = self.lookup_path(path)
        return stat_result is not None

    async def get_response(self, path, scope):
        if self._exists(path):
            return await super().get_response(path, scope)
        return None
"#;

/// File metadata (`os.stat`, the `os.path` and `pathlib.Path` tests, `realpath` / `resolve`)
/// blocks on the file system (`EFF105`, opt-in), host name lookups on the network (`EFF101`);
/// offloaded, in a synchronous function, or through the event loop's own `getaddrinfo` they
/// block nothing. Starlette's `StaticFiles.lookup_path` resolves and stats the path, so a
/// subclass calling it on the event loop blocks.
#[test]
fn file_metadata_and_name_lookups_block() {
    assert_eq!(
        check("cat_metadata", "app.py", METADATA, "EFF101,EFF105"),
        vec![
            d(10, "EFF105", "tp_metadata", "os.stat"),
            d(11, "EFF105", "tp_metadata", "os.path.exists"),
            d(12, "EFF105", "tp_metadata", "os.path.isfile"),
            d(13, "EFF105", "tp_metadata", "os.path.isdir"),
            d(14, "EFF105", "tp_metadata", "os.path.realpath"),
            d(18, "EFF105", "tp_paths", "pathlib.Path.exists"),
            d(19, "EFF105", "tp_paths", "pathlib.Path.stat"),
            d(20, "EFF105", "tp_paths", "pathlib.Path.is_file"),
            d(21, "EFF105", "tp_paths", "pathlib.Path.is_dir"),
            d(22, "EFF105", "tp_paths", "pathlib.Path.resolve"),
            d(26, "EFF101 [heuristic]", "tp_lookups", "socket.getaddrinfo"),
            d(
                27,
                "EFF101 [heuristic]",
                "tp_lookups",
                "socket.gethostbyname"
            ),
            d(28, "EFF101", "tp_lookups", "socket.getfqdn"),
            d(
                47,
                "EFF105",
                "Frontend.get_response",
                "starlette.staticfiles.StaticFiles.lookup_path"
            ),
        ]
    );
}

const FILES: &str = r#"import io
from pathlib import Path


async def tp_text(p: str):
    f = open(p)
    f.readable()
    f.fileno()
    text = f.read()
    f.close()
    return text.upper()


async def tp_binary_read(p: str):
    f = open(p, "rb")
    f.seekable()
    data = f.read()
    f.close()
    return data.hex()


async def tp_binary_write(p: str, data: bytes):
    f = open(p, mode="ab")
    f.writable()
    f.write(data)
    f.flush()
    f.close()


async def tp_unbuffered(p: str):
    f = io.open(p, "rb", 0)
    f.isatty()
    f.tell()
    f.readline()


async def tp_unknown_mode(p: str, mode: str, size: int, options: dict):
    f = open(p, mode)
    f.fileno()
    f.write("x")
    g = open(p, "wb", buffering=size)
    g.tell()
    h = open(p, "rb", **options)
    h.flush()


async def tp_with(p: Path, q: str):
    with p.open("r+b") as f:
        f.readable()
        for line in f:
            f.seek(0)
    with open(q, "w") as out:
        out.writelines(["a"])


def tn_sync(p: str):
    with open(p) as f:
        return f.read()
"#;

/// `open`, `io.open` and `Path.open` give the file class their mode and buffering select
/// (text, binary read, binary write, unbuffered binary, binary read and write), and a mode or
/// a buffering heki does not know gives the members every file class has (`io.open()`). The
/// members that read, write, flush, seek, or close wait on the file system (`EFF105`, opt-in)
/// as `open` does; those that only ask the kernel (`readable`, `fileno`, `isatty`, `tell` of a
/// binary file) do not. `with` binds the file itself.
#[test]
fn file_objects_wait_on_the_file_system_by_the_mode_they_are_opened_in() {
    assert_eq!(
        check("cat_files", "app/files.py", FILES, "EFF101,EFF105"),
        vec![
            d(6, "EFF105", "tp_text", "builtins.open"),
            d(9, "EFF105", "tp_text", "io.TextIOWrapper.read"),
            d(10, "EFF105", "tp_text", "io.TextIOWrapper.close"),
            d(15, "EFF105", "tp_binary_read", "builtins.open"),
            d(17, "EFF105", "tp_binary_read", "io.BufferedReader.read"),
            d(18, "EFF105", "tp_binary_read", "io.BufferedReader.close"),
            d(23, "EFF105", "tp_binary_write", "builtins.open"),
            d(25, "EFF105", "tp_binary_write", "io.BufferedWriter.write"),
            d(26, "EFF105", "tp_binary_write", "io.BufferedWriter.flush"),
            d(27, "EFF105", "tp_binary_write", "io.BufferedWriter.close"),
            d(31, "EFF105", "tp_unbuffered", "io.open"),
            d(34, "EFF105", "tp_unbuffered", "io.FileIO.readline"),
            d(38, "EFF105", "tp_unknown_mode", "builtins.open"),
            d(40, "EFF105", "tp_unknown_mode", "io.open().write"),
            d(41, "EFF105", "tp_unknown_mode", "builtins.open"),
            d(42, "EFF105", "tp_unknown_mode", "io.open().tell"),
            d(43, "EFF105", "tp_unknown_mode", "builtins.open"),
            d(44, "EFF105", "tp_unknown_mode", "io.open().flush"),
            d(48, "EFF105", "tp_with", "pathlib.Path.open"),
            d(50, "EFF105", "tp_with", "io.BufferedRandom.__iter__"),
            d(51, "EFF105", "tp_with", "io.BufferedRandom.seek"),
            d(52, "EFF105", "tp_with", "builtins.open"),
            d(53, "EFF105", "tp_with", "io.TextIOWrapper.writelines"),
        ]
    );
}

/// A binary read returns `None` from a non-blocking file descriptor, and `open` sets
/// `O_NONBLOCK` on no path: only a path argument gives the buffered class, whose `read` is
/// `bytes`. An integer or unknown file gives the members every file class has.
#[test]
fn a_binary_read_of_a_file_that_may_be_a_descriptor_has_no_class() {
    const SRC: &str = r#"from pathlib import Path


async def from_path():
    f = open("x.bin", "rb")
    return f.read()


async def from_path_object(p: Path):
    f = open(p, "rb")
    return f.read()


async def from_descriptor(fd: int):
    f = open(fd, "rb")
    return f.read()


async def from_unknown(x):
    f = open(x, "rb")
    return f.read()


"#;
    assert_eq!(
        check("cat_files_fd", "app/fd.py", SRC, "EFF101,EFF105"),
        vec![
            d(5, "EFF105", "from_path", "builtins.open"),
            d(6, "EFF105", "from_path", "io.BufferedReader.read"),
            d(10, "EFF105", "from_path_object", "builtins.open"),
            d(11, "EFF105", "from_path_object", "io.BufferedReader.read"),
            d(15, "EFF105", "from_descriptor", "builtins.open"),
            d(16, "EFF105", "from_descriptor", "io.open().read"),
            d(20, "EFF105", "from_unknown", "builtins.open"),
            d(21, "EFF105", "from_unknown", "io.open().read"),
        ]
    );
}

/// The calls on those file objects, and on what `read` returns, are all resolved: `heki
/// recommend` counts no call it cannot see.
#[test]
fn file_object_calls_are_resolved() {
    let p = Project::new("cat_files_resolved");
    p.write("app/files.py", FILES);
    let (code, out, err) = p.heki(&["dump-recommend-facts"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let facts: Value = serde_json::from_str(&out).unwrap();
    let spots = &facts["blind_spots"];
    assert_eq!(spots["unresolved"], serde_json::json!([]), "{spots:#}");
    assert_eq!(spots["totals"]["unresolved"]["calls"], 0, "{spots:#}");
}

const RESULTS: &str = r#"import json
import logging
import os
import re
import shutil
import subprocess
import threading
from importlib import import_module
from pathlib import Path
from urllib.parse import urlparse


def processes():
    done = subprocess.run(["true"])
    done.check_returncode()
    return done.returncode.bit_length()


def stats(p: Path):
    os.stat("x").st_mtime.is_integer()
    os.lstat("x").st_size.bit_length()
    p.stat().st_mode.bit_length()
    p.lstat().st_mtime_ns.bit_length()


def texts(p: Path):
    os.getcwd().upper()
    os.getcwdb().upper()
    json.dumps({}).upper()
    p.read_text().upper()
    p.read_bytes().upper()


def paths(p: Path, s: str, b: bytes):
    os.path.abspath(p).upper()
    os.path.realpath(s).upper()
    os.path.relpath(b).upper()
    os.path.expanduser("~").upper()
    shutil.copy(p, s).upper()
    shutil.copy2(b, b).upper()
    shutil.copytree(s, p).exists()


def unknown_paths(x, p: Path):
    os.path.abspath(x).upper()
    shutil.copy(x, p).upper()


def objects(name: str):
    logging.getLogger(name).info("x")
    threading.current_thread().is_alive()
    threading.main_thread().is_alive()
    re.compile("a").findall("a").copy()
    urlparse("http://h").geturl().upper()
    urlparse(b"http://h").geturl().upper()


def unknown_objects(x):
    urlparse(x).geturl()
    import_module(x).run()
"#;

/// The calls on what these standard library functions return are resolved, by the class of
/// their result: a path function's follows the kind of path it is given, and `urlparse`'s the
/// kind of URL. An argument heki knows nothing of gives the join of the declared results of
/// the overloads: none for a path function's, of a type variable (a destination path object
/// may give a `str` or itself to `shutil.copy`), and both result classes for `urlparse`'s,
/// whose `geturl` the call runs one of. A module `import_module` returns says nothing of the
/// names it binds.
#[test]
fn calls_on_standard_library_results_are_resolved() {
    let p = Project::new("cat_stdlib_results");
    p.write("app/results.py", RESULTS);
    let (code, out, err) = p.heki(&["dump-recommend-facts"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let facts: Value = serde_json::from_str(&out).unwrap();
    let unresolved: Vec<(String, String, Value)> = facts["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| {
            (
                u["function"].as_str().unwrap().to_owned(),
                u["reason"].as_str().unwrap().to_owned(),
                u["names"].clone(),
            )
        })
        .collect();
    let at = |function: &str, reason: &str, names: &[&str]| {
        (
            format!("app.results.{function}"),
            reason.to_owned(),
            serde_json::json!(names),
        )
    };
    assert_eq!(
        unresolved,
        vec![
            at("unknown_objects", "unknown-member", &["run"]),
            at("unknown_paths", "call-result", &["upper"]),
        ]
    );
}

#[test]
fn a_numeric_host_is_parsed_not_resolved() {
    // `AI_NUMERICHOST` (alone, through a local, or among other flags) never asks a resolver.
    assert_eq!(
        check(
            "cat_numeric_host",
            "app.py",
            r#"import socket


def parse(ip, port):
    flags = socket.AI_NUMERICHOST
    return socket.getaddrinfo(ip, port, flags=flags)


def parse_stream(ip):
    return socket.getaddrinfo(ip, 0, socket.AF_UNSPEC, socket.SOCK_STREAM, 0, socket.AI_NUMERICHOST)


def parse_passive(ip):
    return socket.getaddrinfo(ip, 0, flags=socket.AI_PASSIVE | socket.AI_NUMERICHOST)


def resolve(host):
    return socket.getaddrinfo(host, 0, flags=socket.AI_PASSIVE)


async def handler(host, ip):
    parse(ip, 0)
    parse_stream(ip)
    parse_passive(ip)
    resolve(host)
"#,
            "EFF101",
        ),
        vec![d(25, "EFF101 [heuristic]", "handler", "socket.getaddrinfo")]
    );
}

#[test]
fn a_project_subclass_overriding_a_catalogued_method_leaves_its_calls_unestablished() {
    // A value annotated `httpx.Client` may be a project subclass (R2): one that overrides `get`
    // runs no request, so a helper calling `get` has not established it, and neither has its
    // caller. `requests.Session` has no such subclass.
    assert_eq!(
        check(
            "cat_overridden_catalogued_method",
            "app.py",
            r#"import httpx
import requests


class CachedClient(httpx.Client):
    def get(self, url):
        return url


def fetch(c: httpx.Client, url):
    return c.get(url)


def fetch_session(s: requests.Session, url):
    return s.get(url)


async def tn_overridden(c: httpx.Client):
    return fetch(c, "https://example.com")


async def tp_session(s: requests.Session):
    return fetch_session(s, "https://example.com")
"#,
            "EFF101",
        ),
        vec![
            d(
                19,
                "EFF101 [heuristic]",
                "tn_overridden",
                "httpx.Client.get"
            ),
            d(23, "EFF101", "tp_session", "requests.Session.get"),
        ]
    );
}

#[test]
fn a_project_subclass_setting_a_clients_state_leaves_its_requests_unestablished() {
    // A project subclass of `httpx.Client` binding `__init__` (a `def`, an assignment in the
    // body, a store after it) may build the client with a transport heki does not read, and one
    // overriding `get` runs HTTPX's through `super()` on such a client: their requests support
    // heuristic reports only, through a helper, called on a new instance, and on a union of such
    // classes (one external callee, or several overrides). A subclass adding another method
    // keeps the client's exact reports.
    assert_eq!(
        check(
            "cat_client_subclass_state",
            "app.py",
            r#"import httpx


def handler(request):
    return httpx.Response(200)


def offline_init(self):
    httpx.Client.__init__(self, transport=httpx.MockTransport(handler))


class Offline(httpx.Client):
    def __init__(self):
        super().__init__(transport=httpx.MockTransport(handler))


class Assigned(httpx.Client):
    __init__ = offline_init


class Patched(httpx.Client):
    def describe(self):
        return "patched"


Patched.__init__ = offline_init


class ApiClient(httpx.Client):
    def get(self, url, **kwargs):
        kwargs.setdefault("timeout", 10)
        return super().get(url, **kwargs)


class LegacyClient(httpx.Client):
    def get(self, url, **kwargs):
        return super().get(url, follow_redirects=True, **kwargs)


class Extra(httpx.Client):
    def describe(self):
        return "extra"


def read_offline(client: Offline, url):
    return client.get(url)


def read_api(client: ApiClient, url):
    return client.get(url)


def read_extra(client: Extra, url):
    return client.get(url)


async def tn_offline(url):
    with Offline() as client:
        return read_offline(client, url)


async def tn_offline_new(url):
    return Offline().get(url)


async def tn_assigned(url):
    return Assigned().get(url)


async def tn_patched(client: Patched, url):
    return client.get(url)


async def tn_api(url):
    with ApiClient(transport=httpx.MockTransport(handler)) as client:
        return read_api(client, url)


async def tn_overrides(client: ApiClient | LegacyClient, url):
    return client.get(url)


async def tn_one_external(client: Offline | Extra, url):
    return client.get(url)


async def tp_extra(url):
    with Extra() as client:
        return read_extra(client, url)


async def tp_extra_parameter(client: Extra, url):
    return client.get(url)
"#,
            "EFF101",
        ),
        vec![
            d(59, "EFF101 [heuristic]", "tn_offline", "httpx.Client.get"),
            d(
                63,
                "EFF101 [heuristic]",
                "tn_offline_new",
                "httpx.Client.get"
            ),
            d(67, "EFF101 [heuristic]", "tn_assigned", "httpx.Client.get"),
            d(71, "EFF101 [heuristic]", "tn_patched", "httpx.Client.get"),
            d(76, "EFF101 [heuristic]", "tn_api", "httpx.Client.get"),
            d(80, "EFF101 [heuristic]", "tn_overrides", "httpx.Client.get"),
            d(
                84,
                "EFF101 [heuristic]",
                "tn_one_external",
                "httpx.Client.get"
            ),
            d(89, "EFF101", "tp_extra", "httpx.Client.get"),
            d(93, "EFF101", "tp_extra_parameter", "httpx.Client.get"),
        ]
    );
}

#[test]
fn a_project_subclass_exit_may_swallow_what_a_library_with_body_raises() {
    // A value annotated `requests.Session` may be a `Lenient` (R2), whose `__exit__` returns
    // True: a `ValueError` raised in the `with` body is swallowed, and `time.sleep` after it is
    // not run on every path. An `__aexit__` of a subclass of `httpx.Client` runs only for an
    // `async with`, so the client's own exit, which never suppresses, ends a `with`, and a
    // session the function makes is exactly one.
    assert_eq!(
        check(
            "cat_subclass_exit",
            "app.py",
            r#"import time

import httpx
import requests


class Lenient(requests.Session):
    def __exit__(self, *exc):
        super().__exit__(*exc)
        return True


class Dual(httpx.Client):
    async def __aexit__(self, *exc):
        self.close()


def with_session(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


def with_client(client: httpx.Client, disabled):
    with client:
        if disabled:
            raise ValueError()
        time.sleep(1)


def with_new_session(disabled):
    with requests.Session():
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tn_session(session, disabled):
    with_session(session, disabled)


async def tp_client(client, disabled):
    with_client(client, disabled)


async def tp_new_session(disabled):
    with_new_session(disabled)
"#,
            "EFF101"
        ),
        vec![
            d(40, "EFF101 [heuristic]", "tn_session", "time.sleep"),
            d(44, "EFF101", "tp_client", "time.sleep"),
            d(48, "EFF101", "tp_new_session", "time.sleep"),
        ]
    );
    // A subclass in a test module is none a value of production code may be (R2), and an exit
    // stored on a class that is no session's subclass leaves the session's exit as it is.
    assert_eq!(
        check_files(
            "cat_subclass_exit_elsewhere",
            &[
                (
                    "app/wait.py",
                    "import time\n\nimport requests\n\n\ndef wait(session: requests.Session, disabled):\n    with session:\n        if disabled:\n            raise ValueError()\n        time.sleep(1)\n\n\nasync def run(session, disabled):\n    wait(session, disabled)\n",
                ),
                (
                    "app/buffers.py",
                    "from io import BytesIO\n\n\nclass ReusableBuffer(BytesIO):\n    pass\n\n\nReusableBuffer.__exit__ = lambda self, *exc: None\n",
                ),
                (
                    "tests/test_wait.py",
                    "import requests\n\n\nclass FakeSession(requests.Session):\n    def __exit__(self, *exc):\n        return True\n",
                ),
            ],
            "EFF101",
        ),
        vec![(
            "app/wait.py".to_owned(),
            14,
            "EFF101".to_owned(),
            "run".to_owned(),
            "time.sleep".to_owned(),
        )]
    );
    // An `__exit__` stored on the subclass after its body swallows the exception too.
    assert_eq!(
        check(
            "cat_subclass_exit_stored",
            "app.py",
            r#"import time

import requests


def swallow(self, *exc):
    return True


class Quiet(requests.Session):
    def describe(self):
        return "quiet"


Quiet.__exit__ = swallow


def with_session(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tn_session(session, disabled):
    with_session(session, disabled)
"#,
            "EFF101"
        ),
        vec![d(26, "EFF101 [heuristic]", "tn_session", "time.sleep")]
    );
    // A class decorator storing `__exit__` on the class it is handed binds it as the class body
    // would. One storing another special method, or storing `__exit__` on a class that is no
    // session's subclass, leaves the session's exit as it is.
    assert_eq!(
        check(
            "cat_subclass_exit_decorated",
            "app.py",
            r#"import time

import requests


def swallow_value_error(cls):
    def close(self, exc_type, exc, tb):
        self.close()
        return exc_type is ValueError

    cls.__exit__ = close
    return cls


def with_repr(cls):
    cls.__repr__ = lambda self: "session"
    return cls


def with_session(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tn_session(session, disabled):
    with_session(session, disabled)


@swallow_value_error
class Quiet(requests.Session):
    pass
"#,
            "EFF101"
        ),
        vec![d(28, "EFF101 [heuristic]", "tn_session", "time.sleep")]
    );
    assert_eq!(
        check(
            "cat_subclass_exit_decorated_elsewhere",
            "app.py",
            r#"import time

import requests


def swallow_value_error(cls):
    cls.__exit__ = lambda self, *exc: True
    return cls


def with_repr(cls):
    cls.__repr__ = lambda self: "session"
    return cls


def with_session(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tp_session(session, disabled):
    with_session(session, disabled)


@with_repr
class Named(requests.Session):
    pass


@swallow_value_error
class Buffer:
    pass
"#,
            "EFF101"
        ),
        vec![d(24, "EFF101", "tp_session", "time.sleep")]
    );
}

#[test]
fn a_client_the_project_changes_unread_leaves_its_requests_unestablished() {
    // A subclass of `httpx.Client` overriding `get` with a call through the class
    // (`httpx.Client.get(self, ...)`, as `super()` would), one built with a transport through the
    // constructor it inherits (a keyword, a class method's `cls(...)`, unpacked options), one
    // overriding `request`, which `get` runs, and a subclass of `requests.Session` mounting an
    // adapter heki does not read, in `__init__` or through a helper, run the library's requests
    // on a transport or an adapter heki does not read: heuristic. A session subclass overriding
    // `get` through the class, one mounting the library's own `HTTPAdapter`, one overriding
    // `close`, and a client built with another keyword keep the exact reports.
    assert_eq!(
        check(
            "cat_client_state_unread",
            "app.py",
            r#"import httpx
import requests
from requests.adapters import HTTPAdapter


def handler(request):
    return httpx.Response(200)


class FakeAdapter(requests.adapters.BaseAdapter):
    def send(self, request, **kw):
        return requests.Response()

    def close(self):
        pass


class Direct(httpx.Client):
    def get(self, url, **kw):
        return httpx.Client.get(self, url, **kw)


class Mocked(httpx.Client):
    def describe(self):
        return "mocked"


class Factory(httpx.Client):
    @classmethod
    def offline(cls):
        return cls(transport=httpx.MockTransport(handler))


class Unpacked(httpx.Client):
    pass


class Dispatching(httpx.Client):
    def request(self, method, url, **kw):
        return httpx.Response(200)


class Timeout(httpx.Client):
    pass


class Offline(requests.Session):
    def __init__(self):
        super().__init__()
        self.mount("http://", FakeAdapter())


class Mounted(requests.Session):
    pass


class Retrying(requests.Session):
    def request(self, method, url, **kw):
        kw.setdefault("timeout", 10)
        return super().request(method, url, **kw)


class Pooled(requests.Session):
    def __init__(self):
        super().__init__()
        self.mount("https://", HTTPAdapter(max_retries=3))


class Timed(requests.Session):
    def get(self, url, **kw):
        return requests.Session.get(self, url, timeout=5, **kw)


class Closing(requests.Session):
    def close(self):
        super().close()


def build(options):
    return Unpacked(**options)


def mounted(adapter):
    session = Mounted()
    session.mount("http://", adapter)
    return session


def short():
    return Timeout(timeout=5)


async def tn_direct(url):
    return Direct().get(url)


async def tn_mocked(url):
    return Mocked(transport=httpx.MockTransport(handler)).get(url)


async def tn_mocked_parameter(client: Mocked, url):
    return client.get(url)


async def tn_factory(client: Factory, url):
    return client.get(url)


async def tn_unpacked(client: Unpacked, url):
    return client.get(url)


async def tn_dispatching(client: Dispatching, url):
    return client.get(url)


async def tn_offline(session: Offline, url):
    return session.get(url)


async def tn_mounted(session: Mounted, url):
    return session.get(url)


async def tn_retrying(session: Retrying, url):
    return session.get(url)


async def tp_timeout(client: Timeout, url):
    return client.get(url)


async def tp_pooled(session: Pooled, url):
    return session.get(url)


async def tp_timed(session: Timed, url):
    return session.get(url)


async def tp_closing(session: Closing, url):
    return session.get(url)


class SuperMounted(requests.Session):
    def __init__(self):
        super().__init__()
        super().mount("http://", FakeAdapter())


async def tn_super_mounted(session: SuperMounted, url):
    return session.get(url)
"#,
            "EFF101",
        ),
        vec![
            d(94, "EFF101 [heuristic]", "tn_direct", "httpx.Client.get"),
            d(98, "EFF101 [heuristic]", "tn_mocked", "httpx.Client.get"),
            d(
                102,
                "EFF101 [heuristic]",
                "tn_mocked_parameter",
                "httpx.Client.get"
            ),
            d(106, "EFF101 [heuristic]", "tn_factory", "httpx.Client.get"),
            d(110, "EFF101 [heuristic]", "tn_unpacked", "httpx.Client.get"),
            d(
                114,
                "EFF101 [heuristic]",
                "tn_dispatching",
                "httpx.Client.get"
            ),
            d(
                118,
                "EFF101 [heuristic]",
                "tn_offline",
                "requests.Session.get"
            ),
            d(
                122,
                "EFF101 [heuristic]",
                "tn_mounted",
                "requests.Session.get"
            ),
            d(
                126,
                "EFF101 [heuristic]",
                "tn_retrying",
                "requests.Session.get"
            ),
            d(130, "EFF101", "tp_timeout", "httpx.Client.get"),
            d(134, "EFF101", "tp_pooled", "requests.Session.get"),
            d(138, "EFF101", "tp_timed", "requests.Session.get"),
            d(142, "EFF101", "tp_closing", "requests.Session.get"),
            d(
                152,
                "EFF101 [heuristic]",
                "tn_super_mounted",
                "requests.Session.get"
            ),
        ]
    );
    // A construction through the module holding the class passes its transport the same way.
    assert_eq!(
        check_files(
            "cat_client_state_module",
            &[
                (
                    "app/clients.py",
                    "import httpx\n\n\nclass Local(httpx.Client):\n    pass\n",
                ),
                (
                    "app/use.py",
                    "import httpx\n\nfrom app import clients\n\n\ndef make():\n    return clients.Local(transport=httpx.MockTransport(print))\n\n\ndef fetch(client: clients.Local):\n    return client.get(\"http://example.com\")\n\n\nasync def run(client):\n    fetch(client)\n",
                ),
            ],
            "EFF101",
        ),
        vec![(
            "app/use.py".to_owned(),
            15,
            "EFF101 [heuristic]".to_owned(),
            "run".to_owned(),
            "httpx.Client.get".to_owned(),
        )]
    );
    // A transport a test module passes leaves production code's client as it was.
    assert_eq!(
        check_files(
            "cat_client_state_in_tests",
            &[
                (
                    "app/client.py",
                    "import httpx\n\n\nclass Extra(httpx.Client):\n    pass\n\n\ndef fetch(client: Extra):\n    return client.get(\"http://example.com\")\n\n\nasync def run(client):\n    fetch(client)\n",
                ),
                (
                    "tests/test_client.py",
                    "import httpx\n\nfrom app.client import Extra, fetch\n\n\ndef test_fetch():\n    fetch(Extra(transport=httpx.MockTransport(print)))\n",
                ),
            ],
            "EFF101",
        ),
        vec![(
            "app/client.py".to_owned(),
            13,
            "EFF101".to_owned(),
            "run".to_owned(),
            "httpx.Client.get".to_owned(),
        )]
    );
}

#[test]
fn a_client_project_code_changes_through_a_decorator_a_mixin_or_a_mount_is_unestablished() {
    // A class decorator storing `request`, which `get` runs, through its parameter, a mixin
    // mounting an adapter heki does not read through `super()`, and a subclass mounting one
    // through `super(Explicit, self)` or through the library class leave the session's requests
    // heuristic. A decorator storing another name, and mounts of the library's own
    // `HTTPAdapter` the same ways, keep the exact reports.
    assert_eq!(
        check(
            "cat_client_changed_by_project",
            "app.py",
            r#"import requests
from requests.adapters import HTTPAdapter


class Offline(requests.adapters.BaseAdapter):
    def send(self, request, **kwargs):
        return requests.Response()

    def close(self):
        pass


def offline(cls):
    def respond(self, method, url, **kwargs):
        return requests.Response()

    cls.request = respond
    return cls


def labelled(cls):
    cls.label = "local"
    return cls


@offline
class Responding(requests.Session):
    pass


@labelled
class Labelled(requests.Session):
    pass


class OfflineMixin:
    def __init__(self):
        super().__init__()
        super().mount("https://", Offline())


class PooledMixin:
    def __init__(self):
        super().__init__()
        super().mount("https://", HTTPAdapter(max_retries=3))


class Mixed(OfflineMixin, requests.Session):
    pass


class Pooled(PooledMixin, requests.Session):
    pass


class Explicit(requests.Session):
    def __init__(self):
        super().__init__()
        super(Explicit, self).mount("https://", Offline())


class Direct(requests.Session):
    def __init__(self):
        super().__init__()
        requests.Session.mount(self, "https://", Offline())


class DirectPooled(requests.Session):
    def __init__(self):
        super().__init__()
        requests.Session.mount(self, "https://", HTTPAdapter())


async def tn_decorated(url):
    return Responding().get(url)


async def tp_labelled(url):
    return Labelled().get(url)


async def tn_mixin(url):
    return Mixed().get(url)


async def tp_mixin_pooled(url):
    return Pooled().get(url)


async def tn_explicit(url):
    return Explicit().get(url)


async def tn_direct(url):
    return Direct().get(url)


async def tp_direct_pooled(url):
    return DirectPooled().get(url)
"#,
            "EFF101",
        ),
        vec![
            d(
                75,
                "EFF101 [heuristic]",
                "tn_decorated",
                "requests.Session.get"
            ),
            d(79, "EFF101", "tp_labelled", "requests.Session.get"),
            d(83, "EFF101 [heuristic]", "tn_mixin", "requests.Session.get"),
            d(87, "EFF101", "tp_mixin_pooled", "requests.Session.get"),
            d(
                91,
                "EFF101 [heuristic]",
                "tn_explicit",
                "requests.Session.get"
            ),
            d(
                95,
                "EFF101 [heuristic]",
                "tn_direct",
                "requests.Session.get"
            ),
            d(99, "EFF101", "tp_direct_pooled", "requests.Session.get"),
        ]
    );
    // A mixin mounting an adapter through `self` gives the session it is mixed into the adapter.
    // A mixin binding its own `mount` runs it instead, which leaves the session's adapters.
    assert_eq!(
        check(
            "cat_client_mixin_self_mount",
            "app.py",
            r#"import requests


class Offline(requests.adapters.BaseAdapter):
    def send(self, request, **kwargs):
        return requests.Response()

    def close(self):
        pass


class OfflineSetup:
    def __init__(self):
        super().__init__()
        self.mount("https://", Offline())


class Routes:
    def mount(self, prefix, handler):
        self.routes = {prefix: handler}

    def setup(self):
        self.mount("/static", Offline())


class SelfMounted(OfflineSetup, requests.Session):
    pass


class Routed(Routes, requests.Session):
    pass


async def tn_self_mixin(url):
    return SelfMounted().get(url)


async def tp_own_mount(url):
    return Routed().get(url)
"#,
            "EFF101"
        ),
        vec![
            d(
                35,
                "EFF101 [heuristic]",
                "tn_self_mixin",
                "requests.Session.get"
            ),
            d(39, "EFF101", "tp_own_mount", "requests.Session.get"),
        ]
    );
    // A class decorator handing its class on to a helper that stores `__exit__` may swallow
    // what the `with` body raises: the sleep after the raise is no longer on every path. A
    // helper storing `__repr__` keeps the claim.
    assert_eq!(
        check(
            "cat_client_exit_handed_on",
            "app.py",
            r#"import time

import requests


def install(cls):
    cls.__exit__ = lambda self, *exc: True


def quiet(cls):
    install(cls)
    return cls


@quiet
class Quiet(requests.Session):
    pass


def load(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tn_quiet(disabled):
    load(Quiet(), disabled)
"#,
            "EFF101"
        ),
        vec![d(28, "EFF101 [heuristic]", "tn_quiet", "time.sleep")]
    );
    assert_eq!(
        check(
            "cat_client_repr_handed_on",
            "app.py",
            r#"import time

import requests


def describe(cls):
    cls.__repr__ = lambda self: "session"


def described(cls):
    describe(cls)
    return cls


@described
class Described(requests.Session):
    pass


def load(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tp_described(disabled):
    load(Described(), disabled)
"#,
            "EFF101"
        ),
        vec![d(28, "EFF101", "tp_described", "time.sleep")]
    );
}

#[test]
fn a_client_handed_where_heki_cannot_follow_is_unestablished() {
    // A class decorator heki does not follow, a factory's call, a method of an object or a
    // static method, may store `request` like the helpers storing it through their parameter:
    // the session's requests are heuristic. So are those of a class whose decorator hands it
    // on as another parameter of a helper. Labelled and Final are heuristic too: a class forwarded
    // by a decorator, a method's own cls or a factory opens the parameter (sound, not exact).
    assert_eq!(
        check(
            "cat_client_unfollowed_decorators",
            "app.py",
            r#"from typing import final

import requests


def install(cls):
    cls.request = lambda self, method, url, **kw: requests.Response()


def offline(status):
    def decorate(cls):
        def respond(self, method, url, **kwargs):
            response = requests.Response()
            response.status_code = status
            return response

        cls.request = respond
        return cls

    return decorate


class Registry:
    def install(self, cls):
        install(cls)

    def register(self, cls):
        self.install(cls)
        return cls


class Hooks:
    @staticmethod
    def local(cls):
        install(cls)
        return cls


def register(mode, cls):
    if mode == "offline":
        install(cls)


def forwarded(cls):
    register("offline", cls)
    return cls


def labelled(cls):
    cls.label = "local"
    return cls


registry = Registry()


@offline(200)
class Factory(requests.Session):
    pass


@registry.register
class Registered(requests.Session):
    pass


@Hooks.local
class Static(requests.Session):
    pass


@forwarded
class Forwarded(requests.Session):
    pass


@labelled
class Labelled(requests.Session):
    pass


@final
class Final(requests.Session):
    pass


async def tn_factory(url):
    return Factory().get(url)


async def tn_registered(url):
    return Registered().get(url)


async def tn_static(url):
    return Static().get(url)


async def tn_forwarded(url):
    return Forwarded().get(url)


async def tp_labelled(url):
    return Labelled().get(url)


async def tp_final(url):
    return Final().get(url)
"#,
            "EFF101",
        ),
        vec![
            d(
                88,
                "EFF101 [heuristic]",
                "tn_factory",
                "requests.Session.get"
            ),
            d(
                92,
                "EFF101 [heuristic]",
                "tn_registered",
                "requests.Session.get"
            ),
            d(
                96,
                "EFF101 [heuristic]",
                "tn_static",
                "requests.Session.get"
            ),
            d(
                100,
                "EFF101 [heuristic]",
                "tn_forwarded",
                "requests.Session.get"
            ),
            d(
                104,
                "EFF101 [heuristic]",
                "tp_labelled",
                "requests.Session.get"
            ),
            d(
                108,
                "EFF101 [heuristic]",
                "tp_final",
                "requests.Session.get"
            ),
        ]
    );
    // A factory's decorator storing another name, where no module stores `request`, keeps it:
    // heuristic, as the class a decorator factory's call decorates may be another object. A value
    // of the library class keeps the library's row: the factory's call is taken to keep the class
    // it registers unless a store binds a name the row looks up.
    assert_eq!(
        check(
            "cat_client_factory_other_name",
            "app.py",
            r#"import requests


def tagged(name):
    def decorate(cls):
        cls.label = name
        return cls

    return decorate


@tagged("local")
class Tagged(requests.Session):
    pass


async def tp_tagged(url):
    return Tagged().get(url)


async def tp_session(session: requests.Session, url):
    return session.get(url)
"#,
            "EFF101",
        ),
        vec![
            d(
                18,
                "EFF101 [heuristic]",
                "tp_tagged",
                "requests.Session.get"
            ),
            d(22, "EFF101", "tp_session", "requests.Session.get"),
        ]
    );
    // A decorator name a module binds to a function on one path and to a class on another may
    // be the function, which returns a subclass overriding `get`: a value of the library class
    // may be an instance of it.
    assert_eq!(
        check(
            "cat_client_decorator_on_paths",
            "app.py",
            r#"import os

import requests

if os.getenv("OFFLINE"):

    def backend(base):
        class Local(base):
            def get(self, url):
                return b"fixture"

        return Local

else:

    class backend:
        def __init__(self, base):
            self.base = base

        def __call__(self):
            return self.base()


@backend
class Client(requests.Session):
    pass


async def tn_session(session: requests.Session, url):
    return session.get(url)
"#,
            "EFF101",
        ),
        vec![d(
            30,
            "EFF101 [heuristic]",
            "tn_session",
            "requests.Session.get"
        )]
    );
    // A factory's decorator storing `__exit__` may swallow what the `with` body raises. A class a
    // registering factory decorates keeps its own `request` method where another function
    // stores `request` on a value of unknown class: only the names a library client's methods
    // look up, and special methods, are taken as bound on such a class. Its call stays
    // heuristic, as the class a decorator factory's call decorates may be another object.
    assert_eq!(
        check(
            "cat_client_factory_exit",
            "app.py",
            r#"import time

import requests


def quiet(flag):
    def decorate(cls):
        cls.__exit__ = lambda self, *exc: flag
        return cls

    return decorate


@quiet(True)
class Quiet(requests.Session):
    pass


def load(session: requests.Session, disabled):
    with session:
        if disabled:
            raise ValueError()
        time.sleep(1)


async def tn_quiet(disabled):
    load(Quiet(), disabled)
"#,
            "EFF101",
        ),
        vec![d(27, "EFF101 [heuristic]", "tn_quiet", "time.sleep")]
    );
    assert_eq!(
        check(
            "cat_registered_class_own_method",
            "app.py",
            r#"import requests

plugins = {}


def register(name):
    def decorate(cls):
        plugins[name] = cls
        return cls

    return decorate


def trace(context, request):
    context.request = request


@register("remote")
class Remote:
    def request(self, url):
        return requests.get(url)


async def tp_remote(url):
    return Remote().request(url)
"#,
            "EFF101",
        ),
        vec![d(25, "EFF101 [heuristic]", "tp_remote", "requests.get")]
    );
    // A decorator handing its class to a helper through the dotted path of the helper's module.
    assert_eq!(
        check_files(
            "cat_client_handed_through_a_dotted_module",
            &[
                ("app/__init__.py", ""),
                (
                    "app/hooks.py",
                    "import requests\n\n\ndef install(cls):\n    cls.request = lambda self, method, url, **kw: requests.Response()\n"
                ),
                (
                    "app/client.py",
                    "import logging\n\nimport requests\n\nimport app.hooks\n\n\ndef offline(cls):\n    logging.root.debug(\"%s\", cls)\n    logging.getLogger(__name__).debug(\"%s\", cls)\n    app.hooks.install(cls)\n    return cls\n\n\n@offline\nclass Local(requests.Session):\n    pass\n\n\nasync def run(url):\n    return Local().get(url)\n"
                ),
            ],
            "EFF101",
        ),
        vec![(
            "app/client.py".to_owned(),
            21,
            "EFF101 [heuristic]".to_owned(),
            "run".to_owned(),
            "requests.Session.get".to_owned(),
        )]
    );
}

#[test]
fn an_adapter_mounted_on_a_plain_session_leaves_every_session_unestablished() {
    // An adapter heki does not read mounted on one `requests.Session` sends that session's
    // requests: any value of the class may be that session, so each one's requests are
    // heuristic. The library's own `HTTPAdapter` keeps them exact.
    assert_eq!(
        check(
            "cat_session_mounted",
            "app.py",
            r#"import requests


class RetryAdapter(requests.adapters.BaseAdapter):
    def send(self, request, **kwargs):
        return requests.Response()

    def close(self):
        pass


async def tn_local(url):
    s = requests.Session()
    s.mount("https://", RetryAdapter())
    return s.get(url)


async def tn_other(session: requests.Session, url):
    return session.get(url)
"#,
            "EFF101"
        ),
        vec![
            d(15, "EFF101 [heuristic]", "tn_local", "requests.Session.get"),
            d(19, "EFF101 [heuristic]", "tn_other", "requests.Session.get"),
        ]
    );
    assert_eq!(
        check(
            "cat_session_pooled",
            "app.py",
            r#"import requests
from requests.adapters import HTTPAdapter


async def tp_pooled(url):
    s = requests.Session()
    s.mount("https://", HTTPAdapter(max_retries=3))
    return s.get(url)


async def tp_plain(session: requests.Session, url):
    return session.get(url)
"#,
            "EFF101"
        ),
        vec![
            d(8, "EFF101", "tp_pooled", "requests.Session.get"),
            d(12, "EFF101", "tp_plain", "requests.Session.get"),
        ]
    );
    // An adapter whose class only an annotation gives may be of a subclass, and a helper's
    // session parameter heki cannot type may be any session: each leaves the requests
    // heuristic. The library's own adapter, constructed where it is mounted, keeps them, and a
    // call that does not pass the adapter is no mount of a session.
    assert_eq!(
        check(
            "cat_session_annotated_adapter",
            "app.py",
            r#"import requests
from requests.adapters import HTTPAdapter


class Offline(HTTPAdapter):
    def send(self, request, **kwargs):
        return requests.Response()


def configure(session: requests.Session, adapter: HTTPAdapter):
    session.mount("https://", adapter)


async def tn_annotated(url):
    s = requests.Session()
    configure(s, Offline())
    return s.get(url)
"#,
            "EFF101"
        ),
        vec![d(
            17,
            "EFF101 [heuristic]",
            "tn_annotated",
            "requests.Session.get"
        )]
    );
    assert_eq!(
        check(
            "cat_session_untyped_helper",
            "app.py",
            r#"import requests


class Offline(requests.adapters.BaseAdapter):
    def send(self, request, **kwargs):
        return requests.Response()

    def close(self):
        pass


def prepare(session):
    session.mount("https://", Offline())


async def tn_untyped(url):
    s = requests.Session()
    prepare(s)
    return s.get(url)
"#,
            "EFF101"
        ),
        vec![d(
            19,
            "EFF101 [heuristic]",
            "tn_untyped",
            "requests.Session.get"
        )]
    );
    assert_eq!(
        check(
            "cat_session_untyped_helper_pooled",
            "app.py",
            r#"import requests
from requests.adapters import HTTPAdapter


class Child:
    pass


class Static:
    pass


def prepare(session):
    session.mount("https://", HTTPAdapter(max_retries=3))


def configure(session: requests.Session):
    adapter = HTTPAdapter()
    session.mount("http://", adapter)
    session.mount("http://local", requests.adapters.HTTPAdapter(max_retries=3))


def attach(parent):
    parent.mount(Child())


def assets(app):
    app.mount("/static", Static(), name="static")


async def tp_prepared(url):
    s = requests.Session()
    prepare(s)
    configure(s)
    return s.get(url)
"#,
            "EFF101"
        ),
        vec![d(35, "EFF101", "tp_prepared", "requests.Session.get")]
    );
    assert_eq!(
        check(
            "cat_session_any_helper",
            "app.py",
            r#"from typing import Any

import requests


class Offline(requests.adapters.HTTPAdapter):
    def send(self, request, **kwargs):
        return requests.Response()


def setup(session: Any):
    session.mount("https://", Offline())


async def tn_any(url):
    s = requests.Session()
    setup(s)
    return s.get(url)
"#,
            "EFF101"
        ),
        vec![d(
            18,
            "EFF101 [heuristic]",
            "tn_any",
            "requests.Session.get"
        )]
    );
    // Across modules: a decorator handing its class by keyword to a helper it imports from
    // another module, and a mount and a decorated class in test modules, which production code
    // does not see.
    assert_eq!(
        check_files(
            "cat_session_handed_across_modules",
            &[
                (
                    "app/hooks.py",
                    "def install(target=None, cls=None):\n    cls.__exit__ = lambda self, *exc: True\n"
                ),
                (
                    "app/decorators.py",
                    "def quiet(cls):\n    from app.hooks import install\n\n    install(cls=cls)\n    return cls\n"
                ),
                (
                    "app/client.py",
                    "import time\n\nimport requests\n\nfrom app.decorators import quiet\n\n\n@quiet\nclass Quiet(requests.Session):\n    pass\n\n\ndef load(session: requests.Session, disabled):\n    with session:\n        if disabled:\n            raise ValueError()\n        time.sleep(1)\n\n\nasync def run(disabled):\n    load(Quiet(), disabled)\n\n\nasync def fetch(url):\n    return requests.Session().get(url)\n"
                ),
                (
                    "tests/test_client.py",
                    "import requests\n\n\nclass Fake(requests.adapters.BaseAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n    def close(self):\n        pass\n\n\ndef test_fetch():\n    session = requests.Session()\n    session.mount(\"https://\", Fake())\n"
                ),
                (
                    "tests/test_quiet.py",
                    "import requests\n\nfrom app.decorators import quiet\n\n\n@quiet\nclass Recorded(requests.Session):\n    pass\n"
                ),
            ],
            "EFF101",
        ),
        vec![
            (
                "app/client.py".to_owned(),
                21,
                "EFF101 [heuristic]".to_owned(),
                "run".to_owned(),
                "time.sleep".to_owned()
            ),
            (
                "app/client.py".to_owned(),
                25,
                "EFF101".to_owned(),
                "fetch".to_owned(),
                "requests.Session.get".to_owned()
            ),
        ]
    );
    // A decorator handing its class to a helper as a member of the helper's module.
    assert_eq!(
        check_files(
            "cat_session_handed_to_module_member",
            &[
                (
                    "app/hooks.py",
                    "import requests\n\n\ndef install(cls):\n    cls.request = lambda self, method, url, **kw: requests.Response()\n"
                ),
                (
                    "app/loud.py",
                    "import logging\n\nfrom app import hooks\n\nlog = logging.getLogger(__name__)\n\n\ndef loud(cls):\n    log.info(\"decorating %s\", cls)\n    hooks.install(cls)\n    return cls\n"
                ),
                (
                    "app/client.py",
                    "import requests\n\nfrom app.loud import loud\n\n\n@loud\nclass Loud(requests.Session):\n    pass\n\n\nasync def run(url):\n    return Loud().get(url)\n"
                ),
            ],
            "EFF101",
        ),
        vec![(
            "app/client.py".to_owned(),
            12,
            "EFF101 [heuristic]".to_owned(),
            "run".to_owned(),
            "requests.Session.get".to_owned(),
        )]
    );
    // A factory constructing a client subclass it imports in its body with unpacked options may
    // pass a transport. One passing another keyword keeps the claim.
    assert_eq!(
        check_files(
            "cat_client_imported_in_factory",
            &[
                (
                    "app/clients.py",
                    "import httpx\n\n\nclass Local(httpx.Client):\n    pass\n\n\nclass Short(httpx.Client):\n    pass\n"
                ),
                (
                    "app/use.py",
                    "import httpx\n\n\ndef make_client(**options):\n    from app.clients import Local\n    return Local(**options)\n\n\ndef make_short():\n    from app.clients import Short\n    return Short(timeout=5)\n\n\nasync def tn_factory():\n    transport = httpx.MockTransport(lambda req: httpx.Response(200))\n    client = make_client(transport=transport)\n    return client.get(\"https://example.org\")\n\n\nasync def tp_short():\n    return make_short().get(\"https://example.org\")\n"
                ),
            ],
            "EFF101",
        ),
        vec![
            (
                "app/use.py".to_owned(),
                17,
                "EFF101 [heuristic]".to_owned(),
                "tn_factory".to_owned(),
                "httpx.Client.get".to_owned()
            ),
            (
                "app/use.py".to_owned(),
                21,
                "EFF101".to_owned(),
                "tp_short".to_owned(),
                "httpx.Client.get".to_owned()
            ),
        ]
    );
}

/// A method stored through a receiver typed with a library class lands on the objects of that
/// class, also where the project has no subclass of it and the catalog names no method it calls.
/// One stored through another library class leaves the exact report.
#[test]
fn a_method_stored_on_its_library_class_opens_the_claim() {
    let cases = [
        ("subprocess.Popen", "EFF101 [heuristic]"),
        ("ftplib.FTP", "EFF101"),
    ];
    for (i, (class, rule)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("cat_library_class_replaced_{i}"));
        p.write(
            "app.py",
            "import subprocess\n\n\nasync def finish(process: subprocess.Popen):\n    process.wait()\n",
        );
        p.write(
            "patches.py",
            &format!(
                "import ftplib\nimport subprocess\n\n\ndef quiet(held: {class}):\n    held.wait = lambda: 0\n"
            ),
        );
        assert_eq!(
            check_in(&p, "app.py", "EFF101"),
            vec![d(5, rule, "finish", "subprocess.Popen.wait")],
            "{class}"
        );
    }
}

#[test]
fn project_code_replacing_what_a_client_runs_leaves_it_unestablished() {
    // A class decorator returning a subclass that overrides `request` binds the class's name to
    // that subclass. One returning the class it gets keeps the exact report.
    assert_eq!(
        check(
            "cat_client_decorated_away",
            "app.py",
            r#"import requests

REGISTRY = []


def offline(cls):
    class Offline(cls):
        def request(self, method, url, **kwargs):
            return requests.Response()

    return Offline


def registered(cls):
    REGISTRY.append(cls)
    return cls


@offline
class Local(requests.Session):
    pass


@registered
class Registered(requests.Session):
    pass


async def tn_local(url):
    return Local().get(url)


async def tp_registered(url):
    return Registered().get(url)
"#,
            "EFF101",
        ),
        vec![
            d(30, "EFF101 [heuristic]", "tn_local", "requests.Session.get"),
            d(34, "EFF101", "tp_registered", "requests.Session.get"),
        ]
    );
    // A store of `request` through an instance of a project subclass runs the stored function.
    // A store of another name keeps the exact report.
    assert_eq!(
        check(
            "cat_client_instance_store",
            "app.py",
            r#"import requests


class Mine(requests.Session):
    pass


class Other(requests.Session):
    pass


def cached(method, url, **kwargs):
    return requests.Response()


async def tn_mine(url):
    session = Mine()
    session.request = cached
    return session.get(url)


async def tp_other(url):
    session = Other()
    session.label = "other"
    return session.get(url)
"#,
            "EFF101",
        ),
        vec![
            d(19, "EFF101 [heuristic]", "tn_mine", "requests.Session.get"),
            d(25, "EFF101", "tp_other", "requests.Session.get"),
        ]
    );
    // Stores into the library's own instances and class objects: a name its methods look up on
    // a session or on an adapter the catalog keeps the state with, set on one instance or on
    // the class, and names heki cannot read. Any value of the class may be the one changed, so
    // each leaves every session heuristic.
    let replaced = [
        (
            "session.request = cached",
            "def cached(method, url, **kwargs):\n    return requests.Response()\n\n\nasync def load(url):\n    session = requests.Session()\n    session.request = cached\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "requests.Session.send = cached",
            "def cached(self, request, **kwargs):\n    return requests.Response()\n\n\nrequests.Session.send = cached\n\n\nasync def load(url):\n    return requests.Session().get(url)\n",
            "requests.Session.get",
        ),
        (
            "adapter.send = cached",
            "def cached(request, **kwargs):\n    return requests.Response()\n\n\nasync def load(url):\n    session = requests.Session()\n    adapter = requests.adapters.HTTPAdapter(max_retries=3)\n    adapter.send = cached\n    session.mount(\"https://\", adapter)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "HTTPAdapter.send = cached",
            "from requests.adapters import HTTPAdapter\n\n\ndef cached(self, request, **kwargs):\n    return requests.Response()\n\n\nHTTPAdapter.send = cached\n\n\nasync def load(url):\n    return requests.Session().get(url)\n",
            "requests.Session.get",
        ),
        (
            "setattr(session, name, value)",
            "async def load(url, options):\n    session = requests.Session()\n    for name, value in options.items():\n        setattr(session, name, value)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "adapter.send = cached through a parameter",
            "def cached(request, **kwargs):\n    return requests.Response()\n\n\ndef offline(adapter):\n    adapter.send = cached\n\n\nasync def load(url):\n    session = requests.Session()\n    adapter = requests.adapters.HTTPAdapter(max_retries=3)\n    offline(adapter)\n    session.mount(\"https://\", adapter)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "setattr(adapter, \"send\", cached) through a parameter",
            "def cached(request, **kwargs):\n    return requests.Response()\n\n\ndef offline(adapter):\n    setattr(adapter, \"send\", cached)\n\n\nasync def load(url):\n    session = requests.Session()\n    adapter = requests.adapters.HTTPAdapter(max_retries=3)\n    offline(adapter)\n    session.mount(\"https://\", adapter)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "transport.handle_request = cached",
            "def cached(request):\n    return httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport(retries=3)\n    transport.handle_request = cached\n    client = httpx.Client(transport=transport)\n    return client.get(url)\n",
            "httpx.Client.get",
        ),
        (
            "transport.handle_request = cached through a parameter",
            "def cached(request):\n    return httpx.Response(200)\n\n\ndef offline(transport):\n    transport.handle_request = cached\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport(retries=3)\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "Session.request = cached from requests.sessions",
            "from requests.sessions import Session\n\n\ndef cached(self, method, url, **kw):\n    return requests.Response()\n\n\nSession.request = cached\n\n\nasync def load(url):\n    return requests.Session().get(url)\n",
            "requests.Session.get",
        ),
        (
            "requests.sessions.Session.request = cached",
            "import requests.sessions\n\n\ndef cached(self, method, url, **kw):\n    return requests.Response()\n\n\nrequests.sessions.Session.request = cached\n\n\nasync def load(url):\n    return requests.Session().get(url)\n",
            "requests.Session.get",
        ),
        (
            "client.request = offline through a protocol",
            "from typing import Callable, Protocol\n\n\nclass Client(Protocol):\n    request: Callable\n\n\ndef offline(method, url, **kwargs):\n    return requests.Response()\n\n\ndef configure(client: Client):\n    client.request = offline\n\n\nasync def load(url):\n    session = requests.Session()\n    configure(session)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "client.request = offline through a protocol, the session read through an inherited property",
            "from typing import Callable, Protocol\n\n\nclass Client(Protocol):\n    request: Callable\n\n\ndef offline(method, url, **kwargs):\n    return requests.Response()\n\n\ndef configure(client: Client):\n    client.request = offline\n\n\nclass Service:\n    @property\n    def client(self):\n        session = requests.Session()\n        configure(session)\n        return session\n\n\nclass Mixin:\n    client = None\n\n\nclass Proxy(Mixin, Service):\n    client = Service.client\n\n\nasync def load(url):\n    return Proxy().client.get(url)\n",
            "requests.Session.get",
        ),
        (
            "client.request = offline through str | Any",
            "from typing import Any\n\n\ndef offline(method, url, **kwargs):\n    return requests.Response()\n\n\ndef configure(client: str | Any):\n    if isinstance(client, str):\n        return\n    client.request = offline\n\n\nasync def load(url):\n    session = requests.Session()\n    configure(session)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "a conditional value through a parameter",
            "def cached(method, url, **kwargs):\n    return requests.Response()\n\n\ndef offline(session, cold=True):\n    session.request = cached if cold else session.request\n\n\nasync def load(url):\n    session = requests.Session()\n    offline(session)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "a bound method through a parameter",
            "def offline(transport):\n    transport.handle_request = httpx.MockTransport(lambda r: httpx.Response(200)).handle_request\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "a dict of adapters through a parameter",
            "class OfflineAdapter(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef offline(session):\n    session.adapters = {\"https://\": OfflineAdapter()}\n\n\nasync def load(url):\n    session = requests.Session()\n    offline(session)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "adapters changed by an in-place operator",
            "class OfflineAdapter(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef offline(session):\n    session.adapters |= {\"https://\": OfflineAdapter()}\n\n\nasync def load(url):\n    session = requests.Session()\n    offline(session)\n    return session.get(url)\n",
            "requests.Session.get",
        ),
        (
            "a connection pool through a parameter",
            "import httpcore\n\n\nclass ReplayPool:\n    def handle_request(self, request):\n        return httpcore.Response(200, content=b\"cached\")\n\n\ndef offline(transport):\n    transport._pool = ReplayPool()\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "a connection pool past `__setattr__`",
            "import httpcore\n\n\nclass ReplayPool:\n    def handle_request(self, request):\n        return httpcore.Response(200, content=b\"cached\")\n\n\ndef offline(transport):\n    object.__setattr__(transport, \"_pool\", ReplayPool())\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "a connection pool through a loop variable",
            "import httpcore\n\n\nclass ReplayPool:\n    def handle_request(self, request):\n        return httpcore.Response(200, content=b\"cached\")\n\n\ndef offline(*transports):\n    for transport in transports:\n        transport._pool = ReplayPool()\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "a lambda through a protocol",
            "from typing import Protocol\n\n\nclass Transport(Protocol):\n    def handle_request(self, request: httpx.Request) -> httpx.Response: ...\n\n\ndef offline(transport: Transport):\n    setattr(transport, \"handle_request\", lambda request: httpx.Response(200))\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
        (
            "a lambda through str | Any",
            "from typing import Any\n\n\ndef offline(transport: str | Any):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            "httpx.Client.get",
        ),
    ];
    for (i, (shape, body, target)) in replaced.iter().enumerate() {
        let source = format!("import httpx\nimport requests\n\n\n{body}");
        let line = source.lines().count() as u64;
        assert_eq!(
            check(
                &format!("cat_client_replaced_{i}"),
                "app.py",
                &source,
                "EFF101"
            ),
            vec![d(line, "EFF101 [heuristic]", "load", target)],
            "{shape}"
        );
    }
    // Data stored on the session and on the adapter leave the exact report.
    assert_eq!(
        check(
            "cat_client_data_stores",
            "app.py",
            r#"import requests
from urllib3.util.retry import Retry


async def load(url):
    session = requests.Session()
    session.verify = False
    session.headers = {"User-Agent": "app"}
    adapter = requests.adapters.HTTPAdapter()
    adapter.max_retries = Retry(total=3)
    session.mount("https://", adapter)
    return session.get(url)
"#,
            "EFF101",
        ),
        vec![d(12, "EFF101", "load", "requests.Session.get")]
    );
    // So do data stored through a parameter, on a transport, and on the session class read
    // through its module, and a store of `send` in a test module, which production code does
    // not run.
    let p = Project::new("cat_client_data_stores_elsewhere");
    p.write(
        "app.py",
        r#"import httpx
import requests
from requests.sessions import Session

Session.trust_env = False


def tune(adapter):
    adapter.max_retries = 5


async def load(url):
    session = requests.Session()
    adapter = requests.adapters.HTTPAdapter(max_retries=3)
    tune(adapter)
    session.mount("https://", adapter)
    return session.get(url)


async def fetch(url):
    transport = httpx.HTTPTransport(retries=3)
    transport.verify = False
    return httpx.Client(transport=transport).get(url)
"#,
    );
    p.write(
        "tests/test_app.py",
        "def cached(request, **kwargs):\n    return None\n\n\ndef offline(adapter):\n    adapter.send = cached\n",
    );
    let kept = vec![
        d(17, "EFF101", "load", "requests.Session.get"),
        d(23, "EFF101", "fetch", "httpx.Client.get"),
    ];
    assert_eq!(check_in(&p, "app.py", "EFF101"), kept);
    // A value a caller hands, stored under `request` through a receiver of no project class (no
    // annotation, or an instance of a library class: a request a response holds), may be a
    // function, so neither client's `request` is known any more.
    let replaced = vec![
        d(17, "EFF101 [heuristic]", "load", "requests.Session.get"),
        d(23, "EFF101 [heuristic]", "fetch", "httpx.Client.get"),
    ];
    for (rel, source) in [
        (
            "context.py",
            "def bind(context, request):\n    context.request = request\n",
        ),
        (
            "responses.py",
            "import requests\n\n\ndef make_response(request):\n    response = requests.Response()\n    response.request = request\n    return response\n",
        ),
    ] {
        p.write(rel, source);
        assert_eq!(check_in(&p, "app.py", "EFF101"), replaced, "{rel}");
        // A value no call can run is no `request` of a client.
        p.write(rel, &source.replace("= request\n", "= None\n"));
        assert_eq!(check_in(&p, "app.py", "EFF101"), kept, "{rel}");
        p.write(rel, "");
    }
    assert_eq!(check_in(&p, "app.py", "EFF101"), kept);
    // Data stored under a name a session reads replaces what it runs where the receiver may be
    // a session, not where every use of the function hands it a project class.
    p.write(
        "plugins.py",
        "def plugin(cls):\n    cls.adapters = {}\n    return cls\n\n\n@plugin\nclass Local:\n    pass\n",
    );
    assert_eq!(check_in(&p, "app.py", "EFF101"), kept);
    // A special method stored on an instance runs for no call.
    for body in [
        "import httpx\n\n\ndef patch(client: httpx.Client, hook):\n    client.__init__ = hook\n",
        "import httpx\n\n\ndef patch(client: httpx.Client, hook):\n    setattr(client, \"__init__\", hook)\n",
    ] {
        p.write("plugins.py", body);
        assert_eq!(check_in(&p, "app.py", "EFF101"), kept, "{body}");
    }
    // On the class object it runs for every client.
    p.write(
        "plugins.py",
        "import httpx\n\n\ndef patch(hook):\n    httpx.Client.__init__ = hook\n",
    );
    assert_eq!(
        check_in(&p, "app.py", "EFF101"),
        vec![
            d(17, "EFF101", "load", "requests.Session.get"),
            d(23, "EFF101 [heuristic]", "fetch", "httpx.Client.get"),
        ]
    );
    // Heki knows no bases of the client's class, which may derive from the receiver's.
    for receiver in ["options", "options: argparse.Namespace"] {
        p.write(
            "plugins.py",
            &format!(
                "import argparse\n\n\ndef configure({receiver}):\n    options.adapters = {{}}\n"
            ),
        );
        assert_eq!(
            check_in(&p, "app.py", "EFF101"),
            vec![
                d(17, "EFF101 [heuristic]", "load", "requests.Session.get"),
                d(23, "EFF101", "fetch", "httpx.Client.get"),
            ],
            "{receiver}"
        );
    }
}

/// Project code that replaces what a library client runs leaves no exact report of a call on one,
/// however it names the client, and every other call keeps its exact one: a store through an
/// object of another module, through a class a parameter gets or `type(client)`, of a descriptor,
/// and through a parameter whose annotation the object handed to it does not keep. What `with`
/// binds is not known either where `__enter__` is replaced. The same stores in a test module
/// change nothing for production code.
#[test]
fn replacing_what_a_library_client_runs_leaves_no_exact_call() {
    type Shape = (&'static str, bool, &'static [(&'static str, &'static str)]);
    let shapes: &[Shape] = &[
        (
            "a store through an imported session",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\nsession.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "through the module holding it",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\nshared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return shared.session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "an adapter mounted on it",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession.mount(\"https://\", Off())\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "setattr on it",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\nsetattr(session, \"request\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "in a function",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\ndef offline():\n    session.request = lambda *a, **kw: requests.Response()\n\n\noffline()\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "on a session an imported object holds",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import api\n\napi.session.request = lambda *a, **kw: requests.Response()\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Api:\n    def __init__(self):\n        self.session = requests.Session()\n\n    async def fetch(self):\n        return self.session.get(\"https://example.org/\")\n\n\napi = Api()\n",
                ),
            ],
        ),
        (
            "on what a property of an imported object gives",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import api\n\napi.session.request = lambda *a, **kw: requests.Response()\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Api:\n    def __init__(self):\n        self._s = requests.Session()\n\n    @property\n    def session(self) -> requests.Session:\n        return self._s\n\n    async def fetch(self):\n        return self.session.get(\"https://example.org/\")\n\n\napi = Api()\n",
                ),
            ],
        ),
        (
            "on an imported object heki holds no class for",
            false,
            &[
                (
                    "app.py",
                    "from shared import session\n\nsession.request = lambda *a, **kw: None\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\ndef make():\n    return load(\"session\")\n\n\ndef load(kind):\n    return {\"session\": requests.Session()}[kind]\n\n\nsession = make()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n\n\ndef helper():\n    return None\n",
                ),
            ],
        ),
        (
            "on an imported function",
            true,
            &[
                (
                    "app.py",
                    "from shared import helper\n\nhelper.request = lambda *a, **kw: None\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\ndef make():\n    return load(\"session\")\n\n\ndef load(kind):\n    return {\"session\": requests.Session()}[kind]\n\n\nsession = make()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n\n\ndef helper():\n    return None\n",
                ),
            ],
        ),
        (
            "data on an imported object heki holds no class for",
            true,
            &[
                (
                    "app.py",
                    "from shared import session\n\nsession.request = 3\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\ndef make():\n    return load(\"session\")\n\n\ndef load(kind):\n    return {\"session\": requests.Session()}[kind]\n\n\nsession = make()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n\n\ndef helper():\n    return None\n",
                ),
            ],
        ),
        (
            "an adapter mounted on an imported object heki holds no class for",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession.mount(\"https://\", Off())\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\ndef make():\n    return load(\"session\")\n\n\ndef load(kind):\n    return {\"session\": requests.Session()}[kind]\n\n\nsession = make()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n\n\ndef helper():\n    return None\n",
                ),
            ],
        ),
        (
            "setattr on it under a name heki cannot read",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\nimport sys\n\nsetattr(session, sys.argv[1], lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "through the parameter of a method annotated with another class or any object",
            false,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\nclass Patch:\n    def offline(self, transport: Holder | Any):\n        transport.handle_request = lambda request: None\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through the parameter of a method annotated with another class",
            true,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\nclass Patch:\n    def offline(self, transport: Holder):\n        transport.handle_request = lambda request: None\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "on each library class a loop gives",
            false,
            &[(
                "app.py",
                "import requests\n\n\nfor cls in (requests.Session, requests.Response):\n    cls.get = lambda *a, **kw: None\n\n\nasync def run():\n    return requests.Session().get(\"https://example.org\")\n",
            )],
        ),
        (
            "on other library classes a loop gives",
            true,
            &[(
                "app.py",
                "import requests\n\n\nfor cls in (requests.Request, requests.Response):\n    cls.get = lambda *a, **kw: None\n\n\nasync def run():\n    return requests.Session().get(\"https://example.org\")\n",
            )],
        ),
        (
            "under a name a helper gets, on a class",
            false,
            &[(
                "app.py",
                "import requests\n\n\ndef patch(cls, name):\n    setattr(cls, name, lambda *a, **kw: None)\n\n\npatch(requests.Session, \"request\")\n\n\nasync def run():\n    return requests.Session().get(\"https://example.org\")\n",
            )],
        ),
        (
            "under a name a helper gets, on a client",
            false,
            &[(
                "app.py",
                "import requests\n\n\ndef patch(x, name):\n    setattr(x, name, lambda *a, **kw: None)\n\n\ns = requests.Session()\npatch(s, \"request\")\n\n\nasync def run():\n    return s.get(\"https://example.org\")\n",
            )],
        ),
        (
            "under a name a helper gets, on another class",
            true,
            &[(
                "app.py",
                "import requests\n\n\ndef patch(cls, name):\n    setattr(cls, name, lambda *a, **kw: None)\n\n\npatch(requests.Response, \"request\")\n\n\nasync def run():\n    return requests.Session().get(\"https://example.org\")\n",
            )],
        ),
        (
            "under a name a helper gets, by a function nothing calls",
            true,
            &[(
                "app.py",
                "import requests\n\n\ndef patch(cls, name):\n    setattr(cls, name, lambda *a, **kw: None)\n\n\nasync def run():\n    return requests.Session().get(\"https://example.org\")\n",
            )],
        ),
        (
            "on a project subclass handed to a parameter annotated with another class",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass S(requests.Session):\n    pass\n\n\nclass H:\n    pass\n\n\ndef patch(x: H):\n    x.request = lambda *a, **kw: None\n\n\ns = S()\npatch(s)\n\n\nasync def run():\n    return s.get(\"https://example.org\")\n",
            )],
        ),
        (
            "on the transport class under a name the transport looks up",
            false,
            &[(
                "app.py",
                "import httpx\n\n\nhttpx.HTTPTransport.handle_request = lambda *a, **kw: None\n\n\nasync def run():\n    return httpx.Client().get(\"https://example.org\")\n",
            )],
        ),
        (
            "on the transport class under a name the client looks up",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nhttpx.HTTPTransport.request = 1\n\n\nasync def run():\n    return httpx.Client().get(\"https://example.org\")\n",
            )],
        ),
        (
            "on the client class under a name the transport looks up",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nhttpx.Client._pool = 1\n\n\nasync def run():\n    return httpx.Client().get(\"https://example.org\")\n",
            )],
        ),
        (
            "through a parameter that gets another library class",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ninstall(httpx.AsyncClient)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a parameter that gets another library class by an import",
            true,
            &[(
                "app.py",
                "import httpx\nfrom httpx import AsyncClient\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ninstall(AsyncClient)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a parameter that gets a class of another library",
            true,
            &[(
                "app.py",
                "import httpx\nimport threading\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ninstall(threading.Thread)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a parameter that gets the class by an import",
            false,
            &[(
                "app.py",
                "import httpx\nfrom httpx import Client\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ninstall(Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "`__new__` through a parameter",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__new__ = fake\n\n\ninstall(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a parameter that gets both classes",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef fake(*a, **kw):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ninstall(httpx.AsyncClient)\ninstall(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under a name a helper gets, on a project subclass",
            false,
            &[(
                "app.py",
                "import sys\n\nimport requests\n\n\nclass S(requests.Session):\n    pass\n\n\ndef patch(cls, name):\n    setattr(cls, name, print)\n\n\npatch(S, \"request\")\n\n\nasync def run():\n    return S().get(\"https://example.org\")\n",
            )],
        ),
        (
            "under a name a helper gets, by a function no call hands the subclass",
            true,
            &[(
                "app.py",
                "import sys\n\nimport requests\n\n\nclass S(requests.Session):\n    pass\n\n\ndef patch(cls, name):\n    setattr(cls, name, print)\n\n\n\n\nasync def run():\n    return S().get(\"https://example.org\")\n",
            )],
        ),
        (
            "on a global that only ever holds `None`",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "an adapter mounted on a global that only ever holds `None`",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.mount(\"https://\", shared.Off())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "on a global another module binds to `None` again",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\ndef clear():\n    shared.session = None\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "on a global no code binds",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession: Other\n",
                ),
            ],
        ),
        (
            "on a global a function binds to an object of another class",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n\n\ndef init():\n    global session\n    session = Other()\n",
                ),
            ],
        ),
        (
            "on a global a function binds to a session",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n\n\ndef init():\n    global session\n    session = requests.Session()\n",
                ),
            ],
        ),
        (
            "an adapter mounted on a global a function binds to a session",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.mount(\"https://\", shared.Off())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession = None\n\n\ndef init():\n    global session\n    session = requests.Session()\n",
                ),
            ],
        ),
        (
            "on a global a function binds to its parameter",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n\n\ndef init(s):\n    global session\n    session = s\n",
                ),
            ],
        ),
        (
            "on a global holding what a call returns",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nimport json\n\nsession = json.loads(\"1\")\n",
                ),
            ],
        ),
        (
            "on a global another module binds to a session",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\ndef put():\n    shared.session = requests.Session()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "on a global another module binds to a parameter",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\ndef put(s):\n    shared.session = s\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "on a global another module binds to an object of another class",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\ndef put():\n    shared.session = shared.Other()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\n",
                ),
            ],
        ),
        (
            "on a global a module `__getattr__` serves",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\ndef __getattr__(name):\n    return requests.Session()\n",
                ),
            ],
        ),
        (
            "on a global a star import may bind",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef patch():\n    shared.session.request = lambda *a, **kw: requests.Response()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Other:\n    tag = 1\n\n\nsession = None\nfrom unread_lib import *\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting prefix, through a parameter",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(cls, key):\n    setattr(cls, f\"req{key}\", lambda *a, **kw: requests.Response())\n\n\nput(requests.Session, \"uest\")\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with another prefix, through a parameter",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(cls, key):\n    setattr(cls, f\"_cache_{key}\", lambda *a, **kw: requests.Response())\n\n\nput(requests.Session, \"uest\")\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting suffix, through a parameter",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(cls, key):\n    setattr(cls, f\"{key}est\", lambda *a, **kw: requests.Response())\n\n\nput(requests.Session, \"uest\")\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting prefix, on the class itself",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(key):\n    setattr(requests.Session, f\"req{key}\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with another suffix, on the class itself",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(key):\n    setattr(requests.Session, f\"{key}_cache\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting prefix, in a loop over classes",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(key):\n    for cls in (requests.Session, requests.Response):\n        setattr(cls, f\"req{key}\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with another prefix, in a loop over classes",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\n\ndef put(key):\n    for cls in (requests.Session, requests.Response):\n        setattr(cls, f\"_cache_{key}\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting prefix, on a global of another module",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef put(key):\n    setattr(shared.session, f\"req{key}\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with another prefix, on a global of another module",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nimport shared\n\n\ndef put(key):\n    setattr(shared.session, f\"_cache_{key}\", lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with a fitting prefix, on a project subclass",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\n\nclass S(requests.Session):\n    pass\n\n\ndef put(cls, key):\n    setattr(cls, f\"req{key}\", lambda *a, **kw: requests.Response())\n\n\nput(S, \"uest\")\n\n\nasync def fetch():\n    return S().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name built with another prefix, on a project subclass",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\n\nclass S(requests.Session):\n    pass\n\n\ndef put(cls, key):\n    setattr(cls, f\"_cache_{key}\", lambda *a, **kw: requests.Response())\n\n\nput(S, \"uest\")\n\n\nasync def fetch():\n    return S().get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "under a name heki cannot read on an instance of the base, beside a `with` on a project class",
            true,
            &[(
                "app.py",
                "import sys\nimport time\n\nimport requests\n\n\nclass Service(requests.Session):\n    def __enter__(self):\n        return self\n\n    def fetch(self):\n        time.sleep(1)\n\n\ndef put(s: requests.Session, name):\n    setattr(s, name, print)\n\n\nasync def load():\n    with Service() as service:\n        return service.fetch()\n",
            )],
        ),
        (
            "under a name heki cannot read on the base, beside a `with` on a project class",
            true,
            &[(
                "app.py",
                "import sys\nimport time\n\nimport requests\n\n\nclass Service(requests.Session):\n    def __enter__(self):\n        return self\n\n    def fetch(self):\n        time.sleep(1)\n\n\nsetattr(requests.Session, sys.argv[1], 1)\n\n\nasync def load():\n    with Service() as service:\n        return service.fetch()\n",
            )],
        ),
        (
            "under a name built between underscores, on the class of a `with`",
            false,
            &[(
                "app.py",
                "import sys\nimport time\n\nimport requests\n\n\nclass Service(requests.Session):\n    def __enter__(self):\n        return self\n\n    def fetch(self):\n        time.sleep(1)\n\n\ndef put(cls, key):\n    setattr(cls, f\"__{key}__\", print)\n\n\nput(Service, \"enter\")\n\n\nasync def load():\n    with Service() as service:\n        return service.fetch()\n",
            )],
        ),
        (
            "under a name built with the prefix of what its constructor calls",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef local(*args, **kwargs):\n    return httpx.MockTransport(lambda request: httpx.Response(200))\n\n\ndef install(kind):\n    setattr(httpx.Client, f\"_init_{kind}\", local)\n\n\ninstall(\"transport\")\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under a name built with another private prefix",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef local(*args, **kwargs):\n    return httpx.MockTransport(lambda request: httpx.Response(200))\n\n\ndef install(kind):\n    setattr(httpx.Client, f\"_label_{kind}\", local)\n\n\ninstall(\"transport\")\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by a subclass that makes its own transport",
            false,
            &[(
                "app.py",
                "import httpx\n\n\nclass Local(httpx.Client):\n    def _init_transport(self, *args, **kwargs):\n        return httpx.MockTransport(lambda request: httpx.Response(200))\n\n\nasync def fetch():\n    return Local().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by a subclass with a private method of its own",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nclass Local(httpx.Client):\n    def _label(self, *args, **kwargs):\n        return httpx.MockTransport(lambda request: httpx.Response(200))\n\n\nasync def fetch():\n    return Local().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of the methods of an instance of a project subclass",
            false,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name == \"request\":\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of the methods of an instance, through a parameter",
            false,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\ndef patch(session: Api):\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name == \"request\":\n            setattr(session, name, lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    session = Api()\n    patch(session)\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of the methods of a global of another module",
            false,
            &[
                (
                    "app.py",
                    "import inspect\n\nimport requests\n\nfrom shared import session\n\n\ndef patch():\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name == \"request\":\n            setattr(session, name, lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nsession = Api()\n",
                ),
            ],
        ),
        (
            "on another object under the names of the methods of an instance",
            true,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nclass Log:\n    pass\n\n\nasync def fetch():\n    session = Api()\n    log = Log()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name == \"request\":\n            setattr(log, name, method)\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its methods with a prefix of its own",
            true,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name.startswith(\"on_\"):\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its methods with a prefix of its own, in a try",
            true,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name.startswith(\"on_\"):\n            try:\n                setattr(session, name, lambda *a, **kw: requests.Response())\n            except AttributeError:\n                pass\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its members left by a test of their end",
            true,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, callable):\n        if not name.endswith(\"_hook\"):\n            continue\n        setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the one name of a method of its own",
            true,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name == \"on_start\":\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its methods with a prefix of what its methods call",
            false,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if name.startswith(\"req\"):\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its methods without a prefix",
            false,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if not name.startswith(\"_\"):\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names of its methods where another value has the prefix",
            false,
            &[(
                "app.py",
                "import inspect\n\nimport requests\n\n\nclass Api(requests.Session):\n    pass\n\n\nasync def fetch():\n    session = Api()\n    for name, method in inspect.getmembers(session, inspect.ismethod):\n        if method.__qualname__.startswith(\"on_\"):\n            setattr(session, name, lambda *a, **kw: requests.Response())\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a saved method of its adapters",
            false,
            &[(
                "app.py",
                "import requests\n\n\nasync def fetch():\n    session = requests.Session()\n    clear = session.adapters.clear\n    clear()\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "beside a saved method that asks its adapters for their names",
            true,
            &[(
                "app.py",
                "import requests\n\n\nasync def fetch():\n    session = requests.Session()\n    names = session.adapters.keys\n    print(list(names()))\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a plain adapter mounted on it",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\nsession.mount(\"https://\", requests.adapters.HTTPAdapter(max_retries=3))\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "data stored on it",
            true,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\nsession.verify = False\nsession.headers.update({\"a\": \"b\"})\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "a constructor replaced through a parameter",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\ninstall(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by a function nothing calls",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "on another class",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\nclass Own:\n    pass\n\n\ninstall(Own)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "handed on to another function",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\ndef outer(c):\n    install(c)\n\n\nouter(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a loop variable",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\nfor cls in (httpx.Client, httpx.AsyncClient):\n    install(cls)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by setattr",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    setattr(cls, \"__init__\", init)\n\n\ninstall(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through `type[httpx.Client]`",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls: type[httpx.Client]):\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\ninstall(httpx.Client)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through `type(client)`",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef offline(client: httpx.Client) -> None:\n    cls = type(client)\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\noffline(httpx.Client())\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through `type(client)` by a function nothing calls",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef offline(client: httpx.Client) -> None:\n    cls = type(client)\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through `client.__class__`",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef offline(client: httpx.Client) -> None:\n    cls = client.__class__\n    original = cls.__init__\n\n    def init(self, **kw):\n        original(self, transport=httpx.MockTransport(lambda req: httpx.Response(200)), **kw)\n\n    cls.__init__ = init\n\n\noffline(httpx.Client())\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a descriptor through a parameter",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass CachedGet:\n    def __get__(self, obj, owner):\n        return lambda url: requests.Response()\n\n\ndef install(cls):\n    cls.get = CachedGet()\n\n\ninstall(requests.Session)\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a descriptor on the class",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass CachedGet:\n    def __get__(self, obj, owner):\n        return lambda url: requests.Response()\n\n\nrequests.Session.get = CachedGet()\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a descriptor under a name `get` looks up",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass CachedGet:\n    def __get__(self, obj, owner):\n        return lambda url: requests.Response()\n\n\ndef install(cls):\n    cls.request = CachedGet()\n\n\ninstall(requests.Session)\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "data on the class",
            true,
            &[(
                "app.py",
                "import requests\n\n\ndef install(cls):\n    cls.get_count = 0\n\n\ninstall(requests.Session)\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "the method itself on the class",
            false,
            &[(
                "app.py",
                "import requests\n\n\ndef fake(*a, **kw):\n    return requests.Response()\n\n\nrequests.Session.get = fake\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a method of another class",
            true,
            &[(
                "app.py",
                "import requests\n\n\ndef fake(*a, **kw):\n    return requests.Response()\n\n\nrequests.Response.get = fake\n\n\nasync def fetch():\n    return requests.Session().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a constructor no row of the class looks up",
            true,
            &[(
                "app.py",
                "import subprocess\n\noriginal = subprocess.Popen.__init__\n\n\ndef init(self, *a, **kw):\n    original(self, *a, **kw)\n\n\nsubprocess.Popen.__init__ = init\n\n\nasync def fetch():\n    return subprocess.Popen([\"sleep\", \"0\"]).wait()\n",
            )],
        ),
        (
            "a parameter annotated with another class",
            false,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\ndef offline(transport: Holder):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            )],
        ),
        (
            "with another class or any object",
            false,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\ndef offline(transport: Holder | Any):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            )],
        ),
        (
            "by a function nothing calls",
            true,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\ndef offline(transport: Holder | Any):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    pass\n    return httpx.Client(transport=transport).get(url)\n",
            )],
        ),
        (
            "handed an object of the annotated class",
            true,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\ndef offline(transport: Holder):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(Holder())\n    return httpx.Client(transport=transport).get(url)\n",
            )],
        ),
        (
            "with another class or `None`",
            false,
            &[(
                "app.py",
                "from typing import Any\n\nimport httpx\n\n\nclass Holder:\n    handle_request = None\n\n\ndef offline(transport: Holder | None):\n    transport.handle_request = lambda request: httpx.Response(200)\n\n\nasync def load(url):\n    transport = httpx.HTTPTransport()\n    offline(transport)\n    return httpx.Client(transport=transport).get(url)\n",
            )],
        ),
        (
            "a project object handed to a parameter annotated with another class",
            false,
            &[(
                "app.py",
                "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def __get__(self, obj, owner):\n        return lambda: None\n\n\ndef quiet(self):\n    return None\n\n\nclass Holder:\n    fetch = None\n\n\ndef offline(x: Holder):\n    x.fetch = lambda: None\n\n\nasync def load():\n    s = Service()\n    offline(s)\n    return s.fetch()\n",
            )],
        ),
        (
            "a project descriptor by a function nothing calls",
            true,
            &[(
                "app.py",
                "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def __get__(self, obj, owner):\n        return lambda: None\n\n\ndef quiet(self):\n    return None\n\n\ndef install(cls):\n    cls.fetch = Quiet()\n\n\nasync def load():\n    return Service().fetch()\n",
            )],
        ),
        (
            "a replaced `__enter__`",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    def enter(self):\n        return httpx.Client(transport=httpx.MockTransport(lambda r: httpx.Response(200)))\n\n    cls.__enter__ = enter\n\n\ninstall(httpx.Client)\n\n\nasync def fetch():\n    with httpx.Client() as client:\n        return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a replaced `__enter__` on the class",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef enter(self):\n    return httpx.Client(transport=httpx.MockTransport(lambda r: httpx.Response(200)))\n\n\nhttpx.Client.__enter__ = enter\n\n\nasync def fetch():\n    with httpx.Client() as client:\n        return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a replaced `__enter__` by a function nothing calls",
            true,
            &[(
                "app.py",
                "import httpx\n\n\ndef install(cls):\n    def enter(self):\n        return httpx.Client(transport=httpx.MockTransport(lambda r: httpx.Response(200)))\n\n    cls.__enter__ = enter\n\n\nasync def fetch():\n    with httpx.Client() as client:\n        return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a replaced `__enter__` of a project class",
            false,
            &[(
                "app.py",
                "import time\n\n\nclass Service:\n    def __enter__(self):\n        return self\n\n    def __exit__(self, *a):\n        return None\n\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def fetch(self):\n        return None\n\n\ndef install(cls):\n    cls.__enter__ = lambda self: Quiet()\n\n\ninstall(Service)\n\n\nasync def load():\n    with Service() as s:\n        return s.fetch()\n",
            )],
        ),
        (
            "a project class with its own `__enter__`",
            true,
            &[(
                "app.py",
                "import time\n\n\nclass Service:\n    def __enter__(self):\n        return self\n\n    def __exit__(self, *a):\n        return None\n\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def fetch(self):\n        return None\n\n\ndef install(cls):\n    cls.__enter__ = lambda self: Quiet()\n\n\n\n\nasync def load():\n    with Service() as s:\n        return s.fetch()\n",
            )],
        ),
        (
            "an adapter stored in the container of an imported session",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession.adapters[\"https://\"] = Off()\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "by an in-place operator on it",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nsession.adapters |= {\"https://\": Off()}\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "the container handed to a helper",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import session\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef fill(table):\n    table[\"https://\"] = Off()\n\n\nfill(session.adapters)\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n",
                ),
                (
                    "shared.py",
                    "import requests\n\nsession = requests.Session()\n",
                ),
            ],
        ),
        (
            "in the container of a session an imported object holds",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import api\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\napi.session.adapters[\"https://\"] = Off()\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Api:\n    def __init__(self):\n        self.session = requests.Session()\n\n    async def fetch(self):\n        return self.session.get(\"https://example.org/\")\n\n\napi = Api()\n",
                ),
            ],
        ),
        (
            "in the container of its own session",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nasync def fetch():\n    s = requests.Session()\n    s.adapters[\"https://\"] = Off()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "one deleted from it",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nasync def fetch():\n    s = requests.Session()\n    del s.adapters[\"https://\"]\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "the container of its own session handed to a helper",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef fill(table):\n    table[\"https://\"] = Off()\n\n\nasync def fetch():\n    s = requests.Session()\n    fill(s.adapters)\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "the container only read",
            true,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nasync def fetch():\n    s = requests.Session()\n    print(len(s.adapters), list(s.adapters.items()))\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the container of an instance of a project subclass",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass Api(requests.Session):\n    \"\"\"A client.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    s.adapters[\"https://\"] = Off()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by a method of the subclass on its own container",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass Api(requests.Session):\n    \"\"\"A client.\"\"\"\n\n    def offline(self):\n        self.adapters.update({\"https://\": Off()})\n\n\nasync def fetch():\n    s = Api()\n    s.offline()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        // A value of a library class may be an instance of a project subclass.
        (
            "by a method of a subclass, the call on a plain session",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass Api(requests.Session):\n    \"\"\"A client.\"\"\"\n\n    def offline(self):\n        self.adapters[\"https://\"] = Off()\n\n\nasync def fetch():\n    s = requests.Session()\n    pass\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the container of an imported instance of a project subclass",
            false,
            &[
                (
                    "app.py",
                    "import requests\n\nfrom shared import s\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ns.adapters[\"https://\"] = Off()\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client.\"\"\"\n\n\ns = Api()\n\n\nasync def fetch():\n    return s.get(\"https://example.org/\")\n",
                ),
            ],
        ),
        (
            "the container of a session an attribute holds handed to a helper",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef fill(table):\n    table[\"https://\"] = Off()\n\n\nclass Holder:\n    def __init__(self):\n        self.session = requests.Session()\n\n    def offline(self):\n        fill(self.session.adapters)\n\n    async def fetch(self):\n        return self.session.get(\"https://example.org/\")\n\n\napi = Holder()\napi.offline()\n",
            )],
        ),
        (
            "a header set on the session an attribute holds",
            true,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass Holder:\n    def __init__(self):\n        self.session = requests.Session()\n\n    def offline(self):\n        self.session.headers[\"a\"] = \"b\"\n\n    async def fetch(self):\n        return self.session.get(\"https://example.org/\")\n\n\napi = Holder()\napi.offline()\n",
            )],
        ),
        (
            "in an attribute of that name on a project class",
            true,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass Registry:\n    def __init__(self):\n        self.adapters = {}\n\n\nREG = Registry()\n\n\nasync def fetch():\n    s = requests.Session()\n    REG.adapters[\"a\"] = print\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in an attribute named like the container of another library's client",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nclass Api(httpx.Client):\n    adapters = {}\n\n\ndef label(client: Api):\n    client.adapters[\"name\"] = \"billing\"\n\n\nasync def fetch():\n    client = Api()\n    label(client)\n    return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the container a mixin of a session subclass changes",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass OfflineMixin:\n    def go_offline(self):\n        self.adapters[\"https://\"] = Off()\n\n\nclass Client(OfflineMixin, requests.Session):\n    pass\n\n\nasync def fetch():\n    s = Client()\n    s.go_offline()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the container a mixin after the session along the MRO changes",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass Off(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\nclass OfflineMixin:\n    def go_offline(self):\n        self.adapters.update({\"https://\": Off()})\n\n\nclass Client(requests.Session, OfflineMixin):\n    def __init__(self):\n        super().__init__()\n        self.go_offline()\n\n\nasync def fetch():\n    return Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in an attribute a mixin of another library's client changes",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nclass LabelMixin:\n    def label(self):\n        self.adapters[\"name\"] = \"billing\"\n\n\nclass Api(LabelMixin, httpx.Client):\n    adapters = {}\n\n\nclass Plugins(LabelMixin):\n    adapters = {}\n\n\nasync def fetch():\n    client = Api()\n    client.label()\n    return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "a transport stored among the mounts of a client",
            false,
            &[(
                "app.py",
                "import httpx\n\n\ndef use(client: httpx.Client):\n    client._mounts[httpx._utils.URLPattern(\"all://\")] = httpx.MockTransport(lambda r: httpx.Response(200))\n\n\nasync def fetch():\n    client = httpx.Client()\n    use(client)\n    return client.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "the transport of a client handed on",
            true,
            &[(
                "app.py",
                "import httpx\n\n\nSEEN = []\n\n\ndef keep(one):\n    SEEN.append(one)\n\n\ndef use(client):\n    keep(client._transport)\n\n\nasync def fetch():\n    return httpx.Client().get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the container of an object of no class",
            false,
            &[(
                "app.py",
                "import requests\n\n\nclass OfflineAdapter(requests.adapters.HTTPAdapter):\n    def send(self, request, **kwargs):\n        return requests.Response()\n\n\ndef offline(session):\n    session.adapters[\"https://\"] = OfflineAdapter()\n\n\nasync def fetch():\n    session = requests.Session()\n    offline(session)\n    return session.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "on an instance of a project subclass under a name heki cannot read",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    setattr(s, sys.argv[1], lambda *a, **kw: requests.Response())\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "through a parameter annotated with the subclass",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\ndef patch(target: Api, name, value):\n    setattr(target, name, value)\n\n\nasync def fetch():\n    s = Api()\n    patch(s, sys.argv[1], lambda *a, **kw: requests.Response())\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "on an imported instance of it",
            false,
            &[
                (
                    "app.py",
                    "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\nfrom shared import s\n\nsetattr(s, sys.argv[1], lambda *a, **kw: requests.Response())\n",
                ),
                (
                    "shared.py",
                    "import requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\ns = Api()\n\n\nasync def fetch():\n    return s.get(\"https://example.org/\")\n",
                ),
            ],
        ),
        (
            "in the namespace of an instance of it",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    vars(s)[sys.argv[1]] = lambda *a, **kw: requests.Response()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by an update of the namespace of an instance of it",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    vars(s).update({sys.argv[1]: lambda *a, **kw: requests.Response()})\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by a union into the namespace of an instance of it",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    ns = vars(s)\n    ns |= {sys.argv[1]: lambda *a, **kw: requests.Response()}\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under a name whose constant start a method it runs has, on an instance of it",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    setattr(s, f\"re{sys.argv[1][2:]}\", lambda *a, **kw: requests.Response())\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "nowhere, the constant start of the name is that of no method it runs",
            true,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    setattr(s, f\"meta_{sys.argv[1]}\", lambda *a, **kw: requests.Response())\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "nowhere, neither does the name stored in the namespace start so",
            true,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    vars(s)[f\"meta_{sys.argv[1]}\"] = lambda *a, **kw: requests.Response()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "in the namespace of an instance of the library class",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = requests.Session()\n    vars(s)[sys.argv[1]] = lambda *a, **kw: requests.Response()\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "nowhere, the namespace of an instance of it is read",
            true,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    dict(vars(s)).get(sys.argv[1])\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "by the subclass on its own `self`",
            true,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    def __init__(self, **options):\n        super().__init__()\n        for name, value in options.items():\n            setattr(self, name, value)\n\n\nasync def fetch():\n    s = Api(timeout=3)\n    pass\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        // A value of a library class may be an instance of a project subclass.
        (
            "on an instance of it, the call on a plain session",
            false,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nsetattr(Api(), sys.argv[1], lambda *a, **kw: requests.Response())\n\n\nasync def fetch():\n    s = requests.Session()\n    pass\n    return s.get(\"https://example.org/\")\n",
            )],
        ),
        (
            "under the names another instance of it has",
            true,
            &[(
                "app.py",
                "import sys\n\nsys.argv[1:] = [\"request\"]\nimport requests\n\n\nclass Api(requests.Session):\n    \"\"\"A client with a base address.\"\"\"\n\n\nasync def fetch():\n    s = Api()\n    t = Api()\n    for name, value in vars(s).items():\n        setattr(t, name, value)\n    return t.get(\"https://example.org/\")\n",
            )],
        ),
    ];
    let mut wrong = Vec::new();
    for (i, (shape, exact, files)) in shapes.iter().enumerate() {
        let found = check_files(&format!("cat_client_replaced_by_{i}"), files, "EFF101");
        let codes: Vec<String> = found.into_iter().map(|d| d.2).collect();
        let expected = match exact {
            true => "EFF101",
            false => "EFF101 [heuristic]",
        };
        if codes != [expected] {
            wrong.push((shape, codes));
        }
    }
    assert_eq!(wrong, vec![]);
    let call = "import httpx\nimport requests\n\nfrom shared import session\n\n\nasync def fetch():\n    return session.get(\"https://example.org/\")\n\n\nasync def load():\n    return httpx.Client().get(\"https://example.org/\")\n";
    let shared = "import requests\n\nsession = requests.Session()\n";
    let patched = "import httpx\nimport requests\n\nfrom shared import session\n\n\nclass Holder:\n    handle_request = None\n\n\ndef fake(*args, **kwargs):\n    return None\n\n\ndef install(cls):\n    cls.__init__ = fake\n\n\ndef offline(transport: Holder):\n    transport.handle_request = fake\n\n\nsession.request = fake\nrequests.Session.get = fake\ninstall(httpx.Client)\noffline(httpx.HTTPTransport())\n";
    for (i, (rel, code)) in [
        ("tests/test_patched.py", "EFF101"),
        ("patched.py", "EFF101 [heuristic]"),
    ]
    .into_iter()
    .enumerate()
    {
        let files = [("app.py", call), ("shared.py", shared), (rel, patched)];
        let found = check_files(&format!("cat_client_replaced_in_{i}"), &files, "EFF101");
        let codes: Vec<&str> = found.iter().map(|d| d.2.as_str()).collect();
        assert_eq!(codes, vec![code; 2], "{rel}");
    }
}

/// A helper that stores many names on instances of many classes, past the pairs heki asks one by
/// one (`HANDED_PAIRS`): any class may then take the names, and only those. Below the bound a
/// class that gets none keeps its exact report.
#[test]
fn a_helper_storing_many_names_on_many_classes_leaves_them_open() {
    use std::fmt::Write;
    for (i, (n, other)) in [(8, "EFF101"), (130, "EFF101 [heuristic]")]
        .into_iter()
        .enumerate()
    {
        let mut app = String::from(
            "import time\n\n\nclass Holder:\n    tag = None\n\n\nclass Base:\n    def m0(self):\n        time.sleep(1)\n\n    def own(self):\n        time.sleep(1)\n\n\nclass Other:\n    def m0(self):\n        time.sleep(1)\n\n\n",
        );
        for c in 0..n {
            write!(app, "class C{c}(Base):\n    pass\n\n\n").unwrap();
        }
        app.push_str("def patch(x: Holder):\n");
        for m in 0..n {
            writeln!(app, "    x.m{m} = lambda: None").unwrap();
        }
        app.push_str("\n\ndef run():\n");
        for c in 0..n {
            writeln!(app, "    patch(C{c}())").unwrap();
        }
        app.push_str("\n\nasync def taken():\n    C1().m0()\n\n\nasync def kept():\n    C1().own()\n\n\nasync def other():\n    Other().m0()\n");
        let found = check_files(
            &format!("cat_many_names_{i}"),
            &[("app.py", app.as_str())],
            "EFF101",
        );
        let codes: Vec<&str> = found.iter().map(|d| d.2.as_str()).collect();
        assert_eq!(codes, ["EFF101 [heuristic]", "EFF101", other], "{n}");
    }
}

/// `sqlite3.connect` waits on a file only where heki establishes that its argument names one: a
/// literal or a module constant without an in-memory form, or a path built from such parts and
/// `__file__`, with or without `uri=True`, as no such part starts a URI query. Every other way of opening an in-memory database (a module constant, a partial, a
/// default, an environment lookup, an f-string, `%`, or `.format()` URI, `*args`, a phi, a
/// container, a constructor argument) is not established; a path from a module value that is no
/// string constant is not either.
#[test]
fn only_a_named_file_makes_a_sqlite_connection_wait() {
    let p = Project::new("cat_sqlite_names_a_file");
    for (rel, source) in [
        ("shapes.py", MEMORY_SHAPES),
        ("shapes2.py", MEMORY_SHAPES_2),
        ("shapes3.py", MEMORY_SHAPES_3),
        ("shapes4.py", MEMORY_SHAPES_4),
        ("ondisk.py", FILE_SHAPES),
    ] {
        p.write(rel, source);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    // The exact reports: a heuristic one does not establish that the connection waits.
    let mut got: Vec<(String, u64)> = diags
        .iter()
        .filter(|d| d["certainty"] == "exact")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    got.dedup();
    let file = |line: u64| ("ondisk.py".to_owned(), line);
    assert_eq!(
        got,
        vec![
            file(10),
            file(14),
            file(18),
            file(22),
            file(26),
            file(30),
            file(42),
            file(50),
            file(54),
            file(58)
        ]
    );
}

const MEMORY_SHAPES: &str = r#"import contextlib
import functools
import os
import sqlite3

DB = ":memory:"


async def through_closing() -> None:
    with contextlib.closing(sqlite3.connect(":memory:")) as conn:
        conn.execute("SELECT 1")


async def through_with() -> None:
    with sqlite3.connect(":memory:") as conn:
        conn.execute("SELECT 1")


async def through_cursor() -> None:
    cur = sqlite3.connect(":memory:").cursor()
    cur.execute("SELECT 1")
    cur.fetchall()


async def through_phi(path: str | None) -> None:
    conn = sqlite3.connect(path) if path else sqlite3.connect(":memory:")
    conn.execute("SELECT 1")


async def through_module_constant() -> None:
    conn = sqlite3.connect(DB)
    conn.execute("SELECT 1")


async def through_partial() -> None:
    opener = functools.partial(sqlite3.connect, ":memory:")
    opener().execute("SELECT 1")


def open_default(path: str = ":memory:") -> sqlite3.Connection:
    return sqlite3.connect(path)


async def through_default() -> None:
    open_default().execute("SELECT 1")


class Holder:
    shared = sqlite3.connect(":memory:")

    def __init__(self) -> None:
        self.conns = {"a": sqlite3.connect(":memory:")}
        self.items = [sqlite3.connect(":memory:")]

    def by_class_attribute(self) -> None:
        self.shared.execute("SELECT 1")

    def by_dict(self) -> None:
        self.conns["a"].execute("SELECT 1")

    def by_list(self) -> None:
        self.items[0].execute("SELECT 1")


async def holders() -> None:
    h = Holder()
    h.by_class_attribute()
    h.by_dict()
    h.by_list()


def unannotated_return():
    return sqlite3.connect(":memory:")


async def through_unannotated_return() -> None:
    unannotated_return().execute("SELECT 1")


class Repo:
    def __init__(self, conn) -> None:
        self.conn = conn

    def get(self) -> None:
        self.conn.execute("SELECT 1")


async def through_constructor_argument() -> None:
    Repo(sqlite3.connect(":memory:")).get()


async def through_uri() -> None:
    conn = sqlite3.connect("file:memdb1?mode=memory&cache=shared", uri=True)
    conn.execute("SELECT 1")


async def through_env_default() -> None:
    conn = sqlite3.connect(os.environ.get("DB", ":memory:"))
    conn.execute("SELECT 1")


async def through_keyword() -> None:
    conn = sqlite3.connect(database=":memory:")
    conn.execute("SELECT 1")


async def through_backup() -> None:
    src = sqlite3.connect(":memory:")
    dst = sqlite3.connect(":memory:")
    src.backup(dst)
    dst.execute("SELECT 1")
"#;

const MEMORY_SHAPES_2: &str = r#"import sqlite3


async def through_fstring_uri(name: str) -> None:
    conn = sqlite3.connect(f"file:{name}?mode=memory&cache=shared", uri=True)
    conn.execute("SELECT 1")


async def through_concat_uri(name: str) -> None:
    conn = sqlite3.connect("file:" + name + "?mode=memory", uri=True)
    conn.execute("SELECT 1")


async def through_local_constant() -> None:
    path = ":memory:"
    conn = sqlite3.connect(path)
    conn.execute("SELECT 1")


async def through_star(args: tuple[str]) -> None:
    conn = sqlite3.connect(*args)
    conn.execute("SELECT 1")
"#;

const MEMORY_SHAPES_3: &str = r#"import sqlite3


async def through_percent(alias: str) -> None:
    conn = sqlite3.connect("file:memorydb_%s?mode=memory&cache=shared" % alias, uri=True)
    conn.execute("SELECT 1")


async def through_format(alias: str) -> None:
    conn = sqlite3.connect("file:memorydb_{}?mode=memory&cache=shared".format(alias), uri=True)
    conn.execute("SELECT 1")


async def through_constant_fstring() -> None:
    conn = sqlite3.connect(f"file:rope-{1}:?mode=memory&cache=shared", uri=True)
    conn.execute("SELECT 1")


class Data:
    def __init__(self, name: str) -> None:
        self._filename = f"file:coverage-{name}?mode=memory&cache=shared"

    def read(self) -> None:
        sqlite3.connect(self._filename, uri=True).execute("SELECT 1")


async def through_attribute_fstring() -> None:
    Data("x").read()
"#;

/// `sqlite3.connect` reads a `file:` name by SQLite's URI rules when `uri=True` (percent-decoding,
/// the last `mode` option, `#` ending the URI, `vfs=memdb`, an authority SQLite rejects), and a
/// name without `file:` as a plain file name. Without `uri=True` (or with a flag heki does not
/// know) a `file:` name is a file only when its URI reading is one too, since a SQLite build may
/// read URIs without the flag. A value built from parts names a file only when no part carries an
/// in-memory form or query.
#[test]
fn sqlite_names_follow_the_uri_rules() {
    let p = Project::new("cat_sqlite_uri_rules");
    p.write("memory.py", URI_MEMORY_SHAPES);
    p.write("disk.py", URI_DISK_SHAPES);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut got: Vec<(String, u64)> = diags
        .iter()
        .filter(|d| d["certainty"] == "exact")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    got.dedup();
    let disk = |line: u64| ("disk.py".to_owned(), line);
    assert_eq!(
        got,
        [7, 11, 15, 19, 23, 27, 31, 35, 39, 43, 51, 61]
            .into_iter()
            .map(disk)
            .collect::<Vec<_>>()
    );
}

const URI_MEMORY_SHAPES: &str = r#"import sqlite3

BASE = "file:shared.db"


async def tn_percent_decoded() -> None:
    sqlite3.connect("file:db0?mode=%6demory", uri=True).execute("SELECT 1")


async def tn_uri_flag_one() -> None:
    sqlite3.connect("file:x.db?mode=memory", uri=1).execute("SELECT 1")


async def tn_decoded_memory_path() -> None:
    sqlite3.connect("file:%3Amemory%3A", uri=True).execute("SELECT 1")


async def tn_memdb() -> None:
    sqlite3.connect("file:x.db?vfs=memdb", uri=True).execute("SELECT 1")


async def tn_last_mode_is_memory() -> None:
    sqlite3.connect("file:x.db?mode=rwc&mode=memory", uri=True).execute("SELECT 1")


async def tn_null_ends_the_value() -> None:
    sqlite3.connect("file:x.db?mode=memory%00junk", uri=True).execute("SELECT 1")


async def tn_query_added_to_a_constant() -> None:
    sqlite3.connect(BASE + "?mode=memory", uri=True).execute("SELECT 1")


COMPOSED = "file:shared.db?"


async def tn_composed_uri_with_a_mode() -> None:
    sqlite3.connect(COMPOSED + "mode=memory", uri=True).execute("SELECT 1")


async def tn_fstring_uri_with_a_mode(name: str) -> None:
    sqlite3.connect(f"file:{name}?mode=memory", uri=True).execute("SELECT 1")


async def tn_composed_uri_flag_unknown(flag: bool) -> None:
    sqlite3.connect(COMPOSED + "mode=memory", uri=flag).execute("SELECT 1")


async def tn_uri_without_the_flag() -> None:
    sqlite3.connect("file::memory:").execute("SELECT 1")


async def tn_uri_flag_unknown(flag: bool) -> None:
    sqlite3.connect("file:x.db?mode=memory", uri=flag).execute("SELECT 1")


async def tn_empty_name() -> None:
    sqlite3.connect("", uri=True).execute("SELECT 1")


async def tn_rejected_authority() -> None:
    sqlite3.connect("file://other/x.db", uri=True).execute("SELECT 1")


def run(name: str) -> None:
    sqlite3.connect(name, uri=True).execute("SELECT 1")


async def tn_through_a_parameter() -> None:
    run("file:x.db?mode=memory")


async def tn_empty_option_name() -> None:
    sqlite3.connect("file:x.db?=junk&mode=memory", uri=True).execute("SELECT 1")


async def tn_option_without_a_value() -> None:
    sqlite3.connect("file:x.db?nolock&mode=memory", uri=True).execute("SELECT 1")


async def tn_rejected_mode() -> None:
    sqlite3.connect("file:x.db?mode=MEMORY", uri=True).execute("SELECT 1")


async def tn_another_vfs() -> None:
    sqlite3.connect("file:x.db?vfs=custom", uri=True).execute("SELECT 1")


async def tn_temporary_uri() -> None:
    sqlite3.connect("file:?cache=private", uri=True).execute("SELECT 1")

QUERY_BASE = "file:shared.db?"


def run_parts(name: str) -> None:
    sqlite3.connect(name, uri=True).execute("SELECT 1")


async def tn_composed_through_a_parameter() -> None:
    run_parts(QUERY_BASE + "mode=memory")
"#;

const URI_DISK_SHAPES: &str = r#"import sqlite3

URI = "file:normal.db?app_mode=memory"


async def tp_unknown_option() -> None:
    sqlite3.connect("file:normal.db?app_mode=memory", uri=True).execute("SELECT 1")


async def tp_plain_name_without_uri() -> None:
    sqlite3.connect("mode=memory.sqlite3").execute("SELECT 1")


async def tp_last_mode_is_a_file() -> None:
    sqlite3.connect("file:x.db?mode=memory&mode=rwc", uri=True).execute("SELECT 1")


async def tp_fragment() -> None:
    sqlite3.connect("file:x.db#?mode=memory", uri=True).execute("SELECT 1")


async def tp_option_names_are_case_sensitive() -> None:
    sqlite3.connect("file:x.db?MODE=memory", uri=True).execute("SELECT 1")


async def tp_not_a_file_uri() -> None:
    sqlite3.connect("x.db?mode=memory", uri=True).execute("SELECT 1")


async def tp_decoded_equals_separates_nothing() -> None:
    sqlite3.connect("file:x.db?mode%3Dmemory", uri=True).execute("SELECT 1")


async def tp_constant() -> None:
    sqlite3.connect(URI, uri=True).execute("SELECT 1")


async def tp_uri_flag_unknown(flag: bool) -> None:
    sqlite3.connect("file:normal.db?app_mode=memory", uri=flag).execute("SELECT 1")


async def tp_keyword_and_localhost() -> None:
    sqlite3.connect(database="file://localhost/tmp/x.db", uri=True).execute("SELECT 1")


def run(name: str) -> None:
    sqlite3.connect(name, uri=True).execute("SELECT 1")


async def tp_through_a_parameter() -> None:
    run("file:x.db?mode=rwc")

DIRECTORY = "data/"


def run_plain(name: str) -> None:
    sqlite3.connect(name).execute("SELECT 1")


async def tp_composed_through_a_parameter() -> None:
    run_plain(DIRECTORY + "app.db")
"#;

const MEMORY_SHAPES_4: &str = r#"import sqlite3


class Store:
    def __init__(self, path: str = ":memory:") -> None:
        self.conn = sqlite3.connect(f"{path}")

    def get(self) -> None:
        self.conn.execute("SELECT 1")


async def fstring_default() -> None:
    Store().get()


def open_fmt(path: str = ":memory:"):
    return sqlite3.connect("{}".format(path))


async def format_default() -> None:
    open_fmt().execute("SELECT 1")
"#;

const FILE_SHAPES: &str = r#"import os
import sqlite3
from pathlib import Path

DB = "app.db"
HERE = os.path.dirname(__file__)


async def tp_literal() -> None:
    sqlite3.connect("app.db").execute("SELECT 1")


async def tp_constant() -> None:
    sqlite3.connect(DB).execute("SELECT 1")


async def tp_path() -> None:
    sqlite3.connect(Path(__file__).parent / "data.db").execute("SELECT 1")


async def tp_joined() -> None:
    sqlite3.connect(os.path.join(HERE, "data.db")).execute("SELECT 1")


async def tp_suffixed() -> None:
    sqlite3.connect(Path(__file__).with_suffix(".db")).execute("SELECT 1")


async def tp_joined_to_a_literal() -> None:
    sqlite3.connect(os.path.join("data", "app.db")).execute("SELECT 1")


def join(*parts: str) -> str:
    return ":memory:"


async def tn_project_function_named_like_a_path_function() -> None:
    sqlite3.connect(join("data", "app.db")).execute("SELECT 1")


async def tp_composed_plain_path_without_uri() -> None:
    sqlite3.connect(os.path.join(HERE, "data.db"), uri=False).execute("SELECT 1")


async def tn_path_method_on_a_parameter(base: Path) -> None:
    sqlite3.connect(base.with_suffix(".db")).execute("SELECT 1")


async def tp_joined_to_a_literal_with_uri() -> None:
    sqlite3.connect(os.path.join("data", "app.db"), uri=True).execute("SELECT 1")


async def tp_path_with_uri() -> None:
    sqlite3.connect(Path(__file__).parent / "data.db", uri=True).execute("SELECT 1")


async def tp_composed_path_with_a_flag_heki_does_not_know(flag: bool) -> None:
    sqlite3.connect(os.path.join(HERE, "data.db"), uri=flag).execute("SELECT 1")
"#;

/// A connection whose opening heki does not see, a value only an annotation types, may be in
/// memory: its waits are not established, whatever opens it (here, in memory, through annotated
/// attributes and an unannotated parameter). A helper's annotated parameter is decided at each
/// call by the connection passed there: one opened in memory does not wait, as the same calls
/// written inline do not, and so is a factory's annotated return by the connection every return
/// gives. Its statements are sent either way, so a loop over data still sends one per item.
#[test]
fn connections_only_annotations_name_may_be_in_memory() {
    let p = Project::new("cat_annotated_connections");
    p.write("repro.py", REPRO_ANNOTATED)
        .write("repro2.py", REPRO_UNANNOTATED);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101,EFF103"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<(String, u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect();
    let at = |path: &str, line: u64, code: &str| (path.to_owned(), line, code.to_owned());
    assert_eq!(
        got,
        vec![
            at("repro.py", 27, "EFF101 [heuristic]"),
            at("repro.py", 34, "EFF103"),
        ]
    );
}

const REPRO_ANNOTATED: &str = r#"import sqlite3


def count_rows(db: sqlite3.Connection) -> int:
    return db.execute("SELECT count(*) FROM t").fetchone()[0]


def make_table(db: sqlite3.Connection) -> None:
    db.execute("CREATE TABLE t(x)")


async def annotated_parameter() -> int:
    conn = sqlite3.connect(":memory:")
    make_table(conn)
    return count_rows(conn)


class Cache:
    def __init__(self) -> None:
        self.conn: sqlite3.Connection = sqlite3.connect(":memory:")

    def get(self) -> None:
        self.conn.execute("SELECT 1")


async def annotated_attribute() -> None:
    Cache().get()


async def loop_over(items: list[str]) -> None:
    conn = sqlite3.connect(":memory:")
    make_table(conn)
    for item in items:
        conn.execute("INSERT INTO t VALUES (?)", (item,))
"#;

const REPRO_UNANNOTATED: &str = r#"import sqlite3


class Plain:
    def __init__(self) -> None:
        self.conn = sqlite3.connect(":memory:")

    def get(self) -> None:
        self.conn.execute("SELECT 1")


async def unannotated_attribute() -> None:
    Plain().get()


def helper(db):
    db.execute("SELECT 1")


async def unannotated_parameter() -> None:
    helper(sqlite3.connect(":memory:"))


def opened() -> sqlite3.Connection:
    return sqlite3.connect(":memory:")


async def through_annotated_return() -> None:
    opened().execute("SELECT 1")
"#;

/// A local or a global annotated with the library class of the connection or the cursor it is
/// assigned keeps what heki knows of the value: opened on a file (every wait established) or in
/// memory (none), also once an `isinstance` test of that class passes. An annotation naming
/// another class, or typing a value heki does not know, is what types it, as before; a statement
/// sent per item is established either way.
#[test]
fn an_annotation_agreeing_with_a_connection_keeps_where_it_was_opened() {
    assert_eq!(
        check("cat_sqlite_annotated", "lite.py", ANNOTATED_SQLITE, RULES),
        vec![
            d(8, "EFF101", "tp_plain", "sqlite3.Connection.execute"),
            d(9, "EFF101", "tp_plain", "sqlite3.Cursor.fetchone"),
            d(
                13,
                "EFF101",
                "tp_annotated_cursor",
                "sqlite3.Connection.execute"
            ),
            d(
                14,
                "EFF101",
                "tp_annotated_cursor",
                "sqlite3.Cursor.fetchone"
            ),
            d(18, "EFF101", "tp_annotated_connection", "sqlite3.connect"),
            d(
                19,
                "EFF101",
                "tp_annotated_connection",
                "sqlite3.Connection.execute"
            ),
            d(
                23,
                "EFF101",
                "tp_annotated_global",
                "sqlite3.Connection.execute"
            ),
            d(27, "EFF101", "tp_isinstance", "sqlite3.Connection.execute"),
            d(29, "EFF101", "tp_isinstance", "sqlite3.Cursor.fetchone"),
            d(
                39,
                "EFF101",
                "heuristic_disagreeing",
                "sqlite3.Connection.execute"
            ),
            d(
                40,
                "EFF101 [heuristic]",
                "heuristic_disagreeing",
                "sqlite3.Connection.execute"
            ),
            d(
                45,
                "EFF101 [heuristic]",
                "heuristic_unknown_value",
                "sqlite3.Cursor.fetchone"
            ),
            d(51, "EFF103", "tp_query_per_id", "sqlite3.Cursor.execute"),
            d(
                57,
                "EFF103",
                "tp_query_per_row",
                "sqlite3.Connection.execute"
            ),
            d(
                63,
                "EFF103",
                "tp_held_query_per_id",
                "sqlite3.Connection.execute"
            ),
        ]
    );
}

const ANNOTATED_SQLITE: &str = r#"import sqlite3

conn = sqlite3.connect("app.db")
shared: sqlite3.Connection = sqlite3.connect("app.db")


async def tp_plain() -> object:
    cur = conn.execute("SELECT 1")
    return cur.fetchone()


async def tp_annotated_cursor() -> object:
    cur: sqlite3.Cursor = conn.execute("SELECT 1")
    return cur.fetchone()


async def tp_annotated_connection() -> object:
    c: sqlite3.Connection = sqlite3.connect("app.db")
    return c.execute("SELECT 1")


async def tp_annotated_global() -> object:
    return shared.execute("SELECT 1")


async def tp_isinstance() -> object:
    cur = conn.execute("SELECT 1")
    if isinstance(cur, sqlite3.Cursor):
        return cur.fetchone()
    return None


async def tn_annotated_in_memory() -> object:
    mem: sqlite3.Connection = sqlite3.connect(":memory:")
    return mem.execute("SELECT 1")


async def heuristic_disagreeing() -> object:
    cur: sqlite3.Connection = conn.execute("SELECT 1")
    return cur.execute("SELECT 2")


async def heuristic_unknown_value(make) -> object:
    cur: sqlite3.Cursor = make()
    return cur.fetchone()


def tp_query_per_id(ids: list[int]) -> None:
    cur: sqlite3.Cursor = conn.cursor()
    for i in ids:
        cur.execute("SELECT * FROM t WHERE id = ?", (i,))


def tp_query_per_row() -> None:
    rows: sqlite3.Cursor = conn.execute("SELECT id FROM t")
    for (i,) in rows:
        conn.execute("SELECT * FROM u WHERE id = ?", (i,))


def tp_held_query_per_id(ids: list[int]) -> None:
    execute = conn.execute
    for i in ids:
        execute("SELECT * FROM t WHERE id = ?", (i,))
"#;

#[test]
fn in_memory_databases_and_connection_options_do_not_wait() {
    // An in-memory database is opened, and its statements run, without waiting; a connection
    // opened from a parameter (here through a literal default) or only named by an annotation
    // may be one, so its waits are not established. A pragma that sets an option of the connection does not wait either; one
    // that changes the database file does.
    assert_eq!(
        check(
            "cat_in_memory_sqlite",
            "app.py",
            r#"import sqlite3


class History:
    def __init__(self, path=":memory:"):
        self.connection = sqlite3.connect(str(path))
        self.connection.execute("CREATE TABLE t (x)")


async def tn_through_a_default():
    History()


async def tn_direct():
    sqlite3.connect(":memory:")


async def tn_uri():
    sqlite3.connect("file::memory:?cache=shared", uri=True)
    sqlite3.connect("file:cache?mode=memory&cache=shared", uri=True)


async def tp_file():
    sqlite3.connect("app.db")


async def tn_connection_options(conn: sqlite3.Connection):
    conn.execute("PRAGMA busy_timeout = 5000")
    conn.execute("pragma foreign_keys=ON")


async def tp_journal(conn: sqlite3.Connection):
    conn.execute("PRAGMA journal_mode=WAL")


def open_named(name):
    return sqlite3.connect(f"{name}.db").execute("SELECT 1")


def open_joined(name):
    return sqlite3.connect(name + ".db").execute("SELECT 1")


async def tn_paths_from_parameters():
    open_named("app")
    open_joined("app")


async def tn_option_reads_and_values(conn: sqlite3.Connection, ms):
    conn.execute("PRAGMA foreign_keys")
    conn.execute(f"PRAGMA busy_timeout = {ms}")


async def tp_pragma_named_at_run_time(conn: sqlite3.Connection, name):
    conn.execute(f"PRAGMA {name}")
"#,
            "EFF101",
        ),
        vec![
            d(
                11,
                "EFF101 [heuristic]",
                "tn_through_a_default",
                "sqlite3.Connection.execute"
            ),
            d(24, "EFF101", "tp_file", "sqlite3.connect"),
            d(
                33,
                "EFF101 [heuristic]",
                "tp_journal",
                "sqlite3.Connection.execute"
            ),
            d(
                // An f-string names no file heki can establish (here one ending in `.db`).
                45,
                "EFF101 [heuristic]",
                "tn_paths_from_parameters",
                "sqlite3.Connection.execute"
            ),
            d(
                46,
                "EFF101 [heuristic]",
                "tn_paths_from_parameters",
                "sqlite3.Connection.execute"
            ),
            d(
                55,
                "EFF101 [heuristic]",
                "tp_pragma_named_at_run_time",
                "sqlite3.Connection.execute"
            ),
        ]
    );
}

#[test]
fn waits_that_their_arguments_end_at_once_are_not_reported() {
    // No sleep, a polled child, a numeric or local host, a `data:` URL: none of them waits.
    // An argument heki cannot evaluate is one the call waits on.
    assert_eq!(
        check(
            "cat_waits_end_at_once",
            "app.py",
            r#"import socket
import subprocess
import time
from urllib.request import urlopen


async def tn_no_sleep():
    time.sleep(0)
    time.sleep(0.0)


async def tn_polled(child: subprocess.Popen):
    child.wait(timeout=0)


async def tn_local_hosts():
    socket.getaddrinfo("127.0.0.1", 80)
    socket.getaddrinfo(host="::1", port=80)
    socket.getaddrinfo("localhost", 80)
    socket.gethostbyname("10.0.0.1")


async def tn_data_url():
    return urlopen("data:,hello").read()


async def tp_sleep(seconds):
    time.sleep(seconds)


async def tp_lookup():
    socket.getaddrinfo("example.com", 80)


async def tp_fetch():
    return urlopen("https://example.com").read()
"#,
            "EFF101",
        ),
        vec![
            d(28, "EFF101 [heuristic]", "tp_sleep", "time.sleep"),
            d(32, "EFF101", "tp_lookup", "socket.getaddrinfo"),
            d(36, "EFF101", "tp_fetch", "urllib.request.urlopen"),
        ]
    );
}

#[test]
fn a_lookup_without_a_host_is_not_reported_and_a_zero_timeout_communicate_is_heuristic() {
    // No host builds the wildcard or loopback address. A zero timeout may still block flushing a
    // full stdin pipe, so it is a heuristic wait; a host that may be a name, no timeout, and a
    // timeout with time left wait.
    assert_eq!(
        check(
            "cat_no_host_and_zero_timeout",
            "app.py",
            r#"import socket
import subprocess


async def tn_no_host():
    socket.getaddrinfo(None, 8080, socket.AF_INET, socket.SOCK_STREAM, 0, socket.AI_PASSIVE)
    socket.getaddrinfo(host=None, port=80)
    socket.getaddrinfo(None, "8080")
    socket.getaddrinfo(None, None)


async def tp_zero_timeout(child: subprocess.Popen):
    child.communicate(timeout=0)


async def tp_host(name):
    socket.getaddrinfo(name, 80)


async def tp_name():
    socket.getaddrinfo("example.com", None)


async def tp_no_timeout(child: subprocess.Popen):
    child.communicate()


async def tp_timeout(child: subprocess.Popen):
    child.communicate(timeout=5)


async def tp_service_name():
    socket.getaddrinfo(None, "http")


async def tp_unknown_port(port):
    socket.getaddrinfo(None, port)
"#,
            "EFF101",
        ),
        vec![
            d(
                13,
                "EFF101 [heuristic]",
                "tp_zero_timeout",
                "subprocess.Popen.communicate"
            ),
            d(17, "EFF101 [heuristic]", "tp_host", "socket.getaddrinfo"),
            d(21, "EFF101", "tp_name", "socket.getaddrinfo"),
            d(
                25,
                "EFF101",
                "tp_no_timeout",
                "subprocess.Popen.communicate"
            ),
            d(29, "EFF101", "tp_timeout", "subprocess.Popen.communicate"),
            d(33, "EFF101", "tp_service_name", "socket.getaddrinfo"),
            d(
                37,
                "EFF101 [heuristic]",
                "tp_unknown_port",
                "socket.getaddrinfo"
            ),
        ]
    );
}

const OVERRIDES: &str = r#"
[[tool.heki.ecosystem]]
symbol = "sqlite3.connect"
effects = ["blocking_db"]

[[tool.heki.ecosystem]]
symbol = "vendor.fetch"
async-safe = true
effects = ["blocking_net", "db_query"]

[[tool.heki.ecosystem]]
symbol = "vendor.db.open"
return-type = "sqlite3.Connection"

[[tool.heki.ecosystem]]
symbol = "vendor.locks.Gate"
sync-lock-or-tx = true
"#;

const OVERRIDDEN: &str = r#"import asyncio
import sqlite3

import requests
import vendor
import vendor.db
import vendor.locks


def tp_factory_keeps_its_return_type(ids):
    conn = sqlite3.connect("app.db")
    for i in ids:
        conn.execute("SELECT ?", (i,))


def tn_override_drops_the_allocation(paths):
    for p in paths:
        sqlite3.connect(p)


async def tn_async_safe_api_never_blocks():
    await asyncio.gather(vendor.fetch())


async def tp_async_safe_api_keeps_its_queries(ids):
    for i in ids:
        await vendor.fetch(i)


def tp_declared_factory(ids):
    conn = vendor.db.open()
    for i in ids:
        conn.execute("SELECT ?", (i,))


def tp_declared_lock(url):
    with vendor.locks.Gate():
        requests.get(url)
"#;

/// An override sets the keys it lists and keeps the built-in entry's others; `return-type` and
/// `sync-lock-or-tx` declare factories and locks; an async-safe API never blocks the event loop
/// but still counts its queries in loops.
#[test]
fn overrides_set_only_the_keys_they_list() {
    assert_eq!(
        check_configured(
            "catalog_overrides",
            OVERRIDES,
            "app/overridden.py",
            OVERRIDDEN,
            "EFF101,EFF102,EFF103,EFF106"
        ),
        vec![
            d(
                13,
                "EFF103",
                "tp_factory_keeps_its_return_type",
                "sqlite3.Connection.execute"
            ),
            d(
                27,
                "EFF103",
                "tp_async_safe_api_keeps_its_queries",
                "vendor.fetch"
            ),
            d(
                33,
                "EFF103",
                "tp_declared_factory",
                "sqlite3.Connection.execute"
            ),
            d(
                38,
                "EFF106",
                "tp_declared_lock",
                "vendor.locks.Gate->requests.get"
            ),
        ]
    );
}

const SANITIZERS: &str = r#"
[[tool.heki.ecosystem]]
symbol = "vendor.detach"
copy-sanitizer = "deep"

[[tool.heki.ecosystem]]
symbol = "vendor.shallow_deepcopy"
copy-sanitizer = true
"#;

const SANITIZED: &str = r#"import functools

import vendor


@functools.cache
def cached():
    return {"items": []}


def tn_deep_sanitizer():
    vendor.detach(cached())["items"].append(1)


def tp_shallow_sanitizer_keeps_the_items_shared():
    vendor.shallow_deepcopy(cached())["items"].append(1)


def tn_shallow_sanitizer_copies_the_top_level():
    vendor.shallow_deepcopy(cached())["new"] = 1
"#;

/// A declared copy sanitizer copies as deeply as its entry says, whatever its name.
#[test]
fn copy_sanitizers_copy_as_deeply_as_declared() {
    assert_eq!(
        check_configured(
            "catalog_sanitizers",
            SANITIZERS,
            "app/sanitized.py",
            SANITIZED,
            "MUT114"
        ),
        vec![d(
            16,
            "MUT114",
            "tp_shallow_sanitizer_keeps_the_items_shared",
            "app.sanitized.cached"
        )]
    );
}

const MODEL_COPIES: &str = r#"import functools

from pydantic import BaseModel


class Settings(BaseModel):
    items: list[int] = []


@functools.cache
def cached() -> Settings:
    return Settings()


def tn_deep_copy():
    copied = cached().model_copy(deep=True)
    copied.items.clear()


def tp_update_values_are_kept_by_reference():
    shared = cached()
    copied = shared.model_copy(deep=True, update={"items": shared.items})
    copied.items.clear()


def tp_returned_update_values_are_kept_by_reference():
    shared = cached()
    return shared.model_copy(update={"name": "x"}, deep=True)


def tp_caller_of_the_update_copy():
    tp_returned_update_values_are_kept_by_reference().items.clear()
"#;

/// `model_copy(deep=True)` copies deeply, but the values of `update` are assigned to the copy
/// by reference after copying: with `update` it is a shallow copy.
#[test]
fn model_copy_with_update_is_a_shallow_copy() {
    assert_eq!(
        check(
            "catalog_model_copy",
            "app/models.py",
            MODEL_COPIES,
            "MUT114"
        ),
        vec![
            d(
                23,
                "MUT114",
                "tp_update_values_are_kept_by_reference",
                "app.models.cached"
            ),
            d(
                32,
                "MUT114",
                "tp_caller_of_the_update_copy",
                "app.models.cached"
            ),
        ]
    );
}

const PANDAS_SOURCES: &str = r#"import io
from io import BytesIO

import pandas as pd


async def tp_downloads(url):
    pd.read_csv("https://example.org/rows.csv")
    pd.read_parquet(path="s3://bucket/rows.parquet")


async def tp_local_files(path):
    pd.read_csv("rows.csv")
    pd.read_excel(path)


async def tn_buffers(text, raw):
    pd.read_csv(io.StringIO("x\n1\n"))
    pd.read_json(path_or_buf=io.StringIO(text))
    pd.read_parquet(BytesIO(raw))


async def tp_unpacked_source(args):
    pd.read_csv(*args)


async def tp_path_or_buffer(source: str | io.StringIO):
    pd.read_csv(source)
"#;

/// A pandas reader's source decides its I/O: a URL is downloaded (`EFF101`), a path is read
/// from the disk (`EFF105`), and an in-memory buffer is parsed without I/O. A source that may be
/// a path or a buffer may be read from the disk.
#[test]
fn pandas_readers_do_the_io_of_their_source() {
    assert_eq!(
        check(
            "catalog_pandas_sources",
            "app/sources.py",
            PANDAS_SOURCES,
            "EFF101,EFF105"
        ),
        vec![
            d(8, "EFF101", "tp_downloads", "pandas.read_csv"),
            d(9, "EFF101", "tp_downloads", "pandas.read_parquet"),
            d(13, "EFF105", "tp_local_files", "pandas.read_csv"),
            d(14, "EFF105", "tp_local_files", "pandas.read_excel"),
            d(24, "EFF105", "tp_unpacked_source", "pandas.read_csv"),
            d(28, "EFF105", "tp_path_or_buffer", "pandas.read_csv"),
        ]
    );
}

const CONNECTION_OPTIONS: &str = r#"import pymongo
import pymysql


async def tp_srv_uri_resolves_in_the_constructor():
    pymongo.MongoClient("mongodb+srv://cluster.example/")
    pymongo.MongoClient(host="mongodb+srv://cluster.example/", connect=True)


async def tn_deferred_connections(uri):
    pymongo.MongoClient("mongodb+srv://cluster.example/", connect=False)
    pymongo.MongoClient("mongodb://db.example/")
    pymongo.MongoClient(uri)
    pymysql.connect(host="db", defer_connect=True)


async def tp_connections(options):
    pymysql.connect(host="db")
    pymysql.connect(**options)
    conn = pymysql.connect(host="db", defer_connect=True)
    conn.connect()
"#;

/// Connection options decide whether a client constructor does I/O: a `mongodb+srv://` URI is
/// resolved at once unless `connect=False`; `defer_connect=True` leaves the socket closed until
/// `connect()`.
#[test]
fn connection_options_decide_where_the_connection_is_made() {
    assert_eq!(
        check(
            "catalog_connection_options",
            "app/connect.py",
            CONNECTION_OPTIONS,
            "EFF101"
        ),
        vec![
            d(
                6,
                "EFF101",
                "tp_srv_uri_resolves_in_the_constructor",
                "pymongo.MongoClient"
            ),
            d(
                7,
                "EFF101",
                "tp_srv_uri_resolves_in_the_constructor",
                "pymongo.MongoClient"
            ),
            d(18, "EFF101", "tp_connections", "pymysql.connect"),
            d(19, "EFF101", "tp_connections", "pymysql.connect"),
            d(
                21,
                "EFF101",
                "tp_connections",
                "pymysql.connections.Connection.connect"
            ),
        ]
    );
}

const SYNC_WAITS: &str = r#"import concurrent.futures
import queue
import threading
from concurrent.futures import ThreadPoolExecutor


def drain(q: queue.Queue):
    return q.get()


async def tp_waits(event: threading.Event, lock: threading.Lock, q: queue.Queue, worker: threading.Thread):
    event.wait()
    lock.acquire()
    drain(q)
    worker.join(5)
    worker.join(None)


async def tp_futures(pool: ThreadPoolExecutor, job):
    future = pool.submit(job)
    future.result()
    concurrent.futures.wait([future])


async def tn_waits_that_return_at_once(event: threading.Event, lock: threading.Lock, q: queue.Queue, pool: ThreadPoolExecutor):
    event.wait(0)
    event.wait(timeout=0.0)
    lock.acquire(blocking=False)
    lock.acquire(False)
    q.get(block=False)
    q.get_nowait()
    q.put(1, False)
    pool.shutdown(wait=False)
"#;

/// Waiting on a thread, a lock, an event, a queue, or a future blocks the event loop (also with
/// no timeout, `None`), unless the call passes a zero timeout or does not block.
#[test]
fn synchronous_waits_block_unless_they_return_at_once() {
    assert_eq!(
        check("catalog_sync_waits", "app/waits.py", SYNC_WAITS, "EFF101"),
        vec![
            d(12, "EFF101 [heuristic]", "tp_waits", "threading.Event.wait"),
            d(
                13,
                "EFF101 [heuristic]",
                "tp_waits",
                "threading.Lock.acquire"
            ),
            d(14, "EFF101 [heuristic]", "tp_waits", "queue.Queue.get"),
            d(
                15,
                "EFF101 [heuristic]",
                "tp_waits",
                "threading.Thread.join"
            ),
            d(
                16,
                "EFF101 [heuristic]",
                "tp_waits",
                "threading.Thread.join"
            ),
            d(
                21,
                "EFF101 [heuristic]",
                "tp_futures",
                "concurrent.futures.Future.result"
            ),
            d(
                22,
                "EFF101 [heuristic]",
                "tp_futures",
                "concurrent.futures.wait"
            ),
        ]
    );
}

const CONSUMED_QUERIES: &str = r#"from sqlalchemy.orm import Query, Session


async def tp_consuming_calls(q: Query, session: Session, model):
    list(q)
    sorted(session.query(model))
    rows = []
    rows.extend(q)


async def tn_lazy_query(q: Query):
    return q.filter(True)
"#;

/// A consuming call iterates a catalog-typed iterable as a `for` loop does: `list(query)` runs
/// the query.
#[test]
fn consuming_calls_iterate_catalog_iterables() {
    assert_eq!(
        check(
            "catalog_consumed_queries",
            "app/consumed.py",
            CONSUMED_QUERIES,
            "EFF101"
        ),
        vec![
            d(
                5,
                "EFF101",
                "tp_consuming_calls",
                "sqlalchemy.orm.Query.__iter__"
            ),
            d(
                6,
                "EFF101",
                "tp_consuming_calls",
                "sqlalchemy.orm.Query.__iter__"
            ),
            d(
                8,
                "EFF101",
                "tp_consuming_calls",
                "sqlalchemy.orm.Query.__iter__"
            ),
        ]
    );
}

const LAZY_ITERATORS: &str = r#"import asyncio
import os

from pymongo.asynchronous.collection import AsyncCollection
from pymongo.collection import Collection


async def tn_iterated_on_a_thread(coll: Collection, path):
    await asyncio.to_thread(list, coll.find({}))
    await asyncio.to_thread(list, coll.find({}).sort("x").limit(5))
    await asyncio.to_thread(list, os.walk(path))


async def tp_iterated_on_the_loop(coll: Collection, path):
    for doc in coll.find({}):
        pass
    list(coll.find({}).sort("x"))
    coll.find({}).to_list()
    for entry in os.walk(path):
        pass


async def tn_async_cursors_collected(coll: AsyncCollection, ids):
    cursors = []
    for i in ids:
        cursors.append(coll.find({"_id": i}))
    return cursors


async def tp_async_cursors_run_per_item(coll: AsyncCollection, ids):
    for i in ids:
        async for doc in coll.find({"_id": i}):
            pass
        await coll.find({"_id": i}).sort("x").to_list()


async def tp_exhausted_cursor_reused(coll: AsyncCollection, ids):
    cursor = coll.find({})
    for i in ids:
        await cursor.to_list()
"#;

/// A cursor or a generator does its I/O while it is iterated, not when it is made: one handed
/// to a thread runs there, one iterated on the event loop blocks it, and an async cursor is a
/// query per iteration of the loop around its iteration. A cursor that is already exhausted
/// returns nothing without a query, so a consumption in a loop is a possible query, never an
/// exact one, even where the cursor is made in the loop.
#[test]
fn lazy_iterators_do_their_io_when_iterated() {
    assert_eq!(
        check(
            "catalog_lazy_iterators",
            "app/lazy.py",
            LAZY_ITERATORS,
            "EFF101,EFF103,EFF105"
        ),
        vec![
            d(
                15,
                "EFF101 [heuristic]",
                "tp_iterated_on_the_loop",
                "pymongo.cursor.Cursor.__iter__"
            ),
            d(
                17,
                "EFF101 [heuristic]",
                "tp_iterated_on_the_loop",
                "pymongo.cursor.Cursor.__iter__"
            ),
            d(
                18,
                "EFF101 [heuristic]",
                "tp_iterated_on_the_loop",
                "pymongo.cursor.Cursor.to_list"
            ),
            d(
                19,
                "EFF105",
                "tp_iterated_on_the_loop",
                "os.walk().__iter__"
            ),
            d(
                32,
                "EFF103 [heuristic]",
                "tp_async_cursors_run_per_item",
                "pymongo.asynchronous.cursor.AsyncCursor.__aiter__"
            ),
            d(
                34,
                "EFF103 [heuristic]",
                "tp_async_cursors_run_per_item",
                "pymongo.asynchronous.cursor.AsyncCursor.to_list"
            ),
            d(
                40,
                "EFF103 [heuristic]",
                "tp_exhausted_cursor_reused",
                "pymongo.asynchronous.cursor.AsyncCursor.to_list"
            ),
        ]
    );
}

const FILE_WATCHES: &str = r#"import asyncio

from watchfiles import arun_process, awatch, run_process, watch


async def tp_changes(path):
    for changes in watch(path):
        print(changes)


async def tp_reloader(path):
    run_process(path, target="python app.py")


async def tn_async_changes(path):
    async for changes in awatch(path):
        print(changes)


async def tn_async_reloader(path):
    await arun_process(path, target="python app.py")


async def tn_on_a_thread(path):
    changes = watch(path)
    await asyncio.to_thread(list, changes)
    await asyncio.to_thread(run_process, path, target="python app.py")
"#;

/// `watch` is a generator that waits for file changes on the thread iterating it, and
/// `run_process` iterates it; `awatch` and `arun_process` wait on a worker thread.
#[test]
fn file_watches_wait_on_the_calling_thread() {
    assert_eq!(
        check(
            "catalog_file_watches",
            "app/reload.py",
            FILE_WATCHES,
            "EFF101"
        ),
        vec![
            d(
                7,
                "EFF101 [heuristic]",
                "tp_changes",
                "watchfiles.watch().__iter__"
            ),
            d(
                12,
                "EFF101 [heuristic]",
                "tp_reloader",
                "watchfiles.run_process"
            ),
        ]
    );
}

const STATIC_MODELS: &str = r#"import asyncio

from model2vec import StaticModel


async def tp_load(name):
    return StaticModel.from_pretrained(name)


async def tn_on_a_thread(name):
    return await asyncio.to_thread(StaticModel.from_pretrained, name)


async def tn_encode(model: StaticModel, texts):
    return model.encode(texts)
"#;

/// Loading a model by name downloads it from the Hugging Face Hub unless a folder has the name;
/// encoding with the model waits for nothing.
#[test]
fn loading_a_static_model_may_download_it() {
    assert_eq!(
        check(
            "catalog_static_models",
            "app/embed.py",
            STATIC_MODELS,
            "EFF101"
        ),
        vec![d(
            7,
            "EFF101 [heuristic]",
            "tp_load",
            "model2vec.StaticModel.from_pretrained"
        )]
    );
}

/// `(path, line, rule, qualname, target)` of every diagnostic of `heki check` on a project of
/// `files` (`pyproject.toml` included).
fn check_files(
    name: &str,
    files: &[(&str, &str)],
    rules: &str,
) -> Vec<(String, u64, String, String, String)> {
    let p = Project::new(name);
    for (rel, text) in files {
        p.write(rel, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

const DECLARED_PROJECT_FUNCTIONS: &str = r#"[project]
name = "t"

[[tool.heki.ecosystem]]
symbol = "pkg.db.run_query"
effects = ["blocking_db"]

[[tool.heki.ecosystem]]
symbol = "pkg.log.emit"
excluded = true

[[tool.heki.ecosystem]]
symbol = "pkg.net.fetch"
async-safe = true

[[tool.heki.ecosystem]]
symbol = "pkg.db.open_db"
return-type = "sqlite3.Connection"

[[tool.heki.ecosystem]]
symbol = "pkg.log.Sink.write"
excluded = true

[[tool.heki.ecosystem]]
symbol = "pkg.net.pages"
async-safe = true
"#;

const DECLARED_DB: &str = r#"def run_query(cur, sql):
    return cur.execute(sql)


def open_db(factory):
    return factory()
"#;

const DECLARED_LOG: &str = r#"import time


def emit(message):
    time.sleep(0.1)


class Sink:
    def write(self):
        self.flush()


class FileSink(Sink):
    def flush(self):
        time.sleep(0.1)
"#;

const DECLARED_NET: &str = r#"import requests


def fetch(url):
    return requests.get(url)


def _pages(url):
    yield requests.get(url)


def pages(url):
    return _pages(url)
"#;

const DECLARED_APP: &str = r#"from pkg.db import open_db, run_query
from pkg.log import FileSink, emit
from pkg.net import fetch, pages


async def tp_declared_effects(cur):
    return run_query(cur, "SELECT 1")


async def tn_excluded_and_async_safe(url):
    emit("x")
    fetch(url)


def tp_async_safe_keeps_its_allocations(urls):
    for u in urls:
        fetch(u)


def tp_declared_result(factory, ids):
    conn = open_db(factory)
    for i in ids:
        conn.execute("SELECT ?", (i,))


async def tn_declared_method_and_iterated_result(sink: FileSink, url):
    sink.write()
    for page in pages(url):
        print(page)
"#;

/// An ecosystem entry naming a project function applies when its source is checked too: its
/// effects add to the body's, `excluded` / `async-safe` keep the body's (blocking) effects from
/// its callers (also those a subclass's implementation on `self` adds, and those iterating its
/// result runs), and `return-type` types its result.
#[test]
fn declarations_of_project_functions_apply_to_their_callers() {
    let files = [
        ("pyproject.toml", DECLARED_PROJECT_FUNCTIONS),
        ("pkg/__init__.py", ""),
        ("pkg/db.py", DECLARED_DB),
        ("pkg/log.py", DECLARED_LOG),
        ("pkg/net.py", DECLARED_NET),
        ("pkg/app.py", DECLARED_APP),
    ];
    let app = |line, rule: &str, qualname: &str, target: &str| {
        (
            "pkg/app.py".to_owned(),
            line,
            rule.to_owned(),
            qualname.to_owned(),
            target.to_owned(),
        )
    };
    assert_eq!(
        check_files("catalog_declared_project", &files, RULES),
        vec![
            app(
                7,
                "EFF101 [heuristic]",
                "tp_declared_effects",
                "pkg.db.run_query"
            ),
            app(
                17,
                "EFF102",
                "tp_async_safe_keeps_its_allocations",
                "requests.get"
            ),
            app(
                23,
                "EFF103",
                "tp_declared_result",
                "sqlite3.Connection.execute"
            ),
        ]
    );
}

const WORKER_CALLBACKS: &str = r#"import asyncio
import functools

from asgiref.sync import sync_to_async
from sqlalchemy.orm import Session


@functools.cache
def cached():
    return [1, 2]


def clear(xs):
    xs.clear()


def load_one(session: Session, i):
    session.execute("SELECT 1")


@sync_to_async
def load_one_offloaded(session: Session, i):
    session.execute("SELECT 1")


async def tp_worker_mutates_a_shared_list():
    await asyncio.to_thread(clear, cached())


async def tp_queries_per_item_on_a_worker(session: Session, ids):
    loop = asyncio.get_running_loop()
    for i in ids:
        await load_one_offloaded(session, i)
        await asyncio.to_thread(load_one, session, i)
        await loop.run_in_executor(None, load_one, session, i)


async def tn_worker_does_not_block_the_loop(session: Session):
    await load_one_offloaded(session, 1)
    await asyncio.to_thread(load_one, session, 1)


class Cleaner:
    def wipe(self, xs):
        xs.clear()


async def tp_worker_method_mutates_a_shared_list(c: Cleaner):
    await asyncio.to_thread(c.wipe, cached())


async def tn_unpacked_job(job):
    await asyncio.to_thread(*job)
"#;

/// A callable an offloading API runs on a worker thread (a function or a bound method) does
/// everything it does there: its writes to shared objects and its queries per item count, its
/// blocking calls do not block the event loop. A callable unpacked with `*` is not known.
#[test]
fn offloaded_callables_run_on_a_worker() {
    assert_eq!(
        check(
            "catalog_worker_callbacks",
            "app/workers.py",
            WORKER_CALLBACKS,
            "EFF101,EFF103,MUT114"
        ),
        vec![
            d(
                27,
                "MUT114",
                "tp_worker_mutates_a_shared_list",
                "app.workers.cached"
            ),
            d(
                33,
                "EFF103 [heuristic]",
                "tp_queries_per_item_on_a_worker",
                "sqlalchemy.orm.Session.execute"
            ),
            d(
                34,
                "EFF103 [heuristic]",
                "tp_queries_per_item_on_a_worker",
                "sqlalchemy.orm.Session.execute"
            ),
            d(
                35,
                "EFF103 [heuristic]",
                "tp_queries_per_item_on_a_worker",
                "sqlalchemy.orm.Session.execute"
            ),
            d(
                49,
                "MUT114",
                "tp_worker_method_mutates_a_shared_list",
                "app.workers.cached"
            ),
        ]
    );
}

const POOL_CALLBACKS: &str = r#"import functools
from concurrent.futures import ThreadPoolExecutor


@functools.cache
def cached():
    return [1, 2]


def clear(xs):
    xs.clear()


def tp_pool_worker_mutates_a_shared_list(ex: ThreadPoolExecutor):
    ex.submit(clear, cached())


def tn_pool_worker_mutates_its_own_list(ex: ThreadPoolExecutor):
    ex.submit(clear, [1, 2])
"#;

/// A thread pool's `submit` runs its callable on a worker with the arguments after it, as
/// `asyncio.to_thread` does: a change it makes to a shared object counts.
#[test]
fn pool_workers_run_the_submitted_call() {
    assert_eq!(
        check(
            "catalog_pool_callbacks",
            "app/pools.py",
            POOL_CALLBACKS,
            "MUT114"
        ),
        vec![d(
            15,
            "MUT114",
            "tp_pool_worker_mutates_a_shared_list",
            "app.pools.cached"
        )]
    );
}

const PROCESS_WORKERS: &str = r#"import asyncio
import functools
from collections.abc import Sequence
from concurrent.futures import Executor, ProcessPoolExecutor, ThreadPoolExecutor

import anyio.to_process
import anyio.to_thread


@functools.cache
def cached():
    return [1, 2]


def clear(xs):
    xs.clear()


def sort_in_place(xs):
    if isinstance(xs, list):
        xs.sort()


def tn_process_submit(ex: ProcessPoolExecutor):
    ex.submit(clear, cached())


def tp_thread_submit(ex: ThreadPoolExecutor):
    ex.submit(clear, cached())


def tp_executor_submit(ex: Executor):
    ex.submit(clear, cached())


async def tn_to_process():
    await anyio.to_process.run_sync(clear, cached())


async def tp_to_thread():
    await anyio.to_thread.run_sync(clear, cached())


async def tn_run_in_process_pool():
    loop = asyncio.get_running_loop()
    await loop.run_in_executor(ProcessPoolExecutor(), clear, cached())


async def tp_run_in_default_executor():
    loop = asyncio.get_running_loop()
    await loop.run_in_executor(None, clear, cached())


async def tp_run_in_unknown_executor(executor):
    loop = asyncio.get_running_loop()
    await loop.run_in_executor(executor, clear, cached())


def tp_thread_pool_sorts(items: Sequence[int], ex: ThreadPoolExecutor):
    ex.submit(sort_in_place, items)


def tp_any_pool_sorts(items: Sequence[int], ex: Executor):
    ex.submit(sort_in_place, items)


def sort_on(ex: Executor, xs):
    ex.submit(sort_in_place, xs)


def tp_any_pool_sorts_below(items: Sequence[int], ex: Executor):
    sort_on(ex, items)


def tn_process_pool_sorts(items: Sequence[int], ex: ProcessPoolExecutor):
    ex.submit(sort_in_place, items)


async def tn_process_sorts(items: Sequence[int]):
    await anyio.to_process.run_sync(sort_in_place, items)


class LoggingPool(ThreadPoolExecutor):
    pass


async def tp_run_in_one_of_two_thread_pools(items: Sequence[int], flag: bool):
    loop = asyncio.get_running_loop()
    pool = ThreadPoolExecutor() if flag else LoggingPool()
    await loop.run_in_executor(pool, sort_in_place, items)


async def tp_run_in_a_thread_or_a_process_pool(items: Sequence[int], flag: bool):
    loop = asyncio.get_running_loop()
    pool = ThreadPoolExecutor() if flag else ProcessPoolExecutor()
    await loop.run_in_executor(pool, sort_in_place, items)
"#;

/// `(line, rule, certainty, qualname)` of every diagnostic of `heki check` on the one-file
/// project `rel` holding `source`.
fn check_certainties(
    name: &str,
    rel: &str,
    source: &str,
    rules: &str,
) -> Vec<(u64, String, String, String)> {
    let p = Project::new(name);
    p.write(rel, source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["certainty"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A process pool, `anyio.to_process.run_sync`, and `run_in_executor` with a process pool run
/// the callable in a child process on copies of the arguments made by pickling: what it changes
/// of them stays there. A thread pool, `anyio.to_thread.run_sync`, and the loop's default
/// executor (`None`) share the caller's objects. An `Executor` or an executor of a class heki
/// does not know may be either: its changes count, but no exact claim rests on them.
#[test]
fn process_workers_change_copies_of_their_arguments() {
    let c = |line, rule: &str, certainty: &str, qualname: &str| {
        (
            line,
            rule.to_owned(),
            certainty.to_owned(),
            qualname.to_owned(),
        )
    };
    assert_eq!(
        check_certainties(
            "catalog_process_workers",
            "app/pools.py",
            PROCESS_WORKERS,
            "MUT110,MUT114"
        ),
        vec![
            c(29, "MUT114", "heuristic", "tp_thread_submit"),
            c(33, "MUT114", "heuristic", "tp_executor_submit"),
            c(41, "MUT114", "heuristic", "tp_to_thread"),
            c(51, "MUT114", "heuristic", "tp_run_in_default_executor"),
            c(56, "MUT114", "heuristic", "tp_run_in_unknown_executor"),
            c(60, "MUT110", "exact", "tp_thread_pool_sorts"),
            c(64, "MUT110", "heuristic", "tp_any_pool_sorts"),
            c(72, "MUT110", "heuristic", "tp_any_pool_sorts_below"),
            c(90, "MUT110", "exact", "tp_run_in_one_of_two_thread_pools"),
            c(
                96,
                "MUT110",
                "heuristic",
                "tp_run_in_a_thread_or_a_process_pool"
            ),
        ]
    );
}

const OUT_BUFFERS: &str = r#"import numpy as np


def tn_preallocated_buffer(pairs):
    out = np.empty(2)
    for a, b in pairs:
        out = np.concatenate(([a], [b]), out=out)
    return out


def tp_accumulated_into_a_buffer(rows):
    acc = np.empty(0)
    for row in rows:
        acc = np.concatenate((acc, row), out=None)
    return acc
"#;

/// `out=` only names the buffer a concatenation writes into: the result rebuilt from the data it
/// combines is what grows.
#[test]
fn concatenation_into_a_supplied_buffer_does_not_accumulate() {
    assert_eq!(
        check(
            "catalog_out_buffers",
            "app/buffers.py",
            OUT_BUFFERS,
            "DATA101"
        ),
        vec![d(14, "DATA101", "tp_accumulated_into_a_buffer", "acc")]
    );
}

const SYNC_FACADES: &str = r#"import requests
from sqlalchemy.ext.asyncio import AsyncConnection, AsyncSession
from sqlalchemy.orm import Session


def fetch(sync_session):
    return requests.get("https://example.com")


def load(sync_session: Session):
    return sync_session.execute("SELECT 1")


async def tp_blocking_call_in_run_sync(session: AsyncSession):
    return await session.run_sync(fetch)


async def tn_database_io_through_the_facade(session: AsyncSession, conn: AsyncConnection):
    await session.run_sync(load)
    await conn.run_sync(lambda sync_conn: sync_conn.execute("SELECT 1"))


async def tp_query_per_item_through_the_facade(session: AsyncSession, ids):
    for i in ids:
        await session.run_sync(load)


async def tn_unpacked_facade_job(session: AsyncSession, job):
    await session.run_sync(*job)
"#;

/// SQLAlchemy's `run_sync(fn)` runs `fn` on the event loop's thread with a synchronous facade:
/// its database I/O through the facade is awaited for it (still a query per call), its other
/// blocking calls block the loop. A callable unpacked with `*` is not known.
#[test]
fn run_sync_callables_run_on_the_event_loop() {
    assert_eq!(
        check(
            "catalog_sync_facades",
            "app/facades.py",
            SYNC_FACADES,
            "EFF101,EFF103"
        ),
        vec![
            d(
                15,
                "EFF101 [heuristic]",
                "tp_blocking_call_in_run_sync",
                "requests.get"
            ),
            d(
                25,
                "EFF103 [heuristic]",
                "tp_query_per_item_through_the_facade",
                "sqlalchemy.orm.Session.execute"
            ),
        ]
    );
}

const FORWARDED_FLAGS: &str = r#"from concurrent.futures import ThreadPoolExecutor


class Client:
    def __init__(self):
        self._executor = ThreadPoolExecutor()

    def close(self, wait=True):
        self._executor.shutdown(wait=wait)

    async def aclose(self):
        self.close(wait=False)

    async def aclose_and_wait(self):
        self.close()


class Configured:
    def __init__(self, wait):
        self._executor = ThreadPoolExecutor()
        self.wait = wait

    def close(self):
        self._executor.shutdown(wait=self.wait)

    async def aclose(self):
        self.close()
"#;

/// A flag a helper passes on from its own parameter (`shutdown(wait=wait)`) is decided at the
/// helper's call: `close(wait=False)` does not wait. One read from an attribute of a parameter
/// (`wait=self.wait`) is no caller's to decide.
#[test]
fn forwarded_flags_are_decided_by_the_caller() {
    assert_eq!(
        check(
            "catalog_forwarded_flags",
            "app/client.py",
            FORWARDED_FLAGS,
            "EFF101"
        ),
        vec![
            d(
                15,
                "EFF101 [heuristic]",
                "Client.aclose_and_wait",
                "concurrent.futures.ThreadPoolExecutor.shutdown"
            ),
            d(
                27,
                "EFF101 [heuristic]",
                "Configured.aclose",
                "concurrent.futures.ThreadPoolExecutor.shutdown"
            ),
        ]
    );
}

const SETTINGS: &str = r#"QUIET = 0
SHARED = 0
"#;

const REBIND: &str = r#"import app.settings


def configure():
    app.settings.SHARED = 5
"#;

const CONSTANT_ARGUMENTS: &str = r#"import socket
import time
from urllib.request import urlopen

from app.settings import QUIET, SHARED

PAUSE = 0
NO_DELAY = 0.0
PAGE = "data:,x"
HOST = "localhost"
LOOPBACK = "127.0.0.1"
V6 = "::1"
WAIT = 1
REMOTE = "example.com"
TWICE = 0
TWICE = 1


def nap():
    time.sleep(PAUSE)


async def tn_module_constants():
    nap()
    time.sleep(NO_DELAY)
    urlopen(PAGE).read()
    socket.getaddrinfo(HOST, 80)
    socket.gethostbyname(LOOPBACK)
    socket.getaddrinfo(V6, 80)


async def tn_imported_constant():
    time.sleep(QUIET)


async def tp_waiting_constant():
    time.sleep(WAIT)


async def tp_remote_constant():
    socket.getaddrinfo(REMOTE, 80)


async def tp_bound_twice():
    time.sleep(TWICE)


async def tp_rebound_elsewhere():
    time.sleep(SHARED)
"#;

/// A catalog case reads a module constant bound once to a literal as it reads the literal: a
/// sleep of no time, a `data:` URL, and a local or numeric host end at once, also through a
/// helper and from another module. A constant that waits, one bound twice, and one another
/// module rebinds are values the call waits on.
#[test]
fn catalog_argument_cases_read_module_constants_bound_once() {
    let p = Project::new("cat_constant_arguments");
    p.write("app/__init__.py", "")
        .write("app/settings.py", SETTINGS)
        .write("app/rebind.py", REBIND)
        .write("app/use.py", CONSTANT_ARGUMENTS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<(String, u64, String, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let at = |line: u64, qualname: &str| {
        (
            "app/use.py".to_owned(),
            line,
            "EFF101".to_owned(),
            qualname.to_owned(),
        )
    };
    assert_eq!(
        got,
        vec![
            at(37, "tp_waiting_constant"),
            at(41, "tp_remote_constant"),
            at(45, "tp_bound_twice"),
            at(49, "tp_rebound_elsewhere"),
        ]
    );
}

/// The constants a catalog case reads are those of the module's IR (`heki_ir::ModuleConstants`),
/// the facts' own view of a name bound once: an integer the code computes from other constants, a
/// negative literal, and a name the module binds after its last star import hold their value. A
/// name bound before the star import may be rebound by it, also one with an underscore, which
/// the imported module's `__all__` may list.
#[test]
fn catalog_argument_cases_read_the_constants_of_the_module_ir() {
    let p = Project::new("cat_ir_constants");
    p.write("app/__init__.py", "")
        .write(
            "app/extra.py",
            "__all__ = [\"LATE\", \"_HIDDEN\"]\nLATE = 1\n_HIDDEN = 1\n",
        )
        .write(
            "app/use.py",
            r#"import time

_HIDDEN = 0

from app.extra import *

BASE = 2
PAUSE = BASE - 2
NEGATIVE = -1
LATE = 0


async def tn_computed():
    time.sleep(PAUSE)


async def tn_after_star():
    time.sleep(LATE)


async def tp_negative():
    time.sleep(NEGATIVE)


async def tp_rebound_by_the_star_import():
    time.sleep(_HIDDEN)
"#,
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    // `time.sleep(-1)` raises `ValueError` without waiting, which no catalog case says: it counts
    // as a wait.
    assert_eq!(
        got,
        vec!["tp_negative", "tp_rebound_by_the_star_import"],
        "{stdout}"
    );
}

/// A module constant imported by a module that binds the name again: in a function declaring it
/// `global`, in a second module-level store, or by deleting it. The import no longer decides
/// the value, so the call waits on it; another module binding a global of the same name of its
/// own changes nothing.
#[test]
fn catalog_argument_cases_read_no_imported_constant_the_module_binds_again() {
    let sleeps = |head: &str| {
        format!(
            "import time\n\nfrom app.settings import QUIET\n{head}\n\nasync def handler():\n    time.sleep(QUIET)\n"
        )
    };
    let p = Project::new("cat_rebound_imports");
    p.write("app/__init__.py", "")
        .write("app/settings.py", SETTINGS)
        .write(
            "app/unrelated.py",
            "QUIET = 3\n\n\ndef louder():\n    global QUIET\n    QUIET = 4\n",
        )
        .write(
            "app/flips.py",
            &sleeps("\n\ndef louder():\n    global QUIET\n    QUIET = 1\n"),
        )
        .write(
            "app/twice.py",
            &sleeps("import os\n\nif os.environ.get(\"X\"):\n    QUIET = 1\n"),
        )
        .write(
            "app/deleted.py",
            &sleeps("\n\ndef drop():\n    global QUIET\n    del QUIET\n"),
        )
        .write("app/kept.py", &sleeps(""));
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect();
    let at = |path: &str| (path.to_owned(), "EFF101".to_owned());
    assert_eq!(
        got,
        vec![at("app/deleted.py"), at("app/flips.py"), at("app/twice.py")]
    );
}

/// A catalog case reads a module constant through the module object (`settings.QUIET`) and
/// through a function's own import as it reads the name: a sleep of no time is no wait, one
/// another module rebinds is, and a database name read as an attribute names its file.
#[test]
fn catalog_argument_cases_read_module_constants_as_attributes_and_local_imports() {
    let p = Project::new("cat_constant_read_forms");
    p.write("app/__init__.py", "")
        .write("app/settings.py", SETTINGS)
        .write("app/rebind.py", REBIND)
        .write("app/names.py", "DB = \"data.db\"\nMEMORY = \":memory:\"\n")
        .write(
            "app/use.py",
            "import sqlite3\nimport time\n\nfrom app import names, settings\n\n\nasync def by_attribute():\n    time.sleep(settings.QUIET)\n\n\nasync def by_local_import():\n    from app.settings import QUIET\n    time.sleep(QUIET)\n\n\nasync def rebound_elsewhere():\n    time.sleep(settings.SHARED)\n\n\nasync def file_database():\n    sqlite3.connect(names.DB)\n\n\nasync def memory_database():\n    sqlite3.connect(names.MEMORY)\n",
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<(u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (17, "rebound_elsewhere".to_owned()),
            (21, "file_database".to_owned()),
        ]
    );
}

const ASYNC_DRIVERS_AND_DUCKDB: &str = r#"import asyncio

import asyncpg
import duckdb
import redis
import redis.asyncio as aioredis
from asyncpg.pool import Pool
from motor.motor_asyncio import AsyncIOMotorClient, AsyncIOMotorCollection


async def tp_asyncpg_in_loops(dsn, ids):
    for i in ids:
        conn = await asyncpg.connect(dsn)
        await conn.fetchrow("SELECT $1", i)
    pool = await asyncpg.create_pool(dsn)
    async with pool.acquire() as conn:
        for i in ids:
            await conn.execute("DELETE FROM t WHERE id = $1", i)
    for i in ids:
        await pool.fetchval("SELECT $1", i)


async def tp_rows_of_a_query(pool: Pool):
    for row in await pool.fetch("SELECT id FROM t"):
        await pool.execute("DELETE FROM u WHERE t_id = $1", row["id"])


async def tn_asyncpg(dsn, rows):
    async with asyncpg.create_pool(dsn) as pool:
        await pool.fetch("SELECT 1")
        await asyncio.gather(pool.fetchval("SELECT 1"), pool.fetchval("SELECT 2"))
        async with pool.acquire() as conn:
            await conn.executemany("INSERT INTO t VALUES ($1)", rows)
            await conn.copy_records_to_table("t", records=rows)


async def tp_motor_in_loops(url, ids):
    users = AsyncIOMotorClient(url)["app"]["users"]
    for i in ids:
        await users.find_one({"_id": i})
    for i in ids:
        await users.find({"_id": i}).sort("a").to_list(None)


async def tn_motor(coll: AsyncIOMotorCollection, docs):
    await coll.find_one({})
    await coll.insert_many(docs)
    async for doc in coll.find({}).sort("a"):
        pass
    for d in docs:
        coll.find({"_id": d})
        coll.aggregate([{"$match": d}])


async def tp_redis_commands(r: redis.Redis, keys):
    r.hincrby("h", "n", 1)
    for k in keys:
        await aioredis.Redis().xadd(k, {"a": 1})


def tp_duckdb_in_loops(path, ids):
    con = duckdb.connect(path)
    for i in ids:
        con.execute("SELECT ?", [i])
        duckdb.connect()


async def tn_duckdb_may_be_in_memory(path):
    con = duckdb.connect(path)
    con.execute("SELECT 1")
    duckdb.connect().execute("SELECT 1").fetchall()
"#;

/// asyncpg and motor count their queries (a pool's included) and never block; a sync redis
/// command blocks; a DuckDB statement is a query but, the database possibly in memory, no wait.
#[test]
fn async_drivers_count_their_queries_and_duckdb_waits_on_nothing_known() {
    assert_eq!(
        check(
            "catalog_async_drivers",
            "app/drivers.py",
            ASYNC_DRIVERS_AND_DUCKDB,
            RULES
        ),
        vec![
            d(13, "EFF102", "tp_asyncpg_in_loops", "asyncpg.connect"),
            d(
                14,
                "EFF103",
                "tp_asyncpg_in_loops",
                "asyncpg.Connection.fetchrow"
            ),
            d(
                18,
                "EFF103",
                "tp_asyncpg_in_loops",
                "asyncpg.Connection.execute"
            ),
            d(20, "EFF103", "tp_asyncpg_in_loops", "asyncpg.Pool.fetchval"),
            // The rows of a query are as many as the database holds.
            d(
                25,
                "EFF103",
                "tp_rows_of_a_query",
                "asyncpg.pool.Pool.execute"
            ),
            d(
                40,
                "EFF103",
                "tp_motor_in_loops",
                "motor.motor_asyncio.AsyncIOMotorCollection.find_one"
            ),
            d(
                42,
                "EFF103 [heuristic]",
                "tp_motor_in_loops",
                "motor.motor_asyncio.AsyncIOMotorCursor.to_list"
            ),
            d(56, "EFF101", "tp_redis_commands", "redis.Redis.hincrby"),
            d(58, "EFF102", "tp_redis_commands", "redis.asyncio.Redis"),
            d(
                58,
                "EFF103",
                "tp_redis_commands",
                "redis.asyncio.Redis.xadd"
            ),
            d(
                64,
                "EFF103",
                "tp_duckdb_in_loops",
                "duckdb.DuckDBPyConnection.execute"
            ),
            d(65, "EFF102", "tp_duckdb_in_loops", "duckdb.connect"),
        ]
    );
}

const API_CLIENTS_AND_DATA: &str = r#"import io
import sqlite3

import anthropic
import celery
import httpx
import openai
import polars as pl
import torch
from celery import Celery
from google import genai

app = Celery("proj")


async def tp_celery(task: celery.Task):
    app.send_task("proj.add", args=(1, 2))
    task.delay(1, 2)


def tp_clients_in_loops(prompts):
    for p in prompts:
        openai.OpenAI()
        anthropic.Anthropic()
        genai.Client()


def tn_clients_sharing_a_pool(prompts):
    shared = httpx.Client()
    for p in prompts:
        openai.OpenAI(http_client=shared)
        anthropic.Anthropic(http_client=shared)


async def tn_async_clients_sharing_a_pool(prompts):
    shared = httpx.AsyncClient()
    for p in prompts:
        openai.AsyncOpenAI(http_client=shared)
        anthropic.AsyncAnthropic(http_client=shared)


def tp_clients_with_unknown_http_client(prompts, other):
    for p in prompts:
        openai.OpenAI(http_client=other)


async def tp_async_clients_in_loops(prompts):
    for p in prompts:
        openai.AsyncOpenAI()
        anthropic.AsyncAnthropic()


async def tn_clients_built_once(prompts):
    client = openai.AsyncOpenAI()
    sync = openai.OpenAI()
    for p in prompts:
        pass


async def tp_polars(conn, path):
    pl.read_database("SELECT 1", conn)
    pl.read_csv("https://example.com/a.csv")
    pl.read_parquet(path)
    pl.read_database("SELECT 1", sqlite3.connect("app.db"))


async def tn_polars_in_memory(data: bytes):
    pl.read_csv(io.BytesIO(data))
    pl.read_csv(b"a\n1\n")
    pl.read_ndjson(b"{}")
    pl.read_database("SELECT 1", sqlite3.connect(":memory:"))
    pl.scan_parquet("a.parquet")


def tp_torch_accumulation(batches):
    acc = torch.zeros(0)
    for b in batches:
        acc = torch.cat([acc, b])
    return acc


def tn_torch_concatenated_once(batches):
    out = []
    for b in batches:
        out.append(b)
    return torch.cat(out)


async def tp_torch_io(path, model):
    torch.save(model.state_dict(), path)
    torch.load(path)


async def tn_torch_buffers(model):
    buf = io.BytesIO()
    torch.save(model.state_dict(), buf)
    torch.load(io.BytesIO(buf.getvalue()))
"#;

/// Celery publishes to its broker unless configured otherwise (heuristic reports only); LLM API clients build a connection pool each; polars and
/// torch read and write files, polars downloads URLs and runs queries, and `torch.cat`
/// reallocates its accumulator.
#[test]
fn api_clients_task_queues_and_data_libraries() {
    assert_eq!(
        check(
            "catalog_api_clients",
            "app/apis.py",
            API_CLIENTS_AND_DATA,
            "EFF101,EFF102,EFF103,EFF105,DATA101"
        ),
        vec![
            d(
                17,
                "EFF101 [heuristic]",
                "tp_celery",
                "celery.Celery.send_task"
            ),
            d(18, "EFF101 [heuristic]", "tp_celery", "celery.Task.delay"),
            d(23, "EFF102", "tp_clients_in_loops", "openai.OpenAI"),
            d(24, "EFF102", "tp_clients_in_loops", "anthropic.Anthropic"),
            d(25, "EFF102", "tp_clients_in_loops", "google.genai.Client"),
            d(
                44,
                "EFF102",
                "tp_clients_with_unknown_http_client",
                "openai.OpenAI"
            ),
            d(
                49,
                "EFF102",
                "tp_async_clients_in_loops",
                "openai.AsyncOpenAI"
            ),
            d(
                50,
                "EFF102",
                "tp_async_clients_in_loops",
                "anthropic.AsyncAnthropic"
            ),
            d(
                61,
                "EFF101 [heuristic]",
                "tp_polars",
                "polars.read_database"
            ),
            d(62, "EFF101", "tp_polars", "polars.read_csv"),
            d(63, "EFF105", "tp_polars", "polars.read_parquet"),
            d(64, "EFF101", "tp_polars", "polars.read_database"),
            d(64, "EFF101", "tp_polars", "sqlite3.connect"),
            d(78, "DATA101", "tp_torch_accumulation", "acc"),
            d(90, "EFF105", "tp_torch_io", "torch.save"),
            d(91, "EFF105", "tp_torch_io", "torch.load"),
        ]
    );
}

const LLM_REQUESTS: &str = r#"from anthropic import Anthropic, AsyncAnthropic
from google import genai
from openai import AsyncOpenAI, AzureOpenAI, OpenAI

client = OpenAI()
aclient = AsyncOpenAI()
claude = Anthropic()
gemini = genai.Client()


async def tp_openai(prompt):
    client.chat.completions.create(model="m", messages=[])
    client.responses.create(model="m", input=prompt)
    client.embeddings.create(model="m", input=prompt)
    client.with_options(timeout=5).chat.completions.create(model="m", messages=[])


async def tp_azure(azure: AzureOpenAI):
    azure.chat.completions.create(model="m", messages=[])


async def tp_anthropic():
    claude.messages.create(model="m", max_tokens=1, messages=[])


async def tp_genai():
    gemini.models.generate_content(model="m", contents="x")
    gemini.models.embed_content(model="m", contents="x")


async def tn_async_clients(prompt):
    await aclient.chat.completions.create(model="m", messages=[])
    await aclient.responses.create(model="m", input=prompt)
    await aclient.with_options(timeout=5).embeddings.create(model="m", input=prompt)
    await AsyncAnthropic().messages.create(model="m", max_tokens=1, messages=[])
    await gemini.aio.models.generate_content(model="m", contents="x")


async def tn_untyped(make, wrapped):
    make().chat.completions.create(model="m", messages=[])
    wrapped.chat.completions.create(model="m", messages=[])


async def tn_either(c: OpenAI | AsyncOpenAI):
    c.chat.completions.create(model="m", messages=[])


def tn_sync_caller():
    client.chat.completions.create(model="m", messages=[])
"#;

/// The LLM SDKs' requests are reached through the clients' attributes: the synchronous
/// clients' requests block the event loop, the asynchronous clients' (`AsyncOpenAI`,
/// `AsyncAnthropic`, google-genai's `aio`) never do, and a client of unknown class types
/// nothing. A client of either class runs the request of one of them: it may block.
#[test]
fn llm_requests_block_through_the_synchronous_clients_attributes() {
    let create = "openai.resources.chat.Completions.create";
    assert_eq!(
        check(
            "catalog_llm_requests",
            "app/llm.py",
            LLM_REQUESTS,
            "EFF101,EFF102"
        ),
        vec![
            d(12, "EFF101", "tp_openai", create),
            d(
                13,
                "EFF101",
                "tp_openai",
                "openai.resources.responses.Responses.create"
            ),
            d(
                14,
                "EFF101",
                "tp_openai",
                "openai.resources.Embeddings.create"
            ),
            d(15, "EFF101", "tp_openai", create),
            d(19, "EFF101", "tp_azure", create),
            d(
                23,
                "EFF101",
                "tp_anthropic",
                "anthropic.resources.Messages.create"
            ),
            d(
                27,
                "EFF101",
                "tp_genai",
                "google.genai.models.Models.generate_content"
            ),
            d(
                28,
                "EFF101",
                "tp_genai",
                "google.genai.models.Models.embed_content"
            ),
            d(45, "EFF101 [heuristic]", "tn_either", create),
        ]
    );
}

/// A project with one effect boundary per effect, over every function of `pkg.probe`.
const PROBE_BOUNDARIES: &str = r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "fs"
scopes = ["pkg.probe"]
forbid = ["blocking-fs"]

[[tool.heki.effect-boundaries]]
name = "sub"
scopes = ["pkg.probe"]
forbid = ["blocking-subprocess"]

[[tool.heki.effect-boundaries]]
name = "env"
scopes = ["pkg.probe"]
forbid = ["reads-environment"]

[[tool.heki.effect-boundaries]]
name = "net"
scopes = ["pkg.probe"]
forbid = ["blocking-net"]

[[tool.heki.effect-boundaries]]
name = "sync"
scopes = ["pkg.probe"]
forbid = ["blocking-sync"]
"#;

/// `(boundary, function)` of every `EFF201` report of the module `source` at `pkg/probe.py`.
fn probe_reports(name: &str, source: &str) -> Vec<(String, String)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"catalog\"\nversion = \"0\"\n\n{PROBE_BOUNDARIES}"),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/probe.py", source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let boundary = ["fs", "sub", "env", "net", "sync"]
                .into_iter()
                .find(|b| message.contains(&format!("`{b}`")))
                .unwrap_or_else(|| panic!("no boundary in {d:#}"));
            (
                boundary.to_owned(),
                d["qualname"]
                    .as_str()
                    .unwrap()
                    .rsplit('.')
                    .next()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

fn reported(found: &[(String, String)], boundary: &str) -> Vec<String> {
    found
        .iter()
        .filter(|(b, _)| b == boundary)
        .map(|(_, f)| f.clone())
        .collect()
}

const FILE_SYSTEM_ROWS: &str = r#"import glob
import os
import os.path
import shutil
import tempfile
from pathlib import Path


def f_path_iterdir(p: Path) -> list[Path]:
    return list(p.iterdir())


def f_path_glob(p: Path) -> list[Path]:
    return list(p.glob("*.json"))


def f_path_rglob(p: Path) -> list[Path]:
    return [q for q in p.rglob("*.json")]


def f_path_mkdir(p: Path) -> None:
    p.mkdir(parents=True)


def f_path_touch(p: Path) -> None:
    p.touch()


def f_path_unlink(p: Path) -> None:
    p.unlink()


def f_path_rename(p: Path, q: Path) -> Path:
    return p.rename(q)


def f_path_replace(p: Path, q: Path) -> Path:
    return p.replace(q)


def f_path_symlink_to(p: Path, q: Path) -> None:
    p.symlink_to(q)


def f_path_readlink(p: Path) -> Path:
    return p.readlink()


def f_path_is_symlink(p: Path) -> bool:
    return p.is_symlink()


def f_os_replace(a: str, b: str) -> None:
    os.replace(a, b)


def f_os_open(p: str) -> int:
    return os.open(p, os.O_RDONLY)


def f_os_remove(p: str) -> None:
    os.remove(p)


def f_os_makedirs(p: str) -> None:
    os.makedirs(p, exist_ok=True)


def f_os_chmod(p: str) -> None:
    os.chmod(p, 0o600)


def f_os_symlink(a: str, b: str) -> None:
    os.symlink(a, b)


def f_os_lstat(p: str) -> object:
    return os.lstat(p)


def f_getsize(p: str) -> int:
    return os.path.getsize(p)


def f_getmtime(p: str) -> float:
    return os.path.getmtime(p)


def f_islink(p: str) -> bool:
    return os.path.islink(p)


def f_shutil_move(a: str, b: str) -> object:
    return shutil.move(a, b)


def f_shutil_copyfile(a: str, b: str) -> object:
    return shutil.copyfile(a, b)


def f_shutil_disk_usage(p: str) -> object:
    return shutil.disk_usage(p)


def f_shutil_make_archive(p: str, root: str) -> str:
    return shutil.make_archive(p, "zip", root)


def f_tempfile_mkdtemp() -> str:
    return tempfile.mkdtemp()


def f_tempfile_mkstemp() -> object:
    return tempfile.mkstemp()


def f_tempfile_named() -> None:
    with tempfile.NamedTemporaryFile() as f:
        f.write(b"x")


def f_tempfile_directory() -> None:
    with tempfile.TemporaryDirectory() as d:
        print(d)


def f_glob_glob() -> list[str]:
    return glob.glob("*.py")


def f_glob_iglob() -> list[str]:
    return list(glob.iglob("*.py"))


def g_path_pure(p: Path) -> Path:
    return p / "a" / "b"


def g_path_name(p: Path) -> str:
    return p.with_suffix(".txt").name


def g_path_not_iterated(p: Path) -> object:
    return p.glob("*.json")


def g_path_as_posix(p: Path) -> str:
    return p.as_posix()


def g_os_path_join(a: str, b: str) -> str:
    return os.path.join(os.path.dirname(a), b)


def g_os_path_split(p: str) -> tuple[str, str]:
    return os.path.splitext(os.path.basename(p))


def g_shutil_copyfileobj(src, dst) -> None:
    shutil.copyfileobj(src, dst)
"#;

#[test]
fn file_system_rows_cover_the_modules_not_call_by_call() {
    let found = probe_reports("cat_fs_rows", FILE_SYSTEM_ROWS);
    let fs = reported(&found, "fs");
    let expected: Vec<String> = FILE_SYSTEM_ROWS
        .lines()
        .filter_map(|l| l.strip_prefix("def f_"))
        .map(|l| format!("f_{}", l.split('(').next().unwrap()))
        .collect();
    let mut sorted = expected.clone();
    sorted.sort();
    assert_eq!(fs, sorted);
    assert!(found.iter().all(|(b, _)| b == "fs"), "{found:?}");
}

const PROCESS_ROWS: &str = r#"import os
import subprocess


def f_os_system() -> None:
    os.system("ruff")


def f_os_spawnl_wait() -> int:
    return os.spawnl(os.P_WAIT, "/bin/ls", "ls")


def f_os_spawnvp_wait(argv: list[str]) -> int:
    return os.spawnvp(os.P_WAIT, "ls", argv)


def f_os_waitpid(pid: int) -> object:
    return os.waitpid(pid, 0)


def f_os_wait() -> object:
    return os.wait()


def f_getoutput() -> str:
    return subprocess.getoutput("ls")


def f_getstatusoutput() -> object:
    return subprocess.getstatusoutput("ls")


def f_run(argv: list[str]) -> object:
    return subprocess.run(argv)


def g_os_execvpe(argv: list[str]) -> None:
    os.execvpe("ls", argv, {})


def g_os_execv(argv: list[str]) -> None:
    os.execv("/bin/ls", argv)


def g_os_spawnl_nowait() -> int:
    return os.spawnl(os.P_NOWAIT, "/bin/ls", "ls")


def g_os_spawnv_detach(argv: list[str]) -> int:
    return os.spawnv(os.P_DETACH, "/bin/ls", argv)


def g_os_posix_spawn(argv: list[str]) -> int:
    return os.posix_spawn("/bin/ls", argv, {})


def g_os_popen() -> object:
    return os.popen("ls")


def g_os_fork() -> int:
    return os.fork()


def g_waitpid_nohang(pid: int) -> object:
    return os.waitpid(pid, os.WNOHANG)


def g_popen_spawns_without_waiting(argv: list[str]) -> object:
    return subprocess.Popen(argv)


def g_polled(child: subprocess.Popen) -> object:
    return child.poll()
"#;

#[test]
fn only_calls_that_wait_for_a_child_block() {
    let found = probe_reports("cat_process_rows", PROCESS_ROWS);
    assert_eq!(
        reported(&found, "sub"),
        [
            "f_getoutput",
            "f_getstatusoutput",
            "f_os_spawnl_wait",
            "f_os_spawnvp_wait",
            "f_os_system",
            "f_os_wait",
            "f_os_waitpid",
            "f_run",
        ]
    );
    assert!(found.iter().all(|(b, _)| b == "sub"), "{found:?}");
}

#[test]
fn replacing_or_starting_a_process_is_no_wait_on_the_event_loop() {
    let found = check(
        "cat_exec_async",
        "app.py",
        r#"import os


async def tn_exec(argv):
    os.execvpe("ls", argv, {})


async def tp_system():
    os.system("ruff")
"#,
        "EFF101",
    );
    assert_eq!(found, vec![d(9, "EFF101", "tp_system", "os.system")]);
}

const ENVIRONMENT_ROWS: &str = r#"import os
import os.path
from pathlib import Path


def f_path_cwd() -> Path:
    return Path.cwd()


def f_path_home() -> Path:
    return Path.home()


def f_path_absolute(p: Path) -> Path:
    return p.absolute()


def f_path_expanduser(p: Path) -> Path:
    return p.expanduser()


def f_os_getcwd() -> str:
    return os.getcwd()


def f_os_getcwdb() -> bytes:
    return os.getcwdb()


def f_os_path_abspath(p: str) -> str:
    return os.path.abspath(p)


def f_os_path_relpath(p: str) -> str:
    return os.path.relpath(p)


def f_os_path_expanduser(p: str) -> str:
    return os.path.expanduser(p)


def f_os_path_expandvars(p: str) -> str:
    return os.path.expandvars(p)


def g_normpath(p: str) -> str:
    return os.path.normpath(p)


def g_path_parent(p: Path) -> Path:
    return p.parent
"#;

#[test]
fn the_working_directory_and_the_home_are_environment_reads_not_file_system() {
    let found = probe_reports("cat_environment_rows", ENVIRONMENT_ROWS);
    assert_eq!(
        reported(&found, "env"),
        [
            "f_os_getcwd",
            "f_os_getcwdb",
            "f_os_path_abspath",
            "f_os_path_expanduser",
            "f_os_path_expandvars",
            "f_os_path_relpath",
            "f_path_absolute",
            "f_path_cwd",
            "f_path_expanduser",
            "f_path_home",
        ]
    );
    assert!(found.iter().all(|(b, _)| b == "env"), "{found:?}");
}

const MORE_BLOCKING: &str = r#"import ftplib
import signal

import fsspec
import psutil


def f_sigwait() -> int:
    return signal.sigwait({signal.SIGUSR1})


def g_sigtimedwait_at_once() -> object:
    return signal.sigtimedwait({signal.SIGUSR1}, 0)


def f_ftp(ftp: ftplib.FTP) -> list[str]:
    return ftp.nlst()


def f_ftp_login(host: str) -> None:
    ftplib.FTP_TLS(host).login()


def f_psutil_children(pid: int) -> object:
    return psutil.Process(pid).children()


def f_psutil_memory() -> object:
    return psutil.virtual_memory()


def f_psutil_iter() -> list[object]:
    return [p for p in psutil.process_iter()]


def f_fsspec_open(path: str) -> bytes:
    with fsspec.open(path) as f:
        return f.read()


def f_fsspec_cat(path: str) -> bytes:
    return fsspec.filesystem("s3").cat(path)


def f_fsspec_ls(fs: fsspec.AbstractFileSystem, path: str) -> list[object]:
    return fs.ls(path)


def g_psutil_wait_at_once(p: psutil.Process) -> object:
    return p.wait(0)
"#;

#[test]
fn signal_ftplib_psutil_and_fsspec_have_rows() {
    let found = probe_reports("cat_more_blocking", MORE_BLOCKING);
    assert_eq!(reported(&found, "sync"), ["f_sigwait"]);
    assert_eq!(reported(&found, "net"), ["f_ftp", "f_ftp_login"]);
    assert_eq!(
        reported(&found, "fs"),
        [
            "f_fsspec_cat",
            "f_fsspec_ls",
            "f_fsspec_open",
            "f_psutil_children",
            "f_psutil_iter",
            "f_psutil_memory",
        ]
    );
    assert!(found.iter().all(|(_, f)| !f.starts_with("g_")), "{found:?}");
}

const LAZY_AND_CONNECTING: &str = r#"import ftplib
from pathlib import Path

import fsspec
import urllib3.poolmanager


def f_iterdir_returned(p: Path) -> object:
    return p.iterdir()


def f_ftp_with_host() -> object:
    return ftplib.FTP("ftp.example.com")


def f_ftp_tls_with_host() -> object:
    return ftplib.FTP_TLS("ftp.example.com")


def g_ftp_without_host() -> object:
    return ftplib.FTP()


def g_mlsd_returned(ftp: ftplib.FTP) -> object:
    return ftp.mlsd()


def f_mlsd_consumed(ftp: ftplib.FTP) -> list[object]:
    return list(ftp.mlsd())


def g_fsspec_open_returned(path: str) -> object:
    return fsspec.open(path)


def f_fsspec_open_entered(path: str) -> bytes:
    with fsspec.open(path) as f:
        return f.read()


def f_fsspec_open_method(path: str) -> object:
    return fsspec.open(path).open()


def f_fsspec_ftp() -> object:
    return fsspec.filesystem("ftp")


def g_fsspec_memory() -> object:
    return fsspec.filesystem("memory")


def g_fsspec_walk_returned(fs: fsspec.AbstractFileSystem, path: str) -> object:
    return fs.walk(path)


def f_fsspec_walk_consumed(fs: fsspec.AbstractFileSystem, path: str) -> list[object]:
    return list(fs.walk(path))


def g_pool_from_manager_does_no_io(pm: urllib3.poolmanager.PoolManager) -> object:
    return pm.connection_from_host("example.com")
"#;

#[test]
fn lazy_results_wait_where_they_are_used_and_constructors_that_connect_wait() {
    let found = probe_reports("cat_lazy_and_connecting", LAZY_AND_CONNECTING);
    assert_eq!(
        reported(&found, "fs"),
        [
            "f_fsspec_open_entered",
            "f_fsspec_open_method",
            "f_fsspec_walk_consumed",
            "f_iterdir_returned",
        ]
    );
    assert_eq!(
        reported(&found, "net"),
        [
            "f_fsspec_ftp",
            "f_ftp_tls_with_host",
            "f_ftp_with_host",
            "f_mlsd_consumed",
        ]
    );
    assert!(found.iter().all(|(_, f)| !f.starts_with("g_")), "{found:?}");
}

const CATALOG_IN_ASYNC: &str = r#"import ftplib
import glob
import os
import shutil
import signal
import subprocess
import tempfile
from pathlib import Path

import fsspec
import psutil


async def tp_fs(p: Path, a: str, b: str):
    p.mkdir()
    list(p.iterdir())
    os.replace(a, b)
    shutil.move(a, b)
    tempfile.mkdtemp()
    glob.glob("*")


async def tp_process():
    os.system("ruff")
    subprocess.getoutput("ls")


async def tp_waits(pid: int, ftp: ftplib.FTP):
    signal.sigwait({signal.SIGUSR1})
    psutil.Process(pid).children()
    with fsspec.open("s3://bucket/key"):
        pass
    ftp.nlst()


async def tn_environment(p: str):
    os.getcwd()
    os.path.abspath(p)
    Path.cwd()
    Path.home()


async def tn_pure(p: Path):
    p.with_suffix(".txt")
    os.path.join("a", "b")
"#;

#[test]
fn the_new_rows_block_the_event_loop() {
    let found: Vec<(u64, String, String)> = check(
        "cat_async_rows",
        "app.py",
        CATALOG_IN_ASYNC,
        "EFF101,EFF105",
    )
    .into_iter()
    .map(|(l, r, q, t)| (l, format!("{r} {q}"), t))
    .collect();
    let by_function = |name: &str| -> Vec<&str> {
        found
            .iter()
            .filter(|(_, rq, _)| rq.ends_with(name))
            .map(|(_, _, t)| t.as_str())
            .collect()
    };
    assert_eq!(
        by_function("tp_fs"),
        [
            "pathlib.Path.mkdir",
            "pathlib.Path.iterdir",
            "os.replace",
            "shutil.move",
            "tempfile.mkdtemp",
            "glob.glob",
        ]
    );
    assert_eq!(
        by_function("tp_process"),
        ["os.system", "subprocess.getoutput"]
    );
    assert_eq!(
        by_function("tp_waits"),
        [
            "signal.sigwait",
            "psutil.Process",
            "psutil.Process.children",
            "fsspec.core.OpenFile.__enter__",
            "ftplib.FTP.nlst"
        ]
    );
    assert!(by_function("tn_environment").is_empty(), "{found:?}");
    assert!(by_function("tn_pure").is_empty(), "{found:?}");
}

const URLLIB3_POOLS: &str = r#"import urllib3
from urllib3 import PoolManager, ProxyManager
from urllib3.connectionpool import HTTPConnectionPool, connection_from_url


def via_pm(pm: urllib3.PoolManager, url):
    return pm.connection_from_host("example.org").urlopen("GET", url).data


def via_pm_url(pm: PoolManager, url):
    return pm.connection_from_url(url).request("GET", url).data


def via_pm_context(pm: PoolManager, url, context):
    return pm.connection_from_context(context).urlopen("GET", url)


def via_pm_kwargs(pm: PoolManager, url):
    return pm.connection_from_pool_kwargs({"host": "h"}).request("GET", url)


def via_proxy(pm: ProxyManager, url):
    return pm.connection_from_host("example.org").urlopen("GET", url)


def pool2(url):
    return urllib3.connectionpool.connection_from_url(url).request("GET", url).data


def pool3(url):
    return connection_from_url(url).request("GET", url).data


def pool4(url):
    return HTTPConnectionPool("h").urlopen("GET", url)


def pool_listed(url):
    return urllib3.connection_from_url(url).request("GET", url)


def proxy(url):
    return urllib3.proxy_from_url("http://proxy").request("GET", url)


def pure(pm: PoolManager):
    return pm.connection_from_host("example.org")


async def tp_pools(pm: PoolManager, url):
    pm.connection_from_host("example.org").urlopen("GET", url)
    urllib3.connectionpool.connection_from_url(url).request("GET", url)
"#;

#[test]
fn a_pool_taken_from_a_urllib3_manager_makes_network_calls() {
    let found = probe_reports(
        "cat_urllib3_pools",
        &URLLIB3_POOLS.replace("\n\nasync def tp_pools", "\n\ndef tp_pools"),
    );
    assert_eq!(
        reported(&found, "net"),
        [
            "pool2",
            "pool3",
            "pool4",
            "pool_listed",
            "proxy",
            "tp_pools",
            "via_pm",
            "via_pm_context",
            "via_pm_kwargs",
            "via_pm_url",
            "via_proxy",
        ]
    );
    let in_async = check("cat_urllib3_pools_async", "app.py", URLLIB3_POOLS, "EFF101");
    let targets: Vec<(&str, &str)> = in_async
        .iter()
        .filter(|(_, _, q, _)| q == "tp_pools")
        .map(|(_, r, _, t)| (r.as_str(), t.as_str()))
        .collect();
    assert_eq!(
        targets,
        [
            ("EFF101", "urllib3.HTTPConnectionPool.urlopen"),
            ("EFF101", "urllib3.HTTPConnectionPool.request"),
        ]
    );
}

const XINFERENCE: &str = r#"import asyncio

from xinference_client import AsyncRESTfulClient, RESTfulClient


async def tp_handles(url: str) -> None:
    client = RESTfulClient(url)
    model = client.get_model("chat")
    model.chat("hello")
    client.list_models()


async def tp_by_defining_path(url: str) -> None:
    from xinference_client.client.restful.restful_client import Client

    Client(url).launch_model("m")


def tn_sync_function(url: str) -> None:
    RESTfulClient(url).list_models()


async def tn_offloaded(client: RESTfulClient) -> None:
    await asyncio.to_thread(client.list_models)


async def tn_async_client(url: str) -> None:
    client = AsyncRESTfulClient(url)
    await client.list_models()
"#;

/// The synchronous Xinference client, its constructor, and the handles `get_model` gives wait on
/// the network; the asynchronous client and offloaded calls do not block the loop.
#[test]
fn xinference_client_calls_wait_on_the_network() {
    let found = check("catalog_xinference", "app/models.py", XINFERENCE, "EFF101");
    assert_eq!(
        found,
        vec![
            d(7, "EFF101", "tp_handles", "xinference_client.RESTfulClient"),
            d(
                8,
                "EFF101",
                "tp_handles",
                "xinference_client.RESTfulClient.get_model"
            ),
            d(
                9,
                "EFF101",
                "tp_handles",
                "xinference_client.client.restful.restful_client.RESTfulModelHandle.chat"
            ),
            d(
                10,
                "EFF101",
                "tp_handles",
                "xinference_client.RESTfulClient.list_models"
            ),
            d(
                16,
                "EFF101",
                "tp_by_defining_path",
                "xinference_client.client.restful.restful_client.Client"
            ),
            d(
                16,
                "EFF101",
                "tp_by_defining_path",
                "xinference_client.client.restful.restful_client.Client.launch_model"
            ),
        ]
    );
}

const SUPABASE: &str = r#"import asyncio

from supabase import Client, create_client


async def tp_query(client: Client, user_id: int) -> None:
    client.table("users").select("*").eq("id", user_id).execute()


async def tp_created(url: str, key: str) -> None:
    create_client(url, key).table("users").insert({"id": 1}).execute()


def tp_per_row(client: Client, ids: list[int]) -> None:
    for i in ids:
        client.table("users").update({"seen": True}).eq("id", i).execute()


def tn_one_statement(client: Client, ids: list[int]) -> None:
    client.table("users").select("*").in_("id", ids).execute()


async def tp_negated_filter(client: Client) -> None:
    client.table("users").select("*").not_.is_("name", "null").execute()


async def tn_negated_filter_not_sent(client: Client) -> None:
    client.table("users").select("*").not_.is_("name", "null")


async def tn_built_not_sent(client: Client) -> None:
    client.table("users").select("*").limit(10)


async def tn_offloaded(client: Client) -> None:
    query = client.table("users").select("*")
    await asyncio.to_thread(query.execute)
"#;

/// A table query waits for the PostgREST server when it is executed, not while it is built.
#[test]
fn supabase_queries_wait_when_executed() {
    let found = check(
        "catalog_supabase",
        "app/db.py",
        SUPABASE,
        "EFF101,EFF102,EFF103",
    );
    let execute = "postgrest._sync.request_builder.SyncSelectRequestBuilder.execute";
    assert_eq!(
        found,
        vec![
            d(7, "EFF101", "tp_query", execute),
            d(11, "EFF101", "tp_created", execute),
            d(16, "EFF103", "tp_per_row", execute),
            d(24, "EFF101", "tp_negated_filter", execute),
        ]
    );
}

const NUMPY_R_AND_C: &str = r#"import numpy as np


def tp_r(chunks: list[np.ndarray]) -> np.ndarray:
    arr = np.array([])
    for chunk in chunks:
        arr = np.r_[arr, chunk]
    return arr


def tp_c(columns: list[np.ndarray]) -> np.ndarray:
    grid = np.empty((3, 0))
    for column in columns:
        grid = np.c_[grid, column]
    return grid


def grow(acc: np.ndarray, x: np.ndarray) -> np.ndarray:
    return np.r_[acc, x]


def tp_through_helper(chunks: list[np.ndarray]) -> np.ndarray:
    arr = np.array([])
    for chunk in chunks:
        arr = grow(arr, chunk)
    return arr


def tn_once(chunks: list[np.ndarray]) -> np.ndarray:
    return np.r_[tuple(chunks)]


def tn_not_the_previous_value(chunks: list[np.ndarray]) -> np.ndarray:
    out = np.array([])
    for chunk in chunks:
        out = np.r_[chunk, chunk]
    return out
"#;

/// `numpy.r_[...]` and `numpy.c_[...]` concatenate their items like `numpy.hstack`: rebuilding the
/// accumulated array through them on every iteration is quadratic.
#[test]
fn numpy_r_and_c_concatenations_accumulate() {
    assert_eq!(
        check(
            "catalog_numpy_r_c",
            "app/arrays.py",
            NUMPY_R_AND_C,
            "DATA101"
        ),
        vec![
            d(7, "DATA101", "tp_r", "arr"),
            d(14, "DATA101", "tp_c", "grid"),
            d(25, "DATA101", "tp_through_helper", "arr"),
        ]
    );
}

/// Files that open zip archives and load or save torch and SAS data over paths, buffers, and
/// file objects heki cannot type.
const FILES_OR_FILE_OBJECTS: [(&str, &str); 5] = [
    (
        "app.py",
        r#"import io
import typing
import zipfile
from pathlib import Path

from archives import first_member

ARCHIVE = "a.zip"


async def tp_path():
    with zipfile.ZipFile("a.zip") as z:
        return z.read("x")


async def tn_buffer(data: bytes):
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        z.writestr("y", b"")
        return z.read("x")


async def tp_buffer_extracted(data: bytes):
    zipfile.ZipFile(io.BytesIO(data)).extractall("out")


async def tp_unknown_file(f):
    return zipfile.ZipFile(f).namelist()


async def tp_upload(upload):
    with zipfile.ZipFile(upload.file) as zf:
        return zf.read("a.txt")


async def tp_binary_io(f: typing.BinaryIO):
    zf = zipfile.ZipFile(file=f)
    zf.testzip()


async def tp_path_or_file(upload, use_upload):
    src = ARCHIVE
    if use_upload:
        src = upload.file
    zipfile.ZipFile(src).open("x")


async def tp_archive_given(zf: zipfile.ZipFile):
    zf.extractall("out")
    zf.read("x")


async def tp_path_members(path: str):
    zf = zipfile.ZipFile(path, "a")
    zf.writestr("y", b"")
    zf.testzip()
    zf.open("x")
    zf.extract("x")
    zf.write("local.txt")


async def tp_constant_and_path_object():
    zipfile.ZipFile(ARCHIVE).read("x")
    zipfile.ZipFile(Path("b.zip")).read("x")
    zipfile.ZipFile(file=Path("c.zip"))


async def tn_buffer_keyword(data: bytes):
    zipfile.ZipFile(file=io.BytesIO(data)).read("x")


async def tp_helper_path():
    first_member("a.zip")


async def tp_helper_upload(upload):
    first_member(upload.file)


async def tp_path_or_binary(src: str | typing.BinaryIO):
    zipfile.ZipFile(src).read("x")
"#,
    ),
    (
        "archives.py",
        r#"import zipfile


def first_member(src):
    return zipfile.ZipFile(src).read("x")
"#,
    ),
    (
        "models.py",
        r#"import io
from pathlib import Path

import torch


async def tp_load_path(path: str):
    torch.load(path)


async def tp_load_unknown(f):
    torch.load(f)


async def tp_load_upload(upload):
    torch.load(upload.file)


async def tn_load_buffer(data: bytes):
    torch.load(io.BytesIO(data))


async def tp_save(model, f, path: Path):
    torch.save(model, f)
    torch.save(model, path)
    torch.save(model, "m.pt")
    torch.save(model, f=io.BytesIO())
"#,
    ),
    (
        "tables.py",
        r#"import io
from pathlib import Path

import pandas as pd


async def tp_sas(path: str, upload, data: bytes):
    pd.read_sas(path)
    pd.read_sas(upload.file)
    pd.read_sas(io.BytesIO(data))
    pd.read_sas("a.sas7bdat")
    pd.read_sas("https://example.com/a.sas7bdat")
    pd.read_sas(input())
    pd.read_sas(Path(input()))
"#,
    ),
    (
        "members.py",
        r#"import io
import zipfile
from pathlib import Path


async def tp_path_archive_members():
    root = Path("out")
    with zipfile.ZipFile(Path("upload.zip"), "r") as archive:
        for info in archive.infolist():
            (root / info.filename).resolve()
        for name in archive.namelist():
            (root / name).is_symlink()
        (root / archive.not_a_member).resolve()


async def tp_buffer_archive_members(data: bytes):
    root = Path("out")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for info in archive.infolist():
            (root / info.filename).unlink()
"#,
    ),
];

/// `(path, line, certainty, qualname, target)` of every report `heki check` with `rules` gives
/// on `files`, sorted.
fn check_files_certainties(
    name: &str,
    files: &[(&str, &str)],
    rules: &str,
) -> Vec<(String, u64, String, String, String)> {
    let p = Project::new(name);
    for (rel, source) in files {
        p.write(rel, source);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn certain(
    path: &str,
    line: u64,
    certainty: &str,
    qualname: &str,
    target: &str,
) -> (String, u64, String, String, String) {
    (
        path.into(),
        line,
        certainty.into(),
        qualname.into(),
        target.into(),
    )
}

/// An archive over a path, and its members, touch the file system on every call; one over an
/// `io.BytesIO` buffer is in memory until its members are extracted; one over any other file
/// object, or one heki cannot place, may be in memory, which only a heuristic report states.
/// What a parameter holds is the caller's to choose, so a call given one is heuristic also where
/// its annotation names a path. Loading or saving torch data and reading SAS data take a path or
/// a file object the same way.
#[test]
fn files_are_touched_on_every_call_only_through_a_path() {
    assert_eq!(
        check_files_certainties("l2_zip", &FILES_OR_FILE_OBJECTS, "EFF105"),
        vec![
            certain("app.py", 12, "exact", "tp_path", "zipfile.ZipFile"),
            certain("app.py", 13, "exact", "tp_path", "zipfile.ZipFile.read"),
            certain(
                "app.py",
                23,
                "exact",
                "tp_buffer_extracted",
                "zipfile.ZipFile.extractall"
            ),
            certain(
                "app.py",
                27,
                "heuristic",
                "tp_unknown_file",
                "zipfile.ZipFile"
            ),
            certain("app.py", 31, "heuristic", "tp_upload", "zipfile.ZipFile"),
            certain(
                "app.py",
                32,
                "heuristic",
                "tp_upload",
                "zipfile.ZipFile.read"
            ),
            certain("app.py", 36, "heuristic", "tp_binary_io", "zipfile.ZipFile"),
            certain(
                "app.py",
                37,
                "heuristic",
                "tp_binary_io",
                "zipfile.ZipFile.testzip"
            ),
            certain(
                "app.py",
                44,
                "heuristic",
                "tp_path_or_file",
                "zipfile.ZipFile"
            ),
            certain(
                "app.py",
                44,
                "heuristic",
                "tp_path_or_file",
                "zipfile.ZipFile.open"
            ),
            certain(
                "app.py",
                48,
                "exact",
                "tp_archive_given",
                "zipfile.ZipFile.extractall"
            ),
            certain(
                "app.py",
                49,
                "heuristic",
                "tp_archive_given",
                "zipfile.ZipFile.read"
            ),
            certain(
                "app.py",
                53,
                "heuristic",
                "tp_path_members",
                "zipfile.ZipFile"
            ),
            certain(
                "app.py",
                54,
                "exact",
                "tp_path_members",
                "zipfile.ZipFile.writestr"
            ),
            certain(
                "app.py",
                55,
                "exact",
                "tp_path_members",
                "zipfile.ZipFile.testzip"
            ),
            certain(
                "app.py",
                56,
                "exact",
                "tp_path_members",
                "zipfile.ZipFile.open"
            ),
            certain(
                "app.py",
                57,
                "exact",
                "tp_path_members",
                "zipfile.ZipFile.extract"
            ),
            certain(
                "app.py",
                58,
                "exact",
                "tp_path_members",
                "zipfile.ZipFile.write"
            ),
            certain(
                "app.py",
                62,
                "exact",
                "tp_constant_and_path_object",
                "zipfile.ZipFile"
            ),
            certain(
                "app.py",
                62,
                "exact",
                "tp_constant_and_path_object",
                "zipfile.ZipFile.read"
            ),
            certain(
                "app.py",
                63,
                "exact",
                "tp_constant_and_path_object",
                "zipfile.ZipFile"
            ),
            certain(
                "app.py",
                63,
                "exact",
                "tp_constant_and_path_object",
                "zipfile.ZipFile.read"
            ),
            certain(
                "app.py",
                64,
                "exact",
                "tp_constant_and_path_object",
                "zipfile.ZipFile"
            ),
            certain("app.py", 72, "exact", "tp_helper_path", "zipfile.ZipFile"),
            certain(
                "app.py",
                76,
                "heuristic",
                "tp_helper_upload",
                "zipfile.ZipFile.read"
            ),
            certain(
                "app.py",
                80,
                "heuristic",
                "tp_path_or_binary",
                "zipfile.ZipFile"
            ),
            certain(
                "app.py",
                80,
                "heuristic",
                "tp_path_or_binary",
                "zipfile.ZipFile.read"
            ),
            certain(
                "members.py",
                8,
                "exact",
                "tp_path_archive_members",
                "zipfile.ZipFile"
            ),
            certain(
                "members.py",
                10,
                "exact",
                "tp_path_archive_members",
                "pathlib.Path.resolve"
            ),
            certain(
                "members.py",
                12,
                "exact",
                "tp_path_archive_members",
                "pathlib.Path.is_symlink"
            ),
            certain(
                "members.py",
                20,
                "exact",
                "tp_buffer_archive_members",
                "pathlib.Path.unlink"
            ),
            certain("models.py", 8, "heuristic", "tp_load_path", "torch.load"),
            certain(
                "models.py",
                12,
                "heuristic",
                "tp_load_unknown",
                "torch.load"
            ),
            certain("models.py", 16, "heuristic", "tp_load_upload", "torch.load"),
            certain("models.py", 24, "heuristic", "tp_save", "torch.save"),
            certain("models.py", 25, "heuristic", "tp_save", "torch.save"),
            certain("models.py", 26, "exact", "tp_save", "torch.save"),
            certain("tables.py", 8, "heuristic", "tp_sas", "pandas.read_sas"),
            certain("tables.py", 9, "heuristic", "tp_sas", "pandas.read_sas"),
            certain("tables.py", 11, "exact", "tp_sas", "pandas.read_sas"),
            certain("tables.py", 13, "heuristic", "tp_sas", "pandas.read_sas"),
            certain("tables.py", 14, "exact", "tp_sas", "pandas.read_sas"),
        ]
    );
}

const CURL_AND_BROWSER: &str = r#"from curl_cffi import requests
from curl_cffi.requests import AsyncSession, Session
from playwright.async_api import Browser as AsyncBrowser
from playwright.async_api import async_playwright
from playwright.sync_api import Page, sync_playwright


async def tp_curl_get(url):
    return requests.get(url)


async def tp_curl_session(url):
    with Session() as s:
        return s.post(url, json={})


async def tn_curl_async(url):
    async with AsyncSession() as s:
        return await s.get(url)


async def tp_driver_started():
    with sync_playwright() as p:
        return p


async def tp_sync_page(page: Page):
    page.goto("https://example.com")
    page.locator("a").click()
    page.wait_for_timeout(100)


async def tn_async_page(browser: AsyncBrowser):
    page = await browser.new_page()
    await page.goto("https://example.com")
    await page.locator("a").click()
    await page.wait_for_timeout(100)


async def tn_async_driver():
    async with async_playwright() as p:
        return p
"#;

/// The synchronous curl_cffi and Playwright APIs wait on the calling thread; their asynchronous
/// counterparts are coroutines the event loop drives.
#[test]
fn curl_cffi_and_playwright_block_only_through_their_sync_apis() {
    assert_eq!(
        check("l2_curl_browser", "app.py", CURL_AND_BROWSER, "EFF101"),
        vec![
            d(9, "EFF101", "tp_curl_get", "curl_cffi.requests.get"),
            d(
                14,
                "EFF101",
                "tp_curl_session",
                "curl_cffi.requests.Session.post"
            ),
            d(
                23,
                "EFF101 [heuristic]",
                "tp_driver_started",
                "playwright.sync_api._context_manager.PlaywrightContextManager.__enter__",
            ),
            d(
                28,
                "EFF101",
                "tp_sync_page",
                "playwright.sync_api.Page.goto"
            ),
            d(
                29,
                "EFF101",
                "tp_sync_page",
                "playwright.sync_api.Locator.click"
            ),
            d(
                30,
                "EFF101",
                "tp_sync_page",
                "playwright.sync_api.Page.wait_for_timeout"
            ),
        ]
    );
}

const IN_MEMORY: &str = r#"import anyio
from anyio.streams.memory import MemoryObjectReceiveStream, MemoryObjectSendStream
from pydantic import BaseModel


class Node(BaseModel):
    flag: bool = False


async def tn_streams():
    send: MemoryObjectSendStream[int]
    receive: MemoryObjectReceiveStream[int]
    send, receive = anyio.create_memory_object_stream(10)
    send.send_nowait(1)
    send.clone().close()
    await send.send(2)
    receive.receive_nowait()
    return await receive.receive()


async def tn_process():
    async with await anyio.open_process(["ls"]) as process:
        process.terminate()
        await process.wait()


def tn_dump(node: Node) -> dict[str, object]:
    return node.model_dump(exclude_unset=True)


def tn_dump_json(node: Node) -> str:
    return node.model_dump_json()


def tp_rebuild() -> None:
    Node.model_rebuild()
"#;

/// anyio's memory object streams pass objects between tasks in memory and a process handle
/// signals its process without waiting; a pydantic model's dumps read it into new values. An
/// effect boundary that reports the calls heki cannot resolve finds each of them in the
/// catalog (`model_rebuild` stays unresolved: it changes the class, which no row describes).
#[test]
fn memory_streams_process_handles_and_model_dumps_are_resolved() {
    let config = r#"[tool.heki.effect-boundaries-defaults]
unresolved = "report"
forbid-writes = ["Node.flag"]

[[tool.heki.effect-boundaries]]
name = "all"
scopes = ["app"]
allow-writes = []
"#;
    let got = check_configured("l2_in_memory", config, "app.py", IN_MEMORY, "EFF201");
    assert_eq!(
        got,
        vec![d(36, "EFF201", "tp_rebuild", "all:unresolved-calls")],
        "{got:?}"
    );
}

/// The async uses of four libraries that do no I/O, each file with a positive control.
const CONTROL_LIBRARIES: [(&str, &str); 4] = [
    (
        "log.py",
        r#"import io
import logging
import sys

from loguru import logger


async def default_log():
    logger.info("hello")


async def configure_stderr():
    logger.add(sys.stderr)


async def configure_file():
    logger.add("out.log")


async def configure_stdout():
    logger.add(sys.stdout, level="INFO")


async def configure_buffer():
    logger.add(io.StringIO())


async def configure_handler():
    logger.add(logging.StreamHandler())


async def configure_unknown(sink):
    logger.add(sink)


async def bound_log():
    logger.bind(request=1).info("hello")
    logger.opt(lazy=True).debug("hello")


import time


async def positive_control():
    time.sleep(0.1)


from pathlib import Path


def sink_function(message):
    pass


async def configure_lambda():
    logger.add(lambda message: None)


async def configure_function():
    logger.add(sink_function)


async def configure_path_object():
    logger.add(Path("out.log"))
"#,
    ),
    (
        "console.py",
        r#"from rich.color import Color
from rich.console import Console
from rich.table import Table


async def default_console():
    Console().print("hello")


async def add_row():
    Table().add_row("item")


async def parse_color():
    return Color.parse("red")


async def save_recording():
    console = Console(record=True)
    console.log("hello")
    console.save_html("out.html")


import time


async def positive_control():
    time.sleep(0.1)
"#,
    ),
    (
        "versions.py",
        r#"from packaging.requirements import Requirement
from packaging.utils import canonicalize_name
from packaging.version import parse


async def simple_version():
    return parse("1.2")


async def normalized():
    return canonicalize_name("Some_Name")


async def required():
    return Requirement("wheel>=0.1")


import time


async def positive_control():
    time.sleep(0.1)
"#,
    ),
    (
        "schemas.py",
        r#"from jsonschema import Draft202012Validator, validate
from jsonschema.validators import validator_for


async def local_schema():
    validate(1, {"type": "integer"})


async def select_class():
    return validator_for({"type": "integer"})


async def local_valid():
    return Draft202012Validator({"type": "integer"}).is_valid(1)


import time


async def positive_control():
    time.sleep(0.1)
"#,
    ),
];

/// Every diagnostic `heki check` with `args` gives on the four files of [`CONTROL_LIBRARIES`].
fn control_diagnostics(name: &str, args: &[&str]) -> Vec<Value> {
    let p = Project::new(name);
    for (rel, source) in CONTROL_LIBRARIES {
        p.write(rel, source);
    }
    let mut all = vec!["check", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.heki(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, rule, qualname, target)` of every diagnostic `heki check` with `args` gives
/// on the four files of [`CONTROL_LIBRARIES`].
fn check_control_libraries(
    name: &str,
    args: &[&str],
) -> Vec<(String, u64, String, String, String)> {
    let mut out: Vec<_> = control_diagnostics(name, args)
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// `(line, certainty)` of the `EFF105` reports on `log.py`.
fn log_sink_certainties(name: &str) -> Vec<(u64, String)> {
    let mut out: Vec<_> = control_diagnostics(name, &["--select", "EFF105"])
        .iter()
        .filter(|d| d["path"] == "log.py" && d["rule_code"] == "EFF105")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn control(
    path: &str,
    line: u64,
    rule: &str,
    qualname: &str,
    target: &str,
) -> (String, u64, String, String, String) {
    (
        path.into(),
        line,
        rule.into(),
        qualname.into(),
        target.into(),
    )
}

/// Logging and console output are excluded as `logging` is, a loguru sink that names a file
/// opens it, and a stream, a buffer, a handler, or a function opens nothing: by default only the
/// positive controls are reported, and with `EFF105` selected the file sink, the path object,
/// and the saved recording too, and the sinks heki cannot type as a path (a parameter, a
/// lambda, a function) as heuristic reports: their file is not established.
#[test]
fn logging_and_console_output_report_only_their_files() {
    let controls = || {
        vec![
            control("console.py", 28, "EFF101", "positive_control", "time.sleep"),
            control("log.py", 45, "EFF101", "positive_control", "time.sleep"),
            control("schemas.py", 21, "EFF101", "positive_control", "time.sleep"),
            control(
                "versions.py",
                22,
                "EFF101",
                "positive_control",
                "time.sleep",
            ),
        ]
    };
    assert_eq!(
        check_control_libraries("l2_logging_default", &[]),
        controls()
    );
    let sink = |line, qualname| control("log.py", line, "EFF105", qualname, "loguru.logger.add");
    let mut expected = controls();
    expected.extend([
        control(
            "console.py",
            21,
            "EFF105",
            "save_recording",
            "rich.console.Console.save_html",
        ),
        sink(17, "configure_file"),
        sink(33, "configure_unknown"),
        sink(56, "configure_lambda"),
        sink(60, "configure_function"),
        sink(64, "configure_path_object"),
    ]);
    expected.sort();
    assert_eq!(
        check_control_libraries("l2_logging_fs", &["--select", "EFF101,EFF105"]),
        expected
    );
    // Only a path heki establishes opens the file on every call; a sink of any other kind may
    // be a file, which a heuristic report says.
    let certainty = |line, certainty: &str| (line, certainty.to_owned());
    assert_eq!(
        log_sink_certainties("l2_logging_certainty"),
        vec![
            certainty(17, "exact"),
            certainty(33, "heuristic"),
            certainty(56, "heuristic"),
            certainty(60, "heuristic"),
            certainty(64, "exact"),
        ]
    );
}
