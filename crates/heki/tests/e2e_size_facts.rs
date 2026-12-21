//! Sizes the code states: loops and containers whose size a builtin constructor, a
//! comprehension, a list filled by a fixed loop, a slice, a length test, or a module constant
//! fixes are not data-sized for any rule that skips fixed sizes (`EFF102`, `EFF103`, `DATA101`,
//! `OPT112`, `OPT113`, `OPT130`), under both comprehension models (a function of its own before
//! 3.12, inlined after); the same shapes over data stay reported.

mod common;

use common::Project;
use serde_json::Value;

/// `(file:line, rule)` of every diagnostic `heki check --select <select>` reports, sorted.
fn reported(p: &Project, select: &str, version: &str) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&[
        "--output-format",
        "json",
        "--select",
        select,
        "--target-version",
        version,
    ]);
    assert!(code == 0 || code == 1, "exit {code}: {stderr}");
    let diags: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let mut out: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            (
                format!("{}:{}", d["path"].as_str().unwrap(), d["line"]),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = expected
        .iter()
        .map(|(at, rule)| ((*at).to_owned(), (*rule).to_owned()))
        .collect();
    out.sort();
    out
}

/// The reports of `select` are `expected` with Python 3.11 and with 3.12 semantics.
fn assert_both_versions(p: &Project, select: &str, expected: &[(&str, &str)]) {
    for version in ["py311", "py312"] {
        assert_eq!(reported(p, select, version), pairs(expected), "{version}");
    }
}

const CASES: &str = r#"import sqlite3

import httpx
import numpy as np

ALL_RESULTS = list(range(7))
SENTENCE_END = ".;:"
CATEGORY_LABELS = {
    "preferences": "Preferences",
    "projects": "Active projects",
    "relationships": "People",
    "wishes": "Wishes",
    "notes": "Notes",
}


def first_cases(replay_cases):
    cases = [case for case in replay_cases if isinstance(case, dict)]
    for case in cases[:3]:
        httpx.Client().post("/judge", json=case)


def later_cases(replay_cases):
    for case in replay_cases[3:]:
        httpx.Client().post("/judge", json=case)


def fixtures_by_comprehension(path):
    conn = sqlite3.connect(path)
    fixtures = [name.upper() for name in ("project-a", "project-b")]
    for fixture in fixtures:
        conn.execute("SELECT * FROM t WHERE n = ?", (fixture,))


def rows_by_comprehension(path, names):
    conn = sqlite3.connect(path)
    rows = [name.upper() for name in names]
    for row in rows:
        conn.execute("SELECT * FROM t WHERE n = ?", (row,))


def saved_specs(path):
    conn = sqlite3.connect(path)
    saved = []
    for key, value in {"a": 1, "b": 2, "c": 3, "d": 4}.items():
        saved.append((key, value))
    for key, value in saved:
        conn.execute("SELECT * FROM t WHERE n = ?", (key,))


def saved_rows(path, rows):
    conn = sqlite3.connect(path)
    saved = []
    for row in rows:
        saved.append(row)
    for row in saved:
        conn.execute("SELECT * FROM t WHERE n = ?", (row,))


def split_branch(out_ray_params, depth):
    for is_p_wave in [False, True]:
        out_ray_params = np.insert(out_ray_params, 0, depth if is_p_wave else -depth)
    return out_ray_params


def plan(positions):
    histories = np.empty((1, 0, 3))
    steps = 8
    for stage in range(4):
        for _ in range(steps):
            histories = np.concatenate((histories, positions[:, None]), axis=1)
    return histories


def accumulate(chunks):
    out = np.empty(0)
    for chunk in chunks:
        out = np.concatenate([out, chunk])
    return out


def summary(results: list[int]):
    s = []
    for status in ALL_RESULTS:
        s.append(results.count(status))
    return s


def summary_of(results: list[int], statuses):
    s = []
    for status in list(statuses):
        s.append(results.count(status))
    return s


def round_robin(overflow: dict):
    cats = [c for c in CATEGORY_LABELS if overflow.get(c)]
    while cats:
        for cat in list(cats):
            if not overflow[cat]:
                cats.remove(cat)


def round_robin_of(overflow: dict):
    cats = [c for c in overflow if overflow.get(c)]
    while cats:
        for cat in list(cats):
            if not overflow[cat]:
                cats.remove(cat)


def bottom_nav(pages):
    bottom = [r for r in ("overview", "groups", "contacts", "radar") if any(p.route == r for p in pages)]
    return "".join(p.label for r in bottom for p in pages if p.route == r)


def side_nav(pages, routes):
    shown = [r for r in routes if any(p.route == r for p in pages)]
    return "".join(p.label for r in shown for p in pages if p.route == r)


def first_paths(items, wanted):
    hits = 0
    for item in items:
        for w in wanted:
            if w in set(item["paths"][:2]):
                hits += 1
    return hits


def all_paths(items, wanted):
    hits = 0
    for item in items:
        for w in wanted:
            if w in set(item["paths"][1:]):
                hits += 1
    return hits


def ends_sentence(chars):
    return [c for c in chars if c in tuple(SENTENCE_END)]
"#;

