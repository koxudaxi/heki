//! Calls of `operator.attrgetter` and `operator.itemgetter` objects made with constant
//! arguments, end to end through the real binary: a call reads the attributes the getter names
//! (a dotted name each one on the way) of the value it is called with, and an `itemgetter`
//! runs the subscript of that value. A getter heki cannot tie to its names stays unresolved.

mod common;

use common::Project;

const MODEL: &str = r#"class Inner:
    depth: int

    @property
    def level(self) -> int:
        return self.depth


class Branch:
    inner: Inner


class Node:
    flag: bool
    size: int
    inner: Inner

    @property
    def total(self) -> int:
        return self.size


class Table:
    size: int

    def __getitem__(self, key: str) -> int:
        return self.size
"#;

const KEYS: &str = r#"from operator import attrgetter

SIZE = attrgetter("size")
"#;

const USE: &str = r#"import operator
from operator import attrgetter, itemgetter
from typing import Final

from pkg.keys import SIZE
from pkg.model import Branch, Node, Table

_SHAPE: Final = attrgetter("flag", "size")
_FLAG = attrgetter("flag")
_CHAIN = attrgetter("inner.depth")
_TOTAL = attrgetter("total")
_ITEM = itemgetter("a")
TABLE = {"a": attrgetter("size")}


def constant(node: Node) -> object:
    return _SHAPE(node)


def one(node: Node) -> object:
    return _FLAG(node)


def chain(node: Node) -> object:
    return _CHAIN(node)


def prop(node: Node) -> object:
    return _TOTAL(node)


def inline(node: Node) -> object:
    return attrgetter("size")(node)


def local(node: Node) -> object:
    get = attrgetter("size")
    return get(node)


def module_form(node: Node) -> object:
    return operator.attrgetter("size")(node)


def key(nodes: list[Node]) -> object:
    return sorted(nodes, key=attrgetter("size"))


def key_constant(nodes: list[Node]) -> object:
    return max(nodes, key=_FLAG)


def imported(node: Node) -> object:
    return SIZE(node)


def imported_key(nodes: list[Node]) -> object:
    return max(nodes, key=SIZE)


def property_key(nodes: list[Node]) -> object:
    return sorted(nodes, key=_TOTAL)


def through_module(node: Node) -> object:
    from pkg import keys

    return keys.SIZE(node)


def from_table(node: Node) -> object:
    return TABLE["a"](node)


class Holder:
    def __init__(self) -> None:
        self.get = attrgetter("size")

    def run(self, node: Node) -> object:
        return self.get(node)


def untyped(node) -> object:
    return attrgetter("size")(node)


def untyped_items(rows) -> object:
    return sorted(rows, key=attrgetter("size"))


def untyped_rows(rows) -> object:
    return sorted(rows, key=itemgetter(0))


def item(d: dict[str, int]) -> object:
    return _ITEM(d)


def item_project(t: Table) -> object:
    return _ITEM(t)


def item_key(tables: list[Table]) -> object:
    return sorted(tables, key=itemgetter("a"))


def computed(node: Node, name: str) -> object:
    return attrgetter(name)(node)


def shadow(SIZE, node: Node) -> object:
    return SIZE(node)


def shadow_local(node: Node, getters: list) -> object:
    SIZE = getters[0]
    return SIZE(node)


def annotated(get: attrgetter[int], node: Node) -> object:
    return get(node)


def property_on_union(node: Branch | Node) -> object:
    return attrgetter("inner.level")(node)
"#;

/// The project of the getters with `config` after its `[project]` table, and the reports of
/// `rule` in the concise format.
fn reports(name: &str, rule: &str, config: &str) -> Vec<String> {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/keys.py", KEYS)
        .write("pkg/use.py", USE)
        .write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"{rule}\"]\n\n{config}"
            ),
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let marker = format!(": {rule} [");
    (stdout.lines())
        .filter(|l| l.contains(&marker))
        .map(str::to_owned)
        .collect()
}

/// An effect boundary forbidding reads sees the reads of every getter made with constant names:
/// held in a module constant (also of another module, through an import or the module object),
/// in a local, in a dict or an attribute, made inline, or handed to `sorted` or `max` as the key,
/// which calls it on each item (also an imported one, and one naming a property). A dotted name
/// reads each attribute on the way, including a property on a member shared by both types of
/// a union. An `itemgetter` runs a project class's `__getitem__` for any key. A getter of only
/// allowed names (`one`, `key_constant`) and a subscript of a builtin (`item`, `untyped_rows`)
/// are no report. A getter made of a name computed at run time, a parameter or a local
/// shadowing the imported constant, and a parameter declared `attrgetter[int]` stay a call or a
/// read heki cannot tell.
#[test]
fn boundary_reads_through_getters() {
    let found = reports(
        "getters-boundary",
        "EFF201",
        "[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"pkg.use.*\"]\nforbid-reads = [\"pkg.model.Node.size\", \"pkg.model.Inner.depth\", \"pkg.model.Table.size\"]\nunresolved = \"report\"\n",
    );
    assert_eq!(
        found,
        [
            "pkg/use.py:17:12: EFF201 [error, heuristic] `constant` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:25:12: EFF201 [error, heuristic] `chain` reads `pkg.model.Inner.depth` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:29:12: EFF201 [error, heuristic] `prop` reads `pkg.model.Node.size` (by attribute via `pkg.model.Node.total`), which effect boundary `g` forbids",
            "pkg/use.py:33:12: EFF201 [error, heuristic] `inline` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:38:12: EFF201 [error, heuristic] `local` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:42:12: EFF201 [error, heuristic] `module_form` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:46:12: EFF201 [error, heuristic] `key` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:54:12: EFF201 [error, heuristic] `imported` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:58:12: EFF201 [error, heuristic] `imported_key` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:62:12: EFF201 [error, heuristic] `property_key` reads `pkg.model.Node.size` (by attribute via `pkg.model.Node.total`), which effect boundary `g` forbids",
            "pkg/use.py:68:12: EFF201 [error, heuristic] `through_module` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:72:12: EFF201 [error, heuristic] `from_table` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:80:16: EFF201 [error, heuristic] `Holder.run` reads `pkg.model.Node.size` (with `getattr`), which effect boundary `g` forbids",
            "pkg/use.py:84:12: EFF201 [error, heuristic] `untyped` reads `size` on an object of unknown class (with `getattr`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:88:12: EFF201 [error, heuristic] `untyped_items` reads `size` on an object of unknown class (with `getattr`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:100:12: EFF201 [error, heuristic] `item_project` reads `pkg.model.Table.size` (by attribute via `pkg.model.Table.__getitem__`), which effect boundary `g` forbids",
            "pkg/use.py:104:12: EFF201 [error, heuristic] `item_key` reads `pkg.model.Table.size` (by attribute via `pkg.model.Table.__getitem__`), which effect boundary `g` forbids",
            "pkg/use.py:108:12: EFF201 [error, heuristic] `computed` reaches a call heki cannot resolve (`a value computed in place`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:112:12: EFF201 [error, heuristic] `shadow` reaches a call heki cannot resolve (`SIZE`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:117:12: EFF201 [error, heuristic] `shadow_local` reaches a call heki cannot resolve (`SIZE`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:121:12: EFF201 [error, heuristic] `annotated` reads an attribute under a name heki cannot read (with `getattr`), so effect boundary `g` cannot tell what it does there",
            "pkg/use.py:125:12: EFF201 [error, heuristic] `property_on_union` reads `pkg.model.Inner.depth` (by attribute via `pkg.model.Inner.level`), which effect boundary `g` forbids",
        ],
    );
}

