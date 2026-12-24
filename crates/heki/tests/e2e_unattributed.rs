//! What a contract cannot attribute, end to end through the real binary: with
//! `unresolved = "report"`, an effect boundary reports the calls heki cannot resolve, the bodies
//! it does not model, the writes of an attribute it names on an object of unknown class, and the
//! reads of one on such an object or under a name heki cannot read in its scopes' reach, each
//! with its chain (a helper's parameter it does not type is of the classes the calls pass it),
//! and the JSON output lists every site of a call or write report
//! (`unresolved_sites`), which its baseline entry counts but does not key; an owner contract
//! judges a function some code hands on as a value (a display, a class attribute, a return, an
//! argument) in that function, as if it had no callers. Without the key, neither is reported.
//!
//! Every fixture marks the lines that must be reported with the rule code in a comment
//! (`# EFF201`); every other line must not be.

mod common;

use common::Project;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// `(line, rule, message)` of every report of `rules` in `path`.
fn reported(p: &Project, path: &str, rules: &[&str]) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String, String)> = diags
        .iter()
        .filter(|d| d["path"] == path && rules.contains(&d["rule_code"].as_str().unwrap()))
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The `(line, rule)` of every line of `text` ending in `# <rule>` for one of `rules`.
fn marked(text: &str, rules: &[&str]) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for rule in rules {
            if line.trim_end().ends_with(&format!("# {rule}")) {
                out.push((i as u64 + 1, (*rule).to_owned()));
            }
        }
    }
    out
}

const BOUNDARIES: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "checks"
scopes = ["pkg.checks.*"]
forbid-writes = ["Field.required"]
allow-writes = []
allow-calls = ["pkg.helpers.allowed"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "lenient"
scopes = ["pkg.lenient.*"]
forbid-writes = ["Field.required"]
allow-writes = []
"#;

const MODEL: &str = r#"class Field:
    def __init__(self) -> None:
        self.required = False
"#;

const HELPERS: &str = r#"import os


def call(run, field):
    run(field)


def allowed(run, field):
    run(field)


def write(thing):
    thing.required = True


def evaluated(text):
    return eval(text)


class Maker:
    def __init__(self, field):
        self.field = field


def make(field):
    return field


if os.environ.get("PLAIN"):
    make = Maker
"#;

const STUBBED: &str = r#"from pkg.model import Field

def go(field: Field) -> None: ...
"#;

/// The shapes a boundary cannot judge, and the ones it can: a call of a name bound to a
/// function on one path and to a class on another runs one of them, each judged; a call of a
/// library function the catalog has no entry for is not unresolved.
const SHAPES: &str = r#"import vendor

from pkg import helpers, stubbed
from pkg.helpers import make
from pkg.model import Field


def through_unknown(field: Field, kinds: dict) -> None:
    kinds["x"](field)  # EFF201


def through_helper(field: Field, run) -> None:
    helpers.call(run, field)  # EFF201


def through_allowed(field: Field, run) -> None:
    helpers.allowed(run, field)


def writes_unknown(thing) -> None:
    thing.required = True  # EFF201


def writes_through_helper(thing) -> None:
    helpers.write(thing)  # EFF201


def writes_other(thing) -> None:
    thing.other = True


def writes_named(thing, name: str) -> None:
    setattr(thing, name, True)  # EFF201


def evaluates(field: Field) -> None:
    helpers.evaluated("1")  # EFF201


def through_stub(field: Field) -> None:
    stubbed.go(field)  # EFF201


def writes_field(field: Field) -> None:
    field.required = True  # EFF201


def through_either(field: Field) -> None:
    make(field)


def through_library(field: Field) -> None:
    vendor.process(field)
"#;

fn boundary_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", BOUNDARIES);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/helpers.py", HELPERS);
    p.write("pkg/stubbed.pyi", STUBBED);
    p.write("pkg/checks.py", SHAPES);
    p.write("pkg/lenient.py", &SHAPES.replace("  # EFF201", ""));
    p
}

