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
            "[\"pkg.model.Base\"]\nallowed-writers = [\"@family\"]\n\n[tool.heki.groups]\nfamily = [{ names = [\"Base\"] }]\n",
            "pyproject.toml:12:",
            "`allowed-writers` takes no selector tables, and the group `family` holds one",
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
