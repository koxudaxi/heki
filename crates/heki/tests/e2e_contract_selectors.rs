//! Selector tables in the lists of classes of the owner contracts (`universe`,
//! `allowed-protocols`, `forbid-cached-property-on`), end to end through the real binary: the
//! keys of one table must all hold, the entries of a list add up, and `exclude` removes from
//! its own table. Where a key's patterns take in subclasses, the classes a table selects take
//! in theirs too, before `exclude` applies. The reader rejects a table it cannot read at its
//! file and line, and `unmatched-contract-entries` names a table that selects
//! nothing.

mod common;

use common::Project;
use serde_json::Value;

/// `(file, line, the second name the message quotes)` of each report of `select` in `p`.
fn reports(p: &Project, select: &str) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--select", select, "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64, String)> = (diags.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let named = message.split('`').nth(3).unwrap().to_owned();
            let file = d["path"].as_str().unwrap().to_owned();
            (file, d["line"].as_u64().unwrap(), named)
        })
        .collect();
    out.sort();
    out
}

const MODEL: &str = r#"from typing import Protocol


class Base:
    def __init__(self) -> None:
        self.kept = 0
        self.extra = 0


class Child(Base):
    def __init__(self) -> None:
        super().__init__()
        self.own = 0


class Host(Protocol):
    slot: int


class Plain:
    def __init__(self) -> None:
        self.loose = 0
"#;

const OTHER: &str = r#"from pkg.model import Base


class Far(Base):
    def __init__(self) -> None:
        super().__init__()
        self.far = 0
"#;

/// A project whose `write-owners` contract reports the attributes the classes of `universe`
/// declare that no target names.
fn universe_project(name: &str, universe: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Base.kept\"]\nunlisted-attributes = \"inventory\"\nuniverse = {universe}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/other.py", OTHER);
    p
}

/// The attributes the `universe` of [`universe_project`] reports, each as `file:attribute`.
fn declared(p: &Project) -> Vec<String> {
    (reports(p, "MUT201").into_iter())
        .map(|(file, _, named)| format!("{file}:{named}"))
        .collect()
}

#[test]
fn a_universe_table_takes_in_subclasses_as_its_patterns_do() {
    // A pattern takes in subclasses, also those of other modules.
    let p = universe_project("selectors_universe_pattern", r#"["pkg.model.Base"]"#);
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Base.extra",
            "pkg/model.py:pkg.model.Child.own",
            "pkg/other.py:pkg.other.Far.far",
        ]
    );
    // `modules` alone: every class of the module, and their subclasses in another module.
    let p = universe_project(
        "selectors_universe_modules",
        r#"[{ modules = ["pkg.model"] }]"#,
    );
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Base.extra",
            "pkg/model.py:pkg.model.Child.own",
            "pkg/model.py:pkg.model.Host.slot",
            "pkg/model.py:pkg.model.Plain.loose",
            "pkg/other.py:pkg.other.Far.far",
        ]
    );
    // `exclude` applies after the subclasses join: the subclasses of an excluded class stay
    // out, in its module and in another.
    let p = universe_project(
        "selectors_universe_excluded_family",
        r#"[{ modules = ["pkg.*"], exclude = [{ names = ["Base"] }] }]"#,
    );
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Host.slot",
            "pkg/model.py:pkg.model.Plain.loose",
        ]
    );
    // AND: `modules` and `subclasses-of` both hold, the base itself included.
    let p = universe_project(
        "selectors_universe_and",
        r#"[{ modules = ["pkg.*"], subclasses-of = ["pkg.model.Base"], names = ["*Child", "Far"] }]"#,
    );
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Child.own",
            "pkg/other.py:pkg.other.Far.far",
        ]
    );
    // OR of two tables, each with its own `exclude`: one removes a table, the other a pattern,
    // whose subclasses go with it.
    let p = universe_project(
        "selectors_universe_or_exclude",
        r#"[{ modules = ["pkg.model"], exclude = [{ names = ["Plain"] }] }, { modules = ["pkg.other"], exclude = ["pkg.model.Base"] }]"#,
    );
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Base.extra",
            "pkg/model.py:pkg.model.Child.own",
            "pkg/model.py:pkg.model.Host.slot",
            "pkg/other.py:pkg.other.Far.far",
        ]
    );
}

const WRITTEN: &str = r#"from __future__ import annotations

from collections.abc import Iterator
from typing import TypeVar, Union


class Node:
    def __init__(self) -> None:
        self.children: list[Node] = []
        self.data: dict[str, dict[str, str]] = {"options": {}}
        self.checked = False
        self._label = ""
        self.parent: Node | None = None

    @property
    def all_nodes(self) -> Iterator[Node]:
        yield from self.children
        yield self

    @property
    def label(self) -> list[str]:
        return [self._label]

    @label.setter
    def label(self, value: list[str]) -> None:
        self._label = value[0]

    @property
    def options(self) -> dict[str, str]:
        return self.data["options"]

    @property
    def kids(self) -> list[Node]:
        return self.children

    def adopt(self, other: Node) -> None:
        written = self.options
        written["x"] = other.options["x"]

    def through(self) -> None:
        self.options["y"] = "2"

    def grow(self) -> None:
        self.kids.append(Node())

    def check(self) -> bool:
        return self.checked


class Special(Node):
    def check(self) -> bool:
        self.seen = True
        return self.seen


class Other:
    def check(self) -> bool:
        return True


TN = TypeVar("TN", Node, Other)


def of_union(model: Union[Node, Other, None]) -> bool:
    return model is not None and model.check()


def of_constrained(model: TN) -> bool:
    return model.check()


def via_union(node: Node) -> bool:
    return of_union(node)


def via_constrained(node: Node) -> bool:
    return of_constrained(node)


def of_outside(model: Union[Node, str]) -> bool:
    return isinstance(model, Node) and model.check()


def via_outside(node: Node) -> bool:
    return of_outside(node)


def untyped(model) -> None:
    model.added_here = 1


def via_untyped(node: Node) -> None:
    untyped(node)


def grow_kids(model) -> None:
    model.kids.append(Node())


def via_kids(node: Node) -> None:
    grow_kids(node)


def clear_parents(root) -> None:
    for node in root.all_nodes:
        node.parent = None


def detach(node: Node) -> None:
    clear_parents(node)


def relabel(model) -> None:
    model.label = ["x"]


def via_relabel(node: Node) -> None:
    relabel(node)


class Extra(Node):
    def mark(self) -> None:
        self.added = 1
"#;

#[test]
fn an_inventory_charges_a_write_to_the_attribute_it_changes() {
    // A property is no attribute: a change in place of what it returns (`self.data["options"]`)
    // is not a write of `options`, and one it returns as an attribute (`self.children`) is a
    // write of that attribute, which a target names, also through an untyped helper
    // (`via_kids`). The objects a generator property yields are not the property
    // (`detach`). A helper assigning a property with a setter runs the setter: that stays the
    // property's (`via_relabel`). A write on `self` in `Special.check` is `Special.seen` only,
    // also where a caller reaches it through a parameter typed with a union or a constrained
    // type variable and hands it a `Node`; a union with a class outside the project
    // (`of_outside`) leaves the caller to tie the helper's writes, as an untyped helper's write
    // is the caller's class's. The class's own new attributes stay reported.
    let p = Project::new("selectors_inventory_attribution");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Node.children\", \"Node.data\", \"Node.checked\", \"Node.parent\", \"Node.label\", \"Node._label\"]\nallowed-writers = [\"pkg.model.Node.*\", \"pkg.model.Special.*\", \"pkg.model.Extra.*\"]\nunlisted-attributes = \"inventory\"\nuniverse = [{ subclasses-of = [\"pkg.model.Node\"] }]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", WRITTEN);
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Special.seen",
            "pkg/model.py:pkg.model.Node.added_here",
            "pkg/model.py:Node.children",
            "pkg/model.py:Node.label",
            "pkg/model.py:pkg.model.Extra.added",
        ]
    );
}

const HANDED_OUT: &str = r#"from __future__ import annotations


class Node:
    def __init__(self) -> None:
        self.children: list[Node] = []

    @property
    def kids(self) -> list[Node]:
        return self.children


def grow_kids(model) -> None:
    model.kids.append(Node())


def via_kids(node: Node) -> None:
    grow_kids(node)
"#;

const TEST_OVERRIDE: &str = r#"from pkg.model import Node


class FakeNode(Node):
    @property
    def kids(self) -> list[Node]:
        return []
"#;

#[test]
fn a_write_through_a_property_is_named_as_the_attribute_it_is_charged_to() {
    // The report names the attribute the getter hands out (`Node.children`), also under a
    // wildcard target, never the property the code reads (`Node.kids`). A subclass in a test
    // module overriding the property runs only under the test runner: the production write is
    // still charged to `Node.children`.
    let p = Project::new("selectors_property_charged_name");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Node.*\"]\nallowed-writers = [\"pkg.model.Node.*\"]\nunresolved = \"ignore\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", HANDED_OUT)
    .write("tests/__init__.py", "")
    .write("tests/test_model.py", TEST_OVERRIDE);
    assert_eq!(declared(&p), ["pkg/model.py:pkg.model.Node.children"]);
}

#[test]
fn groups_hold_tables_and_expand_inside_modules_and_exclude() {
    let p = universe_project(
        "selectors_groups",
        r#"["@family"]

[tool.heki.groups]
concerns = ["pkg.model"]
outside = [{ names = ["Plain"] }]
family = [{ modules = ["@concerns"], exclude = ["@outside", "pkg.model.Child"] }]
"#,
    );
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Base.extra",
            "pkg/model.py:pkg.model.Host.slot",
            "pkg/other.py:pkg.other.Far.far",
        ]
    );
}

#[test]
fn allowed_protocols_tables_take_in_subprotocols_as_the_key_says() {
    let config = |allowed: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"Concrete._m\"]\nforbidden-readers = [\"pkg.use.*\"]\nallowed-protocols = {allowed}\n"
        )
    };
    let host = r#"from typing import Protocol


class Host(Protocol):
    _m: int


class Other(Protocol):
    _m: int


class SubHost(Host, Protocol):
    _m: int


class Concrete:
    def __init__(self) -> None:
        self._m = 1
"#;
    let use_ = r#"from pkg.host import Host, Other, SubHost


def through_host(h: Host) -> int:
    return h._m


def through_other(o: Other) -> int:
    return o._m


def through_sub(s: SubHost) -> int:
    return s._m
"#;
    let project = |name: &str, allowed: &str| {
        let p = Project::new(name);
        p.write("pyproject.toml", &config(allowed))
            .write("pkg/__init__.py", "")
            .write("pkg/host.py", host)
            .write("pkg/use.py", use_);
        p
    };
    let lines = |p: &Project| -> Vec<u64> {
        (reports(p, "MUT203").into_iter())
            .map(|(_, line, _)| line)
            .collect()
    };
    // `typing.Protocol` is a base outside the project: its project subclasses are selected.
    // The key's patterns take in subprotocols, so `Host` takes in `SubHost`.
    let host_table = r#"[{ subclasses-of = ["typing.Protocol"], names = ["Host"] }]"#;
    let p = project("selectors_protocols_table", host_table);
    assert_eq!(lines(&p), [9]);
    // With `protocol-subclasses = false` the key's patterns name the protocols they match only,
    // and so does a table.
    let named_only = format!("{host_table}\nprotocol-subclasses = false");
    let p = project("selectors_protocols_named_only", &named_only);
    assert_eq!(lines(&p), [9, 13]);
    // Excluding `Host` excludes `SubHost` with it.
    let p = project(
        "selectors_protocols_excluded",
        r#"[{ subclasses-of = ["typing.Protocol"], exclude = [{ names = ["Host"] }] }]"#,
    );
    assert_eq!(lines(&p), [5, 13]);
    let p = project("selectors_protocols_none", "[]");
    assert_eq!(lines(&p), [5, 9, 13]);
}

#[test]
fn one_allowed_protocols_table_is_judged_per_subclass_setting() {
    // Excluding `SubHost` removes something only where `Host` takes in its subprotocols, so of two
    // contracts that share the table and differ in `protocol-subclasses`, one gets the warning.
    let table = r#"[{ names = ["Host"], exclude = [{ names = ["SubHost"] }] }]"#;
    let contract = |name: &str, extra: &str| {
        format!(
            "[[tool.heki.read-owners]]\nname = \"{name}\"\ntargets = [\"Concrete._m\"]\nforbidden-readers = [\"pkg.use.*\"]\nallowed-protocols = {table}\n{extra}"
        )
    };
    let p = Project::new("selectors_protocols_two_settings");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n{}\n{}\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n",
            contract("with", ""),
            contract("without", "protocol-subclasses = false\n"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/host.py",
        "from typing import Protocol\n\n\nclass Host(Protocol):\n    _m: int\n\n\nclass SubHost(Host, Protocol):\n    _m: int\n\n\nclass Concrete:\n    def __init__(self) -> None:\n        self._m = 1\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT203"]);
    let excludes_nothing = (stderr.lines())
        .filter(|l| l.contains("excludes nothing"))
        .count();
    assert_eq!(excludes_nothing, 1, "{stderr}");
}

#[test]
fn forbid_cached_property_on_takes_a_class_decorated_through_an_alias() {
    let p = Project::new("selectors_cached_decorated");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.fields\"]\nforbid-cached-property-on = [{ decorated-with = [\"pkg.reg.register\"] }]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/reg.py", "def register(cls):\n    return cls\n")
    .write(
        "pkg/app.py",
        r#"from functools import cached_property

from pkg.reg import register as r


@r
class Model:
    def __init__(self):
        self.fields = []

    @cached_property
    def size(self):
        return len(self.fields)


class Loose:
    @cached_property
    def size(self):
        return 0
"#,
    );
    assert_eq!(
        reports(&p, "MUT201"),
        [("pkg/app.py".to_owned(), 11, "size".to_owned())]
    );
}

