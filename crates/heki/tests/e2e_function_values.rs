//! Calls of a function a value holds, end to end through the real binary. A field of a
//! `NamedTuple`, of a dataclass, or of a class a `dataclass_transform` of the project builds
//! holds what the call constructing the instance passed,
//! or its default: in the function constructing it, in a scope nested in that function, in an
//! attribute or a global every store of which binds such an instance, and over a module-level
//! table of instances bound once (one of the values its items hold). A function every `return`
//! of which gives a function it defines, or a function or class a name binds, returns that
//! object, and one every `return` of which gives the same tuple of them returns them by
//! position. A class attribute bound to a `functools.partial` object of a function, read through
//! the class or wrapped in `staticmethod`, and a module global bound to one, call the function
//! with the call's arguments and give what it returns; a class held either way is constructed,
//! and the object it gives is new.
//!
//! Each premise changed leaves the call unresolved: a dataclass with a `__post_init__`, a field
//! a method stores through `object.__setattr__` (or another module, through a receiver of any
//! class), a field of a class nothing guards that some code
//! stores, a copy given other values (`dataclasses.replace`), a table something adds values of
//! unknown type to, `**` unpacking, a subclass of a named tuple, a field specifier the transform
//! does not list or passed a keyword heki does not read, a metaclass transform defining
//! `__call__`, a factory that may return `None` or is annotated with a
//! class, a plain `partial` read on an instance (Python 3.14 binds the instance to it, older
//! versions do not), and a `partial` holding a positional argument.
//!
//! Every fixture marks the lines `EFF201` reports in `pkg/passes.py`: `# writes` for a write of
//! `Field.required`, `# unresolved` for a call heki cannot resolve, `# unknown class` for a write on an object of unknown class.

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

/// `(line, kind)` of every `EFF201` report in `pkg/passes.py`: `writes`, `unresolved` or `unknown class`.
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
            } else if message.contains("on an object of unknown class") {
                "unknown class"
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

/// `(line, kind)` of every line of `text` ending in a comment `# kind` or `# kind, kind`.
fn marked(text: &str) -> Vec<(u64, &'static str)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Some((_, comment)) = line.trim_end().rsplit_once("  # ") else {
            continue;
        };
        for kind in ["writes", "unresolved", "unknown class"] {
            if comment.split(", ").any(|c| c == kind) {
                out.push((i as u64 + 1, kind));
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, defs: &str, passes: &str) {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/defs.py", defs);
    p.write("pkg/passes.py", passes);
    assert_eq!(reported(&p), marked(passes));
}

const FIELD_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field
from typing import NamedTuple

from pkg.model import Field, noop, require


class View(NamedTuple):
    is_opaque: Callable[[Field], bool]
    other: Callable[[Field], bool] = noop


@dataclass(frozen=True)
class Spec:
    name: str
    when: Callable[[Field], bool] | None = None
    run: Callable[[Field], bool] = require
    check: Callable[[Field], bool] = field(default=noop, kw_only=True)


@dataclass(frozen=True)
class Child(Spec):
    extra: Callable[[Field], bool] = noop


SPECS: tuple[Spec, ...] = (Spec("a", when=require), Spec("b", when=noop), Spec("c"))
QUIET: tuple[Spec, ...] = (Spec("b", when=noop), Spec("c"))
BY_NAME = {"a": Spec("a", when=require), "b": Spec("b", when=noop)}
VIEW = View(require)


class Holder:
    def __init__(self) -> None:
        self.view = View(require)

    def opaque(self, field: Field) -> bool:
        return self.view.is_opaque(field)
"#;

/// The fields a constructor binds: by position, by keyword, by a default the class body binds
/// to a function (also a base dataclass's), a keyword-only field, one a generator expression
/// reads through its closure cell, one of the items of a tuple of instances bound once (each
/// value a construction passed, `None` adding nothing: no item of `QUIET` writes), the entry a
/// key of a dict of instances gives, and an instance held in a module global and in an
/// attribute.
const FIELD_CALLS: &str = r#"from __future__ import annotations

import copy

from pkg.defs import BY_NAME, QUIET, SPECS, VIEW, Child, Holder, Spec, View
from pkg.model import Field, noop, require


def copied_plainly(field: Field) -> bool:
    return copy.copy(Spec("a", require)).when(field)  # writes


def by_position(field: Field) -> bool:
    return View(require).is_opaque(field)  # writes


def by_keyword(field: Field) -> bool:
    view = View(is_opaque=require)
    return view.is_opaque(field)  # writes


def a_default_that_writes_nothing(field: Field) -> bool:
    return View(require).other(field)


def a_dataclass_field(field: Field) -> bool:
    spec = Spec("a", when=require)
    return spec.when is not None and spec.when(field)  # writes


def a_default_function(field: Field) -> bool:
    return Spec("a").run(field)  # writes


def a_keyword_only_field(field: Field) -> bool:
    return Spec("a", check=require).check(field)  # writes


def a_base_field(field: Field) -> bool:
    return Child("a", when=noop).run(field)  # writes


def in_a_nested_scope(field: Field) -> bool:
    view = View(require)
    return any(view.is_opaque(f) for f in [field])  # writes


def over_a_table(field: Field) -> bool:
    return any(spec.when is not None and spec.when(field) for spec in SPECS)  # writes


def over_a_table_that_writes_nothing(field: Field) -> bool:
    return any(spec.when is not None and spec.when(field) for spec in QUIET)


def by_a_key(field: Field) -> bool:
    spec = BY_NAME["a"]
    return spec.when is not None and spec.when(field)  # writes


def by_a_key_that_writes_nothing(field: Field) -> bool:
    spec = BY_NAME["b"]
    return spec.when is not None and spec.when(field)


def through_a_global(field: Field) -> bool:
    return VIEW.is_opaque(field)  # writes


def through_an_attribute(field: Field) -> bool:
    return Holder().opaque(field)  # writes
"#;

#[test]
fn a_field_holds_what_its_construction_passed() {
    check_marks("function_values_fields", FIELD_DEFS, FIELD_CALLS);
}

const OPEN_FIELD_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any, NamedTuple

from pkg.model import Field, noop


class View(NamedTuple):
    is_opaque: Callable[[Field], bool]


class SubView(View):
    pass


@dataclass(frozen=True)
class Spec:
    name: str
    when: Callable[[Field], bool] | None = None


@dataclass(frozen=True)
class Posted:
    when: Callable[[Field], bool]

    def __post_init__(self) -> None:
        object.__setattr__(self, "when", noop)


@dataclass(frozen=True)
class Swapped:
    when: Callable[[Field], bool]

    def swap(self, when: Callable[[Field], bool]) -> None:
        object.__setattr__(self, "when", when)


@dataclass(frozen=True)
class Reset:
    when: Callable[[Field], bool]

    def __copy__(self) -> Reset:
        return Reset(noop)


GROWN = [Spec("a", when=noop)]


def grow(when: Any) -> None:
    GROWN.append(Spec("x", when=when))
"#;

/// Where a field may hold another value than the construction passed, or the construction is
/// not the one a generated constructor makes, the call stays unresolved.
const OPEN_FIELD_CALLS: &str = r#"from __future__ import annotations

import copy
import dataclasses
from typing import Any

from pkg.defs import GROWN, Posted, Reset, Spec, SubView, Swapped
from pkg.model import Field, noop, require


def copied_by_a_hook(field: Field) -> bool:
    return copy.copy(Reset(require)).when(field)  # unresolved


def deep_copied_past_a_shallow_hook(field: Field) -> bool:
    return copy.deepcopy(Reset(require)).when(field)  # writes


def with_a_post_init(field: Field) -> bool:
    return Posted(require).when(field)  # unresolved


def stored_by_a_method(field: Field) -> bool:
    return Swapped(noop).when(field)  # unresolved


def replaced(field: Field) -> bool:
    spec = dataclasses.replace(Spec("a", when=noop), when=require)
    return spec.when is not None and spec.when(field)  # unresolved


def copied(field: Field) -> bool:
    spec = dataclasses.replace(Spec("a", when=require))
    return spec.when is not None and spec.when(field)  # writes


def grown(field: Field) -> bool:
    return any(spec.when is not None and spec.when(field) for spec in GROWN)  # unresolved


def unpacked(field: Field, kwargs: dict[str, Any]) -> bool:
    spec = Spec("a", **kwargs)
    return spec.when is not None and spec.when(field)  # unresolved


def a_subclass(field: Field) -> bool:
    return SubView(noop).is_opaque(field)  # unresolved


def through_cls(cls: type[Spec], field: Field) -> bool:
    spec = cls("a", when=noop)
    return spec.when is not None and spec.when(field)  # unresolved
"#;

const PRIVATE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, replace
from typing import NamedTuple

from pkg.model import Field, noop, require


@dataclass(frozen=True)
class _Spec:
    name: str
    run: Callable[[Field], bool]


class _View(NamedTuple):
    check: Callable[[Field], bool] = noop


class _Store:
    def __init__(self, hook: Callable[[Field], bool], *, other: Callable[[Field], bool]) -> None:
        self._hook = hook
        self._other = other

    def fire(self, field: Field) -> bool:
        return self._hook(field)


class _Loud(_Store):
    pass


class _Picked(object):
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Checked:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        if not callable(hook):
            raise TypeError("hook")
        self.hook = hook


@dataclass(frozen=True)
class Spec:
    run: Callable[[Field], bool]


HOOK = require
if __debug__:
    HOOK = noop


def rename(spec: _Spec) -> _Spec:
    return replace(spec, name="c")


PICKED = _Picked(HOOK)
SPECS = (_Spec("a", require), _Spec(name="b", run=noop), Spec(require))
VIEWS = (_View(), _View(noop))
STORE = _Store(require, other=noop)
LOUD = _Loud(require, other=noop)
CHECKED = _Checked(require)
"#;

const PRIVATE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import Spec, _Checked, _Loud, _Picked, _Spec, _Store, _View
from pkg.model import Field


def through_parameter(spec: _Spec, field: Field) -> None:
    spec.run(field)  # writes


def bound_first(spec: _Spec, field: Field) -> None:
    run = spec.run
    run(field)  # writes


def named_tuple_default(view: _View, field: Field) -> None:
    view.check(field)


def through_self(store: _Store, field: Field) -> None:
    store.fire(field)  # writes


def keyword_only(store: _Store, field: Field) -> None:
    store._other(field)


def subclass(loud: _Loud, field: Field) -> None:
    loud._hook(field)  # writes


def either_of_two(picked: _Picked, field: Field) -> None:
    picked.hook(field)  # writes


def public_class(spec: Spec, field: Field) -> None:
    spec.run(field)  # unresolved


def checked_first(checked: _Checked, field: Field) -> None:
    checked.hook(field)  # writes
"#;

/// A field or attribute of a private class holds what every construction of the project
/// passed for it, where the construction is not in view: a frozen dataclass field, a named
/// tuple field with its default, and a parameter `__init__` stores, also on a subclass, by
/// keyword, on a class naming `object` as its base, from a name bound to either of two
/// functions, and by a store every path that returns runs; a copy replacing another field
/// keeps it. A public class may be constructed by code heki does not check.
#[test]
fn a_private_class_holds_what_its_constructions_pass() {
    check_marks("function_values_private", PRIVATE_DEFS, PRIVATE_CALLS);
}

const OPEN_PRIVATE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field, replace
from typing import Any

from pkg.model import Field, noop, require


@dataclass(frozen=True)
class _Given:
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Unpacked:
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class _Replaced:
    run: Callable[[Field], bool]


class _Wrapped:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = staticmethod(hook)


class _Untyped:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Base:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Own(_Base):
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        super().__init__(hook)


class _Made:
    def __new__(cls, hook: Callable[[Field], bool]) -> "_Made":
        return super().__new__(cls)

    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Defaulted:
    def __init__(self, hook: Callable[[Field], bool] = noop) -> None:
        self.hook = hook


@dataclass(frozen=True)
class _Factory:
    run: Callable[[Field], bool] = field(default_factory=lambda: noop)


class _Direct:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Twice:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


@dataclass(frozen=True)
class _Spread:
    run: Callable[[Field], bool]


class _Error(Exception):
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Shared:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class Shared(_Shared):
    pass


class _Maybe:
    def __init__(self, hook: Callable[[Field], bool], enabled: bool) -> None:
        if enabled:
            self.hook = hook


class Base:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Child(Base):
    pass


class _Reset:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Allocated:
    def __new__(cls, *args: object) -> "_Allocated":
        return super().__new__(cls)


class _Late(_Allocated):
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Guarded:
    def __setattr__(self, name: str, value: object) -> None:
        pass

    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Recycled:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


def through_base(cls: type[Base], hook) -> Base:
    return cls(hook)


def reset(item: _Reset) -> None:
    item.__init__(noop)


def reinit(item: _Direct, spread: _Spread, options: dict[str, Any]) -> None:
    _Direct.__init__(item, noop)
    replace(spread, **options)


def recycle(cls: type[_Recycled], item: _Recycled) -> None:
    cls.__init__(item, noop)


def make(run: Callable[[Field], bool], options: dict[str, Any], spec: _Replaced) -> None:
    _Given(run)
    _Unpacked(**options)
    replace(spec, run=run)


def rebind(target) -> None:
    target.hook = noop


ITEMS = (
    _Given(require),
    _Unpacked(require),
    _Replaced(require),
    _Wrapped(require),
    _Untyped(require),
    _Own(require),
    _Made(require),
    _Defaulted(),
    _Factory(),
    _Direct(require),
    _Twice(require, hook=noop),
    _Spread(require),
    _Error(require),
    _Shared(require),
    Shared(require),
    _Maybe(require, True),
    _Child(require),
    _Reset(require),
    _Late(require),
    _Guarded(require),
    _Recycled(require),
)
"#;

const OPEN_PRIVATE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Child,
    _Defaulted,
    _Direct,
    _Error,
    _Factory,
    _Given,
    _Guarded,
    _Late,
    _Made,
    _Maybe,
    _Own,
    _Replaced,
    _Recycled,
    _Reset,
    _Shared,
    _Spread,
    _Twice,
    _Unpacked,
    _Untyped,
    _Wrapped,
)
from pkg.model import Field


def given(item: _Given, field: Field) -> None:
    item.run(field)  # unresolved


def unpacked(item: _Unpacked, field: Field) -> None:
    item.run(field)  # unresolved


def replaced(item: _Replaced, field: Field) -> None:
    item.run(field)  # unresolved


def wrapped(item: _Wrapped, field: Field) -> None:
    item.hook(field)  # unresolved


def untyped(item: _Untyped, field: Field) -> None:
    item.hook(field)  # unresolved


def own_init(item: _Own, field: Field) -> None:
    item.hook(field)  # unresolved


def own_new(item: _Made, field: Field) -> None:
    item.hook(field)  # unresolved


def parameter_default(item: _Defaulted, field: Field) -> None:
    item.hook(field)  # unresolved


def default_factory(item: _Factory, field: Field) -> None:
    item.run(field)  # unresolved


def init_called(item: _Direct, field: Field) -> None:
    item.hook(field)  # unresolved


def bound_twice(item: _Twice, field: Field) -> None:
    item.hook(field)  # unresolved


def replaced_unpacking(item: _Spread, field: Field) -> None:
    item.run(field)  # unresolved


def library_base(item: _Error, field: Field) -> None:
    item.hook(field)  # unresolved


def public_subclass(item: _Shared, field: Field) -> None:
    item.hook(field)  # unresolved


def through_public_base(item: _Child, field: Field) -> None:
    item.hook(field)  # unresolved


def init_called_again(item: _Reset, field: Field) -> None:
    item.hook(field)  # unresolved


def base_allocator(item: _Late, field: Field) -> None:
    item.hook(field)  # unresolved


def own_setattr(item: _Guarded, field: Field) -> None:
    item.hook(field)  # unresolved


def init_called_through_class_object(item: _Recycled, field: Field) -> None:
    item.hook(field)  # unresolved
"#;

/// Each completeness premise broken leaves the call unresolved: a construction passing a value
/// heki does not name, one unpacking `**` keywords, a copy replacing the field with such a
/// value or with `**` keywords, a store of a value other than the parameter, a store through a
/// receiver of unknown class, a subclass with its own
/// `__init__`, a `__new__`, a parameter default or a default factory the construction leaves
/// to bind, `__init__` called on an existing object (also as a bound method), a construction
/// binding the parameter twice (which raises), a base outside the project, a public subclass
/// (which code heki does not check may construct), a store on one branch, a call through a class
/// object of a public base that may be the private class, a `__new__` of a base after the
/// class's own `__init__`, a `__setattr__`, and `__init__` called through a class object on an
/// existing object.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_store_is_not_seen() {
    check_marks(
        "function_values_private_open",
        OPEN_PRIVATE_DEFS,
        OPEN_PRIVATE_CALLS,
    );
}

const GENERATED_DEFS: &str = r#"from __future__ import annotations

import sys
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any, dataclass_transform

from pkg.model import Field, noop, require

SLOTS = sys.version_info >= (3, 10)


@dataclass_transform()
def model(cls: Any) -> Any:
    return cls


@dataclass_transform(kw_only_default=True)
class ModelBase:
    def __init_subclass__(cls, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)


@dataclass
class Loose:
    name: str
    when: Callable[[Field], bool]


@dataclass
class _Loose:
    when: Callable[[Field], bool]
    other: Callable[[Field], bool] = field(default=noop)


