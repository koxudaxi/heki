//! Selector tables in the lists of classes of the owner contracts (`allowed-protocols`, and the
//! `classes` of an attribute table), end to end through the real binary: the keys of one table
//! must all hold, the entries of a list add up, and `exclude` removes from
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
    let diags: Vec<Value> = common::of_selected(serde_json::from_str(&stdout).unwrap(), select);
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

/// A project whose `write-owners` contract lists the classes `classes` in `allowed-protocols`, at
/// line 8 of `pyproject.toml`.
fn protocols_project(name: &str, classes: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Base.kept\"]\nallowed-writers = [\"pkg.model\"]\nallowed-protocols = {classes}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/other.py", OTHER);
    p
}

/// Reads of an attribute each class of [`MODEL`] and [`OTHER`] declares.
const PEEK: &str = r#"from pkg.model import Base, Child, Host, Plain
from pkg.other import Far


def peek(base: Base, child: Child, host: Host, plain: Plain, far: Far) -> object:
    return base.extra, child.own, host.slot, plain.loose, far.far
"#;

/// A project whose `read-owners` contract guards, against `pkg.peek`, the attributes the
/// attribute tables `targets` select, and `rest` after the contract.
fn selected_project(name: &str, targets: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.read-owners]]\nname = \"r\"\ntargets = {targets}\nforbidden-readers = [\"pkg.peek\"]\n{rest}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/other.py", OTHER)
    .write("pkg/peek.py", PEEK);
    p
}

/// The attributes the reads of [`PEEK`] in a [`selected_project`] reach.
fn selected(p: &Project) -> Vec<String> {
    (reports(p, "MUT203").into_iter())
        .map(|(_, _, named)| named)
        .collect()
}

/// The attributes the `MUT201` reports of `p` name, each as `file:attribute`.
fn declared(p: &Project) -> Vec<String> {
    (reports(p, "MUT201").into_iter())
        .map(|(file, _, named)| format!("{file}:{named}"))
        .collect()
}