#[test]
fn a_table_the_reader_cannot_read_is_an_error_at_its_line() {
    let cases = [
        (
            r#"[{ modules = ["pkg.*"], foo = ["x"] }]"#,
            "unknown key `foo` in a class table, which takes `modules`, `names`, `subclasses-of`, `decorated-with`, `exclude`",
        ),
        (
            r#"[{ modules = ["pkg.*"], methods = "run" }]"#,
            "a class table does not take `methods`, a key of function tables",
        ),
        (
            "[{}]",
            "an empty class table selects nothing; give it one of `modules`, `names`, `subclasses-of`, `decorated-with`",
        ),
        (
            r#"[{ exclude = ["pkg.model.Base"] }]"#,
            "`exclude` alone selects nothing",
        ),
        (
            r#"[{ modules = "pkg.model" }]"#,
            "`modules` takes a non-empty list of strings",
        ),
        (
            r#"[{ modules = ["pkg.*"], exclude = [] }]"#,
            "`exclude` takes a non-empty list",
        ),
        (
            r#"[{ modules = ["pkg.*"], exclude = [1] }]"#,
            "an `exclude` entry is a class pattern or a table selecting classes",
        ),
        (
            r#"[{ modules = ["@missing"] }]"#,
            "`@missing` names no group",
        ),
        (
            "[1]",
            "expected a class pattern, or a table selecting classes",
        ),
    ];
    for (i, (universe, said)) in cases.iter().enumerate() {
        let p = universe_project(&format!("selectors_error_{i}"), universe);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{universe}: {stdout}{stderr}");
        assert!(stderr.contains("pyproject.toml:8:"), "{universe}: {stderr}");
        assert!(stderr.contains(said), "{universe}: {stderr}");
    }
}

#[test]
fn a_value_that_is_not_text_stays_an_error_when_groups_fold_the_configuration() {
    // Any group turns folding on, which expands `modules` and `exclude` before the table is read.
    let p = universe_project(
        "selectors_error_folded",
        "[{ modules = [\"pkg.*\"], exclude = [1] }]\n\n[tool.heki.groups]\nunrelated = [\"pkg.other\"]",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("an `exclude` entry is a class pattern or a table selecting classes"),
        "{stderr}"
    );
}

#[test]
fn a_group_table_lands_only_where_tables_are_taken() {
    let cases = [
        (
            "[\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ modules = [\"pkg.*\"], exclude = [\"@family\"] }]\n",
            "pyproject.toml:11:",
            "a cycle between groups: `@family` -> `@family`",
        ),
        (
            "[{ modules = [\"@family\"] }]\n\n[tool.heki.groups]\nfamily = [{ names = [\"Base\"] }]\n",
            "pyproject.toml:8:",
            "`modules` names the group `family`, which holds a table",
        ),
        (
            "[\"@family\"]\n\n[tool.heki.groups]\nfamily = [1]\n",
            "pyproject.toml:11:",
            "expected a pattern, or a selector table",
        ),
        (
            "[\"pkg.model.Base\"]\nallowed-writers-decorated-by = [\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ names = [\"Base\"] }]\n",
            "pyproject.toml:12:",
            "`allowed-writers-decorated-by` takes no selector tables, and the group `family` holds one",
        ),
        // Its own keys make it a function table, so its `exclude` tables are read as function
        // tables too.
        (
            "[\"pkg.model.Base\"]\nallowed-writers = [\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ methods = \"bump\", exclude = [{ attributes = \"x\" }] }]\n",
            "pyproject.toml:12:",
            "a function table does not take `attributes`, a key of attribute tables",
        ),
    ];
    for (i, (universe, at, said)) in cases.iter().enumerate() {
        let p = universe_project(&format!("selectors_group_error_{i}"), universe);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{universe}: {stdout}{stderr}");
        assert!(stderr.contains(at), "{universe}: {stderr}");
        assert!(stderr.contains(said), "{universe}: {stderr}");
    }
}

#[test]
fn unmatched_contract_entries_names_a_table_that_selects_nothing() {
    let p = universe_project(
        "selectors_unmatched",
        r#"[
  { modules = ["pkg.model"], names = ["Base", "Child"], subclasses-of = ["typing.Protocol"] },
  { modules = ["pkg.missing"] },
  { modules = ["pkg.model"], decorated-with = ["pkg.reg.register"] },
  { modules = ["pkg.model"], decorated-with = ["pkg.reg.unused"] },
  { modules = ["pkg.model"], decorated-with = ["pkg.reg.missing"] },
  { modules = ["pkg.model"], decorated-with = ["functools.total_ordering"] },
  { modules = ["pkg.model"], exclude = ["pkg.reg.Kept"] },
  { modules = ["pkg.other"], exclude = [{ modules = ["pkg.*"] }] },
  { modules = ["pkg.reg"], decorated-with = ["pkg.reg.register"] },
]

[tool.heki.lint]
unmatched-contract-entries = "warning""#,
    );
    p.write(
        "pkg/reg.py",
        "def register(cls):\n    return cls\n\n\ndef unused(cls):\n    return cls\n\n\n@register\nclass Kept:\n    pass\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT201"]);
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `universe` entry"))
        .map(|l| l.split(") ").nth(1).unwrap())
        .collect();
    assert_eq!(
        warned,
        [
            "selects no class: `modules` names 4 classes, `names = Base, Child` 2 of them, `subclasses-of = typing.Protocol` none of them",
            "selects no class: `modules = pkg.missing` names none",
            "selects no class: no class carries `pkg.reg.register` (it marks 1 class outside `modules`)",
            "selects no class: no class carries `pkg.reg.unused`, it decorates nothing",
            "selects no class: no class carries `pkg.reg.missing`, no decorator resolves to that name",
            "selects no class: no class carries `functools.total_ordering`, it decorates nothing",
            "has an `exclude` entry, `pkg.reg.Kept`, that excludes nothing of this table's selection",
            "selects nothing after `exclude`",
        ],
        "{stderr}"
    );
    assert!(
        stderr.contains(r#"`universe` entry `{ modules = ["pkg.missing"] }` of write-owners `w`"#),
        "{stderr}"
    );
}

const STORE: &str = r#"class Store:
    def __init__(self) -> None:
        self.count = 0

    def bump(self) -> None:
        self.count += 1


class Sub(Store):
    def bump(self) -> None:
        self.count += 2
"#;

const USERS: &str = r#"from pkg.store import Store


def poke(s: Store) -> None:
    s.count = 5


def reset_all(s: Store) -> None:
    s.count = 0
"#;

/// A project whose `write-owners` contract guards `Store.count` with `allowed-writers` set to
/// `writers`, and `rest` after the contract.
fn writers_project(name: &str, writers: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Store.count\"]\nallowed-writers = {writers}\n{rest}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", STORE)
    .write("pkg/users.py", USERS);
    p
}

/// The functions `MUT201` reports a write of `Store.count` in, as `file:line`.
fn writes(p: &Project) -> Vec<String> {
    (reports_lines(p, "MUT201").into_iter())
        .map(|(file, line)| format!("{file}:{line}"))
        .collect()
}

