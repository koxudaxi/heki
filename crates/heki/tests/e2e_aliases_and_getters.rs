//! What a call or a name stands for, end to end through the real binary: module-level names
//! bound once to another object (`_set = object.__setattr__`, `sleep = time.sleep`), the
//! module's own globals (never a builtin of the same name), `getattr` with a constant name,
//! functions and properties returning an attribute of an argument, and `object.__new__`.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    common::of_rules(serde_json::from_str(&stdout).unwrap())
}

/// `(path, line, code, target)` of every diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, code: &str, target: &str) -> (String, u64, String, String) {
    (path.into(), line, code.into(), target.into())
}

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "store"
targets = ["Node.kind", "Node.items", 'Node.extras["k"]']
allowed-writers = ["pkg.store.*"]
"#;

const MODEL: &str = r#"import functools
from typing import Any

_set = object.__setattr__
_new = object.__new__
_twice = object.__setattr__
_rebound_elsewhere = object.__setattr__


def _reset() -> None:
    global _twice
    _twice = print


class Node:
    def __init__(self) -> None:
        self.kind = ""
        self.items: list[int] = []
        self.others: list[int] = []
        self.extras: dict[str, Any] = {}

    def members(self) -> list[int]:
        return self.items

    @property
    def view(self) -> list[int]:
        return self.items

    def copied(self) -> list[int]:
        return list(self.items)

    def either(self, flag: bool) -> list[int]:
        if flag:
            return self.items
        return []

    def one_of_two(self, flag: bool) -> list[int]:
        if flag:
            return self.items
        return self.others

    @property
    def settable(self) -> list[int]:
        return self.items

    @settable.setter
    def settable(self, value: list[int]) -> None:
        pass

    @functools.cache
    def cached(self) -> list[int]:
        return self.items

    @staticmethod
    def items_of(node: "Node") -> list[int]:
        return node.items

    def chosen(self) -> list[int]:
        return self.items


class Branch(Node):
    def chosen(self) -> list[int]:
        return self.others


NodeAlias = Node


def mark(node: NodeAlias) -> None:
    node.kind = "marked"
"#;

/// Rebinds `model._rebound_elsewhere`, which then names no fixed object.
const OTHER: &str = "from pkg import model\n\nmodel._rebound_elsewhere = print\n";

const USE: &str = r#"from pkg.model import Node, NodeAlias, _new, _rebound_elsewhere, _set, _twice


def items_of(node: Node) -> list[int]:
    return node.items


def aliased(node: Node) -> None:
    _set(node, "kind", "a")
    _twice(node, "kind", "b")
    _rebound_elsewhere(node, "kind", "c")


def got(node: Node, name: str) -> None:
    if (extras := getattr(node, "extras", None)) is not None:
        extras["k"] = 1
    getattr(node, "items").append(1)
    getattr(node, name).append(1)


def returned(node: Node, flag: bool, pair: tuple[Node, Node]) -> None:
    node.members().append(1)
    node.view.append(1)
    items_of(node).append(1)
    node.items_of(node).append(1)
    node.copied().append(1)
    node.either(flag).append(1)
    node.one_of_two(flag).append(1)
    node.settable.append(1)
    node.cached().append(1)
    items_of(*pair).append(1)
    node.chosen().append(1)


def mark_imported(node: NodeAlias) -> None:
    node.kind = "imported"


def _link(node: Node) -> None:
    node.kind = "linked"


def built() -> Node:
    node = object.__new__(Node)
    _link(node)
    return node


def built_by_alias() -> Node:
    node = _new(Node)
    _link(node)
    return node


def built_through_the_class() -> Node:
    node = Node.__new__(Node)
    _link(node)
    return node


class Leaf(Node):
    @classmethod
    def make(cls) -> "Leaf":
        made = cls.__new__(cls)
        _link(made)
        return made


class Fresh(Node):
    def __new__(cls) -> "Fresh":
        return super().__new__(cls)


def of_unknown_class(kind: type) -> None:
    made = object.__new__(kind)
    _link(made)
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/other.py", OTHER)
        .write("pkg/use.py", USE);
    p
}

/// The diagnostics of `pkg/use.py` before (`before = true`) or from line 40 on, where the
/// allocations start.
fn in_part(diags: &[Value], before: bool) -> Vec<(String, u64, String, String)> {
    found(diags)
        .into_iter()
        .filter(|x| x.0 != "pkg/use.py" || (x.1 < 40) == before)
        .filter(|x| before || x.0 == "pkg/use.py")
        .collect()
}

