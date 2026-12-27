//! A call of a function a caller hands over, end to end through the real binary: a helper that
//! calls its parameter, directly, in a nested function it calls, through a choice of parameters,
//! or by handing it on (by name, through an import's attribute, or to a method of its own
//! receiver), runs the function the call binds there (EFF101, effect boundaries), and so does a
//! helper calling a member of the module it is handed (`c.name(f)`); an effect boundary judges
//! the parameter's call once every followed call binds it to known functions, or to modules and
//! tuples whose member or item is among those the helper calls.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = r#"class Field:
    def __init__(self) -> None:
        self.required = False


class Marker:
    def mark(self, field: Field) -> None:
        field.required = True
"#;

const HELPERS: &str = r#"from collections.abc import Callable

from pkg.model import Field

REGISTRY = []


def each(fields: list[Field], visit: Callable[[Field], None]) -> None:
    for field in fields:
        visit(field)


async def each_async(fields: list[Field], visit) -> None:
    for field in fields:
        await visit(field)


def run_all(fields: list[Field], visit) -> None:
    each(fields, visit)


def nested(fields: list[Field], fn) -> None:
    def one(field: Field) -> None:
        fn(field)

    for field in fields:
        one(field)


def mapped(fields: list[Field], fn) -> None:
    def one(field: Field) -> None:
        fn(field)

    list(map(one, fields))


def deep(fields: list[Field], fn) -> None:
    def middle() -> None:
        def inner(field: Field) -> None:
            fn(field)

        for field in fields:
            inner(field)

    middle()


def chosen(fields: list[Field], key, node_of=None) -> None:
    fn = key if node_of is None else node_of
    for field in fields:
        fn(field)


def keep(fn):
    def one(field: Field) -> None:
        fn(field)

    return one


def stores(fn) -> None:
    REGISTRY.append(fn)


def rebinds(fields: list[Field], visit) -> None:
    visit = REGISTRY[0]
    visit(fields[0])


def later(fn):
    yield fn()


def generated(fields: list[Field], fn) -> None:
    later(fn)


def drain(fn) -> None:
    for _ in fn():
        pass


def start(fn):
    return fn()


def mark(field: Field, *, deep: bool = False) -> None:
    field.required = True


def marks(field: Field):
    field.required = True
    yield field


async def mark_async(field: Field) -> None:
    field.required = True


def keyword_only(fields: list[Field], *, visit) -> None:
    each(fields, visit)


def past_positions(fields: list[Field], fn) -> None:
    keyword_only(fields, fn)


def twice(fields: list[Field], fn) -> None:
    each(fields, fn, visit=fn)
"#;

const PASSES: &str = r#"from functools import partial

from pkg.helpers import (
    chosen, deep, drain, each, each_async, generated, keep, mapped, mark, mark_async, marks,
    nested, past_positions, rebinds, run_all, start, stores, twice,
)
from pkg.model import Field, Marker


def run_name(fields: list[Field]) -> None:
    each(fields, mark)


def run_partial(fields: list[Field]) -> None:
    each(fields, partial(mark, deep=True))


def run_bound(fields: list[Field], marker: Marker) -> None:
    each(fields, marker.mark)


def run_hand_on(fields: list[Field]) -> None:
    run_all(fields, mark)


def run_nested(fields: list[Field]) -> None:
    nested(fields, mark)


def run_mapped(fields: list[Field]) -> None:
    mapped(fields, mark)


def run_deep(fields: list[Field]) -> None:
    deep(fields, mark)


def run_choice(fields: list[Field]) -> None:
    chosen(fields, mark)


async def run_awaited(fields: list[Field]) -> None:
    await each_async(fields, mark_async)


def run_own(fields: list[Field], visit) -> None:
    each(fields, visit)


def run_unpacked(fields: list[Field], fns: list) -> None:
    each(fields, *fns)


def run_escaping(fields: list[Field]) -> None:
    keep(mark)(fields[0])


def run_rebound(fields: list[Field]) -> None:
    rebinds(fields, mark)


