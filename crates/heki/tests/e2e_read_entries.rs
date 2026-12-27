//! `read-owners` targets naming one entry of the mapping an attribute holds
//! (`Class.attr["key"]`), end to end through the real binary: which entries each use of the
//! value reads, what the reports say, the reads on objects of unknown class, and the
//! configuration errors.

mod common;

use common::Project;
use serde_json::Value;

/// What a read says of the entry `k`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Reads {
    /// It looks `k` up.
    Key,
    /// It may read any entry.
    Any,
    /// It does not read `k`.
    Other,
}
use Reads::{Any, Key, Other};

const MODEL: &str = r#"from collections import defaultdict
from collections.abc import Iterator, Mapping
from typing import Any, Dict, Final, Literal, Protocol, TypedDict

KEY: Final = "k"
OTHER = "other"


class Loud(dict[str, Any]):
    def __getitem__(self, key: str) -> Any:
        return super().__getitem__("k")

    def get(self, key: str, default: Any = None) -> Any:
        return super().get("k", default)

    def __contains__(self, key: object) -> bool:
        return super().__contains__("k")


class Filling(dict[str, Any]):
    def __missing__(self, key: str) -> Any:
        return self["k"]


class Mapped(Mapping[str, Any]):
    def __getitem__(self, key: str) -> Any:
        return KEY

    def __iter__(self) -> Iterator[str]:
        return iter(())

    def __len__(self) -> int:
        return 0


class Quiet(dict[str, Any]):
    pass


class Aliased(Dict[str, Any]):
    pass


class Shape(TypedDict):
    k: int
    other: int


class Part:
    pass


class Order:
    def __init__(self, given: Any = None) -> None:
        self.meta: dict[str, Any] = {}
        self.given: Any = given
        self.either: dict[str, Any] | Loud = {}
        self.mapped: Mapped = Mapped()
        self.loud: Loud = Loud()
        self.filling: Filling = Filling()
        self.quiet: Quiet = Quiet()
        self.aliased: Aliased = Aliased()
        self.counts: defaultdict[str, int] = defaultdict(int)
        self.shape: Shape = {"k": 1, "other": 2}
        self.rows: list[str] = []
        self.name: str = ""
        self.part: Part = Part()


class HasMeta(Protocol):
    meta: dict[str, Any]
"#;

const HEAD: &str = r#"import copy
from operator import attrgetter, itemgetter
from typing import Literal

import app.model
from app.model import KEY, OTHER, HasMeta, Loud, Order


def take(value): ...


"#;

