//! `MUT202` and `MUT114` return flow and `MUT208` `write-without-invalidation` end to end.
//!
//! - `MUT202` (declared producers) and `MUT114` (`@lru_cache` / `@cache` functions): a function
//!   returning a protected value (or a part of it) is a producer itself, without configuration:
//!   wrappers several levels deep and through recursion, a copy on one path (protected) or on
//!   every path (not), attributes of deep and shallow producers, shallow copies, a mutating
//!   method on the call result itself, external and attribute producers, cached wrappers and
//!   property getters; generators, coroutines, and values stored in an attribute are not
//!   followed.
//! - `MUT208`: writes to `invalidation` targets (direct, through an alias, through private
//!   helpers) must reach an invalidator on every normal path, directly or through a helper
//!   that announces on all of its paths; not before the write, not only on one branch, not
//!   from an unawaited coroutine. Exempt writers, construction, objects of unknown origin,
//!   raising paths, and callers that announce in bulk (also from a distance) are not reported;
//!   a deferred context manager is not followed. Configuration errors and the language server.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri};
use serde_json::{Value, json};

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    common::of_rules(serde_json::from_str(&stdout).unwrap())
}

/// `(path, line, rule, qualname)` of every diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, rule: &str, qualname: &str) -> (String, u64, String, String) {
    (path.into(), line, rule.into(), qualname.into())
}

/// The related locations of a diagnostic: `(message, line)`.
fn related(diag: &Value) -> Vec<(String, u64)> {
    diag["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["message"].as_str().unwrap().to_owned(),
                r["line"].as_u64().unwrap(),
            )
        })
        .collect()
}

// ============================================================================== MUT202

const RO_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "shared-schema"
producers = ["pkg.graph.Graph.schema", "settings_lib.get_settings", "Model.fields"]
deep = true

[[tool.heki.readonly-returns]]
name = "flat"
producers = ["pkg.graph.Graph.flat"]
"#;

const GRAPH: &str = r#"from __future__ import annotations

from typing import Any


class Schema:
    def __init__(self) -> None:
        self.items: list[Any] = []
        self.ref: str | None = None

    def set_ref(self, ref: str) -> None:
        self.ref = ref


class Graph:
    def __init__(self) -> None:
        self._schemas: dict[int, Schema] = {}

    def schema(self, raw: object) -> Schema:
        return self._schemas.setdefault(id(raw), Schema())

    def flat(self, raw: object) -> Schema:
        return self._schemas.setdefault(id(raw), Schema())
"#;
const READERS: &str = r#"from __future__ import annotations

import copy

from settings_lib import get_settings

from pkg.graph import Graph, Schema


class Parser:
    def __init__(self) -> None:
        self.graph = Graph()


def schema_of(parser: Parser, raw: object) -> Schema:
    return parser.graph.schema(raw)


def reader(parser: Parser, raw: object) -> None:
    schema_of(parser, raw).items.append(1)


def reader_ok(parser: Parser, raw: object) -> None:
    own = copy.deepcopy(schema_of(parser, raw))
    own.items.append(1)


def _inner(parser: Parser, raw: object) -> Schema:
    return schema_of(parser, raw)


def outer(parser: Parser, raw: object) -> Schema:
    return _inner(parser, raw)


def two_levels(parser: Parser, raw: object) -> None:
    outer(parser, raw).ref = "x"


def maybe_copy(parser: Parser, raw: object, fresh: bool) -> Schema:
    if fresh:
        return copy.deepcopy(parser.graph.schema(raw))
    return parser.graph.schema(raw)


def copy_on_one_path(parser: Parser, raw: object, fresh: bool) -> None:
    maybe_copy(parser, raw, fresh).items.clear()


def always_copy(parser: Parser, raw: object) -> Schema:
    return copy.deepcopy(parser.graph.schema(raw))


def copy_on_every_path(parser: Parser, raw: object) -> None:
    always_copy(parser, raw).items.clear()


def items_of(parser: Parser, raw: object) -> list:
    return parser.graph.schema(raw).items


def element_wrapper(parser: Parser, raw: object) -> None:
    items_of(parser, raw).append(1)


def flat_items(parser: Parser, raw: object) -> list:
    return parser.graph.flat(raw).items


def shallow_element_ok(parser: Parser, raw: object) -> None:
    flat_items(parser, raw).append(1)


def shallow_copy_of(parser: Parser, raw: object) -> Schema:
    return copy.copy(parser.graph.schema(raw))


def shallow_copy_wrapper(parser: Parser, raw: object) -> None:
    s = shallow_copy_of(parser, raw)
    s.ref = "own"
    s.items.append(1)


def method_on_result(parser: Parser, raw: object) -> None:
    schema_of(parser, raw).set_ref("y")


def settings():
    return get_settings()


def external_wrapper() -> None:
    settings().debug = True


class Model:
    def __init__(self) -> None:
        self.fields: list[str] = []


def fields_of(m: Model) -> list[str]:
    return m.fields


def attribute_wrapper(m: Model) -> None:
    fields_of(m).append("x")


def lookup(parser: Parser, raw: object, depth: int) -> Schema:
    if depth:
        return walk(parser, raw, depth - 1)
    return parser.graph.schema(raw)


def walk(parser: Parser, raw: object, depth: int) -> Schema:
    return lookup(parser, raw, depth)


def recursive_wrappers(parser: Parser, raw: object) -> None:
    walk(parser, raw, 3).items.pop()


def schemas(parser: Parser, raw: object):
    yield parser.graph.schema(raw)


def generator_ok(parser: Parser, raw: object) -> None:
    for s in schemas(parser, raw):
        s.ref = "g"


class Keeper:
    def __init__(self, parser: Parser) -> None:
        self.parser = parser
        self.kept: Schema | None = None

    def keep(self, raw: object) -> None:
        self.kept = schema_of(self.parser, raw)

    def change_kept(self) -> None:
        if self.kept is not None:
            self.kept.ref = "later"


def same_value_twice(parser: Parser, raw: object, flag: bool) -> Schema:
    s = parser.graph.schema(raw)
    if flag:
        return s
    return s


def twice_returned(parser: Parser, raw: object) -> None:
    same_value_twice(parser, raw, True).ref = "t"


if Parser.__doc__:

    def settings_variant():
        return get_settings()

else:

    def settings_variant():
        return get_settings()


def variant_wrapper() -> None:
    settings_variant().debug = False


def either(parser: Parser, raw: object, whole: bool) -> object:
    s = parser.graph.schema(raw)
    return s if whole else s.items


def either_wrapper(parser: Parser, raw: object) -> None:
    either(parser, raw, False).append(1)


def schema_task(parser: Parser, raw: object):
    yield None
    return parser.graph.schema(raw)


def task_of(parser: Parser, raw: object):
    return schema_task(parser, raw)


def generator_return_ok(parser: Parser, raw: object) -> None:
    task_of(parser, raw).items.pop()
"#;
const CACHED: &str = r#"from functools import lru_cache


@lru_cache
def load_table() -> dict[str, list[int]]:
    return {"a": []}


def table():
    return load_table()


def lru_wrapper() -> None:
    table()["a"].append(1)


def lru_wrapper_ok() -> int:
    return len(table()["a"])


class Holder:
    @property
    def rows(self) -> dict[str, list[int]]:
        return load_table()

    def via_property(self) -> None:
        self.rows["b"] = []


async def atable():
    return load_table()


async def async_wrapper_ok() -> None:
    (await atable())["c"] = []


@lru_cache
def load_pair() -> tuple[list[int], list[int]]:
    return [], []


def first_of_pair() -> list[int]:
    first, second = load_pair()
    return first


def unpacked_wrapper() -> None:
    first_of_pair().append(1)


@lru_cache
async def aload() -> dict[str, int]:
    return {}


def coroutine_of():
    return aload()


def use_coroutine_ok() -> None:
    coroutine_of().close()


def ready() -> bool:
    return True


def table_until_ready():
    while True:
        if ready():
            return {"a": []}
    return load_table()


def unreached_return_ok() -> None:
    table_until_ready()["a"].append(1)
"#;

