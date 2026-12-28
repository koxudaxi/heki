//! `EFF116` (`generator-never-iterated`) end to end: a call of a generator function whose
//! generator nothing iterates, as a statement (a method on `self`, a class method, a static
//! method, a method whose every implementation is a generator function, a nested function calling
//! itself, an async generator, a function of another module, in a module body), read only by
//! truth tests (`if`, `while`, `assert`, a conditional expression, `not`, `bool()`), and handed to
//! library calls that drop what they call returns (threads, timers, processes, event loop
//! callbacks, `atexit`, signal handlers, exit stacks) or test it for truth (`filter` and three
//! `itertools` functions), directly, as a bound method, and through `functools.partial`; the
//! wording of a name bound to two definitions; and the shapes left silent: a call that may run a
//! plain implementation, a generator iterated, stepped, returned, yielded, delegated to, stored,
//! bound, or passed on, a decorated generator function, an awaited call, a shadowed `bool`, a
//! plain function, and the calls that hand the result back (executors, offloading APIs,
//! `weakref.finalize`); the opt-in selection, and `heki rule`. Every line marked `# EFF116` in the
//! sources is reported, and no other.

mod common;

use common::Project;
use serde_json::Value;

const ROWS: &str = r#"def scan(text: str):
    for line in text.splitlines():
        yield line.strip()


async def stream(n: int):
    for i in range(n):
        yield i


def plain(text: str) -> list[str]:
    return text.splitlines()
"#;

/// The shapes of the corpus, rewritten: a method that fills a cache as it yields, called as a
/// statement before the cache is read; a fallback behind `not` of a generator; a yield-style
/// test helper called and dropped; an async generator method called in a test; a nested
/// generator calling itself.
const STATEMENTS: &str = r#"from pkg.rows import scan, stream


class Code:
    def __init__(self, raw: list[bytes]) -> None:
        self.raw = raw
        self.cache: list[str] | None = None

    def instructions(self):
        if self.cache is None:
            self.cache = []
            for item in self.raw:
                self.cache.append(item.decode())
        yield from self.cache

    def instruction(self, i: int) -> str:
        self.instructions()  # EFF116
        assert self.cache is not None
        return self.cache[i]


class Channel:
    @classmethod
    def embed_urls(cls, page: str):
        for line in page.splitlines():
            if line.startswith("http"):
                yield line

    @staticmethod
    def parts(page: str):
        yield page

    def urls(self, page: str) -> list[str]:
        if not Channel.embed_urls(page):  # EFF116
            return [page]
        Channel.parts(page)  # EFF116
        return list(Channel.embed_urls(page))


def check_roundtrip(path: str):
    data = open(path).read()
    yield data == data.strip()


def test_roundtrip() -> None:
    check_roundtrip("a.txt")  # EFF116


class Spider:
    async def parse(self, page: str):
        yield page


async def test_parse() -> None:
    Spider().parse("p")  # EFF116
    stream(3)  # EFF116
    async for item in Spider().parse("q"):
        print(item)


def visit_binary(node):
    def visit(n):
        if n is not None:
            yield n
            visit(n.left)  # EFF116
            yield from visit(n.right)

    return list(visit(node))


def lines(text: str) -> int:
    scan(text)  # EFF116
    return len(text)


scan("module")  # EFF116
"#;

const TESTS: &str = r#"from pkg.rows import scan


def truth(text: str) -> bool:
    if scan(text):  # EFF116
        pass
    while scan(text):  # EFF116
        break
    assert scan(text)  # EFF116
    first = 1 if scan(text) else 0  # EFF116
    negated = not scan(text)  # EFF116
    tested = bool(scan(text))  # EFF116
    return negated or tested or first == 1
"#;

const HANDOFFS: &str = r#"import asyncio
import atexit
import contextlib
import functools
import itertools
import multiprocessing
import signal
import threading

from pkg.rows import scan


class Exporter:
    def drain(self):
        yield 1

    def start(self) -> None:
        threading.Thread(target=self.drain).start()  # EFF116
        atexit.register(functools.partial(self.drain))  # EFF116


def runners(items: list[str]) -> list[str]:
    threading.Thread(target=scan, args=("x",)).start()  # EFF116
    threading.Timer(1.0, scan).start()  # EFF116
    multiprocessing.Process(target=scan).start()  # EFF116
    atexit.register(scan, "x")  # EFF116
    signal.signal(signal.SIGTERM, scan)  # EFF116
    with contextlib.ExitStack() as stack:
        stack.callback(scan, "x")  # EFF116
    kept = list(filter(scan, items))  # EFF116
    dropped = list(itertools.filterfalse(scan, items))  # EFF116
    head = list(itertools.takewhile(scan, items))  # EFF116
    tail = list(itertools.dropwhile(scan, items))  # EFF116
    return kept + dropped + head + tail


