//! Guarded effects end to end (`heki_effect::guards`): an effect is not counted where a guard
//! on its path makes it not happen.
//!
//! - Lazy initialization (`EFF102` / `EFF103`): a client or query created only while an
//!   attribute is unset, which the code then sets, runs once per object, not on every loop
//!   iteration; so does a `functools.cached_property` getter. A client a `functools` cache or a
//!   container keyed by the call's arguments keeps is made once per key, unless the loop clears
//!   the cache, empties the container, or unsets the attribute. One only an unset local variable
//!   or a first-iteration flag lets run runs once per run of the loop, and one behind a module
//!   global once per process.
//! - Calls every way on from which leaves the loop (`EFF102` / `EFF103`): `return`, `break`,
//!   `raise` right after them, they run once per run of the loop.
//! - Futures known to be done (`EFF101`): `f.result()` under `if f.done():` or after
//!   `await asyncio.wrap_future(f)` returns at once.
//! - Child processes known to have exited (`EFF101`): `p.wait()` under
//!   `if p.poll() is not None:` or `if p.returncode is not None:` returns at once.
//! - Arguments that decide a guard (`EFF102`, `EFF101`): `load(name, cache=False)` does not
//!   reach the `if cache:` branch of the callee; neither does an omitted parameter whose literal
//!   default is falsy, nor a call of a `functools.partial` object holding `cache=False`, nor a
//!   call of a method whose decorator hands it the call's arguments (Django's
//!   `transaction.atomic`, a `contextmanager` function applied with a call).
//! - Tests the caller has made (`EFF105`): a call made only when `isinstance(self._input,
//!   PathLike)` is false does not reach the callee's `isinstance(self._input, PathLike)` branch.
//! - Paths or buffers (`EFF105`, `EFF101`, `EFF102`): an `io.StringIO` handed to a helper that
//!   opens its argument only when `hasattr(buf, "write")` is false does not reach the `open`;
//!   neither does `None` where the helper rebinds it to a buffer before `isinstance(buf, str)`.
//!
//! - Arguments a catalog case or state decides (`EFF101`): a helper sleeping for its parameter,
//!   opening the URL it is passed, or querying the connection it is passed does not wait where
//!   the call passes `0`, a `data:` URL, or a connection to a database in memory, as the same
//!   calls written inline do not; through two helpers and an omitted parameter too. A method
//!   called more than eight calls from the parameter is not followed back to it. Where the
//!   argument selects the wait (`5`, an `https:` URL, a connection opened on a file, a value
//!   heki cannot evaluate), the call through the helpers waits as the inline call does; one
//!   computed from the caller's own parameter is the caller's callers' to decide.
//!
//! Every fixture marks the lines that must be reported with the rule code in a comment
//! (`# EFF102`); every other line must not be.

mod common;

use common::Project;
use serde_json::Value;

/// `(path, line, rule)` of every diagnostic of `rules`.
fn reported(p: &Project, args: &[&str], rules: &[&str]) -> Vec<(String, u64, String)> {
    let diags = common::unfolded(p, args);
    let mut out: Vec<(String, u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
            )
        })
        .filter(|(_, _, r)| rules.contains(&r.as_str()))
        .collect();
    out.sort();
    out
}

/// The `(path, line, rule)` marks of `files`: a line ending in `# <RULE>` for each of `rules`.
fn marked(files: &[(&str, &str)], rules: &[&str]) -> Vec<(String, u64, String)> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            for rule in rules {
                if line.trim_end().ends_with(&format!("# {rule}")) {
                    out.push(((*path).to_owned(), i as u64 + 1, (*rule).to_owned()));
                }
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)], args: &[&str], rules: &[&str]) {
    let rules = common::with_tiers(rules);
    let rules = rules.as_slice();
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p, args, rules), marked(files, rules));
}

// ====================================================================== lazy initialization

/// A connection opened only while it is unset, reached directly, through overriding subclasses,
/// through an attribute of the receiver, through a pooled object, and through an early return
/// whose handler re-raises in a `finally`; and the shapes that run per call. The one that sets
/// the connection back to `None` (`returns_unset`) has a loop of its own: in the others it
/// would make the next lookup connect again.
const LAZY: &str = r#"import sqlite3

import requests


class Conn:
    def __init__(self) -> None:
        self._sock = None

    def _connect(self) -> object:
        requests.get("https://ocsp.example.com/")
        return object()

    def send(self, cmd: str) -> None:
        if not self._sock:
            self._sock = self._connect()

    def send_none(self, cmd: str) -> None:
        if self._sock is None:
            self._sock = self._connect()

    def send_none_left(self, cmd: str) -> None:
        if None is self._sock:
            self._sock = self._connect()

    def send_eq(self, cmd: str) -> None:
        if self._sock == None:
            self._sock = self._connect()

    def connect(self) -> None:
        if self._sock:
            return
        try:
            sock = self._connect()
        except OSError as e:
            err = ConnectionError("cannot connect")
            try:
                raise err from e
            finally:
                err = None
        self._sock = sock

    def connect_not_none(self) -> None:
        if self._sock is not None:
            return
        self._sock = self._connect()

    def connect_ne(self) -> object:
        if self._sock != None:
            return self._sock
        self._sock = self._connect()
        return self._sock

    def send_packed(self, data: bytes) -> None:
        if not self._sock:
            self.connect()

    def always(self, cmd: str) -> None:
        self._sock = self._connect()

    def sometimes(self, cmd: str, ok: bool) -> None:
        if not self._sock:
            if ok:
                self._sock = self._connect()
            else:
                self._connect()

    def returns_unset(self) -> None:
        if not self._sock:
            self._connect()
            return
        self._sock = None

    def poll(self, urls: list[str]) -> None:
        for u in urls:
            if self._sock is None:
                requests.get(u)  # EFF102
        self._sock = object()


class SSLConn(Conn):
    def __init__(self, validate: bool) -> None:
        super().__init__()
        self.validate = validate

    def _connect(self) -> object:
        sock = super()._connect()
        if self.validate:
            requests.get("https://ocsp.example.com/")
        return sock


class Pool:
    def __init__(self) -> None:
        self.free: list[Conn] = []

    def get(self) -> Conn:
        return self.free.pop() if self.free else Conn()


class Client:
    def __init__(self, pool: Pool) -> None:
        self.pool = pool
        self.conn: Conn = Conn()

    def execute(self, cmd: str) -> None:
        self.pool.get().send(cmd)

    def reset(self) -> None:
        self.conn.send("UNWATCH")

    def ensure(self) -> None:
        if self.conn._sock is None:
            self.conn._sock = self.conn._connect()


class Cache:
    def __init__(self) -> None:
        self._session = None

    def fetch_all(self, urls: list[str]) -> None:
        for u in urls:
            if self._session is None:
                self._session = requests.Session()
            self._session.get(u)

    def fetch_inside(self, urls: list[str]) -> None:
        if self._session is None:
            for u in urls:
                requests.get(u)  # EFF102
            self._session = object()

    def fetch_fresh(self, urls: list[str]) -> None:
        for u in urls:
            c = Cache()
            if c._session is None:
                c._session = requests.Session()  # EFF102

    def fetch_either(self, urls: list[str], flag: bool) -> None:
        for u in urls:
            c = Cache() if flag else Cache()
            if c._session is None:
                c._session = requests.Session()  # EFF102


class Store:
    def __init__(self, cur: sqlite3.Cursor) -> None:
        self.cur = cur
        self._columns = None

    def columns(self) -> object:
        if self._columns is None:
            self._columns = self.cur.execute("SELECT * FROM meta")
        return self._columns

    def rows(self) -> object:
        return self.cur.execute("SELECT * FROM rows")


def send_to(conn: Conn, cmd: str) -> None:
    conn.send(cmd)


def run(conn: Conn, store: Store, client: Client, cmds: list[str], conns: list[Conn]) -> None:
    for cmd in cmds:
        conn.send(cmd)
        conn.send_none(cmd)
        conn.send_none_left(cmd)
        conn.send_eq(cmd)
        conn.connect()
        conn.connect_not_none()
        conn.connect_ne()
        conn.send_packed(b"x")
        conn.always(cmd)  # EFF102
        conn.sometimes(cmd, True)  # EFF102
        Conn().send(cmd)  # EFF102
        send_to(conn, cmd)
        send_to(*conns)  # EFF102
        client.execute(cmd)
        client.reset()
        client.ensure()
        Client(Pool()).execute(cmd)  # EFF102
        store.columns()
        store.rows()  # EFF103
    c = Conn()
    for cmd in cmds:
        c.send(cmd)
    for k in conns:
        k.send("x")


def run_any(conn: Conn, cmds: list[str]) -> None:
    for cmd in cmds:
        conn.send(cmd)


def run_unset(conn: Conn, cmds: list[str]) -> None:
    for cmd in cmds:
        conn.returns_unset()  # EFF102


async def handler(conn: Conn) -> None:
    conn.send("x")  # EFF101 [heuristic]
"#;

#[test]
fn lazy_initialization_runs_once_per_object() {
    check_marks(
        "guards_lazy",
        &[("pkg/__init__.py", ""), ("pkg/lazy.py", LAZY)],
        &[],
        &["EFF101", "EFF102", "EFF103"],
    );
}

/// A lazy initialization written with `hasattr`, `getattr(..., None)`, `try` / `except
/// AttributeError` (also after a clause that takes another error), or a store through
/// `object.__setattr__` runs once per object as one under a `None` test does. One under
/// `except KeyError` runs on every call, and so may one whose `try` body can raise
/// `AttributeError` from more than its one attribute read (a method call, a second read) or
/// whose clause also takes another error.
#[test]
fn lazy_initialization_spelled_otherwise_runs_once_per_object() {
    let source = r#"import requests


class Lazy:
    def __init__(self) -> None:
        self._conn = None

    def by_hasattr(self) -> None:
        if not hasattr(self, "_session"):
            self._session = requests.Session()

    def by_getattr(self) -> None:
        if getattr(self, "_client", None) is None:
            self._client = requests.Session()

    def by_try(self) -> object:
        try:
            return self._pool
        except AttributeError:
            self._pool = requests.Session()
            return self._pool

    def by_try_call(self) -> object:
        try:
            self._used.get_adapter("https://example.com/")
            return self._used
        except AttributeError:
            self._used = requests.Session()
            return self._used

    def by_try_second_read(self) -> object:
        try:
            return self._nested.adapters
        except AttributeError:
            self._nested = requests.Session()
            return self._nested.adapters

    def by_try_two_types(self) -> object:
        try:
            return self._either
        except (AttributeError, TypeError):
            self._either = requests.Session()
            return self._either

    def by_setattr(self) -> None:
        if self._conn is None:
            object.__setattr__(self, "_conn", requests.Session())

    def by_other_error(self) -> object:
        try:
            return self._other
        except KeyError:
            self._other = requests.Session()
            return self._other

    def by_second_clause(self) -> object:
        try:
            return self._second
        except KeyError:
            raise
        except AttributeError:
            self._second = requests.Session()
            return self._second


def run(lazy: Lazy, urls: list[str]) -> None:
    for u in urls:
        lazy.by_hasattr()
        lazy.by_getattr()
        lazy.by_try()
        lazy.by_try_call()  # EFF102
        lazy.by_try_second_read()  # EFF102
        lazy.by_try_two_types()  # EFF102
        lazy.by_setattr()
        lazy.by_other_error()  # EFF102
        lazy.by_second_clause()
"#;
    check_marks(
        "guards_lazy_spelled",
        &[("pkg/__init__.py", ""), ("pkg/lazy.py", source)],
        &[],
        &["EFF101", "EFF102", "EFF103"],
    );
}

/// A `functools.cached_property` getter runs once per instance, as a lazy initialization of
/// `self` does, through any number of calls: `cached_property` from `functools`, from a module
/// of the project that imports it, or from `kombu.utils`, which re-exports it. Reading one in
/// a loop on an instance the loop does not construct, also one of the instances a loop
/// iterates over, does not run it per iteration; on one it constructs in each iteration it
/// does. A plain `@property` runs on every read, and the event loop blocks the one time.
const CACHED: &str = r#"import functools
import sqlite3

import requests
from kombu.utils import cached_property as kombu_cached

from pkg.compat import cached_property


class Downloader:
    @functools.cached_property
    def db(self):
        return sqlite3.connect("cookies.db")

    @cached_property
    def session(self):
        return requests.Session()

    @kombu_cached
    def client(self):
        return requests.Session()

    @property
    def fresh(self):
        return requests.Session()

    @functools.cached_property
    def pooled(self):
        if self._pool is None:
            self._pool = requests.Session()
        return self._pool

    def available(self, target):
        return self.db is not None

    def first_comp(self, targets):
        return [t for t in targets if self.available(t)]

    def each(self, urls):
        for u in urls:
            self.session.get(u)
            self.client.get(u)
            self.pooled.get(u)
            self.fresh.get(u)  # EFF102


def loops(d: Downloader, ds: list[Downloader], targets):
    for t in targets:
        d.available(t)
        Downloader().available(t)  # EFF102
    for e in ds:
        e.available(1)


async def handler(d: Downloader):
    return d.db  # EFF101 [heuristic]
"#;

#[test]
fn cached_properties_run_once_per_instance() {
    check_marks(
        "guards_cached",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/compat.py", "from functools import cached_property\n"),
            ("pkg/cached.py", CACHED),
        ],
        &[],
        &["EFF101", "EFF102", "EFF103"],
    );
}

/// A function a `functools` cache that never evicts keeps the results of runs once per distinct
/// arguments, as a lazy initialization of its parameters: `functools.cache`, or
/// `functools.lru_cache` with `maxsize=None` (by keyword or position, beside `typed`), also
/// imported by name, on a method (its `self` is part of the key), with a parameter left to its
/// default, and with the arguments `*args` and `**kwargs` collect. A call in a loop with a
/// constant, a value made before the loop, or each item the loop steps through makes one client
/// per key, which the cache keeps, also through a wrapper that clears nothing. Reported: a bounded
/// cache of a function with parameters (`@lru_cache`, `lru_cache()` and `maxsize=32` keep 128 or
/// 32 and may evict; [`ONE_KEY`] has the functions without parameters), a size an unpacked
/// argument may set, `maxsize=0`, a decorator beside the cache that may replace the function, a
/// second cache stacked on the first, a key the loop constructs in each iteration, a cache the
/// loop clears, also through another name for the function, and a wrapper that clears the cache
/// before each call. Clearing another function's cache keeps it. A keyword a `functools.partial`
/// object holds and `**kwargs` collects is not known to be the same object on every call:
/// reported.
const CACHE_DECORATED: &str = r#"import functools
from functools import cache, lru_cache

import requests


class Key:
    def __init__(self, name):
        self.name = name


OPTIONS = {"maxsize": 0}


def logged(func):
    return func


@functools.cache
def session(key):
    return requests.Session()


@lru_cache
def bare(key):
    return requests.Session()


@functools.lru_cache(maxsize=None)
def unbounded(key):
    return requests.Session()


@functools.lru_cache()
def empty_parens(key):
    return requests.Session()


@functools.lru_cache(maxsize=32)
def bounded(key):
    return requests.Session()


@cache
def by_name(key):
    return requests.Session()


@cache
def defaulted(key="api"):
    return requests.Session()


@cache
def collected(*args, **kwargs):
    return requests.Session()


@functools.lru_cache(None)
def positional_none(key):
    return requests.Session()


@functools.lru_cache(maxsize=None, typed=True)
def typed(key):
    return requests.Session()


@functools.lru_cache(typed=False, **OPTIONS)
def unpacked(key):
    return requests.Session()


@functools.lru_cache(maxsize=0)
def keeps_nothing(key):
    return requests.Session()


@functools.cache
@logged
def wrapped(key):
    return requests.Session()


@functools.cache
@functools.lru_cache(maxsize=None)
def stacked(key):
    return requests.Session()


class Api:
    @functools.lru_cache(maxsize=None)
    def client(self, region):
        return requests.Session()


retrying = functools.partial(collected, retries=3)
reset_session = session


def plain_session():
    return session("api")


def fresh_session():
    session.cache_clear()
    return session("api")


def kept(api: Api, urls, region):
    shared = Key("shared")
    for url in urls:
        session("api").get(url)
        unbounded("api").get(url)
        by_name(region).get(url)
        defaulted().get(url)
        collected("api", retries=3).get(url)
        collected().get(url)
        session(shared).get(url)
        session(url).get(url)
        api.client("eu").get(url)
        positional_none("api").get(url)
        typed("api").get(url)
        plain_session().get(url)


def made_again(urls):
    for url in urls:
        keeps_nothing("api").get(url)  # EFF102
        unpacked("api").get(url)  # EFF102
        empty_parens("api").get(url)  # EFF102
        bounded("api").get(url)  # EFF102
        bare("api").get(url)  # EFF102
        wrapped("api").get(url)  # EFF102
        stacked("api").get(url)  # EFF102
        session(Key(url)).get(url)  # EFF102
        collected(Key(url)).get(url)  # EFF102
        retrying("api").get(url)  # EFF102


def cleared(urls):
    for url in urls:
        session("api").get(url)  # EFF102
        session.cache_clear()
    for url in urls:
        session("api").get(url)
        by_name.cache_clear()
    for url in urls:
        session("api").get(url)  # EFF102
        reset_session.cache_clear()
    for url in urls:
        fresh_session().get(url)  # EFF102
"#;

#[test]
fn cached_functions_run_once_per_key() {
    check_marks(
        "guards_cache_decorated",
        &[("pkg/__init__.py", ""), ("pkg/cached.py", CACHE_DECORATED)],
        &[],
        &["EFF102"],
    );
}

/// A function without parameters has one key, which a `functools.lru_cache` that keeps anything
/// never evicts: `@lru_cache`, `@lru_cache()` and `maxsize=1` run it once in a loop, as
/// `functools.cache` does, also through a wrapper. Reported: `maxsize=0`, a size heki cannot read
/// (an unpacked argument, a name), a function with a parameter (one with a default, a method's
/// `self`, `*args`, `**kwargs`), a cache the loop clears, and a function that never returns.
const ONE_KEY: &str = r#"from functools import cache, lru_cache
from sqlite3 import connect

import requests