def run_stored(fields: list[Field]) -> None:
    stores(mark)


def run_generator(fields: list[Field]) -> None:
    generated(fields, mark)


def run_drained(fields: list[Field]) -> None:
    drain(partial(marks, fields[0]))


async def run_started(fields: list[Field]) -> None:
    await start(partial(mark_async, fields[0]))


def run_past_positions(fields: list[Field]) -> None:
    past_positions(fields, mark)


def run_twice(fields: list[Field]) -> None:
    twice(fields, mark)
"#;

const BLOCKING: &str = r#"import asyncio

import requests


def fetch() -> int:
    return requests.get("https://example.com").status_code


def fetch_url(url: str) -> int:
    return requests.get(url).status_code


def maybe(fn, enabled: bool):
    if enabled:
        return fn()
    return None


def lazy(fn, urls):
    def one(url):
        return fn(url)

    return map(one, urls)


def retry(fn, times: int = 3):
    for _ in range(times):
        try:
            return fn()
        except OSError:
            continue
    raise RuntimeError


def call(fn):
    return fn()


def register(fn) -> None:
    fn.registered = True


async def through_retry() -> int:
    return retry(fetch)


async def through_call() -> int:
    return call(fetch)


async def through_lambda() -> int:
    return call(lambda: fetch())


async def through_register() -> None:
    register(fetch)


async def through_maybe(enabled: bool) -> None:
    maybe(fetch, enabled)


async def through_lazy(urls: list[str]) -> list[int]:
    return list(lazy(fetch_url, urls))


async def through_thread() -> int:
    return await asyncio.to_thread(call, fetch)


async def through_executor() -> int:
    loop = asyncio.get_running_loop()
    return await loop.run_in_executor(None, call, fetch)
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF101", "EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-field-writes"
scopes = ["pkg.passes.run_*"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/helpers.py", HELPERS)
    .write("pkg/passes.py", PASSES)
    .write("pkg/blocking.py", BLOCKING);
    p
}