/// A read-owners contract sees the same reads: outside the allowed readers, every getter call
/// naming a target reads it. The property getter `Node.total` reads `size` inside the allowed
/// module, so `prop` reads no target itself.
#[test]
fn read_owners_through_getters() {
    let found = reports(
        "getters-read-owners",
        "MUT203",
        "[[tool.heki.read-owners]]\nname = \"sizes\"\ntargets = [\"pkg.model.Node.size\", \"pkg.model.Inner.depth\"]\nallowed-readers = [\"pkg.model.*\"]\n",
    );
    assert_eq!(
        found,
        [
            "pkg/use.py:17:12: MUT203 [error, heuristic] `constant` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:25:12: MUT203 [error, heuristic] `chain` reads `pkg.model.Inner.depth` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:33:12: MUT203 [error, heuristic] `inline` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:38:12: MUT203 [error, heuristic] `local` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:42:12: MUT203 [error, heuristic] `module_form` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:46:12: MUT203 [error, heuristic] `key` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:54:12: MUT203 [error, heuristic] `imported` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:58:12: MUT203 [error, heuristic] `imported_key` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:68:12: MUT203 [error, heuristic] `through_module` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:72:12: MUT203 [error, heuristic] `from_table` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
            "pkg/use.py:80:16: MUT203 [error, heuristic] `Holder.run` reads `pkg.model.Node.size` (with `getattr`) outside the read owners of `sizes`",
        ],
    );
}

/// Classes whose bodies bind getters (`KEY = attrgetter("size")`), in another module than the
/// code calling them.
const CLASS_KEYS: &str = r#"import operator
from collections.abc import Callable
from dataclasses import dataclass
from operator import attrgetter, itemgetter

from pkg.model import Node


class Sorter:
    KEY = attrgetter("size")
    ITEM = itemgetter("a")
    MOD = operator.attrgetter("size")

    def label(self, row: Node) -> object:
        return self.KEY(row)

    @classmethod
    def first(cls, rows: list[Node]) -> object:
        return min(rows, key=cls.KEY)


class Rebound:
    KEY = attrgetter("size")

    def reset(self) -> None:
        self.KEY = attrgetter("name")


class StoredOnClass:
    KEY = attrgetter("size")


StoredOnClass.KEY = attrgetter("name")


class Base:
    KEY = attrgetter("size")


class Override(Base):
    def KEY(self, row: Node) -> object:
        return row.name


class Shared:
    KEY = attrgetter("size")


class Aged(Shared):
    KEY = attrgetter("age")


@dataclass
class Fields:
    key: Callable[[Node], int] = attrgetter("size")


class Kept:
    KEY = attrgetter("size")


class Restocked(Kept):
    pass


def restock(r: Restocked) -> None:
    r.KEY = attrgetter("name")


FIELDS = ("size",)


class Spread:
    KEY = attrgetter(*FIELDS)
"#;

const CLASS_USE: &str = r#"from pkg.keys import Aged, Base, Fields, Rebound, Restocked, Shared, Sorter, Spread, StoredOnClass
from pkg.model import Node, Table


def on_instance(s: Sorter, row: Node) -> object:
    return s.KEY(row)


def through_class(row: Node) -> object:
    return Sorter.KEY(row)


def handed(s: Sorter, rows: list[Node]) -> object:
    return max(rows, key=s.KEY)


def handed_class(rows: list[Node]) -> object:
    return sorted(rows, key=Sorter.KEY)


def item(s: Sorter, t: Table) -> object:
    return s.ITEM(t)


def module_form(s: Sorter, row: Node) -> object:
    return s.MOD(row)


def rebound(r: Rebound, row: Node) -> object:
    return r.KEY(row)


def stored_on_class(row: Node) -> object:
    return StoredOnClass.KEY(row)


def overridden(b: Base, row: Node) -> object:
    return b.KEY(row)


def either_getter(s: Shared, row: Node) -> object:
    return s.KEY(row)


def subclass_getter(a: Aged, row: Node) -> object:
    return a.KEY(row)


def field(f: Fields, row: Node) -> object:
    return f.key(row)


def shadow(Sorter, row: Node) -> object:
    return Sorter.KEY(row)


def restocked(r: Restocked, row: Node) -> object:
    return r.KEY(row)


def spread(s: Spread, row: Node) -> object:
    return s.KEY(row)
"#;

/// A getter a class body binds once, which nothing rebinds, reads what it names as a module
/// constant does: called on an instance (`self.KEY(row)`, also through `self` in the class), on
/// the class object (`Sorter.KEY(row)`, `cls.KEY` in a class method), or handed to `max` and
/// `sorted` as the key. It may be made through the `operator` module, and an `itemgetter` runs
/// the project class's `__getitem__`. A getter object is no descriptor, so an instance passes the
/// row alone. What stays a call heki cannot resolve: an attribute a method stores on the
/// instance, one the module stores on the class, one a function stores on an instance of a
/// subclass inheriting it, one a subclass defines as a method, a getter made of names `*`
/// unpacks, a dataclass field (each instance holds its own), and a parameter shadowing the class.
/// A subclass binding another getter leaves the name it reads unknown, and an instance of that
/// subclass reads what its getter names. A read-owners contract sees the same reads, except the
/// item read, which `Table.__getitem__` makes inside the allowed module.
#[test]
fn class_attribute_getters_read_what_they_name() {
    let p = Project::new("class-attribute-getters");
    p.write("pkg/__init__.py", "")
        .write("pkg/model.py", "class Node:\n    size: int\n    name: str\n    age: int\n\n\nclass Table:\n    size: int\n\n    def __getitem__(self, key: str) -> int:\n        return self.size\n")
        .write("pkg/keys.py", CLASS_KEYS)
        .write("pkg/use.py", CLASS_USE)
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"pkg.use.*\", \"pkg.keys.*\"]\nforbid-reads = [\"pkg.model.Node.size\", \"pkg.model.Node.age\", \"pkg.model.Table.size\"]\nunresolved = \"report\"\n",
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<&str> = (stdout.lines())
        .filter(|l| l.contains(": EFF201 ["))
        .collect();
    let forbids = |at: &str, function: &str, target: &str| {
        format!(
            "{at}: EFF201 [error, heuristic] `{function}` reads `pkg.model.{target}` (with `getattr`), which effect boundary `g` forbids"
        )
    };
    let unresolved = |at: &str, function: &str, name: &str| {
        format!(
            "{at}: EFF201 [error, heuristic] `{function}` reaches a call heki cannot resolve (`{name}`), so effect boundary `g` cannot tell what it does there"
        )
    };
    assert_eq!(
        found,
        [
            forbids("pkg/keys.py:15:16", "Sorter.label", "Node.size"),
            forbids("pkg/keys.py:19:16", "Sorter.first", "Node.size"),
            forbids("pkg/use.py:6:12", "on_instance", "Node.size"),
            forbids("pkg/use.py:10:12", "through_class", "Node.size"),
            forbids("pkg/use.py:14:12", "handed", "Node.size"),
            forbids("pkg/use.py:18:12", "handed_class", "Node.size"),
            "pkg/use.py:22:12: EFF201 [error, heuristic] `item` reads `pkg.model.Table.size` (by attribute via `pkg.model.Table.__getitem__`), which effect boundary `g` forbids".to_owned(),
            forbids("pkg/use.py:26:12", "module_form", "Node.size"),
            unresolved("pkg/use.py:30:12", "rebound", "KEY"),
            unresolved("pkg/use.py:34:12", "stored_on_class", "KEY"),
            unresolved("pkg/use.py:38:12", "overridden", "KEY"),
            "pkg/use.py:42:12: EFF201 [error, heuristic] `either_getter` reads an attribute under a name heki cannot read (with `getattr`), so effect boundary `g` cannot tell what it does there".to_owned(),
            forbids("pkg/use.py:46:12", "subclass_getter", "Node.age"),
            unresolved("pkg/use.py:50:12", "field", "key"),
            unresolved("pkg/use.py:54:12", "shadow", "KEY"),
            unresolved("pkg/use.py:58:12", "restocked", "KEY"),
            unresolved("pkg/use.py:62:12", "spread", "KEY"),
        ],
    );

    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\"]\n\n[[tool.heki.read-owners]]\nname = \"sizes\"\ntargets = [\"pkg.model.Node.size\", \"pkg.model.Node.age\", \"pkg.model.Table.size\"]\nallowed-readers = [\"pkg.model.*\"]\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<&str> = (stdout.lines())
        .filter(|l| l.contains(": MUT203 ["))
        .collect();
    let outside = |at: &str, function: &str, target: &str| {
        format!(
            "{at}: MUT203 [error, heuristic] `{function}` reads `pkg.model.{target}` (with `getattr`) outside the read owners of `sizes`"
        )
    };
    assert_eq!(
        found,
        [
            outside("pkg/keys.py:15:16", "Sorter.label", "Node.size"),
            outside("pkg/keys.py:19:16", "Sorter.first", "Node.size"),
            outside("pkg/use.py:6:12", "on_instance", "Node.size"),
            outside("pkg/use.py:10:12", "through_class", "Node.size"),
            outside("pkg/use.py:14:12", "handed", "Node.size"),
            outside("pkg/use.py:18:12", "handed_class", "Node.size"),
            outside("pkg/use.py:26:12", "module_form", "Node.size"),
            outside("pkg/use.py:46:12", "subclass_getter", "Node.age"),
        ],
    );
}

