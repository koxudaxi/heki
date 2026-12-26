//! The classes that pass an `isinstance` test beside the subclasses of the tested one: a project
//! class deriving from the tested class and from the other class the value may be, a class
//! registered with an ABC, and one a hook or a metaclass of the project accepts. A call on the
//! value is no certain call of what the subclasses alone run. A failed test rules out a class
//! that is surely registered, and no other.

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
from collections import OrderedDict
from collections.abc import Callable, Iterable, Mapping
from threading import Thread
from typing import Any

from third_party import Base


class Client:
    def fetch(self):
        return 1


class Slow(Client):
    def fetch(self):
        time.sleep(1)


class Cache(OrderedDict, Client): ...


class Remote:
    def fetch(self):
        return 1


class SlowRemote(Remote):
    def fetch(self):
        time.sleep(1)


class Unread(Base, Remote): ...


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


async def of_a_base_not_read(x: dict | SlowRemote):  # heuristic
    if isinstance(x, Remote):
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
/// derives from `str` and `Client`. `Base` may be a `dict`, as far as heki knows.
#[test]
fn a_library_class_passes_the_test_of_a_class_a_project_class_derives_from_too() {
    check("registered_of_both", &[("pkg/both.py", OF_BOTH)]);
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


async def not_registered(x: Free | Real):  # exact
    if isinstance(x, Svc):
        x.fetch()


async def not_registered_pattern(x: Free | Real):  # exact
    match x:
        case Svc():
            x.fetch()


async def failed(x: Quiet | Slow):  # exact
    if not isinstance(x, Svc):
        x.fetch()


async def failed_decorated(x: Marked | Slow):  # exact
    if not isinstance(x, Svc):
        x.fetch()


async def failed_child(x: QuietChild | Slow):  # exact
    if isinstance(x, Svc):
        return
    x.fetch()


async def failed_pattern(x: Quiet | Slow):  # exact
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


async def own_register(x: Free | PluginReal):  # exact
    if isinstance(x, Plugins):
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
/// Where the test fails the value is no `Quiet`, unless the registration may not have run. A
/// function declared `-> TypeIs[Svc]` may be false for a `Quiet`, which is no subclass.
#[test]
fn a_registered_class_passes_the_test_of_its_abc() {
    check("registered_with_an_abc", &[("pkg/services.py", REGISTERED)]);
}

const DECIDED: &str = r#"import time
from abc import ABC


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
/// the tested one nowhere. A metaclass that only makes the instances passes none.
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

/// A module that registers a class of another one may not have run where the test fails, and
/// the module of a test never does in production code. The module defining the class has.
#[test]
fn a_registration_counts_for_a_failed_test_where_its_module_has_run() {
    let project = |plugins: &str, quiet: &str, source: &str| {
        check(
            "registered_elsewhere",
            &[
                ("pkg/base.py", BASE),
                (plugins, PLUGINS),
                ("pkg/quiet.py", quiet),
                ("pkg/use.py", source),
            ],
        );
    };
    project("pkg/plugins.py", QUIET, USE);
    let by_a_test = USE.replacen("# heuristic", "# exact", 1);
    project("tests/test_plugins.py", QUIET, &by_a_test);
    let quiet = format!("from pkg.base import Svc\n\n\n@Svc.register\n{QUIET}");
    let head = "async def fails(x: Quiet | Slow):  # ";
    let ruled_out = USE.replace(&format!("{head}heuristic"), &format!("{head}exact"));
    project("pkg/plugins.py", &quiet, &ruled_out);
}