/// `(rule, function, what)` of every report, sorted: a boundary's write or unresolved call, or
/// the function an `EFF101` report's caller runs, with the report's certainty.
fn found(p: &Project) -> Vec<(String, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "pkg"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let what = if message.contains("cannot resolve") {
                let called = message.split('`').nth(3).unwrap_or_default();
                format!("unresolved {called}")
            } else if message.contains("writes `Field.required`") {
                "write".to_owned()
            } else {
                let hop = d["related"][0]["message"].as_str().unwrap();
                let ran = hop.split('`').nth(3).unwrap_or_default();
                format!("{ran}, {}", d["certainty"].as_str().unwrap())
            };
            let rule = d["rule_code"].as_str().unwrap().to_owned();
            (rule, d["qualname"].as_str().unwrap().to_owned(), what)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_function_handed_to_a_helper_that_calls_it_runs_there() {
    let p = project("handed_callables");
    let r = |rule: &str, q: &str, what: &str| (rule.to_owned(), q.to_owned(), what.to_owned());
    let unresolved = |q: &str, called: &str| r("EFF201", q, &format!("unresolved {called}"));
    // Whether and on which paths a helper calls its parameter is the helper's: `call` and
    // `retry` return only once their call of it has returned, `maybe` calls it on one branch, and
    // what `lazy` runs is called in a nested function.
    let expected = vec![
        r("EFF101", "through_call", "pkg.blocking.fetch, exact"),
        r(
            "EFF101",
            "through_lambda",
            "pkg.blocking.through_lambda.<locals>.<lambda>, exact",
        ),
        r(
            "EFF101",
            "through_lazy",
            "pkg.blocking.fetch_url, heuristic",
        ),
        r("EFF101", "through_maybe", "pkg.blocking.fetch, heuristic"),
        r("EFF101", "through_retry", "pkg.blocking.fetch, exact"),
        r("EFF201", "run_awaited", "write"),
        r("EFF201", "run_bound", "write"),
        r("EFF201", "run_choice", "write"),
        r("EFF201", "run_deep", "write"),
        // A generator function's body runs where what it returns is iterated, and a coroutine's
        // where it is awaited: the helper calling them runs neither, so the call stays unresolved.
        unresolved("run_drained", "fn"),
        // The nested function runs away from the function binding its cell: nothing binds it.
        unresolved("run_escaping", "fn"),
        r("EFF201", "run_hand_on", "write"),
        r("EFF201", "run_mapped", "write"),
        r("EFF201", "run_name", "write"),
        r("EFF201", "run_nested", "write"),
        // The scope's own parameter: its callers are outside the reach.
        unresolved("run_own", "visit"),
        r("EFF201", "run_partial", "write"),
        // The helper hands its parameter on by a position, which binds no keyword-only
        // parameter: the call raises `TypeError`, so `mark` is handed to nothing, and the
        // parameter the helper's callee calls is bound by no call heki follows.
        unresolved("run_past_positions", "visit"),
        // The parameter is rebound before the call: what the call passes is not called.
        unresolved("run_rebound", "visit"),
        unresolved("run_started", "fn"),
        // The helper hands its parameter on by a position and by a keyword binding one
        // parameter: the call raises `TypeError`, as for `run_past_positions`.
        unresolved("run_twice", "visit"),
        // `*` unpacking hides which value binds the parameter.
        unresolved("run_unpacked", "visit"),
        // Nothing for `run_stored` (the helper keeps the function), `run_generator` (a
        // generator's body does not run at the call handing it the function),
        // `through_register` (the helper does not call its parameter), or `through_thread` and
        // `through_executor` (the helper runs on a worker thread, and so does what it calls).
    ];
    assert_eq!(found(&p), expected);
}

/// The helpers of [`HELPERS`] and their callers in another module, with the helper changed in
/// place: the callers' reports follow what the helper does with its parameter.
#[test]
fn a_helper_that_stops_calling_its_parameter_runs_nothing_it_is_handed() {
    let p = project("handed_callables_stops");
    p.write(
        "pkg/helpers.py",
        &HELPERS.replace(
            "    for field in fields:\n        visit(field)\n\n\nasync",
            "    REGISTRY.append(visit)\n\n\nasync",
        ),
    );
    let calls_each = |(_, q, _): &(String, String, String)| {
        [
            "run_name",
            "run_partial",
            "run_bound",
            "run_hand_on",
            "run_own",
            "run_unpacked",
        ]
        .contains(&q.as_str())
    };
    assert_eq!(found(&p).iter().filter(|f| calls_each(f)).count(), 0);
}

const CORE: &str = r#"from pkg.model import Field


def name(field: Field) -> None:
    field.required = True


async def name_async(field: Field) -> None:
    field.required = True


class Name:
    def __init__(self, field: Field) -> None:
        field.required = True
"#;

const SLOW: &str = r#"import time


def name(field) -> None:
    time.sleep(1)
"#;

/// Functions a decorator re-exported through the project runs on a worker thread.
const OFFLOADED: &str = r#"import time

from pkg.compat import sync_to_async


@sync_to_async
def name(field) -> None:
    time.sleep(1)


@sync_to_async
def each(fields, fn) -> None:
    for field in fields:
        fn(field)


@sync_to_async
def apply_members(c, fields) -> None:
    for f in fields:
        c.name(f)
"#;

const MEMBERS: &str = r#"from pkg import helpers, offloaded
from pkg.compat import sync_to_async
from pkg.model import Field

REGISTRY = []


def apply(c, fields: list[Field]):
    return [c.name(f) for f in fields]


def apply_loop(c, fields: list[Field]) -> None:
    for f in fields:
        c.name(f)


async def apply_async(c, fields: list[Field]) -> None:
    for f in fields:
        await c.name_async(f)


def hand_on(c, fields: list[Field]) -> None:
    apply_loop(c, fields)


def construct(c, fields: list[Field]) -> None:
    c.Name(fields[0])


def rebinds(c, fields: list[Field]) -> None:
    c = REGISTRY[0]
    c.name(fields[0])


def keep(c):
    def one(field: Field) -> None:
        c.name(field)

    return one


def load_core():
    from pkg import core

    return core


def via_import(fields: list[Field], visit) -> None:
    helpers.each(fields, visit)


async def via_offloaded_import(fields: list[Field], visit) -> None:
    await offloaded.each(fields, visit)


async def hand_module_offloaded(c, fields: list[Field]) -> None:
    await offloaded.apply_members(c, fields)


class Walker:
    def each(self, fields: list[Field], fn) -> None:
        for field in fields:
            fn(field)

    @staticmethod
    def each_static(fields: list[Field], fn) -> None:
        for field in fields:
            fn(field)

    def run_own(self, fields: list[Field], fn) -> None:
        self.each(fields, fn)

    def run_static(self, fields: list[Field], fn) -> None:
        self.each_static(fields, fn)

    @sync_to_async
    def each_offloaded(self, fields: list[Field], fn) -> None:
        for field in fields:
            fn(field)

    async def run_offloaded(self, fields: list[Field], fn) -> None:
        await self.each_offloaded(fields, fn)


class Fields(list):
    def ordered(self, fn) -> None:
        self.sort(key=fn)
"#;

const USES: &str = r#"from pkg import core, offloaded, slow
from pkg.helpers import mark
from pkg.members import (
    Fields, Walker, apply, apply_async, apply_loop, construct, hand_module_offloaded, hand_on, keep,
    load_core, rebinds, via_import, via_offloaded_import,
)
from pkg.model import Field
from pkg.slow import name as wait


def run_module(fields: list[Field]) -> None:
    apply_loop(core, fields)


def run_comprehension(fields: list[Field]) -> None:
    apply(core, fields)


def run_loaded(fields: list[Field]) -> None:
    c = load_core()
    apply_loop(c, fields)


def run_hand_on(fields: list[Field]) -> None:
    hand_on(core, fields)


async def run_awaited(fields: list[Field]) -> None:
    await apply_async(core, fields)


def run_import_attribute(fields: list[Field]) -> None:
    via_import(fields, mark)


def run_method(fields: list[Field]) -> None:
    Walker().run_own(fields, mark)


def run_static_method(fields: list[Field]) -> None:
    Walker().run_static(fields, mark)


def run_library_method(fields: list[Field]) -> None:
    Fields(fields).ordered(mark)


def run_own(fields: list[Field], c) -> None:
    apply_loop(c, fields)


def run_unpacked(fields: list[Field], mods: list) -> None:
    apply_loop(*mods)


def run_class(fields: list[Field]) -> None:
    construct(core, fields)


def run_rebound(fields: list[Field]) -> None:
    rebinds(core, fields)


def run_escaping(fields: list[Field]) -> None:
    keep(core)(fields[0])


async def use_slow(fields: list[Field]) -> None:
    apply_loop(slow, fields)


async def use_offloaded_member(fields: list[Field]) -> None:
    apply_loop(offloaded, fields)


async def use_offloaded_module_helper(fields: list[Field]) -> None:
    await hand_module_offloaded(slow, fields)


async def use_offloaded_method(fields: list[Field]) -> None:
    await Walker().run_offloaded(fields, wait)


async def use_offloaded_import(fields: list[Field]) -> None:
    await via_offloaded_import(fields, wait)
"#;

/// A helper calling a member of the module it is handed (`c.name(f)`), and a callable handed on
/// through an import's attribute or a method of the caller's receiver, each also to a function
/// an offloading decorator runs on a worker.
fn members_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF101", "EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-field-writes"
scopes = ["pkg.uses.run_*"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/helpers.py", HELPERS)
    .write("pkg/core.py", CORE)
    .write("pkg/slow.py", SLOW)
    .write("pkg/compat.py", "from asgiref.sync import sync_to_async\n")
    .write("pkg/offloaded.py", OFFLOADED)
    .write("pkg/members.py", MEMBERS)
    .write("pkg/uses.py", USES);
    p
}

#[test]
fn a_module_handed_to_a_helper_runs_the_functions_the_helper_calls_of_it() {
    let p = members_project("handed_modules");
    let r = |rule: &str, q: &str, what: &str| (rule.to_owned(), q.to_owned(), what.to_owned());
    let unresolved = |q: &str, called: &str| r("EFF201", q, &format!("unresolved {called}"));
    let expected = vec![
        r("EFF101", "use_slow", "pkg.slow.name, heuristic"),
        r("EFF201", "run_awaited", "write"),
        // A class of the module constructs an object there, which is not modeled.
        unresolved("run_class", "Name"),
        r("EFF201", "run_comprehension", "write"),
        // The nested function runs away from the function binding its cell: nothing binds it.
        unresolved("run_escaping", "name"),
        r("EFF201", "run_hand_on", "write"),
        r("EFF201", "run_import_attribute", "write"),
        // Every return of the function gives the module.
        // The library method calls the function it is handed once per item, through a
        // parameter heki binds to nothing: a call the boundary cannot judge.
        unresolved("run_library_method", "fn"),
        r("EFF201", "run_loaded", "write"),
        r("EFF201", "run_method", "write"),
        r("EFF201", "run_module", "write"),
        // The scope's own parameter: its callers are outside the reach.
        unresolved("run_own", "name"),
        // The parameter is rebound before the call: what the call passes is not called.
        unresolved("run_rebound", "name"),
        r("EFF201", "run_static_method", "write"),
        // `*` unpacking hides which value binds the parameter.
        unresolved("run_unpacked", "name"),
        // Nothing for `use_offloaded_member`, `use_offloaded_module_helper`,
        // `use_offloaded_method`, or `use_offloaded_import`: the module's function, the function
        // the module is handed on to, the receiver's method, and the import's function a
        // decorator offloads run on a worker thread, and so does what they call.
    ];
    assert_eq!(found(&p), expected);
}

const PATH_HELPERS: &str = r#"def maybe(fn, enabled: bool):
    if enabled:
        return fn()
    return None


def call(fn):
    return fn()


def hand_on(fn):
    return call(fn)


def maybe_on(fn, enabled: bool):
    return maybe(fn, enabled)


def never_on(fn):
    return maybe(fn, False)


def calls_other_and_hands_on(fn, other):
    other()
    return call(fn)


def choose_on(fn, enabled: bool):
    if not enabled:
        fn = noop
    return call(fn)


def called_and_handed_on(fn, enabled: bool):
    if enabled:
        maybe(fn, enabled)
    return fn()


def recursing(fn, n: int):
    if n:
        return recursing(fn, n - 1)
    return fn()


def twice(fn, enabled: bool):
    if enabled:
        fn()
    return fn()


async def run_async(fn, enabled: bool):
    if enabled:
        return fn()
    return None


async def call_async(fn):
    return fn()


def noop() -> None:
    return None


def choose(fn, enabled: bool):
    if not enabled:
        fn = noop
    return fn()


def copied(fn, enabled: bool):
    if enabled:
        run = fn
    else:
        run = fn
    return run()
"#;

const PATH_CALLERS: &str = r#"import requests

from pkg.path_helpers import (
    call,
    call_async,
    called_and_handed_on,
    calls_other_and_hands_on,
    choose,
    choose_on,
    copied,
    hand_on,
    maybe_on,
    never_on,
    recursing,
    maybe,
    run_async,
    twice,
)


def fetch() -> int:
    return requests.get("https://example.com").status_code


def maybe_fetch(enabled: bool):
    if enabled:
        return fetch()
    return None


def call_fetch():
    return fetch()


async def direct_off() -> None:
    maybe_fetch(False)


async def direct_always() -> int:
    return call_fetch()


async def off() -> None:
    maybe(fetch, False)


async def on_one_branch(enabled: bool) -> None:
    maybe(fetch, enabled)


async def always() -> int:
    return call(fetch)


async def handed_on() -> int:
    return hand_on(fetch)


async def handed_on_never() -> None:
    never_on(fetch)


async def handed_on_beside_another_call() -> int:
    return calls_other_and_hands_on(fetch, maybe_fetch)


async def handed_on_off() -> None:
    maybe_on(fetch, False)


async def handed_on_one_branch(enabled: bool) -> None:
    maybe_on(fetch, enabled)


async def handed_on_replaced() -> None:
    choose_on(fetch, False)


async def handed_on_and_called() -> int:
    return called_and_handed_on(fetch, False)


async def handed_on_recursively() -> int:
    return recursing(fetch, 3)


async def also_unguarded() -> int:
    return twice(fetch, False)


async def awaited_off() -> None:
    await run_async(fetch, False)


async def awaited_always() -> int:
    return await call_async(fetch)


async def replaced() -> None:
    choose(fetch, False)


async def through_copies(enabled: bool) -> int:
    return copied(fetch, enabled)
"#;

fn paths_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/path_helpers.py", PATH_HELPERS)
    .write("pkg/path_callers.py", PATH_CALLERS);
    p
}