/// An `itemgetter` called on a library mapping runs the library's `__getitem__`, as the
/// subscript does, so the effect the catalog gives it is reached.
#[test]
fn itemgetter_runs_the_library_subscript() {
    let p = Project::new("getters-library-subscript");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/lib.py",
            r#"from __future__ import annotations

from collections import ChainMap
from concurrent.futures import ThreadPoolExecutor
from operator import itemgetter


def direct(cm: ChainMap[str, int]) -> object:
    return cm["a"]


def through_getter(cm: ChainMap[str, int]) -> object:
    return itemgetter("a")(cm)


def by_key(rows: list[ChainMap[str, int]]) -> object:
    return sorted(rows, key=itemgetter("a"))


def mapped(rows: list[ChainMap[str, int]]) -> object:
    return list(map(itemgetter("a"), rows))


def plain(rows: list[dict[str, int]]) -> object:
    return sorted(rows, key=itemgetter("a"))


def worker(rows: list[ChainMap[str, int]], pool: ThreadPoolExecutor) -> object:
    return list(pool.map(itemgetter("a"), rows))
"#,
        )
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.ecosystem]]\nsymbol = \"collections.ChainMap.__getitem__\"\neffects = [\"blocking_net\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"pkg.lib.*\"]\nforbid = [\"blocking\"]\n",
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let found: Vec<&str> = (stdout.lines())
        .filter(|l| l.contains(": EFF201 ["))
        .collect();
    assert_eq!(
        found,
        [
            "pkg/lib.py:9:12: EFF201 [error, heuristic] `direct` reaches blocking-net (`collections.ChainMap.__getitem__`), which effect boundary `g` forbids",
            "pkg/lib.py:13:12: EFF201 [error, heuristic] `through_getter` reaches blocking-net (`collections.ChainMap.__getitem__`), which effect boundary `g` forbids",
            "pkg/lib.py:17:12: EFF201 [error, heuristic] `by_key` reaches blocking-net (`collections.ChainMap.__getitem__`), which effect boundary `g` forbids",
            "pkg/lib.py:21:17: EFF201 [error, heuristic] `mapped` reaches blocking-net (`collections.ChainMap.__getitem__`), which effect boundary `g` forbids",
        ],
    );
}

/// The worker waits for the property or subscript. Its caller still reaches the read.
/// A two-input map would pass a unary getter two arguments and never run the lookup.
#[test]
fn a_getter_runs_where_the_item_is_processed() {
    let p = Project::new("getter-worker");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/model.py",
            r#"import time

class Remote:
    size: int

    def __getitem__(self, key: str) -> int:
        time.sleep(0.1)
        return self.size

    @property
    def slow(self) -> int:
        time.sleep(0.1)
        return self.size
"#,
        )
        .write(
            "pkg/use.py",
            r#"from concurrent.futures import ThreadPoolExecutor
from operator import attrgetter, itemgetter
from pkg.model import Remote
import asyncio

def by_item(rows: list[Remote]):
    return sorted(rows, key=itemgetter("a"))

def by_property(rows: list[Remote]):
    return sorted(rows, key=attrgetter("slow"))

def item_worker(rows: list[Remote], pool: ThreadPoolExecutor):
    return list(pool.map(itemgetter("a"), rows))

def property_worker(rows: list[Remote], pool: ThreadPoolExecutor):
    return list(pool.map(attrgetter("slow"), rows))

def two_inputs(xs: list[Remote], ys: list[Remote]):
    return list(map(itemgetter("a"), xs, ys))

def submitted(row: Remote, pool: ThreadPoolExecutor):
    return pool.submit(attrgetter("slow"), row)

async def threaded(row: Remote):
    return await asyncio.to_thread(itemgetter("a"), row)

async def unstarted(row: Remote):
    asyncio.to_thread(itemgetter("a"), row)
"#,
        );
    let reports = |restriction: &str| {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"pkg.use.*\"]\n{restriction}\n"
            ),
        );
        let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        ds.iter()
            .map(|d| d["qualname"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        reports("forbid = [\"blocking\"]"),
        ["by_item", "by_property"]
    );
    assert_eq!(
        reports("forbid-reads = [\"pkg.model.Remote.size\"]"),
        [
            "by_item",
            "by_property",
            "item_worker",
            "property_worker",
            "submitted",
            "threaded"
        ]
    );
}

/// Both a direct call and a worker call the lookup method on the argument of the
/// getter. The object holding the getter, the key and a later link of a dotted name
/// are distinct.
#[test]
fn worker_getters_mutate_the_lookup_receiver() {
    let p = Project::new("getter-worker-receiver");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "app.py",
            r#"from concurrent.futures import ThreadPoolExecutor, ProcessPoolExecutor
from functools import cache
from operator import attrgetter, itemgetter

class Holder:
    def __init__(self):
        self.get = itemgetter("a")

    @property
    def fresh(self) -> "Row":
        return Row()

class Row:
    def __getitem__(self, key):
        self.used = True
        return key

    @property
    def first(self):
        return 1

    @property
    def last(self):
        self.used = True
        return 2

class Keys:
    def __getitem__(self, key):
        key.used = True

@cache
def holder() -> Holder:
    return Holder()

@cache
def cached_row() -> Row:
    return Row()

@cache
def cached_keys() -> Keys:
    return Keys()

def only_holder(pool: ThreadPoolExecutor, row: Row):
    return pool.submit(holder().get, row)

def item(pool: ThreadPoolExecutor):
    return pool.submit(itemgetter("a"), cached_row())

def member(pool: ThreadPoolExecutor, h: Holder):
    return pool.submit(h.get, cached_row())

def attributes(pool: ThreadPoolExecutor):
    return pool.submit(attrgetter("first", "last"), cached_row())

def nested(pool: ThreadPoolExecutor):
    return pool.submit(attrgetter("fresh.last"), holder())

def only_key(pool: ThreadPoolExecutor, key: Row):
    return pool.submit(itemgetter(key), cached_keys())

def copied(pool: ProcessPoolExecutor):
    return pool.submit(itemgetter("a"), cached_row())

def explicit(pool: ThreadPoolExecutor):
    return pool.submit(cached_row().__getitem__, "a")

def direct_holder(row: Row):
    return holder().get(row)

def direct_item():
    return itemgetter("a")(cached_row())

def direct_member(h: Holder):
    return h.get(cached_row())

def direct_attributes():
    return attrgetter("first", "last")(cached_row())

def direct_nested():
    return attrgetter("fresh.last")(holder())

def direct_key(key: Row):
    return itemgetter(key)(cached_keys())
"#,
        );
    let check = |rule: &str| {
        let (code, stdout, stderr) = p.check(&["--select", rule, "--output-format", "json"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
        assert_eq!(
            sites,
            [
                "item",
                "member",
                "attributes",
                "explicit",
                "direct_item",
                "direct_member",
                "direct_attributes"
            ],
            "{stdout}"
        );
        assert!(ds.iter().all(|d| d["target"] == "app.cached_row"));
    };
    check("MUT114");
    p.write("app.py", &p.read("app.py").replace("@cache\n", ""));
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "readonly"
producers = ["app.holder", "app.cached_row", "app.cached_keys"]
deep = true
"#,
    );
    check("MUT202");
}