/// An attribute table whose `classes` is a pattern or a class table selects the attributes of
/// the classes it names, and their subclasses.
#[test]
fn a_class_table_takes_in_subclasses_as_its_patterns_do() {
    let table = |classes: &str| format!(r#"{{ classes = {classes}, attributes = "[!_]*" }}"#);
    // A pattern takes in subclasses, also those of other modules.
    let p = selected_project(
        "selectors_classes_pattern",
        &format!("[{}]", table(r#""pkg.model.Base""#)),
        "",
    );
    assert_eq!(
        selected(&p),
        [
            "pkg.model.Base.extra",
            "pkg.model.Child.own",
            "pkg.other.Far.far",
        ]
    );
    // `modules` alone: every class of the module, and their subclasses in another module.
    let p = selected_project(
        "selectors_classes_modules",
        &format!("[{}]", table(r#"{ modules = ["pkg.model"] }"#)),
        "",
    );
    assert_eq!(
        selected(&p),
        [
            "pkg.model.Base.extra",
            "pkg.model.Child.own",
            "pkg.model.Host.slot",
            "pkg.model.Plain.loose",
            "pkg.other.Far.far",
        ]
    );
    // `exclude` applies after the subclasses join: the subclasses of an excluded class stay
    // out, in its module and in another.
    let p = selected_project(
        "selectors_classes_excluded_family",
        &format!(
            "[{}]",
            table(r#"{ modules = ["pkg.*"], exclude = [{ names = ["Base"] }] }"#)
        ),
        "",
    );
    assert_eq!(
        selected(&p),
        ["pkg.model.Host.slot", "pkg.model.Plain.loose"]
    );
    // AND: `modules` and `subclasses-of` both hold, the base itself included.
    let p = selected_project(
        "selectors_classes_and",
        &format!(
            "[{}]",
            table(
                r#"{ modules = ["pkg.*"], subclasses-of = ["pkg.model.Base"], names = ["*Child", "Far"] }"#
            )
        ),
        "",
    );
    assert_eq!(selected(&p), ["pkg.model.Child.own", "pkg.other.Far.far"]);
    // OR of two tables, each with its own `exclude`: one removes a table, the other a pattern,
    // whose subclasses go with it.
    let p = selected_project(
        "selectors_classes_or_exclude",
        &format!(
            "[{}, {}]",
            table(r#"{ modules = ["pkg.model"], exclude = [{ names = ["Plain"] }] }"#),
            table(r#"{ modules = ["pkg.other"], exclude = ["pkg.model.Base"] }"#)
        ),
        "",
    );
    assert_eq!(
        selected(&p),
        [
            "pkg.model.Base.extra",
            "pkg.model.Child.own",
            "pkg.model.Host.slot",
            "pkg.other.Far.far",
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
fn a_wildcard_target_charges_a_write_to_the_attribute_it_changes() {
    // A property is no attribute: a change in place of what it returns (`self.data["options"]`)
    // is not a write of `options` but of `data` inside an item, which only `Node`'s own methods
    // make here, and one it returns as an attribute (`self.children`) is a write of that
    // attribute, which a target names, also through an untyped helper (`via_kids`). The objects
    // a generator property yields are not the property
    // (`detach`). A helper assigning a property with a setter runs the setter: that stays the
    // property's (`via_relabel`). A write on `self` in `Special.check` is `Special.seen` only,
    // also where a caller reaches it through a parameter typed with a union or a constrained
    // type variable and hands it a `Node`; a union with a class outside the project
    // (`of_outside`) leaves the caller to tie the helper's writes, as an untyped helper's write
    // is the caller's class's. The writes of the subclasses' own attributes outside the methods
    // of `Node` are reported too.
    let p = Project::new("selectors_wildcard_attribution");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Node.*\"]\nallowed-writers = [\"pkg.model.Node.*\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", WRITTEN);
    assert_eq!(
        declared(&p),
        [
            "pkg/model.py:pkg.model.Special.seen",
            "pkg/model.py:pkg.model.Node.added_here",
            "pkg/model.py:pkg.model.Node.children",
            "pkg/model.py:pkg.model.Node.label",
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
    let p = selected_project(
        "selectors_groups",
        r#"["@family"]"#,
        r#"
[tool.heki.groups]
concerns = ["pkg.model"]
outside = [{ names = ["Plain"] }]
family = [{ classes = { modules = ["@concerns"], exclude = ["@outside", "pkg.model.Child"] }, attributes = "[!_]*" }]
"#,
    );
    assert_eq!(
        selected(&p),
        [
            "pkg.model.Base.extra",
            "pkg.model.Host.slot",
            "pkg.other.Far.far",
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
    // A table leaving `SubHost` out with `exclude` names `Host` alone.
    let p = project(
        "selectors_protocols_named_only",
        r#"[{ subclasses-of = ["typing.Protocol"], names = ["Host"], exclude = ["pkg.host.SubHost"] }]"#,
    );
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
    for (i, (classes, said)) in cases.iter().enumerate() {
        let p = protocols_project(&format!("selectors_error_{i}"), classes);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{classes}: {stdout}{stderr}");
        assert!(stderr.contains("pyproject.toml:8:"), "{classes}: {stderr}");
        assert!(stderr.contains(said), "{classes}: {stderr}");
    }
}

#[test]
fn a_value_that_is_not_text_stays_an_error_when_groups_fold_the_configuration() {
    // Any group turns folding on, which expands `modules` and `exclude` before the table is read.
    let p = protocols_project(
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
            "[\"pkg.model.Base\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg\"]\nforbid = [\"sleep\"]\nforbid-calls = [\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ names = [\"Base\"] }]\n",
            "pyproject.toml:17:",
            "`forbid-calls` takes no selector tables, and the group `family` holds one",
        ),
        // Its own keys make it a function table, so its `exclude` tables are read as function
        // tables too.
        (
            "[\"pkg.model.Base\"]\n\n[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"Base.kept\"]\nallowed-readers = [\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ methods = \"bump\", exclude = [{ attributes = \"x\" }] }]\n",
            "pyproject.toml:16:",
            "a function table does not take `attributes`, a key of attribute tables",
        ),
    ];
    for (i, (classes, at, said)) in cases.iter().enumerate() {
        let p = protocols_project(&format!("selectors_group_error_{i}"), classes);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{classes}: {stdout}{stderr}");
        assert!(stderr.contains(at), "{classes}: {stderr}");
        assert!(stderr.contains(said), "{classes}: {stderr}");
    }
}

#[test]
fn unmatched_contract_entries_names_a_table_that_selects_nothing() {
    let p = protocols_project(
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
        .filter(|l| l.starts_with("warning: `allowed-protocols` entry"))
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
        stderr.contains(
            r#"`allowed-protocols` entry `{ modules = ["pkg.missing"] }` of write-owners `w`"#
        ),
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
    let diags: Vec<Value> = common::of_selected(serde_json::from_str(&stdout).unwrap(), select);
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
        // `subclasses-of` selects the methods of the classes deriving from it, itself included,
        // and `methods` the member name.
        (
            r#"[{ subclasses-of = ["pkg.store.Store"], methods = "bump" }]"#,
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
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

/// A write of `Store.count` by a test function, as each test file holds it.
const TEST_WRITE: &str =
    "from pkg.store import Store\n\n\ndef test_poke(s: Store) -> None:\n    s.count = 7\n";

/// `<tests>` names the code of the test modules wherever they are: a top-level `tests` package, a
/// package's own `tests/`, `test_*.py` and `*_test.py` beside the code, a `conftest.py`, and a
/// file the pytest settings name. A module pattern (`tests.*`) names the top-level package only.
/// `<tests>` is an entry of `forbidden-*` and of a table's `exclude` too.
#[test]
fn tests_names_the_code_of_the_test_modules() {
    let tests = [
        "conftest.py:5",
        "pkg/check_store.py:5",
        "pkg/store_test.py:5",
        "pkg/test_inline.py:5",
        "pkg/tests/test_pkg.py:5",
        "tests/test_top.py:5",
    ];
    let production = [
        "pkg/store.py:6",
        "pkg/store.py:11",
        "pkg/users.py:5",
        "pkg/users.py:9",
    ];
    let pytest = "\n[tool.pytest.ini_options]\npython_files = [\"test_*.py\", \"*_test.py\", \"check_*.py\"]\n";
    let cases = [
        (r#"["<tests>"]"#, "", production.to_vec()),
        (
            r#"["tests.*"]"#,
            "",
            production.iter().chain(&tests[..5]).copied().collect(),
        ),
        (r#"[]"#, "forbidden-writers = [\"<tests>\"]", tests.to_vec()),
        (
            r#"[{ modules = ["pkg.*"], exclude = ["<tests>"] }]"#,
            "",
            tests.to_vec(),
        ),
    ];
    for (i, (writers, rest, expected)) in cases.into_iter().enumerate() {
        let p = writers_project(
            &format!("selectors_tests_{i}"),
            writers,
            &format!("{rest}{pytest}"),
        );
        p.write("pkg/tests/__init__.py", "");
        p.write("tests/__init__.py", "");
        for file in tests {
            p.write(file.split(':').next().unwrap(), TEST_WRITE);
        }
        let mut found = writes(&p);
        found.sort();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(found, expected, "{writers} {rest}");
    }
}

/// `<tests>` in the `targets` of `call-owners` names the functions of the test modules.
#[test]
fn tests_names_the_call_targets_of_the_test_modules() {
    let p = Project::new("selectors_tests_targets");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"test-helpers\"\ntargets = [\"<tests>\"]\nallowed-callers = [\"<tests>\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/use.py",
        "from tests.test_store import make\n\n\ndef use():\n    return make()\n",
    )
    .write("tests/__init__.py", "")
    .write(
        "tests/test_store.py",
        "def make():\n    return 1\n\n\ndef test_make():\n    assert make()\n",
    );
    assert_eq!(reports_lines(&p, "MUT204"), [("pkg/use.py".to_owned(), 5)]);
}

/// `<tests>` where the analyzed files hold no test module names nothing.
#[test]
fn tests_with_no_test_module_is_an_unmatched_entry() {
    let p = writers_project(
        "selectors_tests_unmatched",
        r#"["<tests>"]"#,
        "\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n",
    );
    let (_, _, stderr) = p.check(&["--select", "MUT201"]);
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: `allowed-writers` entry `<tests>`"))
        .map(|l| l.split(") ").nth(1).unwrap())
        .collect();
    assert_eq!(
        warned,
        ["selects no function: `<tests>` names none"],
        "{stderr}"
    );
}

/// The configuration writes `<tests>` back as written, also in a table's `exclude`, beside a
/// table it writes inline (`--generate-prompt` shows the contracts as TOML).
#[test]
fn tests_is_written_back_as_written() {
    let p = writers_project(
        "selectors_tests_written",
        r#"["<tests>", { modules = ["pkg.*"], exclude = ["<tests>"] }]"#,
        "",
    );
    let (code, out, err) = p.heki(&["check", "--generate-prompt"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(
        out.contains(
            "allowed-writers = [\"<tests>\", { exclude = [\"<tests>\"], modules = [\"pkg.*\"] }]\n"
        ),
        "{out}"
    );
}

/// A function table selects the body of a class as the string naming its module does: the class
/// owns the lines its `class` statement runs. A table whose keys hold for the class names them,
/// also where nothing else of the module is left (`unmatched-contract-entries`), and in a list of
/// code it names the class's methods too, as the class's name does.
#[test]
fn a_function_table_selects_a_class_body_as_the_module_string_does() {
    let cases = [
        (r#""pkg.config""#, vec![3, 7, 10, 14]),
        (r#"{ modules = ["pkg.config"] }"#, vec![3, 7, 10, 14]),
        (
            r#"{ modules = ["pkg.config"], exclude = ["pkg.config.<module>"] }"#,
            vec![7, 10, 14],
        ),
        (
            r#"{ modules = ["pkg.config"], names = ["Cfg"] }"#,
            vec![7, 10],
        ),
    ];
    for (i, (callers, expected)) in cases.iter().enumerate() {
        let p = Project::new(&format!("selectors_class_body_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n\n[[tool.heki.call-owners]]\nname = \"base\"\ntargets = [\"pkg.model.Base\"]\nforbidden-callers = [{callers}]\nreferences = \"all\"\n"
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

/// `subclasses-of` takes a base outside the project: a project class deriving from `abc.ABC`
/// derives from it.
#[test]
fn subclasses_of_takes_a_base_outside_the_project() {
    let cases = [r#"[{ subclasses-of = ["abc.ABC"], methods = "bump" }]"#];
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
const PAUSE: &str = r#"import time


class Pause:
    def wait(self) -> None:
        time.sleep(1)
"#;

const PAGE: &str = r#"import time

from pkg.pause import Pause


class Nap(Pause):
    def wait(self) -> None:
        def inner() -> None:
            time.sleep(2)

        inner()


def show(nap: Nap, pause: Pause) -> None:
    pause.wait()
    nap.wait()
"#;

/// A function table in `allow-calls` names a method and its overrides in the project
/// subclasses of a class, as listing each override does, so a subclass written later is allowed
/// with no change of the configuration, also called on the subclass. A group may hold the table.
#[test]
fn allow_calls_takes_function_tables() {
    let table = r#"{ subclasses-of = ["pkg.pause.Pause"], methods = "wait" }"#;
    let cases = [
        // `pause.wait()` runs through `Pause`, which the entry names; `nap.wait()` runs the
        // override of `Nap`, which it does not.
        (
            r#"["Pause.wait"]"#.to_owned(),
            "",
            vec![("pkg/page.py".to_owned(), 16)],
        ),
        (r#"["Pause.wait", "Nap.wait"]"#.to_owned(), "", vec![]),
        (format!("[{table}]"), "", vec![]),
        (r#"["@waits"]"#.to_owned(), table, vec![]),
    ];
    for (i, (callees, group, expected)) in cases.into_iter().enumerate() {
        let groups = if group.is_empty() {
            String::new()
        } else {
            format!("\n[tool.heki.groups]\nwaits = [{group}]\n")
        };
        let p = Project::new(&format!("selectors_allow_calls_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"show\"\nscopes = [\"pkg.page.show\"]\nforbid = [\"sleep\"]\nallow-calls = {callees}\n{groups}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/pause.py", PAUSE)
        .write("pkg/page.py", PAGE);
        let lines: Vec<(String, u64)> = (reports(&p, "EFF201").into_iter())
            .map(|(file, line, _)| (file, line))
            .collect();
        assert_eq!(lines, expected, "{callees}");
    }
}

const PORTS: &str = r#"import abc
from typing import Protocol


class Repo(Protocol):
    def load(self) -> int: ...


class Clock(abc.ABC):
    @abc.abstractmethod
    def now(self) -> float: ...
"#;

const ADAPTERS: &str = r#"import time

from pkg.ports import Clock


class SleepyRepo:
    def load(self) -> int:
        time.sleep(1)
        return 1


class SleepyClock(Clock):
    def now(self) -> float:
        time.sleep(1)
        return 0.0
"#;

const CORE: &str = r#"from pkg.adapters import SleepyRepo
from pkg.ports import Clock, Repo


def by_param(repo: Repo) -> int:
    return repo.load()


class Service:
    def __init__(self, clock: Clock) -> None:
        self.clock = clock

    def by_field(self) -> float:
        return self.clock.now()


def by_items(clocks: list[Clock]) -> None:
    for clock in clocks:
        clock.now()


def by_adapter() -> int:
    return SleepyRepo().load()
"#;

/// An `allow-calls` entry naming a method of a protocol, or of a base class its subclasses
/// override, allows a call through a value typed with it, whatever implementation runs: through
/// a parameter, an attribute of `self`, and the item of a loop. A call of an adapter itself is
/// judged by the adapter's method. The entries are used, and a call the entry allows is no
/// `forbid-calls` violation of the port method either.
#[test]
fn allow_calls_naming_a_port_method_allows_the_calls_through_the_port() {
    let ports = r#"["pkg.ports.Repo.load", "pkg.ports.Clock.now"]"#;
    let sleep = "forbid = [\"sleep\"]";
    let calls = "forbid-calls = [\"pkg.ports.Clock.now\"]";
    let cases = [
        (sleep, "[]", vec![6, 14, 19, 23]),
        (sleep, ports, vec![23]),
        (sleep, r#"["pkg.ports.Clock.now"]"#, vec![6, 23]),
        (calls, "[]", vec![14, 19]),
        (calls, r#"["pkg.ports.Clock.now"]"#, vec![]),
    ];
    for (i, (forbid, callees, expected)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("selectors_allow_calls_ports_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [\"pkg.core\"]\n{forbid}\nunused-allowances = \"warning\"\nallow-calls = {callees}\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/ports.py", PORTS)
        .write("pkg/adapters.py", ADAPTERS)
        .write("pkg/core.py", CORE);
        let lines: Vec<u64> = (reports(&p, "EFF201").into_iter())
            .map(|(file, line, _)| {
                assert_eq!(file, "pkg/core.py");
                line
            })
            .collect();
        assert_eq!(lines, expected, "{forbid} {callees}");
        let (_, _, stderr) = p.check(&["--select", "EFF201"]);
        assert!(
            !stderr.contains("allowed no access"),
            "{forbid} {callees}: {stderr}"
        );
    }
}

const ALIASED: &str = r#"import time
from typing import Protocol


class Store(Protocol):
    def read(self) -> bytes: ...

    def refresh(self) -> bytes: ...


class LiveStore:
    def read(self) -> bytes:
        return b"live"

    refresh = read


class RemoteStore:
    def read(self) -> bytes:
        return b"cached"

    def refresh(self) -> bytes:
        time.sleep(1)
        return b"live"


def work(store: Store) -> bytes:
    return store.refresh()
"#;

/// The call through the protocol is of the member it names, `refresh`, even where an
/// implementation holds another method under that name (`refresh = read`): an entry naming
/// `Store.read` allows nothing there, and one naming `Store.refresh` allows the call.
#[test]
fn allow_calls_through_a_protocol_names_the_called_member() {
    for (i, (callees, expected, unused)) in [
        ("pkg.mod.Store.read", vec![28], true),
        ("pkg.mod.Store.refresh", vec![], false),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("selectors_allow_calls_aliased_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [\"pkg.mod.work\"]\nforbid = [\"sleep\"]\nunused-allowances = \"warning\"\nallow-calls = [\"{callees}\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/mod.py", ALIASED);
        let lines: Vec<u64> = (reports(&p, "EFF201").into_iter())
            .map(|(_, line, _)| line)
            .collect();
        assert_eq!(lines, expected, "{callees}");
        let (_, _, stderr) = p.check(&["--select", "EFF201"]);
        assert_eq!(
            stderr.contains("allowed no access"),
            unused,
            "{callees}: {stderr}"
        );
    }
}

const CALLABLE_PROPERTY: &str = r#"import time
from typing import Protocol


class Reader:
    def __call__(self) -> bytes:
        time.sleep(1)
        return b"data"


class Store(Protocol):
    @property
    def read(self) -> Reader: ...


class Live:
    def __init__(self) -> None:
        self.read = Reader()


def work(store: Store) -> bytes:
    return store.read()
"#;

/// Calling what a protocol's property gives calls the value's `__call__`, not a method of the
/// protocol: an entry naming the property allows nothing there, `forbid-calls` naming it is no
/// violation, and `allowed-protocols` does not allow the call of `Reader.__call__`.
#[test]
fn a_call_of_a_protocol_property_value_is_not_through_the_protocol() {
    let p = Project::new("selectors_allow_calls_property");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "core"
scopes = ["pkg.mod.work"]
forbid = ["sleep"]
allow-calls = ["pkg.mod.Store.read"]

[[tool.heki.effect-boundaries]]
name = "access"
scopes = ["pkg.mod.work"]
forbid-calls = ["pkg.mod.Store.read"]

[[tool.heki.call-owners]]
targets = ["pkg.mod.Reader.__call__"]
allowed-protocols = ["pkg.mod.Store"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/mod.py", CALLABLE_PROPERTY);
    let line = |(_, line, named): (String, u64, String)| (line, named);
    let effects: Vec<_> = reports(&p, "EFF201").into_iter().map(line).collect();
    assert_eq!(effects, [(22, "time.sleep".to_owned())]);
    let calls: Vec<_> = reports(&p, "MUT204").into_iter().map(line).collect();
    assert_eq!(calls, [(22, "pkg.mod.Reader.__call__".to_owned())]);
}

const ITEMS: &str = r#"import time


class Item:
    pass


class Slow:
    def __init__(self) -> None:
        time.sleep(1)


def run() -> None:
    Item()
    Slow()


class Other:
    pass
"#;

/// A function table in `allow-calls` that selects a class allows constructing it, as the string
/// naming the class does: a construction `forbid-calls` names, and one whose `__init__` has a
/// forbidden effect. The table that allows a construction is no unused allowance, one selecting a
/// class nothing constructs is. The table written for a removed `module:*` of `allow-calls`
/// allows the classes of the module.
#[test]
fn allow_calls_tables_allow_constructing_the_classes_they_select() {
    let cases = [
        (r#"[]"#, vec![14, 15], false),
        (r#"["pkg.item.Item", "pkg.item.Slow"]"#, vec![], false),
        (
            r#"[{ modules = ["pkg.item"], names = ["Item", "Slow"] }]"#,
            vec![],
            false,
        ),
        (
            r#"[{ modules = ["pkg.item"], names = ["Item"] }]"#,
            vec![15],
            false,
        ),
        (
            r#"[{ modules = ["pkg.item"], exclude = ["pkg.item.<module>"] }]"#,
            vec![],
            false,
        ),
        (
            r#"[{ modules = ["pkg.item"], names = ["Other"] }]"#,
            vec![14, 15],
            true,
        ),
    ];
    for (i, (callees, expected, unused)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("selectors_allow_calls_classes_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = [\"pkg.item.run\"]\nforbid = [\"sleep\"]\nforbid-calls = [\"pkg.item.Item\"]\nunused-allowances = \"warning\"\nallow-calls = {callees}\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/item.py", ITEMS);
        let lines: Vec<u64> = (reports(&p, "EFF201").into_iter())
            .map(|(file, line, _)| {
                assert_eq!(file, "pkg/item.py");
                line
            })
            .collect();
        assert_eq!(lines, expected, "{callees}");
        let (_, _, stderr) = p.check(&["--select", "EFF201"]);
        assert_eq!(
            stderr.contains("allowed no access"),
            unused,
            "{callees}: {stderr}"
        );
    }
}

/// `subclasses-of` names the methods of a class and of its subclasses, also of a protocol outside
/// the project, where a function table took `classes`, which is now an error naming it.
#[test]
fn subclasses_of_names_the_methods_of_a_class_and_its_subclasses() {
    let models = "from typing import Protocol\n\n\nclass Order:\n    def __init__(self) -> None:\n        self.status = \"new\"\n\n\nclass Base:\n    def run(self, order: Order) -> None:\n        order.status = \"base\"\n\n\nclass Child(Base):\n    def run(self, order: Order) -> None:\n        order.status = \"child\"\n\n\nclass Other:\n    def run(self, order: Order) -> None:\n        order.status = \"other\"\n\n\nclass Hook(Protocol):\n    def run(self, order: Order) -> None: ...\n\n\nclass HookImpl(Hook):\n    def run(self, order: Order) -> None:\n        order.status = \"impl\"\n";
    let project = |name: &str, writers: &str| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.models.Order.status\"]\nallowed-writers = {writers}\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", models);
        p
    };
    let cases = [
        ("[]", vec![11, 16, 21, 30]),
        (
            r#"[{ subclasses-of = ["pkg.models.Base"], methods = "run" }]"#,
            vec![21, 30],
        ),
        (
            r#"[{ subclasses-of = ["typing.Protocol"], methods = "run" }]"#,
            vec![11, 16, 21],
        ),
    ];
    for (i, (writers, expected)) in cases.into_iter().enumerate() {
        let p = project(&format!("selectors_subclasses_of_family_{i}"), writers);
        let lines: Vec<u64> = (reports_lines(&p, "MUT201").into_iter())
            .map(|(_, line)| line)
            .collect();
        assert_eq!(lines, expected, "{writers}");
    }
    let p = project(
        "selectors_subclasses_of_family_classes",
        r#"[{ classes = "pkg.models.Base", methods = "run" }]"#,
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("error: pyproject.toml:7:20: invalid `allowed-writers` in [[tool.heki.write-owners]]: `classes` is removed from function tables: name the classes by their full dotted name in `subclasses-of`"),
        "{stderr}"
    );
}

const READERS: &str = r#"from typing import Protocol as TP

from typing_extensions import Protocol


class ExtReader(Protocol):
    _limit: int

    def _legacy(self) -> int: ...


class StdReader(TP):
    _limit: int

    def _legacy(self) -> int: ...
"#;

const READS: &str = r#"from pkg.core import ExtReader, StdReader


def ext(r: ExtReader) -> int:
    return r._legacy()


def std(r: StdReader) -> int:
    return r._legacy()


def ext_read(r: ExtReader) -> int:
    return r._limit


def std_read(r: StdReader) -> int:
    return r._limit


class Impl:
    _limit = 3

    def _legacy(self) -> int:
        return 1


def run() -> None:
    ext(Impl())
    std(Impl())
    ext_read(Impl())
    std_read(Impl())
"#;

/// A group of a function table that several contracts name selects for each as its list reads
/// it: the code nested in the class it names where the list is one of code (`allowed-callers`),
/// and the class alone in the `targets` of `call-owners`, also after a contract read it the
/// other way.
#[test]
fn a_function_table_several_contracts_name_selects_for_each_as_its_list_reads_it() {
    let p = Project::new("selectors_shared_table");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.groups]\njobs = [{ modules = [\"pkg.jobs\"], names = [\"Runner\"] }]\n\n[[tool.heki.call-owners]]\nname = \"save\"\ntargets = [\"pkg.store.save\"]\nallowed-callers = [\"@jobs\"]\n\n[[tool.heki.call-owners]]\nname = \"build\"\ntargets = [\"@jobs\"]\nforbidden-callers = [\"pkg.use\"]\n\n[[tool.heki.call-owners]]\nname = \"load\"\ntargets = [\"pkg.store.load\"]\nallowed-callers = [\"@jobs\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "def save() -> None:\n    pass\n\n\ndef load() -> None:\n    pass\n",
    )
    .write(
        "pkg/jobs.py",
        "from pkg.store import load, save\n\n\nclass Runner:\n    def run(self) -> None:\n        save()\n        load()\n\n\ndef helper() -> None:\n    save()\n",
    )
    .write(
        "pkg/use.py",
        "from pkg.jobs import Runner\nfrom pkg.store import load, save\n\n\ndef use(r: Runner) -> None:\n    Runner()\n    r.run()\n    save()\n    load()\n",
    );
    let at = |path: &str, line: u64| (path.to_owned(), line);
    assert_eq!(
        reports_lines(&p, "MUT204"),
        [
            at("pkg/jobs.py", 11),
            at("pkg/use.py", 6),
            at("pkg/use.py", 8),
            at("pkg/use.py", 9),
        ]
    );
}

/// `subclasses-of` naming `typing.Protocol` or `typing_extensions.Protocol`, also through a
/// module re-exporting it, or both, selects the protocols based on either, in a function table
/// and in the class table of an attribute table: both make a class a protocol.
#[test]
fn subclasses_of_a_protocol_base_selects_the_protocols_of_both_modules() {
    for (i, base) in [
        "typing.Protocol",
        "typing_extensions.Protocol",
        "pkg.compat.Protocol",
        "typing.Protocol\", \"typing_extensions.Protocol",
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("selectors_protocol_bases_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [{{ subclasses-of = [\"{base}\"], methods = \"_[!_]*\" }}]\nforbidden-callers = [\"pkg.use\"]\n\n[[tool.heki.read-owners]]\nname = \"reads\"\ntargets = [{{ classes = {{ subclasses-of = [\"{base}\"] }}, attributes = \"_[!_]*\" }}]\nforbidden-readers = [\"pkg.use\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/compat.py", "from typing_extensions import Protocol\n")
        .write("pkg/core.py", READERS)
        .write("pkg/use.py", READS);
        let lines: Vec<u64> = (reports_lines(&p, "MUT203,MUT204").into_iter())
            .map(|(file, line)| {
                assert_eq!(file, "pkg/use.py");
                line
            })
            .collect();
        assert_eq!(lines, [5, 9, 13, 17], "{base}");
    }
}

const REGISTRY: &str = r#"def register(cls):
    return cls


def registered(name):
    def mark(cls):
        return cls

    return mark
"#;

const ORDER: &str = r#"class Order:
    def __init__(self) -> None:
        self.status = "new"
"#;

/// The classes of a registry: one a decorator marks, one it does not, an undecorated subclass
/// of the marked one, a marked class nested in another, one marked through an alias of the
/// decorator, one marked by a decorator a call returns, and a function the same decorator
/// marks. Each writes `Order.status` once.
const JOBS: &str = r#"from pkg.order import Order
from pkg.registry import register, registered
from pkg.registry import register as reg


@register
class Nightly:
    def run(self, order: Order) -> None:
        order.status = "nightly"


class Manual:
    def run(self, order: Order) -> None:
        order.status = "manual"


class Later(Nightly):
    def run(self, order: Order) -> None:
        order.status = "later"


class Outer:
    @register
    class Inner:
        def run(self, order: Order) -> None:
            order.status = "inner"

    def run(self, order: Order) -> None:
        order.status = "outer"


@reg
class Aliased:
    def run(self, order: Order) -> None:
        order.status = "aliased"


@registered("weekly")
class Weekly:
    def run(self, order: Order) -> None:
        order.status = "weekly"


@register
def handle(order: Order) -> None:
    order.status = "handled"
"#;

/// A project whose `write-owners` contract guards `Order.status` with the allowed writers
/// `writers` (and `__init__`), for the classes of [`JOBS`], with `rest` after the contract.
fn jobs_project(name: &str, writers: &str, rest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"status\"\ntargets = [\"pkg.order.Order.status\"]\nallowed-writers = [\"pkg.order.Order.__init__\", {writers}]\n{rest}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/registry.py", REGISTRY)
    .write("pkg/order.py", ORDER)
    .write("pkg/jobs.py", JOBS);
    p
}

/// Of two files that define one module, the class decorators are those of the file that runs: the
/// implementation beside its stub, the package beside a module of its name.
#[test]
fn a_class_decorator_counts_in_the_file_that_runs() {
    let plain = "class Job:\n    def __init__(self) -> None:\n        self.status = \"\"\n";
    let marked = &*format!("from registry import mark\n\n\n@mark\n{plain}");
    for (name, runs, beside) in [
        ("selector_decorator_in_a_stub", "job.py", "job.pyi"),
        ("selector_decorator_shadowed", "job/__init__.py", "job.py"),
    ] {
        let p = Project::new(name);
        p.write("registry.py", "def mark(c):\n    return c\n")
            .write(
                "use.py",
                "from job import Job\n\n\ndef start(job: Job) -> None:\n    job.status = \"on\"\n",
            )
            .write(
                "heki.toml",
                "[[write-owners]]\nname = \"status\"\nallowed-writers = []\ntargets = [{ classes = \
                 { decorated-with = [\"registry.mark\"] }, attributes = \"status\" }]\n",
            );
        for (text, other, reports) in [(marked, plain, 1), (plain, marked, 0)] {
            p.write(runs, text).write(beside, other);
            let lines = reports_lines(&p, "MUT201");
            assert_eq!(lines.len(), reports, "{runs}: {lines:?}");
        }
    }
}

/// `decorated-with` in a function table selects the functions a decorator marks and the
/// methods of the classes it marks, each by the object the decorator is bound to: an alias of
/// it and a call returning it count, a marked nested class counts, a subclass of a marked class
/// does not, as the decorator ran on the marked class only. `subclasses-of` names the
/// subclasses. The removed `classes` table names the key in its error.
#[test]
fn decorated_with_selects_what_a_decorator_marks() {
    let lines = |p: &Project| -> Vec<u64> {
        (reports_lines(p, "MUT201").into_iter())
            .map(|(file, line)| {
                assert_eq!(file, "pkg/jobs.py");
                line
            })
            .collect()
    };
    let cases = [
        (
            r#""pkg.order.Order.__init__""#,
            vec![9, 14, 19, 26, 29, 35, 41, 46],
        ),
        (
            r#"{ decorated-with = ["pkg.registry.register"], methods = "run" }"#,
            vec![14, 19, 29, 41, 46],
        ),
        (
            r#"{ decorated-with = ["pkg.registry.register", "pkg.registry.registered"], methods = "run" }"#,
            vec![14, 19, 29, 46],
        ),
        (
            r#"{ decorated-with = ["pkg.registry.register"] }"#,
            vec![14, 19, 29, 41],
        ),
        (
            r#"{ subclasses-of = ["pkg.jobs.Nightly"], decorated-with = ["pkg.registry.register"] }"#,
            vec![14, 19, 26, 29, 35, 41, 46],
        ),
        (
            r#"{ decorated-with = ["pkg.registry.register"], methods = "run" }, { subclasses-of = ["pkg.jobs.Nightly"], methods = "run" }"#,
            vec![14, 29, 41, 46],
        ),
    ];
    for (i, (writers, expected)) in cases.into_iter().enumerate() {
        let p = jobs_project(&format!("selectors_decorated_with_{i}"), writers, "");
        assert_eq!(lines(&p), expected, "{writers}");
    }
    // A group holds the table as a list holds it, where its keys are those of a class table too.
    let p = jobs_project(
        "selectors_decorated_with_group",
        r#""@registry""#,
        "\n[tool.heki.groups]\nregistry = [{ decorated-with = [\"pkg.registry.register\"] }]\n",
    );
    assert_eq!(lines(&p), [14, 19, 29, 41]);
    let p = jobs_project(
        "selectors_decorated_with_classes",
        r#"{ classes = { decorated-with = ["pkg.registry.register"] }, methods = "run" }"#,
        "",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("`classes` is removed from function tables: name the classes by their full dotted name in `subclasses-of`, `{ subclasses-of = [\"pkg.Base\"], methods = \"run\" }`, which takes in their subclasses, by their decorators in `decorated-with`, `{ decorated-with = [\"pkg.registry.register\"], methods = \"run\" }`"),
        "{stderr}"
    );
}

/// The toy of the registry a class decorator marks: the method of the marked class is allowed,
/// the same method of an unmarked class is reported.
#[test]
fn decorated_with_allows_the_methods_of_the_classes_a_registry_marks() {
    let p = Project::new("selectors_decorated_with_registry");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"status\"\ntargets = [\"pkg.order.Order.status\"]\nallowed-writers = [\"pkg.order.Order.__init__\", { decorated-with = [\"pkg.registry.register\"], methods = \"run\" }]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/registry.py", "def register(cls):\n    return cls\n")
    .write("pkg/order.py", ORDER)
    .write(
        "pkg/jobs.py",
        "from pkg.order import Order\nfrom pkg.registry import register\n\n\n@register\nclass Nightly:\n    def run(self, order: Order) -> None:\n        order.status = \"done\"\n\n\nclass Manual:\n    def run(self, order: Order) -> None:\n        order.status = \"done\"\n",
    );
    assert_eq!(
        reports_lines(&p, "MUT201"),
        [("pkg/jobs.py".to_owned(), 13)]
    );
}

/// Functions with one definition and with several, each writing `pkg.state.COUNTS`: whichever
/// branch a run takes binds the name.
const REDEFINED: &str = r#"import sys
from typing import overload

from pkg import state
from pkg.registry import other, register

if sys.platform == "win32":

    @register
    def alike(key: str) -> None:
        state.COUNTS[key] = 1

else:

    @register
    def alike(key: str) -> None:
        state.COUNTS[key] = 2


if sys.platform == "win32":

    @register
    def differing(key: str) -> None:
        state.COUNTS[key] = 1

else:

    @other
    def differing(key: str) -> None:
        state.COUNTS[key] = 2


try:
    import fast

    @other
    def caught(key: str) -> None:
        state.COUNTS[key] = fast.count()

except ImportError:

    @register
    def caught(key: str) -> None:
        state.COUNTS[key] = 2


if sys.platform == "win32":

    def plain_first(key: str) -> None:
        state.COUNTS[key] = 1

else:

    @register
    def plain_first(key: str) -> None:
        state.COUNTS[key] = 2


try:
    import faster

    @register
    def plain_last(key: str) -> None:
        state.COUNTS[key] = faster.count()

except ImportError:

    def plain_last(key: str) -> None:
        state.COUNTS[key] = 2


@overload
def signed(key: str) -> None: ...
@overload
def signed(key: int) -> None: ...
@register
def signed(key) -> None:
    state.COUNTS[key] = 1


@register
@overload
def signed_plain(key: str) -> None: ...
@overload
def signed_plain(key: int) -> None: ...
def signed_plain(key) -> None:
    state.COUNTS[key] = 1


if sys.platform == "win32":

    @overload
    def signed_twice(key: str) -> None: ...
    @overload
    def signed_twice(key: int) -> None: ...
    @register
    def signed_twice(key) -> None:
        state.COUNTS[key] = 1

else:

    @overload
    def signed_twice(key: str) -> None: ...
    @overload
    def signed_twice(key: int) -> None: ...
    def signed_twice(key) -> None:
        state.COUNTS[key] = 2


class Box:
    @register
    @property
    def getter(self) -> int:
        state.COUNTS["get"] = 1
        return 1

    @register
    @property
    def with_setter(self) -> int:
        state.COUNTS["get"] = 1
        return 1

    @with_setter.setter
    def with_setter(self, value: int) -> None:
        state.COUNTS["set"] = value


def plain(key: str) -> None:
    state.COUNTS[key] = 3
"#;

/// The functions of [`REDEFINED`] that `contract` reports with `rule`, by name.
fn redefined(name: &str, rule: &str, contract: &str) -> Vec<String> {
    let p = Project::new(&format!("selectors_redefined_{name}"));
    let called = [
        "alike",
        "differing",
        "caught",
        "plain_first",
        "plain_last",
        "signed",
        "signed_plain",
        "signed_twice",
        "plain",
    ];
    let users: String = (called.iter())
        .map(|f| format!("\n\ndef {f}():\n    m.{f}(\"a\")\n"))
        .collect();
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("heki.toml", contract)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", "COUNTS: dict[str, int] = {}\n")
        .write(
            "pkg/registry.py",
            "def register(f):\n    return f\n\n\ndef other(f):\n    return f\n",
        )
        .write("pkg/m.py", REDEFINED)
        .write("pkg/use.py", &format!("from pkg import m\n{users}"));
    let (code, stdout, stderr) = p.check(&["--select", rule, "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = common::of_selected(serde_json::from_str(&stdout).unwrap(), rule);
    let mut out: Vec<String> = (diags.iter())
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A name with several definitions is allowed by `decorated-with` when each of them carries a
/// listed decorator, since heki judges what the definitions do together: a definition with
/// another decorator, or none, would pass as an allowed writer otherwise. So it is with every
/// list that takes code out of a contract. The `typing.overload` signatures and the accessors
/// of a property are no definitions of their own.
#[test]
fn decorated_with_takes_out_a_name_whose_every_definition_carries_the_decorator() {
    let left_in = [
        "Box.with_setter",
        "caught",
        "differing",
        "plain",
        "plain_first",
        "plain_last",
        "signed_plain",
        "signed_twice",
    ];
    let cases = [
        (
            "allowed",
            "MUT201",
            "[[write-owners]]\nname = \"counts\"\ntargets = [\"pkg.state.COUNTS\"]\nallowed-writers = [{ decorated-with = [\"pkg.registry.register\"] }]\n",
        ),
        (
            "boundary_exclude",
            "EFF201",
            "[[effect-boundaries]]\nname = \"counts\"\nscopes = [\"pkg.m\"]\nexclude = [{ decorated-with = [\"pkg.registry.register\"] }]\nforbid-writes = [\"pkg.state.COUNTS\"]\n",
        ),
        (
            "forbidden_exclude",
            "MUT201",
            "[[write-owners]]\nname = \"counts\"\ntargets = [\"pkg.state.COUNTS\"]\nforbidden-writers = [{ modules = [\"pkg.m\"], exclude = [{ decorated-with = [\"pkg.registry.register\"] }] }]\n",
        ),
    ];
    for (name, rule, contract) in cases {
        assert_eq!(redefined(name, rule, contract), left_in, "{name}");
    }
}

/// A name with several definitions is in a forbidden list, a scope, or the targets by
/// `decorated-with` when one of them carries a listed decorator: what that definition does is
/// what the contract forbids, whatever the others carry. So it is with an `exclude` entry of a
/// table that allows. The signatures and accessors beside a plain definition mark nothing.
#[test]
fn decorated_with_covers_a_name_one_definition_of_which_carries_the_decorator() {
    let covered = [
        "alike",
        "caught",
        "differing",
        "plain_first",
        "plain_last",
        "signed",
        "signed_twice",
    ];
    let with_getter: Vec<&str> = ["Box.getter"].into_iter().chain(covered).collect();
    let cases = [
        (
            "forbidden",
            "MUT201",
            "[[write-owners]]\nname = \"counts\"\ntargets = [\"pkg.state.COUNTS\"]\nforbidden-writers = [{ decorated-with = [\"pkg.registry.register\"] }]\n",
            &with_getter[..],
        ),
        (
            "scopes",
            "EFF201",
            "[[effect-boundaries]]\nname = \"counts\"\nscopes = [{ decorated-with = [\"pkg.registry.register\"] }]\nforbid-writes = [\"pkg.state.COUNTS\"]\n",
            &with_getter[..],
        ),
        (
            "allowed_exclude",
            "MUT201",
            "[[write-owners]]\nname = \"counts\"\ntargets = [\"pkg.state.COUNTS\"]\nallowed-writers = [{ modules = [\"pkg.m\"], exclude = [{ decorated-with = [\"pkg.registry.register\"] }] }]\n",
            &with_getter[..],
        ),
        (
            "targets",
            "MUT204",
            "[[call-owners]]\nname = \"registered\"\ntargets = [{ decorated-with = [\"pkg.registry.register\"] }]\nallowed-callers = [\"pkg.registry\"]\n",
            &covered[..],
        ),
    ];
    for (name, rule, contract, expected) in cases {
        assert_eq!(redefined(name, rule, contract), expected, "{name}");
    }
}

/// The targets of a call contract may call each other, as parts of the guarded operation. A
/// function is one when every definition of it is selected: what the undecorated definition of
/// `start` calls is outside the operation, and so are the calls of `start`. The same holds where
/// each target is judged alone.
#[test]
fn a_target_by_one_of_its_definitions_is_no_allowed_caller_of_the_others() {
    let calls = |name: &str, targets: &str, each_other: &str| {
        let p = Project::new(&format!("selectors_redefined_targets_{name}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"registered\"\ntargets = [{targets}]\nallowed-callers = [\"pkg.registry\"]\n{each_other}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/registry.py", "def register(f):\n    return f\n")
        .write(
            "pkg/m.py",
            r#"import sys

from pkg.registry import register


@register
def stop() -> None: ...


if sys.platform == "win32":

    @register
    def start() -> None:
        stop()

else:

    def start() -> None:
        stop()


@register
def restart() -> None:
    stop()
    start()


def plain() -> None:
    start()
"#,
        );
        let lines = reports_lines(&p, "MUT204").into_iter();
        lines.map(|(_, line)| line).collect::<Vec<u64>>()
    };
    let marked = r#"{ decorated-with = ["pkg.registry.register"] }"#;
    assert_eq!(calls("together", marked, ""), [14, 19, 29]);
    // An entry naming the function names each of its definitions.
    let named = format!("{marked}, \"pkg.m.start\"");
    assert_eq!(calls("named", &named, ""), [29]);
    let alone = "targets-call-each-other = \"report\"\n";
    assert_eq!(calls("alone", marked, alone), [14, 19, 24, 25, 29]);
}

/// A call counts as announcing the change (`invalidators`) when every definition of the function
/// carries the decorator: on the other branch nothing is announced.
#[test]
fn decorated_with_takes_a_call_as_announcing_where_every_definition_carries_the_decorator() {
    let p = Project::new("selectors_redefined_invalidators");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.invalidation]]\nname = \"counts\"\ntargets = [\"pkg.box.Box.items\"]\ninvalidators = [{ decorated-with = [\"pkg.registry.register\"] }]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/registry.py",
        "def register(f):\n    return f\n\n\ndef other(f):\n    return f\n",
    )
    .write(
        "pkg/box.py",
        r#"import sys

from pkg.registry import other, register

if sys.platform == "win32":

    @register
    def alike() -> None: ...

    @register
    def differing() -> None: ...

    @register
    def plain_last() -> None: ...

else:

    @register
    def alike() -> None: ...

    @other
    def differing() -> None: ...

    def plain_last() -> None: ...


class Box:
    def __init__(self) -> None:
        self.items: list[int] = []

    def announced(self) -> None:
        self.items.append(1)
        alike()

    def by_one(self) -> None:
        self.items.append(1)
        differing()

    def by_one_of_two(self) -> None:
        self.items.append(1)
        plain_last()
"#,
    );
    assert_eq!(
        reports_lines(&p, "MUT208"),
        [("pkg/box.py".to_owned(), 36), ("pkg/box.py".to_owned(), 40)]
    );
}

/// The home's walk ends (`ends-at`) at a function one definition of which carries the decorator,
/// unless a definition carries none: the walk goes on there, and what it reads is compared.
#[test]
fn a_walk_goes_on_in_a_function_with_an_undecorated_definition() {
    let p = Project::new("selectors_redefined_ends_at");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.walk-mirrors]]\nname = \"models\"\nhome = \"pkg.m.generate\"\nmirrors = [\"pkg.stats.count\"]\nends-at = [{ decorated-with = [\"pkg.registry.register\"] }]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/registry.py",
        "def register(f):\n    return f\n\n\ndef other(f):\n    return f\n",
    )
    .write(
        "pkg/m.py",
        r#"import sys

from pkg.registry import other, register


@register
def write_model(schema) -> None: ...


if sys.platform != "win32":

    def plain_first(operation) -> None:
        write_model(operation["body"])

    @register
    def differing(header) -> None: ...

else:

    @register
    def plain_first(operation) -> None: ...

    @other
    def differing(header) -> None: ...


def generate(doc) -> None:
    plain_first(doc["operation"])
    differing(doc["header"])
"#,
    )
    .write(
        "pkg/stats.py",
        "def count(doc):\n    operation = doc[\"operation\"]\n    return [operation[\"id\"]]\n",
    );
    let (_, listed, stderr) = p.heki(&["inspect", "--walk", "models"]);
    let compared = listed.lines().take_while(|l| !l.starts_with("mirror"));
    let places: Vec<&str> = compared
        .filter(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(places, ["header", "operation/body"], "{listed}{stderr}");
    assert_eq!(reports_lines(&p, "MUT209").len(), 2);
}

#[test]
fn groups_hold_function_tables() {
    let cases = [
        (
            r#"["@writers"]"#,
            "writers = [{ subclasses-of = [\"pkg.store.Store\"], methods = \"bump\" }]",
            vec!["pkg/users.py:5", "pkg/users.py:9"],
        ),
        (
            r#"[{ modules = ["@stores"], methods = "bump" }]"#,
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
            r#"[{ modules = ["pkg.*"], decorated-with = "pkg.reg.op" }]"#,
            "`decorated-with` takes a non-empty list of strings",
        ),
        (
            "[{}]",
            "an empty function table selects nothing; give it one of `modules`, `names`, `subclasses-of`, `decorated-with`, `methods`",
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
            r#"[{ classes = "pkg.store.Store", methods = "bump" }]"#,
            "`classes` is removed from function tables: name the classes by their full dotted name in `subclasses-of`, `{ subclasses-of = [\"pkg.Base\"], methods = \"run\" }`, which takes in their subclasses, by their decorators in `decorated-with`, `{ decorated-with = [\"pkg.registry.register\"], methods = \"run\" }`, or name the methods by their qualname in `names`, `{ names = [\"*Host.run\"] }`",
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
  { subclasses-of = ["pkg.store.Store"], methods = "drop" },
  { decorated-with = ["pkg.store.missing"] },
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
            "selects no function: `subclasses-of` names 3 functions, `methods = drop` none of them",
            "selects no function: `decorated-with = pkg.store.missing` names none",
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
  { subclasses-of = ["pkg.store.Store"], methods = "bump" },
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

/// A write-owners contract on `Field` with `targets` written as given. No group or defaults
/// table: the list alone makes the fold write the configuration out.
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
    .write("pkg/model.py", FIELD);
    p
}

#[test]
fn a_list_of_attributes_is_one_table_for_each_entry() {
    // Each entry of the list names members as the same table naming it alone, in `targets` and
    // in an `exclude` table, and is judged by itself: a misspelt name is reported, which a brace
    // glob or one table of several names would hide.
    let listed = listed_project(
        "selectors_attribute_list",
        r#"[{ classes = "pkg.model.Field", attributes = "_[!_]*", exclude = [{ classes = "pkg.model.Field", attributes = ["_other", "_gone"] }] }, { classes = "pkg.model.Field", attributes = ["_cache", "name", "_cahce", "_other"] }]"#,
    );
    let written_out = listed_project(
        "selectors_attribute_tables",
        r#"[{ classes = "pkg.model.Field", attributes = "_[!_]*", exclude = [{ classes = "pkg.model.Field", attributes = "_other" }, { classes = "pkg.model.Field", attributes = "_gone" }] }, { classes = "pkg.model.Field", attributes = "_cache" }, { classes = "pkg.model.Field", attributes = "name" }, { classes = "pkg.model.Field", attributes = "_cahce" }, { classes = "pkg.model.Field", attributes = "_other" }]"#,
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
    assert_eq!(warned.len(), 2, "{stderr}");
    for (entry, why) in [
        (
            r#"`{ classes = "pkg.model.Field", attributes = "_cahce" }`"#,
            "`attributes = _cahce` none of their members",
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
    // A list holds globs only: a table among them is read alone, so a removed form is named.
    for (attributes, why) in [
        (
            r#"["_cache", { field = "name" }]"#,
            "`attributes = { field = ... }` is removed",
        ),
        (
            "[]",
            "a list of `attributes` holds at least one glob, and globs only",
        ),
        (
            "[[\"_cache\"]]",
            "a list of `attributes` holds at least one glob, and globs only",
        ),
    ] {
        let targets = format!(r#"[{{ classes = "pkg.model.Field", attributes = {attributes} }}]"#);
        let p = listed_project("selectors_attribute_list_error", &targets);
        let (code, _, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains("pyproject.toml:6:") && stderr.contains(why),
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
    let diags: Vec<Value> = common::of_selected(serde_json::from_str(&stdout).unwrap(), "MUT201");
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

const GRAPH_TYPES: &str = r#"from __future__ import annotations


class DataType:
    def __init__(self) -> None:
        self.parent: object | None = None
        self.children: list[DataType] = []


class DictType(DataType):
    def __init__(self) -> None:
        super().__init__()
        self.parent = None
"#;

const GRAPH_FIELDS: &str = r#"class DataModelFieldBase:
    def __init__(self) -> None:
        self.parent: object | None = None
        self.name = ""
        self.cache: dict[str, int] = {}
"#;

/// Accesses of the members of [`GRAPH_TYPES`] and [`GRAPH_FIELDS`] on objects of unknown class:
/// a write of `parent` (line 5), `name` (9), and `cache` (13), and a read of `parent` (17),
/// `name` (21), and `parent` again (25) in a function only a caller passing a `DataType` calls.
const GRAPH: &str = r#"from pkg.types import DataType


def link_members(obj, owner) -> None:
    obj.parent = owner


def rename(obj) -> None:
    obj.name = "x"


def fill(obj) -> None:
    obj.cache = {}


def owner_of(obj):
    return obj.parent


def name_of(obj):
    return obj.name


def parent_of(obj):
    return obj.parent


def top(t: DataType):
    return parent_of(t)
"#;

/// A project of [`GRAPH_TYPES`], [`GRAPH_FIELDS`], and [`GRAPH`] under the contract `contract`.
fn graph_project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{contract}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/types.py", GRAPH_TYPES)
    .write("pkg/fields.py", GRAPH_FIELDS)
    .write("pkg/graph.py", GRAPH);
    p
}

/// On an object of unknown class an attribute table matches the names its `exclude` entries
/// leave to a class it selects: a name they take from every class having it is matched by
/// neither its glob nor its written-out name, as the same members written as globs are not. A
/// name one selected class keeps is matched, and under `unresolved = "unique"` a class whose
/// member the exclusions take counts as a class outside the table, as it does for a caller
/// passing one of its instances. A keyed exclusion leaves the attribute matched.
#[test]
fn exclusions_of_an_attribute_table_apply_on_objects_of_unknown_class() {
    let both = r#"exclude = ["pkg.types.DataType.parent", "pkg.fields.DataModelFieldBase.parent"]"#;
    let one = r#"exclude = ["pkg.types.DataType.parent"]"#;
    let table = |kind: &str, who: &str, attributes: &str, exclude: &str, mode: &str| {
        format!(
            "[[tool.heki.{kind}]]\nname = \"graph\"\ntargets = [{{ classes = {{ modules = [\"pkg.types\", \"pkg.fields\"] }}, attributes = {attributes}, {exclude} }}]\nallowed-{who} = [\"pkg.types\", \"pkg.fields\"]\nunresolved = \"{mode}\"\n"
        )
    };
    let writes =
        |attributes, exclude, mode| table("write-owners", "writers", attributes, exclude, mode);
    let reads = |exclude| table("read-owners", "readers", "\"*\"", exclude, "report");
    let globs = "[[tool.heki.write-owners]]\nname = \"graph\"\ntargets = [\"pkg.types.DataType.[!p]*\", \"pkg.fields.DataModelFieldBase.[!p]*\"]\nallowed-writers = [\"pkg.types\", \"pkg.fields\"]\nunresolved = \"report\"\n".to_owned();
    let keyed = |exclude: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"graph\"\ntargets = [{{ classes = \"pkg.fields.DataModelFieldBase\", attributes = \"c*\", exclude = [{exclude}] }}]\nallowed-writers = [\"pkg.fields\"]\nunresolved = \"report\"\n"
        )
    };
    let nested = r#"{ classes = "pkg.fields.DataModelFieldBase", attributes = "cache", exclude = ['pkg.fields.DataModelFieldBase.cache["k"]'] }"#;
    let cases: [(&str, String, &str, &[u64]); 11] = [
        (
            "everywhere",
            writes("\"*\"", both, "report"),
            "MUT205",
            &[9, 13],
        ),
        (
            "everywhere_unique",
            writes("\"*\"", both, "unique"),
            "MUT205",
            &[9, 13],
        ),
        (
            "written_out",
            writes(r#"["parent", "name"]"#, both, "report"),
            "MUT205",
            &[9],
        ),
        ("globs", globs, "MUT205", &[9, 13]),
        (
            "one_class",
            writes("\"*\"", one, "report"),
            "MUT205",
            &[5, 9, 13],
        ),
        (
            "one_class_unique",
            writes("\"*\"", one, "unique"),
            "MUT205",
            &[9, 13],
        ),
        ("reads_everywhere", reads(both), "MUT206", &[21]),
        // `parent_of` is called with a `DataType` only, whose `parent` is no target.
        ("reads_one_class", reads(one), "MUT206", &[17, 21]),
        (
            "keyed",
            keyed(r#"'pkg.fields.DataModelFieldBase.cache["k"]'"#),
            "MUT205",
            &[13],
        ),
        (
            "whole",
            keyed(r#""pkg.fields.DataModelFieldBase.cache""#),
            "MUT205",
            &[],
        ),
        ("nested_keyed", keyed(nested), "MUT205", &[13]),
    ];
    for (name, contract, select, lines) in cases {
        let p = graph_project(&format!("selectors_exclude_unknown_{name}"), &contract);
        let found: Vec<u64> = (reports_lines(&p, select).into_iter())
            .map(|(file, line)| {
                assert_eq!(file, "pkg/graph.py", "{name}");
                line
            })
            .collect();
        assert_eq!(found, lines, "{name}");
        if name == "written_out" {
            // The written-out `parent` agrees with what heki says of its entry.
            let (_, _, stderr) = p.check(&["--select", select]);
            assert!(
                stderr.contains("selects nothing after `exclude`"),
                "{stderr}"
            );
        }
    }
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

/// A `call-owners` target table names the functions it selects and nothing else: a method it
/// selects does not bring the overrides its exclusions or module restriction leave out. A call
/// through a base class is a call of the targets when each method it may run is selected. A
/// call by the method's name on an object of unknown class is reported with
/// `unresolved = "report"`, and the contract roles of `heki inspect` agree with the reports.
#[test]
fn a_call_owners_target_table_names_only_what_it_selects() {
    let check = |name: &str, target: &str| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [{target}]\nallowed-callers = [\"pkg.base\"]\nunresolved = \"report\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write(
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
    let excluded = r#"{ subclasses-of = ["pkg.base.Base"], methods = "reset", exclude = ["pkg.base.Child.reset"] }"#;
    let (calls, unresolved, roles, out) = check("selectors_call_target_excluded", excluded);
    // `subclasses-of` covers the subclasses: `Far.reset` is selected, `Child.reset` excluded, so the
    // call through `Base`, which may run `Child.reset`, is not one of a target.
    assert_eq!(calls, [6, 8], "{out}");
    assert_eq!(unresolved, [14], "{out}");
    assert_eq!(roles, [true, false, true], "{out}");
    let module = r#"{ modules = ["pkg.base"], methods = "reset" }"#;
    let (calls, unresolved, roles, out) = check("selectors_call_target_module", module);
    assert_eq!(calls, [6, 7], "{out}");
    assert_eq!(unresolved, [14], "{out}");
    assert_eq!(roles, [true, true, false], "{out}");
    // Every override selected: the call through the base class runs a target whatever it runs.
    let family = r#"{ methods = "reset" }"#;
    let (calls, _, roles, out) = check("selectors_call_target_family", family);
    assert_eq!(calls, [6, 7, 8, 9], "{out}");
    assert_eq!(roles, [true, true, true], "{out}");
    // A selected initializer is called by name, not by constructing its class.
    let init = r#"{ subclasses-of = ["pkg.base.Base"], methods = "__init__" }"#;
    let (calls, _, _, out) = check("selectors_call_target_init", init);
    assert_eq!(calls, [10], "{out}");
}

#[test]
fn an_attribute_table_the_reader_cannot_read_is_an_error() {
    let cases = [
        (
            r#"[{ classes = "pkg.model.Field" }]"#,
            "an attribute table names the classes with `classes` and their members with `attributes`; give it both",
        ),
        (
            r#"[{ attributes = "_x" }]"#,
            "an attribute table names the classes with `classes` and their members with `attributes`; give it both",
        ),
        (
            r#"[{ classes = 1, attributes = "_x" }]"#,
            "`classes` takes a class pattern or a table selecting classes",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", decorated-with = ["functools.cached_property"] }]"#,
            "an attribute table does not take `decorated-with`, a key of class and function tables",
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
            r#"[{ classes = "pkg.model.Field", attributes = { name = "pkg.keys.KEY" } }]"#,
            "`attributes` takes a glob of attribute names",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_x", exclude = [1] }]"#,
            "an `exclude` entry is an attribute target or a table selecting attributes",
        ),
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_cache", key = "k" }]"#,
            "a read target is `Class.attr`",
        ),
        // An entry or items target in `exclude` is one too, in a nested table as well.
        (
            r#"[{ classes = "pkg.model.Field", attributes = "_*", exclude = ['pkg.model.Field._cache["k"]'] }]"#,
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
fn an_exclude_entry_of_an_attributes_list_is_judged_over_the_whole_list() {
    // `Base.parent` is excluded for the `parent` entry only; it still excludes something of the
    // table. `Base.gone` removes nothing for any entry of the list and is reported once.
    let module = "class Base:\n    def __init__(self) -> None:\n        self.parent = None\n        self.name = ''\n";
    let warned = |name: &str, exclude: &str| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\nallowed-writers = [\"pkg.model.Base.__init__\"]\ntargets = [{{ classes = \"pkg.model.Base\", attributes = [\"parent\", \"name\"], exclude = [{exclude}] }}]\n\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", module);
        let (_, _, stderr) = p.check(&["--select", "MUT201"]);
        (stderr.lines())
            .filter(|l| l.starts_with("warning: `targets` entry"))
            .map(|l| l.split(") ").nth(1).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warned("selectors_exclude_list_used", r#""pkg.model.Base.parent""#),
        // The `parent` entry selects nothing once `parent` is excluded; the `name` entry has no
        // second warning for the exclusion that is `parent`'s.
        ["selects nothing after `exclude`"]
    );
    assert_eq!(
        warned(
            "selectors_exclude_list_unused",
            r#""pkg.model.Base.parent", "pkg.model.Base.gone""#
        ),
        // Once for each entry of the list, as for any unused `exclude` entry.
        [
            "has an `exclude` entry, `pkg.model.Base.gone`, that excludes nothing of this table's selection",
            "has an `exclude` entry, `pkg.model.Base.gone`, that excludes nothing of this table's selection"
        ]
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