@(dataclass(slots=True) if SLOTS else dataclass)
class _Conditional:
    when: Callable[[Field], bool]


@(dataclass(slots=True) if SLOTS else dataclass(init=False))
class _ConditionalInit:
    when: Callable[[Field], bool]


@(dataclass(kw_only=True) if SLOTS else dataclass(kw_only=True, slots=True))
class _ConditionalKeywords:
    when: Callable[[Field], bool]


@(dataclass(kw_only=True) if SLOTS else dataclass)
class _ConditionalMixedKeywords:
    when: Callable[[Field], bool]


@model
class _Modeled:
    name: str
    run: Callable[[Field], bool]


class _Based(ModelBase):
    run: Callable[[Field], bool]


class _Derived(_Based):
    extra: Callable[[Field], bool] = noop


@model
class Modeled:
    run: Callable[[Field], bool]


@dataclass_transform(frozen_default=True, field_specifiers=(field,))
def record(cls: Any) -> Any:
    return cls


@record
class Recorded:
    name: str
    when: Callable[[Field], bool] | None = None


RECORDS: tuple[Recorded, ...] = (Recorded("a", when=require),)
LOOSE = (_Loose(require), _Loose(noop, other=noop))
MODELED = _Modeled("a", require)
BASED = _Based(run=require)
DERIVED = _Derived(run=noop, extra=noop)
"#;

const GENERATED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    RECORDS,
    Loose,
    Modeled,
    _Based,
    _Conditional,
    _ConditionalInit,
    _ConditionalKeywords,
    _ConditionalMixedKeywords,
    _Derived,
    _Loose,
    _Modeled,
)
from pkg.model import Field, noop, require


def in_view(field: Field) -> bool:
    return Loose("a", require).when(field)  # writes


def in_view_quiet(field: Field) -> bool:
    return Loose("a", noop).when(field)


def through_parameter(item: _Loose, field: Field) -> None:
    item.when(field)  # writes


def field_default(item: _Loose, field: Field) -> None:
    item.other(field)


def transform_decorator(item: _Modeled, field: Field) -> None:
    item.run(field)  # writes


def transform_base(item: _Based, field: Field) -> None:
    item.run(field)  # writes


def transform_subclass(item: _Derived, field: Field) -> None:
    item.extra(field)


def transform_in_view(field: Field) -> bool:
    return Modeled(noop).run(field)


def optional_through_a_table(field: Field) -> bool:
    return any(r.when is not None and r.when(field) for r in RECORDS)  # writes


def public_transform(item: Modeled, field: Field) -> None:
    item.run(field)  # unresolved


def conditional_decorator(field: Field) -> bool:
    return _Conditional(require).when(field)  # writes


def conditional_decorator_quiet(field: Field) -> bool:
    return _Conditional(noop).when(field)


def conditional_decorator_keywords(field: Field) -> bool:
    return _ConditionalKeywords(when=require).when(field)  # writes


def conditional_decorator_without_init(field: Field) -> bool:
    return _ConditionalInit(require).when(field)  # unresolved


def conditional_decorator_mixed_keywords(field: Field) -> bool:
    return _ConditionalMixedKeywords(when=require).when(field)  # unresolved
"#;

/// A field of a dataclass that is not frozen, or of a class a `dataclass_transform` of the
/// project builds (through a decorator function, frozen by default or not, or a base class and
/// its subclasses, the base's fields first), holds what the construction in view passed (also
/// an optional field, through a table of instances), and, of a private class, what every
/// construction passes, the field's default among them: no code of the project stores it. A
/// dataclass decorator written as a conditional expression is read as the arguments every branch
/// passes alike: one that leaves `init` on or keyword-only fields in one branch only is not read.
#[test]
fn a_dataclass_or_transform_field_holds_what_its_constructions_pass() {
    check_marks("function_values_generated", GENERATED_DEFS, GENERATED_CALLS);
}

const BUILT_DEFS: &str = r#"from __future__ import annotations

from abc import ABCMeta
from collections.abc import Callable
from dataclasses import field
from typing import Any, Literal, dataclass_transform, overload

from ext.fields import lib_field
from ext.meta import ExternalMeta
from pkg.model import Field, noop, require

OPTIONS: dict[str, Any] = {}
KW = True
NAME = "hook"


def model_field(
    *,
    default: Any = None,
    init: bool = True,
    kw_only: bool = False,
    alias: str | None = None,
    converter: Any = None,
) -> Any:
    return default


def loose_field(*, default: Any = None, kw_only: bool | None = None) -> Any:
    return default


def other_field(*, default: Any = None) -> Any:
    return default


def hidden_field(*, default: Any = None, init: bool = False) -> Any:
    return default


def keyword_field(*, default: Any = None, kw_only: bool = True) -> Any:
    return default


@overload
def over_field(*, default: Any, init: Literal[False]) -> Any: ...
@overload
def over_field(*, default: Any) -> Any: ...
def over_field(*, default: Any = None, init: bool = True) -> Any:
    return default


@dataclass_transform(
    field_specifiers=(
        model_field,
        hidden_field,
        keyword_field,
        loose_field,
        over_field,
        lib_field,
        field,
    )
)
def model(cls: Any) -> Any:
    return cls


@dataclass_transform(field_specifiers=(model_field,))
class ListingMeta(type):
    pass


class ListingBase(metaclass=ListingMeta):
    pass


@dataclass_transform(kw_only_default=True)
class ModelMeta(type):
    pass


@dataclass_transform()
class AbstractMeta(ABCMeta):
    pass


class CallingMeta(ModelMeta):
    def __call__(cls, *args: Any, **kwargs: Any) -> Any:
        return super().__call__(*args, **kwargs)


@dataclass_transform()
class ForeignMeta(ExternalMeta):
    pass


class LayerMeta(type):
    pass


class LayeredMeta(ModelMeta, metaclass=LayerMeta):
    pass


def make_base() -> type:
    return object


class ModelBase(metaclass=ModelMeta):
    pass


class _Item(ModelBase):
    run: Callable[[Field], bool]


class _Abstract(metaclass=AbstractMeta):
    run: Callable[[Field], bool]


class _Called(metaclass=CallingMeta):
    run: Callable[[Field], bool]


class _Foreign(metaclass=ForeignMeta):
    run: Callable[[Field], bool]


class _Unpacked(ModelBase, **OPTIONS):
    run: Callable[[Field], bool]


class _Layered(metaclass=LayeredMeta):
    run: Callable[[Field], bool]


class _Made(make_base(), metaclass=ModelMeta):
    run: Callable[[Field], bool]


class _Watched(ModelBase):
    run: Callable[[Field], bool]


class _Calling(_Watched, metaclass=CallingMeta):
    pass


@model
class _Aliased:
    run: Callable[[Field], bool] = model_field(alias="hook")


@model
class _Ordered:
    first: Callable[[Field], bool] = model_field(kw_only=True, default=noop)
    second: Callable[[Field], bool] = model_field(default=noop)


@model
class _Defaulted:
    hook: Callable[[Field], bool] = model_field(default_factory=list)
    other: Callable[[Field], bool] = model_field(factory=list)


@model
class _Colliding:
    run: Callable[[Field], bool] = model_field(alias="hook")
    hook: Callable[[Field], bool] = model_field(default=noop)


@model
class _Unread:
    run: Callable[[Field], bool] = model_field(kw_only=KW)


@model
class _Renamed:
    run: Callable[[Field], bool] = model_field(alias=NAME)


@model
class _Converted:
    run: Callable[[Field], bool] = model_field(converter=str)


@model
class _Hidden:
    run: Callable[[Field], bool] = model_field(init=False, default=noop)


@model
class _Unlisted:
    run: Callable[[Field], bool] = other_field(default=noop)


class _Pair(ListingBase):
    first: Callable[[Field], bool]
    second: Callable[[Field], bool]


class _Inherited(_Pair, init=False):
    first: Callable[[Field], bool] = model_field(kw_only=True, default=noop)


@model
class _Implicit:
    first: Callable[[Field], bool] = hidden_field(default=noop)
    second: Callable[[Field], bool] = model_field(default=noop)


@model
class _Keyworded:
    first: Callable[[Field], bool] = keyword_field(default=noop)
    second: Callable[[Field], bool] = model_field(default=noop)


@model
class _Overloaded:
    run: Callable[[Field], bool] = over_field(default=noop)


@model
class _Loose:
    run: Callable[[Field], bool] = loose_field(default=noop)


@model
class _Library:
    run: Callable[[Field], bool] = lib_field(default=noop)


@model
class _Standard:
    run: Callable[[Field], bool] = field(default=noop)


ITEMS = (
    _Item(run=require),
    _Called(run=require),
    _Foreign(require),
    _Unpacked(run=require),
    _Layered(run=require),
    _Made(run=require),
    _Watched(run=require),
    _Calling(run=require),
    _Defaulted(),
    _Colliding(hook=require),
    _Unread(run=require),
    _Renamed(hook=require),
    _Aliased(hook=require),
    _Ordered(require),
    _Converted(run=require),
    _Hidden(),
    _Unlisted(run=require),
    _Inherited(require, noop),
    _Implicit(require),
    _Keyworded(require),
    _Overloaded(run=require),
    _Library(run=require),
    _Loose(require),
    _Abstract(run=require),
    _Standard(run=require),
)
"#;

const BUILT_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Abstract,
    _Aliased,
    _Called,
    _Colliding,
    _Converted,
    _Foreign,
    _Hidden,
    _Implicit,
    _Inherited,
    _Item,
    _Keyworded,
    _Layered,
    _Library,
    _Loose,
    _Made,
    _Ordered,
    _Overloaded,
    _Renamed,
    _Standard,
    _Unlisted,
    _Unpacked,
    _Unread,
    _Watched,
)
from pkg.model import Field, noop, require


def metaclass_transform(item: _Item, field: Field) -> None:
    item.run(field)  # writes


def metaclass_in_view(field: Field) -> bool:
    return _Item(run=noop).run(field)


def abstract_metaclass(item: _Abstract, field: Field) -> None:
    item.run(field)  # writes


def metaclass_call(item: _Called, field: Field) -> None:
    item.run(field)  # unresolved


def foreign_metaclass(item: _Foreign, field: Field) -> None:
    item.run(field)  # unresolved


def unpacked_keywords(item: _Unpacked, field: Field) -> None:
    item.run(field)  # unresolved


def layered_metaclass(item: _Layered, field: Field) -> None:
    item.run(field)  # unresolved


def unknown_base(item: _Made, field: Field) -> None:
    item.run(field)  # unresolved


def subclass_metaclass_call(item: _Watched, field: Field) -> None:
    item.run(field)  # unresolved


def colliding_keywords(item: _Colliding, field: Field) -> None:
    item.run(field)  # unresolved


def unread_keyword_only(item: _Unread, field: Field) -> None:
    item.run(field)  # unresolved


def unread_alias(item: _Renamed, field: Field) -> None:
    item.run(field)  # unresolved


def aliased(item: _Aliased, field: Field) -> None:
    item.run(field)  # writes


def aliased_in_view(field: Field) -> bool:
    return _Aliased(hook=require).run(field)  # writes


def ordered(item: _Ordered, field: Field) -> None:
    item.second(field)  # writes
    item.first(field)


def converted(item: _Converted, field: Field) -> None:
    item.run(field)  # unresolved


def hidden(item: _Hidden, field: Field) -> None:
    item.run(field)  # unresolved


def unlisted(item: _Unlisted, field: Field) -> None:
    item.run(field)  # unresolved


def inherited_constructor(item: _Inherited, field: Field) -> None:
    item.first(field)  # unresolved


def implicitly_hidden(item: _Implicit, field: Field) -> None:
    item.second(field)  # unresolved


def implicitly_keyword_only(item: _Keyworded, field: Field) -> None:
    item.second(field)  # writes
    item.first(field)


def overloaded_specifier(item: _Overloaded, field: Field) -> None:
    item.run(field)  # unresolved


def library_specifier(item: _Library, field: Field) -> None:
    item.run(field)  # unresolved


def specifier_default_no_literal(item: _Loose, field: Field) -> None:
    item.run(field)  # writes


def standard_specifier(item: _Standard, field: Field) -> None:
    item.run(field)  # writes
"#;

/// A class a metaclass carrying `dataclass_transform` builds (named by a base) holds in its
/// fields what its constructions pass, while no class along the metaclass's MRO defines or
/// rebinds `__call__`, is outside the project, or has a metaclass of its own, the class
/// statement unpacks no keywords and names no unknown base, and no subclass's metaclass defines
/// `__call__`. A field bound to a field specifier the transform lists, passed only literals of
/// `default`, `default_factory` / `factory`, `kw_only` and `alias`, is a field: `alias` names
/// the keyword binding it, and `kw_only` takes it out of the positions; omitted, the literal
/// default of the specifier's parameter of that name decides, and a default that is no `True`
/// or `False` literal leaves the class's setting. A metaclass deriving from `abc.ABCMeta`
/// carries the transform as one deriving from `type` does. `converter`, `init=False` (passed,
/// a signature default, or a class keyword keeping the inherited constructor), a value that is
/// no literal, two fields one keyword binds, a specifier the transform does not list, and one
/// whose signature heki does not read (overloads, outside the project but `dataclasses.field`)
/// leave the class without fields.
#[test]
fn a_metaclass_transform_or_a_listed_field_specifier_builds_constructor_fields() {
    check_marks("function_values_built", BUILT_DEFS, BUILT_CALLS);
}

const REBOUND_CALL_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any, dataclass_transform

from pkg.model import Field


@dataclass_transform(kw_only_default=True)
class ModelMeta(type):
    pass


class RebindMeta(ModelMeta):
    pass


def _call(cls: Any, *args: Any, **kwargs: Any) -> Any:
    return None


RebindMeta.__call__ = _call


class _Rebound(metaclass=RebindMeta):
    run: Callable[[Field], bool]
"#;

const REBOUND_CALL_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Rebound
from pkg.model import Field, require

ITEM = _Rebound(run=require)


def rebound_call(item: _Rebound, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// A `__call__` bound on the metaclass after its body replaces the generated constructor.
#[test]
fn a_metaclass_call_rebound_after_its_body_leaves_the_fields_unknown() {
    check_marks(
        "function_values_rebound_call",
        REBOUND_CALL_DEFS,
        REBOUND_CALL_CALLS,
    );
}

const KEYWORD_ONLY_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import KW_ONLY, dataclass, field
from typing import Any, dataclass_transform

from pkg.model import Field, noop

KW = True


@dataclass_transform()
def model(cls: Any = None, **options: Any) -> Any:
    return cls


@dataclass_transform(kw_only_default=True)
def keyword_model(cls: Any) -> Any:
    return cls


@dataclass_transform(kw_only_default=KW)
def unread_model(cls: Any) -> Any:
    return cls


@dataclass_transform(kw_only_default=True)
class KeywordBase:
    def __init_subclass__(cls, **kwargs: Any) -> None:
        super().__init_subclass__()


@keyword_model
class _DefaultBase:
    hook: Callable[[Field], bool] = noop


@model
class _DefaultChild(_DefaultBase):
    run: Callable[[Field], bool] = noop


@model(kw_only=True)
class _ArgBase:
    hook: Callable[[Field], bool] = noop


@model
class _ArgChild(_ArgBase):
    run: Callable[[Field], bool] = noop


class _KeywordBased(KeywordBase):
    hook: Callable[[Field], bool] = noop


class _PositionalBased(_KeywordBased, kw_only=False):
    run: Callable[[Field], bool] = noop


@dataclass(kw_only=True)
class _DataBase:
    hook: Callable[[Field], bool] = noop


@dataclass
class _DataChild(_DataBase):
    run: Callable[[Field], bool] = noop


@dataclass
class _FieldBase:
    hook: Callable[[Field], bool] = field(default=noop, kw_only=True)


@dataclass
class _FieldChild(_FieldBase):
    run: Callable[[Field], bool] = noop


@dataclass
class _SentinelBase:
    _: KW_ONLY
    hook: Callable[[Field], bool] = noop


@dataclass
class _SentinelChild(_SentinelBase):
    run: Callable[[Field], bool] = noop


@unread_model
class _UnreadBase:
    hook: Callable[[Field], bool] = noop


@model
class _UnreadChild(_UnreadBase):
    run: Callable[[Field], bool] = noop


@model(kw_only=KW)
class _UnreadArg:
    run: Callable[[Field], bool] = noop


class _InheritedKeyword(_PositionalBased):
    extra: Callable[[Field], bool] = noop
"#;

const KEYWORD_ONLY_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _ArgChild,
    _DataChild,
    _DefaultChild,
    _FieldChild,
    _InheritedKeyword,
    _PositionalBased,
    _SentinelChild,
    _UnreadArg,
    _UnreadChild,
)
from pkg.model import Field, require


def transform_default(field: Field) -> None:
    item = _DefaultChild(require)
    item.run(field)  # writes
    item.hook(field)


def transform_argument(field: Field) -> None:
    item = _ArgChild(require)
    item.run(field)  # writes
    item.hook(field)


def class_keyword(field: Field) -> None:
    item = _PositionalBased(require)
    item.run(field)  # writes
    item.hook(field)


def dataclass_argument(field: Field) -> None:
    item = _DataChild(require)
    item.run(field)  # writes
    item.hook(field)