/// A getter of one name gives what the attribute chain gives: the first property on the path
/// that returns a shared value supplies the result, and the names after it read below that value,
/// as `root.child.fresh` and `root.child.values` do. Several names build a new tuple.
#[test]
fn getter_results_follow_the_reads_of_a_single_path() {
    let p = Project::new("getter-result");
    p.write(
        "app.py",
        r#"from functools import cache
from operator import attrgetter, itemgetter

@cache
def shared() -> list:
    return [1]

class Child:
    @property
    def fresh(self) -> list:
        return []

    @property
    def values(self) -> list:
        return shared()

@cache
def cached() -> Child:
    return Child()

class Root:
    @property
    def child(self) -> Child:
        return cached()

    @property
    def fresh(self) -> list:
        return []

    def __getitem__(self, key):
        return shared()

def intermediate(root: Root):
    attrgetter("child.fresh")(root).append(1)

def direct(child: Child):
    attrgetter("values")(child).append(1)

def dotted(root: Root):
    attrgetter("child.values")(root).append(1)

def multiple(root: Root):
    attrgetter("child", "fresh")(root)[1].append(1)

def subscript(root: Root):
    itemgetter("a")(root).append(1)
"#,
    );
    let check = |rule: &str| {
        let (code, stdout, stderr) = p.check(&["--select", rule, "--output-format", "json"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        let sites: Vec<_> = (ds.iter())
            .map(|d| {
                (
                    d["qualname"].as_str().unwrap(),
                    d["target"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            sites,
            [
                ("intermediate", "app.cached"),
                ("direct", "app.shared"),
                ("dotted", "app.cached"),
                ("subscript", "app.shared"),
            ],
            "{stdout}"
        );
    };
    check("MUT114");
    p.write("app.py", &p.read("app.py").replace("@cache\n", ""));
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "readonly"
producers = ["app.cached", "app.shared"]
deep = true
"#,
    );
    check("MUT202");
}

/// A dotted getter reads what the attribute chain reads: below a property returning a deep
/// producer's result, each name reads below the shared value, a later property or a lookup hook
/// too, as `root.child.fresh.items` does. A shallow contract protects only the result itself.
#[test]
fn dotted_getters_read_what_the_attribute_chain_reads() {
    let p = Project::new("getter-stored-result");
    p.write(
        "app.py",
        r#"from operator import attrgetter

class Inner:
    def __init__(self):
        self.items = []

class Dynamic:
    def __getattr__(self, name):
        return []

class Child:
    def __init__(self):
        self.field = []
        self.inner = Inner()
        self.dynamic = Dynamic()

    @property
    def fresh(self) -> Inner:
        return Inner()

def cached() -> Child:
    return Child()

class Root:
    @property
    def child(self) -> Child:
        return cached()

def stored(root: Root):
    attrgetter("child.field")(root).append(1)

def nested(root: Root):
    attrgetter("child.inner.items")(root).append(1)

def fresh(root: Root):
    attrgetter("child.fresh.items")(root).append(1)

def computed(root: Root):
    attrgetter("child.dynamic.field")(root).append(1)
"#,
    );
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "readonly"
producers = ["app.cached"]
deep = true
"#,
    );
    let args = ["--select", "MUT202", "--output-format", "json"];
    let (code, stdout, stderr) = p.check(&args);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(sites, ["stored", "nested", "fresh", "computed"], "{stdout}");
    assert!(ds.iter().all(|d| d["target"] == "app.cached"), "{stdout}");

    p.write(
        "pyproject.toml",
        &p.read("pyproject.toml")
            .replace("deep = true", "deep = false"),
    );
    let (code, stdout, stderr) = p.check(&args);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// A getter of one key gives what `__getitem__` returns, as the subscript does: a position of a
/// tuple it returns keeps its own origin, indexed or unpacked. A dotted getter gives the tuple its
/// last property returns, as the attribute chain does.
#[test]
fn getters_keep_tuple_positions_returned_by_their_lookup() {
    let p = Project::new("itemgetter-nested-tuples");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.readonly-returns]]
name = "readonly"
producers = ["app.protected_list"]
deep = true
"#,
    );
    p.write(
        "app.py",
        r#"from operator import attrgetter, itemgetter

def protected_list() -> list:
    return []

class Row:
    def __getitem__(self, key):
        return protected_list(), []

    @property
    def pair(self) -> tuple:
        return protected_list(), []

class Root:
    @property
    def row(self) -> Row:
        return Row()

def getter(row: Row):
    itemgetter("a")(row)[0].append(1)

def getter_fresh(row: Row):
    itemgetter("a")(row)[1].append(1)

def plain(row: Row):
    row["a"][0].append(1)

def plain_fresh(row: Row):
    row["a"][1].append(1)

def unpack_fresh(row: Row):
    shared, fresh = itemgetter("a")(row)
    fresh.append(1)

def unpack_shared(row: Row):
    shared, fresh = itemgetter("a")(row)
    shared.append(1)

def dotted(root: Root):
    attrgetter("row.pair")(root)[0].append(1)

def dotted_fresh(root: Root):
    attrgetter("row.pair")(root)[1].append(1)

def dotted_plain(root: Root):
    root.row.pair[0].append(1)

def dotted_plain_fresh(root: Root):
    root.row.pair[1].append(1)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT202", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        sites,
        ["getter", "plain", "unpack_shared", "dotted", "dotted_plain"],
        "{stdout}"
    );
    assert!(
        ds.iter().all(|d| d["target"] == "app.protected_list"),
        "{stdout}"
    );
}

/// A getter called with a value a cached function returned reads below that value, as the plain
/// read does: a key of a cached dict, a field or a property returning a stored list of a cached
/// object, and a cached property kept on the shared object a dotted name reaches. The tuple a
/// getter of several keys returns holds the values those keys read.
#[test]
fn getters_read_below_a_shared_value_as_the_plain_read() {
    let p = Project::new("getter-shared-values");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"from functools import cache, cached_property
from operator import attrgetter, itemgetter

@cache
def load_config() -> dict:
    return {"hosts": [], "ports": []}

class Settings:
    def __init__(self) -> None:
        self.hosts: list[str] = []
        self._ports: list[int] = []

    @property
    def ports(self) -> list[int]:
        return self._ports

@cache
def settings() -> Settings:
    return Settings()

class Child:
    @cached_property
    def kept(self) -> list:
        return []

@cache
def cached() -> Child:
    return Child()

class Root:
    @property
    def child(self) -> Child:
        return cached()

def config_getter():
    itemgetter("hosts")(load_config()).append("x")

def config_plain():
    load_config()["hosts"].append("x")

def field_getter():
    attrgetter("hosts")(settings()).append("x")

def field_plain():
    settings().hosts.append("x")

def property_getter():
    attrgetter("ports")(settings()).append(1)

def property_plain():
    settings().ports.append(1)

def kept_getter(root: Root):
    attrgetter("child.kept")(root).append(1)

def kept_plain(root: Root):
    root.child.kept.append(1)

def several_getter():
    hosts, ports = itemgetter("hosts", "ports")(load_config())
    hosts.append("x")
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT114", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    assert!(ds.iter().all(|d| d["certainty"] == "heuristic"), "{stdout}");
    let sites: Vec<_> = (ds.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("config_getter", "app.load_config"),
            ("config_plain", "app.load_config"),
            ("field_getter", "app.settings"),
            ("field_plain", "app.settings"),
            ("property_getter", "app.settings"),
            ("property_plain", "app.settings"),
            ("kept_getter", "app.cached"),
            ("kept_plain", "app.cached"),
            ("several_getter", "app.load_config"),
        ],
        "{stdout}"
    );
}

