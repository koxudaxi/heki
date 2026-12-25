//! The certainty of each `MUT106` report, end to end: the premises of its claim it leaves open
//! (`heki dump-open-premises`), with a counterexample for each, and what its message says of a
//! second pass that takes other items too.

mod common;

use common::Project;
use serde_json::Value;

/// Each `MUT106` report as `line [cause, ...]`, with the causes of the premises it leaves open.
fn open_causes(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", "MUT106", "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            assert_eq!(r["certainty"], "heuristic", "the tier is capped: {r}");
            let causes: Vec<&str> = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| o["cause"].as_str().unwrap())
                .collect();
            format!("{} [{}]", r["line"], causes.join(", "))
        })
        .collect()
}

const PASSES: &str = r##""""Each reported line names the causes of the premises it leaves open."""
import contextlib
import functools
import heapq
import itertools
import sys
from collections import Counter, deque
from collections.abc import Iterator
from typing import Protocol


def rows():
    yield 1


def straight(xs: list[int]):
    it = (x for x in xs)
    print(list(it))
    print(sum(it))  # MUT106 []


def generator_function():
    it = rows()
    print(list(it))
    print(sum(it))  # MUT106 []


def loops(xs: list[int]):
    it = iter(xs)
    for x in it:
        print(x)
    for x in it:  # MUT106 []
        print(x)


def repeated(xs: list[int], ys: list[int]):
    it = iter(xs)
    for y in ys:
        for x in it:  # MUT106 []
            print(x, y)


def wrapped(xs: list[int]):
    it = iter(xs)
    print(sorted(it, key=lambda x: x))
    print(list(enumerate(it, start=1)))  # MUT106 []


def file_again(path):
    with open(path) as f:
        it = map(str, f)
        print(list(it))
        f.seek(0)
        print(list(it))  # MUT106 [may-give-items-again]