/// The bodies of functions of an `o: Order`, each with what it says of the entry `k`.
const FORMS: &[(&str, Reads)] = &[
    // Lookups of a constant key, which is an entry's where it is a string.
    ("return o.meta['k']", Key),
    ("return o.meta['other']", Other),
    ("return o.meta.get('k')", Key),
    ("return o.meta.get('other', 'k')", Other),
    ("return 'k' in o.meta", Key),
    ("return 'other' not in o.meta", Other),
    ("return o.meta.__contains__('k')", Key),
    ("return o.meta.__contains__('other')", Other),
    ("return o.meta.__getitem__('k')", Key),
    ("return o.meta.__getitem__('other')", Other),
    ("return dict.get(o.meta, 'k')", Key),
    ("return dict.get(o.meta, 'other')", Other),
    ("return o.meta[KEY]", Key),
    ("return o.meta[OTHER]", Other),
    ("return o.meta[app.model.KEY]", Key),
    ("return o.meta[0]", Other),
    ("return [o.meta[key] for key in ('a', 'k')]", Key),
    ("return [o.meta[key] for key in ('a', 'b')]", Other),
    (
        "match o.meta:\n        case {'k': v}:\n            return v",
        Any,
    ),
    (
        "match o.meta:\n        case {'other': v}:\n            return v",
        Any,
    ),
    (
        "match o.meta:\n        case {'other': v, **rest}:\n            return rest",
        Any,
    ),
    ("return o.meta.get(None)", Other),
    ("return o.meta.get(True)", Other),
    ("return o.meta.get(1.5)", Other),
    ("return o.meta.get(b'k')", Other),
    ("return o.meta.get(...)", Other),
    // An unpacking takes the keys in their order.
    ("a, b = o.meta\n    return a", Any),
    ("[*rest] = o.meta\n    return rest", Any),
    // The value looked up is another object.
    ("o.meta['other'].append('k')", Other),
    ("return o.meta['other']['k']", Other),
    ("return take(o.meta['other'])", Other),
    ("return take(o.meta['k'])", Key),
    // Stores read no entry; a method that gives the entry back reads it.
    ("o.meta['k'] = 1", Other),
    ("del o.meta['k']", Other),
    ("o.meta['k'] += 1", Key),
    ("o.meta['other'] += 1", Other),
    ("o.meta |= {'k': 1}", Other),
    ("o.meta = o.meta or {}", Other),
    ("o.meta.update(k=1)", Other),
    ("o.meta.__setitem__('k', 1)", Other),
    ("o.meta.__delitem__('k')", Other),
    ("o.meta.clear()", Other),
    ("o.meta.pop('k', None)", Other),
    ("return o.meta.pop('k')", Key),
    ("return o.meta.pop('other')", Other),
    ("o.meta.setdefault('k', [])", Other),
    ("o.meta.setdefault('k', []).append(1)", Key),
    ("return o.meta.popitem()", Any),
    // Tests of the value, not of an entry.
    ("return 1 if o.meta else 2", Other),
    ("return not o.meta", Other),
    ("return o.meta is None", Other),
    ("return isinstance(o.meta, dict)", Other),
    ("return (o.meta or {}).get('other')", Other),
    ("return (o.meta or {}).get('k')", Key),
    ("return o.meta and o.meta['other']", Any),
    ("return hasattr(o, 'meta')", Other),
    // The whole value.
    ("return o.meta", Any),
    ("return dict(o.meta)", Any),
    ("return take(o.meta)", Any),
    ("return {**o.meta}", Any),
    ("return [*o.meta]", Any),
    ("return list(o.meta.items())", Any),
    ("return o.meta.keys()", Any),
    ("return o.meta.get", Any),
    ("return len(o.meta)", Any),
    ("return bool(o.meta)", Any),
    ("return o.meta == {}", Any),
    ("return o.meta | {}", Any),
    ("return {} | o.meta", Any),
    ("return copy.copy(o.meta)", Any),
    ("for key in o.meta:\n        take(key)", Any),
    ("o.quiet = o.meta", Any),
    ("take(None).meta = o.meta", Any),
    ("o.meta['other'] = o.meta", Any),
    ("return lambda: o.meta['other']", Other),
    ("m = o.meta\n    return lambda: m['other']", Any),
    ("m = o.meta\n    m.update(m)", Any),
    ("m = o.meta\n    return m.get('other', m)", Any),
    ("return o.meta.get(*('other',))", Any),
    ("return o.meta.get()", Any),
    ("return list.count(*o.meta)", Any),
    ("return itemgetter('other')(o.meta)", Any),
    ("return attrgetter('meta')(o)['other']", Any),
    // Through names.
    ("m = o.meta\n    return m['other'], m.get('more')", Other),
    ("m = o.meta\n    return m['other'], m.get('k')", Key),
    ("m = o.meta\n    take(m['other'])\n    take(m)", Any),
    (
        "m = o.meta if take(1) else {}\n    return m['other']",
        Other,
    ),
    ("m = o.meta if take(1) else {}\n    return m['k']", Key),
    (
        "m = o.meta\n    m |= {'k': 1}\n    return m['other']",
        Other,
    ),
    ("m = o.meta\n    m |= {'k': 1}\n    return m", Any),
    ("m = o.meta\n    del m", Other),
    // The attribute read by name.
    ("return getattr(o, 'meta')['other']", Other),
    ("return getattr(o, 'meta')['k']", Key),
    ("return getattr(o, 'meta', {})", Any),
    ("return o.__dict__['meta']['other']", Other),
    ("return o.__dict__['meta']['k']", Key),
    ("return o.__dict__.get('meta')['other']", Other),
    ("return o.__dict__.get('meta')", Any),
];

const CONFIG: &str =
    "[project]\nname = \"app\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT206\"]\n\n";

fn project(name: &str, contracts: &str, reads: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &format!("{CONFIG}{contracts}"))
        .write("app/__init__.py", "")
        .write("app/model.py", MODEL)
        .write("app/reads.py", reads);
    p
}

