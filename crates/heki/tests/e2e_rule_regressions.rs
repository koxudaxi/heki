//! Regressions from the hand review of the open-source corpus before the first preview: every
//! false-positive shape and every piece of advice that could not be followed, each with the
//! true positive next to it (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(line, qualname, message)` of every diagnostic of `rule`.
fn reports(p: &Project, rule: &str) -> Vec<(u64, String, String)> {
    reports_with(p, rule, "message")
}

/// `(line, qualname, help)` of every diagnostic of `rule`.
fn helps(p: &Project, rule: &str) -> Vec<(u64, String, String)> {
    reports_with(p, rule, "help")
}

/// `rule` is a code with its tier ([`common::with_tier`]): `EFF101` for the exact reports of the
/// rule, `EFF101 [heuristic]` for its heuristic ones.
fn reports_with(p: &Project, rule: &str, field: &str) -> Vec<(u64, String, String)> {
    let code = common::code_of(rule);
    diagnostics(p, &["--select", code])
        .iter()
        .filter(|d| {
            assert_eq!(d["rule_code"], code, "{d:#}");
            common::tiered_code(d) == rule
        })
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d[field].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// `(line, qualname)` of every diagnostic of `rule`.
fn lines(p: &Project, rule: &str) -> Vec<(u64, String)> {
    reports(p, rule)
        .into_iter()
        .map(|(line, qualname, _)| (line, qualname))
        .collect()
}

fn at(line: u64, qualname: &str) -> (u64, String) {
    (line, qualname.to_owned())
}

// ======================================================================= OPT113: all pairs

/// R02 and R03: loops that need every pair are no joins. The pairs
/// whose keys differ do work of their own (an `else`, an `assert` that raises, statements a
/// matching pair skips with `break`); an index of the inner collection would skip them.
const ALL_PAIRS: &str = r#"def check_pairs(models: list) -> None:
    for i, a in enumerate(models):
        for j, b in enumerate(models):
            if i == j:
                assert a == b
            else:
                assert a != b


def check_all_equal(models: list, wrap) -> None:
    for m1 in models:
        for m2 in models:
            assert m1 == m2
            assert wrap(m1) == wrap(m2)


def only_assert(models: list) -> None:
    for m1 in models:
        for m2 in models:
            assert m1 == m2


def grid(x_vars, y_vars, axes):
    for j, x_var in enumerate(x_vars):
        for i, y_var in enumerate(y_vars):
            ax = axes[i, j]
            if x_var == y_var:
                print(ax.bounds)
            else:
                x, y = ax.offsets()
                print(x, y)


def logs_misses(orders, customers):
    for order in orders:
        for customer in customers:
            if order.customer_id == customer.id:
                order.customer = customer
                break
            print(customer)


def matches_only(models: list) -> None:
    for i, a in enumerate(models):
        for j, b in enumerate(models):
            if i == j:
                print(a, b)


def collects_matches(models: list) -> list:
    out = []
    for m1 in models:
        for m2 in models:
            if m1 == m2:
                out.append(m2)
    return out


def else_continues(A, B):
    for a in A:
        for b in B:
            if a.k == b.k:
                print(a)
            else:
                continue


def then_runs_more(A, B):
    for a in A:
        for b in B:
            if a.k == b.k and b.ok:
                print(a)
            print(b)


def conjunction_else(A, B):
    for a in A:
        for b in B:
            if a.k == b.k and b.ok:
                print(a)
            else:
                print(b)


def attach(orders, customers):
    for order in orders:
        for customer in customers:
            if order.customer_id == customer.id:
                order.customer = customer
                break
"#;

#[test]
fn opt113_does_not_take_all_pairs_loops_for_joins() {
    let p = Project::new("regr_opt113_all_pairs");
    p.write("pairs.py", ALL_PAIRS);
    // Reported: joins whose mismatches do nothing (also an `else: continue`, statements every
    // pair runs after the `if`, an `and` with nothing on its false side). Not reported: an
    // `else` doing work, `assert`s (with and without statements after them), statements only a
    // mismatch runs (the match `break`s), and an `and` whose `else` does work.
    assert_eq!(
        lines(&p, "OPT113"),
        vec![
            at(46, "matches_only"),
            at(54, "collects_matches"),
            at(62, "else_continues"),
            at(71, "then_runs_more"),
            at(88, "attach"),
        ]
    );
}

/// A `set` of `dict`s cannot be built.
/// When the keys are known to be unhashable, the advice indexes a hashable form of them; when
/// nothing is known about them (unannotated parameters), the plain advice stays.
const KEYS: &str = r#"def dict_rows(A):
    rows = [{"id": 1}, {"id": 2}, {"id": 3}, {"id": 4}, {"id": 5}, {"id": 6}, {"id": 7}, {"id": 8}, {"id": 9}, {"id": 10}, {"id": 11}, {"id": 12}, {"id": 13}, {"id": 14}, {"id": 15}, {"id": 16}, {"id": 17}]
    for a in A:
        for r in rows:
            if a == r:
                print(a)


def typed(A, B):
    for a in A:
        for b in B:
            tags: list[str] = b.tags
            if a.tags == tags:
                print(a)


def unknown(actual, expected):
    for expected_item in expected:
        for actual_item in actual:
            if actual_item == expected_item:
                break


def scalar_rows(A):
    rows = [1, 2, 3]
    for a in A:
        for r in rows + rows:
            if a == r:
                print(a)
"#;

#[test]
fn opt113_does_not_advise_an_index_of_unhashable_keys() {
    let p = Project::new("regr_opt113_keys");
    p.write("keys.py", KEYS);
    let found = reports(&p, "OPT113");
    let messages: Vec<&str> = found.iter().map(|(_, _, m)| m.as_str()).collect();
    assert_eq!(
        messages,
        vec![
            "nested loops join `A` and `rows` on `a == r`",
            "nested loops join `A` and `B` on `a.tags == tags`",
            "nested loops join `expected` and `actual` on `actual_item == expected_item`",
            "nested loops join `A` and `rows + rows` on `a == r`",
        ],
        "{found:#?}"
    );
    let found = helps(&p, "OPT113");
    let advice: Vec<&str> = found.iter().map(|(_, _, h)| h.as_str()).collect();
    assert_eq!(
        advice,
        vec![
            "`r` is an unhashable `dict`, so index `rows` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop",
            "`tags` is an unhashable `list`, so index `B` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop",
            "if the keys are hashable, build a `set` of `actual` before the outer loop",
            "if the keys are hashable, group the elements of `rows + rows` by value in a `dict` (value → list of equal elements) before the outer loop, then read each outer key with `.get(key, [])` so that a key with no element keeps its empty list",
        ],
        "{found:#?}"
    );
}

// ============================================================ OPT113: membership in the item

const MEMBERSHIP: &str = r#"
class Bag:
    def __contains__(self, x):
        return True


def unused_refs(models: list[set[str]], refs: list[str]) -> list[str]:
    out = []
    for ref in refs:
        for refs_of in models:
            if ref in refs_of:
                break
        else:
            out.append(ref)
    return out


def holders(models: list[set[str]], refs: list[str]) -> list[set[str]]:
    out = []
    for ref in refs:
        for refs_of in models:
            if ref in refs_of:
                out.append(refs_of)
    return out


def custom(bags: list[Bag], refs: list[str]) -> int:
    n = 0
    for ref in refs:
        for bag in bags:
            if ref in bag:
                n += 1
                break
    return n


def reversed_sides(models: list[str], refs: list[set[str]]) -> int:
    n = 0
    for ref in refs:
        for model in models:
            if model in ref:
                n += 1
                break
    return n


def not_in(models: list[set[str]], refs: list[str]) -> int:
    n = 0
    for ref in refs:
        for refs_of in models:
            if ref not in refs_of:
                n += 1
                break
    return n


def substrings(models: list[str], refs: list[str]) -> int:
    n = 0
    for ref in refs:
        for model in models:
            if ref in model:
                n += 1
                break
    return n


def in_bytes(blobs: list[bytes | set[int]], refs: list[int]) -> int:
    n = 0
    for ref in refs:
        for blob in blobs:
            if ref in blob:
                n += 1
                break
    return n


def in_lists(rows: list[list[str]], refs: list[str]) -> int:
    n = 0
    for ref in refs:
        for row in rows:
            if ref in row:
                n += 1
                break
    return n


def untyped(rows, refs: list[str]) -> int:
    n = 0
    for ref in refs:
        for row in rows:
            if ref in row:
                n += 1
                break
    return n


class Interval:
    def __init__(self, lo: float, hi: float) -> None:
        self.lo = lo
        self.hi = hi

    def __contains__(self, x: float) -> bool:
        return self.lo <= x <= self.hi


class Window(Interval):
    pass


class Tags(set):
    pass


def count_hits(points: list[float], spans: list[Interval]) -> int:
    n = 0
    for p in points:
        for s in spans:
            if p in s:
                n += 1
    return n


def in_windows(points: list[float], spans: list[Window | set[float]]) -> int:
    n = 0
    for p in points:
        for s in spans:
            if p in s:
                n += 1
    return n


def tagged(names: list[str], groups: list[Tags]) -> int:
    n = 0
    for name in names:
        for tags in groups:
            if name in tags:
                n += 1
                break
    return n
"#;

#[test]
fn opt113_joins_on_membership_in_the_inner_item() {
    let p = Project::new("regr_opt113_membership");
    p.write("scans.py", MEMBERSHIP);
    let found: Vec<(u64, String, String)> = diagnostics(&p, &["--select", "OPT113"])
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
                format!(
                    "{} | {}",
                    d["message"].as_str().unwrap(),
                    d["help"].as_str().unwrap()
                ),
            )
        })
        .collect();
    let item = "index the items of each element of `models` in a `dict` from each item to";
    // `in` finds a substring in a `str` or `bytes` (lines 61 and 71): no index of items finds
    // it. Nor does it find what a class of the project's own `__contains__` accepts (line 31,
    // and the range tests of `Interval` and its subclass, lines 118 and 127): heki cannot show
    // that iterating the class yields those members. A project subclass of `set` that keeps
    // its `__contains__` stays (line 136). The items of a `list` may not hash.
    assert_eq!(
        found,
        vec![
            (
                11,
                "exact".to_owned(),
                format!("each time the loop over `models` runs inside the loop over `refs`, it tests `ref in refs_of` and does nothing else for an item that does not match | {item} the first element holding it before the outer loop, then look each outer key up in it"),
            ),
            (
                22,
                "exact".to_owned(),
                format!("each time the loop over `models` runs inside the loop over `refs`, it tests `ref in refs_of` and does nothing else for an item that does not match | {item} the list of elements holding it before the outer loop, then look each outer key up in it"),
            ),
            (
                81,
                "exact".to_owned(),
                "each time the loop over `rows` runs inside the loop over `refs`, it tests `ref in row` and does nothing else for an item that does not match | if the items of each element of `rows` are hashable, index the items of each element of `rows` in a `dict` from each item to the first element holding it before the outer loop, then look each outer key up in it".to_owned(),
            ),
            // An element of no known type may be a `str` too, so the join stays a guess (line 91).
            (
                91,
                "heuristic".to_owned(),
                "nested loops join `refs` and `rows` on `ref in row` | if each element of `rows` is a `list`, `tuple`, `set`, `frozenset` or `dict` and the items of each element of `rows` are hashable, index the items of each element of `rows` in a `dict` from each item to the first element holding it before the outer loop, then look each outer key up in it".to_owned(),
            ),
            (
                136,
                "heuristic".to_owned(),
                "nested loops join `names` and `groups` on `name in tags` | if each element of `groups` is a `list`, `tuple`, `set`, `frozenset` or `dict` and the items of each element of `groups` are hashable, index the items of each element of `groups` in a `dict` from each item to the first element holding it before the outer loop, then look each outer key up in it".to_owned(),
            ),
        ],
        "{found:#?}"
    );
}