#[test]
fn aliases_getattr_and_getters_reach_the_guarded_attribute() {
    let p = project("aliases_getters");
    let (m, u) = ("pkg/model.py", "pkg/use.py");
    assert_eq!(
        in_part(&diagnostics(&p, &[]), true),
        vec![
            // An annotation naming a module alias of the class.
            d(m, 71, "MUT201", "Node.kind"),
            // `_set` is `object.__setattr__`, imported from the module binding it once; the
            // name bound twice, and the one another module rebinds, are not.
            d(u, 9, "MUT201", "Node.kind"),
            // `getattr` with a constant name loads the attribute (behind a walrus, with a
            // default); with a computed name it names none.
            d(u, 16, "MUT201", "Node.extras[\"k\"]"),
            d(u, 17, "MUT201", "Node.items"),
            // A method, a property, a function, and a static method called on an instance
            // returning `node.items` hand out the list. A copy, an attribute returned on one
            // path only or one of two, a property with a setter, a decorated method, a call
            // unpacking its arguments, and overrides returning different attributes do not.
            d(u, 22, "MUT201", "Node.items"),
            d(u, 23, "MUT201", "Node.items"),
            d(u, 24, "MUT201", "Node.items"),
            d(u, 25, "MUT201", "Node.items"),
            // The alias imported, in an annotation.
            d(u, 36, "MUT201", "Node.kind"),
        ]
    );
}

const CALLABLE: &str = r#"class Node:
    def __init__(self) -> None:
        self.items: list[int] = []


class Picker:
    def __call__(self, node: Node) -> list[int]:
        return node.items


class Copier:
    def __call__(self, node: Node) -> list[int]:
        return list(node.items)


def grow(node: Node, pick: Picker, copy: Copier) -> None:
    pick(node).append(1)
    copy(node).append(1)
"#;

/// Calling an instance whose `__call__` returns an attribute of its argument hands out that
/// object; one returning a copy does not.
#[test]
fn a_callable_instance_returning_an_attribute_hands_it_out() {
    let p = Project::new("callable_getter");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", CALLABLE);
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![d("pkg/model.py", 17, "MUT201", "Node.items")]
    );
}

#[test]
fn object_new_allocates_an_instance_nothing_holds() {
    let p = project("object_new");
    let lines =
        |diags: &[Value]| -> Vec<u64> { in_part(diags, false).iter().map(|x| x.1).collect() };
    // `object.__new__(Node)`, its alias, `Node.__new__(Node)`, and `cls.__new__(cls)` in a class
    // method construct the node the helper fills: no report with `fresh-objects = "allow"`.
    // `object.__new__` of a class heki does not know constructs nothing it can tell.
    assert_eq!(lines(&diagnostics(&p, &[])), vec![76]);
    p.write(
        "pyproject.toml",
        &CONFIG.replace(
            "allowed-writers",
            "fresh-objects = \"report\"\nallowed-writers",
        ),
    );
    // With `fresh-objects = "report"`, each write is one of the node's class.
    assert_eq!(lines(&diagnostics(&p, &[])), vec![45, 51, 57, 65, 76]);
}

const IO: &str = r#"import functools
import time


def _quiet_open(path: str) -> str:
    return path


open = functools.partial(_quiet_open)
reader = __builtins__["open"] if isinstance(__builtins__, dict) else _quiet_open


async def shadowed() -> str:
    return open("data.txt")


async def chosen() -> object:
    return reader("data.txt")
"#;

const ALIASED: &str = r#"import time

reader = open
nap = time.sleep


async def read() -> object:
    return reader("data.txt")


async def wait() -> None:
    nap(1)


def cleanup(open: object) -> None:
    del open


async def builtin() -> object:
    return open("data.txt")
"#;

const ALIAS_CALLER: &str = r#"from pkg import aliased
from pkg.aliased import nap


async def by_module() -> None:
    aliased.nap(1)


async def by_name() -> None:
    nap(1)
"#;

#[test]
fn a_module_global_is_its_own_object_and_an_alias_the_one_it_names() {
    let p = Project::new("module_globals");
    p.write("pkg/__init__.py", "")
        .write("pkg/io.py", IO)
        .write("pkg/aliased.py", ALIASED)
        .write("pkg/caller.py", ALIAS_CALLER);
    assert_eq!(
        found(&diagnostics(&p, &["--extend-select", "EFF105"])),
        vec![
            // An alias of the builtin `open`, and of `time.sleep` (a default rule).
            d("pkg/aliased.py", 8, "EFF105", "builtins.open"),
            d("pkg/aliased.py", 12, "EFF101", "time.sleep"),
            // Deleting a local of the same name binds no global: `open` is still the builtin.
            d("pkg/aliased.py", 20, "EFF105", "builtins.open"),
            // The alias called through its module, and imported from it.
            d("pkg/caller.py", 6, "EFF101", "time.sleep"),
            d("pkg/caller.py", 10, "EFF101", "time.sleep"),
            // `open` bound by the module to something else is no builtin, nor is a global
            // bound to a choice between objects.
        ]
    );
}

const CATALOGUED: &str = r#"[project]
name = "t"

[[tool.heki.ecosystem]]
symbol = "mypkg._native.read"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "mypkg.fetch"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "mypkg.http.get"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "mypkg.http.session"
return-type = "requests.Session"
"#;

const HTTP: &str = r#"import functools
import time
import urllib.request

get = functools.partial(urllib.request.urlopen, timeout=5)
nap = functools.partial(time.sleep, 1)
session = functools.partial(object)


async def same_module() -> None:
    get("x")
"#;

const APP: &str = r#"import mypkg._native as native
from mypkg import fetch, http
from mypkg._native import read


async def by_name() -> None:
    read()


async def by_module() -> None:
    native.read()


