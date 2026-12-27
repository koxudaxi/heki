//! A function of the standard library that changes its argument in place (`random.shuffle(xs)`,
//! `heapq.heappush(heap, x)`) changes it for every rule that reads changes in place, as the
//! container's own method does.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT205", "EFF201", "MUT202", "MUT108", "MUT113", "MUT114"]
heuristic = true

[[tool.heki.write-owners]]
name = "box"
targets = ["pkg.store.Box.items", "pkg.store.Box.count", 'pkg.store.Box.named["a"]']
allowed-writers = ["pkg.store"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "no-box-writes"
scopes = ["pkg.use.walled_*"]
forbid-writes = ["pkg.store.Box.items"]

[[tool.heki.readonly-returns]]
name = "shared"
producers = ["pkg.store.shared", "pkg.store.either"]
"#;

const STORE: &str = r#"import dataclasses
import functools
from collections import deque

_SHARED: list[int] = []


class Box:
    count: int = 0

    def __init__(self) -> None:
        self.items: list[int] = []
        self.named: dict[str, int] = {}


@dataclasses.dataclass(frozen=True)
class Frozen:
    items: list[int]


def shared() -> list[int]:
    return _SHARED


def either() -> list[int] | deque[int]:
    return _SHARED


@functools.lru_cache
def cached() -> list[int]:
    return [3, 1, 2]
"#;

/// Checks that the reports on `text`, the module `pkg.use`, are those the marks of its lines name
/// (`# MUT201 EFF201`).
fn check(name: &str, text: &str) {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", STORE)
        .write("pkg/use.py", text);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<(u64, &str)> = (reports.iter())
        .map(|r| {
            (
                r["line"].as_u64().unwrap(),
                r["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    let mut asked: Vec<(u64, &str)> = (text.lines().zip(1..))
        .filter_map(|(line, at)| Some((line.split_once("  # ")?.1, at)))
        .flat_map(|(codes, at)| codes.split(' ').map(move |code| (at, code)))
        .collect();
    found.sort_unstable();
    asked.sort_unstable();
    assert_eq!(found, asked, "{name}: {stdout}");
}

#[test]
fn a_library_function_changes_its_argument_for_the_contracts() {
    check(
        "library_changes_contracts",
        r#"import asyncio
import atexit
import bisect
import gzip
import heapq
import io
import operator
import random
from concurrent.futures import ProcessPoolExecutor
from heapq import heappush

from pkg.store import Box


def functions(box: Box) -> None:
    random.shuffle(box.items)  # MUT201
    random.shuffle(x=box.items)  # MUT201
    heapq.heapify(box.items)  # MUT201
    heappush(box.items, 1)  # MUT201
    bisect.insort(box.items, 1, key=abs)  # MUT201
    operator.setitem(box.items, 0, 1)  # MUT201
    operator.delitem(box.items, 0)  # MUT201
    operator.iadd(box.items, [1])  # MUT201


def methods(box: Box, rng: random.Random, file: io.BufferedReader) -> None:
    rng.shuffle(box.items)  # MUT201
    random.SystemRandom().shuffle(box.items)  # MUT201
    file.readinto(box.items)  # MUT201


def walled_alias(box: Box) -> None:
    held = box.items
    heapq.heappop(held)  # MUT201 EFF201


def spelled_otherwise(box: Box, pair: tuple[str, int], rng: random.Random) -> None:
    operator.setitem(box.named, *pair)  # MUT201
    operator.setitem(box.named, "b", 1)
    random.Random.shuffle(rng, box.items)  # MUT201
    operator.ior(box.__dict__, {"items": []})  # MUT201
    operator.ior(box.__dict__, {"label": ""})


def compressed(file: gzip.GzipFile, box: Box) -> None:
    file.readinto1(b=box.items)  # MUT201


async def walled_on_a_thread(box: Box) -> None:
    await asyncio.to_thread(random.shuffle, box.items)  # MUT201 EFF201


def kept_or_copied(box: Box, pool: ProcessPoolExecutor) -> None:
    pool.submit(random.shuffle, box.items)
    atexit.register(random.shuffle, box.items)


def mix(xs):
    random.shuffle(xs)


def walled_through_a_helper(box: Box) -> None:
    mix(box.items)  # MUT201 EFF201
"#,
    );
}

#[test]
fn a_library_function_changes_shared_cached_frozen_and_iterated_containers() {
    check(
        "library_changes_shared",
        r#"import operator
import random

from pkg.store import Frozen, cached, either, shared


class Still(random.Random):
    def shuffle(self, x):
        return None


def tested(rng: object) -> None:
    if isinstance(rng, random.Random):
        rng.shuffle(shared())  # MUT202


def replaced(rng: random.Random) -> None:
    if isinstance(rng, Still):
        rng.shuffle(shared())


def changes(frozen: Frozen) -> None:
    operator.iadd(either(), [1])  # MUT202
    random.shuffle(shared())  # MUT202
    operator.setitem(shared(), 0, 1)  # MUT202
    operator.iadd(shared(), [1])  # MUT202
    random.shuffle(cached())  # MUT114
    random.shuffle(frozen.items)  # MUT108


class Queue:
    def __init__(self) -> None:
        self.waiting: dict[str, int] = {}

    def drain(self) -> None:
        for name in self.waiting:
            self.forget(name)  # MUT113

    def forget(self, name: str) -> None:
        operator.delitem(self.waiting, name)

    def grow(self) -> None:
        for name in self.waiting:
            self.more(name)  # MUT113

    def more(self, name: str) -> None:
        operator.ior(self.waiting, {name * 2: 1})
"#,
    );
}

/// What the call copies, only reads, or passes elsewhere keeps the attribute's container as it
/// is, and an integer has nothing to change in place.
#[test]
fn a_call_that_changes_no_attribute_stays_silent() {
    check(
        "library_changes_silent",
        r#"import heapq
import operator
import random

from pkg.store import Box


class Deck(random.Random):
    def shuffle(self, x):
        return sorted(x)


def heappop(heap):
    return heap[0]


def walled_reads(box: Box, heap: list[list[int]]) -> None:
    random.shuffle(list(box.items))
    random.shuffle(box.items[:])
    heapq.nsmallest(1, box.items)
    heapq.heappush(heap, box.items)
    operator.iadd(box.count, 1)
    operator.add(box.items, [1])
    Deck().shuffle(box.items)
    heappop(box.items)


def walled_unpacks(box: Box) -> None:
    pair = (box.items, 1)
    heapq.heappush(*pair)
"#,
    );
}

/// Which function an expression calls, and what it does to an instance of a subclass, is not
/// established, so no exact report rests on the change.
#[test]
fn a_change_by_the_library_proves_nothing() {
    let p = Project::new("library_changes_exact");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["ALL"]
heuristic = true
"#,
    )
    .write(
        "use.py",
        r#"import functools
import operator
import random
from collections.abc import Sequence


class Still(list):
    def __setitem__(self, k, v):
        pass


def pick(xs, flag):
    if isinstance(xs, list):
        op = operator.iadd if flag else operator.add
        op(xs, [1])


def mix(xs):
    if isinstance(xs, list):
        random.shuffle(xs)


def store(xs):
    if isinstance(xs, list):
        operator.setitem(xs, 0, 1)


def grow(xs):
    if isinstance(xs, list):
        xs.append(1)


def caller(xs: Sequence[int]) -> None:
    pick(xs, False)
    mix(xs)
    store(xs)
    grow(xs)  # MUT110


@functools.lru_cache
def cached() -> list[int]:
    return [1]


def shared() -> None:
    random.shuffle(cached())
    mix(cached())
    cached().append(1)  # MUT114


def below(rows: list[list[int]]) -> None:
    held = rows.copy()
    random.shuffle(held[0])
    held[0].append(1)  # MUT115


def default(xs: list[int] = []) -> int:
    random.shuffle(xs)
    return len(xs)
"#,
    );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let reports: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    let exact: Vec<(u64, &str)> = (reports.iter())
        .filter(|r| r["certainty"] == "exact")
        .map(|r| {
            (
                r["line"].as_u64().unwrap(),
                r["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        exact,
        [(37, "MUT110"), (48, "MUT114"), (54, "MUT115")],
        "{stdout}"
    );
}

/// `allow-calls` naming the library's function allows the change it makes, also in a helper, and
/// the entry is used.
#[test]
fn allow_calls_allows_the_change_a_library_function_makes() {
    let p = Project::new("library_changes_allowed");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]
heuristic = true

[[tool.heki.effect-boundaries]]
name = "allowed"
scopes = ["use.allowed_*"]
forbid = ["mutates-params"]
forbid-writes = ["use.Box.items"]
allow-calls = ["heapq.heapify"]
unresolved = "report"
unused-allowances = "error"

[[tool.heki.effect-boundaries]]
name = "ordered"
scopes = ["use.ordered"]
forbid-writes = ["use.Box.items"]
allow-calls = ["heapq.heapify"]

[[tool.heki.effect-boundaries]]
name = "walled"
scopes = ["use.walled_*"]
forbid = ["mutates-params"]
forbid-writes = ["use.Box.items"]
"#,
    )
    .write(
        "use.py",
        r#"import heapq


class Box:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.total = 0


def count_and_order(box: Box) -> None:
    box.total = 1
    heapq.heapify(box.items)


def mix(xs: list[int]) -> None:
    heapq.heapify(xs)


def mix_and_grow(xs: list[int]) -> None:
    heapq.heapify(xs)
    xs.append(1)


def allowed_param(xs: list[int]) -> None:
    heapq.heapify(xs)


def allowed_field(box: Box) -> None:
    heapq.heapify(box.items)


def allowed_helper(box: Box) -> None:
    mix(box.items)


def allowed_unknown(thing) -> None:
    heapq.heapify(thing.items)


def allowed_partly(box: Box) -> None:
    mix_and_grow(box.items)


def ordered(box: Box) -> None:
    count_and_order(box)


def walled_param(xs: list[int]) -> None:
    heapq.heapify(xs)


def walled_helper(box: Box) -> None:
    mix(box.items)
"#,
    );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let reports: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    let mut found: Vec<(u64, &str)> = (reports.iter())
        .map(|r| (r["line"].as_u64().unwrap(), r["qualname"].as_str().unwrap()))
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            (40, "allowed_partly"),
            (41, "allowed_partly"),
            (48, "walled_param"),
            (52, "walled_helper"),
            (53, "walled_helper"),
        ],
        "{stdout}{stderr}"
    );
}
