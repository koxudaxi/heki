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
targets = ["pkg.store.Box.items", "pkg.store.Box.count"]
allowed-writers = ["pkg.store"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "no-box-writes"
scopes = ["pkg.use.walled_*"]
forbid-writes = ["pkg.store.Box.items"]

[[tool.heki.readonly-returns]]
name = "shared"
producers = ["pkg.store.shared"]
"#;

const STORE: &str = r#"import dataclasses
import functools

_SHARED: list[int] = []


class Box:
    count: int = 0

    def __init__(self) -> None:
        self.items: list[int] = []


@dataclasses.dataclass(frozen=True)
class Frozen:
    items: list[int]


def shared() -> list[int]:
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
        r#"import bisect
import heapq
import io
import operator
import random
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

from pkg.store import Frozen, cached, shared


def changes(frozen: Frozen) -> None:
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