#[test]
fn calls_comprehensions_filled_lists_and_slices_fix_sizes() {
    // Not reported: a slice with a constant stop (`[:3]`, of a list of any size), a
    // comprehension over a 2-tuple, a list appended once per item of a 4-entry dict display,
    // fixed `range` and display loops around an accumulation, `list(range(7))`, a filtered
    // comprehension over a 5-entry dict, a filtered comprehension over a 4-tuple joined with
    // data, `set()` of a 2-item slice, `tuple()` of a 3-character constant. Reported: the same
    // shapes over data (`[3:]`, a comprehension over a parameter, a list appended per row,
    // `list(statuses)`, a slice from 1).
    let p = Project::new("sizes_shapes");
    p.write("pkg/__init__.py", "").write("pkg/cases.py", CASES);
    let c = "pkg/cases.py";
    let at = |line: u32| format!("{c}:{line}");
    let expected: Vec<(String, &str)> = vec![
        (at(25), "EFF102"),
        (at(39), "EFF103"),
        (at(57), "EFF103"),
        (at(78), "DATA101"),
        (at(92), "OPT112"),
        (at(109), "OPT112"),
        (at(119), "OPT113"),
        (at(135), "OPT130"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF102,EFF103,DATA101,OPT112,OPT113,OPT130", &expected);
}

const GUARDED: &str = r#"import sqlite3


def prepare(data):
    cards = data.get("cards")
    if not isinstance(cards, list) or not 1 <= len(cards) <= 6:
        raise ValueError("cards require 1..6 entries")
    ids = []
    for card in cards:
        ids.append(card["id"])
    links = data.get("links")
    if not isinstance(links, list) or not 1 <= len(links) <= 12:
        raise ValueError("links require 1..12 arrows")
    for link in links:
        if ids.index(link["from"]) >= ids.index(link["to"]):
            raise ValueError("arrows point forward")


def prepare_unchecked(data):
    cards = data.get("cards")
    ids = []
    for card in cards:
        ids.append(card["id"])
    for link in data.get("links"):
        if ids.index(link["from"]) >= ids.index(link["to"]):
            raise ValueError("arrows point forward")


def guarded(conn: sqlite3.Connection, xs, flag):
    if len(xs) > 5 or flag:
        raise ValueError
    for x in xs:
        conn.execute("SELECT ?", (x,))


def asserted(conn: sqlite3.Connection, xs):
    assert len(xs) <= 3
    for x in xs:
        conn.execute("SELECT ?", (x,))


def shrunk(conn: sqlite3.Connection, xs):
    while len(xs) > 3:
        xs.pop()
    for x in xs:
        conn.execute("SELECT ?", (x,))


def exact(conn: sqlite3.Connection, xs):
    if len(xs) != 2:
        return
    for x in xs:
        conn.execute("SELECT ?", (x,))


def both_needed(conn: sqlite3.Connection, xs, flag):
    if len(xs) > 5 and flag:
        raise ValueError
    for x in xs:
        conn.execute("SELECT ?", (x,))


def not_on_every_path(conn: sqlite3.Connection, xs):
    if len(xs) > 5:
        print("many")
    for x in xs:
        conn.execute("SELECT ?", (x,))


def grown_after(conn: sqlite3.Connection, xs, more):
    if len(xs) > 5:
        raise ValueError
    xs.extend(more)
    for x in xs:
        conn.execute("SELECT ?", (x,))


def rebound(conn: sqlite3.Connection, xs, load):
    if len(xs) > 5:
        raise ValueError
    xs = load()
    for x in xs:
        conn.execute("SELECT ?", (x,))


def large(conn: sqlite3.Connection, xs):
    if len(xs) > 100:
        raise ValueError
    for x in xs:
        conn.execute("SELECT ?", (x,))


def exact_on_the_right(conn: sqlite3.Connection, xs):
    if 3 != len(xs):
        raise ValueError
    for x in xs:
        conn.execute("SELECT ?", (x,))


def checked_before_other_branches(conn: sqlite3.Connection, xs, flag):
    if len(xs) > 4:
        raise ValueError
    if flag:
        print("flag")
    for x in xs:
        conn.execute("SELECT ?", (x,))


def returned_after_the_loop(conn: sqlite3.Connection, data):
    cards = data.get("cards")
    if cards is None:
        return None
    if not 1 <= len(cards) <= 6:
        raise ValueError
    for card in cards:
        conn.execute("SELECT ?", (card,))
    return {"cards": cards}


def handed_on_before_the_loop(conn: sqlite3.Connection, data, keep):
    cards = data.get("cards")
    if len(cards) > 6:
        raise ValueError
    keep(cards)
    for card in cards:
        conn.execute("SELECT ?", (card,))


def named_test(conn: sqlite3.Connection, xs):
    small = len(xs) <= 4
    if not small:
        raise ValueError
    for x in xs:
        conn.execute("SELECT ?", (x,))


def grown_while_iterated(conn: sqlite3.Connection, xs, children):
    if len(xs) > 6:
        return
    for x in xs:
        xs.extend(children(x))
        conn.execute("SELECT ?", (x,))
"#;

#[test]
fn a_length_test_on_every_path_to_a_loop_caps_it() {
    // Not reported: lists a `raise` caps (also through `not`, `or`, and a comparison chain,
    // and across later branches), the list filled once per capped item, an `assert`, a `while`
    // loop that shrinks the list to its cap, an exact length (on either side), a test bound to
    // a name first, and a list the function returns after the loop. Reported: a cap that needs another condition (`and`), a
    // test that does not leave, a list grown after the test, while the loop iterates it, or
    // handed to other code before the loop, a name rebound after the test, and a cap past 16.
    let p = Project::new("sizes_guards");
    p.write("guarded.py", GUARDED);
    let g = |line: u32| format!("guarded.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (g(25), "OPT112"),
        (g(25), "OPT112"),
        (g(60), "EFF103"),
        (g(67), "EFF103"),
        (g(75), "EFF103"),
        (g(83), "EFF103 [heuristic]"),
        (g(90), "EFF103 [heuristic]"),
        (g(126), "EFF103 [heuristic]"),
        (g(142), "EFF103"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF103,OPT112", &expected);
}

const EQUAL: &str = r#"import sqlite3

NAMES = ("a", "b", "c")
TEXT = "abc"


def tuple_checked(conn: sqlite3.Connection, ops):
    if tuple(ops) != NAMES:
        raise ValueError(ops)
    for o in ops:
        conn.execute("SELECT ?", (o,))


def list_display_checked(conn: sqlite3.Connection, ops):
    if list(ops) != ["a", "b"]:
        raise ValueError(ops)
    for o in ops:
        conn.execute("SELECT ?", (o,))


def text_checked(conn: sqlite3.Connection, word):
    if word == TEXT:
        for ch in word:
            conn.execute("SELECT ?", (ch,))


def set_checked(conn: sqlite3.Connection, ops):
    if set(ops) != set(NAMES):
        raise ValueError(ops)
    for o in ops:
        conn.execute("SELECT ?", (o,))


def checked_on_one_branch(conn: sqlite3.Connection, ops):
    if tuple(ops) == NAMES:
        print(ops)
    for o in ops:
        conn.execute("SELECT ?", (o,))


def grown_list_checked(conn: sqlite3.Connection, ops):
    names = ["a", "b"]
    names.append("c")
    if list(ops) != names:
        raise ValueError(ops)
    for o in ops:
        conn.execute("SELECT ?", (o,))


def grown_after_check(conn: sqlite3.Connection, ops):
    if tuple(ops) != NAMES:
        raise ValueError(ops)
    ops.append("d")
    for o in ops:
        conn.execute("SELECT ?", (o,))


def literal_checked(conn: sqlite3.Connection, word):
    if word != "abc":
        raise ValueError(word)
    for ch in word:
        conn.execute("SELECT ?", (ch,))
"#;

#[test]
fn an_equality_with_a_fixed_value_caps_a_loop() {
    // Not reported: an iterable whose `tuple`, `list`, or own value a test on every path to the
    // loop finds equal to a module tuple, a list display nothing else reads, a module string,
    // or a string literal. Reported: a `set` of it (repeated items drop), an equality the loop does not
    // depend on, a compared list the function grows first, and the iterable grown after the test.
    let p = Project::new("sizes_equal");
    p.write("equal.py", EQUAL);
    let expected: Vec<String> = [31, 38, 47, 55]
        .into_iter()
        .map(|line| format!("equal.py:{line}"))
        .collect();
    let expected: Vec<(&str, &str)> = expected.iter().map(|a| (a.as_str(), "EFF103")).collect();
    assert_both_versions(&p, "EFF103", &expected);
}

const FILLED: &str = r#"import sqlite3

GROWN = ["a", "b"]


def grow():
    GROWN.append("c")


def into_a_parameter(conn: sqlite3.Connection, acc):
    for x in ("a", "b"):
        acc.append(x)
    for a in acc:
        conn.execute("SELECT ?", (a,))


def fed_by_itself(conn: sqlite3.Connection):
    acc = [1]
    for x in acc:
        acc.append(x)
    for a in acc:
        conn.execute("SELECT ?", (a,))


def kept_across_iterations(conn: sqlite3.Connection, data):
    acc = None
    for x in data:
        if acc is None:
            acc = []
        acc.append(x)
    for a in acc:
        conn.execute("SELECT ?", (a,))


def extended_by_data(conn: sqlite3.Connection, data):
    acc = []
    acc.extend(data)
    for a in acc:
        conn.execute("SELECT ?", (a,))


def outer_and_inner(conn: sqlite3.Connection, data):
    outer = []
    for d in data:
        inner = []
        for k in ("a", "b"):
            outer.append(k)
            inner.append(k)
        for i in inner:
            conn.execute("SELECT ?", (i,))
    for o in outer:
        conn.execute("SELECT ?", (o,))


def module_list_grown_elsewhere(conn: sqlite3.Connection):
    for g in GROWN:
        conn.execute("SELECT ?", (g,))


def nested_comprehension(conn: sqlite3.Connection):
    pairs = [(x, y) for x in ("a", "b") for y in range(3)]
    for pair in pairs:
        conn.execute("SELECT ?", pair)


def nested_over_data(conn: sqlite3.Connection, data):
    pairs = [(x, y) for x in ("a", "b") for y in data]
    for pair in pairs:
        conn.execute("SELECT ?", pair)


def keyed(conn: sqlite3.Connection):
    table = {k: k.upper() for k in ("a", "b", "c")}
    for k in table:
        conn.execute("SELECT ?", (k,))


def built_empty(conn: sqlite3.Connection):
    seen = list()
    for k in ("a", "b"):
        seen.append(k)
    for s in seen:
        conn.execute("SELECT ?", (s,))


def pairs_past_sixteen(conn: sqlite3.Connection):
    acc = []
    for i in range(10):
        acc.append(i)
        acc.append(-i)
    for a in acc:
        conn.execute("SELECT ?", (a,))


def retried(conn: sqlite3.Connection, fetch):
    errors = []
    for attempt in range(3):
        try:
            return fetch()
        except OSError as e:
            errors.append(e)
    for e in errors:
        conn.execute("SELECT ?", (str(e),))


class Poller:
    def poll(self, conn: sqlite3.Connection, read):
        seen = []
        while self._running:
            seen.append(read())
        for s in seen:
            conn.execute("SELECT ?", (s,))
"#;

#[test]
fn a_new_list_grows_only_by_the_items_a_fixed_loop_adds() {
    // Reported: a parameter the function appends to, a list that feeds its own loop, a list
    // carried across a data loop, `extend` of data, the list made outside the data loop (the
    // one made in each iteration is small, but the data loop runs its query per item), a module
    // list another function grows, a comprehension with a data clause, a list filled past 16,
    // and a list a daemon loop fills. Not reported: a nested comprehension of fixed clauses, a
    // dict comprehension, `list()` filled by a fixed loop, and a list a retry loop over a fixed
    // range fills.
    let p = Project::new("sizes_filled");
    p.write("filled.py", FILLED);
    let f = |line: u32| format!("filled.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (f(14), "EFF103"),
        (f(22), "EFF103 [heuristic]"),
        (f(32), "EFF103 [heuristic]"),
        // `extend` of data adds the parameter's items: the loop runs once per item of `data`.
        (f(39), "EFF103"),
        (f(50), "EFF103 [heuristic]"),
        (f(52), "EFF103 [heuristic]"),
        (f(57), "EFF103 [heuristic]"),
        (f(92), "EFF103 [heuristic]"),
        (f(112), "EFF103 [heuristic]"),
    ];
    // The items of a comprehension with a data clause are the parameter's when Python 3.12
    // inlines it; Python 3.11 builds it in a frame of its own, whose items have no origin.
    for (version, comprehension) in [("py311", "EFF103 [heuristic]"), ("py312", "EFF103")] {
        let mut expected = expected.clone();
        expected.push((f(69), comprehension));
        let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
        assert_eq!(
            reported(&p, "EFF103", version),
            pairs(&expected),
            "{version}"
        );
    }
}

const DEFS: &str = r#"STATUS_ORDER = ["available", "caveated", "approximate", "unavailable"]
QUEUE = ["a", "b"]
STATEMENTS = ("CREATE TABLE a (x)", "CREATE TABLE b (y)")
REBOUND = ("CREATE TABLE c (z)",)
"#;

const GROWERS: &str = r#"from pkg.defs import QUEUE, STATEMENTS


def more(x):
    QUEUE.append(x)


def chain():
    out = []
    out.append(STATEMENTS)
    return out
"#;

const GEN_DOCS: &str = r#"from pkg.defs import QUEUE, STATUS_ORDER
from pkg.metrics import METRICS

by_status = [m.name for s in STATUS_ORDER for m in METRICS if m.status == s]
queued = [m.name for q in QUEUE for m in METRICS if m.kind == q]
for s in STATUS_ORDER:
    for m in METRICS:
        if m.status == s:
            print(m)


def in_a_function():
    return [m.name for s in STATUS_ORDER for m in METRICS if m.status == s]


def through_a_generator(pages):
    return [p for p in pages if any(p.status == s for s in STATUS_ORDER)]
"#;

const MIGRATE: &str = r#"import sqlite3

from pkg.defs import REBOUND, STATEMENTS

LOCAL_STATEMENTS = ("CREATE TABLE c (z)", "CREATE TABLE d (w)")
LOCAL_QUEUE = ["a", "b"]


def migrate(path):
    conn = sqlite3.connect(path)
    for statement in STATEMENTS:
        conn.execute(statement)
    for statement in LOCAL_STATEMENTS:
        conn.execute(statement)


def chain():
    out = []
    out.append(LOCAL_STATEMENTS)
    return out


def rebound_elsewhere(conn: sqlite3.Connection):
    for statement in REBOUND:
        conn.execute(statement)


def queued(conn: sqlite3.Connection):
    items = [q.upper() for q in LOCAL_QUEUE]
    for item in items:
        conn.execute("SELECT ?", (item,))
"#;

#[test]
fn module_constants_through_imports_module_bodies_and_tuples() {
    // Not reported: a module body's comprehension and loop over an imported list, the same
    // comprehension in a function, a generator expression over it, and loops over tuples that
    // other functions (in this module or another) put in a list. Reported: an imported list
    // another module grows, a comprehension over a list of this module another module grows,
    // and a tuple another module rebinds.
    let p = Project::new("sizes_modules");
    p.write("pkg/__init__.py", "")
        .write("pkg/defs.py", DEFS)
        .write("pkg/growers.py", GROWERS)
        .write("pkg/metrics.py", "METRICS = load()\n")
        .write("pkg/gen_docs.py", GEN_DOCS)
        .write("pkg/migrate.py", MIGRATE)
        .write(
            "pkg/reload.py",
            "from pkg import defs\n\n\ndef reload(rows):\n    defs.REBOUND = tuple(rows)\n",
        )
        .write(
            "pkg/feed.py",
            "from pkg.migrate import LOCAL_QUEUE\n\n\ndef feed(x):\n    LOCAL_QUEUE.append(x)\n",
        );
    assert_both_versions(
        &p,
        "EFF103,OPT113",
        &[
            ("pkg/gen_docs.py:5", "OPT113"),
            ("pkg/migrate.py:25", "EFF103 [heuristic]"),
            ("pkg/migrate.py:31", "EFF103 [heuristic]"),
        ],
    );
}

const CLASS_CONSTANTS: &str = r#"import httpx


class Store:
    TABLES = ("x", "y")
    ROWS = ["x", "y"]
    SHARED = ("x", "y")
    LOOSE = ("x", "y")
    MOVED = ("x", "y")
    WIDE = ("x", "y")
    OWN = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()
        for r in self.ROWS:
            httpx.Client()
        for s in self.SHARED:
            httpx.Client()
        for s in self.LOOSE:
            httpx.Client()
        for m in self.MOVED:
            httpx.Client()
        for w in self.WIDE:
            httpx.Client()
        for o in self.OWN:
            httpx.Client()

    def reset(self, rows):
        self.OWN = tuple(rows)

    @classmethod
    def each(cls):
        for t in cls.TABLES:
            httpx.Client()


class Wider(Store):
    WIDE = ("x", "y", "z")


def move(rows):
    Store.MOVED = tuple(rows)
"#;

#[test]
fn class_constants_no_code_stores_fix_sizes_through_self() {
    // Not reported: loops over a class tuple read through `self` or `cls`, which no code
    // stores. Reported: a list (it may grow through any alias), and tuples stored through an
    // instance in another module, through a receiver of no known class, on the class object,
    // by a subclass body, and through `self` in a method.
    let p = Project::new("sizes_class_constants");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_CONSTANTS)
        .write(
            "pkg/feed.py",
            "from pkg.store import Store\n\n\ndef feed(s: Store, rows):\n    s.SHARED = tuple(rows)\n\n\ndef loose(s, rows):\n    s.LOOSE = tuple(rows)\n",
        );
    assert_both_versions(
        &p,
        "EFF102",
        &[
            ("pkg/store.py:17", "EFF102"),
            ("pkg/store.py:19", "EFF102"),
            ("pkg/store.py:21", "EFF102"),
            ("pkg/store.py:23", "EFF102"),
            ("pkg/store.py:25", "EFF102"),
            ("pkg/store.py:27", "EFF102"),
        ],
    );
}

const CLASS_CONSTANTS_OUTSIDE_BASES: &str = r#"import argparse

import httpx


class Store(argparse.Namespace):
    TABLES = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()


class Plain:
    TABLES = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()


class Parsed(Plain, argparse.Namespace):
    pass
"#;

#[test]
fn class_constants_under_a_base_outside_the_project_stay_data_sized() {
    // Reported: a base outside the project after the class binding the tuple may store the
    // name on the instance (`Store(TABLES=tuple(rows))`), on the class itself or on a subclass.
    let p = Project::new("sizes_class_constants_outside_bases");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_CONSTANTS_OUTSIDE_BASES);
    assert_both_versions(
        &p,
        "EFF102",
        &[("pkg/store.py:11", "EFF102"), ("pkg/store.py:19", "EFF102")],
    );
}

const CLASS_CONSTANTS_HOOKED: &str = r#"import httpx


class Store:
    TABLES = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()


class Plain:
    TABLES = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()


class Hooked(Plain):
    pass


def redirect(self, name):
    return object.__getattribute__(self, name)


Store.__getattribute__ = redirect
setattr(Hooked, "__getattribute__", redirect)
"#;

#[test]
fn class_constants_behind_a_hook_bound_after_the_body_stay_data_sized() {
    // Reported: `__getattribute__` bound on the class or on a subclass after its body may
    // answer the read with anything.
    let p = Project::new("sizes_class_constants_hooked");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_CONSTANTS_HOOKED);
    assert_both_versions(
        &p,
        "EFF102",
        &[("pkg/store.py:9", "EFF102"), ("pkg/store.py:17", "EFF102")],
    );
}

const CLASS_CONSTANTS_GETATTR: &str = r#"import httpx

ENABLED = True


class Store:
    if ENABLED:
        TABLES = ("x", "y")

    def __getattr__(self, name):
        return list(range(1000))

    def sync(self):
        for t in self.TABLES:
            httpx.Client()
"#;

#[test]
fn class_constants_of_a_class_with_getattr_stay_data_sized() {
    // Reported: a body may bind the name on some paths only, and then the read runs
    // `__getattr__`, which may return anything.
    let p = Project::new("sizes_class_constants_getattr");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_CONSTANTS_GETATTR);
    assert_both_versions(&p, "EFF102", &[("pkg/store.py:15", "EFF102")]);
}