async def star_imported() -> None:
    fetch()


async def declared_global() -> None:
    http.get("x")


async def undeclared_global() -> None:
    http.nap()


async def declared_return_type() -> None:
    http.session().get("x")
"#;

/// A name heki does not see the module bind (a compiled submodule, a star import of one) is
/// what the catalog says of it, and so is a module global the configuration declares; a global
/// of a value heki does not know and the configuration leaves out is an unresolved call.
#[test]
fn a_catalogued_name_heki_does_not_see_bound_keeps_its_effects() {
    let p = Project::new("catalogued_names");
    p.write("pyproject.toml", CATALOGUED)
        .write("mypkg/__init__.py", "from ._native import *\n")
        .write("mypkg/http.py", HTTP)
        .write("mypkg/app.py", APP);
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![
            d("mypkg/app.py", 7, "EFF101", "mypkg._native.read"),
            d("mypkg/app.py", 11, "EFF101", "mypkg._native.read"),
            d("mypkg/app.py", 15, "EFF101", "mypkg.fetch"),
            d("mypkg/app.py", 19, "EFF101", "mypkg.http.get"),
            // The declared `return-type` of a module global types what calling it returns.
            d("mypkg/app.py", 27, "EFF101", "requests.Session.get"),
            d("mypkg/http.py", 11, "EFF101", "mypkg.http.get"),
        ]
    );
}

const GETTERS: &str = r#"import functools


class A:
    def __init__(self) -> None:
        self.items: list[int] = []

    @property
    def view(self) -> list[int]:
        return self.items

    def members(self) -> list[int]:
        return self.items


class B:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.view: list[int] = []


class C:
    def __init__(self) -> None:
        self.items: list[int] = []

    @functools.cached_property
    def view(self) -> list[int]:
        return self.items


class D(A):
    view: list[int] = []  # noqa: RUF012


class E(A):
    pass


class F(object):
    pass


def plain(a: A, e: E) -> None:
    a.view.append(1)
    e.view.append(1)


def subclass_may_override(a: A) -> None:
    a.members().append(1)


def union(obj: A | B) -> None:
    obj.view.append(1)
    obj.members().append(1)


def cached(c: C) -> None:
    c.view = []
    c.view.append(1)


def class_attribute_first(d: D) -> None:
    d.view.append(1)


def lacking(obj: A | F) -> None:
    obj.view.append(1)
    obj.members().append(1)


class G(A):
    pass


G.view = []  # type: ignore[assignment]


class Pool:
    def __init__(self) -> None:
        self.items: list[int] = []

    def drain(self) -> list[int]:
        items = self.items
        self.items = []
        return items

    def peek(self) -> list[int]:
        return self.items


def pick(*args: object, node: Pool) -> list[int]:
    return node.items


def rebound_on_class(g: G) -> None:
    g.view.append(1)


def drained(pool: Pool, decoy: A) -> None:
    pool.drain().append(1)
    pool.peek().append(1)
    pick(decoy, node=pool).append(1)
"#;

const GETTERS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "store"
targets = ["A.items", "B.items", "C.items", "D.items", "E.items", "Pool.items"]
allowed-writers = ["pkg.store.*"]
"#;

/// A getter hands out its attribute only on a class whose reads run it: not on a member of a
/// union reading a plain attribute or lacking the method, not through a `cached_property`
/// (its value can be replaced on the instance), not on a class whose own class attribute
/// comes first along its MRO or is stored on the class outside its body.
#[test]
fn a_getter_hands_out_its_attribute_only_where_every_read_runs_it() {
    let p = Project::new("getters_every_read");
    p.write("pyproject.toml", GETTERS_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", GETTERS);
    let m = "pkg/model.py";
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![
            d(m, 44, "MUT201", "A.items"),
            // A target on a base covers the instances of its subclasses: the write matches
            // `A.items` and `E.items`, one report of the target configured first.
            d(m, 45, "MUT201", "A.items"),
            d(m, 49, "MUT201", "A.items"),
            // `drain` storing the attribute again is a write itself.
            d(m, 84, "MUT201", "Pool.items"),
            // A getter returning the attribute; not one that stores it again before returning
            // what it held, nor a keyword-only parameter bound by name.
            d(m, 101, "MUT201", "Pool.items"),
        ]
    );
}

const ENTRY_GETTERS: &str = r#"import functools


class BaseOrder:
    def __init__(self) -> None:
        self.data: dict[str, list[int]] = {"options": [], "other": []}

    @property
    def inherited(self) -> list[int]:
        return self.data["options"]


class Order(BaseOrder):
    @property
    def opts(self) -> list[int]:
        return self.data["options"]

    @property
    def copied(self) -> list[int]:
        return list(self.data["options"])

    @functools.cached_property
    def kept(self) -> list[int]:
        return self.data["options"]

    @property
    def whole(self) -> dict[str, list[int]]:
        return self.data

    @property
    def swapped(self) -> list[int]:
        options = self.data["options"]
        self.data["options"] = []
        return options

    def options(self) -> list[int]:
        return self.data["options"]

    def default_options(self) -> list[int]:
        table: dict[str, list[int]] = {"options": []}
        return table["options"]