#[test]
fn mut202_follows_protected_values_through_returns() {
    let p = Project::new("mut202_returns");
    p.write("pyproject.toml", RO_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/graph.py", GRAPH)
        .write("pkg/readers.py", READERS)
        .write("pkg/cached.py", CACHED);
    let diags = diagnostics(&p, &["--select", "MUT202,MUT114"]);
    let (r, c) = ("pkg/readers.py", "pkg/cached.py");
    // Not reported: a deep copy of a wrapper's value (`reader_ok`), a wrapper that copies on
    // every path, an element of a shallow producer's value, a shallow copy's own attribute
    // (line 80), a generator's values, a value stored in an attribute and changed in another
    // method (`Keeper`: not followed), a read of a cached value, a coroutine's result (also an
    // `@lru_cache` coroutine returned without `await`), and a generator's `return` value (it
    // ends the iteration; calling the generator hands out the generator), and a cached value
    // returned only after a `while True:` loop no `break` leaves. A value returned on two paths, an
    // item of an unpacked cached pair, and a producer wrapped by both definitions of a
    // conditionally defined function are followed.
    assert_eq!(
        found(&diags),
        vec![
            d(c, 14, "MUT114", "lru_wrapper"),
            d(c, 27, "MUT114", "Holder.via_property"),
            d(c, 49, "MUT114", "unpacked_wrapper"),
            d(r, 20, "MUT202", "reader"),
            d(r, 37, "MUT202", "two_levels"),
            d(r, 47, "MUT202", "copy_on_one_path"),
            d(r, 63, "MUT202", "element_wrapper"),
            d(r, 81, "MUT202", "shallow_copy_wrapper"),
            d(r, 85, "MUT202", "method_on_result"),
            d(r, 93, "MUT202", "external_wrapper"),
            d(r, 106, "MUT202", "attribute_wrapper"),
            d(r, 120, "MUT202", "recursive_wrappers"),
            d(r, 153, "MUT202", "twice_returned"),
            d(r, 168, "MUT202", "variant_wrapper"),
            d(r, 177, "MUT202", "either_wrapper"),
        ],
        "{diags:#?}"
    );
    let by_name = |q: &str| diags.iter().find(|x| x["qualname"] == q).unwrap();
    // The target is the declared producer; the message names the wrapper called here.
    let reader = by_name("reader");
    assert_eq!(reader["target"], "pkg.graph.Graph.schema");
    assert_eq!(
        reader["message"],
        "`reader` mutates the shared object returned by read-only producer `pkg.graph.Graph.schema` through `pkg.readers.schema_of`, which `readonly-returns` contract `shared-schema` forbids"
    );
    // The chain goes from the wrapper's call down to the producer's call.
    assert_eq!(
        related(by_name("two_levels")),
        vec![
            ("`two_levels` calls `pkg.readers.outer`".to_owned(), 37),
            ("`outer` calls `pkg.readers._inner`".to_owned(), 33),
            ("`_inner` calls `pkg.readers.schema_of`".to_owned(), 29),
            ("`schema_of` calls `pkg.graph.Graph.schema`".to_owned(), 16),
        ]
    );
    assert_eq!(by_name("lru_wrapper")["target"], "pkg.cached.load_table");
    assert_eq!(by_name("lru_wrapper")["rule_code"], "MUT114");
    assert_eq!(
        by_name("lru_wrapper")["message"],
        "`lru_wrapper` mutates the shared object returned by cached function `pkg.cached.load_table` through `pkg.cached.table`"
    );
    assert_eq!(
        by_name("external_wrapper")["target"],
        "settings_lib.get_settings"
    );
    assert_eq!(
        by_name("attribute_wrapper")["target"],
        "pkg.readers.Model.fields"
    );
    // `@lru_cache` wrappers need no configuration; `MUT202` reports nothing without a declared
    // producer.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    let unconfigured = diagnostics(&p, &["--select", "MUT202,MUT114"]);
    assert_eq!(
        found(&unconfigured),
        vec![
            d(c, 14, "MUT114", "lru_wrapper"),
            d(c, 27, "MUT114", "Holder.via_property"),
            d(c, 49, "MUT114", "unpacked_wrapper"),
        ],
        "{unconfigured:#?}"
    );
}

/// A wrapper returning a cached value on one exit and a tuple of cached values on another, each
/// position copied or not (`UP_COPY`, `DOWN_COPY`), its last exit `LAST`, and a caller changing the
/// value at one position (`CHANGED`), unpacked (line 30) or subscripted (line 34).
const BUNDLE: &str = r#"from functools import cache


@cache
def configs(key: int, *, down: bool = False) -> dict[int, dict[str, int]] | None:
    if key < 0:
        return None
    return {key: {"flag": 1}}


def bundle(key: int, *, return_down: bool = False):
    down = None
    max_block = None
    c = configs(key, down=False)
    up = c[key] if c else {"flag": 1}
    UP_COPY
    if return_down:
        d = configs(key, down=True)
        if d:
            down = d[key]
            DOWN_COPY
            max_block = 16
    if return_down:
        return up, (down, max_block)
    LAST


def use(key: int) -> bool:
    up, (down, _) = bundle(key, return_down=True)
    return bool(CHANGED is not None and CHANGED.pop("flag", False))


def use_subscript(key: int) -> bool:
    return bool(bundle(key, return_down=True)[INDEX].pop("flag", False))
"#;

/// A wrapper of [`BUNDLE`].
struct Bundle {
    module: &'static str,
    up_copy: &'static str,
    down_copy: &'static str,
    last: &'static str,
    changed: &'static str,
    index: &'static str,
    /// The line of the cached call whose value the change reaches (none: nothing changed is
    /// shared).
    reached: Option<u64>,
    /// The line of the cached call whose value the subscript of `use_subscript` reaches: the
    /// position only, as `return_down=True` rules out the `return up` exit.
    subscripted: Option<u64>,
}

const BUNDLES: &[Bundle] = &[
    Bundle {
        module: "unpacked_copy",
        up_copy: "pass",
        down_copy: "down = dict(**down)",
        last: "return up",
        changed: "down",
        index: "1][0",
        reached: None,
        subscripted: None,
    },
    Bundle {
        module: "dict_copy",
        up_copy: "pass",
        down_copy: "down = dict(down)",
        last: "return up",
        changed: "down",
        index: "1][0",
        reached: None,
        subscripted: None,
    },
    Bundle {
        module: "method_copy",
        up_copy: "pass",
        down_copy: "down = down.copy()",
        last: "return up",
        changed: "down",
        index: "1][0",
        reached: None,
        subscripted: None,
    },
    Bundle {
        module: "no_copy",
        up_copy: "pass",
        down_copy: "pass",
        last: "return up",
        changed: "down",
        index: "1][0",
        reached: Some(18),
        subscripted: Some(18),
    },
    Bundle {
        module: "both_copied",
        up_copy: "up = dict(up)",
        down_copy: "down = dict(**down)",
        last: "return up",
        changed: "down",
        index: "1][0",
        reached: None,
        subscripted: None,
    },
    Bundle {
        module: "tuples_copy",
        up_copy: "pass",
        down_copy: "down = dict(**down)",
        last: "return up, (None, None)",
        changed: "down",
        index: "1][0",
        reached: None,
        subscripted: None,
    },
    Bundle {
        module: "tuples_no_copy",
        up_copy: "pass",
        down_copy: "pass",
        last: "return up, (None, None)",
        changed: "down",
        index: "1][0",
        reached: Some(18),
        subscripted: Some(18),
    },
    Bundle {
        module: "up_changed",
        up_copy: "pass",
        down_copy: "down = dict(**down)",
        last: "return up",
        changed: "up",
        index: "0",
        reached: Some(14),
        subscripted: Some(14),
    },
];

/// The cached value at another position of a wrapper's tuple, changed in another module.
const BUNDLE_USERS: &str = r#"from pkg.no_copy import bundle as shared
from pkg.unpacked_copy import bundle as copied


def change_shared(key: int) -> None:
    _, (down, _) = shared(key, return_down=True)
    down.pop("flag")


def change_copied(key: int) -> None:
    _, (down, _) = copied(key, return_down=True)
    down.pop("flag")
"#;

/// Positions read and placed by other wrappers: a position of a wrapper's tuple returned
/// (`[1]`), the tuples of two wrappers returned as one, and two definitions of one function.
const FORWARDED: &str = r#"from pkg.no_copy import bundle as shared
from pkg.unpacked_copy import bundle as copied


def down_of_shared(key: int):
    return shared(key, return_down=True)[1]


def down_of_copied(key: int):
    return copied(key, return_down=True)[1]


def both(key: int):
    return copied(key, return_down=True), shared(key, return_down=True)


def change_forwarded(key: int) -> None:
    down_of_shared(key)[0].pop("flag")
    down_of_copied(key)[0].pop("flag")


def change_nested(key: int) -> None:
    (_, (copied_down, _)), (_, (shared_down, _)) = both(key)
    copied_down.pop("flag")
    shared_down.pop("flag")


if shared.__doc__:

    def variant(key: int):
        return None, copied(key, return_down=True)

else:

    def variant(key: int):
        return shared(key, return_down=True), None


def change_variant(key: int) -> None:
    first, _ = variant(key)
    first[1][0].pop("flag")
    _, second = variant(key)
    second[1][0].pop("flag")


class Holder:
    @property
    def pair(self):
        return shared(1, return_down=True)


def change_property(holder: Holder) -> None:
    _, (down, _) = holder.pair
    down.pop("flag")


def change_either(key: int, flag: bool) -> None:
    pair = shared(key, return_down=True) if flag else copied(key, return_down=True)
    _, (down, _) = pair
    down.pop("flag")
"#;

/// A shallow copy `dict(**t)` at a position: its own items may change, the values it holds are
/// still the cached ones. A project function named `dict` copies nothing.
const SHALLOW_POSITIONS: &str = r#"from functools import cache


@cache
def tables(key: int) -> dict[str, list[int]]:
    return {"rows": []}


def pair(key: int):
    t = tables(key)
    return t, dict(**t)


def change_nested(key: int) -> None:
    _, copied = pair(key)
    copied["rows"].append(1)


def change_top(key: int) -> None:
    _, copied = pair(key)
    copied.pop("rows")


def change_shared(key: int) -> None:
    shared, _ = pair(key)
    shared.pop("rows")


def either(key: int, flag: bool):
    if flag:
        return tables(key), None
    return dict(**tables(key)), None


def change_either(key: int) -> None:
    first, _ = either(key, True)
    first.pop("rows")
"#;
const SHADOWED_DICT: &str = r#"from functools import cache


def dict(**kwargs):
    return {"rows": []}


@cache
def tables(key: int) -> dict[str, list[int]]:
    return {"rows": []}


def pair(key: int):
    t = tables(key)
    return None, dict(**t)


def change_nested(key: int) -> None:
    _, fresh = pair(key)
    fresh["rows"].append(1)
"#;

/// A declared producer's value at one position of a returned tuple (`MUT202`).
const SETTINGS_PAIR: &str = r#"from settings_lib import get_settings


def settings_and_fresh():
    return get_settings(), {}


def change_settings() -> None:
    settings, _ = settings_and_fresh()
    settings["debug"] = True


def change_fresh() -> None:
    _, fresh = settings_and_fresh()
    fresh["debug"] = True
"#;

#[test]
fn mut114_reads_each_position_of_a_returned_tuple() {
    let p = Project::new("mut114_return_positions");
    p.write("pyproject.toml", RO_CONFIG)
        .write("pkg/__init__.py", "");
    for b in BUNDLES {
        let module = BUNDLE
            .replace("UP_COPY", b.up_copy)
            .replace("DOWN_COPY", b.down_copy)
            .replace("LAST", b.last)
            .replace("CHANGED", b.changed)
            .replace("INDEX", b.index);
        p.write(&format!("pkg/{}.py", b.module), &module);
    }
    p.write("pkg/bundle_users.py", BUNDLE_USERS)
        .write("pkg/shallow_positions.py", SHALLOW_POSITIONS)
        .write("pkg/shadowed_dict.py", SHADOWED_DICT)
        .write("pkg/settings_pair.py", SETTINGS_PAIR)
        .write("pkg/forwarded.py", FORWARDED);
    let diags = diagnostics(&p, &["--select", "MUT114,MUT202"]);
    // What unpacking reaches is decided by the position it reads: the cached value of the
    // `down=True` call (line 18) or of the `down=False` call (line 14), never the value another
    // exit returns, and nothing through a copy of the value at that position. A subscript reads
    // the position too, and not the items of the `return up` exit, which `return_down=True` rules
    // out.
    let mut expected = Vec::new();
    for b in BUNDLES {
        let path = format!("pkg/{}.py", b.module);
        if b.reached.is_some() {
            expected.push(d(&path, 30, "MUT114", "use"));
        }
        if b.subscripted.is_some() {
            expected.push(d(&path, 34, "MUT114", "use_subscript"));
        }
    }
    expected.push(d("pkg/bundle_users.py", 7, "MUT114", "change_shared"));
    expected.push(d("pkg/forwarded.py", 18, "MUT114", "change_forwarded"));
    expected.push(d("pkg/forwarded.py", 25, "MUT114", "change_nested"));
    expected.push(d("pkg/forwarded.py", 41, "MUT114", "change_variant"));
    expected.push(d("pkg/forwarded.py", 54, "MUT114", "change_property"));
    expected.push(d("pkg/forwarded.py", 60, "MUT114", "change_either"));
    expected.push(d("pkg/shallow_positions.py", 37, "MUT114", "change_either"));
    expected.push(d("pkg/settings_pair.py", 10, "MUT202", "change_settings"));
    expected.push(d("pkg/shallow_positions.py", 16, "MUT114", "change_nested"));
    expected.push(d("pkg/shallow_positions.py", 26, "MUT114", "change_shared"));
    let mut reported = found(&diags);
    reported.sort();
    expected.sort();
    assert_eq!(reported, expected, "{diags:#?}");
    for b in BUNDLES {
        let name = b.module;
        let path = format!("pkg/{name}.py");
        let reports = [("use", b.reached), ("use_subscript", b.subscripted)];
        for (qualname, line) in reports {
            let Some(line) = line else {
                continue;
            };
            let diag = (diags.iter())
                .find(|x| x["path"] == path.as_str() && x["qualname"] == qualname)
                .unwrap();
            assert_eq!(diag["certainty"], "heuristic", "{diag:#?}");
            assert_eq!(diag["target"], format!("pkg.{name}.configs"), "{diag:#?}");
            let chain = related(diag);
            assert_eq!(
                chain.last(),
                Some(&(format!("`bundle` calls `pkg.{name}.configs`"), line)),
                "{diag:#?}"
            );
        }
    }
    let users = (diags.iter())
        .find(|x| x["path"] == "pkg/bundle_users.py")
        .unwrap();
    assert_eq!(
        related(users),
        vec![
            ("`change_shared` calls `pkg.no_copy.bundle`".to_owned(), 6),
            ("`bundle` calls `pkg.no_copy.configs`".to_owned(), 18),
        ]
    );
}

/// A value that is a cached dict on one path and a tuple of copies on the other, chosen in the
/// caller (`chosen`) or by a helper's two returns (`helper`): a subscript reaches the dict's items
/// (`# MUT114`), unpacking reads the tuple's position only, and nothing is reported when the dict
/// is a deep copy too.
const CHOSEN_TUPLES: &str = r#"import copy
from functools import lru_cache


@lru_cache
def cached_dict(k):
    return {0: [1]}


@lru_cache
def cached_list(k):
    return [[1]]


def copied_tuple(k):
    return (list(cached_list(k)[0]),)


def chosen(k, flag):
    x = cached_dict(k) if flag else copied_tuple(k)
    x[0].append(2)  # MUT114


def chosen_copies(k, flag):
    x = copy.deepcopy(cached_dict(k)) if flag else copied_tuple(k)
    x[0].append(2)


def helper(k, flag):
    if flag:
        return cached_dict(k)
    return copied_tuple(k)


def helper_copies(k, flag):
    if flag:
        return copy.deepcopy(cached_dict(k))
    return copied_tuple(k)


def through_helper(k, flag):
    helper(k, flag)[0].append(2)  # MUT114
    y = helper(k, flag)
    y[0].append(2)  # MUT114
    helper_copies(k, flag)[0].append(2)
    (first,) = helper(k, flag)
    first.append(2)
"#;

#[test]
fn mut114_a_subscript_of_a_cached_dict_or_a_copied_tuple_reaches_the_dict_items() {
    let p = Project::new("mut114_chosen_tuples");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/chosen.py", CHOSEN_TUPLES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let lines: Vec<u64> = (CHOSEN_TUPLES.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# MUT114"))
        .map(|(_, n)| n)
        .collect();
    let mut reported: Vec<u64> = (diags.iter())
        .map(|x| x["line"].as_u64().unwrap())
        .collect();
    reported.sort_unstable();
    assert_eq!(reported, lines, "{diags:#?}");
    for diag in &diags {
        assert_eq!(diag["certainty"], "heuristic", "{diag:#?}");
        assert_eq!(diag["target"], "pkg.chosen.cached_dict", "{diag:#?}");
    }
}

/// A helper that returns a cached dict on one path and a tuple holding another cached value on the
/// other, read at a position by a wrapper: the wrapper's value is what the tuple holds at the
/// position and the dict's items.
const POSITION_OF_EITHER: &str = r#"from functools import lru_cache


@lru_cache
def cached_dict(k):
    return {0: [1]}


@lru_cache
def cached_list(k):
    return [[1]]


def holding_tuple(k):
    return (cached_list(k),)


def helper(k, flag):
    if flag:
        return cached_dict(k)
    return holding_tuple(k)


def wrapper(k, flag):
    return helper(k, flag)[0]


def use(k, flag):
    wrapper(k, flag).append(2)
"#;

#[test]
fn mut114_a_wrapper_reading_a_position_of_either_value_keeps_both() {
    let p = Project::new("mut114_position_of_either");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/either.py", POSITION_OF_EITHER);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        found(&diags),
        [d("pkg/either.py", 29, "MUT114", "use")],
        "{diags:#?}"
    );
    assert_eq!(diags[0]["target"], "pkg.either.cached_dict", "{diags:#?}");
    let chain: Vec<String> = related(&diags[0]).into_iter().map(|(s, _)| s).collect();
    assert_eq!(
        chain,
        [
            "`use` calls `pkg.either.wrapper`",
            "`wrapper` calls `pkg.either.helper`",
            "`helper` calls `pkg.either.cached_dict`",
        ],
        "{diags:#?}"
    );
}

/// A wrapper whose exits are behind tests of its parameters: a call whose constant arguments
/// (by keyword, by position, or through a wrapper that hands its own parameter on) decide those
/// tests does not read what the exits it rules out return. A default, a constant that takes the
/// cached exit, and an argument heki cannot evaluate keep every exit it may take.
const CONSTANT_EXITS: &str = r#"from functools import lru_cache


@lru_cache
def configs(key, *, down):
    return {1: [key]}


def bundle(key, *, return_down=False):
    up = configs(key, down=False)
    down = dict(configs(key, down=True))
    if return_down:
        return (up, (down, None))
    return up


def bundle_pos(key, return_down=False):
    up = configs(key, down=False)
    down = dict(configs(key, down=True))
    if return_down:
        return (up, (down, None))
    return up


def bundle_given(key, given=None):
    up = configs(key, down=False)
    if given is None:
        return up
    return (up, (dict(given), None))


def forward(key, flag=False):
    return bundle(key, return_down=flag)


def cached_or_new(key, fresh=False):
    if fresh:
        return {}
    return configs(key, down=False)


def ruled_out(key):
    bundle(key, return_down=True)[1][0].pop()
    bundle_pos(key, True)[1][0].pop()
    forward(key, True)[1][0].pop()
    forward(key, flag=True)[1][0].pop()
    bundle_given(key, ())[1][0].pop()
    cached_or_new(key, True).clear()


def kept(key, flag):
    bundle(key)[1][0].pop()  # MUT114
    bundle(key, return_down=False)[1][0].pop()  # MUT114
    forward(key)[1][0].pop()  # MUT114
    bundle_given(key)[1][0].pop()  # MUT114
    bundle(key, return_down=flag)[1][0].pop()  # MUT114
    bundle(key, return_down=True)[0].pop(1)  # MUT114
    cached_or_new(key).clear()  # MUT114
"#;

#[test]
fn mut114_a_constant_argument_rules_out_the_exits_it_does_not_take() {
    let p = Project::new("mut114_constant_exits");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/exits.py", CONSTANT_EXITS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let lines: Vec<u64> = (CONSTANT_EXITS.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# MUT114"))
        .map(|(_, n)| n)
        .collect();
    let mut reported: Vec<u64> = (diags.iter())
        .map(|x| x["line"].as_u64().unwrap())
        .collect();
    reported.sort_unstable();
    assert_eq!(reported, lines, "{diags:#?}");
    for diag in &diags {
        assert_eq!(diag["target"], "pkg.exits.configs", "{diag:#?}");
    }
}

/// A value that two returned tuples may be: when each has positions, a read at a position reaches
/// both; a callee whose tuple has more positions than are kept makes every position unknown.
const JOINED_TUPLES: &str = r#"from functools import cache


@cache
def table(key):
    return {key: []}


def pair(key):
    return table(key), None


def wide(key):
    t = table(key)
    return (
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
    )


def known(key, flag):
    x = pair(key) if flag else pair(key)
    x[0].pop(key)  # MUT114


def wide_first(key, flag):
    x = wide(key) if flag else pair(key)
    x[0].pop(key)


def wide_second(key, flag):
    x = pair(key) if flag else wide(key)
    x[0].pop(key)


def looped(key, flag):
    x = pair(key)
    while flag:
        y = x
        x = y
    x[0].pop(key)  # MUT114