const CLASS_CONSTANTS_ANNOTATED: &str = r#"import httpx


class Store:
    TABLES: tuple[str, ...] = ("x", "y")
    NAMES: tuple = ("x", "y")

    def sync(self):
        for t in self.TABLES:
            httpx.Client()
        for n in self.NAMES:
            httpx.Client()
"#;

#[test]
fn class_constants_under_an_annotation_stay_data_sized() {
    // Reported: the module's stores into an annotated attribute are left to the annotation,
    // so heki does not see them.
    let p = Project::new("sizes_class_constants_annotated");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_CONSTANTS_ANNOTATED);
    assert_both_versions(
        &p,
        "EFF102",
        &[("pkg/store.py:10", "EFF102"), ("pkg/store.py:12", "EFF102")],
    );
}

const CLASS_LISTS_IN_GENERATORS: &str = r#"class Store:
    ROWS = ["x", "y"]

    def rank(self, results: list[str]):
        s = []
        for r in self.ROWS:
            s.append(results.count(r))
        return s

    def total(self, results: list[str]):
        return sum(results.count(r) for r in self.ROWS)

    def total_of(self, results: list[str], rows):
        return sum(results.count(r) for r in rows)
"#;

#[test]
fn opt112_takes_a_generator_over_a_class_list_for_fixed_as_a_loop() {
    // Not reported: a loop and a generator over a class-level list the class family only
    // stores small displays into. Reported: a generator over a parameter.
    let p = Project::new("sizes_class_lists_in_generators");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_LISTS_IN_GENERATORS);
    assert_both_versions(&p, "OPT112", &[("pkg/store.py:14", "OPT112")]);
}

const SHARED_ITERABLES: &str = r#"import sqlite3

from pkg.defs import STATUS_ORDER


def shared(conn: sqlite3.Connection, rows):
    pairs = [("a", 1), ("b", 2)]
    fixed = [conn.execute("SELECT ?", (p,)) for p in pairs]
    fixed_again = list(conn.execute("SELECT ?", (p,)) for p in pairs)
    imported = [conn.execute("SELECT ?", (s,)) for s in STATUS_ORDER]
    imported_again = list(conn.execute("SELECT ?", (s,)) for s in STATUS_ORDER)
    data = [conn.execute("SELECT ?", (r,)) for r in rows]
    data_again = list(conn.execute("SELECT ?", (r,)) for r in rows)
    return fixed, fixed_again, imported, imported_again, data, data_again
"#;