def field_specifier(field: Field) -> None:
    item = _FieldChild(require)
    item.run(field)  # writes
    item.hook(field)


def sentinel(field: Field) -> None:
    item = _SentinelChild(require)
    item.run(field)  # writes
    item.hook(field)


def unread_default(field: Field) -> None:
    _UnreadChild(require).run(field)  # unresolved


def unread_argument(field: Field) -> None:
    _UnreadArg(require).run(field)  # unresolved


def keyword_of_a_base(field: Field) -> None:
    _InheritedKeyword(require).run(field)  # unresolved
"#;

/// A position binds the first field that is not keyword-only, a base's fields first: a base's
/// fields are keyword-only by the `kw_only_default` of the transform building it, the `kw_only=`
/// its transform's decorator or its class statement passes, `kw_only=True` on a dataclass or a
/// field, or `KW_ONLY`, and the subclass's own are not. Where heki cannot tell whether a class's
/// fields are keyword-only (a default or a `kw_only=` that is no literal, a class keyword of a
/// base other than the transform's default), the fields stay unknown.
#[test]
fn a_position_binds_only_the_fields_that_are_not_keyword_only() {
    check_marks(
        "function_values_keyword_only",
        KEYWORD_ONLY_DEFS,
        KEYWORD_ONLY_CALLS,
    );
}

const OVERLOADED_TRANSFORM_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any, dataclass_transform, overload

from pkg.model import Field, noop


@dataclass_transform()
def model(cls: Any) -> Any:
    return cls


@dataclass_transform(kw_only_default=True)
def keyword_model(cls: Any) -> Any:
    return cls


@overload
@dataclass_transform(kw_only_default=True)
def agreeing_model(cls: Any) -> Any: ...


@overload
@dataclass_transform(kw_only_default=True)
def agreeing_model(*, frozen: bool = False) -> Any: ...


@dataclass_transform(kw_only_default=True)
def agreeing_model(cls: Any = None, **options: Any) -> Any:
    return cls


@overload
@dataclass_transform(kw_only_default=True)
def disagreeing_model(cls: Any) -> Any: ...


@overload
@dataclass_transform()
def disagreeing_model(*, frozen: bool = False) -> Any: ...


def disagreeing_model(cls: Any = None, **options: Any) -> Any:
    return cls


@agreeing_model
class _AgreeingBase:
    hook: Callable[[Field], bool] = noop


@model
class _AgreeingChild(_AgreeingBase):
    run: Callable[[Field], bool] = noop


@disagreeing_model
class _DisagreeingBase:
    hook: Callable[[Field], bool] = noop


@model
class _DisagreeingChild(_DisagreeingBase):
    run: Callable[[Field], bool] = noop


@keyword_model
@model
class _BuiltTwice:
    run: Callable[[Field], bool] = noop
"#;

const OVERLOADED_TRANSFORM_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _AgreeingChild, _BuiltTwice, _DisagreeingChild
from pkg.model import Field, require


def overloads_agree(field: Field) -> None:
    item = _AgreeingChild(require)
    item.run(field)  # writes
    item.hook(field)


def overloads_disagree(field: Field) -> None:
    _DisagreeingChild(require).run(field)  # unresolved


def built_with_two_settings(field: Field) -> None:
    _BuiltTwice(require).run(field)  # unresolved
"#;

/// The overloads and the implementation of a decorator each carry `dataclass_transform`: where
/// their `kw_only_default` agree, the fields of the classes it builds are keyword-only by it;
/// where they differ, heki cannot tell. A class built by two decorators that set keyword-only
/// differently has no known setting either.
#[test]
fn a_transform_with_overloads_or_two_decorators_that_disagree_leaves_the_fields_unknown() {
    check_marks(
        "function_values_overloaded_transform",
        OVERLOADED_TRANSFORM_DEFS,
        OVERLOADED_TRANSFORM_CALLS,
    );
}

const OPEN_GENERATED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any, dataclass_transform

from pkg.model import Field, noop, require


def model_field(*, default: Any) -> Any:
    return default


@dataclass_transform(field_specifiers=(model_field,))
def model(cls: Any) -> Any:
    return cls


@dataclass_transform()
class ModelMeta(type):
    pass


@dataclass_transform()
class FieldsBase:
    carried: Callable[[Field], bool]


class Base:
    def __init__(self, field: Field) -> None:
        pass


class Quiet(Base):
    pass


class Requirer(Base):
    def __init__(self, field: Field) -> None:
        field.required = True


@dataclass
class _Untyped:
    loose: Callable[[Field], bool]


@dataclass
class _Swapped:
    kind: type[Base]

    def swap(self) -> None:
        self.kind = Requirer


@model
class _Specified:
    specified: Callable[[Field], bool] = model_field(default=noop)


@model(init=False)
class _NoInit:
    hook: Callable[[Field], bool] = noop


class _Meta(metaclass=ModelMeta):
    meta: Callable[[Field], bool]


class _Carried(FieldsBase):
    pass


@model
class _Built:
    built: Callable[[Field], bool]


@dataclass
class _Mixed(_Built):
    mixed: Callable[[Field], bool]


@dataclass
class _Shared:
    hook: Callable[[Field], bool]


@dataclass
class Shared(_Shared):
    pass


@model
class _SharedModel:
    run: Callable[[Field], bool]


@model
class SharedModel(_SharedModel):
    pass


@dataclass
class _Guarded:
    hook: Callable[[Field], bool]

    def __setattr__(self, name: str, value: object) -> None:
        pass


@model
class _Watched:
    run: Callable[[Field], bool]


@model
class _Watching(_Watched):
    def __setattr__(self, name: str, value: object) -> None:
        pass


class _Allocating:
    def __new__(cls, *args: object, **kwargs: object) -> "_Allocating":
        return super().__new__(cls)


@dataclass
class _Allocated(_Allocating):
    hook: Callable[[Field], bool]


@model
class _AllocatedModel(_Allocating):
    run: Callable[[Field], bool]


ITEMS = (
    _Untyped(noop),
    _Swapped(Quiet),
    _Specified(noop),
    _NoInit(),
    _Meta(meta=noop),
    _Carried(carried=noop),
    _Mixed(noop, noop),
    _Shared(noop),
    Shared(noop),
    _SharedModel(noop),
    SharedModel(noop),
    _Guarded(noop),
    _Watched(noop),
    _Watching(noop),
    _Allocated(noop),
    _AllocatedModel(noop),
)


def untyped_store(item: Any) -> None:
    item.loose = require
"#;

const OPEN_GENERATED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Allocated,
    _AllocatedModel,
    _Carried,
    _Guarded,
    _Meta,
    _Mixed,
    _NoInit,
    _Shared,
    _SharedModel,
    _Specified,
    _Swapped,
    _Untyped,
    _Watched,
)
from pkg.model import Field


def untyped(item: _Untyped, field: Field) -> None:
    item.loose(field)  # unresolved


def swapped(item: _Swapped, field: Field) -> None:
    item.kind(field)  # writes


def specified(item: _Specified, field: Field) -> None:
    item.specified(field)


def no_init(item: _NoInit, field: Field) -> None:
    item.hook(field)  # unresolved


def metaclass(item: _Meta, field: Field) -> None:
    item.meta(field)


def carried(item: _Carried, field: Field) -> None:
    item.carried(field)  # unresolved


def mixed(item: _Mixed, field: Field) -> None:
    item.mixed(field)  # unresolved


def public_subclass(item: _Shared, field: Field) -> None:
    item.hook(field)  # unresolved


def public_built_subclass(item: _SharedModel, field: Field) -> None:
    item.run(field)  # unresolved


def own_setattr(item: _Guarded, field: Field) -> None:
    item.hook(field)  # unresolved


def subclass_setattr(item: _Watched, field: Field) -> None:
    item.run(field)  # unresolved


def stored_on_one_branch(item: _Maybe, field: Field) -> None:
    item.hook(field)  # unresolved


def base_allocator(item: _Allocated, field: Field) -> None:
    item.hook(field)  # unresolved


def built_base_allocator(item: _AllocatedModel, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// Where a field may hold a value heki does not join, or heki does not read the constructor,
/// the call stays unresolved: a store through a receiver of unknown class, a field specifier
/// of a transform, a transform
/// decorator turning `init` off, a metaclass carrying the transform, a base carrying it that declares fields, a
/// dataclass deriving from a class a transform builds (the dataclass reads no fields from it),
/// a public subclass (which code heki does not check may construct), a `__setattr__` of the
/// class or of a subclass, and a base defining `__new__`.
#[test]
fn a_dataclass_or_transform_field_stays_unknown_where_a_store_is_not_seen() {
    check_marks(
        "function_values_generated_open",
        OPEN_GENERATED_DEFS,
        OPEN_GENERATED_CALLS,
    );
}

const GUARDED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import NamedTuple

from pkg.model import Field


@dataclass(frozen=True)
class Spec:
    run: Callable[[Field], bool]


class View(NamedTuple):
    check: Callable[[Field], bool]
"#;

const GUARDED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import Spec, View
from pkg.model import Field, noop


def frozen_field(field: Field) -> bool:
    return Spec(noop).run(field)


def tuple_field(field: Field) -> bool:
    return View(noop).check(field)
"#;

/// A field of a frozen dataclass holds what its construction passed while no store through a
/// receiver of no class heki knows gets past the class's `__setattr__`: a plain store and
/// `setattr` raise there, `object.__setattr__` and a write through the namespace do not, by name
/// or under a name heki cannot read. A store through a receiver of the class in another module
/// is one too. A named tuple's field refuses every store, and its instance has no namespace.
#[test]
fn a_frozen_field_stays_unknown_where_an_untyped_store_gets_past_its_guard() {
    let p = Project::new("function_values_past_guard");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/defs.py", GUARDED_DEFS)
        .write("pkg/passes.py", GUARDED_CALLS);
    assert_eq!(reported(&p), vec![]);
    let spec = (8, "unresolved");
    for (name, patch, expected) in [
        (
            "plain",
            "def patch(obj, f):\n    obj.run = f\n    setattr(obj, \"check\", f)\n    obj.__setattr__(\"run\", f)\n",
            vec![],
        ),
        (
            "by name",
            "def patch(obj, f):\n    object.__setattr__(obj, \"run\", f)\n",
            vec![spec],
        ),
        (
            "namespace",
            "def patch(obj, f):\n    vars(obj)[\"run\"] = f\n    vars(obj)[\"check\"] = f\n",
            vec![spec],
        ),
        (
            "unnamed",
            "def patch(obj, name, f):\n    object.__setattr__(obj, name, f)\n",
            vec![spec],
        ),
        ("in place", "def patch(obj, f):\n    obj.run |= f\n", vec![]),
        (
            "in place by name",
            "def patch(obj, f):\n    value = obj.run\n    value |= f\n    object.__setattr__(obj, \"run\", value)\n",
            vec![spec],
        ),
        (
            "typed",
            "from pkg.defs import Spec\n\n\ndef patch(obj: Spec, f):\n    object.__setattr__(obj, \"run\", f)\n",
            vec![spec],
        ),
    ] {
        p.write("pkg/patch.py", patch);
        assert_eq!(reported(&p), expected, "{name}");
    }
}

const STORED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any, dataclass_transform

from pkg.model import Field, noop, require


@dataclass_transform()
def model(cls: Any) -> Any:
    return cls


@dataclass_transform(frozen_default=True)
def frozen_model(cls: Any) -> Any:
    return cls


class _Swapped:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook

    def swap(self) -> None:
        self.hook = require


class _Quiet:
    def __init__(self, quiet: Callable[[Field], bool]) -> None:
        self.quiet = quiet

    def swap(self) -> None:
        self.quiet = noop

    def clear(self) -> None:
        self.quiet = None


class _Set:
    def __init__(self, check: Callable[[Field], bool]) -> None:
        self.check = check

    def swap(self) -> None:
        setattr(self, "check", require)


@dataclass(frozen=True)
class _Locked:
    run: Callable[[Field], bool]

    def swap(self) -> None:
        object.__setattr__(self, "run", require)


class _Passed:
    def __init__(self, when: Callable[[Field], bool]) -> None:
        self.when = when


class _Base:
    def __init__(self, act: Callable[[Field], bool]) -> None:
        self.act = act


class _Sub(_Base):
    pass


@dataclass
class _Loose:
    fire: Callable[[Field], bool]

    def maybe(self, enabled: bool) -> None:
        if enabled:
            self.fire = require


@model
class _Modeled:
    step: Callable[[Field], bool]


@frozen_model
class _Frozen:
    done: Callable[[Field], bool]


class _Later:
    def __init__(self, later: Callable[[Field], bool]) -> None:
        self.later = later

    def arm(self) -> Callable[[], None]:
        def fire() -> None:
            self.later = require

        return fire


class _Up:
    def __init__(self, up: Callable[[Field], bool]) -> None:
        self.up = up

    def swap(self) -> None:
        super().__setattr__("up", require)


@dataclass
class _Here:
    here: Callable[[Field], bool]


HERE = _Here(noop)
HERE.here = require
ITEMS = (
    _Swapped(noop),
    _Quiet(noop),
    _Set(noop),
    _Locked(noop),
    _Passed(noop),
    _Sub(noop),
    _Loose(noop),
    _Modeled(noop),
    _Frozen(noop),
    _Later(noop),
    _Up(noop),
)
"#;

const STORED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Base,
    _Frozen,
    _Here,
    _Later,
    _Locked,
    _Loose,
    _Modeled,
    _Passed,
    _Quiet,
    _Set,
    _Sub,
    _Swapped,
    _Up,
)
import pkg.model
from pkg.model import Field, noop, require


def store_elsewhere(item: _Passed, model: _Modeled, frozen: _Frozen) -> None:
    item.when = require
    model.step = require
    frozen.done = require
    pkg.model.LAST = require


def store_through_base(item: _Base) -> None:
    item.act = require


def by_a_method(item: _Swapped, field: Field) -> None:
    item.hook(field)  # writes


def every_value_quiet(item: _Quiet, field: Field) -> None:
    item.quiet(field)


def by_setattr(item: _Set, field: Field) -> None:
    item.check(field)  # writes


def by_object_setattr(item: _Locked, field: Field) -> None:
    item.run(field)  # writes


def in_another_module(item: _Passed, field: Field) -> None:
    item.when(field)  # writes


def through_a_base(item: _Sub, field: Field) -> None:
    item.act(field)  # writes


def on_one_branch(item: _Loose, field: Field) -> None:
    item.fire(field)  # writes


def transform_built(item: _Modeled, field: Field) -> None:
    item.step(field)  # writes


def frozen_by_its_transform(item: _Frozen, field: Field) -> None:
    item.done(field)  # writes


def by_a_closure(item: _Later, field: Field) -> None:
    item.later(field)  # writes


def in_view(field: Field) -> None:
    _Loose(noop).fire(field)  # writes


def in_the_module_body(item: _Here, field: Field) -> None:
    item.here(field)  # writes


def through_super(item: _Up, field: Field) -> None:
    item.up(field)  # writes
"#;

/// Of a private class, the call through an attribute its constructor binds resolves to what
/// every construction passes joined with what every other store through a receiver of the
/// class binds: through `self` in a method (`None` adding nothing), `setattr` and
/// `object.__setattr__` with a constant name (also on a frozen dataclass), a receiver typed
/// with the class in another module or with a base of it, a store on one branch, a field of a
/// class a transform builds (frozen or not), a closure in a method, a module-level store
/// through a global, `super().__setattr__`, and a construction in view whose attribute another
/// store may change.
/// Constructions pass only `noop`, so each report comes from a store of `require`.
#[test]
fn a_private_class_attribute_joins_every_store_through_a_receiver_of_its_class() {
    check_marks("function_values_stored", STORED_DEFS, STORED_CALLS);
}

const OPEN_STORED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any, Protocol

from pkg.model import Field, noop, require


def pick(key: str) -> Any:
    return {"a": require}[key]


class _Computed:
    def __init__(self, computed: Callable[[Field], bool]) -> None:
        self.computed = computed

    def swap(self) -> None:
        self.computed = pick("a")


class _Param:
    def __init__(self, param: Callable[[Field], bool]) -> None:
        self.param = param

    def set(self, param: Callable[[Field], bool]) -> None:
        self.param = param


class _Untyped:
    def __init__(self, untyped: Callable[[Field], bool]) -> None:
        self.untyped = untyped


class _Named:
    def __init__(self, named: Callable[[Field], bool]) -> None:
        self.named = named

    def swap(self, name: str) -> None:
        setattr(self, name, require)


class _Spaced:
    def __init__(self, spaced: Callable[[Field], bool]) -> None:
        self.spaced = spaced

    def swap(self) -> None:
        vars(self)["spaced"] = require


class _Deleted:
    def __init__(self, gone: Callable[[Field], bool]) -> None:
        self.gone = gone

    def drop(self) -> None:
        del self.gone


class _Parent:
    def __init__(self, bound: Callable[[Field], bool]) -> None:
        self.bound = bound


class _Overriding(_Parent):
    def bound(self, field: Field) -> bool:
        return require(field)


class _Root:
    def __init__(self, twice: Callable[[Field], bool]) -> None:
        self.twice = twice


class _Again(_Root):
    def __init__(self, twice: Callable[[Field], bool]) -> None:
        self.twice = twice
        super().__init__(require)


class _HasProto(Protocol):
    proto: Callable[[Field], bool]