async def callbacks() -> None:
    loop = asyncio.get_running_loop()
    loop.call_soon(scan, "x")  # EFF116
    loop.call_later(1.0, scan, "x")  # EFF116
"#;

/// Generators that something iterates, returns, keeps, or hands on, generator functions under
/// decorators, and calls that are no generator function's or hand the result back.
const SILENT: &str = r#"import asyncio
import contextlib
import threading
import weakref
from concurrent.futures import ThreadPoolExecutor

import pytest

from pkg.rows import plain, scan, stream


def keep(fn):
    return fn


@contextlib.contextmanager
def opened(path: str):
    yield path


@pytest.fixture
def server():
    yield 1


@keep
def kept():
    yield 1


class Holder:
    def __init__(self) -> None:
        self.rows = scan("x")


def bool(value) -> bool:
    return value is not None


def consumers(text: str, sink: list):
    for line in scan(text):
        print(line)
    rows = list(scan(text))
    first = next(scan(text), None)
    unpacked = [*scan(text)]
    sink.append(scan(text))
    held = scan(text)
    either = scan(text) or None
    yield scan(text)
    yield from scan(text)
    opened("p")
    kept()
    plain(text)
    shadowed = bool(scan(text))
    gen_expr = (line for line in text)
    return rows, first, unpacked, held, either, shadowed, gen_expr


def returned(text: str):
    return scan(text)


async def awaited(text: str) -> None:
    async for item in stream(3):
        print(item)
    await asyncio.to_thread(scan, text)
    loop = asyncio.get_running_loop()
    await loop.run_in_executor(None, scan, text)


def hands_back(text: str, items: list[str]) -> None:
    with ThreadPoolExecutor() as pool:
        future = pool.submit(scan, text)
        for line in future.result():
            print(line)
        for rows in pool.map(scan, items):
            print(list(rows))
    weakref.finalize(items, scan, text)
    threading.Thread(target=plain, args=(text,)).start()
"#;

/// A method whose call may run a plain implementation, which is no report, one whose every
/// implementation is a generator function (or an async generator function; on an instance of
/// exactly the class, only the class's own counts), and a name bound to two definitions, which
/// the report words as such.
const POSSIBLE: &str = r#"import sys


class Source:
    def rows(self):
        yield 1


class Cached(Source):
    def rows(self):
        return [1]


class Stream:
    def rows(self):
        yield 1


class Buffered(Stream):
    def rows(self):
        yield 2


class Pager:
    def pages(self):
        yield 1


class Paged(Pager):
    if sys.version_info >= (3, 12):
        def pages(self):
            yield 2
    else:
        def pages(self):
            yield 3


if sys.version_info >= (3, 12):
    def chunks():
        return []
else:
    def chunks():
        yield 1


def chunks():
    yield 1


def run(source: Source, stream: Stream, pager: Pager) -> None:
    source.rows()
    Source().rows()  # EFF116
    stream.rows()  # EFF116
    chunks()  # EFF116
    pager.pages()  # EFF116


class Feed:
    async def items(self):
        yield 1


class LiveFeed(Feed):
    async def items(self):
        yield 2


async def run_feed(feed: Feed) -> None:
    feed.items()  # EFF116
"#;

const SOURCES: &[(&str, &str)] = &[
    ("pkg/rows.py", ROWS),
    ("pkg/statements.py", STATEMENTS),
    ("pkg/tests.py", TESTS),
    ("pkg/handoffs.py", HANDOFFS),
    ("pkg/silent.py", SILENT),
    ("pkg/possible.py", POSSIBLE),
];

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "");
    for (rel, text) in SOURCES {
        p.write(rel, text);
    }
    p
}

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn eff116(diags: &[Value]) -> Vec<&Value> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF116")
        .collect()
}

/// `(path, line)` of every `EFF116` diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = eff116(diags)
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// `(path, line)` of every line marked `# EFF116` in the sources.
fn marked() -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = SOURCES
        .iter()
        .flat_map(|(rel, text)| {
            text.lines()
                .zip(1u64..)
                .filter(|(line, _)| line.ends_with("# EFF116"))
                .map(|(_, n)| ((*rel).to_owned(), n))
        })
        .collect();
    out.sort();
    out
}

