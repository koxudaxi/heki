//! The classes that pass an `isinstance` test beside the subclasses of the tested one: a project
//! class deriving from the tested class and from the other class the value may be, a class
//! registered with an ABC, and one a hook or a metaclass of the project accepts. A call on the
//! value is no certain call of what the subclasses alone run. A failed test rules out none of
//! them.

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str = r#"[project]
name = "x"
version = "0"
requires-python = ">=3.12"

[tool.heki.lint]
heuristic = true
extend-select = ["EFF101"]
"#;

/// Checks a project of `files` and compares the `EFF101` reports, as file, function and tier,
/// with the coroutines a comment `# exact` or `# heuristic` marks.
fn check(name: &str, files: &[(&str, &str)]) {
    let p = Project::new(name);
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "");
    let mut expected = Vec::new();
    for (path, text) in files {
        p.write(path, text);
        for line in text.lines() {
            let Some((head, tier)) = line.split_once("  # ") else {
                continue;
            };
            let name = head.strip_prefix("async def ").unwrap();
            let function = name.split('(').next().unwrap();
            expected.push((
                (*path).to_owned(),
                function.to_owned(),
                tier.trim_end().to_owned(),
            ));
        }
    }
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
    let found: Vec<_> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (text("path"), text("qualname"), text("certainty"))
        })
        .collect();
    assert_eq!(found, expected);
}

const OF_BOTH: &str = r#"import time
from collections import OrderedDict, deque
from collections.abc import Callable, Iterable, Mapping
from threading import Thread, Timer
from typing import Any


class Client:
    def fetch(self):
        return 1


class Slow(Client):
    def fetch(self):
        time.sleep(1)


class Cache(OrderedDict, Client): ...


class Failure(Exception):
    def fetch(self):
        time.sleep(1)


class Refused(OSError):
    def fetch(self):
        time.sleep(1)


class Rows(Mapping):
    def fetch(self):
        time.sleep(1)


class Api(Thread):
    def fetch(self):
        time.sleep(1)


class Batch(list, Thread):
    def fetch(self): ...


class Delayed(Timer):
    def fetch(self): ...


class Pool(deque, Timer):
    def fetch(self): ...


class Local:
    def fetch(self): ...


if time.time() > 1:

    class Sometimes(Local): ...

else:

    class Sometimes(Client): ...


if time.time() > 1:

    class Mixed(Local, Client): ...

else:

    class Mixed(Local): ...


class Store: ...


class Waiting:
    def fetch(self):
        time.sleep(1)


class One(Store, Waiting): ...


class Two(Store, Waiting): ...


class Three(Store, Waiting): ...


class Four(Store, Waiting): ...


class Five(Store, Waiting): ...


async def of_more_classes_than_a_type_holds(x: Store):  # exact
    if isinstance(x, Waiting):
        x.fetch()