#[test]
fn a_boundary_reporting_what_it_cannot_judge_reports_each_shape_with_its_chain() {
    let p = boundary_project("unattributed_boundaries");
    let found = reported(&p, "pkg/checks.py", &["EFF201"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    assert_eq!(lines, marked(SHAPES, &["EFF201"]), "{found:#?}");
    let message = |line: u64| &found.iter().find(|(l, _, _)| *l == line).unwrap().2;
    let at = |needle: &str| SHAPES.lines().position(|l| l.contains(needle)).unwrap() as u64 + 1;
    assert_eq!(
        message(at("kinds[\"x\"]")),
        "`through_unknown` reaches a call heki cannot resolve (`a value computed in place`), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(
        message(at("helpers.call(run")),
        "`through_helper` reaches a call heki cannot resolve (`run` via `pkg.helpers.call`), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(
        message(at("thing.required = True")),
        "`writes_unknown` writes `required` on an object of unknown class (by attribute), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(
        message(at("setattr(thing")),
        "`writes_named` writes an attribute named at run time on an object of unknown class (with `setattr`), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(
        message(at("helpers.evaluated")),
        "`evaluates` reaches a body heki does not model (via `pkg.helpers.evaluated`), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(
        message(at("stubbed.go")),
        "`through_stub` reaches a body only a stub declares (via `pkg.stubbed.go`), so effect boundary `checks` cannot tell what it does there"
    );
    assert_eq!(reported(&p, "pkg/lenient.py", &["EFF201"]).len(), 1);
}

#[test]
fn an_unknown_unresolved_value_is_a_configuration_error() {
    let p = boundary_project("unattributed_unknown_value");
    p.write(
        "pyproject.toml",
        &BOUNDARIES.replace("unresolved = \"report\"", "unresolved = \"maybe\""),
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "unknown `unresolved` value `maybe` in effect-boundaries `checks` (expected `ignore` or `report`)"
        ),
        "{stderr}"
    );
}

const CONSTRUCTION: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "builds"
scopes = ["pkg.builds.*"]
forbid-writes = ["Record.value", "Filled.value", "Assigned.value"]
allow-writes = []
unresolved = "report"
"#;

const RECORDS: &str = r#"class Record:
    def __init__(self, name: str) -> None:
        setattr(self, name, 0)


def fill(obj, name: str) -> None:
    setattr(obj, name, 0)


def assign(obj) -> None:
    obj.value = 0


class Filled:
    def __init__(self, name: str) -> None:
        fill(self, name)


class Assigned:
    def __init__(self) -> None:
        assign(self)


class Copier:
    def __init__(self, source: Record, name: str) -> None:
        setattr(source, name, 0)
"#;

/// Constructing objects of the target classes, writes naming an attribute at run time on an
/// object the function constructs (`fresh-objects = "allow"`, the default), and writes that stay
/// unknown.
const BUILDS: &str = r#"from pkg.records import Assigned, Copier, Filled, Record, assign, fill


def builds(name: str) -> Record:
    return Record(name)


def builds_filled(name: str) -> Filled:
    return Filled(name)


def builds_assigned() -> Assigned:
    return Assigned()


def copies(record: Record, name: str) -> Copier:
    return Copier(record, name)  # EFF201


def renames(record: Record, name: str) -> None:
    setattr(record, name, 1)  # EFF201


def refills(record: Filled, name: str) -> None:
    fill(record, name)  # EFF201


def reassigns(thing) -> None:
    assign(thing)  # EFF201


def names_on_a_new_record(name: str) -> Record:
    record = Record(name)
    setattr(record, name, 1)
    return record
"#;

#[test]
fn a_class_initializing_its_own_instance_is_no_write_the_boundary_cannot_judge() {
    let p = Project::new("unattributed_construction");
    p.write("pyproject.toml", CONSTRUCTION);
    p.write("pkg/__init__.py", "");
    p.write("pkg/records.py", RECORDS);
    p.write("pkg/builds.py", BUILDS);
    let found = reported(&p, "pkg/builds.py", &["EFF201"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    assert_eq!(lines, marked(BUILDS, &["EFF201"]), "{found:#?}");
}

const READS: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "reads"
scopes = ["pkg.reads.*"]
forbid-reads = ["Config.*"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "targets"
scopes = ["pkg.targets.*"]
forbid-reads = ["Config.debug"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "lenient"
scopes = ["pkg.lenient.*"]
forbid-reads = ["Config.*"]
"#;

const CONFIG_MODEL: &str = r#"class Config:
    def __init__(self, **values) -> None:
        self.debug = False
        for key in values:
            self._load(key)

    def _load(self, key: str) -> None:
        print(getattr(self, key))


class Point:
    def __init__(self) -> None:
        self.debug = 1


def read(thing, key: str) -> object:
    return getattr(thing, key)
"#;

/// The reads a boundary judging reads cannot judge, and the ones it can: a read of a name the
/// universe's class has on an object of unknown class, and a read under a name heki cannot read
/// on an object that may be a universe class or of unknown class, are reported; a name no
/// universe class has, an object of another class, an `in` test or iterating the keys of
/// `__dict__`, and a class's own initialization reading its instance are not.
const READ_SHAPES: &str = r#"from pkg.model import Config, Point, read


def unknown(other) -> object:
    return other.debug  # EFF201


def not_a_member(other) -> object:
    return other.colour


def computed(config: Config, key: str) -> object:
    return getattr(config, key)  # EFF201


def computed_unknown(other, key: str) -> bool:
    return hasattr(other, key)  # EFF201


def computed_other(point: Point, key: str) -> object:
    return getattr(point, key), vars(point), point.__dict__[key]


def item(config: Config, key: str) -> object:
    return config.__dict__[key]  # EFF201


def item_or_none(config: Config, key: str) -> object:
    return config.__dict__.get(key)  # EFF201


def whole(config: Config) -> object:
    return list(config.__dict__.items())  # EFF201


def keys_only(config: Config) -> object:
    return "debug" in vars(config), [k for k in config.__dict__]


def returned(config: Config) -> dict:
    return vars(config)  # EFF201


def through_helper(config: Config, key: str) -> object:
    return read(config, key)  # EFF201


def constructs() -> Config:
    return Config(debug=True)


def twice(config: Config, key: str) -> object:
    return None


def twice(config: Config, key: str) -> object:
    return getattr(config, key)  # EFF201
"#;

const TARGET_SHAPES: &str = r#"from pkg.model import Config


def unknown(other) -> object:
    return other.debug  # EFF201


def other_name(other) -> object:
    return other.name


def computed(config: Config, key: str) -> object:
    return getattr(config, key)  # EFF201
"#;

/// The namespace methods that return a value (`pop`, `setdefault`, `popitem`, `__getitem__`) read
/// the key they name, or a name heki cannot read.
const NAMESPACE_READS: &str = r#"from pkg.model import Config, Point


def item_popped(config: Config, key: str) -> object:
    return config.__dict__.pop(key)  # EFF201


def item_popped_by_vars(config: Config, key: str) -> object:
    return vars(config).pop(key, None)  # EFF201


def last_item_popped(config: Config) -> object:
    return vars(config).popitem()  # EFF201


def item_set_by_default(config: Config, key: str) -> object:
    return config.__dict__.setdefault(key, 1)  # EFF201


def item_by_dunder(config: Config, key: str) -> object:
    return config.__dict__.__getitem__(key)  # EFF201


def named_pop(config: Config) -> object:
    return vars(config).pop("debug")  # EFF201


def named_setdefault(config: Config) -> object:
    return config.__dict__.setdefault("debug", 1)  # EFF201


def entries_dropped(config: Config, key: str) -> None:
    config.__dict__.pop(key, None)
    vars(config).popitem()
    vars(config).setdefault("debug", 1)


def named_dunder(config: Config) -> object:
    return vars(config).__getitem__("debug")  # EFF201


def other_class_items(point: Point, key: str) -> object:
    return vars(point).pop(key), vars(point).popitem(), point.__dict__.setdefault(key, 1)
"#;

#[test]
fn namespace_methods_returning_a_value_are_reads() {
    let p = Project::new("unattributed_namespace_reads");
    p.write("pyproject.toml", READS);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", CONFIG_MODEL);
    p.write("pkg/reads.py", NAMESPACE_READS);
    let found = reported(&p, "pkg/reads.py", &["EFF201"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    assert_eq!(lines, marked(NAMESPACE_READS, &["EFF201"]), "{found:#?}");
    let named = found
        .iter()
        .filter(|(_, _, m)| m.contains("reads `Config.debug`"))
        .count();
    assert_eq!(named, 3, "{found:#?}");
}

#[test]
fn a_boundary_judging_reads_reports_the_reads_it_cannot_judge() {
    let p = Project::new("unattributed_reads");
    p.write("pyproject.toml", READS);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", CONFIG_MODEL);
    p.write("pkg/reads.py", READ_SHAPES);
    p.write("pkg/targets.py", TARGET_SHAPES);
    p.write("pkg/lenient.py", &READ_SHAPES.replace("  # EFF201", ""));
    let found = reported(&p, "pkg/reads.py", &["EFF201"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    assert_eq!(lines, marked(READ_SHAPES, &["EFF201"]), "{found:#?}");
    let message = |line: u64| &found.iter().find(|(l, _, _)| *l == line).unwrap().2;
    let at = |needle: &str| {
        READ_SHAPES
            .lines()
            .position(|l| l.contains(needle))
            .unwrap() as u64
            + 1
    };
    assert_eq!(
        message(at("other.debug")),
        "`unknown` reads `debug` on an object of unknown class (by attribute), so effect boundary `reads` cannot tell what it does there"
    );
    assert_eq!(
        message(at("getattr(config, key)")),
        "`computed` reads an attribute under a name heki cannot read (with `getattr`), so effect boundary `reads` cannot tell what it does there"
    );
    assert_eq!(
        message(at("read(config, key)")),
        "`through_helper` reads an attribute under a name heki cannot read (with `getattr` via `pkg.model.read`), so effect boundary `reads` cannot tell what it does there"
    );
    let found = reported(&p, "pkg/targets.py", &["EFF201"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    assert_eq!(lines, marked(TARGET_SHAPES, &["EFF201"]), "{found:#?}");
    assert!(reported(&p, "pkg/lenient.py", &["EFF201"]).is_empty());
}

const OWNERS: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT204"]

[[tool.heki.call-owners]]
name = "settles"
targets = ["Store.require"]
allowed-callers = ["pkg.passes.settle*"]
unresolved = "report"

[[tool.heki.call-owners]]
name = "lenient"
targets = ["Store.release"]
allowed-callers = ["pkg.passes.settle*"]
unresolved = "ignore"

[[tool.heki.write-owners]]
name = "marks"
targets = ["Field.marked"]
allowed-writers = ["pkg.passes.settle*"]
unresolved = "report"
"#;

const STORE: &str = r#"from pkg.model import Field


class Store:
    def require(self, field: Field) -> None:
        field.required = True

    def release(self, field: Field) -> None:
        field.required = False
"#;

/// Private helpers the allowed `settle_*` functions call: one only called, the others also handed
/// on as values (a module-level display, a class attribute, a return, an argument). A contract
/// with `unresolved = "ignore"` keeps allowing them.
const PASSES: &str = r#"from typing import ClassVar

from pkg.model import Field
from pkg.store import Store


def _called(store: Store, field: Field) -> None:
    store.require(field)


def _in_table(store: Store, field: Field) -> None:
    store.require(field)  # MUT204
    store.release(field)


def _in_class(store: Store, field: Field) -> None:
    store.require(field)  # MUT204


def _returned(store: Store, field: Field) -> None:
    store.require(field)  # MUT204


def _handed(store: Store, field: Field) -> None:
    store.require(field)  # MUT204


def _marks(field: Field) -> None:
    field.marked = True  # MUT201


TABLE = {"require": _in_table}
MARKS = [_marks]


class Holder:
    RUN: ClassVar = staticmethod(_in_class)


def make():
    return _returned


def register(run) -> None:
    pass


def settle_all(store: Store, field: Field) -> None:
    _called(store, field)
    _in_table(store, field)
    _in_class(store, field)
    _returned(store, field)
    _handed(store, field)
    _marks(field)
    register(_handed)
"#;

#[test]
fn a_function_handed_on_as_a_value_judges_what_it_does_itself() {
    let p = Project::new("unattributed_owners");
    p.write("pyproject.toml", OWNERS);
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/model.py",
        &MODEL.replace(
            "self.required = False",
            "self.required = False\n        self.marked = False",
        ),
    );
    p.write("pkg/store.py", STORE);
    p.write("pkg/passes.py", PASSES);
    let found = reported(&p, "pkg/passes.py", &["MUT201", "MUT204"]);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    let mut expected = marked(PASSES, &["MUT201", "MUT204"]);
    expected.sort();
    assert_eq!(lines, expected, "{found:#?}");
}

/// The reproduction of the request: a helper the allowed `settle` calls, also held by a table
/// and a `ClassVar`, which the forbidden checks call. The checks' writes are reported (the
/// calls resolve through the table and the class attribute), and the helper, handed on as a
/// value, judges its call of `Store.require` itself.
const REQUEST_CONFIG: &str = r#"[project]
name = "h14"
version = "0"

[tool.heki.lint]
select = ["MUT204", "MUT207", "EFF201"]

[[tool.heki.call-owners]]
name = "only-settle-requires"
targets = ["Store.require"]
allowed-callers = ["pkg.passes.settle"]
references = "calls"
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "checks-write-nothing"
scopes = ["pkg.passes.check_*"]
forbid-writes = ["Field.required"]
allow-writes = []
unresolved = "report"
"#;

const REQUEST_MODEL: &str = r#"from __future__ import annotations


class Field:
    def __init__(self) -> None:
        self.required = False
"#;

const REQUEST_STORE: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pkg.model import Field


class Store:
    def require(self, field: Field) -> None:
        field.required = True
"#;

const REQUEST_PASSES: &str = r#""""One pass may make a field required (``settle``); the others may not, whatever call shape they use."""

from __future__ import annotations

from typing import TYPE_CHECKING, ClassVar

if TYPE_CHECKING:
    from collections.abc import Callable

    from pkg.model import Field
    from pkg.store import Store


def _require(store: Store, field: Field) -> None:
    store.require(field)  # MUT204


TABLE: dict[str, Callable[[Store, Field], None]] = {"require": _require}


class Holder:
    REQUIRE: ClassVar[Callable[[Store, Field], None]] = staticmethod(_require)


def settle(store: Store, field: Field) -> None:
    _require(store, field)


def check_direct(store: Store, field: Field) -> None:
    store.require(field)  # EFF201 MUT204


def check_through_table(store: Store, field: Field) -> None:
    TABLE["require"](store, field)  # EFF201


def check_through_classvar(store: Store, field: Field) -> None:
    Holder.REQUIRE(store, field)  # EFF201
"#;

#[test]
fn every_check_of_the_request_is_reported() {
    let p = Project::new("unattributed_request");
    p.write("pyproject.toml", REQUEST_CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", REQUEST_MODEL);
    p.write("pkg/store.py", REQUEST_STORE);
    p.write("pkg/passes.py", REQUEST_PASSES);
    let rules = ["EFF201", "MUT204"];
    let found = reported(&p, "pkg/passes.py", &rules);
    let lines: Vec<(u64, String)> = found.iter().map(|(l, r, _)| (*l, r.clone())).collect();
    let mut expected: Vec<(u64, String)> = REQUEST_PASSES
        .lines()
        .enumerate()
        .flat_map(|(i, l)| {
            let marks = l.split_once("  # ").map_or("", |(_, m)| m);
            marks
                .split(' ')
                .filter(|m| rules.contains(m))
                .map(move |m| (i as u64 + 1, m.to_owned()))
        })
        .collect();
    expected.sort();
    assert_eq!(lines, expected, "{found:#?}");
}

const LISTED_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-required"
scopes = ["pkg.m.run", "pkg.m.single", "pkg.m.writes", "pkg.m.sets", "pkg.m.evaluates"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#;

const LISTED_M: &str = r#"from pkg import helpers, stubbed


class Field:
    def __init__(self) -> None:
        self.required = False


def run(text, table, fn):
    a = text.strip()
    b = table.get("k")
    fn(a)
    helpers.call(fn, b)
    helpers.evaluated("1")
    stubbed.go()
    return b


def single(handler):
    handler()


def writes(thing, other, name: str) -> None:
    thing.required = True
    other.required = False
    setattr(thing, name, True)


def sets(field: Field) -> None:
    field.required = True


def evaluates(text):
    return eval(text)
"#;

const LISTED_HELPERS: &str = r#"def call(run, value):
    run(value)
    value["x"](value)


def evaluated(text):
    return eval(text)
"#;

fn listed_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", LISTED_CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", LISTED_M);
    p.write("pkg/helpers.py", LISTED_HELPERS);
    p.write("pkg/stubbed.pyi", "def go() -> None: ...\n");
    p
}

/// The JSON diagnostics of `p`, by function and target.
fn by_report(p: &Project) -> BTreeMap<(String, String), Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = common::of_rules(serde_json::from_str(&stdout).unwrap());
    let key = |d: &Value| {
        let text = |field: &str| d[field].as_str().unwrap().to_owned();
        (text("qualname"), text("target"))
    };
    diags.into_iter().map(|d| (key(&d), d)).collect()
}

/// A call site of `unresolved_sites`.
fn call(path: &str, line: u32, column: u32, function: &str, callee: Value, reason: &str) -> Value {
    json!({
        "path": path,
        "line": line,
        "column": column,
        "function": function,
        "callee": callee,
        "reason": reason,
        "parameter": null,
    })
}

#[test]
fn a_report_of_what_a_boundary_cannot_judge_lists_every_site_in_the_json_output() {
    let p = listed_project("unattributed_listed_sites");
    let found = by_report(&p);
    let report = |function: &str, target: &str| &found[&(function.to_owned(), target.to_owned())];
    let with_parameter = |mut site: Value, parameter: &str| {
        site["parameter"] = json!(parameter);
        site
    };
    // Ordered by path, line, and column: the calls of the helper the scope function reaches
    // (its own calls, not the code behind them), then the scope function's, with the bodies
    // heki does not model or only a stub declares at the calls reaching them.
    let calls = report("run", "no-required:unresolved-calls");
    assert_eq!(calls["line"], 10);
    assert_eq!(calls["sites"], 7);
    let helper = |line, column, callee: Value, reason| {
        call(
            "pkg/helpers.py",
            line,
            column,
            "pkg.helpers.call",
            callee,
            reason,
        )
    };
    let own = |line, column, callee: &str, reason| {
        call("pkg/m.py", line, column, "pkg.m.run", json!(callee), reason)
    };
    let parameter = "unannotated-parameter";
    assert_eq!(
        calls["unresolved_sites"],
        json!([
            with_parameter(helper(2, 5, json!("run"), parameter), "run"),
            helper(3, 5, Value::Null, "untyped-value"),
            with_parameter(own(10, 9, "strip", parameter), "text"),
            with_parameter(own(11, 9, "get", parameter), "table"),
            with_parameter(own(12, 5, "fn", parameter), "fn"),
            own(14, 5, "pkg.helpers.evaluated", "unmodeled-body"),
            own(15, 5, "pkg.stubbed.go", "stub-body"),
        ])
    );
    // A writes report lists the attribute and the kind of each write; a name computed at run
    // time has no attribute.
    let write = |line, attribute: Value, kind| {
        json!({
            "path": "pkg/m.py",
            "line": line,
            "column": 5,
            "function": "pkg.m.writes",
            "attribute": attribute,
            "kind": kind,
        })
    };
    let required = report("writes", "no-required:unresolved-writes:required");
    assert_eq!(required["sites"], 2);
    assert_eq!(
        required["unresolved_sites"],
        json!([
            write(24, json!("required"), "direct_attr"),
            write(25, json!("required"), "direct_attr"),
        ])
    );
    let named = report("writes", "no-required:unresolved-writes:*");
    assert_eq!(
        named["unresolved_sites"],
        json!([write(26, Value::Null, "set_attr")])
    );
    // A report of one site lists it too, where `sites` is not written.
    let single = report("single", "no-required:unresolved-calls");
    assert!(single.get("sites").is_none(), "{single:#}");
    assert_eq!(
        single["unresolved_sites"],
        json!([with_parameter(
            call(
                "pkg/m.py",
                20,
                5,
                "pkg.m.single",
                json!("handler"),
                parameter
            ),
            "handler"
        )])
    );
    // A scope function whose own body heki does not model is listed at its definition.
    let own_body = report("evaluates", "no-required:unresolved-calls");
    assert_eq!(
        own_body["unresolved_sites"],
        json!([call(
            "pkg/m.py",
            33,
            1,
            "pkg.m.evaluates",
            json!("pkg.m.evaluates"),
            "unmodeled-body"
        )])
    );
    // The other reports list nothing.
    let other = report("sets", "no-required:Field.required");
    assert!(other.get("unresolved_sites").is_none(), "{other:#}");
    assert_eq!(found.len(), 6, "{found:#?}");
}

const LISTED_READS: &str = r#"from pkg.model import Config, read


def computed(config: Config, key: str) -> object:
    return getattr(config, key)


def popped(config: Config, key: str) -> object:
    return vars(config).pop(key)


def several(config: Config, other, key: str) -> object:
    found = hasattr(config, key), config.__dict__[key], read(config, key)
    return found, other.debug, other.debug


def whole(config: Config) -> object:
    return list(config.__dict__.items())
"#;

/// A read site of `unresolved_sites`.
fn read_site(
    path: &str,
    line: u32,
    column: u32,
    function: &str,
    attribute: Value,
    kind: &str,
) -> Value {
    json!({
        "path": path,
        "line": line,
        "column": column,
        "function": function,
        "attribute": attribute,
        "kind": kind,
        "access": "read",
    })
}

#[test]
fn a_report_of_the_reads_a_boundary_cannot_judge_lists_every_site_in_the_json_output() {
    let p = Project::new("unattributed_listed_reads");
    p.write("pyproject.toml", READS);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", CONFIG_MODEL);
    p.write("pkg/reads.py", LISTED_READS);
    let found = by_report(&p);
    let report = |function: &str, target: &str| &found[&(function.to_owned(), target.to_owned())];
    let own = |line, column, function: &str, attribute: Value, kind| {
        read_site("pkg/reads.py", line, column, function, attribute, kind)
    };
    let computed = report("computed", "reads:unresolved-reads:*");
    assert!(computed.get("sites").is_none(), "{computed:#}");
    assert_eq!(
        computed["unresolved_sites"],
        json!([own(5, 12, "pkg.reads.computed", Value::Null, "get_attr")])
    );
    assert_eq!(
        report("popped", "reads:unresolved-reads:*")["unresolved_sites"],
        json!([own(9, 12, "pkg.reads.popped", Value::Null, "dict_direct")])
    );
    // Ordered by path, line, and column: the read in the helper the scope function reaches,
    // then the scope function's own; a name the read entries name is a report of its own.
    let several = report("several", "reads:unresolved-reads:*");
    assert_eq!(several["sites"], 3);
    let function = "pkg.reads.several";
    assert_eq!(
        several["unresolved_sites"],
        json!([
            read_site(
                "pkg/model.py",
                17,
                12,
                "pkg.model.read",
                Value::Null,
                "get_attr"
            ),
            own(13, 13, function, Value::Null, "has_attr"),
            own(13, 35, function, Value::Null, "dict_direct"),
        ])
    );
    let named = report("several", "reads:unresolved-reads:debug");
    assert_eq!(named["sites"], 2);
    assert_eq!(
        named["unresolved_sites"],
        json!([
            own(14, 19, function, json!("debug"), "direct_attr"),
            own(14, 32, function, json!("debug"), "direct_attr"),
        ])
    );
    assert_eq!(
        report("whole", "reads:unresolved-reads:*")["unresolved_sites"],
        json!([own(18, 17, "pkg.reads.whole", Value::Null, "dict_direct")])
    );
    assert_eq!(found.len(), 5, "{found:#?}");
}

#[test]
fn a_body_reached_through_a_delivery_wrapper_is_listed_in_the_function_holding_the_call() {
    let p = Project::new("unattributed_listed_via");
    p.write(
        "pyproject.toml",
        &LISTED_CONFIG.replace("\"pkg.m.evaluates\"", "\"pkg.m.deliver_all\""),
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"from pkg import helpers


def deliver(items):
    for item in items:
        print(item)


def deliver_all():
    deliver(helpers.numbers())
"#,
    );
    p.write("pkg/helpers.py", "def numbers():\n    yield eval(\"1\")\n");
    let found = by_report(&p);
    let report = &found[&(
        "deliver_all".to_owned(),
        "no-required:unresolved-calls".to_owned(),
    )];
    // The site is the call in `deliver_all`, which `deliver` runs the generator's body for.
    assert_eq!(
        report["unresolved_sites"],
        json!([call(
            "pkg/m.py",
            10,
            5,
            "pkg.m.deliver_all",
            json!("pkg.helpers.numbers"),
            "unmodeled-body"
        )])
    );
}

#[test]
fn a_baseline_keys_a_report_listing_its_sites_by_its_target_and_counts_the_sites() {
    let p = listed_project("unattributed_listed_baseline");
    let (code, stdout, stderr) = p.check(&["--baseline", "baseline.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let baseline: toml::Table = toml::from_str(&p.read("baseline.toml")).unwrap();
    // The key holds no site, and the count is the number of sites the report lists.
    let entries: Vec<(String, String, i64, Vec<String>)> = baseline["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let e = e.as_table().unwrap();
            let text = |field: &str| e[field].as_str().unwrap().to_owned();
            let fields = e.keys().cloned().collect();
            (
                text("qualname"),
                text("target"),
                e.get("count").map_or(1, |c| c.as_integer().unwrap()),
                fields,
            )
        })
        .collect();
    // Version 5 leaves out a `count` of 1 and a `heuristic` of 0.
    let entry = |qualname: &str, target: &str, count| {
        (
            qualname.to_owned(),
            target.to_owned(),
            count,
            // Each entry names its effect boundary in `contracts`, not in its target.
            [
                "contracts",
                "heuristic",
                "path",
                "qualname",
                "rule_code",
                "target",
            ]
            .into_iter()
            .chain((count != 1).then_some("count"))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        )
    };
    assert_eq!(
        entries,
        vec![
            entry("evaluates", "unresolved-calls", 1),
            entry("run", "unresolved-calls", 7),
            entry("sets", "Field.required", 1),
            entry("single", "unresolved-calls", 1),
            entry("writes", "unresolved-writes:*", 1),
            entry("writes", "unresolved-writes:required", 2),
        ]
    );
    let (code, stdout, stderr) = p.check(&["--baseline", "baseline.toml"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stdout.contains("EFF201"), "{stdout}");
}

const PASSED_BOUNDARY: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "parse"
scopes = ["pkg.gates.gate_*"]
forbid-reads = ["pkg.model.Parser.results"]
forbid-writes = ["pkg.model.Parser.results"]
unresolved = "report"
"#;

const PASSED_MODEL: &str = r#"class Parser:
    results: list[int] = []

    def reset(self) -> None:
        self.results = []


class Other:
    results: list[int] = []


def make() -> object:
    return object()
"#;

/// Helpers that do not type their parameter: each read or write of it is one of the classes the
/// calls pass, or of unknown class where a call passes an object heki cannot type.
const PASSED_HELPERS: &str = r#"from external import default_parser
from pkg.model import make


def read_it(x=default_parser):
    return x.results


def write_it(x):
    x.results = []


def drop_it(x):
    del x.results


def call_it(x):
    x.reset()


def passes_on(y):
    write_it(y)
    return read_it(y)


def rebinds(x):
    x = make()
    return x.results
"#;

const PASSED_SCOPES: &str = r#"from pkg.helpers import call_it, drop_it, passes_on, read_it, rebinds, write_it
from pkg.model import Other, Parser, make


def gate_read(p: Parser):
    return read_it(p)


def gate_write(p: Parser):
    write_it(p)


def gate_drop(p: Parser):
    drop_it(p)


def gate_call(p: Parser):
    call_it(p)


def gate_two_hops(p: Parser):
    return passes_on(p)


def gate_two_classes(p: Parser, o: Other):
    write_it(o)
    write_it(p)
    read_it(o)
    return read_it(p)


def gate_other(o: Other):
    write_it(o)
    return read_it(o)


def gate_untyped(q):
    write_it(q)
    return read_it(q)


def gate_mixed(p: Parser, q):
    write_it(p)
    write_it(q)
    read_it(p)
    return read_it(q)


def gate_rebinds(p: Parser):
    return rebinds(p)


def gate_shadowed(p: Parser):
    p = make()
    return read_it(p)


def gate_default():
    return read_it()
"#;

#[test]
fn a_helper_parameter_without_a_type_takes_the_classes_the_calls_pass() {
    let p = Project::new("unattributed_passed_classes");
    p.write("pyproject.toml", PASSED_BOUNDARY);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", PASSED_MODEL);
    p.write("pkg/helpers.py", PASSED_HELPERS);
    p.write("pkg/gates.py", PASSED_SCOPES);
    // The line `k` lines below the definition of `scope`.
    let line = |scope: &str, k: u64| {
        let def = format!("def {scope}(");
        PASSED_SCOPES
            .lines()
            .position(|l| l.starts_with(&def))
            .unwrap() as u64
            + 1
            + k
    };
    let report = |(scope, k): (&str, u64), text: String| {
        (
            line(scope, k),
            "EFF201".to_owned(),
            format!("`{scope}` {text}"),
        )
    };
    // Each report is at the call passing the object it is about.
    let forbids = |at: (&str, u64), does: &str, helper: &str| {
        let how = if does == "reads" {
            "by attribute"
        } else {
            "through a helper"
        };
        let text = format!(
            "{does} `pkg.model.Parser.results` ({how} via `pkg.helpers.{helper}`), which effect boundary `parse` forbids"
        );
        report(at, text)
    };
    let unknown = |at: (&str, u64), does: &str, helper: &str| {
        let text = format!(
            "{does} `results` on an object of unknown class (by attribute via `pkg.helpers.{helper}`), so effect boundary `parse` cannot tell what it does there"
        );
        report(at, text)
    };
    let mut expected = vec![
        forbids(("gate_read", 1), "reads", "read_it"),
        forbids(("gate_write", 1), "writes", "write_it"),
        forbids(("gate_drop", 1), "writes", "drop_it"),
        report(
            ("gate_call", 1),
            "writes `pkg.model.Parser.results` (by attribute via `pkg.helpers.call_it`), which effect boundary `parse` forbids".to_owned(),
        ),
        forbids(("gate_two_hops", 1), "writes", "passes_on"),
        forbids(("gate_two_hops", 1), "reads", "passes_on"),
        forbids(("gate_two_classes", 2), "writes", "write_it"),
        forbids(("gate_two_classes", 4), "reads", "read_it"),
        unknown(("gate_untyped", 1), "writes", "write_it"),
        unknown(("gate_untyped", 2), "reads", "read_it"),
        forbids(("gate_mixed", 1), "writes", "write_it"),
        unknown(("gate_mixed", 2), "writes", "write_it"),
        forbids(("gate_mixed", 3), "reads", "read_it"),
        unknown(("gate_mixed", 4), "reads", "read_it"),
        unknown(("gate_rebinds", 1), "reads", "rebinds"),
        unknown(("gate_shadowed", 2), "reads", "read_it"),
        unknown(("gate_default", 1), "reads", "read_it"),
    ];
    expected.sort();
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), expected);

    // A call that a call owner records on the same receiver is still no attribute read.
    let owners = r#"
[[tool.heki.call-owners]]
name = "reset"
targets = ["pkg.model.Parser.reset"]
allowed-callers = ["pkg.model.*"]
unresolved = "report"
"#;
    let both = PASSED_BOUNDARY.replace(r#"["EFF201"]"#, r#"["EFF201", "MUT207"]"#);
    p.write("pyproject.toml", &format!("{both}{owners}"));
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), expected);
    let calls = reported(&p, "pkg/helpers.py", &["MUT207"]);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].2.contains("`call_it` calls `reset`"), "{calls:?}");

    // Without `unresolved = "report"` the classes still decide the reads and writes. Only the
    // accesses on an object of unknown class go unreported.
    let ignoring = PASSED_BOUNDARY.replace("unresolved = \"report\"\n", "");
    p.write("pyproject.toml", &ignoring);
    let judged: Vec<_> = (expected.iter())
        .filter(|(_, _, text)| !text.contains("cannot tell"))
        .cloned()
        .collect();
    assert_eq!(judged.len(), 10);
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), judged);
}

/// A boundary reports a helper's write of an entry on its untyped parameter at the same target
/// whether it reports what it cannot judge or not: the reports of the two boundaries are one.
#[test]
fn the_unresolved_setting_keeps_the_target_of_a_helpers_entry_write() {
    let p = Project::new("unattributed_entry_setting");
    let boundary = |name: &str, setting: &str| {
        format!(
            r#"
[[tool.heki.effect-boundaries]]
name = "{name}"
scopes = ["m.gate*"]
forbid-writes = ['m.Parser.results', 'm.Parser.results["locked"]']
{setting}"#
        )
    };
    p.write(
        "pyproject.toml",
        &format!(
            "[tool.heki.lint]\nselect = [\"EFF201\"]\n{}{}",
            boundary("told", "unresolved = \"report\"\n"),
            boundary("quiet", "")
        ),
    );
    p.write(
        "m.py",
        r#"class Parser:
    results: dict[str, int]

    def __init__(self) -> None:
        self.results = {}


def put_other(x):
    x.results["other"] = 1


def put_key(x, k):
    x.results[k] = 1


def gate_other(p: Parser) -> None:
    put_other(p)


def gate_locked(p: Parser) -> None:
    put_key(p, "locked")
"#,
    );
    let (rc, out, err) = p.check(&["--output-format", "json"]);
    assert_eq!(rc, 1, "{out}{err}");
    let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
    let mut actual: Vec<_> = (ds.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let how = message
                .split(" (")
                .nth(1)
                .unwrap()
                .split(')')
                .next()
                .unwrap();
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap(),
                how.to_owned(),
            )
        })
        .collect();
    actual.sort();
    let how = |helper: &str| format!("in place via `m.{helper}`");
    let expected = [
        (17, "quiet:m.Parser.results", how("put_other")),
        (21, r#"quiet:m.Parser.results["locked"]"#, how("put_key")),
    ];
    assert_eq!(actual, expected, "{out}");
}

/// Helpers storing entries, and attributes through `setattr`, on the objects several calls pass
/// beside several keys. `: X` and `: K` stand for the types of the object and the key parameters.
const KEYED_HELPERS: &str = r#"class Extras:
    def __init__(self):
        self.values = {}
        self.init = 0


class Cache:
    def __init__(self):
        self.values = {}


def set_value(x: X, key: K, value):
    x.values[key] = value


def set_attr(x: X, name: K, value):
    setattr(x, name, value)


def init_extras(x):
    set_value(x, "init", 1)


def relay_value(x, key, value):
    set_value(x, key, value)


def store_new(key):
    set_value(Extras(), key, 1)


def store_new_for(key):
    store_new(key)


def put_both(e: Extras):
    set_value(Extras(), "init", 1)
    set_value(e, "bar", 2)


def put_own(e: Extras):
    set_value(Extras(), "bar", 1)
    set_value(e, "init", 2)


def put_open(e: Extras, k1: str, k2: str):
    set_value(Extras(), k1, 1)
    set_value(e, k2, 2)


def put_relayed(e: Extras):
    relay_value(Extras(), "init", 1)
    relay_value(e, "bar", 2)


def put_inner_key(e: Extras):
    init_extras(Extras())
    set_value(e, "bar", 2)


def put_inner_key_own(e: Extras):
    init_extras(e)
    set_value(Extras(), "bar", 2)


def put_inner_object(e: Extras):
    store_new("init")
    set_value(e, "bar", 2)


def put_inner_object_relayed(e: Extras):
    store_new_for("init")
    set_value(e, "bar", 2)


def put_cache(e: Extras):
    relay_value(Cache(), "init", 1)
    relay_value(e, "bar", 2)


def put_attrs(e: Extras):
    set_attr(Extras(), "init", 1)
    set_attr(e, "bar", 2)


def put_attrs_own(e: Extras):
    set_attr(Extras(), "bar", 1)
    set_attr(e, "init", 2)
"#;

/// A helper's store on the objects several calls pass beside several keys is judged under each
/// key with the object the same calls pass beside it, also when one call fixes the key and its
/// caller the object, or the other way round. A key passed only beside a new object is part of
/// constructing it, whether the helper types its parameters or not, under either setting, also
/// when an untyped relay passes it an object of a class the boundary does not name.
#[test]
fn a_helpers_store_takes_each_key_with_the_object_passed_beside_it() {
    let p = Project::new("unattributed_entry_keys");
    let boundary = |name: &str, setting: &str| {
        format!(
            r#"
[[tool.heki.effect-boundaries]]
name = "{name}"
scopes = ["m.put_*"]
forbid-writes = ['m.Extras.values["init"]', "m.Extras.init"]
{setting}"#
        )
    };
    p.write(
        "pyproject.toml",
        &format!(
            "[tool.heki.lint]\nselect = [\"EFF201\"]\n{}{}",
            boundary("told", "unresolved = \"report\"\n"),
            boundary("quiet", "")
        ),
    );
    // The line `k` lines below the definition of `scope`.
    let line = |scope: &str, k: u64| {
        let def = format!("def {scope}(");
        KEYED_HELPERS
            .lines()
            .position(|l| l.starts_with(&def))
            .unwrap() as u64
            + 1
            + k
    };
    for typed in [false, true] {
        let (x, k) = if typed {
            (": Extras | Cache", ": str")
        } else {
            ("", "")
        };
        p.write("m.py", &KEYED_HELPERS.replace(": X", x).replace(": K", k));
        let (rc, out, err) = p.check(&["--output-format", "json", "--no-cache"]);
        assert_eq!(rc, 1, "{out}{err}");
        let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
        let mut actual: Vec<_> = (ds.iter())
            .map(|d| {
                let message = d["message"].as_str().unwrap();
                let unknown = message.contains("under a key heki cannot tell");
                (
                    d["line"].as_u64().unwrap(),
                    d["target"].as_str().unwrap().to_owned(),
                    unknown,
                )
            })
            .collect();
        actual.sort();
        // The boundaries `quiet` and `told` report a write once, standing for both.
        let both = |at: (&str, u64), target: &str, unknown: bool| {
            [(line(at.0, at.1), format!("quiet:{target}"), unknown)]
        };
        let init = r#"m.Extras.values["init"]"#;
        let mut expected: Vec<_> = [
            both(("put_own", 2), init, false),
            both(("put_open", 2), "m.Extras.values[?]", true),
            both(("put_inner_key_own", 1), init, false),
        ]
        .concat();
        // Through an untyped parameter heki ties the attribute's write to no class.
        if typed {
            expected.extend(both(("put_attrs_own", 2), "m.Extras.init", false));
        } else {
            let attr = (
                line("put_attrs_own", 2),
                "told:unresolved-writes:init".to_owned(),
            );
            expected.push((attr.0, attr.1, false));
        }
        expected.sort();
        assert_eq!(actual, expected, "typed {typed}: {out}");
    }

    // An allowance naming only a key passed beside the new object allows nothing.
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "listed"
scopes = ["m.put_two"]
forbid-writes = ["m.Extras.values"]
allow-writes = ['m.Extras.values["foo"]', 'm.Extras.values["bar"]']
unused-allowances = "error"
"#,
    );
    p.write(
        "m.py",
        r#"class Extras:
    def __init__(self):
        self.values = {}


def set_value(x, key, value):
    x.values[key] = value


def put_two(e: Extras):
    set_value(Extras(), "foo", 1)
    set_value(e, "bar", 2)
"#,
    );
    let (rc, out, err) = p.check(&[]);
    assert_eq!(rc, 1, "{out}{err}");
    let unused: Vec<_> = (err.lines().chain(out.lines()))
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{out}{err}");
    assert!(unused[0].contains(r#"values["foo"]"#), "{out}{err}");
}

const UNION_HELPERS: &str = r#"from typing import Protocol


class Extras:
    def __init__(self):
        self.values = {}
        self.init = 0


class Sub(Extras):
    pass


class Cache:
    def __init__(self):
        self.values = {}


CACHE = Cache()
EXTRAS = Extras()
SUB = Sub()


def make():
    return object()


def set_value(x: Extras | Cache, key: str, value):
    x.values[key] = value


def set_attr(x: Extras | Cache, name: str, value):
    setattr(x, name, value)


def relay_value(x, key, value):
    set_value(x, key, value)


def store_cache(c: Cache, key: str):
    set_value(c, key, 1)


def store_init(x):
    x.values["init"] = 1


def relay_either(x: Extras | Cache):
    store_init(x)


def put_shared(e: Extras):
    relay_value(CACHE, "init", 1)
    relay_value(e, "bar", 2)


def put_direct(e: Extras):
    set_value(CACHE, "init", 1)
    set_value(e, "bar", 2)


def put_cache_param(c: Cache):
    set_value(c, "init", 1)


def put_typed_relay(e: Extras):
    store_cache(CACHE, "init")


def put_attr_cache(e: Extras):
    set_attr(CACHE, "init", 1)


def put_either_cache(e: Extras):
    relay_either(CACHE)


def put_extras_shared(e: Extras):
    set_value(EXTRAS, "init", 1)


def put_sub(e: Extras):
    set_value(SUB, "init", 1)


def put_unknown(o):
    set_value(o, "init", 1)


def put_made(e: Extras):
    set_value(make(), "init", 1)


def put_attr_extras(e: Extras):
    set_attr(EXTRAS, "init", 1)


def put_either_extras(e: Extras):
    relay_either(EXTRAS)


def put_either_own(e: Extras):
    relay_either(e)


def both_cache(e: Extras):
    set_value(CACHE, "init", 1)


def both_sub(e: Extras):
    set_value(SUB, "init", 1)


class Entries(Protocol):
    values: dict[str, int]


class Table:
    def __init__(self) -> None:
        self.values: dict[str, int] = {}


class Base:
    pass


class Child(Base):
    def __init__(self) -> None:
        self.values: dict[str, int] = {}


def store_entries(x: Entries, k: str):
    x.values[k] = 1


def store_child(x: Base, k: str):
    if isinstance(x, Child):
        x.values[k] = 1


def narrow_protocol(t: Table):
    store_entries(t, "locked")


def narrow_child(x: Base):
    store_child(x, "locked")
"#;

/// A helper parameter annotated with a union of classes stores into the member the object passed
/// beside each key is, where heki knows the object's class: a module-level instance, a
/// parameter annotated with one class, an untyped relay passing it on. An object of unknown
/// class keeps the store under every member, and so does an object passed as a base of the
/// member (a test in the helper narrowing it) or to a protocol, which other classes implement.
#[test]
fn a_union_annotation_takes_the_class_of_the_object_passed_beside_each_key() {
    let p = Project::new("unattributed_union_keys");
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "told"
scopes = ["m.put_*"]
forbid-writes = ['m.Extras.values["init"]', "m.Extras.init"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "quiet"
scopes = ["m.put_*"]
forbid-writes = ['m.Extras.values["init"]', "m.Extras.init"]

[[tool.heki.effect-boundaries]]
name = "both"
scopes = ["m.both_*"]
forbid-writes = ['m.Extras.values["init"]', 'm.Cache.values["init"]']

[[tool.heki.effect-boundaries]]
name = "narrow"
scopes = ["m.narrow_*"]
forbid-writes = ['m.Entries.values["locked"]', 'm.Child.values["locked"]']
"#,
    );
    p.write("m.py", UNION_HELPERS);
    let (rc, out, err) = p.check(&["--output-format", "json", "--no-cache"]);
    assert_eq!(rc, 1, "{out}{err}");
    let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
    let mut actual: Vec<_> = (ds.iter())
        .map(|d| {
            let target = d["target"].as_str().unwrap().to_owned();
            (d["line"].as_u64().unwrap(), target)
        })
        .collect();
    actual.sort();
    // The line of the first statement of `scope`.
    let line = |scope: &str| {
        let def = format!("def {scope}(");
        UNION_HELPERS
            .lines()
            .position(|l| l.starts_with(&def))
            .unwrap() as u64
            + 2
    };
    let mut expected = Vec::new();
    let values = r#"m.Extras.values["init"]"#;
    for (scope, target) in [
        ("put_extras_shared", values),
        ("put_sub", values),
        ("put_unknown", values),
        ("put_made", values),
        ("put_attr_extras", "m.Extras.init"),
        ("put_either_extras", values),
        ("put_either_own", values),
    ] {
        // The boundaries `quiet` and `told` report the write once, standing for both.
        expected.push((line(scope), format!("quiet:{target}")));
    }
    for d in (ds.iter()).filter(|d| d["target"].as_str().unwrap().starts_with("quiet:")) {
        let named: Vec<&str> = (d["contract_locations"].as_array().unwrap().iter())
            .filter_map(|l| l["message"].as_str())
            .collect();
        assert!(named.contains(&"effect-boundaries contract `told`"), "{d}");
    }
    expected.push((
        line("both_cache"),
        r#"both:m.Cache.values["init"]"#.to_owned(),
    ));
    expected.push((line("both_sub"), format!("both:{values}")));
    let narrowed = [
        ("narrow_protocol", r#"m.Entries.values["locked"]"#),
        ("narrow_child", r#"m.Child.values["locked"]"#),
    ];
    for (scope, target) in narrowed {
        expected.push((line(scope), format!("narrow:{target}")));
    }
    expected.sort();
    assert_eq!(actual, expected, "{out}");
}

const UNION_MIXIN: &str = r#"class Extras:
    def __init__(self):
        self.values = {}


class Cache:
    def __init__(self):
        self.values = {}


class CachedExtras(Cache, Extras):
    pass


class Plain:
    def __init__(self):
        self.values = {}


CACHE = Cache()
PLAIN = Plain()


def set_value(x: Extras | Cache, key: str, value):
    x.values[key] = value


def set_plain(x: Extras | Plain, key: str, value):
    x.values[key] = value


def put_cache(e: Extras):
    set_value(CACHE, "init", 1)


def put_plain(e: Extras):
    set_plain(PLAIN, "init", 1)
"#;

/// A class deriving from both members of a union annotation makes an object passed as one member
/// possibly an instance of the other: the store typed with the other member stays under the keys
/// passed beside it. A member no class shares with the target's class leaves its store out.
#[test]
fn a_class_deriving_from_two_union_members_keeps_the_other_members_store() {
    let p = Project::new("unattributed_union_mixin");
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "quiet"
scopes = ["m.put_*"]
forbid-writes = ['m.Extras.values["init"]']
"#,
    );
    p.write("m.py", UNION_MIXIN);
    let (rc, out, err) = p.check(&["--output-format", "json", "--no-cache"]);
    assert_eq!(rc, 1, "{out}{err}");
    let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
    let actual: Vec<_> = (ds.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [("put_cache", r#"quiet:m.Extras.values["init"]"#)],
        "{out}"
    );
}

const ROUTES: &str = r#"class Parser:
    results: dict[str, int]


DEFAULT = Parser()


def store(x: Parser, k: str):
    x.results[k] = 1


def store_key(k: str):
    store(DEFAULT, k)


def r2():
    store(DEFAULT, "locked")


def r1():
    r2()


def relay():
    store(DEFAULT, "locked")


def fill(x: Parser, k: str):
    x.results[k] = 1
    yield k


def drain(items):
    for _ in items:
        pass


def gate_seeded(p: Parser):
    store_key("locked")
    r1()


def gate_direct(p: Parser):
    store(p, "locked")
    relay()


def gate_drained(p: Parser):
    drain(fill(p, "locked"))
"#;

/// A scope reaching one forbidden store through several chains of calls is reported with a
/// chain of the fewest calls, whether a call passes the key or hands its caller's parameter
/// on, and a call iterating a generator another call made counts as two.
#[test]
fn a_store_reached_through_several_chains_names_one_of_the_fewest_calls() {
    let p = Project::new("unattributed_shortest_routes");
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate_*"]
forbid-writes = ['m.Parser.results["locked"]']
"#,
    );
    p.write("m.py", ROUTES);
    let (rc, out, err) = p.check(&["--output-format", "json", "--no-cache"]);
    assert_eq!(rc, 1, "{out}{err}");
    let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
    let line = |text: &str| ROUTES.lines().position(|l| l == text).unwrap() as u64 + 1;
    let mut actual: Vec<_> = (ds.iter())
        .map(|d| {
            let related = (d["related"].as_array().unwrap().iter())
                .map(|r| (r["line"].as_u64().unwrap(), r["message"].as_str().unwrap()))
                .map(|(l, m)| format!("{l}: {m}"))
                .collect::<Vec<_>>();
            (d["line"].as_u64().unwrap(), related)
        })
        .collect();
    actual.sort();
    let at = |text: &str, message: &str| format!("{}: {message}", line(text));
    let expected = vec![
        (
            line("    store_key(\"locked\")"),
            vec![
                at(
                    "    store_key(\"locked\")",
                    "`gate_seeded` calls `m.store_key`",
                ),
                at("    store(DEFAULT, k)", "`store_key` calls `m.store`"),
            ],
        ),
        (
            line("    store(p, \"locked\")"),
            vec![at(
                "    store(p, \"locked\")",
                "`gate_direct` calls `m.store`",
            )],
        ),
        (
            line("    drain(fill(p, \"locked\"))"),
            vec![
                at(
                    "    drain(fill(p, \"locked\"))",
                    "`gate_drained` calls `m.drain`",
                ),
                at("    drain(fill(p, \"locked\"))", "`drain` calls `m.fill`"),
            ],
        ),
    ];
    assert_eq!(actual, expected, "{out}");
}

const DECORATED_MODEL: &str = r#"class Parser:
    results: list[int] = []

    def reset(self) -> None:
        self.results = []


class Session:
    results: list[int] = []


def current_session() -> Session:
    return Session()
"#;

/// Decorators of the project: some hand the function they decorate the arguments of each call
/// as the call wrote them, others hand it other arguments.
const DECORATORS: &str = r#"import functools

from pkg.model import Session, current_session

DEBUG = False
REGISTRY = []


def logged(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        print("calling", fn.__name__, args, kwargs)
        return fn(*args, **kwargs)

    return wrapper


def retry(times=3):
    def decorator(fn):
        @functools.wraps(fn)
        def wrapper(*args, **kwargs):
            for _ in range(times - 1):
                try:
                    return fn(*args, **kwargs)
                except ValueError:
                    pass
            return fn(*args, **kwargs)

        return wrapper

    return decorator


def register(fn):
    REGISTRY.append(fn)
    return fn


def method_logged(fn):
    @functools.wraps(fn)
    def wrapper(self, *args, **kwargs):
        return fn(self, *args, **kwargs)

    return wrapper


if DEBUG:

    def traced(fn):
        @functools.wraps(fn)
        def wrapper(*args, **kwargs):
            print(fn.__qualname__)
            return fn(*args, **kwargs)

        return wrapper

else:

    def traced(fn):
        return fn


def with_session(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(Session(), *args, **kwargs)

    return wrapper


def pass_session(f):
    def new_func(*args, **kwargs):
        return f(current_session(), *args, **kwargs)

    return functools.update_wrapper(new_func, f)


def provide_session(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        if "session" not in kwargs:
            kwargs["session"] = Session()
        return fn(*args, **kwargs)

    return wrapper


def with_timeout(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        timeout = kwargs.pop("timeout", None)
        print(timeout)
        return fn(*args, **kwargs)

    return wrapper


def with_deadline(fn):
    @functools.wraps(fn)
    def wrapper(*args, deadline=None, **kwargs):
        print(deadline)
        return fn(*args, **kwargs)

    return wrapper


class Counted:
    def __init__(self, fn):
        self.fn = fn
        self.calls = 0

    def __call__(self, *args, **kwargs):
        self.calls += 1
        return self.fn(*args, **kwargs)
"#;

const DECORATED_HELPERS: &str = r#"import functools
from contextlib import contextmanager

from external import outside
from pkg.model import Session
from pkg.decorators import (
    DEBUG,
    Counted,
    logged,
    method_logged,
    pass_session,
    provide_session,
    register,
    retry,
    traced,
    with_deadline,
    with_session,
    with_timeout,
)


def swap(fn):
    @functools.wraps(fn)
    def wrapper(a, b):
        return fn(b, a)

    return wrapper


@logged
def read_logged(item):
    return item.results


@logged
def write_logged(item):
    item.results = []


@retry(times=2)
def read_retried(item):
    return item.results


@register
def read_registered(item):
    return item.results


@traced
def read_traced(item):
    return item.results


@functools.lru_cache(maxsize=None)
def read_cached(item):
    return item.results


@contextmanager
def reading(item):
    yield item.results


@with_session
def read_session(session, item):
    return session.results


@with_session
def write_session(session, item):
    session.results = [1]


@pass_session
def read_passed(session, item):
    return session.results


@provide_session
def read_provided(item, session=None):
    return item.results


@with_timeout
def read_timed(item):
    return item.results


@with_deadline
def read_deadline(item):
    return item.results


@swap
def read_swapped(x, y):
    return x.results


@outside
def read_outside(item):
    return item.results


@retry
def read_retry_uncalled(item):
    return item.results


audited = retry(times=1)


@audited
def read_audited(item):
    return item.results


renewed = retry(times=1)


@renewed
def read_renewed(item):
    return item.results


renewed = with_session


if DEBUG:

    @traced
    def read_twice(item):
        return item.results

else:

    @logged
    def read_twice(item):
        return item.results


@Counted
def read_counted(item):
    return item.results


class Store:
    def logged(fn):
        def wrapper(self, *args, **kwargs):
            return fn(self, Session(), *args, **kwargs)

        return wrapper

    @logged
    def look(self, item, *rest):
        return item.results


class Tool:
    @method_logged
    def look(self, item):
        return item.results
"#;

const DECORATED_SCOPES: &str = r#"from pkg.helpers import (
    Store,
    Tool,
    logged,
    read_counted,
    read_audited,
    read_renewed,
    read_cached,
    read_deadline,
    read_logged,
    read_outside,
    read_passed,
    read_provided,
    read_registered,
    read_retried,
    read_retry_uncalled,
    read_session,
    read_swapped,
    read_timed,
    read_traced,
    read_twice,
    reading,
    write_logged,
    write_session,
)
from pkg.model import Parser, Session


def gate_logged(p: Parser):
    return read_logged(p)


def gate_retried(p: Parser):
    return read_retried(p)


def gate_registered(p: Parser):
    return read_registered(p)


def gate_traced(p: Parser):
    return read_traced(p)


def gate_cached(p: Parser):
    return read_cached(p)


def gate_reading(p: Parser):
    with reading(p) as results:
        return results


def gate_method(p: Parser, t: Tool):
    return t.look(p)


def gate_write_logged(p: Parser):
    write_logged(p)


def gate_session_read(p: Parser):
    return read_session(p)


def gate_session_write(p: Parser):
    write_session(p)


def gate_passed(p: Parser):
    return read_passed(p)


def gate_provided(p: Parser):
    return read_provided(p)


def gate_timed(p: Parser):
    return read_timed(p)


def gate_deadline(p: Parser):
    return read_deadline(p)


def gate_swapped(p: Parser, s: Session):
    return read_swapped(p, s)


def gate_outside(p: Parser):
    return read_outside(p)


def gate_retry_uncalled(p: Parser):
    return read_retry_uncalled(p)


def gate_audited(p: Parser):
    return read_audited(p)


def gate_renewed(p: Parser):
    return read_renewed(p)


def gate_twice(p: Parser):
    return read_twice(p)


def gate_counted(p: Parser):
    return read_counted(p)


def gate_store(p: Parser, s: Store):
    return s.look(p)


@logged
def _look_logged(item):
    return item.results


def gate_reexported(p: Parser):
    return _look_logged(p)


def _kept(fn):
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs)

    return wrapper


@_kept
def _look_kept(item):
    return item.results


def gate_same_module(p: Parser):
    return _look_kept(p)
"#;

#[test]
fn a_decorated_helper_takes_the_arguments_of_the_call_only_where_the_decorator_hands_them_on() {
    let p = Project::new("unattributed_decorated_helpers");
    p.write("pyproject.toml", PASSED_BOUNDARY);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", DECORATED_MODEL);
    p.write("pkg/decorators.py", DECORATORS);
    p.write("pkg/helpers.py", DECORATED_HELPERS);
    p.write("pkg/gates.py", DECORATED_SCOPES);
    // The first line of the body of `scope`, where it calls the helper.
    let line = |scope: &str| {
        let def = format!("def {scope}(");
        DECORATED_SCOPES
            .lines()
            .position(|l| l.starts_with(&def))
            .unwrap() as u64
            + 2
    };
    let report = |scope: &str, text: String| {
        (
            line(scope),
            "EFF201".to_owned(),
            format!("`{scope}` {text}"),
        )
    };
    let forbids = |scope: &str, does: &str, helper: &str| {
        let how = if does == "reads" {
            "by attribute"
        } else {
            "through a helper"
        };
        let text = format!(
            "{does} `pkg.model.Parser.results` ({how} via `pkg.{helper}`), which effect boundary `parse` forbids"
        );
        report(scope, text)
    };
    let unknown = |scope: &str, does: &str, helper: &str| {
        let text = format!(
            "{does} `results` on an object of unknown class (by attribute via `pkg.{helper}`), so effect boundary `parse` cannot tell what it does there"
        );
        report(scope, text)
    };
    let mut expected = vec![
        // Each decorator hands the helper the call's arguments: the object is the `Parser`.
        forbids("gate_logged", "reads", "helpers.read_logged"),
        forbids("gate_write_logged", "writes", "helpers.write_logged"),
        forbids("gate_retried", "reads", "helpers.read_retried"),
        forbids("gate_audited", "reads", "helpers.read_audited"),
        forbids("gate_registered", "reads", "helpers.read_registered"),
        forbids("gate_traced", "reads", "helpers.read_traced"),
        forbids("gate_twice", "reads", "helpers.read_twice"),
        forbids("gate_cached", "reads", "helpers.read_cached"),
        forbids("gate_reading", "reads", "helpers.reading"),
        forbids("gate_method", "reads", "helpers.Tool.look"),
        forbids("gate_reexported", "reads", "gates._look_logged"),
        forbids("gate_same_module", "reads", "gates._look_kept"),
        // A decorator may hand it other arguments: the class of the object is unknown.
        unknown("gate_session_read", "reads", "helpers.read_session"),
        unknown("gate_session_write", "writes", "helpers.write_session"),
        unknown("gate_passed", "reads", "helpers.read_passed"),
        unknown("gate_provided", "reads", "helpers.read_provided"),
        unknown("gate_timed", "reads", "helpers.read_timed"),
        unknown("gate_deadline", "reads", "helpers.read_deadline"),
        unknown("gate_swapped", "reads", "helpers.read_swapped"),
        unknown("gate_outside", "reads", "helpers.read_outside"),
        unknown(
            "gate_retry_uncalled",
            "reads",
            "helpers.read_retry_uncalled",
        ),
        // The module binds the name of the decorator twice.
        unknown("gate_renewed", "reads", "helpers.read_renewed"),
        unknown("gate_counted", "reads", "helpers.read_counted"),
        unknown("gate_store", "reads", "helpers.Store.look"),
    ];
    expected.sort();
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), expected);

    // Without `unresolved = "report"` the classes still decide the reads and writes the
    // decorators hand on. Only the accesses on an object of unknown class, where a decorator may
    // hand the helper other arguments, go unreported.
    p.write(
        "pyproject.toml",
        &PASSED_BOUNDARY.replace("unresolved = \"report\"\n", ""),
    );
    expected.retain(|r| !r.2.contains("cannot tell"));
    assert_eq!(expected.len(), 12);
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), expected);
}

/// A decorator of the catalog that offloads the call, and decorators of `def`s in a function,
/// which the function evaluates: a local binding of the name is not the module's decorator.
const DECORATOR_SCOPES: &str = r#"from asgiref.sync import sync_to_async

from pkg.model import Parser, Session


def register(fn):
    return fn


def inject(fn):
    def wrapper(*args, **kwargs):
        return fn(Session(), *args, **kwargs)

    return wrapper


@sync_to_async
def touch_offloaded(m):
    m.results = []


async def gate_offloaded(p: Parser):
    await touch_offloaded(p)


def gate_nested(p: Parser):
    @register
    def touch(m):
        m.results = []

    touch(p)


def gate_nested_local(p: Parser):
    register = inject

    @register
    def touch(m, *rest):
        m.results = []

    touch(p)
"#;

#[test]
fn a_decorator_is_the_object_the_scope_holding_the_def_reads() {
    let p = Project::new("unattributed_decorator_scopes");
    let boundary = PASSED_BOUNDARY.replace("unresolved = \"report\"\n", "");
    p.write("pyproject.toml", &boundary);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", DECORATED_MODEL);
    p.write("pkg/gates.py", DECORATOR_SCOPES);
    // The line `k` lines below the definition of `scope`.
    let line = |scope: &str, k: u64| {
        let def = format!("def {scope}(");
        DECORATOR_SCOPES
            .lines()
            .position(|l| l.contains(&def))
            .unwrap() as u64
            + 1
            + k
    };
    let writes = |scope: &str, k: u64, helper: &str| {
        (
            line(scope, k),
            "EFF201".to_owned(),
            format!(
                "`{scope}` writes `pkg.model.Parser.results` (through a helper via `pkg.gates.{helper}`), which effect boundary `parse` forbids"
            ),
        )
    };
    let expected = vec![
        writes("gate_offloaded", 1, "touch_offloaded"),
        writes("gate_nested", 5, "gate_nested.<locals>.touch"),
    ];
    assert_eq!(reported(&p, "pkg/gates.py", &["EFF201"]), expected);
}

fn check_helper_entries(p: &Project, targets: &str, expected: &[(u64, &str)]) -> Vec<Value> {
    p.write(
        "pyproject.toml",
        &format!(
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
unresolved = "report"
{targets}
"#
        ),
    );
    let (rc, out, err) = p.check(&["--output-format", "json"]);
    assert_eq!(rc, i32::from(!expected.is_empty()), "{out}{err}");
    let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
    let mut actual = ds
        .iter()
        .map(|d| (d["line"].as_u64().unwrap(), d["target"].as_str().unwrap()))
        .collect::<Vec<_>>();
    actual.sort_unstable();
    assert_eq!(actual, expected, "{out}");
    ds
}

#[test]
fn a_shared_key_survives_alternative_receivers_and_a_shorter_route_wins() {
    let p = Project::new("unattributed_key_routes");
    p.write(
        "m.py",
        r#"from typing import Protocol

class Host(Protocol):
    results: dict[str, int]

class Parser:
    results: dict[str, int]

class Other:
    results: dict[str, int]

def update(x, key):
    x.results[key] = 1

def literal(x):
    x.results["locked"] = 1

def relay(x):
    literal(x)

def gate_protocol(h: Host):
    update(h, "other")

def gate_pair(p: Parser, q: Other):
    update(p, "other")
    update(q, "other")

def gate_locked(h: Host):
    update(h, "locked")

def gate_second(p: Parser, q: Other):
    update(q, "locked")
    update(p, "locked")

def gate_mixed(p: Parser, q: Other):
    update(p, "other")
    update(q, "locked")

def gate_short(p: Parser):
    update(p, "locked")
    relay(p)

def typed(p: Parser):
    p.results["locked"] = 1

def via_typed(p):
    typed(p)

def gate_typed(p: Parser):
    via_typed(p)
    update(p, "locked")
"#,
    );
    let locked = r#"gate:m.Parser.results["locked"]"#;
    // `gate_mixed` passes the `Parser` only beside "other".
    let ds = check_helper_entries(
        &p,
        r#"forbid-writes = ['m.Parser.results["locked"]']"#,
        &[(29, locked), (33, locked), (40, locked), (51, locked)],
    );
    for d in &ds[2..] {
        assert_eq!(d["sites"], json!(2), "{d}");
        assert!(d["message"].as_str().unwrap().contains("via `m.update`"));
    }
}

/// An indirect attribute write can summarize both an entry store and a rebinding.
/// Only the store is judged by its key. The same rule applies through a property.
#[test]
fn helper_entries_use_the_backing_field_and_its_most_specific_target() {
    let p = Project::new("unattributed_entry_targets");
    p.write(
        "m.py",
        r#"class Parser:
    results: dict[str, int]

    @property
    def view(self):
        return self.results

    @property
    def computed(self):
        return {}

def store(x):
    x.results["locked"] = 1

def both(x):
    x.results = {}
    x.results["locked"] = 1

def property_store(x):
    x.view["locked"] = 1

def dynamic(x, key):
    x.view[key] = 1
    x.computed[key] = 1

def relay(x):
    store(x)

def gate_store(p: Parser):
    store(p)

def gate_both(p: Parser):
    both(p)

def gate_property(p: Parser):
    property_store(p)

def gate_dynamic(p: Parser, key):
    dynamic(p, key)

def gate_relay(p: Parser):
    relay(p)

def gate_other(p: Parser):
    dynamic(p, "other")
"#,
    );
    let field = "gate:m.Parser.results";
    let locked = r#"gate:m.Parser.results["locked"]"#;
    let both = r#"forbid-writes = ["m.Parser.results", 'm.Parser.results["locked"]']"#;
    check_helper_entries(
        &p,
        both,
        &[
            (30, locked),
            (33, field),
            (33, locked),
            (36, locked),
            (39, field),
            (42, locked),
            (45, field),
        ],
    );
    check_helper_entries(
        &p,
        &format!("{both}\nallow-writes = ['m.Parser.results[\"locked\"]']"),
        &[(33, field), (39, field), (45, field)],
    );
    // The entry allowance covers the stores. Only the helpers that also
    // change the field or an unknown key need a call allowance.
    check_helper_entries(
        &p,
        &format!(
            r#"{both}
allow-writes = ['m.Parser.results["locked"]']
allow-calls = ["m.both", "m.dynamic"]
unused-allowances = "error""#
        ),
        &[],
    );
    check_helper_entries(
        &p,
        r#"forbid-writes = ['m.Parser.results["locked"]']"#,
        &[
            (30, locked),
            (33, locked),
            (36, locked),
            (39, "gate:m.Parser.results[?]"),
            (42, locked),
        ],
    );
    check_helper_entries(
        &p,
        r#"forbid-writes = ['m.Parser.view["locked"]', 'm.Parser.computed["locked"]']"#,
        &[],
    );
}

/// Only the helper knows the key, and only its caller knows whose attribute it changes.
#[test]
fn an_untyped_receivers_entry_is_judged_on_the_route_that_passes_it() {
    let p = Project::new("unattributed_entry");
    let config = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-writes = ['m.Parser.results["locked"]']
unresolved = "report"
"#;
    p.write("pyproject.toml", config);
    p.write(
        "m.py",
        r#"class Parser:
    results: dict[str, int]

class Other:
    results: dict[str, int]

def update(x):
    x.results["locked"] = 1

def allowed(x):
    x.results["other"] = 1

def dynamic(x, k):
    x.results[k] = 1

def rebind(x):
    x.results = {}

def relay(x):
    update(x)

def gate_input(p: Parser):
    update(p)

def gate_other(p: Parser, q: Other):
    allowed(p)
    update(q)
    rebind(p)

def gate_dynamic(p: Parser):
    dynamic(p, "locked")

def gate_unknown(p: Parser, k):
    dynamic(p, k)

def gate_fresh():
    relay(Parser())

def gate_relay(p: Parser):
    relay(p)
"#,
    );
    let expected = [
        (23, "gate_input", "update"),
        (31, "gate_dynamic", "dynamic"),
        (40, "gate_relay", "relay"),
    ];
    let messages = reported(&p, "m.py", &["EFF201"]);
    assert_eq!(messages.len(), 4, "{messages:?}");
    for (line, scope, helper) in expected {
        let text = format!(
            "`{scope}` writes `m.Parser.results[\"locked\"]` (in place via `m.{helper}`), which effect boundary `gate` forbids"
        );
        assert!(
            messages.contains(&(line, "EFF201".into(), text)),
            "{messages:?}"
        );
    }
    assert!(
        messages
            .iter()
            .any(|(line, _, msg)| *line == 34 && msg.contains("under a key heki cannot tell")),
        "{messages:?}"
    );
    p.write(
        "pyproject.toml",
        &format!("{config}\nfresh-objects = \"report\"\n"),
    );
    assert!(
        reported(&p, "m.py", &["EFF201"])
            .iter()
            .any(|(line, _, msg)| {
                *line == 37 && msg.contains("writes `m.Parser.results[\"locked\"]`")
            })
    );
    p.write(
        "pyproject.toml",
        &format!("{config}\nallow-writes = ['m.Parser.results[\"locked\"]']\n"),
    );
    assert!(
        reported(&p, "m.py", &["EFF201"])
            .iter()
            .all(|(_, _, msg)| msg.contains("under a key heki cannot tell"))
    );
}

#[test]
fn a_read_through_a_helper_names_the_class_body_that_called_it() {
    let p = Project::new("unattributed_class_caller");
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.Gate*"]
forbid-reads = ["m.Node.value"]
unresolved = "report"
"#,
    )
    .write(
        "m.py",
        r#"class Node:
    value: int = 1

def peek(node):
    return node.value

def rows(node):
    yield node.value

def consume(items):
    return list(items)

class Gate:
    result = peek(Node())  # EFF201

class GateRows:
    result = consume(rows(Node()))  # EFF201
"#,
    );
    let (code, out, err) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{out}{err}");
    let reports: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(reports.len(), 2, "{out}");
    let direct = reports[0]["related"].as_array().unwrap();
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0]["line"], 14);
    assert_eq!(direct[0]["message"], "`Gate` calls `m.peek`");
    let iterated = reports[1]["related"].as_array().unwrap();
    assert_eq!(iterated.len(), 2);
    assert_eq!(iterated[0]["line"], 17);
    assert_eq!(iterated[0]["message"], "`GateRows` calls `m.consume`");
    assert_eq!(iterated[1]["message"], "`consume` calls `m.rows`");
}

#[test]
fn an_iterated_helper_changes_the_object_its_call_was_handed() {
    let p = Project::new("unattributed_generator");
    let config = r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-writes = ["m.Node.flag"]
unresolved = "report"
"#;
    p.write("pyproject.toml", config);
    p.write(
        "m.py",
        r#"class Node:
    flag: int

def rows(x):
    x.flag = 1
    yield 1

def consume(seq):
    return list(seq)

def gate(node: Node):
    consume(rows(node))

def gate_unused(node: Node):
    rows(node)
"#,
    );
    let messages = reported(&p, "m.py", &["EFF201"]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0].0, 12);
    assert!(
        messages[0].2.contains("writes `m.Node.flag`") && messages[0].2.contains("via `m.consume`"),
        "{messages:?}"
    );
    for allowed in ["consume", "rows"] {
        p.write(
            "pyproject.toml",
            &format!("{config}\nallow-calls = [\"m.{allowed}\"]\n"),
        );
        assert!(reported(&p, "m.py", &["EFF201"]).is_empty());
    }
    // With only the caller's indirect write, either hop can be the one that allowed it.
    let config = config.replace("unresolved = \"report\"", "unused-allowances = \"error\"");
    p.write("pyproject.toml", &config);
    assert_eq!(reported(&p, "m.py", &["EFF201"]), messages);
    for allowed in ["consume", "rows"] {
        p.write(
            "pyproject.toml",
            &format!("{config}\nallow-calls = [\"m.{allowed}\"]\n"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 0, "{stdout}{stderr}");
    }
    p.write(
        "pyproject.toml",
        &format!("{config}\nallow-calls = [\"m.consume\", \"m.gate_unused\"]\n"),
    );
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("entry `m.gate_unused`"), "{stderr}");
    assert!(!stderr.contains("entry `m.consume`"), "{stderr}");
}