/// A getter's call has the tier of the read it makes: `itemgetter("a")(TABLE)` runs what
/// `TABLE["a"]` runs, the `functools.cache` `__getitem__` of the class of `TABLE`, and both have
/// the tier of the method's own call, also with the getter held in a module global and called on
/// a local instance: heuristic on a module global, whose class the code at the call does not
/// establish. A parameter whose class has a subclass defining its own `__getitem__` may run
/// either method, so its subscript and its getter are heuristic. A value of no known class runs
/// no method heki knows, and a getter of several keys returns a new tuple. An unpacking runs
/// `__iter__` when the class has one, not the cached `__getitem__`. A getter a class attribute
/// holds has the subscript's tier too, called on the class or on an instance, unless a subclass
/// binds the name to a method or a function stores another callable on an instance of a
/// subclass inheriting it, which leaves the call unresolved. One stored through a receiver of no
/// class leaves the getter a candidate, with no exact claim.
#[test]
fn an_itemgetter_has_the_tier_of_the_subscript() {
    let p = Project::new("itemgetter-tier");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"from functools import cache
from operator import itemgetter

class Table:
    @cache
    def __getitem__(self, key):
        return [key]

class Catalog:
    tags = {"books": "fiction,new"}

    @cache
    def __getitem__(self, category: str) -> list[str]:
        return self.tags[category].split(",")

class Shelf:
    @cache
    def __getitem__(self, key):
        return [key]

class EmptyShelf(Shelf):
    def __getitem__(self, key):
        return []

class Grid:
    @cache
    def __getitem__(self, row: int) -> list[int]:
        return [row, row]

    def __iter__(self):
        return iter([[0, 0], [1, 1]])

TABLE = Table()
book_tags = itemgetter("books")

def by_getter():
    itemgetter("a")(TABLE).append(1)

def by_subscript():
    TABLE["a"].append(1)

def by_call():
    TABLE.__getitem__("a").append(1)

def by_held_getter():
    catalog = Catalog()
    book_tags(catalog).append("sale")

def by_overridden_getter(shelf: Shelf):
    itemgetter("a")(shelf).append(1)

def by_overridden_subscript(shelf: Shelf):
    shelf["a"].append(1)

def by_unknown(table):
    itemgetter("a")(table).append(1)

def by_keys():
    itemgetter("a", "b")(TABLE)[0].append(1)

def by_unpacking():
    grid = Grid()
    top, bottom = grid
    top.append(1)

class Shop:
    BOOKS = itemgetter("books")

class Stall:
    BOOKS = itemgetter("books")

class EmptyStall(Stall):
    def BOOKS(self, catalog):
        return []

def by_class_getter():
    Shop.BOOKS(Catalog()).append("sale")

def by_member_getter(shop: Shop):
    shop.BOOKS(Catalog()).append("sale")

def by_overridden_member_getter(stall: Stall):
    stall.BOOKS(Catalog()).append("sale")

class Counter:
    SHELF = itemgetter("books")

class Kiosk(Counter):
    pass

def restock(kiosk: Kiosk):
    kiosk.SHELF = lambda catalog: []

def by_restocked_getter(kiosk: Kiosk):
    kiosk.SHELF(Catalog()).append("sale")

class Booth:
    TABLE = itemgetter("books")

def clear(booth):
    booth.TABLE = lambda catalog: []

def by_untyped_restock(booth: Booth):
    booth.TABLE(Catalog()).append("sale")
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT114", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let tiers: Vec<_> = (ds.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tiers,
        [
            ("by_getter", "heuristic"),
            ("by_subscript", "heuristic"),
            ("by_call", "heuristic"),
            ("by_held_getter", "heuristic"),
            ("by_overridden_getter", "heuristic"),
            ("by_overridden_subscript", "heuristic"),
            ("by_class_getter", "exact"),
            ("by_member_getter", "exact"),
            ("by_untyped_restock", "heuristic"),
        ],
        "{stdout}"
    );
}

/// The worker consumes its own options. A keyword forwarded to the
/// unary getter would prevent the lookup from running.
#[test]
fn worker_options_do_not_reach_a_getter() {
    let p = Project::new("getter-worker-options");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "app.py",
            r#"from operator import attrgetter, itemgetter
import anyio
import asyncio
import requests

class Row:
    def __getitem__(self, key):
        return requests.Session()

    @property
    def client(self):
        return requests.Session()

async def by_item(rows: list[Row]):
    for row in rows:
        await anyio.to_thread.run_sync(itemgetter("x"), row, limiter=None)

async def by_attribute(rows: list[Row]):
    for row in rows:
        await anyio.to_thread.run_sync(attrgetter("client"), row, abandon_on_cancel=True)

async def forwarded(rows: list[Row]):
    for row in rows:
        await asyncio.to_thread(itemgetter("x"), row, limiter=None)

async def unstarted(rows: list[Row]):
    for row in rows:
        anyio.to_thread.run_sync(itemgetter("x"), row, limiter=None)

async def extra(rows: list[Row]):
    for row in rows:
        await anyio.to_thread.run_sync(itemgetter("x"), row, row, limiter=None)
"#,
        );
    let (code, stdout, stderr) = p.check(&["--select", "EFF102", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(sites, ["by_item", "by_attribute"], "{stdout}");
}

/// A project subclass can replace the catalogued implementation. Resolving the getter
/// proves neither that the subscript ran the library method nor that it blocked.
#[test]
fn getters_keep_dispatch_open_for_library_subclasses() {
    let p = Project::new("getter-open-subscript");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"collections.ChainMap.__getitem__\"\neffects = [\"blocking_net\"]\n")
        .write("app.py", r#"from collections import ChainMap
from operator import itemgetter

class Local(ChainMap):
    def __getitem__(self, key):
        return 42

async def sub(cm: ChainMap[str, int]):
    return cm["a"]

async def through(cm: ChainMap[str, int]):
    return itemgetter("a")(cm)

async def per_item(rows: list[ChainMap[str,int]]):
    return sorted(rows, key=itemgetter("a"))
"#);
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let reports: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("sub", "heuristic"),
            ("through", "heuristic"),
            ("per_item", "heuristic")
        ]
    );
}

