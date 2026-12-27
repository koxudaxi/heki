//! `write-owners` contracts whose targets name the attributes of a class by a wildcard, end to end
//! through the real binary: the value a `cached_property` keeps is a write of the attribute by its
//! getter, and with `unresolved = "report"` a constant `__dict__` key written on an object of
//! unknown class is one the class may get, whether or not a class has the name.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = r#"import functools
from functools import cached_property, cached_property as kept, lru_cache

from pydantic import computed_field
from werkzeug.utils import cached_property as web_cached


class Base:
    @cached_property
    def above(self):  # of no target class
        return 1


class Model(Base):
    known: int

    def __init__(self):
        self.known = 0

    @cached_property
    def total(self):  # writes total
        return 1

    @functools.cached_property
    def by_module(self):  # writes by_module
        return 1

    @kept
    def by_alias(self):  # writes by_alias
        return 1

    @web_cached
    def by_library(self):  # writes by_library
        return 1

    @computed_field
    @cached_property
    def as_field(self):  # writes as_field
        return 1

    @cached_property
    def _private(self):  # writes _private
        return 1

    @property
    def plain(self):
        return 1

    @lru_cache
    def memo(self):
        return 1

    def reads(self):
        return self._private + self.total


class Child(Model):
    @cached_property
    def below(self):  # writes below
        return 1


class Other:
    @cached_property
    def total(self):
        return 1


def shown(model: Model) -> int:
    return model.total + model._private
"#;

fn contract(keys: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT205\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"model\"\n{keys}\n"
    )
}

fn project(name: &str, keys: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &contract(keys))
        .write("pkg/__init__.py", "");
    for (rel, text) in files {
        p.write(rel, text);
    }
    p
}

fn reports(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "exit {code}: {stdout}{stderr}");
    assert!(!stderr.contains("error"), "{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `code qualname attribute` of each report, the attribute the last name the message quotes first
/// after its verb.
fn written(p: &Project) -> Vec<String> {
    let mut found: Vec<String> = (reports(p).iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let member = message.split('`').nth(3).unwrap();
            format!(
                "{} {} {}",
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                member.rsplit('.').next().unwrap()
            )
        })
        .collect();
    found.sort();
    found
}

/// What the comments `# writes <name>` on the `def` lines of [`MODEL`] say of the getters.
fn getters() -> Vec<String> {
    let mut class = "";
    let mut found = Vec::new();
    for line in MODEL.lines() {
        if let Some(rest) = line.strip_prefix("class ") {
            class = rest.split(['(', ':']).next().unwrap();
        }
        if let Some((_, name)) = line.split_once("# writes ") {
            found.push(format!("MUT201 {class}.{name} {name}"));
        }
    }
    found.sort();
    found
}

#[test]
fn a_cached_property_writes_the_attribute_a_wildcard_names() {
    let p = project(
        "wildcard_cached",
        r#"targets = [{ classes = "pkg.model.Model", attributes = "*" }]
allowed-writers = ["pkg.store.*"]"#,
        &[("pkg/model.py", MODEL)],
    );
    assert_eq!(written(&p), getters());
    let all = reports(&p);
    let total = (all.iter())
        .find(|d| d["qualname"] == "Model.total")
        .unwrap();
    // At the definition, whose decorator keeps the value.
    let line = MODEL.lines().position(|l| l.contains("def total")).unwrap();
    assert_eq!(total["line"].as_u64().unwrap() as usize, line, "{total}");
    assert_eq!(
        total["message"],
        "`Model.total` writes `pkg.model.Model.total` (the value its `cached_property` keeps) \
         outside the write owners of `model`: called from `pkg.model.Model.reads` (line 54) and \
         `pkg.model.shown` (line 70), which are not owners"
    );
    assert_eq!(
        total["help"],
        "leave the property out of the target with `exclude`, or name `pkg.model.Model.total` in \
         `allowed-writers`"
    );
}