fn reports_lines(p: &Project, select: &str) -> Vec<(String, u64)> {
    let (code, stdout, stderr) = p.check(&["--select", select, "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64)> = (diags.iter())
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

#[test]
fn function_tables_select_by_every_key_and_exclude_within_their_table() {
    let cases = [
        // No allowed writer: every write outside construction.
        (
            r#"[]"#,
            vec![
                "pkg/store.py:6",
                "pkg/store.py:11",
                "pkg/users.py:5",
                "pkg/users.py:9",
            ],
        ),
        // `classes` takes in the subclasses, `methods` the member name.
        (
            r#"[{ classes = "pkg.store.Store", methods = "bump" }]"#,
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        // A class table in `classes` selects the classes it describes, and their subclasses.
        (
            r#"[{ classes = { names = ["Store"] }, methods = "bump" }]"#,
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        // A class table in `classes` takes `subclasses-of` too.
        (
            r#"[{ classes = { subclasses-of = ["pkg.store.Store"] }, methods = "bump" }]"#,
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        // `subclasses-of` selects the methods of the classes deriving from it, itself included.
        (
            r#"[{ subclasses-of = ["pkg.store.Store"], methods = "b*" }]"#,
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        // `modules` and `names` must both hold.
        (
            r#"[{ modules = ["pkg.users"], names = ["reset_*"] }]"#,
            vec!["pkg/store.py:6", "pkg/store.py:11", "pkg/users.py:5"],
        ),
        // `exclude` removes from its own table only.
        (
            r#"[{ modules = ["pkg.*"], exclude = ["pkg.users.poke", { names = ["Sub.*"] }] }]"#,
            vec!["pkg/store.py:11", "pkg/users.py:5"],
        ),
        // The list adds its entries up.
        (
            r#"[{ modules = ["pkg.users"], exclude = ["pkg.users.poke"] }, "pkg.store.Store.bump"]"#,
            vec!["pkg/store.py:11", "pkg/users.py:5"],
        ),
    ];
    for (i, (writers, expected)) in cases.iter().enumerate() {
        let p = writers_project(&format!("selectors_functions_{i}"), writers, "");
        assert_eq!(writes(&p), *expected, "{writers}");
    }
}

/// A function table selects the body of a class as the string naming its module does: the class
/// owns the lines its `class` statement runs, and a table whose keys hold for the class names
/// them, also where nothing else of the module is left (`unmatched-contract-entries`).
#[test]
fn a_function_table_selects_a_class_body_as_the_module_string_does() {
    let cases = [
        (r#""pkg.config""#, vec![3, 7, 10, 14]),
        (r#"{ modules = ["pkg.config"] }"#, vec![3, 7, 10, 14]),
        (
            r#"{ modules = ["pkg.config"], exclude = ["pkg.config.<module>"] }"#,
            vec![7, 10, 14],
        ),
        (r#"{ modules = ["pkg.config"], names = ["Cfg"] }"#, vec![7]),
    ];
    for (i, (callers, expected)) in cases.iter().enumerate() {
        let p = Project::new(&format!("selectors_class_body_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n\n[[tool.heki.call-owners]]\nname = \"base\"\ntargets = [\"pkg.model.Base\"]\nforbidden-callers = [{callers}]\nreferences = \"reads\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", "class Base:\n    pass\n")
        .write(
            "pkg/config.py",
            "from pkg import model\n\nTOP = model.Base\n\n\nclass Cfg:\n    kind = model.Base\n\n    def method(self):\n        return model.Base\n\n\ndef make():\n    return model.Base\n",
        );
        let (_, _, stderr) = p.check(&["--select", "MUT204"]);
        assert!(!stderr.contains("selects no"), "{callers}: {stderr}");
        let lines: Vec<u64> = (reports_lines(&p, "MUT204").into_iter())
            .map(|(file, line)| {
                assert_eq!(file, "pkg/config.py");
                line
            })
            .collect();
        assert_eq!(lines, *expected, "{callers}");
    }
}

/// An invalidator is a function the code calls: a class body is no invalidator (constructing the
/// class announces nothing), so a table of `invalidators` selecting only a class selects nothing.
#[test]
fn an_invalidator_table_selecting_only_a_class_selects_no_function() {
    let cases = [("Reset", true), ("invalidate", false)];
    for (i, (name, unmatched)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("selectors_invalidator_class_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n\n[[tool.heki.invalidation]]\nname = \"i\"\ntargets = [\"pkg.core.Product.price\"]\ninvalidators = [{{ modules = [\"pkg.core\"], names = [\"{name}\"] }}]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write(
            "pkg/core.py",
            "class Product:\n    def __init__(self):\n        self.price = 0\n\n\nclass Reset:\n    done = True\n\n\ndef invalidate():\n    pass\n\n\ndef reprice(p: Product):\n    p.price = 1\n    invalidate()\n",
        );
        let (_, _, stderr) = p.check(&["--select", "MUT208"]);
        assert_eq!(
            stderr.contains("selects no function"),
            unmatched,
            "{name}: {stderr}"
        );
    }
}

/// A class table in `classes` takes `decorated-with` as any class table does: a class carries a
/// decorator by the object it is bound to, here through an alias.
#[test]
fn a_class_table_in_classes_selects_by_decorator() {
    let cases = [
        (r#"["pkg.reg.register"]"#, vec![]),
        (r#"["pkg.reg.other"]"#, vec!["pkg/kept.py:8"]),
    ];
    for (i, (decorators, kept)) in cases.into_iter().enumerate() {
        let writers =
            format!(r#"[{{ classes = {{ decorated-with = {decorators} }}, methods = "bump" }}]"#);
        let p = writers_project(&format!("selectors_functions_decorated_{i}"), &writers, "");
        p.write(
            "pkg/reg.py",
            "def register(cls):\n    return cls\n\n\ndef other(cls):\n    return cls\n",
        )
        .write(
            "pkg/kept.py",
            "from pkg.reg import register as reg\nfrom pkg.store import Store\n\n\n@reg\nclass Kept(Store):\n    def bump(self) -> None:\n        self.count = 7\n",
        );
        let mut expected = kept;
        expected.extend([
            "pkg/store.py:6",
            "pkg/store.py:11",
            "pkg/users.py:5",
            "pkg/users.py:9",
        ]);
        assert_eq!(writes(&p), expected, "{decorators}");
    }
}

/// `subclasses-of` takes a base outside the project: a project class deriving from `abc.ABC`
/// derives from it, in a function table and in a class table in `classes`.
#[test]
fn subclasses_of_takes_a_base_outside_the_project() {
    let cases = [
        r#"[{ subclasses-of = ["abc.ABC"], methods = "bump" }]"#,
        r#"[{ classes = { subclasses-of = ["abc.ABC"] }, methods = "bump" }]"#,
    ];
    for (i, writers) in cases.into_iter().enumerate() {
        let p = writers_project(&format!("selectors_functions_external_{i}"), writers, "");
        p.write(
            "pkg/ext.py",
            "import abc\n\nfrom pkg.store import Store\n\n\nclass Ext(Store, abc.ABC):\n    def bump(self) -> None:\n        self.count = 7\n",
        );
        let expected = [
            "pkg/store.py:6",
            "pkg/store.py:11",
            "pkg/users.py:5",
            "pkg/users.py:9",
        ];
        assert_eq!(writes(&p), expected, "{writers}");
    }
}

/// A group holds function tables, and expands inside the class table of `classes`.
/// A group holds function tables, also one whose own keys a class table takes too while a
/// table of its `exclude`, at any depth, has a key only function tables take.
#[test]
fn groups_hold_function_tables() {
    let cases = [
        (
            r#"["@writers"]"#,
            "writers = [{ classes = \"pkg.store.Store\", methods = \"bump\" }]",
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        (
            r#"[{ classes = { modules = ["@stores"] }, methods = "bump" }]"#,
            "stores = [\"pkg.store\"]",
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        (
            r#"["@writers"]"#,
            "writers = [{ modules = [\"pkg.*\"], exclude = [{ methods = \"bump\" }] }]",
            vec!["pkg/store.py:6", "pkg/store.py:11"],
        ),
        (
            r#"["@writers"]"#,
            "writers = [{ modules = [\"pkg.*\"], exclude = [{ modules = [\"pkg.store\"], exclude = [{ methods = \"bump\" }] }] }]",
            vec![],
        ),
    ];
    for (i, (writers, group, expected)) in cases.into_iter().enumerate() {
        let groups = format!("\n[tool.heki.groups]\n{group}\n");
        let p = writers_project(&format!("selectors_function_groups_{i}"), writers, &groups);
        assert_eq!(writes(&p), expected, "{group}");
    }
}

#[test]
fn a_function_table_the_reader_cannot_read_is_an_error_at_its_line() {
    let cases = [
        (
            r#"[{ modules = ["pkg.*"], attributes = "x" }]"#,
            "a function table does not take `attributes`, a key of attribute tables",
        ),
        (
            r#"[{ modules = ["pkg.*"], decorated-with = ["pkg.reg.op"] }]"#,
            "a function table does not take `decorated-with`",
        ),
        (
            "[{}]",
            "an empty function table selects nothing; give it one of `source`, `where`, `classes`, `modules`, `names`, `subclasses-of`, `methods`",
        ),
        (
            r#"[{ exclude = ["pkg.users.poke"] }]"#,
            "`exclude` alone selects nothing",
        ),
        (
            r#"[{ methods = ["run"] }]"#,
            "`methods` takes a glob of method names",
        ),
        (
            r#"[{ classes = 1 }]"#,
            "`classes` takes a class pattern or a table selecting classes",
        ),
        (
            r#"[{ classes = { methods = "x" } }]"#,
            "a class table does not take `methods`",
        ),
        (
            r#"[{ modules = ["pkg.*"], exclude = [1] }]"#,
            "an `exclude` entry is a function pattern or a table selecting functions",
        ),
        (
            "[1]",
            "expected a function pattern, or a table selecting functions",
        ),
    ];
    for (i, (writers, said)) in cases.iter().enumerate() {
        let p = writers_project(&format!("selectors_function_error_{i}"), writers, "");
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{writers}: {stdout}{stderr}");
        assert!(stderr.contains("pyproject.toml:7:"), "{writers}: {stderr}");
        assert!(stderr.contains(said), "{writers}: {stderr}");
    }
}

#[test]
fn unmatched_contract_entries_names_a_function_table_that_selects_nothing() {
    let p = writers_project(
        "selectors_function_unmatched",
        r#"[
  { modules = ["pkg.missing"] },
  { modules = ["pkg.users"], names = ["missing_*"] },
  { classes = "pkg.store.Store", methods = "drop" },
  { modules = ["pkg.users"], exclude = ["pkg.store.Store.bump"] },
  { modules = ["pkg.users"], exclude = [{ modules = ["pkg.*"] }] },
]"#,
        "\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT201"]);
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `allowed-writers` entry"))
        .map(|l| l.split(") ").nth(1).unwrap())
        .collect();
    assert_eq!(
        warned,
        [
            "selects no function: `modules = pkg.missing` names none",
            "selects no function: `modules` names 3 functions, `names = missing_*` none of them",
            "selects no function: `classes` names 3 functions, `methods = drop` none of them",
            "has an `exclude` entry, `pkg.store.Store.bump`, that excludes nothing of this table's selection",
            "selects nothing after `exclude`",
        ],
        "{stderr}"
    );
}

#[test]
fn unused_allowances_judge_a_function_table_as_a_whole() {
    let rest = "unused-allowances = \"warning\"\n";
    let writers = r#"[
  { classes = "pkg.store.Store", methods = "bump" },
  { modules = ["pkg.users"], names = ["never_*"] },
  { subclasses-of = ["pkg.store.Store"], methods = "never" },
]"#;
    let p = writers_project("selectors_function_unused", writers, rest);
    // A subclass in a module of its own uses the `subclasses-of` table.
    p.write(
        "pkg/far.py",
        "from pkg.store import Store\n\n\nclass Far(Store):\n    def never(self) -> None:\n        self.count = 3\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT201"]);
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("allowed no access"))
        .map(|l| l.split('`').nth(3).unwrap_or(l))
        .collect();
    // A used table is not reported, also when a module no other file loads uses it.
    assert_eq!(
        unused,
        [r#"{ modules = ["pkg.users"], names = ["never_*"] }"#],
        "{stderr}"
    );
}

const FIELD: &str = r#"class Field:
    def __init__(self) -> None:
        self._cache = 0
        self._other = 0
        self.name = ""

    def reset(self) -> None:
        self._cache = 0
"#;

const PARSER: &str = r#"from typing import Protocol

from pkg.model import Field


class FieldHost(Protocol):
    _slot: int


class Helper(Protocol):
    _hidden: int


def parse(f: Field, h: FieldHost, p: Helper) -> int:
    return f._cache + len(f.name) + h._slot + p._hidden
"#;

const WALK: &str = r#"from pkg.model import Field


class Walker:
    def __init__(self) -> None:
        self._seen = 0

    def step(self) -> int:
        return self._seen


def loose(x) -> int:
    return x._cache + len(x.name)


def walk(f: Field) -> int:
    return f._other
"#;

/// A project shaped like a code generator split into concern modules (`pkg.parser`,
/// `pkg.parser._*`) that must not read the private members of the classes outside them, nor
/// those of their own protocols that are not hosts, with the contract `rest` adds.
fn hosts_project(name: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "t"

[tool.heki.groups]
host-concerns = ["pkg.parser", "pkg.parser._*"]
host-private = [
  {{ classes = {{ modules = ["pkg.*"], exclude = [{{ modules = ["@host-concerns"] }}, {{ names = ["*.<locals>.*"] }}] }},
    attributes = "_[!_]*" }},
  {{ classes = {{ modules = ["@host-concerns"], subclasses-of = ["typing.Protocol"], exclude = [{{ names = ["*Host"] }}] }},
    attributes = "_[!_]*" }},
]
{rest}"#
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", FIELD)
    .write("pkg/parser/__init__.py", PARSER)
    .write("pkg/parser/_walk.py", WALK)
    .write("pkg/other.py", "from pkg.model import Field\n\n\ndef peek(f: Field) -> int:\n    return f._cache\n");
    p
}

#[test]
fn attribute_tables_select_the_members_of_the_classes_they_name() {
    let p = hosts_project(
        "selectors_attribute_hosts",
        r#"
[[tool.heki.read-owners]]
name = "host-private-read"
targets = ["@host-private"]
forbidden-readers = [{ modules = ["@host-concerns"] }]
own-receiver = "allow"
allowed-protocols = ["*Host"]
protocol-subclasses = false
unresolved = "report"
attribution = "lexical"
"#,
    );
    // `Field` lies outside the concern modules and `Helper` is a protocol of theirs that is no
    // host: their private members are targets. `FieldHost` is excluded, `Walker` is in a
    // concern module, `name` is public, and `pkg.other` is no forbidden reader.
    assert_eq!(
        reports(&p, "MUT203"),
        [
            (
                "pkg/parser/__init__.py".to_owned(),
                15,
                "pkg.model.Field._cache".to_owned()
            ),
            (
                "pkg/parser/__init__.py".to_owned(),
                15,
                "pkg.parser.Helper._hidden".to_owned()
            ),
            (
                "pkg/parser/_walk.py".to_owned(),
                17,
                "pkg.model.Field._other".to_owned()
            ),
        ]
    );
    // On an object of unknown class only the `attributes` glob can apply.
    assert_eq!(
        reports_lines(&p, "MUT206"),
        [("pkg/parser/_walk.py".to_owned(), 13)]
    );
}

/// A write-owners contract on `Field` with `targets` written as given, in a project with string
/// constants naming members. No group or defaults table: the list alone makes the fold write
/// the configuration out.
fn listed_project(name: &str, targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "field-facts"
targets = {targets}
allowed-writers = ["pkg.model.Field.__init__"]

[tool.heki.lint]
unmatched-contract-entries = "warning"
"#
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", FIELD)
    .write("pkg/keys.py", "OTHER = \"_other\"\n");
    p
}

#[test]
fn a_list_of_attributes_is_one_table_for_each_entry() {
    // Each entry of the list names members as the same table naming it alone, in `targets` and
    // in an `exclude` table, and is judged by itself: a misspelt name and a missing constant are
    // each reported, which a brace glob or one table of several names would hide.
    let listed = listed_project(
        "selectors_attribute_list",
        r#"[{ classes = "pkg.model.Field", attributes = "_[!_]*", exclude = [{ classes = "pkg.model.Field", attributes = ["_other", "_gone"] }] }, { classes = "pkg.model.Field", attributes = ["_cache", "name", "_cahce", { attr = "pkg.keys.OTHER" }, { attr = "pkg.keys.GONE" }] }]"#,
    );
    let written_out = listed_project(
        "selectors_attribute_tables",
        r#"[{ classes = "pkg.model.Field", attributes = "_[!_]*", exclude = [{ classes = "pkg.model.Field", attributes = "_other" }, { classes = "pkg.model.Field", attributes = "_gone" }] }, { classes = "pkg.model.Field", attributes = "_cache" }, { classes = "pkg.model.Field", attributes = "name" }, { classes = "pkg.model.Field", attributes = "_cahce" }, { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.OTHER" } }, { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.GONE" } }]"#,
    );
    let (_, _, stderr) = listed.check(&["--select", "MUT201"]);
    let (_, _, written_stderr) = written_out.check(&["--select", "MUT201"]);
    assert_eq!(stderr, written_stderr);
    assert_eq!(reports(&listed, "MUT201"), reports(&written_out, "MUT201"));
    assert_eq!(
        reports(&listed, "MUT201"),
        [(
            "pkg/model.py".to_owned(),
            8,
            "pkg.model.Field._cache".to_owned()
        )]
    );
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `targets` entry"))
        .collect();
    assert_eq!(warned.len(), 3, "{stderr}");
    for (entry, why) in [
        (
            r#"`{ classes = "pkg.model.Field", attributes = "_cahce" }`"#,
            "`attributes = _cahce` none of their members",
        ),
        (
            r#"`{ classes = "pkg.model.Field", attributes = { attr = "pkg.keys.GONE" } }`"#,
            "`pkg.keys.GONE` is no string constant",
        ),
        (
            r#"`{ classes = "pkg.model.Field", attributes = "_[!_]*", exclude = [{ classes = "pkg.model.Field", attributes = "_other" }, { classes = "pkg.model.Field", attributes = "_gone" }] }`"#,
            "excludes nothing of this table's selection",
        ),
    ] {
        assert!(
            warned.iter().any(|l| l.contains(entry) && l.contains(why)),
            "{entry}: {stderr}"
        );
    }
    // A list holds globs and constants: a row's field names one member, and a list names some.
    for (attributes, line) in [
        (r#"["_cache", { field = "name" }]"#, 6),
        ("[]", 6),
        ("[[\"_cache\"]]", 6),
    ] {
        let targets = format!(r#"[{{ classes = "pkg.model.Field", attributes = {attributes} }}]"#);
        let p = listed_project("selectors_attribute_list_error", &targets);
        let (code, _, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains(&format!("pyproject.toml:{line}:"))
                && stderr.contains("a list of `attributes` holds at least one glob"),
            "{stderr}"
        );
    }
}

#[test]
fn an_attribute_table_excludes_within_itself_and_writes_follow_it() {
    let p = hosts_project(
        "selectors_attribute_writes",
        r#"
[[tool.heki.write-owners]]
name = "field"
targets = [{ classes = "pkg.model.Field", attributes = "_*", exclude = ["pkg.model.Field._cache"] }]
allowed-writers = ["pkg.model.Field.__init__"]
"#,
    );
    p.write(
        "pkg/other.py",
        "from pkg.model import Field\n\n\ndef poke(f: Field) -> None:\n    f._cache = 1\n    f._other = 2\n",
    );
    let (code, stdout, stderr) = p.check(&["--select", "MUT201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(&str, u64)> = (diags.iter())
        .map(|d| (d["path"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    // `Field.reset` writes the excluded `_cache` only, `poke` both.
    assert_eq!(found, [("pkg/other.py", 6)], "{stdout}");
    // The report and its baseline key name the table by its inline form.
    assert_eq!(
        diags[0]["target"].as_str().unwrap(),
        r#"{ classes = "pkg.model.Field", attributes = "_*", exclude = ["pkg.model.Field._cache"] }"#
    );
}

/// An `exclude` entry with a key removes the writes of that entry only: the other entries and
/// the attribute itself stay targets.
#[test]
fn a_keyed_exclusion_leaves_the_other_entries_and_the_attribute() {
    let p = hosts_project(
        "selectors_attribute_keyed_exclusion",
        r#"
[[tool.heki.write-owners]]
name = "field"
targets = [{ classes = "pkg.model.Field", attributes = "_cache", exclude = ['pkg.model.Field._cache["allowed"]'] }]
allowed-writers = ["pkg.model.Field.__init__"]
"#,
    );
    p.write(
        "pkg/other.py",
        "from pkg.model import Field\n\n\ndef poke(f: Field) -> None:\n    f._cache[\"allowed\"] = 1\n    f._cache[\"protected\"] = 2\n    f._cache = {}\n",
    );
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [
            ("pkg/model.py".to_owned(), 8),
            ("pkg/other.py".to_owned(), 6),
            ("pkg/other.py".to_owned(), 7),
        ]
    );
}

/// A table in `exclude` leaves out the writes its own selection names, keys included at every
/// level: its keyed exclusion stays a target of the outer table, and so does what its plain
/// exclusion names.
#[test]
fn a_table_in_exclude_keeps_what_its_own_exclusions_name() {
    let p = hosts_project(
        "selectors_attribute_nested_exclusion",
        r#"
[[tool.heki.write-owners]]
name = "keyed"
targets = [{ classes = "pkg.model.Field", attributes = "_cache", exclude = [
  { classes = "pkg.model.Field", attributes = "_cache", exclude = ['pkg.model.Field._cache["allowed"]'] },
] }]
allowed-writers = ["pkg.model.Field.__init__"]

[[tool.heki.write-owners]]
name = "plain"
targets = [{ classes = "pkg.model.Field", attributes = "_*", exclude = [
  { classes = "pkg.model.Field", attributes = "_*", exclude = ["pkg.model.Field._other"] },
] }]
allowed-writers = ["pkg.model.Field.__init__"]
"#,
    );
    p.write(
        "pkg/other.py",
        "from pkg.model import Field\n\n\ndef poke(f: Field) -> None:\n    f._cache[\"allowed\"] = 1\n    f._cache[\"protected\"] = 2\n    f._cache = {}\n    f._other = 2\n",
    );
    // `keyed` keeps `_cache["allowed"]` only, `plain` keeps `_other` only: `Field.reset` and
    // the other writes of `_cache` are left out of both.
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [
            ("pkg/other.py".to_owned(), 5),
            ("pkg/other.py".to_owned(), 8)
        ]
    );
}

/// A read through a protocol counts the exclusions of the classes implementing it only: an
/// excluded member of a class that does not implement the protocol leaves the read a target.
#[test]
fn a_protocol_read_keeps_exclusions_to_their_classes() {
    let p = Project::new("selectors_attribute_protocol_exclusion");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.read-owners]]
name = "x"
targets = [{ classes = { modules = ["pkg.prot"], exclude = [{ names = ["P"] }] }, attributes = "x", exclude = ["pkg.prot.B.x"] }]
allowed-readers = ["pkg.prot"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/prot.py",
        "from typing import Protocol\n\n\nclass P(Protocol):\n    x: int\n    y: int\n\n\nclass A:\n    def __init__(self) -> None:\n        self.x = 0\n        self.y = 0\n\n\nclass B:\n    def __init__(self) -> None:\n        self.x = 0\n",
    )
    .write(
        "pkg/use.py",
        "from pkg.prot import A, B, P\n\n\ndef read(p: P, a: A, b: B) -> int:\n    return p.x + a.x + b.x\n",
    );
    assert_eq!(
        reports(&p, "MUT203").len(),
        2,
        "{:?}",
        reports(&p, "MUT203")
    );
}

const KEYS: &str = r#"from typing import ClassVar, Final

CACHE_KEY = "_cache"
INIT: Final = "init"
REBOUND = "_cache"
REBOUND = "_other"
SPLIT = f"_{CACHE_KEY}"
MOVED = "_cache"
GONE = "_gone"
PAIR = ("_cache", "_other")


class Keys:
    SLOT: ClassVar[str] = "_slot"
    PLAIN = "_slot"
"#;

const POKES: &str = r#"from pkg.keys import CACHE_KEY, INIT
from pkg.model import Field


def by_dict(f: Field) -> None:
    f.__dict__[CACHE_KEY] = 1


def by_setattr(f: Field) -> None:
    setattr(f, CACHE_KEY, 2)


def by_name(f: Field) -> None:
    f._cache = 3


def by_key(f: Field) -> None:
    f.extras[INIT] = 4
    f.extras["other"] = 5


def by_slot(f: Field) -> None:
    f._slot = 6
    f._other = 7


def loose(x) -> int:
    return x._cache + x._other


def dotted(f: Field) -> None:
    setattr(f, "prefix._cache", 8)


def computed(obj, name: str) -> None:
    setattr(obj, name, 9)
"#;

/// A project whose keys live in `pkg.keys` (re-exported by `pkg.api`) and whose `pkg.pokes`
/// writes the members of `pkg.model.Field` they name, with the contract `rest` adds.
fn constants_project(name: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n{rest}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/keys.py", KEYS)
    .write("pkg/api.py", "from pkg.keys import CACHE_KEY as CACHE_KEY\n")
    .write(
        "pkg/model.py",
        "class Field:\n    def __init__(self) -> None:\n        self._cache = 0\n        self._slot = 0\n        self._other = 0\n        self.extras: dict[str, int] = {}\n",
    )
    .write("pkg/pokes.py", POKES)
    .write("pkg/mover.py", "import pkg.keys\n\n\ndef move() -> None:\n    pkg.keys.MOVED = \"_other\"\n");
    p
}

#[test]
fn an_attribute_table_names_members_and_keys_through_string_constants() {
    let p = constants_project(
        "selectors_constant_keys",
        r#"
[[tool.heki.write-owners]]
name = "field"
targets = [
  { classes = "pkg.model.Field", attributes = { attr = "pkg.api.CACHE_KEY" } },
  { classes = "pkg.model.Field", attributes = "extras", key = { attr = "pkg.keys.INIT" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.Keys.SLOT" } },
]
allowed-writers = ["pkg.model.Field.__init__"]
"#,
    );
    // The re-exported `CACHE_KEY` names `_cache` however a write spells it, the `Final` key
    // `init` one entry of `extras`, and the class-level `ClassVar` `_slot`.
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [
            ("pkg/pokes.py".to_owned(), 6),
            ("pkg/pokes.py".to_owned(), 10),
            ("pkg/pokes.py".to_owned(), 14),
            ("pkg/pokes.py".to_owned(), 18),
            ("pkg/pokes.py".to_owned(), 23),
        ]
    );
    let (_, stdout, _) = p.check(&["--select", "MUT201", "--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        diags[0]["target"].as_str().unwrap(),
        r#"{ classes = "pkg.model.Field", attributes = { attr = "pkg.api.CACHE_KEY" } }"#
    );
}

#[test]
fn a_read_table_named_through_a_constant_reports_reads_of_unknown_class() {
    let p = constants_project(
        "selectors_constant_unresolved",
        r#"
[[tool.heki.read-owners]]
name = "field"
targets = [{ classes = "pkg.model.Field", attributes = { attr = "pkg.keys.CACHE_KEY" } }]
allowed-readers = ["pkg.model"]
unresolved = "report"
"#,
    );
    // `x._cache` may be the target on an object heki cannot type, `x._other` is not.
    assert_eq!(
        reports_lines(&p, "MUT206"),
        [("pkg/pokes.py".to_owned(), 28)]
    );
}

#[test]
fn a_constant_heki_cannot_read_selects_nothing_and_is_named_unmatched() {
    let p = constants_project(
        "selectors_constant_unmatched",
        r#"
[[tool.heki.write-owners]]
name = "field"
targets = [
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.REBOUND" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.SPLIT" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.CACHE_KEYS" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.MOVED" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.nowhere.KEY" } },
  { classes = "pkg.model.Field", attributes = "extras", key = { attr = "pkg.keys.INITS" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.GONE" } },
  { classes = "pkg.model.Field", attributes = { attr = "nowhere.KEY" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.PAIR" } },
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.Keys.PLAIN" } },
]
allowed-writers = ["pkg.model.Field.__init__"]
unresolved = "report"

[tool.heki.lint]
unmatched-contract-entries = "warning"
"#,
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201,MUT205"]);
    // No entry selects a write. A name computed on an object of unknown class (`computed`) may
    // be the `_gone` of a `Field` that `GONE` names, and none of the constants heki cannot read.
    assert!(!stdout.contains("MUT201"), "{stdout}");
    let unresolved: Vec<&str> = (stdout.lines()).filter(|l| l.contains("MUT205")).collect();
    assert_eq!(unresolved.len(), 1, "{stdout}");
    assert!(unresolved[0].contains("pkg.keys.GONE"), "{stdout}");
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `targets` entry"))
        .map(|l| l.split_once(") ").unwrap().1)
        .collect();
    assert_eq!(
        warned,
        [
            "selects nothing: `pkg.keys.REBOUND` is no string constant (bound more than once, or to a value that is no string literal)",
            "selects nothing: `pkg.keys.SPLIT` is no string constant (bound more than once, or to a value that is no string literal)",
            "selects nothing: `pkg.keys.CACHE_KEYS` is no string constant (its module binds no such name); `pkg.keys.CACHE_KEY` exists",
            "selects nothing: `pkg.keys.MOVED` is no string constant (another module may bind it again)",
            "selects nothing: `pkg.nowhere.KEY` is no string constant (no module or class of the analyzed files holds it)",
            "selects nothing: `pkg.keys.INITS` is no string constant (its module binds no such name); `pkg.keys.INIT` exists",
            "selects no attribute: `classes` names 1 class, `attributes = pkg.keys.GONE` (`_gone`) none of their members",
            "selects nothing: `nowhere.KEY` is no string constant (no module or class of the analyzed files holds it)",
            "selects nothing: `pkg.keys.PAIR` is no string constant (bound to a value that is no string literal)",
            "selects nothing: `pkg.keys.Keys.PLAIN` is no string constant (no `ClassVar` or `Final` of its class bound once to a string literal); `pkg.keys.Keys.SLOT` exists",
        ],
        "{stderr}"
    );
}

const FACTS: &str = r#"from dataclasses import dataclass
from typing import dataclass_transform

from pkg.kinds import CACHE, Kind
from pkg.model import Field, Node


@dataclass(frozen=True)
class Fact:
    owner: object
    name: str
    kind: Kind


def make_name() -> str:
    return "_made"


MORE = (Fact(Node, "_more", Kind.FACT),)
FACTS = (
    Fact(Field, "_cache", Kind.FACT),
    Fact(owner=Node, name="_state", kind=Kind.PRESENTATION),
    Fact("pkg.model.Field", "_other", Kind.OTHER),
    Fact(Node, make_name(), Kind.FACT),
    *MORE,
)
PAIRS = (("pkg.model.Field", CACHE), (Node, "_state"))
GLOBBED = (("pkg.model.*", "_cache"),)
BY_NAME = {"_cache": Field, "_state": Node}
GROWN = [("pkg.model.Field", "_cache")]
GROWN.append(("pkg.model.Node", "_state"))
ARGS = (Field, "_cache", Kind.FACT)
KW = {"kind": Kind.FACT}
SPLATS = (Fact(*ARGS), Fact(Field, "_cache", **KW), Fact(Node, "_unused", Kind.FACT))
EXTRA = {"_other": Field}
WITH_EXTRA = {"_cache": Field, **EXTRA}
REPLACED = {"_other": Field, **EXTRA, "_cache": Node, CACHE: Field, "_state": Node}
LATER = [("pkg.model.Field", "_cache")]
MEMBER = "_state"


def add_later() -> None:
    LATER.append(("pkg.model.Node", "_state"))


if make_name():
    BRANCHED = [("pkg.model.Field", "_cache")]
BRANCHED.append(("pkg.model.Node", "_state"))
CLEARED = [("pkg.model.Field", "_cache")]
CLEARED.clear()
POPPED = {"_cache": Field}
CHAINED = ALIAS = [("pkg.model.Field", "_cache")]
REMOVED = [("pkg.model.Field", "_cache")]


def drop_rows() -> None:
    del POPPED["_cache"]
    ALIAS.append(("pkg.model.Node", "_state"))
    rows = REMOVED
    rows.remove(("pkg.model.Field", "_cache"))


LOST = (("pkg.model.Missing", "_gone"), (Field, "_cache"))
STRAY = ((Field, "_cache"), (Node, "_nowhere"))


def model_field(*, alias: str = "") -> object:
    return None


@dataclass_transform(field_specifiers=(model_field,))
def row(cls: type) -> type:
    return cls


@row
class Aliased:
    holder: object = model_field(alias="owner")
    name: str = ""


class Plain:
    def __init__(self, owner: object, name: str) -> None:
        self.owner = owner
        self.name = name


ALIASED = (Aliased(Field, "_cache"), Aliased(owner=Node, name="_state"))
PLAIN = (Plain(Field, "_cache"), Plain(owner=Node, name="_state"))
"#;

const SOURCE_POKES: &str = r#"from pkg.model import Field, Node


def poke_cache(f: Field) -> None:
    f._cache = 1


def poke_state(n: Node) -> None:
    n._state = 2


def poke_other(f: Field) -> None:
    f._other = 3
"#;

/// A project whose table rows live in `pkg.facts` and whose `pkg.pokes` writes the members of
/// `pkg.model.Field` and `pkg.model.Node` they name, with the configuration `rest` adds.
fn sources_project(name: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n{rest}"),
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/kinds.py",
        "import enum\n\n\nclass Kind(enum.Enum):\n    FACT = \"fact\"\n    PRESENTATION = \"presentation\"\n    OTHER = \"other\"\n\n\nCACHE = \"_cache\"\n",
    )
    .write("pkg/model.py", "class Field:\n    pass\n\n\nclass Node:\n    pass\n")
    .write("pkg/facts.py", FACTS)
    .write("pkg/pokes.py", SOURCE_POKES);
    p
}

#[test]
fn a_write_owners_target_takes_its_members_from_the_rows_of_a_source() {
    let contract = |table: &str, rows: &str, fields: &str, entry: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"facts\"\ntargets = [{entry}]\nallowed-writers = [\"pkg.model\"]\n\n[tool.heki.sources.facts]\ntable = \"{table}\"\n{rows}fields = {fields}\n"
        )
    };
    let reads = r#"classes = { field = "owner" }, attributes = { field = "name" }"#;
    let cases = [
        // Calls of the row class, by position and by keyword; `where` keeps the rows of two
        // enum members, named as the members are.
        (
            "calls",
            contract(
                "pkg.facts.FACTS",
                "rows = \"pkg.facts.Fact\"\n",
                r#"["owner", "name", "kind"]"#,
                &format!(
                    r#"{{ source = "facts", where = {{ kind = ["FACT", "PRESENTATION"] }}, {reads} }}"#
                ),
            ),
        ),
        // Tuple displays, by position, a class named by its text or by the class itself, a
        // member by a string constant of another module.
        (
            "tuples",
            contract(
                "pkg.facts.PAIRS",
                "",
                r#"["owner", "name"]"#,
                &format!(r#"{{ source = "facts", {reads} }}"#),
            ),
        ),
        // A field with an alias is named by its alias, by position as by keyword.
        (
            "aliased",
            contract(
                "pkg.facts.ALIASED",
                "rows = \"pkg.facts.Aliased\"\n",
                r#"["owner", "name"]"#,
                &format!(r#"{{ source = "facts", {reads} }}"#),
            ),
        ),
        // A class with its own `__init__`: its parameters.
        (
            "plain",
            contract(
                "pkg.facts.PLAIN",
                "rows = \"pkg.facts.Plain\"\n",
                r#"["owner", "name"]"#,
                &format!(r#"{{ source = "facts", {reads} }}"#),
            ),
        ),
        // The items of a dict display: the key, then the value.
        (
            "dict",
            contract(
                "pkg.facts.BY_NAME",
                "",
                r#"["name", "owner"]"#,
                &format!(r#"{{ source = "facts", {reads} }}"#),
            ),
        ),
        // An item a later item of the same key replaces (`"_cache"` and `CACHE`) is no row, and
        // one before an unpacked mapping may be replaced by it, so `Field._other` is not read.
        (
            "replaced",
            contract(
                "pkg.facts.REPLACED",
                "",
                r#"["name", "owner"]"#,
                &format!(r#"{{ source = "facts", {reads} }}"#),
            ),
        ),
    ];
    for (name, rest) in cases {
        let p = sources_project(&format!("selectors_source_{name}"), &rest);
        assert_eq!(
            reports_lines(&p, "MUT201"),
            [
                ("pkg/pokes.py".to_owned(), 5),
                ("pkg/pokes.py".to_owned(), 9),
            ],
            "{name}"
        );
    }
    // Without `where` the row of `Kind.OTHER` names `Field._other` too, and a class entry
    // holds every row's member.
    let p = sources_project(
        "selectors_source_every_row",
        &contract(
            "pkg.facts.FACTS",
            "rows = \"pkg.facts.Fact\"\n",
            r#"["owner", "name", "kind"]"#,
            r#"{ source = "facts", classes = "pkg.model.Field", attributes = { field = "name" } }"#,
        ),
    );
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [
            ("pkg/pokes.py".to_owned(), 5),
            ("pkg/pokes.py".to_owned(), 13),
        ]
    );
    // A row's class field naming classes by a pattern names the member of each class it matches.
    let p = sources_project(
        "selectors_source_pattern",
        &contract(
            "pkg.facts.GLOBBED",
            "",
            r#"["owner", "name"]"#,
            &format!(r#"{{ source = "facts", {reads} }}"#),
        ),
    );
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [("pkg/pokes.py".to_owned(), 5)]
    );
}

#[test]
fn a_keyed_source_target_takes_its_keys_from_a_field_or_a_constant() {
    let contract = |key: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"slots\"\ntargets = [{{ source = \"slots\", classes = {{ field = \"owner\" }}, attributes = \"extras\", key = {key} }}]\nallowed-writers = [\"pkg.model\"]\n\n[tool.heki.sources.slots]\ntable = \"pkg.slots.SLOTS\"\nfields = [\"key\", \"owner\"]\n"
        )
    };
    // The key of each row, or the one key a constant names for every row's member.
    let cases = [
        ("field", r#"{ field = "key" }"#, vec![5, 9]),
        ("constant", r#"{ attr = "pkg.slots.INIT" }"#, vec![5]),
        // A key constant heki cannot read selects nothing.
        ("missing", r#"{ attr = "pkg.slots.NOWHERE" }"#, vec![]),
    ];
    for (name, key, lines) in cases {
        let p = sources_project(&format!("selectors_source_key_{name}"), &contract(key));
        p.write(
            "pkg/model.py",
            "class Field:\n    pass\n\n\nclass Node:\n    def __init__(self) -> None:\n        self.extras: dict[str, int] = {}\n",
        )
        .write(
            "pkg/slots.py",
            "from pkg.model import Node\n\nINIT = \"init\"\nSLOTS = ((\"init\", Node), (\"later\", Node))\n",
        )
        .write(
            "pkg/keyed.py",
            "from pkg.model import Node\n\n\ndef poke_init(n: Node) -> None:\n    n.extras[\"init\"] = 1\n\n\ndef poke_later(n: Node) -> None:\n    n.extras[\"later\"] = 2\n\n\ndef poke_free(n: Node) -> None:\n    n.extras[\"free\"] = 3\n",
        );
        let expected: Vec<(String, u64)> = (lines.into_iter())
            .map(|l| ("pkg/keyed.py".to_owned(), l))
            .collect();
        assert_eq!(reports_lines(&p, "MUT201"), expected, "{name}");
    }
}

#[test]
fn an_outside_target_after_a_source_keeps_its_own_key() {
    // `pkg.facts.PAIRS` gives two targets: the entry after them keeps its own key.
    let p = sources_project(
        "selectors_source_then_outside",
        r#"
[[tool.heki.write-owners]]
name = "facts"
targets = [{ source = "facts", classes = { field = "owner" }, attributes = { field = "name" } }, 'os.environ["A"]']
allowed-writers = ["pkg.model"]

[tool.heki.sources.facts]
table = "pkg.facts.PAIRS"
fields = ["owner", "name"]
"#,
    );
    p.write(
        "pkg/env.py",
        "import os\n\n\ndef set_a() -> None:\n    os.environ[\"A\"] = \"1\"\n\n\ndef set_b() -> None:\n    os.environ[\"B\"] = \"2\"\n",
    );
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [
            ("pkg/env.py".to_owned(), 5),
            ("pkg/pokes.py".to_owned(), 5),
            ("pkg/pokes.py".to_owned(), 9),
        ]
    );
}

#[test]
fn rows_heki_cannot_read_and_a_where_keeping_none_are_named_unmatched() {
    let p = sources_project(
        "selectors_source_unmatched",
        r#"
[[tool.heki.write-owners]]
name = "facts"
targets = [
  { source = "facts", where = { kind = ["FACT"] }, classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "facts", where = { kind = ["NONE"] }, classes = { field = "owner" }, attributes = "_*" },
  { source = "grown", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "splats", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "with-extra", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "later", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "facts", where = { kind = ["PRESENTATION"] }, classes = { field = "owner" }, attributes = { attr = "pkg.facts.MEMBER" } },
  { source = "facts", classes = { field = "owner" }, attributes = { attr = "pkg.facts.NO_MEMBER" } },
  { source = "branched", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "cleared", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "popped", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "chained", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "removed", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "pairs", classes = "pkg.model.Missing", attributes = { field = "name" } },
  { source = "lost", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "stray", classes = { field = "owner" }, attributes = { field = "name" } },
  { source = "pairs", classes = { field = "owner" }, attributes = { field = "name" }, exclude = ["pkg.model.Field._cache"] },
  { source = "pairs", classes = { field = "owner" }, attributes = { field = "name" }, exclude = ["pkg.model.Field._state"] },
  { source = "pairs", classes = { field = "owner" }, attributes = { field = "name" }, exclude = ["pkg.model.Field._cache", "pkg.model.Node._state"] },
]
allowed-writers = ["pkg.model"]

[tool.heki.sources.facts]
table = "pkg.facts.FACTS"
rows = "pkg.facts.Fact"
fields = ["owner", "name", "kind"]

[tool.heki.sources.grown]
table = "pkg.facts.GROWN"
fields = ["owner", "name"]

[tool.heki.sources.splats]
table = "pkg.facts.SPLATS"
rows = "pkg.facts.Fact"
fields = ["owner", "name"]

[tool.heki.sources.with-extra]
table = "pkg.facts.WITH_EXTRA"
fields = ["name", "owner"]

[tool.heki.sources.later]
table = "pkg.facts.LATER"
fields = ["owner", "name"]

[tool.heki.sources.branched]
table = "pkg.facts.BRANCHED"
fields = ["owner", "name"]

[tool.heki.sources.cleared]
table = "pkg.facts.CLEARED"
fields = ["owner", "name"]

[tool.heki.sources.popped]
table = "pkg.facts.POPPED"
fields = ["name", "owner"]

[tool.heki.sources.chained]
table = "pkg.facts.CHAINED"
fields = ["owner", "name"]

[tool.heki.sources.removed]
table = "pkg.facts.REMOVED"
fields = ["owner", "name"]

[tool.heki.sources.pairs]
table = "pkg.facts.PAIRS"
fields = ["owner", "name"]

[tool.heki.sources.lost]
table = "pkg.facts.LOST"
fields = ["owner", "name"]

[tool.heki.sources.stray]
table = "pkg.facts.STRAY"
fields = ["owner", "name"]

[tool.heki.lint]
unmatched-contract-entries = "warning"
"#,
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    // The readable rows still name `Field._cache` and `Node._state`, the latter through a
    // member named by a constant.
    assert_eq!(stdout.matches("MUT201").count(), 2, "{stdout}");
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `targets` entry"))
        .map(|l| l.split_once(") ").unwrap().1)
        .collect();
    assert_eq!(
        warned,
        [
            "may select less than its rows name: heki cannot read 2 of the 5 rows of `pkg.facts.FACTS` for the fields the entry reads (row 4 and row 5), and does not guess them: a value that is no literal or name, an unpacked argument, a dict item a later key or unpacked mapping may replace, or a row of another shape",
            "selects nothing: heki cannot read 1 of the 5 rows of `pkg.facts.FACTS` for the fields the entry reads (row 5), and does not guess them: a value that is no literal or name, an unpacked argument, a dict item a later key or unpacked mapping may replace, or a row of another shape; `where` keeps none of the rows of `pkg.facts.FACTS` heki reads",
            "selects nothing: the source `grown` reads `pkg.facts.GROWN`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            "may select less than its rows name: heki cannot read 2 of the 3 rows of `pkg.facts.SPLATS` for the fields the entry reads (row 1 and row 2), and does not guess them: a value that is no literal or name, an unpacked argument, a dict item a later key or unpacked mapping may replace, or a row of another shape",
            "selects nothing: heki cannot read 2 of the 2 rows of `pkg.facts.WITH_EXTRA` for the fields the entry reads (row 1 and row 2), and does not guess them: a value that is no literal or name, an unpacked argument, a dict item a later key or unpacked mapping may replace, or a row of another shape",
            "selects nothing: the source `later` reads `pkg.facts.LATER`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            "may select less than its rows name: heki cannot read 1 of the 5 rows of `pkg.facts.FACTS` for the fields the entry reads (row 5), and does not guess them: a value that is no literal or name, an unpacked argument, a dict item a later key or unpacked mapping may replace, or a row of another shape",
            "selects nothing: `pkg.facts.NO_MEMBER` is no string constant (its module binds no such name); `pkg.facts.MEMBER` exists",
            "selects nothing: the source `branched` reads `pkg.facts.BRANCHED`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            // A table is one only if nothing changes its rows: an item removed in the body or in a
            // function, through a local alias, or a row added through another name bound to it.
            "selects nothing: the source `cleared` reads `pkg.facts.CLEARED`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            "selects nothing: the source `popped` reads `pkg.facts.POPPED`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            "selects nothing: the source `chained` reads `pkg.facts.CHAINED`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            "selects nothing: the source `removed` reads `pkg.facts.REMOVED`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)",
            // Readable rows still select a class and a member for each member they name, and
            // each `exclude` entry removes something of one of them (the first `pairs` exclusion
            // removes all of `Field._cache`, which is no warning).
            "selects no class for the rows naming `_cache`: `classes = pkg.model.Missing` names none",
            "selects no class for the rows naming `_gone`: `classes = { field = \"owner\" }` names none",
            "selects no attribute for the rows naming `_nowhere`: `classes` names 1 class, `attributes = { field = \"name\" }` none of their members",
            "has an `exclude` entry, `pkg.model.Field._state`, that excludes nothing of this table's selection",
            "selects nothing after `exclude`",
        ],
        "{stderr}"
    );
}

/// A table another module changes in place (in its body through an import, in a function,
/// through the module object, through an alias, by removing items, by an in-place operator on
/// the imported name in a function that binds the name again, by a change after a replacement
/// on some paths only or by one that may keep the imported object) or binds again, or that its
/// own module hands to a function changing it, is no table heki reads, and
/// `unmatched-contract-entries` names it. So is one another module changes by an in-place
/// operator in its body, or hands to code that may change it (a call by position, keyword or
/// star argument, a call heki cannot resolve, a store into another name, container or
/// attribute, a return, a bound method), as its own module's code does: a function that only
/// reads its parameter counts too, since heki does not follow what a callee does with it. A
/// test module's change runs only under the test runner, and a change of another name, of the
/// replacement a function binds on every path before the change, or of a copy the body binds
/// to the name (in the body, or in a function once the body has bound the copy on every path),
/// and a read by a builtin, leave the table read.
#[test]
fn a_table_another_module_changes_is_no_table_heki_reads() {
    let contract = r#"
[tool.heki.lint]
unmatched-contract-entries = "warning"

[[tool.heki.write-owners]]
name = "rows"
targets = [{ source = "rows", classes = { field = "owner" }, attributes = { field = "name" } }]
allowed-writers = ["pkg.model"]

[tool.heki.sources.rows]
table = "pkg.rows.ROWS"
fields = ["owner", "name"]
"#;
    let unread =
        "selects nothing: the source `rows` reads `pkg.rows.ROWS`, which is no table heki reads";
    let cases = [
        (
            "another_name",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nOTHER = [1]\nOTHER.append(2)\n",
            true,
        ),
        (
            "append_in_the_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "remove_in_a_function",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef drop() -> None:\n    ROWS.remove((\"pkg.model.Field\", \"_cache\"))\n",
            false,
        ),
        (
            "del_through_the_module",
            "pkg/plugins.py",
            "from pkg import rows\n\ndel rows.ROWS[0]\n",
            false,
        ),
        (
            "an_item_replaced_through_an_alias",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef swap() -> None:\n    held = ROWS\n    held[0] = (\"pkg.model.Node\", \"_state\")\n",
            false,
        ),
        (
            "bound_again",
            "pkg/plugins.py",
            "import pkg.rows\n\npkg.rows.ROWS = []\n",
            false,
        ),
        (
            "augmented_in_a_function",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef grow() -> None:\n    global ROWS\n    ROWS += [(\"pkg.model.Node\", \"_state\")]\n",
            false,
        ),
        (
            "replaced_then_appended_in_a_function",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef reset(row: tuple[str, str]) -> None:\n    global ROWS\n    ROWS = []\n    ROWS.append(row)\n",
            true,
        ),
        (
            "replaced_on_one_branch_then_appended",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef reset(row: tuple[str, str], fresh: bool) -> None:\n    global ROWS\n    if fresh:\n        ROWS = []\n    ROWS.append(row)\n",
            false,
        ),
        (
            "kept_or_replaced_then_appended",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef reset(row: tuple[str, str]) -> None:\n    global ROWS\n    ROWS = ROWS or []\n    ROWS.append(row)\n",
            false,
        ),
        (
            "augmented_in_the_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS += [(\"pkg.model.Node\", \"_state\")]\n",
            false,
        ),
        (
            "appended_then_bound_again_in_the_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS.append((\"pkg.model.Node\", \"_state\"))\nROWS = []\n",
            false,
        ),
        (
            "copied_then_appended_in_the_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS = list(ROWS)\nROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            true,
        ),
        (
            "copied_in_the_body_then_handed_on_in_a_function",
            "pkg/plugins.py",
            "from pkg.registry import register\nfrom pkg.rows import ROWS\n\nROWS = list(ROWS)\n\n\ndef setup() -> None:\n    register(ROWS)\n",
            true,
        ),
        (
            "copied_in_the_body_then_appended_in_a_function",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS = list(ROWS)\n\n\ndef add() -> None:\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            true,
        ),
        (
            "copied_in_the_body_on_some_paths_then_handed_on_in_a_function",
            "pkg/plugins.py",
            "import os\n\nfrom pkg.registry import register\nfrom pkg.rows import ROWS\n\nif os.environ.get(\"COPY\"):\n    ROWS = list(ROWS)\n\n\ndef setup() -> None:\n    register(ROWS)\n",
            false,
        ),
        (
            "augmented_in_the_body_then_appended_in_a_function",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nROWS += []\n\n\ndef add() -> None:\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "handed_to_a_function_that_appends",
            "pkg/plugins.py",
            "from pkg.registry import register\nfrom pkg.rows import ROWS\n\nregister(ROWS)\n",
            false,
        ),
        (
            "handed_by_keyword_in_a_function",
            "pkg/plugins.py",
            "from pkg.registry import register\nfrom pkg.rows import ROWS\n\n\ndef setup() -> None:\n    register(rows=ROWS)\n",
            false,
        ),
        (
            "handed_in_a_star_argument",
            "pkg/plugins.py",
            "from pkg.registry import register\nfrom pkg.rows import ROWS\n\nregister(*[ROWS])\n",
            false,
        ),
        (
            "handed_to_a_function_heki_cannot_resolve",
            "pkg/plugins.py",
            "import somelib\nfrom pkg.rows import ROWS\n\nsomelib.register(ROWS)\n",
            false,
        ),
        (
            "handed_to_a_function_that_reads",
            "pkg/plugins.py",
            "from pkg.registry import show\nfrom pkg.rows import ROWS\n\nCOUNT = show(ROWS)\n",
            false,
        ),
        (
            "read_by_a_builtin",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nCOUNT = len(ROWS)\nNAMES = [name for _, name in ROWS]\n",
            true,
        ),
        (
            "handed_through_the_module",
            "pkg/plugins.py",
            "from pkg import rows\nfrom pkg.registry import register\n\n\ndef setup() -> None:\n    register(rows.ROWS)\n",
            false,
        ),
        (
            "stored_into_an_attribute_then_changed",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\nclass Holder:\n    def __init__(self) -> None:\n        self.rows = ROWS\n\n    def add(self) -> None:\n        self.rows.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "stored_into_a_container_then_changed",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nBOX = {\"rows\": ROWS}\nBOX[\"rows\"].append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "aliased_to_a_global_a_function_changes",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nMORE = ROWS\n\n\ndef add() -> None:\n    MORE.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "returned_then_changed",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\ndef rows() -> list[tuple[str, str]]:\n    return ROWS\n\n\nrows().append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "a_bound_method",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\nadd = ROWS.append\nadd((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "a_test_module_hands_it_on",
            "tests/test_register.py",
            "from pkg.registry import register\nfrom pkg.rows import ROWS\n\n\ndef test_register() -> None:\n    register(ROWS)\n",
            true,
        ),
        (
            "handed_to_a_function_of_its_module",
            "pkg/rows.py",
            "ROWS = [(\"pkg.model.Field\", \"_cache\")]\n\n\ndef register(rows: list[tuple[str, str]]) -> None:\n    rows.append((\"pkg.model.Node\", \"_state\"))\n\n\nregister(ROWS)\n",
            false,
        ),
        (
            "a_test_modules_change",
            "tests/test_rows.py",
            "from pkg.rows import ROWS\n\n\ndef test_rows() -> None:\n    ROWS.clear()\n",
            true,
        ),
        (
            "imported_in_a_function_then_appended",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.rows import ROWS\n\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "imported_in_a_function_then_augmented",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.rows import ROWS as rows\n\n    rows += [(\"pkg.model.Node\", \"_state\")]\n",
            false,
        ),
        (
            "imported_in_a_function_then_handed_on",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.registry import register\n    from pkg.rows import ROWS\n\n    register(ROWS)\n",
            false,
        ),
        (
            "imported_in_a_function_then_read",
            "pkg/plugins.py",
            "def count() -> int:\n    from pkg.rows import ROWS\n\n    return len(ROWS)\n",
            true,
        ),
        (
            "imported_in_a_function_then_copied",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.rows import ROWS\n\n    ROWS = list(ROWS)\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            true,
        ),
        (
            "its_module_imported_in_a_function",
            "pkg/plugins.py",
            "def install() -> None:\n    import pkg.rows\n    from pkg.registry import register\n\n    register(pkg.rows.ROWS)\n",
            false,
        ),
        (
            "its_module_imported_by_another_name_in_a_function",
            "pkg/plugins.py",
            "def install() -> None:\n    import pkg.rows as r\n    from pkg.registry import register\n\n    register(r.ROWS)\n",
            false,
        ),
        (
            "its_module_imported_from_the_package_in_a_function",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg import rows\n    from pkg.registry import register\n\n    register(rows.ROWS)\n",
            false,
        ),
        (
            "imported_relatively_in_a_function",
            "pkg/plugins.py",
            "def install() -> None:\n    from .rows import ROWS\n\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "imported_in_a_method",
            "pkg/plugins.py",
            "class Plugin:\n    def install(self) -> None:\n        from pkg.rows import ROWS\n\n        ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "imported_in_a_function_a_nested_function_changes",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.rows import ROWS\n\n    def add() -> None:\n        ROWS.append((\"pkg.model.Node\", \"_state\"))\n\n    add()\n",
            false,
        ),
        (
            "imported_in_a_function_a_comprehension_changes",
            "pkg/plugins.py",
            "def install() -> None:\n    from pkg.rows import ROWS\n\n    [ROWS.append(row) for row in [(\"pkg.model.Node\", \"_state\")]]\n",
            false,
        ),
        (
            "imported_in_a_try_statement",
            "pkg/plugins.py",
            "def install() -> None:\n    try:\n        from pkg.rows import ROWS\n    except ImportError:\n        ROWS = []\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "imported_under_type_checking",
            "pkg/plugins.py",
            "from typing import TYPE_CHECKING\n\n\ndef install() -> None:\n    if TYPE_CHECKING:\n        from pkg.rows import ROWS\n    ROWS = []\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            true,
        ),
        (
            "imported_in_a_class_body",
            "pkg/plugins.py",
            "class Plugin:\n    from pkg.rows import ROWS\n\n\nPlugin.ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "bound_in_a_class_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\nclass Plugin:\n    rows = ROWS\n\n\nPlugin.rows.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "unpacked_into_a_list_in_a_class_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\nclass Plugin:\n    copied = [*ROWS]\n\n\nPlugin.copied.append((\"pkg.model.Node\", \"_state\"))\n",
            true,
        ),
        (
            "read_in_a_class_body",
            "pkg/plugins.py",
            "from pkg.rows import ROWS\n\n\nclass Plugin:\n    count = len(ROWS)\n",
            true,
        ),
        (
            "imported_into_its_own_module_in_a_function",
            "pkg/rows.py",
            "ROWS = [(\"pkg.model.Field\", \"_cache\")]\n\n\ndef install() -> None:\n    from pkg.rows import ROWS\n\n    ROWS.append((\"pkg.model.Node\", \"_state\"))\n",
            false,
        ),
        (
            "imported_into_its_own_module_then_read",
            "pkg/rows.py",
            "ROWS = [(\"pkg.model.Field\", \"_cache\")]\n\n\ndef count() -> int:\n    from pkg.rows import ROWS\n\n    return len(ROWS)\n",
            true,
        ),
    ];
    for (case, file, code, read) in cases {
        let p = sources_project(&format!("selectors_source_elsewhere_{case}"), contract);
        p.write(
            "pkg/rows.py",
            "ROWS = [(\"pkg.model.Field\", \"_cache\")]\n",
        )
        .write(
            "pkg/registry.py",
            "def register(rows: list[tuple[str, str]]) -> None:\n    rows.append((\"pkg.model.Node\", \"_state\"))\n\n\ndef show(rows: list[tuple[str, str]]) -> int:\n    return len(rows)\n",
        )
        .write(file, code);
        let (_, stdout, stderr) = p.check(&[]);
        let out = format!("{stdout}{stderr}");
        assert_eq!(
            out.contains("writes `pkg.model.Field._cache` (by attribute)"),
            read,
            "{case}: {out}"
        );
        assert_eq!(out.contains(unread), !read, "{case}: {out}");
    }
}

/// A `read-owners` target reads the rows of a source as a `write-owners` target does, and a
/// read has no key it could name.
#[test]
fn a_read_owners_target_takes_its_members_from_the_rows_of_a_source() {
    let contract = |key: &str| {
        format!(
            r#"
[[tool.heki.read-owners]]
name = "facts"
targets = [{{ source = "facts", where = {{ kind = ["FACT"] }}, classes = {{ field = "owner" }}, attributes = {{ field = "name" }}{key} }}]
allowed-readers = ["pkg.model"]

[tool.heki.sources.facts]
table = "pkg.facts.FACTS"
rows = "pkg.facts.Fact"
fields = ["owner", "name", "kind"]
"#
        )
    };
    let p = sources_project("selectors_source_read", &contract(""));
    p.write(
        "pkg/peeks.py",
        "from pkg.model import Field, Node\n\n\ndef peek(f: Field, n: Node) -> object:\n    return (f._cache, n._state, f._other)\n",
    );
    let lines: Vec<(String, u64)> = (reports_lines(&p, "MUT203").into_iter())
        .map(|(file, line)| (file.rsplit('/').next().unwrap().to_owned(), line))
        .collect();
    assert_eq!(lines, vec![("peeks.py".to_owned(), 5)]);
    let p = sources_project(
        "selectors_source_read_keyed",
        &contract(r#", key = { field = "name" }"#),
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("invalid read-owners target `{ source = \"facts\""),
        "{stderr}"
    );
}

const SOURCE_STORE: &str = r#"from types import MappingProxyType

from pkg.kinds import Kind


class Store:
    name: str

    def rename(self, name: str) -> None:
        self.name = name

    def reset(self) -> None:
        self.name = ""

    def lookup(self, key: str) -> str:
        return key

    def append(self, value: str) -> None:
        self.name += value


WRITERS = (
    ("pkg.store.Store", "rename", Kind.FACT),
    (Store, "reset", Kind.OTHER),
    (Store, "append", Kind.FACT),
    (Store, "gone", Kind.FACT),
)
EFFECTS = MappingProxyType({"append": "copied"})
QUIET = frozenset({"rename"})
GROWN = {"rename"}
GROWN.add("reset")
COPIED = dict({"rename": 1})
LISTED = frozenset(["rename"])

import types

VIEWED = types.MappingProxyType({"rename": 1})
SHOWN = MappingProxyType(backing := {"rename": 1})
backing.clear()
KEPT = MappingProxyType(kept := {"rename": 1})
"#;

/// [`sources_project`] with `pkg.store`, whose `Store` methods write `name` and whose tables
/// name those methods, and a `write-owners` contract on `Store.name` with `keys`.
fn store_sources_project(name: &str, keys: &str) -> Project {
    let p = sources_project(
        name,
        &format!(
            r#"
[[tool.heki.write-owners]]
name = "store"
targets = ["pkg.store.Store.name"]
{keys}

[tool.heki.sources.writers]
table = "pkg.store.WRITERS"
fields = ["owner", "name", "kind"]

[tool.heki.sources.effects]
table = "pkg.store.EFFECTS"
fields = ["key", "effect"]

[tool.heki.sources.quiet]
table = "pkg.store.QUIET"
fields = ["member"]

[tool.heki.sources.grown]
table = "pkg.store.GROWN"
fields = ["member"]

[tool.heki.sources.copied]
table = "pkg.store.COPIED"
fields = ["key"]

[tool.heki.sources.listed]
table = "pkg.store.LISTED"
fields = ["member"]

[tool.heki.sources.viewed]
table = "pkg.store.VIEWED"
fields = ["key"]

[tool.heki.sources.shown]
table = "pkg.store.SHOWN"
fields = ["key"]

[tool.heki.sources.kept]
table = "pkg.store.KEPT"
fields = ["key"]

[tool.heki.lint]
unmatched-contract-entries = "warning"
"#
        ),
    );
    p.write("pkg/store.py", SOURCE_STORE);
    p
}

/// The `unmatched-contract-entries` warnings of a check, past the entry's name.
fn unmatched_said(stderr: &str) -> Vec<String> {
    (stderr.lines())
        .filter(|l| l.starts_with("warning: `") && !l.contains("will be removed"))
        .map(|l| l.split_once(") ").map_or(l, |(_, said)| said).to_owned())
        .collect()
}

/// An `allowed-writers` table reading a source names, for each row its `where` keeps, the
/// method its `methods = { field }` names of the classes its `classes` names: a row's field
/// (a class by its text or by the class itself, its subclasses included) or a class entry.
#[test]
fn allowed_writers_take_the_methods_the_rows_of_a_source_name() {
    let writes = |name: &str, entry: &str| {
        let p = store_sources_project(name, &format!("allowed-writers = [{entry}]"));
        (reports_lines(&p, "MUT201").into_iter())
            .map(|(_, line)| line)
            .collect::<Vec<u64>>()
    };
    let by_rows = r#"{ source = "writers", where = { kind = ["FACT"] }, classes = { field = "owner" }, methods = { field = "name" } }"#;
    assert_eq!(writes("selectors_source_writers", by_rows), [13]);
    let fixed = r#"{ source = "writers", where = { kind = ["OTHER"] }, classes = "pkg.store.Store", methods = { field = "name" } }"#;
    assert_eq!(writes("selectors_source_writers_fixed", fixed), [10, 19]);
}

/// A source may be the keys of a dict display or the members of a set display, also through
/// `types.MappingProxyType` and `frozenset`: a key or member is a row's first field.
/// `allowed-writers-marked-by` takes such a source, so an `allowed-writers` entry naming a
/// method no row names is reported, and one the rows name is not.
#[test]
fn allowed_writers_marked_by_takes_the_keys_and_members_a_source_reads() {
    let marked = r#"allowed-writers-marked-by = ["pkg.store.Store.reset", { source = "effects", classes = "pkg.store.Store", methods = { field = "key" } }, { source = "quiet", classes = "pkg.store.Store", methods = { field = "member" } }]"#;
    let p = store_sources_project(
        "selectors_source_marked",
        &format!("allowed-writers = [\"Store.append\", \"Store.rename\"]\n{marked}"),
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(
        unmatched_said(&stderr),
        Vec::<String>::new(),
        "{stdout}{stderr}"
    );
    let p = store_sources_project(
        "selectors_source_marked_lookup",
        &format!("allowed-writers = [\"Store.lookup\"]\n{marked}"),
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(
        unmatched_said(&stderr),
        [
            "names no function or method marked by `allowed-writers-marked-by` or `allowed-writers-decorated-by` (its tables read the rows of `effects` and `quiet`) in the analyzed files"
        ],
        "{stdout}{stderr}"
    );
}

/// A set the module changes, a call of another name or around another display, and a mapping
/// proxy of a dict the module changes through another name are no tables heki reads; a row
/// naming a method no class it names has is named too. A mapping proxy called on the module
/// `types` is read, and so is one whose dict has another name that changes nothing.
#[test]
fn a_method_source_heki_cannot_read_is_named_unmatched() {
    let p = store_sources_project(
        "selectors_source_writers_unmatched",
        r#"allowed-writers = [{ source = "grown", methods = { field = "member" } }, { source = "copied", methods = { field = "key" } }, { source = "listed", methods = { field = "member" } }, { source = "shown", methods = { field = "key" } }, { source = "writers", classes = { field = "owner" }, methods = { field = "name" } }, { source = "quiet", classes = "pkg.model.Field", methods = { field = "member" } }, { source = "viewed", classes = "pkg.store.Store", methods = { field = "key" } }, { source = "kept", classes = "pkg.store.Store", methods = { field = "key" } }]"#,
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    let no_table = |name: &str, table: &str| {
        format!(
            "selects nothing: the source `{name}` reads `pkg.store.{table}`, which is no table heki reads (a module-level name bound once to a tuple, list, set, or dict display, or to `frozenset` of a set display or `types.MappingProxyType` of a dict display, that no module changes in place or binds again)"
        )
    };
    assert_eq!(
        unmatched_said(&stderr),
        [
            no_table("grown", "GROWN"),
            no_table("copied", "COPIED"),
            no_table("listed", "LISTED"),
            no_table("shown", "SHOWN"),
            "selects no function for the rows naming `pkg.store.Store.gone`".to_owned(),
            "selects no function: `classes` names none".to_owned(),
        ],
        "{stdout}{stderr}"
    );
    // Each row is matched on its own: a row naming a method its class lacks is named although
    // another row names that method of a class that has it, and a row naming a class whose
    // subclass defines the method is matched. A row whose class is no class pattern is left out
    // of the table reading classes from the rows. Rows naming no classes are matched by the
    // method.
    let p = store_sources_project(
        "selectors_source_writers_pairs",
        r#"allowed-writers = [{ source = "pairs", classes = { field = "owner" }, methods = { field = "name" } }, { source = "pairs", methods = { field = "name" } }]

[tool.heki.sources.pairs]
table = "pkg.archive.PAIRS"
fields = ["owner", "name"]"#,
    );
    p.write(
        "pkg/archive.py",
        "from pkg.store import Store\n\n\nclass Archive:\n    def load(self) -> None:\n        pass\n\n\nclass Shelf(Store):\n    def shelve(self) -> None:\n        pass\n\n\nPAIRS = (\n    (Store, \"rename\"),\n    (Archive, \"rename\"),\n    (\"pkg.archive.Archive\", \"load\"),\n    (Store, \"shelve\"),\n    (Archive, \"gone\"),\n    (\"pkg.archive:\", \"lost\"),\n)\n",
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(
        unmatched_said(&stderr),
        [
            "selects no function for the rows naming `pkg.archive.Archive.gone` and `pkg.archive.Archive.rename`",
            "selects no function for the rows naming `gone` and `lost`",
        ],
        "{stdout}{stderr}"
    );
}

/// A row's class written as a literal dotted name names a class as a contract name does: by its
/// whole name or a dotted suffix of its qualified name, never by a suffix starting inside its
/// module's name, so `store.Store` names no class of `pkg.store` while `pkg.store.Store` and
/// `Store` name `Store`.
#[test]
fn a_row_class_names_a_class_by_its_whole_name_or_its_qualified_name() {
    let p = store_sources_project(
        "selectors_source_rows_anchored",
        r#"allowed-writers = [{ source = "pairs", classes = { field = "owner" }, methods = { field = "name" } }]

[tool.heki.sources.pairs]
table = "pkg.archive.PAIRS"
fields = ["owner", "name"]"#,
    );
    p.write(
        "pkg/archive.py",
        "PAIRS = (\n    (\"pkg.store.Store\", \"rename\"),\n    (\"Store\", \"rename\"),\n    (\"store.Store\", \"rename\"),\n)\n",
    );
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(
        unmatched_said(&stderr),
        ["selects no function for the rows naming `store.Store.rename`"],
        "{stdout}{stderr}"
    );
}

/// A function table reading a source names its methods by a field, and its `exclude` entries
/// read none.
/// `pkg.peek`: `Sub`, a subclass of `Store` whose `append` and `rename` call `touch` and read
/// `name`, and `poke`, which writes `Store.name` and then calls `rename`.
const SOURCE_PEEK: &str = r#"from pkg.store import Store


def touch() -> None:
    pass


def poke(s: Store) -> None:
    s.name = "x"
    s.rename("y")


class Sub(Store):
    def append(self, value: str) -> None:
        touch()
        print(self.name)

    def rename(self, name: str) -> None:
        touch()
        print(self.name)
"#;

/// The reports of `select` in [`store_sources_project`] with `pkg.peek` and `contract` beside
/// the `write-owners` contract.
fn peek_reports(name: &str, contract: &str, select: &str) -> Vec<(String, u64)> {
    let keys = format!("allowed-writers = [\"pkg.store\", \"pkg.peek\"]\n\n{contract}");
    let p = store_sources_project(name, &keys);
    p.write("pkg/peek.py", SOURCE_PEEK);
    reports_lines(&p, select)
}

/// `allowed-readers`, `allowed-callers`, and the `invalidators` and `exempt-writers` of an
/// `invalidation` contract take the methods a source names, as `allowed-writers` does: the
/// key of `EFFECTS` names `append` (`Sub.append` too, a subclass's method) and the member of
/// `QUIET` names `rename`.
#[test]
fn the_other_function_lists_take_the_methods_a_source_names() {
    let effects =
        r#"{ source = "effects", classes = "pkg.store.Store", methods = { field = "key" } }"#;
    let quiet =
        r#"{ source = "quiet", classes = "pkg.store.Store", methods = { field = "member" } }"#;
    let readers = format!(
        "[[tool.heki.read-owners]]\nname = \"reads\"\ntargets = [\"pkg.store.Store.name\"]\nallowed-readers = [{effects}]\n"
    );
    assert_eq!(
        peek_reports("selectors_source_readers", &readers, "MUT203"),
        [("pkg/peek.py".to_owned(), 20)]
    );
    let callers = format!(
        "[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [\"pkg.peek.touch\"]\nallowed-callers = [{effects}]\n"
    );
    assert_eq!(
        peek_reports("selectors_source_callers", &callers, "MUT204"),
        [("pkg/peek.py".to_owned(), 19)]
    );
    let invalidation = format!(
        "[[tool.heki.invalidation]]\nname = \"renamed\"\ntargets = [\"pkg.store.Store.name\"]\ninvalidators = [{quiet}]\nexempt-writers = [{effects}]\n"
    );
    assert_eq!(
        peek_reports("selectors_source_invalidation", &invalidation, "MUT208"),
        [
            ("pkg/store.py".to_owned(), 10),
            ("pkg/store.py".to_owned(), 13)
        ]
    );
}

/// A `call-owners` target may be a table reading a source: each method its rows name is a
/// target, as a `Class.method` entry is. With `unresolved = "report"`, a call of such a name on
/// an object of unknown class is reported. A row naming no method leaves the entry unmatched.
#[test]
fn a_call_owners_target_takes_the_methods_a_source_names() {
    let check = |name: &str, target: &str| {
        let keys = format!(
            "allowed-writers = [\"pkg.store\"]\n\n[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [{target}]\nallowed-callers = [\"pkg.store\"]\nunresolved = \"report\"\n"
        );
        let p = store_sources_project(name, &keys);
        p.write(
            "pkg/use.py",
            "from pkg.store import Store\n\n\ndef use(s: Store) -> None:\n    s.append(\"x\")\n    s.rename(\"y\")\n    s.lookup(\"z\")\n\n\ndef other(x) -> None:\n    x.append(1)\n    x.lookup(2)\n",
        );
        let (_, stdout, stderr) = p.check(&["--select", "MUT204,MUT207"]);
        let lines = |code: &str| {
            (reports_lines(&p, code).into_iter())
                .map(|(file, line)| (file.rsplit('/').next().unwrap().to_owned(), line))
                .collect::<Vec<_>>()
        };
        (
            lines("MUT204"),
            lines("MUT207"),
            unmatched_said(&stderr),
            stdout,
        )
    };
    let effects =
        r#"{ source = "effects", classes = "pkg.store.Store", methods = { field = "key" } }"#;
    let (calls, unresolved, unmatched, out) = check("selectors_source_call_targets", effects);
    assert_eq!(calls, [("use.py".to_owned(), 5)], "{out}");
    assert_eq!(unresolved, [("use.py".to_owned(), 11)], "{out}");
    assert_eq!(unmatched, Vec::<String>::new());
    let rows =
        r#"{ source = "writers", classes = { field = "owner" }, methods = { field = "name" } }"#;
    let (calls, _, unmatched, out) = check("selectors_source_call_targets_gone", rows);
    assert_eq!(
        calls,
        [("use.py".to_owned(), 5), ("use.py".to_owned(), 6)],
        "{out}"
    );
    assert_eq!(unmatched.len(), 1, "{unmatched:#?}");
    assert!(
        unmatched[0].contains("selects no function for the rows naming `pkg.store.Store.gone`"),
        "{unmatched:#?}"
    );
}

/// A `call-owners` target table names the functions it selects and nothing else: a method it
/// selects does not bring the overrides its exclusions or module restriction leave out. A call
/// through a base class is a call of the targets when each method it may run is selected. A
/// call by the method's name on an object of unknown class is reported with
/// `unresolved = "report"`, and the contract roles of `heki inspect` agree with the reports.
#[test]
fn a_call_owners_target_table_names_only_what_it_selects() {
    let check = |name: &str, target: &str| {
        let p = sources_project(
            name,
            &format!(
                "\n[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [{target}]\nallowed-callers = [\"pkg.base\"]\nunresolved = \"report\"\n"
            ),
        );
        p.write(
            "pkg/base.py",
            "class Base:\n    def __init__(self) -> None:\n        pass\n\n    def reset(self) -> None:\n        pass\n\n\nclass Child(Base):\n    def reset(self) -> None:\n        pass\n",
        )
        .write(
            "pkg/other.py",
            "from pkg.base import Base\n\n\nclass Far(Base):\n    def reset(self) -> None:\n        pass\n",
        )
        .write(
            "pkg/use.py",
            "from pkg.base import Base, Child\nfrom pkg.other import Far\n\n\ndef use(b: Base, c: Child, f: Far) -> None:\n    Base().reset()\n    c.reset()\n    f.reset()\n    b.reset()\n    Base.__init__(b)\n\n\ndef other(x) -> None:\n    x.reset()\n",
        );
        let (_, stdout, _) = p.check(&["--select", "MUT204,MUT207"]);
        let lines = |code: &str| {
            (reports_lines(&p, code).into_iter())
                .map(|(_, line)| line)
                .collect::<Vec<_>>()
        };
        let role = |symbol: &str| {
            let (_, out, err) = p.heki(&["inspect", "--heuristic", symbol]);
            assert!(out.contains(symbol), "{out}\n{err}");
            out.contains("call-target")
        };
        let roles = [role("Base.reset"), role("Child.reset"), role("Far.reset")];
        (lines("MUT204"), lines("MUT207"), roles, stdout)
    };
    let excluded =
        r#"{ classes = "pkg.base.Base", methods = "reset", exclude = ["pkg.base.Child.reset"] }"#;
    let (calls, unresolved, roles, out) = check("selectors_call_target_excluded", excluded);
    // `classes` covers the subclasses: `Far.reset` is selected, `Child.reset` excluded, so the
    // call through `Base`, which may run `Child.reset`, is not one of a target.
    assert_eq!(calls, [6, 8], "{out}");
    assert_eq!(unresolved, [14], "{out}");
    assert_eq!(roles, [true, false, true], "{out}");
    let module = r#"{ modules = ["pkg.base"], classes = "*", methods = "reset" }"#;
    let (calls, unresolved, roles, out) = check("selectors_call_target_module", module);
    assert_eq!(calls, [6, 7], "{out}");
    assert_eq!(unresolved, [14], "{out}");
    assert_eq!(roles, [true, true, false], "{out}");
    // Every override selected: the call through the base class runs a target whatever it runs.
    let family = r#"{ classes = "*", methods = "reset" }"#;
    let (calls, _, roles, out) = check("selectors_call_target_family", family);
    assert_eq!(calls, [6, 7, 8, 9], "{out}");
    assert_eq!(roles, [true, true, true], "{out}");
    // A selected initializer is called by name, not by constructing its class.
    let init = r#"{ classes = "pkg.base.Base", methods = "__init__" }"#;
    let (calls, _, _, out) = check("selectors_call_target_init", init);
    assert_eq!(calls, [10], "{out}");
}

#[test]
fn a_method_source_the_reader_cannot_read_is_an_error() {
    let cases = [
        (
            r#"{ source = "writers", classes = "pkg.store.Store", methods = "re*" }"#,
            "a function table reading a source names its methods with `methods = { field = \"NAME\" }`",
        ),
        (
            r#"{ classes = "pkg.store.Store", methods = { field = "name" } }"#,
            "`methods = { field = ... }` reads a row of a source",
        ),
        (
            r#"{ classes = "pkg.store.Store", exclude = [{ source = "writers", methods = { field = "name" } }] }"#,
            "an `exclude` entry takes no `source`",
        ),
        (
            r#"{ source = "gone", methods = { field = "name" } }"#,
            "no `[sources.gone]` defines the source `gone`",
        ),
        (
            r#"{ source = "writers", methods = { field = "nope" } }"#,
            "the source `writers` lists no field `nope` in its `fields`",
        ),
    ];
    for (i, (entry, said)) in cases.into_iter().enumerate() {
        let p = store_sources_project(
            &format!("selectors_source_writers_error_{i}"),
            &format!("allowed-writers = [{entry}]"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{entry}: {stdout}{stderr}");
        assert!(stderr.contains(said), "{entry}: {stderr}");
    }
}

#[test]
fn a_source_the_reader_cannot_read_is_an_error() {
    let source = "\n[tool.heki.sources.facts]\ntable = \"pkg.facts.PAIRS\"\nfields = [\"owner\", \"name\"]\n";
    let reads = r#"classes = { field = "owner" }, attributes = { field = "name" }"#;
    let cases = [
        (
            format!(r#"[{{ source = "gone", {reads} }}]"#),
            source.to_owned(),
            "no `[sources.gone]` defines the source `gone`",
        ),
        (
            format!(r#"[{{ source = "facts", where = {{ kind = ["FACT"] }}, {reads} }}]"#),
            source.to_owned(),
            "the source `facts` lists no field `kind` in its `fields`",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = { field = "name" } }]"#.to_owned(),
            source.to_owned(),
            "`attributes = { field = ... }` reads a row of a source",
        ),
        (
            r#"[{ where = { kind = ["FACT"] }, classes = "pkg.model.Field", attributes = "_x" }]"#.to_owned(),
            source.to_owned(),
            "`where` keeps rows of a source",
        ),
        (
            format!(r#"[{{ source = "facts", where = {{ kind = "FACT" }}, {reads} }}]"#),
            source.to_owned(),
            "`where` keeps rows by fields",
        ),
        (
            format!(r#"[{{ source = "facts", where = 1, {reads} }}]"#),
            source.to_owned(),
            "`where` keeps rows by fields",
        ),
        (
            format!(r#"[{{ source = 1, {reads} }}]"#),
            source.to_owned(),
            "`source` names a table of `[sources]`, a string",
        ),
        (
            r#"[{ source = "facts", classes = { field = "owner", more = 1 }, attributes = "_x" }]"#.to_owned(),
            source.to_owned(),
            "names one field of the source's `fields`",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", exclude = [{ source = "facts", classes = "pkg.model.Field", attributes = "_y" }] }]"#.to_owned(),
            source.to_owned(),
            "an `exclude` entry takes no `source`",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\ntable = \"PAIRS\"\nfields = [\"owner\"]\n".to_owned(),
            "`table` names something of a module as `MODULE.NAME`",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\ntable = \"pkg.facts.PAIRS\"\n".to_owned(),
            "a source lists the fields its rows give with `fields`",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\nfields = [\"owner\"]\n".to_owned(),
            "a source names its table with `table`",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\ntable = \"pkg.facts.PAIRS\"\nfields = [\"owner\", \"owner\"]\n".to_owned(),
            "`fields` lists `owner` twice",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\ntable = \"pkg.facts.PAIRS\"\nfields = [1]\n".to_owned(),
            "`fields` lists the names of fields, strings",
        ),
        (
            format!(r#"[{{ source = "facts", {reads} }}]"#),
            "\n[tool.heki.sources.facts]\ntable = \"pkg.facts.PAIRS\"\nfields = [\"owner\"]\ncolumns = 1\n".to_owned(),
            "unknown key `columns` in a source",
        ),
    ];
    for (i, (targets, sources, said)) in cases.iter().enumerate() {
        let p = sources_project(
            &format!("selectors_source_error_{i}"),
            &format!(
                "\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = {targets}\nallowed-writers = [\"pkg.model\"]\n{sources}"
            ),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{targets}: {stdout}{stderr}");
        assert!(stderr.contains(said), "{targets}: {stderr}");
    }
    // A source table selecting nothing (its member constant heki cannot read) keeps its
    // exclusions, so a read-owners contract still rejects a keyed one.
    let p = sources_project(
        "selectors_source_error_read",
        &format!(
            r#"
[[tool.heki.read-owners]]
name = "r"
targets = [{{ source = "facts", classes = {{ field = "owner" }}, attributes = {{ attr = "pkg.nowhere.KEY" }}, exclude = ['pkg.model.Field._cache["k"]'] }}]
{source}"#
        ),
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(r#"invalid read-owners target `pkg.model.Field._cache["k"]`"#),
        "{stderr}"
    );
}

#[test]
fn an_attribute_table_the_reader_cannot_read_is_an_error() {
    let cases = [
        (
            r#"[{ classes = "pkg.model.Field" }]"#,
            "an attribute table names the classes with `classes` and their members with `attributes`; give it both",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", decorated-with = ["functools.cached_property"] }]"#,
            "an attribute table does not take `decorated-with`, a key of class tables",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", methods = "y" }]"#,
            "an attribute table does not take `methods`, a key of function tables",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = 1 }]"#,
            "`attributes` takes a glob of attribute names",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", key = 1 }]"#,
            "`key` takes the key of an entry, a string",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = { attr = 1 } }]"#,
            "`attributes` takes a glob of attribute names",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = { attr = "KEY" } }]"#,
            "`attr` names a string constant as `MODULE.NAME`",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = { name = "pkg.keys.KEY" } }]"#,
            "`attributes` takes a glob of attribute names",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", key = { attr = "pkg.keys.KEY", more = 1 } }]"#,
            "`key` takes the key of an entry, a string",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", exclude = [1] }]"#,
            "an `exclude` entry is an attribute target or a table selecting attributes",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_cache", key = "k" }]"#,
            "a read target is `Class.attr`",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = { attr = "pkg.nowhere.KEY" }, key = "k" }]"#,
            "a read target is `Class.attr`",
        ),
        // An entry or items target in `exclude` is one too, in a nested table as well.
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_*", exclude = ['pkg.model.Field._cache["k"]'] }]"#,
            r#"invalid read-owners target `pkg.model.Field._cache["k"]`"#,
        ),
        // Also in a table whose member constant heki cannot read, which selects nothing.
        (
            r#"[{ classes = "pkg.model.Field", attributes = { attr = "pkg.nowhere.KEY" }, exclude = ['pkg.model.Field._cache["k"]'] }]"#,
            r#"invalid read-owners target `pkg.model.Field._cache["k"]`"#,
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_*", exclude = [{ classes = "pkg.model.Field", attributes = "_*", exclude = ["pkg.model.Field[*]"] }] }]"#,
            "invalid read-owners target `pkg.model.Field[*]`",
        ),
        (
            "[1]",
            "expected an attribute target, or a table selecting attributes",
        ),
    ];
    for (i, (targets, said)) in cases.iter().enumerate() {
        let p = hosts_project(
            &format!("selectors_attribute_error_{i}"),
            &format!("\n[[tool.heki.read-owners]]\nname = \"r\"\ntargets = {targets}\n"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{targets}: {stdout}{stderr}");
        assert!(stderr.contains(said), "{targets}: {stderr}");
    }
}

#[test]
fn unmatched_contract_entries_names_an_attribute_table_that_selects_nothing() {
    let p = hosts_project(
        "selectors_attribute_unmatched",
        r#"
[[tool.heki.write-owners]]
name = "w"
targets = [
  { classes = "pkg.model.Field", attributes = "_missing_*" },
  { classes = { modules = ["pkg.nowhere"] }, attributes = "_*" },
  { classes = "pkg.nowhere.Gone", attributes = "_*" },
  { classes = "pkg.model.Field", attributes = "_*", exclude = ["pkg.model.Field.name"] },
  { classes = "pkg.model.Field", attributes = "_cache", exclude = ["pkg.model.Field._cache"] },
  { classes = "pkg.model.Field", attributes = "_*", exclude = [{ classes = "pkg.model.Field", attributes = "_gone" }] },
  { classes = "pkg.model.Field", attributes = "_cache", key = "a", exclude = ['pkg.model.Field._cache["b"]'] },
  { classes = "pkg.model.Field", attributes = "_cache", key = "a", exclude = ['pkg.model.Field._cache["a"]'] },
  { classes = "pkg.model.Field", attributes = "_cache", exclude = [{ classes = "pkg.model.Field", attributes = "_cache", exclude = ['pkg.model.Field._cache["kept"]'] }] },
  { classes = "pkg.loose.Loose", attributes = "_missing" },
  { classes = "pkg.model.Field", attributes = "{_cache,_cahce}" },
  { classes = "pkg.model.Field", attributes = "{_cache,_cahce,_cashe}" },
  { classes = "pkg.model.Field", attributes = "{_cache,name}" },
  "@host-private",
]

[tool.heki.lint]
unmatched-contract-entries = "warning"
"#,
    );
    // A class the code gives attributes named at run time may have any member.
    p.write(
        "pkg/loose.py",
        "class Loose:\n    def __init__(self, **kw) -> None:\n        for k, v in kw.items():\n            setattr(self, k, v)\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT201"]);
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `targets` entry"))
        .map(|l| l.split(") ").nth(1).unwrap())
        .collect();
    assert_eq!(
        warned,
        [
            "selects no attribute: `classes` names 1 class, `attributes = _missing_*` none of their members",
            "its `classes` table selects no class: `modules = pkg.nowhere` names none",
            "selects no class: `classes = pkg.nowhere.Gone` names none",
            "has an `exclude` entry, `pkg.model.Field.name`, that excludes nothing of this table's selection",
            "selects nothing after `exclude`",
            r#"has an `exclude` entry, `{ classes = "pkg.model.Field", attributes = "_gone" }`, that excludes nothing of this table's selection"#,
            // An exclusion with another key than the table's removes nothing, one with the
            // same key removes all, and a table in `exclude` leaves in its own keyed exclusion.
            r#"has an `exclude` entry, `pkg.model.Field._cache["b"]`, that excludes nothing of this table's selection"#,
            "selects nothing after `exclude`",
            // Each brace alternative names members by itself: a misspelt one is reported.
            "names no attribute through the `attributes` alternative `_cahce`: no member of the classes it selects is one it names",
            "names no attribute through the `attributes` alternatives `_cahce` and `_cashe`: no member of the classes it selects is one they name",
            r#"its `classes` table has an `exclude` entry, `{ names = ["*.<locals>.*"] }`, that excludes nothing of this table's selection"#,
        ],
        "{stderr}"
    );
}

#[test]
fn a_list_of_attributes_in_an_array_of_tables_guards_every_attribute() {
    // The same targets written inline and as `[[...targets]]` tables report the writes to both
    // attributes of the list.
    let module = "class Field:\n    def __init__(self) -> None:\n        self.x = 0\n        self.y = 0\n\n    def reset(self) -> None:\n        self.x = 1\n        self.y = 1\n";
    let build = |name: &str, targets: &str| {
        let p = Project::new(name);
        p.write(
                "pyproject.toml",
                &format!(
                    "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"field-facts\"\nallowed-writers = [\"pkg.model.Field.__init__\"]\n{targets}\n"
                ),
            )
            .write("pkg/__init__.py", "")
            .write("pkg/model.py", module);
        p
    };
    let inline = build(
        "selectors_attribute_list_inline",
        r#"targets = [{ classes = "pkg.model.Field", attributes = ["x", "y"] }]"#,
    );
    let tables = build(
        "selectors_attribute_list_tables",
        "\n[[tool.heki.write-owners.targets]]\nclasses = \"pkg.model.Field\"\nattributes = [\"x\", \"y\"]",
    );
    let inline_reports = reports(&inline, "MUT201");
    assert_eq!(
        inline_reports
            .iter()
            .map(|r| r.2.as_str())
            .collect::<Vec<_>>(),
        ["pkg.model.Field.x", "pkg.model.Field.y"]
    );
    assert_eq!(reports(&tables, "MUT201"), inline_reports);
}