/// A key comparison or a getter callback can run a method that invalidates the cache.
/// Only the control has no intervening call.
#[test]
fn a_getter_can_run_project_code_after_a_write() {
    let p = Project::new("getter-after-write");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "app.py",
            r#"from functools import cached_property
from operator import itemgetter, attrgetter

class Row:
    def __getattr__(self, key):
        self.owner.__dict__.pop("features", None)
        return 0

class Holder:
    def __init__(self, raw: dict[str, str]):
        self.raw = raw

    @cached_property
    def features(self) -> str:
        return self.raw.get("k", "")

    def sub(self, raw: dict[str, str]):
        self.raw = raw
        return raw["k"]

    def through(self, raw: dict[str, str]):
        get = itemgetter("k")
        self.raw = raw
        return get(raw)

    def attrkey(self, raw: dict[str, str], row: Row):
        get = attrgetter("x")
        self.raw = raw
        return sorted([row], key=get)

    def itemkey(self, raw: dict[str, str]):
        get = itemgetter("x")
        self.raw = raw
        return sorted([raw], key=get)

    def control(self, raw: dict[str, str]):
        self.raw = raw
"#,
        );
    let (code, stdout, stderr) = p.check(&["--select", "MUT101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let exact: Vec<_> = ds
        .iter()
        .filter(|d| d["certainty"] == "exact")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(ds.len(), 5, "{ds:#?}");
    assert_eq!(exact, ["Holder.control"]);
}

/// A held key or a property on a later receiver can clear the cache, even when
/// the initial receiver is a builtin container or a plain namespace.
#[test]
fn getter_dispatch_beyond_the_first_receiver_can_invalidate_a_cache() {
    let p = Project::new("getter_dispatch");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"from functools import cached_property
from operator import itemgetter, attrgetter
from types import SimpleNamespace

class Key:
    def __init__(self, owner):
        self.owner = owner

    def __index__(self):
        self.owner.__dict__.pop("features", None)
        return 0

    def __hash__(self):
        return self.__index__()

    def __eq__(self, other):
        return other == 0

class Holder:
    def __init__(self, raw: int):
        self.raw = raw

    @cached_property
    def features(self):
        return self.raw * 2

    @property
    def clear(self):
        self.__dict__.pop("features", None)
        return self.raw

    def by_index(self, new: int, get: itemgetter):
        self.raw = new
        return get([1])

    def by_hash(self, new: int, get: itemgetter):
        self.raw = new
        return get({0: 1})

    def by_path(self, new: int, ns: SimpleNamespace):
        get = attrgetter("owner.clear")
        self.raw = new
        return get(ns)

    def simple_attr(self, new: int, ns: SimpleNamespace):
        get = attrgetter("other")
        self.raw = new
        return get(ns)

    def simple_item(self, new: int):
        get = itemgetter(0)
        self.raw = new
        return get([1])

def exercise(holder: Holder):
    get = itemgetter(Key(holder))
    holder.by_index(1, get)
    holder.by_hash(2, get)
    holder.by_path(3, SimpleNamespace(owner=holder))
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let reports: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("Holder.by_index", "heuristic"),
            ("Holder.by_hash", "heuristic"),
            ("Holder.by_path", "heuristic"),
            ("Holder.simple_attr", "exact"),
            ("Holder.simple_item", "exact"),
        ],
        "{stdout}"
    );
}

/// Invoking a member calls the getter it holds. A parameter can shadow the
/// module and a replacement getter can hold a key that runs project code.
#[test]
fn a_member_getter_keeps_only_established_keys() {
    let p = Project::new("getter_member_keys");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "keys.py",
        r#"from operator import attrgetter, itemgetter

first = itemgetter(0)
name = attrgetter("name")
changed = itemgetter(0)

class Selector:
    def __init__(self):
        self.first = itemgetter(0)
        self.path = attrgetter("owner.clear")

class Hooked:
    def __init__(self):
        self.first = itemgetter(0)

    def __getattribute__(self, name):
        return object.__getattribute__(self, name)
"#,
    );
    p.write(
        "app.py",
        r#"from functools import cached_property
from operator import attrgetter, itemgetter
from types import SimpleNamespace
import keys

def replace(key):
    keys.changed = itemgetter(key)

class Holder:
    def __init__(self, raw: int, key):
        self.raw = raw
        self.first = itemgetter(0)
        self.name = attrgetter("name")
        self.unknown = itemgetter(key)
        self.changed = itemgetter(0)

    def replace(self, key):
        self.changed = itemgetter(key)

    @cached_property
    def features(self):
        return self.raw * 2

    def by_member(self, new: int):
        self.raw = new
        return self.first([1])

    def by_module(self, new: int):
        self.raw = new
        return keys.first([1])

    def by_attribute(self, new: int, ns: SimpleNamespace):
        self.raw = new
        return self.name(ns)

    def by_module_attribute(self, new: int, ns: SimpleNamespace):
        self.raw = new
        return keys.name(ns)

    def by_selector(self, new: int, other: keys.Selector):
        self.raw = new
        return other.first([1])

    def by_dotted(self, new: int, other: keys.Selector, ns: SimpleNamespace):
        self.raw = new
        return other.path(ns)

    def by_unknown(self, new: int):
        self.raw = new
        return self.unknown([1])

    def by_shadow(self, new: int, keys):
        self.raw = new
        return keys.first([1])

    def by_replacement(self, new: int):
        self.raw = new
        return keys.changed([1])

    def by_rebound_member(self, new: int):
        self.raw = new
        return self.changed([1])

    def by_hook(self, new: int, other: keys.Hooked):
        self.raw = new
        return other.first([1])
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let reports: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("Holder.by_member", "exact"),
            ("Holder.by_module", "exact"),
            ("Holder.by_attribute", "exact"),
            ("Holder.by_module_attribute", "exact"),
            ("Holder.by_selector", "exact"),
            ("Holder.by_dotted", "heuristic"),
            ("Holder.by_unknown", "heuristic"),
            ("Holder.by_shadow", "heuristic"),
            ("Holder.by_replacement", "heuristic"),
            ("Holder.by_rebound_member", "heuristic"),
            ("Holder.by_hook", "heuristic"),
        ],
        "{stdout}"
    );
}

/// Each subscript takes its own key, including a key held by a callback.
#[test]
fn a_getter_supplies_each_key() {
    let p = Project::new("a_getter_supplies_each_key");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"import time
from operator import itemgetter

class Table:
    def __getitem__(self, key=None):
        if key is not None:
            time.sleep(1)
        return 1

class Inverse:
    def __getitem__(self, key=None):
        if key is None:
            time.sleep(1)
        return 1

async def direct(table: Table):
    return table["a"]

async def through(table: Table):
    return itemgetter("a")(table)

async def through_other(table: Inverse):
    return itemgetter("a")(table)

async def mapped(rows: list[Table]):
    return sorted(rows, key=itemgetter("a"))

async def mapped_other(rows: list[Inverse]):
    return sorted(rows, key=itemgetter("a"))

class ByName:
    def __getitem__(self, key="alert"):
        if key == "alert":
            time.sleep(1)
        return 1

async def safe(table: ByName):
    return itemgetter("safe")(table)

async def multiple(table: ByName):
    return itemgetter("safe", "alert")(table)

async def multiple_mapped(rows: list[ByName]):
    return list(map(itemgetter("safe", "alert"), rows))

async def numeric(table: Table):
    return itemgetter(0, False, 1.5)(table)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let names: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "direct",
            "through",
            "mapped",
            "multiple",
            "multiple_mapped",
            "numeric"
        ],
        "{stdout}"
    );
}

/// Read only the fields named by the keys of a namespace subscript.
#[test]
fn a_getter_reads_the_named_fields_of_a_namespace() {
    let p = Project::new("a_getter_reads_the_named_fields_of_a_namespace");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"app.*\"]\nforbid-reads = [\"app.Model.priority\"]\n");
    p.write(
        "app.py",
        r#"from operator import itemgetter, attrgetter

class Model:
    priority = 0

def direct(node: Model):
    return node.__dict__["priority"]

def getter(node: Model):
    return itemgetter("priority")(node.__dict__)

def via_vars(node: Model):
    return itemgetter("priority")(vars(node))

def unrelated(node: Model):
    return itemgetter("other")(node.__dict__)

def multiple(node: Model):
    return itemgetter("other", "priority")(vars(node))
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let names: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["direct", "getter", "via_vars", "multiple"],
        "{stdout}"
    );
}

