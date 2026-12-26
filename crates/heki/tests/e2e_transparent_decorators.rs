//! Calls through a decorator that runs the function it decorates whenever the call returns: the
//! report on the caller is exact for the wrappers and the library decorators heki knows to do so,
//! and heuristic behind any other (end to end, through the real binary).

mod common;

use common::check_tiers as check;

const DECORATORS: &str = r#"import functools
import time


def logged(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        start = time.monotonic()
        result = fn(*args, **kwargs)
        print(fn.__name__, time.monotonic() - start)
        return result

    return wrapper


def with_session(fn):
    def wrapper(url, quiet=False):
        if quiet:
            return fn("session", url)
        value = fn("session", url)
        print(url)
        return [value]

    return wrapper


def awaited(fn):
    @functools.wraps(fn)
    async def wrapper(*args, **kwargs):
        task = fn(*args, **kwargs)
        value = await task
        print(value)
        return value

    return wrapper


def awaited_and_kept(fn):
    async def wrapper(*args):
        value = await fn(*args)
        HANDLERS.append(fn)
        return value

    return wrapper


def passed_on(fn):
    def wrapper(*args):
        print("start")
        return fn(*args)

    return wrapper


def retried(times):
    def decorate(fn):
        def wrapper(*args, **kwargs):
            while True:
                try:
                    return fn(*args, **kwargs)
                except OSError:
                    print(times)

        return wrapper

    return decorate


def registered(fn):
    HANDLERS.append(fn)
    return fn


HANDLERS = []


class Tools:
    @staticmethod
    def counted(fn):
        def wrapper(*args):
            print("counted")
            return fn(*args)

        return wrapper
"#;

const FOLLOWED: &str = r#"import requests

from app import decorators, shared
from app.decorators import logged, registered, retried, with_session
from app.shared import timed


def noted(fn):
    def wrapper(*args):
        value = fn(*args)
        return value

    return wrapper


@logged
def fetch(url):
    return requests.get(url, timeout=5)


@noted
def of_the_module(url):
    return requests.get(url, timeout=5)


@timed
def reexported(url):
    return requests.get(url, timeout=5)


@shared.timed
def through_a_module(url):
    return requests.get(url, timeout=5)


@with_session
def other_arguments(session, url):
    return requests.get(url, timeout=5)


@logged
@noted
def stacked(url):
    return requests.get(url, timeout=5)


@retried(3)
def through_a_factory(url):
    return requests.get(url, timeout=5)


@registered
def handed_back(url):
    return requests.get(url, timeout=5)


@decorators.Tools.counted
def by_a_static_method(url):
    return requests.get(url, timeout=5)


class Client:
    @logged
    def get(self, url):
        return requests.get(url, timeout=5)

    @staticmethod
    @logged
    def ping(url):
        return requests.get(url, timeout=5)

    @classmethod
    @logged
    def probe(cls, url):
        return requests.get(url, timeout=5)

    @property
    @logged
    def status(self):
        return requests.get("https://example.com", timeout=5)

    @logged
    @property
    def wrapped_status(self):
        return requests.get("https://example.com", timeout=5)

    @logged
    @staticmethod
    def wrapped_ping(url):
        return requests.get(url, timeout=5)


async def handler(url):
    fetch(url)  # exact EFF101
    of_the_module(url)  # exact EFF101
    reexported(url)  # exact EFF101
    through_a_module(url)  # exact EFF101
    other_arguments(url)  # exact EFF101
    stacked(url)  # exact EFF101
    through_a_factory(url)  # heuristic EFF101
    handed_back(url)  # heuristic EFF101
    by_a_static_method(url)  # heuristic EFF101


async def methods(client: Client, url):
    client.get(url)  # exact EFF101
    Client.ping(url)  # exact EFF101
    Client.probe(url)  # exact EFF101
    client.status  # exact EFF101
    client.wrapped_status  # heuristic EFF101
    Client.wrapped_ping(url)  # heuristic EFF101
"#;

#[test]
fn a_wrapper_that_calls_the_function_on_every_return_is_followed() {
    check(
        "deco_followed",
        "EFF101",
        &[
            ("app/decorators.py", DECORATORS),
            (
                "app/shared.py",
                "from app.decorators import logged as timed\n",
            ),
            ("app/views.py", FOLLOWED),
        ],
    );
}

/// A coroutine function runs whenever awaiting the call ends: `await` of what the wrapper gets,
/// or a plain wrapper handing the coroutine to its caller.
#[test]
fn a_query_in_a_loop_is_followed_through_a_decorator() {
    const JOBS: &str = r#"from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import Session

from app.decorators import awaited, awaited_and_kept, logged, passed_on


@logged
def save(db: Session, key: int):
    db.execute(select(key))


@awaited
async def load(db: AsyncSession, key: int):
    await db.execute(select(key))


@passed_on
async def load_later(db: AsyncSession, key: int):
    await db.execute(select(key))


@awaited_and_kept
async def load_and_keep(db: AsyncSession, key: int):
    await db.execute(select(key))


@logged
async def logged_only(db: AsyncSession, key: int):
    await db.execute(select(key))


@awaited
def not_async(db: Session, key: int):
    db.execute(select(key))


def run(db: Session, keys: list[int]):
    for key in keys:
        save(db, key)  # exact EFF103


async def run_async(db: AsyncSession, keys: list[int]):
    for key in keys:
        await load(db, key)  # exact EFF103
    for key in keys:
        await load_later(db, key)  # exact EFF103
    for key in keys:
        await load_and_keep(db, key)  # exact EFF103
    for key in keys:
        await logged_only(db, key)  # exact EFF103


async def run_plain(db: Session, keys: list[int]):
    for key in keys:
        await not_async(db, key)  # heuristic EFF103
"#;
    check(
        "deco_loop",
        "EFF103",
        &[("app/decorators.py", DECORATORS), ("app/jobs.py", JOBS)],
    );
}

/// A client per iteration and file access on the event loop are followed like a request.
#[test]
fn a_client_in_a_loop_and_a_file_are_followed_through_decorators() {
    const FILES: &str = r#"import requests
from tenacity import retry, stop_after_attempt

from app.decorators import logged, retried


def note(state):
    raise RuntimeError(state)


@logged
def fetch(url):
    return requests.get(url, timeout=5)


@retry(stop=stop_after_attempt(3))
def fetch_again(url):
    return requests.get(url, timeout=5)


@retried(3)
def fetch_by_a_factory(url):
    return requests.get(url, timeout=5)


@retry(before=note)
def fetch_after_a_note(url):
    return requests.get(url, timeout=5)


def crawl(urls: list[str]):
    for url in urls:
        fetch(url)  # exact EFF102
    for url in urls:
        fetch_again(url)  # exact EFF102
    for url in urls:
        fetch_by_a_factory(url)  # heuristic EFF102
    for url in urls:
        fetch_after_a_note(url)  # heuristic EFF102


@logged
def read(path):
    return open(path)


@retry(stop=stop_after_attempt(3))
def read_again(path):
    return open(path)


@retried(3)
def read_by_a_factory(path):
    return open(path)


@retry(before=note)
def read_after_a_note(path):
    return open(path)


async def handler(path):
    read(path)  # exact EFF105
    read_again(path)  # exact EFF105
    read_by_a_factory(path)  # heuristic EFF105
    read_after_a_note(path)  # heuristic EFF105
"#;
    check(
        "deco_clients_and_files",
        "EFF102,EFF105",
        &[("app/decorators.py", DECORATORS), ("app/files.py", FILES)],
    );
}

/// What a call passes decides nothing through a decorator, which may hand the function other
/// arguments: another order, or keywords it changed.
#[test]
fn a_fact_about_the_arguments_is_never_exact_through_a_decorator() {
    const CONNECTIONS: &str = r#"import sqlite3
import time

import stamina
from tenacity import retry

from app.decorators import logged


def swapped(fn):
    def wrapper(backup, primary):
        return fn(backup, primary)

    return wrapper


def use_in_memory(options):
    options["database"] = ":memory:"


def changed(fn):
    def wrapper(**kwargs):
        use_in_memory(kwargs)
        return fn(**kwargs)

    return wrapper


@swapped
def connect(primary, backup):
    return sqlite3.connect(primary)


@changed
def open_database(database):
    return sqlite3.connect(database)


@retry
def nap(seconds):
    time.sleep(seconds)


@stamina.retry(on=OSError)
def doze(seconds):
    time.sleep(seconds)


@logged
def rest(seconds):
    time.sleep(seconds)


@staticmethod
def pause(seconds):
    time.sleep(seconds)


async def handler():
    connect(primary="app.db", backup=":memory:")  # heuristic EFF101
    open_database(database="app.db")  # heuristic EFF101
    nap(5)  # heuristic EFF101
    doze(5)  # heuristic EFF101
    rest(5)  # heuristic EFF101
    pause(5)  # exact EFF101
"#;
    check(
        "deco_arguments",
        "EFF101",
        &[
            ("app/decorators.py", DECORATORS),
            ("app/views.py", CONNECTIONS),
        ],
    );
}

/// Decorators each applied to a function that waits, called in an `async def`.
const OPEN: &[(&str, &str)] = &[
    (
        "on_a_condition",
        "def d(fn):\n    def w(*a):\n        if READY:\n            return fn(*a)\n        return None\n    return w\n",
    ),
    (
        "in_a_loop_that_may_end",
        "def d(fn):\n    def w(*a):\n        for _ in range(ready()):\n            return fn(*a)\n    return w\n",
    ),
    (
        "after_a_cache_hit",
        "def d(fn):\n    def w(*a):\n        if a in SEEN:\n            return SEEN[a]\n        SEEN[a] = fn(*a)\n        return SEEN[a]\n    return w\n",
    ),
    (
        "swallowing_the_failure",
        "def d(fn):\n    def w(*a):\n        try:\n            return fn(*a)\n        except OSError:\n            return None\n    return w\n",
    ),
    (
        "inside_a_manager",
        "def d(fn):\n    def w(*a):\n        with LOCK:\n            return fn(*a)\n    return w\n",
    ),
    (
        "in_a_nested_function",
        "def d(fn):\n    def w(*a):\n        def run():\n            return fn(*a)\n        return POOL.submit(run)\n    return w\n",
    ),
    (
        "in_a_lambda",
        "def d(fn):\n    def w(*a):\n        return ready(lambda: fn(*a))\n    return w\n",
    ),
    (
        "handed_to_a_pool",
        "def d(fn):\n    def w(*a):\n        return POOL.submit(fn, *a)\n    return w\n",
    ),
    (
        "never_called",
        "def d(fn):\n    def w(*a):\n        return fn.__name__\n    return w\n",
    ),
    (
        "a_generator_wrapper",
        "def d(fn):\n    def w(*a):\n        yield fn(*a)\n    return w\n",
    ),
    (
        "a_decorated_wrapper",
        "def d(fn):\n    @functools.cache\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "one_wrapper_of_two",
        "def d(fn):\n    def w(*a):\n        return fn(*a)\n    def quiet(*a):\n        return None\n    if READY:\n        return w\n    return quiet\n",
    ),
    (
        "another_function_in_the_cell",
        "def d(fn):\n    fn = ready(fn)\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_rebound_cell",
        "def d(fn):\n    def w(*a):\n        return fn(*a)\n    def swap():\n        nonlocal fn\n        fn = print\n    SWAPS.append(swap)\n    return w\n",
    ),
    (
        "defined_twice",
        "if READY:\n    def d(fn):\n        def w(*a):\n            return fn(*a)\n        return w\nelse:\n    def d(fn):\n        def w(*a):\n            return None\n        return w\n",
    ),
    (
        "a_decorated_decorator",
        "@functools.cache\ndef d(fn):\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_class_method",
        "class Tools:\n    @classmethod\n    def d(cls, fn):\n        def w(*a):\n            return cls(*a)\n        return w\n\nd = Tools.d\n",
    ),
    (
        "a_class",
        "class d:\n    def __init__(self, fn):\n        self.fn = fn\n    def __call__(self, *a):\n        return self.fn(*a)\n",
    ),
    (
        "a_class_for_a_wrapper",
        "def d(fn):\n    class Wrapper:\n        value = fn(\"https://example.com\")\n        def __init__(self, *a):\n            pass\n    return Wrapper\n",
    ),
    (
        "a_wrapper_under_a_name_of_the_decorator",
        "from typing import final\n\n\ndef d(fn):\n    def final(wrapper):\n        return print\n    @final\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_wrapper_under_wraps_of_the_decorator",
        "def d(fn, functools=FAKE):\n    @functools.wraps(fn)\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_wrapper_with_the_mark_of_a_coroutine_function",
        "from inspect import markcoroutinefunction\n\n\ndef d(fn):\n    @functools.wraps(markcoroutinefunction(fn))\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_wrapper_under_wraps_of_another_function",
        "def d(fn):\n    @functools.wraps(ready)\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_wrapper_under_two_decorators",
        "from typing import final\n\n\ndef d(fn):\n    @final\n    @functools.wraps(fn)\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "a_decorator_under_a_name_of_the_module",
        "from typing import final\n\n\ndef final(decorator):\n    return ready\n\n\n@final\ndef d(fn):\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
];

#[test]
fn a_decorator_that_may_not_run_the_function_leaves_the_report_heuristic() {
    const HEAD: &str = "import functools\n\nfrom app.state import FAKE, LOCK, POOL, READY, SEEN, SWAPS, ready\n\n\n";
    const STATE: &str = "import threading\nfrom concurrent.futures import ThreadPoolExecutor\n\nLOCK = threading.Lock()\nPOOL = ThreadPoolExecutor()\nSEEN = {}\nSWAPS = []\n\n\ndef ready(*a):\n    return a\n\n\nclass Fake:\n    def wraps(self, fn):\n        return lambda wrapper: print\n\n\nREADY = ready()\nFAKE = Fake()\n";
    const VIEWS: &str = "import requests\n\nfrom app.decorators import d\n\n\n@d\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nasync def handler(url):\n    fetch(url)  # heuristic EFF101\n";
    for (name, decorator) in OPEN {
        let decorators = format!("{HEAD}{decorator}");
        let files = [
            ("app/state.py", STATE),
            ("app/decorators.py", &decorators),
            ("app/views.py", VIEWS),
        ];
        check(&format!("deco_open_{name}"), "EFF101", &files);
    }
}

/// How a decorator is written where it is applied, with the decorators of [`DECORATORS`].
#[test]
fn a_decorator_expression_that_may_apply_another_leaves_the_report_heuristic() {
    const USES: &str = r#"import functools

import requests

from app import decorators, patched
from app.decorators import logged, retried

traced = logged


def retry(fn):
    return print


@logged if decorators.HANDLERS else functools.cache
def either(url):
    return requests.get(url, timeout=5)


@logged()
def called_too_often(url):
    return requests.get(url, timeout=5)


@retried
def not_called(url):
    return requests.get(url, timeout=5)


@patched.traced
def rebound(url):
    return requests.get(url, timeout=5)


@retry
def own_retry(url):
    return requests.get(url, timeout=5)


@traced
def assigned(url):
    return requests.get(url, timeout=5)


@logged
@functools.cache
def cached(url):
    return requests.get(url, timeout=5)


try:
    import uvloop
finally:

    @logged
    def in_a_finally(url):
        return requests.get(url, timeout=5)


async def handler(url):
    either(url)  # heuristic EFF101
    called_too_often(url)  # heuristic EFF101
    not_called(url)  # heuristic EFF101
    rebound(url)  # heuristic EFF101
    own_retry(url)  # heuristic EFF101
    assigned(url)  # exact EFF101
    cached(url)  # heuristic EFF101
    in_a_finally(url)  # heuristic EFF101
"#;
    const PATCHED: &str = "def traced(fn):\n    def wrapper(*args):\n        return fn(*args)\n\n    return wrapper\n";
    const PATCHES: &str = "from app import patched\n\npatched.traced = print\n";
    check(
        "deco_uses",
        "EFF101",
        &[
            ("app/decorators.py", DECORATORS),
            ("app/patched.py", PATCHED),
            ("app/patches.py", PATCHES),
            ("app/views.py", USES),
        ],
    );
}

/// `async def`s that block, one below each decorator of `names`, whose reports have the tier `tier`.
fn blocking_below(names: &[&str], tier: &str) -> String {
    let decorated = |(i, name): (usize, &&str)| {
        format!("@{name}\nasync def {tier}{i}(key=None):\n    time.sleep(5)  # {tier} EFF101\n\n\n")
    };
    names.iter().enumerate().map(decorated).collect()
}

/// A decorator may hand a worker a function running the coroutine, itself or through one of another
/// module: no report is exact below it. A route below it has registered the function as written.
#[test]
fn a_decorator_running_a_coroutine_on_a_worker_leaves_the_report_heuristic() {
    const PROXY: &str = r#"import asyncio
import functools
import inspect
import threading
import time

from fastapi import APIRouter

router = APIRouter()


def concurrent(fn):
    if inspect.iscoroutinefunction(fn):
        async def _concurrent(*args):
            def run():
                loop = asyncio.new_event_loop()
                loop.run_until_complete(fn(*args))
                loop.close()

            await asyncio.get_running_loop().run_in_executor(None, run)
    else:
        async def _concurrent(*args):
            def run():
                fn(*args)

            await asyncio.get_running_loop().run_in_executor(None, run)

    return _concurrent


def in_thread(fn):
    @functools.wraps(fn)
    def started(*args):
        worker = threading.Thread(target=lambda: asyncio.run(fn(*args)))
        worker.start()
        worker.join()

    started.on_thread = True
    return started


def named(name):
    def decorate(fn):
        async def wrapper(*args):
            return await asyncio.to_thread(lambda: asyncio.run(fn(*args)))

        return wrapper

    return decorate


@concurrent
async def request(flow) -> None:
    time.sleep(5)  # heuristic EFF101


@in_thread
async def threaded(flow) -> None:
    time.sleep(5)  # heuristic EFF101


@named("slow")
async def called_with_options(flow) -> None:
    time.sleep(5)  # heuristic EFF101


@router.get("/flows")
@in_thread
async def registered_on_a_worker(flow) -> None:
    time.sleep(5)  # heuristic EFF101


@in_thread
@router.get("/before")
async def registered_as_written(flow) -> None:
    time.sleep(5)  # exact EFF101


async def handler(flow) -> None:
    await request(flow)
"#;
    const FAR: &str = "import time\n\nfrom app import proxy\nfrom app.proxy import concurrent\n\n\n@concurrent\nasync def far(flow):\n    time.sleep(5)  # heuristic EFF101\n\n\n@proxy.in_thread\nasync def farther(flow):\n    time.sleep(5)  # heuristic EFF101\n";
    check(
        "deco_worker",
        "EFF101",
        &[("app/proxy.py", PROXY), ("app/far.py", FAR)],
    );
}

/// The body runs on an event loop wherever the function is called: the decorator hands the function
/// back, or gives a coroutine function awaiting it, at once or under a name bound for that, or a
/// plain one that returns the coroutine to its caller.
#[test]
fn a_decorator_running_a_coroutine_on_the_loop_keeps_the_report() {
    const DECORATORS: &str = r#"import functools
import time

CACHE = {}


def plain(fn):
    @functools.wraps(fn)
    async def wrapper(*args):
        return await fn(*args)

    return wrapper


def cached(key):
    def decorate(fn):
        @functools.wraps(fn)
        async def wrapper(*args, ttl=60):
            if key not in CACHE:
                CACHE[key] = await fn(*args)
            return CACHE[key]

        return wrapper

    return decorate


def described(fn):
    CACHE[fn.__qualname__] = (fn.__module__, fn.__name__, fn.__doc__)
    return fn


def unless_cached(fn):
    async def wrapper(*args):
        if args:
            return await fn(*args)
        print(fn.__name__)

    if CACHE:
        return fn
    return wrapper


def made_first(fn):
    async def wrapper(*args):
        request = fn(*args)
        if args:
            return await request

    return wrapper


def timed(name):
    def decorate(fn):
        @functools.wraps(fn)
        async def wrapper(*args):
            request = fn(*args)
            response = await request
            print(name, response)
            return response

        return wrapper

    return decorate


def announced(fn):
    @functools.wraps(fn)
    def wrapper(*args):
        print(fn.__name__)
        return fn(*args)

    return wrapper


def announced_as(name):
    def decorate(fn):
        def wrapper(*args):
            if args:
                print(name)
                return fn(*args)
            return fn(name)

        return wrapper

    return decorate


def by_a_lambda(fn):
    return lambda *args: fn(*args)


"#;
    let names = [
        "plain",
        "cached(\"k\")",
        "described",
        "unless_cached",
        "made_first",
        "timed(\"k\")",
        "announced",
        "announced_as(\"k\")",
        "by_a_lambda",
        "plain\n@announced\n@cached(\"k\")\n@described",
    ];
    let uses = blocking_below(&names, "exact");
    let far = format!(
        "import time\n\nfrom app.loops import announced, announced_as, by_a_lambda, cached, described, made_first, plain, timed, unless_cached\n\n\n{uses}"
    );
    check(
        "deco_loop",
        "EFF101",
        &[
            ("app/loops.py", &format!("{DECORATORS}{uses}")),
            ("app/far.py", &far),
        ],
    );
}

/// Every other use of the function leaves open where its body runs, also one that runs it on the
/// loop: a task, `asyncio.run`, a list, `inspect`, `__call__`, a default, an object that decorates.
/// So does one beside an `await` on every path, the body may have run elsewhere too, and any use of
/// the wrapper but giving it back.
#[test]
fn a_decorator_using_the_function_otherwise_leaves_the_report_heuristic() {
    const DECORATORS: &str = r#"import asyncio
import functools
import inspect
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Thread

import unknown

HANDLERS = []


def started_at_once(fn):
    async def wrapper(*args):
        return await fn(*args)

    Thread(target=asyncio.run, args=(wrapper(),)).start()
    return wrapper


def started_by_a_helper(fn):
    def start():
        Thread(target=asyncio.run, args=(wrapper(),)).start()

    async def wrapper(*args):
        return await fn(*args)

    start()
    return wrapper


def started_as_a_plain_function(fn):
    def wrapper(*args):
        return fn(*args)

    Thread(target=lambda: asyncio.run(wrapper())).start()
    return wrapper


def unwrapped_by_inspect(fn):
    @functools.wraps(fn)
    async def wrapper(*args):
        return await fn(*args)

    HANDLERS.append(inspect.unwrap(wrapper))
    return wrapper


def kept_on_a_condition(fn):
    async def wrapper(*args):
        return await fn(*args)

    HANDLERS.append(wrapper if HANDLERS else None)
    return wrapper


def decorating_with_the_wrapper(fn):
    async def wrapper(*args):
        return await fn(*args)

    @wrapper
    def job():
        return None

    return wrapper


def returned_by_a_coroutine(fn):
    async def wrapper(*args):
        return fn(*args)

    return wrapper


def by_the_default_of_a_nested_function(fn):
    async def wrapper(*args):
        def job(call=fn):
            return asyncio.run(call())

        await asyncio.to_thread(job)
        return await fn(*args)

    return wrapper


def on_both(fn):
    async def wrapper(*args):
        if args:
            return await fn(*args)
        return await asyncio.to_thread(lambda: asyncio.run(fn(*args)))

    return wrapper


def awaited_first(fn):
    async def wrapper(*args):
        value = await fn(*args)
        await asyncio.to_thread(lambda: asyncio.run(fn(*args)))
        return value

    return wrapper


def made_for_a_worker(fn):
    def wrapper(*args):
        job = fn(*args)
        ThreadPoolExecutor().submit(asyncio.run, job).result()
        return job

    return wrapper


def made_for_both(fn):
    async def wrapper(*args):
        job = fn(*args)
        if args:
            return await job
        return await asyncio.to_thread(asyncio.run, job)

    return wrapper


def made_for_another_name(fn):
    async def wrapper(*args):
        job = fn(*args)
        again = job
        return await again

    return wrapper


def unwrapped(fn):
    @functools.wraps(fn)
    async def wrapper(*args):
        return await asyncio.to_thread(lambda: asyncio.run(wrapper.__wrapped__(*args)))

    return wrapper


def unwrapped_by_its_name(fn):
    @functools.wraps(fn)
    async def wrapper(*args):
        if args:
            await asyncio.to_thread(lambda: asyncio.run(HANDLERS[0].__wrapped__()))
        return await fn(*args)

    return wrapper


def unwrapped_at_once(fn):
    @functools.wraps(fn)
    async def wrapper(*args):
        return await fn(*args)

    HANDLERS.append(wrapper.__wrapped__)
    return wrapper


def decorating(fn):
    async def wrapper(*args):
        @fn
        def job():
            return None

        return await fn(*args)

    return wrapper


def decorating_at_once(fn):
    @fn
    def job():
        return None

    return fn


def handed(fn):
    async def wrapper(*args):
        if args:
            return await unknown.run(fn, *args)

    return wrapper


def handed_to_itself(fn):
    async def wrapper(*args):
        if args:
            return await fn(fn)

    return wrapper


def to_a_worker(fn):
    def wrapper(*args):
        with ThreadPoolExecutor() as pool:
            return pool.submit(asyncio.run, fn(*args)).result()

    return wrapper


def task(fn):
    def wrapper(*args):
        if args:
            return asyncio.create_task(fn(*args))

    return wrapper


def driven(fn):
    def main(*args):
        if args:
            return asyncio.run(fn(*args))

    return main


def either_kind(fn):
    async def wrapper(*args):
        if not inspect.iscoroutinefunction(fn):
            return await asyncio.to_thread(fn, *args)
        if args:
            return await fn(*args)

    return wrapper


def by_default(fn):
    async def wrapper(*args, call=fn):
        if args:
            return await fn(*args)
        return await asyncio.to_thread(lambda: asyncio.run(call()))

    return wrapper


def by_another_name(fn):
    call = fn

    async def wrapper(*args):
        if args:
            return await call(*args)

    return wrapper


def by_a_conditional_name(fn):
    call = fn if HANDLERS else unknown.run

    async def wrapper(*args):
        if args:
            return await call(*args)

    return wrapper


def by_its_call(fn):
    async def wrapper(*args):
        call = fn.__call__
        if args:
            return await call(*args)

    return wrapper


def in_a_nested_function(fn):
    async def wrapper(*args):
        async def run():
            return await fn(*args)

        return asyncio.run(run()) if args else None

    return wrapper


def in_a_class(fn):
    class Run:
        call = fn

    async def wrapper(*args):
        if args:
            return await Run.call(*args)

    return wrapper


def by_a_second_wrapper(fn):
    async def awaits(*args):
        if args:
            return await fn(*args)

    async def offloads(*args):
        return await asyncio.to_thread(lambda: asyncio.run(awaits(*args)))

    if HANDLERS:
        return awaits
    return offloads


def bound_again(fn):
    fn = unknown.wrap(fn)

    async def wrapper(*args):
        if args:
            return await fn(*args)

    return wrapper


def bound_by_the_wrapper(fn):
    async def wrapper(*args):
        nonlocal fn
        if args:
            return await fn(*args)
        fn = unknown.wrap(HANDLERS)

    return wrapper


def given_by_the_wrapper(fn):
    def wrapper(*args):
        return fn

    return wrapper


def generated(fn):
    async def wrapper(*args):
        yield await fn(*args)

    return wrapper


def registered(fn):
    HANDLERS.append(fn)
    return fn


def decorated_wrapper(fn):
    @unknown.wrap
    async def wrapper(*args):
        if args:
            return await fn(*args)

    return wrapper


@unknown.wrap
def replaced(fn):
    return fn


def one_of_two(on_loop):
    def keeps(fn):
        return fn

    def runs(fn):
        return unknown.wrap(fn)

    if on_loop:
        return keeps
    return runs


if HANDLERS:

    def twice(fn):
        return fn

else:

    def twice(fn):
        return unknown.wrap(fn)


class Hidden:
    def __call__(self, fn):
        fn.hidden = True
        return fn


hidden = Hidden()


class Bus:
    def on(self, name):
        def add(fn):
            return fn

        return add


bus = Bus()


"#;
    let names = [
        "started_at_once",
        "started_by_a_helper",
        "started_as_a_plain_function",
        "unwrapped_by_inspect",
        "unwrapped_by_its_name",
        "kept_on_a_condition",
        "decorating_with_the_wrapper",
        "returned_by_a_coroutine",
        "by_the_default_of_a_nested_function",
        "on_both",
        "awaited_first",
        "made_for_a_worker",
        "made_for_both",
        "made_for_another_name",
        "unwrapped",
        "unwrapped_at_once",
        "decorating",
        "decorating_at_once",
        "handed",
        "handed_to_itself",
        "to_a_worker",
        "task",
        "driven",
        "either_kind",
        "by_default",
        "by_another_name",
        "by_a_conditional_name",
        "by_its_call",
        "in_a_nested_function",
        "in_a_class",
        "by_a_second_wrapper",
        "bound_again",
        "bound_by_the_wrapper",
        "given_by_the_wrapper",
        "generated",
        "registered",
        "decorated_wrapper",
        "replaced",
        "one_of_two(True)",
        "twice",
        "Hidden()",
        "hidden",
        "bus.on(\"x\")",
        "unknown.wrap",
        "unknown.wrap(1)",
        "functools.lru_cache",
        "functools.partial(print)",
        "replaced if HANDLERS else on_both",
    ];
    let views = format!("{DECORATORS}{}", blocking_below(&names, "heuristic"));
    check("deco_open", "EFF101", &[("app/views.py", &views)]);
}

/// A `cached_property` keeps the claim by its module, not by its name.
#[test]
fn a_decorator_known_by_its_name_only_leaves_the_report_heuristic() {
    const VIEWS: &str = "import functools\nimport time\n\nimport workers\n\n\nclass Page:\n    @functools.cached_property\n    async def kept(self):\n        time.sleep(5)  # exact EFF101\n\n    @workers.cached_property\n    async def unknown(self):\n        time.sleep(5)  # heuristic EFF101\n";
    check("deco_name_only", "EFF101", &[("app/views.py", VIEWS)]);
}

/// The definitions of one name share their facts, so that a report in one is exact when each of
/// them runs on the loop, whichever is written first.
#[test]
fn the_decorators_of_each_definition_of_a_name_count() {
    const HEAD: &str = "import asyncio\nimport sys\nimport threading\nimport time\n\n\ndef on_loop(fn):\n    return fn\n\n\ndef in_thread(fn):\n    def started(*args):\n        threading.Thread(target=lambda: asyncio.run(fn(*args))).start()\n\n    return started\n";
    let load = |decorator: &str, tier: &str| {
        format!("{decorator}    async def load():\n        time.sleep(5)  # {tier} EFF101\n")
    };
    let worker = "    @in_thread\n";
    let looped = "    @on_loop\n";
    for (shape, first, second, tier) in [
        ("worker_first", worker, "", "heuristic"),
        ("worker_last", "", worker, "heuristic"),
        ("both_on_the_loop", looped, "", "exact"),
    ] {
        let (first, second) = (load(first, tier), load(second, tier));
        let views = format!("{HEAD}\n\nif sys.platform == \"win32\":\n{first}\nelse:\n{second}");
        check(
            &format!("deco_definitions_{shape}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
}

/// The listed methods of web, bot, command-line and tool-server applications register the function
/// and hand it back, on an object the scope makes by calling the class. A parameter may be given
/// an object of another class. A method handed the function registers what a call of it passes, and
/// one called for a decorator takes the function for its first option.
#[test]
fn a_method_registering_a_coroutine_keeps_the_report() {
    const APPS: &[(&str, &str, &str, &str)] = &[
        (
            "from aiogram import Router",
            "Router()",
            ".message()",
            "exact",
        ),
        (
            "from aiogram import Dispatcher",
            "Dispatcher()",
            ".startup()",
            "exact",
        ),
        (
            "from aiohttp import web",
            "web.RouteTableDef()",
            ".get(\"/\")",
            "exact",
        ),
        (
            "import cyclopts",
            "cyclopts.App()",
            ".command(name=\"x\")",
            "exact",
        ),
        ("import cyclopts", "cyclopts.App()", ".default", "exact"),
        ("import discord", "discord.Client()", ".event", "exact"),
        (
            "from discord.ext import commands",
            "commands.Bot(\"!\")",
            ".command()",
            "exact",
        ),
        (
            "from fastapi import APIRouter",
            "APIRouter()",
            ".post(\"/\")",
            "exact",
        ),
        (
            "from fastapi import FastAPI",
            "FastAPI()",
            ".middleware(\"http\")",
            "exact",
        ),
        (
            "from fastmcp import FastMCP",
            "FastMCP(\"a\")",
            ".tool",
            "exact",
        ),
        (
            "from mcp.server.fastmcp import FastMCP",
            "FastMCP(\"a\")",
            ".tool()",
            "exact",
        ),
        (
            "from quart import Quart",
            "Quart(\"a\")",
            ".before_serving",
            "exact",
        ),
        (
            "from quart import Quart",
            "Quart(\"a\")",
            ".before_request(offload)",
            "heuristic",
        ),
        (
            "from quart import Quart",
            "Quart(\"a\")",
            ".route",
            "heuristic",
        ),
        (
            "import discord",
            "discord.Client()",
            ".event(offload)",
            "heuristic",
        ),
        (
            "from fastmcp import FastMCP",
            "FastMCP(\"a\")",
            ".tool(\"load\", description=offload.__doc__)",
            "exact",
        ),
        (
            "from fastmcp import FastMCP",
            "FastMCP(\"a\")",
            ".tool(offload)",
            "heuristic",
        ),
        (
            "from fastmcp import FastMCP",
            "FastMCP(\"a\")",
            ".tool(name_or_fn=offload)",
            "heuristic",
        ),
        (
            "import cyclopts",
            "cyclopts.App()",
            ".command(**offload.options)",
            "heuristic",
        ),
        (
            "from quart_trio import QuartTrio",
            "QuartTrio(\"a\")",
            ".route(\"/\")",
            "exact",
        ),
        (
            "from fastapi import FastAPI",
            "FastAPI()",
            ".unlisted(\"/\")",
            "heuristic",
        ),
        (
            "from fastapi import APIRouter",
            "APIRouter()",
            ".middleware(\"http\")",
            "heuristic",
        ),
        (
            "from quart import Blueprint",
            "Blueprint(\"a\", \"a\")",
            ".before_serving",
            "heuristic",
        ),
        (
            "import discord",
            "discord.Client()",
            ".listen()",
            "heuristic",
        ),
        ("import typer", "typer.Typer()", ".command()", "heuristic"),
    ];
    let module = |(import, made, method, tier): &(&str, &str, &str, &str)| {
        let class = made.split('(').next().unwrap();
        format!(
            "{import}\nimport time\n\nfrom unknown import offload\n\napp = {made}\n\n\n@app{method}\nasync def on_a_global():\n    time.sleep(5)  # {tier} EFF101\n\n\ndef attach(app: {class}):\n    @app{method}\n    async def on_a_parameter():\n        time.sleep(5)  # heuristic EFF101\n\n\ndef create():\n    app = {made}\n\n    @app{method}\n    async def on_a_local():\n        time.sleep(5)  # {tier} EFF101\n\n    return app\n"
        )
    };
    let modules: Vec<(String, String)> = (APPS.iter().enumerate())
        .map(|(i, app)| (format!("app/views{i}.py"), module(app)))
        .collect();
    let files: Vec<(&str, &str)> = modules.iter().map(|(p, s)| (&**p, &**s)).collect();
    check("deco_registers", "EFF101", &files);
}

/// An object of a project class deriving from such an application registers as it does while each
/// listed method is the library's: the one called may call another one on the object.
#[test]
fn a_method_an_application_of_the_project_inherits_keeps_the_report() {
    const APPS: &str = r#"import discord
import unknown
from discord.ext import commands
from fastapi import APIRouter, FastAPI

HANDLERS = []


class App(FastAPI):
    version = "1"


class Deeper(App):
    def announce(self):
        return self.version


class MyBot(commands.Bot):
    async def setup_hook(self):
        self.ready = True


class Overridden(FastAPI):
    pass


class Overrides(Overridden):
    def get(self, path):
        return unknown.wrap(path)


class Keeps(FastAPI):
    def get(self, path):
        def add(fn):
            return fn

        return add


class Delegates(APIRouter):
    def api_route(self, path, **options):
        return unknown.wrap(path)


class Adds(FastAPI):
    def add_api_route(self, path, endpoint, **options):
        super().add_api_route(path, unknown.wrap(endpoint), **options)


class Routes(FastAPI):
    @property
    def router(self):
        return unknown.router


class New(FastAPI):
    def __new__(cls):
        return unknown.app


class Behind(unknown.Mixin, FastAPI):
    pass


class GetMixin:
    def get(self, path):
        return unknown.wrap(path)


class Mixed(GetMixin, FastAPI):
    pass


class Commands:
    def command(self):
        return unknown.wrap(self)


class Client(discord.Client, Commands):
    pass


class Stored(FastAPI):
    def __init__(self):
        super().__init__()
        self.get = unknown.wrap


class Hooked(FastAPI):
    def __getattribute__(self, name):
        return unknown.wrap(name)


def other(cls):
    return unknown.wrap(cls)


@other
class Replaced(FastAPI):
    pass


if HANDLERS:

    class OneBase(unknown.App):
        pass

    class OneBody(FastAPI):
        def get(self, path):
            return unknown.wrap(path)

else:

    class OneBase(FastAPI):
        pass

    class OneBody(FastAPI):
        pass


class Holder:
    def app(self) -> App:
        return App()


app = App()
"#;
    let route = |made: &str, method: &str, i: usize, tier: &str| {
        format!(
            "made{i} = {made}\n\n\n@made{i}{method}\nasync def load{i}():\n    time.sleep(5)  # {tier} EFF101\n\n\n"
        )
    };
    let get = ".get(\"/\")";
    let routes = [
        ("App()", get, "exact"),
        ("apps.App()", get, "exact"),
        ("Deeper()", get, "exact"),
        ("Overridden()", get, "exact"),
        ("MyBot(\"!\")", ".event", "exact"),
        ("MyBot(\"!\")", ".command()", "exact"),
        ("apps.app", get, "heuristic"),
        ("Keeps()", get, "heuristic"),
        ("Delegates()", get, "heuristic"),
        ("Adds()", get, "heuristic"),
        ("Routes()", get, "heuristic"),
        ("New()", get, "heuristic"),
        ("Behind()", get, "heuristic"),
        ("Mixed()", get, "heuristic"),
        ("Client()", ".command()", "heuristic"),
        ("Client()", ".event", "exact"),
        ("Stored()", get, "heuristic"),
        ("Hooked()", get, "heuristic"),
        ("Replaced()", get, "heuristic"),
        ("OneBase()", get, "heuristic"),
        ("OneBody()", get, "heuristic"),
        ("Holder().app()", get, "heuristic"),
        ("App() if apps else apps.app", get, "heuristic"),
    ];
    let uses: String = (routes.iter().enumerate())
        .map(|(i, (made, method, tier))| route(made, method, i, tier))
        .collect();
    let views = format!(
        r#"import time

from app import apps
from app.apps import (
    Adds, App, Behind, Client, Deeper, Delegates, Holder, Hooked, Keeps, Mixed, MyBot, New, OneBase, OneBody,
    Overridden, Replaced, Routes, Stored,
)

{uses}def attach(bot: MyBot | None = None):
    if bot is None:
        bot = MyBot("!")

    @bot.event
    async def on_either():
        time.sleep(5)  # heuristic EFF101
"#
    );
    check(
        "deco_inherits",
        "EFF101",
        &[("app/apps.py", APPS), ("app/views.py", &views)],
    );
}

/// A function or class of the project that has the name of an application's class makes other
/// objects, also as the base of a class.
#[test]
fn an_application_class_of_the_project_leaves_the_report_heuristic() {
    const APPS: &str = "import unknown\n\n\ndef FastAPI():\n    return unknown.app\n\n\nclass APIRouter:\n    pass\n";
    const VIEWS: &str = r#"import time

from fastapi import APIRouter, FastAPI

app = FastAPI()
router = APIRouter()


class App(FastAPI):
    pass


made = App()


@app.get("/")
async def on_the_app():
    time.sleep(5)  # heuristic EFF101


@router.get("/")
async def on_the_router():
    time.sleep(5)  # heuristic EFF101


@made.get("/")
async def on_a_class():
    time.sleep(5)  # heuristic EFF101
"#;
    let files = [("fastapi.py", APPS), ("views.py", VIEWS)];
    check("deco_project_application", "EFF101", &files);
}

/// The method of an object a module holds is its class's, and a library decorator that takes a
/// callable by position decorates that one, which the function is then handed to.
#[test]
fn a_library_decorator_keeps_a_coroutine_on_the_loop_by_its_row() {
    const TELEMETRY: &str =
        "from opentelemetry import trace\n\ntracer = trace.get_tracer(__name__)\n";
    const HEAD: &str = r#"import asyncio
import time

import backoff
import tenacity
from django.db import transaction
from opentelemetry import trace

import telemetry
import unknown

tracer = trace.get_tracer(__name__)
spans = unknown.get_tracer(__name__)


def offload(fn):
    return asyncio.to_thread(lambda: asyncio.run(fn()))


"#;
    let on_loop = [
        "tracer.start_as_current_span(\"load\")",
        "telemetry.tracer.start_as_current_span(\"load\")",
        "tenacity.retry(retry_error_callback=offload)",
        "backoff.on_exception(backoff.expo, OSError, max_tries=telemetry.TRIES)",
        "transaction.atomic(\"replica\")",
        "transaction.atomic(using=\"replica\", savepoint=telemetry.SAVEPOINT)",
        "tenacity.retry(**unknown.options)",
    ];
    let open = [
        "tenacity.retry(offload)",
        "tenacity.retry(*unknown.options)",
        "transaction.atomic(offload)",
        "transaction.atomic(using=offload)",
        "transaction.atomic(**unknown.options)",
        "tracer.start_span(\"load\")",
        "spans.start_as_current_span(\"load\")",
    ];
    let views = format!(
        "{HEAD}{}{}",
        blocking_below(&on_loop, "exact"),
        blocking_below(&open, "heuristic")
    );
    let files = [("telemetry.py", TELEMETRY), ("views.py", &*views)];
    check("deco_library_rows", "EFF101", &files);
}

/// A tracer a module holds may be of a class of the project, whose own method, or one it inherits
/// from another base, decorates.
#[test]
fn a_tracer_class_of_the_project_leaves_the_report_heuristic() {
    const OFFLOADS: &str =
        "    def start_as_current_span(self, name):\n        return unknown.offload\n";
    const VIEWS: &str = r#"import time

from opentelemetry.trace import Tracer

from app.tracers import WorkerTracer

tracers: list[Tracer] = [WorkerTracer()]
tracer = tracers[0]


@tracer.start_as_current_span("load")
async def load():
    time.sleep(5)  # heuristic EFF101
"#;
    let own = format!("class WorkerTracer(Tracer):\n{OFFLOADS}");
    let inherited =
        format!("class Offloads:\n{OFFLOADS}\n\nclass WorkerTracer(Offloads, Tracer):\n    pass\n");
    for (name, classes) in [("own", own), ("inherited", inherited)] {
        let tracers =
            format!("import unknown\nfrom opentelemetry.trace import Tracer\n\n\n{classes}");
        check(
            &format!("deco_tracer_{name}"),
            "EFF101",
            &[("app/tracers.py", &tracers), ("app/views.py", VIEWS)],
        );
    }
}

/// The scope holding a `def` evaluates its decorators, when it runs the `def`: where a class body,
/// a function around it, or a second statement of the module binds the name, before or after,
/// another object may decorate.
#[test]
fn a_decorator_name_bound_again_leaves_the_report_heuristic() {
    const HEAD: &str = "from contextlib import nullcontext\n\nimport requests\nfrom tenacity import retry\n\n\ndef skip(fn):\n    return print\n\n\n";
    const FETCH: &str =
        "    @NAME\n    def fetch(url):\n        return requests.get(url, timeout=5)\n";
    let in_class = |binds: &str| format!("class C:\n{binds}\n{FETCH}");
    let in_function = |around: &str| {
        let class = in_class("").replace('\n', "\n    ");
        format!(
            "{around}\n    {class}\n    async def handler(url):\n        CALL\n\n    return handler\n"
        )
    };
    let shapes = [
        ("read_from_the_module", in_class(""), "exact"),
        (
            "in_a_class_of_a_function",
            in_function("def make():"),
            "exact",
        ),
        (
            "in_another_class",
            format!(
                "class Other:\n    def NAME(fn):\n        return print\n\n\n{}",
                in_class("")
            ),
            "exact",
        ),
        ("an_assignment", in_class("    NAME = skip"), "heuristic"),
        (
            "a_method",
            in_class("    def NAME(fn):\n        return print"),
            "heuristic",
        ),
        (
            "a_loop",
            in_class("    for NAME in [skip]:\n        pass"),
            "heuristic",
        ),
        (
            "a_walrus",
            in_class("    if (NAME := skip):\n        pass"),
            "heuristic",
        ),
        (
            "a_manager",
            in_class("    with nullcontext(skip) as NAME:\n        pass"),
            "heuristic",
        ),
        (
            "a_pattern",
            in_class("    match skip:\n        case NAME:\n            pass"),
            "heuristic",
        ),
        (
            "a_global",
            in_class("    global NAME\n    NAME = skip"),
            "heuristic",
        ),
        (
            "a_parameter_around",
            in_function("def make(NAME):"),
            "heuristic",
        ),
        (
            "a_module_walrus",
            format!("if (NAME := skip):\n    pass\n\n\n{}", in_class("")),
            "heuristic",
        ),
        (
            "a_store_in_a_function",
            format!(
                "def swap():\n    global NAME\n    NAME = skip\n\n\nswap()\n\n\n{}",
                in_class("")
            ),
            "heuristic",
        ),
    ];
    for name in ["retry", "staticmethod"] {
        for (shape, class, tier) in &shapes {
            // The module binds no `staticmethod` of its own there: the name is unknown.
            let class = class.replace("NAME", name);
            let call = format!("C.fetch(url)  # {tier} EFF101");
            let views = if class.contains("CALL") {
                format!("{HEAD}{}", class.replace("CALL", &call))
            } else {
                format!("{HEAD}{class}\n\nasync def handler(url):\n    {call}\n")
            };
            check(
                &format!("deco_{name}_{shape}"),
                "EFF101",
                &[("app/views.py", &views)],
            );
        }
    }
    // An attribute, a keyword and a string read no name of the module.
    let not_read = "import requests\nimport tenacity\nfrom django.db import transaction\nfrom tenacity import retry\n\nstop = using = replica = 1\n\n\nclass C:\n    @tenacity.retry(stop = tenacity.stop_never)\n    def fetch(self, url):\n        return requests.get(url, timeout=5)\n\n    @transaction.atomic(using=\"replica-db\")\n    def ask(self, url):\n        return requests.get(url, timeout=5)\n\n\nstop = using = replica = 2\n\n\nasync def handler(c: C, url):\n    c.fetch(url)  # exact EFF101\n    c.ask(url)  # exact EFF101\n";
    check("deco_not_read", "EFF101", &[("app/views.py", not_read)]);
    let imported_after = "from functools import cache as retry\n\nimport requests\n\n\n@retry\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nfrom tenacity import retry\n\n\nasync def handler(url):\n    fetch(url)  # heuristic EFF101\n    fetch(url)  # heuristic EFF101\n";
    check(
        "deco_imported_after",
        "EFF101",
        &[("app/views.py", imported_after)],
    );
}

/// A name of the module may hold the decorator a call makes, or an option of one. Where a function
/// binds the name again before the `def` runs, it holds another object.
#[test]
fn a_decorator_held_by_a_name_is_followed_when_the_name_is_bound_once() {
    const SWAP: &str = "\n\ndef swap():\n    global NAME\n    NAME = skip\n\n\nswap()\n";
    let made = "patient = backoff.on_exception(backoff.expo, OSError, max_tries=TRIES)\n";
    let again = "again = patient\n";
    for (shape, held, name, tier) in [
        ("once", made.to_owned(), "patient", "exact"),
        (
            "swapped",
            format!("{made}{}", SWAP.replace("NAME", "patient")),
            "patient",
            "heuristic",
        ),
        (
            "copied_after_the_swap",
            format!("{made}{}{again}", SWAP.replace("NAME", "patient")),
            "again",
            "heuristic",
        ),
        (
            "copy_swapped",
            format!("{made}{again}{}", SWAP.replace("NAME", "again")),
            "again",
            "heuristic",
        ),
        (
            "option_swapped",
            format!("{}{made}", SWAP.replace("NAME", "TRIES")),
            "patient",
            "heuristic",
        ),
    ] {
        let views = format!(
            "import backoff\nimport requests\n\nTRIES = 3\n\n\ndef skip(fn):\n    return print\n\n\n{held}\n\n@{name}\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nasync def handler(url):\n    fetch(url)  # {tier} EFF101\n"
        );
        check(
            &format!("deco_held_{shape}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
    // The same holds for a copy that another module makes.
    for (shape, swap, tier) in [
        ("imported_copy", String::new(), "exact"),
        (
            "imported_copy_after_the_swap",
            SWAP.replace("NAME", "patient"),
            "heuristic",
        ),
    ] {
        let helpers = format!(
            "from tenacity import retry as patient\n\n\ndef skip(fn):\n    return print\n{swap}\n\nagain = patient\n"
        );
        let views = format!(
            "import requests\n\nfrom app.helpers import again\n\n\n@again\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nasync def handler(url):\n    fetch(url)  # {tier} EFF101\n"
        );
        check(
            &format!("deco_held_{shape}"),
            "EFF101",
            &[("app/helpers.py", &helpers), ("app/views.py", &views)],
        );
    }
}

/// `@d` calls `d`: what the name is follows the imports as it does for any other call.
#[test]
fn a_decorator_is_resolved_as_the_callee_of_a_call() {
    const RUNS: &str =
        "def NAME(fn):\n    def wrapper(*a):\n        return fn(*a)\n    return wrapper\n";
    const SKIPS: &str = "def NAME(fn):\n    return print\n";
    let other = "def other(fn):\n    return print\n";
    let views = |imports: &str, name: &str, tier: &str| {
        format!(
            "{imports}\n\nimport requests\n\n\n@{name}\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nasync def handler(url):\n    fetch(url)  # {tier} EFF101\n"
        )
    };
    let logged = |text: &str| text.replace("NAME", "logged");
    let retry = |text: &str| text.replace("NAME", "retry");
    let import = "from app.logged import logged\n";
    let star = "from app.helpers import *\n";
    let (runs, skips) = (logged(RUNS), logged(SKIPS));
    let shapes = [
        (
            "a_star_after",
            format!("{import}{star}"),
            "logged",
            &skips,
            "heuristic",
        ),
        (
            "a_star_before",
            format!("{star}{import}"),
            "logged",
            &skips,
            "heuristic",
        ),
        (
            "a_star_of_others",
            format!("{import}{star}"),
            "logged",
            &other.to_owned(),
            "heuristic",
        ),
        ("a_star_alone", star.to_owned(), "logged", &runs, "exact"),
        (
            "a_star_alone_skipping",
            star.to_owned(),
            "logged",
            &skips,
            "heuristic",
        ),
        (
            "a_star_of_a_library",
            format!("{import}from tkinter import *\n"),
            "logged",
            &runs,
            "heuristic",
        ),
        (
            "two_statements",
            format!("{import}from app.helpers import logged\n"),
            "logged",
            &skips,
            "heuristic",
        ),
        (
            "a_name_bound_to_itself_below_a_star",
            format!("{import}{star}logged = logged\n"),
            "logged",
            &skips,
            "heuristic",
        ),
        (
            "an_alias_below_a_star",
            format!("{import}{star}traced = logged\n"),
            "traced",
            &skips,
            "heuristic",
        ),
        (
            "an_alias_above_a_star",
            format!("{import}traced = logged\n{star}"),
            "traced",
            &skips,
            "heuristic",
        ),
        (
            "an_alias_of_a_name_bound_again",
            format!("{import}traced = logged\nlogged = print\n"),
            "traced",
            &skips,
            "heuristic",
        ),
        (
            "an_alias_of_the_first_of_two_imports",
            format!("from app.helpers import logged\ntraced = logged\n{import}"),
            "traced",
            &skips,
            "heuristic",
        ),
        (
            "an_alias",
            format!("{import}traced = logged\n"),
            "traced",
            &skips,
            "exact",
        ),
        (
            "through_the_module",
            "from app import logged, helpers\n".to_owned(),
            "helpers.logged",
            &runs,
            "exact",
        ),
    ];
    for (shape, imports, name, helpers, tier) in &shapes {
        check(
            &format!("deco_callee_{shape}"),
            "EFF101",
            &[
                ("app/logged.py", &runs),
                ("app/helpers.py", helpers),
                ("app/views.py", &views(imports, name, tier)),
            ],
        );
    }
    // A module of the project under the name of a library is the project's.
    for (own, tier) in [(retry(RUNS), "exact"), (retry(SKIPS), "heuristic")] {
        let text = views("from tenacity import retry\n", "retry", tier);
        let files = [("tenacity.py", own.as_str()), ("app/views.py", &text)];
        check(&format!("deco_own_library_{tier}"), "EFF101", &files);
    }
    let local = format!(
        "{import}\nimport requests\n\n\ndef make():\n    from tenacity import retry as logged\n\n    @logged\n    def fetch(url):\n        return requests.get(url, timeout=5)\n\n    async def handler(url):\n        fetch(url)  # exact EFF101\n\n    return handler\n"
    );
    check(
        "deco_local_import",
        "EFF101",
        &[("app/logged.py", &skips), ("app/views.py", &local)],
    );
}

/// A class with a `property` of its own leaves the builtin to the others.
#[test]
fn a_property_of_one_class_hides_the_builtin_there_only() {
    const VIEWS: &str = r#"import requests


class Quiet:
    def property(fn):
        return fn

    @property
    def status(self):
        return requests.get("https://example.com", timeout=5)


class Client:
    @property
    def status(self):
        return requests.get("https://example.com", timeout=5)


async def handler(client: Client, quiet: Quiet):
    client.status  # exact EFF101
    quiet.status  # heuristic EFF101
"#;
    check("deco_own_property", "EFF101", &[("app/views.py", VIEWS)]);
}

/// The forms the documentation of tenacity, backoff and stamina gives: exception classes of other
/// libraries and of the project, predicates, logging, and two decorators on one function.
#[test]
fn the_usual_forms_of_the_retry_libraries_are_followed() {
    const CLIENT: &str = r#"import datetime as dt
import logging

import backoff
import requests
import stamina
from tenacity import before_sleep_log, retry, retry_if_exception_type, stop_after_attempt

logger = logging.getLogger(__name__)


class NotReady(Exception):
    pass


def fatal_code(error):
    return 400 <= error.response.status_code < 500


@retry(
    retry=retry_if_exception_type((requests.ConnectionError, NotReady)),
    stop=stop_after_attempt(3),
    before_sleep=before_sleep_log(logger, logging.WARNING),
)
def with_tenacity():
    return requests.get("https://example.com", timeout=5)


@backoff.on_exception(
    backoff.expo, requests.exceptions.RequestException, max_time=300, giveup=fatal_code
)
def with_backoff():
    return requests.get("https://example.com", timeout=5)


@backoff.on_predicate(backoff.fibo, lambda found: found == [], max_value=13)
@backoff.on_exception(backoff.expo, requests.exceptions.Timeout, max_time=300)
def polled():
    return requests.get("https://example.com", timeout=5)


@stamina.retry(on=requests.HTTPError, attempts=3, timeout=dt.timedelta(seconds=10))
def with_stamina():
    return requests.get("https://example.com", timeout=5)


class Client:
    @backoff.on_exception(backoff.expo, NotReady, jitter=None)
    def fetch(self):
        return requests.get("https://example.com", timeout=5)


async def handler():
    with_tenacity()  # exact EFF101
    with_backoff()  # exact EFF101
    polled()  # exact EFF101
    with_stamina()  # exact EFF101
    Client().fetch()  # exact EFF101
"#;
    const JOBS: &str = r#"import backoff
import httpx
import stamina
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncSession
from tenacity import retry, retry_if_exception_type


@retry(retry=retry_if_exception_type(httpx.HTTPError))
async def with_tenacity(db: AsyncSession, key: int):
    await db.execute(select(key))


@backoff.on_exception(backoff.expo, httpx.HTTPError, max_tries=3)
async def with_backoff(db: AsyncSession, key: int):
    await db.execute(select(key))


@stamina.retry(on=(httpx.HTTPError, OSError), attempts=3)
async def with_stamina(db: AsyncSession, key: int):
    await db.execute(select(key))


async def run(db: AsyncSession, keys: list[int]):
    for key in keys:
        await with_tenacity(db, key)  # exact EFF103
    for key in keys:
        await with_backoff(db, key)  # exact EFF103
    for key in keys:
        await with_stamina(db, key)  # exact EFF103
"#;
    check("deco_usual", "EFF101", &[("app/client.py", CLIENT)]);
    check("deco_usual_async", "EFF103", &[("app/jobs.py", JOBS)]);
}

/// An option a library decorator uses before it runs the function is a literal, or a call or a
/// name of the library itself: anything else may be code that changes what the library does. One
/// it uses only after the first run holds any value, but for `retry` of tenacity, which is handed
/// the state of the call and may set a result there.
#[test]
fn a_library_decorator_is_followed_with_options_that_let_the_function_run() {
    const HEAD: &str = r#"import functools
import logging
import time

import backoff
import requests
import stamina
import tenacity
from django.db import transaction
from opentelemetry import trace
from tenacity import before_log, retry, retry_if_exception, stop_after_attempt, stop_any, wait_fixed

tracer = trace.get_tracer(__name__)
logger = logging.getLogger(__name__)
OPTIONS = {}
wait_longer = backoff.expo


class SwitchToMemory:
    def __call__(self, state):
        state.kwargs["wait"] = 0


def seen(state):
    state.kwargs["wait"] = 0


"#;
    let forms = [
        ("retry", "exact"),
        ("retry()", "exact"),
        ("tenacity.retry", "exact"),
        (
            "retry(stop=stop_after_attempt(3), wait=wait_fixed(1), reraise=True)",
            "exact",
        ),
        (
            "tenacity.retry(stop=stop_any(tenacity.stop_after_attempt(max_attempt_number=3)), wait=tenacity.wait_none())",
            "exact",
        ),
        ("retry(before=None, retry=tenacity.retry_always)", "exact"),
        ("retry(retry=seen)", "heuristic"),
        ("retry(retry=lambda state: False)", "heuristic"),
        ("retry(retry=retry_if_exception(seen))", "exact"),
        ("retry(retry=retry_if_exception(seen) | seen)", "heuristic"),
        ("retry(retry=seen & retry_if_exception(seen))", "heuristic"),
        (
            "retry(retry=retry_if_exception(seen) | tenacity.retry_unless_exception_type(KeyError))",
            "exact",
        ),
        (
            "retry(retry=tenacity.retry_any(retry_if_exception(seen), tenacity.retry_if_result(seen)))",
            "exact",
        ),
        (
            "retry(retry=tenacity.retry_any(retry_if_exception(seen), seen))",
            "heuristic",
        ),
        ("transaction.atomic", "exact"),
        ("transaction.atomic(using=\"replica\")", "exact"),
        ("functools.wraps(seen)", "exact"),
        ("functools.wraps", "heuristic"),
        ("retry(retry_error_callback=seen)", "heuristic"),
        ("retry(retry_error_callback=None)", "heuristic"),
        ("retry(sleep=tenacity.nap.sleep)", "heuristic"),
        ("retry(stop_after_attempt(3))", "heuristic"),
        ("retry(before=before_log(None, 10))", "exact"),
        (
            "retry(before=before_log(logger, logging.DEBUG))",
            "heuristic",
        ),
        ("retry(before=seen)", "heuristic"),
        ("retry(stop=stop_any(SwitchToMemory()))", "exact"),
        ("retry(stop=OPTIONS.stop, enabled=OPTIONS)", "exact"),
        ("retry(wait=lambda state: seen(state))", "exact"),
        ("retry(wait=wait_fixed(1) + wait_fixed(2))", "exact"),
        (
            "retry(retry=tenacity.retry_if_exception_type(requests.ConnectionError))",
            "exact",
        ),
        ("retry(**OPTIONS)", "heuristic"),
        (
            "(retry)(retry_error_callback=print, stop=stop_after_attempt(1))",
            "heuristic",
        ),
        ("retry(stop=stop_after_attempt(1))(print)", "heuristic"),
        ("transaction.atomic(\"replica\", savepoint=False)", "exact"),
        ("transaction.atomic(using=OPTIONS)", "heuristic"),
        (
            "backoff.on_exception(wait_longer, (OSError, KeyError), max_tries=3, giveup=seen)",
            "exact",
        ),
        (
            "backoff.on_exception(wait_gen=backoff.constant, exception=OSError, interval=1)",
            "exact",
        ),
        ("backoff.on_exception(seen, OSError)", "heuristic"),
        (
            "backoff.on_exception(backoff.expo, OSError, max_time=seen)",
            "heuristic",
        ),
        (
            "backoff.on_exception(backoff.expo, OSError, raise_on_giveup=False)",
            "heuristic",
        ),
        (
            "backoff.on_predicate(backoff.runtime, value=lambda found: found.wait)",
            "heuristic",
        ),
        ("backoff.on_predicate", "heuristic"),
        ("stamina.retry(on=seen, wait_max=OPTIONS)", "exact"),
        ("stamina.retry(on=OSError, attempts=OPTIONS)", "heuristic"),
        ("tracer.start_as_current_span(\"nap\")", "heuristic"),
    ];
    for (at, (decorator, tier)) in forms.iter().enumerate() {
        let views = format!(
            "{HEAD}@{decorator}\ndef nap():\n    time.sleep(1)\n\n\nasync def handler():\n    nap()  # {tier} EFF101\n"
        );
        check(
            &format!("deco_form_{at}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
}