def any_iterable(xs):
    it = iter(xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def annotated(it: Iterator[int]):
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def branch(xs: list[int], c):
    it = iter(xs)
    if c:
        print(list(it))
    print(list(it))  # MUT106 [not-on-every-path]


def caught(xs: list[str]):
    it = iter(xs)
    try:
        for x in it:
            print(int(x))
    except ValueError:
        print("bad")
    print(list(it))  # MUT106 [not-on-every-path]


def raised(xs: list[int]):
    it = iter(xs)
    try:
        print(sum(it))
    except ValueError:
        raise
    print(list(it))  # MUT106 []


def heads(xs: list[int], n):
    it = iter(xs)
    print(heapq.nlargest(n, it))
    print(list(it))  # MUT106 [may-end-early]


def stops(xs: list[Iterator[int]]):
    it = iter(xs)
    print(list(map(next, it)))
    print(list(it))  # MUT106 [may-end-early]


def stops_def(xs: list[Iterator[int]]):
    def head(x):
        return next(x)

    it = map(head, xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def stops_partial(xs: list[Iterator[int]]):
    it = map(functools.partial(next), xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


class Bad:
    def __str__(self):
        raise StopIteration


def item_methods():
    it = map(str, [Bad(), 1])
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def item_truth(xs: list[Bad]):
    it = iter(xs)
    print(list(filter(None, it)))
    print(list(it))  # MUT106 [may-end-early]


def builtin_items():
    it = map(str, range(3))
    print(list(it))
    print(list(it))  # MUT106 []


def builtin_truth():
    it = filter(None, "abc")
    print(list(it))
    print(list(it))  # MUT106 []


def met(xs: list[int]):
    it = iter(xs)
    print({1}.intersection(it))
    print(list(it))  # MUT106 [may-end-early]


def joined_set(xs: list[int]):
    it = iter(xs)
    print(list(it))
    for x in {4}.union(it):  # MUT106 [takes-other-items]
        print(x)


def keyed(xs: list[tuple[str, int]]):
    it = iter(xs)
    print(dict(it))
    print(dict(it, key=4))  # MUT106 [takes-other-items]


def started(xs: list[list[int]]):
    it = iter(xs)
    print(sum(it, start=[]))
    print(sum(it, start=[4]))  # MUT106 [may-end-early, takes-other-items]


def joined(xs: list[str]):
    it = iter(xs)
    print(",".join(it))
    print(",".join(it))  # MUT106 []


def sentinel(f):
    it = iter(f, 3)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def no_sentinel(f):
    it = iter(f, *())
    print(list(it))
    f.seek(0)
    print(list(it))  # MUT106 [may-give-items-again]


def one_return():
    it = iter([1, 2])
    try:
        values = []
    except Exception:
        return list(it)
    print(values)
    return list(it)


def merged(xs: list[int]):
    it = iter(xs)
    print(list(heapq.merge(it, key=lambda x: x)))
    print(list(it))  # MUT106 [may-end-early]


def merged_root(xs: list[int]):
    it = heapq.merge(xs, xs, key=lambda x: x)
    print(list(it))
    print(list(it))  # MUT106 []


def once_in_loop(xs: list[int], ys: list[int]):
    it = iter(xs)
    for i in ys:
        if i == 0:
            print(list(it))  # MUT106 [not-every-iteration]


def left(xs: list[int], ys: list[int]):
    it = iter(xs)
    for i in ys:
        print(list(it))  # MUT106 [not-on-every-path]
        if i:
            break


def exits(xs: list[int], ys: list[int]):
    it = iter(xs)
    for y in ys:
        print(list(it), y)  # MUT106 [not-on-every-path]
        sys.exit(1)


def refuses(xs: list[int], ys: list[int]):
    it = iter(xs)
    for y in ys:
        print(list(it), y)  # MUT106 [not-on-every-path]
        if y:
            raise ValueError(y)


def finishes(xs: list[int], ys: list[int]):
    it = iter(xs)
    for y in ys:
        try:
            print(list(it), y)  # MUT106 []
        finally:
            print(y)


def raises_again(xs: list[int]):
    it = iter(xs)
    try:
        print(xs[0])
    except IndexError:
        for i in range(2):
            print(list(it))  # MUT106 [not-on-every-path]
            if not i:
                raise


def bound_on_one_way(xs: list[int], c):
    it = iter(xs)
    print(list(it))
    try:
        if c:
            it = iter([3])
            return
    finally:
        print(list(it))  # MUT106 [not-on-every-path]


def list_on_one_way(xs: list[int], c):
    it = iter(xs)
    print(list(it))
    try:
        if c:
            it = [3]
            return
    finally:
        print(list(it))  # MUT106 [not-on-every-path]


def twice_in_a_copy(xs: list[int], c):
    it = iter(xs)
    try:
        if c:
            return
    finally:
        print(list(it))
        print(list(it))  # MUT106 [not-on-every-path]


def closed_between(xs: list[int]):
    it = iter(xs)
    g = (x for x in it)
    g.close()
    print(list(g))
    print(list(it))  # MUT106 [may-end-early]


def begun(xs: list[list[int]]):
    it = iter(xs)
    g = (y for x in it for y in x)
    print(next(g))
    print(list(it))
    print(list(g))  # MUT106 [takes-other-items]


def counted_from(xs: list[int]):
    it = iter(xs)
    print(list(enumerate(it, 1)))
    print(list(enumerate(it, 1)))  # MUT106 []


def enumerator(xs: list[int]):
    it = enumerate(xs, 1)
    print(list(it))
    print(list(it))  # MUT106 []


def product_repeat(xs: list[int], n):
    it = iter(xs)
    print(list(itertools.product(it, repeat=n)))
    print(list(it))  # MUT106 [may-end-early]


def accumulated(xs: list[int]):
    it = itertools.accumulate(xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def unpacked(xs: list[int]):
    it = iter(xs)
    a, b = it
    print(a, b)
    print(list(it))  # MUT106 []


class Base:
    def rows(self):
        yield 1


class Sub(Base):
    def rows(self):
        return iter([1])


class Alone:
    def rows(self):
        yield 1


def alone(b: Alone):
    it = b.rows()
    print(list(it))
    print(list(it))  # MUT106 []


def keep(f):
    return f


def other(f):
    return lambda: iter(int, 1)


@other
def replaced():
    yield 1


def decorated():
    it = replaced()
    print(list(it))
    print(list(it))


def drain(it):
    for x in it:
        print(x)


def helper(xs: list[int]):
    it = zip(range(3), xs)
    drain(it)
    print(list(it))  # MUT106 [may-end-early]


def helper_second(xs: list[int]):
    it = (x for x in xs)
    print(list(it))
    drain(it)  # MUT106 [takes-other-items]


def dead(xs: list[int]):
    it = iter(xs)
    print(list(it))
    if False:
        print(list(it))


def refused(xs: list[int], ys: list[int]):
    it = iter(xs)
    for y in ys:
        try:
            print(list(it), y)  # MUT106 [not-every-iteration]
        except ValueError:
            continue


def each_side(xs: list[int], c):
    it = iter(xs)
    if c:
        print(list(it))
    else:
        print(set(it))
    print(list(it))  # MUT106 [not-on-every-path]


def cond_then_sure(xs: list[int], c):
    it = iter(xs)
    if c:
        print(list(it))
    print(set(it))  # MUT106 [not-on-every-path]
    print(list(it))  # MUT106 []


def counted(xs: dict[str, int]):
    it = reversed(xs)
    print(Counter(it) == Counter(xs))
    print(all(it))  # MUT106 []


def queue(xs: tuple[int, ...]):
    it = iter(xs)
    q = deque(it, maxlen=3)
    q.extend(it)  # MUT106 [may-end-early, takes-other-items]


async def agen():
    yield 1


async def asynchronous():
    it = agen()
    async for x in it:
        print(x)
    print([x async for x in it])  # MUT106 []


def grouped(xs: list[int]):
    it = iter(xs)
    print([list(g) for _, g in itertools.groupby(it)])
    print(list(it))  # MUT106 [may-end-early]


def star(xs: list[list[int]]):
    it = zip(*xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def literal():
    it = iter({"a": 1})
    print(list(it))
    print(list(it))  # MUT106 []


def text():
    it = enumerate("abc")
    print(list(it))
    print(list(it))  # MUT106 []


def attribute_function(xs: list[Base]):
    it = map(lambda x: x.name, xs)
    print(list(it))
    print(list(it))  # MUT106 [may-give-items-again]


def spent_below(xs: list[int]):
    it = (x for x in xs)
    e = enumerate(it)
    print(list(e))
    print(list(e))  # MUT106 []


def inner_may_not_run(xs: list[int], n: int):
    it = (x for x in xs)
    for i in range(2):
        for j in range(n):
            for x in it:  # MUT106 [not-every-iteration]
                print(x)
            break


def two_iterators(xs: list[int], ys: list[int]):
    it = (x for x in xs)
    print(list(it))
    print(list(itertools.chain(it, ys)))  # MUT106 [takes-other-items]


def cleaned(xs: list[str]):
    it = iter(xs)
    try:
        for x in it:
            print(int(x))
    finally:
        print(list(it))  # MUT106 [not-on-every-path]


def closed(xs: list[int]):
    it = iter(xs)
    try:
        yield from it
    finally:
        print(list(it))  # MUT106 [not-on-every-path]


def suppressed(xs: list[str]):
    it = iter(xs)
    with contextlib.suppress(ValueError):
        print(list(map(int, it)))
    print(list(it))  # MUT106 [may-end-early, not-on-every-path]


def rewound(path):
    with open(path) as f:
        it = itertools.chain(f)
        print(list(it))
        f.seek(0)
        print(list(it))  # MUT106 []


if functools:

    def either():
        yield 1

else:

    def either():
        yield 2


def bound_twice():
    it = either()
    print(list(it))
    print(list(it))  # MUT106 [incomplete-targets]


class Source(Protocol):
    def rows(self): ...


def protocol(b: Source):
    it = b.rows()
    print(list(it))
    print(list(it))
"##;

#[test]
fn each_report_records_the_premises_it_leaves_open() {
    let p = Project::new("iterator_certainty");
    p.write("app.py", PASSES);
    let expected: Vec<String> = (PASSES.lines().zip(1..))
        .filter_map(|(line, n)| Some(format!("{n} {}", line.split_once("# MUT106 ")?.1)))
        .collect();
    assert_eq!(open_causes(&p), expected);
}

/// A function called between the passes may bind any name of the module again, here the one between
/// the reported iterator and its first pass.
#[test]
fn a_module_name_a_function_binds_again_may_hold_another_iterator() {
    let p = Project::new("iterator_certainty_module");
    p.write(
        "app.py",
        "it = iter([1, 2])\nwrapper = enumerate(it)\n\n\ndef refill():\n    global wrapper\n    wrapper = enumerate([])\n\n\nrefill()\nprint(list(wrapper))\nprint(list(it))\n",
    );
    assert_eq!(open_causes(&p), ["12 [may-give-items-again]"]);
}

/// A subclass of `list` anywhere in the project may iterate in its own way, and an annotation
/// takes its instances.
#[test]
fn a_project_subclass_with_its_own_iterator_opens_the_containers_it_may_stand_for() {
    let p = Project::new("iterator_certainty_subclass");
    p.write(
        "app.py",
        "def report(rows: list[int]):\n    it = iter(rows)\n    print(list(it))\n    print(list(it))\n",
    );
    p.write("own.py", "class Own(list):\n    pass\n");
    assert_eq!(open_causes(&p), ["4 []"]);
    p.write(
        "own.py",
        "class Own(list):\n    def __iter__(self):\n        return open(\"rows\")\n",
    );
    assert_eq!(open_causes(&p), ["4 [may-give-items-again]"]);
}

#[test]
fn the_message_says_what_a_pass_over_other_items_too_gets() {
    let p = Project::new("iterator_certainty_message");
    p.write(
        "app.py",
        "from itertools import chain\n\n\ndef report(rows: list[int]):\n    it = iter(rows)\n    print(list(it))\n    print(list(it))\n    print(list(chain(it, rows)))\n",
    );
    let (code, stdout, stderr) =
        p.heki(&["check", "--select", "MUT106", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let messages: Vec<&str> = (reports.iter().map(|r| r["message"].as_str().unwrap())).collect();
    assert_eq!(
        messages,
        [
            "`it` is a single-pass iterator already consumed at line 6, so this pass sees no items",
            "`it` is a single-pass iterator already consumed at line 6, so this pass gets no items from it",
        ]
    );
}