def same(order: Order) -> Order:
    return order


def options_of(order: Order) -> list[int]:
    return order.data["options"]
"#;

const ENTRY_GETTER_USES: &str = r#"from pkg.model import Order, options_of, same


def via_property(o: Order) -> None:
    o.opts.append(1)


def direct(o: Order) -> None:
    o.data["options"].append(1)


def via_base(o: Order) -> None:
    o.inherited.append(1)


def via_method(o: Order) -> None:
    o.options().append(1)


def via_alias(o: Order) -> None:
    opts = o.opts
    opts.append(1)


def via_store(o: Order) -> None:
    o.opts[0] = 1


def via_whole(o: Order) -> None:
    o.whole["options"].append(1)


def via_copy(o: Order) -> None:
    o.copied.append(1)


def via_cached(o: Order) -> None:
    o.kept.append(1)


def via_swapped(o: Order) -> None:
    o.swapped.append(1)


def via_same(o: Order) -> None:
    same(o).opts.append(1)


def via_default(o: Order) -> None:
    o.default_options().append(1)


def via_function(o: Order) -> None:
    options_of(o).append(1)
"#;

/// A getter returning the entry under a constant key of the container an attribute holds
/// (`return self.data["options"]`) hands out that entry: a change of what it returns is a write
/// inside an item of the attribute, as the direct change is, with its certainty and under the
/// entry's target, also on an object a function hands back (`same(o).opts`) and through a
/// function returning the entry of its parameter (`options_of(o)`). Not a getter
/// returning a copy, a `cached_property` (its value can be replaced on the instance), one
/// storing an entry before it returns what it read, nor one returning an entry of a dictionary
/// it builds.
#[test]
fn a_getter_hands_out_an_entry_of_its_attribute() {
    let p = Project::new("getters_entry");
    let config = |targets: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"order\"\ntargets = [{targets}]\nallowed-writers = [\"pkg.model\"]\n"
        )
    };
    p.write("pyproject.toml", &config(r#""pkg.model.Order.data""#))
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", ENTRY_GETTERS)
        .write("pkg/views.py", ENTRY_GETTER_USES);
    let v = "pkg/views.py";
    let item = |line: u64| d(v, line, "MUT201", "pkg.model.Order.data");
    let diags = diagnostics(&p, &[]);
    assert_eq!(
        found(&diags),
        vec![
            item(5),
            item(9),
            item(13),
            item(17),
            item(22),
            item(26),
            item(30),
            item(46),
            item(54)
        ]
    );
    for d in &diags {
        assert_eq!(d["certainty"], diags[1]["certainty"], "{d:#?}");
        let message = d["message"].as_str().unwrap();
        assert!(message.contains("(in place inside an item)"), "{message}");
    }
    // An entry target names the entry the getter returns, not the other entries.
    p.write(
        "pyproject.toml",
        &config(r#"'pkg.model.Order.data["options"]'"#),
    );
    let lines: Vec<u64> = (diagnostics(&p, &[]).iter())
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![5, 9, 13, 17, 22, 26, 30, 46, 54]);
    p.write(
        "pyproject.toml",
        &config(r#"'pkg.model.Order.data["other"]'"#),
    );
    assert_eq!(found(&diagnostics(&p, &[])), vec![]);
}

const NEW_ORDER_USES: &str = r#"from pkg.model import Order, options_of

QUEUE: list[Order] = []


def by_method() -> None:
    o = Order()
    o.options().append(1)
    QUEUE.append(o)


def by_property() -> None:
    o = Order()
    o.opts.append(1)
    QUEUE.append(o)


def directly() -> None:
    o = Order()
    o.data["options"].append(1)
    QUEUE.append(o)


def kept_first() -> None:
    o = Order()
    QUEUE.append(o)
    o.options().append(1)


def by_function() -> None:
    o = Order()
    options_of(o).append(1)
    QUEUE.append(o)


def kept_first_by_function() -> None:
    o = Order()
    QUEUE.append(o)
    options_of(o).append(1)


def bound_by_method() -> None:
    o = Order()
    options = o.options()
    options.append(1)
    QUEUE.append(o)


def bound_by_function() -> None:
    o = Order()
    options = options_of(o)
    options.append(1)
    QUEUE.append(o)


def bound_twice() -> None:
    o = Order()
    options = o.options()
    read_alias = options
    n = len(read_alias)
    write_alias = options
    write_alias.append(n)
    QUEUE.append(o)


def emptied() -> None:
    o = Order()
    o.options().append(1)
    del o.options()[0]
    QUEUE.append(o)


def extended() -> None:
    o = Order()
    options = options_of(o)
    options += [1]
    QUEUE.append(o)


def chosen(flag: bool) -> None:
    o = Order()
    options = options_of(o) if flag else o.options()
    options.append(1)
    QUEUE.append(o)


def extended_param(o: Order) -> None:
    options = options_of(o)
    options += [1]


def chosen_param(o: Order, flag: bool) -> None:
    options = options_of(o) if flag else o.options()
    options.append(1)
"#;

/// A change through a getter of an entry of an object the function makes (a method or a function
/// returning the entry, changed as returned, under any name it is bound to, through an in-place
/// operator, or joined with another getter's result), while nothing else holds the object yet,
/// constructs it (`fresh-objects = "allow"`), as the direct change and the property read do.
/// Once the object is kept, or on an object the function is handed, the change is reported.
#[test]
fn a_getter_of_an_object_the_function_makes_changes_it_while_it_is_new() {
    let p = Project::new("getters_entry_new_object");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"order\"\ntargets = ['pkg.model.Order.data[\"options\"]']\nallowed-writers = [\"pkg.model\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", ENTRY_GETTERS)
    .write("pkg/views.py", NEW_ORDER_USES);
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![
            d(
                "pkg/views.py",
                27,
                "MUT201",
                r#"pkg.model.Order.data["options"]"#
            ),
            d(
                "pkg/views.py",
                39,
                "MUT201",
                r#"pkg.model.Order.data["options"]"#
            ),
            d(
                "pkg/views.py",
                89,
                "MUT201",
                r#"pkg.model.Order.data["options"]"#
            ),
            d(
                "pkg/views.py",
                94,
                "MUT201",
                r#"pkg.model.Order.data["options"]"#
            ),
        ]
    );
}