/// A `read-owners` contract on `targets` (TOML values) that allows the module of the model.
fn owners(targets: &str) -> String {
    format!(
        "[[tool.heki.read-owners]]\nname = \"entry\"\ntargets = [{targets}]\nallowed-readers = [\"app.model\"]\n"
    )
}

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (found.into_iter())
        .filter(|d| ["MUT203", "MUT206"].contains(&d["rule_code"].as_str().unwrap()))
        .collect()
}

fn text<'d>(d: &'d Value, key: &str) -> &'d str {
    d[key].as_str().unwrap()
}

/// `(function, rule, target)` of every report.
fn found(diags: &[Value]) -> Vec<(&str, &str, &str)> {
    let mut out: Vec<_> = (diags.iter())
        .map(|d| (text(d, "qualname"), text(d, "rule_code"), text(d, "target")))
        .collect();
    out.sort_unstable();
    out
}

/// One function `f<i>(o: <class>)` for each of `bodies`.
fn functions<'b>(class: &str, bodies: impl Iterator<Item = &'b str>) -> String {
    let defs = (bodies.enumerate())
        .map(|(i, body)| format!("def f{i}(o: {class}):\n    {body}\n"))
        .collect::<Vec<_>>();
    format!("{HEAD}{}", defs.join("\n\n"))
}

/// What the messages of the reports of `f<i>` say it reads of `target`.
fn read_by(diags: &[Value], i: usize, target: &str) -> Reads {
    let of: Vec<&str> = (diags.iter())
        .filter(|d| {
            let name = text(d, "qualname");
            name.split('.').next() == Some(&format!("f{i}"))
        })
        .map(|d| text(d, "message"))
        .collect();
    let reads = format!("reads `{target}` (");
    assert!(of.iter().all(|m| m.contains(&reads)), "f{i}: {of:#?}");
    match of.as_slice() {
        [] => Other,
        found if found.iter().any(|m| m.contains("which may read any key)")) => Any,
        _ => Key,
    }
}

/// A read is one of a target `Class.attr["k"]` when a use of the value looks `k` up, and when one
/// may read any entry: it reads the value whole, hands it on, or looks up a key heki cannot tell.
/// A lookup of another key, a store, and a test whether there is a value are none.
#[test]
fn each_use_of_the_value_reads_the_entries_it_looks_up() {
    let reads = functions("Order", FORMS.iter().map(|(body, _)| *body));
    let target = r#"app.model.Order.meta["k"]"#;
    let p = project("entries_forms", &owners(&format!("'{target}'")), &reads);
    let diags = diagnostics(&p);
    let wrong: Vec<_> = (FORMS.iter().enumerate())
        .map(|(i, (body, expected))| (*body, *expected, read_by(&diags, i, target)))
        .filter(|(_, expected, says)| expected != says)
        .collect();
    assert!(wrong.is_empty(), "(body, expected, found): {wrong:#?}");
    let first = (diags.iter())
        .find(|d| text(d, "qualname") == "f0")
        .unwrap();
    assert_eq!(
        text(first, "message"),
        "`f0` reads `app.model.Order.meta[\"k\"]` (by attribute) outside the read owners of `entry`"
    );
}

/// `Class.attr` names every read of the attribute, whatever it reads of the value.
#[test]
fn a_target_without_a_key_names_every_read() {
    let forms = FORMS.iter().map(|(body, _)| *body);
    let p = project(
        "entries_whole",
        &owners("'app.model.Order.meta'"),
        &functions("Order", forms),
    );
    let diags = diagnostics(&p);
    let silent: Vec<&str> = (FORMS.iter().enumerate())
        .filter(|(i, _)| read_by(&diags, *i, "app.model.Order.meta") != Key)
        .map(|(_, (body, _))| *body)
        .collect();
    assert_eq!(silent, Vec::<&str>::new());
}

const CLASSES: &str = r#"

def loud_item(o: Order):
    return o.loud["other"]


def loud_get(o: Order):
    return o.loud.get("other")


def loud_in(o: Order):
    return "other" in o.loud


def filling(o: Order):
    return o.filling["other"]


def filling_get(o: Order):
    return o.filling.get("other")


def filling_by_name(o: Order):
    return o.filling.__getitem__("other")


def filling_by_class(o: Order):
    return dict.__getitem__(o.filling, "other")