fn report_at<'d>(diags: &'d [Value], path: &str, line: u64) -> &'d Value {
    eff116(diags)
        .into_iter()
        .find(|d| d["path"] == path && d["line"] == line)
        .unwrap_or_else(|| panic!("no EFF116 at {path}:{line}"))
}

fn message_at<'d>(diags: &'d [Value], path: &str, line: u64) -> &'d str {
    report_at(diags, path, line)["message"].as_str().unwrap()
}

#[test]
fn a_generator_nothing_iterates_is_reported() {
    let p = project("eff116_shapes");
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    assert_eq!(found(&diags), marked());
}

#[test]
fn a_report_names_the_function_and_what_reads_its_generator() {
    let p = project("eff116_messages");
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    assert_eq!(
        message_at(&diags, "pkg/statements.py", 17),
        "the call of `Code.instructions` is a statement, and `Code.instructions` is a generator \
         function: calling it only creates a generator, so the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/statements.py", 34),
        "only a truth test reads what `Channel.embed_urls` returns, and `Channel.embed_urls` is \
         a generator function: a generator is always true, and the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/statements.py", 56),
        "the call of `stream` is a statement, and `stream` is an async generator function: \
         calling it only creates an async generator, so the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/handoffs.py", 23),
        "`threading.Thread` drops what `scan` returns, and `scan` is a generator function: \
         calling it only creates a generator, so the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/handoffs.py", 30),
        "`filter` tests what `scan` returns for truth, and `scan` is a generator function: a \
         generator is always true, and the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/possible.py", 53),
        "the call of `Buffered.rows` is a statement, and `Buffered.rows` and the other \
         implementations the call may run are generator functions: calling it only creates a \
         generator, so the body does not run"
    );
    assert_eq!(
        message_at(&diags, "pkg/possible.py", 54),
        "the call of `chunks` is a statement, and `chunks` is a generator function, and its \
         name is bound to more than one definition, of which heki reads the last: calling it \
         only creates a generator, so the body does not run"
    );
    assert!(
        message_at(&diags, "pkg/possible.py", 55).contains(
            "are generator functions, and the name of one is bound to more than one definition"
        ),
        "{}",
        message_at(&diags, "pkg/possible.py", 55)
    );
    assert_eq!(
        message_at(&diags, "pkg/possible.py", 69),
        "the call of `Feed.items` is a statement, and `Feed.items` and the other implementations \
         the call may run are async generator functions: calling it only creates an async \
         generator, so the body does not run"
    );
    let first = report_at(&diags, "pkg/statements.py", 17);
    assert_eq!(first["qualname"], "Code.instruction");
    assert_eq!(first["target"], "Code.instructions");
    let handed = report_at(&diags, "pkg/handoffs.py", 23);
    assert_eq!(handed["qualname"], "runners");
    assert_eq!(handed["target"], "threading.Thread->scan");
    // Exact where every premise is established; heuristic where a name the call may run is
    // bound to more than one definition (Generator function open).
    let heuristic: Vec<(&str, u64)> = eff116(&diags)
        .iter()
        .filter(|d| d["certainty"] != "exact")
        .map(|d| (d["path"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        heuristic,
        vec![("pkg/possible.py", 54), ("pkg/possible.py", 55)],
        "{diags:#?}"
    );
}

#[test]
fn a_generator_function_that_becomes_a_plain_function_is_no_longer_reported() {
    let p = project("eff116_plain");
    p.write(
        "pkg/rows.py",
        &ROWS.replace("        yield line.strip()", "        print(line.strip())"),
    );
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let targets: Vec<&str> = eff116(&diags)
        .iter()
        .map(|d| d["target"].as_str().unwrap())
        .collect();
    assert!(!targets.is_empty());
    assert!(
        targets
            .iter()
            .all(|t| *t != "scan" && !t.ends_with("->scan")),
        "{targets:?}"
    );
}

#[test]
fn a_suppression_comment_silences_a_report() {
    let p = Project::new("eff116_noqa");
    p.write("pkg/__init__.py", "").write(
        "pkg/main.py",
        "def gen():\n    yield 1\n\n\ngen()  # heki: ignore[EFF116]\ngen()\n",
    );
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    assert_eq!(found(&diags), vec![("pkg/main.py".to_owned(), 6)]);
}

#[test]
fn the_rule_runs_by_default() {
    let p = project("eff116_default");
    let named = diagnostics(&p, &["--select", "generator-never-iterated"]);
    assert_eq!(found(&named), marked());
    // With `--heuristic` and the `EFF` prefix every report, without it the exact ones, as
    // warnings.
    assert_eq!(found(&diagnostics(&p, &[])), marked());
    assert_eq!(found(&diagnostics(&p, &["--select", "EFF"])), marked());
    let exact: Vec<Value> = (eff116(&named).into_iter())
        .filter(|d| d["certainty"] == "exact")
        .cloned()
        .collect();
    assert!(exact.iter().all(|d| d["severity"] == "warning"));
    let (_, plain, _) = p.heki(&["check", "--output-format", "json"]);
    let plain: Vec<Value> = serde_json::from_str(&plain).unwrap();
    assert_eq!(found(&plain), found(&exact));
}

#[test]
fn heki_rule_explains_it() {
    let p = Project::new("eff116_rule");
    let (code, stdout, _) = p.heki(&["rule", "EFF116", "--full"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("generator-never-iterated"));
    assert!(stdout.contains("Never iterated"));
    assert!(!stdout.contains("experimental"), "{stdout}");
}

/// A receiver typed by a protocol leaves Every implementation open: its implementers are never
/// a complete set, so the report is heuristic; the same call on a class is exact.
#[test]
fn a_call_through_a_protocol_is_heuristic() {
    let p = Project::new("eff116_protocol");
    p.write("pkg/__init__.py", "").write(
        "pkg/main.py",
        r#"from typing import Protocol


class Rows(Protocol):
    def rows(self): ...


class Table:
    def rows(self):
        yield 1


def load(source: Rows, table: Table) -> None:
    source.rows()
    table.rows()
"#,
    );
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let tiers: Vec<(u64, &str)> = eff116(&diags)
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(tiers, vec![(14, "heuristic"), (15, "exact")], "{diags:#?}");
}

/// The counterexamples `tests/difftest/never_iterated_counterexamples.py` runs on CPython, one
/// or more per premise, each running the body on the input the script runs: those of Generator
/// function (a name bound to two definitions, a decorator compiling the caller) and Every
/// implementation through a protocol are heuristic; a subclass's plain method, a subclass's
/// generator function a decorator may replace, and a generator that is iterated or kept are not
/// reported. The base shapes, which never run the body, are exact.
#[test]
fn counterexamples_of_each_premise_are_not_exact() {
    let p = Project::new("eff116_counterexamples");
    let source = std::fs::read_to_string(
        common::repo_root().join("tests/difftest/never_iterated_counterexamples.py"),
    )
    .unwrap();
    p.write("cases.py", &source);
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let tiers: Vec<(&str, &str)> = eff116(&diags)
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tiers,
        vec![
            ("refresh", "exact"),
            ("refresh_tested", "exact"),
            ("refresh_bound_twice", "heuristic"),
            ("refresh_protocol", "heuristic"),
            ("refresh_compiled", "heuristic"),
        ],
        "{diags:#?}"
    );
}

const DECORATED: &str = r#"import functools

from opentelemetry.util._decorator import _agnosticcontextmanager


def traced(fn):
    @functools.wraps(fn)
    def wrapper(*args):
        yield from fn(*args)

    wrapper(1)
    return wrapper


@_agnosticcontextmanager
def span(name: str):
    yield name


def run() -> None:
    span("work")
"#;

/// `functools.wraps` keeps the call, so the wrapper generator it decorates is judged as written;
/// OpenTelemetry's `_agnosticcontextmanager` makes a context manager of the generator function,
/// which a call as a statement enters nowhere but runs nothing either: no report, not even a
/// heuristic one.
#[test]
fn wraps_keeps_the_generator_and_the_agnostic_context_manager_wraps_it() {
    let p = Project::new("eff116_decorator_rows");
    p.write("pkg/__init__.py", "")
        .write("pkg/decorated.py", DECORATED);
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let tiers: Vec<(u64, &str)> = eff116(&diags)
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(tiers, vec![(11, "exact")], "{diags:#?}");
}

/// A call through a variable bound once to a bound method of a generator function is the direct
/// call: exact where the direct call is, heuristic through `getattr` with a default. A variable
/// bound on two paths and a receiver of unknown class give no report.
#[test]
fn a_call_through_a_bound_method_alias_is_the_direct_call() {
    let p = Project::new("eff116_bound_alias");
    p.write(
        "aliases.py",
        r#"class Loader:
    def rows(self):
        yield 1

    def direct(self) -> None:
        self.rows()

    def alias(self) -> None:
        g = self.rows
        g()

    def with_default(self) -> None:
        g = getattr(self, "rows", None)
        g()

    def rebound(self, c: bool, other) -> None:
        g = self.rows
        if c:
            g = other.rows
        g()


def unknown(loader) -> None:
    g = loader.rows
    g()
"#,
    );
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let tiers: Vec<(u64, &str)> = eff116(&diags)
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tiers,
        vec![(6, "exact"), (10, "exact"), (14, "heuristic")],
        "{diags:#?}"
    );
}