#[test]
fn a_typed_relay_and_a_method_keyword_keep_the_containers_ownership() {
    let p = Project::new("unattributed_fresh_containers");
    let config = r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-writes = ['m.Parser.results["locked"]']
unresolved = "report"
"#;
    p.write("pyproject.toml", config);
    p.write(
        "m.py",
        r#"import copy

class Parser:
    def __init__(self):
        self.results: dict[str, int] = {}

def update(x):
    x.results["locked"] = 1

def relay(p: Parser):
    update(p)

def forward(p):
    relay(p)

class Store:
    @staticmethod
    def update(x):
        x.results["locked"] = 1

def gate_new():
    relay(Parser())

def gate_deep(p: Parser):
    forward(copy.deepcopy(p))

def gate_keyword():
    Store.update(x=Parser())

def gate_positional():
    Store.update(Parser())

def gate_shared(p: Parser):
    relay(copy.copy(p))

def gate_input(p: Parser):
    Store.update(x=p)

def gate_mixed(p: Parser):
    relay(Parser())
    relay(p)

seen: list[Parser] = []

def keep(p: Parser):
    seen.append(p)
    update(p)

def gate_kept():
    keep(Parser())

from typing import Protocol

class HasResults(Protocol):
    results: dict[str, int]

class Other:
    def __init__(self):
        self.results: dict[str, int] = {}

def through_protocol(p: HasResults):
    update(p)

def pass_other(p):
    through_protocol(p)

def gate_other():
    pass_other(Other())

def gate_protocol(p: HasResults):
    through_protocol(p)
"#,
    );
    let lines = || {
        reported(&p, "m.py", &["EFF201"])
            .into_iter()
            .map(|(line, _, msg)| {
                assert!(
                    msg.contains("writes `m.Parser.results[\"locked\"]`"),
                    "{msg}"
                );
                line
            })
            .collect::<Vec<_>>()
    };
    // The shallow copy shares the input's dictionary. Only the second call in
    // gate_mixed hands the relay an existing object.
    assert_eq!(lines(), [34, 37, 41, 50, 71]);
    p.write(
        "pyproject.toml",
        &format!("{config}\nfresh-objects = \"report\"\n"),
    );
    assert_eq!(lines(), [22, 25, 28, 31, 34, 37, 40, 50, 68, 71]);
}