def mapped_get(o: Order):
    return o.mapped.get("other")


def either_get(o: Order):
    return o.either.get("other")


def either_item(o: Order):
    return o.either["other"]


def given(o: Order):
    return o.given.get("other")


def given_loud(o: Order):
    value = o.given
    if isinstance(value, Loud):
        return value.get("other")
    return None


def quiet(o: Order):
    return o.quiet["other"]


def quiet_key(o: Order):
    return o.quiet["k"]


def aliased_key(o: Order):
    return o.aliased["k"]


def counts(o: Order):
    return o.counts["other"]


def shape(o: Order):
    return o.shape["other"]


def shape_key(o: Order):
    return o.shape["k"]


def rows(o: Order):
    return take(o.rows), o.rows[0]


def name(o: Order):
    return take(o.name)


def part(o: Order):
    return take(o.part)
"#;

/// A lookup may read any entry for any key where one of the classes the value may be of, as the
/// tests before the lookup leave them, has a lookup of its own: the library's `get` and `in` call
/// `__getitem__`, and that `__missing__`. A builtin's lookup reads the entry it is asked for, and a
/// value of unknown class is taken as a builtin's. A table naming every attribute reads none that
/// holds no mapping.
#[test]
fn the_class_of_the_value_says_what_a_lookup_reads() {
    let p = project(
        "entries_classes",
        &owners("{ classes = 'app.model.Order', attributes = '*', key = 'k' }"),
        &format!("{HEAD}{CLASSES}"),
    );
    let diags = diagnostics(&p);
    let mut said: Vec<(&str, &str)> = (diags.iter())
        .map(|d| {
            let message = text(d, "message");
            let from = message.find("reads `").unwrap() + "reads `".len();
            (
                text(d, "qualname"),
                message[from..].split(" outside").next().unwrap(),
            )
        })
        .collect();
    said.sort_unstable();
    let key = |name, attr: &str| {
        (
            name,
            format!("app.model.Order.{attr}[\"k\"]` (by attribute)"),
        )
    };
    let any = |name, attr: &str| {
        let read = "(by attribute, which may read any key)";
        (name, format!("app.model.Order.{attr}[\"k\"]` {read}"))
    };
    let expected = [
        key("aliased_key", "aliased"),
        any("either_get", "either"),
        any("either_item", "either"),
        any("filling", "filling"),
        any("filling_by_class", "filling"),
        any("filling_by_name", "filling"),
        any("filling_get", "filling"),
        any("given_loud", "given"),
        any("loud_get", "loud"),
        any("loud_in", "loud"),
        any("loud_item", "loud"),
        any("mapped_get", "mapped"),
        key("quiet_key", "quiet"),
        key("shape_key", "shape"),
    ];
    let expected: Vec<(&str, &str)> = expected.iter().map(|(f, m)| (*f, &**m)).collect();
    assert_eq!(said, expected);
}

const PARAMETERS: &str = r#"

def literal(o: Order, key: Literal["a", "b"]):
    return o.meta[key]


def literal_key(o: Order, key: Literal["a", "k"]):
    return o.meta[key]


def computed(o: Order, key: str):
    return o.meta[key]


def built(o: Order, key: str):
    return o.meta[f"other_{key}"]


def through_protocol(h: HasMeta):
    return h.meta["k"]


def other_through_protocol(h: HasMeta):
    return h.meta["other"]


def _look(o: Order):
    return o.meta["k"], o.meta["other"]


def calls(o: Order):
    return _look(o)


def _skip(o: Order):
    return o.meta["other"]


def calls_skip(o: Order):
    return _skip(o)
"#;

/// The key of a parameter is one of its `Literal` strings, else any; a read through a protocol
/// that the target's class alone implements is one of its entry; and a private helper's read is
/// reported at its callers, as one of the attribute is.
#[test]
fn keys_of_parameters_protocols_and_private_helpers() {
    let target = r#"app.model.Order.meta["k"]"#;
    let p = project(
        "entries_parameters",
        &owners(&format!("'{target}'")),
        &format!("{HEAD}{PARAMETERS}"),
    );
    let diags = diagnostics(&p);
    let read = |name| (name, "MUT203", target);
    assert_eq!(
        found(&diags),
        vec![
            read("built"),
            read("calls"),
            read("computed"),
            read("literal_key"),
            read("through_protocol"),
        ]
    );
}