#[test]
fn a_contract_that_allows_the_getter_reports_no_cached_property() {
    let every = r#"targets = [{ classes = "pkg.model.Model", attributes = "*" }]"#;
    let none: &[&str] = &[];
    let private: &[&str] = &["MUT201 Model._private _private"];
    let cases = [
        (
            "class",
            format!("{every}\nallowed-writers = [\"Model.*\", \"Child.*\"]"),
            none,
        ),
        (
            "receiver",
            format!("{every}\nallowed-writers = []\nown-receiver = \"allow\""),
            none,
        ),
        // Whoever reads them, only allowed code does.
        (
            "readers",
            r#"targets = [{ classes = "pkg.model.Model", attributes = ["total", "_*"] }]
allowed-writers = ["Model.reads", "pkg.model.shown"]"#
                .to_owned(),
            none,
        ),
        // Each function is judged by itself.
        (
            "lexical",
            r#"targets = [{ classes = "pkg.model.Model", attributes = ["total", "_*"] }]
allowed-writers = ["Model.reads", "pkg.model.shown"]
attribution = "lexical""#
                .to_owned(),
            private,
        ),
        // A name written out is the state the contract is about, filled by its getter.
        (
            "written_out",
            r#"targets = ["pkg.model.Model.total", "pkg.model.Model._private"]
allowed-writers = []"#
                .to_owned(),
            none,
        ),
        (
            "excluded",
            r#"targets = [{ classes = "pkg.model.Model", attributes = "*", exclude = [{ classes = "pkg.model.Model", attributes = ["[!_]*"] }] }]
allowed-writers = []"#
                .to_owned(),
            private,
        ),
        (
            "forbidden",
            format!("{every}\nforbidden-writers = [\"Model._*\"]"),
            private,
        ),
        // No reader of a property holds the lock for it.
        (
            "guarded",
            format!("{every}\nguarded-by = \"pkg.model.Model.known\""),
            none,
        ),
    ];
    for (name, keys, expected) in cases {
        let p = project(
            &format!("wildcard_cached_{name}"),
            &keys,
            &[("pkg/model.py", MODEL)],
        );
        let found: Vec<String> = (written(&p).into_iter())
            .filter(|w| !w.ends_with(" known"))
            .collect();
        assert_eq!(found, expected, "{name}");
    }
}

#[test]
fn the_contracts_message_comes_before_the_way_out_of_a_cached_property() {
    let p = project(
        "wildcard_cached_message",
        r#"targets = [{ classes = "pkg.model.Model", attributes = "_*" }]
forbidden-writers = ["pkg.*"]
message = "Keep derived values in the store.""#,
        &[("pkg/model.py", MODEL)],
    );
    let all = reports(&p);
    let [report] = &all[..] else {
        panic!("{all:?}");
    };
    assert_eq!(
        report["help"],
        "Keep derived values in the store. Leave the property out of the target with `exclude`"
    );
}

const STATE: &str = r#"from typing import Any


class Model:
    def __init__(self):
        self.known = 0


class Other:
    def __init__(self):
        self.elsewhere = 0
"#;

const WRITERS: &str = r#"from pkg.state import Other


def item(obj):
    obj.__dict__["added"] = 1


def of_vars(obj):
    vars(obj)["added"] = 1


def through_alias(obj):
    namespace = obj.__dict__
    namespace["added"] = 1


def update(obj):
    obj.__dict__.update(added=1)


def removes(obj):
    obj.__dict__.pop("added", None)


def in_a_loop(objects):
    for obj in objects:
        obj.__dict__["added"] = 1


def of_another_class(obj):
    obj.__dict__["elsewhere"] = 1


def assigns(obj):
    obj.added = 1


def by_setattr(obj):
    setattr(obj, "added", 1)


def known(obj):
    obj.__dict__["known"] = 1


def left_out(obj):
    obj.__dict__["_mark"] = 1