/// A function handed to a helper in another module runs under the helper's tests of its inputs
/// around its call, and on every path when the helper calls it on every normal return, as it
/// does when the helper calls it by name.
#[test]
fn a_handed_function_runs_on_the_paths_of_the_helpers_call() {
    let p = paths_project("handed_callable_paths");
    let r = |q: &str, what: &str| ("EFF101".to_owned(), q.to_owned(), what.to_owned());
    let expected = vec![
        // The helper's second call of its parameter needs no test.
        r("also_unguarded", "pkg.path_callers.fetch, exact"),
        r("always", "pkg.path_callers.fetch, exact"),
        r("awaited_always", "pkg.path_callers.fetch, exact"),
        r("direct_always", "pkg.path_callers.call_fetch, exact"),
        // A helper handing the function on has the second helper's facts, mapped across its
        // call: `maybe_on(fetch, False)` fails `maybe`'s test as `maybe(fetch, False)` does.
        r("handed_on", "pkg.path_callers.fetch, exact"),
        // The helper's own call needs no test; the call handing the function on adds a test.
        r("handed_on_and_called", "pkg.path_callers.fetch, exact"),
        // Another parameter the helper calls does not change what it hands on.
        r(
            "handed_on_beside_another_call",
            "pkg.path_callers.fetch, exact",
        ),
        // A call the second helper makes under a test that cannot hold gives no facts: the report stays
        // what it was.
        r("handed_on_never", "pkg.path_callers.fetch, heuristic"),
        r("handed_on_one_branch", "pkg.path_callers.fetch, heuristic"),
        // A helper of the second helper's own call-graph component adds no facts.
        r("handed_on_recursively", "pkg.path_callers.fetch, heuristic"),
        // What the helper hands on may be `noop` instead: no facts.
        r("handed_on_replaced", "pkg.path_callers.fetch, heuristic"),
        r("on_one_branch", "pkg.path_callers.fetch, heuristic"),
        // The helper's call may be of `noop` instead.
        r("replaced", "pkg.path_callers.fetch, heuristic"),
        // Every value the helper's call may be is its parameter.
        r("through_copies", "pkg.path_callers.fetch, exact"),
        // Nothing for `off`, `awaited_off`, `direct_off`, or `handed_on_off`: `False` fails the
        // helper's test.
    ];
    assert_eq!(found(&p), expected);
}

