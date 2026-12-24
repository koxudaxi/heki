//! Calls through a decorator that runs the function it decorates whenever the call returns: the
//! report on the caller is exact. A decorator that may skip the function, or run it elsewhere,
//! leaves it heuristic (end to end, through the real binary).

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


def with_session(fn):
    def wrapper(url, quiet=False):
        if quiet:
            return fn("session", url)
        value = fn("session", url)
        print(url)
        return [value]

    return wrapper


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


def awaited(fn):
    @functools.wraps(fn)
    async def wrapper(*args, **kwargs):
        task = fn(*args, **kwargs)
        value = await task
        print(value)
        return value

    return wrapper


def passed_on(fn):
    def wrapper(*args):
        print("start")
        return fn(*args)

    return wrapper
"#;

const FOLLOWED: &str = r#"import requests

from app import decorators, shared
from app.decorators import logged, registered, retried, with_session
from app.shared import timed


@logged
def fetch(url):
    return requests.get(url, timeout=5)


@retried(3)
def through_a_factory(url):
    return requests.get(url, timeout=5)


@logged
@retried(times=3)
@registered
def stacked(url):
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

    @property
    @logged
    def status(self):
        return requests.get("https://example.com", timeout=5)


async def handler(url):
    fetch(url)  # exact EFF101
    through_a_factory(url)  # exact EFF101
    stacked(url)  # exact EFF101
    reexported(url)  # exact EFF101
    through_a_module(url)  # exact EFF101
    other_arguments(url)  # exact EFF101
    by_a_static_method(url)  # exact EFF101


async def methods(client: Client, url):
    client.get(url)  # exact EFF101
    Client.ping(url)  # exact EFF101
    client.status  # exact EFF101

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

from app.decorators import awaited, logged, passed_on, registered


@logged
def save(db: Session, key: int):
    db.execute(select(key))


@awaited
async def load(db: AsyncSession, key: int):
    await db.execute(select(key))


@passed_on
async def load_later(db: AsyncSession, key: int):
    await db.execute(select(key))


@registered
@awaited
async def load_registered(db: AsyncSession, key: int):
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
        await load_registered(db, key)  # exact EFF103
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

const RETRIES: &str = r#"import time

import backoff
import requests
import stamina
import tenacity
from django.db import transaction
from opentelemetry import trace
from tenacity import retry, stop_after_attempt

from app.decorators import logged

tracer = trace.get_tracer(__name__)


@retry
def bare(url):
    return requests.get(url, timeout=5)


@tenacity.retry(stop=stop_after_attempt(3), reraise=True)
def called(url):
    return requests.get(url, timeout=5)


@retry(stop=stop_after_attempt(3), retry_error_callback=None)
@logged
def stacked(url):
    return requests.get(url, timeout=5)


@backoff.on_exception(backoff.expo, OSError, max_tries=3, raise_on_giveup=True, factor=2)
def on_exception(url):
    return requests.get(url, timeout=5)


@backoff.on_predicate(backoff.fibo, max_value=13)
def on_predicate(url):
    return requests.get(url, timeout=5)


@stamina.retry(on=OSError, attempts=3)
def by_stamina(url):
    return requests.get(url, timeout=5)


@transaction.atomic
def in_a_transaction(url):
    return requests.get(url, timeout=5)


@transaction.atomic(using="replica")
def on_a_replica(url):
    return requests.get(url, timeout=5)


@tracer.start_as_current_span("fetch")
def in_a_span(url):
    return requests.get(url, timeout=5)


@retry
def nap(seconds):
    time.sleep(seconds)


@retry(retry_error_callback=print)
def swallowed(url):
    return requests.get(url, timeout=5)


@retry(sleep=print)
def own_sleep(url):
    return requests.get(url, timeout=5)


@retry(**OPTIONS)
def unread_options(url):
    return requests.get(url, timeout=5)


@retry(unknown=1)
def unknown_option(url):
    return requests.get(url, timeout=5)