/// The callee of a call is found by any way the code names it: under another name in an import or
/// in a class body, and in a class body itself. It is the receiver's own method also where a test
/// narrows the receiver to a class whose method of the name is a plain function, and where the
/// call passes more than the function takes.
#[test]
fn a_call_that_names_the_generator_otherwise_is_reported() {
    let p = Project::new("eff116_other_names");
    p.write(
        "pkg/rows.py",
        r#"def scan():
    yield 1
"#,
    );
    p.write(
        "pkg/calls.py",
        r#"from pkg.rows import scan as read


class Reader:
    def rows(self):
        yield 1

    lines = rows


class Printer:
    def lines(self) -> None:
        print("lines")


def imported() -> None:
    read()


def member(reader: Reader) -> None:
    reader.lines()


def narrowed(reader: Reader) -> None:
    if isinstance(reader, Printer):
        reader.lines()


class Body:
    read()


def passed_more(reader: Reader) -> None:
    reader.lines("all")


def plain(printer: Printer) -> None:
    printer.lines()
"#,
    );
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let lines: Vec<u64> = eff116(&diags)
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [17, 21, 26, 30, 34], "{diags:#?}");
}

/// A definition decorated with a name `overload` counts as a signature beside the plain definition
/// of its name, whatever the name is bound to. What it calls is reported all the same, and so is
/// a change it makes to a cached value.
#[test]
fn a_definition_taken_for_an_overload_is_reported() {
    let p = Project::new("eff116_overload_name");
    p.write(
        "runs.py",
        r#"import sys
from functools import cache, singledispatch as overload


def rows():
    yield 1


@cache
def names() -> list[str]:
    return ["a"]


if sys.version_info >= (3, 14):

    @overload
    def run(value) -> None:
        rows()
        names().append("b")

else:

    def run(value) -> None:
        print(value)
"#,
    );
    let diags = diagnostics(&p, &["--select", "EFF116,MUT114"]);
    let found: Vec<(u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, [(18, "EFF116"), (19, "MUT114")], "{diags:#?}");
}

