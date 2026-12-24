//! `MUT115` (`shallow-copy-nested-mutation`) end to end: its exact claim (the function changes in
//! place an object below a shallow copy it made of state that outlives the call, which the
//! copied value held there), one counterexample per premise of that claim, the shapes that are
//! no report at all, and the changes made through helpers.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT115", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(line, exact)` of every `MUT115` report of `path`: whether its message states the exact
/// claim ("shares") or the heuristic one ("may share").
fn claims(diags: &[Value], path: &str) -> Vec<(u64, bool)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "MUT115" && d["path"] == path)
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(message.contains("shallow copy"), "{message}");
            (d["line"].as_u64().unwrap(), !message.contains("may share"))
        })
        .collect()
}

/// The shapes of datamodel-code-generator's issue (a `model_copy()` sharing the field's
/// aliases and data type), and its correct code, each a function of its own.
const COPIES: &str = r#"from __future__ import annotations

import copy

from pydantic import BaseModel


class DataType(BaseModel):
    type: str
    data_types: list[DataType] = []


class Field(BaseModel):
    name: str
    data_type: DataType
    validation_aliases: list[str] = []


class Node:
    def __init__(self) -> None:
        self.children: list[Node] = []


def with_alias(field: Field, alias: str) -> Field:
    copied = field.model_copy()
    copied.validation_aliases.append(alias)
    return copied


def retyped(field: Field) -> Field:
    copied = field.model_copy()
    copied.data_type.type = "int"
    return copied


def with_base(options: dict[str, list[str]], base: str) -> dict[str, list[str]]:
    result = options.copy()
    result["bases"].append(base)
    return result


def deeper(layers: dict[str, dict[str, int]]) -> dict[str, dict[str, int]]:
    result = dict(layers)
    result["top"]["depth"] += 1
    return result


def adopted(node: Node, child: Node) -> Node:
    clone = copy.copy(node)
    clone.children.append(child)
    return clone


def rebound(field: Field, alias: str) -> Field:
    copied = field.model_copy()
    copied.validation_aliases = [*field.validation_aliases, alias]
    copied.validation_aliases.append("again")
    return copied


def updated(field: Field, alias: str) -> Field:
    copied = field.model_copy(update={"validation_aliases": [*field.validation_aliases, alias]})
    copied.validation_aliases.append("again")
    return copied


def deep(field: Field, alias: str) -> Field:
    copied = field.model_copy(deep=True)
    copied.validation_aliases.append(alias)
    return copied


def marked(field: Field) -> Field:
    copied = field.model_copy()
    copied.__dict__["_marker"] = True
    return copied


def top_level(options: dict[str, list[str]]) -> dict[str, list[str]]:
    result = options.copy()
    result["bases"] = [*result["bases"], "Extra"]
    result["other"] = []
    return result


def replaced_entries(properties: dict[str, Field], alias: str) -> dict[str, Field]:
    copied = properties.copy()
    for name, value in properties.items():
        copied[name] = value.model_copy(update={"validation_aliases": [alias]})
    return copied


def counted(totals: dict[str, int]) -> dict[str, int]:
    counts = dict(totals)
    counts["seen"] += 1
    return counts
"#;

#[test]
fn mut115_states_its_claim_on_the_issue_shapes_and_leaves_the_correct_code_alone() {
    let p = Project::new("mut115_issue_shapes");
    p.write("pkg/__init__.py", "")
        .write("pkg/copies.py", COPIES);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/copies.py"),
        vec![(26, true), (32, true), (38, true), (44, true), (50, true)],
        "{diags:#?}"
    );
    let message = diags[0]["message"].as_str().unwrap();
    assert_eq!(
        message,
        "`with_alias` changes in place an object that its shallow copy of `field` (`model_copy()`, line 25) shares with `field`"
    );
    // The copy call is a related location.
    assert_eq!(diags[0]["related"][0]["line"], 25, "{:#}", diags[0]);
}

/// More copies: the constructors, the unpacking displays, a slice, `get`, a copy of an
/// attribute of `self`, of a global, and of an item of a parameter, all exact; and an item below
/// an item, heuristic.
const MORE_COPIES: &str = r#"from typing import Any

DEFAULTS: dict[str, list[str]] = {"tags": []}


class Holder:
    def __init__(self) -> None:
        self.options: dict[str, list[str]] = {}

    def extended(self, tag: str) -> dict[str, list[str]]:
        result = dict(self.options)
        result["tags"].append(tag)
        return result


def listed(rows: list[list[int]]) -> list[list[int]]:
    copied = list(rows)
    copied[0].append(1)
    return copied


def unpacked(options: dict[str, list[str]]) -> dict[str, list[str]]:
    merged = {**options}
    merged["tags"].clear()
    return merged


def starred(rows: list[list[int]]) -> list[list[int]]:
    copied = [*rows]
    copied[0].extend([1])
    return copied


def sliced(rows: list[list[int]]) -> list[list[int]]:
    copied = rows[:]
    copied[-1].pop()
    return copied


def got(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    copied.get("tags").append("x")


def nested(tree: dict[str, dict[str, list[int]]]) -> None:
    copied = tree.copy()
    copied["a"]["b"].append(1)


def from_global() -> dict[str, list[str]]:
    copied = DEFAULTS.copy()
    copied["tags"].append("x")
    return copied


def of_an_item(groups: list[dict[str, list[str]]]) -> dict[str, list[str]]:
    copied = groups[0].copy()
    copied["tags"].append("x")
    return copied


def in_place_operator(options: dict[str, list[str]]) -> None:
    copied = dict(options)
    copied["tags"] += ["x"]
"#;

#[test]
fn mut115_copies_the_builtin_containers_and_reads_their_items_exactly() {
    let p = Project::new("mut115_more_copies");
    p.write("pkg/__init__.py", "")
        .write("pkg/more.py", MORE_COPIES);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/more.py"),
        vec![
            (12, true),
            (18, true),
            (24, true),
            (30, true),
            (36, true),
            (42, true),
            // Code reaching the dict the copy shares may have replaced the list below it.
            (47, false),
            (52, true),
            (58, true),
            (64, true),
        ],
        "{diags:#?}"
    );
}

/// One counterexample per premise of the exact claim: each function keeps every premise but
/// one, and its report is heuristic.
const STRIPPED: &str = r#"import copy
import dataclasses
from dataclasses import dataclass


class Copied:
    def __init__(self) -> None:
        self.children: list[int] = []

    def __copy__(self):
        new = Copied()
        new.children = list(self.children)
        return new


class Guarded:
    def __init__(self) -> None:
        self.children: list[int] = []
        self._name = ""

    @property
    def name(self) -> str:
        return self._name

    @name.setter
    def name(self, value: str) -> None:
        self._name = value


class Configured:
    @property
    def options(self) -> dict[str, list[str]]:
        return {"tags": []}


@dataclass
class Point:
    tags: list[str]


def add(rows: list[int]) -> None:
    rows.append(1)


def rebuild(options):
    options["tags"] = []


# Shallow copy: the class copies itself.
def own_copy_hook(node: Copied) -> None:
    clone = copy.copy(node)
    clone.children.append(1)


# Shallow copy: a copy heki does not state level by level.
def replaced(point: Point) -> None:
    moved = dataclasses.replace(point)
    moved.tags.append("x")


# Borrowed original: the copied value is the function's own on one path.
def own_on_one_path(options: dict[str, list[str]], flag: bool) -> None:
    source = options if flag else {"tags": []}
    copied = source.copy()
    copied["tags"].append("x")


# Borrowed original: a property's value may be a new object.
def property_value(holder: Configured) -> None:
    copied = holder.options.copy()
    copied["tags"].append("x")


# Still shared: rebound on one branch only.
def rebound_on_one_branch(options: dict[str, list[str]], flag: bool) -> None:
    copied = options.copy()
    if flag:
        copied["tags"] = []
    copied["tags"].append("x")


# Still shared: the copy reaches a helper first.
def handed_first(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    print(copied)
    rebuild(copied)
    copied["tags"].append("x")


# Changed below the copy: an attribute store may run a property's setter.
def property_store(guards: dict[str, Guarded]) -> None:
    copied = guards.copy()
    copied["a"].name = "x"


# Changed below the copy: a helper the object is handed to makes the change.
def through_a_helper(options: dict[str, list[int]]) -> None:
    copied = options.copy()
    add(copied["a"])
"#;

/// The counterexamples a project subclass of a builtin container makes, each in a project of
/// its own: one replacing the copying method (Shallow copy), one replacing the changing method
/// (Changed below the copy), as a value annotated with the builtin may be one (R2).
const COPYING_SUBCLASS: &str = r#"class Counting(dict):
    def copy(self):
        return {k: list(v) for k, v in self.items()}


def subclass_copy(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    copied["tags"].append("x")
"#;

const CHANGING_SUBCLASS: &str = r#"class Quiet(list):
    def append(self, x):
        pass


def subclass_change(groups: dict[str, list[int]]) -> None:
    copied = groups.copy()
    copied["a"].append(1)
"#;

#[test]
fn mut115_leaves_open_each_premise_heki_cannot_establish() {
    let p = Project::new("mut115_stripped");
    p.write("pkg/__init__.py", "")
        .write("pkg/stripped.py", STRIPPED);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/stripped.py"),
        vec![
            (52, false),
            (58, false),
            (65, false),
            (71, false),
            (79, false),
            (87, false),
            (93, false),
            (99, false),
        ],
        "{diags:#?}"
    );
    for (name, source, line) in [
        ("mut115_copying_subclass", COPYING_SUBCLASS, 8),
        ("mut115_changing_subclass", CHANGING_SUBCLASS, 8),
    ] {
        let p = Project::new(name);
        p.write("pkg/__init__.py", "").write("pkg/sub.py", source);
        let diags = diagnostics(&p);
        assert_eq!(
            claims(&diags, "pkg/sub.py"),
            vec![(line, false)],
            "{diags:#?}"
        );
    }
}

/// The class whose instance a copy holds, the holder, and the change below the copy. `HOOK` is
/// a `__setattr__` that runs code once a shape binds it on the class.
const HELD_CHANGE: &str = r#"

class Holder:
    def __init__(self) -> None:
        self.child = Child()


def changed(h: Holder) -> None:
    c = copy.copy(h)
    c.child.x = 2
"#;

const HOOK: &str = r#"def hook(self, name, value):
    print(name, value)
    object.__setattr__(self, name, value)


"#;

const PLAIN_CHILD: &str = r#"

class Child:
    def __init__(self) -> None:
        self.x = 1
"#;

/// `(project, files besides pkg/child.py, pkg/child.py before the holder, exact)`.
type Shape = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
    bool,
);