"#;

#[test]
fn mut114_a_position_of_joined_tuples_is_unknown_once_one_has_too_many_positions() {
    let p = Project::new("mut114_joined_tuples");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/joined.py", JOINED_TUPLES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let lines: Vec<u64> = (JOINED_TUPLES.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# MUT114"))
        .map(|(_, n)| n)
        .collect();
    let mut reported: Vec<u64> = (diags.iter())
        .map(|x| x["line"].as_u64().unwrap())
        .collect();
    reported.sort_unstable();
    assert_eq!(reported, lines, "{diags:#?}");
    for diag in &diags {
        assert_eq!(diag["target"], "pkg.joined.table", "{diag:#?}");
    }
}

/// Comprehensions collecting what wrappers of a shared value return.
const COLLECTING: &str = r#"from __future__ import annotations

from collections.abc import Sequence
from functools import lru_cache

from pkg.graph import Graph, Schema


def load(graph: Graph, raw: object) -> Schema:
    return graph.schema(raw)


def own_or_loaded(graph: Graph, item: Schema, raw: object) -> Schema:
    if raw is not None:
        return load(graph, raw)
    return item


def collect(graph: Graph, items: list[Schema], raw: object) -> list[Schema]:
    return [own_or_loaded(graph, item, raw) for item in items]


def collect_set(graph: Graph, items: Sequence[Schema], raw: object) -> set[Schema]:
    return {load(graph, raw) for _ in items}


def changed(schema: Schema) -> Schema:
    schema.items.append(1)
    return schema


def change_each(graph: Graph, raws: Sequence[object]) -> list[Schema]:
    return [changed(load(graph, raw)) for raw in raws]


@lru_cache
def table(name: str) -> dict[str, int]:
    return {name: 1}


def filled(acc: list[int]) -> dict[str, int]:
    acc.append(1)
    return table("a")


def collect_tables(accs: list[list[int]]) -> list[dict[str, int]]:
    return [filled(acc) for acc in accs]
"#;

#[test]
fn mut202_comprehension_collecting_wrapper_results_mutates_nothing() {
    let p = Project::new("mut202_collecting");
    p.write("pyproject.toml", RO_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/graph.py", GRAPH)
        .write("pkg/collecting.py", COLLECTING);
    // A comprehension appends its element, the result of the element's own call: no argument of
    // that call. Handing the shared value to a helper that changes it is a mutation. Python 3.11
    // runs a comprehension in a frame of its own, 3.12 inlines it (PEP 709): the report names
    // the function holding it in both.
    for (version, qualname) in [("py311", "change_each"), ("py312", "change_each")] {
        let diags = diagnostics(&p, &["--select", "MUT202", "--target-version", version]);
        assert_eq!(
            found(&diags),
            vec![d("pkg/collecting.py", 33, "MUT202", qualname)],
            "{version}: {diags:#?}"
        );
    }
}

// ============================================================================== MUT208

const INV_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.invalidation]]
name = "graph-index"
targets = ["DataType.data_types", "DataModel.fields"]
invalidators = ["GenerationStore.note_changed_models", "GenerationStore.refresh_now", "GenerationStore.notify", "settings_lib.flush"]
allowed-writers = ["pkg.generation.*"]
message = "tell the store which models changed"
"#;

const MODEL: &str = r#"from __future__ import annotations


class DataType:
    def __init__(self) -> None:
        self.data_types: list[DataType] = []


class DataModel:
    def __init__(self, fields: list[str] | None = None) -> None:
        self.fields: list[str] = []
        if fields:
            self._take(fields)

    def _take(self, fields: list[str]) -> None:
        self.fields.extend(fields)


def make_type() -> DataType:
    return DataType()


def _relink(node: DataType) -> None:
    node.data_types = []


def retarget(node: DataType) -> None:
    node.data_types = []
"#;
const GENERATION: &str = r#"from __future__ import annotations

from contextlib import contextmanager

from pkg.model import DataModel, DataType, _relink, retarget


class GenerationStore:
    def note_changed_models(self, *models: DataModel) -> None:
        self.changed = models

    def refresh_now(self) -> None:
        self.changed = ()

    async def notify(self, model: DataModel) -> None:
        self.changed = (model,)

    def set_types(self, node: DataType, items: list[DataType]) -> None:
        node.data_types = items

    def lookup(self) -> DataType:
        return DataType()

    def relink(self, node: DataType) -> None:
        _relink(node)
        retarget(node)

    @contextmanager
    def defer_refresh(self):
        yield
        self.refresh_now()
"#;
const PASSES: &str = r#"from __future__ import annotations

import copy

from settings_lib import flush

from pkg.generation import GenerationStore
from pkg.model import DataModel, DataType, make_type

ROOT = DataModel()


def narrow(store: GenerationStore, owner: DataModel, node: DataType, item: DataType) -> None:
    node.data_types = [item]
    if owner.fields:
        store.note_changed_models(owner)


def narrow_ok(store: GenerationStore, owner: DataModel, node: DataType, item: DataType) -> None:
    node.data_types = [item]
    store.note_changed_models(owner)


def branches_ok(store: GenerationStore, owner: DataModel, node: DataType, item: DataType) -> None:
    types = node.data_types
    types.append(item)
    if owner.fields:
        store.note_changed_models(owner)
    else:
        store.refresh_now()


def before_write(store: GenerationStore, node: DataType, item: DataType) -> None:
    store.refresh_now()
    node.data_types = [item]


def _announce(store: GenerationStore, owner: DataModel) -> None:
    store.note_changed_models(owner)


def through_helper_ok(store: GenerationStore, owner: DataModel) -> None:
    owner.fields.append("id")
    _announce(store, owner)


def _announce_if(store: GenerationStore, owner: DataModel, changed: bool) -> None:
    if changed:
        store.note_changed_models(owner)


def through_conditional_helper(store: GenerationStore, owner: DataModel) -> None:
    owner.fields.append("id")
    _announce_if(store, owner, True)


def _write(node: DataType, item: DataType) -> None:
    node.data_types = [item]


def _write_twice(node: DataType, item: DataType) -> None:
    _write(node, item)


def helper_write(store: GenerationStore, node: DataType, item: DataType) -> None:
    _write(node, item)


def helper_write_ok(store: GenerationStore, node: DataType, item: DataType) -> None:
    _write(node, item)
    store.refresh_now()


def two_level_helper(node: DataType, item: DataType) -> None:
    _write_twice(node, item)


def raises_ok(store: GenerationStore, node: DataType, item: DataType) -> None:
    node.data_types = [item]
    if not item.data_types:
        raise ValueError("empty")
    store.refresh_now()


def store_op_ok(store: GenerationStore, node: DataType) -> None:
    store.set_types(node, [])


def built_ok(store: GenerationStore, node: DataType) -> DataType:
    fresh = DataType()
    fresh.data_types = [node]
    copied = copy.copy(node)
    copied.data_types = []
    made = make_type()
    made.data_types.append(node)
    found = store.lookup()
    found.data_types = []
    _write(fresh, node)
    return fresh


def public_writer(node: DataType) -> None:
    node.data_types = []


def bulk_caller_ok(store: GenerationStore, node: DataType) -> None:
    public_writer(node)
    store.refresh_now()


def unannounced_writer(node: DataType) -> None:
    node.data_types.clear()


def announced_caller(store: GenerationStore, node: DataType) -> None:
    unannounced_writer(node)
    store.refresh_now()


def silent_caller(node: DataType) -> None:
    unannounced_writer(node)


def distant_writer(node: DataType) -> None:
    node.data_types.pop()


def _middle(node: DataType) -> None:
    distant_writer(node)


def distant_caller_ok(store: GenerationStore, node: DataType) -> None:
    _middle(node)
    store.note_changed_models()