/// Each function calls a generator function nothing iterates, under a decorator that leaves its
/// body to Python (`# exact`) or that heki does not know to (`# heuristic`).
const COMPILED: &str = r#"import dataclasses
import functools
import sys
import threading
import typing
import unittest
from unittest import mock

import celery
import click
import fastapi
import flask
import kernels
import pytest
import typer
from asgiref.sync import sync_to_async
from werkzeug.utils import cached_property

from pkg.decorators import (
    Registry,
    compiled,
    connected,
    factory,
    named,
    registered,
    traced,
)

try:
    from kernels import jit
except ImportError:

    def jit(fn):
        return fn


api = fastapi.FastAPI()
cli = typer.Typer()
queue = celery.Celery("jobs")
site = flask.Flask(__name__)
registry = Registry()
forwarding = functools.partial(kernels.jit, fast=True)


def rows():
    yield 1


def build(n):
    @kernels.kernel(name="k")
    def kernel(x):
        def stage(layer):
            for it, _c in range(kernels.Int32(0), n, 1, init=[kernels.Int32(0)]):
                x[it] = layer
                _ = yield [kernels.Int32(0)]

        stage(0)  # heuristic
        if stage(1):  # heuristic
            rows()  # heuristic
        threading.Thread(target=stage, args=(2,)).start()  # heuristic

    return kernel


class Held:
    @kernels.kernel
    def run(self):
        rows()  # heuristic

    def beside(self):
        rows()  # exact
        threading.Thread(target=rows).start()  # exact


@kernels.compiled
class Compiled:
    def run(self):
        rows()  # heuristic


@functools.partial(compiled)
def forwarded():
    rows()  # heuristic


@functools.partial(kernels.jit, fast=True)
def forwarded_with_options():
    rows()  # heuristic