/// A hook bound on the class after its body leaves the claim open, wherever heki reads the store:
/// after the class statement, in another module, in a function handed the class, a class
/// decorator, or an `__init_subclass__`. A class no store binds a hook on keeps it, also when a
/// decorator outside the project decorates it or a call or a closure is handed it (R1: code heki
/// does not read binds none). A store under a name of unknown value binds no hook (R1: a special
/// method is installed under its own name), also when the name it is handed is one
/// (`unknown_name_in_a_class_method`).
const BOUND_AFTER_BODY: &[Shape] = &[
    (
        "decorator",
        &[],
        "import copy\n\n\ndef register(cls):\n    cls.__setattr__ = hook\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "decorator_elsewhere",
        &[(
            "pkg/hooks.py",
            "def hook(self, name, value):\n    print(name, value)\n\n\ndef register(cls):\n    cls.__setattr__ = hook\n    return cls\n",
        )],
        "import copy\n\nfrom pkg.hooks import register\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "library_decorator",
        &[],
        "import copy\n\nimport ext\n\n\n@ext.auto\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "called_library_decorator",
        &[],
        "import copy\n\nfrom ext import deconstructible\n\n\n@deconstructible(path=\"pkg.child.Child\")\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_handing_the_class_on",
        &[],
        "import abc\nimport copy\n\n\ndef register(cls):\n    abc.update_abstractmethods(cls)\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_reading_the_class_through_calls",
        &[],
        "import copy\nimport inspect\n\n\ndef register(cls):\n    print(vars(cls), inspect.getmro(cls), issubclass(cls, object))\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "init_subclass_reading_the_class_through_calls",
        &[],
        "import copy\nimport inspect\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        for name in vars(cls):\n            print(name)\n        print(inspect.getmro(cls), issubclass(cls, Base))\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_closure",
        &[],
        "import copy\n\nHANDLERS = []\n\n\ndef register(cls):\n    def describe(self):\n        return cls.__name__\n\n    cls.describe = describe\n    HANDLERS.append(lambda: cls)\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_closure_storing_the_hook",
        &[],
        "import copy\n\n\ndef register(cls):\n    def install():\n        cls.__setattr__ = hook\n\n    install()\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "setattr_after",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\nsetattr(Child, \"__setattr__\", hook)\n",
        false,
    ),
    (
        "store_after",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\nChild.__setattr__ = hook\n",
        false,
    ),
    (
        "store_elsewhere",
        &[(
            "pkg/patch.py",
            "from pkg.child import Child\n\n\ndef hook(self, name, value):\n    print(name, value)\n\n\nChild.__setattr__ = hook\n",
        )],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "helper_handed_the_class",
        &[],
        "import copy\n\n\ndef install(target):\n    target.__setattr__ = hook\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\ninstall(Child)\n",
        false,
    ),
    (
        "constant_name_in_a_class_method",
        &[],
        "import copy\n\nNAME = \"__setattr__\"\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n    @classmethod\n    def install(cls):\n        setattr(cls, NAME, hook)\n\n\nChild.install()\n",
        false,
    ),
    (
        "name_built_in_another_scope",
        &[],
        "import copy\n\nNAME = \"__set\" + \"attr__\"\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n    @classmethod\n    def install(cls):\n        setattr(cls, NAME, hook)\n\n\nChild.install()\n",
        true,
    ),
    (
        "unknown_name_in_a_class_method",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n    @classmethod\n    def install(cls, name, f):\n        setattr(cls, name, f)\n\n\nChild.install(\"__setattr__\", hook)\n",
        true,
    ),
    (
        "concatenated_name",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\nsetattr(Child, \"__set\" + \"attr__\", hook)\n",
        false,
    ),
    (
        "concatenation_grouped_to_the_left",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\nsetattr(Child, \"__\" + \"set\" + \"attr__\", hook)\n",
        false,
    ),
    (
        "fstring_name",
        &[(
            "pkg/patch.py",
            "def install(target, kind, f):\n    setattr(target, f\"__{kind}attr__\", f)\n",
        )],
        "import copy\n",
        false,
    ),
    (
        "percent_name",
        &[(
            "pkg/patch.py",
            "def install(target, kind, f):\n    setattr(target, \"__%sattr__\" % kind, f)\n",
        )],
        "import copy\n",
        false,
    ),
    (
        "format_name",
        &[(
            "pkg/patch.py",
            "def install(target, kind, f):\n    setattr(target, \"__{}attr__\".format(kind), f)\n",
        )],
        "import copy\n",
        false,
    ),
    (
        "unknown_name_on_a_type",
        &[(
            "pkg/patch.py",
            "def install(target: type, name, f):\n    setattr(target, name, f)\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "init_subclass_constant_name",
        &[],
        "import copy\n\nNAME = \"__setattr__\"\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        setattr(cls, NAME, hook)\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "init_subclass_storing_the_hook",
        &[],
        "import copy\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        cls.__setattr__ = hook\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "init_subclass_helper",
        &[],
        "import copy\n\n\ndef install(target):\n    target.__setattr__ = hook\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        install(cls)\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "unnamed_store_elsewhere",
        &[(
            "pkg/fill.py",
            "def fill(target, values):\n    for name, value in values.items():\n        setattr(target, name, value)\n",
        )],
        "import copy\n",
        true,
    ),
    ("no_hook", &[], "import copy\n", true),
    (
        "built_names_of_no_hook",
        &[(
            "pkg/patch.py",
            "def install(target, name, value):\n    key = f\"__attr_{name}\"\n    alias = key\n    setattr(target, alias, value)\n    setattr(target, str(name) + \"_changed\", value)\n    setattr(target, \"%s_x%%\" % name, value)\n    setattr(target, \"%(name)-4s_y\" % {\"name\": name}, value)\n    setattr(target, \"{:{w}}_display{{}}\".format(name, w=3), value)\n    setattr(target, \"get_\" + name + \"_now\", value)\n    setattr(target, \"plain\".format(), value)\n    setattr(target, f\"{name}\" f\"_{name}_cached\", value)\n    setattr(target, f\"{name}\" \"_kept\", value)\n    for key in (\"alpha\", \"beta\"):\n        setattr(target, key, value)\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "built_name_on_self",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n    def keep(self, n, v):\n        setattr(self, f\"__attr_{n}\", v)\n",
        true,
    ),
    (
        "unknown_name_on_instances",
        &[(
            "pkg/fill.py",
            "import argparse\nimport types\n\nimport pkg\n\n\ndef fill(target: argparse.Namespace, values):\n    ns = types.SimpleNamespace()\n    for name, value in values.items():\n        setattr(ns, name, value)\n        setattr(target, name, value)\n        setattr(pkg, name, value)\n\n\nclass Logged:\n    def __setattr__(self, name, value):\n        print(name)\n        super().__setattr__(name, value)\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "dataclass",
        &[],
        "import copy\nfrom dataclasses import dataclass\n\n\n@dataclass\nclass Child:\n    x: int = 1\n",
        true,
    ),
    (
        "frozen_dataclass",
        &[],
        "import copy\nimport dataclasses\n\n\n@dataclasses.dataclass(frozen=True)\nclass Child:\n    x: int = 1\n",
        true,
    ),
    (
        "known_decorators",
        &[],
        "import copy\nimport functools\nfrom typing import final\n\n\n@final\n@functools.total_ordering\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n    def __lt__(self, other):\n        return False\n",
        true,
    ),
    (
        "decorator_reading_the_class",
        &[],
        "import copy\n\nREGISTRY = {}\n\n\ndef register(cls):\n    print(cls.__name__)\n    REGISTRY[cls.__name__] = cls\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "init_subclass_registering",
        &[],
        "import copy\n\nREGISTRY = {}\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        REGISTRY[cls.__name__] = cls\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "init_subclass_storing_attributes",
        &[],
        "import copy\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        cls.keys = (\"kind\",)\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_storing_attributes",
        &[],
        "import copy\n\n\ndef register(cls):\n    cls.registered = True\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "descriptor_slot_name",
        &[(
            "pkg/props.py",
            "class cached_property:\n    def __init__(self, func):\n        self.func = func\n        self.slot_name = f\"_cache_{func.__name__}\" if func else func\n\n    def __set__(self, obj, value):\n        setattr(obj, self.slot_name, value)\n\n    def __get__(self, obj, owner=None):\n        value = self.func(obj)\n        object.__setattr__(obj, self.func.__name__, value)\n        return value\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "defaults_from_a_mapping",
        &[(
            "pkg/transport.py",
            "def establish_connection(conninfo, defaults):\n    for name, default_value in defaults.items():\n        if getattr(conninfo, name, None) is None:\n            setattr(conninfo, name, default_value)\n    return conninfo\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "name_read_from_data",
        &[(
            "pkg/options.py",
            "def handle_src(option, opt_str, value, parser):\n    setattr(parser.values, option.dest, value)\n\n\nclass Animation:\n    def __init__(self, obj, attribute, value):\n        self.obj = obj\n        self.attribute = attribute\n        self.value = value\n\n    def __call__(self):\n        setattr(self.obj, self.attribute, self.value)\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "class_attributes_restored",
        &[(
            "pkg/testing.py",
            "def isolated(cls, values):\n    saved = {name: getattr(cls, name) for name in values}\n    for name, value in values.items():\n        setattr(cls, name, value)\n    for name in saved:\n        setattr(cls, name, saved[name])\n",
        )],
        "import copy\n",
        true,
    ),
    (
        "init_subclass_setattr_by_name",
        &[],
        "import copy\n\n\nclass Base:\n    def __init_subclass__(cls, **kwargs):\n        super().__init_subclass__(**kwargs)\n        if (old := cls.__dict__.get(\"old\")) is not None:\n            setattr(cls, \"new\", old)\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_filling_the_class",
        &[],
        "import copy\n\nTABLE = {\"kind\": \"child\"}\n\n\ndef register(cls):\n    for name, value in TABLE.items():\n        setattr(cls, name, value)\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        true,
    ),
    (
        "decorator_setattr_hook",
        &[],
        "import copy\n\n\ndef register(cls):\n    setattr(cls, \"__setattr__\", hook)\n    return cls\n\n\n@register\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n",
        false,
    ),
    (
        "unrelated_name",
        &[],
        "import copy\n\n\nclass Child:\n    def __init__(self) -> None:\n        self.x = 1\n\n\nsetattr(Child, \"other\", 3)\n",
        true,
    ),
];

#[test]
fn mut115_leaves_open_a_hook_bound_on_the_class_after_its_body() {
    for (name, files, child, exact) in BOUND_AFTER_BODY {
        let p = Project::new(&format!("mut115_after_body_{name}"));
        p.write("pkg/__init__.py", "");
        for (path, text) in *files {
            p.write(path, text);
        }
        let hook = if child.contains("hook") { HOOK } else { "" };
        let plain = if child.contains("class Child") {
            ""
        } else {
            PLAIN_CHILD
        };
        let source = format!("{hook}{child}{plain}{HELD_CHANGE}");
        p.write("pkg/child.py", &source);
        let line = source
            .lines()
            .position(|l| l == "    c.child.x = 2")
            .unwrap()
            + 1;
        let diags = diagnostics(&p);
        assert_eq!(
            claims(&diags, "pkg/child.py"),
            vec![(line as u64, *exact)],
            "{name}: {diags:#?}"
        );
    }
}

/// A comprehension over the copy only iterates it, as a `for` loop does, also before 3.12, where
/// it is a function of its own called with the copy: the copy reaches no other code, so the
/// change below it is a change of what the copied value holds.
const ITERATED_BY_COMPREHENSIONS: &str = r#"def listed(options: dict[str, list[str]], base: str) -> list[str]:
    result = options.copy()
    names = [k for k in result]
    result["bases"].append(base)
    return names


def generated(options: dict[str, list[str]], base: str) -> list[str]:
    result = options.copy()
    names = sorted(k for k in result)
    result["bases"].append(base)
    return names


def captured(options: dict[str, list[str]], base: str) -> list[object]:
    result = options.copy()
    names = [result.pop(k) for k in list(result)]
    result["bases"].append(base)
    return names
"#;

#[test]
fn mut115_reads_a_comprehension_over_the_copy_as_an_iteration() {
    let p = Project::new("mut115_comprehensions");
    p.write("pkg/__init__.py", "")
        .write("pkg/comprehensions.py", ITERATED_BY_COMPREHENSIONS);
    for version in ["py311", "py312"] {
        let (code, stdout, stderr) = p.check(&[
            "--select",
            "MUT115",
            "--output-format",
            "json",
            "--target-version",
            version,
        ]);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        // The copy a comprehension's body changes (`pop`) may hold another object there.
        assert_eq!(
            claims(&diags, "pkg/comprehensions.py"),
            vec![(4, true), (11, true), (18, false)],
            "{version}: {diags:#?}"
        );
    }
}

/// What is no report at all: a change of the copy itself, a copy of a value the function made,
/// a deep copy, the elements of an iteration over the copy, a level rebound before the change
/// on every path, a memo filled on the shared object, and a lazy initialization of it that sets
/// a flag, in the function or in a method.
const NO_REPORT: &str = r#"import copy


def own_copy(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    copied["tags"] = []
    copied.clear()


def made_here() -> None:
    options = {"tags": []}
    copied = options.copy()
    copied["tags"].append("x")


def deep_copy(options: dict[str, list[str]]) -> None:
    copied = copy.deepcopy(options)
    copied["tags"].append("x")


def iterated(rows: list[list[int]]) -> None:
    for row in list(rows):
        row.append(1)


def rebound_first(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    copied["tags"] = list(copied["tags"])
    copied["tags"].append("x")


class Box:
    def __init__(self) -> None:
        self._cache: dict[str, int] = {}


def memo(boxes: dict[str, Box]) -> None:
    copied = boxes.copy()
    copied["a"]._cache["k"] = 1


class Index:
    def __init__(self) -> None:
        self._built = False
        self.names: list[str] = []

    def build(self) -> None:
        if self._built:
            return
        self.names = ["x"]
        self._built = True


def lazily(indexes: dict[str, Index]) -> None:
    copied = indexes.copy()
    found = copied["a"]
    if not found._built:
        found.names = ["x"]
        found._built = True
    copied["b"].build()
"#;

#[test]
fn mut115_does_not_report_the_copys_own_changes_deep_copies_or_iterated_copies() {
    let p = Project::new("mut115_no_report");
    p.write("pkg/__init__.py", "")
        .write("pkg/none.py", NO_REPORT);
    let diags = diagnostics(&p);
    assert_eq!(claims(&diags, "pkg/none.py"), vec![], "{diags:#?}");
}

/// A helper changing what its parameter holds, handed the copy itself, and one changing its
/// parameter, handed an object below the copy: heuristic reports at the call, with the helper
/// as related location.
const HELPERS: &str = r#"def tag(options):
    options["tags"].append("x")


def grow(rows):
    rows.append(1)


def rename(options):
    options["name"] = "x"


def handed_the_copy(options: dict[str, list[str]]) -> None:
    copied = dict(options)
    tag(copied)


def handed_a_part(options: dict[str, list[int]]) -> None:
    copied = dict(options)
    grow(copied["rows"])


def handed_the_copy_to_rename(options: dict[str, str]) -> None:
    copied = dict(options)
    rename(copied)
"#;

#[test]
fn mut115_follows_helpers_handed_the_copy_or_a_part_of_it() {
    let p = Project::new("mut115_helpers");
    p.write("pkg/__init__.py", "")
        .write("pkg/helpers.py", HELPERS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/helpers.py"),
        vec![(15, false), (20, false)],
        "{diags:#?}"
    );
    let hop = &diags[0]["related"][1];
    assert_eq!(hop["line"], 15, "{:#}", diags[0]);
}

/// The probe modules of a downstream report: every form of copy MUT115 reads, the copies a
/// comprehension and the merge operator make, a copy `__init__` stores on `self` that another
/// method changes below, and the names of each copy in the messages and related locations.
const PROBE_COPIES: &str = r#""""Probes of existing rules: MUT115 (shallow copy), MUT118 (sentinel deepcopy), MUT114 (cached result)."""

from __future__ import annotations

import copy
import dataclasses
from functools import lru_cache
from typing import Any

from pydantic import BaseModel

UNDEFINED = object()


class Settings:
    def __init__(self) -> None:
        self.options: dict[str, list[str]] = {"a": []}


@dataclasses.dataclass
class Box:
    tags: list[str]
    meta: dict[str, list[str]]


class Doc(BaseModel):
    tags: list[str] = []


SETTINGS = Settings()


def m115_dict(settings: Settings) -> None:
    mine = dict(settings.options)
    mine["a"].append("x")  # MUT115 should report (documented form)


def m115_replace(box: Box) -> Box:
    new = dataclasses.replace(box)
    new.tags.append("x")  # dataclasses.replace is shallow: box.tags changes too
    return new


def m115_model_copy(doc: Doc) -> Doc:
    new = doc.model_copy()
    new.tags.append("x")  # model_copy() without deep=True
    return new


def _add(meta: dict[str, list[str]]) -> None:
    meta["k"].append("x")


def m115_helper(box: Box) -> None:
    meta = dict(box.meta)
    _add(meta)  # change below the copy through a helper


def m115_list(rows: list[list[str]]) -> list[list[str]]:
    mine = list(rows)
    mine[0].append("x")  # list() of a parameter's nested lists
    return mine


def m115_slice(rows: list[list[str]]) -> list[list[str]]:
    mine = rows[:]
    mine[0].append("x")
    return mine


def m115_comprehension(meta: dict[str, list[str]]) -> dict[str, list[str]]:
    mine = {key: value for key, value in meta.items()}
    mine["k"].append("x")
    return mine


class Holder:
    def __init__(self) -> None:
        self.default: Any = UNDEFINED


def is_unset(holder: Holder) -> bool:
    return holder.default is UNDEFINED


def m118(holder: Holder) -> Holder:
    return copy.deepcopy(holder)  # MUT118 should report


def m118_nested(holders: list[Holder]) -> list[Holder]:
    return copy.deepcopy(holders)  # the list's items hold the sentinel


@lru_cache
def table() -> dict[str, list[str]]:
    return {"a": []}


def m114_nested() -> None:
    table()["a"].append("x")  # changes a list inside the cached dict


def m114_alias() -> None:
    rows = table()
    first = rows["a"]
    first.append("x")
"#;

const PROBE_COPIES2: &str = r#"from __future__ import annotations

import copy
from dataclasses import dataclass, field
from typing import Any

UNDEFINED: Any = object()


def unpack_dict(meta: dict[str, list[str]]) -> dict[str, list[str]]:
    mine = {**meta}
    mine["k"].append("x")
    return mine


def unpack_list(rows: list[list[str]]) -> list[list[str]]:
    mine = [*rows]
    mine[0].append("x")
    return mine


def merge(meta: dict[str, list[str]]) -> dict[str, list[str]]:
    mine = meta | {}
    mine["k"].append("x")
    return mine


class Store:
    def __init__(self, rows: list[list[str]]) -> None:
        self.rows = list(rows)

    def add(self, value: str) -> None:
        self.rows[0].append(value)  # the caller's inner list changes: the copy in __init__ was shallow


@dataclass
class Field:
    default: Any = UNDEFINED


@dataclass
class Model:
    fields: list[Field] = field(default_factory=list)


def has_default(f: Field) -> bool:
    return f.default is not UNDEFINED


def copy_model(model: Model) -> Model:
    return copy.deepcopy(model)  # a Field below holds the sentinel
"#;

const PROBE_NT: &str = r#"from typing import NamedTuple


class Run(NamedTuple):
    rows: list[str]
    capture: object | None


def _use(run: Run) -> None:
    run.rows.append("x")


def go(run: Run) -> None:
    _use(run._replace(capture=None))
"#;

/// `(line, message)` of each related location of a report.
fn related(d: &Value) -> Vec<(u64, String)> {
    (d["related"].as_array().unwrap().iter())
        .map(|r| {
            (
                r["line"].as_u64().unwrap(),
                r["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn mut115_reads_comprehension_merge_and_init_copies_and_names_each_copy() {
    let p = Project::new("mut115_probe_copies");
    p.write("probe/__init__.py", "")
        .write("probe/copies.py", PROBE_COPIES)
        .write("probe/copies2.py", PROBE_COPIES2)
        .write("probe/nt.py", PROBE_NT);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "probe/copies.py"),
        vec![
            (35, true),
            (40, false),
            (46, true),
            (56, false),
            (61, true),
            (67, true),
            (73, true)
        ],
        "{diags:#?}"
    );
    assert_eq!(
        claims(&diags, "probe/copies2.py"),
        vec![(12, true), (18, true), (24, false), (33, false)],
        "{diags:#?}"
    );
    assert_eq!(
        claims(&diags, "probe/nt.py"),
        vec![(14, false)],
        "{diags:#?}"
    );
    let at = |path: &str, line: u64| {
        (diags.iter())
            .find(|d| d["path"] == path && d["line"] == line)
            .unwrap()
    };
    // Syntax that calls nothing is named as such, at the copy.
    assert_eq!(
        related(at("probe/copies.py", 67)),
        vec![(66, "`m115_slice` copies `rows` with a slice".to_owned())]
    );
    assert_eq!(
        related(at("probe/copies.py", 73)),
        vec![(
            72,
            "`m115_comprehension` copies `meta` with a comprehension".to_owned()
        )]
    );
    assert_eq!(
        related(at("probe/copies2.py", 12)),
        vec![(11, "`unpack_dict` copies `meta` with `{**...}`".to_owned())]
    );
    assert_eq!(
        related(at("probe/copies2.py", 24)),
        vec![(23, "`merge` copies `meta` with `|`".to_owned())]
    );
    // The copy `__init__` stores is named where `__init__` makes it.
    let init = at("probe/copies2.py", 33);
    assert_eq!(
        init["message"],
        "`Store.add` changes in place an object that the shallow copy of `rows` that `Store.__init__` stores in `self.rows` (`list(...)`, line 30) may share with `rows`"
    );
    assert_eq!(
        related(init),
        vec![(30, "`Store.__init__` calls `list(...)`".to_owned())]
    );
    // A copy method is named by its own name, and a change a helper makes is related at the
    // line of the helper that makes it, after the call.
    let replaced = at("probe/nt.py", 14);
    assert_eq!(
        replaced["message"],
        "`go` changes in place an object that its shallow copy of `run` (`._replace()`, line 14) may share with `run`"
    );
    assert_eq!(
        related(replaced),
        vec![
            (14, "`go` calls `._replace()`".to_owned()),
            (14, "`go` calls `probe.nt._use`".to_owned()),
            (10, "`_use` changes the object in place".to_owned()),
        ]
    );
    assert_eq!(
        related(at("probe/copies.py", 56))[2],
        (51, "`_add` changes the object in place".to_owned())
    );
}

/// Each comprehension that stores the elements of one value, and the merges of a value with a
/// display on the left or with another dict: the merge's new dict has no class heki infers, so
/// its claim stays heuristic.
const COPYING_FORMS: &str = r#"def listed(rows: list[list[str]]) -> None:
    mine = [r for r in rows]
    mine[0].append("x")


def valued(meta: dict[str, list[str]]) -> None:
    mine = [v for v in meta.values()]
    mine[0].append("x")


def keyed(meta: dict[str, list[str]]) -> None:
    mine = {k: meta[k] for k in meta}
    mine["k"].append("x")


def keyed_keys(meta: dict[str, list[str]]) -> None:
    mine = {k: meta[k] for k in meta.keys()}
    mine["k"].append("x")


def merged_right(meta: dict[str, list[str]]) -> None:
    mine = {} | meta
    mine["k"].append("x")


def merged_both(meta: dict[str, list[str]], extra: dict[str, list[str]]) -> None:
    mine = meta | extra
    mine["k"].append("x")
"#;

#[test]
fn mut115_reads_each_comprehension_and_merge_that_copies() {
    let p = Project::new("mut115_copying_forms");
    p.write("pkg/__init__.py", "")
        .write("pkg/forms.py", COPYING_FORMS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/forms.py"),
        vec![
            (3, true),
            (8, true),
            (13, true),
            (18, true),
            (23, false),
            (28, false)
        ],
        "{diags:#?}"
    );
}

/// The comprehensions and merges that hold objects of their own, and the methods that read an
/// attribute `__init__` stored a copy in without changing an object below it.
const NOT_COPIES: &str = r#"class Store:
    def __init__(self, rows: list[list[str]]) -> None:
        self.rows = list(rows)
        self.fresh = [[]]

    def grow(self) -> None:
        self.rows.append([])

    def reset(self) -> None:
        self.rows = [[]]
        self.rows[0].append("x")

    def own(self) -> None:
        self.fresh[0].append("x")

    @classmethod
    def build(cls) -> None:
        cls.rows[0].append("x")


def built(meta: dict[str, list[str]]) -> None:
    mine = {k: list(v) for k, v in meta.items()}
    mine["k"].append("x")


def keys(meta: dict[str, list[str]]) -> None:
    mine = [k for k, v in meta.items()]
    mine[0].append("x")


def fresh_key(meta: dict[str, list[str]]) -> None:
    mine = meta | {"k": []}
    mine["k"].append("x")


def unread_key(meta: dict[str, list[str]], key: str) -> None:
    mine = meta | {key: []}
    mine[key].append("x")


def unknown(a, b) -> None:
    mine = a | b
    mine["k"].append("x")


def displays() -> None:
    mine = {} | {"k": []}
    mine["k"].append("x")
"#;

#[test]
fn mut115_reads_init_copies_of_class_methods_and_merges_with_readable_keys_only() {
    let p = Project::new("mut115_init_and_merge_limits");
    p.write("pkg/__init__.py", "").write(
        "pkg/forms.py",
        r#"class Table:
    def __init__(self, rows: list[list[int]]) -> None:
        self.rows = list(rows)

    def grow(self) -> None:
        self.rows[0].append(1)

    def grow_and_drop(self) -> None:
        self.rows[0].append(1)
        del self.rows


def make_class() -> type:
    def __init__(self, rows):
        self.rows = list(rows)

    def grow(self):
        self.rows[0].append(1)

    return type("Made", (), {"__init__": __init__, "grow": grow})


def merged(opts: dict[str, list[int]], extra: dict[str, list[int]]) -> None:
    out = opts | {**extra}
    out["a"].append(1)


def merged_known(opts: dict[str, list[int]]) -> None:
    out = opts | {"b": []}
    out["a"].append(1)
"#,
    );
    let diags = diagnostics(&p);
    // `grow_and_drop` also deletes `self.rows`, and a method that stores or deletes the
    // attribute is not taken to read the copy `__init__` stored there. An `__init__` outside a
    // class body stores on no class MUT115 knows. A display with `**extra` has keys it cannot
    // read, so that merge is no copy it follows.
    assert_eq!(
        claims(&diags, "pkg/forms.py"),
        vec![(6, false), (30, false)],
        "{diags:#?}"
    );
}

#[test]
fn mut115_leaves_comprehensions_and_merges_holding_their_own_objects_alone() {
    let p = Project::new("mut115_not_copies");
    p.write("pkg/__init__.py", "")
        .write("pkg/forms.py", NOT_COPIES);
    let diags = diagnostics(&p);
    assert_eq!(claims(&diags, "pkg/forms.py"), vec![], "{diags:#?}");
}

/// Comprehensions that find or index the objects the code then changes on purpose: a
/// filter keeps only some elements, and a dict keyed by anything but the copied value's own key
/// files them anew. Neither keeps the original apart, so neither is a copy. The comprehensions
/// that store every element at its place stay copies.
const FINDING_COMPREHENSIONS: &str = r#"class Item:
    def __init__(self, key: str) -> None:
        self.key = key
        self.done = False


class Store:
    def __init__(self) -> None:
        self.items: list[Item] = []

    def finish(self, key: str) -> None:
        matching = [item for item in self.items if item.key == key]
        if matching:
            matching[0].done = True

    def finish_all(self, keys: list[str]) -> None:
        index = {item.key: item for item in self.items}
        for key in keys:
            item = index.get(key)
            if item is not None:
                item.done = True

    def finish_copy(self) -> None:
        mine = [item for item in self.items]
        mine[0].done = True


def picked(meta: dict[str, list[str]]) -> None:
    mine = {k: v for k, v in meta.items() if v}
    mine["k"].append("x")


def rekeyed(meta: dict[str, list[str]]) -> None:
    mine = {k.lower(): v for k, v in meta.items()}
    mine["k"].append("x")


def by_value(meta: dict[str, list[str]]) -> None:
    mine = {v[0]: v for v in meta.values()}
    mine["k"].append("x")


def picked_keys(meta: dict[str, list[str]]) -> None:
    mine = {k: meta[k] for k in meta if k}
    mine["k"].append("x")


def whole(meta: dict[str, list[str]]) -> None:
    mine = {k: v for k, v in meta.items()}
    mine["k"].append("x")
"#;

#[test]
fn mut115_leaves_comprehensions_that_find_or_index_items_alone() {
    let p = Project::new("mut115_finding_comprehensions");
    p.write("pkg/__init__.py", "")
        .write("pkg/finding.py", FINDING_COMPREHENSIONS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/finding.py"),
        vec![(25, true), (50, true)],
        "{diags:#?}"
    );
}

/// Changes reached through an attribute of a copy made the way a builtin container is copied: a
/// builtin container holds nothing at an attribute, so each copied value is an object of another
/// class, whose `copy()` copies as deeply as that class makes it. Also a `.copy(...)` with
/// arguments, which no builtin container's `copy()` takes, and a helper changing an object below
/// an attribute of the copy it is handed.
const ATTRIBUTE_LEVELS: &str = r#"class Graph:
    def __init__(self):
        self.nodes = {}

    def copy(self):
        g = Graph()
        g.nodes = {n: dict(d) for n, d in self.nodes.items()}
        return g


class TestGraph:
    def setup_method(self):
        self.G = Graph()

    def test_getitem(self):
        G = self.G.copy()
        G.nodes[3]["foo"] = "bar"


def change_frame(frame):
    df = frame.copy()
    df.loc[0, "a"] = 1


def by_position(frame):
    part = frame.copy()
    part.iloc[0] = None


def index_name(df):
    pdf = df.copy()
    pdf.index.name = "index"


def header(signature):
    hdr = signature.copy()
    hdr.root.RRC = 0


def info_name(q):
    copied = q.copy()
    copied.info.name = None


def facts(factbase, row):
    sat = factbase.copy()
    sat.data.append([row])


def positions(initial):
    atoms = initial.copy()
    atoms.positions[2, 2] = 0.5


def meta(table):
    t2 = table.copy()
    t2.meta.clear()


def payload(pkt):
    pkt = pkt.copy()
    pkt.payload.seq = 1


def flat(raw):
    data = raw.copy()
    data.flat[0] = 0


def transposed(gram, i, j):
    g = gram.copy()
    g.T[i], g.T[j] = g.T[j], g.T[i]


def sliced(frame):
    endog = frame[:20]
    endog.iloc[0, 0] = 0


def block(state, tasks):
    target = state.blocks[0].copy(exclude_tasks=True)
    target.block[0:0] = tasks


def copied_with_an_argument(table):
    copied = table.copy(True)
    copied["rows"].append(1)


def clear_meta(obj):
    obj.meta.clear()


def handed_to_a_helper(table):
    copied = table.copy()
    clear_meta(copied)
"#;

/// The same copies changed through an item, directly, below another level, and in a helper.
const ITEM_LEVELS: &str = r#"def through_an_item(options):
    copied = options.copy()
    copied["tags"].append("x")


def below_an_item(options):
    copied = options.copy()
    copied["node"].children.append(1)


def tag(options):
    options["tags"].append("x")


def handed_the_copy(options):
    copied = options.copy()
    tag(copied)
"#;

#[test]
fn mut115_reads_a_change_through_an_attribute_of_a_container_copy_as_no_shared_part() {
    let p = Project::new("mut115_attribute_levels");
    p.write("pkg/__init__.py", "")
        .write("pkg/attrs.py", ATTRIBUTE_LEVELS)
        .write("pkg/items.py", ITEM_LEVELS);
    let diags = diagnostics(&p);
    assert_eq!(claims(&diags, "pkg/attrs.py"), vec![], "{diags:#?}");
    assert_eq!(
        claims(&diags, "pkg/items.py"),
        vec![(3, false), (8, false), (17, false)],
        "{diags:#?}"
    );
}

#[test]
fn mut115_runs_only_when_selected() {
    let p = Project::new("mut115_selection");
    p.write("pkg/__init__.py", "")
        .write("pkg/copies.py", COPIES);
    let (_, stdout, _) = p.heki(&["check", "--heuristic", "--output-format", "json", "."]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert!(
        diags.iter().all(|d| d["rule_code"] != "MUT115"),
        "{diags:#?}"
    );
    let (_, stdout, _) = p.heki(&[
        "check",
        "--extend-select",
        "MUT115",
        "--output-format",
        "json",
        ".",
    ]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        diags.iter().filter(|d| d["rule_code"] == "MUT115").count(),
        5
    );
}

/// Every form of copy, of load from a copy, of use of a copy, and of change the rule reads, each
/// in a function of its own, with the tier its report states (or no report).
const FORMS: &str = r#"import copy
import dataclasses
from collections import deque
from dataclasses import dataclass

from pydantic import BaseModel


class Node:
    def __init__(self) -> None:
        self.children: list[int] = []
        self.name = ""
        self.label = ""


class Box:
    def __init__(self) -> None:
        self.items: list[int] = []

    @property
    def computed(self) -> list[int]:
        return list(self.items)


class Bag:
    def append(self, item: int) -> None:
        pass


class Grid:
    def __init__(self) -> None:
        self.cells: dict[int, int] = {}

    def __setitem__(self, key: int, value: int) -> None:
        self.cells[key] = value


class Holder:
    def __init__(self) -> None:
        self.options: dict[str, list[str]] = {}


class Field(BaseModel):
    validation_aliases: list[str] = []


@dataclass
class Point:
    tags: list[str]


def untyped_model(m) -> None:
    copied = m.model_copy()
    copied.items.append(1)


def dunder(node: Node) -> None:
    clone = node.__copy__()
    clone.children.append(1)


def queued(rows: list[list[int]]) -> None:
    copied = deque(rows)
    copied[0].append(1)


def splatted_replace(point: Point, changes) -> None:
    moved = dataclasses.replace(point, **changes)
    moved.tags.append("x")


def computed_update(field: Field, changes) -> None:
    copied = field.model_copy(update=changes)
    copied.validation_aliases.append("x")


def splat_update(field: Field, changes) -> None:
    copied = field.model_copy(update={**changes})
    copied.validation_aliases.append("x")


def named_replace(point: Point) -> None:
    moved = dataclasses.replace(point, tags=[])
    moved.tags.append("x")


def got_holder(groups: dict[str, dict[str, list[int]]]) -> None:
    copied = groups.get("a").copy()
    copied["b"].append(1)


def below_get(tree: dict[str, dict[str, list[int]]]) -> None:
    copied = tree.copy()
    copied["a"].get("b").append(1)


def below_attr(boxes: dict[str, Box]) -> None:
    copied = boxes.copy()
    copied["a"].items.append(1)


def below_property(boxes: dict[str, Box]) -> None:
    copied = boxes.copy()
    copied["a"].computed.append(1)


def popped(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    copied.pop("tags").append("x")


def either(tree: dict[str, dict[str, list[int]]], flag: bool) -> None:
    copied = tree.copy()
    inner = copied["a"] if flag else copied["a"]
    inner["b"].append(1)


def kept_in_loop(options: dict[str, list[str]], xs: list[str]) -> None:
    copied = options.copy()
    tags = copied["tags"]
    for x in xs:
        tags.append(x)
        tags = tags


def phi_copy(options: dict[str, list[str]], flag: bool) -> None:
    copied = options.copy()
    if flag:
        copied = {"tags": []}
    copied["tags"].append("x")


def unknown_key(options: dict[str, list[str]], k: str) -> None:
    copied = options.copy()
    copied[k] = []
    copied["tags"].append("x")


def renamed(node: Node) -> None:
    clone = copy.copy(node)
    clone.name = "x"
    del clone.label
    clone.children.append(1)


def printed(node: Node) -> None:
    clone = copy.copy(node)
    print(clone)
    clone.children.append(1)


def tested(node: Node) -> None:
    clone = copy.copy(node)
    if clone:
        clone.children.append(1)


def uses(options: dict[str, list[str]], other: dict[str, list[str]]) -> None:
    copied = options.copy()
    del copied["other"]
    merged = copied | other
    same = copied == other
    empty = not copied
    copied["tags"].append("x")
    print(merged, same, empty)


def holder_list(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    holder = [copied]
    copied["tags"].append("x")
    print(holder)


def untyped_items(options: dict) -> None:
    copied = options.copy()
    copied["tags"].append("x")


def deleted(tree: dict[str, dict[str, int]]) -> None:
    copied = tree.copy()
    del copied["a"]["b"]


def bagged(bags: dict[str, Bag]) -> None:
    copied = bags.copy()
    copied["a"].append(1)


def gridded(grids: dict[str, Grid]) -> None:
    copied = grids.copy()
    copied["a"][0] = 1


def undone(boxes: dict[str, Box]) -> None:
    copied = boxes.copy()
    del copied["a"].items


def nested_holder(holders: list[Holder]) -> None:
    copied = holders[0].options.copy()
    copied["tags"].append("x")


def augmented_attr(node: Node) -> None:
    clone = copy.copy(node)
    clone.children += [1]


def tupled(rows: list[list[int]]) -> None:
    copied = (*rows,)
    copied[0].append(1)


def branched(options: dict[str, list[str]]) -> None:
    copied = options.copy()
    if copied:
        copied["tags"].append("x")


def rebound_on_one_path(options: dict[str, list[str]], flag: bool) -> None:
    copied = options.copy()
    if flag:
        copied["tags"] = []
        tags = copied["tags"]
    else:
        tags = copied["tags"]
    tags.append("x")


def copied_dict(groups: dict[str, list[int]]) -> None:
    clone = copy.copy(groups)
    clone["a"].append(1)


def annotated(node: Node) -> None:
    clone: Node = copy.copy(node)
    clone.children.append(1)


def property_of_copy(box: Box) -> None:
    clone = copy.copy(box)
    clone.computed.append(1)


def model_level(field: Field) -> None:
    copied = field.model_copy()
    copied.validation_aliases.append("x")


class Table:
    def __init__(self) -> None:
        self.rows: dict[str, list[int]] = {}

    def __getitem__(self, key: str) -> list[int]:
        return self.rows[key]


def table_item(table: Table) -> None:
    clone = copy.copy(table)
    clone["a"].append(1)


def copy_in_phi(options: dict[str, list[str]], other: dict[str, list[str]], flag: bool) -> None:
    copied = options.copy()
    tags = copied["tags"]
    if flag:
        copied = other
    tags.append("x")
    print(copied)


def either_other(options: dict[str, list[str]], other: list[str], flag: bool) -> None:
    copied = options.copy()
    part = copied["tags"] if flag else other
    part.append("x")


def reset(inner: dict[str, list[int]]) -> None:
    inner["b"] = []


def replaced_below(p: dict[str, dict[str, list[int]]]) -> None:
    copied = p.copy()
    reset(copied["a"])
    copied["a"]["b"].append(1)


def stored_below(p: dict[str, dict[str, list[int]]]) -> None:
    copied = p.copy()
    copied["a"]["b"] = []
    copied["a"]["b"].append(1)


def unknown_load(options: dict[str, list[str]], k: str) -> None:
    copied = options.copy()
    copied[k].append("x")


def unknown_load_after_store(options: dict[str, list[str]], k: str) -> None:
    copied = options.copy()
    copied["a"] = []
    copied[k].append("x")
"#;

#[test]
fn mut115_reads_every_form_of_copy_load_use_and_change() {
    let p = Project::new("mut115_forms");
    p.write("pkg/__init__.py", "").write("pkg/forms.py", FORMS);
    let diags = diagnostics(&p);
    let source: Vec<&str> = FORMS.lines().collect();
    let function_at = |line: u64| {
        source[..line as usize]
            .iter()
            .rev()
            .find_map(|l| l.strip_prefix("def "))
            .and_then(|l| l.split('(').next())
            .unwrap()
            .to_owned()
    };
    let found: Vec<(String, bool)> = claims(&diags, "pkg/forms.py")
        .into_iter()
        .map(|(line, exact)| (function_at(line), exact))
        .collect();
    let expected: Vec<(String, bool)> = [
        // Copies heki does not state level by level: a library's `model_copy`, a copy hook
        // called by name, a catalog copy, `**` keywords, an `update` heki cannot read.
        ("untyped_model", false),
        ("dunder", false),
        ("queued", false),
        ("splatted_replace", false),
        ("computed_update", false),
        ("splat_update", false),
        // `got_holder`: the copied value read with `get`. Below a level the copy holds, any
        // code reaching the shared object may have replaced what it holds since the copy.
        ("got_holder", true),
        ("below_get", false),
        ("below_attr", false),
        ("below_property", false),
        ("popped", false),
        ("either", false),
        ("kept_in_loop", true),
        ("phi_copy", false),
        ("unknown_key", false),
        ("renamed", true),
        ("printed", false),
        ("tested", false),
        ("uses", true),
        ("holder_list", false),
        ("untyped_items", false),
        ("deleted", true),
        // `bagged`: `Bag.append` is every implementation the call runs, and it changes nothing.
        // An item store on an instance runs its class's `__setitem__`.
        ("gridded", false),
        ("undone", true),
        ("nested_holder", true),
        ("augmented_attr", true),
        ("tupled", true),
        ("branched", true),
        // One path stores a list of the copy's own under the key before reading it.
        ("rebound_on_one_path", false),
        // heki states what `copy.copy` keeps attribute by attribute only, so an item stays
        // heuristic.
        ("copied_dict", false),
        ("annotated", true),
        // A property of the copy may compute a new object.
        ("property_of_copy", false),
        ("model_level", true),
        // An item of an instance is what its `__getitem__` returns.
        ("table_item", false),
        // A copy that flows on with another value is not followed past the merge.
        ("copy_in_phi", false),
        // On one path the list is the parameter `other`.
        ("either_other", false),
        // `reset` changes in place the dict the copy shares; the list below it is new.
        ("replaced_below", false),
        ("replaced_below", false),
        // The store changes the shared dict in place; the append changes the new list.
        ("stored_below", true),
        ("stored_below", false),
        ("unknown_load", true),
        // The store under "a" may be the item the load reads.
        ("unknown_load_after_store", false),
    ]
    .into_iter()
    .map(|(f, exact)| (f.to_owned(), exact))
    .collect();
    assert_eq!(found, expected, "{diags:#?}");
    let nested = diags
        .iter()
        .find(|d| {
            d["message"]
                .as_str()
                .unwrap()
                .starts_with("`nested_holder`")
        })
        .unwrap();
    assert!(
        nested["message"]
            .as_str()
            .unwrap()
            .contains("shallow copy of the copied value"),
        "{nested:#}"
    );
}

/// A fixture of function scope hands each test a value of its own, so a copy of a value read
/// from it is no copy of state that outlives the test. A fixture that serves several tests, a
/// scope heki cannot read or unpacked options, a fixture another definition of the name widens,
/// a parameter no fixture binds, and a fixture's own parameter (pytest keeps that value for the
/// rest of the test) keep the report.
const FIXTURE_COPIES: &str = r#"import pytest

from pkg.frame import Frame
from pkg.helpers import change_part


@pytest.fixture
def frame() -> Frame:
    return Frame()


@pytest.fixture(scope="function")
def explicit() -> Frame:
    return Frame()


@pytest.fixture(scope="session")
def session_frame() -> Frame:
    return Frame()


@pytest.fixture(scope=SCOPE)
def computed_scope() -> Frame:
    return Frame()


@pytest.fixture
def widened() -> Frame:
    return Frame()


@pytest.fixture(**OPTIONS)
def unpacked_options() -> Frame:
    return Frame()


@pytest.fixture
def changed(frame):
    values = frame.values.copy()
    change_part(values)
    return values


def test_default_scope(frame):
    values = frame.values.copy()
    change_part(values)


def test_explicit_function_scope(explicit):
    values = explicit.values.copy()
    change_part(values)


def test_annotated_parameter(frame: Frame) -> None:
    values = frame.values.copy()
    change_part(values)


class TestInClass:
    def test_method(self, frame):
        values = frame.values.copy()
        change_part(values)


def test_session_scope(session_frame):
    values = session_frame.values.copy()
    change_part(values)


def test_computed_scope(computed_scope):
    values = computed_scope.values.copy()
    change_part(values)


def test_unpacked_options(unpacked_options):
    values = unpacked_options.values.copy()
    change_part(values)


def test_no_fixture_of_the_name(other):
    values = other.values.copy()
    change_part(values)


def test_widened_elsewhere(widened):
    values = widened.values.copy()
    change_part(values)
"#;

#[test]
fn a_copy_read_from_a_function_scoped_fixture_value_is_no_copy_of_shared_state() {
    let p = Project::new("mut115_fixture_copy");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/frame.py",
            "from numpy import zeros\n\n\nclass Frame:\n    @property\n    def values(self):\n        return zeros(3)\n",
        )
        .write(
            "pkg/helpers.py",
            "def change_part(x):\n    x[0].append(1)\n",
        )
        .write("tests/test_frame.py", FIXTURE_COPIES)
        .write(
            "tests/other/conftest.py",
            "import pytest\n\nfrom pkg.frame import Frame\n\n\n@pytest.fixture(scope=\"module\")\ndef widened() -> Frame:\n    return Frame()\n",
        )
        .write("tests/other/__init__.py", "");
    let diags = diagnostics(&p);
    let reported: Vec<String> = claims(&diags, "tests/test_frame.py")
        .iter()
        .map(|(line, _)| {
            FIXTURE_COPIES
                .lines()
                .nth(*line as usize - 1)
                .unwrap()
                .trim()
                .to_owned()
        })
        .collect();
    let functions: Vec<&str> = diags
        .iter()
        .filter(|d| d["path"] == "tests/test_frame.py")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        functions,
        [
            "changed",
            "test_session_scope",
            "test_computed_scope",
            "test_unpacked_options",
            "test_no_fixture_of_the_name",
            "test_widened_elsewhere",
        ],
        "{reported:?} {diags:#?}"
    );
}

/// The issue's shape: a class with its own `copy` that a test class reaches through an attribute
/// its `setup_method` stores, beside the same read through `__init__` and through an attribute
/// that a store of another class or of an unknown value leaves without a class.
const COPIES_THROUGH_STORED_ATTRIBUTES: &str = r#"from helpers import load


class Table:
    def __init__(self):
        self.rows = {}

    def __getitem__(self, key):
        return self.rows[key]

    def copy(self):
        t = Table()
        t.rows = {k: dict(v) for k, v in self.rows.items()}
        return t


class TestTable:
    def setup_method(self):
        self.t = Table()

    def test_set(self):
        t = self.t.copy()
        t["a"]["x"] = 1


class TestInit:
    def __init__(self):
        self.t = Table()

    def test_set(self):
        t = self.t.copy()
        t["a"]["x"] = 1


class TestUnknown:
    def setup_method(self):
        self.t = load()

    def test_set(self):
        t = self.t.copy()
        t["a"]["x"] = 1


class TestJoined:
    def setup_method(self):
        self.t = Table()

    def reset(self):
        self.t = {}

    def test_set(self):
        t = self.t.copy()
        t["a"]["x"] = 1
"#;

#[test]
fn mut115_reads_a_copy_method_of_a_class_through_an_attribute_other_methods_store() {
    let p = Project::new("mut115_copy_through_stored_attribute");
    p.write("helpers.py", "def load():\n    return {}\n")
        .write("m.py", COPIES_THROUGH_STORED_ATTRIBUTES);
    let diags = diagnostics(&p);
    let lines: Vec<u64> = claims(&diags, "m.py").iter().map(|(l, _)| *l).collect();
    let functions: Vec<&str> = diags
        .iter()
        .filter(|d| d["path"] == "m.py")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        functions,
        ["TestUnknown.test_set", "TestJoined.test_set"],
        "{lines:?} {diags:#?}"
    );
}

/// Comprehensions whose new container the function also changes or fills from another value
/// (through the name an assignment expression gives it), and comprehensions storing a value
/// read with a key no iteration gives: each holds what MUT115 cannot take for the copied
/// value's items, so none is a copy it follows. The same comprehensions named the same way and
/// left as they are made are copies.
const CHANGED_COMPREHENSIONS: &str = r#"def appended(rows: list[list[str]]) -> None:
    (mine := [r for r in rows]).append([])
    mine[0].append("x")


def deleted(meta: dict[str, list[str]]) -> None:
    del (mine := {k: meta[k] for k in meta})["gone"]
    mine["k"].append("x")


def two_sources(meta: dict[str, list[str]], other: dict[str, list[str]]) -> None:
    for k in other:
        (mine := {j: meta[j] for j in meta})[k] = other[k]
        mine["k"].append("x")


def constant_key(meta: dict[str, list[str]]) -> None:
    mine = {k: meta["a"] for k in meta}
    mine["k"].append("x")


def named(rows: list[list[str]]) -> None:
    (mine := [r for r in rows])
    mine[0].append("x")


def one_source(meta: dict[str, list[str]]) -> None:
    for k in meta:
        (mine := {j: meta[j] for j in meta})[k] = meta[k]
        mine["k"].append("x")
"#;

#[test]
fn mut115_leaves_comprehensions_changed_or_filled_from_another_value_alone() {
    let p = Project::new("mut115_changed_comprehensions");
    p.write("pkg/__init__.py", "")
        .write("pkg/forms.py", CHANGED_COMPREHENSIONS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/forms.py"),
        vec![(24, true), (30, true)],
        "{diags:#?}"
    );
}

/// A copy sanitizer the catalog names without a module (a module object that is callable) is
/// named in the message by what it makes, a shallow copy.
#[test]
fn mut115_names_a_copy_by_a_catalogued_name_without_a_module_as_a_shallow_copy() {
    let p = Project::new("mut115_undotted_sanitizer");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"snapshot\"\ncopy-sanitizer = true\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/forms.py",
        r#"import snapshot


def copied(meta: dict[str, list[str]]) -> None:
    mine = snapshot(meta)
    mine["k"].append("x")
"#,
    );
    let diags = diagnostics(&p);
    let messages: Vec<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == "MUT115")
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        vec![
            "`copied` changes in place an object that its shallow copy of `meta` (a shallow copy, line 5) may share with `meta`"
        ],
        "{diags:#?}"
    );
}

/// A copy `__init__` may replace later (`self.rows = [[]]`, also under an `if`) may be gone when
/// it returns, while one an `else` clause stores beside another value stays. The attributes and keys `__init__` gave the
/// copy values of its own (`replace(box, tags=[])`, `meta | {"k": []}`) stay its own in the
/// other methods.
#[test]
fn mut115_init_copies_keep_their_replacements_and_own_values() {
    let p = Project::new("mut115_init_copy_replaced_and_given");
    p.write("pkg/__init__.py", "").write(
        "pkg/held.py",
        r#"import dataclasses
from dataclasses import dataclass


@dataclass
class Box:
    tags: list[str]
    names: list[str]


class Replaced:
    def __init__(self, rows: list[list[str]]) -> None:
        self.rows = list(rows)
        self.rows = [[]]

    def add(self) -> None:
        self.rows[0].append("x")


class Later:
    def __init__(self, rows: list[list[str]], fresh: bool) -> None:
        self.rows = list(rows)
        if fresh:
            self.rows = [[]]

    def add(self) -> None:
        self.rows[0].append("x")


class Branches:
    def __init__(self, rows: list[list[str]], fresh: bool) -> None:
        if fresh:
            self.rows = [[]]
        else:
            self.rows = list(rows)

    def add(self) -> None:
        self.rows[0].append("x")


class Held:
    def __init__(self, box: Box, meta: dict[str, list[str]]) -> None:
        self.box = dataclasses.replace(box, tags=[])
        self.meta = meta | {"k": []}

    def add(self) -> None:
        self.box.tags.append("x")
        self.meta["k"].append("x")
        self.box.names.append("x")
        self.meta["j"].append("x")


class Beside:
    def __init__(self, rows: list[list[str]], other: Box) -> None:
        self.rows = list(rows)
        other.tags = []

    def add(self) -> None:
        self.rows[0].append("x")
"#,
    );
    let diags = diagnostics(&p);
    // A store into another object in `__init__` neither replaces nor adds a copy: `Beside` reads as
    // `Replaced` without the second store would (line 59).
    assert_eq!(
        claims(&diags, "pkg/held.py"),
        [(38, false), (49, false), (50, false), (59, false)],
        "{diags:#?}"
    );
}

/// A copied value the builder names itself (the result of `a or b`, of `a if c else b`) is
/// called "the copied value", never by the internal temporary's name. An or-pattern's capture
/// and a plain variable keep the name the source writes.
const BUILDER_NAMED: &str = r#"def run(work_items):
    items = list(work_items or [])
    items[0].claimed = True


def chosen(a, b):
    items = list(a if b else [])
    items[0].claimed = True


def read_from(a, b):
    items = list((a or b).rows)
    items[0].claimed = True


def matched(box):
    match box:
        case {"a": rows} | {"b": rows}:
            mine = list(rows)
            mine[0].append(1)


def same(a, b):
    items = list(a if b else a)
    items[0].claimed = True
"#;

#[test]
fn mut115_never_prints_the_name_of_a_temporary_the_builder_names_itself() {
    let p = Project::new("mut115_builder_named");
    p.write("pkg/__init__.py", "")
        .write("pkg/named.py", BUILDER_NAMED);
    let diags = diagnostics(&p);
    let copied: Vec<(u64, String)> = (diags.iter())
        .filter(|d| d["rule_code"] == "MUT115")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(
                !message.contains(".boolop_")
                    && !message.contains(".ifexpr_")
                    && !message.contains(".or_"),
                "{message}"
            );
            let (_, rest) = message.split_once("shallow copy of ").unwrap();
            let name = match rest.strip_prefix('`') {
                Some(quoted) => format!("`{}`", quoted.split_once('`').unwrap().0),
                None => rest.split(" (").next().unwrap().to_owned(),
            };
            (d["line"].as_u64().unwrap(), name)
        })
        .collect();
    assert_eq!(
        copied,
        vec![
            (3, "the copied value".to_owned()),
            (8, "the copied value".to_owned()),
            (13, "the copied value".to_owned()),
            (20, "`rows`".to_owned()),
            (25, "`a`".to_owned()),
        ],
        "{diags:#?}"
    );
}

/// A method a class defines itself runs on a call of its name, even when the name is one of a
/// builtin container's changing methods: `Ring.reverse` changes nothing below the copy, while
/// `Ring.append` changes the ring the copy shares. The builtin `list.reverse` of a shared list
/// stays a change below the copy.
#[test]
fn mut115_reads_a_project_method_named_as_a_container_change_through_its_summary() {
    let p = Project::new("mut115_project_method_names");
    p.write(
        "rings.py",
        r#"class Ring:
    def __init__(self) -> None:
        self.items: list[int] = []

    def reverse(self) -> list[int]:
        return self.items[::-1]

    def append(self, x: int) -> None:
        self.items.append(x)


def view(rings: dict[str, Ring]) -> list[int]:
    copied = dict(rings)
    return copied["a"].reverse()


def push(rings: dict[str, Ring]) -> None:
    copied = dict(rings)
    copied["a"].append(1)


def flip(rows: dict[str, list[int]]) -> None:
    copied = dict(rows)
    copied["a"].reverse()
"#,
    );
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "rings.py"),
        vec![(19, false), (24, true)],
        "{diags:#?}"
    );
}

/// A helper handed a shallow copy of an object changes what the copy holds at an attribute:
/// not reported where the copy was given an object of its own there on every path before the
/// call (`shallow.children = []`), as for a change the function makes itself. Reported: the
/// attribute rebound on one path only, after the call, or another attribute rebound.
#[test]
fn mut115_reads_an_attribute_rebound_before_a_helper_call_as_the_copys_own() {
    let p = Project::new("mut115_rebound_before_helper");
    p.write(
        "nodes.py",
        r#"from copy import copy


class Node:
    def __init__(self, name):
        self.name = name
        self.children = []
        self.index = {}

    def adopt(self, child):
        self.children.append(child)
        self.index[child.name] = child

    def copy(self):
        shallow = copy(self)
        shallow.children = []
        shallow.index = {}
        for child in self.children:
            shallow.adopt(child.copy())
        return shallow

    def copy_some(self, deep):
        shallow = copy(self)
        if deep:
            shallow.children = []
            shallow.index = {}
        for child in self.children:
            shallow.adopt(child)
        return shallow

    def copy_late(self):
        shallow = copy(self)
        for child in self.children:
            shallow.adopt(child)
        shallow.children = []
        shallow.index = {}
        return shallow

    def copy_index(self):
        shallow = copy(self)
        shallow.index = {}
        for child in self.children:
            shallow.adopt(child)
        return shallow
"#,
    );
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "nodes.py"),
        vec![(28, false), (34, false), (43, false)],
        "{diags:#?}"
    );
}

/// An item of `list(x)` or `tuple(x)` of a value heki does not know to be a list or tuple (no
/// annotation, an `Iterable`, a union), read by the target of a loop over `range(...)`, is an
/// element of a walk over the sequence the function made of what it was handed, read as an
/// iteration over it is: no report, also when a helper changes it. Reported: such a walk over
/// `list(x)` of a known list (a project subclass too) or `tuple(x)` of a known tuple, over a
/// copy only a container has (`.copy()`, a slice, `copy.copy`), and an item of `list(x)` read by
/// a constant index or by the target of a loop over another value.
#[test]
fn mut115_reads_a_walk_over_a_sequence_made_of_an_iterable_as_an_iteration() {
    let p = Project::new("mut115_range_walk");
    p.write(
        "walks.py",
        r#"import copy
from typing import Iterable, Iterator


class Ordered(list):
    def _order(self, index, entity):
        setattr(entity, "position", index)

    def set_at(self, index, entity):
        if isinstance(index, slice):
            entities = list(entity)
            for i in range(index.start, index.stop):
                self.set_at(i, entities[i])
        else:
            self._order(index, entity)
            super().__setitem__(index, entity)


class Rows(list):
    pass


def iterable(rows: Iterable[list[int]]) -> None:
    copied = list(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def either(rows: list[list[int]] | Iterator[list[int]]) -> None:
    copied = tuple(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def known_list(rows: list[list[int]]) -> None:
    copied = list(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def known_tuple(rows: tuple[list[int], ...]) -> None:
    copied = tuple(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def subclass(rows: Rows) -> None:
    copied = list(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def copied_method(rows):
    copied = rows.copy()
    for i in range(len(copied)):
        copied[i].append(1)


def sliced(rows):
    copied = rows[:]
    for i in range(len(copied)):
        copied[i].append(1)


def copy_copy(rows):
    copied = copy.copy(rows)
    for i in range(len(copied)):
        copied[i].append(1)


def first(rows):
    copied = list(rows)
    copied[0].append(1)


def by_positions(rows, positions):
    copied = list(rows)
    for i in positions:
        copied[i].append(1)
"#,
    );
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "walks.py"),
        vec![
            (38, true),
            (44, false),
            (50, false),
            (56, false),
            (62, false),
            (68, false),
            (73, false),
            (79, false)
        ],
        "{diags:#?}"
    );
}

/// Helpers handed a copy of the caller's list: one that changes each element as it iterates
/// them (in another module, through a keyword, as a method, through a helper of its own, or
/// handing its parameter or a copy of it on) changes them as a loop over the copy would, on
/// purpose. One that indexes an element, iterates an item, iterates a view, or does both is
/// reported, and so is a part of the copy handed over, and one that also changes an element it
/// removes, that a call returns (also in a helper it calls, or awaited), that it picks from a
/// list it fills or a nested function reads, or that a nested function indexes, and one that
/// changes an item of a container or generator
/// it builds (grouping, a filtered list handed to a helper, `next(...)` of a generator) or
/// fills (`list()`, `deque()`, `dict()`, a `defaultdict(list)` group, a list attribute).
const ITERATING_HELPERS: &str = r#"class Leaf:
    def __init__(self) -> None:
        self.orphaned = False
        self.tags: list[str] = []


def mark(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True


def mark_rest(leaves: list[Leaf]) -> None:
    for leaf in leaves[1:]:
        leaf.orphaned = True


def touch(leaf: Leaf) -> None:
    leaf.tags.append("x")


def touch_each(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        touch(leaf)


def forward(leaves: list[Leaf]) -> None:
    mark(leaves)


def forward_copy(leaves: list[Leaf]) -> None:
    mark(list(leaves))


def first(leaves: list[Leaf]) -> None:
    leaves[0].orphaned = True


def first_touch(leaves: list[Leaf]) -> None:
    touch(leaves[0])


def forward_first(leaves: list[Leaf]) -> None:
    first(leaves)


def forward_copy_first(leaves: list[Leaf]) -> None:
    first(list(leaves))


def both(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    leaves[-1].tags.append("last")


def nested(groups: list[list[Leaf]]) -> None:
    for leaf in groups[0]:
        leaf.orphaned = True


def mark_values(leaves: dict[str, Leaf]) -> None:
    for leaf in leaves.values():
        leaf.orphaned = True


class Splitter:
    def mark(self, leaves: list[Leaf]) -> None:
        for leaf in leaves:
            leaf.orphaned = True


def header_of(leaves: list[Leaf]) -> Leaf:
    return leaves[0]


def popped(leaves: list[Leaf]) -> None:
    header = leaves.pop(0)
    header.tags.append("header")
    for leaf in leaves:
        leaf.orphaned = True


def headed(leaves: list[Leaf]) -> None:
    header_of(leaves).tags.append("header")
    for leaf in leaves[1:]:
        leaf.orphaned = True


def headed_by_helper(leaves: list[Leaf]) -> None:
    touch(header_of(leaves))
    for leaf in leaves[1:]:
        leaf.orphaned = True


def tag_header(leaves: list[Leaf]) -> None:
    header_of(leaves).tags.append("header")


def headed_twice(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    if leaves:
        tag_header(leaves=leaves)


def picked(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    tagged = [leaf for leaf in leaves if leaf.tags]
    if tagged:
        tagged[0].orphaned = False


def selected(leaves: list[Leaf], at: int = 0) -> None:
    def select(index: int) -> None:
        leaves[index].orphaned = False

    for leaf in leaves:
        leaf.orphaned = True
    select(at)


def grouped(leaves: list[Leaf]) -> dict[str, list[Leaf]]:
    groups: dict[str, list[Leaf]] = {}
    for leaf in leaves:
        leaf.orphaned = True
        groups.setdefault(str(leaf.orphaned), []).append(leaf)
    return groups


def first_tagged(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    mark_first([leaf for leaf in leaves if leaf.tags])


def mark_first(leaves: list[Leaf]) -> None:
    if leaves:
        leaves[0].orphaned = False


def queued(leaves: list[Leaf]) -> None:
    queue: list[Leaf] = []
    for leaf in leaves:
        leaf.orphaned = True
    queue.extend(leaf for leaf in leaves if leaf.tags)
    if queue:
        queue[0].orphaned = False


def found(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    match = next((leaf for leaf in leaves if leaf.tags), None)
    if match is not None:
        match.orphaned = False


def kept(leaves: list[Leaf]) -> None:
    tagged = [leaf for leaf in leaves if leaf.tags]

    def select(at: int = 0) -> None:
        tagged[at].orphaned = False

    for leaf in leaves:
        leaf.orphaned = True
    select()


from collections import defaultdict, deque


def first_listed(leaves: list[Leaf]) -> None:
    tagged: list[Leaf] = list()
    for leaf in leaves:
        leaf.orphaned = True
        if leaf.tags:
            tagged.append(leaf)
    if tagged:
        tagged[0].orphaned = False


def first_queued(leaves: list[Leaf]) -> None:
    queue: deque[Leaf] = deque()
    for leaf in leaves:
        leaf.orphaned = True
        queue.append(leaf)
    if queue:
        queue[0].orphaned = False


def first_grouped(leaves: list[Leaf]) -> None:
    groups: defaultdict[int, list[Leaf]] = defaultdict(list)
    for leaf in leaves:
        leaf.orphaned = True
        groups[len(leaf.tags)].append(leaf)
    if groups[0]:
        groups[0][0].orphaned = False


def first_slotted(leaves: list[Leaf]) -> None:
    slots: dict[int, Leaf] = dict()
    for leaf in leaves:
        leaf.orphaned = True
        slots[len(leaf.tags)] = leaf
    if 0 in slots:
        slots[0].orphaned = False


class Keeper:
    def __init__(self) -> None:
        self.seen: list[Leaf] = []

    def keep(self, leaves: list[Leaf]) -> None:
        for leaf in leaves:
            leaf.orphaned = True
            self.seen.append(leaf)
        if self.seen:
            self.seen[0].orphaned = False


async def header_async(leaves: list[Leaf]) -> Leaf:
    return leaves[0]


async def headed_async(leaves: list[Leaf]) -> None:
    for leaf in leaves:
        leaf.orphaned = True
    header = await header_async(leaves)
    header.orphaned = False


def counted(leaves: list[Leaf]) -> None:
    tagged = [leaf for leaf in leaves if leaf.tags]

    def count() -> int:
        return len(tagged)

    for leaf in leaves:
        leaf.orphaned = True
    if count():
        tagged[0].orphaned = False
"#;

const ITERATING_CALLERS: &str = r#"from pkg.leaves import (
    Leaf,
    Splitter,
    both,
    first,
    first_touch,
    forward,
    forward_copy,
    forward_copy_first,
    forward_first,
    mark,
    mark_rest,
    mark_values,
    nested,
    touch_each,
)


def sliced(leaves: list[Leaf], at: int) -> None:
    mark(leaves[at:])


def listed(leaves: list[Leaf]) -> None:
    mark(list(leaves))


def by_keyword(leaves: list[Leaf], at: int) -> None:
    mark(leaves=leaves[at:])


def rest(leaves: list[Leaf], at: int) -> None:
    mark_rest(leaves[at:])


def each_touched(leaves: list[Leaf], at: int) -> None:
    touch_each(leaves[at:])


def forwarded(leaves: list[Leaf], at: int) -> None:
    forward(leaves[at:])


def forwarded_copy(leaves: list[Leaf], at: int) -> None:
    forward_copy(leaves[at:])


def by_method(splitter: Splitter, leaves: list[Leaf], at: int) -> None:
    splitter.mark(leaves[at:])


def trailing(leaves: list[Leaf], at: int) -> None:
    rest = leaves[at:]
    if not rest:
        return
    mark(rest)


def first_of(leaves: list[Leaf], at: int) -> None:
    first(leaves[at:])


def first_touched(leaves: list[Leaf], at: int) -> None:
    first_touch(leaves[at:])


def forwarded_first(leaves: list[Leaf], at: int) -> None:
    forward_first(leaves[at:])


def forwarded_copy_first(leaves: list[Leaf], at: int) -> None:
    forward_copy_first(leaves[at:])


def both_of(leaves: list[Leaf], at: int) -> None:
    both(leaves[at:])


def nested_of(groups: list[list[Leaf]], at: int) -> None:
    nested(groups[at:])


def values_of(leaves: dict[str, Leaf]) -> None:
    mark_values(dict(leaves))


def part_of(groups: dict[str, list[Leaf]]) -> dict[str, list[Leaf]]:
    copied = dict(groups)
    mark(copied["k"])
    return copied


from pkg.leaves import headed, headed_by_helper, popped


def popped_of(leaves: list[Leaf]) -> None:
    popped(list(leaves))


def headed_of(leaves: list[Leaf]) -> None:
    headed(list(leaves))


def headed_by_helper_of(leaves: list[Leaf]) -> None:
    headed_by_helper(list(leaves))


from pkg.leaves import headed_twice, picked, selected


def headed_twice_of(leaves: list[Leaf]) -> None:
    headed_twice(leaves[:])


def picked_of(leaves: list[Leaf]) -> None:
    picked(list(leaves))


def selected_of(leaves: list[Leaf]) -> None:
    selected(leaves.copy())


from pkg.leaves import grouped


def grouped_of(leaves: list[Leaf]) -> None:
    grouped(leaves[1:])


from pkg.leaves import first_tagged, found, kept, queued


def first_tagged_of(leaves: list[Leaf]) -> None:
    first_tagged(leaves[:])


def queued_of(leaves: list[Leaf]) -> None:
    queued(list(leaves))


def found_of(leaves: list[Leaf]) -> None:
    found(leaves.copy())


def kept_of(leaves: list[Leaf]) -> None:
    kept(leaves[1:])


from pkg.leaves import Keeper, first_grouped, first_listed, first_queued, first_slotted


def first_listed_of(leaves: list[Leaf]) -> None:
    first_listed(leaves[:])


def first_queued_of(leaves: list[Leaf]) -> None:
    first_queued(list(leaves))


def first_grouped_of(leaves: list[Leaf]) -> None:
    first_grouped(leaves.copy())


def first_slotted_of(leaves: list[Leaf]) -> None:
    first_slotted(leaves[1:])


def kept_by_keeper(keeper: Keeper, leaves: list[Leaf]) -> None:
    keeper.keep(leaves[1:])


from pkg.leaves import counted, headed_async


async def headed_async_of(leaves: list[Leaf]) -> None:
    await headed_async(leaves[1:])


def counted_of(leaves: list[Leaf]) -> None:
    counted(leaves[:])
"#;

#[test]
fn mut115_reads_a_helper_iterating_the_copy_as_a_loop_over_it() {
    let p = Project::new("mut115_iterating_helpers");
    p.write("pkg/__init__.py", "")
        .write("pkg/leaves.py", ITERATING_HELPERS)
        .write("pkg/callers.py", ITERATING_CALLERS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/leaves.py"),
        vec![(47, false)],
        "{diags:#?}"
    );
    assert_eq!(
        claims(&diags, "pkg/callers.py"),
        vec![
            (59, false),
            (63, false),
            (67, false),
            (71, false),
            (75, false),
            (79, false),
            (83, false),
            (88, false),
            (96, false),
            (100, false),
            (104, false),
            (111, false),
            (115, false),
            (119, false),
            (126, false),
            (133, false),
            (137, false),
            (141, false),
            (145, false),
            (152, false),
            (156, false),
            (160, false),
            (164, false),
            (168, false),
            (175, false),
            (179, false)
        ],
        "{diags:#?}"
    );
}

/// Helpers handed a copy of the caller's list of lists that change the inner lists they iterate
/// (`group.remove(x)`, an item store or delete): a shallow copy shares those lists, so the
/// caller's lists change, also for a working copy handed to such a helper on each turn and read
/// again. A helper setting an attribute of each element it iterates, or a field of a record
/// under a constant key (`row["done"] = True`), changes them as a loop over the copy would, on
/// purpose, and the function's own loop over its copy is not reported.
const INNER_LISTS: &str = r#"def _drop_pair(groups, index):
    for group in groups:
        if index in group:
            at = group.index(index)
            group.remove(group[at ^ 1])
            group.remove(index)


def clear_all(groups: list[list[int]]) -> None:
    for group in groups:
        group.clear()


def zero_first(groups):
    for group in groups:
        group[0] = 0


def drop_first(groups):
    for group in groups:
        del group[0]


def mark_all(leaves):
    for leaf in leaves:
        leaf.done = True


def canonical(groups, order):
    work = groups[:]
    result = []
    for index in order:
        result.append([len(group) for group in work])
        _drop_pair(work, index)
    return result


def cleared(groups: list[list[int]], at: int) -> None:
    clear_all(groups[at:])


def zeroed(groups):
    zero_first(list(groups))


def dropped(groups, at):
    drop_first(groups[at:])


def marked(leaves, at):
    mark_all(leaves[at:])


def canonical_inline(groups, order):
    work = groups[:]
    result = []
    for index in order:
        result.append([len(group) for group in work])
        for group in work:
            if index in group:
                group.remove(index)
    return result


def mark_rows(rows):
    for row in rows:
        row["done"] = True
        del row["pending"]


def rows_marked(rows):
    mark_rows(list(rows))
"#;

#[test]
fn mut115_reports_a_helper_changing_the_inner_lists_of_a_copy_it_iterates() {
    let p = Project::new("mut115_inner_lists");
    p.write("pkg/__init__.py", "")
        .write("pkg/pairs.py", INNER_LISTS);
    let diags = diagnostics(&p);
    assert_eq!(
        claims(&diags, "pkg/pairs.py"),
        vec![(34, false), (39, false), (43, false), (47, false)],
        "{diags:#?}"
    );
}

#[test]
fn mut115_reports_the_same_while_ignore_lists_the_rules_on_read_only_values() {
    let p = Project::new("mut115_alone");
    p.write("pkg/__init__.py", "")
        .write("pkg/pairs.py", INNER_LISTS);
    let concise = ["--select", "MUT115", "--output-format", "concise"];
    let (_, all, stderr) = p.check(&concise);
    assert!(all.contains("pkg/pairs.py:34"), "{all}{stderr}");
    let ignoring = [&concise[..], &["--ignore", "MUT202,MUT114"]].concat();
    let (_, alone, stderr) = p.check(&ignoring);
    let reports = |out: &str| -> Vec<String> {
        let lines = out.lines().filter(|line| line.contains("MUT115"));
        lines.map(str::to_owned).collect()
    };
    assert_eq!(reports(&alone), reports(&all), "{stderr}");
}