const TUPLE_HELPERS: &str = r#"from collections.abc import Callable

from pkg.model import Field


def unpacked(field: Field, checks: tuple[Callable[[Field], None], Callable[[Field], None]]) -> None:
    first, second = checks
    first(field)


def indexed(field: Field, checks) -> None:
    checks[1](field)


def chosen(field: Field, checks, other) -> None:
    run = checks[0] if field else other
    run(field)


def nested_item(field: Field, checks) -> None:
    checks[0][0](field)


def handed_on(field: Field, checks) -> None:
    checks[0](field)
    indexed(field, checks)
"#;

const TUPLE_PASSES: &str = r#"from pkg.model import Field
from pkg.tuple_helpers import chosen, handed_on, indexed, nested_item, unpacked


def keep(field: Field) -> None:
    return None


def mark(field: Field) -> None:
    field.required = True


def run_unpacked(field: Field) -> None:
    unpacked(field, (mark, keep))


def run_unpacked_second(field: Field) -> None:
    unpacked(field, (keep, mark))


def run_indexed(field: Field) -> None:
    indexed(field, (keep, mark))


def run_named(field: Field) -> None:
    checks = (mark, keep)
    unpacked(field, checks)


def run_starred(field: Field, more) -> None:
    unpacked(field, (*more, mark))