DB = connect("app.db")
OPTIONS = {"maxsize": 0}
SIZE = 0


@lru_cache
def bare():
    return requests.Session()


@lru_cache()
def empty_parens():
    return requests.Session()


@lru_cache(maxsize=1)
def one():
    return requests.Session()


@lru_cache(maxsize=1)
def settings():
    return DB.execute("SELECT * FROM settings").fetchone()


@cache
def unbounded():
    return requests.Session()


@lru_cache(maxsize=0)
def keeps_nothing():
    return requests.Session()


@lru_cache(maxsize=0)
def read_again():
    return DB.execute("SELECT * FROM settings").fetchone()


@lru_cache(**OPTIONS)
def unpacked():
    return requests.Session()


@lru_cache(maxsize=SIZE)
def named_size():
    return requests.Session()


@lru_cache(maxsize=1)
def defaulted(region="eu"):
    return requests.Session()


@lru_cache(maxsize=1)
def positional(*args):
    return requests.Session()


@lru_cache(maxsize=1)
def keywords(**kwargs):
    return requests.Session()


@lru_cache(maxsize=1)
def failing():
    requests.Session()
    raise OSError


class Api:
    @lru_cache(maxsize=1)
    def client(self):
        return requests.Session()


def wrapped():
    return one()


def kept(urls):
    for url in urls:
        bare().get(url)
        empty_parens().get(url)
        one().get(url)
        wrapped().get(url)
        unbounded().get(url)
        settings()


def made_again(api: Api, urls):
    for url in urls:
        keeps_nothing().get(url)  # EFF102
        read_again()  # EFF103 [heuristic]
        unpacked().get(url)  # EFF102
        named_size().get(url)  # EFF102
        defaulted().get(url)  # EFF102
        positional().get(url)  # EFF102
        keywords().get(url)  # EFF102
        api.client().get(url)  # EFF102
    for url in urls:
        try:
            failing()  # EFF102
        except OSError:
            pass


def cleared(urls):
    for url in urls:
        one().get(url)  # EFF102
        one.cache_clear()
    for url in urls:
        unbounded().get(url)  # EFF102
        unbounded.cache_clear()
"#;