@backoff.on_exception(backoff.expo, OSError, max_tries=3, raise_on_giveup=False)
def given_up(url):
    return requests.get(url, timeout=5)


OPTIONS = {"stop": stop_after_attempt(3)}


async def handler(url):
    bare(url)  # exact EFF101
    called(url)  # exact EFF101
    stacked(url)  # exact EFF101
    on_exception(url)  # exact EFF101
    on_predicate(url)  # exact EFF101
    by_stamina(url)  # exact EFF101
    in_a_transaction(url)  # exact EFF101
    on_a_replica(url)  # exact EFF101
    in_a_span(url)  # exact EFF101


async def by_the_argument():
    nap(5)  # exact EFF101
    nap(0)


async def options(url):
    swallowed(url)  # heuristic EFF101
    own_sleep(url)  # heuristic EFF101
    unread_options(url)  # heuristic EFF101
    unknown_option(url)  # heuristic EFF101
    given_up(url)  # heuristic EFF101
"#;

/// The retry decorators of the libraries heki knows call the function on the caller's thread and
/// raise when they give up, unless an option says otherwise.
#[test]
fn a_library_decorator_is_followed_unless_an_option_changes_it() {
    check(
        "deco_retries",
        "EFF101",
        &[("app/decorators.py", DECORATORS), ("app/views.py", RETRIES)],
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
        "the_function_or_another",
        "def d(fn):\n    def as_given(g):\n        return g\n    if READY:\n        return fn\n    return as_given\n",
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
        "if READY:\n    def d(fn):\n        return fn\nelse:\n    def d(fn):\n        def w(*a):\n            return None\n        return w\n",
    ),
    (
        "a_decorated_decorator",
        "@functools.cache\ndef d(fn):\n    def w(*a):\n        return fn(*a)\n    return w\n",
    ),
    (
        "returning_the_class",
        "class Tools:\n    @classmethod\n    def d(cls, fn):\n        return cls\n\nd = Tools.d\n",
    ),
    (
        "a_class",
        "class d:\n    def __init__(self, fn):\n        self.fn = fn\n    def __call__(self, *a):\n        return self.fn(*a)\n",
    ),
];

#[test]
fn a_decorator_that_may_not_run_the_function_leaves_the_report_heuristic() {
    const HEAD: &str =
        "import functools\n\nfrom app.state import LOCK, POOL, READY, SEEN, SWAPS, ready\n\n\n";
    const STATE: &str = "import threading\nfrom concurrent.futures import ThreadPoolExecutor\n\nLOCK = threading.Lock()\nPOOL = ThreadPoolExecutor()\nSEEN = {}\nSWAPS = []\n\n\ndef ready(*a):\n    return a\n\n\nREADY = ready()\n";
    const TAIL: &str = "\n\n@d\ndef fetch(url):\n    return requests.get(url, timeout=5)\n\n\nasync def handler(url):\n    fetch(url)  # heuristic EFF101\n";
    for (name, decorator) in OPEN {
        let decorators = format!("{HEAD}{decorator}");
        let views = format!("import requests\n\nfrom app.decorators import d\n{TAIL}");
        let files = [
            ("app/state.py", STATE),
            ("app/decorators.py", &decorators),
            ("app/views.py", &views),
        ];
        check(&format!("deco_open_{name}"), "EFF101", &files);
    }
    // The class comes first there, whatever name `classmethod` goes by.
    for (name, alias) in [
        ("assigned", "cm = classmethod"),
        ("imported", "from builtins import classmethod as cm"),
    ] {
        let views = format!(
            "import requests\n\n{alias}\n\n\nclass Tools:\n    @cm\n    def d(cls, fn=None):\n        return cls\n\n\nd = Tools.d\n{TAIL}"
        );
        let files = [("app/views.py", &*views)];
        check(&format!("deco_open_{name}_classmethod"), "EFF101", &files);
    }
}