async def of_dict(x: dict | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_ordered(x: OrderedDict | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_dict_pattern(x: dict | Slow):  # heuristic
    match x:
        case Client():
            x.fetch()


async def of_str(x: str | Slow):  # exact
    if isinstance(x, Client):
        x.fetch()


async def of_str_pattern(x: str | Slow):  # exact
    match x:
        case Client():
            x.fetch()


async def of_none(x: Slow | None):  # exact
    if isinstance(x, Client):
        x.fetch()


async def of_iterable(x: Iterable | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_callable(x: Callable | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_any(x: Any | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_str_tested_with_a_library_class(x: str | Api):  # exact
    if isinstance(x, Thread):
        x.fetch()


async def of_list_tested_with_a_library_class(x: list | Api):  # heuristic
    if isinstance(x, Thread):
        x.fetch()


async def of_deque_through_two_library_classes(x: deque | Api):  # heuristic
    if isinstance(x, Thread):
        x.fetch()


async def of_a_class_through_a_library_class(x: Delayed | Api):  # heuristic
    if isinstance(x, Thread):
        x.fetch()


async def of_a_class_on_one_path(x: Sometimes | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_a_subclass_on_one_path(x: Local | Slow):  # heuristic
    if isinstance(x, Client):
        x.fetch()


async def of_a_library_subclass(x: OSError | Failure):  # heuristic
    if isinstance(x, Exception):
        x.fetch()


async def of_a_library_base(x: Exception | Refused):  # heuristic
    if isinstance(x, OSError):
        x.fetch()


async def of_a_library_abc(x: dict | Rows):  # heuristic
    if isinstance(x, Mapping):
        x.fetch()
"#;

/// `Cache` is a `dict` and a `Client`, so a `dict` may pass the test of `Client`. No class
/// derives from `str` and `Client`.
#[test]
fn a_library_class_passes_the_test_of_a_class_a_project_class_derives_from_too() {
    check("registered_of_both", &[("pkg/both.py", OF_BOTH)]);
}

const UNREAD: &str = r#"import time

from third_party import Base


class Remote:
    def fetch(self): ...


class Slow(Remote):
    def fetch(self):
        time.sleep(1)


class Unread(Base, Remote): ...


class Model(Base):
    def fetch(self):
        time.sleep(1)


async def of_the_tested_class(x: dict | Slow):  # heuristic
    if isinstance(x, Remote):
        x.fetch()


async def of_the_class_kept(x: str | Model):  # exact
    if isinstance(x, Model):
        x.fetch()


async def of_a_tested_base_not_read(x: str | Model):  # heuristic
    if isinstance(x, Base):
        x.fetch()
"#;

/// `Base` may be a `dict`, as far as heki knows. A `str` that passes the test of `Model` is a
/// `Model`, whatever the base of it is.
#[test]
fn a_base_heki_does_not_read_may_derive_from_the_library_class() {
    check("registered_unread_base", &[("pkg/unread.py", UNREAD)]);
}

const REGISTERED: &str = r#"import atexit
import time
from abc import ABC, ABCMeta
from collections.abc import Mapping, MutableMapping
from dataclasses import dataclass
from functools import singledispatch
from typing_extensions import TypeIs

from third_party import Kind


class Svc(ABC):
    def fetch(self): ...


class Real(Svc):
    def fetch(self):
        time.sleep(1)


class Slow:
    def fetch(self):
        time.sleep(1)


class Quiet:
    def fetch(self): ...


Svc.register(Quiet)


class QuietChild(Quiet): ...


@Svc.register
class Marked:
    def fetch(self): ...


class Free:
    def fetch(self): ...


async def called(x: Quiet | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def decorated(x: Marked | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def child(x: QuietChild | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def pattern(x: Quiet | Real):  # heuristic
    match x:
        case Svc():
            x.fetch()


async def of_no_known_class(x):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def of_any_class(x: object):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def not_registered(x: Free | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def not_registered_pattern(x: Free | Real):  # heuristic
    match x:
        case Svc():
            x.fetch()


async def failed(x: Quiet | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()


async def failed_decorated(x: Marked | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()


async def failed_child(x: QuietChild | Slow):  # heuristic
    if isinstance(x, Svc):
        return
    x.fetch()


async def failed_pattern(x: Quiet | Slow):  # heuristic
    match x:
        case Svc():
            pass
        case _:
            x.fetch()


async def failed_not_registered(x: Free | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()


def is_svc(x) -> TypeIs[Svc]:
    return Svc in type(x).__mro__


async def declared(x: Quiet | Real):  # heuristic
    if is_svc(x):
        x.fetch()


async def failed_declared(x: Quiet | Slow):  # heuristic
    if not is_svc(x):
        x.fetch()


class Other(ABC): ...


class OtherReal(Other):
    def fetch(self):
        time.sleep(1)


class Late:
    def fetch(self): ...


class Sometimes:
    def fetch(self): ...


@dataclass(slots=True)
@Other.register
class Replaced:
    size: int

    def fetch(self): ...


def enable():
    Other.register(Late)


if time.time() > 1:
    Other.register(Sometimes)


async def registered_by_a_function(x: Late | OtherReal):  # heuristic
    if isinstance(x, Other):
        x.fetch()


async def failed_by_a_function(x: Late | Slow):  # heuristic
    if not isinstance(x, Other):
        x.fetch()


async def failed_on_one_path(x: Sometimes | Slow):  # heuristic
    if not isinstance(x, Other):
        x.fetch()


async def failed_of_a_replaced_class(x: Replaced | Slow):  # heuristic
    if not isinstance(x, Other):
        x.fetch()


class Computed(ABC): ...


class ComputedReal(Computed):
    def fetch(self):
        time.sleep(1)


def plugin(cls):
    Computed.register(cls)
    return cls


async def computed(x: Free | ComputedReal):  # heuristic
    if isinstance(x, Computed):
        x.fetch()


class Looped(metaclass=ABCMeta): ...


class LoopedReal(Looped):
    def fetch(self):
        time.sleep(1)


for looped in (Free, Late):
    Looped.register(looped)


async def in_a_loop(x: Free | LoopedReal):  # heuristic
    if isinstance(x, Looped):
        x.fetch()


class Upper(ABC): ...


class Lower(Upper):
    def fetch(self):
        time.sleep(1)


class WithLower:
    def fetch(self): ...


Lower.register(WithLower)


async def with_a_subclass(x: WithLower | Lower):  # heuristic
    if isinstance(x, Upper):
        x.fetch()


class Outer(ABC): ...


class OuterReal(Outer):
    def fetch(self):
        time.sleep(1)


Outer.register(Svc)


async def with_a_registered_class(x: Quiet | OuterReal):  # heuristic
    if isinstance(x, Outer):
        x.fetch()


class Rows(Mapping):
    def fetch(self):
        time.sleep(1)


@MutableMapping.register
class Table:
    def fetch(self): ...


async def with_a_library_class(x: Table | Rows):  # heuristic
    if isinstance(x, Mapping):
        x.fetch()


@singledispatch
def render(x):
    return x


def add_renderers(kinds):
    for kind in kinds:
        render.register(kind, str)


atexit.register(add_renderers)


async def beside_a_register_of_no_class(x: Rows):  # exact
    if isinstance(x, Mapping):
        x.fetch()


class Known(Kind):
    def fetch(self):
        time.sleep(1)


Kind.register(Quiet)


async def with_a_class_not_read(x: Quiet | Known):  # heuristic
    if isinstance(x, Kind):
        x.fetch()


class Plugins(ABC):
    @classmethod
    def register(cls, plugin): ...


class PluginReal(Plugins):
    def fetch(self):
        time.sleep(1)


Plugins.register(Free)


async def own_register(x: Free | PluginReal):  # heuristic
    if isinstance(x, Plugins):
        x.fetch()


class Registry:
    @classmethod
    def register(cls, plugin): ...


class RegistryReal(Registry):
    def fetch(self):
        time.sleep(1)


Registry.register(Free)


async def register_of_no_abc(x: Free | RegistryReal):  # heuristic
    if isinstance(x, Registry):
        x.fetch()


class Declared(Svc):
    register: object


class DeclaredReal(Declared):
    def fetch(self):
        time.sleep(1)


Declared.register(Free)


async def declared_register(x: Free | DeclaredReal):  # heuristic
    if isinstance(x, Declared):
        x.fetch()


class Pair(ABC): ...


class PairReal(Pair):
    def fetch(self):
        time.sleep(1)


async def every_member_passes(x: Real | OuterReal):  # exact
    if isinstance(x, (Svc, Outer)):
        x.fetch()


async def of_an_abc_without_registrations(x: Free | PairReal):  # exact
    if isinstance(x, Pair):
        x.fetch()


class Many(ABC): ...


class ManyReal(Many):
    def fetch(self):
        time.sleep(1)


Many.register(Free)
Many.register(Late)
Many.register(Marked)
Many.register(Sometimes)


async def more_than_a_type_holds(x: Free | ManyReal):  # heuristic
    if isinstance(x, Many):
        x.fetch()
"#;

/// Beside `Real`, whose `fetch` waits, `Quiet` passes the test of the ABC it is registered with.
/// Where the test fails the value may still be a `Quiet`: code may have run the test before the
/// registration. A `register` called on a class that may be no ABC counts too.
#[test]
fn a_registered_class_passes_the_test_of_its_abc() {
    check("registered_with_an_abc", &[("pkg/services.py", REGISTERED)]);
}

const DECIDED: &str = r#"import time
from abc import ABC, ABCMeta


class Quiet:
    def fetch(self): ...


class Slow:
    def fetch(self):
        time.sleep(1)


class Fetching(ABC):
    @classmethod
    def __subclasshook__(cls, other):
        return hasattr(other, "fetch") or NotImplemented


class FetchingReal(Fetching):
    def fetch(self):
        time.sleep(1)


class Checked(type):
    def __instancecheck__(cls, value):
        return hasattr(value, "fetch")


class Loose(metaclass=Checked): ...


class LooseReal(Loose):
    def fetch(self):
        time.sleep(1)


class Made(type):
    def __call__(cls):
        return super().__call__()


class Single(metaclass=Made): ...


class SingleReal(Single):
    def fetch(self):
        time.sleep(1)


class Upper(ABC): ...


class UpperReal(Upper):
    def fetch(self):
        time.sleep(1)


class Lower(Fetching, Upper): ...


class Asked(ABCMeta):
    def __subclasscheck__(cls, other):
        return hasattr(other, "fetch")


class Loud(metaclass=Asked): ...


class LoudReal(Loud):
    def fetch(self):
        time.sleep(1)


class Outer(ABC): ...


class OuterReal(Outer):
    def fetch(self):
        time.sleep(1)


Outer.register(Fetching)


class Plain:
    @classmethod
    def make(cls):
        return cls()


class Hooked(Plain, Fetching): ...


class PlainReal(Plain):
    def fetch(self):
        time.sleep(1)


class Beside(Fetching, ABC): ...


class BesideReal(Beside):
    def fetch(self):
        time.sleep(1)


class Served(ABC):
    @classmethod
    def __subclasscheck__(cls, other):
        return hasattr(other, "fetch")


class ServedReal(Served):
    def fetch(self):
        time.sleep(1)


class Matcher:
    def __instancecheck__(self, value):
        return hasattr(value, "fetch")


class MatcherReal(Matcher):
    def fetch(self):
        time.sleep(1)


async def by_an_inherited_hook_of_a_subclass(x: Quiet | UpperReal):  # heuristic
    if isinstance(x, Upper):
        x.fetch()


async def by_a_hook_of_a_base(x: Quiet | BesideReal):  # heuristic
    if isinstance(x, Beside):
        x.fetch()


async def by_the_method_of_an_ordinary_class(x: Quiet | MatcherReal):  # exact
    if isinstance(x, Matcher):
        x.fetch()


async def by_a_subclass_check_of_the_class(x: Quiet | ServedReal):  # heuristic
    if isinstance(x, Served):
        x.fetch()


async def by_a_subclass_check(x: Quiet | LoudReal):  # heuristic
    if isinstance(x, Loud):
        x.fetch()


async def by_the_hook_of_a_registered_class(x: Quiet | OuterReal):  # heuristic
    if isinstance(x, Outer):
        x.fetch()


async def by_a_hook(x: Quiet | FetchingReal):  # heuristic
    if isinstance(x, Fetching):
        x.fetch()


async def by_a_metaclass(x: Quiet | LooseReal):  # heuristic
    if isinstance(x, Loose):
        x.fetch()


async def by_the_class_alone(x: Quiet | SingleReal):  # exact
    if isinstance(x, Single):
        x.fetch()
"#;

/// A `__subclasshook__` and a metaclass's `__instancecheck__` pass a value of a class that names
/// the tested one nowhere: the test of an ABC asks each class deriving from it too, with the hook
/// it inherits. A metaclass that only makes the instances passes none, and an `__instancecheck__`
/// in an ordinary class decides no test of the class.
#[test]
fn a_hook_or_a_metaclass_of_the_project_may_pass_any_class() {
    check("registered_by_a_hook", &[("pkg/decided.py", DECIDED)]);
}

const BASE: &str = r#"from abc import ABC


class Svc(ABC):
    def fetch(self): ...
"#;

const QUIET: &str = r#"class Quiet:
    def fetch(self): ...
"#;

const PLUGINS: &str = r#"from pkg.base import Svc
from pkg.quiet import Quiet

Svc.register(Quiet)
"#;

const USE: &str = r#"import time

from pkg.base import Svc
from pkg.quiet import Quiet


class Real(Svc):
    def fetch(self):
        time.sleep(1)


class Slow:
    def fetch(self):
        time.sleep(1)


async def passes(x: Quiet | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def fails(x: Quiet | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()
"#;

/// A registration counts in whatever module it is made. The module of a test never runs in
/// production code.
#[test]
fn a_registration_of_another_module_counts_unless_a_test_makes_it() {
    let project = |plugins: &str, source: &str| {
        check(
            "registered_elsewhere",
            &[
                ("pkg/base.py", BASE),
                (plugins, PLUGINS),
                ("pkg/quiet.py", QUIET),
                ("pkg/use.py", source),
            ],
        );
    };
    project("pkg/plugins.py", USE);
    let by_a_test = USE.replacen("# heuristic", "# exact", 1);
    project("tests/test_plugins.py", &by_a_test);
}

/// Shapes in which a class that may pass a test makes the report heuristic, each a project: none
/// takes a report away, and none makes one exact that the classes listed do not decide.
const SHAPES: &[(&str, &[(&str, &str)])] = &[
    (
        "tested_before_the_registration",
        &[(
            "pkg/use.py",
            r#"import asyncio
import time
from abc import ABC


class Svc(ABC): ...


class Quiet:
    def fetch(self): ...


class Slow:
    def fetch(self):
        time.sleep(1)


async def run(x: Quiet | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()


asyncio.run(run(Quiet()))
Svc.register(Quiet)
"#,
        )],
    ),
    (
        "a_registered_class_on_one_path",
        &[(
            "pkg/use.py",
            r#"import sys
import time
from abc import ABC


class Svc(ABC): ...


class Reg:
    def fetch(self): ...


class Quiet:
    def fetch(self): ...


Svc.register(Reg)

if sys.platform == "linux":

    class Child(Quiet): ...

else:

    class Child(Reg): ...


class Slow:
    def fetch(self):
        time.sleep(1)


class Real(Svc):
    def fetch(self):
        time.sleep(1)


async def failed(x: Child | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()


async def run(x: Child | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()
"#,
        )],
    ),
    (
        "a_tested_class_made_again",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Svc(ABC): ...


class Quiet:
    def fetch(self): ...


Svc.register(Quiet)

if time.time() > 1:

    class Svc(ABC): ...


class Slow:
    def fetch(self):
        time.sleep(1)


async def failed(x: Quiet | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()
"#,
        )],
    ),
    (
        "a_registered_class_with_a_hook_that_rejects",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Svc(ABC): ...


class Reg(ABC):
    @classmethod
    def __subclasshook__(cls, other):
        return False


class Child(Reg):
    def fetch(self): ...


Svc.register(Reg)


class Slow:
    def fetch(self):
        time.sleep(1)


async def failed(x: Child | Slow):  # heuristic
    if not isinstance(x, Svc):
        x.fetch()
"#,
        )],
    ),
    (
        "a_class_registered_with_two",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Svc(ABC): ...


class Other(ABC): ...


class Quiet:
    def fetch(self): ...


Svc.register(Quiet)
Other.register(Quiet)


class Real(Svc):
    def fetch(self):
        time.sleep(1)


async def run(x: Real):  # exact
    if isinstance(x, (Svc, Other)):
        x.fetch()
"#,
        )],
    ),
    (
        "two_tests",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Local:
    def fetch(self): ...


class Quiet(Local):
    def fetch(self): ...


class Svc(ABC):
    def fetch(self): ...


Svc.register(Quiet)

if time.time() > 1:

    class Branch(Local): ...

else:

    class Branch: ...


class Loud(Svc, Branch):
    def fetch(self):
        time.sleep(1)


async def run(x):  # heuristic
    if isinstance(x, Svc) and isinstance(x, Local):
        x.fetch()
"#,
        )],
    ),
    (
        "two_tests_of_plain_bases",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Local:
    def fetch(self): ...


class Quiet(Local):
    def fetch(self): ...


class Svc(ABC): ...


Svc.register(Quiet)


class Loud(Svc, Local):
    def fetch(self):
        time.sleep(1)


async def run(x):  # heuristic
    if isinstance(x, Svc) and isinstance(x, Local):
        x.fetch()
"#,
        )],
    ),
    (
        "an_abc_on_one_path",
        &[(
            "pkg/use.py",
            r#"import time
from abc import ABC


class Local:
    def fetch(self): ...


class Quiet(Local):
    def fetch(self): ...


if time.time() > 1:

    class Svc(ABC): ...

    class Branch(Svc): ...

    Svc.register(Quiet)

else:

    class Svc: ...

    class Branch: ...


class Loud(Local, Branch):
    def fetch(self):
        time.sleep(1)


class Real(Svc):
    def fetch(self):
        time.sleep(1)


async def run(x: Local):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def member(x: Quiet | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()
"#,
        )],
    ),
    (
        "imports_of_a_function",
        &[
            (
                "pkg/base.py",
                "from abc import ABC\n\n\nclass Svc(ABC): ...\n\n\nclass Other(ABC): ...\n",
            ),
            ("pkg/quiet.py", QUIET),
            (
                "pkg/setup_all.py",
                r#"from pkg.quiet import Quiet


def enable():
    from pkg.base import Svc

    Svc.register(Quiet)


def enable_other():
    from pkg import base

    base.Other.register(Quiet)
"#,
            ),
            (
                "pkg/use.py",
                r#"import time

from pkg.base import Other, Svc
from pkg.quiet import Quiet


class Real(Svc):
    def fetch(self):
        time.sleep(1)


class OtherReal(Other):
    def fetch(self):
        time.sleep(1)


async def run(x: Quiet | Real):  # heuristic
    if isinstance(x, Svc):
        x.fetch()


async def of_a_module(x: Quiet | OtherReal):  # heuristic
    if isinstance(x, Other):
        x.fetch()
"#,
            ),
        ],
    ),
    (
        "a_protocol_an_iterable_may_implement",
        &[(
            "pkg/use.py",
            r#"import time
from collections.abc import Iterable
from typing import Protocol, runtime_checkable


@runtime_checkable
class Provider(Protocol):
    def fetch(self): ...


class Job(Iterable):
    def fetch(self):
        time.sleep(1)


async def run(x: Iterable):  # heuristic
    if isinstance(x, Provider):
        x.fetch()
"#,
        )],
    ),
    (
        "a_hook_a_test_combines",
        &[
            (
                "pkg/use.py",
                r#"import time
from abc import ABC


class Has(ABC):
    @classmethod
    def __subclasshook__(cls, other):
        return hasattr(other, "fetch")


class Svc(ABC): ...


class Real(Svc):
    def fetch(self):
        time.sleep(1)


class Quiet:
    def fetch(self): ...


async def run(x: Quiet | Real):  # exact
    if isinstance(x, Svc):
        x.fetch()
"#,
            ),
            (
                "tests/test_use.py",
                "from pkg.use import Has, Svc\n\n\nclass Mock(Has, Svc): ...\n",
            ),
        ],
    ),
    (
        "a_class_of_a_test",
        &[
            (
                "pkg/use.py",
                r#"import time
from threading import Thread


class Api(Thread):
    def fetch(self):
        time.sleep(1)


async def run(x: list | Api):  # exact
    if isinstance(x, Thread):
        x.fetch()
"#,
            ),
            (
                "tests/test_use.py",
                "from threading import Thread\n\n\nclass Mock(list, Thread):\n    def fetch(self): ...\n",
            ),
        ],
    ),
];

#[test]
fn a_class_that_may_pass_only_makes_a_report_heuristic() {
    for (name, files) in SHAPES {
        check(&format!("registered_{name}"), files);
    }
}