#[test]
fn child_scopes_receiving_one_iterable_read_its_size_alike() {
    // Several child scopes over one value of the function creating them, each sized as one
    // alone. Not reported: those over a display of this function or over a list another module
    // fixes. Reported: those over a parameter.
    let p = Project::new("sizes_shared_iterables");
    p.write("pkg/__init__.py", "")
        .write("pkg/defs.py", DEFS)
        .write("pkg/shared.py", SHARED_ITERABLES);
    assert_both_versions(
        &p,
        "EFF103",
        &[
            ("pkg/shared.py:12", "EFF103"),
            ("pkg/shared.py:13", "EFF103"),
        ],
    );
}

#[test]
fn an_imported_display_its_module_binds_again_is_no_constant() {
    // Reported: a list another module fixes, read where the importing module binds the name
    // again in a function. Not reported: the same read in a module that does not.
    let user = |extra: &str| {
        format!(
            "from pkg.defs import STATUS_ORDER\nfrom pkg.metrics import METRICS\n{extra}\n\ndef by_status():\n    return [m.name for s in STATUS_ORDER for m in METRICS if m.status == s]\n"
        )
    };
    let p = Project::new("sizes_rebound_imports");
    p.write("pkg/__init__.py", "")
        .write("pkg/defs.py", DEFS)
        .write("pkg/metrics.py", "METRICS = load()\n")
        .write(
            "pkg/reorders.py",
            &user("\n\ndef reorder(order):\n    global STATUS_ORDER\n    STATUS_ORDER = order\n"),
        )
        .write("pkg/keeps.py", &user(""));
    assert_both_versions(&p, "OPT113", &[("pkg/reorders.py:11", "OPT113")]);
}

const SLICED: &str = r#"import sqlite3

NAMES = ("b", "a", "c")
PAIRS = (("a", 1), ("b", 2))


def bounded(conn: sqlite3.Connection, xs):
    for x in xs[:3]:
        conn.execute("SELECT ?", (x,))
    for x in xs[1:4]:
        conn.execute("SELECT ?", (x,))
    for x in xs[-5:3]:
        conn.execute("SELECT ?", (x,))
    for x in xs[-3:-1]:
        conn.execute("SELECT ?", (x,))
    for x in xs[-3:]:
        conn.execute("SELECT ?", (x,))
    for x in xs[:8:2]:
        conn.execute("SELECT ?", (x,))


def unbounded(conn: sqlite3.Connection, xs, n):
    for x in xs[1:]:
        conn.execute("SELECT ?", (x,))
    for x in xs[1:-1]:
        conn.execute("SELECT ?", (x,))
    for x in xs[3::-1]:
        conn.execute("SELECT ?", (x,))
    for x in xs[:n]:
        conn.execute("SELECT ?", (x,))
    for x in xs[:40]:
        conn.execute("SELECT ?", (x,))


def built(conn: sqlite3.Connection):
    for name in sorted(NAMES, key=len):
        conn.execute("SELECT ?", (name,))
    for name in frozenset(NAMES):
        conn.execute("SELECT ?", (name,))
    for name in dict(PAIRS):
        conn.execute("SELECT ?", (name,))
    seen = set()
    for name in NAMES:
        seen.add(name)
    table = {}
    for name, n in PAIRS:
        table.setdefault(name, n)
    order = []
    order.insert(0, "z")
    order.extend(NAMES)
    order.extend(PAIRS)
    totals = dict(PAIRS)
    totals.update({"c": 3})
    for x in seen | {"d"}:
        conn.execute("SELECT ?", (x,))
    for x in seen:
        conn.execute("SELECT ?", (x,))
    for x in table:
        conn.execute("SELECT ?", (x,))
    for x in order:
        conn.execute("SELECT ?", (x,))
    for x in totals:
        conn.execute("SELECT ?", (x,))


def not_built(conn: sqlite3.Connection, rows, n):
    for ch in str(n):
        conn.execute("SELECT ?", (ch,))
    for row in sorted(rows):
        conn.execute("SELECT ?", (row,))
    order = []
    order.extend(rows)
    for x in order:
        conn.execute("SELECT ?", (x,))


def letters(conn: sqlite3.Connection):
    for ch in "abcdefghijklmnopqrstuvwxyz"[:3]:
        conn.execute("SELECT ?", (ch,))
"#;

#[test]
fn slices_constructors_and_additions_by_fixed_counts() {
    // Not reported: slices whose bounds cap them (`[:3]`, `[1:4]`, `[-5:3]`, `[-3:-1]`,
    // `[-3:]`, `[:8:2]`), `sorted` / `frozenset` / `dict` of tuples, and new containers filled
    // by `add`, `setdefault`, `insert`, `extend`, and `update` of fixed iterables. Reported:
    // slices to the end, to an end-relative stop, backwards, to a stop the code does not fix,
    // or past 16; a set built by an operator; `str()`, `sorted()` of data, and `extend` of
    // data.
    let p = Project::new("sizes_sliced");
    p.write("sliced.py", SLICED);
    let s = |line: u32| format!("sliced.py:{line}");
    // `extend` of data adds the parameter's items (74): the loop runs once per item of `rows`.
    let expected: Vec<(String, &str)> = [24, 26, 28, 30, 70, 74]
        .into_iter()
        .map(|line| (s(line), "EFF103"))
        .chain(
            [32, 55, 68]
                .into_iter()
                .map(|line| (s(line), "EFF103 [heuristic]")),
        )
        .collect();
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF103", &expected);
}

const CAPPED: &str = r#"import sqlite3

LIMIT = 3
BIG = 100


def slice_stop_may_be_negative(conn: sqlite3.Connection, rows, n):
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def range_of_min(conn: sqlite3.Connection, n):
    for i in range(min(n, 5)):
        conn.execute("SELECT ?", (i,))


def min_of_unknowns(conn: sqlite3.Connection, rows, n, m):
    for r in rows[:min(n, m)]:
        conn.execute("SELECT ?", (r,))


def min_start(conn: sqlite3.Connection, rows, n):
    for r in rows[min(n, 3):]:
        conn.execute("SELECT ?", (r,))


def range_past_sixteen(conn: sqlite3.Connection, n):
    for i in range(min(n, BIG)):
        conn.execute("SELECT ?", (i,))


def min_with_key(conn: sqlite3.Connection, rows, n):
    for r in rows[:min(n, 3, key=abs)]:
        conn.execute("SELECT ?", (r,))


class Store:
    TABLES = ("x", "y")

    def sync(self, conn: sqlite3.Connection):
        for t in self.TABLES:
            conn.execute("SELECT ?", (t,))


class Feeds:
    SOURCES = ["a", "b"]

    def grow(self, more):
        self.SOURCES.append(more)

    def sync(self, conn: sqlite3.Connection):
        for s in self.SOURCES:
            conn.execute("SELECT ?", (s,))


def attribute_stop(conn: sqlite3.Connection, rows, opts):
    for r in rows[:opts.limit]:
        conn.execute("SELECT ?", (r,))


def slice_stop_of_constants(conn: sqlite3.Connection, rows):
    for r in rows[:min(2, LIMIT)]:
        conn.execute("SELECT ?", (r,))
"#;