/// A getter received as a parameter supplies a key even when its value is unknown.
#[test]
fn an_unknown_itemgetter_key_can_read_a_field_and_run_a_guarded_effect() {
    let p = Project::new("unknown_itemgetter_key");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "g"
scopes = ["app.*"]
forbid-reads = ["app.Model.priority"]
unresolved = "report"
"#,
    );
    p.write(
        "app.py",
        r#"from operator import itemgetter
import time

class Model:
    priority: int
    other: int

class Table:
    def __getitem__(self, key="other"):
        if key == "priority":
            time.sleep(1)
        return 1

async def known(node: Model, table: Table):
    get = itemgetter("other")
    return get(vars(node)), get(table)

async def unknown(node: Model, table: Table, get: itemgetter):
    return get(vars(node)), get(table)

class Reader:
    def __init__(self):
        self.get = itemgetter("priority")
        self.other = itemgetter("other")

    def read(self, node: Model):
        return self.get(vars(node))

    def skip(self, node: Model):
        return self.other(vars(node))
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF101,EFF201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let reports: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["rule_code"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("unknown", "EFF201", "g:unresolved-reads:*"),
            ("unknown", "EFF101", "time.sleep"),
            ("Reader.read", "EFF201", "g:reads:app.Model.priority")
        ],
        "{stdout}"
    );
}

/// A plain field can hold an existing object for the whole loop. A property,
/// a replacement in the loop, or a fresh holder can give each call a new one.
#[test]
fn dotted_getters_follow_stored_fields_only() {
    let p = Project::new("getter_stored_fields");
    p.write(
        "app.py",
        r#"from functools import cached_property
from operator import attrgetter
import asyncio
import requests

class Inner:
    @cached_property
    def client(self):
        return requests.Session()

class Row:
    def __init__(self):
        self.inner = Inner()

class Box:
    row: Row

class Computed:
    @property
    def inner(self) -> Inner:
        return Inner()

get = attrgetter("inner.client")

async def worker(row: Row, ids: list[int]):
    for i in ids:
        await asyncio.to_thread(get, row)

def mapped(rows: list[Row]):
    return list(map(get, rows))

def chained(box: Box, ids: list[int]):
    for i in ids:
        attrgetter("row.inner.client")(box)

def held(box: Box, ids: list[int]):
    row = box.row
    for i in ids:
        get(row)

def new_holder(ids: list[int]):
    for i in ids:
        get(Row())

def replaced(row: Row, ids: list[int]):
    for i in ids:
        row.inner = Inner()
        get(row)

def computed(row: Computed, ids: list[int]):
    for i in ids:
        get(row)

def computed_items(rows: list[Computed]):
    return list(map(get, rows))
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF102", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        sites,
        ["new_holder", "replaced", "computed", "computed_items"],
        "{stdout}"
    );
}

/// A change through an item's subscript or stored field reaches the parameter
/// holding the iterable. An object a property constructs belongs to no such path.
#[test]
fn getters_keep_paths_to_the_changed_object() {
    let p = Project::new("getter_changed_fields");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "g"
scopes = ["app.by_*"]
forbid = ["mutates-params"]
"#,
    );
    p.write(
        "app.py",
        r#"from copy import copy
from operator import attrgetter, itemgetter

class Item:
    @property
    def value(self):
        self.used = True
        return 1

class Row:
    item: Item

    def __getitem__(self, key):
        self.used = True
        return key

    @property
    def new(self) -> Item:
        return Item()

class Batch:
    rows: list[Row]

def by_key(p: Batch):
    rows = p.rows
    return list(map(itemgetter("a", "b"), rows))

def by_field(row: Row):
    return attrgetter("item.value")(row)

def by_item(p: Batch):
    return list(map(attrgetter("item.value"), p.rows))

def by_copy(row: Row):
    return attrgetter("item.value")(copy(row))

def by_copy_key(row: Row):
    return itemgetter("a")(copy(row))

def by_new(row: Row):
    return attrgetter("new.value")(row)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        sites,
        ["by_key", "by_field", "by_item", "by_copy"],
        "{stdout}"
    );
}

/// A check narrows the first receiver. Awaiting a single-result getter awaits
/// its final access. A tuple holds the results without awaiting any of them.
#[test]
fn getter_paths_keep_narrowing_and_await_only_the_result() {
    let p = Project::new("getter_path_result");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "g"
scopes = ["app.check_*"]
forbid = ["blocking"]
forbid-reads = ["app.Model.size"]
"#,
    );
    p.write(
        "app.py",
        r#"from operator import attrgetter, itemgetter
import operator
import time

class Model:
    size: int

    @property
    async def slow(self):
        time.sleep(1)
        return 1

    async def __getitem__(self, key):
        time.sleep(1)
        return key

class Wrap:
    inner: Model

class Other:
    size: int

class Safe:
    inner: Other

def check_safe(x: Wrap | Safe):
    if isinstance(x, Safe):
        return attrgetter("inner.size")(x)

def check_model(x: object):
    if isinstance(x, Wrap):
        return attrgetter("inner.size")(x)

async def check_direct(node: Model):
    return await node.slow

async def check_single(node: Model):
    return await attrgetter("slow")(node)

async def check_dotted(x: Wrap):
    return await attrgetter("inner.slow")(x)

async def check_item(node: Model):
    return await itemgetter("one")(node)

async def check_dynamic(node: Model, key: str):
    return await itemgetter(key)(node)

async def check_aliased(node: Model, key: str):
    get = operator.itemgetter(key)
    alias = get
    return await alias(node)

async def check_dynamic_tuple(node: Model, key: str):
    return await itemgetter(key, "two")(node)

async def check_unpacked(node: Model, keys: tuple):
    return await itemgetter(*keys)(node)

def pair(key: str) -> itemgetter:
    return itemgetter(key, "two")

async def check_factory(node: Model, key: str):
    return await pair(key)(node)

async def check_unknown_arity(node: Model, get: itemgetter):
    return await get(node)

async def check_unawaited(node: Model, key: str):
    return itemgetter(key)(node)

async def check_omitted(node: Model):
    return attrgetter("slow")(node)

async def check_tuple(node: Model):
    return await attrgetter("slow", "slow")(node)

async def check_other_tuple(node: Model):
    return await itemgetter("one", "two")(node)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("check_model", "g:reads:app.Model.size"),
            ("check_direct", "g:sleep"),
            ("check_single", "g:sleep"),
            ("check_dotted", "g:sleep"),
            ("check_item", "g:sleep"),
            ("check_dynamic", "g:sleep"),
            ("check_aliased", "g:sleep"),
            ("check_factory", "g:sleep"),
            ("check_unknown_arity", "g:sleep"),
            ("check_unawaited", "g:sleep"),
            ("check_omitted", "g:sleep"),
            ("check_tuple", "g:sleep"),
            ("check_other_tuple", "g:sleep"),
        ],
        "{stdout}"
    );
}