#[test]
fn a_bounded_cache_keeps_the_one_key_of_a_function_without_parameters() {
    check_marks(
        "guards_cache_one_key",
        &[("pkg/__init__.py", ""), ("pkg/one_key.py", ONE_KEY)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A cache stores a result only when the body returns: a cached function or a
/// `cached_property` getter that always raises makes its client again on every call, which a
/// loop catching the exception repeats. So does any cached call inside a `try` whose handler
/// goes round the loop, also through a `with` statement, since heki does not know which keys
/// raise. One outside any `try`, or under a handler that leaves the loop, keeps it.
const CACHE_RAISING: &str = r#"import functools

import requests


@functools.cache
def failing(key):
    requests.Session()
    raise OSError(key)


@functools.cache
def checked(key):
    session = requests.Session()
    if not key:
        raise OSError(key)
    return session


class Lazy:
    @functools.cached_property
    def client(self):
        requests.Session()
        raise OSError("down")


def retried(lazy: Lazy, urls):
    for url in urls:
        try:
            failing("api")  # EFF102
        except OSError:
            pass
        try:
            lazy.client  # EFF102
        except OSError:
            pass
        try:
            checked(False)  # EFF102
        except OSError:
            pass
        try:
            with open(url):
                checked("api")  # EFF102
        except OSError:
            continue
        checked("api").get(url)
        try:
            checked("eu").get(url)
        except OSError:
            break
"#;

#[test]
fn cached_functions_that_never_return_store_nothing() {
    check_marks(
        "guards_cache_raising",
        &[("pkg/__init__.py", ""), ("pkg/cached.py", CACHE_RAISING)],
        &[],
        &["EFF102"],
    );
}

/// The receiver of a cached method is part of the key, also where `*args` collects it: a
/// receiver the loop constructs in each iteration misses the cache each time, one that stays
/// the same object keeps the client.
const CACHE_RECEIVER: &str = r#"import functools

import requests


class Api:
    @functools.cache
    def client(*args):
        return requests.Session()

    @functools.cache
    def named(self, *args, **kwargs):
        return requests.Session()


def per_receiver(api: Api, urls):
    for url in urls:
        Api().client().get(url)  # EFF102
        Api().client("eu").get(url)  # EFF102
        Api().named(region="eu").get(url)  # EFF102
        api.client().get(url)
        api.client("eu").get(url)
        api.named("eu", region="eu").get(url)
"#;

#[test]
fn cached_methods_key_on_their_receiver() {
    check_marks(
        "guards_cache_receiver",
        &[("pkg/__init__.py", ""), ("pkg/cached.py", CACHE_RECEIVER)],
        &[],
        &["EFF102"],
    );
}

/// A client made only where a lookup of a key in a dict that outlives the call misses, which
/// every way on from there stores under that key, is kept once per object holding the dict and
/// per key: after `key in c` or `key not in c`, which `c.setdefault(key, v)` also fills, a
/// `None` test of `c.get(key)` that stores an instance, or in the `except KeyError:` (or
/// `LookupError`) clause of a `try` whose body can raise one only from `c[key]`, in a dict an
/// attribute or a module global holds, also one the function sets lazily
/// before the lookup, as `if c is None: c = {}` over a dict heki infers anyway, which drops
/// nothing. An attribute `__init__` sets to `None` and only the memo's method sets to `{}` is
/// such a dict: every store that binds a value binds a dict, so the lookup reads the dict the
/// first call stores. Reported: a lookup heki cannot show to be a dict's (a list's `in` tests
/// its elements, `c[0] = v` sets an index), a falsy test of `c.get(key)`, a `setdefault` after
/// a `None` test of `c.get(key)` (it keeps an item `None`), an `except KeyError:` clause whose
/// `try` also reads another item, calls something or raises, a clause that also takes another
/// type (`except (KeyError, NameError):`), a scan of the elements,
/// `c.setdefault(key, Session())` alone, whose argument is made on every call, a dict held
/// where heki infers no dict (a module global set
/// to `{}` lazily from `None`), a memo that never stores, stores on some paths only or under
/// another key, one the function empties, rebinds, evicts from, or pops or deletes the item
/// from before it returns, a wrapper that empties the memo before the call, and a loop that
/// empties, deletes from, stores `None` in or rebinds the container or unsets a lazily set
/// attribute, also through a copy of it or through another parameter that may be the same
/// object, and a loop that empties a container heki cannot tell apart from the memo's (a
/// parameter), also for a memo the function keeps itself in the loop, a pool a module global
/// holds, and a cached method. A
/// literal key is the same key on every call, also where the miss imports what it makes the
/// client with, a bytes literal is not known to be. A memo in a container of an object the
/// function constructs keeps nothing past the call. A lazy attribute of an object a call
/// returns, set from another call, is kept until a loop unsets it. A loop that stores an
/// instance under another key, empties another attribute's container or one it constructs, or
/// empties a container of the object a module global keeps does not drop the memo.
const KEYED: &str = r#"import functools

import requests

_SESSIONS = {}
_RENEWED = {}
_LISTED = [None]
_LAZY = None
_engine = None


class Engine:
    def __init__(self):
        self.client = requests.Session()
        self.loaded = {}


def engine():
    global _engine
    if _engine is None:
        _engine = Engine()
    return _engine


def indexed(name):
    return name in engine().loaded


def shared(host):
    if host not in _SESSIONS:
        _SESSIONS[host] = requests.Session()
    return _SESSIONS[host]


def shared_by_setdefault(host):
    if host not in _SESSIONS:
        _SESSIONS.setdefault(host, requests.Session())
    return _SESSIONS[host]


def shared_by_lookup_error(host):
    try:
        return _SESSIONS[host]
    except LookupError:
        _SESSIONS[host] = requests.Session()
        return _SESSIONS[host]


def shared_by_key_or_name_error(host):
    try:
        return _SESSIONS[host]
    except (KeyError, NameError):
        _SESSIONS[host] = requests.Session()
        return _SESSIONS[host]


def lazy_shared(host):
    global _LAZY
    if _LAZY is None:
        _LAZY = {}
    if host not in _LAZY:
        _LAZY[host] = requests.Session()
    return _LAZY[host]


def renewed_shared(host):
    global _RENEWED
    if _RENEWED is None:
        _RENEWED = {}
    if host not in _RENEWED:
        _RENEWED[host] = requests.Session()
    return _RENEWED[host]


def listed():
    if 0 not in _LISTED:
        _LISTED[0] = requests.Session()
    return _LISTED[0]


def refreshed(host):
    _SESSIONS.clear()
    if host not in _SESSIONS:
        _SESSIONS[host] = requests.Session()
    return _SESSIONS[host]


class Pool:
    def __init__(self):
        self._sessions = {}
        self._renewed = {}
        self._instances = []
        self._session = None
        self._lazy = None
        self._hosts = []
        self._clients = []
        self._rows = []
        self._tagged = []
        self._listed = []
        self._tagged_lists = []

    def by_in(self, key):
        if key in self._sessions:
            return self._sessions[key]
        session = requests.Session()
        self._sessions[key] = session
        return session

    def by_not_in(self, key):
        if key not in self._sessions:
            self._sessions[key] = requests.Session()
        return self._sessions[key]

    def by_get(self, key):
        session = self._sessions.get(key)
        if session is None:
            session = requests.Session()
            self._sessions[key] = session
        return session

    def by_key_error(self, key):
        try:
            return self._sessions[key]
        except KeyError:
            session = self._sessions[key] = requests.Session()
            return session

    def by_key_error_literal(self):
        try:
            return self._sessions["main"]
        except KeyError:
            session = self._sessions["main"] = requests.Session()
            return session

    def by_key_error_other_first(self, key):
        try:
            self._renewed["main"]
            return self._sessions[key]
        except KeyError:
            session = self._sessions[key] = requests.Session()
            return session

    def by_key_error_after_call(self, key):
        try:
            self.check(key)
            return self._sessions[key]
        except KeyError:
            session = self._sessions[key] = requests.Session()
            return session

    def by_key_error_raised(self, key, stale):
        try:
            if stale:
                raise KeyError
            return self._sessions[key]
        except KeyError:
            session = self._sessions[key] = requests.Session()
            return session

    def by_scan(self, **kwargs):
        for key, instance in self._instances:
            if key == kwargs:
                return instance
        instance = requests.Session()
        self._instances.append((kwargs, instance))
        return instance

    def warm(self, host):
        for known in self._hosts:
            if host == known:
                return known
        self._clients.append(requests.Session())
        self._hosts.append(host)
        return host

    def lazy_container(self, key):
        if self._lazy is None:
            self._lazy = {}
        if key not in self._lazy:
            self._lazy[key] = requests.Session()
        return self._lazy[key]

    def renewed(self, key):
        if self._renewed is None:
            self._renewed = {}
        if key not in self._renewed:
            self._renewed[key] = requests.Session()
        return self._renewed[key]

    def evicting(self, key):
        if key in self._sessions:
            return self._sessions[key]
        if len(self._sessions) > 100:
            self._sessions.popitem()
        session = requests.Session()
        self._sessions[key] = session
        return session

    def reset_first(self, key):
        self._sessions.clear()
        if key in self._sessions:
            return self._sessions[key]
        session = requests.Session()
        self._sessions[key] = session
        return session

    def rebind_first(self, key):
        self._sessions = {}
        if key not in self._sessions:
            self._sessions[key] = requests.Session()
        return self._sessions[key]

    def by_get_falsy(self, key):
        session = self._sessions.get(key)
        if not session:
            session = self._sessions[key] = requests.Session()
        return session

    def pop_on_return(self, key):
        if key not in self._sessions:
            self._sessions[key] = requests.Session()
        return self._sessions.pop(key)

    def del_on_return(self, key):
        if key not in self._sessions:
            self._sessions[key] = requests.Session()
        session = self._sessions[key]
        del self._sessions[key]
        return session

    def by_setdefault(self, key):
        return self._sessions.setdefault(key, requests.Session())

    def by_in_setdefault(self, key):
        if key not in self._sessions:
            self._sessions.setdefault(key, requests.Session())
        return self._sessions[key]

    def by_get_setdefault(self, key):
        session = self._sessions.get(key)
        if session is None:
            session = self._sessions.setdefault(key, requests.Session())
        return session

    def never_stores(self, key):
        if key in self._sessions:
            return self._sessions[key]
        return requests.Session()

    def stores_sometimes(self, key, keep):
        if key in self._sessions:
            return self._sessions[key]
        session = requests.Session()
        if keep:
            self._sessions[key] = session
        return session

    def other_key(self, key):
        if key in self._sessions:
            return self._sessions[key]
        session = requests.Session()
        self._sessions["default"] = session
        return session

    def lazy(self):
        if self._session is None:
            self._session = requests.Session()
        return self._session

    def by_literal(self):
        if "main" not in self._sessions:
            self._sessions["main"] = requests.Session()
        return self._sessions["main"]

    def by_literal_imported(self):
        if "imported" not in self._sessions:
            from requests import Session
            from requests.adapters import HTTPAdapter
            session = Session()
            session.mount("https://", HTTPAdapter())
            self._sessions["imported"] = session
        return self._sessions["imported"]

    def fetch_all(self, urls):
        try:
            for url in urls:
                self.by_literal_imported().get(url)
        except requests.RequestException as e:
            print(e)

    def by_bytes(self):
        if b"main" not in self._sessions:
            self._sessions[b"main"] = requests.Session()
        return self._sessions[b"main"]

    def other_literal(self):
        if "main" not in self._sessions:
            self._sessions["backup"] = requests.Session()
        return self._sessions["main"]

    def both(self):
        if self._session is None:
            self._session = requests.Session()
        if "main" not in self._sessions:
            self._sessions["main"] = requests.Session()

    @functools.cache
    def cached(self, key):
        return requests.Session()


_POOL = Pool()


class Seen(dict):
    pass


def pooled(key):
    return _POOL.by_in(key)


def global_lazy():
    if _POOL._session is None:
        _POOL._session = requests.Session()


def make_session():
    return requests.Session()


def shared_pool():
    return _POOL


def warm_from_call():
    pool = shared_pool()
    if pool._session is None:
        pool._session = make_session()


def local_memo(key):
    pool = Pool()
    if key not in pool._sessions:
        pool._sessions[key] = requests.Session()
    return pool._sessions[key]


def reset_get(pool: Pool, key):
    pool._sessions.clear()
    return pool.by_in(key)


def caches():
    return Pool.cached


def kept(pool: Pool, pools: list[Pool], urls):
    for url in urls:
        shared("api").get(url)
        renewed_shared("api").get(url)
        pool.renewed("api").get(url)
        pool.lazy_container("api").get(url)
        pool.by_in("api").get(url)
        pool.by_not_in("api").get(url)
        pool.by_get("api").get(url)
        pool.by_key_error("api").get(url)
        pool.by_key_error_literal().get(url)
        pool.by_in_setdefault("api").get(url)
        shared_by_setdefault("api").get(url)
        shared_by_lookup_error("api").get(url)
        pool.by_in(url).get(url)
        pool.by_literal().get(url)
        pool.both()
        pooled("api").get(url)
        warm_from_call()
    for each in pools:
        each.by_in("api").get("https://example.com/")


def made_again(pool: Pool, urls):
    for url in urls:
        pool.by_setdefault("api").get(url)  # EFF102
        pool.by_get_setdefault("api").get(url)  # EFF102
        pool.by_get_falsy("api").get(url)  # EFF102
        pool.pop_on_return("api").get(url)  # EFF102
        pool.del_on_return("api").get(url)  # EFF102
        listed().get(url)  # EFF102
        reset_get(pool, "api").get(url)  # EFF102
        lazy_shared("api").get(url)  # EFF102
        pool.evicting("api").get(url)  # EFF102
        pool.warm("api")  # EFF102
        pool.by_scan(region="eu").get(url)  # EFF102
        pool.by_key_error_other_first("api").get(url)  # EFF102
        pool.by_key_error_after_call("api").get(url)  # EFF102
        pool.by_key_error_raised("api", True).get(url)  # EFF102
        shared_by_key_or_name_error("api").get(url)  # EFF102
        pool.never_stores("api").get(url)  # EFF102
        pool.stores_sometimes("api", True).get(url)  # EFF102
        pool.other_key("api").get(url)  # EFF102
        pool.other_literal().get(url)  # EFF102
        pool.by_bytes().get(url)  # EFF102
        local_memo(url).get(url)  # EFF102
        pool.reset_first("api").get(url)  # EFF102
        pool.rebind_first("api").get(url)  # EFF102
        refreshed("api").get(url)  # EFF102
        Pool().by_in("api").get(url)  # EFF102


def dropped(pool: Pool, urls):
    for url in urls:
        pool.by_in("api").get(url)  # EFF102
        pool._sessions.clear()
    for url in urls:
        shared("api").get(url)  # EFF102
        del _SESSIONS["api"]
    for url in urls:
        pool.lazy().get(url)  # EFF102
        pool._session = None
    sessions = pool._sessions
    for url in urls:
        pool.by_in("api").get(url)  # EFF102
        sessions.pop("api", None)
    for url in urls:
        pool.by_in("api").get(url)  # EFF102
        pool._sessions = {}
    same = pool
    for url in urls:
        pool.lazy().get(url)  # EFF102
        del same._session
    for url in urls:
        pool.by_get("api").get(url)  # EFF102
        pool._sessions["api"] = None
    for url in urls:
        pool.by_in("api").get(url)
        pool._sessions["web"] = pool
    for url in urls:
        warm_from_call()  # EFF102
        shared_pool()._session = None


def dropped_unknown(pool: Pool, cache: dict, urls):
    for url in urls:
        pool.by_in("api").get(url)  # EFF102
        cache.clear()


def dropped_through_globals(pool: Pool, urls):
    for url in urls:
        for part in url:
            pooled(part).get(url)  # EFF102
            _POOL._sessions.clear()
    for url in urls:
        pool.cached("eu").get(url)  # EFF102
        pool.cached.cache_clear()
    for url in urls:
        pool.cached("eu").get(url)  # EFF102
        caches().cache_clear()


def own_regions(pool: Pool, cache: dict, urls):
    for url in urls:
        if url not in _SESSIONS:
            _SESSIONS[url] = requests.Session()  # EFF102
        _SESSIONS.clear()
    for url in urls:
        if url not in _SESSIONS:
            _SESSIONS[url] = requests.Session()  # EFF102
        cache.clear()
    for url in urls:
        if pool._session is None:
            pool._session = requests.Session()  # EFF102
        del pool._session
    for url in urls:
        if url not in _SESSIONS:
            _SESSIONS[url] = requests.Session()
        pool._sessions.clear()
    for url in urls:
        if url not in pool._sessions:
            pool._sessions[url] = requests.Session()
    for url in urls:
        if url not in pool._sessions:
            pool._sessions[url] = requests.Session()  # EFF102
        pool._sessions.clear()


def not_dropped(pool: Pool, other: Pool, names):
    e = engine()
    for name in names:
        indexed(name)
        e.loaded.clear()
    for name in names:
        pool.by_in("api").get(name)
        shared("api").get(name)
        pool._instances.clear()
    seen = Seen()
    for name in names:
        pool.by_in("api").get(name)
        seen.clear()
    for name in names:
        pool.lazy().get(name)  # EFF102
        other._session = None
"#;

#[test]
fn keyed_lazy_initialization_runs_once_per_key() {
    check_marks(
        "guards_keyed",
        &[("pkg/__init__.py", ""), ("pkg/keyed.py", KEYED)],
        &[],
        &["EFF102"],
    );
}

/// A coroutine made and awaited later runs its body at the `await`, under the drops of the
/// function there: a wrapper that unsets the attribute the body sets lazily makes the client
/// again on every call, as it does around `await pool.session()`. One that drops nothing keeps
/// it, unless the loop also calls such a wrapper. A loop that unsets the attribute of an object
/// `*args` collects makes it again too.
const DEFERRED_LAZY: &str = r#"import requests


class Pool:
    def __init__(self):
        self._session = None
        self.client = None

    async def session(self):
        if self._session is None:
            self._session = requests.Session()
        return self._session


async def fresh(pool: Pool):
    pending = pool.session()
    session = await pending
    pool._session = None
    return session


async def fresh_directly(pool: Pool):
    session = await pool.session()
    pool._session = None
    return session


async def shared(pool: Pool):
    pending = pool.session()
    return await pending


def client(*pools):
    pool = pools[0]
    if pool.client is None:
        pool.client = requests.Session()
    return pool.client


def collected(pool: Pool, urls):
    for url in urls:
        pool.client = None
        client(pool).get(url)  # EFF102


def kept_collected(pool: Pool, urls):
    for url in urls:
        client(pool).get(url)


async def renewed(pool: Pool, urls):
    for url in urls:
        (await fresh(pool)).get(url)  # EFF102
        (await fresh_directly(pool)).get(url)  # EFF102
        (await shared(pool)).get(url)  # EFF102


async def reused(pool: Pool, urls):
    for url in urls:
        (await shared(pool)).get(url)
"#;

#[test]
fn deferred_lazy_initialization_keeps_its_drops() {
    check_marks(
        "guards_deferred_lazy",
        &[("pkg/__init__.py", ""), ("pkg/pool.py", DEFERRED_LAZY)],
        &[],
        &["EFF102"],
    );
}

/// A local variable a loop carries, made only while it is unset (`if conn is None: conn =
/// connect()`, `conn = conn or connect()`, also a parameter's default), and a call only a
/// first-iteration flag lets run (`if first: ...; first = False`, `if not seen:`), run once
/// per run of the loop, as does a loop around both loops that keeps the variable, and a loop
/// that also empties a container (only its own stores drop a local variable), and a variable a
/// nested function also sets (`nonlocal`) where it is called only outside the loop. A module
/// global set the same way (`global _session`) is set once per process, for every caller.
/// Reported: a variable reset in the loop (also by a handler, by a call of a nested function
/// setting it, also through another name or a helper, or by one handed on or not a plain
/// function, which may run anywhere), or set there to a value the
/// branch does not compute (`prev = row`, which may be `None`), a branch that does not always
/// set it, a loop that starts it unset in each iteration, a flag set again in each iteration,
/// a global the branch does not set, and a global the function also sets back to `None` before
/// the test or after the initialization (one set back before a `raise` undoes a failed
/// initialization only), which also makes a function keeping it in the same loop make it again.
const LOCAL_LAZY: &str = r#"import sqlite3

import requests

_session = None
_warned = False


def lazy_none(urls):
    s = None
    for u in urls:
        if s is None:
            s = requests.Session()
        s.get(u)


def lazy_not(urls, s=None):
    for u in urls:
        if not s:
            s = requests.Session()
        s.get(u)


def lazy_or(urls):
    s = None
    for u in urls:
        s = s or requests.Session()
        s.get(u)


def lazy_query(cur: sqlite3.Cursor, ids):
    cols = None
    for i in ids:
        if cols is None:
            cols = cur.execute("SELECT * FROM meta").fetchall()
        print(cols, i)


def lazy_outer_kept(groups):
    s = None
    for g in groups:
        for u in g:
            if s is None:
                s = requests.Session()
            s.get(u)


def lazy_beside_drop(urls, cache: dict):
    s = None
    for u in urls:
        if s is None:
            s = requests.Session()
        s.get(u)
        cache.clear()


def lazy_marker(cur: sqlite3.Cursor, ids):
    marker = None
    for i in ids:
        if marker is None:
            cur.execute("SELECT 1")
            marker = 1


def lazy_last(urls):
    last = object()
    for u in urls:
        if last is not None:
            requests.get(u)
            last = None


def lazy_break(urls, c):
    if c:
        s = requests.Session()
    else:
        s = None
    for u in urls:
        if s is None:
            s = requests.Session()
            break


def lazy_reset(urls):
    s = None
    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
        s = None


def lazy_param_reset(urls, default):
    s = None
    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        if not u:
            s = default


def lazy_sometimes(urls, ok):
    s = None
    for u in urls:
        if s is None:
            if ok:
                s = requests.Session()  # EFF102
            else:
                requests.Session()  # EFF102


def lazy_outer_reset(groups):
    for g in groups:
        s = None
        for u in g:
            if s is None:
                s = requests.Session()  # EFF102
            s.get(u)


def lazy_reset_on_error(urls):
    s = None
    for u in urls:
        try:
            if s is None:
                s = requests.Session()  # EFF102
            s.get(u)
        except OSError:
            s = None


def first_flag(cur: sqlite3.Cursor, ids):
    first = True
    for i in ids:
        if first:
            cur.execute("SELECT 1")
            first = False


def seen_flag(urls):
    seen = False
    for u in urls:
        if not seen:
            requests.get(u)
            seen = True


def prev_none(cur: sqlite3.Cursor, rows):
    prev = None
    for r in rows:
        if prev is None:
            cur.execute("SELECT 1")  # EFF103 [heuristic]
        prev = r


def prev_reset(cur: sqlite3.Cursor, rows):
    prev = None
    for r in rows:
        if prev is None:
            cur.execute("SELECT 1")  # EFF103 [heuristic]
        prev = r if r else None


def empty_reset(cur: sqlite3.Cursor, rows):
    cache = []
    for r in rows:
        if not cache:
            cache = cur.execute("SELECT 1").fetchall()  # EFF103 [heuristic]
        if r:
            cache = []


def flag_set_each(urls):
    pending = None
    for u in urls:
        if pending is not None:
            requests.get(pending)  # EFF102
            pending = None
        pending = u


def session():
    global _session
    if _session is None:
        _session = requests.Session()
    return _session


def warn_once():
    global _warned
    if not _warned:
        _warned = True
        requests.get("https://example.com/warn")


def unset_global():
    global _session
    if _session is None:
        requests.Session()


def inline_global(urls):
    global _session
    for u in urls:
        if _session is None:
            _session = requests.Session()
        _session.get(u)


def reset_before():
    global _session
    _session = None
    if _session is None:
        _session = requests.Session()
    return _session


def reset_after():
    global _session
    if _session is None:
        _session = requests.Session()
    s = _session
    _session = None
    return s


def reset_sometimes(flag):
    global _session
    if _session is None:
        _session = requests.Session()
    s = _session
    if flag:
        _session = None
    return s


_conn = None


def connect_or_fail():
    global _conn
    if _conn is None:
        try:
            _conn = requests.Session()
        except OSError:
            _conn = None
            raise
    return _conn


def callers(urls):
    for u in urls:
        session().get(u)  # EFF102
        warn_once()
        connect_or_fail()
        unset_global()  # EFF102
        reset_before()  # EFF102
        reset_after()  # EFF102
        reset_sometimes(u)  # EFF102


def kept_callers(urls):
    for u in urls:
        session().get(u)


def cell_closed_after(urls):
    s = None

    def close():
        nonlocal s
        s = None

    for u in urls:
        if s is None:
            s = requests.Session()
        s.get(u)
    close()


def cell_closed_in_loop(urls):
    s = None

    def close():
        nonlocal s
        s = None

    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
        close()


def cell_close_handed_on(urls, on_error):
    s = None

    def close():
        nonlocal s
        s = None

    on_error(close)
    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)


def cell_reset_in_loop(urls):
    s = None

    def close():
        nonlocal s
        s = None

    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
        s = None
    close()


def cell_close_chosen(urls, quiet):
    s = None

    def close():
        nonlocal s
        s = None

    done = close if quiet else print
    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
        done()


def cell_close_called_by_a_helper(urls):
    s = None

    def close():
        nonlocal s
        s = None

    def fail():
        close()

    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
        fail()


def cell_close_renamed(urls):
    s = None

    def close():
        nonlocal s
        s = None

    stop = close
    for u in urls:
        if s is None:
            s = requests.Session()
        s.get(u)
    stop()


async def cell_closed_by_a_coroutine(urls):
    s = None

    async def close():
        nonlocal s
        s = None

    for u in urls:
        if s is None:
            s = requests.Session()  # EFF102
        s.get(u)
    await close()
"#;

#[test]
fn local_and_global_lazy_initialization() {
    check_marks(
        "guards_local_lazy",
        &[("pkg/__init__.py", ""), ("pkg/local_lazy.py", LOCAL_LAZY)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A lazy initialization whose test also takes a flag forcing it (`and not force`, `or
/// refresh`, `or not use_cache`, `or url is not None`, the flag first, a truthiness test, a
/// local copy of the global) runs once while the flag is not set: a call leaving the flag at its
/// default or passing `False` runs it once, one passing `True` or a value heki cannot tell on
/// every call, and a parameter handed on as the flag is the caller's. A test of anything else
/// (`or self._reload`) is assumed not to hold, and one testing the attribute twice
/// (`is None or not`) is a test of the attribute alone. A forced one calling a helper that
/// initializes once on its own runs it once.
const FORCED_LAZY: &str = r#"import requests

_session = None
_client = None
_cache = None
_conn = None


def session(force=False):
    global _session
    if _session is not None and not force:
        return _session
    _session = requests.Session()
    return _session


def session_flag_first(force=False):
    global _session
    if not force and _session:
        return _session
    _session = requests.Session()
    return _session


def make_client():
    return requests.Session()


def client(refresh=False):
    global _client
    found = _client
    if found is None or refresh:
        _client = make_client()
    return _client


def passed_on(force=False):
    return session(force)


def cached(use_cache=True):
    global _cache
    if _cache is None or not use_cache:
        _cache = requests.Session()
    return _cache


def connect(url=None):
    global _conn
    if _conn is None or url is not None:
        _conn = requests.Session()
    return _conn


def own_loop(urls, force=False):
    global _session
    for u in urls:
        if _session is None or force:
            _session = requests.Session()  # EFF102


class Api:
    def __init__(self):
        self._conn = None
        self._reload = False

    def conn(self, refresh=False):
        if self._conn is not None and not refresh:
            return self._conn
        self._conn = requests.Session()
        return self._conn

    def reloading(self):
        if self._conn is None or self._reload:
            self._conn = requests.Session()
            self._reload = False
        return self._conn

    def ready(self):
        if self._conn is None or not self._conn:
            self._conn = requests.Session()
        return self._conn


_inner = None
_outer = None


def inner_session():
    global _inner
    if _inner is None:
        _inner = requests.Session()
    return _inner


def outer_session(force=False):
    global _outer
    if _outer is None or force:
        _outer = inner_session()
    return _outer


def run(urls, api: Api, flag):
    for u in urls:
        session()
        outer_session(True)
        session_flag_first(False)
        client()
        passed_on()
        api.conn()
        api.reloading()
        api.ready()
        cached()
        connect()
        session(force=True)  # EFF102
        session(flag)  # EFF102
        client(True)  # EFF102
        passed_on(True)  # EFF102
        api.conn(refresh=True)  # EFF102
        cached(use_cache=False)  # EFF102
        connect("https://example.com")  # EFF102
"#;

#[test]
fn lazy_initialization_forced_by_a_flag() {
    check_marks(
        "guards_forced_lazy",
        &[("pkg/__init__.py", ""), ("pkg/forced.py", FORCED_LAZY)],
        &[],
        &["EFF102"],
    );
}

/// A reset a caller makes through its project calls drops what a callee keeps as one it makes
/// itself does: setting it to `None` or deleting it, clearing a cache or emptying the container
/// of a keyed one, one call deep or more. A call it drops runs the callee's effect on each call
/// that may reset, so a guard the flag forces stays forced. A helper resetting nothing, or
/// resetting a pool the caller constructs or a global of another module with the same name,
/// keeps the callee's own guard.
const HELPER_RESETS: &str = r#"import functools

import requests

from pkg.other import reset_other

_inner = None
_outer = None


def inner_session():
    global _inner
    if _inner is None:
        _inner = requests.Session()
    return _inner


def _reset_inner():
    global _inner
    _inner = None


def _reset_deep():
    _reset_inner()


def _touch():
    print("touched")


def outer_helper(force=False):
    global _outer
    if _outer is None or force:
        if force:
            _reset_inner()
        _outer = inner_session()
    return _outer


def outer_same_test(force=False):
    global _outer
    if _outer is None or force:
        _reset_inner()
        _outer = inner_session()
    return _outer


def outer_deep(force=False):
    global _outer
    if _outer is None or force:
        if force:
            _reset_deep()
        _outer = inner_session()
    return _outer


def outer_other(force=False):
    global _outer
    if _outer is None or force:
        if force:
            reset_other()
        _outer = inner_session()
    return _outer


def outer_touch(force=False):
    global _outer
    if _outer is None or force:
        if force:
            _touch()
        _outer = inner_session()
    return _outer


@functools.cache
def cached_session():
    return requests.Session()


def _clear_cached():
    cached_session.cache_clear()


def outer_cache(force=False):
    global _outer
    if _outer is None or force:
        if force:
            _clear_cached()
        _outer = cached_session()
    return _outer


class Pool:
    def __init__(self):
        self._inner = None
        self._outer = None
        self._by = {}

    def inner_session(self):
        if self._inner is None:
            self._inner = requests.Session()
        return self._inner

    def keyed(self, k):
        if k not in self._by:
            self._by[k] = requests.Session()
        return self._by[k]

    def _clear(self):
        self._inner = None

    def _reset_inner(self):
        self._clear()

    def _drop(self):
        del self._inner

    def _empty(self):
        self._by.clear()

    def outer_deep(self, force=False):
        if self._outer is None or force:
            if force:
                self._reset_inner()
            self._outer = self.inner_session()
        return self._outer

    def outer_del(self, force=False):
        if self._outer is None or force:
            if force:
                self._drop()
            self._outer = self.inner_session()
        return self._outer

    def outer_keyed(self, force=False):
        if self._outer is None or force:
            if force:
                self._empty()
            self._outer = self.keyed("a")
        return self._outer

    def outer_shared(self, force=False):
        if self._outer is None or force:
            if force:
                SHARED._clear()
            self._outer = self.inner_session()
        return self._outer

    def outer_fresh(self, force=False):
        if self._outer is None or force:
            if force:
                Pool()._clear()
                _fresh_pool()
            self._outer = self.inner_session()
        return self._outer

    def session(self, force=False):
        if force:
            self._clear()
        return self.inner_session()


SHARED = Pool()


def _fresh_pool():
    p = Pool()
    p._inner = None
    return p


def run(urls, pool: Pool):
    for u in urls:
        outer_helper(True)  # EFF102
        outer_same_test(True)  # EFF102
        outer_deep(True)  # EFF102
        outer_touch(True)
        outer_other(True)
        outer_cache(True)  # EFF102
        pool.outer_deep(True)  # EFF102
        pool.outer_del(True)  # EFF102
        pool.outer_keyed(True)  # EFF102
        pool.outer_shared(True)  # EFF102
        pool.outer_fresh(True)
        pool.session(True)  # EFF102
        pool.session()  # EFF102
        outer_helper()
        outer_deep()
        pool.outer_deep()
"#;

const OTHER_RESET: &str =
    "_inner = None\n\n\ndef reset_other():\n    global _inner\n    _inner = None\n";

#[test]
fn lazy_initialization_reset_through_helpers() {
    check_marks(
        "guards_helper_resets",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/other.py", OTHER_RESET),
            ("pkg/resets.py", HELPER_RESETS),
        ],
        &[],
        &["EFF102"],
    );
}

/// A reset a project helper makes in a loop, which lasts until the helper returns, undoes the
/// lazy initialization of the other calls in that loop on the same object or global: the next
/// lookup makes the client again (`self._drop()` then `self.conn()`), also through a property,
/// a helper calling the helper, a function passed the object (also through a decorator handing
/// on its arguments), a cached property or an attribute a `hasattr` test keeps deleted, or a
/// reset at the end of the iteration. So is the loop's own lazy initialization, also of a global
/// and also when the loop resets it inline only before `break`. Not reported: a helper that
/// sets the slot again before it returns (`reopen()`) or raises after the reset, a flag that
/// switches the reset off, a reset after the loop, of another object (another parameter,
/// another local, an object reached through the receiver with an attribute of the same name,
/// objects `*args` unpacks, the object a decorator passes in place of the call's argument), an
/// object the loop constructs, whose freshness decides, `None` stored in a cached property, by a
/// helper or inline, and the loop's own lazy initialization on a way that returns. A method that
/// sets the attribute to `None` right before its own test makes the client on each call, as one
/// of a global does, also with a store of another attribute between them.
const LOOP_RESETS: &str = r#"import functools
import sqlite3


class Pool:
    def __init__(self):
        self._conn = None

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    @property
    def current(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def _drop(self):
        self._conn = None

    def close(self):
        if self._conn is not None:
            self._conn.close()
            self._conn = None

    def reset(self, hard=False):
        if hard:
            self._conn = None

    def disconnect(self):
        self._drop()

    def reopen(self):
        self._conn = None
        return self.conn()

    def check(self, job):
        if not job:
            self._conn = None
            raise ValueError

    def ping(self):
        try:
            self._conn.execute("select 1")
        except sqlite3.Error:
            self._conn = None
            raise

    def fresh(self):
        self._conn = None
        self._used = 0
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def run(self, jobs):
        for job in jobs:
            self._drop()
            self.conn().execute(job)  # EFF102

    def run_property(self, jobs):
        for job in jobs:
            self.current.execute(job)  # EFF102
            self.close()

    def run_deep(self, jobs):
        for job in jobs:
            self.disconnect()
            self.conn().execute(job)  # EFF102

    def run_hard(self, jobs):
        for job in jobs:
            self.reset(hard=True)
            self.conn().execute(job)  # EFF102

    def run_soft(self, jobs):
        for job in jobs:
            self.reset()
            self.conn().execute(job)

    def run_reopen(self, jobs):
        for job in jobs:
            self.reopen()  # EFF102
            self.conn().execute(job)

    def run_checked(self, jobs):
        for job in jobs:
            self.check(job)
            self.conn().execute(job)

    def run_pinged(self, jobs):
        for job in jobs:
            self.ping()
            self.conn().execute(job)

    def run_after(self, jobs):
        for job in jobs:
            self.conn().execute(job)
        self._drop()

    def run_fresh(self, jobs):
        for job in jobs:
            self.fresh().execute(job)  # EFF102

    def run_own(self, jobs):
        for job in jobs:
            self._drop()
            if self._conn is None:
                self._conn = sqlite3.connect("data.db")  # EFF102
            self._conn.execute(job)

    def run_own_stopped(self, jobs, stop):
        for job in jobs:
            self._drop()
            if self._conn is None:
                self._conn = sqlite3.connect("data.db")  # EFF102
            self._conn.execute(job)
            if stop(job):
                self._conn = None
                break

    def first_ready(self, jobs):
        for job in jobs:
            self._drop()
            if job.ready:
                if self._conn is None:
                    self._conn = sqlite3.connect("data.db")
                return self._conn.execute(job)


class Cached:
    @functools.cached_property
    def conn(self):
        return sqlite3.connect("data.db")

    def invalidate(self):
        del self.conn

    def disable(self):
        self.conn = None

    def run(self, jobs):
        for job in jobs:
            self.invalidate()
            self.conn.execute(job)  # EFF102

    def run_disabled(self, jobs):
        for job in jobs:
            if not job:
                self.disable()
            conn = self.conn
            if conn is not None:
                conn.execute(job)

    def run_disabled_here(self, jobs):
        for job in jobs:
            if not job:
                self.conn = None
            conn = self.conn
            if conn is not None:
                conn.execute(job)


class Probed:
    def conn(self):
        if not hasattr(self, "_conn"):
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def forget(self):
        del self._conn

    def run(self, jobs):
        for job in jobs:
            self.forget()
            self.conn().execute(job)  # EFF102


class Wrapper:
    def __init__(self):
        self.inner = Pool()
        self._conn = None

    def conn(self):
        return self.inner.conn()

    def _drop(self):
        self._conn = None

    def run(self, jobs):
        for job in jobs:
            self._drop()
            self.conn().execute(job)

    def run_inner(self, jobs):
        for job in jobs:
            self._drop()
            self.inner.conn().execute(job)


def drop(pool):
    pool._conn = None


def by_function(pool: Pool, jobs):
    for job in jobs:
        drop(pool)
        pool.conn().execute(job)  # EFF102


_default = Pool()


def logged(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs)

    return wrapper


def with_default(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(_default, *args, **kwargs)

    return wrapper


@logged
def drop_logged(pool):
    pool._conn = None


@with_default
def release(pool, other):
    pool._conn = None


def by_logged_function(pool: Pool, jobs):
    for job in jobs:
        drop_logged(pool)
        pool.conn().execute(job)  # EFF102


def by_injecting_function(pool: Pool, jobs):
    for job in jobs:
        release(pool)
        pool.conn().execute(job)


def unpacked(pool: Pool, pools: list, jobs):
    for job in jobs:
        drop(*pools)
        pool.conn().execute(job)


def other_parameter(pool: Pool, other: Pool, jobs):
    for job in jobs:
        other._drop()
        pool.conn().execute(job)


def local_pool(jobs):
    pool = Pool()
    for job in jobs:
        pool._drop()
        pool.conn().execute(job)  # EFF102


def two_locals(jobs):
    first = Pool()
    second = Pool()
    for job in jobs:
        second._drop()
        first.conn().execute(job)


def made_in_loop(jobs):
    for job in jobs:
        pool = Pool()
        pool._drop()
        pool.conn().execute(job)  # EFF102


def nested(pool: Pool, groups):
    for group in groups:
        pool._drop()
        for job in group:
            pool.conn().execute(job)  # EFF102
"#;

/// The module-global form of [`LOOP_RESETS`], the reset in another module.
const LOOP_RESETS_GLOBAL: &str = r#"import sqlite3

_conn = None


def get_conn():
    global _conn
    if _conn is None:
        _conn = sqlite3.connect("data.db")
    return _conn


def dispose():
    global _conn
    _conn = None


def run_all(jobs):
    global _conn
    for job in jobs:
        dispose()
        if _conn is None:
            _conn = sqlite3.connect("data.db")  # EFF102
        _conn.execute(job)
"#;

const LOOP_RESETS_GLOBAL_USE: &str = r#"from pkg.conns import dispose, get_conn


def run(jobs):
    for job in jobs:
        dispose()
        get_conn().execute(job)  # EFF102


def run_kept(jobs):
    for job in jobs:
        get_conn().execute(job)
"#;

#[test]
fn lazy_initialization_reset_by_a_helper_in_the_loop() {
    check_marks(
        "guards_loop_resets",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/pool.py", LOOP_RESETS),
            ("pkg/conns.py", LOOP_RESETS_GLOBAL),
            ("pkg/jobs.py", LOOP_RESETS_GLOBAL_USE),
        ],
        &[],
        &["EFF102"],
    );
}

/// A model whose validator opens the connection or runs the query opens it again in a loop that
/// clears it, and so does a call after a model whose validator clears it. Building the model in a
/// loop that clears nothing does not.
#[test]
fn lazy_initialization_reset_around_a_validator() {
    let models = r#"from pydantic import BaseModel, field_validator

from pkg.conns import dispose, get_conn
from pkg.meta import columns


class Job(BaseModel):
    id: int

    @field_validator("id")
    @classmethod
    def _known(cls, value: int) -> int:
        get_conn()
        return value


class Row(BaseModel):
    id: int

    @field_validator("id")
    @classmethod
    def _column(cls, value: int) -> int:
        columns()
        return value


class Fresh(BaseModel):
    id: int

    @field_validator("id")
    @classmethod
    def _fresh(cls, value: int) -> int:
        dispose()
        return value
"#;
    let meta = r#"import sqlite3

_cur: sqlite3.Cursor = sqlite3.connect("data.db").cursor()
_columns = None


def columns():
    global _columns
    if _columns is None:
        _columns = _cur.execute("SELECT * FROM meta")
    return _columns


def clear():
    global _columns
    _columns = None
"#;
    let jobs = r#"from pkg.conns import dispose, get_conn
from pkg.meta import clear
from pkg.models import Fresh, Job, Row


def run(ids):
    for i in ids:
        dispose()
        Job(id=i)  # EFF102


def run_kept(ids):
    for i in ids:
        Job(id=i)


def query(ids):
    for i in ids:
        clear()
        Row(id=i)  # EFF103 [heuristic]


def query_kept(ids):
    for i in ids:
        Row(id=i)


def cleared_by_the_model(ids):
    for i in ids:
        Fresh(id=i)
        get_conn()  # EFF102
"#;
    check_marks(
        "guards_loop_resets_validators",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/conns.py", LOOP_RESETS_GLOBAL),
            ("pkg/meta.py", meta),
            ("pkg/models.py", models),
            ("pkg/jobs.py", jobs),
        ],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A query result kept lazily is queried again in each iteration of a loop that also calls a
/// helper clearing it, through a method or in the loop itself, not when the loop only reads it
/// after a clear before the loop.
#[test]
fn lazy_query_reset_by_a_helper_in_the_loop() {
    let source = r#"import sqlite3


class Store:
    def __init__(self, cur: sqlite3.Cursor):
        self.cur = cur
        self._columns = None

    def clear(self):
        self._columns = None

    def columns(self):
        if self._columns is None:
            self._columns = self.cur.execute("SELECT * FROM meta")
        return self._columns

    def update(self, rows):
        for row in rows:
            self.clear()
            self.columns()  # EFF103 [heuristic]

    def read(self, rows):
        self.clear()
        for row in rows:
            self.columns()

    def lookup(self, rows):
        for row in rows:
            self.clear()
            if self._columns is None:
                self._columns = self.cur.execute("SELECT * FROM meta")  # EFF103 [heuristic]
            row.check(self._columns)
"#;
    check_marks(
        "guards_query_reset",
        &[("store.py", source)],
        &[],
        &["EFF103"],
    );
}

/// A reset of what a lazy initialization keeps marks a loop only on a way that goes round it
/// again: written in the loop, made by a helper, of a module global, or of the function's own
/// lazy initialization in the loop. Followed by `break`, `return`, or `raise` (in an `except`
/// clause or under an `if`), it leaves nothing unset for a next iteration. A reset that falls
/// through to the next iteration, one followed by `continue`, and one that leaves only an inner
/// loop while the outer loop goes round keep the report.
const RESETS_LEAVING: &str = r#"import sqlite3

_shared = None


def get_shared():
    global _shared
    if _shared is None:
        _shared = sqlite3.connect("data.db")
    return _shared


def shared_until_error(jobs):
    global _shared
    for job in jobs:
        try:
            get_shared().execute(job)
        except sqlite3.Error:
            _shared = None
            break


def shared_retried(jobs):
    global _shared
    for job in jobs:
        try:
            get_shared().execute(job)  # EFF102
        except sqlite3.Error:
            _shared = None


class Pool:
    def __init__(self):
        self._conn = None

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def _drop(self):
        self._conn = None

    def until_error(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)
            except sqlite3.Error:
                self._conn = None
                break

    def until_error_returns(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)
            except sqlite3.Error:
                self._conn = None
                return False
        return True

    def until_error_raises(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)
            except sqlite3.Error:
                self._conn = None
                raise

    def until_stop(self, jobs):
        for job in jobs:
            self.conn().execute(job)
            if job == "stop":
                self._conn = None
                break

    def drain_until_error(self, jobs):
        while jobs:
            try:
                self.conn().execute(jobs.pop())
            except sqlite3.Error:
                self._conn = None
                break

    def helper_until_error(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)
            except sqlite3.Error:
                self._drop()
                break

    def helper_until_stop(self, jobs):
        for job in jobs:
            self.conn().execute(job)
            if job == "stop":
                self._drop()
                return

    def helper_until_error_raises(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)
            except sqlite3.Error:
                self._drop()
                raise

    def own_until_error(self, jobs):
        for job in jobs:
            if self._conn is None:
                self._conn = sqlite3.connect("data.db")
            try:
                self._conn.execute(job)  # EFF103
            except sqlite3.Error:
                self._conn = None
                break

    def retried(self, jobs):
        for job in jobs:
            try:
                self.conn().execute(job)  # EFF102
            except sqlite3.Error:
                self._conn = None

    def skipped(self, jobs):
        for job in jobs:
            self.conn().execute(job)  # EFF102
            if job == "again":
                self._conn = None
                continue

    def batches_until_error(self, batches):
        for batch in batches:
            for job in batch:
                try:
                    self.conn().execute(job)  # EFF102
                except sqlite3.Error:
                    self._conn = None
                    break

    def helper_skipped(self, jobs):
        for job in jobs:
            self.conn().execute(job)  # EFF102
            if job == "again":
                self._drop()
                continue

    def helper_batches_until_error(self, batches):
        for batch in batches:
            for job in batch:
                try:
                    self.conn().execute(job)  # EFF102
                except sqlite3.Error:
                    self._drop()
                    break

    def own_retried(self, jobs):
        for job in jobs:
            if self._conn is None:
                self._conn = sqlite3.connect("data.db")  # EFF102
            try:
                self._conn.execute(job)  # EFF103 [heuristic]
            except sqlite3.Error:
                self._conn = None


class Store:
    def __init__(self, cur: sqlite3.Cursor):
        self.cur = cur
        self._columns = None

    def columns(self):
        if self._columns is None:
            self._columns = self.cur.execute("SELECT * FROM meta").fetchall()
        return self._columns

    def until_changed(self, rows):
        for row in rows:
            if row not in self.columns():
                self._columns = None
                break

    def refreshed(self, rows):
        for row in rows:
            if row not in self.columns():  # EFF103 [heuristic]
                self._columns = None
"#;

#[test]
fn lazy_initialization_reset_before_leaving_the_loop() {
    check_marks(
        "guards_resets_leaving",
        &[("pkg/__init__.py", ""), ("pkg/pool.py", RESETS_LEAVING)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A helper's reset lasts when the helper returns past it: a branch after it that only raises
/// sets nothing again, nor does a store on the other arm of its `if`. A store that follows the
/// reset on the way to the return keeps the connection.
const RESETS_LASTING: &str = r#"import sqlite3


class Pool:
    def __init__(self):
        self._conn = None

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def _drop_or_fail(self, fail):
        self._conn = None
        if fail:
            raise ValueError("closed")

    def _drop_unless_ready(self, ready):
        if ready is not None:
            self._conn = ready
            return
        self._conn = None

    def _drop_then_restore(self, ready):
        self._conn = None
        if ready is not None:
            self._conn = ready

    def checked(self, jobs):
        for job in jobs:
            self._drop_or_fail(job is None)
            self.conn().execute(job)  # EFF102

    def unless_ready(self, jobs):
        for job in jobs:
            self._drop_unless_ready(None)
            self.conn().execute(job)  # EFF102

    def restored(self, jobs, ready):
        for job in jobs:
            self._drop_then_restore(ready)
            self.conn().execute(job)
"#;

#[test]
fn helper_resets_last_past_raising_branches_and_other_arms() {
    check_marks(
        "guards_resets_lasting",
        &[("pkg/__init__.py", ""), ("pkg/pool.py", RESETS_LASTING)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A reset and a lookup on the two arms of a test of a parameter never run in one iteration:
/// through a helper, written in the loop, before the loop's own lazy initialization, or of a lazy
/// query. A reset
/// followed by `break` in a `with` block or in a `try` nested in another leaves the loop, as
/// nothing between them raises into the handler that would go round. A reset that falls through,
/// one under a test of an attribute, and one followed by a call before the `break` keep the
/// report.
const RESETS_APART: &str = r#"import sqlite3
import threading


class Pool:
    def __init__(self):
        self._conn = None
        self.lock = threading.Lock()
        self.paused = False

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def _drop(self):
        self._conn = None

    def clear_or_run(self, jobs, clear_only):
        for job in jobs:
            if clear_only:
                self._drop()
            else:
                self.conn().execute(job)

    def clear_or_run_inline(self, jobs, clear_only):
        for job in jobs:
            if clear_only:
                self._conn = None
            else:
                self.conn().execute(job)

    def clear_or_open(self, jobs, clear_only):
        for job in jobs:
            if clear_only:
                self._conn = None
            else:
                if self._conn is None:
                    self._conn = sqlite3.connect("data.db")
                self._conn.execute(job)

    def cleared_first(self, jobs, clear):
        for job in jobs:
            if clear:
                self._drop()
            self.conn().execute(job)  # EFF102

    def paused_or_run(self, jobs):
        for job in jobs:
            if self.paused:
                self._drop()
            else:
                self.conn().execute(job)  # EFF102

    def stop_under_lock(self, jobs):
        for job in jobs:
            with self.lock:
                if job is None:
                    self._conn = None
                    break
            self.conn().execute(job)

    def stop_under_lock_by_helper(self, jobs):
        for job in jobs:
            with self.lock:
                if job is None:
                    self._drop()
                    break
            self.conn().execute(job)

    def stop_in_nested_try(self, jobs):
        for job in jobs:
            conn = self.conn()
            try:
                try:
                    conn.execute(job)
                except sqlite3.OperationalError:
                    self._conn = None
                    break
            except sqlite3.Error:
                continue

    def open_until_stop_under_lock(self, jobs):
        for job in jobs:
            if self._conn is None:
                self._conn = sqlite3.connect("data.db")
            self._conn.execute(job)
            with self.lock:
                if job is None:
                    self._conn = None
                    break

    def retried_under_lock(self, jobs):
        for job in jobs:
            with self.lock:
                if job is None:
                    self._conn = None
            self.conn().execute(job)  # EFF102

    def logged_stop_under_lock(self, jobs, log):
        for job in jobs:
            with self.lock:
                if job is None:
                    self._conn = None
                    log(job)
                    break
            self.conn().execute(job)  # EFF102


class Store:
    def __init__(self, cur: sqlite3.Cursor):
        self.cur = cur
        self._columns = None
        self.lock = threading.Lock()

    def columns(self):
        if self._columns is None:
            self._columns = self.cur.execute("SELECT * FROM meta").fetchall()
        return self._columns

    def refresh_or_read(self, rows, refresh_only):
        for row in rows:
            if refresh_only:
                self._columns = None
            elif row not in self.columns():
                print(row)

    def read_until_missing(self, rows):
        for row in rows:
            with self.lock:
                if row is None:
                    self._columns = None
                    break
            print(row in self.columns())

    def refreshed_first(self, rows, refresh):
        for row in rows:
            if refresh:
                self._columns = None
            print(row in self.columns())  # EFF103 [heuristic]


def reset(pool):
    pool._conn = None


def clear_or_run(pool: Pool, jobs, clear_only):
    for job in jobs:
        if clear_only:
            reset(pool)
        else:
            pool.conn().execute(job)


def clear_or_run_by_attribute(pool: Pool, jobs):
    for job in jobs:
        if hasattr(pool, "extra"):
            reset(pool)
        else:
            pool.conn().execute(job)  # EFF102
"#;

#[test]
fn resets_on_the_other_arm_or_leaving_the_loop_from_a_block() {
    check_marks(
        "guards_resets_apart",
        &[("pkg/__init__.py", ""), ("pkg/pool.py", RESETS_APART)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// The object a reset reaches is the one the call binds: a parameter through a bound method or a
/// `functools.partial` object holding it, and an object constructed through a module attribute
/// as one constructed by name. Another parameter's bound method and a partial holding another
/// object leave the lookup alone.
const RESETS_BOUND: &str = r#"import functools
import sqlite3


class Pool:
    def __init__(self):
        self._conn = None

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("data.db")
        return self._conn

    def _drop(self):
        self._conn = None

    def _drop_with(self, *args):
        self._conn = None

    @property
    def fresh(self):
        self._conn = None
        return True


def reset(pool):
    pool._conn = None


def by_alias(pool: Pool, jobs):
    drop = pool._drop
    for job in jobs:
        drop()
        pool.conn().execute(job)  # EFF102


def by_other_alias(pool: Pool, other: Pool, jobs):
    drop = other._drop
    for job in jobs:
        drop()
        pool.conn().execute(job)


def by_partial(pool: Pool, jobs):
    drop = functools.partial(reset, pool)
    for job in jobs:
        drop()
        pool.conn().execute(job)  # EFF102


def by_other_partial(pool: Pool, other: Pool, jobs):
    drop = functools.partial(reset, other)
    for job in jobs:
        drop()
        pool.conn().execute(job)


def by_partial_method(pool: Pool, jobs):
    drop = functools.partial(pool._drop)
    for job in jobs:
        drop()
        pool.conn().execute(job)  # EFF102
"#;

const RESETS_MADE: &str = r#"from pkg import pool as pools
from pkg.pool import Pool


def made_by_module(jobs):
    p = pools.Pool()
    for job in jobs:
        p._drop()
        p.conn().execute(job)  # EFF102


def made_by_name(jobs):
    p = Pool()
    for job in jobs:
        p._drop()
        p.conn().execute(job)  # EFF102


def made_by_unpacked_call(jobs, extra):
    p = Pool()
    for job in jobs:
        p._drop_with(*extra)
        p.conn().execute(job)  # EFF102


def made_by_property(jobs):
    p = Pool()
    for job in jobs:
        _ = p.fresh
        p.conn().execute(job)  # EFF102


def make_pool():
    return Pool()


def made_by_factory(jobs):
    p = make_pool()
    for job in jobs:
        p._drop()
        p.conn().execute(job)
"#;

#[test]
fn resets_bind_the_object_the_call_graph_binds() {
    check_marks(
        "guards_resets_bound",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/pool.py", RESETS_BOUND),
            ("pkg/made.py", RESETS_MADE),
        ],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// A global a callee keeps is its module's, also through a wrapper of another module: a reset
/// of the wrapper's own global with the same name or of a third module's, of an attribute of an
/// object a global holds, a local of that name, or emptying the wrapper's own container keeps
/// the callee's guard. The callee module's own reset or container emptied through a helper, its
/// global set through the module, also one a third module re-exports, and its container
/// emptied by the name an import binds drop it, as a container a function imports and empties
/// itself drops its own memo, or one emptied through the module that imports it. A module that
/// imports the callee's global by value binds a name of its own: setting or deleting that name
/// through the module keeps the guard, emptying the container it holds drops the memo.
const KEPT_MODULE: &str = r#"import requests

from pkg.storage import _store

_session = None
_cache = {}


def get():
    global _session
    if _session is None:
        _session = requests.Session()
    return _session


def keyed(k):
    if k not in _cache:
        _cache[k] = requests.Session()
    return _cache[k]


def reset():
    global _session
    _session = None


def empty():
    _cache.clear()


def keyed_store(k):
    if k not in _store:
        _store[k] = requests.Session()
    return _store[k]


def keyed_cleared(k):
    _store.clear()
    if k not in _store:
        _store[k] = requests.Session()
    return _store[k]
"#;

const WRAPPER_MODULE: &str = r#"from pkg import kept, other, value_bridge
from pkg.bridge import kept as reset_target
from pkg.kept import _cache as kept_cache

_session = None
_cache = {}


class _Holder:
    pass


HOLDER = _Holder()


def wrapped():
    return kept.get()


def wrapped_keyed():
    return kept.keyed("a")


def reset():
    global _session
    _session = None


def empty():
    _cache.clear()


def reset_other():
    other._session = None
    HOLDER._session = None


def empty_alias():
    kept_cache.clear()


def outer(force=False):
    if force:
        reset()
    return wrapped()


def outer_inline(force=False):
    global _session
    if force:
        _session = None
    return wrapped()


def outer_local(force=False):
    if force:
        _session = None
    return wrapped()


def outer_empty(force=False):
    if force:
        empty()
    return wrapped_keyed()


def outer_kept(force=False):
    if force:
        kept.reset()
    return wrapped()


def outer_kept_empty(force=False):
    if force:
        kept.empty()
    return wrapped_keyed()


def outer_attr(force=False):
    if force:
        kept._session = None
    return wrapped()


def outer_other(force=False):
    if force:
        reset_other()
    return wrapped()


def outer_bridge(force=False):
    if force:
        reset_target._session = None
    return wrapped()


def outer_held_store(force=False):
    if force:
        kept._store.clear()
    return kept.keyed_store("a")


def outer_alias(force=False):
    if force:
        empty_alias()
    return wrapped_keyed()


def reset_value_bridge():
    value_bridge._session = None


def outer_value_bridge(force=False):
    if force:
        reset_value_bridge()
    return wrapped()


def outer_value_bridge_del(force=False):
    if force:
        del value_bridge._session
    return wrapped()


def outer_value_bridge_rebind(force=False):
    if force:
        value_bridge._cache = {}
    return wrapped_keyed()


def outer_value_bridge_empty(force=False):
    if force:
        value_bridge._cache.clear()
    return wrapped_keyed()


def run(items):
    for _ in items:
        outer(True)
        outer_inline(True)
        outer_local(True)
        outer_empty(True)
        outer_kept(True)  # EFF102
        outer_kept_empty(True)  # EFF102
        outer_attr(True)  # EFF102
        outer_other(True)
        outer_bridge(True)  # EFF102
        outer_alias(True)  # EFF102
        kept.keyed_cleared("a")  # EFF102
        outer_held_store(True)  # EFF102
        outer_value_bridge(True)
        outer_value_bridge_del(True)
        outer_value_bridge_rebind(True)
        outer_value_bridge_empty(True)  # EFF102
"#;

#[test]
fn lazy_initialization_reset_of_another_module() {
    check_marks(
        "guards_kept_module",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/kept.py", KEPT_MODULE),
            ("pkg/other.py", "_session = None\n"),
            ("pkg/bridge.py", "from pkg import kept\n"),
            ("pkg/storage.py", "_store = {}\n"),
            (
                "pkg/value_bridge.py",
                "from pkg.kept import _cache, _session\n",
            ),
            ("pkg/wrapper.py", WRAPPER_MODULE),
        ],
        &[],
        &["EFF102"],
    );
}

/// A lazy initialization that sets its connection back to `None` in its own failure handler
/// only undoes what that call set: a caller reaching it through two calls keeps it. A helper
/// that closes the kept connection still drops it, by a global or by an attribute.
const FAILED_INIT_RESET: &str = r#"import sqlite3

_conn = None


def connect():
    global _conn
    if _conn is None:
        try:
            _conn = sqlite3.connect("app.db")
            _conn.execute("PRAGMA journal_mode=WAL")
        except sqlite3.OperationalError:
            _conn = None
            raise
    return _conn


def close():
    global _conn
    _conn = None


def execute(sql):
    return connect().execute(sql)


def record(item):
    execute("CREATE TABLE IF NOT EXISTS t (x)")
    connect().execute("INSERT INTO t VALUES (?)", (item,))


def record_after_close(item):
    close()
    connect().execute("INSERT INTO t VALUES (?)", (item,))


class Store:
    def __init__(self):
        self._conn = None

    def connect(self):
        if self._conn is None:
            try:
                self._conn = sqlite3.connect("app.db")
                self._conn.execute("PRAGMA journal_mode=WAL")
            except sqlite3.OperationalError:
                self._conn = None
                raise
        return self._conn

    def close(self):
        self._conn = None

    def execute(self, sql):
        return self.connect().execute(sql)

    def record(self, item):
        self.execute("CREATE TABLE IF NOT EXISTS t (x)")
        self.connect().execute("INSERT INTO t VALUES (?)", (item,))

    def record_after_close(self, item):
        self.close()
        self.connect().execute("INSERT INTO t VALUES (?)", (item,))


def run(store: Store, items):
    for item in items:
        record(item)
        record_after_close(item)  # EFF102
        store.record(item)
        store.record_after_close(item)  # EFF102
"#;

#[test]
fn lazy_initialization_reset_in_its_own_failure_handler() {
    check_marks(
        "guards_failed_init_reset",
        &[("pkg/__init__.py", ""), ("pkg/db.py", FAILED_INIT_RESET)],
        &[],
        &["EFF102"],
    );
}

/// A call every way on from which leaves the loop (`return`, `break`, `raise`, also after
/// other calls) runs at most once per run of the loop; a `break` out of an inner loop still
/// runs it once per iteration of the outer one, and a handler that goes on with the loop runs
/// it again.
const EXITS: &str = r#"import sqlite3

import requests


def first_match(urls):
    for u in urls:
        if u.startswith("https"):
            s = requests.Session()
            return s.get(u)
    return None


def first_break(urls):
    for u in urls:
        if u.startswith("https"):
            requests.get(u)
            print(u)
            break


def query_then_return(cur: sqlite3.Cursor, ids):
    while ids:
        cur.execute("SELECT 1")
        return ids.pop()
    return None


def raise_after(urls):
    for u in urls:
        if not u:
            requests.get("https://example.com/report")
            raise ValueError(u)


def inner_break(groups):
    for g in groups:
        for u in g:
            requests.get(u)  # EFF102
            break


def retry_on_error(urls):
    for u in urls:
        try:
            return requests.get(u)  # EFF102
        except OSError:
            continue
    return None


def per_item(urls):
    for u in urls:
        if u:
            requests.get(u)  # EFF102
"#;

#[test]
fn calls_before_the_loop_ends_run_once() {
    check_marks(
        "guards_exits",
        &[("pkg/__init__.py", ""), ("pkg/exits.py", EXITS)],
        &[],
        &["EFF102", "EFF103"],
    );
}

/// Waiting on a `concurrent.futures.Future` known to be done returns at once: `result()` or
/// `exception()` under `if f.done():` (after an early return, a `while not f.done():` poll, an
/// `and`), once `await asyncio.wrap_future(f)` has returned (also imported, or through a
/// copy), on an attribute the method does not assign, and in a helper. Reported: a future no
/// test or `await` on every path finished, a test of another future, and an event a done
/// callback sets, which is not followed.
const FUTURES: &str = r#"import asyncio
from asyncio import wrap_future
from concurrent.futures import Future, ThreadPoolExecutor


async def done_test(f: Future):
    if f.done():
        return f.result()
    return None


async def early_return(f: Future):
    if not f.done():
        return None
    return f.exception()


async def poll_until(f: Future):
    while not f.done():
        await asyncio.sleep(0.1)
    return f.result()


async def and_test(f: Future, ok: bool):
    if ok and f.done():
        return f.result()
    return None


async def wrapped(ex: ThreadPoolExecutor):
    f = ex.submit(print)
    await asyncio.wrap_future(f)
    return f.result()


async def imported(f: Future):
    await wrap_future(f)
    return f.result()


async def copied(f: Future):
    w = asyncio.wrap_future(f)
    await w
    return f.result()


class Holder:
    def __init__(self, f: Future):
        self._future = f

    async def get(self):
        if self._future.done():
            return self._future.result()
        return None

    async def other(self, g: Future):
        if g.done():
            return self._future.result()  # EFF101 [heuristic]
        return None


def helper(f: Future):
    if f.done():
        return f.result()
    return None


async def through_helper(f: Future):
    return helper(f)


async def not_done(f: Future):
    return f.result()  # EFF101 [heuristic]


async def or_test(f: Future, ok: bool):
    if ok or f.done():
        return f.result()  # EFF101 [heuristic]
    return None


async def one_branch(f: Future, ok: bool):
    if ok:
        await asyncio.wrap_future(f)
    return f.result()  # EFF101 [heuristic]


async def handler_path(f: Future):
    try:
        await asyncio.wrap_future(f)
    except OSError:
        pass
    return f.result()  # EFF101 [heuristic]


class Waiter:
    async def __call__(self):
        return None


async def call_instance(f: Future, w: Waiter):
    await w()
    return f.result()  # EFF101 [heuristic]


class Worker:
    def __init__(self, f: Future, task: asyncio.Task):
        self._future = f
        self._task = task

    async def after_task(self):
        await self._task
        return self._future.result()  # EFF101 [heuristic]


async def unpacked(fs: list[Future]):
    await asyncio.wrap_future(*fs)
    return fs[0].result()  # EFF101 [heuristic]


async def event_set(f: Future):
    done = asyncio.Event()
    loop = asyncio.get_running_loop()
    f.add_done_callback(lambda _: loop.call_soon_threadsafe(done.set))
    await done.wait()
    return f.result()  # EFF101 [heuristic]
"#;

#[test]
fn futures_known_to_be_done_do_not_block() {
    check_marks(
        "guards_futures",
        &[("pkg/__init__.py", ""), ("pkg/futures.py", FUTURES)],
        &[],
        &["EFF101"],
    );
}

/// `Popen.wait()` returns the stored exit code at once where `poll()` or `returncode` has given
/// one: compared with `None` either way round, in the other branch, after an early exit or a
/// polling loop, through a name, negated, in an `and`, or tested as true (so not `0`), with or
/// without a timeout, on an attribute the method does not assign, and in a helper.
const EXITED: &str = r#"import asyncio
import subprocess


async def polled(path: str):
    p = subprocess.Popen([path])
    if p.poll() is not None:
        p.wait()


async def stored_code(p: subprocess.Popen):
    if None is not p.returncode:
        p.wait(timeout=5)


async def other_branch(p: subprocess.Popen):
    if p.poll() is None:
        p.kill()
    else:
        p.wait()


async def early_return(p: subprocess.Popen):
    if p.returncode is None:
        return
    p.wait()


async def early_continue(ps: list[subprocess.Popen]):
    for p in ps:
        if p.poll() is None:
            continue
        p.wait()


async def poll_until(p: subprocess.Popen):
    while p.poll() is None:
        await asyncio.sleep(0.1)
    p.wait()


async def named(p: subprocess.Popen):
    code = p.poll()
    if code is not None:
        print(code)
        p.wait()


async def named_in_test(p: subprocess.Popen):
    while (code := p.poll()) is None:
        await asyncio.sleep(0.1)
    p.wait()
    return code


async def negated(p: subprocess.Popen):
    if not p.poll() is None:
        p.wait()


async def failed(p: subprocess.Popen):
    if p.returncode:
        p.wait()


async def and_test(p: subprocess.Popen | None):
    if p is not None and p.poll() is not None:
        p.wait()


class Server:
    def __init__(self, path: str):
        self._process = subprocess.Popen([path])

    async def collect(self):
        if self._process.poll() is not None:
            self._process.wait()


def helper(p: subprocess.Popen):
    if p.poll() is not None:
        p.wait()


async def through_helper(p: subprocess.Popen):
    helper(p)
"#;

/// `Popen.wait()` still waits: while the child runs, where the exit code may be `0` or `None`,
/// where a path without an exit code reaches it, on another process or one bound after the
/// test, and where a method of a subclass named `done` is what was true. `communicate()` also
/// reads the pipes, which a process the child started may hold open.
const RUNNING: &str = r#"import asyncio
import subprocess


async def running(p: subprocess.Popen):
    if p.poll() is None:
        p.wait()  # EFF101


async def zero_or_running(p: subprocess.Popen):
    if not p.poll():
        p.wait()  # EFF101


async def one_branch(p: subprocess.Popen):
    if p.poll() is None:
        p.terminate()
    p.wait()  # EFF101


async def or_test(p: subprocess.Popen, stop: bool):
    if stop or p.returncode is not None:
        p.wait()  # EFF101


async def polled_a_while(p: subprocess.Popen):
    for _ in range(10):
        if p.poll() is not None:
            break
        await asyncio.sleep(0.1)
    p.wait()  # EFF101


async def other_process(p: subprocess.Popen, q: subprocess.Popen):
    if p.poll() is not None:
        q.wait()  # EFF101


async def restarted(path: str):
    p = subprocess.Popen([path])
    if p.poll() is not None:
        p = subprocess.Popen([path])
        p.wait()  # EFF101


async def restarted_in_a_loop(path: str):
    p = subprocess.Popen([path])
    while True:
        if p.poll() is not None:
            p = subprocess.Popen([path])
        p.wait()  # EFF101


class Server:
    def __init__(self, path: str):
        self._process = subprocess.Popen([path])

    async def restart(self, path: str):
        if self._process.poll() is not None:
            self._process = subprocess.Popen([path])
            self._process.wait()  # EFF101


class Job(subprocess.Popen):
    def done(self) -> bool:
        return True


async def other_test(job: Job):
    if job.done():
        job.wait()  # EFF101


async def pipes(p: subprocess.Popen):
    if p.poll() is not None:
        p.communicate()  # EFF101
"#;

#[test]
fn processes_known_to_have_exited_do_not_block() {
    let files = [
        ("pkg/__init__.py", ""),
        ("pkg/exited.py", EXITED),
        ("pkg/running.py", RUNNING),
    ];
    check_marks("guards_processes", &files, &[], &["EFF101"]);
}

// ======================================================================= constant arguments

/// A helper whose request runs only under `if cache:`, called with every kind of constant,
/// through defaults, unpacking, wrappers, and conditional definitions. Helpers comparing their
/// parameter with literals (`==`, `!=`, `in` or `not in` a display of literals, a `match`
/// case) are decided by a string, number or `None` argument (`True == 1`, `2.0 == 2`). A float
/// with a fraction or a value heki does not know decides nothing.
const CONSTANTS: &str = r#"import sys
from urllib.request import urlopen


def names() -> list[str]:
    with urlopen("https://example.com/names.txt") as resp:
        return resp.read().decode().split()


def load(name: str, cache: bool = True) -> str:
    if cache:
        if name not in names():
            raise ValueError(name)
    return name


def load_off(name: str, cache=False, *, fast=None) -> str:
    if not cache:
        return name
    names()
    return name


def maybe(name: str, session=None) -> str:
    if session is not None:
        names()
    return name


def fallback(name: str, session=None) -> str:
    if session is None:
        names()
    return name


def both(name: str, a=None, b=None) -> str:
    if a and b:
        names()
    return name


def either(name: str, a=None, b=None) -> str:
    if a or b:
        names()
    return name


def equal(name: str, a=None, b=None) -> str:
    if a == b:
        names()
    return name


def never(name: str, a=None) -> str:
    if a and not a:
        names()
    return name


def odd(name: str, a=None, b=None) -> None:
    if a:
        if (not a) or b:
            names()


def spin(items: list[str], ok=None) -> None:
    while not ok:
        ok = ok or items.pop()
    if ok:
        names()


def turn(items: list[str], ok=None) -> None:
    while True:
        ok = ok or items.pop()
        if len(items) < 2:
            break
    if ok:
        names()


def when_set(x=None) -> None:
    if x:
        names()


def when_none(x=None) -> None:
    if x is None:
        names()


def twice(cache: bool) -> None:
    if cache:
        names()
    names()


def guarded_twice(cache: bool) -> None:
    if cache:
        names()
    if cache:
        names()


def wrapper(name: str, cache: bool) -> str:
    return load(name, cache)


def rest(name: str, *more, flag=False) -> None:
    if flag:
        names()


def by_float(name: str, d=0.0) -> None:
    if d:
        names()


def by_str(name: str, e="") -> None:
    if e:
        names()


def by_bytes(name: str, f=b"") -> None:
    if f:
        names()


def by_negative(name: str, g=-1) -> None:
    if not g:
        names()


def by_copy(name: str, cache=None) -> None:
    wanted = cache is not None
    if wanted:
        names()


if sys.version_info >= (3, 12):

    def pick(cache=True) -> None:
        if cache:
            names()

    def pick_both(cache=True) -> None:
        if cache:
            names()
else:

    def pick(cache=True) -> None:
        names()

    def pick_both(cache=True) -> None:
        if cache:
            names()


def run(xs: list[str], flag: bool, opts: dict, more: list, v: object) -> None:
    for x in xs:
        load(x, cache=False)
        load(x, False)
        load(x, None)
        load(x, 0)
        load(x, 0.0)
        load(x, "")
        load(x, [])
        load(x, ())
        load(x, {})
        load(x, cache=True)  # EFF102
        load(x)  # EFF102
        load(x, flag)  # EFF102
        load(x, b"")  # EFF102
        load(x, ...)  # EFF102
        load(x, 1j)  # EFF102
        load(x, 1.5)  # EFF102
        load(x, "y")  # EFF102
        load(x, [1])  # EFF102
        load(x, (1,))  # EFF102
        load(x, {"k": 1})  # EFF102
        load(x, {**opts})  # EFF102
        load(x, f"{x}")  # EFF102
        load(*more)  # EFF102
        load(x, *more)  # EFF102
        load(x, **opts)  # EFF102
        off = False
        alias = off
        load(x, alias)
        items = []
        items.append(x)
        load(x, items)  # EFF102
        load_off(x)
        load_off(x, fast=1)
        load_off(x, True)  # EFF102
        maybe(x)
        maybe(x, None)
        maybe(x, session=x)  # EFF102
        fallback(x)  # EFF102
        fallback(x, "s")
        both(x, a=0, b=1)
        both(x, 1, 1)  # EFF102
        either(x, 0, 1)  # EFF102
        never(x, 1)  # EFF102
        equal(x, 1, 2)  # EFF102
        odd(x, 1, 0)
        odd(x, 1, 1)  # EFF102
        spin(more)  # EFF102
        turn(more)  # EFF102
        twice(False)  # EFF102
        guarded_twice(False)
        wrapper(x, False)
        wrapper(x, True)  # EFF102
        rest(x, 1)
        rest(x, 1, flag=True)  # EFF102
        by_float(x)
        by_str(x)
        by_bytes(x)  # EFF102
        by_negative(x)
        by_copy(x)
        by_copy(x, 1)  # EFF102
        pick(False)  # EFF102
        pick_both(False)
        if v is None:
            when_set(v)
        if v:
            when_none(v)
        if not v:
            when_set(v)
        if flag:
            when_set(v)  # EFF102


async def handler(x: str) -> None:
    load(x, cache=False)
    load(x, cache=True)  # EFF101 [heuristic]


def engine(selection="python") -> str:
    if selection not in {"python", "rust", "auto"}:
        raise ValueError(selection)
    if selection == "python":
        return selection
    names()
    return selection


def by_code(code: int = 0) -> None:
    if code != 2:
        return
    names()


def by_kind(kind=None) -> None:
    if kind in ("a", "b"):
        names()


def by_name(name="a") -> None:
    if "a" == name:
        return
    names()


def by_case(kind: str) -> None:
    match kind:
        case "fast":
            return
    names()


def by_number(n=2.0) -> None:
    if n in [1, 2]:
        return
    names()


def run_equal(xs: list[str], kind: str) -> None:
    for x in xs:
        engine()
        engine("python")
        engine("rust")  # EFF102
        engine(kind)  # EFF102
        engine(None)
        by_code(2)  # EFF102
        by_code(3)
        by_code(True)
        by_code()
        by_kind("a")  # EFF102
        by_kind("c")
        by_kind(1)
        by_kind()
        by_name()
        by_name("b")  # EFF102
        by_case("fast")
        by_case("slow")  # EFF102
        by_number()
        by_number(True)
        by_number(1.5)  # EFF102
        by_number(3)  # EFF102
        by_number(x)  # EFF102
"#;

/// The decided call one call below the loop: `check_load_dataset(name)` calls
/// `load_dataset(name, cache=False)`.
const DATASETS: &str = r#"from urllib.request import urlopen


def get_dataset_names() -> list[str]:
    with urlopen("https://example.com/names.txt") as resp:
        return resp.read().decode().split()


def load_dataset(name: str, cache: bool = True, data_home=None, **kws) -> str:
    if isinstance(name, dict):
        raise TypeError(name)
    if cache:
        if name not in get_dataset_names():
            raise ValueError(name)
    return name


def check_load_dataset(name: str) -> None:
    load_dataset(name, cache=False)


def check_load_cached_dataset(name: str) -> None:
    load_dataset(name, cache=True, data_home="/tmp")


def test_load_datasets() -> None:
    for name in get_dataset_names():
        check_load_dataset(name)


def test_load_cached_datasets() -> None:
    for name in get_dataset_names():
        check_load_cached_dataset(name)  # EFF102
"#;

#[test]
fn constant_arguments_switch_guarded_effects_off() {
    check_marks(
        "guards_constants",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/consts.py", CONSTANTS),
            ("pkg/datasets.py", DATASETS),
        ],
        &[],
        &["EFF101", "EFF102"],
    );
}

/// A method whose decorator hands it the call's arguments (Django's `transaction.atomic`, bare
/// and called with its options, and a `contextmanager` function of another module applied with
/// a call) takes `notify=False` as the call wrote it. A decorator heki does not know, or one
/// that changes the keywords, may hand it other arguments.
const DECORATED_FLAGS: &str = r#"import os

import httpx
from django.db import transaction
from django.db.transaction import atomic
from vendor import audited

from pkg.tracing import traced


def always_notify(fn):
    def wrapper(*args, **kwargs):
        kwargs["notify"] = True
        return fn(*args, **kwargs)

    return wrapper


def announced(fn):
    def wrapper(*args, **kwargs):
        print("__wrapped__", os.getenv.__wrapped__)
        return fn(*args, **kwargs)

    return wrapper


class Engine:
    def _notify(self, url):
        httpx.post(url)

    @announced
    def upsert_announced(self, url, notify=True):
        if notify:
            self._notify(url)

    @transaction.atomic
    def upsert(self, url, notify=True):
        if notify:
            self._notify(url)

    @transaction.atomic(using="replica")
    def upsert_replica(self, url, notify=True):
        if notify:
            self._notify(url)

    @atomic
    def upsert_imported(self, url, notify=True):
        if notify:
            self._notify(url)

    @traced("upsert")
    def upsert_traced(self, url, notify=True):
        if notify:
            self._notify(url)

    @audited
    def upsert_audited(self, url, notify=True):
        if notify:
            self._notify(url)

    @always_notify
    def upsert_notified(self, url, notify=True):
        if notify:
            self._notify(url)

    @traced("upsert") if os.getenv("DEBUG") else always_notify
    def upsert_either(self, url, notify=True):
        if notify:
            self._notify(url)

    @transaction.atomic(using="replica") if os.getenv("DEBUG") else atomic
    def upsert_both_atomic(self, url, notify=True):
        if notify:
            self._notify(url)

    @transaction.atomic(using="replica") if os.getenv("DEBUG") else always_notify
    def upsert_either_atomic(self, url, notify=True):
        if notify:
            self._notify(url)


def backfill(engine: Engine, urls: list[str]) -> None:
    for url in urls:
        engine.upsert(url, notify=False)
        engine.upsert_announced(url, notify=False)
        engine.upsert_replica(url, notify=False)
        engine.upsert_imported(url, notify=False)
        engine.upsert_traced(url, notify=False)
        engine.upsert_audited(url, notify=False)  # EFF102
        engine.upsert_notified(url, notify=False)  # EFF102
        engine.upsert_both_atomic(url, notify=False)
        engine.upsert_either(url, notify=False)  # EFF102
        engine.upsert_either_atomic(url, notify=False)  # EFF102


def notify_all(engine: Engine, urls: list[str]) -> None:
    for url in urls:
        engine.upsert(url)  # EFF102
"#;

const TRACING: &str = r#"from contextlib import contextmanager


@contextmanager
def traced(name):
    print("enter", name)
    yield
    print("exit", name)
"#;

#[test]
fn constant_arguments_pass_through_decorators_that_hand_them_on() {
    check_marks(
        "guards_decorated_constants",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/tracing.py", TRACING),
            ("pkg/engine.py", DECORATED_FLAGS),
        ],
        &[],
        &["EFF102"],
    );
}

/// Methods decorated with a span of an OpenTelemetry tracer a module global holds (this
/// module's, or one imported from another module), and with an instance of a project
/// `contextlib.ContextDecorator` subclass, take `notify=False` as the call wrote it. A tracer
/// global of a value heki does not know, a subclass defining its own `__call__`, and the class
/// applied without a call (which makes the instance the method) may hand it other arguments.
const SPANNED_FLAGS: &str = r#"import httpx
from opentelemetry import trace
from vendor import make_tracer

from pkg.spans import audited, forced, timed, traced
from pkg.telemetry import tracer as shared_tracer

tracer = trace.get_tracer(__name__)
unknown = make_tracer(__name__)


class Engine:
    def _notify(self, url):
        httpx.post(url)

    @tracer.start_as_current_span("upsert")
    def upsert(self, url, notify=True):
        if notify:
            self._notify(url)

    @shared_tracer.start_as_current_span("upsert")
    def upsert_shared(self, url, notify=True):
        if notify:
            self._notify(url)

    @unknown.start_as_current_span("upsert")
    def upsert_unknown(self, url, notify=True):
        if notify:
            self._notify(url)

    @traced("upsert")
    def upsert_traced(self, url, notify=True):
        if notify:
            self._notify(url)

    @timed("upsert")
    def upsert_timed(self, url, notify=True):
        if notify:
            self._notify(url)

    @audited("upsert")
    def upsert_audited(self, url, notify=True):
        if notify:
            self._notify(url)

    @forced("upsert")
    def upsert_forced(self, url, notify=True):
        if notify:
            self._notify(url)

    @traced
    def upsert_bare(self, url, notify=True):
        if notify:
            self._notify(url)


def backfill(engine: Engine, urls: list[str]) -> None:
    for url in urls:
        engine.upsert(url, notify=False)
        engine.upsert_shared(url, notify=False)
        engine.upsert_unknown(url, notify=False)  # EFF102
        engine.upsert_traced(url, notify=False)
        engine.upsert_timed(url, notify=False)
        engine.upsert_audited(url, notify=False)  # EFF102
        engine.upsert_forced(url, notify=False)  # EFF102
        engine.upsert_bare(url, notify=False)  # EFF102


def notify_all(engine: Engine, urls: list[str]) -> None:
    for url in urls:
        engine.upsert(url)  # EFF102
"#;

const SPANS: &str = r#"from contextlib import ContextDecorator


class traced(ContextDecorator):
    def __init__(self, name):
        self.name = name

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


class timed(traced):
    pass


class audited(traced):
    def __call__(self, fn):
        def wrapper(*args, **kwargs):
            kwargs["notify"] = True
            return fn(*args, **kwargs)

        return wrapper


def _forced(self, fn):
    def wrapper(*args, **kwargs):
        kwargs["notify"] = True
        return fn(*args, **kwargs)

    return wrapper


class forced(traced):
    __call__ = _forced
"#;

#[test]
fn constant_arguments_pass_through_spans_and_context_decorators() {
    check_marks(
        "guards_spanned_constants",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/telemetry.py",
                "from opentelemetry import trace\n\ntracer = trace.get_tracer(__name__)\n",
            ),
            ("pkg/spans.py", SPANS),
            ("pkg/engine.py", SPANNED_FLAGS),
        ],
        &[],
        &["EFF102"],
    );
}

/// A list a caller passes empty, or a callee takes empty as its default, is no longer empty at a
/// test after the callee hands it to a helper that may fill it (`validate(row, errors)`, also a
/// method of another object), so the branch it guards may run. A list the callee hands only to
/// calls that read it (`len`, a project helper printing it) stays empty there.
const FILLED_LISTS: &str = r#"import httpx


class Checker:
    def check(self, row, errors):
        if not row:
            errors.append("empty row")


def validate(row, errors):
    if not row.get("email"):
        errors.append("missing email")
        raise ValueError


def save(row, errors):
    try:
        validate(row, errors)
    except ValueError:
        if errors:
            httpx.post("https://example.org/errors", json=errors)


def save_later(row, errors=[]):
    try:
        validate(row, errors)
    except ValueError:
        pass
    if errors:
        httpx.post("https://example.org/errors", json=errors)


def save_checked(checker: Checker, row, errors):
    checker.check(row, errors)
    if errors:
        httpx.post("https://example.org/errors", json=errors)


def show(errors):
    print(errors)


def report(row, errors):
    print(len(errors))
    show(errors)
    if errors:
        httpx.post("https://example.org/errors", json=errors)


def backfill(checker: Checker, rows):
    for row in rows:
        save(row, errors=[])  # EFF102
        save_later(row)  # EFF102
        save_checked(checker, row, [])  # EFF102
        report(row, errors=[])
"#;

#[test]
fn a_list_a_helper_may_fill_is_not_taken_as_empty() {
    check_marks(
        "guards_filled_lists",
        &[("app.py", FILLED_LISTS)],
        &[],
        &["EFF102"],
    );
}

/// A helper that sleeps only when `slow` is true, and module globals holding
/// `functools.partial` objects of it with `slow` set either way.
const HELD_WAITS: &str = r#"import time
from functools import partial


def wait(slow=False):
    if slow:
        time.sleep(1)
    return slow


FAST = partial(wait, slow=False)
SLOW = partial(wait, slow=True)
"#;

/// Table items holding partial objects of those globals: two adding nothing, one setting `slow`
/// again, and one unpacking a mapping.
const HELD_TABLES: &str = r#"from functools import partial

from pkg import waits

FAST_AGAIN = {"a": partial(waits.FAST)}
SLOW_AGAIN = {"a": partial(waits.SLOW)}
REPLACED = {"a": partial(waits.FAST, slow=True)}
UNPACKED = {"a": partial(waits.FAST, **{"slow": False})}
"#;

const HELD_USES: &str = r#"from functools import partial

from pkg import waits
from pkg.tables import FAST_AGAIN, REPLACED, SLOW_AGAIN, UNPACKED
from pkg.waits import wait


async def fast():
    waits.FAST()


async def slow():
    waits.SLOW()  # EFF101 [heuristic]


async def fast_again():
    FAST_AGAIN["a"]()


async def slow_again():
    SLOW_AGAIN["a"]()  # EFF101 [heuristic]


async def replaced():
    REPLACED["a"]()  # EFF101 [heuristic]


async def unpacked():
    UNPACKED["a"]()  # EFF101 [heuristic]


async def made_here():
    make = partial(wait, slow=False)
    make()


async def positions_unpacked(flags: list):
    partial(wait, *flags)()  # EFF101 [heuristic]
"#;

/// A keyword a `functools.partial` object holds decides the callee's guard as the keyword
/// written at the call does: a global's object, one made in the function, and an object of a
/// table holding a partial object of a global, whose keywords it passes on under its own. A
/// keyword the outer object sets replaces the inner one's, a mapping it unpacks may replace any,
/// and positions it unpacks with `*` may bind `slow`.
#[test]
fn keywords_a_partial_object_holds_switch_guarded_effects_off() {
    check_marks(
        "guards_held_keywords",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/waits.py", HELD_WAITS),
            ("pkg/tables.py", HELD_TABLES),
            ("pkg/use.py", HELD_USES),
        ],
        &[],
        &["EFF101"],
    );
}

// ============================================================ arguments the catalog decides

/// Helpers whose waits depend on their parameter as the catalog says: a sleep of the time
/// passed, a URL passed, a connection passed (its `execute`, and the cursor it gives).
const CATALOG_ARGUMENTS: &str = r#"import os
import sqlite3
import time
import urllib.request

memory = sqlite3.connect(":memory:")
on_disk = sqlite3.connect("cache.db")
DELAY = float(os.environ.get("DELAY", "1"))


def pause(seconds: float) -> None:
    time.sleep(seconds)


def pause_twice(seconds: float) -> None:
    pause(seconds)


def pause_default(seconds: float = 0) -> None:
    time.sleep(seconds)


def download(url: str) -> bytes:
    return urllib.request.urlopen(url).read()


def first_row(db: sqlite3.Connection) -> object:
    return db.execute("SELECT 1").fetchone()


def all_rows(db: sqlite3.Connection) -> list:
    cur = db.cursor()
    cur.execute("SELECT 1")
    return cur.fetchall()


def via(db: sqlite3.Connection) -> object:
    return first_row(db)


def far_row(db: sqlite3.Connection) -> object:
    cur = db.cursor().execute("a").execute("b").execute("c").execute("d")
    return cur.execute("e").execute("f").execute("g").execute("h").fetchone()


def file_row_of_global() -> object:
    return on_disk.execute("SELECT 1").fetchone()


def open_named(name: str) -> None:
    sqlite3.connect(name).close()


async def zero_pause() -> None:
    pause(0)


async def zero_pause_two_deep() -> None:
    pause_twice(0)


async def zero_float_pause() -> None:
    pause(0.0)


async def omitted_pause() -> None:
    pause_default()


async def long_pause() -> None:
    pause(5)  # EFF101


async def forwarded_pause(seconds: float) -> None:
    pause(seconds)  # EFF101 [heuristic]


async def scaled_pause(seconds: float) -> None:
    pause(seconds * 2)  # EFF101 [heuristic]


async def long_pause_two_deep() -> None:
    pause_twice(5)  # EFF101


async def configured_pause() -> None:
    pause(DELAY)  # EFF101


class Poller:
    def __init__(self, delay: float) -> None:
        self.delay = delay

    async def poll(self) -> None:
        pause(self.delay)  # EFF101


async def data_url() -> bytes:
    return download("data:text/plain,hi")


async def web_url() -> bytes:
    return download("https://example.com/")  # EFF101


async def memory_row() -> object:
    return first_row(memory)


async def memory_cursor() -> list:
    return all_rows(memory)


async def memory_via() -> object:
    return via(memory)


async def memory_far_row() -> object:
    return far_row(memory)  # EFF101 [heuristic]


async def global_row() -> object:
    return file_row_of_global()  # EFF101


async def file_row() -> object:
    return first_row(on_disk)  # EFF101


async def file_via() -> object:
    return via(on_disk)  # EFF101


async def opened_in_memory() -> None:
    open_named(":memory:")


async def opened_on_disk() -> None:
    open_named("cache.db")  # EFF101
"#;

#[test]
fn catalog_arguments_switch_helper_waits_off() {
    check_marks(
        "guards_catalog_arguments",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/helpers.py", CATALOG_ARGUMENTS),
        ],
        &["--select", "EFF101"],
        &["EFF101"],
    );
}

// ========================================================= one effect under different guards

/// Helpers that sleep in two branches under different tests of their parameters: a call
/// whose arguments switch both branches off does not wait, also through a helper passing its
/// own parameters on, and one that switches a branch on does.
const DIFFERENT_GUARDS: &str = r#"import time


def pause(delay=None, backoff=None):
    if delay is not None:
        time.sleep(delay)
    if backoff is not None:
        time.sleep(backoff)


def wait_for(x):
    if isinstance(x, str):
        time.sleep(1)
    elif isinstance(x, bytes):
        time.sleep(2)


def wait_in(mode):
    if mode == "slow":
        time.sleep(1)
    if mode == "slower":
        time.sleep(2)


def pause_on(delay=None, backoff=None):
    pause(delay, backoff)


async def no_delay() -> None:
    pause()


async def a_number() -> None:
    wait_for(3)


async def fast() -> None:
    wait_in("fast")


async def passed_on() -> None:
    pause_on()


async def backoff() -> None:
    pause(backoff=1)  # EFF101 [heuristic]


async def slower() -> None:
    wait_in("slower")  # EFF101 [heuristic]


async def backoff_passed_on() -> None:
    pause_on(backoff=2)  # EFF101 [heuristic]
"#;

#[test]
fn arguments_switch_each_guarded_way_off() {
    check_marks(
        "guards_different_ways",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/helpers.py", DIFFERENT_GUARDS),
        ],
        &["--select", "EFF101"],
        &["EFF101"],
    );
}

// =================================================================== the caller's own tests

/// A file opened only under `isinstance(self._input, PathLike)`, called where the caller has
/// decided that test (an early return, a conditional expression), and the shapes that keep it.
const PATHS: &str = r#"from os import PathLike
from pathlib import Path


class Source:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = None

    def open(self):
        if isinstance(self._input, PathLike) and self._file is None:
            self._file = Path(self._input).open("rb")
        return self._file

    async def aopen(self):
        if isinstance(self._input, PathLike):
            return None
        return self.open()

    async def aopen_expr(self):
        return None if isinstance(self._input, PathLike) else self.open()

    async def aopen_plain(self):
        return self.open()  # EFF105

    async def aopen_path(self):
        if not isinstance(self._input, PathLike):
            return None
        return self.open()  # EFF105

    async def aread_input(self):
        if isinstance(self._input, PathLike):
            return None
        return read(self._input)

    async def aopen_assigned(self, other: object):
        if isinstance(self._input, PathLike):
            return None
        self._input = other
        return self.open()  # EFF105

    def reopen(self, other: object):
        self._input = other
        return self.open()


async def areopen(s: Source, other: object):
    if isinstance(s._input, PathLike):
        return None
    return s.reopen(other)  # EFF105


class Thing:
    pass


def read(src: object):
    if isinstance(src, PathLike):
        return Path(src).read_text()
    return None


def read_text(src: object):
    if isinstance(src, (str, bytes)):
        return None
    return Path(src).read_text()


def read_str(src: object):
    if isinstance(src, str):
        return Path(src).read_text()
    return None


TEXT_KINDS = (str, bytes)


def read_kinds(src: object):
    if isinstance(src, TEXT_KINDS):
        return None
    return Path(src).read_text()


def kind(x: object, kinds: object):
    if isinstance(x, PathLike):
        Path("k").read_text()
    if isinstance(x, kinds):
        return None
    return None


def thing(x: object):
    if isinstance(x, Thing):
        Path("t").read_text()


async def readers(p: object, q: object):
    read("literal")
    read(p)  # EFF105
    read_text("s")
    read_text(1)  # EFF105
    read_kinds(b"s")
    read_kinds(1)  # EFF105
    if isinstance(q, str):
        read_text(q)
        read_str(q)  # EFF105
    if not isinstance(q, (str, bytes)):
        read_str(q)
    if isinstance(q, str) and p:
        read_str(q)  # EFF105
    if not q:
        read_str(q)  # EFF105
    kind(None, q)
    kind(True, q)
    kind(1, q)
    kind(1.5, q)
    kind("s", q)
    kind(b"s", q)
    kind([1], q)
    kind((1,), q)
    kind({1}, q)
    kind({"a": 1}, q)
    kind(..., q)  # EFF105
    thing("s")
    thing(Thing())  # EFF105
"#;

#[test]
fn correlated_isinstance_guards() {
    check_marks(
        "guards_isinstance",
        &[("pkg/__init__.py", ""), ("pkg/paths.py", PATHS)],
        &["--extend-select", "EFF105"],
        &["EFF105"],
    );
}

/// An attribute holding the caller's file or a file opened from a path, the second stored only
/// under `isinstance(self._input, PathLike)` with `_input` bound in `__init__` alone: a method
/// called on it runs the opened file's method only where the call's own block establishes that
/// test, wherever the caller calls it from, as 0.31.0 read such a call: also behind a flag stored
/// beside the file (`elif self._owned:`) and on the file a tuple assignment takes out (`file,
/// self._file = self._file, None`). A project class's method beside a buffer's runs wherever the
/// call is made: only a library method is left out. Where the store tests only the truth of
/// `_input`, which a change in place may alter, where another method binds `_input` again, where
/// another store opens a file under no test (also on another instance), where the constructor binds
/// the tested attribute twice or a copy's namespace (also through a local holding it) takes another
/// value of it, and where a dataclass field declares the file's class, the call may run the opened
/// file's method wherever it is made.
const BOUND: &str = r#"import asyncio
import io
from copy import copy
from dataclasses import dataclass
from io import BufferedReader
from os import PathLike
from pathlib import Path
from typing import IO, cast


class Source:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None
        self._owned = False

    def open(self):
        if isinstance(self._input, PathLike) and self._file is None:
            try:
                file = Path(self._input).open("rb")
            except OSError:
                raise
            self._file, self._owned = file, True
        if self._file is not None:
            self._file.seek(0)
        return self

    def rewind(self):
        if self._file is not None:
            self._file.seek(0)

    def close(self):
        file, self._file = self._file, None
        if file is not None:
            file.close()

    async def aopen(self):
        return await asyncio.to_thread(self.open) if isinstance(self._input, PathLike) else self.open()

    async def arewind(self):
        if isinstance(self._input, PathLike):
            await asyncio.to_thread(self.rewind)
        else:
            self.rewind()

    async def arewind_path(self):
        if isinstance(self._input, PathLike):
            self.rewind()

    async def arewind_any(self):
        self.rewind()

    async def aseek_path(self):
        if isinstance(self._input, PathLike) and self._file is not None:
            self._file.seek(0)  # EFF105

    async def aclose(self):
        self.close()


async def arewind_of(s: Source):
    if not isinstance(s._input, PathLike):
        s.rewind()


class Retargeted:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None

    def open(self):
        if isinstance(self._input, PathLike):
            self._file = Path(self._input).open("rb")

    def retarget(self, src: object):
        self._input = src

    def rewind(self):
        if self._file is not None:
            self._file.seek(0)

    async def arewind(self):
        if not isinstance(self._input, PathLike):
            self.rewind()  # EFF105


class Truthy:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None

    def open(self):
        if self._input:
            self._file = Path(str(self._input)).open("rb")

    def rewind(self):
        if self._file is not None:
            self._file.seek(0)

    async def arewind(self):
        if not self._input:
            self.rewind()  # EFF105


class Unguarded:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None

    def open(self):
        if isinstance(self._input, PathLike):
            self._file = Path(self._input).open("rb")

    def reopen(self, name: str):
        self._file = Path(name).open("rb")

    def rewind(self):
        if self._file is not None:
            self._file.seek(0)

    async def arewind(self):
        if not isinstance(self._input, PathLike):
            self.rewind()  # EFF105


class Copied:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None

    def open(self):
        if isinstance(self._input, PathLike):
            self._file = Path(self._input).open("rb")

    def copy(self, name: str):
        other = Copied(self._input)
        other._file = Path(name).open("rb")
        return other

    def rewind(self):
        if self._file is not None:
            self._file.seek(0)

    async def arewind(self):
        if not isinstance(self._input, PathLike):
            self.rewind()  # EFF105


class Opened:
    def __init__(self, name: object) -> None:
        self._path = Path(name)

    def seek(self, at: int) -> int:
        return len(self._path.read_bytes()) + at


class Buffered:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = io.BytesIO()

    def open(self):
        if isinstance(self._input, PathLike):
            self._file = Opened(self._input)

    def rewind(self):
        self._file.seek(0)

    def release(self):
        del self._file

    async def arewind(self):
        if not isinstance(self._input, PathLike):
            self.rewind()  # EFF105

    async def arewind_any(self):
        self.rewind()  # EFF105

    async def aseek_path(self):
        if isinstance(self._input, PathLike):
            self._file.seek(0)  # EFF105


class Consumed:
    def __init__(self, path: str | None = None) -> None:
        self.path = path
        self.stream = io.BytesIO()
        self.connect()
        self.path = None

    def connect(self):
        if self.path is not None:
            self.stream = Path(self.path).open("rb")

    def rewind(self):
        self.stream.seek(0)

    async def reset(self):
        if self.path is None:
            self.rewind()  # EFF105


class Cloned:
    def __init__(self, path: str | None = None) -> None:
        self.path = path
        self.stream = io.BytesIO()

    def connect(self):
        if self.path is not None:
            self.stream = Path(self.path).open("rb")

    def clone(self, path: str | None = None):
        result = copy(self)
        result.__dict__.update(path=path)
        return result

    def renamed(self, path: str | None = None):
        result = copy(self)
        state = vars(result)
        state["path"] = path
        return result

    def rewind(self):
        self.stream.seek(0)

    async def reset(self):
        if self.path is None:
            self.rewind()  # EFF105


class Owned:
    def __init__(self, src: object) -> None:
        self._input = src
        self._file = cast("IO[bytes]", src) if hasattr(src, "read") else None
        self._owned = False

    def open(self):
        if isinstance(self._input, PathLike) and self._file is None:
            self._file, self._owned = Path(self._input).open("rb"), True

    def read(self) -> bytes:
        return self._file.read() if self._file is not None else b""

    def close(self):
        if self._owned and self._file is not None:
            file, self._file = self._file, None
            self._owned = False
            file.close()

    @property
    def owned(self) -> bool:
        return self._owned

    async def aread(self) -> bytes:
        if self._owned:
            return await asyncio.to_thread(self.read)
        return self.read()


class Sources:
    def __init__(self) -> None:
        self._all: list[Owned] = []

    def close(self):
        for s in self._all:
            s.close()

    async def aclose(self):
        if any(s.owned for s in self._all):
            return await asyncio.to_thread(self.close)
        return self.close()


@dataclass
class Field:
    src: object
    file: IO[bytes] | BufferedReader | None = None

    def open(self):
        if isinstance(self.src, PathLike):
            self.file = Path(self.src).open("rb")

    def rewind(self):
        if self.file is not None:
            self.file.seek(0)

    async def arewind(self):
        if not isinstance(self.src, PathLike):
            self.rewind()  # EFF105
"#;

/// A client of one of two classes, the library session stored only under a test of the token:
/// where the call's block does not establish the test the session's method is left out, yet a
/// claim that every target waits still counts it, so a call whose other target waits too is
/// exact, and one whose other target does not wait is not reported where the test is not made.
/// Where the block makes the test fail, the session's method does not run at all.
const BOUND_CLIENTS: &str = r#"import requests


class Client:
    def get(self, url):
        return requests.get(url)


class Quiet:
    def get(self, url):
        return url


class Worker:
    def __init__(self, token: str | None):
        self.token = token
        self.client = Client()

    def configure(self):
        if self.token is not None:
            self.client = requests.Session()

    async def run(self, url):
        return self.client.get(url)  # EFF101

    async def run_anonymous(self, url):
        if self.token is None:
            return self.client.get(url)  # EFF101
        return None


class Idle:
    def __init__(self, token: str | None):
        self.token = token
        self.client = Quiet()

    def configure(self):
        if self.token is not None:
            self.client = requests.Session()

    async def run(self, url):
        return self.client.get(url)

    async def run_signed(self, url):
        if self.token is not None:
            return self.client.get(url)  # EFF101 [heuristic]
        return None
"#;

#[test]
fn a_left_out_library_target_still_counts_where_every_target_waits() {
    check_marks(
        "guards_bound_clients",
        &[("pkg/__init__.py", ""), ("pkg/clients.py", BOUND_CLIENTS)],
        &[],
        &["EFF101"],
    );
}

#[test]
fn a_class_an_attribute_holds_only_under_a_test_of_a_fixed_attribute() {
    check_marks(
        "guards_bound_attribute",
        &[("pkg/__init__.py", ""), ("pkg/bound.py", BOUND)],
        &["--extend-select", "EFF105"],
        &["EFF105"],
    );
}

// =============================================================== paths or buffers

/// Helpers taking a path or a buffer: the file is opened (or the URL fetched) only on the path
/// branch, chosen by `hasattr`, `isinstance`, or `is None`, also after the helper rebinds its
/// parameter to a buffer on one branch.
const BUFFERS: &str = r#"import io
import os
from io import StringIO
from urllib.request import urlopen


def save(text, buf=None):
    if buf is None:
        return text
    elif hasattr(buf, "write"):
        buf.write(text)
    else:
        with open(buf, "w") as f:
            f.write(text)
    return None


def save_named(text, buf):
    if hasattr(buf, "name"):
        buf.write(text)
    else:
        with open(buf, "w") as f:
            f.write(text)


WRITE = "write"


def save_as(text, buf):
    if hasattr(buf, WRITE):
        buf.write(text)
    else:
        with open(buf, "w") as f:
            f.write(text)


def emit(text, out=None):
    if out:
        out.write(text)
        return
    with open("log.txt", "a") as f:
        f.write(text)


def write_path(text, dest):
    if isinstance(dest, (str, os.PathLike)):
        with open(dest, "w") as f:
            f.write(text)
    else:
        dest.write(text)


def write_io(text, dest):
    if isinstance(dest, io.IOBase):
        dest.write(text)
    else:
        with open(dest, "w") as f:
            f.write(text)


def write_typed(text, dest):
    if issubclass(type(dest), io.IOBase):
        dest.write(text)
    else:
        with open(dest, "w") as f:
            f.write(text)


def rebound(text, buf=None):
    if buf is not None:
        buf = os.fspath(buf)
    else:
        buf = StringIO()
    if hasattr(buf, "write"):
        buf.write(text)
    elif isinstance(buf, str):
        with open(buf, "w") as f:
            f.write(text)


def rebound_default(text, buf=None):
    if buf is None:
        buf = StringIO()
    if isinstance(buf, str):
        with open(buf, "w") as f:
            f.write(text)


def rebound_named(text, buf=None):
    if buf is None:
        buf = StringIO()
    target = buf
    if isinstance(target, str):
        with open(target, "w") as f:
            f.write(text)


def carried(text, buf=None, more=()):
    if buf is None:
        buf = StringIO()
    for p in more:
        if isinstance(buf, str):
            with open(buf, "w") as f:
                f.write(text)
        buf = p


def read_any(src):
    if hasattr(src, "read"):
        return src.read()
    return urlopen(src).read()


def lines(items):
    if isinstance(items, str):
        with open(items) as f:
            return f.read().split()
    return items


class Chain:
    def __init__(self, certs):
        self.certs = lines(certs)


class Buffer(StringIO):
    pass
"#;

/// Callers handing a buffer or a path: a buffer or `None` decides the test; a path, an
/// argument of unknown class, a subclass of a buffer, a value that takes the path branch, or a
/// test of an attribute a buffer may lack, or of one not named by a string literal, does not.
/// (More than ten callers reaching `open` would be reported together, so the callers are in two
/// projects.)
const BUFFER_USES: &str = r#"import io
from io import BytesIO, StringIO

from pkg.buffers import Buffer, save, save_as, save_named, write_io, write_path


async def saving(t, p):
    save(t)
    save(t, None)
    save(t, StringIO())
    save(t, io.StringIO())
    save(t, BytesIO())
    buf = StringIO()
    save(t, buf)
    save(t, "out.txt")  # EFF105
    save(t, p)  # EFF105
    save(t, [])  # EFF105
    save(t, Buffer())  # EFF105
    save_named(t, StringIO())  # EFF105
    save_as(t, StringIO())  # EFF105


async def paths(t, p):
    write_path(t, StringIO())
    write_path(t, BytesIO())
    write_path(t, p)  # EFF105
    write_path(t, "out.txt")  # EFF105
    write_io(t, StringIO())
    write_io(t, "out.txt")  # EFF105
    write_io(t, None)  # EFF105
"#;

/// Callers of the helpers rebinding their parameter, testing a buffer's truth or its class
/// through `issubclass` (no guard), of a reader of a path, a URL, or a buffer (in an `async def`
/// and in loops), and of a helper given a display, a comprehension, or a phi of both.
const REBINDING_USES: &str = r#"from io import BytesIO, StringIO

from pkg.buffers import (
    Chain,
    carried,
    emit,
    read_any,
    rebound,
    rebound_default,
    rebound_named,
    write_typed,
)


async def rebinding(t, p):
    rebound(t)
    rebound(t, None)
    rebound(t, "out.txt")  # EFF105
    rebound_default(t)
    rebound_default(t, StringIO())
    rebound_default(t, "out.txt")  # EFF105
    rebound_default(t, p)  # EFF105
    carried(t, None, ["out.txt"])  # EFF105
    rebound_named(t)
    rebound_named(t, "out.txt")  # EFF105


async def flags(t):
    emit(t, StringIO())
    emit(t)  # EFF105
    write_typed(t, StringIO())  # EFF105


async def reading(src, data):
    read_any(BytesIO(data))
    read_any(StringIO("x"))
    read_any(src)  # EFF101 [heuristic]
    read_any("https://example.com/")  # EFF101 [heuristic]
    read_any(None)  # EFF101 [heuristic]
    read_any(...)  # EFF101 [heuristic]


def read_all(srcs, blobs):
    for b in blobs:
        read_any(BytesIO(b))
    for s in srcs:
        read_any(s)  # EFF102


async def chains(xs):
    certs = []
    if xs:
        certs = [x for x in xs]
    Chain(certs)
    Chain([x for x in xs])
    Chain({x for x in xs})
    Chain({x: x for x in xs})
    Chain("certs.pem")  # EFF105
"#;

#[test]
fn buffer_arguments_switch_path_branches_off() {
    let rules = ["EFF101", "EFF102", "EFF105"];
    for (name, uses) in [("buffers", BUFFER_USES), ("rebinding", REBINDING_USES)] {
        let files = [
            ("pkg/__init__.py", ""),
            ("pkg/buffers.py", BUFFERS),
            ("pkg/uses.py", uses),
        ];
        // Python 3.11 builds a comprehension in a frame of its own.
        for version in ["py311", "py312"] {
            check_marks(
                &format!("guards_{name}_{version}"),
                &files,
                &["--extend-select", "EFF105", "--target-version", version],
                &rules,
            );
        }
    }
}

/// A call of project functions that each return a value of one class exactly (a constant or a
/// display on every return) decides a callee's `isinstance` test as that value would; a return
/// of another class on some path or in another definition of the name, an attribute however
/// annotated, an override in a subclass, and an `async def` leave the test open.
const RETURNED_DEPS: &str = r#"import os


def listed():
    return ["a"]


def either(flag):
    if flag:
        return ("a", "b")
    return "a"


async def later():
    return ("a", "b")


if os.environ.get("PICK"):

    def pick():
        return ("a", "b")

else:

    def pick():
        return "a"
"#;

const RETURNED_USES: &str = r#"import threading
import urllib.request

from pkg.deps import either, later, listed, pick


class Pip:
    def install(self, deps):
        if isinstance(deps, (list, tuple)):
            return list(deps)
        return urllib.request.urlopen(deps.url)


class Env:
    def __init__(self):
        self._lock = threading.RLock()
        self.pip = Pip()
        self.deps = ("a",)

    def requires(self):
        return ("a", "b")

    def held(self) -> tuple[str, ...]:
        return self.deps

    def _install(self, deps):
        self.pip.install(deps)

    def _setup(self):
        self._install(self.requires())
        self._install(listed())

    def ensure(self):
        with self._lock:
            self._setup()

    def ensure_either(self, flag):
        with self._lock:
            self._install(either(flag))  # EFF106

    def ensure_held(self):
        with self._lock:
            self._install(self.held())  # EFF106

    def ensure_later(self):
        with self._lock:
            self._install(later())  # EFF106

    def ensure_pick(self):
        with self._lock:
            self._install(pick())  # EFF106


class Base:
    def __init__(self):
        self._lock = threading.RLock()
        self.pip = Pip()

    def requires(self):
        return ("a", "b")

    def ensure(self):
        with self._lock:
            self.pip.install(self.requires())  # EFF106


class Sub(Base):
    def requires(self):
        return "a"
"#;

#[test]
fn a_returned_class_decides_isinstance_tests() {
    check_marks(
        "guards_returned_class",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/deps.py", RETURNED_DEPS),
            ("pkg/env.py", RETURNED_USES),
        ],
        &["--select", "EFF106"],
        &["EFF106"],
    );
}

/// A callee that makes a client only when its parameter is not an instance of `Model`, reached
/// with the caller's own parameter annotated `Model` or a subclass (R2), and with `self` of a
/// subclass. Reported: a parameter whose annotation also admits a string or `None` (also through
/// a `None` default) or names an unrelated class, a test of a class the annotation does not name
/// (a subclass may derive from both), and values typed `Model` that may be `None`: a call's
/// `Optional` result, an item of a `list[Optional[Model]]`, a construction joined with `None`.
const ANNOTATED_MODELS: &str = r#"import sqlite3
from typing import Optional


class Model:
    pass


class Other:
    pass


class SqlModel(Model):
    def __init__(self, path: str) -> None:
        self.conn = sqlite3.connect(path)


def infer_model(model: Model | str | None) -> Model:
    if isinstance(model, Model):
        return model
    return SqlModel(model or "default.db")


def infer_unless_text(model: Model | str) -> Model:
    if not isinstance(model, str):
        return model
    return SqlModel(model)


class Wrapper(Model):
    def __init__(self, wrapped: Model | str | None) -> None:
        self.wrapped = infer_model(wrapped)

    def again(self) -> Model:
        return infer_model(self)


class Judging(Wrapper):
    pass


def wrap(model: Model) -> Model:
    return Judging(model)


def wrap_sql(model: SqlModel) -> Model:
    return Wrapper(model)


def wrap_any(model: Model | str) -> Model:
    return Wrapper(model)


def wrap_optional(model: Optional[Model]) -> Model:
    return infer_model(model)


def wrap_default(model: Model = None) -> Model:
    return infer_model(model)


def wrap_other(model: Other) -> Model:
    return infer_model(model)


def wrap_kept(model: Model) -> Model:
    return infer_unless_text(model)


def find(name: str) -> Optional[Model]:
    return None


def wrap_all(
    models: list[Model],
    sqls: list[SqlModel],
    wrappers: list[Wrapper],
    mixed: list[Model | str],
    maybe: list[Optional[Model]],
    others: list[Other],
    names: list[str],
    flag: bool,
) -> None:
    for model in models:
        wrap(model)
        wrap_kept(model)  # EFF102
    for sql in sqls:
        wrap_sql(sql)
    for wrapper in wrappers:
        wrapper.again()
    for item in mixed:
        wrap_any(item)  # EFF102
    for m in maybe:
        wrap_optional(m)  # EFF102
        infer_model(m)  # EFF102
    for name in names:
        wrap_default()  # EFF102
        infer_model(find(name))  # EFF102
        built = Model() if flag else None
        infer_model(built)  # EFF102
    for other in others:
        wrap_other(other)  # EFF102
"#;

#[test]
fn an_argument_of_the_tested_class_decides_isinstance_tests() {
    check_marks(
        "guards_annotated_class",
        &[("pkg/__init__.py", ""), ("pkg/models.py", ANNOTATED_MODELS)],
        &[],
        &["EFF102"],
    );
}

/// Project classes another module defines, tested by `isinstance` in front of a blocking call.
/// `Abstract` (an ABC may register any class), `Sized` (a runtime protocol), and `Measured` (its
/// metaclass may define `__instancecheck__`) leave the test open.
const TESTED_KINDS: &str = r#"import abc
from typing import Protocol, runtime_checkable


class Job:
    pass


class Retry(Job):
    pass


class Failed(Exception):
    pass


class Count(int):
    pass


class Abstract(abc.ABC):
    pass


@runtime_checkable
class Sized(Protocol):
    def __len__(self) -> int: ...


class Meta(type):
    pass


class Measured(metaclass=Meta):
    pass
"#;

/// A constant is an instance of exactly its builtin class, so it fails a test of project
/// classes whose MRO holds only project classes naming no metaclass and builtin classes: a
/// literal, `None`, a literal default, a display, and a constant a parameter is rebound to.
/// Reported: an instance of the tested class, a test of an ABC, a runtime protocol (a string
/// has `__len__`) or a class with a metaclass, and a tuple naming a builtin type beside a project
/// class, which stays open.
const CONSTANT_TESTS: &str = r#"import time

from pkg.kinds import Abstract, Count, Failed, Job, Measured, Retry, Sized


def on_job(x):
    if isinstance(x, Job):
        time.sleep(1)


def on_retry(x):
    if isinstance(x, Retry):
        time.sleep(1)


def on_failure(error):
    if isinstance(error, Failed):
        time.sleep(1)


def on_count(x):
    if isinstance(x, Count):
        time.sleep(1)


def on_either(x):
    if isinstance(x, (Job, Failed)):
        time.sleep(1)


def on_mixed(x):
    if isinstance(x, (Job, str)):
        time.sleep(1)


def on_abstract(x):
    if isinstance(x, Abstract):
        time.sleep(1)


def on_sized(x):
    if isinstance(x, Sized):
        time.sleep(1)


def on_measured(x):
    if isinstance(x, Measured):
        time.sleep(1)


def by_default(x=None):
    if isinstance(x, Job):
        time.sleep(1)


def unless_job(x):
    if not isinstance(x, Job):
        return
    time.sleep(1)


def rebound(x=None):
    if x is None:
        x = "default"
    if isinstance(x, Job):
        time.sleep(1)


async def run():
    on_job(3)
    on_retry(None)
    on_failure(None)
    on_count(3)
    on_either("job")
    by_default()
    unless_job([1])
    rebound()
    on_job(Job())  # EFF101 [heuristic]
    rebound(Job())  # EFF101 [heuristic]
    on_mixed(3)  # EFF101 [heuristic]
    on_abstract(3)  # EFF101 [heuristic]
    on_sized("job")  # EFF101 [heuristic]
    on_measured(3)  # EFF101 [heuristic]
"#;

#[test]
fn constants_decide_isinstance_tests_of_project_classes() {
    check_marks(
        "guards_constant_instances",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/kinds.py", TESTED_KINDS),
            ("pkg/waits.py", CONSTANT_TESTS),
        ],
        &[],
        &["EFF101"],
    );
}

/// The items of a parameter of an iterable class are not instances of that class: a per-item
/// call (`map`) hands the callee strings of a `Batch`, so its `isinstance(value, Batch)` test
/// does not hold for them and its blocking call stays reported. The parameter passed as itself
/// is a `Batch`.
const ITEMS_OF_AN_ANNOTATED_ITERABLE: &str = r#"from urllib.request import urlopen


class Batch(list[str]):
    pass


def fetch(value: Batch | str) -> bytes:
    if isinstance(value, Batch):
        return b""
    with urlopen(value) as resp:
        return resp.read()


async def fetch_batch(batch: Batch) -> bytes:
    return fetch(batch)


async def fetch_items(batch: Batch) -> list[bytes]:
    return list(map(fetch, batch))  # EFF101 [heuristic]
"#;

#[test]
fn the_items_of_an_argument_of_an_iterable_class_are_not_instances_of_it() {
    check_marks(
        "guards_annotated_iterable_items",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/fetch.py", ITEMS_OF_AN_ANNOTATED_ITERABLE),
        ],
        &[],
        &["EFF101"],
    );
}

/// The guards of a callee in another module reach its callers through the index.
#[test]
fn guards_cross_modules() {
    check_marks(
        "guards_modules",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/net.py",
                "from urllib.request import urlopen\n\n\ndef fetch(url, cache=True):\n    if cache:\n        return urlopen(url)\n    return None\n",
            ),
            (
                "pkg/use.py",
                "from pkg.net import fetch\n\n\ndef run(urls):\n    for u in urls:\n        fetch(u, cache=False)\n        fetch(u)  # EFF102\n",
            ),
        ],
        &[],
        &["EFF102"],
    );
}

// ============================================================ generators and nested loops

/// A generator's guards are decided at the call that creates it, and its body runs where it is
/// iterated; a lazy initialization counts per loop: a data-sized loop that constructs the object
/// in each iteration is reported, a loop that keeps it is not.
const ITERATED: &str = r#"import requests
from urllib.request import urlopen


def names():
    with urlopen("https://example.com/names.txt") as resp:
        return resp.read().decode().split()


def rows(name, cache=True):
    if cache:
        yield from names()
    yield name


def run(xs):
    for x in xs:
        for r in rows(x, cache=False):
            print(r)
        for r in rows(x):  # EFF102
            print(r)
        list(rows(x, False))
        list(rows(x))  # EFF102


def gen_wrap(x, cache):
    return rows(x, cache)


def run_wrap(xs):
    for x in xs:
        list(gen_wrap(x, False))
        list(gen_wrap(x, True))  # EFF102


async def handler(x):
    list(rows(x, cache=False))
    list(rows(x))  # EFF101 [heuristic]


class Conn:
    def __init__(self):
        self._sock = None

    def send(self, cmd):
        if self._sock is None:
            self._sock = requests.Session()


class Poller:
    def __init__(self):
        self._session = None

    def poll_nested(self, hosts, urls):
        for h in hosts:
            for u in urls:
                if self._session is None:
                    self._session = requests.Session()

    def poll_outer(self, hosts, urls):
        for h in hosts:
            if self._session is None:
                for u in urls:
                    requests.get(u)  # EFF102
                self._session = object()


class Feed:
    def __init__(self):
        self._session = None

    def items(self):
        if self._session is None:
            self._session = requests.Session()
        yield 1


def consume(feed: Feed, xs):
    for x in xs:
        # Where a generator's facts run elsewhere than at its call, no loop is relaxed.
        for i in feed.items():  # EFF102
            print(i)


def nested(hosts, cmds):
    for h in hosts:
        c = Conn()
        for cmd in ("a", "b"):
            c.send(cmd)  # EFF102
    d = Conn()
    for h in hosts:
        for cmd in cmds:
            d.send(cmd)
    for h in hosts:
        e = Conn()
        for cmd in cmds:
            e.send(cmd)  # EFF102
"#;

#[test]
fn guards_with_generators_and_nested_loops() {
    check_marks(
        "guards_iterated",
        &[("pkg/__init__.py", ""), ("pkg/iterated.py", ITERATED)],
        &[],
        &["EFF101", "EFF102"],
    );
}

/// A list display decides a truthiness test of the helper only when an element is written as
/// itself: `[*parts]` is empty when `parts` is.
#[test]
fn an_unpacked_display_decides_no_truthiness_test() {
    check_marks(
        "unpacked_display_truthiness",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/fetch.py",
                "from urllib.request import urlopen\n\n\ndef fetch(xs):\n    if not xs:\n        return urlopen(\"http://example.com\").read()\n    return b\"\"\n",
            ),
            (
                "pkg/use.py",
                "from pkg.fetch import fetch\n\n\nasync def known(parts):\n    return fetch([1, *parts])\n\n\nasync def unpacked(parts):\n    return fetch([*parts])  # EFF101 [heuristic]\n",
            ),
        ],
        &[],
        &["EFF101"],
    );
}

/// A helper forwarding its parameter to a method whose implementations end in different waits
/// runs one of them whichever the argument selects: the exact report through it names each, as
/// it does for a forwarded call that waits whatever it is passed.
#[test]
fn a_selected_wait_through_overrides_names_each_implementations_call() {
    let p = Project::new("guards_selected_wait_overrides");
    p.write(
        "m.py",
        r#"import socket
import urllib.request


class Base:
    def run(self, url):
        urllib.request.urlopen(url)


class Resolver(Base):
    def run(self, url):
        socket.gethostbyname("example.com")


def forward(obj: Base, url):
    obj.run(url)


async def caller(obj: Base):
    forward(obj, "https://example.com")
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let got: Vec<(u64, &str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![(20, "exact", "socket.gethostbyname, urllib.request.urlopen")]
    );
}

/// A lock a helper also stores through a receiver of no class (`target.lock = ...`): a read of
/// the attribute may then hold that store's value, and holds the lock `__init__` stores on every
/// other path. The `with` still holds the lock.
const OPEN_LOCK: &str = r#"import threading
import urllib.request


class Browser:
    def __init__(self):
        self.lock = threading.Lock()

    def hard_restart(self):
        urllib.request.urlopen("http://example.com")


def heal(browser: Browser):
    with browser.lock:
        browser.hard_restart()  # EFF106
"#;

const OPEN_LOCK_STORE: &str = r#"import threading


def install(target):
    target.lock = threading.Lock()
"#;

#[test]
fn a_lock_also_stored_through_an_untyped_receiver_is_held() {
    check_marks(
        "guards_open_lock",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/app.py", OPEN_LOCK),
            ("pkg/install.py", OPEN_LOCK_STORE),
        ],
        &["--select", "EFF106"],
        &["EFF106"],
    );
}
