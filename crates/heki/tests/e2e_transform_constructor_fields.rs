//! The constructor fields of classes a `dataclass_transform` builds, end to end through the real
//! binary. A field specifier called through a module (`fields.model_field(...)`,
//! `pkg.fields.model_field(...)`) is read as one called by its name: its keywords are judged
//! against the listed specifiers, and the field is keyword-only, renamed or left out of the
//! constructor as they say. Where a specifier has two definitions (one per branch) whose literal
//! `init` or `kw_only` defaults differ, an omitted keyword may mean either: the fields stay
//! unknown. A `__call__` stored on a class object by code outside a metaclass's body (a helper
//! handed the metaclass) may replace the construction: the metaclass's classes stay unknown.
//!
//! Every fixture marks the lines `EFF201` reports in `pkg/passes.py`: `# writes` for a write of
//! `Field.required`, `# unresolved` for a call heki cannot resolve.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-required-writes"
scopes = ["pkg.passes"]
forbid-writes = ["Field.required"]
allow-writes = []
unresolved = "report"
"#;

const MODEL: &str = r#"from __future__ import annotations


class Field:
    def __init__(self) -> None:
        self.required = False


def require(field: Field) -> bool:
    field.required = True
    return True


def noop(field: Field) -> bool:
    return False
"#;

/// `(line, kind)` of every `EFF201` report in `pkg/passes.py`: `writes` or `unresolved`.
fn reported(p: &Project) -> Vec<(u64, &'static str)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "exit {code}: {stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, &'static str)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201" && d["path"] == "pkg/passes.py")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let kind = if message.contains("cannot resolve") {
                "unresolved"
            } else if message.contains("writes `Field.required`") {
                "writes"
            } else {
                panic!("unexpected report: {message}")
            };
            (d["line"].as_u64().unwrap(), kind)
        })
        .collect();
    out.sort();
    out
}

/// `(line, kind)` of every line of `text` ending in a comment `# writes` or `# unresolved`.
fn marked(text: &str) -> Vec<(u64, &'static str)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Some((_, comment)) = line.trim_end().rsplit_once("  # ") else {
            continue;
        };
        for kind in ["writes", "unresolved"] {
            if comment == kind {
                out.push((i as u64 + 1, kind));
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)], passes: &str) {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    for (path, text) in files {
        p.write(path, text);
    }
    p.write("pkg/passes.py", passes);
    assert_eq!(reported(&p), marked(passes), "{name}");
}

const FIELDS: &str = r#"from __future__ import annotations

from typing import Any, dataclass_transform

KW = True


def model_field(
    *,
    default: Any = None,
    kw_only: bool | None = None,
    alias: str | None = None,
    init: bool | None = None,
) -> Any:
    return default


def hidden_field(*, default: Any = None, init: bool = False) -> Any:
    return default


def keyword_field(*, default: Any = None, kw_only: bool = True) -> Any:
    return default


def other_field(*, default: Any = None) -> Any:
    return default


class Registry:
    def model_field(self, *, default: Any = None) -> Any:
        return default


registry = Registry()


@dataclass_transform(field_specifiers=(model_field, hidden_field, keyword_field))
def model(cls: Any) -> Any:
    return cls
"#;

const MODULE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

import pkg.fields
from pkg import fields
from pkg.model import Field, noop


@fields.model
class _ViaModule:
    run: Callable[[Field], bool] = fields.model_field(default=noop)


@fields.model
class _Dotted:
    run: Callable[[Field], bool] = pkg.fields.model_field(default=noop)


@fields.model
class _Aliased:
    run: Callable[[Field], bool] = fields.model_field(alias="hook")


@fields.model
class _Ordered:
    first: Callable[[Field], bool] = fields.keyword_field(default=noop)
    second: Callable[[Field], bool] = fields.model_field(default=noop)


@fields.model
class _Hidden:
    run: Callable[[Field], bool] = fields.hidden_field(default=noop)


@fields.model
class _Unlisted:
    run: Callable[[Field], bool] = fields.other_field(default=noop)


@fields.model
class _Converted:
    run: Callable[[Field], bool] = fields.model_field(converter=str)


@fields.model
class _Unread:
    run: Callable[[Field], bool] = fields.model_field(kw_only=fields.KW)


@fields.model
class _Instance:
    run: Callable[[Field], bool] = fields.registry.model_field(default=noop)
"#;

const MODULE_PASSES: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Aliased,
    _Converted,
    _Dotted,
    _Hidden,
    _Instance,
    _Ordered,
    _Unlisted,
    _Unread,
    _ViaModule,
)
from pkg.model import Field, require