#[test]
fn a_protocol_handed_to_a_helper_keeps_the_direct_contract_judgment() {
    let p = Project::new("unattributed_protocol");
    let code = r#"from typing import Protocol

class Host(Protocol):
    flag: int

class Node:
    flag: int

class Other:
    flag: int

def peek(x):
    return x.flag

def touch(x):
    x.flag = 1

def gate_peek(h: Host):
    return peek(h)

def gate_touch(h: Host):
    touch(h)

def gate_direct(h: Host):
    return h.flag

def gate_store(h: Host):
    h.flag = 1
"#;
    let more: String = (0..10)
        .map(|n| format!("\nclass C{n}:\n    flag: int\n"))
        .collect();
    for (extra, count) in [("", 1), (more.as_str(), 2)] {
        p.write("m.py", &format!("{code}{extra}"));
        for class in ["Node", "Host"] {
            p.write(
                "pyproject.toml",
                &format!(
                    r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-reads = ["m.{class}.flag"]
forbid-writes = ["m.{class}.flag"]
unresolved = "report"
"#
                ),
            );
            let (rc, out, err) = p.check(&["--output-format", "json"]);
            assert_eq!(rc, 1, "{out}{err}");
            let ds: Vec<Value> = serde_json::from_str(&out).unwrap();
            let targets = |name: &str| {
                let mut values = ds
                    .iter()
                    .filter(|d| d["qualname"] == name)
                    .map(|d| d["target"].as_str().unwrap())
                    .collect::<Vec<_>>();
                values.sort_unstable();
                values
            };
            assert_eq!(targets("gate_peek"), targets("gate_direct"), "{out}");
            assert_eq!(targets("gate_touch"), targets("gate_store"), "{out}");
            let reads = if class == "Host" { count } else { count - 1 };
            assert_eq!(targets("gate_peek").len(), reads, "{out}");
            if count == 2 {
                assert!(
                    targets("gate_peek").contains(&"gate:unresolved-reads:flag"),
                    "{out}"
                );
                assert!(
                    targets("gate_touch").contains(&"gate:unresolved-writes:flag"),
                    "{out}"
                );
            }
        }
    }
}