class _Proto:
    def __init__(self, proto: Callable[[Field], bool]) -> None:
        self.proto = proto


class _Copied:
    def __init__(self, copied: Callable[[Field], bool]) -> None:
        self.copied = copied

    def copy_to(self, other) -> None:
        self.copied = noop
        other.copied = require


class Public:
    def __init__(self, public: Callable[[Field], bool]) -> None:
        self.public = public

    def swap(self) -> None:
        self.public = require


def rebind(target) -> None:
    target.untyped = require


def through_protocol(target: _HasProto) -> None:
    target.proto = require


ITEMS = (
    _Computed(noop),
    _Param(noop),
    _Untyped(noop),
    _Named(noop),
    _Spaced(noop),
    _Deleted(noop),
    _Parent(noop),
    _Overriding(noop),
    _Again(noop),
    _Proto(noop),
    _Copied(noop),
    Public(noop),
)
"#;

const OPEN_STORED_CALLS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.defs import (
    Public,
    _Again,
    _Computed,
    _Copied,
    _Deleted,
    _Named,
    _Param,
    _Parent,
    _Proto,
    _Spaced,
    _Untyped,
)
from pkg.model import Field


def computed(item: _Computed, field: Field) -> None:
    item.computed(field)  # unresolved


def a_parameter(item: _Param, field: Field) -> None:
    item.param(field)  # unresolved


def set_from(item: _Param, value: Callable[[Field], bool]) -> None:
    item.set(value)


def untyped(item: _Untyped, field: Field) -> None:
    item.untyped(field)  # unresolved


def computed_name(item: _Named, field: Field) -> None:
    item.named(field)  # unresolved


def namespace(item: _Spaced, field: Field) -> None:
    item.spaced(field)  # unresolved


def deleted(item: _Deleted, field: Field) -> None:
    item.gone(field)


def subclass_method(item: _Parent, field: Field) -> None:
    item.bound(field)  # unresolved


def base_init(item: _Again, field: Field) -> None:
    item.twice(field)  # unresolved


def through_a_protocol(item: _Proto, field: Field) -> None:
    item.proto(field)  # unresolved


def public(item: Public, field: Field) -> None:
    item.public(field)  # unresolved


def stored_through_another(item: _Copied, field: Field) -> None:
    item.copied(field)  # unresolved
"#;

/// Each store the join cannot read leaves the call unresolved: a value of no named object, a
/// parameter of a method a public function passes its own parameter to, a store through a receiver of unknown
/// class (also beside a store through `self`) or of a protocol, `setattr` with a computed name, a store through the namespace of an
/// instance, a subclass binding the name to a method, a base's `__init__` storing its own
/// parameter through `super().__init__(...)`, and a public class. A deletion through `self` of
/// an attribute no class binds at class level keeps the join: a read after it raises.
#[test]
fn a_private_class_attribute_stays_unknown_where_another_store_is_not_read() {
    check_marks(
        "function_values_stored_open",
        OPEN_STORED_DEFS,
        OPEN_STORED_CALLS,
    );
}

const DELETED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass

from pkg.model import Field, noop, require


@dataclass
class _Task:
    run: Callable[[Field], bool] = require


@dataclass
class _ByCall:
    run: Callable[[Field], bool] = require


@dataclass
class _ByDunder:
    run: Callable[[Field], bool] = require


@dataclass
class _ByNamespace:
    run: Callable[[Field], bool] = require


@dataclass
class _ByName:
    run: Callable[[Field], bool] = require


@dataclass
class _Popped:
    run: Callable[[Field], bool] = require


@dataclass
class _Cleared:
    run: Callable[[Field], bool] = require


@dataclass
class _Looped:
    run: Callable[[Field], bool] = require


@dataclass
class _Here:
    run: Callable[[Field], bool] = require


@dataclass
class _Itself:
    run: Callable[[Field], bool] = require

    def drop(self, name: str) -> None:
        delattr(self, name)


class _Untyped:
    def __init__(self, gone: Callable[[Field], bool]) -> None:
        self.gone = gone


@dataclass
class _Other:
    run: Callable[[Field], bool] = noop
    other: Callable[[Field], bool] = noop


def drop_here(item: _Here) -> None:
    del item.run


ITEMS = (
    _Task(noop),
    _ByCall(noop),
    _ByDunder(noop),
    _ByNamespace(noop),
    _ByName(noop),
    _Popped(noop),
    _Cleared(noop),
    _Looped(noop),
    _Here(noop),
    _Itself(noop),
    _Untyped(noop),
    _Other(noop),
)
"#;

const DELETED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _ByCall,
    _ByDunder,
    _ByName,
    _ByNamespace,
    _Cleared,
    _Here,
    _Itself,
    _Looped,
    _Other,
    _Popped,
    _Task,
    _Untyped,
)
from pkg.model import Field


def erase(task: _Task) -> None:
    del task.run


def erase_by_call(task: _ByCall) -> None:
    delattr(task, "run")


def erase_by_dunder(task: _ByDunder) -> None:
    object.__delattr__(task, "run")


def erase_from_namespace(task: _ByNamespace) -> None:
    del task.__dict__["run"]


def erase_by_name(task: _ByName, name: str) -> None:
    delattr(task, name)


def erase_popped(task: _Popped) -> None:
    vars(task).pop("run")


def erase_cleared(task: _Cleared) -> None:
    task.__dict__.clear()


def erase_looped(task: _Looped) -> None:
    for name in ("run",):
        delattr(task, name)


def erase_untyped(task) -> None:
    del task.gone


def erase_other(task: _Other) -> None:
    del task.other


def deleted(item: _Task, field: Field) -> None:
    item.run(field)  # unresolved


def by_call(item: _ByCall, field: Field) -> None:
    item.run(field)  # unresolved


def by_dunder(item: _ByDunder, field: Field) -> None:
    item.run(field)  # unresolved


def from_namespace(item: _ByNamespace, field: Field) -> None:
    item.run(field)  # unresolved


def by_name(item: _ByName, field: Field) -> None:
    item.run(field)  # unresolved


def popped(item: _Popped, field: Field) -> None:
    item.run(field)  # unresolved


def cleared(item: _Cleared, field: Field) -> None:
    item.run(field)  # unresolved


def looped(item: _Looped, field: Field) -> None:
    item.run(field)  # unresolved


def in_its_module(item: _Here, field: Field) -> None:
    item.run(field)  # unresolved


def by_name_on_self(item: _Itself, field: Field) -> None:
    item.run(field)  # unresolved


def untyped(item: _Untyped, field: Field) -> None:
    item.gone(field)


def another_attribute(item: _Other, field: Field) -> None:
    item.run(field)
"#;

/// A deletion of the attribute, which leaves a read to find the class's default (here a
/// function, which an instance reads as a bound method) or raise, leaves the call unresolved,
/// however it is spelled: `del obj.attr` (in another module or the class's own), `delattr` and
/// `object.__delattr__` with a constant name or one a loop takes from constants, a key of the
/// instance's namespace removed or the namespace cleared, and a computed name (also through
/// `self`). A deletion through a receiver of unknown class of an attribute no class binds at
/// class level, and a deletion of another attribute, keep the join.
#[test]
fn a_private_class_attribute_stays_unknown_where_another_module_deletes_it() {
    check_marks("function_values_deleted", DELETED_DEFS, DELETED_CALLS);
}

const PARAM_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


def pick(key: str) -> Any:
    return {"a": require}[key]


def _logged(method: Any) -> Any:
    return method


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


class _Quiet:
    def __init__(self, quiet: Callable[[Field], bool]) -> None:
        self.quiet = quiet

    def use(self, fn: Callable[[Field], bool] | None = None) -> None:
        self.quiet = fn


class _Wired:
    def __init__(self, act: Callable[[Field], bool]) -> None:
        self.act = act

    def set(self, fn: Callable[[Field], bool]) -> None:
        self.act = fn


def _inner(item: _Wired, fn: Callable[[Field], bool]) -> None:
    item.set(fn)


def _outer(item: _Wired, fn: Callable[[Field], bool]) -> None:
    _inner(item, fn=fn)


class _Base:
    def __init__(self, step: Callable[[Field], bool]) -> None:
        self.step = step

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.step = fn


class _Child(_Base):
    def put(self, fn: Callable[[Field], bool]) -> None:
        super().put(fn)


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


def _make(fn: Callable[[Field], bool]) -> _Made:
    return _Made(fn)


class _Unbound:
    def __init__(self, unbound: Callable[[Field], bool]) -> None:
        self.unbound = unbound

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.unbound = fn


class _Unknown:
    def __init__(self, unknown: Callable[[Field], bool]) -> None:
        self.unknown = unknown

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.unknown = fn


class _Star:
    def __init__(self, star: Callable[[Field], bool]) -> None:
        self.star = star

    def take(self, fn: Callable[[Field], bool]) -> None:
        self.star = fn


class _Keywords:
    def __init__(self, keywords: Callable[[Field], bool]) -> None:
        self.keywords = keywords

    def grab(self, fn: Callable[[Field], bool]) -> None:
        self.keywords = fn


class _Escaped:
    def __init__(self, escaped: Callable[[Field], bool]) -> None:
        self.escaped = escaped

    def hold(self, fn: Callable[[Field], bool]) -> None:
        self.escaped = fn


class _Dunder:
    def __init__(self, dunder: Callable[[Field], bool]) -> None:
        self.dunder = dunder

    def __call__(self, fn: Callable[[Field], bool]) -> None:
        self.dunder = fn


class _Decorated:
    def __init__(self, decorated: Callable[[Field], bool]) -> None:
        self.decorated = decorated

    @_logged
    def keep(self, fn: Callable[[Field], bool]) -> None:
        self.decorated = fn


class _Untyped:
    def __init__(self, untyped: Callable[[Field], bool]) -> None:
        self.untyped = untyped

    def attach(self, fn: Callable[[Field], bool]) -> None:
        self.untyped = fn


class _Handed:
    def __init__(self, handed: Callable[[Field], bool]) -> None:
        self.handed = handed

    def set(self, fn: Callable[[Field], bool]) -> None:
        self.handed = fn


def _hand(item: _Handed, fn: Callable[[Field], bool]) -> None:
    item.set(fn)


HANDS = [_hand]


def attach_any(obj: Any) -> None:
    obj.attach(noop)


def setup(
    unknown: _Unknown,
    star: _Star,
    keywords: _Keywords,
    escaped: _Escaped,
    dunder: _Dunder,
    decorated: _Decorated,
    fns: list[Callable[[Field], bool]],
    opts: dict[str, Any],
) -> None:
    unknown.put(pick("a"))
    star.take(*fns)
    keywords.grab(**opts)
    escaped.hold(noop)
    keep = escaped.hold
    keep(noop)
    dunder(noop)
    decorated.keep(noop)


ITEMS = (
    _Store(noop),
    _Quiet(noop),
    _Wired(noop),
    _Child(noop),
    _Unbound(noop),
    _Unknown(noop),
    _Star(noop),
    _Keywords(noop),
    _Escaped(noop),
    _Dunder(noop),
    _Decorated(noop),
    _Untyped(noop),
    _Handed(noop),
)
"#;

const PARAM_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Child,
    _Decorated,
    _Dunder,
    _Escaped,
    _Handed,
    _Keywords,
    _Made,
    _Quiet,
    _Star,
    _Store,
    _Unbound,
    _Unknown,
    _Untyped,
    _Wired,
    _hand,
    _make,
    _outer,
)
from pkg.model import Field, noop, require


def wire(store: _Store, quiet: _Quiet, wired: _Wired, child: _Child, handed: _Handed) -> None:
    store.use(require)
    quiet.use()
    quiet.use(fn=noop)
    _outer(wired, require)
    child.put(require)
    _Unbound.use(_Unbound(noop), require)
    _hand(handed, noop)


def by_a_method(item: _Store, field: Field) -> None:
    item.run(field)  # writes


def every_call_quiet(item: _Quiet, field: Field) -> None:
    item.quiet(field)


def handed_down_a_chain(item: _Wired, field: Field) -> None:
    item.act(field)  # writes


def through_super(item: _Child, field: Field) -> None:
    item.step(field)  # writes


def made_by_a_factory(field: Field) -> None:
    item = _make(require)
    item.made(field)  # writes


def made_elsewhere(item: _Made, field: Field) -> None:
    item.made(field)  # writes


def on_the_class(item: _Unbound, field: Field) -> None:
    item.unbound(field)  # writes


def unknown_value(item: _Unknown, field: Field) -> None:
    item.unknown(field)  # unresolved


def star_args(item: _Star, field: Field) -> None:
    item.star(field)  # unresolved


def star_keywords(item: _Keywords, field: Field) -> None:
    item.keywords(field)  # unresolved


def escaped(item: _Escaped, field: Field) -> None:
    item.escaped(field)  # unresolved


def a_dunder(item: _Dunder, field: Field) -> None:
    item.dunder(field)  # unresolved


def decorated(item: _Decorated, field: Field) -> None:
    item.decorated(field)  # unresolved


def unknown_receiver(item: _Untyped, field: Field) -> None:
    item.untyped(field)  # unresolved


def handed_on_as_a_value(item: _Handed, field: Field) -> None:
    item.handed(field)  # unresolved
"#;

/// A parameter a store or a construction binds holds what every call of its function passes
/// there, where heki sees every call: a method storing its parameter through `self`, one a
/// private function hands its own parameter to (also by keyword, down a chain), `super()` of an
/// override, a private factory constructing the class, a method called on the class object, and
/// a `None` default left. Each call stays unresolved where a call heki does not read may pass
/// something else: a value of no named object, `*` or `**` unpacking, the method loaded as a
/// value, a dunder method, a decorator replacing the method, a call through a receiver of
/// unknown class, and a function handed on as a value.
#[test]
fn a_private_class_attribute_joins_what_the_calls_of_a_storing_method_pass() {
    check_marks("function_values_param_stores", PARAM_DEFS, PARAM_CALLS);
}

const COMPUTED_GETATTR_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


def wire(store: _Store, obj: Any, name: str) -> None:
    store.use(noop)
    getattr(obj, name)(require)


ITEMS = (_Store(noop),)
"#;

const COMPUTED_GETATTR_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Store
from pkg.model import Field


def by_a_method(item: _Store, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// `getattr` with a computed name may call any function with any value.
#[test]
fn a_private_class_attribute_stays_unknown_where_getattr_may_call_its_method() {
    check_marks(
        "function_values_param_getattr",
        COMPUTED_GETATTR_DEFS,
        COMPUTED_GETATTR_CALLS,
    );
}

// No `from __future__ import annotations`: the module evaluates its annotations.
const HANDED_ON_DEFS: &str = r#"import functools
from collections.abc import Callable
from dataclasses import dataclass

import pytest

from pkg.model import Field, noop, require

REGISTRY: list = []


def build(factory, hook):
    return factory(hook)


def register(cls):
    REGISTRY.append(cls)
    return cls


class _Passed:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Mapped:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Partial:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Listed:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Defaulted:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Returned:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Aliased:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Classy:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook

    @classmethod
    def kind(cls) -> type:
        return cls


class _Plugin:
    def __init_subclass__(cls) -> None:
        REGISTRY.append(cls)


class _Sub(_Plugin):
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


@register
class _Decorated:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


@pytest.fixture
class _Fixtured:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Typed:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Paired:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Checked:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook

    def again(self) -> str:
        return super(_Checked, self).__repr__()


class _Tested:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Annotated:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Based:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook


class _Derived(_Based):
    pass


class _Called:
    def __init__(self, hook: Callable[[Field], bool]) -> None:
        self.hook = hook

    @classmethod
    def make(cls) -> "_Called":
        return cls(require)


@dataclass(frozen=True)
class _Data:
    run: Callable[[Field], bool]


_ALIAS = _Aliased
TABLE = {"listed": _Listed}
PAIRED = (_Paired, noop)


def make(factory=_Defaulted):
    return factory(noop)


def kind():
    return _Returned


def remake(item: _Typed) -> None:
    build(type(item), noop)


def inspect(value: object, item: _Annotated) -> _Annotated:
    if isinstance(value, (_Checked, _Tested)) or issubclass(type(value), _Tested):
        return item
    if type(value) is _Checked:
        return item
    return item


build(_Passed, noop)
build(_ALIAS, noop)
list(map(_Mapped, [noop]))
functools.partial(_Partial)(noop)
_Called.make()
ITEMS = (
    _Passed(require),
    _Mapped(require),
    _Partial(require),
    _Listed(require),
    _Defaulted(require),
    _Returned(require),
    _Aliased(require),
    _Classy(require),
    _Sub(require),
    _Decorated(require),
    _Fixtured(require),
    _Typed(require),
    _Paired(require),
    _Checked(require),
    _Tested(require),
    _Annotated(require),
    _Derived(require),
    _Called(require),
    _Data(require),
)
"#;

const HANDED_ON_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    _Aliased,
    _Annotated,
    _Based,
    _Called,
    _Checked,
    _Classy,
    _Data,
    _Decorated,
    _Defaulted,
    _Fixtured,
    _Listed,
    _Mapped,
    _Partial,
    _Paired,
    _Passed,
    _Returned,
    _Sub,
    _Tested,
    _Typed,
)
from pkg.model import Field


def passed(item: _Passed, field: Field) -> None:
    item.hook(field)  # unresolved


def mapped(item: _Mapped, field: Field) -> None:
    item.hook(field)  # unresolved