def only_of_others(obj):
    obj.__dict__["added"] = 1


def reads(obj):
    return obj.__dict__["added"], dict(obj.__dict__)


def typed(other: Other):
    other.__dict__["added"] = 1


def caller():
    only_of_others(Other())


def owner(obj):
    obj.__dict__["added"] = 1
"#;

fn state_project(name: &str, unresolved: &str, targets: &str) -> Project {
    let keys = format!(
        "targets = {targets}\nallowed-writers = [\"Model.*\", \"pkg.writers.owner\"]\n{unresolved}"
    );
    project(
        name,
        &keys,
        &[("pkg/state.py", STATE), ("pkg/writers.py", WRITERS)],
    )
}

const EXCEPT_MARK: &str =
    r#"[{ classes = "pkg.state.Model", attributes = "*", exclude = ["Model._mark"] }]"#;

#[test]
fn a_new_dict_key_on_an_object_of_unknown_class_may_be_one_of_a_wildcard() {
    let p = state_project("wildcard_keys", "unresolved = \"report\"", EXCEPT_MARK);
    assert_eq!(
        written(&p),
        [
            "MUT205 in_a_loop added",
            "MUT205 item added",
            "MUT205 known known",
            "MUT205 of_another_class elsewhere",
            "MUT205 of_vars added",
            "MUT205 removes added",
            "MUT205 through_alias added",
            "MUT205 update added",
        ]
    );
    let all = reports(&p);
    let item = all.iter().find(|d| d["qualname"] == "item").unwrap();
    assert!(
        item["message"].as_str().unwrap().starts_with(
            "`item` writes `added` (as a `__dict__` item) on an object of unknown class outside"
        ),
        "{item}"
    );
}

#[test]
fn a_new_dict_key_is_none_of_a_written_out_name_or_another_mode() {
    let known = ["MUT205 known known"];
    let modes = [
        ("default", "", EXCEPT_MARK),
        ("unique", "unresolved = \"unique\"", EXCEPT_MARK),
        (
            "written_out",
            "unresolved = \"report\"",
            r#"["pkg.state.Model.known"]"#,
        ),
        (
            "other_glob",
            "unresolved = \"report\"",
            r#"[{ classes = "pkg.state.Model", attributes = "k*" }]"#,
        ),
    ];
    for (name, unresolved, targets) in modes {
        let p = state_project(&format!("wildcard_keys_{name}"), unresolved, targets);
        assert_eq!(written(&p), known, "{name}");
    }
    let p = state_project("wildcard_keys_ignore", "unresolved = \"ignore\"", EXCEPT_MARK);
    assert_eq!(written(&p), Vec::<String>::new());
}

#[test]
fn an_exclude_entry_naming_only_such_a_key_is_no_entry_that_matches_nothing() {
    let warned = |keys: &str, targets: &str| {
        let p = state_project("wildcard_keys_entry", keys, targets);
        let (_, _, stderr) = p.check(&["--extend-select", "MUT203"]);
        stderr.matches("has an `exclude` entry").count()
    };
    let report = "unresolved = \"report\"";
    assert_eq!(warned(report, EXCEPT_MARK), 0);
    // No code writes the name.
    let gone = EXCEPT_MARK.replace("_mark", "_gone");
    assert_eq!(warned(report, &gone), 1);
    // The glob does not match it.
    let of_public = EXCEPT_MARK.replace("\"*\"", "\"[!_]*\"");
    assert_eq!(warned(report, &of_public), 1);
    // Another contract over the same targets.
    let reads = |targets: &str| {
        format!(
            "{report}\n\n[[tool.heki.read-owners]]\ntargets = {targets}\nallowed-readers = [\"pkg.*\"]"
        )
    };
    assert_eq!(warned(&reads(EXCEPT_MARK), EXCEPT_MARK), 0);
    assert_eq!(warned(&reads(&gone), EXCEPT_MARK), 1);
}