#[test]
fn the_shorter_read_route_can_run_through_an_untyped_parameter() {
    let p = Project::new("unattributed_shortest");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-reads = ["m.Node.flag"]
unresolved = "report"
"#,
    );
    p.write(
        "m.py",
        r#"class Node:
    flag: int

def peek(x):
    return x.flag

def typed(n: Node):
    return n.flag

def relay(n: Node):
    return typed(n)

def pass_on(x):
    return peek(x)

def gate(n: Node):
    relay(n)
    return peek(n)

def gate_other(n: Node):
    pass_on(n)
    return typed(n)
"#,
    );
    let messages = reported(&p, "m.py", &["EFF201"]);
    assert_eq!(messages.len(), 2, "{messages:?}");
    for ((line, _, msg), (expected, helper)) in messages.iter().zip([(18, "peek"), (22, "typed")]) {
        assert_eq!(*line, expected, "{messages:?}");
        assert!(msg.contains(&format!("via `m.{helper}`")), "{msg}");
    }
}

// A known and an unknown argument can reach the same helper, in either order.
// One unresolved member must leave a different, known member judged.
#[test]
fn a_boundary_follows_only_the_method_of_the_receiver_passed_on_that_route() {
    let p = Project::new("helper_method_receiver");
    p.write("pkg/__init__.py", "");
    let config = r#"[tool.heki.lint]
select = ["EFF201"]
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.gates.gate_*"]
forbid-writes = ["pkg.model.Parser.results"]
unresolved = "report"
fresh-objects = "allow"
"#;
    p.write(
        "pkg/model.py",
        r#"class Parser:
    results: list[int] = []

    def reset(self, key=None):
        self.results = []

    async def clear(self):
        self.results = []

    def consume(self):
        self.results = []
        yield 1

    def requires(self, key):
        self.results = []

    def named(self, *, key):
        self.results = []

    @staticmethod
    def static():
        Parser.results = []

    @classmethod
    def class_reset(cls):
        Parser.results = []

class Other:
    def reset(self):
        pass

class Parent:
    def reset(self):
        pass

class Child(Parent):
    def reset(self):
        Parser.results = []

class Shadow:
    def __init__(self, f):
        self.reset = f
    def reset(self):
        Parser.results = []
"#,
    );
    p.write(
        "pkg/helpers.py",
        r#"def call_it(x):
    x.reset()

def forward(x):
    call_it(x)

def both(x):
    x.reset()
    x.missing()

def uses_argument(x, *args, **kwargs):
    x.reset(1)
    x.reset(key=1)
    x.reset(*args)
    x.reset(**kwargs)

def uses_awaitable(x):
    x.clear()

async def waits(x):
    await x.clear()

def gen(x):
    x.consume()

def required(x):
    x.requires()

def keyword(x):
    x.named()

def static(x):
    x.static()

def via_class(x):
    x.class_reset()

def replaced(x, y):
    x = y
    x.reset()

def recursive(x):
    recursive(x)
    x.reset()

kept = []

def escape(x):
    kept.append(x)
    x.reset()
"#,
    );
    let gates = r#"import copy
from pkg import helpers
from pkg.model import Child, Other, Parent, Parser, Shadow

def gate_call(p: Parser):
    helpers.call_it(p)

def gate_forward(p: Parser):
    helpers.forward(p)

def gate_mixed(p: Parser, q):
    helpers.call_it(p)
    helpers.call_it(q)

def gate_mixed_again(p: Parser, q):
    helpers.call_it(q)
    helpers.call_it(p)

def gate_other(p: Other):
    helpers.call_it(p)

def gate_both(p: Parser):
    helpers.both(p)

def gate_arg(p: Parser):
    helpers.uses_argument(p)

def gate_unawaited(p: Parser):
    helpers.uses_awaitable(p)

async def gate_async(p: Parser):
    await helpers.waits(p)

def gate_gen(p: Parser):
    helpers.gen(p)

def gate_required(p: Parser):
    helpers.required(p)

def gate_keyword(p: Parser):
    helpers.keyword(p)

def gate_static(p: Parser):
    helpers.static(p)

def gate_class(p: Parser):
    helpers.via_class(p)

def gate_sub(p: Parent):
    helpers.call_it(p)

def gate_exact():
    helpers.call_it(Parent())

def gate_child():
    helpers.call_it(Child())

def gate_shadow(p: Shadow):
    helpers.call_it(p)

def gate_replaced(p: Parser, q):
    helpers.replaced(p, q)

def gate_new(p: Parser):
    helpers.call_it(copy.deepcopy(p))

def gate_escaped(p: Parser):
    helpers.escape(copy.deepcopy(p))

def gate_recursive(p: Parser):
    helpers.recursive(p)
"#;
    p.write("pkg/gates.py", gates);
    let reports = |settings: &str| {
        p.write("pyproject.toml", settings);
        let (code, out, err) = p.check(&["--output-format", "json"]);
        assert_eq!(code, 1, "{out}{err}");
        serde_json::from_str::<Vec<Value>>(&out).unwrap()
    };
    let found = reports(config);
    let sites = |rows: &[Value]| -> Vec<(u64, String)> {
        rows.iter()
            .map(|d| {
                (
                    d["line"].as_u64().unwrap(),
                    d["target"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let line = |name: &str, offset: u64| {
        let pattern = format!("def gate_{name}(");
        gates.lines().position(|l| l.contains(&pattern)).unwrap() as u64 + 1 + offset
    };
    let write = |scope: &str, offset| {
        (
            line(scope, offset),
            "gate:pkg.model.Parser.results".to_owned(),
        )
    };
    let unknown = |scope: &str, offset| (line(scope, offset), "gate:unresolved-calls".to_owned());
    let mut expected = vec![
        write("call", 1),
        write("forward", 1),
        write("mixed", 1),
        unknown("mixed", 2),
        unknown("mixed_again", 1),
        write("mixed_again", 2),
        write("both", 1),
        unknown("both", 1),
        unknown("arg", 1),
        write("async", 1),
        unknown("required", 1),
        unknown("keyword", 1),
        write("static", 1),
        write("class", 1),
        write("sub", 1),
        write("child", 1),
        unknown("shadow", 1),
        unknown("replaced", 1),
        write("escaped", 1),
        write("recursive", 1),
    ];
    expected.sort();
    let mut actual = sites(&found);
    actual.sort();
    assert_eq!(actual, expected);
    let unresolved = found
        .iter()
        .find(|d| d["qualname"] == "gate_both" && d["target"] == "gate:unresolved-calls")
        .unwrap();
    let calls = unresolved["unresolved_sites"].as_array().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["callee"], "missing");
    let args = found.iter().find(|d| d["qualname"] == "gate_arg").unwrap();
    let explicit = args["unresolved_sites"].as_array().unwrap();
    assert_eq!(explicit.len(), 4);
    assert!(explicit.iter().all(|site| site["callee"] == "reset"));
    let forwarded = found
        .iter()
        .find(|d| d["qualname"] == "gate_forward")
        .unwrap();
    let chain = forwarded["related"].as_array().unwrap();
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[2]["path"], "pkg/helpers.py");
    assert_eq!(chain[2]["line"], 2);
    assert_eq!(
        chain[2]["message"],
        "`call_it` calls `pkg.model.Parser.reset`"
    );
    let silent = reports(&config.replace("unresolved = \"report\"", ""));
    let writes: Vec<_> = expected
        .iter()
        .filter(|(_, key)| !key.ends_with("unresolved-calls"))
        .cloned()
        .collect();
    assert_eq!(sites(&silent), writes);
    for allowed in ["pkg.helpers.call_it", "pkg.model.Parser.reset"] {
        let permitted = reports(&format!("{config}allow-calls = [\"{allowed}\"]\n"));
        assert!(!permitted.iter().any(|d| d["qualname"] == "gate_forward"));
    }
    let strict =
        reports(&config.replace("fresh-objects = \"allow\"", "fresh-objects = \"report\""));
    assert!(sites(&strict).contains(&write("new", 1)));
}

#[test]
fn an_untyped_receivers_container_stays_fresh_until_an_alias_is_kept() {
    let p = Project::new("unattributed_parameter_alias");
    let config = r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate*"]
forbid-writes = ['m.Parser.results["early"]', 'm.Parser.results["locked"]']
unresolved = "report"
"#;
    let code = r#"class Parser:
    def __init__(self):
        self.results: dict[str, int] = {}

class Other:
    def __init__(self):
        self.results: dict[str, int] = {}

seen = []

def update(x, y):
    x.results["early"] = 1
    seen.append(y)
    x.results["locked"] = 1

def later(x, y):
    x.results["locked"] = 1
    seen.append(y)

def forward(a, b):
    update(a, b)

def maybe(x, y, publish):
    if publish:
        seen.append(y)
    x.results["locked"] = 1

def fill(x):
    x.results["locked"] = 1

def publish_then_fill(x):
    seen.append(x)
    fill(x)

def fill_then_publish(x):
    fill(x)
    seen.append(x)

def gate_published():
    publish_then_fill(Parser())  # EFF201

def gate_private():
    fill_then_publish(Parser())

def gate_guard_on():
    p = Parser()
    maybe(p, p, True)  # EFF201

def gate_guard_off():
    p = Parser()
    maybe(p, p, False)

def gate_alias():
    p = Parser()
    update(p, p)  # EFF201

def gate_after():
    p = Parser()
    later(p, p)

def gate_distinct():
    update(Parser(), Parser())

def gate_relay():
    p = Parser()
    forward(p, p)  # EFF201

def gate_mixed():
    update(Parser(), Parser())
    p = Parser()
    update(p, p)  # EFF201

def gate_other():
    update(Parser(), Parser())
    p = Other()
    update(p, p)
"#;
    p.write("pyproject.toml", config).write("m.py", code);
    let messages = reported(&p, "m.py", &["EFF201"]);
    let actual: Vec<_> = messages
        .iter()
        .map(|(line, code, message)| {
            assert!(
                message.contains(r#"writes `m.Parser.results["locked"]`"#),
                "{message}"
            );
            (*line, code.clone())
        })
        .collect();
    assert_eq!(actual, marked(code, &["EFF201"]), "{messages:?}");
}

/// Scopes reaching one helper with the same classes share what heki learns of it: a helper
/// state a scope found to hold nothing for the boundary is not walked again. Each scope still
/// reports what it reaches: a site an earlier scope also reached through the helper with another
/// class, a write to the object of its parameter it hands the helper, a body only a stub
/// declares, and the allowances it uses.
#[test]
fn scopes_sharing_helpers_each_report_what_they_reach() {
    let p = Project::new("unattributed_shared_helpers");
    let config = r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "views"
scopes = ["pkg.views.*"]
forbid-writes = ["pkg.model.Target.value", "pkg.state.COUNT", "pkg.state.LIMIT"]
allow-writes = ["pkg.state.LIMIT"]
unused-allowances = "error"

[[tool.heki.effect-boundaries]]
name = "listed"
scopes = ["pkg.listed.*"]
forbid-writes = ["pkg.model.Target.value"]
unresolved = "report"
"#;
    let model = r#"class Plain:
    value = 0

    def check(self):
        return self.value


class Counted:
    value = 0

    def check(self):
        return self.value


class Target:
    value = 0

    def check(self):
        return self.value
"#;
    let helpers = r#"from pkg import state, stubbed


def counts(x):
    x.check()
    state.COUNT = 1


def stores(x):
    x.value = 1


def look(x):
    x.check()


def look_on(x):
    x.check()
    look(x)


def through_stub(x):
    stubbed.go(x)
"#;
    let views = r#"from pkg import helpers, state
from pkg.model import Counted, Plain, Target


def first():
    helpers.counts(Plain())  # EFF201
    helpers.counts(Counted())
    helpers.stores(Plain())
    helpers.look_on(Plain())
    helpers.look_on(Counted())


def second(target: Target):
    helpers.look_on(Plain())
    helpers.look_on(Counted())
    helpers.counts(Counted())  # EFF201
    helpers.stores(target)  # EFF201
    state.LIMIT = 2
"#;
    let listed = r#"from pkg import helpers
from pkg.model import Plain


def one():
    helpers.through_stub(Plain())  # EFF201


def two():
    helpers.through_stub(Plain())  # EFF201
"#;
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", model)
        .write("pkg/state.py", "COUNT = 0\nLIMIT = 1\n")
        .write("pkg/stubbed.pyi", "def go(x) -> None: ...\n")
        .write("pkg/helpers.py", helpers)
        .write("pkg/views.py", views)
        .write("pkg/listed.py", listed);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    // The second scope uses the allowance.
    assert!(!stderr.contains("pkg.state.LIMIT"), "{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<(String, u64, String)> = (diags.iter())
        .map(|d| {
            let path = d["path"].as_str().unwrap().to_owned();
            (
                path,
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    let lines: Vec<(&str, u64)> = (found.iter()).map(|(p, l, _)| (p.as_str(), *l)).collect();
    let mut expected = Vec::new();
    for (path, text) in [("pkg/listed.py", listed), ("pkg/views.py", views)] {
        expected.extend(
            marked(text, &["EFF201"])
                .into_iter()
                .map(|(l, _)| (path, l)),
        );
    }
    assert_eq!(lines, expected, "{found:#?}");
    let message = |path: &str, line: u64| {
        let (_, _, text) = (found.iter())
            .find(|(p, l, _)| p == path && *l == line)
            .unwrap();
        text.clone()
    };
    let at = |text: &str, needle: &str| {
        text.lines().position(|l| l.contains(needle)).unwrap() as u64 + 1
    };
    assert!(
        message("pkg/views.py", at(views, "counts(Counted())  #"))
            .contains("writes `pkg.state.COUNT`"),
        "{found:#?}"
    );
    assert!(
        message("pkg/views.py", at(views, "stores(target)"))
            .contains("writes `pkg.model.Target.value`"),
        "{found:#?}"
    );
    for line in [6, 10] {
        assert!(
            message("pkg/listed.py", line)
                .contains("reaches a body only a stub declares (via `pkg.helpers.through_stub`)"),
            "{found:#?}"
        );
    }
}