def partial(item: _Partial, field: Field) -> None:
    item.hook(field)  # unresolved


def listed(item: _Listed, field: Field) -> None:
    item.hook(field)  # unresolved


def defaulted(item: _Defaulted, field: Field) -> None:
    item.hook(field)  # unresolved


def returned(item: _Returned, field: Field) -> None:
    item.hook(field)  # unresolved


def aliased(item: _Aliased, field: Field) -> None:
    item.hook(field)  # unresolved


def class_method(item: _Classy, field: Field) -> None:
    item.hook(field)  # unresolved


def subclass_hook(item: _Sub, field: Field) -> None:
    item.hook(field)  # unresolved


def decorated(item: _Decorated, field: Field) -> None:
    item.hook(field)  # unresolved


def fixtured(item: _Fixtured, field: Field) -> None:
    item.hook(field)  # unresolved


def type_of(item: _Typed, field: Field) -> None:
    item.hook(field)  # unresolved


def paired(item: _Paired, field: Field) -> None:
    item.hook(field)  # unresolved


def checked(item: _Checked, field: Field) -> None:
    item.hook(field)  # writes


def tested(item: _Tested, field: Field) -> None:
    item.hook(field)  # writes


def annotated(item: _Annotated, field: Field) -> None:
    item.hook(field)  # writes


def base(item: _Based, field: Field) -> None:
    item.hook(field)  # writes


def called(item: _Called, field: Field) -> None:
    item.hook(field)  # writes


def dataclass_field(item: _Data, field: Field) -> None:
    item.run(field)  # writes
"#;

/// A private class object handed to code heki does not follow may be constructed there with
/// positions no construction in view passes: passed to a function that calls it (also under a
/// private alias), to `map` or `functools.partial`, held in a display (a dict, a stored
/// tuple), a parameter default, returned, returned as `cls` by a class method, registered by a
/// base's `__init_subclass__`, received by a class decorator (a pytest fixture too), or as
/// `type(obj)`. A class only
/// tested (`isinstance` with a tuple, `issubclass`, `is`, `super`), annotated, subclassed,
/// called through a class method, or built by `@dataclass` keeps the join.
#[test]
fn a_private_class_attribute_stays_unknown_where_the_class_object_is_handed_on() {
    check_marks("function_values_handed_on", HANDED_ON_DEFS, HANDED_ON_CALLS);
}

/// A class object only the annotations of a nested `def` read is not handed on: the function
/// keeps it for its annotations, evaluated where the `def` stands before 3.14 and lazily from
/// 3.14, where the class's cell is captured for them. A cell the body reads is a value it may
/// hand on.
#[test]
fn a_private_class_read_only_by_lazy_annotations_keeps_its_attributes() {
    let source = |helper_body: &str| {
        format!(
            r#"import time


async def main():
    class _Priv:
        def __init__(self, fn):
            self.fn = fn

        def run(self):
            self.fn(1)

    def helper(p: _Priv) -> None:
        {helper_body}

    _Priv(time.sleep).run()
    return helper
"#
        )
    };
    let p = Project::new("function_values_lazy_annotation_cell");
    p.write("pyproject.toml", "[project]\nname = \"p\"\n");
    for (body, version, reported) in [
        ("pass", "py313", true),
        ("pass", "py314", true),
        ("pass", "py315", true),
        ("return _Priv", "py314", false),
    ] {
        p.write("m.py", &source(body));
        let (_, out, _) = p.check(&["--target-version", version, "m.py"]);
        assert_eq!(
            out.contains("EFF101"),
            reported,
            "{body} on {version}: {out}"
        );
    }
}

const RESOLVED_CALLEE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


def _make(fn: Callable[[Field], bool]) -> _Made:
    return _Made(fn)


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


ITEMS = (_Made(noop), _Store(noop))
"#;

const ALIASED_CALLEE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Made
from pkg.defs import _make as _create
from pkg.model import Field, require


def wire_by_alias() -> None:
    _create(require)


def made(item: _Made, field: Field) -> None:
    item.made(field)  # writes
"#;

const QUALIFIED_GETATTR_CALLS: &str = r#"from __future__ import annotations

import builtins
from typing import Any

from pkg.defs import _Store
from pkg.model import Field, noop, require


def wire(store: _Store) -> None:
    store.use(noop)


def wire_by_name(obj: Any, name: str) -> None:
    builtins.getattr(obj, name)(require)  # unresolved


def stored(item: _Store, field: Field) -> None:
    item.run(field)  # unresolved
"#;

/// The calls are found by the function the callee resolves to: a private factory imported
/// under another private name passes its argument on, and `getattr` with a computed name
/// through the `builtins` module may call any method with any value.
#[test]
fn a_private_class_attribute_joins_the_calls_its_callee_resolves_to() {
    check_marks(
        "function_values_param_aliased",
        RESOLVED_CALLEE_DEFS,
        ALIASED_CALLEE_CALLS,
    );
    check_marks(
        "function_values_param_qualified_getattr",
        RESOLVED_CALLEE_DEFS,
        QUALIFIED_GETATTR_CALLS,
    );
}

const PASSED_ARGUMENT_DEFS: &str = r#"from __future__ import annotations

import json
from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


class _Chosen:
    def __init__(self, chosen: Callable[[Field], bool]) -> None:
        self.chosen = chosen

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.chosen = fn


class _Dumped:
    def __init__(self, dumped: Callable[[Field], bool]) -> None:
        self.dumped = dumped

    def dump(self, fn: Callable[[Field], bool]) -> None:
        self.dumped = fn


class _Sent:
    def __init__(self, sent: Callable[[Field], bool]) -> None:
        self.sent = sent

    def send(self, fn: Callable[[Field], bool]) -> None:
        self.sent = fn


class _Hooked:
    def __init__(self, hooked: Callable[[Field], bool]) -> None:
        self.hooked = hooked

    def hook(self, fn: Callable[[Field], bool]) -> None:
        self.hooked = fn


class _Twice:
    def __init__(self, twice: Callable[[Field], bool]) -> None:
        self.twice = twice

    def bind(self, fn: Callable[[Field], bool]) -> None:
        self.twice = fn


class _Defaulted:
    def __init__(self, defaulted: Callable[[Field], bool]) -> None:
        self.defaulted = defaulted

    def reset(self, fn: Callable[[Field], bool] = noop) -> None:
        self.defaulted = fn


class _Gotten:
    def __init__(self, gotten: Callable[[Field], bool]) -> None:
        self.gotten = gotten

    def take(self, fn: Callable[[Field], bool]) -> None:
        self.gotten = fn


async def fetch() -> int:
    return 1


HOOKS: list[Any] = []


def wire(
    chosen: _Chosen,
    dumped: _Dumped,
    sent: _Sent,
    twice: _Twice,
    defaulted: _Defaulted,
    gotten: _Gotten,
    key: str,
    fp: Any,
    obj: Any,
) -> None:
    chosen.use({"a": noop, "b": require}[key])
    dumped.dump(noop)
    json.dump({}, fp)
    sent.send(noop)
    fetch().send(None)
    HOOKS.append(obj.hook)
    twice.bind(noop)
    twice.bind(require, fn=noop)
    defaulted.reset()
    HOOKS.append(getattr(gotten, "take"))


ITEMS = (
    _Chosen(noop),
    _Dumped(noop),
    _Sent(noop),
    _Hooked(noop),
    _Twice(noop),
    _Defaulted(noop),
    _Gotten(noop),
)
"#;

const PASSED_ARGUMENT_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Chosen, _Defaulted, _Dumped, _Gotten, _Hooked, _Sent, _Twice
from pkg.model import Field


def one_of_a_table(item: _Chosen, field: Field) -> None:
    item.chosen(field)  # writes


def a_library_function_of_the_name(item: _Dumped, field: Field) -> None:
    item.dumped(field)


def a_coroutine_method_of_the_name(item: _Sent, field: Field) -> None:
    item.sent(field)  # unresolved


def loaded_through_an_unknown_receiver(item: _Hooked, field: Field) -> None:
    item.hooked(field)  # unresolved


def bound_twice(item: _Twice, field: Field) -> None:
    item.twice(field)


def a_default_left_out(item: _Defaulted, field: Field) -> None:
    item.defaulted(field)  # unresolved


def got_under_a_constant_name(item: _Gotten, field: Field) -> None:
    item.gotten(field)  # unresolved
"#;

/// What each call of a storing method passes: an item of a table of functions is one of them,
/// a library module's function of the same name runs no project method, and a call binding the
/// parameter both by position and by keyword raises `TypeError`. A method of the same name on a
/// coroutine, the method loaded through a receiver of unknown class or through `getattr` with
/// a constant name, and a default other than `None` left out may pass anything.
#[test]
fn a_private_class_attribute_joins_what_each_call_of_a_storing_method_binds() {
    check_marks(
        "function_values_param_arguments",
        PASSED_ARGUMENT_DEFS,
        PASSED_ARGUMENT_CALLS,
    );
}

const DEFINITIONS_DEFS: &str = r#"from __future__ import annotations

import os
from collections.abc import Callable

from pkg.model import Field, noop


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


class _Built:
    def __init__(self, built: Callable[[Field], bool]) -> None:
        self.built = built


if os.environ.get("FN"):

    def _make(fn: Callable[[Field], bool]) -> _Made:
        return _Made(fn)

    def _build(fn: Callable[[Field], bool]) -> _Built:
        return _Built(fn)

else:

    def _make(run: Callable[[Field], bool]) -> _Made:
        return _Made(run)

    def _build(fn: Callable[[Field], bool]) -> _Built:
        return _Built(fn)


ITEMS = (_Made(noop), _Built(noop))
"#;

const DEFINITIONS_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _build, _Built, _make, _Made
from pkg.model import Field, require


def wire() -> None:
    _make(fn=require)
    _build(fn=require)


def bound_by_another_signature(item: _Made, field: Field) -> None:
    item.made(field)  # unresolved


def alike_definitions(item: _Built, field: Field) -> None:
    item.built(field)  # writes
"#;

/// Definitions of one name on different paths that take other parameters bind a call's
/// arguments each by its own: `_make(fn=require)` binds `fn` of one and raises with the other,
/// so what the calls pass is not known. Definitions taking the same parameters bind alike.
#[test]
fn a_private_class_attribute_stays_unknown_where_definitions_bind_arguments_differently() {
    check_marks(
        "function_values_param_definitions",
        DEFINITIONS_DEFS,
        DEFINITIONS_CALLS,
    );
}

const ALIAS_DEFS: &str = r#"from __future__ import annotations

import os
from collections.abc import Callable

from pkg.model import Field, noop


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


class _Spare:
    def __init__(self, spare: Callable[[Field], bool]) -> None:
        self.spare = spare


class _Picked:
    def __init__(self, picked: Callable[[Field], bool]) -> None:
        self.picked = picked


class _Kept:
    def __init__(self, kept: Callable[[Field], bool]) -> None:
        self.kept = kept


class _Qualified:
    def __init__(self, qualified: Callable[[Field], bool]) -> None:
        self.qualified = qualified


def _qualify(fn: Callable[[Field], bool]) -> _Qualified:
    return _Qualified(fn)


class _Handed:
    def __init__(self, handed: Callable[[Field], bool]) -> None:
        self.handed = handed


def _hand(fn: Callable[[Field], bool]) -> _Handed:
    return _Handed(fn)


def _make(fn: Callable[[Field], bool]) -> _Made:
    return _Made(fn)


def _spare(fn: Callable[[Field], bool]) -> _Spare:
    return _Spare(fn)


def _pick(fn: Callable[[Field], bool]) -> _Picked:
    return _Picked(noop)


def _picked(fn: Callable[[Field], bool]) -> _Picked:
    return _Picked(fn)


def _keep(fn: Callable[[Field], bool]) -> _Kept:
    return _Kept(noop)


def _kept(fn: Callable[[Field], bool]) -> _Kept:
    return _Kept(fn)


_create = _make
_spared = _spare
_qualified = _qualify
if os.environ.get("PICK"):
    _pick = _picked
    _keep = _kept

ITEMS = (_Made(noop), _Spare(noop), _Picked(noop), _Kept(noop), _Qualified(noop), _Handed(noop))
"#;

const ALIAS_CALLS: &str = r#"from __future__ import annotations

from typing import Any

from pkg import defs
from pkg.defs import _create, _Handed, _Kept, _keep, _Made, _Picked, _pick, _Qualified, _Spare, _spared
from pkg.model import Field, noop, require

HANDLERS: list[Any] = []


def wire() -> None:
    _create(require)
    _spared(noop)
    _pick(require)
    HANDLERS.append(_keep)
    defs._qualified(require)
    HANDLERS.append(defs._hand)


def through_an_alias(item: _Made, field: Field) -> None:
    item.made(field)  # writes


def through_an_alias_passing_another_function(item: _Spare, field: Field) -> None:
    item.spare(field)


def one_of_the_functions_a_name_holds(item: _Picked, field: Field) -> None:
    item.picked(field)  # writes


def handed_on_through_such_a_name(item: _Kept, field: Field) -> None:
    item.kept(field)  # unresolved


def through_an_alias_read_on_its_module(item: _Qualified, field: Field) -> None:
    item.qualified(field)  # writes


def handed_on_from_its_module(item: _Handed, field: Field) -> None:
    item.handed(field)  # unresolved
"#;

/// A module alias of a private function (`_create = _make`), called from another module (also
/// on the module, `defs._qualified(fn)`), passes its arguments to the function, and a name the module binds to different functions
/// on different paths passes them to each; handed on as a value, any function it holds may be
/// called with anything.
#[test]
fn a_private_class_attribute_joins_the_calls_through_a_module_alias() {
    check_marks(
        "function_values_param_module_alias",
        ALIAS_DEFS,
        ALIAS_CALLS,
    );
}

const SUPER_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


class _Right:
    def __init__(self, step: Callable[[Field], bool]) -> None:
        self.step = step

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.step = fn


class _Left:
    def put(self, fn: Callable[[Field], bool]) -> None:
        super().put(fn)


class _Diamond(_Left, _Right):
    pass


class _Root:
    def __init__(self, a: Callable[[Field], bool], b: Callable[[Field], bool]) -> None:
        self.a = a
        self.b = b

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.a = fn


class _Mid(_Root):
    def put(self, fn: Callable[[Field], bool]) -> None:
        super().put(fn)


class _Leaf(_Mid):
    def put(self, fn: Callable[[Field], bool]) -> None:
        self.b = fn


class _Base:
    def __init__(self, step: Callable[[Field], bool], extra: Callable[[Field], bool]) -> None:
        self.step = step
        self.extra = extra

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.step = fn


class _Child(_Base):
    def put(self, fn: Callable[[Field], bool]) -> None:
        self.extra = fn


class _Kind:
    def __init__(self, step: Callable[[Field], bool], extra: Callable[[Field], bool]) -> None:
        self.step = step
        self.extra = extra

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.step = fn

    @classmethod
    def wire(cls, kind: _Kind) -> None:
        cls.put(kind, require)


class _SubKind(_Kind):
    def put(self, fn: Callable[[Field], bool]) -> None:
        self.extra = fn


def wire(diamond: _Diamond, leaf: _Leaf, base: _Base) -> None:
    diamond.put(require)
    _Mid.put(leaf, require)
    _Base.put(base, require)


ITEMS = (_Diamond(noop), _Leaf(noop, noop), _Child(noop, noop), _SubKind(noop, noop))
"#;

const SUPER_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Child, _Diamond, _Leaf, _SubKind
from pkg.model import Field


def the_next_class_of_a_diamond(item: _Diamond, field: Field) -> None:
    item.step(field)  # writes


def run_by_super(item: _Leaf, field: Field) -> None:
    item.a(field)  # writes


def an_override_neither_runs(item: _Leaf, field: Field) -> None:
    item.b(field)


def the_method_of_the_class_called(item: _Child, field: Field) -> None:
    item.step(field)  # writes


def an_override_the_class_call_does_not_run(item: _Child, field: Field) -> None:
    item.extra(field)


def the_method_of_a_class_object_that_may_be_a_subclass(item: _SubKind, field: Field) -> None:
    item.step(field)  # writes


def an_override_such_a_class_object_may_run(item: _SubKind, field: Field) -> None:
    item.extra(field)  # writes
"#;

/// `super().put(fn)` runs the method the MRO of the instance's class finds after the class it
/// is written in: in `_Diamond(_Left, _Right)`, `_Right.put` for `_Left`'s; a subclass's
/// override comes before that class and never runs. A method called on the class object
/// itself (`_Base.put(base, fn)`) runs that class's method, not a subclass's override, though
/// the instance may be of the subclass; called on a class object that may be a subclass
/// (`cls.put(kind, fn)`), also every override.
#[test]
fn a_private_class_attribute_joins_the_methods_super_and_a_class_call_run() {
    check_marks("function_values_param_super", SUPER_DEFS, SUPER_CALLS);
}

const MASKED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


class _Root:
    def __init__(self, a: Callable[[Field], bool]) -> None:
        self.a = a

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.a = fn


class _Mask(_Root):
    put = None


class _Left:
    def put(self, fn: Callable[[Field], bool]) -> None:
        super().put(fn)


class _Diamond(_Left, _Mask):
    pass


def wire(diamond: _Diamond) -> None:
    diamond.put(require)


ITEMS = (_Diamond(noop),)
"#;