def run_list(field: Field) -> None:
    unpacked(field, [mark, keep])


def run_chosen(field: Field) -> None:
    chosen(field, (keep, keep), mark)


def run_nested_item(field: Field) -> None:
    nested_item(field, ((keep,), mark))


def run_handed_on(field: Field) -> None:
    handed_on(field, (keep, mark))
"#;

/// A tuple display handed to a helper that calls an item of its parameter: the element at the
/// item's position runs there, as a function handed by itself does.
#[test]
fn a_function_in_a_tuple_handed_to_a_helper_runs_there() {
    let p = Project::new("handed_tuple_items");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-field-writes"
scopes = ["pkg.tuple_passes.run_*"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/tuple_helpers.py", TUPLE_HELPERS)
    .write("pkg/tuple_passes.py", TUPLE_PASSES);
    let r = |q: &str, what: &str| ("EFF201".to_owned(), q.to_owned(), what.to_owned());
    let expected = vec![
        // The call may be of the item or of `other`: `mark` runs, the item is not followed.
        r("run_chosen", "unresolved run"),
        r("run_chosen", "write"),
        // The helper the tuple is handed on to calls the second element, `mark`.
        r("run_handed_on", "write"),
        r("run_indexed", "write"),
        // A list may be changed before the call: its elements are not followed.
        r("run_list", "unresolved first"),
        r("run_named", "write"),
        // An item of an item is not followed.
        r("run_nested_item", "unresolved a value computed in place"),
        // `*more` hides which element is at the first position.
        r("run_starred", "unresolved first"),
        r("run_unpacked", "write"),
        // Nothing for `run_unpacked_second`: the helper calls only the first element, `keep`.
    ];
    assert_eq!(found(&p), expected);
}

const NO_CALLBACK: &str = r#"import itertools


def key_none(rows: list[int]) -> list[int]:
    return sorted(rows, key=None)


def key_held(rows: list[int]) -> int:
    key = None
    return min(rows, key=key) + max(rows, key=key)


def in_place(rows: list[int]) -> list[int]:
    copied = list(rows)
    copied.sort(key=None)
    return copied


def truthy(rows: list[int]) -> list[int]:
    return list(filter(None, rows))


def falsy(rows: list[int]) -> list[int]:
    return list(itertools.filterfalse(None, rows))


def running(rows: list[int]) -> list[int]:
    return [len(list(group)) for _, group in itertools.groupby(rows, None)]


def key_given(rows: list[int], key) -> list[int]:
    return sorted(rows, key=key)


def key_perhaps(rows: list[int], key, plain: bool) -> list[int]:
    return sorted(rows, key=None if plain else key)


def predicate_given(rows: list[int], keep) -> list[int]:
    return list(filter(keep, rows))
"#;

/// `None` in the place of a callable a library function documents as optional calls nothing: a
/// function that sorts by `key=None` stays pure. A callable heki does not know, also one that may
/// be `None`, is a call it cannot resolve, and so is the test of each item `filter(None, rows)`
/// makes, which runs the `__bool__` or the `__len__` of the item.
#[test]
fn none_in_the_place_of_a_callback_is_no_call() {
    let p = Project::new("handed_none");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "core"
scopes = ["pkg.app.*"]
forbid = ["pure"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/app.py", NO_CALLBACK);
    let r = |q: &str, what: &str| ("EFF201".to_owned(), q.to_owned(), what.to_owned());
    assert_eq!(
        found(&p),
        [
            r("falsy", "unresolved a value computed in place"),
            r("key_given", "unresolved key"),
            r("key_perhaps", "unresolved a value computed in place"),
            r("predicate_given", "unresolved keep"),
            r("truthy", "unresolved a value computed in place"),
        ]
    );
}

const BESIDE_CORE: &str = r#"class State:
    def __init__(self) -> None:
        self.seen = 0


STATE = State()


def takes(count: int) -> bool:
    return count > 1


def writes(count: int) -> bool:
    STATE.seen = count
    return True
"#;

/// Helpers that hand what they are handed on to a method of an object they read off another one,
/// which heki does not follow the handed functions into.
const BESIDE: &str = r#"from collections.abc import Callable
from types import ModuleType

from pkg import core as core_module

Step = Callable[[int], bool]


class Node:
    def change(self, core: ModuleType) -> bool:
        return core.writes(1)

    def test(self, core: ModuleType) -> bool:
        return core.takes(1)

    def first(self, steps: tuple[Step, Step]) -> bool:
        return steps[0](1)

    def second(self, steps: tuple[Step, Step]) -> bool:
        return steps[1](1)

    def maybe(self, core: ModuleType | None) -> bool:
        return core is not None and core.writes(1)


class Owner:
    def __init__(self) -> None:
        self.node = Node()


def alone(owner: Owner, core: ModuleType) -> bool:
    return owner.node.change(core)


def member(owner: Owner, core: ModuleType) -> bool:
    return core.takes(1) and owner.node.change(core)


def same_member(owner: Owner, core: ModuleType) -> bool:
    return core.takes(1) and owner.node.test(core)


def item(owner: Owner, steps: tuple[Step, Step]) -> bool:
    return steps[0](1) and owner.node.second(steps)


def same_item(owner: Owner, steps: tuple[Step, Step]) -> bool:
    return steps[0](1) and owner.node.first(steps)


def optional(owner: Owner, core: ModuleType | None) -> bool:
    return owner.node.maybe(core)


def handed_further(owner: Owner, core: ModuleType) -> bool:
    return core.takes(1) and member(owner, core)


def forwards(owner: Owner, core: ModuleType) -> bool:
    return owner.node.test(core)


def through(owner: Owner, core: ModuleType) -> bool:
    return core.takes(1) and forwards(owner, core)


def runs_through(owner: Owner) -> bool:
    return through(owner, core_module)


def runs_alone(owner: Owner) -> bool:
    return alone(owner, core_module)


def runs_member(owner: Owner) -> bool:
    return member(owner, core_module)


def runs_same_member(owner: Owner) -> bool:
    return same_member(owner, core_module)


def runs_item(owner: Owner) -> bool:
    return item(owner, (core_module.takes, core_module.writes))


def runs_same_item(owner: Owner) -> bool:
    return same_item(owner, (core_module.takes, core_module.writes))


def runs_further(owner: Owner) -> bool:
    return handed_further(owner, core_module)


def runs_none(owner: Owner) -> bool:
    return optional(owner, None)
"#;

/// The functions the call of a helper runs for the module or the tuple it hands over are those of
/// the members and items the helper itself lists. A method that calls another one of what the
/// helper hands on runs a function no call follows, which the boundary says. `None` handed on runs
/// nothing, whatever the method calls of it.
#[test]
fn a_member_only_the_method_a_helper_hands_the_module_to_calls_is_open() {
    let p = Project::new("handed_beside");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-state-writes"
scopes = ["pkg.beside.runs_*"]
forbid-writes = ["State.*"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", BESIDE_CORE)
    .write("pkg/beside.py", BESIDE);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "pkg"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut open: Vec<&str> = (diags.iter())
        .map(|d| d["message"].as_str().unwrap())
        .inspect(|message| assert!(message.contains("cannot resolve"), "{message}"))
        .map(|message| message.split('`').nth(1).unwrap())
        .collect();
    open.sort_unstable();
    assert_eq!(
        open,
        ["runs_alone", "runs_further", "runs_item", "runs_member"]
    );
}