// ======================================================== OPT110 / OPT111: hashing elements

const ELEMENTS: &str = r#"
from dataclasses import dataclass

from outside import Outer


@dataclass
class Row:
    section: str


@dataclass(frozen=True)
class Key:
    name: str


@dataclass(eq=False)
class Ident:
    name: str


@dataclass(unsafe_hash=True)
class Hashed:
    name: str


@dataclass(frozen=True)
class Holder:
    items: list[int]


@dataclass(frozen=True)
class InheritsHolder(Holder):
    name: str


@dataclass(frozen=True)
class OverOutside(Outer):
    name: str


@dataclass(frozen=True)
class AfterProject(Key, object):
    other: str


@dataclass(eq=FLAG)
class Unread:
    name: str


@(dataclass(frozen=True, slots=True) if FLAG else dataclass(frozen=True))
class CondKey:
    name: str


@(dataclass(slots=True) if FLAG else dataclass)
class CondRow:
    section: str


@(dataclass(frozen=True) if FLAG else dataclass)
class CondMixed:
    name: str


class Equal:
    def __eq__(self, other):
        return True


class Hashing:
    def __eq__(self, other):
        return True

    def __hash__(self):
        return 0


class Plain:
    pass


class Derived(Outer):
    pass


def rows(xs: list[Row], picked: list[Row]):
    homes = [x for x in xs if x.section]
    return [x for x in picked if x not in homes]