const MASKED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Diamond
from pkg.model import Field


def through_a_class_binding_the_name(item: _Diamond, field: Field) -> None:
    item.a(field)  # unresolved
"#;

const ALIASED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


class _Other:
    def __init__(self, a: Callable[[Field], bool]) -> None:
        self.a = a

    def put(self, fn: Callable[[Field], bool]) -> None:
        self.a = fn


class _Close(_Other):
    def close(self, fn: Callable[[Field], bool]) -> None:
        pass

    put = close


def wire(closed: _Close) -> None:
    closed.put(require)


ITEMS = (_Close(noop),)
"#;

const ALIASED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Close
from pkg.model import Field


def through_an_alias(item: _Close, field: Field) -> None:
    item.a(field)
"#;

/// The method `super().put(fn)` runs is what the first class after the owner along the MRO
/// binds the name to: in `_Diamond(_Left, _Mask)`, `_Mask`'s `put = None`, an object heki does
/// not name, so the call stays open and `_Root.put` is not passed `fn`. A class body binding the
/// name to another method of its body (`put = close`) runs that method, not the base's.
#[test]
fn a_private_class_attribute_joins_the_method_a_class_body_binds_the_name_to() {
    check_marks("function_values_param_masked", MASKED_DEFS, MASKED_CALLS);
    check_marks("function_values_param_aliased", ALIASED_DEFS, ALIASED_CALLS);
}

const MANGLED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def __wire(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn

    def wire(self) -> None:
        self.__wire(noop)


class _Quiet:
    def __init__(self, quiet: Callable[[Field], bool]) -> None:
        self.quiet = quiet

    def __wire(self, fn: Callable[[Field], bool]) -> None:
        self.quiet = fn

    def wire(self) -> None:
        self.__wire(require)


ITEMS = (_Store(noop), _Quiet(noop))
"#;

const MANGLED_CALLS: &str = r#"from __future__ import annotations

from typing import Any

from pkg.defs import _Quiet, _Store
from pkg.model import Field, require


def wire(obj: Any) -> None:
    obj._Store__wire(require)  # unresolved


def called_through_a_receiver_of_unknown_class(item: _Store, field: Field) -> None:
    item.run(field)  # unresolved


def called_through_self(item: _Quiet, field: Field) -> None:
    item.quiet(field)  # writes
"#;

/// A private method (`def __wire`) is a member under its mangled name (`_Store__wire`): a call
/// of that name through a receiver of unknown class may pass anything.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_mangled_method_may_be_called_unseen() {
    check_marks("function_values_param_mangled", MANGLED_DEFS, MANGLED_CALLS);
}

const EXPORTED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


class _Kept:
    def __init__(self, kept: Callable[[Field], bool]) -> None:
        self.kept = kept


class _Held:
    def __init__(self, held: Callable[[Field], bool]) -> None:
        self.held = held


class _Renamed:
    def __init__(self, renamed: Callable[[Field], bool]) -> None:
        self.renamed = renamed


def _make(fn: Callable[[Field], bool]) -> _Made:
    return _Made(fn)


def _keep(fn: Callable[[Field], bool]) -> _Kept:
    return _Kept(fn)


def _hold(fn: Callable[[Field], bool]) -> _Held:
    return _Held(fn)


def _rename(fn: Callable[[Field], bool]) -> _Renamed:
    return _Renamed(fn)


ITEMS = (_Made(noop), _Kept(noop), _Held(noop), _Renamed(noop))
"#;

const EXPORTED_API: &str = r#"from pkg.defs import _keep
from pkg.defs import _make as make

keep = _keep

__all__ = ["keep", "make"]
"#;

const EXPORTED_IMPL: &str = r#"from pkg.defs import _hold as hold
"#;

const EXPORTED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _hold, _Held, _keep, _Kept, _make, _Made, _Renamed
from pkg.defs import _rename as _renamed
from pkg.model import Field, noop


def wire() -> None:
    _make(noop)
    _keep(noop)
    _hold(noop)
    _renamed(noop)


def imported_under_a_public_name(item: _Made, field: Field) -> None:
    item.made(field)  # unresolved


def bound_to_a_public_name(item: _Kept, field: Field) -> None:
    item.kept(field)  # unresolved


def public_name_of_a_private_module(item: _Held, field: Field) -> None:
    item.held(field)


def imported_under_a_private_name(item: _Renamed, field: Field) -> None:
    item.renamed(field)
"#;

/// A public name of a public module bound to a private function, by an import
/// (`from pkg.defs import _make as make`) or an assignment (`keep = _keep`), lets code outside
/// the project call the function with anything. A public name of a private module and a
/// private name keep the function's calls in view.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_public_name_binds_its_storing_function() {
    let p = Project::new("function_values_param_exported");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/defs.py", EXPORTED_DEFS);
    p.write("pkg/api.py", EXPORTED_API);
    p.write("pkg/_impl.py", EXPORTED_IMPL);
    p.write("pkg/passes.py", EXPORTED_CALLS);
    assert_eq!(reported(&p), marked(EXPORTED_CALLS));
}

const REEXPORTED_CORE: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop


class Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run


class Starred:
    def __init__(self, starred: Callable[[Field], bool]) -> None:
        self.starred = starred


class Plain:
    def __init__(self, plain: Callable[[Field], bool]) -> None:
        self.plain = plain


class Opened:
    def __init__(self, opened: Callable[[Field], bool]) -> None:
        self.opened = opened


class _Inner:
    def __init__(self, inner: Callable[[Field], bool]) -> None:
        self.inner = inner


class _Wrapper:
    def __init__(self, wrapped: Callable[[Field], bool]) -> None:
        self.wrapped = wrapped

    def wrap(self, fn: Callable[[Field], bool]) -> _Inner:
        return _Inner(fn)


class _Base:
    def pack(self, fn: Callable[[Field], bool]) -> _Packed:
        return _Packed(fn)


class _Packed:
    def __init__(self, packed: Callable[[Field], bool]) -> None:
        self.packed = packed


class _Kept:
    def __init__(self, kept: Callable[[Field], bool]) -> None:
        self.kept = kept


class _Held:
    def __init__(self, held: Callable[[Field], bool]) -> None:
        self.held = held


def hold(fn: Callable[[Field], bool]) -> _Held:
    return _Held(fn)


Kept = _Kept

ITEMS = (Store(noop), Starred(noop), Plain(noop), Opened(noop), _Wrapper(noop), _Kept(noop))
PACKED = _Base().pack(noop)
HELD = hold(noop)
INNER = _Wrapper(noop).wrap(noop)
"#;

const REEXPORTED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop


class _Aliased:
    def __init__(self, aliased: Callable[[Field], bool]) -> None:
        self.aliased = aliased


class _Assigned:
    def __init__(self, assigned: Callable[[Field], bool]) -> None:
        self.assigned = assigned


ITEMS = (_Aliased(noop), _Assigned(noop))
"#;

const REEXPORTED_STARRED: &str = r#"from pkg._core import Starred

__all__ = ["Starred"]
"#;

const REEXPORTED_PLAIN: &str = r#"from pkg._core import Plain, hold
"#;

const REEXPORTED_OPENED: &str = r#"from pkg._core import Opened

__all__ = [name for name in ("Opened",)]
"#;

const REEXPORTED_INIT: &str = r#"from pkg._core import Store
from pkg._defs import _Aliased as Aliased
from pkg._starred import *
from pkg._plain import *
from pkg._opened import *
"#;

const REEXPORTED_API: &str = r#"from pkg import _core, _defs
from pkg._core import _Base

Assigned = _defs._Assigned
Wrapper = _core._Wrapper


class Public(_Base):
    pass
"#;

const REEXPORTED_CALLS: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pkg._core import _Held, _Inner, _Kept, _Packed, Opened, Plain, Starred, Store
    from pkg._defs import _Aliased, _Assigned
    from pkg.model import Field


def through_a_public_name(item: Store, field: Field) -> None:
    item.run(field)  # unresolved


def imported_under_a_public_name(item: _Aliased, field: Field) -> None:
    item.aliased(field)  # unresolved


def bound_to_a_public_name(item: _Assigned, field: Field) -> None:
    item.assigned(field)  # unresolved


def through_a_star_import(item: Starred, field: Field) -> None:
    item.starred(field)  # unresolved


def through_a_star_import_without_all(item: Plain, field: Field) -> None:
    item.plain(field)  # unresolved


def through_a_star_import_of_a_computed_all(item: Opened, field: Field) -> None:
    item.opened(field)  # unresolved


def made_by_a_function_a_star_import_reexports(item: _Held, field: Field) -> None:
    item.held(field)  # unresolved


def made_by_a_method_of_a_reexported_class(item: _Inner, field: Field) -> None:
    item.inner(field)  # unresolved


def made_by_a_method_a_public_subclass_inherits(item: _Packed, field: Field) -> None:
    item.packed(field)  # unresolved


def public_name_of_a_private_module(item: _Kept, field: Field) -> None:
    item.kept(field)
"#;

/// A class of a private module that a public module re-exports, by an import or a star
/// import, and a private class a public name of a public module binds (an import under that
/// name, an assignment), may be constructed by code outside the project with anything, and
/// the methods along their MRO called with anything, as may the methods a public subclass of a
/// private class inherits and a public function of a private module a star import re-exports.
/// A public name of a private module keeps the constructions in view.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_public_name_binds_the_class() {
    let p = Project::new("function_values_class_exported");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", REEXPORTED_INIT);
    p.write("pkg/model.py", MODEL);
    p.write("pkg/_core.py", REEXPORTED_CORE);
    p.write("pkg/_defs.py", REEXPORTED_DEFS);
    p.write("pkg/_starred.py", REEXPORTED_STARRED);
    p.write("pkg/_plain.py", REEXPORTED_PLAIN);
    p.write("pkg/_opened.py", REEXPORTED_OPENED);
    p.write("pkg/api.py", REEXPORTED_API);
    p.write("pkg/passes.py", REEXPORTED_CALLS);
    assert_eq!(reported(&p), marked(REEXPORTED_CALLS));
}

/// Without the public names, every construction and every call of the methods is in view: an
/// import only a type checker runs binds no name, and a star import into a private module binds
/// none code outside the project reads.
#[test]
fn a_private_class_attribute_holds_what_its_constructions_pass_where_no_public_name_binds_it() {
    let p = Project::new("function_values_class_not_exported");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/_core.py", REEXPORTED_CORE);
    p.write("pkg/_defs.py", REEXPORTED_DEFS);
    p.write("pkg/_starred.py", REEXPORTED_STARRED);
    p.write("pkg/_plain.py", REEXPORTED_PLAIN);
    p.write("pkg/_opened.py", REEXPORTED_OPENED);
    p.write(
        "pkg/api.py",
        "from pkg import _core, _defs\n\n_assigned = _defs._Assigned\n",
    );
    p.write("pkg/_all.py", "from pkg._core import *\n");
    let calls = REEXPORTED_CALLS.replace("  # unresolved", "");
    p.write("pkg/passes.py", &calls);
    assert_eq!(reported(&p), Vec::new());
}

const EXTERNAL_BASE_CORE: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop
from vendor import Base


class _Packed:
    def __init__(self, packed: Callable[[Field], bool]) -> None:
        self.packed = packed


class _Mixin:
    def pack(self, fn: Callable[[Field], bool]) -> _Packed:
        return _Packed(fn)


class _Mixed(Base, _Mixin):
    pass


PACKED = _Mixed().pack(noop)
"#;

const EXTERNAL_BASE_CALLS: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pkg._core import _Packed
    from pkg.model import Field


def made_by_a_method_beside_an_external_base(item: _Packed, field: Field) -> None:
    item.packed(field)  # unresolved
"#;

/// A method a private class inherits from a project class is called with anything where code
/// outside the project reaches the class, whatever bases of other modules stand before it in
/// the MRO.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_reached_class_has_an_external_base() {
    let p = Project::new("function_values_class_external_base");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "from pkg._core import _Mixed as Mixed\n");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/_core.py", EXTERNAL_BASE_CORE);
    p.write("pkg/passes.py", EXTERNAL_BASE_CALLS);
    assert_eq!(reported(&p), marked(EXTERNAL_BASE_CALLS));
}

const OWN_NAME_CORE: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop


class _Held:
    def __init__(self, held: Callable[[Field], bool]) -> None:
        self.held = held


def hold(fn: Callable[[Field], bool]) -> _Held:
    return _Held(fn)


HELD = hold(noop)
"#;

const OWN_NAME_CALLS: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pkg._core import _Held
    from pkg.model import Field


def made_by_a_function_the_module_redefines(item: _Held, field: Field) -> None:
    item.held(field)
"#;

/// A star import of a private module binds no name the star importing public module defines
/// itself afterwards: code outside the project reaches that definition, not the private
/// module's function, which keeps its calls in view. Without the definition it is reached.
#[test]
fn a_private_class_attribute_holds_what_its_constructions_pass_where_a_star_import_is_redefined() {
    let p = Project::new("function_values_star_redefined");
    p.write("pyproject.toml", CONFIG);
    p.write(
        "pkg/__init__.py",
        "from pkg._core import *\n\n\ndef hold(fn: object) -> None:\n    return None\n",
    );
    p.write("pkg/model.py", MODEL);
    p.write("pkg/_core.py", OWN_NAME_CORE);
    p.write("pkg/passes.py", OWN_NAME_CALLS);
    assert_eq!(reported(&p), Vec::new());

    let q = Project::new("function_values_star_not_redefined");
    q.write("pyproject.toml", CONFIG);
    q.write("pkg/__init__.py", "from pkg._core import *\n");
    q.write("pkg/model.py", MODEL);
    q.write("pkg/_core.py", OWN_NAME_CORE);
    let calls = OWN_NAME_CALLS.replace("item.held(field)", "item.held(field)  # unresolved");
    q.write("pkg/passes.py", &calls);
    assert_eq!(reported(&q), marked(&calls));
}

const STARRED_GETATTR_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


def wire(store: _Store) -> None:
    store.use(noop)
    pair = (store, "use")
    getattr(*pair)(require)


ITEMS = (_Store(noop),)
"#;

const CHOSEN_GETATTR_DEFS: &str = r#"from __future__ import annotations

import os
from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


def _lookup(obj: Any, name: str) -> Any:
    return None


def wire(store: _Store) -> None:
    store.use(noop)
    get = getattr if os.environ.get("PLAIN") else _lookup
    get(store, "use")(require)


ITEMS = (_Store(noop),)
"#;

const STARRED_DEFAULT_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


class _Store:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def use(self, fn: Callable[[Field], bool]) -> None:
        self.run = fn


class _Other:
    def __init__(self, other: Callable[[Field], bool]) -> None:
        self.other = other

    def keep(self, fn: Callable[[Field], bool]) -> None:
        self.other = fn


def wire(store: _Store, other: _Other, rest: list[Any]) -> None:
    store.use(noop)
    other.keep(require)
    getattr(store, "use", *rest)


ITEMS = (_Store(noop), _Other(noop))
"#;

const STARRED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Store
from pkg.model import Field


def by_a_method(item: _Store, field: Field) -> None:
    item.run(field)  # unresolved
"#;

const STARRED_DEFAULT_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Other, _Store
from pkg.model import Field


def got_by_its_constant_name(item: _Store, field: Field) -> None:
    item.run(field)  # unresolved


def another_method(item: _Other, field: Field) -> None:
    item.other(field)  # writes
"#;

/// `getattr` whose object and name a `*` unpacking gives (`getattr(*pair)`) may call any
/// method with any value. Unpacking only the default (`getattr(obj, "use", *rest)`) loads the
/// method of that name.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_starred_getattr_may_call_its_method() {
    check_marks(
        "function_values_param_starred_getattr",
        STARRED_GETATTR_DEFS,
        STARRED_CALLS,
    );
    check_marks(
        "function_values_param_starred_default",
        STARRED_DEFAULT_DEFS,
        STARRED_DEFAULT_CALLS,
    );
}

/// A callee that may be `getattr` (`get = getattr if flag else _lookup`) loads the method its
/// constant name gives, as `getattr` itself does.
#[test]
fn a_private_class_attribute_stays_unknown_where_a_callee_may_be_getattr() {
    check_marks(
        "function_values_param_chosen_getattr",
        CHOSEN_GETATTR_DEFS,
        STARRED_CALLS,
    );
}

const HINTED_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.hint import Base
from pkg.model import Field, noop


class _Made:
    def __init__(self, made: Callable[[Field], bool]) -> None:
        self.made = made


class _Back:
    def hand(self, fn: Callable[[Field], bool]) -> _Made:
        return _Made(fn)


class _Hinted(_Back, Base):
    pass


ITEMS = (_Made(noop),)
"#;

const HINTED_HINT: &str = r#"from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pkg.front import _Front as Base


def __getattr__(name: str) -> Any:
    return getattr(importlib.import_module("pkg.front"), "_Front")
"#;

const HINTED_FRONT: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, require


class _Front:
    def hand(self, fn: Callable[[Field], bool]) -> None:
        super().hand(fn)  # type: ignore[misc]


def wire(front: _Front) -> None:
    front.hand(require)
"#;

const HINTED_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Made
from pkg.model import Field


def made_after_a_base_only_a_type_checker_reads(item: _Made, field: Field) -> None:
    item.made(field)  # unresolved
"#;