const ATTRIBUTE_GETTERS: &str = r#"class Registry:
    def __init__(self):
        self.entries = []

    def items(self):
        return self.entries


def entries_of(r: Registry):
    return r.entries
"#;

const NEW_REGISTRY_USES: &str = r#"from pkg.model import Registry, entries_of

KEPT = []


def grow():
    r = Registry()
    entries_of(r).append(1)


def grow_param(r: Registry):
    entries_of(r).append(1)


def grow_inline():
    entries_of(Registry()).append(1)


def grow_by_method():
    r = Registry()
    r.items().append(1)


def grow_directly():
    r = Registry()
    r.entries.append(1)


def grow_kept_first():
    r = Registry()
    KEPT.append(r)
    entries_of(r).append(1)


def grow_by_method_param(r: Registry):
    r.items().append(1)
"#;

/// A function returning an attribute of its parameter (`entries_of(r)`), called on an object the
/// function makes, by a name or in the argument, hands out what the new object holds: changing
/// it constructs the object (`fresh-objects = "allow"`), as the direct change and a getter method
/// do. On an object the function is handed, or one it kept before the change, it is reported.
#[test]
fn a_function_returning_an_attribute_of_a_new_object_changes_it_while_it_is_new() {
    let p = Project::new("getters_attribute_new_object");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"reg\"\ntargets = [\"pkg.model.Registry.entries\"]\nallowed-writers = [\"pkg.model\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", ATTRIBUTE_GETTERS)
    .write("pkg/use.py", NEW_REGISTRY_USES);
    let entries = |line: u64| d("pkg/use.py", line, "MUT201", "pkg.model.Registry.entries");
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![entries(12), entries(32), entries(36)]
    );
}

const RECEIVED_GETTERS: &str = r#"from collections.abc import Sequence


class Order:
    def __init__(self) -> None:
        self.data: dict[str, list[int]] = {"options": []}

    def options(self) -> list[int]:
        return self.data["options"]


def options_of(order: Order) -> list[int]:
    return order.data["options"]


def options_seq(order: Order) -> Sequence[int]:
    return order.data["options"]


def same_list(items: list[int]) -> list[int]:
    return items


class Checkout:
    def __init__(self) -> None:
        self.order = Order()
"#;

const RECEIVED_HELPER: &str = r#"from pkg.model import Order

DEFAULT_OPTIONS = (1, 2)
PUBLISHED: list = []


def reset(order: Order, key: str) -> None:
    order.data[key] = list(DEFAULT_OPTIONS)


def clear(order: Order, key: str) -> None:
    order.data[key] = []


def clear_published(order: Order, key: str) -> None:
    PUBLISHED.append(order.data)
    order.data[key] = []


def renew(order: Order) -> None:
    order.data = {"options": []}


def load_published(order: Order, record: dict[str, list[int]]) -> None:
    PUBLISHED.append(order.data)
    order.data = record
    order.data["options"] = [1]
"#;

const RECEIVED_USES: &str = r#"from pkg.model import Checkout, Order, options_of, options_seq, same_list
from pkg.store import clear, clear_published, load_published, renew, reset

QUEUE: list[Order] = []


def handed_back() -> None:
    o = Order()
    options = same_list(options_of(o))
    options.append(1)
    QUEUE.append(o)


def unbound() -> None:
    o = Order()
    list.append(options_of(o), 1)
    QUEUE.append(o)


def narrowed() -> None:
    o = Order()
    options = options_seq(o)
    if isinstance(options, list):
        options += [1]
    QUEUE.append(o)


def handed_back_by_method() -> None:
    o = Order()
    same_list(o.options()).append(1)
    QUEUE.append(o)


def handed_back_param(o: Order) -> None:
    options = same_list(options_of(o))
    options.append(1)


def unbound_param(o: Order) -> None:
    list.append(options_of(o), 1)


def narrowed_param(o: Order) -> None:
    options = options_seq(o)
    if isinstance(options, list):
        options += [1]