/// Two calls exceed the per-function expansion budget. Only a getter of one
/// key can return the coroutine itself, and it runs only when awaited.
#[test]
fn awaiting_a_getter_keeps_the_arity_past_the_key_budget() {
    let p = Project::new("getter_await_budget");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    let key = "x".repeat(4000);
    p.write(
        "app.py",
        &format!(
            r#"from operator import itemgetter
import requests

class Row:
    async def __getitem__(self, key):
        return requests.Session()

one = itemgetter("{key}")
two = itemgetter("{key}", "other")

async def single(rows: list[Row]):
    one(rows[0])
    for row in rows:
        await one(row)

async def multiple(rows: list[Row]):
    two(rows[0])
    for row in rows:
        await two(row)

async def unawaited(rows: list[Row]):
    one(rows[0])
    for row in rows:
        one(row)
"#
        ),
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF102", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(sites, ["single"], "{stdout}");
}

/// Each item was already in the iterable. It can be mutated, its cached
/// property stays cached, and a catalogued subscript runs inside the loop.
#[test]
fn getter_callbacks_keep_the_items_origin_and_loop() {
    let p = Project::new("getter_callback_origin");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "g"
scopes = ["app.by_*"]
forbid = ["mutates-params"]

[[tool.heki.effect-boundaries]]
name = "workers"
scopes = ["app.worker_*"]
forbid = ["blocking"]

[[tool.heki.ecosystem]]
symbol = "collections.ChainMap.__getitem__"
effects = ["db_query", "blocking_net"]
"#,
    );
    p.write(
        "app.py",
        r#"from operator import itemgetter, attrgetter
from collections import ChainMap
from concurrent.futures import ThreadPoolExecutor, ProcessPoolExecutor
from functools import cached_property
import requests

class Row:
    def __getitem__(self, key):
        self.used = True
        return 1

    @cached_property
    def client(self):
        return requests.Session()

def by_item(rows: list[Row]):
    return list(map(itemgetter("x"), rows))

def by_property(rows: list[Row]):
    return list(map(attrgetter("client"), rows))

def by_sort(rows: list[ChainMap]):
    return sorted(rows, key=itemgetter("a"))

def by_map(rows: list[ChainMap]):
    return list(map(itemgetter("a"), rows))

def direct(rows: list[ChainMap]):
    for row in rows:
        itemgetter("a")(row)

def worker_submit(rows: list[ChainMap], pool: ThreadPoolExecutor):
    for row in rows:
        pool.submit(itemgetter("a"), row)

def worker_map(rows: list[ChainMap], pool: ProcessPoolExecutor):
    return list(pool.map(itemgetter("a"), rows))

async def worker_caller(rows: list[ChainMap], pool: ThreadPoolExecutor):
    worker_submit(rows, pool)
"#,
    );
    let (code, stdout, stderr) = p.check(&[
        "--select",
        "EFF101,EFF102,EFF103,EFF201",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("by_item", "EFF201"),
            ("by_sort", "EFF103"),
            ("by_map", "EFF103"),
            ("direct", "EFF103"),
            ("worker_submit", "EFF103"),
            ("worker_map", "EFF103"),
        ],
        "{stdout}"
    );
}

/// Inserting a missing key cannot change a successful dict lookup. A hash that
/// catches the miss or also reads the mapping itself can change.
#[test]
fn an_itemgetter_only_hash_keeps_its_value_on_a_missing_key_insert() {
    let p = Project::new("getter_hash");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"from collections import Counter, OrderedDict
from functools import cached_property
from operator import attrgetter, itemgetter

class Holder:
    def __init__(self):
        self.fields = {"id": 1}
    def __hash__(self):
        return hash(itemgetter("id")(self.fields))

    def add(self, key, value):
        self.fields.setdefault(key, value)

class Mixed:
    fields: dict[str, int]

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(self.fields)))

    def update(self, key, value):
        self.fields.setdefault(key, value)

class Missing:
    fields: dict[str, int]

    def __hash__(self):
        try:
            return hash(itemgetter("id")(self.fields))
        except KeyError:
            return 0

    def insert(self, key, value):
        self.fields.setdefault(key, value)

class Counted:
    def __init__(self):
        self.fields = Counter()

    def __hash__(self):
        return hash(itemgetter("id")(self.fields))

    @cached_property
    def count(self):
        return self.fields["id"]

    def fill(self):
        self.fields.setdefault("id", 1)

class ByName:
    def __init__(self):
        self.fields = {"id": 1}

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(getattr(self, "fields"))))

    def fill(self):
        self.fields.setdefault("other", 1)

class ByGetter:
    def __init__(self):
        self.fields = {"id": 1}

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(attrgetter("fields")(self))))

    def fill(self):
        self.fields.setdefault("other", 1)

class ByNamespace:
    def __init__(self):
        self.fields = {"id": 1}

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(vars(self)["fields"])))

    def fill(self):
        self.fields.setdefault("other", 1)

class OtherField:
    def __init__(self):
        self.fields = {"id": 1}
        self.extra = {}

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(getattr(self, "extra"))))

    def fill(self):
        self.fields.setdefault("other", 1)

class OtherOwner:
    def __init__(self, other: Holder):
        self.fields = OrderedDict(id=1)
        self.other = other

    def __hash__(self):
        return hash((itemgetter("id")(self.fields), len(getattr(self.other, "fields"))))

    def fill(self):
        self.fields.setdefault("other", 1)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT107", "--output-format", "json"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        sites,
        [
            "Mixed.update",
            "Missing.insert",
            "Counted.fill",
            "ByName.fill",
            "ByGetter.fill",
            "ByNamespace.fill",
        ],
        "{stdout}"
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(sites, ["Counted.fill"], "{stdout}");
}

/// A key sees each argument of a variadic min or max, or the class object an iterable holds.
#[test]
fn a_key_reads_the_values_that_are_compared() {
    let p = Project::new("getter_arguments");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"g\"\nscopes = [\"app.*\"]\nforbid-reads = [\"app.Model.priority\"]\n");
    p.write(
        "app.py",
        r#"from operator import itemgetter, attrgetter

class Model:
    priority = 0

def direct(node: Model):
    return node.__dict__["priority"]

def getter(node: Model):
    return itemgetter("priority")(node.__dict__)

def via_vars(node: Model):
    return itemgetter("priority")(vars(node))

def by_max(a: Model, b: Model):
    return max(a, b, key=attrgetter("priority"))

def by_min(a: Model, b: Model):
    return min(a, b, key=attrgetter("priority"))

def by_key(rows: list[Model]):
    return sorted(rows, key=attrgetter("priority"))

def by_class(rows: list[type[Model]]):
    return sorted(rows, key=attrgetter("priority"))

def other(a: Model, b: Model):
    return max(a, b, key=attrgetter("unrelated"))

def no_call(rows: list[Model]):
    return list(map(attrgetter("priority"), rows, rows))
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let names: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "direct", "getter", "via_vars", "by_max", "by_min", "by_key", "by_class"
        ],
        "{stdout}"
    );
}

/// An API that calls a getter on each item repeats the method that performs the read.
/// Applying the same getter to one value outside a loop makes one call.
#[test]
fn the_getters_methods_run_once_per_item() {
    let p = Project::new("getter_loops");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write(
        "app.py",
        r#"from operator import attrgetter, itemgetter
import requests
import sqlite3

class Row:
    @property
    def session(self):
        return requests.Session()

    def __getitem__(self, key):
        return requests.Session()

    @property
    def result(self):
        cur: sqlite3.Cursor = self.cur
        return cur.execute("SELECT 1")

def lookup(row: Row):
    return row.session

def via_function(rows: list[Row]):
    return sorted(rows, key=lookup)

def via_property(rows: list[Row]):
    return sorted(rows, key=attrgetter("session"))

def via_item(rows: list[Row]):
    return sorted(rows, key=itemgetter("session"))

def via_query(rows: list[Row]):
    return sorted(rows, key=attrgetter("result"))

def direct_loop(rows: list[Row]):
    for row in rows:
        print(row.session)
        print(row.result)

def direct_key(row: Row):
    return attrgetter("session")(row)
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF102,EFF103", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let ds: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let sites: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("via_function", "EFF102"),
            ("via_property", "EFF102"),
            ("via_item", "EFF102"),
            ("via_query", "EFF103"),
            ("direct_loop", "EFF102"),
            ("direct_loop", "EFF103")
        ],
        "{stdout}"
    );
}