def keys(xs: list[Key], picked: list[Key]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def idents(xs: list[Ident], picked: list[Ident]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def hashed(xs: list[Hashed], picked: list[Hashed]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def holders(xs: list[Holder], picked: list[Holder]):
    homes = [x for x in xs if x.items]
    return [x for x in picked if x not in homes]


def inherited(xs: list[InheritsHolder], picked: list[InheritsHolder]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def over_outside(xs: list[OverOutside], picked: list[OverOutside]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def after_project(xs: list[AfterProject], picked: list[AfterProject]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def unread(xs: list[Unread], picked: list[Unread]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def cond_keys(xs: list[CondKey], picked: list[CondKey]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def cond_rows(xs: list[CondRow], picked: list[CondRow]):
    homes = [x for x in xs if x.section]
    return [x for x in picked if x not in homes]


def cond_mixed(xs: list[CondMixed], picked: list[CondMixed]):
    homes = [x for x in xs if x.name]
    return [x for x in picked if x not in homes]


def equals(xs: list[Equal], picked: list[Equal]):
    homes = [x for x in xs if x]
    return [x for x in picked if x not in homes]


def hashing(xs: list[Hashing], picked: list[Hashing]):
    homes = [x for x in xs if x]
    return [x for x in picked if x not in homes]


def plains(xs: list[Plain], picked: list[Plain]):
    homes = []
    for x in xs:
        homes.insert(0, x)
    return [x for x in picked if x not in homes]


def lists(xs: list[list[int]], picked: list[list[int]]):
    homes = [x for x in xs if x]
    return [x for x in picked if x not in homes]


def outers(xs: list[Outer], picked: list[Outer]):
    homes = [x for x in xs if x]
    return [x for x in picked if x not in homes]


def extended(a: Key, more: list[Key], picked: list[Key]):
    homes = [a]
    homes.extend(more)
    return [x for x in picked if x not in homes]


def handed(a: Key, picked: list[Key], fill):
    homes = [a]
    fill(homes)
    return [x for x in picked if x not in homes]


def merged(xs: list[Key], given: list[Key], picked: list[Key], flag: bool):
    homes = [x for x in xs] if flag else given
    return [x for x in picked if x not in homes]


def starred(a: Key, more: list[Key], picked: list[Key]):
    homes = [a, *more]
    return [x for x in picked if x not in homes]


def given(xs: list[Key], picked: list[Key]):
    homes = list(xs)
    return [x for x in picked if x not in homes]


def opened(xs, picked: list[Key]):
    homes = [x for x in xs]
    return [x for x in picked if x not in homes]


def derived(xs: list[Derived], picked: list[Derived]):
    homes = []
    for x in xs:
        homes.insert(0, x)
    return [x for x in picked if x not in homes]


def rebuilt(xs: list[Key], a: Key, picked: list[Key], flag: bool):
    homes = []
    for x in xs:
        homes.insert(0, x)
    if flag:
        homes = [a]
    return [x for x in picked if x not in homes]


def classes(xs: list[Key], picked: list[Key]):
    homes = []
    for x in xs:
        homes.insert(0, Key)
    return [x for x in picked if x not in homes]


def either(xs: list[Key], rs: list[Row], picked: list[Key], flag: bool):
    homes = []
    for x in xs:
        homes.insert(0, x if flag else rs[0])
    return [x for x in picked if x not in homes]


def seen(xs: list[Row]):
    out = []
    for x in xs:
        if x not in out:
            out.append(x)
    return out
"#;

#[test]
fn opt110_help_reads_whether_the_elements_hash() {
    let p = Project::new("regr_opt110_elements");
    p.write("elements.py", ELEMENTS);
    let found: Vec<(String, String)> = diagnostics(&p, &["--select", "OPT110,OPT111", "-n"])
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                d["help"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let removed = "a class that sets `__hash__` to `None`: it defines `__eq__` without `__hash__`, or it is a `@dataclass` with `eq` on that is not frozen";
    let no_set = |class: &str, why: &str| {
        format!(
            "no `set` can hold the elements of `homes`: they are `{class}` instances, which do not hash ({why}); keep a `set` of a hashable key of each element instead"
        )
    };
    let set = |class: &str| {
        format!(
            "build `set(homes)` once before the loop [not auto-fixable: the elements of `homes` are `{class}` instances by the annotations, which hash, but the proof that building the `set` cannot raise does not take annotations as given]"
        )
    };
    let help = |q: &str| {
        found
            .iter()
            .find(|(f, _)| f == q)
            .map(|(_, h)| h.as_str())
            .unwrap_or_else(|| panic!("{q}: {found:#?}"))
    };
    assert_eq!(help("rows"), no_set("Row", removed));
    assert_eq!(help("equals"), no_set("Equal", removed));
    // A conditional decorator takes what every branch gives: no `__hash__` when both branches
    // leave `eq` on and the class unfrozen, a hash of the fields when both freeze it.
    assert_eq!(help("cond_rows"), no_set("CondRow", removed));
    assert_eq!(help("lists"), no_set("list", "a mutable builtin container"));
    // A value that is one of two classes, one of which does not hash.
    assert_eq!(help("either"), no_set("Row", removed));
    for (q, class) in [
        ("keys", "Key"),
        ("idents", "Ident"),
        ("hashed", "Hashed"),
        ("hashing", "Hashing"),
        ("plains", "Plain"),
        ("after_project", "AfterProject"),
        ("cond_keys", "CondKey"),
    ] {
        assert_eq!(help(q), set(class), "{q}");
    }
    for q in [
        "holders",
        "over_outside",
        "inherited",
        "unread",
        // One branch freezes the class and the other does not.
        "cond_mixed",
        "outers",
        "extended",
        "handed",
        "starred",
        "given",
        "opened",
        "derived",
        "rebuilt",
        "classes",
    ] {
        let h = help(q);
        assert!(
            h.starts_with("build `set(homes)`") && !h.contains("by the annotations"),
            "{q}: {h}"
        );
    }
    assert!(
        help("seen")
            .starts_with("no `set` can hold the elements of `out`: they are `Row` instances"),
        "{found:#?}"
    );
}

// ================================================================ MUT101: held by reference

/// R13: a cached value that
/// holds an attribute's object itself sees the changes made to it in place; only rebinding the
/// attribute leaves the cache behind. A copy of the attribute, a value computed from it, a
/// `self` method or property that reads it, and `self` handed to other code all can go stale.
const HELD: &str = r#"from functools import cached_property


def summarize(obj):
    return len(obj.items)


class Parser:
    def __init__(self) -> None:
        self._empty: set[str] = set()
        self._patterns: dict[str, str] = {}
        self._engines = ()
        self.items: list[str] = []
        self.other: list[str] = []

    @cached_property
    def context(self) -> dict[str, object]:
        ctx: dict[str, object] = {"empty": self._empty}
        if engines := self._engines:
            ctx["patterns"] = (engines, self._patterns)
        return ctx

    @cached_property
    def view(self) -> list[str]:
        return self.items

    @cached_property
    def collected(self) -> list[object]:
        out = []
        out.append(self.items)
        return out

    @cached_property
    def either(self) -> list[str]:
        return self.items if self.other else []

    def report(self) -> None:
        for where in sorted(self._empty):
            print(where)
        self._empty.clear()
        self._patterns.clear()
        self.items.append("x")
        self.items[0] = "y"

    def reset(self) -> None:
        self._empty = set()
        self.items = []


class Copies:
    def __init__(self) -> None:
        self.items: list[str] = []

    def _count(self) -> int:
        return len(self.items)

    @property
    def size(self) -> int:
        return len(self.items)

    @cached_property
    def unpacked(self) -> tuple[str, ...]:
        return (*self.items,)

    @cached_property
    def with_length(self) -> dict[str, object]:
        return {"items": self.items, "n": len(self.items)}

    @cached_property
    def with_helper(self) -> tuple[object, int]:
        return (self.items, self._count())

    @cached_property
    def with_property(self) -> list[object]:
        return [self.items, self.size]

    @cached_property
    def with_self(self) -> tuple[object, int]:
        return (self.items, summarize(self))

    @cached_property
    def unknown_method(self) -> tuple[object, object]:
        return (self.items, self.missing())

    @cached_property
    def tested(self) -> list[str]:
        return self.items if self.items else []

    @cached_property
    def as_key(self) -> dict[object, int]:
        return {self.items: 1}

    def add(self, x: str) -> None:
        self.items.append(x)
"#;

#[test]
fn mut101_reports_in_place_changes_only_of_attributes_the_cache_derives_from() {
    let p = Project::new("regr_mut101_held");
    p.write("held.py", HELD);
    let found = reports(&p, "MUT101");
    let got: Vec<(u64, &str, &str)> = found
        .iter()
        .map(|(line, qualname, message)| {
            let property = message.rsplit_once("`@cached_property` `").unwrap().1;
            (
                *line,
                qualname.as_str(),
                property.split('`').next().unwrap(),
            )
        })
        .collect();
    // Not reported: the in-place changes of `_empty`, `_patterns`, and `items` in
    // `Parser.report` (a dict display and an item assignment of a tuple holding them, the
    // attribute itself, a list it is appended to, a conditional expression). Reported: their
    // rebindings, and every in-place change a copy, a computed value, a helper, a property, a
    // call with `self`, an unknown method, a truthiness test, or a dict key derives from.
    assert_eq!(
        got,
        vec![
            (46, "Parser.reset", "context"),
            (47, "Parser.reset", "collected"),
            (47, "Parser.reset", "either"),
            (47, "Parser.reset", "view"),
            (94, "Copies.add", "as_key"),
            (94, "Copies.add", "tested"),
            (94, "Copies.add", "unknown_method"),
            (94, "Copies.add", "unpacked"),
            (94, "Copies.add", "with_helper"),
            (94, "Copies.add", "with_length"),
            (94, "Copies.add", "with_property"),
            (94, "Copies.add", "with_self"),
        ],
        "{found:#?}"
    );
}

/// A cached property in one module, the in-place change in a subclass in another: the
/// getter's alias fact travels in its summary.
#[test]
fn mut101_held_attributes_cross_modules() {
    let p = Project::new("regr_mut101_modules");
    let base = |body: &str| {
        format!(
            "from functools import cached_property\n\n\nclass Base:\n    def __init__(self):\n        self.items = []\n\n    @cached_property\n    def view(self):\n        return {body}\n"
        )
    };
    p.write("pkg/__init__.py", "")
        .write("pkg/base.py", &base("self.items"))
        .write(
            "pkg/derived.py",
            "from pkg.base import Base\n\n\nclass Derived(Base):\n    def push(self, x):\n        self.items.append(x)\n",
        );
    assert_eq!(lines(&p, "MUT101"), vec![]);
    p.write("pkg/base.py", &base("list(self.items)"));
    assert_eq!(lines(&p, "MUT101"), vec![at(6, "Derived.push")]);
}

/// A getter that calls a `self` method for what it does (`self.finalize()`, result discarded)
/// and returns the attribute itself: the call reaches the cached value only through what it
/// writes. When it writes nothing the getter reads, the in-place changes of the returned
/// attribute are seen; when the getter reads what it writes (`_names`, `finalized`), the call
/// may have derived that from the attribute, and they are reported.
const DISCARDED: &str = r#"from functools import cached_property


def note(message):
    print(message)


class Registry:
    def __init__(self):
        self.finalized = False
        self._tasks = {}
        self._names = []

    def finalize(self):
        if not self.finalized:
            self.finalized = True
            for task in self._tasks.values():
                print(task)

    def _index(self):
        self._names = sorted(self._tasks)

    @cached_property
    def tasks(self):
        self.finalize()
        return self._tasks

    @cached_property
    def indexed(self):
        self._index()
        return (self._tasks, self._names)

    @cached_property
    def with_state(self):
        self.finalize()
        return (self._tasks, self.finalized)

    @cached_property
    def summary(self):
        names = self._index()
        return (self._tasks, names)

    def _names_of(self):
        for name in self._tasks:
            yield name

    @cached_property
    def noted(self):
        note("tasks")
        self._names_of()
        return self._tasks

    def register(self, name, task):
        self._tasks[name] = task
"#;

#[test]
fn mut101_getters_calling_self_methods_for_their_effects() {
    let p = Project::new("regr_mut101_discarded");
    p.write("registry.py", DISCARDED);
    let found = reports(&p, "MUT101");
    let got: Vec<(u64, &str, &str)> = found
        .iter()
        .map(|(line, qualname, message)| {
            let property = message.rsplit_once("`@cached_property` `").unwrap().1;
            (
                *line,
                qualname.as_str(),
                property.split('`').next().unwrap(),
            )
        })
        .collect();
    // Not reported: `register` for `tasks`, and for `noted`, whose calls run nothing that
    // reaches the value (a function on no `self`, a generator method's body runs only when its
    // result is iterated). Reported: `register` for the getters that read what their discarded
    // call writes (`indexed`, `with_state`) or use its result (`summary`).
    assert_eq!(
        got,
        vec![
            (16, "Registry.finalize", "with_state"),
            (21, "Registry._index", "indexed"),
            (54, "Registry.register", "indexed"),
            (54, "Registry.register", "summary"),
            (54, "Registry.register", "with_state"),
        ],
        "{found:#?}"
    );
}

/// A getter returning an instance of a project class it constructs with the attribute
/// (`AdjView(self._adj)`): the instance holds the attribute's object itself when the `__init__`
/// the construction runs, the class's own or one it inherits, stores that parameter into an
/// attribute and uses it for nothing else, so an in-place change is seen through the cached
/// value. The classes are in another module.
const VIEWS: &str = r#"class AdjView:
    def __init__(self, d):
        self._d = d

    def items(self):
        return self._d.items()


class CopyView:
    def __init__(self, d):
        self._d = dict(d)


class SizedView:
    def __init__(self, d):
        self._n = len(d)
        self._d = d


class SubView(AdjView):
    pass


class DeepSubView(SubView):
    def keys(self):
        return self._d.keys()


class SlotView:
    __slots__ = ("_d",)

    def __init__(self, d):
        self._d = d


class SlotSubView(SlotView):
    __slots__ = ()


class CopySubView(CopyView):
    pass


class AllocatedBase:
    def __init__(self, d):
        self._d = d


class AllocatedSubView(AllocatedBase):
    def __new__(cls, d):
        obj = super().__new__(cls)
        obj.n = len(d)
        return obj


class DescribedBase:
    def __init__(self, d):
        self._d = d


class MixedBase:
    def __init__(self, d):
        self._d = d


class MixedView(dict, MixedBase):
    pass


class ReplacedView:
    def __init__(self, d):
        self._d = d
        self._d = dict(self._d)


class AllocatedView:
    def __new__(cls, d):
        obj = super().__new__(cls)
        obj.n = len(d)
        return obj

    def __init__(self, d):
        self._d = d

    def items(self):
        return self._d.items()


class Copying:
    def __set_name__(self, owner, name):
        self.name = "_" + name

    def __get__(self, obj, owner=None):
        return getattr(obj, self.name)

    def __set__(self, obj, value):
        setattr(obj, self.name, dict(value))


class DescribedView:
    _d = Copying()

    def __init__(self, d):
        self._d = d

    def items(self):
        return self._d.items()


class DescribedSubView(DescribedBase):
    _d = Copying()

    def items(self):
        return self._d.items()


def copying_init(init):
    def wrapped(self, d):
        init(self, dict(d))

    return wrapped


class DecoratedView:
    @copying_init
    def __init__(self, d):
        self._d = d

    def items(self):
        return self._d.items()


class CopyingMeta(type):
    def __call__(cls, d):
        return super().__call__(dict(d))


class MetaView(metaclass=CopyingMeta):
    def __init__(self, d):
        self._d = d

    def items(self):
        return self._d.items()


class MetaSubView(MetaView):
    pass
"#;

fn view_getter(class: &str, getter: &str, writer: &str) -> String {
    format!(
        "\n\nclass {class}:\n    def __init__(self):\n        self._adj = {{}}\n\n    @cached_property\n    def adj(self):\n{getter}\n\n    def add_node(self, n):\n{writer}\n\n    def edges(self):\n        return list(self.adj.items())\n"
    )
}

#[test]
fn mut101_cached_values_constructed_with_the_attribute_itself() {
    let p = Project::new("regr_mut101_constructed");
    let in_place = "        self._adj[n] = {}";
    let mut graph = String::from(
        "from functools import cached_property\nfrom types import MappingProxyType\n\nfrom pkg.views import AdjView, AllocatedSubView, AllocatedView, CopySubView, CopyView, DecoratedView, DeepSubView, DescribedSubView, DescribedView, MetaSubView, MetaView, MixedView, ReplacedView, SizedView, SlotSubView, SubView\n",
    );
    for (class, getter, writer) in [
        ("Held", "        return AdjView(self._adj)", in_place),
        ("Copied", "        return CopyView(self._adj)", in_place),
        ("Sized", "        return SizedView(self._adj)", in_place),
        (
            "Library",
            "        return MappingProxyType(self._adj)",
            in_place,
        ),
        ("Inherited", "        return SubView(self._adj)", in_place),
        ("Deep", "        return DeepSubView(self._adj)", in_place),
        ("Slotted", "        return SlotSubView(self._adj)", in_place),
        (
            "CopiedBase",
            "        return CopySubView(self._adj)",
            in_place,
        ),
        (
            "AllocatedSub",
            "        return AllocatedSubView(self._adj)",
            in_place,
        ),
        (
            "DescribedSub",
            "        return DescribedSubView(self._adj)",
            in_place,
        ),
        ("Mixed", "        return MixedView(self._adj)", in_place),
        ("MetaSub", "        return MetaSubView(self._adj)", in_place),
        (
            "Replaced",
            "        return ReplacedView(self._adj)",
            in_place,
        ),
        (
            "Allocated",
            "        return AllocatedView(self._adj)",
            in_place,
        ),
        (
            "Described",
            "        return DescribedView(self._adj)",
            in_place,
        ),
        (
            "Decorated",
            "        return DecoratedView(self._adj)",
            in_place,
        ),
        ("Meta", "        return MetaView(self._adj)", in_place),
        ("Keyword", "        return AdjView(d=self._adj)", in_place),
        (
            "Used",
            "        view = AdjView(self._adj)\n        view.items()\n        return view",
            in_place,
        ),
        (
            "Rebound",
            "        return AdjView(self._adj)",
            "        self._adj = {}",
        ),
    ] {
        graph.push_str(&view_getter(class, getter, writer));
    }
    // Two definitions of one getter: the attribute is held only where both hold it.
    graph.push_str("\n\nclass Twice:\n    def __init__(self):\n        self._adj = {}\n\n    if FLAG:\n\n        @cached_property\n        def adj(self):\n            return AdjView(self._adj)\n\n    else:\n\n        @cached_property\n        def adj(self):\n            return CopyView(self._adj)\n\n    def add_node(self, n):\n        self._adj[n] = {}\n");
    graph = graph.replace(
        "from types import MappingProxyType\n",
        "from types import MappingProxyType\n\nimport os\n\nFLAG = os.name == \"nt\"\n",
    );
    p.write("pkg/__init__.py", "")
        .write("pkg/views.py", VIEWS)
        .write("pkg/graph.py", &graph);
    // Not reported: `Held`, and subclasses running the `__init__` of a base that holds the
    // object, through one or two levels, with empty `__slots__` too. Reported: a constructor
    // that copies the object or reads it (`dict(d)`, `len(d)`), also inherited, a library class,
    // a keyword argument (a parameter heki does not bind here), a getter using the instance
    // itself, a rebinding, an `__init__` that binds the attribute again to a copy, a `__new__`
    // that reads the argument, also in a subclass, a descriptor whose `__set__` stores a copy,
    // also bound by a subclass under the name its base's `__init__` stores, a library base
    // before the project base along the MRO (`dict.__init__` runs, and copies), an `__init__`
    // whose decorator replaces it with a function handing it a copy, and a metaclass whose
    // `__call__` does so, also inherited.
    let writers: Vec<(u64, String)> =
        [lines(&p, "MUT101"), lines(&p, "MUT101 [heuristic]")].concat();
    let mut writers: Vec<String> = writers.into_iter().map(|(_, q)| q).collect();
    writers.sort();
    let expected = [
        "Allocated",
        "AllocatedSub",
        "CopiedBase",
        "Copied",
        "Decorated",
        "Described",
        "DescribedSub",
        "Keyword",
        "Library",
        "Meta",
        "MetaSub",
        "Mixed",
        "Rebound",
        "Replaced",
        "Sized",
        "Twice",
        "Used",
    ];
    let mut wanted: Vec<String> = expected.iter().map(|c| format!("{c}.add_node")).collect();
    wanted.sort();
    assert_eq!(writers, wanted);
    // `MUT111` reports the readers of the values those writes leave stale, and none of a held
    // one (`Twice` has no reader).
    let readers: Vec<(u64, String)> =
        [lines(&p, "MUT111"), lines(&p, "MUT111 [heuristic]")].concat();
    let mut readers: Vec<String> = readers.into_iter().map(|(_, q)| q).collect();
    readers.sort();
    let mut wanted: Vec<String> = (expected.iter())
        .filter(|c| **c != "Twice")
        .map(|c| format!("{c}.edges"))
        .collect();
    wanted.sort();
    assert_eq!(readers, wanted);
}

/// View classes deriving from the collection ABCs, `abc.ABC` and `Generic`, which define no
/// `__new__`, `__setattr__` or descriptor of the stored name, and counter-shapes.
const ABC_VIEWS: &str = r#"import abc
import typing
from collections.abc import (
    Container,
    Iterable,
    Mapping,
    MutableMapping,
    MutableSequence,
    MutableSet,
    Sequence,
    Set,
    Sized,
)

K = typing.TypeVar("K")
V = typing.TypeVar("V")


class MapView(Mapping):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class SlotMapView(Mapping):
    __slots__ = ("_d",)

    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class SubMapView(SlotMapView):
    __slots__ = ()

    def first(self):
        return next(iter(self._d))


class DeepMapView(SubMapView):
    __slots__ = ()


class EqMapView(MapView):
    def __eq__(self, other):
        return self._d == other

    def __hash__(self):
        return id(self._d)


class MutMapView(MutableMapping):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __setitem__(self, k, v):
        self._d[k] = v

    def __delitem__(self, k):
        del self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class SeqView(Sequence):
    def __init__(self, items):
        self._items = items

    def __getitem__(self, i):
        return self._items[i]

    def __len__(self):
        return len(self._items)


class MutSeqView(MutableSequence):
    def __init__(self, items):
        self._items = items

    def __getitem__(self, i):
        return self._items[i]

    def __setitem__(self, i, v):
        self._items[i] = v

    def __delitem__(self, i):
        del self._items[i]

    def __len__(self):
        return len(self._items)

    def insert(self, i, v):
        self._items.insert(i, v)


class SetView(Set):
    def __init__(self, s):
        self._s = s

    def __contains__(self, x):
        return x in self._s

    def __iter__(self):
        return iter(self._s)

    def __len__(self):
        return len(self._s)


class MutSetView(MutableSet):
    def __init__(self, s):
        self._s = s

    def __contains__(self, x):
        return x in self._s

    def __iter__(self):
        return iter(self._s)

    def __len__(self):
        return len(self._s)

    def add(self, x):
        self._s.add(x)

    def discard(self, x):
        self._s.discard(x)


class IterView(Iterable):
    def __init__(self, items):
        self._items = items

    def __iter__(self):
        return iter(self._items)


class ContView(Container):
    def __init__(self, items):
        self._items = items

    def __contains__(self, x):
        return x in self._items


class LenView(Sized):
    def __init__(self, items):
        self._items = items

    def __len__(self):
        return len(self._items)


class TypingView(typing.Mapping[str, int]):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class GenericView(Mapping, typing.Generic[K, V]):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class AbcView(abc.ABC):
    def __init__(self, d):
        self._d = d


class CopyMapView(Mapping):
    def __init__(self, d):
        self._d = dict(d)

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class HookMapView(Mapping):
    def __init__(self, d):
        self._d = d

    def __setattr__(self, name, value):
        object.__setattr__(self, name, dict(value))

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class SubHookMapView(HookMapView):
    pass


class NewBaseView(Mapping):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class NewMapView(NewBaseView):
    def __new__(cls, d):
        d.setdefault("seen", True)
        return super().__new__(cls)


class DictBaseView(Mapping):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class DictMapView(dict, DictBaseView):
    pass


class SnapMapView(Mapping):
    def __init__(self, d):
        self._d = d
        self._snapshot = dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]

    def __iter__(self):
        return iter(self._snapshot)

    def __len__(self):
        return len(self._snapshot)


class PlainSnapView:
    def __init__(self, d):
        self._d = d
        self._snapshot = dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]


class AliasSnapView:
    def __init__(self, d):
        self._d = d
        view = self
        self._keys = [k for k in view._d]

    def __getitem__(self, i):
        return self._keys[i]


class PropertySnapView(Mapping):
    def __init__(self, d):
        self._d = d
        self._snapshot = self.copied

    @property
    def copied(self):
        return dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]

    def __iter__(self):
        return iter(self._snapshot)

    def __len__(self):
        return len(self._snapshot)


class SetterSnapView(Mapping):
    def __init__(self, d):
        self._d = d
        self.refresh = None

    @property
    def refresh(self):
        return self._snapshot

    @refresh.setter
    def refresh(self, value):
        self._snapshot = dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]

    def __iter__(self):
        return iter(self._snapshot)

    def __len__(self):
        return len(self._snapshot)


class CountedView(Mapping):
    def __init__(self, d):
        self._d = d
        self._n = 0
        self._m = self._n

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class CalledView(Mapping):
    def __init__(self, d):
        self._d = d
        self.noop()

    def noop(self):
        pass

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class CheckedView:
    def __init__(self, d):
        self._d = d
        self._validate()
        self._setup()
        self._setup()

    def _validate(self):
        if not isinstance(self._d, dict):
            raise TypeError("a dict is needed")

    def _setup(self):
        self._cache = {}

    def __getitem__(self, k):
        return self._d[k]


class ResetView:
    def __init__(self, d):
        self._d = d
        self._reset()

    def _reset(self):
        self._d = {}

    def __getitem__(self, k):
        return self._d[k]


def reset(view):
    view._d = dict(view._d)


class HelperResetView:
    def __init__(self, d):
        self._d = d
        self._reset()

    def _reset(self):
        reset(self)

    def __getitem__(self, k):
        return self._d[k]


class CopyCallView:
    def __init__(self, d):
        self._d = d
        self._snapshot = self._copy()

    def _copy(self):
        return dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]


class MethodSnapView:
    def __init__(self, d):
        self._d = d
        self._refresh()

    def _refresh(self):
        self._snapshot = dict(self._d)

    def __getitem__(self, k):
        return self._snapshot[k]
"#;

#[test]
fn mut101_cached_views_deriving_from_the_collection_abcs() {
    let p = Project::new("regr_mut101_abc_views");
    let in_place = "        self._adj[n] = {}";
    let mut graph = String::from(
        "from functools import cached_property\n\nfrom pkg.views import AbcView, AliasSnapView, CalledView, CheckedView, ContView, CopyCallView, CopyMapView, DeepMapView, DictMapView, EqMapView, CountedView, GenericView, HelperResetView, HookMapView, IterView, LenView, MapView, MethodSnapView, MutMapView, MutSeqView, MutSetView, NewMapView, PlainSnapView, PropertySnapView, ResetView, SeqView, SetView, SetterSnapView, SlotMapView, SnapMapView, SubHookMapView, SubMapView, TypingView\n",
    );
    let classes = [
        "AbcView",
        "AliasSnapView",
        "CalledView",
        "CheckedView",
        "ContView",
        "CopyCallView",
        "CopyMapView",
        "CountedView",
        "DeepMapView",
        "DictMapView",
        "EqMapView",
        "GenericView",
        "HelperResetView",
        "HookMapView",
        "IterView",
        "LenView",
        "MapView",
        "MethodSnapView",
        "MutMapView",
        "MutSeqView",
        "MutSetView",
        "NewMapView",
        "PlainSnapView",
        "PropertySnapView",
        "ResetView",
        "SeqView",
        "SetView",
        "SetterSnapView",
        "SlotMapView",
        "SnapMapView",
        "SubHookMapView",
        "SubMapView",
        "TypingView",
    ];
    for view in classes {
        let getter = format!("        return {view}(self._adj)");
        graph.push_str(&view_getter(&format!("{view}Graph"), &getter, in_place));
    }
    p.write("pkg/__init__.py", "")
        .write("pkg/views.py", ABC_VIEWS)
        .write("pkg/graph.py", &graph);
    // Not reported: a view deriving from a collection ABC (or its `typing` alias, with
    // `Generic` along the MRO), `abc.ABC` or `Generic` that stores the object it is handed,
    // with `__slots__`, through subclasses, and with `__eq__` and `__hash__` of its own.
    // Reported: an `__init__` that copies, a `__setattr__` that stores a copy (also inherited),
    // a `__new__` that reads the argument, and `dict` before the view along the MRO. Each of
    // those derives from a base of its own: a subclass's hook is taken to run on its bases'
    // instances too. Reported as well, with a collection ABC or no base: an `__init__` that
    // reads the attribute it stored the argument in and keeps a copy (`dict(self._d)`), also
    // through an alias of `self` in a comprehension, a method it calls, a property it reads, or
    // a property setter it stores through. A method called on the instance that rebinds the
    // attribute, reads it and keeps something (its result is used), or hands the instance to a
    // function that rebinds it, drops the holding too.
    // A read of another attribute that finds what the instance stores keeps it held, and so do
    // methods that only read or only store other attributes (`noop()`, `_validate()`,
    // `_setup()`).
    let expected = [
        "AliasSnapView",
        "CopyCallView",
        "CopyMapView",
        "DictMapView",
        "HelperResetView",
        "HookMapView",
        "MethodSnapView",
        "NewMapView",
        "PlainSnapView",
        "PropertySnapView",
        "ResetView",
        "SetterSnapView",
        "SnapMapView",
        "SubHookMapView",
    ];
    for (code, method) in [("MUT101", "add_node"), ("MUT111", "edges")] {
        let found: Vec<(u64, String)> =
            [lines(&p, code), lines(&p, &format!("{code} [heuristic]"))].concat();
        let mut found: Vec<String> = found.into_iter().map(|(_, q)| q).collect();
        found.sort();
        let wanted: Vec<String> = (expected.iter())
            .map(|c| format!("{c}Graph.{method}"))
            .collect();
        assert_eq!(found, wanted, "{code}");
    }
}

// ========================================================== MUT101 / MUT107: custom metaclasses

/// A metaclass other than `type` / `abc.ABCMeta` may replace attributes with descriptors when it
/// creates the class: here `_attr_is_on` becomes a property whose setter invalidates `is_on`, so
/// `self._attr_is_on = True` is a descriptor call heki does not see. The write rules stay quiet
/// on such classes and their subclasses; a plain class, an `abc.ABCMeta` class, and one with
/// `metaclass=type` are reported.
const METACLASSES: &str = r#"from abc import ABCMeta
from functools import cached_property


def _attr_property(name):
    def getter(obj):
        return getattr(obj, f"__attr_{name}")

    def setter(obj, value):
        setattr(obj, f"__attr_{name}", value)
        obj.__dict__.pop(name, None)

    return property(getter, setter)


class CachedProperties(type):
    def __init__(cls, name, bases, namespace, **kwargs):
        super().__init__(name, bases, namespace, **kwargs)
        for prop in namespace.get("_cached", ()):
            setattr(cls, f"_attr_{prop}", _attr_property(prop))


class Entity(metaclass=CachedProperties):
    _cached = ("is_on",)

    def __init__(self):
        self._attr_is_on = False

    @cached_property
    def is_on(self):
        return self._attr_is_on

    def __hash__(self):
        return hash(self._attr_is_on)


class Switch(Entity):
    def turn_on(self):
        self._attr_is_on = True


class Plain:
    def __init__(self):
        self._attr_is_on = False

    @cached_property
    def is_on(self):
        return self._attr_is_on

    def __hash__(self):
        return hash(self._attr_is_on)

    def turn_on(self):
        self._attr_is_on = True


class Abstract(metaclass=ABCMeta):
    def __init__(self):
        self._attr_is_on = False

    @cached_property
    def is_on(self):
        return self._attr_is_on

    def turn_on(self):
        self._attr_is_on = True


class Typed(metaclass=type):
    def __init__(self):
        self._attr_is_on = False

    @cached_property
    def is_on(self):
        return self._attr_is_on

    def turn_on(self):
        self._attr_is_on = True
"#;

#[test]
fn mut101_and_mut107_stay_quiet_on_classes_a_metaclass_may_give_descriptors() {
    let p = Project::new("regr_mut101_metaclass");
    p.write("entities.py", METACLASSES);
    assert_eq!(
        lines(&p, "MUT101"),
        vec![
            at(54, "Plain.turn_on"),
            at(66, "Abstract.turn_on"),
            at(78, "Typed.turn_on"),
        ]
    );
    assert_eq!(lines(&p, "MUT107"), vec![at(54, "Plain.turn_on")]);
}

// ======================================== MUT101: a hook bound on the class after its body

/// A class whose write `MUT101` reports, then what the rest of the project does with it.
const PLAIN_SWITCH: &str = r#"from functools import cached_property


def hook(self, name, value):
    print(name, value)


class Plain:
    def __init__(self):
        self._attr_is_on = False

    @cached_property
    def is_on(self):
        return self._attr_is_on

    def __hash__(self):
        return hash(self._attr_is_on)

    def turn_on(self):
        self._attr_is_on = True
"#;

/// A `__setattr__` or `__delattr__` bound on a class after its body, through the class object
/// or a value that may be one, makes the write run code, also under a name built at run time
/// whose ends may be the hook's; a built name that is never a hook's, a name of unknown value
/// (R1: a special method is installed under its own name), and a store under any name through
/// an instance bind nothing Python looks up on the class.
#[test]
fn mut101_stays_quiet_once_a_hook_may_be_bound_on_the_class_after_its_body() {
    let shapes: &[(&str, &str, bool)] = &[
        ("nothing", "", true),
        ("store", "\n\nPlain.__setattr__ = hook\n", false),
        (
            "concatenated_name",
            "\n\nsetattr(Plain, \"__del\" + \"attr__\", hook)\n",
            false,
        ),
        (
            "unknown_name",
            "\n\ndef install(target, name, f):\n    setattr(target, name, f)\n",
            true,
        ),
        (
            "descriptor_slot_name",
            "\n\nclass slot:\n    def __init__(self, name):\n        self.slot_name = name\n\n    def __set__(self, obj, value):\n        setattr(obj, self.slot_name, value)\n",
            true,
        ),
        (
            "defaults_from_a_mapping",
            "\n\ndef establish(conninfo, defaults):\n    for name, value in defaults.items():\n        setattr(conninfo, name, value)\n",
            true,
        ),
        (
            "built_name_of_no_hook",
            "\n\ndef install(target, name, f):\n    setattr(target, f\"__attr_{name}\", f)\n",
            true,
        ),
        (
            "unknown_name_on_an_instance",
            "\n\nimport types\n\n\ndef fill(values):\n    ns = types.SimpleNamespace()\n    for name, value in values.items():\n        setattr(ns, name, value)\n",
            true,
        ),
    ];
    for (name, after, reported) in shapes {
        let p = Project::new(&format!("regr_mut101_after_body_{name}"));
        p.write("switch.py", &format!("{PLAIN_SWITCH}{after}"));
        let expected = match reported {
            true => vec![at(20, "Plain.turn_on")],
            false => Vec::new(),
        };
        assert_eq!(lines(&p, "MUT101"), expected, "{name}");
    }
}

/// A class decorator or an `__init_subclass__` binds a hook on the class it is handed when heki
/// reads the store; a decorator outside the project, and a call or a closure handed the class,
/// are taken to bind none (R1), so the write is still a plain store.
#[test]
fn mut101_keeps_reporting_a_class_no_decorator_or_init_subclass_binds_a_hook_on() {
    let decorated = |prelude: &str, decorator: &str| {
        let class = PLAIN_SWITCH.replace("class Plain:", &format!("{decorator}\nclass Plain:"));
        format!("{prelude}\n\n{class}")
    };
    let subclassed = |body: &str| {
        let class = PLAIN_SWITCH.replace("class Plain:", "class Plain(Base):");
        format!(
            "import inspect\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n{body}\n\n\n{class}"
        )
    };
    let shapes = [
        (
            "library_decorator",
            decorated("import ext", "@ext.auto"),
            true,
        ),
        (
            "called_library_decorator",
            decorated(
                "from ext import deconstructible",
                "@deconstructible(path=\"switch.Plain\")",
            ),
            true,
        ),
        (
            "decorator_reading_the_class_through_calls",
            decorated(
                "import inspect\n\n\ndef register(cls):\n    print(vars(cls), inspect.getmro(cls), issubclass(cls, object))\n    return cls",
                "@register",
            ),
            true,
        ),
        (
            "decorator_closure",
            decorated(
                "HANDLERS = []\n\n\ndef register(cls):\n    def describe(self):\n        return cls.__name__\n\n    cls.describe = describe\n    HANDLERS.append(lambda: cls)\n    return cls",
                "@register",
            ),
            true,
        ),
        (
            "decorator_storing_the_hook",
            decorated(
                "def register(cls):\n    cls.__setattr__ = print\n    return cls",
                "@register",
            ),
            false,
        ),
        (
            "init_subclass_reading_the_class_through_calls",
            subclassed(
                "        for name in vars(cls):\n            print(name)\n        print(inspect.getmro(cls), issubclass(cls, Base))",
            ),
            true,
        ),
        (
            "init_subclass_storing_the_hook",
            subclassed("        setattr(cls, \"__delattr__\", print)"),
            false,
        ),
    ];
    for (name, source, reported) in shapes {
        let p = Project::new(&format!("regr_mut101_decorated_{name}"));
        p.write("switch.py", &source);
        let line = source
            .lines()
            .position(|l| l == "        self._attr_is_on = True")
            .unwrap()
            + 1;
        let expected = match reported {
            true => vec![at(line as u64, "Plain.turn_on")],
            false => Vec::new(),
        };
        assert_eq!(lines(&p, "MUT101"), expected, "{name}");
    }
}

// ================================================ MUT101 / MUT107: writes that run code

/// A store or delete of `self.<attr>` that is no plain store: a metaclass given through the bases
/// (a call building the base, or a module variable holding one), a property of that name (with
/// a setter, a raising deleter, or none, when the store raises), and `__setattr__`. The write
/// rules claim a plain store, so they stay quiet; `Plain` is reported.
const WRITES_THAT_RUN_CODE: &str = r#"from functools import cached_property


class _Meta(type):
    pass


def with_metaclass(meta, *bases):
    return meta("NewBase", bases, {})


Made = with_metaclass(_Meta)


class Proxy(with_metaclass(_Meta)):
    def __init__(self, wrapped):
        self.wrapped = wrapped

    def __hash__(self):
        return hash(self.wrapped)

    def __iadd__(self, other):
        self.wrapped += other
        return self


class ViaVariable(Made):
    def __init__(self, v):
        self.v = v

    def __hash__(self):
        return hash(self.v)

    def bump(self):
        self.v += 1


class ResourceId:
    def __init__(self, value):
        self.__dict__["id"] = value

    @property
    def id(self):
        return self.__dict__["id"]

    @id.deleter
    def id(self):
        raise Exception("The resource id cannot be deleted.")

    def __hash__(self):
        return hash(self.id)

    def forget(self):
        del self.id


class Settable:
    def __init__(self, x):
        self._x = x

    x = property(lambda self: self._x)

    @cached_property
    def doubled(self):
        return self.x * 2

    def __hash__(self):
        return hash(self.x)

    def change(self):
        self.x = 1


class Frozen:
    def __init__(self, x):
        object.__setattr__(self, "x", x)

    def __setattr__(self, name, value):
        raise AttributeError(name)

    @cached_property
    def doubled(self):
        return self.x * 2

    def __hash__(self):
        return hash(self.x)

    def change(self):
        self.x = 1


class Plain:
    def __init__(self, v):
        self.v = v

    @cached_property
    def doubled(self):
        return self.v * 2

    def __hash__(self):
        return hash(self.v)

    def bump(self):
        self.v += 1
"#;

#[test]
fn mut101_and_mut107_stay_quiet_on_writes_that_run_code() {
    let p = Project::new("regr_mut107_writes_run_code");
    p.write("shapes.py", WRITES_THAT_RUN_CODE);
    assert_eq!(lines(&p, "MUT101"), vec![at(104, "Plain.bump")]);
    assert_eq!(lines(&p, "MUT107"), vec![at(104, "Plain.bump")]);
}

/// The `__hash__` the writer's instances use reads the attribute through `self.identity`, each
/// call running the definition their class's MRO finds: `Combined` runs `Expression.identity`,
/// which reads only `self.args`, although `Lookup` overrides `identity` to read `self.lhs`.
const HASH_READS_PER_CLASS: &str = r#"class Expression:
    def __init__(self, *args):
        self.args = args

    @property
    def identity(self):
        return (type(self), self.args)

    def __eq__(self, other):
        return isinstance(other, Expression) and other.identity == self.identity

    def __hash__(self):
        return hash(self.identity)


class Combined(Expression):
    def __init__(self, lhs, rhs):
        super().__init__(lhs, rhs)
        self.lhs = lhs
        self.rhs = rhs

    def set_source_expressions(self, exprs):
        self.lhs, self.rhs = exprs


class Lookup(Expression):
    def __init__(self, lhs, rhs):
        super().__init__()
        self.lhs = lhs
        self.rhs = rhs

    @property
    def identity(self):
        return type(self), self.lhs, self.rhs

    def __eq__(self, other):
        return isinstance(other, Lookup) and self.identity == other.identity

    def __hash__(self):
        return hash(self.identity)


class LookupChild(Lookup):
    def set_lhs(self, v):
        self.lhs = v


class Tagged(Expression):
    @property
    def identity(self):
        return (self.tag,)

    def retag(self, t):
        self.tag = t
"#;

#[test]
fn mut107_reads_the_hash_the_writers_instances_use() {
    let p = Project::new("regr_mut107_hash_per_class");
    p.write("expressions.py", HASH_READS_PER_CLASS);
    assert_eq!(
        lines(&p, "MUT107"),
        vec![at(45, "LookupChild.set_lhs"), at(54, "Tagged.retag")]
    );
}

// ============================================================= MUT101: lazy initialization

/// Lazy initializations (`if self._conn is None: self._conn = ...`, `if not self.finalized:`, in
/// a method or a property getter) that the cached property runs itself, when it reads the
/// attribute nowhere else: computing the cached value set the attribute, so the test cannot find
/// it unset again. A cached property reading it directly may have cached its unset value.
const LAZY: &str = r#"import threading
from functools import cached_property


def open_connection(url):
    return object()


class Client:
    _conn = None
    _pool = None

    def __init__(self, url):
        self.url = url
        self._lock = threading.Lock()
        self.finalized = False
        self._tasks = {}

    def _connect(self):
        if self._conn is None:
            self._conn = open_connection(self.url)
        return self._conn

    @property
    def pool(self):
        if self._pool is None:
            self._pool = [self.url]
        return self._pool

    def finalize(self):
        with self._lock:
            if not self.finalized:
                self.finalized = True
                for task in self._tasks.values():
                    print(task)

    @cached_property
    def database(self):
        return self._connect().db

    @cached_property
    def client(self):
        return tuple(self.pool)

    @cached_property
    def tasks(self):
        self.finalize()
        return dict(self._tasks)

    @cached_property
    def connected(self):
        return self._conn is not None

    @cached_property
    def label(self):
        return repr(self._conn) + repr(self._connect())

    def reconnect(self):
        if not self._conn:
            self._conn = open_connection(self.url)

    def close(self):
        self._conn = None

"#;

#[test]
fn mut101_skips_lazy_initializations_the_cached_property_runs() {
    let p = Project::new("regr_mut101_lazy");
    p.write("lazy.py", LAZY);
    let found = reports(&p, "MUT101");
    let got: Vec<(u64, &str, &str)> = found
        .iter()
        .map(|(line, qualname, message)| {
            let property = message.rsplit_once("`@cached_property` `").unwrap().1;
            (
                *line,
                qualname.as_str(),
                property.split('`').next().unwrap(),
            )
        })
        .collect();
    // Not reported: `_connect`, `reconnect`, and the getter `pool` for the properties that
    // read the attribute only through those initializations (`database`, `client`), and
    // `finalize` for `tasks`. Reported: the same initializations for the properties that read
    // the attribute directly (`connected`, `label`), and the rebinding that is no lazy
    // initialization (`close`).
    assert_eq!(
        got,
        vec![
            (21, "Client._connect", "connected"),
            (21, "Client._connect", "label"),
            (60, "Client.reconnect", "connected"),
            (60, "Client.reconnect", "label"),
            (63, "Client.close", "connected"),
            (63, "Client.close", "database"),
            (63, "Client.close", "label"),
        ],
        "{found:#?}"
    );
}

/// `setup_*` and `_setup_*` methods are two-phase initialization, as `setup` and `_init_*` are
/// (here a subclass's `__init__` calls one, nothing calls the other). Another method setting the
/// attribute is reported.
const SETUP: &str = r#"from functools import cached_property


class Terminal:
    @cached_property
    def colored(self):
        return not self.no_color

    def setup_terminal(self, no_color=False):
        self.no_color = no_color

    def _setup_streams(self, out):
        self.no_color = not out.isatty()

    def set_color(self, no_color):
        self.no_color = no_color


class Tool(Terminal):
    def __init__(self, no_color=False):
        self.setup_terminal(no_color)
"#;

#[test]
fn mut101_counts_setup_methods_as_two_phase_initialization() {
    let p = Project::new("regr_mut101_setup");
    p.write("setup.py", SETUP);
    assert_eq!(lines(&p, "MUT101"), vec![at(16, "Terminal.set_color")]);
}

// ======================================================= EFF103: `Session.query` builds a query

/// R19: `sqlalchemy.orm.Session.query(...)` and the `Query` builder methods only build a lazy
/// `Query`; executing it (`all()`, `first()`, ...) or iterating it runs the query.
const QUERIES: &str = r#"from sqlalchemy.orm import Session


def build(session: Session, models: list) -> list:
    queries = []
    for model in models:
        queries.append(session.query(model).filter(model.id > 0).order_by(model.id))
    return queries


def run_all(session: Session, models: list) -> list:
    out = []
    for model in models:
        out.append(session.query(model).filter(model.id > 0).all())
    return out


def first(session: Session, ids):
    for i in ids:
        session.query(object).filter_by(id=i).first()


def iterate(session: Session, models):
    for model in models:
        for row in session.query(model):
            print(row)


def built_before(session: Session, models):
    q = session.query(object)
    for model in models:
        for row in q:
            print(row, model)


def comprehension(session: Session, models):
    for model in models:
        print([r for r in session.query(model).filter(model.ok)])


def generator(session: Session, models):
    for model in models:
        print(sum(1 for _ in session.query(model)))


def once(session: Session):
    for row in session.query(object):
        print(row)
"#;

#[test]
fn eff103_counts_executed_and_iterated_queries_not_built_ones() {
    let p = Project::new("regr_eff103_query");
    p.write("queries.py", QUERIES);
    // Not reported: queries built in the loop and never run there, and an iteration outside any
    // loop. Reported once each, at the expression that runs the query: the executing call, the
    // `Query` a nested `for` iterates (also one built before the loop), the comprehension, the
    // generator expression. Comprehensions run in the function from Python 3.12 (PEP 709) and
    // in a function of their own before.
    for (target, comprehension) in [("py312", (38, 27)), ("py311", (38, 15))] {
        let found: Vec<(u64, u64, String, String)> =
            diagnostics(&p, &["--select", "EFF103", "--target-version", target])
                .iter()
                .map(|d| {
                    (
                        d["line"].as_u64().unwrap(),
                        d["column"].as_u64().unwrap(),
                        d["qualname"].as_str().unwrap().to_owned(),
                        d["target"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
        let r = |line, column, qualname: &str, target: &str| {
            (line, column, qualname.to_owned(), target.to_owned())
        };
        assert_eq!(
            found,
            vec![
                r(14, 20, "run_all", "sqlalchemy.orm.Query.all"),
                r(20, 9, "first", "sqlalchemy.orm.Query.first"),
                r(25, 20, "iterate", "sqlalchemy.orm.Query.__iter__"),
                r(32, 20, "built_before", "sqlalchemy.orm.Query.__iter__"),
                r(
                    comprehension.0,
                    comprehension.1,
                    "comprehension",
                    "sqlalchemy.orm.Query.__iter__"
                ),
                r(43, 19, "generator", "sqlalchemy.orm.Query.__iter__"),
            ],
            "{target}"
        );
    }
    let messages: Vec<String> = reports(&p, "EFF103")
        .into_iter()
        .map(|(_, _, m)| m)
        .collect();
    assert_eq!(
        messages[0],
        "every iteration over parameter `models` sends a database statement: `sqlalchemy.orm.Query.all`"
    );
}

/// Iterating a `Query` in an `async def` blocks the event loop, as executing it does.
#[test]
fn eff101_sees_a_query_iterated_on_the_event_loop() {
    let p = Project::new("regr_eff101_query");
    p.write(
        "handler.py",
        "from sqlalchemy.orm import Session\n\n\nasync def handler(session: Session):\n    for row in session.query(object):\n        print(row)\n    return session.query(object).filter_by(id=1)\n",
    );
    let found = reports(&p, "EFF101 [heuristic]");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, 5);
    assert!(
        found[0]
            .2
            .contains("the blocking call `sqlalchemy.orm.Query.__iter__`"),
        "{found:#?}"
    );
    // The help of a database call names an async driver.
    assert!(
        helps(&p, "EFF101 [heuristic]")[0]
            .2
            .ends_with("or use an async driver"),
        "{found:#?}"
    );
}

// ====================================================== OPT112: advice the loop lets you follow

/// Greedy matching: the loop iterates the
/// list it removes from, so the removals cannot wait for a rebuild after the loop. The advice
/// follows what the loop does with the list: deferred removals only when it reads the list
/// nowhere else (a membership test guarding the removal aside), an index or a count built once
/// only when it does not change the list.
const SCANS: &str = r#"def greedy(expected: list, actual: list, check) -> list:
    remaining_actual = list(range(len(actual)))
    failed = []
    for i_exp, exp in enumerate(expected):
        for i_rem in remaining_actual:
            if check(exp, actual[i_rem]):
                remaining_actual.remove(i_rem)
                break
        else:
            failed.append(i_exp)
    return failed


def drop(items: list[int], unwanted):
    for x in unwanted:
        items.remove(x)


def guarded(items: list[int], unwanted):
    for x in unwanted:
        if x in items:
            items.remove(x)


def drain(queue: list[int], pick):
    while queue:
        queue.remove(pick())


def path(stack: list[int], nodes):
    for node in nodes:
        i = stack.index(node)
        stack.append(i)


def counts(items: list[int], xs):
    for x in xs:
        if items.count(x):
            items.append(x)


def positions(names: list[str], wanted):
    return [names.index(w) for w in wanted]
"#;

#[test]
fn opt112_advice_holds_for_what_the_loop_does_with_the_list() {
    let p = Project::new("regr_opt112_advice");
    p.write("scans.py", SCANS);
    let found = helps(&p, "OPT112");
    let advice: Vec<(u64, &str)> = found
        .iter()
        .map(|(line, _, h)| (*line, h.as_str()))
        .collect();
    let keep = "the loop reads the list after each removal, so keep its values in a `set` or a `dict` (`dict.fromkeys(...)` keeps their order) and delete them from it";
    let defer =
        "collect the values to drop in a `set` and rebuild the list once with a comprehension";
    assert_eq!(
        advice,
        vec![
            (7, keep),
            (16, defer),
            (22, defer),
            (27, keep),
            (
                32,
                "the loop changes the list, so keep a `dict` (value → index) up to date with each change"
            ),
            (
                38,
                "the loop changes the list, so keep a `collections.Counter(items)` up to date with each change"
            ),
            (
                43,
                "build a `dict` (value → index) or a `set` once before the loop"
            ),
        ],
        "{found:#?}"
    );
}

/// More getter shapes: what keeps an attribute held (writes to other attributes, item
/// assignment into a returned container, `insert` / `extend`, a project method through
/// `super()`), and what hands it, or `self`, to other code (`{**self.items}`, `self.__dict__`,
/// `self` stored, returned, merged with another value, or tested).
const GETTERS: &str = r#"from functools import cached_property


class Base:
    def zero(self) -> int:
        return 0


class Shapes(Base):
    def __init__(self) -> None:
        self.items: list[str] = []
        self.hits = 0
        self.tmp = None

    @cached_property
    def counted(self):
        self.hits = 1
        del self.tmp
        return self.items

    @cached_property
    def inserted(self):
        out = [1]
        out.insert(0, self.items)
        out.extend([2])
        return out

    @cached_property
    def keyed(self):
        out = {}
        out["items"] = self.items
        return out, super().zero()

    @cached_property
    def spread(self):
        return {**self.items}

    @cached_property
    def through_dict(self):
        return (self.items, self.__dict__)

    @cached_property
    def stores_self(self):
        self.me = self
        return self.items

    @cached_property
    def returns_self(self):
        if self.hits:
            return self
        return self.items

    @cached_property
    def merges_self(self, other=None):
        x = self if other is None else other
        return (self.items, x)

    @cached_property
    def tests_self(self):
        if self:
            return self.items
        return None

    def add(self, x: str) -> None:
        self.items.append(x)
"#;

#[test]
fn mut101_getters_that_hold_attributes_and_getters_that_hand_them_on() {
    let p = Project::new("regr_mut101_getters");
    p.write("getters.py", GETTERS);
    let found = reports(&p, "MUT101");
    let mut properties: Vec<&str> = found
        .iter()
        .filter(|(line, _, _)| *line == 65)
        .map(|(_, _, m)| m.rsplit_once("`@cached_property` `").unwrap().1)
        .map(|rest| rest.split('`').next().unwrap())
        .collect();
    properties.sort_unstable();
    assert_eq!(
        properties,
        vec![
            "merges_self",
            "returns_self",
            "spread",
            "stores_self",
            "tests_self",
            "through_dict"
        ],
        "{found:#?}"
    );
}

/// More unhashable-key and display shapes.
const DISPLAYS: &str = r#"def lists(A):
    rows = [[1], [2], [3], [4], [5], [6], [7], [8], [9], [10], [11], [12], [13], [14], [15], [16], [17]]
    for a in A:
        for r in rows:
            if a == r:
                print(a)


def sets(A, c):
    rows = [{1}, {2}, {3}, {4}, {5}, {6}, {7}, {8}, {9}, {10}, {11}, {12}, {13}, {14}, {15}, {16}, {17}] if c else [{0}, {1}, {2}, {3}, {4}, {5}, {6}, {7}, {8}, {9}, {10}, {11}, {12}, {13}, {14}, {15}, {16}]
    alias = rows
    for a in A:
        for r in alias:
            if a == r:
                print(a)


def mixed(A):
    rows = [[1], (2,), [3], [4], [5], [6], [7], [8], [9], [10], [11], [12], [13], [14], [15], [16], [17]]
    for a in A:
        for r in rows:
            if a == r:
                print(a)


def lists_and_sets(A):
    rows = [{1}, [2], [3], [4], [5], [6], [7], [8], [9], [10], [11], [12], [13], [14], [15], [16], [17]]
    for a in A:
        for r in rows:
            if a == r:
                print(a)


def classes(A):
    rows = [int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int]
    for a in A:
        for r in rows:
            if a == r:
                print(a)
"#;

#[test]
fn opt113_unhashable_display_elements() {
    let p = Project::new("regr_opt113_displays");
    p.write("displays.py", DISPLAYS);
    let found = helps(&p, "OPT113");
    let advice: Vec<(u64, &str)> = found
        .iter()
        .map(|(line, _, h)| (*line, h.as_str()))
        .collect();
    assert_eq!(
        advice,
        vec![
            (
                5,
                "`r` is an unhashable `list`, so index `rows` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop"
            ),
            (
                14,
                "`r` is an unhashable `set`, so index `alias` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop"
            ),
            // Lists among the elements: a `set` or `dict` holds them only if they are hashable.
            (
                22,
                "if the keys are hashable, group the elements of `rows` by value in a `dict` (value → list of equal elements) before the outer loop, then read each outer key with `.get(key, [])` so that a key with no element keeps its empty list"
            ),
            // Elements of two unhashable classes; class objects are hashable.
            (
                30,
                "`r` is an unhashable `list`, so index `rows` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop"
            ),
            // heki does not type the items of a display of classes.
            (
                38,
                "if the keys are hashable, group the elements of `rows` by value in a `dict` (value → list of equal elements) before the outer loop, then read each outer key with `.get(key, [])` so that a key with no element keeps its empty list"
            ),
        ],
        "{found:#?}"
    );
}

/// More uses of the list in the loop: attribute paths, item assignment and `+=` (changes),
/// a copy inside the loop, and the list returned from it (a read).
const USES: &str = r#"class Bag:
    def __init__(self) -> None:
        self.items: list[int] = []

    def drop(self, xs):
        for x in xs:
            self.items.remove(x)
            print(self.items[0])

    def where(self, xs):
        for x in xs:
            i = self.items.index(x)
            self.items[i] = 0

    def grow(self, xs):
        for x in xs:
            if self.items.count(x):
                self.items += [x]


def iterated(items: list[int]):
    for x in items:
        if x < 0:
            items.remove(x)


def copied(items: list[int], xs):
    for x in xs:
        alias = items
        items.remove(x)
        if not x:
            return alias
    return None
"#;

#[test]
fn opt112_reads_and_changes_through_paths_copies_and_returns() {
    let p = Project::new("regr_opt112_uses");
    p.write("uses.py", USES);
    let found = helps(&p, "OPT112");
    let advice: Vec<(u64, &str)> = found
        .iter()
        .map(|(line, _, h)| (*line, h.split(',').next().unwrap()))
        .collect();
    assert_eq!(
        advice,
        vec![
            (7, "the loop reads the list after each removal"),
            (12, "the loop changes the list"),
            (17, "the loop changes the list"),
            (24, "the loop reads the list after each removal"),
            (30, "the loop reads the list after each removal"),
        ],
        "{found:#?}"
    );
}

/// The IR copy of a starred display element does not change how the rewriting rules name what
/// blocks them: `[*work, *names]` is a use of `work`.
#[test]
fn starred_elements_keep_the_names_in_blockers() {
    let p = Project::new("regr_starred_blocker");
    p.write(
        "walk.py",
        "def walk(paths, names):\n    work = []\n    for p in paths:\n        work.insert(0, p)\n    todo = [*work, *names]\n    return todo\n",
    );
    let found = helps(&p, "OPT121");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0]
            .2
            .ends_with("[not auto-fixable: DequeEquivalentOps(work): `work` : this use has no `deque` equivalent (line 5)]"),
        "{found:#?}"
    );
}

/// `OPT113`'s exact claim, and the shapes that leave a premise of it open: the outer loop over a
/// module constant of 20 items, work before the test or after the `if` for every pair, an earlier
/// `and` operand, a generator, a `filter` call, or a value of unknown type (it may be a generator)
/// as the inner iterable, an inner collection the outer loop changes, also through another name
/// bound to it, rebinds, or may let other code change (`yield`, a builtin handed a function, a
/// closure capturing it), a store into the compared key of an inner item, also by a function handed
/// the item, and a trip count the code fixes.
const PREMISES: &str = r#"from dataclasses import dataclass, field
from typing import NamedTuple

from library import Base as LibraryBase


@dataclass
class Row:
    k: int
    id: int
    customer_id: int
    type_var: int
    key: int
    active: bool
    ok: bool
    flag: bool
    pending: bool
    used: bool = field(default=False)


class Plain:
    def __init__(self, k):
        self.k = k


class Pair(NamedTuple):
    k: int


class External(LibraryBase):
    def __init__(self, k):
        self.k = k


class Prop:
    @property
    def k(self):
        return 1


class Base:
    def __init__(self, k):
        self.k = k


class Sub(Base):
    @property
    def k(self):
        return 2


class Meta(type):
    pass


class Made(metaclass=Meta):
    def __init__(self, k):
        self.k = k


def described():
    return None


class Desc:
    k = described()


class KeyMixin:
    @property
    def k(self):
        return 3


class Keyed:
    def __init__(self, k):
        self.k = k


class MixedKeyed(KeyMixin, Keyed):
    pass


def plain_items(xs: list[Plain], ys: list[Plain]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def tuple_fields(xs: list[Pair], ys: list[Pair]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def union_items(xs: list[Row | Plain], ys: list[Row]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def inert_work(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in ys:
            n = len(ys)
            if a.k == b.k:
                out.append(n)
    return out


def external_base(xs: list[External], ys: list[External]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def property_key(xs: list[Prop], ys: list[Prop]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def subclass_property(xs: list[Base], ys: list[Base]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def metaclass_made(xs: list[Made], ys: list[Made]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def descriptor_key(xs: list[Desc], ys: list[Desc]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def untyped_items(xs, ys: list):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


RUNNERS = (
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j",
    "k", "l", "m", "n", "o", "p", "q", "r", "s", "t",
)


def exact_join(orders: list[Row], customers: list[Row]):
    out = []
    for order in orders:
        for customer in customers:
            if order.customer_id == customer.id:
                out.append((order, customer))
        del order.pending
    return out


def outer_constant(jobs):
    out = []
    for kind in RUNNERS:
        for j in jobs:
            if j["kind"] == kind:
                out.append(j)
    return out


def work_before_test(xs: list[Row], ys: list[Row], check):
    out = []
    for c1 in xs:
        for c2 in ys:
            skip = check(c2)
            if c1.type_var == c2.type_var and skip:
                out.append(c1)
    return out


def inner_changed(records: list[Row], events: list[Row]):
    for record in records:
        for event in events:
            if event.key == record.key:
                events.remove(event)
                break


def lazy_inner(names, calls, receiver_of):
    out = []
    for name in names:
        for r in (receiver_of(c) for c in calls):
            if r == name:
                out.append(r)
    return out


def and_filter(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in ys:
            if b.active and a.k == b.k:
                out.append(a)
    return out


def sorted_inner(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in sorted(ys):
            if a.k == b.k:
                out.append(a)
    return out


def sliced(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in ys[:100]:
            if a.k == b.k:
                out.append(a)
    return out


def str_keys(xs: list[str], ys: list[str]):
    out = []
    for a in xs:
        for b in ys:
            if a == b:
                out.append(a)
    return out


def mixed_keys(xs: list[str], ys: list[str | int]):
    out = []
    for a in xs:
        for b in ys:
            if a == b:
                out.append(a)
    return out


def after_if_work(xs: list[Row], ys: list[Row], log):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(a)
            log(b)
    return out


def filtered_inner(xs: list[Row], ys: list[Row], keep):
    out = {}
    for a in xs:
        for b in filter(keep, ys):
            if a.k == b.k:
                out[a.k] = b
    return out


def enumerated(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for i, b in enumerate(ys):
            if a.k == b.k:
                out.append(i)
    return out


def view(xs: list[Row], table: dict[str, Row]):
    out = []
    for a in xs:
        for b in table.values():
            if a.k == b.k:
                out.append(b)
    return out


def either(xs: list[Row], ys: list[Row], zs: list[Row], flag):
    rows = ys if flag else zs
    out = []
    for a in xs:
        for b in rows:
            if a.k == b.k:
                out.append(b)
    return out


def rebound(xs: list[Row], ys: list[Row], zs: list[Row]):
    out = []
    for a in xs:
        rows = ys if a.flag else zs
        for b in rows:
            if a.k == b.k:
                out.append(b)
    return out


def generator_before(names, calls, receiver_of):
    receivers = (receiver_of(c) for c in calls)
    out = []
    for name in names:
        for r in receivers:
            if r == name:
                out.append(r)
    return out


def unknown_type(xs: list[Row], ys):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def aliased(xs: list[Row], ys: list[Row]):
    rows = ys
    out = []
    for a in xs:
        for b in rows:
            if a.k == b.k:
                out.append(b)
        ys.pop()
    return out


def prefiltered(xs: list[Row], ys: list[Row]):
    kept = [b for b in ys if b.ok]
    out = []
    for a in xs:
        for b in kept:
            if a.k == b.k:
                out.append(b)
    return out


def words(xs: list[Row], text: str):
    out = []
    for a in xs:
        for w in text.split():
            if a.k == w:
                out.append(w)
    return out


def constant_words(xs: list[Row]):
    out = []
    text = "a b c d e f g h i j k l m n o p q r"
    for a in xs:
        for w in text.split():
            if a.k == w:
                out.append(w)
    return out


def rekeyed(xs: list[Row], ys: list[Row]):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                b.k = None


def item_rekeyed(xs: list[dict], ys: list[dict]):
    for a in xs:
        for b in ys:
            if a["k"] == b["k"]:
                b["k"] = None


def marks(xs: list[Row], ys: list[Row], cache: dict):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                b.used = True
        del cache[a.k]


def by_key(xs: list[Row], d: dict):
    out = []
    for a in xs:
        for k, v in d.items():
            if a.k == k:
                out.append(v)
    return out


def by_keys(xs: list[Row], d: dict):
    out = []
    for a in xs:
        for k in d.keys():
            if k == a.k:
                out.append(k)
    return out


def by_value(xs: list[Row], d: dict[str, Row]):
    out = []
    for a in xs:
        for k, v in d.items():
            if v.k == a.k:
                out.append(k)
    return out


def by_item_value(xs: list[Row], d: dict):
    out = []
    for a in xs:
        for k, v in d.items():
            if v == a.k:
                out.append(k)
    return out


def sorted_with_key(xs: list[Row], ys: list[Row], shrink):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                print(b)
        sorted(ys, key=shrink)


def filter_before(xs: list[Row], ys: list[Row], keep):
    kept = filter(keep, ys)
    out = []
    for a in xs:
        for b in kept:
            if a.k == b.k:
                out.append(b)
    return out


def helper_rekeys(xs: list[Row], ys: list[Row], rekey):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                rekey(b)


def closure_drops(xs: list[Row], ys: list[Row]):
    drop = lambda: ys.pop()
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
        drop()
    return out


def lambda_in_loop(xs: list[Row], ys: list[Row], other: list):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                print(b)
        other.sort(key=lambda x: ys.index(x))


def extended_alias(xs: list[Row], ys: list[Row]):
    rows = ys
    for a in xs:
        for b in ys:
            if a.k == b.k:
                print(b)
        rows += ["new"]


def yielding(xs: list[Row], ys: list[Row]):
    for a in xs:
        for b in ys:
            if a.k == b.k:
                print(b)
        yield a


def mixin_property(xs: list[Keyed], ys: list[Keyed]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out
"#;

#[test]
fn opt113_states_its_exact_claim_only_when_every_premise_holds() {
    let p = Project::new("regr_opt113_premises");
    p.write("app.py", PREMISES);
    let (_, rule, _) = p.heki(&["rule", "OPT113", "--output-format", "json"]);
    let rule: serde_json::Value = serde_json::from_str(&rule).unwrap();
    let (_, json, stderr) = p.heki(&["check", "--select", "OPT113", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let exact = "does nothing else for an item that does not match";
    let tiers: Vec<(&str, bool, &serde_json::Value)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["message"].as_str().unwrap().ends_with(exact),
                &d["certainty"],
            )
        })
        .collect();
    let heuristic = serde_json::json!("heuristic");
    let tier = |exact: bool| {
        if exact {
            &rule["certainty"]
        } else {
            &heuristic
        }
    };
    assert_eq!(
        tiers,
        [
            ("plain_items", true, tier(true)),
            ("tuple_fields", true, tier(true)),
            ("union_items", true, tier(true)),
            ("inert_work", false, tier(false)),
            ("external_base", false, tier(false)),
            ("property_key", false, tier(false)),
            ("subclass_property", false, tier(false)),
            ("metaclass_made", false, tier(false)),
            ("descriptor_key", false, tier(false)),
            ("untyped_items", false, tier(false)),
            ("exact_join", true, tier(true)),
            ("outer_constant", false, tier(false)),
            ("work_before_test", false, tier(false)),
            ("inner_changed", false, tier(false)),
            ("lazy_inner", false, tier(false)),
            ("and_filter", false, tier(false)),
            ("sorted_inner", true, tier(true)),
            ("sliced", false, tier(false)),
            ("str_keys", true, tier(true)),
            ("mixed_keys", true, tier(true)),
            ("after_if_work", false, tier(false)),
            ("filtered_inner", false, tier(false)),
            ("enumerated", true, tier(true)),
            ("view", true, tier(true)),
            ("either", true, tier(true)),
            ("rebound", false, tier(false)),
            ("generator_before", false, tier(false)),
            ("unknown_type", false, tier(false)),
            ("aliased", false, tier(false)),
            ("prefiltered", true, tier(true)),
            ("words", true, tier(true)),
            ("constant_words", false, tier(false)),
            ("rekeyed", false, tier(false)),
            ("item_rekeyed", false, tier(false)),
            ("marks", true, tier(true)),
            ("by_key", true, tier(true)),
            ("by_keys", true, tier(true)),
            ("by_value", true, tier(true)),
            ("by_item_value", true, tier(true)),
            ("sorted_with_key", false, tier(false)),
            ("filter_before", false, tier(false)),
            ("helper_rekeys", false, tier(false)),
            ("closure_drops", false, tier(false)),
            ("lambda_in_loop", false, tier(false)),
            ("extended_alias", false, tier(false)),
            ("yielding", false, tier(false)),
            ("mixin_property", false, tier(false)),
        ],
        "{json}{stderr}"
    );
    let help = |name: &str| {
        diags.iter().find(|d| d["qualname"] == name).unwrap()["help"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // The advice names a `set` or a `dict` only for keys known to be hashable, and an index
    // built once only for an inner collection that is the same on every outer iteration.
    assert!(help("str_keys").starts_with("group the elements of `ys`"));
    assert!(help("mixed_keys").starts_with("group the elements of `ys`"));
    assert!(help("exact_join").starts_with("index `customers`"));
    assert!(help("untyped_items").starts_with("if the keys are hashable, "));
    assert!(help("inner_changed").starts_with(
        "if `events` is the same collection, with the same keys, on every iteration of the outer loop, "
    ));
    // The pieces of a string constant are a new list of `str` on every outer iteration, and
    // `str.split` declares `str` items, which are hashable.
    assert!(help("constant_words").starts_with("group the elements of `text.split()`"));
    // A store into the compared key of an inner item would leave an index built once stale.
    assert!(help("rekeyed").starts_with(
        "if `ys` is the same collection, with the same keys, on every iteration of the outer loop"
    ));
    // A mapping stepped through by its own keys needs no index: a lookup in it does.
    assert_eq!(
        help("by_key"),
        "`d` is already keyed by `k`: look each outer key up in it (`d.get(...)`) instead of looping over it"
    );
    assert!(help("by_keys").starts_with("`d` is already keyed by `k`"));
    assert!(help("by_value").starts_with("index `d.items()`"));
    assert!(help("by_item_value").starts_with("if the keys are hashable,"));
}

/// Under assumption R2 a value annotated `list` may be an instance of a project subclass: one
/// with its own `__iter__` (or a `dict` subclass with its own `items`) runs code to advance the
/// inner loop, so the joins over such annotated values are heuristic.
const OVERRIDES: &str = r#"from dataclasses import dataclass


@dataclass
class Row:
    k: int


class LoudList(list):
    def __iter__(self):
        print("next")
        return super().__iter__()


class LoudDict(dict):
    def items(self):
        print("items")
        return super().items()


def over_list(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in ys:
            if a.k == b.k:
                out.append(b)
    return out


def over_items(xs: list[Row], d: dict[str, Row]):
    out = []
    for a in xs:
        for k, v in d.items():
            if v.k == a.k:
                out.append(k)
    return out


def over_sorted(xs: list[Row], ys: list[Row]):
    out = []
    for a in xs:
        for b in sorted(ys):
            if a.k == b.k:
                out.append(b)
    return out
"#;

#[test]
fn opt113_leaves_annotated_iterables_open_when_a_project_subclass_iterates_its_own_way() {
    let p = Project::new("regr_opt113_overrides");
    p.write("app.py", OVERRIDES);
    let (_, json, stderr) = p.heki(&["check", "--select", "OPT113", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let exact = "does nothing else for an item that does not match";
    let tiers: Vec<(&str, bool)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["message"].as_str().unwrap().ends_with(exact),
            )
        })
        .collect();
    // `sorted(...)` builds a builtin list whatever it is given.
    assert_eq!(
        tiers,
        [
            ("over_list", false),
            ("over_items", false),
            ("over_sorted", true)
        ],
        "{json}{stderr}"
    );
}