def handed_back_kept_first() -> None:
    o = Order()
    QUEUE.append(o)
    list.append(same_list(options_of(o)), 1)


def unbound_directly() -> None:
    o = Order()
    list.append(o.data["options"], 1)
    QUEUE.append(o)


def bound_twice_param(o: Order) -> None:
    options = o.options()
    read_alias = options
    n = len(read_alias)
    write_alias = options
    write_alias.append(n)


def handed_to_a_helper() -> None:
    o = Order()
    reset(o, "options")
    QUEUE.append(o)


def read_and_handed_to_a_helper() -> None:
    o = Order()
    if not o.data["options"]:
        reset(o, "options")
    QUEUE.append(o)


def handed_to_a_helper_kept_first() -> None:
    o = Order()
    QUEUE.append(o)
    reset(o, "options")


def handed_to_a_helper_param(o: Order) -> None:
    reset(o, "options")


def handed_to_a_helper_making_nothing() -> None:
    o = Order()
    clear(o, "options")
    QUEUE.append(o)


def handed_to_a_helper_making_nothing_kept_first() -> None:
    o = Order()
    QUEUE.append(o)
    clear(o, "options")


def handed_to_a_helper_making_nothing_param(o: Order) -> None:
    clear(o, "options")


def handed_to_a_helper_publishing_the_dict_first() -> None:
    o = Order()
    clear_published(o, "options")
    QUEUE.append(o)


def dict_collected_in_a_local_list() -> list:
    rows = []
    o = Order()
    rows.append(o.data)
    o.data["options"] = []
    QUEUE.append(o)
    return rows


def dict_rebound_after_publishing_it() -> None:
    o = Order()
    QUEUE.append(o.data)
    o.data = {"options": []}
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_changed_after_publishing_it() -> None:
    o = Order()
    QUEUE.append(o.data)
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_changed_after_publishing_it_in_a_display() -> None:
    o = Order()
    QUEUE.append({"order": o.data})
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_of_a_part_changed_in_the_round_after_publishing_it(rows: list[int]) -> None:
    checkout = Checkout()
    o = checkout.order
    for row in rows:
        o.data["options"] = [row]
        QUEUE.append(o.data)


def dict_rebound_by_a_helper_after_publishing_it() -> None:
    o = Order()
    QUEUE.append(o.data)
    renew(o)
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_rebound_by_a_helper_before_publishing_it() -> None:
    o = Order()
    renew(o)
    QUEUE.append(o.data)
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_rebound_by_a_helper_between_readers() -> None:
    o = Order()
    QUEUE.append(o.data)
    options_of(o)
    renew(o)
    options_of(o)
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_handed_to_readers_after_publishing_it() -> None:
    o = Order()
    QUEUE.append(o.data)
    options_of(o)
    o.options()
    o.data["options"] = [1]
    QUEUE.append(o)


def dict_rebound_by_a_helper_to_one_it_is_handed(record: dict[str, list[int]]) -> None:
    checkout = Checkout()
    load_published(checkout.order, record)
    QUEUE.append(checkout.order)
"#;

/// A change of an entry a getter hands out of an object the function makes, in any form the
/// function's visit reads as a change of that entry: through a call handing its argument back,
/// as the first argument of a builtin container's method looked up on the class (also of the
/// entry read directly), or by an in-place operator a type test narrows the receiver for. It
/// constructs the object (`fresh-objects = "allow"`) while nothing else holds it, as a helper
/// writing the entry the call names does, whether or not the function reads the entry first.
/// It is reported on an object the function is handed (also under a second name for the
/// getter's result) or one it kept before the change. A helper that makes no object of a class
/// answers for its parameter too (`clear` storing a list display), and stores the dictionary it
/// changes before the change (`clear_published`), as a function storing the dictionary of its new
/// object does, unless it stores it in a list of its own or rebinds the attribute first, itself or
/// by a helper (`renew`) it hands the object after the store, also between helpers only reading it.
/// A helper storing the dictionary, then rebinding the attribute to a dictionary it is handed before
/// changing it (`load_published`), is reported for changing its caller's dictionary, not at its
/// call.
#[test]
fn a_change_the_visit_reads_through_a_getter_of_a_new_object_constructs_it() {
    let p = Project::new("getters_entry_new_object_forms");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"order\"\ntargets = ['pkg.model.Order.data[\"options\"]']\nallowed-writers = [\"pkg.model\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", RECEIVED_GETTERS)
    .write("pkg/store.py", RECEIVED_HELPER)
    .write("pkg/views.py", RECEIVED_USES);
    let v = "pkg/views.py";
    let entry = |line: u64| d(v, line, "MUT201", r#"pkg.model.Order.data["options"]"#);
    // `load_published` changes the dictionary its caller hands it.
    let helper = d(
        "pkg/store.py",
        27,
        "MUT201",
        r#"pkg.model.Order.data["options"]"#,
    );
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![
            helper,
            entry(36),
            entry(40),
            entry(46),
            entry(52),
            entry(66),
            entry(85),
            entry(89),
            entry(101),
            entry(105),
            entry(110),
            entry(134),
            entry(141),
            entry(149),
            entry(165),
            entry(184)
        ]
    );
}