/// How a decorator is written where it is applied, with the decorators of [`DECORATORS`].
#[test]
fn a_decorator_expression_that_may_apply_another_leaves_the_report_heuristic() {
    const USES: &str = r#"import functools

import requests

from app import decorators, patched
from app.decorators import logged, retried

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


@logged
@functools.cache
def cached(url):
    return requests.get(url, timeout=5)


async def handler(url):
    either(url)  # heuristic EFF101
    called_too_often(url)  # heuristic EFF101
    not_called(url)  # heuristic EFF101
    rebound(url)  # heuristic EFF101
    own_retry(url)  # heuristic EFF101
    cached(url)  # heuristic EFF101
"#;
    const PATCHED: &str = "def traced(fn):\n    return fn\n";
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

/// The function runs on another loop's thread: only the wait in its own body is reported, as
/// before.
#[test]
fn a_decorator_running_a_coroutine_on_a_worker_adds_no_report() {
    const CONCURRENT: &str = r#"import asyncio
import inspect
import time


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


@concurrent
async def request(flow) -> None:
    time.sleep(5)  # exact EFF101


async def handler(flow) -> None:
    await request(flow)
"#;
    check("deco_worker", "EFF101", &[("app/proxy.py", CONCURRENT)]);
}

/// The scope holding a `def` evaluates its decorators: where a class body, a function around it,
/// or a second statement of the module binds the name, another object decorates.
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
}

/// How a library decorator is written: one that takes its options first gives, over the function
/// itself, something that never runs it, and a function handed the state of the retries may
/// change the keywords of the later runs.
#[test]
fn a_library_decorator_is_followed_as_the_library_reads_it() {
    const HEAD: &str = r#"import functools
import time

import backoff
import stamina
from opentelemetry import trace
from tenacity import retry, stop_after_attempt, wait_fixed

tracer = trace.get_tracer(__name__)
OPTIONS = {}


def seen(state):
    state.kwargs["wait"] = 0


"#;
    let forms = [
        ("retry", "exact"),
        ("retry()", "exact"),
        (
            "retry(stop=stop_after_attempt(3), wait=wait_fixed(1) + wait_fixed(2))",
            "exact",
        ),
        ("retry(before=None, before_sleep=None)", "exact"),
        (
            "backoff.on_exception(backoff.expo, OSError, on_success=seen)",
            "exact",
        ),
        ("stamina.retry(on=OSError)", "exact"),
        ("tracer.start_as_current_span(\"nap\")", "exact"),
        ("retry(before=seen)", "heuristic"),
        ("retry(after=seen)", "heuristic"),
        ("retry(before_sleep=seen)", "heuristic"),
        ("retry(stop=seen)", "heuristic"),
        ("retry(wait=lambda state: seen(state))", "heuristic"),
        ("retry(retry=seen)", "heuristic"),
        ("retry(**OPTIONS)", "heuristic"),
        (
            "backoff.on_exception(backoff.expo, OSError, on_backoff=seen)",
            "heuristic",
        ),
        (
            "backoff.on_predicate(backoff.expo, on_backoff=[seen])",
            "heuristic",
        ),
        ("backoff.on_exception", "heuristic"),
        ("backoff.on_predicate", "heuristic"),
        ("stamina.retry", "heuristic"),
        ("functools.wraps", "heuristic"),
        ("tracer.start_as_current_span", "heuristic"),
    ];
    // Another function reads the name `retry` elsewhere: the options of this one still count.
    let elsewhere =
        "class Quiet:\n    retry = print\n\n    @retry\n    def nap(self):\n        pass\n\n\n";
    let hidden = ("retry(retry_error_callback=seen)", "heuristic");
    let shapes = (forms.iter().map(|form| ("", form))).chain([(elsewhere, &hidden)]);
    for (at, (before, (decorator, tier))) in shapes.enumerate() {
        let views = format!(
            "{HEAD}{before}@{decorator}\ndef nap(url, wait):\n    time.sleep(wait)\n\n\nasync def handler(url):\n    nap(url, wait=5)  # {tier} EFF101\n"
        );
        check(
            &format!("deco_form_{at}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
}