/// `super().hand(fn)` in `_Front`, for a subclass whose base is `_Front` only as a type checker
/// reads it (`if TYPE_CHECKING:`, served at run time by a module `__getattr__` heki does not
/// follow), may run anything: what that subclass's MRO holds at run time is unknown, and a
/// method along the one heki reads, which lacks `_Front`, is no candidate.
#[test]
fn a_private_class_attribute_stays_unknown_where_super_runs_on_a_class_of_unknown_bases() {
    let p = Project::new("function_values_param_super_hinted");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/defs.py", HINTED_DEFS);
    p.write("pkg/hint.py", HINTED_HINT);
    p.write("pkg/front.py", HINTED_FRONT);
    p.write("pkg/passes.py", HINTED_CALLS);
    assert_eq!(reported(&p), marked(HINTED_CALLS));
}

const NONE_CHOICE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Any

from pkg.model import Field, noop, require


def pick(key: str) -> Any:
    return {"a": require}[key]


class _Store:
    def __init__(self, run: Callable[[Field], bool] | None) -> None:
        self.run = run

    def toggle(self, enabled: bool) -> None:
        self.run = require if enabled else None


class _Other:
    def __init__(self, other: Callable[[Field], bool]) -> None:
        self.other = other

    def toggle(self, enabled: bool) -> None:
        self.other = require if enabled else pick("a")


ITEMS = (_Store(noop), _Store(None), _Other(noop))
"#;

const NONE_CHOICE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Other, _Store
from pkg.model import Field


def a_function_or_none(item: _Store, field: Field) -> None:
    if item.run is not None:
        item.run(field)  # writes


def a_function_or_a_value_of_no_named_object(item: _Other, field: Field) -> None:
    item.other(field)  # unresolved
"#;

/// A store or a construction of `None`, also as one input of a choice
/// (`require if enabled else None`), adds nothing: a call of it raises.
#[test]
fn a_private_class_attribute_joins_nothing_for_a_none_input_of_a_choice() {
    check_marks(
        "function_values_param_none_choice",
        NONE_CHOICE_DEFS,
        NONE_CHOICE_CALLS,
    );
}

const CLASS_LEVEL_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from somelib import Mixin

from pkg.model import Field, noop, require


class _Static:
    run = staticmethod(require)

    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run


class _Computed:
    run = staticmethod(require)

    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run


class _Itself:
    run = staticmethod(require)

    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run

    def reset(self) -> None:
        del self.run


class _Plain:
    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run


class _Base:
    def __init__(self, act: Callable[[Field], bool]) -> None:
        self.act = act


class _Library(_Base, Mixin):
    pass


class _Kept:
    run = staticmethod(require)

    def __init__(self, run: Callable[[Field], bool]) -> None:
        self.run = run


class _Untyped:
    def __init__(self, step: Callable[[Field], bool]) -> None:
        self.step = step


class _UntypedStatic:
    step = staticmethod(require)

    def __init__(self, step: Callable[[Field], bool]) -> None:
        self.step = step


class _UntypedFunction:
    step = require

    def __init__(self, step: Callable[[Field], bool]) -> None:
        self.step = step


def __init__() -> None:
    pass


ITEMS = (
    _Static(noop),
    _Computed(noop),
    _Itself(noop),
    _Plain(noop),
    _Library(noop),
    _Kept(noop),
    _Untyped(noop),
    _UntypedStatic(noop),
    _UntypedFunction(noop),
)
"#;

const CLASS_LEVEL_CALLS: &str = r#"from __future__ import annotations

import pkg.model
from pkg.defs import (
    _Computed,
    _Itself,
    _Kept,
    _Library,
    _Plain,
    _Static,
    _Untyped,
    _UntypedFunction,
    _UntypedStatic,
)
from pkg.model import Field, noop


def erase(item: _Static) -> None:
    del item.run


def erase_computed(item: _Computed, name: str) -> None:
    delattr(item, name)


def erase_plain(item: _Plain) -> None:
    del item.run


def erase_library(item: _Library) -> None:
    del item.act


def erase_library_by_name(item: _Library, name: str) -> None:
    delattr(item, name)


def erase_untyped(item) -> None:
    del item.step


def store_and_erase(item: _Plain, other) -> None:
    item.run = noop
    del other.step


def erase_global() -> None:
    del pkg.model.spare


def static(item: _Static, field: Field) -> None:
    item.run(field)  # writes


def computed(item: _Computed, field: Field) -> None:
    item.run(field)  # writes


def itself(item: _Itself, field: Field) -> None:
    item.run(field)  # writes


def plain(item: _Plain, field: Field) -> None:
    item.run(field)


def library(item: _Library, field: Field) -> None:
    item.act(field)  # unresolved


def kept(item: _Kept, field: Field) -> None:
    item.run(field)


def untyped(item: _Untyped, field: Field) -> None:
    item.step(field)


def untyped_static(item: _UntypedStatic, field: Field) -> None:
    item.step(field)  # writes


def untyped_function(item: _UntypedFunction, field: Field) -> None:
    item.step(field)  # unresolved
"#;

/// After a deletion of an instance's own attribute, a read finds the class-level binding of the
/// name along the MRO, or raises: a deletion of a private class's attribute joins what the class
/// binds there (a `staticmethod` of a function that writes), by name, under a computed name, or
/// through `self`, and through a receiver of unknown class for each class binding the name. A
/// class binding nothing there keeps the join, and a base outside the project, whose binding heki
/// does not know, or a function, which an instance reads as a bound method, leaves the call
/// unresolved; so does a deletion under a computed name through a
/// receiver of unknown class, which may delete any attribute of any class and is itself a write
/// there. A deletion of a module's global binds no attribute.
#[test]
fn a_deleted_private_class_attribute_joins_what_its_class_binds() {
    check_marks(
        "function_values_class_level",
        CLASS_LEVEL_DEFS,
        CLASS_LEVEL_CALLS,
    );
    check_marks(
        "function_values_class_level_any",
        CLASS_LEVEL_DEFS,
        CLASS_LEVEL_ANY_CALLS,
    );
}

const CLASS_LEVEL_ANY_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import _Plain
from pkg.model import Field


def erase_any(item, name: str) -> None:
    delattr(item, name)  # unknown class


def plain(item: _Plain, field: Field) -> None:
    item.run(field)  # unresolved
"#;

#[test]
fn a_field_stays_unknown_where_its_value_may_change() {
    check_marks(
        "function_values_open_fields",
        OPEN_FIELD_DEFS,
        OPEN_FIELD_CALLS,
    );
}

const FACTORY_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from typing import Protocol

from pkg.model import Field, noop, require


class Step(Protocol):
    def __call__(self, field: Field) -> bool: ...


def make_requirer() -> Callable[[Field], None]:
    def requirer(field: Field) -> None:
        field.required = True

    return requirer


def make_plain():
    def requirer(field: Field) -> None:
        field.required = True

    return requirer


def make_quiet() -> Callable[[Field], None]:
    def quiet(field: Field) -> None:
        pass

    return quiet


def pick(flag: bool) -> Callable[[Field], bool]:
    if flag:
        return require
    return noop


def maybe(flag: bool) -> Callable[[Field], bool] | None:
    if flag:
        return require
    return None


def as_step() -> Step:
    return require


def replaced_later() -> Callable[[Field], bool]:
    return target


def target(field: Field) -> bool:
    return False


def wrapped(function: Callable[[], Callable[[Field], bool]]) -> Callable[[], Callable[[Field], bool]]:
    return function


@wrapped
def decorated() -> Callable[[Field], bool]:
    return require
"#;

/// A factory returning a function it defines (with or without an annotation), one of two
/// functions, a function that writes nothing; one that may return `None`, is annotated with a
/// class, or is replaced by a decorator stays unresolved, and one returning a module global that
/// another module binds again returns whatever that module binds.
const FACTORY_CALLS: &str = r#"from __future__ import annotations

import pkg.defs
from pkg.defs import as_step, decorated, make_plain, make_quiet, make_requirer, maybe, pick, replaced_later
from pkg.model import Field, require

pkg.defs.target = require


def a_closure(field: Field) -> None:
    requirer = make_requirer()
    requirer(field)  # writes


def without_an_annotation(field: Field) -> None:
    make_plain()(field)  # writes


def a_closure_that_writes_nothing(field: Field) -> None:
    make_quiet()(field)


def one_of_two(field: Field, flag: bool) -> bool:
    return pick(flag)(field)  # writes


def maybe_none(field: Field, flag: bool) -> bool:
    run = maybe(flag)
    return run is not None and run(field)  # unresolved


def a_protocol(field: Field) -> bool:
    return as_step()(field)  # unresolved


def a_global_bound_again(field: Field) -> bool:
    return replaced_later()(field)  # unresolved


def through_a_decorator(field: Field) -> bool:
    return decorated()(field)  # unresolved
"#;

#[test]
fn a_function_returning_a_function_returns_it() {
    check_marks("function_values_factories", FACTORY_DEFS, FACTORY_CALLS);
}

const PARTIAL_DEFS: &str = r#"from __future__ import annotations

import dataclasses
import functools
from functools import partial

from pkg.model import Field


def copy_field(field: Field, *, deep: bool = True) -> Field:
    return Field()


def copy_into(field: Field, target: Field) -> Field:
    return target


class Copier:
    _copy = staticmethod(partial(copy_field, deep=False))
    _bare = staticmethod(functools.partial(copy_field))
    _plain = partial(copy_field)
    _held = staticmethod(partial(copy_into, Field()))
    _library = staticmethod(partial(dataclasses.replace, name="x"))

    def copy_required(self, field: Field) -> Field:
        copied = self._copy(field)
        copied.required = True
        return copied

    def bare(self, field: Field) -> Field:
        copied = self._bare(field)
        copied.required = True
        return copied

    def plain_on_instance(self, field: Field) -> Field:
        copied = self._plain(field)
        copied.required = True
        return copied

    def holding_a_position(self, field: Field) -> Field:
        copied = self._held(field)
        copied.required = True
        return copied


def through_the_class(field: Field) -> Field:
    copied = Copier._plain(field)
    copied.required = True
    return copied
"#;

/// The copy a partial class attribute makes is a new object: writing it is a write of a fresh
/// object, which the boundary allows. A plain partial read on an instance and one holding a
/// positional argument stay unresolved, and the write on the latter's result is a write of an
/// object of unknown class.
const PARTIAL_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import Copier, through_the_class
from pkg.model import Field


def through_staticmethod(field: Field) -> Field:
    return Copier().copy_required(field)


def without_keywords(field: Field) -> Field:
    return Copier().bare(field)


def through_class(field: Field) -> Field:
    return through_the_class(field)


def plain_on_an_instance(field: Field) -> Field:
    return Copier().plain_on_instance(field)  # unresolved


def holding_a_position(field: Field) -> Field:
    return Copier().holding_a_position(field)  # unresolved
"#;

#[test]
fn a_partial_class_attribute_calls_its_callable() {
    let p = Project::new("function_values_partials");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/defs.py", PARTIAL_DEFS);
    p.write("pkg/passes.py", PARTIAL_CALLS);
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code == 0 || code == 1, "exit {code}: {stdout}{stderr}");
    let lines: Vec<&str> = stdout.lines().filter(|l| l.contains("EFF201")).collect();
    for name in ["through_staticmethod", "without_keywords", "through_class"] {
        assert!(
            !lines.iter().any(|l| l.contains(&format!("`{name}`"))),
            "{name} is reported: {stdout}"
        );
    }
    let plain: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("`plain_on_an_instance`"))
        .collect();
    assert!(
        plain.iter().any(
            |l| l.contains("cannot resolve (`_plain` via `pkg.defs.Copier.plain_on_instance`)")
        ),
        "{stdout}"
    );
    let held: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("`holding_a_position`"))
        .collect();
    assert!(
        held.iter().any(|l| l.contains("cannot resolve (`_held`")),
        "{stdout}"
    );
    assert!(
        held.iter()
            .any(|l| l.contains("writes `required` on an object of unknown class")),
        "{stdout}"
    );
}

const LATER_NAME_DEFS: &str = r#"from __future__ import annotations

from functools import partial

from pkg.model import Field, require

FLAG = True


def copy_field(field: Field, *, deep: bool = True) -> Field:
    return Field()


def copy_other(field: Field, *, deep: bool = True) -> Field:
    return Field()


def mark(field: Field, *, deep: bool) -> Field:
    field.required = True
    return field


def make_copier():
    return copy_field


def rebound(field: Field, *, deep: bool = True) -> Field:
    return Field()


rebound = make_copier()


class Holder:
    copy_field = staticmethod(partial(copy_field, deep=False))
    other = staticmethod(partial(copy_other, deep=False))
    mark = staticmethod(partial(mark, deep=True))
    require = staticmethod(require)

    def copies(self, field: Field) -> Field:
        copied = self.copy_field(field)
        copied.required = True
        return copied

    def copies_other(self, field: Field) -> Field:
        copied = self.other(field)
        copied.required = True
        return copied

    def marks(self, field: Field) -> Field:
        return self.mark(field)

    def requires(self, field: Field) -> bool:
        return self.require(field)


class Prior:
    copy_field = make_copier()
    copy_field = staticmethod(partial(copy_field, deep=False))

    def copies(self, field: Field) -> Field:
        copied = self.copy_field(field)
        copied.required = True
        return copied


class Conditional:
    if FLAG:
        copy_field = make_copier()
    copy_field = staticmethod(partial(copy_field, deep=False))

    def copies(self, field: Field) -> Field:
        copied = self.copy_field(field)
        copied.required = True
        return copied


class Rebound:
    rebound = staticmethod(partial(rebound, deep=False))

    def copies(self, field: Field) -> Field:
        copied = self.rebound(field)
        copied.required = True
        return copied
"#;

/// A class body reads a name it binds only later from the module: in `copy_field =
/// staticmethod(partial(copy_field, deep=False))` the inner `copy_field` is the module's
/// function (or the import), so a call through the attribute calls it and gives what it
/// returns, here a new `Field`. After a binding of the name in the body, on every path or on
/// some, the read is that value; a name the module binds twice holds no function heki knows.
const LATER_NAME_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import Conditional, Holder, Prior, Rebound
from pkg.model import Field


def copies(field: Field) -> Field:
    return Holder().copies(field)


def copies_other(field: Field) -> Field:
    return Holder().copies_other(field)


def marks(field: Field) -> Field:
    return Holder().marks(field)  # writes


def requires(field: Field) -> bool:
    return Holder().requires(field)  # writes


def after_a_binding(field: Field) -> Field:
    return Prior().copies(field)  # unresolved, unknown class


def after_a_conditional_binding(field: Field) -> Field:
    return Conditional().copies(field)  # unresolved, unknown class


def bound_twice_in_the_module(field: Field) -> Field:
    return Rebound().copies(field)  # unresolved, unknown class
"#;

#[test]
fn a_class_body_reads_a_name_it_binds_later_from_the_module() {
    check_marks(
        "function_values_later_names",
        LATER_NAME_DEFS,
        LATER_NAME_CALLS,
    );
}

/// A keyword a partial class attribute holds binds its parameter with the value it holds, as the
/// call written out (`nap(seconds=0)`) does: the parameter's default is not what the callable
/// gets, and `time.sleep(0)` waits for nothing. A partial holding nothing passes the default, as
/// the call written out does.
#[test]
fn a_keyword_a_partial_holds_is_no_default() {
    let p = Project::new("function_values_partial_keywords");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/naps.py",
        r#"import time
from functools import partial


def nap(seconds: float = 1.0) -> None:
    time.sleep(seconds)


class Napper:
    quick = staticmethod(partial(nap, seconds=0))
    plain = staticmethod(partial(nap))

    async def held_keyword(self) -> None:
        self.quick()

    async def no_keyword(self) -> None:
        self.plain()
"#,
    );
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "exit {code}: {stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let at = |line: u64| -> Vec<&str> {
        diags
            .iter()
            .filter(|d| d["line"].as_u64() == Some(line))
            .map(common::tiered_code)
            .collect()
    };
    assert_eq!(at(14), Vec::<&str>::new(), "{stdout}");
    assert_eq!(at(17), ["EFF101"], "{stdout}");
}

/// The request's reproduction: a named tuple of functions, a closure a factory returns, the
/// `when` of a module-level table of frozen dataclasses, and a copy through
/// `staticmethod(partial(...))`, which writes a fresh object.
#[test]
fn the_reproduction_resolves_every_held_function() {
    let p = Project::new("function_values_reproduction");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write(
        "pkg/defs.py",
        r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from functools import partial
from typing import NamedTuple

from pkg.model import Field, require


class View(NamedTuple):
    is_opaque: Callable[[Field], bool]


def make_requirer() -> Callable[[Field], None]:
    def requirer(field: Field) -> None:
        field.required = True

    return requirer


@dataclass(frozen=True)
class Spec:
    name: str
    when: Callable[[Field], bool] | None = None


SPECS: tuple[Spec, ...] = (Spec("a", when=lambda field: require(field)),)


def copy_field(field: Field, *, deep: bool = True) -> Field:
    return Field()


class Copier:
    _copy = staticmethod(partial(copy_field, deep=False))

    def copy_required(self, field: Field) -> Field:
        copied = self._copy(field)
        copied.required = True
        return copied
"#,
    );
    let passes = r#"from __future__ import annotations

from pkg.defs import SPECS, Copier, View, make_requirer
from pkg.model import Field, require


def calls_a_named_tuple_field(field: Field) -> bool:
    return View(require).is_opaque(field)  # writes


def calls_a_returned_closure(field: Field) -> None:
    make_requirer()(field)  # writes


def calls_the_when_of_a_table(field: Field) -> bool:
    return any(spec.when is not None and spec.when(field) for spec in SPECS)  # writes


def copies_through_a_partial(field: Field) -> Field:
    return Copier().copy_required(field)
"#;
    p.write("pkg/passes.py", passes);
    assert_eq!(reported(&p), marked(passes));
}