const ENTRY_GETTER_HELPERS: &str = r#"from pkg.model import Order


def grow(model) -> None:
    model.opts.append(1)


def via_helper(o: Order) -> None:
    grow(o)


def grow_direct(model) -> None:
    model.data["options"].append(1)


def via_direct_helper(o: Order) -> None:
    grow_direct(o)


def store(model) -> None:
    model.opts[0] = 1


def via_store_helper(o: Order) -> None:
    store(o)


def grow_copy(model) -> None:
    model.copied.append(1)


def via_copy_helper(o: Order) -> None:
    grow_copy(o)


def grow_kept(model) -> None:
    model.kept.append(1)


def via_cached_helper(o: Order) -> None:
    grow_kept(o)


def grow_swapped(model) -> None:
    model.swapped.append(1)


def via_swapped_helper(o: Order) -> None:
    grow_swapped(o)
"#;

/// A helper that never sees the class changing what a getter returns, when the getter returns
/// an entry of an attribute's container, writes that attribute at the call handing it an
/// instance of the class, as one changing the entry directly does (`model.data["options"]`).
/// Not through a getter returning a copy, a `cached_property`, or one storing an entry before
/// it returns what it read.
#[test]
fn a_helper_changing_an_entry_a_getter_hands_out_writes_the_attribute() {
    let p = Project::new("getters_entry_helpers");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"order\"\ntargets = [\"pkg.model.Order.data\"]\nallowed-writers = [\"pkg.model\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", ENTRY_GETTERS)
    .write("pkg/views.py", ENTRY_GETTER_HELPERS);
    let v = "pkg/views.py";
    let item = |line: u64| d(v, line, "MUT201", "pkg.model.Order.data");
    let diags = diagnostics(&p, &[]);
    assert_eq!(found(&diags), vec![item(9), item(17), item(25)]);
    for d in &diags {
        assert_eq!(d["certainty"], diags[1]["certainty"], "{d:#?}");
        let message = d["message"].as_str().unwrap();
        assert!(message.contains("(through a helper)"), "{message}");
    }
}

const BASES: &str = r#"import requests
from vendor import CacheMixin


class Cached(CacheMixin, requests.Session):
    pass


class Plain(requests.Session):
    pass


async def cached(s: Cached) -> None:
    s.get("x")


async def plain(s: Plain) -> None:
    s.get("x")


class Table(dict):
    pass


def private(t: Table) -> None:
    t._helper()
"#;

/// A method no project class defines comes from the first base outside the project along the
/// MRO that heki takes to define it: a catalogued base's after a base heki knows nothing of,
/// which may define it, is unknown, and a builtin type does not define a private name.
#[test]
fn an_unknown_base_before_a_catalogued_one_leaves_the_method_unknown() {
    let p = Project::new("unknown_base_first");
    p.write("pkg/__init__.py", "").write("pkg/bases.py", BASES);
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![d("pkg/bases.py", 18, "EFF101", "requests.Session.get")]
    );
}

const CLOSURE_MODEL: &str = r#"class Field:
    def __init__(self) -> None:
        self.extras: dict[str, object] = {}
        self.meta: dict[str, list[int]] = {}
        self.other: dict[str, object] = {}


class Other:
    def __init__(self) -> None:
        self.extras: dict[str, object] = {}
"#;

const CLOSURES: &str = r#"from collections.abc import Callable

from pkg.model import Field, Other


def closure_writes_the_alias(field: Field) -> Callable[[], None]:
    extras = field.extras

    def inner() -> None:
        extras["a"] = 1

    return inner


def lambda_writes_the_alias(field: Field) -> Callable[[], object]:
    extras = field.extras
    return lambda: extras.setdefault("b", 2)


def control_local_alias(field: Field) -> None:
    extras = field.extras
    extras["c"] = 3


def comprehension(field: Field, keys: list[str]) -> None:
    extras = field.extras
    [extras.setdefault(k, 1) for k in keys]


def generator(field: Field, keys: list[str]) -> None:
    extras = field.extras
    any(extras.setdefault(k, 1) for k in keys)


def two_levels(field: Field):
    extras = field.extras

    def mid():
        def inner() -> None:
            extras["a"] = 1

        return inner

    return mid


def entry_in_closure(field: Field):
    entry = field.meta["k"]
    return lambda: entry.append(1)


def untyped_alias(target):
    extras = target.extras

    def inner() -> None:
        extras["a"] = 1

    return inner


def rebound_by_nonlocal(field: Field, fresh: dict[str, object]):
    extras = field.extras

    def swap() -> None:
        nonlocal extras
        extras = fresh

    def inner() -> None:
        extras["a"] = 1

    return swap, inner


def another_class(other: Other):
    extras = other.extras
    return lambda: extras.setdefault("b", 2)


def two_attributes(field: Field, flag: bool):
    extras = field.extras
    if flag:
        extras = field.other
    return lambda: extras.setdefault("b", 2)


def read_only(field: Field):
    extras = field.extras
    return lambda: extras.get("b")
"#;