@forwarding
def forwarded_by_name():
    rows()  # heuristic


@functools.lru_cache(kernels.jit)
def cached_forwarding():
    rows()  # heuristic


@kernels.jit
def of_a_row_about_its_result():
    rows()  # heuristic


if api:

    @kernels.jit
    def either():
        rows()  # heuristic

else:

    def either():
        rows()  # exact
        threading.Thread(target=rows).start()  # heuristic


@jit
def bound_twice():
    rows()  # heuristic


@(jit if api else registered)
def chosen():
    rows()  # heuristic


@compiled
def project_compiled():
    rows()  # heuristic


@registry.add
def project_registry():
    rows()  # heuristic


@site.route("/")
def view():
    rows()  # heuristic


@click.command()
def command():
    rows()  # heuristic


@queue.task
def task():
    rows()  # heuristic


@api.get("/")
def endpoint():
    rows()  # exact


@cli.command()
def typed_command():
    rows()  # exact


@sync_to_async
def offloaded():
    rows()  # exact


@functools.lru_cache(maxsize=None)
def cached():
    rows()  # exact


@functools.lru_cache
def cached_bare():
    rows()  # exact


@functools.singledispatch
def dispatched(value):
    rows()  # exact


@unittest.skipIf(sys.version_info < (3, 12), "old")
def test_skipped():
    rows()  # exact


@mock.patch.object(Registry, "add")
def test_patched(add):
    rows()  # exact


@pytest.mark.parametrize("x", [1])
def test_marked(x):
    rows()  # exact


@registered
def project_registered():
    rows()  # exact


@traced
def project_traced():
    rows()  # exact


@connected
def project_connected(connection):
    rows()  # exact


@named("n")
def project_named():
    rows()  # exact


@factory("n")
def project_factory():
    rows()  # exact


@dataclasses.dataclass
class Data:
    x: int = 0

    @property
    def size(self):
        rows()  # exact
        return self.x

    @typing.final
    @size.setter
    def size(self, value):
        rows()  # exact
        self.x = value

    @kernels.jit
    @size.deleter
    def size(self):
        rows()  # heuristic

    @cached_property
    def kept(self):
        rows()  # exact
        return self.x

    @kernels.cached_property
    def kept_by_name(self):
        rows()  # heuristic
        return self.x
"#;

/// The project decorators of [`COMPILED`]: one compiles what it is handed, one is a method of an
/// object, and the others give the function or one that calls it.
const DECORATORS: &str = r#"import functools

import kernels

names = []


class Registry:
    def add(self, fn):
        return fn


def compiled(fn):
    return kernels.jit(fn)


def registered(fn):
    names.append(fn.__name__)
    return fn


def traced(fn):
    @functools.wraps(fn)
    def wrapper():
        names.append("call")
        return fn()

    return wrapper


def connected(fn):
    names.append(fn)

    def wrapper():
        return fn("connection")

    return wrapper


def named(name):
    def decorate(fn):
        names.append(name)
        return fn

    return decorate


def factory(name):
    def decorate(fn):
        @functools.wraps(fn)
        def wrapper(*args, **kwargs):
            names.append(name)
            return fn(*args, **kwargs)

        return wrapper

    return decorate
"#;

/// A library may compile the source of the function it decorates: `yield` ends a step of a loop
/// there, and a call of a function defined inside is inlined, so its body runs. A report under a
/// decorator, of the function or of a definition around it, that heki does not know to leave the
/// body to Python is heuristic. heki knows the decorators of the standard library that are handed
/// no other callable, of its table, and those its catalog describes as decorators (FastAPI, Typer),
/// not those of Flask, Click and Celery, nor a method of an object of the project. An entry of the
/// configuration about what `kernels.jit` returns says nothing of the body.
#[test]
fn a_call_in_a_function_a_library_may_compile_is_heuristic() {
    let p = Project::new("eff116_compiled");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"kernels.jit\"\nreturn-type = \"kernels.Compiled\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/decorators.py", DECORATORS)
    .write("pkg/compiled.py", COMPILED);
    let diags = diagnostics(&p, &["--select", "EFF116"]);
    let tiers: Vec<(u64, &str)> = (eff116(&diags).iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    let marked: Vec<(u64, &str)> = (COMPILED.lines().zip(1u64..))
        .filter_map(|(line, n)| Some((n, line.rsplit_once("  # ")?.1)))
        .collect();
    assert_eq!(tiers, marked, "{diags:#?}");
}