/// A class a field or a partial class attribute holds is constructed by a call through it: the
/// object the call returns is new, and writing it is a write of a fresh object, as for the class
/// called directly. The holder (a module global included) is not the constructor's `self`.
#[test]
fn a_held_class_constructs_a_new_object() {
    check_marks(
        "function_values_held_classes",
        r#"from __future__ import annotations

from functools import partial
from typing import NamedTuple

from pkg.model import Field


class Fresh(Field):
    def __init__(self) -> None:
        super().__init__()
        self.required = True


class Factories(NamedTuple):
    make: type[Field]


class Kit:
    make = staticmethod(partial(Fresh))


FACTORIES = Factories(Fresh)
"#,
        r#"from __future__ import annotations

from pkg.defs import FACTORIES, Factories, Fresh, Kit
from pkg.model import Field


def through_a_field() -> Field:
    made = Factories(Fresh).make()
    made.required = True
    return made


def through_a_field_of_a_global() -> Field:
    made = FACTORIES.make()
    made.required = True
    return made


def through_a_partial() -> Field:
    made = Kit().make()
    made.required = True
    return made


def directly() -> Field:
    made = Fresh()
    made.required = True
    return made
"#,
    );
}

const FIELD_SHAPE_DEFS: &str = r#"from __future__ import annotations

import dataclasses
import typing
from abc import ABC
from collections.abc import Callable
from dataclasses import KW_ONLY, InitVar, dataclass, field
from typing import ClassVar, NamedTuple

from pkg.model import Field, noop, require

KW = True


class Meta(type):
    pass


@dataclass(frozen=True)
class Skipped:
    run: Callable[[Field], bool]
    typing.unused: int
    count: ClassVar[int] = 0


@dataclass(frozen=True)
class After:
    name: str
    _: KW_ONLY
    run: Callable[[Field], bool] = noop


@dataclass(frozen=True)
class Init:
    run: Callable[[Field], bool]
    scale: InitVar[int]


@dataclass(frozen=True)
class Twice:
    run: Callable[[Field], bool]
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class Rebound:
    run: Callable[[Field], bool] = noop
    run = require


@dataclass(frozen=True, kw_only=True)
class AllKeywords:
    run: Callable[[Field], bool]


@dataclass(frozen=True, kw_only=KW)
class MaybeKeywords:
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class Factory:
    run: Callable[[Field], bool] = field(default_factory=lambda: require)
    other: Callable[[Field], bool] = field(default=noop)


@dataclass(frozen=True)
class MaybeKeyword:
    run: Callable[[Field], bool] = field(default=require, kw_only=KW)


@dataclass(frozen=True)
class Positional:
    run: Callable[[Field], bool] = field(noop)


class Tuple(NamedTuple):
    run: Callable[[Field], bool] = field(default=require)


@dataclass(frozen=True)
class Metaed(metaclass=Meta):
    run: Callable[[Field], bool]


@dataclass(frozen=True)
class MetaedChild(Metaed):
    pass


@dataclass(frozen=True)
class Abstract(ABC):
    run: Callable[[Field], bool]
    other: Callable[[Field], bool] = lambda f: True
    handler: ClassVar[Callable[[Field], bool]] = noop


@dataclass(frozen=True)
class Open:
    run: Callable[[Field], bool]


class Hooked(Open):
    def __getattribute__(self, name: str) -> object:
        return super().__getattribute__(name)


@dataclass(frozen=True)
class Narrowed(Abstract):
    run: Callable[[Field], bool] = noop


@dataclass(frozen=True)
class Required:
    name: str = "a"
    run: Callable[[Field], bool] = field(kw_only=True)


class Items(NamedTuple):
    run: Callable[[Field], bool]
    never: Callable[[Field], bool] | None = None
    other: Callable[[Field], bool] = lambda f: True
"#;

const FIELD_SHAPE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import (
    Abstract,
    After,
    AllKeywords,
    Factory,
    Hooked,
    Init,
    Open,
    Items,
    Metaed,
    MetaedChild,
    MaybeKeyword,
    MaybeKeywords,
    Narrowed,
    Positional,
    Rebound,
    Required,
    Skipped,
    Tuple,
    Twice,
)
from pkg.model import Field, noop, require


def a_non_field_annotation(field: Field) -> bool:
    return Skipped(require).run(field)  # writes


def after_the_keyword_only_marker(field: Field) -> bool:
    return After("a", run=require).run(field)  # writes


def an_init_only_variable(field: Field) -> bool:
    return Init(require, 1).run(field)  # unresolved


def a_field_declared_twice(field: Field) -> bool:
    return Twice(require).run(field)  # unresolved


def a_field_bound_twice(field: Field) -> bool:
    return Rebound().run(field)  # unresolved


def a_class_of_keyword_only_fields(field: Field) -> bool:
    return AllKeywords(run=require).run(field)  # writes


def a_class_that_may_be_keyword_only(field: Field) -> bool:
    return MaybeKeywords(require).run(field)  # unresolved


def a_default_factory(field: Field) -> bool:
    return Factory().other(field)


def a_factory_result_is_not_known(field: Field) -> bool:
    return Factory().run(field)  # unresolved


def a_field_that_may_be_keyword_only(field: Field) -> bool:
    return MaybeKeyword().run(field)  # unresolved


def a_field_given_a_positional_argument(field: Field) -> bool:
    return Positional().run(field)  # unresolved


def a_named_tuple_given_a_field_call(field: Field) -> bool:
    return Tuple().run(field)  # unresolved


def a_required_keyword_only_field(field: Field) -> bool:
    return Required(run=require).run(field)  # writes


def a_field_passed_twice(field: Field) -> bool:
    return Items(require, run=require).run(field)  # unresolved


def a_field_never_passed(field: Field) -> bool:
    return Items().run(field)  # unresolved


def an_argument_no_field_takes(field: Field) -> bool:
    return Items(require, None, noop, noop).run(field)  # unresolved


def a_keyword_no_field_takes(field: Field) -> bool:
    return Items(require, extra=noop).run(field)  # unresolved


def a_field_left_at_none(field: Field) -> bool:
    return Items(require).never(field)  # unresolved


def a_field_left_at_a_lambda(field: Field) -> bool:
    return Items(require).other(field)  # unresolved


def a_class_with_a_metaclass(field: Field) -> bool:
    return Metaed(require).run(field)  # unresolved


def a_subclass_of_a_class_with_a_metaclass(field: Field) -> bool:
    return MetaedChild(require).run(field)  # unresolved


def a_class_with_an_abstract_base(field: Field) -> bool:
    return Abstract(require).run(field)  # writes


def a_dataclass_field_left_at_a_lambda(field: Field) -> bool:
    return Abstract(require).other(field)  # unresolved


def a_field_passed_where_a_default_may_be_a_descriptor(field: Field) -> bool:
    return Abstract(require, other=require).other(field)  # unresolved


def a_class_whose_subclass_runs_code_on_reads(field: Field) -> bool:
    return Open(require).run(field)  # unresolved


def an_attribute_that_is_no_field(field: Field) -> bool:
    return Abstract(require).handler(field)


def a_field_declared_again(field: Field) -> bool:
    return Narrowed().run(field)
"#;

/// The shapes a field list is read from: an annotation of an attribute, a `ClassVar`, the
/// `KW_ONLY` marker and a `field` call with every keyword it takes; each shape the reader
/// cannot follow (an `InitVar`, a name declared or bound twice, a flag that is no literal, a
/// positional argument to `field`) leaves the call unresolved.
#[test]
fn a_field_list_is_read_from_every_declaration_shape() {
    check_marks(
        "function_values_shapes",
        FIELD_SHAPE_DEFS,
        FIELD_SHAPE_CALLS,
    );
}

const PARTIAL_LIBRARY_DEFS: &str = r#"from __future__ import annotations

import dataclasses
from functools import partial

from pkg.model import Field


def copy_field(field: Field, *, deep: bool = True) -> Field:
    return Field()


class Copier:
    _copy = staticmethod(partial(copy_field, deep=False))
    _library = staticmethod(partial(dataclasses.replace, name="x"))

    def with_keywords(self, field: Field) -> Field:
        copied = self._library(field)
        copied.required = True
        return copied

    def copy_required(self, field: Field) -> Field:
        copied = self._copy(field)
        copied.required = True
        return copied


class Replacing(Copier):
    _copy = staticmethod(partial(dataclasses.replace))


def a_read_of_the_attribute(field: Field) -> Field:
    copy = Copier._copy
    copied = copy(field)
    copied.required = True
    return copied


def a_read_on_an_instance(field: Field) -> Field:
    copy = Copier()._copy
    copied = copy(field)
    copied.required = True
    return copied


def a_read_on_a_parameter(copier: Copier, field: Field) -> Field:
    copy = copier._copy
    copied = copy(field)
    copied.required = True
    return copied
"#;

const PARTIAL_LIBRARY_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import Copier, a_read_of_the_attribute, a_read_on_a_parameter, a_read_on_an_instance
from pkg.model import Field


def library_keywords(field: Field) -> Field:
    return Copier().with_keywords(field)  # unknown class


def subclasses_binding_other_callables(copier: Copier, field: Field) -> Field:
    return copier.copy_required(field)  # unresolved, writes


def read_through_the_class(field: Field) -> Field:
    return a_read_of_the_attribute(field)  # unresolved, writes


def read_through_an_instance(field: Field) -> Field:
    return a_read_on_an_instance(field)


def read_through_a_parameter(copier: Copier, field: Field) -> Field:
    return a_read_on_a_parameter(copier, field)  # unresolved, writes
"#;

/// A partial class attribute holding constant keywords for a library function calls it as the
/// call written out does (`dataclasses.replace(field, name="x")`). One a subclass binds to
/// another callable leaves the call unresolved, also when the attribute is read first and its
/// value called; on an instance of exactly the class (`Copier()._copy`) only the class's own
/// binding counts.
#[test]
fn a_partial_class_attribute_is_followed_through_reads_and_subclasses() {
    check_marks(
        "function_values_partial_reads",
        PARTIAL_LIBRARY_DEFS,
        PARTIAL_LIBRARY_CALLS,
    );
}

const GLOBAL_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import TypeVar

import mystery

from pkg.model import Field, noop, require

T = TypeVar("T")


@dataclass(frozen=True)
class Spec:
    when: Callable[[Field], bool] | None = None


class Builder:
    def partial(self, f: Callable[[Field], bool]) -> Callable[[Field], bool]:
        return f


class Held:
    run = Builder().partial(require)


MIXED = {"b": mystery.make(), "a": Spec(when=require), "c": Spec(when=noop)}
DECLARED: dict[str, T] = {"a": require}
"#;

const GLOBAL_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import DECLARED, MIXED, Held
from pkg.model import Field


def a_table_with_an_unknown_value_first(field: Field) -> bool:
    spec = MIXED["a"]
    return spec.when is not None and spec.when(field)  # writes


def a_global_whose_declared_items_are_no_class(field: Field) -> bool:
    return DECLARED["a"](field)  # writes


def a_class_attribute_a_method_call_gives(field: Field) -> bool:
    return Held.run(field)  # unresolved
"#;

/// A table keeps the entries it types when another value is of unknown type, a declaration
/// whose items name no class takes the items of what is stored, and a class attribute bound
/// by a method call (not by the module's own `functools` call) is no partial.
#[test]
fn a_global_and_a_class_attribute_keep_what_they_are_bound_to() {
    check_marks("function_values_globals", GLOBAL_DEFS, GLOBAL_CALLS);
}

const PARTIAL_GLOBAL_DEFS: &str = r#"from __future__ import annotations

import os
from functools import partial
from typing import Final

from pkg.model import Field, noop, require
from pkg.more import REQUIRE


def mark(field: Field, *, deep: bool = False) -> None:
    field.required = True


class Fresh(Field):
    def __init__(self) -> None:
        super().__init__()
        self.required = True


MARK: Final = partial(mark, deep=True)
PLAIN = partial(mark)
HELD = partial(mark, Field())
CHOSEN = partial(require) if os.environ.get("STRICT") else partial(noop)
MAKE = partial(Fresh)
REBOUND = partial(mark)
SWAPPED = partial(mark)
AGAIN = partial(REQUIRE)


def rebind(value) -> None:
    global REBOUND
    REBOUND = value


def run_here(field: Field) -> None:
    MARK(field)
"#;

const PARTIAL_GLOBAL_CALLS: &str = r#"from __future__ import annotations

from pkg import defs
from pkg.defs import AGAIN, CHOSEN, HELD, MAKE, MARK, PLAIN, REBOUND, SWAPPED
from pkg.model import Field


def through_the_name(fields: list[Field]) -> None:
    for field in fields:
        MARK(field)  # writes


def through_the_module(field: Field) -> None:
    defs.MARK(field)  # writes


def holding_nothing(field: Field) -> None:
    PLAIN(field)  # writes


def holding_a_position() -> None:
    HELD()  # unresolved


def holding_a_position_on_the_module() -> None:
    defs.HELD()  # unresolved


def of_another_partial(field: Field) -> None:
    AGAIN(field)  # writes


def of_another_partial_on_the_module(field: Field) -> None:
    defs.AGAIN(field)  # unresolved


def either(field: Field) -> None:
    CHOSEN(field)  # writes


def constructs() -> Field:
    made = MAKE()
    made.required = True
    other = defs.MAKE()
    other.required = True
    return made


def rebound_in_a_function(field: Field) -> None:
    REBOUND(field)  # unresolved


def rebound_in_another_module(field: Field) -> None:
    SWAPPED(field)  # unresolved
"#;

/// A module global bound to a `functools.partial` object calls its function with the call's
/// arguments, read by name in its module or through an import, or on the module: a partial of
/// a class constructs it, and one of either of two functions calls either. The call stays
/// unresolved when the object holds a position, or when the module (`global` in a function) or
/// another module binds the global to a value heki does not know, and on the module for a partial
/// object of another module's partial object, whose names are not followed from there.
#[test]
fn a_module_constant_holding_a_partial_calls_its_function() {
    let p = Project::new("function_values_partial_globals");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/defs.py", PARTIAL_GLOBAL_DEFS);
    p.write(
        "pkg/more.py",
        "from functools import partial\n\nfrom pkg.model import require\n\nREQUIRE = partial(require)\n",
    );
    p.write(
        "pkg/swaps.py",
        "import mystery\n\nfrom pkg import defs\n\n\ndef swap() -> None:\n    defs.SWAPPED = mystery.make()\n",
    );
    p.write("pkg/passes.py", PARTIAL_GLOBAL_CALLS);
    assert_eq!(reported(&p), marked(PARTIAL_GLOBAL_CALLS));
}

const FACTORY_TUPLE_DEFS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.model import Field, noop, require


def pair():
    def first(field: Field) -> None:
        field.required = True

    def second(field: Field) -> None:
        pass

    return first, second


def typed_pair() -> tuple[Callable[[Field], None], Callable[[Field], bool]]:
    def first(field: Field) -> None:
        field.required = True

    return first, noop


def named_pair():
    return (require, noop)


def bare_pair() -> tuple:
    return noop, require


def captured(strict: bool):
    def first(field: Field) -> None:
        if strict:
            field.required = True

    return first, noop


def either_order(flag: bool):
    if flag:
        return require, noop
    return noop, require


def spread(fns: list):
    return (*fns,)
"#;

const FACTORY_TUPLE_CALLS: &str = r#"from __future__ import annotations

from pkg.defs import bare_pair, captured, either_order, named_pair, pair, spread, typed_pair
from pkg.model import Field


def unpacks(field: Field) -> None:
    first, second = pair()
    first(field)  # writes
    second(field)


def indexes(field: Field) -> None:
    pair()[0](field)  # writes
    fns = pair()
    fns[1](field)


def annotated(field: Field) -> None:
    first, other = typed_pair()
    first(field)  # writes
    other(field)


def module_functions(field: Field) -> None:
    write, _ = named_pair()
    write(field)  # writes


def bare_annotation(field: Field) -> None:
    _, other = bare_pair()
    other(field)  # writes


def closure(field: Field) -> None:
    first, _ = captured(True)
    first(field)  # writes


def differs_by_return(field: Field, flag: bool) -> None:
    a, _ = either_order(flag)
    a(field)  # unresolved


def unpacked_display(field: Field) -> None:
    (a,) = spread([])
    a(field)  # unresolved
"#;

/// A factory returning a tuple of functions it defines or names (`return first, second`, also
/// under an annotation naming no class for the items) gives them by position: unpacking the
/// result or indexing it calls the one at that place. Returns giving different tuples, and a
/// display with `*`, give nothing known.
#[test]
fn a_tuple_of_functions_a_factory_returns_calls_each_by_position() {
    check_marks(
        "function_values_factory_tuples",
        FACTORY_TUPLE_DEFS,
        FACTORY_TUPLE_CALLS,
    );
}