ITEMS = (
    _ViaModule(run=require),
    _Dotted(run=require),
    _Aliased(hook=require),
    _Ordered(require),
    _Hidden(),
    _Unlisted(run=require),
    _Converted(run=require),
    _Unread(run=require),
    _Instance(run=require),
)


def via_module(item: _ViaModule, field: Field) -> None:
    item.run(field)  # writes


def dotted(item: _Dotted, field: Field) -> None:
    item.run(field)  # writes


def aliased(item: _Aliased, field: Field) -> None:
    item.run(field)  # writes


def ordered(item: _Ordered, field: Field) -> None:
    item.second(field)  # writes
    item.first(field)


def hidden(item: _Hidden, field: Field) -> None:
    item.run(field)  # unresolved


def unlisted(item: _Unlisted, field: Field) -> None:
    item.run(field)  # unresolved


def converted(item: _Converted, field: Field) -> None:
    item.run(field)  # unresolved


def unread_keyword_only(item: _Unread, field: Field) -> None:
    item.run(field)  # unresolved


def held_by_an_object(item: _Instance, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// A specifier called through a module reads like one called by its name: its keywords are the
/// allowlisted literals, it must be listed by the transform building the class, and the
/// signature it omits `init=` or `kw_only=` for decides. A method of an object a module holds is
/// no specifier.
#[test]
fn a_field_specifier_called_through_a_module_builds_constructor_fields() {
    check_marks(
        "transform_fields_via_module",
        &[("pkg/fields.py", FIELDS), ("pkg/defs.py", MODULE_DEFS)],
        MODULE_PASSES,
    );
}

const BRANCHED: &str = r#"from __future__ import annotations

from typing import Any, dataclass_transform

FLAG = bool(input())

if FLAG:

    def split_field(*, default: Any = None, kw_only: bool = True) -> Any:
        return default

    def hide_field(*, default: Any = None, init: bool = True) -> Any:
        return default

    def same_field(*, default: Any = None, kw_only: bool = True) -> Any:
        return default

else:

    def split_field(*, default: Any = None, kw_only: bool = False) -> Any:
        return default

    def hide_field(*, default: Any = None, init: bool = False) -> Any:
        return default

    def same_field(*, default: Any = None, kw_only: bool = True) -> Any:
        return default


def plain_field(*, default: Any = None) -> Any:
    return default


@dataclass_transform(field_specifiers=(split_field, hide_field, same_field, plain_field))
def model(cls: Any) -> Any:
    return cls
"#;

const BRANCHED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.branched import model, hide_field, plain_field, same_field, split_field
from pkg.model import Field, noop


@model
class _Split:
    first: Callable[[Field], bool] = split_field(default=noop)
    second: Callable[[Field], bool] = plain_field(default=noop)


@model
class _Hide:
    run: Callable[[Field], bool] = hide_field(default=noop)


@model
class _Same:
    first: Callable[[Field], bool] = same_field(default=noop)
    second: Callable[[Field], bool] = plain_field(default=noop)
"#;

const BRANCHED_PASSES: &str = r#"from __future__ import annotations

from pkg.defs import _Hide, _Same, _Split
from pkg.model import Field, require

ITEMS = (_Split(require), _Hide(), _Same(require))


def split(item: _Split, field: Field) -> None:
    item.first(field)  # unresolved
    item.second(field)


def hide(item: _Hide, field: Field) -> None:
    item.run(field)  # unresolved


def same(item: _Same, field: Field) -> None:
    item.second(field)  # writes
    item.first(field)
"#;

/// Two definitions of a specifier whose literal `init` or `kw_only` defaults differ leave the
/// fields unknown; definitions that agree on them are read.
#[test]
fn a_field_specifier_defined_twice_with_other_defaults_leaves_the_fields_unknown() {
    check_marks(
        "transform_fields_branched",
        &[
            ("pkg/branched.py", BRANCHED),
            ("pkg/defs.py", BRANCHED_DEFS),
        ],
        BRANCHED_PASSES,
    );
}

const META_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import dataclass_transform

from pkg.model import Field


@dataclass_transform()
class ModelMeta(type):
    pass


class ModelBase(metaclass=ModelMeta):
    pass


class _Item(ModelBase):
    run: Callable[[Field], bool]
"#;

const META_PASSES_BUILT: &str = r#"from __future__ import annotations

from pkg.defs import _Item
from pkg.model import Field, require

ITEM = _Item(run=require)


def metaclass_transform(item: _Item, field: Field) -> None:
    item.run(field)  # writes
"#;

const META_PASSES_UNKNOWN: &str = r#"from __future__ import annotations

from pkg.defs import _Item
from pkg.model import Field, require

ITEM = _Item(run=require)


def metaclass_transform(item: _Item, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// A `__call__` stored on a class object by a helper (a receiver that may be one) may replace the
/// construction of every class a metaclass builds; another special method stored there, or a
/// store on an instance, does not.
#[test]
fn a_call_stored_on_a_class_object_leaves_the_metaclass_classes_unknown() {
    for (name, helper, passes) in [
        (
            "attribute",
            "def install(cls, hook):\n    cls.__call__ = hook\n",
            META_PASSES_UNKNOWN,
        ),
        (
            "setattr",
            "def install(cls, hook):\n    setattr(cls, \"__call__\", hook)\n",
            META_PASSES_UNKNOWN,
        ),
        (
            "other_method",
            "def install(cls, hook):\n    cls.__repr__ = hook\n",
            META_PASSES_BUILT,
        ),
        (
            "instance",
            "class Box:\n    def put(self, hook):\n        self.__call__ = hook\n",
            META_PASSES_BUILT,
        ),
    ] {
        check_marks(
            &format!("transform_fields_call_{name}"),
            &[("pkg/defs.py", META_DEFS), ("pkg/helpers.py", helper)],
            passes,
        );
    }
}

const PLAIN_BASES: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass

from pkg.model import Field, noop, require


class Named:
    title = "pass"

    def __init__(self, label: str) -> None:
        self.label = label


class Ranked(Named):
    rank: int
    run: Callable[[Field], bool]


class After:
    def __post_init__(self) -> None:
        object.__setattr__(self, "run", noop)


class Made:
    def __new__(cls, *args: object) -> Made:
        return object.__new__(cls)


class Given:
    run = noop


@dataclass(init=False)
class Uninitialized:
    order: int


def registered(cls: type) -> type:
    return cls


@registered
class Registered:
    pass


@dataclass(frozen=True)
class _Plain(Ranked):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Between(_Plain):
    more: Callable[[Field], bool]


@dataclass(frozen=True)
class _Labeled(Named):
    label: str
    run: Callable[[Field], bool]


@dataclass
class Root:
    run: Callable[[Field], bool] = noop


class Inheriting(Root):
    pass


@dataclass
class Replacing(Root):
    run: Callable[[Field], bool] = require


@dataclass
class _Joined(Inheriting, Replacing):
    pass


@dataclass(frozen=True)
class _After(After):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Made(Made):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Given(Given):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Uninitialized(Uninitialized):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Registered(Registered):
    run: Callable[[Field], bool]
"#;

const PLAIN_BASE_PASSES: &str = r#"from __future__ import annotations

from pkg.defs import _After, _Between, _Given, _Joined, _Labeled, _Made, _Plain, _Registered
from pkg.defs import _Uninitialized
from pkg.model import Field, noop, require

ITEMS = (
    _Plain(require),
    _Between(noop, more=require),
    _Labeled("a", require),
    _After(require),
    _Made(require),
    _Given(require),
    _Uninitialized(require),
    _Registered(require),
)
TYPED = _Plain(lambda field: setattr(field, "required", True))  # writes


def plain(item: _Plain, field: Field) -> None:
    item.run(field)  # writes


def between(item: _Between, field: Field) -> None:
    item.more(field)  # writes


def labeled(item: _Labeled, field: Field) -> None:
    item.run(field)  # writes


def joined(field: Field) -> None:
    run = _Joined().run
    run(field)  # unresolved


def after(item: _After, field: Field) -> None:
    item.run(field)  # unresolved


def made(item: _Made, field: Field) -> None:
    item.run(field)  # unresolved


def given(item: _Given, field: Field) -> None:
    item.run(field)  # unresolved


def uninitialized(item: _Uninitialized, field: Field) -> None:
    item.run(field)  # unresolved


def registered(item: _Registered, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// A base that is no dataclass adds no field, and the generated `__init__` replaces its own,
/// with what that one stores. Its `__post_init__` and `__new__` still run, a name its body binds
/// is the default of the field of that name, a decorator may have made it another class, and
/// Python reads the fields it inherits from a dataclass again, over those of a sibling.
#[test]
fn a_plain_base_leaves_the_constructor_of_a_dataclass() {
    check_marks(
        "dataclass_plain_bases",
        &[("pkg/defs.py", PLAIN_BASES)],
        PLAIN_BASE_PASSES,
    );
}