const THREE: &str = r#"

def key(o: Order):
    return o.meta["k"]


def other(o: Order):
    return o.meta["other"]


def whole(o: Order):
    return dict(o.meta)


def tests(o: Order):
    return o.meta is None
"#;

/// A read of an entry a target names is reported under it alone beside a target of the whole
/// attribute, as a write is, and one that may read any entry under the attribute.
#[test]
fn a_read_is_one_report_of_the_target_that_says_most() {
    let (whole, key) = ("app.model.Order.meta", r#"app.model.Order.meta["k"]"#);
    for (name, targets) in [
        ("entries_both", format!("'{whole}', '{key}'")),
        ("entries_both_turned", format!("'{key}', '{whole}'")),
    ] {
        let p = project(name, &owners(&targets), &format!("{HEAD}{THREE}"));
        assert_eq!(
            found(&diagnostics(&p)),
            vec![
                ("key", "MUT203", key),
                ("other", "MUT203", whole),
                ("tests", "MUT203", whole),
                ("whole", "MUT203", whole),
            ],
            "{name}"
        );
    }
}

/// The `key` of an attribute table names the entry, and an `exclude` entry with a key takes the
/// reads of that entry alone out of a table: one of any entry stays.
#[test]
fn tables_name_and_leave_out_entries() {
    let classes = "classes = 'app.model.Order', attributes = 'meta'";
    let names = |targets: &str, name: &str| {
        let p = project(name, &owners(targets), &format!("{HEAD}{THREE}"));
        let diags = diagnostics(&p);
        let found = found(&diags).into_iter().map(|(f, ..)| f.to_owned());
        found.collect::<Vec<_>>()
    };
    let keyed = names(&format!("{{ {classes}, key = 'k' }}"), "entries_table");
    assert_eq!(keyed, ["key", "whole"]);
    let exclude = r#"exclude = ['app.model.Order.meta["k"]']"#;
    let left = names(
        &format!("{{ {classes}, {exclude} }}"),
        "entries_table_exclude",
    );
    assert_eq!(left, ["other", "tests", "whole"]);
    // Every read but those of the other entries is left out, which leaves the entry's.
    let nested = names(
        &format!("{{ {classes}, exclude = [{{ {classes}, {exclude} }}] }}"),
        "entries_table_nested",
    );
    assert_eq!(nested, ["key", "whole"]);
}

const UNKNOWN: &str = r#"

def key(x):
    return x.meta["k"]


def other(x):
    return x.meta["other"]


def whole(x):
    return dict(x.meta)


def tests(x):
    return x.meta is None


def by_name(x):
    return getattr(x, "meta")["other"]
"#;

/// On an object of unknown class, a read that looks up other keys is none of the entry's, and
/// one that looks up a key every class of a table leaves out is none of the table's.
#[test]
fn a_read_of_other_keys_on_an_unknown_object_is_not_told() {
    let table = r#"{ classes = 'app.model.Order', attributes = 'meta', exclude = ['app.model.Order.meta["k"]'] }"#;
    for (name, targets, expected) in [
        (
            "entries_unknown",
            r#"'app.model.Order.meta["k"]'"#,
            vec!["key", "whole"],
        ),
        (
            "entries_unknown_exclude",
            table,
            vec!["by_name", "other", "tests", "whole"],
        ),
        (
            "entries_unknown_whole",
            "'app.model.Order.meta'",
            vec!["by_name", "key", "other", "tests", "whole"],
        ),
    ] {
        let contract = format!("{}unresolved = \"report\"\n", owners(targets));
        let p = project(name, &contract, &format!("{HEAD}{UNKNOWN}"));
        let diags = diagnostics(&p);
        let expected: Vec<_> = (expected.into_iter())
            .map(|f| (f, "MUT206", "meta"))
            .collect();
        assert_eq!(found(&diags), expected, "{name}");
    }
}

/// The members of the classes of a family decide whether a read on an object of unknown class is
/// one of a table: a class that has the attribute, with an entry the table names.
#[test]
fn the_class_with_the_attribute_is_the_one_that_keeps_the_entry() {
    let targets = r#"{ classes = 'app.pair.Order*', attributes = 'me*', exclude = ['app.pair.OrderA.meta["k"]'] }"#;
    let contract = format!("{}unresolved = \"report\"\n", owners(targets));
    let p = project("entries_pair", &contract, UNKNOWN);
    p.write(
        "app/pair.py",
        "class OrderA:\n    def __init__(self) -> None:\n        self.meta: dict[str, int] = {}\n\n\nclass OrderB:\n    pass\n",
    );
    let diags = diagnostics(&p);
    let read = |f| (f, "MUT206", "meta");
    assert_eq!(
        found(&diags),
        ["by_name", "other", "tests", "whole"].map(read)
    );
}

/// Of the contracts a target with a name in braces stands for, a read on an object of unknown
/// class is one of those whose class has the attribute, whatever another read before it reads.
#[test]
fn a_read_of_another_key_changes_no_answer_for_the_entry() {
    let contract = "[[tool.heki.read-owners]]\nname = \"entry\"\ntargets = ['org.{domain}.model.State.meta[\"k\"]']\n\
                    allowed-readers = [\"org.{domain}.*\"]\nunresolved = \"report\"\n";
    for (name, reads) in [
        ("entries_domains", ["other", "k"]),
        ("entries_domains_turned", ["k", "other"]),
    ] {
        let p = Project::new(name);
        let read = |key: &str| format!("def read_{key}(x):\n    return x.meta[\"{key}\"]\n");
        p.write("pyproject.toml", &format!("{CONFIG}{contract}"))
            .write("org/__init__.py", "")
            .write("org/sales/__init__.py", "")
            .write(
                "org/sales/model.py",
                "class State:\n    def __init__(self) -> None:\n        self.meta: dict[str, int] = {}\n",
            )
            .write("org/stock/__init__.py", "")
            .write("org/stock/model.py", "class State:\n    pass\n")
            .write("org/stock/reads.py", &reads.map(read).join("\n\n"));
        assert_eq!(
            found(&diagnostics(&p)),
            [("read_k", "MUT206", "meta")],
            "{name}"
        );
    }
}

const LOCKED: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.entries: dict[str, int] = {}

    def held(self) -> int:
        with self._lock:
            return self.entries["k"]

    def free(self) -> int:
        return self.entries["k"]

    def other(self) -> int:
        return self.entries["other"]

    def taken_out(self) -> int:
        with self._lock:
            entries = self.entries
        return entries["k"]

    def taken_before(self) -> int:
        entries = self.entries
        with self._lock:
            return entries["k"]

    def another_after(self) -> int:
        entries = self.entries
        with self._lock:
            found = entries["k"]
        return found + entries["other"]

    def handed_out(self) -> dict[str, int]:
        with self._lock:
            return self.entries

    def _look(self) -> int:
        entries = self.entries
        return entries["k"]

    def through(self) -> int:
        with self._lock:
            return self._look()

    def through_free(self) -> int:
        return self._look()


def of_another(cache: Cache) -> int:
    entries = cache.entries
    with cache._lock:
        return entries["k"]
"#;

/// `guarded-by` guards the reads of the entry alone, where the code looks it up: a contract on
/// the whole attribute guards the read of the attribute.
#[test]
fn a_lock_guards_the_reads_of_one_entry() {
    let (whole, key) = (
        "app.locked.Cache.entries",
        r#"app.locked.Cache.entries["k"]"#,
    );
    let contract = |name: &str, target: &str| {
        format!(
            "[[tool.heki.read-owners]]\nname = \"{name}\"\ntargets = ['{target}']\nguarded-by = \"app.locked.Cache._lock\"\n\n"
        )
    };
    let contracts = format!("{}{}", contract("entry", key), contract("all", whole));
    let p = project("entries_locked", &contracts, "");
    p.write("app/locked.py", LOCKED);
    let diags = diagnostics(&p);
    let of = |target: &str| -> Vec<&str> {
        let reports = found(&diags).into_iter().filter(|(.., t)| *t == target);
        reports.map(|(function, ..)| function).collect()
    };
    assert_eq!(
        of(key),
        ["Cache.free", "Cache.taken_out", "Cache.through_free"]
    );
    assert_eq!(
        of(whole),
        [
            "Cache.another_after",
            "Cache.free",
            "Cache.other",
            "Cache.taken_before",
            "Cache.through_free",
            "of_another",
        ]
    );
}

/// The items of a class are read by no attribute, heki keeps no key of a read of a name outside
/// the project, and an effect boundary judges reads by attribute: each is a configuration error.
#[test]
fn a_target_no_read_can_be_is_a_configuration_error() {
    let boundary = |key: &str| {
        format!(
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"app.reads\"]\nforbid-reads = ['Order.meta']\n{key} = ['Order.meta[\"k\"]']\n"
        )
        .replace("forbid-reads = ['Order.meta']\nforbid-reads", "forbid-reads")
    };
    let items = "the items of a class (`Class[*]`) are a write target only";
    let outside = "are judged for attributes of project classes only";
    let of_boundary = "is a target of `read-owners` and `write-owners` only";
    for (name, contracts, why) in [
        ("entries_items", owners("'app.model.Quiet[*]'"), items),
        (
            "entries_excluded_items",
            owners(
                "{ classes = 'app.model.Order', attributes = '*', exclude = ['app.model.Quiet[*]'] }",
            ),
            items,
        ),
        (
            "entries_outside",
            owners(r#"'os.environ["HOME"]'"#),
            outside,
        ),
        ("entries_forbid", boundary("forbid-reads"), of_boundary),
        ("entries_allow", boundary("allow-reads"), of_boundary),
    ] {
        let p = project(name, &contracts, "");
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{name}: {stdout}{stderr}");
        assert!(stderr.contains(why), "{name}: {stderr}");
    }
}

/// An entry of an attribute no class has, and one of a name of a module, name nothing; that no
/// code reads the key is no error.
#[test]
fn an_entry_of_no_attribute_matches_nothing() {
    let targets = r#"'app.model.Order.meta["nowhere"]', 'app.model.Order.gone["k"]', 'somelib.state["k"]', 'app.reads.TABLE["k"]'"#;
    let p = project(
        "entries_unmatched",
        &owners(targets),
        "import somelib\n\nTABLE = {\"k\": 1}\n\n\ndef use():\n    return somelib.state[\"k\"], TABLE[\"k\"]\n",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let told: Vec<&str> = (stderr.lines())
        .filter_map(|line| {
            line.strip_prefix("error: `targets` entry `")?
                .split('`')
                .next()
        })
        .collect();
    assert_eq!(
        told,
        [
            r#"app.model.Order.gone["k"]"#,
            r#"somelib.state["k"]"#,
            r#"app.reads.TABLE["k"]"#
        ],
        "{stdout}{stderr}"
    );
}

/// `heki inspect --contracts` counts no name outside the project for a target with a key, as the
/// check judges no read of it.
#[test]
fn an_entry_of_a_name_outside_the_project_counts_no_definition() {
    let contracts =
        ["somelib.state[\"k\"]", "somelib.state"].map(|target| owners(&format!("'{target}'")));
    let p = project(
        "entries_definitions",
        &contracts.join("\n"),
        "import somelib\n\n\ndef use():\n    return somelib.state[\"k\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let counts: Vec<u64> = (report["contracts"].as_array().unwrap().iter())
        .map(|c| c["matched_definitions"].as_u64().unwrap())
        .collect();
    assert_eq!(counts, [0, 1], "{stdout}");
}

/// The facts of `heki inspect --project` give the keys each read looks up: `null` for one that
/// may read any entry.
#[test]
fn the_facts_give_the_keys_of_each_read() {
    let p = project("entries_facts", "", &format!("{HEAD}{THREE}"));
    let (code, stdout, stderr) = p.heki(&["inspect", "--project"]);
    assert_eq!(code, 0, "{stderr}");
    let keys: Vec<(String, Value)> = (stdout.lines())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|record| record["module"] == "app.reads")
        .flat_map(|record| {
            let name = record["qualname"].as_str().unwrap().to_owned();
            let reads = record["reads"]["attrs"].as_array().unwrap().clone();
            (reads.into_iter()).map(move |read| (name.clone(), read["keys"].clone()))
        })
        .collect();
    let of = |name: &str, keys: Value| (name.to_owned(), keys);
    assert_eq!(
        keys,
        vec![
            of("key", serde_json::json!(["k"])),
            of("other", serde_json::json!(["other"])),
            of("whole", Value::Null),
            of("tests", serde_json::json!([])),
        ]
    );
}