/// A scope nested in a function reads the function's variable through its closure cell, which
/// holds every value the function binds to it: an alias of a guarded attribute (or of an entry
/// of its container) bound in the function is that attribute in a nested function, a lambda, a
/// comprehension, or a generator expression, at any depth. A cell a nested scope rebinds
/// (`nonlocal`) may hold anything, and a cell bound to two attributes holds neither.
#[test]
fn a_nested_scope_writes_the_attribute_an_enclosing_alias_holds() {
    let c = "pkg/closures.py";
    for attribution in ["call-graph", "lexical"] {
        let p = Project::new(&format!(
            "closure_aliases_{}",
            attribution.replace('-', "_")
        ));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Field.extras\", \"Field.meta\"]\nallowed-writers = [\"pkg.store.*\"]\nunresolved = \"report\"\nattribution = \"{attribution}\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", CLOSURE_MODEL)
        .write("pkg/closures.py", CLOSURES);
        let diags = diagnostics(&p, &[]);
        assert!(diags.iter().all(|x| x["path"] == c), "{diags:#?}");
        let mut at: Vec<(u64, String, String)> = diags
            .iter()
            .map(|x| {
                (
                    x["line"].as_u64().unwrap(),
                    x["rule_code"].as_str().unwrap().to_owned(),
                    x["qualname"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        at.sort();
        let lexical = attribution == "lexical";
        let lambda = |f: &str| {
            if lexical {
                f.to_owned()
            } else {
                format!("{f}.<locals>.<lambda>")
            }
        };
        let e =
            |line: u64, code: &str, qualname: &str| (line, code.to_owned(), qualname.to_owned());
        assert_eq!(
            at,
            vec![
                e(10, "MUT201", "closure_writes_the_alias.<locals>.inner"),
                e(17, "MUT201", &lambda("lambda_writes_the_alias")),
                e(22, "MUT201", "control_local_alias"),
                // A comprehension or generator expression with a scope of its own (3.11) hands
                // its writes to the function running it.
                e(27, "MUT201", "comprehension"),
                e(32, "MUT201", "generator"),
                e(40, "MUT201", "two_levels.<locals>.mid.<locals>.inner"),
                e(49, "MUT201", &lambda("entry_in_closure")),
                // An attribute of an object of unknown class.
                e(56, "MUT205", "untyped_alias.<locals>.inner"),
            ],
            "{attribution}: {diags:#?}"
        );
        assert_eq!(
            found(&diags)
                .into_iter()
                .filter(|x| x.1 == 49)
                .map(|x| x.3)
                .collect::<Vec<_>>(),
            ["Field.meta"]
        );
    }
}

const STARRED_MODEL: &str = "\
import time


def fetch() -> None:
    time.sleep(1)


class Base:
    def __init__(self) -> None:
        time.sleep(1)


from pkg.compat import *


def pull() -> None:
    time.sleep(1)


async def call() -> None:
    fetch()
    pull()
    Base()
";

/// A star import after a definition binds the names its module exports again: a call of `fetch`
/// or `Base`, which `pkg.compat` also defines, may run that module's object, so no claim about
/// the definitions is exact. `pull`, defined after the star import, is the definition. A module
/// exporting neither name (`__all__`) leaves every call exact.
#[test]
fn a_star_import_after_a_definition_binds_its_name_again() {
    let certainty = |compat: &str| -> Vec<(u64, String)> {
        let p = Project::new("star_import_after_a_definition");
        p.write("pkg/__init__.py", "")
            .write("pkg/compat.py", compat)
            .write("pkg/model.py", STARRED_MODEL);
        let diags = diagnostics(&p, &["--select", "EFF101"]);
        (diags.iter())
            .map(|d| {
                let certainty = d["certainty"].as_str().unwrap().to_owned();
                (d["line"].as_u64().unwrap(), certainty)
            })
            .collect()
    };
    let rebinding = "def fetch() -> None:\n    return None\n\n\nclass Base:\n    pass\n";
    // Defined after the star import on a branch only: the other path keeps what it binds.
    let p = Project::new("star_import_before_a_definition_on_a_branch");
    p.write("pkg/__init__.py", "")
        .write("pkg/compat.py", rebinding)
        .write(
            "pkg/model.py",
            "import os\nimport time\n\nfrom pkg.compat import *\n\nif os.environ.get(\"SLOW\"):\n\n    def fetch() -> None:\n        time.sleep(1)\n\n\nasync def call() -> None:\n    fetch()\n",
        );
    let diags = diagnostics(&p, &["--select", "EFF101"]);
    assert_eq!(
        found(&diags),
        [d("pkg/model.py", 13, "EFF101", "time.sleep")]
    );
    assert_eq!(diags[0]["certainty"], "heuristic");
    assert_eq!(
        certainty(rebinding),
        [
            (21, "heuristic".to_owned()),
            (22, "exact".to_owned()),
            (23, "heuristic".to_owned()),
        ]
    );
    let exporting_neither = format!("__all__ = [\"other\"]\n\nother = 1\n\n\n{rebinding}");
    assert_eq!(
        certainty(&exporting_neither),
        [
            (21, "exact".to_owned()),
            (22, "exact".to_owned()),
            (23, "exact".to_owned()),
        ]
    );
}