def loop_ok(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    for item in items:
        node.data_types.append(item)
    store.refresh_now()


def loop_last_write(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    for item in items:
        store.refresh_now()
        node.data_types.append(item)


def until_full_ok(store: GenerationStore, node: DataType, item: DataType) -> None:
    while True:
        node.data_types.append(item)
        if len(node.data_types) > 3:
            break
    store.refresh_now()


def handled_ok(store: GenerationStore, node: DataType, item: DataType) -> None:
    try:
        node.data_types = [item]
        store.refresh_now()
    except KeyError:
        return


def deferred(store: GenerationStore, node: DataType) -> None:
    with store.defer_refresh():
        node.data_types = []


async def awaited_ok(store: GenerationStore, owner: DataModel) -> None:
    owner.fields.clear()
    await store.notify(owner)


async def not_awaited(store: GenerationStore, owner: DataModel) -> None:
    owner.fields.clear()
    store.notify(owner)


def external_invalidator_ok(node: DataType) -> None:
    node.data_types = []
    flush()


def reset_root() -> None:
    ROOT.fields.clear()


def _orphan(node: DataType) -> None:
    node.data_types = []


class Typed(DataType):
    def __init__(self, item: DataType) -> None:
        super().__init__()
        self.data_types = [item]

    def retype(self, item: DataType) -> None:
        self.data_types = [item]


def flagged_ok(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    changed = False
    for item in items:
        if item.data_types:
            node.data_types.append(item)
            changed = True
    if changed:
        store.refresh_now()


def flag_not_set(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    changed = False
    for item in items:
        node.data_types.append(item)
        if item.data_types:
            changed = True
    if changed:
        store.refresh_now()


def negated_flag_ok(store: GenerationStore, node: DataType, item: DataType) -> None:
    done = False
    node.data_types = [item]
    done = True
    if not done:
        return
    store.refresh_now()


def dead_branch(store: GenerationStore, node: DataType) -> None:
    node.data_types = []
    if False:
        store.refresh_now()


def phi_write(a: DataType, b: DataType, c: bool) -> None:
    node = a if c else b
    node.data_types = []


def compare_flag_ok(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    changed = False
    for item in items:
        node.data_types.append(item)
        changed = True
    if changed is True:
        store.refresh_now()


async def _aput(node: DataType) -> None:
    node.data_types = []


def schedule_put_ok(node: DataType) -> None:
    _aput(node)


async def awrite(node: DataType) -> None:
    node.data_types = []


def schedule(store: GenerationStore, node: DataType) -> None:
    awrite(node)
    store.refresh_now()


def _ping(node: DataType, n: int) -> None:
    node.data_types = []
    if n:
        _pong(node, n - 1)


def _pong(node: DataType, n: int) -> None:
    _ping(node, n)


def recurse(node: DataType) -> None:
    _ping(node, 2)


def _reset_twice(node: DataType, item: DataType) -> None:
    node.data_types = []
    node.data_types.append(item)


def reset_twice(node: DataType, item: DataType) -> None:
    _reset_twice(node, item)


def by_key(table: dict[str, DataType]) -> None:
    node: DataType = table["a"]
    node.data_types = []


def many_flags(store: GenerationStore, node: DataType, c0: bool, c1: bool, c2: bool, c3: bool, c4: bool, c5: bool, c6: bool, c7: bool, c8: bool, c9: bool, c10: bool, c11: bool, c12: bool) -> None:
    node.data_types = []
    f0 = False
    if c0:
        f0 = True
    f1 = False
    if c1:
        f1 = True
    f2 = False
    if c2:
        f2 = True
    f3 = False
    if c3:
        f3 = True
    f4 = False
    if c4:
        f4 = True
    f5 = False
    if c5:
        f5 = True
    f6 = False
    if c6:
        f6 = True
    f7 = False
    if c7:
        f7 = True
    f8 = False
    if c8:
        f8 = True
    f9 = False
    if c9:
        f9 = True
    f10 = False
    if c10:
        f10 = True
    f11 = False
    if c11:
        f11 = True
    f12 = False
    if c12:
        f12 = True
    if f0 and all([f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, f11, f12]):
        store.refresh_now()


def _fill_kids(node: DataType, items: list[DataType]):
    for item in items:
        node.data_types.append(item)
        yield item


def iterate_fill(node: DataType, items: list[DataType]) -> None:
    for _ in _fill_kids(node, items):
        pass


def iterate_fill_ok(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    for _ in _fill_kids(node, items):
        pass
    store.refresh_now()


def _drain(values) -> None:
    for _ in values:
        pass


def drain_fill(node: DataType, items: list[DataType]) -> None:
    _drain(_fill_kids(node, items))


def announce_before_iterating(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    pending = _fill_kids(node, items)
    store.refresh_now()
    for _ in pending:
        pass


def fill_kids(node: DataType, items: list[DataType]):
    for item in items:
        node.data_types.append(item)
        yield item


def consume_fill_ok(store: GenerationStore, node: DataType, items: list[DataType]) -> None:
    for _ in fill_kids(node, items):
        pass
    store.refresh_now()
"#;

fn inv_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", INV_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/generation.py", GENERATION)
        .write("pkg/passes.py", PASSES);
    p
}

#[test]
fn mut208_requires_an_invalidator_on_every_path_after_a_write() {
    let p = inv_project("mut208_paths");
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let s = "pkg/passes.py";
    // Not reported: an invalidator after the write (`narrow_ok`), one in each branch, a helper
    // that always announces, a helper write the caller announces, a raising path, a store
    // operation (exempt writer), objects the function builds or gets from a call, a public
    // writer every caller announces after the call (directly or through a private helper),
    // writes in a loop announced after it, a `while True:` loop, an exception handler, an
    // awaited invalidator, an external invalidator, a private helper without callers,
    // initializers writing their own `self`, and a flag set after every write that guards the
    // invalidator (`flagged_ok`, `negated_flag_ok`, `compare_flag_ok`), a private `async` helper
    // that is never awaited, and a public writer the exempt store calls (`retarget`). A flag some
    // writes leave unset, an invalidator behind `if False:`, the caller of an `async` writer that
    // does not await it (`awrite`), mutually recursive private writers (`recurse`), two writes of
    // one helper (one report at the call), an object reached through an item of a parameter, and
    // a function with more flag combinations than the path search follows are reported. A
    // private generator's write runs where it is iterated: reported at the iteration (also
    // after an invalidator called between the generator's call and its iteration) or at the
    // call of a helper that iterates it, and not when the change is announced after the loop
    // (`iterate_fill_ok`); a public generator whose caller announces after iterating it is not
    // reported (`consume_fill_ok`).
    assert_eq!(
        found(&diags),
        vec![
            d(s, 14, "MUT208", "narrow"),
            d(s, 35, "MUT208", "before_write"),
            d(s, 53, "MUT208", "through_conditional_helper"),
            d(s, 66, "MUT208", "helper_write"),
            d(s, 75, "MUT208", "two_level_helper"),
            d(s, 112, "MUT208", "unannounced_writer"),
            d(s, 146, "MUT208", "loop_last_write"),
            d(s, 167, "MUT208", "deferred"),
            d(s, 176, "MUT208", "not_awaited"),
            d(s, 186, "MUT208", "reset_root"),
            d(s, 199, "MUT208", "Typed.retype"),
            d(s, 215, "MUT208", "flag_not_set"),
            d(s, 232, "MUT208", "dead_branch"),
            d(s, 239, "MUT208", "phi_write"),
            d(s, 260, "MUT208", "awrite"),
            d(s, 279, "MUT208", "recurse"),
            d(s, 288, "MUT208", "reset_twice"),
            d(s, 293, "MUT208", "by_key"),
            d(s, 297, "MUT208", "many_flags"),
            d(s, 348, "MUT208", "iterate_fill"),
            d(s, 364, "MUT208", "drain_fill"),
            d(s, 370, "MUT208", "announce_before_iterating"),
        ],
        "{diags:#?}"
    );
    let by_name = |q: &str| diags.iter().find(|x| x["qualname"] == q).unwrap();
    let narrow = by_name("narrow");
    assert_eq!(narrow["target"], "graph-index:DataType.data_types");
    assert_eq!(
        narrow["message"],
        "`narrow` writes `DataType.data_types` (by attribute) and returns on some path without calling an invalidator of `graph-index`"
    );
    // The contract's `message`, then the first three writers that announce the change or need
    // not (the exempt store operation), by fully qualified name.
    assert_eq!(
        narrow["help"],
        "tell the store which models changed; announcing writers of `DataType.data_types`, \
         as examples only: `pkg.generation.GenerationStore.set_types`, `pkg.passes.branches_ok`, \
         `pkg.passes.compare_flag_ok`. When none does what this code means, \
         add a function where the contract allows it, or ask the contract's owner"
    );
    // A helper write is reported at the call, with the hops down to the write.
    let two = by_name("two_level_helper");
    assert!(
        two["message"]
            .as_str()
            .unwrap()
            .contains("(by attribute) via `pkg.passes._write`"),
        "{two}"
    );
    assert_eq!(
        related(two),
        vec![
            (
                "`two_level_helper` calls `pkg.passes._write_twice`".to_owned(),
                75
            ),
            ("`_write_twice` calls `pkg.passes._write`".to_owned(), 62),
        ]
    );
    // One report at the call stands for both writes of the helper (two violation sites);
    // every other report stands for one.
    let sites: Vec<(&str, u64)> = diags
        .iter()
        .filter(|x| x.get("sites").is_some())
        .map(|x| {
            (
                x["qualname"].as_str().unwrap(),
                x["sites"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(sites, vec![("reset_twice", 2)], "{diags:#?}");
    // A generator handed to a helper that iterates it: the chain goes through the helper.
    assert_eq!(
        related(by_name("drain_fill")),
        vec![
            ("`drain_fill` calls `pkg.passes._drain`".to_owned(), 364),
            ("`_drain` calls `pkg.passes._fill_kids`".to_owned(), 364),
        ]
    );
    // Without a contract the rule reports nothing.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    assert!(diagnostics(&p, &["--select", "MUT208"]).is_empty());
}

const BINDING_CONFIG: &str = r#"[[tool.heki.invalidation]]
name = "model"
targets = ["Model.items", "Model.x"]
invalidators = ["notify"]
"#;
const INITIALIZERS: &str = r#"class Model:
    def __init__(self) -> None:
        self.x = 0
        _reset_x(self)


def notify(m: Model) -> None:
    pass


def _reset_x(m: Model) -> None:
    m.x = 0


class Holder:
    model: Model

    def __init__(self, model: Model) -> None:
        self.model = model
        self.model.x = 1


class Keeper:
    model: Model

    def __init__(self, model: Model) -> None:
        self.model = model
        _touch(self)


def _touch(k: Keeper) -> None:
    k.model.x = 2


class Filled(Model):
    def __init__(self, xs: list[int]) -> None:
        super().__init__()
        self.items: list[int] = []
        any(self.items.append(x) for x in xs)

    def refill(self, xs: list[int]) -> None:
        any(self.items.append(x) for x in xs)
"#;

#[test]
fn mut208_initializers_build_only_their_own_self() {
    let p = Project::new("mut208_initializers");
    p.write("pyproject.toml", BINDING_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", INITIALIZERS);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let m = "pkg/models.py";
    // An initializer builds its own `self`, also through a helper it hands `self` to and a
    // generator expression using it; an object reached through `self`'s attributes existed
    // before (`Holder`, and `Keeper` through a helper), and so does the `self` of another method.
    assert_eq!(
        found(&diags),
        vec![
            d(m, 20, "MUT208", "Holder.__init__"),
            d(m, 28, "MUT208", "Keeper.__init__"),
            d(m, 42, "MUT208", "Filled.refill"),
        ],
        "{diags:#?}"
    );
    assert!(
        diags[1]["message"]
            .as_str()
            .unwrap()
            .contains("(by attribute) via `pkg.models._touch`"),
        "{diags:#?}"
    );
}

const BINDING: &str = r#"from __future__ import annotations


class Model:
    def __init__(self, other: Model | None = None) -> None:
        self.items: list[int] = []
        self.x = 0
        _fill(self.items)
        _set_x(self)
        if other is not None:
            _both(self, other.items)


def notify(m: Model) -> None:
    pass


def _fill(xs) -> None:
    xs.append(1)


def _set_x(o) -> None:
    o.x = 1


def _both(m: Model, xs) -> None:
    m.items = []
    xs.append(1)


def fill(m: Model) -> None:
    _fill(m.items)


def fill_ok(m: Model) -> None:
    _fill(m.items)
    notify(m)


def set_x(m: Model) -> None:
    _set_x(m)


def set_x_ok(m: Model) -> None:
    _set_x(m)
    notify(m)


import typing


class Positioned(typing.Protocol):
    x: int


def set_positioned(p: Positioned) -> None:
    _set_x(p)
"#;

#[test]
fn mut208_follows_the_fields_and_instances_bound_to_untyped_helper_arguments() {
    let p = Project::new("mut208_binding");
    p.write("pyproject.toml", BINDING_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", BINDING);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let m = "pkg/models.py";
    // A helper changing an argument it does not type writes the field or the instance the
    // caller binds to it (`fill`, `set_x`, `set_positioned`, and `other.items` in
    // `Model.__init__`); the initializer's own fields are its construction.
    assert_eq!(
        found(&diags),
        vec![
            d(m, 11, "MUT208", "Model.__init__"),
            d(m, 32, "MUT208", "fill"),
            d(m, 41, "MUT208", "set_x"),
            // An object typed with a protocol `Model` implements.
            d(m, 57, "MUT208", "set_positioned"),
        ],
        "{diags:#?}"
    );
    assert!(
        diags[1]["message"]
            .as_str()
            .unwrap()
            .starts_with("`fill` writes `Model.items` (through a helper) via `pkg.models._fill`"),
        "{diags:#?}"
    );
}

const PROTOCOL_BINDING: &str = r#"import typing


class Positioned(typing.Protocol):
    x: int


class Model:
    def __init__(self) -> None:
        self.x = 0


class Point:
    def __init__(self) -> None:
        self.x = 0


def notify(o) -> None:
    pass


def _set_x(o) -> None:
    o.x = 1


def set_positioned(p: Positioned) -> None:
    _set_x(p)
"#;

/// A helper writing an attribute of an object typed with a protocol writes it on the protocol
/// and on each implementation: each write is matched against the targets of its own class
/// (`Model.x` once, not once per class the object may be), and a target on the protocol covers
/// the write too.
#[test]
fn mut208_ties_a_helper_write_through_a_protocol_to_each_class_once() {
    let p = Project::new("mut208_protocol_binding");
    p.write(
        "pyproject.toml",
        "[[tool.heki.invalidation]]\nname = \"model\"\ntargets = [\"Model.x\"]\ninvalidators = [\"notify\"]\n\n[[tool.heki.invalidation]]\nname = \"positioned\"\ntargets = [\"Positioned.x\"]\ninvalidators = [\"notify\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/models.py", PROTOCOL_BINDING);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let mut messages: Vec<&str> = diags
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    messages.sort_unstable();
    assert_eq!(
        messages,
        vec![
            "`set_positioned` writes `Model.x` (through a helper) via `pkg.models._set_x` and returns on some path without calling an invalidator of `model`",
            "`set_positioned` writes `Positioned.x` (through a helper) via `pkg.models._set_x` and returns on some path without calling an invalidator of `positioned`",
        ],
        "{diags:#?}"
    );
}

#[test]
fn mut208_configuration_errors() {
    let p = inv_project("mut208_config");
    let fails = |config: &str, needle: &str| {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n{config}"),
        );
        let (code, _, stderr) = p.check(&["--select", "MUT208"]);
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains(needle), "{stderr}");
    };
    fails(
        "[[tool.heki.invalidation]]\nname = \"x\"\ntargets = [\"fields\"]\n",
        "invalid invalidation target `fields` (expected `Class.attr`)",
    );
    fails(
        "[[tool.heki.invalidation]]\nname = \"x\"\ntargets = [\"M.[a\"]\n",
        "invalid glob `[a` in invalidation.targets",
    );
    fails(
        "[[tool.heki.invalidation]]\nname = \"x\"\ntargets = [\"M.a\"]\ninvalidators = [\"a.[b\"]\n",
        "invalid glob `a.[b` in invalidation.invalidators",
    );
    fails(
        "[[tool.heki.invalidation]]\nname = \"x\"\ntargets = [\"M.a\"]\nallowed-writers = [\"a.[b\"]\n",
        "invalid glob `a.[b` in invalidation.allowed-writers",
    );
    let many: String = (0..65)
        .map(|i| format!("[[tool.heki.invalidation]]\nname = \"c{i}\"\ntargets = [\"M.a\"]\n"))
        .collect();
    fails(
        &many,
        "65 `invalidation` contracts declared; at most 64 are supported",
    );
}

// ======================================================================= language server

const LSP_CONFIG: &str = r#"[[invalidation]]
name = "index"
targets = ["Node.kids"]
invalidators = ["Index.refresh"]
"#;
const NODES: &str = "class Node:\n    def __init__(self):\n        self.kids = []\n\n\nclass Index:\n    def refresh(self):\n        self.stale = False\n";
const ANNOUNCE: &str =
    "from pkg.nodes import Index\n\n\ndef announce(index: Index):\n    index.refresh()\n";
const ANNOUNCE_SILENT: &str =
    "from pkg.nodes import Index\n\n\ndef announce(index: Index):\n    return index\n";
const ADD: &str = "from pkg.announce import announce\nfrom pkg.nodes import Index, Node\n\n\ndef _put(node: Node, kid):\n    node.kids.append(kid)\n\n\ndef add(index: Index, node: Node, kid):\n    _put(node, kid)\n    announce(index)\n";

/// Edit, write, and save `rel` (the way an editor saves a changed document).
fn save(lsp: &mut Lsp, p: &Project, rel: &str, version: i32, text: &str) {
    let u = uri(&p.dir.join(rel));
    lsp.change(&u, version, text);
    p.write(rel, text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": u}, "text": text}),
    );
}

#[test]
fn lsp_mut208_follows_a_helper_that_stops_announcing() {
    let p = Project::new("lsp_mut208");
    p.write("heki.toml", LSP_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/nodes.py", NODES)
        .write("pkg/announce.py", ANNOUNCE)
        .write("pkg/add.py", ADD);
    let add = uri(&p.dir.join("pkg/add.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&add, ADD);
    lsp.diagnostics(&add, <[Value]>::is_empty);
    // The helper in another file stops calling the invalidator: the write its caller makes
    // through a private helper is reported at the call; calling it again clears the report.
    lsp.open(&uri(&p.dir.join("pkg/announce.py")), ANNOUNCE);
    save(&mut lsp, &p, "pkg/announce.py", 2, ANNOUNCE_SILENT);
    let diags = lsp.diagnostics(&add, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT208"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 9, "character": 4})
    );
    assert!(
        diags[0]["message"]
            .as_str()
            .unwrap()
            .contains("via `pkg.add._put`"),
        "{diags:#?}"
    );
    save(&mut lsp, &p, "pkg/announce.py", 3, ANNOUNCE);
    lsp.diagnostics(&add, <[Value]>::is_empty);
    lsp.stop(true);
}

const GRAFT: &str =
    "from pkg.nodes import Node\n\n\ndef graft(node: Node, kid):\n    node.kids.append(kid)\n";
const RELAY: &str = "from pkg.graft import graft\nfrom pkg.nodes import Node\n\n\ndef forward(node: Node, kid):\n    graft(node, kid)\n";
const PLANTER: &str = "from pkg.nodes import Index, Node\nfrom pkg.relay import forward\n\n\ndef plant(index: Index, node: Node, kid):\n    forward(node, kid)\n    index.refresh()\n";
const PLANTER_SILENT: &str = "from pkg.nodes import Index, Node\nfrom pkg.relay import forward\n\n\ndef plant(index: Index, node: Node, kid):\n    forward(node, kid)\n";

#[test]
fn lsp_mut208_follows_a_distant_caller_that_stops_announcing() {
    // Only an `invalidation` contract is configured: the walk over the callers above a writer
    // alone makes the writer's file depend on every caller above it.
    let p = Project::new("lsp_mut208_distant");
    p.write("heki.toml", LSP_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/nodes.py", NODES)
        .write("pkg/graft.py", GRAFT)
        .write("pkg/relay.py", RELAY)
        .write("pkg/planter.py", PLANTER);
    let graft = uri(&p.dir.join("pkg/graft.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&graft, GRAFT);
    lsp.diagnostics(&graft, <[Value]>::is_empty);
    // The function two calls above the public writer stops announcing the change: the writer
    // is reported in its own file; announcing again clears the report.
    lsp.open(&uri(&p.dir.join("pkg/planter.py")), PLANTER);
    save(&mut lsp, &p, "pkg/planter.py", 2, PLANTER_SILENT);
    let diags = lsp.diagnostics(&graft, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT208"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 4, "character": 4})
    );
    save(&mut lsp, &p, "pkg/planter.py", 3, PLANTER);
    lsp.diagnostics(&graft, <[Value]>::is_empty);
    lsp.stop(true);
}

/// One `MUT208` report: a write to a declared target with no invalidator after it.
const UNANNOUNCED: &str = "\
class Store:
    def changed(self) -> None:
        pass


class Model:
    def __init__(self) -> None:
        self.fields: list[str] = []


def add(model: Model, name: str) -> None:
    model.fields.append(name)
";

const UNANNOUNCED_CONFIG: &str = "[project]\nname = \"t\"\n\n[[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"Model.fields\"]\ninvalidators = [\"Store.changed\"]\n";

/// `MUT109` names no rule (no code is an alias of another): a selector, a suppression, and a
/// baseline entry with it are read like any unknown code.
#[test]
fn the_former_code_of_the_invalidation_rule_names_no_rule() {
    let p = Project::new("mut208_former_code");
    p.write("pyproject.toml", UNANNOUNCED_CONFIG)
        .write("m.py", UNANNOUNCED);
    let (code, _, stderr) = p.heki(&["check", "--select", "MUT109"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("unknown rule selector `MUT109` in `--select`"),
        "{stderr}"
    );
    // A suppression with the former code suppresses nothing.
    p.write(
        "m.py",
        &UNANNOUNCED.replace(
            "model.fields.append(name)",
            "model.fields.append(name)  # heki: ignore[MUT109]",
        ),
    );
    let reported = found(&diagnostics(&p, &[]));
    assert_eq!(reported, vec![d("m.py", 12, "MUT208", "add")]);
    // A baseline entry with the former code allows nothing: the report is a regression, and the
    // entry can only be removed by recording the baseline again.
    p.write("m.py", UNANNOUNCED);
    let (code, _, stderr) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    assert!(recorded.contains("rule_code = \"MUT208\""), "{recorded}");
    p.write("b.toml", &recorded.replace("MUT208", "MUT109"));
    let (code, _, stderr) = p.check(&["--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("Found 1 Ratchet regression(s)")
            && stderr.contains("MUT109 `m.Model.fields` can shrink 1 -> 0"),
        "{stderr}"
    );
}

const DECLARED_OR_CACHED: &str = r#"import functools


def get_settings():
    return {"a": 1}


@functools.lru_cache
def cached_list():
    return [1]


def pair(flag):
    if flag:
        return (get_settings(),)
    return (cached_list(),)


def either(flag):
    if flag:
        return get_settings()
    return cached_list()


def cached_first(flag):
    if flag:
        return cached_list()
    return get_settings()
"#;

const DECLARED_OR_CACHED_USES: &str = r#"from declared_or_cached import cached_first, either, pair


def first(flag):
    pair(flag)[0].clear()


def root(flag):
    either(flag).clear()


def reversed_root(flag):
    cached_first(flag).clear()
"#;

/// Two exits that return a declared producer's value and a cached function's value at one place
/// (the value itself, or one position of a returned tuple) give a value that is both: a change of
/// it is reported under `MUT202` and under `MUT114`, whichever rules are selected and in either
/// order of the exits.
#[test]
fn a_declared_and_a_cached_value_at_one_place_keep_both_origins() {
    let p = Project::new("mut202_declared_or_cached");
    p.write("declared_or_cached.py", DECLARED_OR_CACHED)
        .write("uses.py", DECLARED_OR_CACHED_USES)
        .write(
            "pyproject.toml",
            "[[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"declared_or_cached.get_settings\"]\n",
        );
    let lines = |select: &str, rule: &str| -> Vec<(u64, String)> {
        (diagnostics(&p, &["--select", select]).iter())
            .filter(|d| d["rule_code"] == rule)
            .map(|d| {
                let producer = d["message"].as_str().unwrap().split('`').nth(3).unwrap();
                (d["line"].as_u64().unwrap(), producer.to_owned())
            })
            .collect()
    };
    let at = |producer: &str| -> Vec<(u64, String)> {
        [5, 9, 13]
            .map(|l| (l, format!("declared_or_cached.{producer}")))
            .to_vec()
    };
    for select in ["MUT202", "MUT114,MUT202"] {
        assert_eq!(lines(select, "MUT202"), at("get_settings"), "{select}");
    }
    for select in ["MUT114", "MUT114,MUT202"] {
        assert_eq!(lines(select, "MUT114"), at("cached_list"), "{select}");
    }
}

const SEVERAL_ARGUMENTS: &str = r#"from functools import cache


@cache
def defaults(lang: str) -> dict:
    return {"lang": lang}


@cache
def settings(lang: str) -> dict:
    return {"lang": lang}


def localize(view: dict, config: dict) -> None:
    view["title"] = "Preview"
    config["localized"] = True


def reads_view(view: dict, config: dict) -> None:
    config["title"] = view["title"]


def cached_first(lang: str) -> None:
    localize(defaults(lang), settings(lang))


def declared_first(lang: str) -> None:
    localize(settings(lang), defaults(lang))


def copy_under_a_flag(lang: str, own: bool) -> None:
    localize(dict(defaults(lang)) if own else defaults(lang), settings(lang))


def one_object_twice(lang: str) -> None:
    config = settings(lang)
    localize(config, config)


def two_objects_of_one_producer() -> None:
    localize(settings("en"), settings("ja"))


def one_argument(lang: str) -> None:
    reads_view(defaults(lang), settings(lang))


def either_helper(lang: str, swap: bool) -> None:
    helper = reads_view if swap else localize
    helper({"title": ""}, settings(lang))
"#;

/// A call is judged for each shared object it hands over to be changed, whichever parameter
/// takes it: the objects of one producer give one report of each rule, and so does an object the
/// call hands over twice or to several functions it may run.
#[test]
fn a_call_changing_several_shared_arguments_is_reported_for_each() {
    let p = Project::new("mut202_several_arguments");
    p.write("m.py", SEVERAL_ARGUMENTS).write(
        "pyproject.toml",
        "[[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"m.settings\"]\n",
    );
    let diags = diagnostics(&p, &["--select", "MUT114,MUT202"]);
    let mut lines: Vec<(u64, &str, &str)> = (diags.iter())
        .map(|d| {
            let producer = d["message"].as_str().unwrap().split('`').nth(3).unwrap();
            let rule = d["rule_code"].as_str().unwrap();
            (d["line"].as_u64().unwrap(), rule, producer)
        })
        .collect();
    lines.sort_unstable();
    let mut expected = Vec::new();
    for line in [24, 28, 32, 37, 41, 45, 50] {
        if line < 37 {
            expected.push((line, "MUT114", "m.defaults"));
        }
        expected.push((line, "MUT114", "m.settings"));
        expected.push((line, "MUT202", "m.settings"));
    }
    assert_eq!(lines, expected);
}

/// A cached function whose result a shallow `readonly-returns` contract protects, and helpers
/// changing below one parameter and the object of the other.
const ALIASED_ARGUMENTS: &str = r#"from functools import cache


@cache
def settings(lang: str) -> dict[str, list[int]]:
    return {"items": [], "size": [len(lang)]}


def below_first(a, b) -> None:
    a["items"].append(1)
    b["updated"] = [1]


def below_last(a, b) -> None:
    b["updated"] = [1]
    a["items"].append(1)


def change(lang: str) -> None:
    s = settings(lang)
"#;

/// Two changes of one object in one call may break different contracts: a run without options
/// fails when either breaks one, in whatever order the call hands the object over, and reports
/// the call once. It passes when none does: the change of what only the cache shares is a guess
/// it leaves out.
#[test]
fn a_call_changing_one_object_twice_breaks_what_either_change_breaks() {
    let contract = "[[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"m.settings\"]\ndeep = false\n";
    for (i, (call, code)) in [
        ("below_first(s, s)", 1),
        ("below_first(b=s, a=s)", 1),
        ("below_last(s, s)", 1),
        ("below_last(b=s, a=s)", 1),
        ("below_first(s, settings(lang))", 1),
        ("below_first(b=settings(lang), a=s)", 1),
        ("below_first(s, {})", 0),
        ("below_first(b={}, a=s)", 0),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("mut202_aliased_arguments_{i}"));
        p.write("m.py", &format!("{ALIASED_ARGUMENTS}    {call}\n"))
            .write("pyproject.toml", contract);
        let (exit, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(exit, code, "{call}: {stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        assert_eq!(diags.len(), usize::from(code == 1), "{call}: {stdout}");
        assert!(diags.iter().all(|d| d["rule_code"] == "MUT202"), "{call}");
    }
}

/// Calls of helpers with the parameters their arguments bind, by the rules each line gets.
const BOUND_BY_THE_CALL: &str = r#"import asyncio
from functools import cache, partial


@cache
def defaults(lang: str) -> dict:
    return {"lang": lang}


def settings(lang: str) -> list:
    return [{}]


def edit(a, b, c=None) -> None:
    a["title"] = "Preview"
    b["title"] = "Preview"


def direct(lang: str) -> None:
    edit(defaults(lang), settings(lang), {})  # MUT114 MUT202
    edit(settings(lang), defaults(lang))  # MUT114 MUT202
    edit(b=settings(lang), a={}, c=defaults(lang))  # MUT202
    edit({}, defaults(lang), settings(lang))  # MUT114


def through_partial(lang: str, rest: list) -> None:
    partial(edit, {})(defaults(lang), settings(lang))  # MUT114
    partial(edit, {})(settings(lang), defaults(lang))  # MUT202
    partial(partial(edit, {}), {})(settings(lang))
    partial(edit, {})(b=settings(lang))  # MUT202
    partial(edit, c={})(defaults(lang), settings(lang))  # MUT114 MUT202
    partial(edit, *rest)(settings(lang), defaults(lang))
    run = partial(edit, {}, {})
    run(settings(lang))


def unpacked(lang: str, rest: list) -> None:
    edit(defaults(lang), *settings(lang))  # MUT114
    edit(settings(lang), *rest)  # MUT202
    edit(*rest, settings(lang))
    edit(*rest, b=settings(lang))  # MUT202
    partial(edit, {})(settings(lang), *rest)  # MUT202


class Editor:
    def edit(self, a, b) -> None:
        a["title"] = "Preview"

    def bound(self, lang: str, rest: list) -> None:
        run = self.edit
        run(settings(lang), {})  # MUT202
        partial(self.edit, {})(settings(lang))
        self.edit(settings(lang), *rest)  # MUT202
        self.edit(*rest, settings(lang))


async def on_a_worker(lang: str, rest: list) -> None:
    await asyncio.to_thread(edit, defaults(lang), settings(lang))  # MUT114 MUT202
    await asyncio.to_thread(edit, defaults(lang), *settings(lang))  # MUT114
    await asyncio.to_thread(edit, *rest, settings(lang))
    await partial(asyncio.to_thread, edit)({}, {}, settings(lang))
    await partial(asyncio.to_thread, partial(edit, {}))({}, settings(lang))
"#;

/// An argument is judged by the parameter it binds: the ones a `functools.partial` object holds
/// come first, and past an argument `*` unpacks heki cannot tell the parameter.
#[test]
fn an_argument_is_changed_where_the_parameter_it_binds_is() {
    let p = Project::new("mut202_bound_arguments");
    p.write("m.py", BOUND_BY_THE_CALL).write(
        "pyproject.toml",
        "[[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"m.settings\"]\ndeep = false\n",
    );
    assert_marked(&p, BOUND_BY_THE_CALL, &["MUT114", "MUT202"]);
}

/// The rules besides `MUT202` and `MUT114` that read which parameter an argument binds, each
/// with a helper leaving its second parameter alone.
const BOUND_FOR_OTHER_RULES: &str = r#"from functools import partial

import pandas as pd


def fill(a, b=None) -> None:
    a.append(1)


def stack(a, b=None):
    return pd.concat([a, a])


def below_a_copy(meta: dict) -> dict:
    copied = dict(meta)
    fill(copied["direct"])  # MUT115
    partial(fill, [])(copied["held"])
    fill(*copied["unpacked"])
    return copied


def given_or_new(given: list | None) -> list:
    direct = given or []
    fill(direct)  # MUT112
    held = given or []
    partial(fill, [])(held)
    unpacked = given or []
    fill(*unpacked)
    return direct + held + unpacked


def part_or_new(whole, new=None) -> list:
    return [] if new else whole[0]


def part_of_given(given: list, rest: list) -> list:
    direct = part_or_new(given, rest)
    direct.append(1)  # MUT112
    held = partial(part_or_new, [[]])(len(rest))
    held.append(1)
    arguments = [[[]]]
    unpacked = part_or_new(*arguments)
    unpacked.append(1)
    return direct + held + unpacked


def rebuilt(parts: list, seed) -> object:
    direct = held = unpacked = pd.DataFrame()
    for part in parts:
        direct = stack(direct)  # DATA101
        held = partial(stack, seed)(held)
        unpacked = stack(*unpacked)
    return direct, held, unpacked


def searched(rows: list[int], queries: list[int]) -> int:
    total = 0
    for q in queries:
        total += rows.index(q)  # OPT112
        partial(fill, [])(rows)
        fill([], *rows)
    return total


def searched_and_changed(rows: list[int], queries: list[int]) -> int:
    total = 0
    for q in queries:
        total += rows.index(q)  # OPT112
        fill(rows)
    return total
"#;

/// The other rules reading what a helper does with an argument bind it as the call does.
#[test]
fn every_rule_binds_an_argument_as_the_call_does() {
    let p = Project::new("bound_arguments_other_rules");
    p.write("m.py", BOUND_FOR_OTHER_RULES);
    let rules = ["MUT112", "MUT115", "DATA101", "OPT112"];
    let diags = assert_marked(&p, BOUND_FOR_OTHER_RULES, &rules);
    let advice: Vec<bool> = (diags.iter())
        .filter(|d| d["rule_code"] == "OPT112")
        .map(|d| d.to_string().contains("the loop changes the list"))
        .collect();
    assert_eq!(advice, [false, true]);
}

/// Checks that `rules` report exactly the lines of `source`, the project's `m.py`, that name
/// them in a comment, and returns the reports.
#[track_caller]
fn assert_marked(p: &Project, source: &str, rules: &[&str]) -> Vec<Value> {
    let diags = diagnostics(p, &["--select", &rules.join(",")]);
    let mut found: Vec<(usize, &str)> = (diags.iter())
        .map(|d| {
            let line = usize::try_from(d["line"].as_u64().unwrap()).unwrap();
            (line, d["rule_code"].as_str().unwrap())
        })
        .collect();
    found.sort_unstable();
    let mut marked: Vec<(usize, &str)> = (source.lines().zip(1..))
        .filter_map(|(text, line)| Some((text.split_once("  # ")?.1, line)))
        .flat_map(|(codes, line)| codes.split(' ').map(move |code| (line, code)))
        .collect();
    marked.sort_unstable();
    assert_eq!(found, marked);
    diags
}

/// Functions returning a tuple display on one exit and an element of it read by a computed index
/// on the other, in both orders, and tuples read at a position counted from the end.
const POSITIONS_BY_EXIT: &str = r#"from functools import lru_cache


@lru_cache
def cached_list(k):
    return [k]


def tuple_first(i, flag):
    t = (cached_list(0), [])
    if flag:
        return t
    return t[i]


def element_first(i, flag):
    t = (cached_list(0), [])
    if flag:
        return t[i]
    return t


def pair():
    return (cached_list(0), [])


def reversed_pair():
    return ([], cached_list(0))


def from_end(k):
    return (cached_list(k), [])[-2]


def fresh_from_end(k):
    return (cached_list(k), [])[-1]


def out_of_range(k):
    return (cached_list(k), [])[-3]


def first_of_pair():
    return pair()[-2]


def last_of_pair():
    return pair()[-1]


def fresh_element(i):
    return ([], [])[i]
"#;

const POSITIONS_BY_EXIT_USES: &str = r#"from positions import (
    element_first,
    first_of_pair,
    fresh_element,
    fresh_from_end,
    from_end,
    last_of_pair,
    out_of_range,
    pair,
    reversed_pair,
    tuple_first,
)


def tuple_first_root(i):
    tuple_first(i, False).append(1)


def tuple_first_unpacked(i):
    shared, fresh = tuple_first(i, True)
    shared.append(1)
    fresh.append(1)


def element_first_root(i):
    element_first(i, True).append(1)


def element_first_unpacked(i):
    shared, fresh = element_first(i, False)
    shared.append(1)
    fresh.append(1)


def negative_reads(i):
    from_end(0).append(1)
    fresh_from_end(0).append(1)
    out_of_range(0).append(1)
    first_of_pair().append(1)
    last_of_pair().append(1)
    pair()[-2].append(1)
    pair()[-1].append(1)
    fresh_element(i).append(1)


def starred():
    first, *_, last = pair()
    first.append(1)
    last.append(1)
    *_, cached = reversed_pair()
    cached.append(1)
"#;

/// The positions of a returned tuple do not depend on which exit the walk back from the returns
/// meets first, an element read by a computed index of a tuple display is any of its elements,
/// and a negative index reads the position counted from the end of the tuple (none past its
/// start), in the function that builds the tuple and in its callers.
#[test]
fn mut114_positions_hold_in_every_exit_order_and_from_the_end() {
    let p = Project::new("mut114_positions_by_exit");
    p.write("positions.py", POSITIONS_BY_EXIT)
        .write("uses.py", POSITIONS_BY_EXIT_USES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let lines: Vec<(u64, String)> = (found(&diags).into_iter())
        .map(|(path, line, _, qualname)| {
            assert_eq!(path, "uses.py", "{diags:#?}");
            (line, qualname)
        })
        .collect();
    let expected = [
        (16, "tuple_first_root"),
        (21, "tuple_first_unpacked"),
        (26, "element_first_root"),
        (31, "element_first_unpacked"),
        (36, "negative_reads"),
        (39, "negative_reads"),
        (41, "negative_reads"),
        (48, "starred"),
        (51, "starred"),
    ]
    .map(|(l, q)| (l, q.to_owned()));
    assert_eq!(lines, expected, "{diags:#?}");
}

const FLAT_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "flat"
producers = ["lib.flat"]
"#;

const FLAT_LIB: &str = "def flat() -> list:\n    return []\n";

/// Elements of a tuple display picked by an index computed at run time, by an iteration, or
/// through a slice or a display unpacking it, with more read below the element.
const FLAT_PICKS: &str = r#"from lib import flat


def itself(i):
    return (flat(), [])[i]


def below(i):
    return (flat(), [[]])[i][0]


def below_by_negative_index(i):
    return (flat(), [[]])[i][-1]


def iterated():
    for x in (flat(), []):
        return x


def iterated_below():
    for x in (flat(), [[]]):
        return x[0]


def unpacked_below(i):
    first, _ = (flat(), [[]])[i]
    return first[0]


def itself_in_another_exit(i, flag):
    t = (flat(), [])
    if flag:
        return t[i]
    return t[i][0]


def sliced():
    return (flat(), [])[:1][0]


def sliced_below():
    return (flat(), [[]])[:1][0][0]


def unpacked_slice_below():
    (first,) = (flat(), [[]])[:1]
    return first[0]


def starred_below():
    _, *rest = ([[]], flat())
    return rest[0][0]


def unpacked_into_a_list():
    return [*(flat(), [])][0]


def copied_by_list():
    return list((flat(), []))[0]


def deep_iterated(rows):
    for x in rows:
        return x[0][0][0]


def uses_itself(i):
    itself(i).append(1)


def uses_below(i):
    below(i).append(1)


def uses_below_by_negative_index(i):
    below_by_negative_index(i).append(1)


def uses_iterated():
    iterated().append(1)


def uses_iterated_below():
    iterated_below().append(1)


def uses_unpacked_below(i):
    unpacked_below(i).append(1)


def uses_other_exit(i, flag):
    itself_in_another_exit(i, flag).append(1)


def uses_sliced():
    sliced().append(1)


def uses_sliced_below():
    sliced_below().append(1)


def uses_unpacked_slice_below():
    unpacked_slice_below().append(1)


def uses_starred_below():
    starred_below().append(1)


def uses_unpacked_into_a_list():
    unpacked_into_a_list().append(1)


def uses_copied_by_list():
    copied_by_list().append(1)
"#;

/// A computed index, an iteration, or an item of a slice or of `[*t]` of a tuple display reads
/// each element, and what is read below the element is read of it: the shallow producer's value
/// is protected where it is returned itself, not where one of its items is.
#[test]
fn mut202_a_computed_index_keeps_the_reads_below_the_element() {
    let p = Project::new("mut202_computed_index_below");
    p.write("pyproject.toml", FLAT_CONFIG)
        .write("lib.py", FLAT_LIB)
        .write("picks.py", FLAT_PICKS);
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let reported: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        reported,
        [
            "uses_itself",
            "uses_iterated",
            "uses_other_exit",
            "uses_sliced",
            "uses_unpacked_into_a_list",
            "uses_copied_by_list"
        ],
        "{diags:#?}"
    );
}

/// Items of constant slices of tuples: the positions the slice holds, of a display, of a tuple
/// another function returns, and of an iteration.
const FLAT_SLICES: &str = r#"from lib import flat


def pair():
    return flat(), []


def uneven(flag):
    if flag:
        return flat(), []
    return [], flat(), []


def after_first():
    return (flat(), [])[1:][0]


def head():
    return (flat(), [])[:1][0]


def last_alone():
    return (flat(), [])[-1:][0]


def reversed_second():
    return (flat(), [])[::-1][1]


def every_other_from_second():
    return (flat(), [], [])[1::2][0]


def past_the_slice():
    return (flat(), [], flat())[1:2][1]


def last_of_slice():
    return (flat(), [], [])[:2][-2]


def iterated_after_first():
    for x in (flat(), [])[1:]:
        return x


def iterated_head():
    for x in (flat(), [])[:1]:
        return x


def unpacked_head():
    (first,) = (flat(), [])[:1]
    return first


def called_after_first():
    return pair()[1:][0]


def called_head():
    return pair()[:1][0]


def called_from_end():
    return pair()[-2:][0]


def uneven_head(flag):
    return uneven(flag)[-2:][0]


def computed_bound(i):
    return (flat(), [])[i:][0]


def slice_of_slice():
    return (flat(), [], [])[1:][:1][0]


def uses_after_first():
    after_first().append(1)


def uses_head():
    head().append(1)


def uses_last_alone():
    last_alone().append(1)


def uses_reversed_second():
    reversed_second().append(1)


def uses_every_other_from_second():
    every_other_from_second().append(1)


def uses_past_the_slice():
    past_the_slice().append(1)


def uses_last_of_slice():
    last_of_slice().append(1)


def uses_iterated_after_first():
    iterated_after_first().append(1)


def uses_iterated_head():
    iterated_head().append(1)


def uses_unpacked_head():
    unpacked_head().append(1)


def uses_called_after_first():
    called_after_first().append(1)


def uses_called_head():
    called_head().append(1)


def uses_called_from_end():
    called_from_end().append(1)


def uses_uneven_head(flag):
    uneven_head(flag).append(1)


def uses_computed_bound(i):
    computed_bound(i).append(1)


def uses_slice_of_slice():
    slice_of_slice().append(1)
"#;

/// A constant slice of a tuple holds the positions its bounds and step give for the tuple's
/// length: an item of it, or each item an iteration reads, is the element at one of them. A slice
/// of a tuple of no one known length reads no position; bounds that are not constants, or a slice
/// of a slice, read each element.
#[test]
fn mut202_a_constant_slice_reads_the_positions_it_holds() {
    let p = Project::new("mut202_constant_slices");
    p.write("pyproject.toml", FLAT_CONFIG)
        .write("lib.py", FLAT_LIB)
        .write("picks.py", FLAT_SLICES);
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let reported: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        reported,
        [
            "uses_head",
            "uses_reversed_second",
            "uses_last_of_slice",
            "uses_iterated_head",
            "uses_unpacked_head",
            "uses_called_head",
            "uses_called_from_end",
            "uses_computed_bound",
            "uses_slice_of_slice"
        ],
        "{diags:#?}"
    );
}

/// A function returning a declared producer's value on one exit only: a call whose constant
/// argument takes another exit gets no shared value; a default, a constant taking that exit, or
/// an argument heki cannot evaluate does.
const FLAT_EXITS: &str = r#"from lib import flat


def pick(fresh=False):
    if fresh:
        return []
    return flat()


def pick_pair(fresh):
    shared = flat()
    if fresh:
        return ([], None)
    return (shared, None)


def pick_given(given=None):
    if given is None:
        return flat()
    return list(given)


def uses_fresh():
    pick(True).append(1)
    pick_pair(True)[0].append(1)
    pick_given(()).append(1)


def uses_default():
    pick().append(1)


def uses_pair_false():
    pick_pair(False)[0].append(1)


def uses_given_default():
    pick_given().append(1)


def uses_unknown(fresh):
    pick(fresh).append(1)
"#;

#[test]
fn mut202_a_constant_argument_rules_out_the_exits_it_does_not_take() {
    let p = Project::new("mut202_constant_exits");
    p.write("pyproject.toml", FLAT_CONFIG)
        .write("lib.py", FLAT_LIB)
        .write("exits.py", FLAT_EXITS);
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let reported: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        reported,
        [
            "uses_default",
            "uses_pair_false",
            "uses_given_default",
            "uses_unknown"
        ],
        "{diags:#?}"
    );
}

const UNEVEN: &str = r#"from functools import lru_cache


@lru_cache
def cached_list(k):
    return [k]


def uneven(flag):
    if flag:
        return cached_list(0), []
    return [], cached_list(1), []


def first(flag):
    uneven(flag)[0].append(1)


def last(flag):
    uneven(flag)[-1].append(1)


def second_from_end(flag):
    uneven(flag)[-2].append(1)
"#;

/// Tuples of different lengths at one position have a first element but no last one.
#[test]
fn mut114_tuples_of_different_lengths_read_no_position_from_the_end() {
    let p = Project::new("mut114_uneven_tuples");
    p.write("m.py", UNEVEN);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reported: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["first"], "{diags:#?}");
}

const SUBSCRIPT_TUPLES: &str = r#"def protected_list() -> list:
    return []


class Row:
    def __getitem__(self, key):
        return protected_list(), []


def shared_position(row: Row):
    row["a"][0].append(1)


def fresh_position(row: Row):
    row["a"][1].append(1)


def bound_position(row: Row):
    pair = row["a"]
    pair[0].append(1)


def as_call(row: Row):
    row.__getitem__("a")[0].append(1)
"#;

/// A subscript of an object whose class defines `__getitem__` is the value that method returns,
/// as its call is: each position of a tuple the method returns keeps its own origin.
#[test]
fn mut202_a_subscript_reads_the_tuple_positions_its_getitem_returns() {
    let p = Project::new("mut202_subscript_tuples");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"readonly\"\nproducers = [\"app.protected_list\"]\ndeep = true\n",
    )
    .write("app.py", SUBSCRIPT_TUPLES);
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let reported: Vec<(u64, &str)> = diags
        .iter()
        .map(|d| (d["line"].as_u64().unwrap(), d["qualname"].as_str().unwrap()))
        .collect();
    assert_eq!(
        reported,
        [
            (11, "shared_position"),
            (20, "bound_position"),
            (24, "as_call")
        ],
        "{diags:#?}"
    );
    assert!(
        diags.iter().all(|d| d["target"] == "app.protected_list"),
        "{diags:#?}"
    );
}

const OFFLOADED_SUBSCRIPT: &str = r#"from asgiref.sync import sync_to_async


def protected_list() -> list:
    return []


class Row:
    def __getitem__(self, key):
        return protected_list()


class OffloadedRow:
    @sync_to_async
    def __getitem__(self, key):
        return protected_list()


def direct(row: Row):
    row["a"].append(1)


def offloaded(row: OffloadedRow):
    row["a"].append(1)
"#;

/// A `__getitem__` an offloading decorator runs on a worker gives no result to the subscript:
/// only the plain method's subscript reads the protected list.
#[test]
fn mut202_an_offloaded_getitem_gives_the_subscript_no_result() {
    let p = Project::new("mut202_offloaded_getitem");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"readonly\"\nproducers = [\"app.protected_list\"]\n",
    )
    .write("app.py", OFFLOADED_SUBSCRIPT);
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let reported: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["direct"], "{diags:#?}");
}

/// An item whose totals a module keeps by object, and which functions announce the change of
/// which one. Run, `another(a, b)` leaves the old total of `a` in `Item.totals`.
const ITEMS: &str = r#"class Item:
    totals: dict[int, int] = {}
    current = None

    def __init__(self, price: int) -> None:
        self.price = price
        self.parts: list["Item"] = []
        self._shown = ""

    def total(self) -> int:
        return Item.totals.setdefault(id(self), self.price * 2)

    def refresh(self) -> None:
        self._shown = ""
        Item.totals.pop(id(self), None)

    def refresh_items(self) -> None:
        for part in self.parts:
            part._shown = ""

    def refresh_all(self) -> None:
        Item.totals.clear()

    @classmethod
    def clear(cls) -> None:
        cls.totals.clear()

    def set_price(self, price: int, other: "Item") -> None:
        self.price = price
        other.refresh()

    @property
    def renewed(self) -> "Item":
        self.refresh()
        return self


class Special(Item):
    pass


class Shop:
    def __init__(self, item: Item) -> None:
        self.item = item

    def announce(self) -> None:
        self.item.refresh()


def drop_all() -> None:
    Item.totals = {}
"#;

const ITEM_USES: &str = r#"import typing

from pkg.items import Item, Shop, Special, drop_all

SHARED = Item(1)


def another(a: Item, b: Item) -> None:
    a.price = 1
    b.refresh()


def next_one(items: list[Item]) -> None:
    previous = Item(0)
    for a in items:
        a.price = 1
        previous.refresh()
        previous = Item(0)


def _announce(x: Item) -> None:
    x.refresh()


def helper_for_another(a: Item, b: Item) -> None:
    a.price = 1
    _announce(b)


def _write(x: Item) -> None:
    x.price = 1


def written_by_a_helper(a: Item, b: Item) -> None:
    _write(a)
    b.refresh()


def attribute_of_another(shop: Shop, b: Item) -> None:
    shop.item.price = 1
    b.refresh()


def in_one_branch(a: Item, b: Item, first: bool) -> None:
    a.price = 1
    if first:
        a.refresh()
    else:
        b.refresh()


def of_a_subclass(a: Special, b: Special) -> None:
    a.price = 1
    b.refresh()


def the_same(a: Item) -> None:
    a.price = 1
    a.refresh()


def by_another_name(a: Item) -> None:
    b = a
    a.price = 1
    typing.cast(Item, b).refresh()


def every_object(a: Item, b: Item) -> None:
    a.price = 1
    Item.clear()
    a.price = 2
    drop_all()
    a.price = 3
    b.refresh_all()
    a.price = 4
    b.refresh_items()


def by_the_helper(a: Item) -> None:
    a.price = 1
    _announce(a)


def one_of_the_arguments(a: Item, b: Item) -> None:
    a.price = 1
    _announce_second(a, b)


def _announce_second(x: Item, y: Item) -> None:
    y.refresh()


def of_the_list(items: list[Item]) -> None:
    items[0].price = 1
    items[0].refresh()


def what_holds_it(a: Item) -> None:
    shop = Shop(a)
    a.price = 1
    shop.announce()


def stored_first(shop: Shop, a: Item) -> None:
    shop.item = a
    a.price = 1
    shop.announce()


def found(a: Item, find: typing.Callable[[], Item]) -> None:
    a.price = 1
    find().refresh()


def one_of_two(a: Item, b: Item, first: bool) -> None:
    a.price = 1
    target = a if first else b
    target.refresh()


def shared() -> None:
    SHARED.price = 1
    SHARED.refresh()


def unpacked(a: Item, more: list[Item]) -> None:
    a.price = 1
    _announce(*more)


def nested(a: Item) -> None:
    def announce() -> None:
        a.refresh()

    a.price = 1
    announce()


def written_and_announced(a: Item) -> None:
    _write(a)
    a.refresh()


def by_a_property(a: Item) -> None:
    a.price = 1
    a.renewed


def only_sometimes(a: Item, first: bool) -> None:
    a.price = 1
    if first:
        a.refresh()


def _announce_shared() -> None:
    SHARED.refresh()


def shared_by_a_helper() -> None:
    SHARED.price = 1
    _announce_shared()


def shared_but_another(b: Item) -> None:
    SHARED.price = 1
    b.refresh()


def _announce_in(box: dict[str, Item]) -> None:
    box["a"].refresh()


def in_a_dict(a: Item) -> None:
    box = {}
    box["a"] = a
    a.price = 1
    _announce_in(box)


def another_in_a_dict(a: Item, b: Item) -> None:
    box = {}
    box["a"] = b
    a.price = 1
    _announce_in(box)
"#;

fn items_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.invalidation]]
name = "price"
targets = ["pkg.items.Item.price"]
invalidators = ["Item.refresh", "Item.refresh_items", "Item.refresh_all", "Item.clear", "pkg.items.drop_all"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/items.py", ITEMS);
    p
}

/// A method of the written object's class that changes its own object only announces the change
/// of its receiver.
#[test]
fn an_invalidator_called_on_another_object_announces_nothing() {
    let p = items_project("mut208_objects");
    p.write("pkg/uses.py", ITEM_USES);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let s = "pkg/uses.py";
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/items.py", 29, "MUT208", "Item.set_price"),
            d(s, 9, "MUT208", "another"),
            d(s, 16, "MUT208", "next_one"),
            d(s, 26, "MUT208", "helper_for_another"),
            d(s, 35, "MUT208", "written_by_a_helper"),
            d(s, 40, "MUT208", "attribute_of_another"),
            d(s, 45, "MUT208", "in_one_branch"),
            d(s, 53, "MUT208", "of_a_subclass"),
            d(s, 150, "MUT208", "only_sometimes"),
            d(s, 165, "MUT208", "shared_but_another"),
            d(s, 183, "MUT208", "another_in_a_dict"),
        ],
        "{diags:#?}"
    );
    let message = |q: &str| {
        let found = diags.iter().find(|x| x["qualname"] == q).unwrap();
        found["message"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        message("another"),
        "`another` writes `pkg.items.Item.price` (by attribute) and returns on some path without calling \
         an invalidator of `price`: `Item.refresh` is called on another object"
    );
    assert!(
        message("helper_for_another").ends_with(": `_announce` is called on another object"),
        "{diags:#?}"
    );
    assert!(
        message("only_sometimes").ends_with("an invalidator of `price`"),
        "{diags:#?}"
    );
}

/// A contract over the attributes of two unrelated classes says of no invalidator which object
/// it is about.
#[test]
fn an_invalidator_of_a_contract_over_two_classes_announces_every_object() {
    let p = items_project("mut208_two_classes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[[tool.heki.invalidation]]\nname = \"price\"\ntargets = \
         [\"pkg.items.Item.price\", \"pkg.items.Shop.item\"]\ninvalidators = \
         [\"Item.refresh\"]\n",
    )
    .write(
        "pkg/uses.py",
        "from pkg.items import Item\n\n\ndef another(a: Item, b: Item) -> None:\n    a.price = 1\n    b.refresh()\n",
    );
    assert_eq!(found(&diagnostics(&p, &["--select", "MUT208"])), []);
}

/// Functions in which something between a change and its announcement may raise. Run with a
/// text that is no number, each reported one returns and leaves the old total kept.
const HANDLED: &str = r#"import contextlib
import logging

from pkg.items import Item

logger = logging.getLogger(__name__)


def swallowed(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except Exception:
        pass


def suppressed(a: Item, text: str) -> None:
    with contextlib.suppress(Exception):
        a.price = 1
        int(text)
        a.refresh()


def in_a_lock(a: Item, text: str, lock) -> None:
    try:
        with lock:
            a.price = 1
            int(text)
            a.refresh()
    except Exception:
        logger.warning("bad")


def handed_on(a: Item, text: str) -> None:
    try:
        try:
            a.price = 1
            int(text)
        except Exception:
            raise
        a.refresh()
    except Exception:
        pass


def raised_here(a: Item, wrong: bool) -> None:
    try:
        a.price = 1
        if wrong:
            raise ValueError
        a.refresh()
    except Exception:
        pass


def _announce(x: Item) -> None:
    x.refresh()


def before_a_helper(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        _announce(a)
    except Exception:
        pass


def _write(x: Item) -> None:
    x.price = 1


def after_a_helper(a: Item, text: str) -> None:
    try:
        _write(a)
        int(text)
        a.refresh()
    except Exception:
        pass


def after_another_call(a: Item, text: str) -> None:
    try:
        a.price = 1
        _show(a)
        int(text)
        a.refresh()
    except Exception:
        pass


def _show(x: Item) -> None:
    logger.info(x)


def _announce_or_not(x: Item, text: str) -> None:
    try:
        int(text)
        x.refresh()
    except Exception:
        pass


def through_a_helper(a: Item, text: str) -> None:
    a.price = 1
    _announce_or_not(a, text)


def refreshes_another(a: Item, b: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except Exception:
        b.refresh()


def by_index(a: Item, sizes: dict[str, int], key: str) -> None:
    try:
        a.price = 1
        sizes[key]
        a.refresh()
    except Exception:
        return


async def awaited(a: Item, wait) -> None:
    try:
        a.price = 1
        await wait
        a.refresh()
    except Exception:
        pass


def only_the_invalidator(a: Item) -> bool:
    try:
        a.price = 1
        a.refresh()
    except Exception:
        return False
    return True


def announced_in_the_handler(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except Exception:
        a.refresh()


def announced_by_a_helper_there(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except Exception:
        _announce(a)


def announced_after_the_handler(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
    except Exception:
        pass
    a.refresh()


def announced_in_the_end(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
    except Exception:
        pass
    finally:
        a.refresh()


def raised_again(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except Exception as e:
        raise RuntimeError from e


def raises_before(a: Item, text: str) -> None:
    try:
        price = int(text)
        a.price = price
        a.refresh()
    except Exception:
        pass


def not_suppressed(a: Item, text: str, lock) -> None:
    with lock:
        a.price = 1
        int(text)
        a.refresh()


def tried_again(a: Item, texts: list[str]) -> None:
    for text in texts:
        try:
            a.price = 1
            int(text)
        except Exception:
            continue
        a.refresh()
    a.refresh()


def behind_a_flag(a: Item, text: str, wanted: bool) -> None:
    changed = False
    try:
        if wanted:
            a.price = 1
            changed = True
        if changed:
            a.refresh()
        int(text)
    except Exception:
        pass


def announced_before(a: Item, text: str) -> None:
    try:
        a.price = 1
        a.refresh()
        _show(a)
        int(text)
        a.refresh()
    except Exception:
        pass


def in_a_later_try(a: Item, text: str) -> None:
    a.price = 1
    _show(a)
    _show(a)
    try:
        int(text)
        a.refresh()
    except Exception:
        pass


def announced_before_the_try(a: Item, text: str) -> None:
    a.price = 1
    _announce(a)
    try:
        int(text)
        a.refresh()
    except Exception:
        pass


def after_a_finally(a: Item, text: str) -> None:
    try:
        try:
            a.price = 1
        finally:
            _show(a)
        int(text)
        a.refresh()
    except Exception:
        pass


def another_class(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except (KeyError, ValueError):
        pass


def another_class_suppressed(a: Item, text: str) -> None:
    with contextlib.suppress(ValueError):
        a.price = 1
        int(text)
        a.refresh()


def after_another_class(a: Item, text: str) -> None:
    try:
        a.price = 1
        int(text)
        a.refresh()
    except KeyError:
        raise
    except Exception:
        pass


async def _write_later(x: Item) -> None:
    x.price = 1


async def awaited_helper(a: Item) -> None:
    try:
        await _write_later(a)
        a.refresh()
    except Exception:
        pass


def _write_or_not(x: Item, text: str) -> bool:
    try:
        x.price = 1
        int(text)
        x.refresh()
    except Exception:
        return False
    return True


def told_of_it(a: Item, text: str) -> None:
    if not _write_or_not(a, text):
        a.refresh()


def not_told(a: Item, text: str) -> None:
    _write_or_not(a, text)


async def _write_or_not_later(x: Item, text: str) -> bool:
    return _write_or_not(x, text)


async def awaited_and_told(a: Item, text: str) -> None:
    if not await _write_or_not_later(a, text):
        a.refresh()


def past_an_inner_clause(a: Item, text: str) -> None:
    try:
        try:
            a.price = 1
            int(text)
        except KeyError:
            pass
        a.refresh()
    except Exception:
        pass


def _announce_or_tell(x: Item, text: str) -> bool:
    try:
        int(text)
        x.refresh()
    except Exception:
        return False
    return True


def announces_when_told(a: Item, text: str) -> None:
    a.price = 1
    if not _announce_or_tell(a, text):
        a.refresh()
"#;

/// A change is not announced where an exception raised after it, before the invalidator, is
/// handled in the function by a clause that takes any. A caller that reads what the function
/// returns may announce it then.
#[test]
fn an_exception_after_the_write_skips_the_invalidator() {
    let p = items_project("mut208_handled");
    p.write("pkg/uses.py", HANDLED);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let reported: Vec<(u64, &str, Option<u64>)> = (diags.iter())
        .filter(|d| d["path"] == "pkg/uses.py")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let handled = message.split_once("an exception after the write is handled at line ");
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap(),
                handled.map(|(_, line)| line.parse().unwrap()),
            )
        })
        .collect();
    assert_eq!(
        reported,
        [
            (11, "swallowed", Some(14)),
            (20, "suppressed", Some(19)),
            (28, "in_a_lock", Some(31)),
            (38, "handed_on", Some(43)),
            (49, "raised_here", Some(53)),
            (63, "before_a_helper", Some(66)),
            (76, "after_a_helper", Some(79)),
            (85, "after_another_call", Some(89)),
            (106, "through_a_helper", None),
            (112, "refreshes_another", Some(115)),
            (121, "by_index", Some(124)),
            (130, "awaited", Some(133)),
            (244, "in_a_later_try", Some(250)),
            (267, "after_a_finally", Some(272)),
            (294, "after_another_class", Some(299)),
            (331, "not_told", Some(320)),
            (346, "past_an_inner_clause", Some(351)),
        ],
        "{diags:#?}"
    );
}

/// Two definitions of one function, each with a handler of its own.
const TWICE: &str = r#"import sys

from pkg.items import Item


def _show(x: Item) -> None:
    print(x.total())


if sys.platform == "win32":

    def silent_last(a: Item) -> None:
        try:
            a.price = 1
            _show(a)
            a.refresh()
        except Exception:
            pass

    def silent_first(a: Item) -> None:
        try:
            a.price = 1
            _show(a)
            a.refresh()
        except Exception:
            a.refresh()

else:

    def silent_last(a: Item) -> None:
        try:
            a.price = 1
            _show(a)
            a.refresh()
        except Exception:
            a.refresh()

    def silent_first(a: Item) -> None:
        try:
            a.price = 1
            _show(a)
            a.refresh()
        except Exception:
            pass
"#;

#[test]
fn the_handlers_of_each_definition_of_a_function_are_its_own() {
    let p = items_project("mut208_handled_twice");
    p.write("pkg/uses.py", TWICE);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    assert_eq!(
        found(&diags),
        [
            d("pkg/items.py", 29, "MUT208", "Item.set_price"),
            d("pkg/uses.py", 14, "MUT208", "silent_last"),
            d("pkg/uses.py", 40, "MUT208", "silent_first"),
        ]
    );
}

/// Handlers are told apart up to a number of them: an exception that goes to a later one is not
/// followed.
#[test]
fn a_handler_past_the_first_ones_of_a_function_is_not_followed() {
    let p = items_project("mut208_many_handlers");
    let mut source =
        "from pkg.items import Item\n\n\ndef many(a: Item, texts: list[str]) -> None:\n".to_owned();
    for i in 0..64 {
        source += &format!(
            "    try:\n        a.price = {i}\n        int(texts[{i}])\n        a.refresh()\n    except Exception:\n        return\n"
        );
    }
    p.write("pkg/uses.py", &source);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let lines: Vec<u64> = (diags.iter())
        .filter(|d| d["path"] == "pkg/uses.py")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let followed: Vec<u64> = (0..63).map(|i| 6 + 6 * i).collect();
    assert_eq!(lines, followed, "{diags:#?}");
}

/// Calls between a change and its announcement that are taken not to raise.
const LOGGED: &str = r#"import logging

from pkg.items import Item

logger = logging.getLogger(__name__)


def logged(a: Item, text: str) -> None:
    try:
        a.price = 1
        logger.info("changed to %s", text, exc_info=True)
        logging.warning("changed")
        a.refresh()
    except Exception:
        logger.error("not a number")


def asked(a: Item, x: object) -> None:
    try:
        a.price = 1
        if isinstance(x, Item) and callable(x):
            seen = (id(x), type(x), getattr(x, "name", None))
        a.refresh()
    except Exception:
        pass
"#;

#[test]
fn a_log_line_between_a_write_and_the_invalidator_does_not_raise() {
    let p = items_project("mut208_logged");
    p.write("pkg/uses.py", LOGGED);
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT208"])),
        [d("pkg/items.py", 29, "MUT208", "Item.set_price")]
    );
}

/// Calls that raise on some runs, and calls heki does not know to raise.
const MAY_RAISE: &str = r#"import json
import logging

from pkg.items import Item

logger = logging.getLogger(__name__)


def argument(a: Item, text: str) -> None:
    try:
        a.price = 1
        logger.info(int(text))
        a.refresh()
    except Exception:
        pass


def loaded(a: Item, text: str) -> None:
    try:
        a.price = 1
        json.loads(text)
        a.refresh()
    except Exception:
        pass


def opened(a: Item, path: str) -> None:
    try:
        a.price = 1
        open(path).close()
        a.refresh()
    except Exception:
        pass


def not_known(a: Item, log, name: str) -> None:
    try:
        a.price = 1
        log.info("changed")
        names = dict(price=getattr(a, name))
        print(names)
        a.refresh()
    except Exception:
        pass
"#;

#[test]
fn a_call_known_to_raise_on_some_runs_is_followed() {
    let p = items_project("mut208_may_raise");
    p.write("pkg/uses.py", MAY_RAISE);
    let s = "pkg/uses.py";
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT208"])),
        [
            d("pkg/items.py", 29, "MUT208", "Item.set_price"),
            d(s, 11, "MUT208", "argument"),
            d(s, 20, "MUT208", "loaded"),
            d(s, 29, "MUT208", "opened"),
        ]
    );
}

/// Helpers an API runs with arguments the call does not show: they may be handed the changed
/// object. `asyncio.to_thread(f, b)` shows them.
const RUN_BY_OTHERS: &str = r#"import asyncio

from asgiref.sync import sync_to_async

from pkg.items import Item


def _announce(x: Item) -> None:
    x.refresh()


async def offloaded(a: Item) -> None:
    a.price = 1
    await sync_to_async(_announce)(a)


async def offloaded_by_name(a: Item) -> None:
    a.price = 1
    later = sync_to_async(_announce)
    await later(a)


def mapped(a: Item) -> None:
    a.price = 1
    list(map(_announce, [a]))


def mapped_method(a: Item) -> None:
    a.price = 1
    list(map(Item.refresh, [a]))


async def in_a_thread(a: Item) -> None:
    a.price = 1
    await asyncio.to_thread(_announce, a)


async def another_in_a_thread(a: Item, b: Item) -> None:
    a.price = 1
    await asyncio.to_thread(_announce, b)


@sync_to_async
def _announce_aside(x: Item) -> None:
    x.refresh()


async def by_an_offloaded_helper(a: Item) -> None:
    a.price = 1
    await _announce_aside(a)
"#;

#[test]
fn an_api_that_runs_a_helper_may_hand_it_the_changed_object() {
    let p = items_project("mut208_run_by_others");
    p.write("pkg/uses.py", RUN_BY_OTHERS);
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT208"])),
        [
            d("pkg/items.py", 29, "MUT208", "Item.set_price"),
            d("pkg/uses.py", 39, "MUT208", "another_in_a_thread"),
        ]
    );
}

/// Changes of one object among announcements of others, each unannounced one marked with the
/// invalidator that is called on another object, or with `handled` where an exception skips the
/// announcement.
const VERY_OBJECT: &str = r#"import functools
import sys

import vendor
from pkg.base import Titled


class Item(Titled):
    totals: dict[int, int] = {}
    version = 0

    def __init__(self, price: int) -> None:
        self.price = price
        self.parts: list["Item"] = []
        self._shown = ""

    def refresh(self) -> None:
        self._shown = ""
        Item.totals.pop(id(self), None)

    def flush(self) -> None:
        del self._shown

    def renumber(self) -> None:
        self.__class__.version += 1

    def unlink(self, other: "Item") -> None:
        setattr(other, "_shown", "")

    def forget(self) -> None:
        self._shown = ""
        vendor.forget(self)

    def hand_on(self) -> None:
        self._shown = ""
        Item.totals["last"] = self.price

    @property
    def shown(self) -> str:
        return self._shown

    @shown.setter
    def shown(self, text: str) -> None:
        self._shown = text
        Item.totals.clear()

    def blank(self) -> None:
        self.shown = ""

    def blank_by_name(self) -> None:
        setattr(self, "shown", "")

    def untitle(self) -> None:
        del self.title

    def relabel(self) -> None:
        self.label = ""

    @functools.lru_cache
    def total(self) -> int:
        return self.price

    def recount(self) -> None:
        self.total.cache_clear()

    def drop_the_last(self) -> None:
        Item.totals.pop(-1, self.price)

    def empty_the_first(self) -> None:
        self.parts[0]._shown = ""

    def share(self) -> None:
        Item.totals.update({0: self.price})


class Sale(Item):
    @property
    def label(self) -> str:
        return self._shown

    @label.setter
    def label(self, text: str) -> None:
        self._shown = text
        Item.totals.clear()


class Shop:
    def __init__(self, item: Item) -> None:
        self.item = item

    @property
    def _shown(self) -> str:
        return ""

    @_shown.setter
    def _shown(self, text: str) -> None:
        Item.totals.clear()


def _show(item: Item) -> None:
    print(item)


def _write(item: Item) -> None:
    item.price = 1


def past_another(a: Item, b: Item, text: str) -> None:
    try:
        a.price = 1  # handled
        b.refresh()
        int(text)
        a.refresh()
    except Exception:
        pass


def before_a_flag(a: Item, text: str, wanted: bool) -> None:
    changed = False
    try:
        if wanted:
            a.price = 1  # handled
            changed = True
        int(text)
        if changed:
            a.refresh()
    except Exception:
        pass


def shown_as_a_part(a: Item, b: Item) -> None:
    _write(a)  # Item.refresh
    b.refresh()
    _show([a])


def through_the_class(a: Item, b: Item) -> None:
    a.price = 1  # Item.refresh
    Item.refresh(b)


def through_the_class_itself(a: Item) -> None:
    a.price = 1
    Item.refresh(a)


def every_version(a: Item, b: Item) -> None:
    a.price = 1
    b.renumber()


def unlinked(a: Item, b: Item) -> None:
    a.price = 1
    b.unlink(a)


def forgotten(a: Item, b: Item) -> None:
    a.price = 1
    b.forget()


def handed_on(a: Item, b: Item) -> None:
    a.price = 1
    b.hand_on()


def blanked(a: Item, b: Item) -> None:
    a.price = 1
    b.blank()


def blanked_by_name(a: Item, b: Item) -> None:
    a.price = 1
    b.blank_by_name()


def untitled(a: Item, b: Item) -> None:
    a.price = 1
    b.untitle()


def relabeled(a: Item, b: Item) -> None:
    a.price = 1  # Item.relabel
    b.relabel()


def relabeled_on_sale(a: Item, b: Sale) -> None:
    a.price = 1
    b.relabel()


def recounted(a: Item, b: Item) -> None:
    a.price = 1
    b.recount()


def dropped(a: Item, b: Item) -> None:
    a.price = 1
    b.drop_the_last()


def emptied(a: Item, b: Item) -> None:
    a.price = 1
    b.empty_the_first()


def shared(a: Item, b: Item) -> None:
    a.price = 1
    b.share()


def witness(a: Item, b: Item) -> None:
    a.refresh()
    a.price = 1  # Item.flush
    b.flush()


def stored_before(shop: Shop, a: Item) -> None:
    shop.item = a
    a.price = 1
    shop.item.refresh()


def read_back(shop: Shop, a: Item) -> None:
    shop.item = a
    shop.item.price = 1
    a.refresh()


def in_a_list(a: Item) -> None:
    items = [a]
    a.price = 1
    items[0].refresh()


def in_a_list_in_a_dict(a: Item) -> None:
    items = {"all": [a]}
    a.price = 1
    items["all"][0].refresh()


def in_an_instance(a: Item) -> None:
    shop = Shop(a)
    a.price = 1
    shop.item.refresh()


def iterated(a: Item) -> None:
    items = [a]
    a.price = 1
    for item in items:
        item.refresh()
        return
    a.refresh()


def in_a_list_of_others(a: Item, b: Item) -> None:
    items = [b]
    a.price = 1  # Item.refresh
    items[0].refresh()


def in_another_instance(a: Item, b: Item) -> None:
    theirs = Shop(b)
    a.price = 1  # Item.refresh
    theirs.item.refresh()


def among_unknown_ones(a: Item) -> None:
    items: list[Item] = [vendor.load()]
    a.price = 1
    items[0].refresh()


def a_part_added_later(a: Item, b: Item) -> None:
    _write(a)  # Item.refresh
    b.refresh()
    a.parts.append(b)


if sys.platform == "win32":

    def twice(a: Item, b: Item, text: str) -> None:
        try:
            b.price = 1
            int(text)
            b.refresh()
        except Exception:
            b.refresh()

else:

    def twice(a: Item, b: Item, text: str) -> None:
        try:
            a.price = 1  # handled
            int(text)
            a.refresh()
        except Exception:
            b.refresh()
"#;

/// A base of [`VERY_OBJECT`]'s item in another module, with a property that has a deleter.
const TITLED: &str = r#"titles: dict[int, str] = {}


class Titled:
    @property
    def title(self) -> str:
        return titles[id(self)]

    @title.deleter
    def title(self) -> None:
        titles.clear()
"#;

#[test]
fn a_change_is_announced_of_the_very_object_on_every_path() {
    let p = Project::new("mut208_very_object");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.invalidation]]
name = "price"
targets = ["pkg.items.Item.price"]
invalidators = ["Item.refresh", "Item.flush", "Item.renumber", "Item.unlink", "Item.forget", "Item.hand_on", "Item.blank", "Item.blank_by_name", "Item.untitle", "Item.relabel", "Item.recount", "Item.drop_the_last", "Item.empty_the_first", "Item.share"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/base.py", TITLED)
    .write("pkg/items.py", VERY_OBJECT);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let why = |message: &str| match message.split_once(": ").map(|(_, why)| why) {
        Some(why) if why.starts_with("an exception after") => "handled".to_owned(),
        why => why
            .unwrap_or_default()
            .split('`')
            .nth(1)
            .unwrap_or_default()
            .to_owned(),
    };
    let reported: Vec<(u64, String)> = (diags.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                why(d["message"].as_str().unwrap()),
            )
        })
        .collect();
    let marked: Vec<(u64, String)> = (VERY_OBJECT.lines().zip(1..))
        .filter_map(|(line, n)| Some((n, line.split_once("  # ")?.1.to_owned())))
        .collect();
    assert_eq!(reported, marked, "{diags:#?}");
}

/// The handlers of two definitions of one function are told apart up to the most of each: here 40
/// and 40.
#[test]
fn each_definition_of_a_function_has_handlers_of_its_own_up_to_the_most() {
    let p = items_project("mut208_many_handlers_twice");
    let body: String = (0..40)
        .map(|i| {
            format!(
                "        try:\n            a.price = {i}\n            int(texts[{i}])\n            a.refresh()\n        except Exception:\n            pass\n"
            )
        })
        .collect();
    let definition = format!("    def many(a: Item, texts: list[str]) -> None:\n{body}");
    p.write(
        "pkg/uses.py",
        &format!(
            "import sys\n\nfrom pkg.items import Item\n\nif sys.platform == \"win32\":\n{definition}else:\n{definition}"
        ),
    );
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    let lines: Vec<u64> = (diags.iter())
        .filter(|d| d["path"] == "pkg/uses.py")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let written = |first: u64| (0..40).map(move |i| first + 6 * i);
    let expected: Vec<u64> = written(8).chain(written(8 + 6 * 40 + 2)).collect();
    assert_eq!(lines, expected, "{diags:#?}");
}

/// `load` is of a contract covering the result alone and one covering what is below it, and
/// `other` of a contract of its own.
const TWO_CONTRACTS: &str = r#"[[readonly-returns]]
name = "shallow"
producers = ["shop.load"]

[[readonly-returns]]
producers = ["shop.loa*"]
deep = true

[[readonly-returns]]
name = "of-other"
producers = ["shop.other"]
"#;

const CHANGES: &str = r#"_KEPT = {"x": {"currency": "EUR"}}


def load() -> dict[str, dict[str, str]]:
    return _KEPT


def other() -> dict[str, dict[str, str]]:
    return _KEPT


def change_both(inner: dict[str, str], outer: dict[str, dict[str, str]]) -> None:
    inner["currency"] = "USD"
    outer["x"] = {}


def below() -> None:
    load()["x"]["currency"] = "USD"


def at_the_top() -> None:
    load()["x"] = {}


def folded() -> None:
    d = load()
    change_both(d["x"], d)


def of_either(preview: bool) -> None:
    d = load() if preview else other()
    d["x"] = {}
"#;

/// The message of a change names each contract it breaks, as the messages of the other contract
/// rules do: of the reports folded into one, the contracts of all, and of a value that comes
/// from one of two producers, those of both. A contract without a `name` is named by its first
/// producer. A contract the change does not break is not named.
#[test]
fn a_changed_shared_result_names_the_contracts_that_forbid_it() {
    let p = Project::new("ro_message_names_contracts");
    p.write("shop.py", CHANGES)
        .write("heki.toml", TWO_CONTRACTS);
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<(&str, &str)> = (stdout.lines())
        .filter(|line| line.contains(": MUT202 "))
        .map(|line| {
            let caller = line.split('`').nth(1).unwrap();
            (caller, line.split_once(", which ").unwrap().1)
        })
        .collect();
    assert_eq!(
        found,
        [
            ("below", "`readonly-returns` contract `shop.loa*` forbids"),
            (
                "at_the_top",
                "`readonly-returns` contracts `shallow` and `shop.loa*` forbid"
            ),
            (
                "folded",
                "`readonly-returns` contracts `shallow` and `shop.loa*` forbid"
            ),
            (
                "of_either",
                "`readonly-returns` contracts `shallow` and `shop.loa*` and `of-other` forbid"
            ),
        ],
        "{stdout}"
    );
}

/// A table with a name in braces gives one contract for each value, and the message names those
/// the change breaks.
#[test]
fn a_changed_shared_result_names_each_value_of_a_table_that_forbids_it() {
    let p = Project::new("ro_message_names_values");
    p.write(
        "heki.toml",
        "[[readonly-returns]]\nname = \"shared\"\nproducers = [\"org.{domain}.load\"]\n",
    )
    .write("org/__init__.py", "")
    .write("app.py", "from org import a, b\n\n\ndef either(billing: bool) -> None:\n    d = b.load() if billing else a.load()\n    d[\"x\"] = 1\n\n\ndef one() -> None:\n    b.load()[\"x\"] = 1\n");
    for module in ["org/a.py", "org/b.py", "org/c.py"] {
        p.write(
            module,
            "_KEPT = {}\n\n\ndef load() -> dict[str, int]:\n    return _KEPT\n",
        );
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    for (line, forbidden) in [
        (6, "contracts `shared[a]` and `shared[b]` forbid"),
        (10, "contract `shared[b]` forbids"),
    ] {
        let report = (stdout.lines()).find(|l| l.starts_with(&format!("app.py:{line}:")));
        let ending = format!(", which `readonly-returns` {forbidden}");
        assert!(report.is_some_and(|r| r.ends_with(&ending)), "{stdout}");
    }
}
