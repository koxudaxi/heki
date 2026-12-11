//! The declared results of builtin and standard-library calls and attribute reads, from the
//! table generated from typeshed's stubs (`kb/ecosystem/typeshed_stdlib.tsv`): a call on the
//! result of another resolves, end to end through the binary. An effect boundary reporting
//! unresolved calls marks each call heki still cannot resolve; every other call of the scopes
//! resolves.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "pkg"
version = "0"

[[tool.heki.effect-boundaries]]
name = "no-required"
scopes = ["pkg.m.*"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#;

/// The issue's shapes and the forms of a declared result: a method's (`str.strip -> str`), a
/// function's (`shlex.split -> list[str]`), `Self` (`astimezone`), a class method called by
/// name (`datetime.now`), a method a library base declares (`bool.bit_length`, from `int`), a
/// class spelled by its public re-export (`io.StringIO`), a property (`datetime.year`), an
/// attribute (a named tuple's field), a container's type argument (`deque[str].popleft`), the
/// overload of a subscript by its index (`bytes[0]` is an `int`), a method of a base the stubs
/// define in a private module and export under another name (`asyncio.Task.done`, from
/// `asyncio.Future`), an enumeration's member and its value of the mixed-in type, the value
/// of an enumeration that mixes in no type, of the class of the constants its body binds the
/// members to (an alias of a member, a negative number, a tuple or dict display, beside a
/// property, a static method and methods), and a class pattern narrowing its subject.
const SHAPES: &str = r#"import asyncio
import collections
import datetime
import io
import shlex
import shutil
from enum import Enum


class Version(str, Enum):
    A = "3.12"

    def label(self) -> str:
        return self.value


class Channel(Enum):
    """Release channels."""

    STABLE = "stable"
    BETA = "beta"
    LATEST = STABLE

    @property
    def label(self) -> str:
        return self.name

    def describe(self) -> str:
        return self.value.title()


class Level(Enum):
    LOW = 1
    HIGH = -2

    @staticmethod
    def parse(text: str) -> int:
        return int(text)


class Shape(Enum):
    SQUARE = (1, 1)
    WIDE = (2, 1)


class Preset(Enum):
    DEFAULT = {"debug": False}


def run_strip(text: str) -> str:
    return text.strip().lower()


def run_split(text: str) -> str:
    return text.split(".")[0].upper()


def run_dates(d: datetime.datetime) -> object:
    return d.astimezone().utctimetuple()


def run_sets(a: set[str], b: set[str]) -> set[str]:
    return a.union(b).difference(a)


def run_enum() -> list[str]:
    return Version.A.value.split(".")


def run_enum_parameter(v: Version) -> list[str]:
    return v.value.split(".")


def run_enum_constants() -> str:
    return Channel.BETA.value.upper()


def run_enum_alias() -> str:
    return Channel.LATEST.value.upper()


def run_enum_numbers(level: Level) -> int:
    return level.value.bit_length()


def run_enum_displays(shape: Shape) -> object:
    return shape.value.count(1), Preset.DEFAULT.value.keys()


def run_match(value: object) -> object:
    match value:
        case dict():
            return value.items()
    return None


def run_function(text: str) -> str:
    return shlex.split(text)[0].upper()


def run_class_method() -> str:
    return datetime.datetime.now().date().isoformat()


def run_inherited(flag: bool) -> bytes:
    return flag.bit_length().to_bytes(2, "big")


def run_reexported() -> str:
    return io.StringIO().getvalue().upper()


def run_property(d: datetime.datetime) -> int:
    return d.year.bit_length()


def run_field(path: str) -> int:
    return shutil.disk_usage(path).free.bit_length()


def run_type_argument(queue: collections.deque[str]) -> str:
    return queue.popleft().upper()


def run_index(data: bytes) -> int:
    return data[0].bit_length()


def run_base_by_public_name(task: asyncio.Task[int]) -> int:
    return task.done().bit_length()
"#;

/// What stays unresolved: a result the stubs leave open (`Any`, a function's own type
/// variable, an overload of no one type), a library outside the standard library, an
/// enumeration whose `__new__` may give the value another class, the value of an enumeration
/// that mixes in no type when a member is bound to a call (`auto()`), the members' classes have
/// no method in common, a member may hold a class or a function (a nested class before Python
/// 3.13, a function decorated `member`), a decorator may make a method a member (a function of
/// the module returning a number, a library's), `_missing_` may make a member of any value,
/// `__init__` stores `self._value_`, a library class may be the data type (`Decimal`), or the
/// body hands its namespace to other code (`vars()`), and the subject past a class pattern that
/// failed.
const LIMITS: &str = r#"import json
import os.path
from decimal import Decimal
from enum import Enum, auto, member

import vendor


class Planet(str, Enum):
    EARTH = "earth"

    def __new__(cls, value: str) -> "Planet":
        member = str.__new__(cls, value)
        member._value_ = len(value)
        return member


class Counted(Enum):
    FIRST = auto()


class Mixed(Enum):
    NAME = "name"
    SIZE = 3


class Nested(Enum):
    A = "a"

    class Inner:
        pass


class Steps(Enum):
    A = "a"

    @member
    def run(self) -> None:
        return None


def numeric(fn):
    return 42


class Replaced(Enum):
    A = "a"

    @numeric
    def size(self) -> int:
        return 0


class Wrapped(Enum):
    A = "a"

    @vendor.wrap
    def run(self) -> None:
        return None


class Lenient(Enum):
    A = "a"

    @classmethod
    def _missing_(cls, value):
        member = object.__new__(cls)
        member._value_ = value
        return member


class Encoded(Enum):
    A = "a"

    def __init__(self, value):
        self._value_ = len(value)


class Money(Decimal, Enum):
    ONE = "1"


class Dynamic(Enum):
    A = "a"
    vars()["B"] = 2


def any_result(text: str) -> object:
    return json.loads(text).get("x")  # unresolved


def own_type_variable(text: str) -> str:
    return os.path.basename(text).upper()  # unresolved


def joined_overloads(d: dict) -> object:
    return d.get("k").upper()  # unresolved


def outside_the_standard_library() -> object:
    return vendor.make().run()  # unresolved


def enum_with_new() -> str:
    return Planet.EARTH.value.upper()  # unresolved


def enum_auto() -> int:
    return Counted.FIRST.value.bit_length()  # unresolved


def enum_mixed() -> str:
    return Mixed.NAME.value.upper()  # unresolved


def enum_nested() -> str:
    return Nested.A.value.upper()  # unresolved


def enum_function_member() -> str:
    return Steps.A.value.upper()  # unresolved


def enum_decorated_method() -> str:
    return Replaced.A.value.upper()  # unresolved


def enum_library_decorator() -> str:
    return Wrapped.A.value.upper()  # unresolved


def enum_missing() -> str:
    return Lenient.A.value.upper()  # unresolved


def enum_init_value() -> str:
    return Encoded.A.value.upper()  # unresolved


def enum_data_type() -> str:
    return Money.ONE.value.upper()  # unresolved


def enum_namespace() -> str:
    return Dynamic.A.value.upper()  # unresolved


def past_a_failed_pattern(value: object) -> object:
    match value:
        case dict():
            return None
        case _:
            return value.items()  # unresolved
"#;

/// The items of a project class deriving from a generic container class with arguments: a
/// subscript, iteration, and the methods it inherits give the base's arguments, also on a
/// `defaultdict` or an `OrderedDict`, whose `items` and `get` are `dict`'s, and on a project
/// subclass of such a class.
const SUBCLASS_ITEMS: &str = r#"from collections import OrderedDict, defaultdict


class Imports(defaultdict[str | None, set[str]]):
    def add_from(self, module: str, name: str) -> None:
        self[module].add(name)


class Own(Imports):
    pass


class Table(dict[str, int]):
    pass


class Names(list[str]):
    pass


class Tags(set[bytes]):
    pass


class Ordered(OrderedDict[str, bytes]):
    pass


def run_subscript(imports: Imports) -> object:
    return imports["typing"].union(set())


def run_entries(imports: Imports) -> None:
    for module, names in imports.items():
        names.union(set())
    for names in imports.values():
        names.union(set())
    for module in imports:
        module.upper()


def run_get(imports: Imports) -> object:
    return imports.get("os", set()).union(set())


def run_get_without_default(imports: Imports) -> object:
    return imports.get("os").union(set())


def run_subclass(own: Own) -> object:
    return own["typing"].union(set())


def run_dict(table: Table) -> int:
    for key in table.keys():
        key.upper()
    for key in table:
        key.upper()
    return table.pop("k").bit_length() + table.setdefault("k", 0).bit_length()


def run_list(names: Names) -> str:
    for name in names:
        name.upper()
    return names[0].upper() + names.pop().upper()


def run_set(tags: Tags) -> None:
    for tag in tags:
        tag.decode()


def run_ordered(ordered: Ordered) -> str:
    return ordered["k"].decode() + ordered.get("k", b"").decode()
"#;

/// What keeps the items of a container subclass untyped: a class of the family reading items
/// itself (its own `__getitem__`, its own `__iter__`, also for a subscript, a subclass's
/// `__missing__`), its own method of the name called, a base without arguments, arguments
/// naming no class (`Any`, a type variable), and a class two statements make. A class body
/// binds such a name otherwise than by a `def` too: an assignment, an alias of another class's
/// method, `staticmethod(...)`, a decorator's result, in a subclass or a subclass's mixin, or a
/// store after the class statement. A default that `*` unpacking may pass (`get(*arguments)`,
/// `get(key, *rest)`) may be any object, also on a plain dict. A method a
/// standard-library base declares itself, or one its stubs give the builtin type no result
/// for, stays a call heki cannot resolve, as before.
const SUBCLASS_LIMITS: &str = r#"import json
import sys
from collections import OrderedDict, defaultdict
from typing import Any, Generic, TypeVar

V = TypeVar("V")


class Read(dict[str, set[str]]):
    def __getitem__(self, key: str) -> Any:
        return super().__getitem__(key)


class Missing(dict[str, set[str]]):
    pass


class Defaulted(Missing):
    def __missing__(self, key: str) -> Any:
        return None


class Iterated(list[str]):
    def __iter__(self) -> Any:
        return iter(json.loads("[]"))


class OwnGet(dict[str, set[str]]):
    def get(self, key: str, default: Any = None) -> Any:
        return default


class Bare(dict):
    pass


class Open(dict[str, Any]):
    pass


class Param(dict[str, V], Generic[V]):
    pass


class Ordered(OrderedDict[str, bytes]):
    pass


class Imports(defaultdict[str, set[str]]):
    pass


def _missing(self: object, key: str) -> list[str]:
    return []


def _iterate(obj: object) -> Any:
    return iter(json.loads("[]"))


def _get(self: object, key: str, default: Any = None) -> Any:
    return default


def _replaced(f: object) -> Any:
    return json.loads


class Assigned(dict[str, set[str]]):
    __missing__ = _missing


class Aliased(dict[str, set[str]]):
    __getitem__ = Read.__getitem__


class StaticIter(list[str]):
    __iter__ = staticmethod(_iterate)


class Decorated(dict[str, set[str]]):
    __getitem__ = _replaced(dict.__getitem__)


class Plain(dict[str, set[str]]):
    pass


class Hooked(Plain):
    __missing__ = _missing


class Gets(dict[str, set[str]]):
    pass


class OtherGet(Gets):
    get = _get


class MixedBase(dict[str, set[str]]):
    pass


class _Hook:
    def __missing__(self, key: str) -> list[str]:
        return []


class Mixed(_Hook, MixedBase):
    pass


class Stored(dict[str, set[str]]):
    pass


Stored.__missing__ = _missing


class Defaults(dict[str, set[str]]):
    pass


if len(sys.argv) > 1:

    class Twice(dict[str, set[str]]):
        pass

else:

    class Twice(dict[str, Any]):
        pass


def overridden(r: Read) -> object:
    return r["k"].union(set())  # unresolved


def missing_in_a_subclass(m: Missing) -> object:
    return m["k"].union(set())  # unresolved


def own_iteration(i: Iterated) -> None:
    for x in i:
        x.upper()  # unresolved


def own_iteration_subscript(i: Iterated) -> str:
    return i[0].upper()  # unresolved


def own_get(o: OwnGet) -> object:
    return o.get("k", set()).union(set())  # unresolved


def no_arguments(b: Bare) -> object:
    return b["k"].union(set())  # unresolved


def any_arguments(o: Open) -> object:
    return o["k"].union(set())  # unresolved


def type_variable(p: Param[set[str]]) -> object:
    return p["k"].union(set())  # unresolved


def declared_by_the_library_class(o: Ordered) -> object:
    return o.popitem()  # unresolved


def no_builtin_result(imports: Imports) -> object:
    return imports.setdefault("os", set())  # unresolved


def made_by_two_statements(t: Twice) -> object:
    return t["k"].union(set())  # unresolved


def assigned_hook(a: Assigned) -> object:
    return a["k"].union(set())  # unresolved


def aliased_hook(a: Aliased) -> object:
    return a["k"].union(set())  # unresolved


def static_hook(s: StaticIter) -> None:
    for x in s:
        x.upper()  # unresolved


def decorated_hook(d: Decorated) -> object:
    return d["k"].union(set())  # unresolved


def hook_bound_in_a_subclass(p: Plain) -> object:
    return p["k"].union(set())  # unresolved


def method_bound_in_a_subclass(g: Gets) -> object:
    return g.get("k", set()).union(set())  # unresolved


def hook_of_a_subclass_mixin(m: MixedBase) -> object:
    return m["k"].union(set())  # unresolved


def hook_stored_after_the_class(s: Stored) -> object:
    return s["k"].union(set())  # unresolved


def any_item_of_a_method(o: Open) -> object:
    return o.get("k").union(set())  # unresolved


def unknown_default_of_a_method(d: Defaults, default) -> object:
    return d.get("k", default).union(set())  # unresolved


def unpacked_default(d: Defaults, arguments: tuple[str, list[str]]) -> object:
    return d.get(*arguments).union(set())  # unresolved


def unpacked_default_of_pop(d: Defaults, arguments: tuple[str, list[str]]) -> object:
    return d.pop(*arguments).union(set())  # unresolved


def unpacked_after_the_key(d: Defaults, rest: tuple[list[str]]) -> object:
    return d.get("k", *rest).union(set())  # unresolved


def plain_dict(d: dict[str, set[str]], arguments: tuple[str, list[str]]) -> object:
    return d.get(*arguments).union(set())  # unresolved
"#;

/// A container subclass a class decorator or a base's `__init_subclass__` is handed; `HOOK` is
/// the store it makes on the class. An item hook or the method called bound through that class
/// parameter keeps the items untyped, as one bound on the class by name does.
const SUBCLASS_HOOKED: &str = r#"def missing(self: object, key: str) -> list[str]:
    return []


def hooked(cls):
    HOOK
    return cls


class Base(dict[str, set[str]]):
    def __init_subclass__(cls, **kwargs):
        super().__init_subclass__(**kwargs)
        SUBCLASS_HOOK


@hooked
class Entries(dict[str, set[str]]):
    pass


class Derived(Base):
    pass


def absent(entries: Entries) -> object:
    return entries["absent"].union(set())


def got(entries: Entries) -> object:
    return entries.get("k", set()).union(set())


def derived(entries: Derived) -> object:
    return entries["absent"].union(set())
"#;

/// Module variables of the standard library are instances of the class their stub annotation
/// declares, followed once to its members: a method's result (`sys.stdout.write`, also through
/// the name `from sys import stderr` binds), an attribute (`sys.stdout.buffer`), a logger
/// (`logging.root`, a `RootLogger`, and `asyncio.log.logger`, a `Logger`), and a subscript
/// (`sys.modules`, `sys.argv`); the catalog's row for a member of the variable answers first
/// (`os.environ.copy`).
const MODULE_VARIABLES: &str = r#"import logging
import os
import sys
from asyncio.log import logger
from sys import stderr


def run_stream(text: str) -> int:
    return sys.stdout.write(text).bit_length() + stderr.write(text).bit_length()


def run_buffer() -> int:
    return sys.stdout.buffer.write(b"").bit_length()


def run_loggers() -> int:
    root = logging.root.getChild("a").getEffectiveLevel().bit_length()
    return root + logger.getChild("b").getEffectiveLevel().bit_length()


def run_items(name: str) -> str:
    module = sys.modules[name].__name__.upper()
    return module + sys.argv[0].upper()


def run_catalog_first() -> object:
    return os.environ.copy().keys()
"#;

/// What a module variable does not type: a variable its stub annotates with no class
/// (`Final` alone), one of a library outside the standard library, one a project module
/// replaces (in `pkg/tee.py`), through which the call may reach another object, and one of either
/// of two classes (`opcode.opmap`). An item of an instance of a library class that is no generic
/// container takes its class from the type arguments the annotation keeps (`os.environ`, an
/// `os._Environ[str]`, holds `str` items).
const MODULE_VARIABLE_LIMITS: &str = r#"import lzma
import opcode
import os
import sys

import vendor


def unannotated() -> object:
    return lzma.FORMAT_XZ.bit_length().to_bytes(1, "big")  # unresolved


def outside_the_standard_library() -> object:
    return vendor.logger.getChild("a").getEffectiveLevel()  # unresolved


def replaced(text: str) -> int:
    return sys.stdout.write(text).bit_length()  # unresolved


def either_class() -> object:
    return opcode.opmap.copy().keys()  # unresolved


def environment_item() -> str:
    return os.environ["HOME"].upper()
"#;

/// The diagnostics of a project of `files` under `config`.
fn diagnostics(config: &str, files: &[(&str, &str)], name: &str) -> Vec<Value> {
    let p = Project::new(name);
    p.write("pyproject.toml", config);
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// The lines of `pkg/m.py` with a call the boundary reports heki cannot resolve, in its
/// functions. `pkg.m.*` names the module body and the class bodies too, which are not the
/// subject here (`vars()` in a class body is a body heki does not model).
fn unresolved_lines(source: &str, name: &str) -> Vec<u64> {
    unresolved_lines_beside(source, &[], name)
}

/// [`unresolved_lines`] with the other modules `others` beside `pkg/m.py`.
fn unresolved_lines_beside(source: &str, others: &[(&str, &str)], name: &str) -> Vec<u64> {
    let files: Vec<(&str, &str)> = [("pkg/m.py", source)]
        .into_iter()
        .chain(others.iter().copied())
        .collect();
    let diags = diagnostics(CONFIG, &files, name);
    let classes: Vec<&str> = (source.lines())
        .filter_map(|line| line.strip_prefix("class "))
        .filter_map(|line| line.split(['(', ':']).next())
        .collect();
    let body = |qualname: &str| qualname == "<module>" || classes.contains(&qualname);
    let mut lines: Vec<u64> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201" && !body(d["qualname"].as_str().unwrap()))
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(message.contains("a call heki cannot resolve"), "{message}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    lines.sort_unstable();
    lines
}

fn marked(source: &str) -> Vec<u64> {
    (source.lines().enumerate())
        .filter(|(_, line)| line.trim_end().ends_with("# unresolved"))
        .map(|(i, _)| i as u64 + 1)
        .collect()
}

#[test]
fn a_call_on_a_declared_result_resolves() {
    assert_eq!(
        unresolved_lines(SHAPES, "declared_results"),
        Vec::<u64>::new()
    );
}

#[test]
fn a_call_on_a_module_variable_resolves() {
    assert_eq!(
        unresolved_lines(MODULE_VARIABLES, "declared_module_variables"),
        Vec::<u64>::new()
    );
}

#[test]
fn module_variables_without_a_declared_class_stay_unresolved() {
    for (i, store) in ["sys.stdout = Tee()", "setattr(sys, \"stdout\", Tee())"]
        .into_iter()
        .enumerate()
    {
        let tee = format!(
            "import sys\n\n\nclass Tee:\n    def write(self, text: str) -> str:\n        return text\n\n\n{store}\n"
        );
        assert_eq!(
            unresolved_lines_beside(
                MODULE_VARIABLE_LIMITS,
                &[("pkg/tee.py", &tee)],
                &format!("declared_module_variable_limits_{i}")
            ),
            marked(MODULE_VARIABLE_LIMITS),
            "{store}"
        );
    }
}

/// A call on a module variable runs the method of the class its stub declares, which the
/// catalog then answers for by that class's name (`typing.TextIO.write`); a catalog row for the
/// variable's own member answers first (`sys.stderr.write`). Neither gives the call an effect
/// of its own: without a row, it has none, as any library call the catalog does not list.
#[test]
fn a_call_on_a_module_variable_reaches_the_declared_class_in_the_catalog() {
    const SOURCE: &str = r#"import sys
from asyncio.log import logger


async def out(text: str) -> None:
    sys.stdout.write(text)


async def err(text: str) -> None:
    sys.stderr.write(text)


async def child() -> None:
    logger.getChild("a")
"#;
    let config = r#"[project]
name = "pkg"
version = "0"

[[tool.heki.ecosystem]]
symbol = "typing.TextIO.write"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "sys.stderr.write"
effects = ["blocking_net"]
"#;
    let waits = |others: &[(&str, &str)], name: &str| -> Vec<(u64, String)> {
        let files: Vec<(&str, &str)> = [("pkg/m.py", SOURCE)]
            .into_iter()
            .chain(others.iter().copied())
            .collect();
        let mut found: Vec<(u64, String)> = diagnostics(config, &files, name)
            .iter()
            .filter(|d| d["rule_code"] == "EFF101")
            .map(|d| {
                let message = d["message"].as_str().unwrap();
                let symbol = message.split('`').nth(3).unwrap_or_default().to_owned();
                (d["line"].as_u64().unwrap(), symbol)
            })
            .collect();
        found.sort();
        found
    };
    assert_eq!(
        waits(&[], "module_variable_targets"),
        [
            (6, "typing.TextIO.write".to_owned()),
            (10, "sys.stderr.write".to_owned())
        ]
    );
    // Replaced in another module, the standard output is the object the name holds.
    assert_eq!(
        waits(
            &[(
                "pkg/tee.py",
                "import sys\n\nsys.stdout = open(\"log.txt\", \"w\")\n"
            )],
            "module_variable_targets_replaced"
        ),
        [(10, "sys.stderr.write".to_owned())]
    );
}

#[test]
fn results_the_declarations_leave_open_stay_unresolved() {
    assert_eq!(unresolved_lines(LIMITS, "declared_limits"), marked(LIMITS));
}

#[test]
fn the_items_of_a_container_subclass_have_the_base_arguments() {
    assert_eq!(
        unresolved_lines(SUBCLASS_ITEMS, "declared_subclass_items"),
        Vec::<u64>::new()
    );
}

#[test]
fn container_subclasses_reading_their_own_items_stay_unresolved() {
    assert_eq!(
        unresolved_lines(SUBCLASS_LIMITS, "declared_subclass_limits"),
        marked(SUBCLASS_LIMITS)
    );
}

#[test]
fn hooks_stored_through_a_class_parameter_keep_the_items_untyped() {
    // The lines of `absent`, `got` and `derived`.
    let (absent, got, derived) = (26, 30, 34);
    let cases: [(&str, &str, &[u64]); 6] = [
        ("cls.__missing__ = missing", "pass", &[absent, got, derived]),
        (
            "setattr(cls, \"__missing__\", missing)",
            "pass",
            &[absent, got, derived],
        ),
        ("pass", "cls.__missing__ = missing", &[absent, got, derived]),
        ("cls.get = missing", "pass", &[got]),
        ("cls.registered = True", "cls.registered = True", &[]),
        ("pass", "pass", &[]),
    ];
    for (i, (hook, subclass_hook, expected)) in cases.into_iter().enumerate() {
        let source = SUBCLASS_HOOKED
            .replace("SUBCLASS_HOOK", subclass_hook)
            .replace("HOOK", hook);
        assert_eq!(
            unresolved_lines(&source, &format!("declared_subclass_hooked_{i}")),
            expected,
            "{hook} / {subclass_hook}"
        );
    }
}