#[test]
fn a_min_with_a_constant_caps_a_range_and_a_slice_that_cannot_be_negative() {
    // Not reported: a `range` stop `min` caps with a constant (a negative stop gives no items),
    // a slice stop that is `min` of constants of 0 or more, and a class tuple no code stores read
    // through `self` (`Store.TABLES`). Reported: a slice stop that is `min` of a constant and a
    // value the code does not fix (`rows[:min(n, 3)]` keeps all but the last item for `n = -1`),
    // `min` of values the code does not fix, a capped start, a key function, a `range` cap past
    // 16 (heuristic), a stop read from an attribute, and a class list the class grows
    // (`Feeds.SOURCES`, heuristic).
    let p = Project::new("sizes_capped");
    p.write("capped.py", CAPPED);
    let c = |line: u32| format!("capped.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (c(9), "EFF103 [heuristic]"),
        (c(19), "EFF103"),
        (c(24), "EFF103"),
        (c(29), "EFF103 [heuristic]"),
        (c(34), "EFF103"),
        (c(53), "EFF103 [heuristic]"),
        (c(58), "EFF103"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF103", &expected);
}

const SLICE_END_SIGN_UNKNOWN: &str = r#"import sqlite3


def f_a(conn: sqlite3.Connection, rows, n, a):
    for r in rows[:min(n, 3)]:
        conn.execute("SELECT ?", (r,))


def f_b(conn: sqlite3.Connection, rows, n, a):
    for r in rows[:min(3, n)]:
        conn.execute("SELECT ?", (r,))


def f_c(conn: sqlite3.Connection, rows, n, a):
    for r in rows[0:min(n, 3)]:
        conn.execute("SELECT ?", (r,))


def f_d(conn: sqlite3.Connection, rows, n, a):
    for r in rows[a:min(n, 3)]:
        conn.execute("SELECT ?", (r,))


def f_e(conn: sqlite3.Connection, rows, n, a):
    cap = min(n, 3)
    for r in rows[:cap]:
        conn.execute("SELECT ?", (r,))


def f_f(conn: sqlite3.Connection, rows, n, a):
    cap = min(n, 3)
    if a:
        cap = n
    for r in rows[:cap]:
        conn.execute("SELECT ?", (r,))


def f_g(conn: sqlite3.Connection, rows, n, a):
    for r in rows[:min(n, 17)]:
        conn.execute("SELECT ?", (r,))


def f_h(conn: sqlite3.Connection, rows, n, a):
    for r in rows[:n]:
        conn.execute("SELECT ?", (r,))


def f_i(conn: sqlite3.Connection, rows, n, a):
    for r in rows[min(n, 3):]:
        conn.execute("SELECT ?", (r,))


def f_j(conn: sqlite3.Connection, rows, n, a):
    for r in rows[-min(n, 3):]:
        conn.execute("SELECT ?", (r,))


def f_k(conn: sqlite3.Connection, rows, n, a):
    for r in rows[::min(n, 3)]:
        conn.execute("SELECT ?", (r,))


def f_l(conn: sqlite3.Connection, rows, n, a):
    for r in rows[:max(n, 3)]:
        conn.execute("SELECT ?", (r,))
"#;

#[test]
fn a_slice_that_ends_at_a_min_of_a_value_of_unknown_sign_is_heuristic() {
    // `rows[:min(n, 3)]` keeps all but the last item for `n = -1`, so a cap of 16 or fewer is a
    // heuristic report (the loop may run that few times), not an exact one; a cap past 16, a plain
    // stop, no stop, a negative start, a step and `max` keep the exact report.
    let p = Project::new("sizes_slice_end_sign");
    p.write("capped.py", SLICE_END_SIGN_UNKNOWN);
    let c = |line: u32| format!("capped.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (c(6), "EFF103 [heuristic]"),
        (c(11), "EFF103 [heuristic]"),
        (c(16), "EFF103 [heuristic]"),
        (c(21), "EFF103 [heuristic]"),
        (c(27), "EFF103 [heuristic]"),
        (c(35), "EFF103"),
        (c(40), "EFF103"),
        (c(45), "EFF103"),
        (c(50), "EFF103"),
        (c(55), "EFF103"),
        (c(60), "EFF103"),
        (c(65), "EFF103"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF103", &expected);
}

const NON_NEGATIVE: &str = r#"import sqlite3

import requests

LIMIT = 3
BIG = 17


def tested_positive(rows, n):
    if n <= 0:
        return
    for r in rows[:min(n, LIMIT)]:
        requests.Session().get(r)


def under_a_positive_test(conn: sqlite3.Connection, rows, n):
    if n > 0:
        for r in rows[:min(n, LIMIT)]:
            conn.execute("SELECT ?", (r,))


def constant_on_the_left(conn: sqlite3.Connection, rows, n):
    if not 0 <= n:
        raise ValueError(n)
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def named_test(conn: sqlite3.Connection, rows, n):
    ok = n >= 1
    if not ok:
        return
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def of_a_length(conn: sqlite3.Connection, rows, other):
    for r in rows[:min(len(other), LIMIT)]:
        conn.execute("SELECT ?", (r,))


def of_a_max(conn: sqlite3.Connection, rows, n):
    for r in rows[:min(max(n, 0), 2)]:
        conn.execute("SELECT ?", (r,))


def of_a_min(conn: sqlite3.Connection, rows, other, m):
    for r in rows[:min(min(len(other), 4), LIMIT)]:
        conn.execute("SELECT ?", (r,))


def join_capped(left, right, n):
    if n < 1:
        return []
    out = []
    for a in left:
        for b in right[:min(n, LIMIT)]:
            if a.k == b.k:
                out.append((a, b))
    return out


def scan_capped(rows: list, keys, n):
    if n <= 0:
        return 0
    total = 0
    for k in keys[:min(n, LIMIT)]:
        total += rows.index(k)
    return total


def untested(rows, n):
    for r in rows[:min(n, LIMIT)]:
        requests.Session().get(r)


def tested_on_one_branch(conn: sqlite3.Connection, rows, n):
    if n > 0:
        print(n)
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def bound_from_above(conn: sqlite3.Connection, rows, n):
    if n > 5:
        return
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def past_minus_one(conn: sqlite3.Connection, rows, n):
    if n > -2:
        for r in rows[:min(n, LIMIT)]:
            conn.execute("SELECT ?", (r,))


def rebound_after_the_test(conn: sqlite3.Connection, rows, n, step):
    if n <= 0:
        return
    n = n - step
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def max_of_unknowns(conn: sqlite3.Connection, rows, n, m):
    for r in rows[:min(max(n, m), LIMIT)]:
        conn.execute("SELECT ?", (r,))


def min_of_one_unknown(conn: sqlite3.Connection, rows, other, m):
    for r in rows[:min(min(len(other), m), LIMIT)]:
        conn.execute("SELECT ?", (r,))


def tested_past_sixteen(conn: sqlite3.Connection, rows, n):
    if n <= 0:
        return
    for r in rows[:min(n, BIG)]:
        conn.execute("SELECT ?", (r,))


def join_untested(left, right, n):
    out = []
    for a in left:
        for b in right[:min(n, LIMIT)]:
            if a.k == b.k:
                out.append((a, b))
    return out


def scan_untested(rows: list, keys, n):
    if not keys:
        return 0
    total = 0
    for k in keys[:min(n, LIMIT)]:
        total += rows.index(k)
    return total


def of_an_abs(conn: sqlite3.Connection, rows, n):
    for r in rows[:min(abs(n), LIMIT)]:
        conn.execute("SELECT ?", (r,))
"#;

#[test]
fn a_slice_stop_min_caps_is_capped_when_every_operand_is_not_negative() {
    // Not reported: a slice stop `min` caps with a constant when every other operand is 0 or more
    // where the `min` runs: a test on every path to it (`n <= 0` returning, a body under `n > 0`,
    // a constant on the left, `not`, a name the test is bound to), `len(...)`, `max(...)` with a
    // constant of 0 or more, and `min(...)` of such operands, for EFF102, EFF103, OPT112 and
    // OPT113. Reported: no test, a test on one branch only, a test from above, `n > -2` (`n` may
    // be -1), a name rebound after the test, `max` and `min` with an operand the code does not
    // fix, `abs(...)`, and a cap past 16 (heuristic).
    let p = Project::new("sizes_non_negative");
    p.write("capped.py", NON_NEGATIVE);
    let c = |line: u32| format!("capped.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (c(74), "EFF102"),
        (c(81), "EFF103 [heuristic]"),
        (c(88), "EFF103 [heuristic]"),
        (c(94), "EFF103 [heuristic]"),
        (c(102), "EFF103 [heuristic]"),
        (c(107), "EFF103 [heuristic]"),
        (c(112), "EFF103 [heuristic]"),
        (c(119), "EFF103 [heuristic]"),
        (c(126), "OPT113"),
        (c(136), "OPT112"),
        (c(142), "EFF103 [heuristic]"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF102,EFF103,OPT112,OPT113", &expected);
}

const EMPTY_ON_OTHER_PATHS: &str = r#"import sqlite3

import requests

MAX_PER_RUN = 1
LIMIT = 3


def as_int(v):
    try:
        return int(v)
    except ValueError:
        return 0


def makeup(body, load, pending):
    cards_obj = body.get("cards")
    cards = as_int(cards_obj.get("balance")) if isinstance(cards_obj, dict) else as_int(cards_obj)
    dates = []
    if cards > 0:
        code = load.status()
        if code == 401:
            return 1
        if code == 200:
            dates = pending
    if dates:
        for d in dates[:min(cards, MAX_PER_RUN)]:
            requests.Session().post(d)
            cards -= 1
    return 0


def constructed_empty(conn: sqlite3.Connection, pending, n):
    rows = list()
    if n >= 1:
        rows = pending
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def scan_filled(rows: list, pending, n):
    keys = ()
    if n > 0:
        keys = pending
    total = 0
    for k in keys[:min(n, LIMIT)]:
        total += rows.index(k)
    return total


def join_filled(left, pending, n):
    right = []
    if n > 0:
        right = pending
    out = []
    for a in left:
        for b in right[:min(n, LIMIT)]:
            if a.k == b.k:
                out.append((a, b))
    return out


def filled_in_a_loop(conn: sqlite3.Connection, pages, n):
    rows = []
    for p in pages:
        if n > 0:
            rows = p
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def makeup_filled_on_both_paths(body, pending, history):
    cards = as_int(body.get("cards"))
    dates = []
    if cards > 0:
        dates = pending
    else:
        dates = history
    for d in dates[:min(cards, MAX_PER_RUN)]:
        requests.Session().post(d)


def makeup_past_minus_one(body, pending):
    cards = as_int(body.get("cards"))
    dates = []
    if cards > -2:
        dates = pending
    for d in dates[:min(cards, MAX_PER_RUN)]:
        requests.Session().post(d)


def emptied_then_grown(conn: sqlite3.Connection, pending, extra, n):
    rows = []
    if n > 0:
        rows = pending
    else:
        rows.extend(extra)
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def copied_on_the_other_path(conn: sqlite3.Connection, pending, extra, n):
    rows = list(extra)
    if n > 0:
        rows = pending
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def scan_filled_on_both_paths(rows: list, pending, other, n):
    keys = ()
    if n > 0:
        keys = pending
    else:
        keys = other
    total = 0
    for k in keys[:min(n, LIMIT)]:
        total += rows.index(k)
    return total


def join_past_minus_one(left, pending, n):
    right = []
    if n > -2:
        right = pending
    out = []
    for a in left:
        for b in right[:min(n, LIMIT)]:
            if a.k == b.k:
                out.append((a, b))
    return out


def fetched_first(conn: sqlite3.Connection, fetch, pending, n):
    rows = fetch()
    if n > 0:
        rows = pending
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def drained_in_a_loop(conn: sqlite3.Connection, pending, n):
    rows = []
    while n > 0:
        rows = pending
        n = -1
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))


def counted_down_in_a_loop(conn: sqlite3.Connection, pages, n):
    rows = []
    for p in pages:
        if n > 0:
            rows = p
        n -= 2
    for r in rows[:min(n, LIMIT)]:
        conn.execute("SELECT ?", (r,))
"#;

#[test]
fn a_slice_stop_min_caps_is_capped_when_the_sliced_name_is_empty_where_it_may_be_negative() {
    // Not reported: a slice stop `min` caps with a constant whose other operand a test finds
    // positive only on the paths that fill the sliced name, which holds an empty display nothing
    // grows (`[]`, `list()`, `()`) on the others (`dates = []` before `if cards > 0: ... dates =
    // pending`), also through a phi a loop carries, for EFF102, EFF103, OPT112 and OPT113.
    // Reported: a name filled on the other path too, a test that leaves `n` at -1 on the filled
    // path (`n > -2`), an empty list grown on the other path, a copy of a parameter there, and
    // what a call of no argument returns there (`fetch()`), and a name filled where a test found
    // `n` positive when a loop changes `n` after that test (`while n > 0: rows = pending; n = -1`
    // slices `pending[:-1]`).
    let p = Project::new("sizes_empty_on_other_paths");
    p.write("capped.py", EMPTY_ON_OTHER_PATHS);
    let c = |line: u32| format!("capped.py:{line}");
    let expected: Vec<(String, &str)> = vec![
        (c(80), "EFF102"),
        (c(89), "EFF102"),
        (c(99), "EFF103 [heuristic]"),
        (c(107), "EFF103 [heuristic]"),
        (c(118), "OPT112"),
        (c(129), "OPT113"),
        (c(139), "EFF103 [heuristic]"),
        (c(148), "EFF103 [heuristic]"),
        (c(158), "EFF103 [heuristic]"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(a, r)| (a.as_str(), *r)).collect();
    assert_both_versions(&p, "EFF102,EFF103,OPT112,OPT113", &expected);
}

/// Two loops after an import line (`{import}`): one over the indices of a parameter, one over a
/// constant range.
const INDEXED: &str = r#"import sqlite3
{import}


def by_index(conn: sqlite3.Connection, rows):
    for i in range(len(rows)):
        conn.execute("SELECT ?", (rows[i],))


def three(conn: sqlite3.Connection):
    for i in range(3):
        conn.execute("SELECT ?", (i,))
"#;

#[test]
fn a_star_import_may_bind_the_builtins_a_size_rests_on() {
    // A star import binds the names its module exports, which heki does not read, so after one
    // any builtin may be another function: `range(len(rows))` yields one item per row and
    // `range(3)` three items only with the real builtins. Without a star import the first loop
    // is an exact `EFF103` and the second is not reported. After the star import of a module
    // that binds `range` (`shadow`), or of one that binds no builtin (`helpers`), neither size
    // is known: no exact report, and both loops count as data-sized (heuristic `EFF103`).
    let p = Project::new("sizes_star_import");
    p.write("pkg/__init__.py", "")
        .write("pkg/shadow.py", "def range(n):\n    return [0] * 1000\n")
        .write("pkg/helpers.py", "def helper() -> None:\n    pass\n");
    for (module, import) in [
        ("plain", ""),
        ("starred", "from pkg.shadow import *"),
        ("helpers_star", "from pkg.helpers import *"),
    ] {
        p.write(
            &format!("pkg/{module}.py"),
            &INDEXED.replace("{import}", import),
        );
    }
    assert_both_versions(
        &p,
        "EFF103",
        &[
            ("pkg/plain.py:7", "EFF103"),
            ("pkg/starred.py:7", "EFF103 [heuristic]"),
            ("pkg/starred.py:12", "EFF103 [heuristic]"),
            ("pkg/helpers_star.py:7", "EFF103 [heuristic]"),
            ("pkg/helpers_star.py:12", "EFF103 [heuristic]"),
        ],
    );
}

const VALIDATED_LENGTHS: &str = r#"import sqlite3
from dataclasses import dataclass

import pandas as pd
import requests
from pydantic import BaseModel, ConfigDict, Field


class Request(BaseModel):
    tags: list[str] = Field(max_length=3)


def run_request(req: Request, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


def join_request(req: Request, rows: list[str], found: list[str]):
    for t in req.tags:
        for r in rows:
            if r == t:
                found.append(r)


def grow_request(req: Request, df: pd.DataFrame, chunk: pd.DataFrame):
    for t in req.tags:
        df = pd.concat([df, chunk])
    return df


class FrozenRequest(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(max_length=3)


def run_frozenrequest(req: FrozenRequest, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


def join_frozenrequest(req: FrozenRequest, rows: list[str], found: list[str]):
    for t in req.tags:
        for r in rows:
            if r == t:
                found.append(r)


def grow_frozenrequest(req: FrozenRequest, df: pd.DataFrame, chunk: pd.DataFrame):
    for t in req.tags:
        df = pd.concat([df, chunk])
    return df


class ConfigRequest(BaseModel):
    tags: tuple[str, ...] = Field(max_length=3)

    class Config:
        frozen = True


def run_configrequest(req: ConfigRequest, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


class TupleRequest(BaseModel):
    tags: tuple[str, ...] = Field(max_length=3)


def run_tuplerequest(req: TupleRequest, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


@dataclass
class TuplePlan:
    nodes: tuple[str, ...]

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


def run_tupleplan(plan: TuplePlan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)


@dataclass
class StoredPlan:
    nodes: tuple[str, ...]

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


def extend_storedplan(plan: StoredPlan, more: tuple[str, ...]):
    plan.nodes = plan.nodes + more


def run_storedplan(plan: StoredPlan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)

class WideRequest(BaseModel):
    tags: list[str] = Field(max_length=17)


def run_widerequest(req: WideRequest, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


def join_widerequest(req: WideRequest, rows: list[str], found: list[str]):
    for t in req.tags:
        for r in rows:
            if r == t:
                found.append(r)


class OpenRequest(BaseModel):
    tags: list[str]


def run_openrequest(req: OpenRequest, conn: sqlite3.Connection, order: list[str]):
    for t in req.tags:
        requests.Session().get(t)
        conn.execute("SELECT ?", (t,))
        order.index(t)


def join_openrequest(req: OpenRequest, rows: list[str], found: list[str]):
    for t in req.tags:
        for r in rows:
            if r == t:
                found.append(r)


def grow_openrequest(req: OpenRequest, df: pd.DataFrame, chunk: pd.DataFrame):
    for t in req.tags:
        df = pd.concat([df, chunk])
    return df


@dataclass
class Plan:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)

    def join(self, rows: list[str], found: list[str]):
        for n in self.nodes:
            for r in rows:
                if r == n:
                    found.append(r)


def run_plan(plan: Plan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)


@dataclass(frozen=True)
class FrozenPlan:
    nodes: tuple[str, ...]

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)

    def join(self, rows: list[str], found: list[str]):
        for n in self.nodes:
            for r in rows:
                if r == n:
                    found.append(r)


def run_frozenplan(plan: FrozenPlan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)


@dataclass
class WidePlan:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 17:
            raise ValueError(self.nodes)

    def join(self, rows: list[str], found: list[str]):
        for n in self.nodes:
            for r in rows:
                if r == n:
                    found.append(r)


def run_wideplan(plan: WidePlan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)


@dataclass
class OpenPlan:
    nodes: list

    def join(self, rows: list[str], found: list[str]):
        for n in self.nodes:
            for r in rows:
                if r == n:
                    found.append(r)


def run_openplan(plan: OpenPlan, conn: sqlite3.Connection, order: list[str]):
    for n in plan.nodes:
        requests.Session().get(n)
        conn.execute("SELECT ?", (n,))
        order.index(n)


FROZEN = True


class KeywordRequest(BaseModel, frozen=True):
    tags: tuple[str, ...] = Field(max_length=3)


class OpenConfigRequest(BaseModel):
    tags: tuple[str, ...] = Field(max_length=3)

    class Config:
        frozen = FROZEN


class PlainConfigRequest(BaseModel):
    tags: tuple[str, ...] = Field(max_length=3)

    class Config:
        extra = "forbid"


def retag(a: KeywordRequest, b: OpenConfigRequest, c: PlainConfigRequest):
    a.tags = ()
    b.tags = ()
    c.tags = ()


def run_configs(a: KeywordRequest, b: OpenConfigRequest, c: PlainConfigRequest, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))


def run_untyped(req, conn: sqlite3.Connection):
    for t in req.tags:
        conn.execute("SELECT ?", (t,))


import pydantic


class DottedRequest(pydantic.BaseModel):
    tags: list[str] = pydantic.Field(max_length=3)


def run_dotted(req: DottedRequest, conn: sqlite3.Connection):
    for t in req.tags:
        conn.execute("SELECT ?", (t,))


import pydantic as pyd
from typing import Annotated, Optional
from pydantic import conlist


class AliasRequest(pyd.BaseModel):
    tags: list[str] = pyd.Field(max_length=3)


class AnnotatedRequest(BaseModel):
    tags: Annotated[list[str], Field(max_length=3)]


class ConlistRequest(BaseModel):
    tags: conlist(str, max_length=3)


class DottedConlistRequest(BaseModel):
    tags: Optional[pydantic.conlist(str, max_length=3)] = None


class ItemCapRequest(BaseModel):
    tags: list[conlist(str, max_length=3)]


class NamedCapRequest(BaseModel):
    tags: list[str] = Field(max_length=MAX_TAGS)


class ShadowedRequest(BaseModel):
    from limits import Field

    tags: list[str] = Field(max_length=3)


MAX_TAGS = 3


def run_annotated(a: AliasRequest, b: AnnotatedRequest, c: ConlistRequest, d: DottedConlistRequest, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for t in d.tags:
        conn.execute("SELECT ?", (t,))


def run_unread(a: ItemCapRequest, b: NamedCapRequest, c: ShadowedRequest, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))


@dataclass
class GuardedPlan:
    nodes: list

    def __post_init__(self):
        if len(DEFAULT_PLAN.nodes) > 3:
            raise ValueError(DEFAULT_PLAN)
        if len(self.nodes) > 20:
            raise ValueError(self.nodes)
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


@dataclass
class LenientPlan:
    nodes: list
    lenient: bool = False

    def __post_init__(self):
        if self.lenient:
            return
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


DEFAULT_PLAN = GuardedPlan([])


def run_plans(a: GuardedPlan, b: LenientPlan, conn: sqlite3.Connection):
    for n in a.nodes:
        conn.execute("SELECT ?", (n,))
    for n in b.nodes:
        conn.execute("SELECT ?", (n,))
"#;

/// `(file:line, rule)` as [`reported`] gives them, with ` [heuristic]` after the code of every
/// heuristic report, of any rule.
fn reported_tiers(p: &Project, version: &str) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&[
        "--output-format",
        "json",
        "--select",
        "EFF102,EFF103,OPT112,OPT113,DATA101",
        "--target-version",
        version,
    ]);
    assert!(code == 0 || code == 1, "exit {code}: {stderr}");
    let diags: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let mut out: Vec<(String, String)> = (diags.iter())
        .map(|d| {
            let code = d["rule_code"].as_str().unwrap();
            let label = match d["certainty"].as_str() {
                Some("heuristic") => format!("{code} [heuristic]"),
                _ => code.to_owned(),
            };
            (
                format!("{}:{}", d["path"].as_str().unwrap(), d["line"]),
                label,
            )
        })
        .collect();
    out.sort();
    out
}

/// A frozen model keeps the checked length of a tuple field although a function stores the
/// field, as the store raises. Where code changes `frozen` in the model's configuration, the
/// store binds a tuple of any length, so the loop is reported as for an unfrozen model.
#[test]
fn a_thawed_model_keeps_no_checked_length() {
    let model = r#"import sqlite3

from pydantic import BaseModel, ConfigDict, Field


class Request(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(max_length=3)


def run(req: Request, conn: sqlite3.Connection):
    for t in req.tags:
        conn.execute("SELECT ?", (t,))


def widen(req: Request, tags: tuple[str, ...]):
    req.tags = tags
"#;
    let thawed = format!("{model}\n\nRequest.model_config[\"frozen\"] = False\n");
    let p = Project::new("sizes_thawed_model");
    p.write("frozen.py", model).write("thawed.py", &thawed);
    let expected = [("thawed.py:13".to_owned(), "EFF103 [heuristic]".to_owned())];
    assert_eq!(reported_tiers(&p, "py312"), expected);
}

#[test]
fn a_length_construction_checks_makes_the_size_rules_heuristic() {
    // A list whose length constructing the instance checks at 16 or fewer, by a pydantic
    // `Field(max_length=3)` or a `__post_init__` raising above three items, may still grow after
    // construction: EFF102, EFF103, OPT113 and DATA101 report a loop over it as heuristic, not
    // exact (lines 15-29 and 177-179; OPT112 is heuristic only). An immutable field no code
    // stores after construction keeps the checked length for good and is not reported: a
    // frozen pydantic model (`model_config`, lines 38-56; `class Config`, lines 65-70), a
    // pydantic model or dataclass no code stores the tuple of (lines 76-80, 92-97), and a frozen
    // dataclass (lines 190-202). A store after construction (lines 108-116) leaves it heuristic.
    // A cap of 17 (lines 122-134 and 215-223) and no check (lines 140-158 and 233-241) stay
    // exact. A loop through `self` (lines 171, 215, 233) was heuristic before and stays so. Of
    // three frozen models a function stores the tuple of, the one frozen by its class keyword is
    // not reported (line 273); a `Config` frozen by a value heki does not read or not frozen
    // leaves the store open (lines 275, 277). A receiver of no class heki knows stays exact
    // (line 282). The cap is read through a module import (`pydantic.Field`, line 294; an alias,
    // line 337), in `Annotated[...]` metadata (line 339), and as `conlist(...)`, also inside
    // `Optional[...]` (lines 341, 343), and through a module constant (line 350). A cap of each
    // item (`list[conlist(...)]`) and a `Field` the class body binds itself stay exact (lines 348,
    // 352).
    // A `__post_init__` guard of another receiver's attribute caps nothing, and of two guards of
    // one attribute the tighter decides (line 385); a return no guard reaches leaves the loop
    // exact (line 387).
    let p = Project::new("sizes_validated_lengths");
    p.write("validated.py", VALIDATED_LENGTHS);
    let h = |line: u32, rule: &str| {
        (
            format!("validated.py:{line}"),
            format!("{rule} [heuristic]"),
        )
    };
    let e = |line: u32, rule: &str| (format!("validated.py:{line}"), rule.to_owned());
    let mut expected = vec![
        h(15, "EFF102"),
        h(16, "EFF103"),
        h(17, "OPT112"),
        h(23, "OPT113"),
        h(29, "DATA101"),
        h(114, "EFF102"),
        h(115, "EFF103"),
        h(116, "OPT112"),
        e(124, "EFF102"),
        e(125, "EFF103"),
        h(126, "OPT112"),
        e(132, "OPT113"),
        e(142, "EFF102"),
        e(143, "EFF103"),
        h(144, "OPT112"),
        e(150, "OPT113"),
        e(156, "DATA101"),
        h(171, "OPT113"),
        h(177, "EFF102"),
        h(178, "EFF103"),
        h(179, "OPT112"),
        h(215, "OPT113"),
        e(221, "EFF102"),
        e(222, "EFF103"),
        h(223, "OPT112"),
        h(233, "OPT113"),
        e(239, "EFF102"),
        e(240, "EFF103"),
        h(241, "OPT112"),
        h(275, "EFF103"),
        h(277, "EFF103"),
        e(282, "EFF103"),
        h(294, "EFF103"),
        h(337, "EFF103"),
        h(339, "EFF103"),
        h(341, "EFF103"),
        h(343, "EFF103"),
        e(348, "EFF103"),
        h(350, "EFF103"),
        e(352, "EFF103"),
        h(385, "EFF103"),
        e(387, "EFF103"),
    ];
    expected.sort();
    for version in ["py311", "py312"] {
        assert_eq!(reported_tiers(&p, version), expected, "{version}");
    }
}

const CONSTRUCTION_CHECKS: &str = r#"import sqlite3
from dataclasses import dataclass

from pydantic import BaseModel, ConfigDict, Field


@dataclass
class Generated:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


@dataclass
class OwnInit:
    nodes: list

    def __init__(self, nodes):
        self.nodes = nodes

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


@dataclass(init=False)
class NoInit:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


class Custom(Generated):
    def __init__(self, nodes):
        self.nodes = nodes


class NotData:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


class Model(BaseModel):
    tags: list[str] = Field(max_length=3)


@dataclass
class DataField:
    tags: list[str] = Field(max_length=3)


class PlainField:
    tags: list[str] = Field(max_length=3)


class Frozen(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(max_length=3)


class FrozenDefault(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(default_factory=tuple, max_length=3)


class FrozenValidated(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(default=(), max_length=3, validate_default=True)


def run_inits(a: Generated, b: OwnInit, c: NoInit, d: Custom, e: NotData, conn: sqlite3.Connection):
    for n in a.nodes:
        conn.execute("SELECT ?", (n,))
    for n in b.nodes:
        conn.execute("SELECT ?", (n,))
    for n in c.nodes:
        conn.execute("SELECT ?", (n,))
    for n in d.nodes:
        conn.execute("SELECT ?", (n,))
    for n in e.nodes:
        conn.execute("SELECT ?", (n,))


def run_fields(a: Model, b: DataField, c: PlainField, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))


def run_defaults(a: Frozen, b: FrozenDefault, c: FrozenValidated, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))


from lib import LibBase
from pydantic.dataclasses import dataclass as validated


class LibField(LibBase):
    tags: list[str] = Field(max_length=3)


class LibGuard(LibBase):
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


@validated
class ValidatedField:
    tags: list[str] = Field(max_length=3)


@validated
class ValidatedGuard:
    nodes: list

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


class PlainBase:
    pass


class PlainChild(PlainBase):
    tags: list[str] = Field(max_length=3)

    def __post_init__(self):
        if len(self.tags) > 3:
            raise ValueError(self.tags)


class CallsPostInit:
    def __init__(self, nodes):
        self.nodes = nodes
        self.__post_init__()

    def __post_init__(self):
        if len(self.nodes) > 3:
            raise ValueError(self.nodes)


class SuperInit(Generated):
    def __init__(self, nodes):
        super().__init__(nodes)


@validated
class ValidatedHeld:
    tags: tuple[str, ...] = Field(max_length=3)


def run_open(a: LibField, b: LibGuard, c: ValidatedField, d: ValidatedGuard, e: PlainChild, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for n in b.nodes:
        conn.execute("SELECT ?", (n,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for n in d.nodes:
        conn.execute("SELECT ?", (n,))
    for t in e.tags:
        conn.execute("SELECT ?", (t,))


def run_calls(a: CallsPostInit, b: SuperInit, c: ValidatedHeld, conn: sqlite3.Connection):
    for n in a.nodes:
        conn.execute("SELECT ?", (n,))
    for n in b.nodes:
        conn.execute("SELECT ?", (n,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))


class FrozenBase(BaseModel):
    model_config = ConfigDict(frozen=True)
    tags: tuple[str, ...] = Field(max_length=3)


class FrozenChild(FrozenBase):
    tags: tuple[str, ...] = Field(max_length=2)


def run_family(a: FrozenBase, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
"#;

#[test]
fn a_construction_check_counts_only_where_construction_runs_it() {
    // A cap makes the loop heuristic unless construction is proven to skip it. The `__init__` a
    // stdlib `@dataclass` generates calls `__post_init__`: its guard caps the list (line 80),
    // also where a subclass writes an `__init__` that skips it, since the value may be of the
    // class itself. A dataclass that writes its own `__init__`, one with `init=False`, a
    // subclass whose `__init__` comes first along the MRO, and a plain class leave the loop
    // exact (lines 82-88). A pydantic `Field(max_length=3)` caps the list (line 93); the same
    // metadata on a stdlib dataclass or a plain class validates nothing (lines 95, 97). A frozen
    // model keeps its checked length and is not reported, unless the field has a default
    // pydantic does not validate (`default_factory`, line 104): a construction that leaves the
    // field out holds the default at any length, while the cap still checks any value passed.
    // `validate_default=True` checks the default too (no report). A base heki does not resolve
    // may validate the field or call `__post_init__` (lines 173, 175), a pydantic dataclass does
    // both (lines 177, 179), and a plain class whose MRO heki resolves does neither (line 181).
    // An `__init__` that names `__post_init__` may call it (line 186), and one that calls
    // `super().__init__` may run the generated one, but is not proven to (line 188). A pydantic
    // dataclass's tuple no code stores keeps its checked length (line 190, no report), and so
    // does a frozen model whose subclass holds its own cap (line 204: the looser, no report).
    let p = Project::new("sizes_construction_checks");
    p.write("checks.py", CONSTRUCTION_CHECKS);
    let h = |line: u32| (format!("checks.py:{line}"), "EFF103 [heuristic]".to_owned());
    let e = |line: u32| (format!("checks.py:{line}"), "EFF103".to_owned());
    let mut expected = vec![
        h(80),
        e(82),
        e(84),
        e(86),
        e(88),
        h(93),
        e(95),
        e(97),
        h(104),
        h(173),
        h(175),
        h(177),
        h(179),
        e(181),
        h(186),
        h(188),
    ];
    expected.sort();
    for version in ["py311", "py312"] {
        assert_eq!(reported_tiers(&p, version), expected, "{version}");
    }
}

const CAP_VALUES: &str = r#"import sqlite3
from dataclasses import dataclass

from pydantic import BaseModel, Field, conlist

from limits import IMPORTED_CAP

SMALL_CAP = 3
WIDE_CAP = 100
REBOUND_CAP = 3
REBOUND_CAP = 4


class SmallField(BaseModel):
    tags: list[str] = Field(max_length=SMALL_CAP)


class WideField(BaseModel):
    tags: list[str] = Field(max_length=WIDE_CAP)


class ReboundField(BaseModel):
    tags: list[str] = Field(max_length=REBOUND_CAP)


class ImportedField(BaseModel):
    tags: list[str] = Field(max_length=IMPORTED_CAP)


class SmallConlist(BaseModel):
    tags: conlist(str, max_length=SMALL_CAP)


class WideConlist(BaseModel):
    tags: conlist(str, max_length=WIDE_CAP)


class ReboundConlist(BaseModel):
    tags: conlist(str, max_length=REBOUND_CAP)


class ImportedConlist(BaseModel):
    tags: conlist(str, max_length=IMPORTED_CAP)


@dataclass
class SmallGuard:
    tags: list

    def __post_init__(self):
        if len(self.tags) > SMALL_CAP:
            raise ValueError(self.tags)


@dataclass
class WideGuard:
    tags: list

    def __post_init__(self):
        if len(self.tags) > WIDE_CAP:
            raise ValueError(self.tags)


@dataclass
class ReboundGuard:
    tags: list

    def __post_init__(self):
        if len(self.tags) > REBOUND_CAP:
            raise ValueError(self.tags)


@dataclass
class ImportedGuard:
    tags: list

    def __post_init__(self):
        if len(self.tags) > IMPORTED_CAP:
            raise ValueError(self.tags)


class ClassBoundCap(BaseModel):
    WIDE_CAP = 3

    tags: list[str] = Field(max_length=WIDE_CAP)


@dataclass
class WideAndImportedGuard:
    tags: list

    def __post_init__(self):
        if len(self.tags) > WIDE_CAP:
            raise ValueError(self.tags)
        if len(self.tags) > IMPORTED_CAP:
            raise ValueError(self.tags)


def run_fields(a: SmallField, b: WideField, c: ReboundField, d: ImportedField, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for t in d.tags:
        conn.execute("SELECT ?", (t,))


def run_conlists(a: SmallConlist, b: WideConlist, c: ReboundConlist, d: ImportedConlist, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for t in d.tags:
        conn.execute("SELECT ?", (t,))


def run_guards(a: SmallGuard, b: WideGuard, c: ReboundGuard, d: ImportedGuard, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for t in d.tags:
        conn.execute("SELECT ?", (t,))


def run_others(a: ClassBoundCap, b: WideAndImportedGuard, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))


def run_local(raw: list, conn: sqlite3.Connection):
    @dataclass
    class LocalGuard:
        tags: list

        def __post_init__(self):
            if len(self.tags) > 3:
                raise ValueError(self.tags)

    local = LocalGuard(raw)
    for t in local.tags:
        conn.execute("SELECT ?", (t,))

from pydantic.dataclasses import dataclass as validated
DEFAULTS = ["a", "b"]

@validated
class FieldAndGuard:
    tags: list[str] = Field(max_length=100)

    def __post_init__(self):
        if len(self.tags) > 3:
            raise ValueError(self.tags)


class ExprCap(BaseModel):
    tags: list[str] = Field(max_length=len(DEFAULTS))


class SumCap(BaseModel):
    tags: list[str] = Field(max_length=2 + 1)


class LooseBase:
    tags: list[str] = Field(max_length=3)


class LooseChild(LooseBase):
    tags: list[str] = Field(max_length=100)


def run_combined(a: FieldAndGuard, b: ExprCap, c: SumCap, d: LooseBase, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
    for t in b.tags:
        conn.execute("SELECT ?", (t,))
    for t in c.tags:
        conn.execute("SELECT ?", (t,))
    for t in d.tags:
        conn.execute("SELECT ?", (t,))

@validated
class UnreadAndWide:
    tags: list[str] = Field(max_length=len(DEFAULTS))

    def __post_init__(self):
        if len(self.tags) > 100:
            raise ValueError(self.tags)


def run_unread_and_wide(a: UnreadAndWide, conn: sqlite3.Connection):
    for t in a.tags:
        conn.execute("SELECT ?", (t,))
"#;

#[test]
fn a_cap_heki_does_not_read_may_be_small() {
    // A cap is read through a module constant bound once to an integer: 3 makes the report
    // heuristic, 100 leaves it exact, for `Field(max_length=...)` (lines 101, 103), `conlist`
    // (lines 112, 114) and a `__post_init__` guard (lines 123, 125). A name bound twice or
    // imported may be 16 or fewer, so the report is heuristic (lines 105, 107, 116, 118, 127,
    // 129). A name the class body binds is not the module's constant (line 134). Of a guard at
    // 100 and an unread one, the unread one may be the tighter (line 136). A dataclass defined
    // in a function is a class of the declarations too: its guard caps the loop (line 150). A
    // field cap beside a guard of a pydantic dataclass gives the tighter (line 182), a cap of a model
    // that is a call or a sum is not read (lines 184, 186), and a plain class validates no field
    // cap (line 188). An unread field cap beside a guard at 100 may be the tighter (line 201).
    let p = Project::new("sizes_cap_values");
    p.write("caps.py", CAP_VALUES);
    let h = |line: u32| (format!("caps.py:{line}"), "EFF103 [heuristic]".to_owned());
    let e = |line: u32| (format!("caps.py:{line}"), "EFF103".to_owned());
    let mut expected = vec![
        h(101),
        e(103),
        h(105),
        h(107),
        h(112),
        e(114),
        h(116),
        h(118),
        h(123),
        e(125),
        h(127),
        h(129),
        h(134),
        h(136),
        h(150),
        h(182),
        h(184),
        h(186),
        e(188),
        h(201),
    ];
    expected.sort();
    for version in ["py311", "py312"] {
        assert_eq!(reported_tiers(&p, version), expected, "{version}");
    }
}

/// A dataclass made in a function, whose `__post_init__` checks a length: the declarations hold
/// no class made in a function to keep the checked length in.
const LOCAL_DATACLASS: &str = r#"import sqlite3
from dataclasses import dataclass


def make(conn: sqlite3.Connection):
    @dataclass
    class Batch:
        rows: list[str]

        def __post_init__(self) -> None:
            if len(self.rows) > 3:
                raise ValueError("too many rows")

        def save(self) -> None:
            for r in self.rows:
                conn.execute("SELECT ?", (r,))

    return Batch
"#;

#[test]
fn a_length_check_of_a_dataclass_made_in_a_function_is_kept_in_no_class() {
    let p = Project::new("sizes_local_dataclass");
    p.write("local.py", LOCAL_DATACLASS);
    assert_both_versions(
        &p,
        "EFF102,EFF103,OPT112,OPT113",
        &[("local.py:16", "EFF103 [heuristic]")],
    );
}
