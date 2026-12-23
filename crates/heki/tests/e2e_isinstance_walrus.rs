//! `isinstance` narrows a value whatever class it had before, under every name of it: an
//! assignment expression's target names the value the test reads (`isinstance(v := x.f, C)`),
//! and so does a copy. An assignment expression in a comprehension or generator expression binds
//! the enclosing function's variable (PEP 572): before Python 3.12 a list comprehension has a
//! scope of its own, and a generator expression always does, so the variable is a closure cell
//! that scope stores. A read of it in that scope after its own store sees the stored value, with
//! what the scope's tests narrow it to, and a read in the enclosing function after the scope ran
//! sees what the scope stored. Reads a test does not guard on every path, and a variable stored
//! again with a value of unknown class, stay unknown. A read in the enclosing function of a
//! variable a nested function stores (`nonlocal`) is of any value, as that function may have run
//! before it.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = r#"from __future__ import annotations

from pkg.ref import Child


class DataModel(Child):
    _FLAG = True

    @property
    def _keys(self) -> bool:
        return self._FLAG

    @property
    def nullable(self) -> bool:
        return False
"#;

const REF: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING, Optional, Protocol


class Child:
    @property
    def reference(self) -> Reference | None:
        return None


if TYPE_CHECKING:

    class _Source(Child, Protocol):
        @property
        def nullable(self) -> bool:
            raise NotImplementedError

else:
    _Source = Child


class Reference:
    source: Optional[_Source] = None
"#;

const USE: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

from pkg.model import DataModel

if TYPE_CHECKING:
    from pkg.ref import Reference


def walrus_or(references: list[Reference]) -> int:
    n = 0
    for reference in references:
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        n += 1
    return n


def plain_or(references: list[Reference]) -> int:
    n = 0
    for reference in references:
        root_model = reference.source
        if not isinstance(root_model, DataModel) or not root_model._keys:
            continue
        n += 1
    return n


def walrus_and(reference: Reference) -> bool:
    return isinstance(root_model := reference.source, DataModel) and root_model._keys
"#;

const USE2: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING

from pkg.model import DataModel

if TYPE_CHECKING:
    from pkg.ref import Reference


class Holder:
    reference: Reference | None = None
    children: list[Holder] = []


def unknown_receiver(x) -> bool:  # noqa: ANN001
    return not isinstance(root_model := x.source, DataModel) or not root_model._keys


def cycle_pop(holders: list[Holder]) -> int:
    n = 0
    pending = [(holder, holder) for holder in holders]
    while pending:
        holder, parent = pending.pop()
        if (reference := holder.reference) is None:
            pending.extend((child, holder) for child in holder.children)
            continue
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        pending.append((parent, holder))
        n += 1
    return n


def no_cycle_pop(holders: list[Holder]) -> int:
    n = 0
    pending = [(holder, holder) for holder in holders]
    while pending:
        holder, _parent = pending.pop()
        if (reference := holder.reference) is None:
            continue
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        n += 1
    return n
"#;

const USE3: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING, Optional

from pkg.model import DataModel

if TYPE_CHECKING:
    from pkg.ref import Reference


class Holder:
    reference: Optional[Reference] = None
    key: Optional[Holder] = None


def walrus_in_comprehension(holders: list[Holder]) -> int:
    n = 0
    pending = [(key, holder) for holder in holders if (key := holder.key) is not None]
    while pending:
        data_type, _parent = pending.pop()
        if (reference := data_type.reference) is None:
            continue
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        n += 1
    return n


def walrus_in_comprehension_no_tuple(holders: list[Holder]) -> int:
    n = 0
    for data_type in [key for holder in holders if (key := holder.key) is not None]:
        if (reference := data_type.reference) is None:
            continue
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        n += 1
    return n


def walrus_in_comprehension_direct(holders: list[Holder]) -> bool:
    return any(key._keys for holder in holders if (key := holder.key) is not None)


def plain_comprehension(holders: list[Holder]) -> int:
    n = 0
    for data_type in [holder.key for holder in holders if holder.key is not None]:
        if (reference := data_type.reference) is None:
            continue
        if not isinstance(root_model := reference.source, DataModel) or not root_model._keys:
            continue
        n += 1
    return n
"#;

/// More shapes of the same reads.
const SHAPES: &str = r#"from __future__ import annotations

from typing import Optional

from pkg.model import DataModel


class Slot:
    model: Optional[DataModel] = None
    other: Optional[Slot] = None


class Box:
    source: Slot


def walrus_on_known_class(box: Box) -> bool:
    return isinstance(v := box.source, DataModel) and v._keys


def walrus_copied(x) -> bool:  # noqa: ANN001
    if isinstance(v := x.source, DataModel):
        w = v
        return w._keys
    return False


def any_then_enclosing_read(slots: list[Slot]) -> bool:
    if any((m := slot.model) is not None for slot in slots):
        return m._keys
    return False


def list_then_enclosing_read(slots: list[Slot]) -> bool:
    found = [slot for slot in slots if (m := slot.model) is not None]
    return bool(found) and m._keys


def element_read(slots: list[Slot]) -> list[bool]:
    return [m._keys for slot in slots if (m := slot.model) is not None]


def generator_element_read(slots: list[Slot]) -> bool:
    return any(m._keys for slot in slots if (m := slot.model) is not None)


def element_read_narrowed(slots) -> list[bool]:  # noqa: ANN001
    return [m._keys for slot in slots if isinstance(m := slot.model, DataModel)]


def two_comprehensions_then_enclosing_read(slots: list[Slot], others: list[Slot]) -> bool:
    found = [slot for slot in slots if (m := slot.model) is not None]
    more = [slot for slot in others if (m := slot.model) is not None]
    return bool(found or more) and m._keys


def element_read_after_a_later_store(slots: list[Slot], other) -> list[bool]:  # noqa: ANN001
    return [
        m._keys
        for slot in slots
        if (m := other.source)
        if (m := slot.model) is not None
        if slot.other or slot.model
    ]
"#;

/// Reads the tests leave unknown, or narrow to more than one class.
const NEGATIVES: &str = r#"from __future__ import annotations

from pkg.model import DataModel
from pkg.shapes import Slot


class Alpha:
    _keys = True


def union_of_classes(x) -> bool:  # noqa: ANN001
    if isinstance(v := x.source, (Alpha, DataModel)):
        return v._keys
    return False


def not_dominating(x, flag: bool) -> bool:  # noqa: ANN001
    v = x.source
    if flag and isinstance(v, DataModel):
        flag = False
    return v._keys


def walrus_not_dominating(x, flag: bool) -> bool:  # noqa: ANN001
    if isinstance(v := x.source, DataModel) or flag:
        return v._keys
    return False


def rebound_in_comprehension(slots: list[Slot], other) -> list[bool]:  # noqa: ANN001
    return [m._keys for slot in slots if (m := slot.model) is not None if (m := other.source)]


def rebound_then_enclosing_read(slots: list[Slot], other) -> bool:  # noqa: ANN001
    found = [slot for slot in slots if (m := slot.model) is not None if (m := other.source)]
    return bool(found) and m._keys


def stored_by_a_function_too(slots: list[Slot]) -> bool:
    found = any((m := slot.model) is not None for slot in slots)

    def reset() -> None:
        nonlocal m
        m = Alpha()

    reset()
    return found and m._keys
"#;

/// The read-owners and call-owners contracts over the private members of `DataModel` and
/// `Reference` (and the reads of those of `Alpha`), with the `pkg.use*`, `pkg.shapes`, and
/// `pkg.negatives` modules forbidden.
const CONFIG: &str = r#"[lint]
select = ["MUT203", "MUT204", "MUT206"]

[[read-owners]]
name = "host-private-read"
targets = ["pkg.model.DataModel._[!_]*", "pkg.ref.Reference._[!_]*", "pkg.negatives.Alpha._[!_]*"]
forbidden-readers = ["pkg.use", "pkg.use2", "pkg.use3", "pkg.shapes", "pkg.negatives"]
own-receiver = "allow"
unresolved = "report"
attribution = "lexical"

[[call-owners]]
name = "host-private-call"
targets = ["pkg.model.DataModel._[!_]*", "pkg.ref.Reference._[!_]*"]
forbidden-callers = ["pkg.use", "pkg.use2", "pkg.use3", "pkg.shapes", "pkg.negatives"]
own-receiver = "allow"
unresolved = "report"
attribution = "lexical"
"#;

const PYPROJECT: &str = r#"[project]
name = "pkg"
version = "0"
requires-python = ">=3.11"
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", PYPROJECT)
        .write("heki.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/ref.py", REF)
        .write("pkg/use.py", USE)
        .write("pkg/use2.py", USE2)
        .write("pkg/use3.py", USE3)
        .write("pkg/shapes.py", SHAPES)
        .write("pkg/negatives.py", NEGATIVES);
    p
}

/// `(path:line, rule, qualname)` of every report of `heki check` for Python `version`.
fn reports(p: &Project, version: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<_> = diagnostics(p, version)
        .iter()
        .map(|d| {
            (
                format!("{}:{}", d["path"].as_str().unwrap(), d["line"]),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The diagnostics of `heki check` for Python `version`.
fn diagnostics(p: &Project, version: &str) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&[
        "--output-format",
        "json",
        "--target-version",
        version,
        "pkg",
    ]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn r(at: &str, rule: &str, qualname: &str) -> (String, String, String) {
    (at.to_owned(), rule.to_owned(), qualname.to_owned())
}

/// The reads of `DataModel._keys` (`MUT203`, and the property call, `MUT204`) at `at`.
fn private_read(at: &str, qualname: &str) -> [(String, String, String); 2] {
    [r(at, "MUT203", qualname), r(at, "MUT204", qualname)]
}

/// The repro: `isinstance` narrows the walrus target of a value of unknown class
/// (`unknown_receiver`), and a walrus target bound in a comprehension condition keeps the class of
/// its value in the items built from it (`walrus_in_comprehension*`). `Holder` has no `_keys`, so
/// `walrus_in_comprehension_direct` reads no private member. A list comprehension has a scope of
/// its own before 3.12; a generator expression has one in every version.
#[test]
fn isinstance_narrows_a_walrus_target_and_a_comprehension_keeps_its_class() {
    let p = project("isinstance_walrus_repro");
    for version in ["py311", "py312"] {
        let found: Vec<_> = reports(&p, version)
            .into_iter()
            .filter(|(at, _, _)| at.starts_with("pkg/use"))
            .collect();
        let expected: Vec<_> = [
            private_read("pkg/use.py:14", "walrus_or"),
            private_read("pkg/use.py:24", "plain_or"),
            private_read("pkg/use.py:31", "walrus_and"),
            private_read("pkg/use2.py:17", "unknown_receiver"),
            private_read("pkg/use2.py:28", "cycle_pop"),
            private_read("pkg/use2.py:42", "no_cycle_pop"),
            private_read("pkg/use3.py:23", "walrus_in_comprehension"),
            private_read("pkg/use3.py:34", "walrus_in_comprehension_no_tuple"),
            private_read("pkg/use3.py:49", "plain_comprehension"),
        ]
        .into_iter()
        .flatten()
        .collect();
        assert_eq!(found, expected, "{version}");
    }
}

/// The walrus target of a value of a known class unrelated to the tested one, a copy of a
/// narrowed target, the enclosing function's reads after a generator expression or a list
/// comprehension stored the variable (two of them here), and the reads in their elements,
/// narrowed by `isinstance` too, and seeing the last of the comprehension's stores on every path
/// (also through an `or`).
#[test]
fn every_name_of_a_narrowed_or_stored_value_has_its_class() {
    let p = project("isinstance_walrus_shapes");
    for version in ["py311", "py312"] {
        let found: Vec<_> = reports(&p, version)
            .into_iter()
            .filter(|(at, _, _)| at.starts_with("pkg/shapes.py"))
            .collect();
        let expected: Vec<_> = [
            private_read("pkg/shapes.py:18", "walrus_on_known_class"),
            private_read("pkg/shapes.py:24", "walrus_copied"),
            private_read("pkg/shapes.py:30", "any_then_enclosing_read"),
            private_read("pkg/shapes.py:36", "list_then_enclosing_read"),
            private_read("pkg/shapes.py:40", "element_read"),
            private_read("pkg/shapes.py:44", "generator_element_read"),
            private_read("pkg/shapes.py:48", "element_read_narrowed"),
            private_read("pkg/shapes.py:54", "two_comprehensions_then_enclosing_read"),
            private_read("pkg/shapes.py:59", "element_read_after_a_later_store"),
        ]
        .into_iter()
        .flatten()
        .collect();
        assert_eq!(found, expected, "{version}");
    }
}

/// A tuple of classes narrows to their union, which reads the members of both; a test that does
/// not hold on every path to the read narrows nothing there; a variable a comprehension stores
/// again with a value of unknown class is unknown in it and after it, and so is one a nested
/// function stores too (`nonlocal`).
#[test]
fn narrowing_keeps_every_class_and_only_where_the_test_holds() {
    let p = project("isinstance_walrus_negatives");
    for version in ["py311", "py312"] {
        let found: Vec<_> = reports(&p, version)
            .into_iter()
            .filter(|(at, _, _)| at.starts_with("pkg/negatives.py"))
            .collect();
        let expected = [
            r("pkg/negatives.py:13", "MUT203", "union_of_classes"),
            r("pkg/negatives.py:13", "MUT204", "union_of_classes"),
            r("pkg/negatives.py:21", "MUT206", "not_dominating"),
            r("pkg/negatives.py:26", "MUT206", "walrus_not_dominating"),
            r("pkg/negatives.py:31", "MUT206", "rebound_in_comprehension"),
            r(
                "pkg/negatives.py:36",
                "MUT206",
                "rebound_then_enclosing_read",
            ),
            r("pkg/negatives.py:47", "MUT206", "stored_by_a_function_too"),
        ];
        assert_eq!(found, expected, "{version}");
        // The one read is of both classes' members.
        let union_read = diagnostics(&p, version)
            .into_iter()
            .find(|d| d["qualname"] == "union_of_classes" && d["rule_code"] == "MUT203")
            .unwrap();
        let message = union_read["message"].as_str().unwrap();
        assert!(
            message.contains("`pkg.model.DataModel._keys`")
                && message.contains("`pkg.negatives.Alpha._keys`"),
            "{version}: {message}"
        );
    }
}

const NESTED_STORES: &str = r#"import time


class Base:
    def run(self):
        time.sleep(1)


class Other:
    def run(self):
        return 1


def call_it(fn):
    fn()


async def called():
    cls = Base

    def swap():
        nonlocal cls
        cls = Other

    swap()
    return cls().run()


async def through_name():
    cls = Base

    def swap():
        nonlocal cls
        cls = Other

    alias = swap
    alias()
    return cls().run()


async def passed_on():
    cls = Base

    def swap():
        nonlocal cls
        cls = Other

    call_it(swap)
    return cls().run()


async def generator_walrus(items):
    cls = Base
    found = ((cls := Other) for _ in items)
    list(found)
    return cls().run()


async def comprehension_walrus(items):
    cls = Base
    [cls := Other for _ in items]
    return cls().run()


async def class_body():
    cls = Base

    class Swap:
        nonlocal cls
        cls = Other

    return cls().run()


async def grandchild():
    cls = Base

    def mid():
        def swap():
            nonlocal cls
            cls = Other

        swap()

    mid()
    return cls().run()


async def loop_before_def(items):
    cls = Base
    swap = None
    for _ in items:
        if swap is not None:
            swap()
        cls().run()

        def swap():
            nonlocal cls
            cls = Other


async def reads_only():
    cls = Base

    def look():
        return cls

    look()
    return cls().run()
"#;

/// A scope nested in a function that stores one of its variables (`nonlocal`, an assignment
/// expression in a generator expression, or in a list comprehension before 3.12) may run before
/// a later read in the function: called, through another name, by a function it is handed to, as
/// a class body, from a scope nested in it, or on a later pass of a loop. The read is of any value
/// stored there, so no call through it is an exact `EFF101`. The scopes storing a known class make
/// it heuristic, and a nested function that only reads the variable leaves the exact report.
#[test]
fn a_variable_a_nested_scope_stores_is_read_after_it_may_run() {
    let p = Project::new("nested_scope_stores");
    p.write("m.py", NESTED_STORES);
    for version in ["py311", "py312"] {
        let (code, stdout, stderr) = p.check(&[
            "--select",
            "EFF101",
            "--output-format",
            "json",
            "--target-version",
            version,
            "m.py",
        ]);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let found: Vec<(u64, &str, &str)> = diags
            .iter()
            .map(|d| {
                let line = d["line"].as_u64().unwrap();
                (
                    line,
                    d["qualname"].as_str().unwrap(),
                    common::tiered_code(d),
                )
            })
            .collect();
        let expected = [
            (56, "generator_walrus", "EFF101 [heuristic]"),
            (62, "comprehension_walrus", "EFF101 [heuristic]"),
            (109, "reads_only", "EFF101"),
        ];
        assert_eq!(found, expected, "{version}");
    }
}

const FALSE_BRANCH_SERVICES: &str = r#"import requests


class Svc:
    def fetch(self) -> None:
        requests.get("https://example.com")


class Base:
    def fetch(self) -> None:
        requests.get("https://example.com")


class Sub(Base):
    def fetch(self) -> None:
        requests.get("https://example.com")


class Other:
    def fetch(self) -> None:
        requests.get("https://example.com")


class Meta(type):
    def __instancecheck__(cls, instance: object) -> bool:
        return type(instance) is cls


class Guarded(metaclass=Meta):
    def fetch(self) -> None:
        requests.get("https://example.com")
"#;

const FALSE_BRANCH: &str = r#"import requests

from pkg.services import Base, Guarded, Other, Sub, Svc


async def single(s: Svc) -> None:
    if isinstance(s, Svc):
        return
    s.fetch()


async def single_raise(s: Svc) -> None:
    if isinstance(s, Svc):
        raise ValueError
    s.fetch()


async def negated(s: Svc) -> None:
    if not isinstance(s, Svc):
        s.fetch()


async def tuple_of_classes(s: Svc) -> None:
    if isinstance(s, (Svc, Other)):
        return
    s.fetch()


async def union_all_removed(s: Svc | Other) -> None:
    if isinstance(s, (Svc, Other)):
        return
    s.fetch()


async def subclass_tested_with_base(s: Sub) -> None:
    if isinstance(s, Base):
        return
    s.fetch()


async def class_pattern(s: Svc) -> None:
    match s:
        case Svc():
            return
        case _:
            s.fetch()


async def union_one_left(s: Svc | Other) -> None:
    if isinstance(s, Svc):
        return
    s.fetch()


async def type_is(s: Svc) -> None:
    if type(s) is Svc:
        return
    s.fetch()


async def joined_after(s: Svc) -> None:
    if not isinstance(s, Svc):
        print("not a service")
    s.fetch()


async def true_branch(s: Svc) -> None:
    if isinstance(s, Svc):
        s.fetch()


async def tested_again(s: Svc) -> None:
    if not isinstance(s, Svc):
        if isinstance(s, Other):
            s.fetch()


async def other_calls_stay(s: Svc) -> None:
    if isinstance(s, Svc):
        return
    requests.get("https://example.com")


async def unknown_on_both_paths(s: Svc, flag: bool) -> None:
    if isinstance(s, Svc):
        return
    if flag:
        print("flagged")
    s.fetch()


async def custom_instancecheck(s: Guarded) -> None:
    if isinstance(s, Guarded):
        return
    s.fetch()


async def annotated_copy_of_unknown(x) -> None:
    a: Svc = x
    if isinstance(a, Svc):
        return
    a.fetch()
"#;

/// The false branch of a test of every class a value is declared with (one class, a tuple, a
/// union, a base of the declared class, a class pattern, `not`, a `raise`) leaves the value of
/// unknown class: the branch runs for a caller passing something else, so a call through the
/// value runs none of those classes' methods, and every other call there is reported. A test
/// leaving a member of a union keeps it, a test of the value again narrows it, and `type(x) is C`
/// leaves a subclass that inherits the method. Where a path that does not rule the class out
/// joins, the declared class is back. Where only such branches join, the class stays unknown.
/// A metaclass's `__instancecheck__` may reject a subclass, so a failed test of a class with one
/// rules nothing out. A copy declared with a class (`a: Svc = x`) of a value of unknown class has
/// no class where the test fails, though its declaration names one.
#[test]
fn the_false_branch_of_a_test_of_every_declared_class_leaves_the_class_unknown() {
    let p = Project::new("isinstance_false_branch");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/services.py", FALSE_BRANCH_SERVICES)
        .write("pkg/false_branch.py", FALSE_BRANCH);
    let mut found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["path"] == "pkg/false_branch.py" && d["rule_code"] == "EFF101")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let callee = ["Svc", "Other", "Guarded"]
                .into_iter()
                .find(|c| message.contains(&format!("`pkg.services.{c}.fetch`")));
            (d["line"].as_u64().unwrap(), callee)
        })
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            (52, Some("Other")),
            (58, Some("Svc")),
            (64, Some("Svc")),
            (69, Some("Svc")),
            (75, Some("Other")),
            (81, None),
            (95, Some("Guarded")),
        ]
    );
}

/// A failed test rules out the declared class under every alias. The second
/// step of a dotted getter must not recover the property from that declaration.
#[test]
fn a_dotted_getter_respects_an_excluded_receiver_class() {
    let p = Project::new("getter_excluded_receiver");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write(
            "pkg/status.py",
            r#"from operator import attrgetter
import time

class Service:
    @property
    def status(self):
        time.sleep(1)
        return "ready"

class Client:
    service: Service

status = attrgetter("service.status")

async def known(client: Client):
    alias = client
    if isinstance(client, Client):
        return status(alias)

async def fallback(client: Client):
    alias = client
    if isinstance(client, Client):
        return
    return status(alias)
"#,
        );
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(found, ["known"]);
}

const SUBCLASS_SERVICES: &str = r#"import time

import requests


class Base:
    def fetch(self) -> None:
        pass


class Sub(Base):
    def fetch(self) -> None:
        requests.get("https://example.com")


class SubSub(Sub):
    def fetch(self) -> None:
        requests.get("https://example.com")


class Sibling(Base):
    def fetch(self) -> None:
        time.sleep(1)


class Both(Sibling, Sub):
    def fetch(self) -> None:
        requests.get("https://example.com")


class Unrelated:
    def fetch(self) -> None:
        pass


class Meta(type):
    def __instancecheck__(cls, instance: object) -> bool:
        return type(instance) is cls


class Plain:
    def fetch(self) -> None:
        pass


class Guarded(Plain, metaclass=Meta):
    def fetch(self) -> None:
        requests.get("https://example.com")
"#;

const SUBCLASS_TESTED: &str = r#"from pkg.services import Base, Guarded, Plain, Sibling, Sub, Unrelated


async def excluded(b: Base) -> None:
    if isinstance(b, Sub):
        return
    b.fetch()


async def negated(b: Base) -> None:
    if not isinstance(b, Sub):
        b.fetch()


async def every_override_tested(b: Base) -> None:
    if isinstance(b, (Sub, Sibling)):
        return
    b.fetch()


async def true_branch(b: Base) -> None:
    if isinstance(b, Sub):
        b.fetch()


async def joined(b: Base) -> None:
    if not isinstance(b, Sub):
        print("not a Sub")
    b.fetch()


async def excluded_on_both_paths(b: Base, flag: bool) -> None:
    if isinstance(b, Sub):
        return
    if flag:
        print("flagged")
    b.fetch()


async def stored_after(b: Base, other: Base) -> None:
    if isinstance(b, Sub):
        return
    b = other
    b.fetch()


async def exact_instance() -> None:
    b = Base()
    if isinstance(b, Sub):
        return
    b.fetch()


async def custom_instancecheck(p: Plain) -> None:
    if isinstance(p, Guarded):
        return
    p.fetch()


async def union_member(b: Base | Unrelated) -> None:
    if isinstance(b, Sub):
        return
    b.fetch()


class Holder:
    def __init__(self, svc: Base) -> None:
        self.svc = svc

    async def attribute(self) -> None:
        if isinstance(self.svc, Sub):
            return
        self.svc.fetch()
"#;

/// The false branch of a test of a subclass of the declared class rules out that subclass and
/// every class deriving from it (`SubSub`, and `Both` through its second base): a call through
/// the value runs none of their overrides, and a sibling's override still runs. Where a path
/// that does not rule the subclass out joins, its override is back, and so after a store. A
/// metaclass's `__instancecheck__` may reject a subclass, so a failed test of a class with one
/// rules nothing out. A union keeps its members' overrides.
#[test]
fn the_false_branch_of_a_test_of_a_subclass_rules_out_its_overrides() {
    let p = Project::new("isinstance_subclass_false_branch");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/services.py", SUBCLASS_SERVICES)
        .write("pkg/tested.py", SUBCLASS_TESTED);
    let mut found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["path"] == "pkg/tested.py" && d["rule_code"] == "EFF101")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let calls: Vec<_> = ["requests.get", "time.sleep"]
                .into_iter()
                .filter(|c| message.contains(&format!("`{c}`")))
                .collect();
            (d["line"].as_u64().unwrap(), calls)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    assert_eq!(
        found,
        [
            (7, vec!["time.sleep"]),
            (12, vec!["time.sleep"]),
            (23, vec!["requests.get"]),
            (29, vec!["requests.get"]),
            (29, vec!["time.sleep"]),
            (37, vec!["time.sleep"]),
            (44, vec!["requests.get"]),
            (44, vec!["time.sleep"]),
            (57, vec!["requests.get"]),
            (63, vec!["requests.get"]),
            (63, vec!["time.sleep"]),
            (73, vec!["time.sleep"]),
        ]
    );
}

// `Storage` declares no `get_stats`: of the classes implementing `StatsProvider`, only
// `MemoryStorage` derives from it, as `Job` is the one implementing `Runner`. `Buffered` is the
// one class deriving from both `Storage` and `Flushing`.
const INTERSECTION_STORES: &str = r#"import time
from typing import Protocol, runtime_checkable

import requests


@runtime_checkable
class StatsProvider(Protocol):
    def get_stats(self) -> dict: ...


class Storage:
    def get(self, key: str) -> bytes:
        return b""


class MemoryStorage(Storage):
    def get_stats(self) -> dict:
        requests.get("https://example.com")
        return {}


class Sessions:
    def get_stats(self) -> dict:
        time.sleep(1)
        return {}


class Pool:
    def get_stats(self) -> dict:
        requests.get("https://example.com")
        return {}


class Plain:
    pass


class Flushing:
    def flush(self) -> None:
        time.sleep(1)


class Logger(Flushing):
    def flush(self) -> None:
        time.sleep(1)


class Buffered(Storage, Flushing):
    def flush(self) -> None:
        requests.get("https://example.com")


@runtime_checkable
class Runner(Protocol):
    def __call__(self) -> None: ...


class Job(Storage):
    def __call__(self) -> None:
        requests.get("https://example.com")


class Task:
    def __call__(self) -> None:
        time.sleep(1)
"#;

const INTERSECTION_TESTED: &str = r#"from pkg.stores import (
    Flushing,
    MemoryStorage,
    Plain,
    Pool,
    Runner,
    Sessions,
    StatsProvider,
    Storage,
)


async def protocol(s: Storage) -> None:
    if isinstance(s, StatsProvider):
        s.get_stats()


async def implementing_class(m: MemoryStorage) -> None:
    if isinstance(m, StatsProvider):
        m.get_stats()


async def no_implementation(p: Plain) -> None:
    if isinstance(p, StatsProvider):
        p.get_stats()


async def unrelated_class(s: Storage) -> None:
    if isinstance(s, Sessions):
        s.get_stats()


async def class_both_derive_from(s: Storage) -> None:
    if isinstance(s, Flushing):
        s.flush()


async def subclass(s: Storage) -> None:
    if isinstance(s, MemoryStorage):
        s.get_stats()


async def subclass_or_protocol(s: Storage) -> None:
    if isinstance(s, (MemoryStorage, StatsProvider)):
        s.get_stats()


async def union_declared(s: Storage | Pool) -> None:
    if isinstance(s, StatsProvider):
        s.get_stats()


async def optional_declared(s: Storage | None) -> None:
    if isinstance(s, StatsProvider):
        s.get_stats()


async def class_pattern(s: Storage) -> None:
    match s:
        case StatsProvider():
            s.get_stats()


async def undeclared(s) -> None:
    if isinstance(s, StatsProvider):
        s.get_stats()


async def outside_declared(e: ValueError) -> None:
    if isinstance(e, MemoryStorage):
        e.get_stats()


async def ruled_out_first(s: Storage) -> None:
    if isinstance(s, MemoryStorage):
        return
    if isinstance(s, StatsProvider):
        s.get_stats()


async def called(s: Storage) -> None:
    if isinstance(s, Runner):
        s()


class Cache:
    def __init__(self, storage: Storage) -> None:
        self.storage = storage

    async def attribute(self) -> None:
        if isinstance(self.storage, StatsProvider):
            self.storage.get_stats()
"#;

#[test]
fn the_true_branch_of_a_test_of_a_class_that_is_no_subclass_keeps_the_declared_class() {
    let p = Project::new("isinstance_intersection");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/stores.py", INTERSECTION_STORES)
        .write("pkg/tested.py", INTERSECTION_TESTED);
    let mut found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["path"] == "pkg/tested.py" && d["rule_code"] == "EFF101")
        .flat_map(|d| {
            let message = d["message"].as_str().unwrap().to_owned();
            let at = (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            );
            ["requests.get", "time.sleep"]
                .into_iter()
                .filter(move |c| message.contains(&format!("`{c}`")))
                .map(move |c| (at.0, c, at.1.clone()))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    let expected: Vec<_> = [
        (15, "requests.get", "heuristic"),
        (20, "requests.get", "exact"),
        (30, "time.sleep", "exact"),
        (35, "requests.get", "exact"),
        (40, "requests.get", "exact"),
        (45, "requests.get", "heuristic"),
        // `Storage | Pool` passing the test is a `MemoryStorage` or a `Pool`, never a `Sessions`.
        (50, "requests.get", "heuristic"),
        (55, "requests.get", "heuristic"),
        (61, "requests.get", "heuristic"),
        (66, "requests.get", "heuristic"),
        (66, "time.sleep", "heuristic"),
        (71, "requests.get", "exact"),
        (83, "requests.get", "heuristic"),
        (92, "requests.get", "heuristic"),
    ]
    .into_iter()
    .map(|(line, call, certainty)| (line, call, certainty.to_owned()))
    .collect();
    assert_eq!(found, expected);
}

// Four classes derive from both `Storage` and `Flushing`, more than one type holds: the test
// narrows to `Flushing` itself, whose `flush` the four inherit.
const MANY_BOTH: &str = r#"import time


class Storage:
    def get(self, key: str) -> bytes:
        return b""


class Flushing:
    def flush(self) -> None:
        time.sleep(1)


class Both1(Storage, Flushing):
    pass


class Both2(Storage, Flushing):
    pass


class Both3(Storage, Flushing):
    pass


class Both4(Storage, Flushing):
    pass


async def flush(s: Storage) -> None:
    if isinstance(s, Flushing):
        s.flush()
"#;

#[test]
fn a_test_met_by_more_classes_than_one_type_holds_narrows_to_the_tested_class() {
    let p = Project::new("isinstance_intersection_many");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/stores.py", MANY_BOTH);
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(found, [(32, "exact".to_owned())]);
}

const MANY_BOTH_IN_A_CHAIN: &str = r#"import time


class Storage:
    pass


class Local(Storage):
    pass


class Cached(Local):
    pass


class Fast(Cached):
    pass


class Flushing:
    def flush(self) -> None:
        pass


class Both1(Fast, Flushing):
    pass


class Both2(Fast, Flushing):
    pass


class Both3(Fast, Flushing):
    pass


class Both4(Fast, Flushing):
    pass


class Both5(Fast, Flushing):
    def flush(self) -> None:
        time.sleep(1)


async def flush(s: Storage | Local | Cached | Fast) -> None:
    if isinstance(s, Flushing):
        s.flush()


async def flush_passing(s: Both5 | Storage) -> None:
    if isinstance(s, Flushing):
        s.flush()
"#;

// Each member of `Storage | Local | Cached | Fast` meets `Flushing` in the same five classes: a
// union holds four, so the test narrows to `Flushing` whole and the call reaches `Both5`. Of
// `Both5 | Storage`, `Both5` passes the test and `Storage` meets it in more classes than a union
// holds: the value stays `Both5 | Storage`, since a `Both1` passes too.
#[test]
fn a_test_met_by_more_classes_than_a_declared_union_holds_narrows_to_the_tested_class() {
    let p = Project::new("isinstance_intersection_chain");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/stores.py", MANY_BOTH_IN_A_CHAIN);
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(48, "heuristic".to_owned()), (53, "heuristic".to_owned())]
    );
}

const PAST_THE_LIMIT: &str = r#"import time
from typing import TypeGuard, TypeIs


class Slow:
    def fetch(self):
        time.sleep(1)


class Fast:
    def fetch(self):
        return 1


class F1(Fast): ...


class F2(Fast): ...


class F3(Fast): ...


class S1(Slow): ...


class S2(Slow): ...


class S3(Slow): ...


class S4(Slow): ...


def guard(x) -> TypeGuard[Slow | F1 | F2 | F3]:
    return isinstance(x, (Slow, F1, F2, F3))


def is_one(x) -> TypeIs[Slow | F1 | F2 | F3]:
    return isinstance(x, (Slow, F1, F2, F3))


async def three(x: Slow | Fast):
    if isinstance(x, (Slow, F1, F2)):
        x.fetch()


async def four(x: Slow | Fast):
    if isinstance(x, (Slow, F1, F2, F3)):
        x.fetch()


async def early_return(x: Slow | Fast):
    if not isinstance(x, (Slow, F1, F2, F3)):
        return
    x.fetch()


async def type_guard(x: Slow | Fast):
    if guard(x):
        x.fetch()


async def type_is(x: Slow | Fast):
    if is_one(x):
        x.fetch()


async def class_pattern(x: Slow | Fast):
    match x:
        case Slow() | F1() | F2() | F3():
            x.fetch()


async def walrus(rows: dict[str, Slow | Fast]):
    if isinstance(x := rows["a"], (Slow, F1, F2, F3)):
        x.fetch()


async def tested_again(x: Slow | Fast):
    if isinstance(x, (Slow, F1, F2, F3)) and isinstance(x, (Slow, F1)):
        x.fetch()


async def decided_after(x: Slow | Fast):
    if isinstance(x, (Slow, F1, F2, F3)) and isinstance(x, Slow):
        x.fetch()


async def subclasses(x: Slow):
    if isinstance(x, (S1, S2, S3, S4)):
        x.fetch()


async def optional(x: Slow | None):
    if isinstance(x, (Slow, F1, F2, F3)):
        x.fetch()


async def left_by_false(x: Slow | Fast):
    if not isinstance(x, (Fast, F1, F2, F3)):
        x.fetch()
"#;

// `Slow` waits and the subclasses of `Fast` do not. Where a test lets both through, an `F1` runs
// `Fast.fetch`, however many classes the test names. Only a `Slow` reaches the last four calls.
#[test]
fn a_test_of_more_classes_than_one_type_holds_leaves_out_none_that_passes() {
    let p = Project::new("isinstance_past_the_limit");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/tested.py", PAST_THE_LIMIT);
    let found: Vec<_> = diagnostics(&p, "py313")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (text("qualname"), text("certainty"))
        })
        .collect();
    let expected = [
        ("three", "heuristic"),
        ("four", "heuristic"),
        ("early_return", "heuristic"),
        ("type_guard", "heuristic"),
        ("type_is", "heuristic"),
        ("class_pattern", "heuristic"),
        ("walrus", "heuristic"),
        ("tested_again", "heuristic"),
        ("decided_after", "exact"),
        ("subclasses", "exact"),
        ("optional", "exact"),
        ("left_by_false", "exact"),
    ]
    .map(|(function, certainty)| (function.to_owned(), certainty.to_owned()));
    assert_eq!(found, expected);
}

const MANY_BOTH_THROUGH_A_PROTOCOL: &str = r#"import time
from typing import Protocol, runtime_checkable


class Storage:
    pass


@runtime_checkable
class Flusher(Protocol):
    def flush(self) -> None: ...


class Provider:
    def flush(self) -> None:
        time.sleep(1)


class Both1(Storage, Provider):
    pass


class Both2(Storage, Provider):
    pass


class Both3(Storage, Provider):
    pass


class Both4(Storage, Provider):
    pass


async def flush(s: Storage) -> None:
    if isinstance(s, Flusher):
        s.flush()
"#;

// Four classes derive from `Storage` and from `Provider`, which implements `Flusher`: more than
// a part of the declared type holds, so the protocol counts whole and the call reaches
// `Provider.flush`.
#[test]
fn a_protocol_test_met_by_more_classes_than_one_type_holds_counts_the_protocol_whole() {
    let p = Project::new("isinstance_intersection_protocol_many");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/stores.py", MANY_BOTH_THROUGH_A_PROTOCOL);
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(found, [(37, "heuristic".to_owned())]);
}

// `Timed` implements `StatsProvider` without naming it, below `Local`, and `Remote` implements
// it whole: the true branch is `StatsProvider`, whose implementers a call reaches, not a union
// holding the protocol. `Named` names the protocol, and a `Local` passing the test is a `Timed`:
// the true branch is `Named` or the protocol restricted to `Timed`, so the call goes through the
// protocol and its report is heuristic.
const PROTOCOL_IN_UNION: &str = r#"import time
from typing import Protocol, runtime_checkable


@runtime_checkable
class StatsProvider(Protocol):
    def get_stats(self) -> dict: ...


class Local:
    pass


class Timed(Local):
    def get_stats(self) -> dict:
        time.sleep(1)
        return {}


class Remote:
    def get_stats(self) -> dict:
        return {}


class Named(StatsProvider):
    def get_stats(self) -> dict:
        time.sleep(1)
        return {}


async def stats(v: Local | Remote) -> None:
    if isinstance(v, StatsProvider):
        v.get_stats()


async def named(v: Named | Local) -> None:
    if isinstance(v, StatsProvider):
        v.get_stats()
"#;

#[test]
fn a_protocol_test_of_a_union_reaches_the_implementers_below_each_member() {
    let p = Project::new("isinstance_protocol_in_union");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/m.py", PROTOCOL_IN_UNION);
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(33, "heuristic".to_owned()), (38, "heuristic".to_owned())]
    );
}

// A protocol member of a union reaches the classes implementing it, as the protocol alone does:
// the members of `Counter | Labeled` reach `Tally` and `Tag`, and `Timed`, which implements
// neither, stays out. `Clock` implements neither, and a union of it and a protocol reaches it. A failed test of `Named`, which names the protocol, rules it out of the
// protocol member as of the protocol alone. A test of a protocol and a class together narrows to
// a union of both.
const UNION_HOLDING_PROTOCOL: &str = r#"import time
from typing import Protocol, runtime_checkable

import requests


@runtime_checkable
class StatsProvider(Protocol):
    def get_stats(self) -> dict: ...


class Counter(Protocol):
    def count(self) -> int: ...

    def reset(self) -> None: ...


class Labeled(Protocol):
    def count(self) -> int: ...

    def label(self) -> str: ...


class Timed:
    def get_stats(self) -> dict:
        time.sleep(1)
        return {}


class Other:
    def get_stats(self) -> dict:
        return {}


class Named(StatsProvider):
    def get_stats(self) -> dict:
        requests.get("https://example.com")
        return {}


class Tally:
    def count(self) -> int:
        time.sleep(1)
        return 0

    def reset(self) -> None:
        pass


class Tag:
    def count(self) -> int:
        requests.get("https://example.com")
        return 0

    def label(self) -> str:
        return ""


async def alone(v: StatsProvider) -> None:
    v.get_stats()


async def with_other(v: StatsProvider | Other) -> None:
    v.get_stats()


async def two_protocols(v: Counter | Labeled) -> None:
    v.count()


async def ruled_out_alone(v: StatsProvider) -> None:
    if isinstance(v, Named):
        return
    v.get_stats()


async def ruled_out(v: StatsProvider | Other) -> None:
    if isinstance(v, Named):
        return
    v.get_stats()


async def tested(v) -> None:
    if isinstance(v, (StatsProvider, Other)):
        v.get_stats()


class Clock:
    def count(self) -> int:
        requests.get("https://example.com")
        return 0


async def protocol_or_class(v: Counter | Clock) -> None:
    v.count()
"#;

#[test]
fn a_call_on_a_union_holding_a_protocol_reaches_its_implementers() {
    let p = Project::new("union_holding_protocol");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/m.py", UNION_HOLDING_PROTOCOL);
    let mut found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .flat_map(|d| {
            let message = d["message"].as_str().unwrap().to_owned();
            let at = (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            );
            ["requests.get", "time.sleep"]
                .into_iter()
                .filter(move |c| message.contains(&format!("`{c}`")))
                .map(move |c| (at.0, c, at.1.clone()))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    let expected: Vec<_> = [
        (60, "requests.get"),
        (60, "time.sleep"),
        (64, "requests.get"),
        (64, "time.sleep"),
        (68, "requests.get"),
        (68, "time.sleep"),
        (74, "time.sleep"),
        (80, "time.sleep"),
        (85, "requests.get"),
        (85, "time.sleep"),
        (95, "requests.get"),
        (95, "time.sleep"),
    ]
    .into_iter()
    .map(|(line, call)| (line, call, "heuristic".to_owned()))
    .collect();
    assert_eq!(found, expected);
}

// `Both` takes `flush` from `Provider`, and `Child` below it from `Mixin`, which comes first in
// its bases: a `Storage` passing the test may be a `Child`, so the call reaches `Mixin.flush`.
// Once the value is no `Child`, no class it may be derives from `Mixin`.
const MIXIN_BELOW_THE_FIRST_IMPLEMENTER: &str = r#"import time
from typing import Protocol, runtime_checkable


@runtime_checkable
class Flusher(Protocol):
    def flush(self) -> None: ...


class Storage:
    pass


class Provider:
    def flush(self) -> None:
        return None


class Mixin:
    def flush(self) -> None:
        time.sleep(1)


class Both(Storage, Provider):
    pass


class Child(Mixin, Both):
    pass


async def flush(s: Storage) -> None:
    if isinstance(s, Flusher):
        s.flush()


async def flush_unless_child(s: Storage) -> None:
    if isinstance(s, Child):
        return
    if isinstance(s, Flusher):
        s.flush()
"#;

#[test]
fn a_protocol_test_keeps_the_implementers_a_subclass_derives_from_below_the_first() {
    let p = Project::new("isinstance_protocol_mixin_below");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/m.py", MIXIN_BELOW_THE_FIRST_IMPLEMENTER);
    let found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(found, [(34, "heuristic".to_owned())]);
}

const SELF_ATTRIBUTES: &str = r#"import asyncio

from pkg.services import Guarded, Other, Svc


def make() -> Svc:
    return Svc()


class Holder:
    svc: Svc
    guarded: Guarded
    either: Svc | Other

    def __init__(self, svc: Svc, guarded: Guarded, either: Svc | Other) -> None:
        self.svc = svc
        self.guarded = guarded
        self.either = either

    def reset(self) -> None:
        self.svc = make()

    async def false_branch(self) -> None:
        if isinstance(self.svc, Svc):
            return
        self.svc.fetch()

    async def negated(self) -> None:
        if not isinstance(self.svc, Svc):
            self.svc.fetch()

    async def true_branch(self) -> None:
        if isinstance(self.svc, Svc):
            self.svc.fetch()

    async def stored_between(self) -> None:
        if isinstance(self.svc, Svc):
            return
        self.svc = make()
        self.svc.fetch()

    async def call_between(self) -> None:
        if isinstance(self.svc, Svc):
            return
        self.reset()
        self.svc.fetch()

    async def awaited_between(self) -> None:
        if isinstance(self.svc, Svc):
            return
        await asyncio.sleep(0)
        self.svc.fetch()

    async def custom_instancecheck(self) -> None:
        if isinstance(self.guarded, Guarded):
            return
        self.guarded.fetch()

    async def one_member_left(self) -> None:
        if isinstance(self.either, Svc):
            return
        self.either.fetch()

    async def none_tested(self) -> None:
        if self.svc is None or isinstance(self.svc, Svc):
            return
        self.svc.fetch()


class Lazy:
    def __init__(self, svc: Svc) -> None:
        self._svc = svc

    @property
    def svc(self) -> Svc:
        return self._svc

    async def property_read(self) -> None:
        if isinstance(self.svc, Svc):
            return
        self.svc.fetch()


class Mixed:
    svc: Svc

    def __init__(self, svc: Svc) -> None:
        self.svc = svc

    @property
    def label(self) -> str:
        return "x"

    async def property_between(self) -> None:
        if isinstance(self.svc, Svc):
            return
        self.label
        self.svc.fetch()

    async def in_a_loop(self) -> None:
        for _ in range(3):
            if isinstance(self.svc, Svc):
                return
            self.svc.fetch()

    async def in_a_handler(self) -> None:
        try:
            if isinstance(self.svc, Svc):
                return
            self.svc.fetch()
        except ValueError:
            self.svc.fetch()
"#;

/// A test of a plain attribute of `self` narrows the next load of it, on both branches, as a
/// test of a local name does: the false branch of a test of every declared class leaves it of
/// unknown class (also past an `is None` test of it), and a test leaving a member of a union
/// keeps that member. Only up to what
/// may change the attribute: a store, a call (which may store it), an `await`, a read of a
/// property (which may run code), and an exception handler's entry. A loop body narrows within
/// one iteration. A property may give a new value on each read, so a test of it narrows nothing,
/// and a failed test of a class with a custom `__instancecheck__` rules nothing out.
#[test]
fn a_test_of_an_attribute_of_self_narrows_the_next_load_until_it_may_change() {
    let p = Project::new("isinstance_self_attributes");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/services.py", FALSE_BRANCH_SERVICES)
        .write("pkg/holders.py", SELF_ATTRIBUTES);
    let mut found: Vec<_> = diagnostics(&p, "py312")
        .into_iter()
        .filter(|d| d["path"] == "pkg/holders.py" && d["rule_code"] == "EFF101")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let callees: Vec<_> = ["Svc", "Other", "Guarded"]
                .into_iter()
                .filter(|c| message.contains(&format!("`pkg.services.{c}.fetch`")))
                .collect();
            (d["line"].as_u64().unwrap(), callees)
        })
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            (34, vec!["Svc"]),
            (40, vec!["Svc"]),
            (46, vec!["Svc"]),
            (52, vec!["Svc"]),
            (57, vec!["Guarded"]),
            (62, vec!["Other"]),
            (81, vec!["Svc"]),
            (98, vec!["Svc"]),
            (112, vec!["Svc"]),
        ]
    );
}

const OWN_CLASS_MODELS: &str = r#"class A:
    _keys = 1


class B:
    _keys = 2
"#;

const OWN_CLASS_USE: &str = r#"from __future__ import annotations

from pkg.models import A, B


def declared_copy(x):  # noqa: ANN001
    a: A = x
    if isinstance(x, (A, B)):
        return a._keys
    return None


def untyped_copy(x):  # noqa: ANN001
    a = x
    if isinstance(x, (A, B)):
        return a._keys
    return None
"#;

/// A copy of a narrowed value that declares a narrower class keeps it in the ownership summary,
/// as in inference; an untyped copy gets the narrowed classes. A contract on `B._keys` alone
/// reports only the untyped copy.
#[test]
fn a_copy_declaring_a_narrower_class_keeps_it_in_the_summaries() {
    let p = Project::new("isinstance_own_class");
    p.write("pyproject.toml", PYPROJECT)
        .write(
            "heki.toml",
            r#"[lint]
select = ["MUT203"]

[[read-owners]]
name = "b-private-read"
targets = ["pkg.models.B._[!_]*"]
forbidden-readers = ["pkg.use"]
own-receiver = "allow"
unresolved = "report"
attribution = "lexical"
"#,
        )
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", OWN_CLASS_MODELS)
        .write("pkg/use.py", OWN_CLASS_USE);
    let found: Vec<_> = reports(&p, "py312")
        .into_iter()
        .filter(|(at, _, _)| at.starts_with("pkg/use.py"))
        .collect();
    assert_eq!(found, [r("pkg/use.py:16", "MUT203", "untyped_copy")]);
}

const PREDICATE_SERVICES: &str = r#"import time
from typing import Generic, TypeVar

from typing_extensions import TypeAlias

T = TypeVar("T")


class Box(Generic[T]):
    def fetch(self) -> None:
        return None


IntBox: TypeAlias = Box[int]


class Svc:
    def fetch(self) -> None:
        time.sleep(1)


class Fake:
    def fetch(self) -> None:
        return None
"#;

const PREDICATES: &str = r#"from typing import Literal, Optional, TypeGuard, Union

from typing_extensions import TypeIs

from pkg.services import Box, IntBox, Svc


def is_svc(c: object) -> TypeIs[Svc]:
    return isinstance(c, Svc)


def is_svc_guard(c: object) -> TypeGuard[Svc]:
    return isinstance(c, Svc)


def is_svc_by_keyword(*, c: object) -> TypeIs[Svc]:
    return isinstance(c, Svc)


def is_none(c: object) -> TypeIs[None]:
    return c is None


def is_svc_class(c: object) -> TypeIs[type[Svc]]:
    return c is Svc


def is_int_box(c: object) -> TypeIs[Box[int]]:
    return isinstance(c, Box)


def is_aliased_box(c: object) -> TypeIs[IntBox]:
    return isinstance(c, Box)


def is_svc_or_none(c: object) -> TypeIs[Svc | None]:
    return c is None or isinstance(c, Svc)


def is_optional_svc(c: object) -> TypeIs[Optional[Svc]]:
    return c is None or isinstance(c, Svc)


def is_union_svc(c: object) -> TypeIs[Union[Svc, None]]:
    return c is None or isinstance(c, Svc)


def is_svc_or_false(c: object) -> TypeGuard[Svc | Literal[False] | None]:
    return isinstance(c, Svc) or c is None
"#;

const PREDICATE_USE: &str = r#"from __future__ import annotations

from typing import Any

from typing_extensions import TypeIs

from pkg import predicates
from pkg.predicates import (
    is_aliased_box,
    is_int_box,
    is_none,
    is_optional_svc,
    is_svc,
    is_svc_by_keyword,
    is_svc_class,
    is_svc_guard,
    is_svc_or_false,
    is_svc_or_none,
    is_union_svc,
)
from pkg.services import Box, Fake, Svc


async def typeis_true(c: Svc | Fake) -> None:
    if is_svc(c):
        c.fetch()


async def typeis_false(c: Svc | Fake) -> None:
    if is_svc(c):
        return
    c.fetch()


async def typeis_negated(c: Svc | Fake) -> None:
    if not is_svc(c):
        c.fetch()


async def typeguard_true(c: Svc | Fake) -> None:
    if is_svc_guard(c):
        c.fetch()


async def typeguard_false(c: Svc | Fake) -> None:
    if is_svc_guard(c):
        return
    c.fetch()


async def module_member(c: Svc | Fake) -> None:
    if predicates.is_svc(c):
        return
    c.fetch()


async def keyword_argument(c: Svc | Fake) -> None:
    if is_svc_by_keyword(c=c):
        return
    c.fetch()


async def none_true(c: Svc) -> None:
    if is_none(c):
        c.fetch()


async def class_object(c: Svc | Fake) -> None:
    if is_svc_class(c):
        return
    c.fetch()


async def parameterized_true(c: Box[Any] | Svc) -> None:
    if is_int_box(c):
        c.fetch()


async def parameterized_false(c: Box[Any] | Svc) -> None:
    if is_int_box(c):
        return
    c.fetch()


async def aliased_false(c: Box[Any] | Svc) -> None:
    if is_aliased_box(c):
        return
    c.fetch()


async def svc_or_none_false(c: Svc | Fake | None) -> None:
    if is_svc_or_none(c):
        return
    c.fetch()


async def optional_false(c: Svc | Fake | None) -> None:
    if is_optional_svc(c):
        return
    c.fetch()


async def union_false(c: Svc | Fake | None) -> None:
    if is_union_svc(c):
        return
    c.fetch()


async def unresolved_member(c: Svc) -> None:
    if is_svc_or_false(c):
        c.fetch()


async def union_receiver(c: Svc | Fake, k: Checker | Loose) -> None:
    if k.is_svc(c) or isinstance(c, Fake):
        return
    c.fetch()


class Checker:
    def is_svc(self, c: object) -> TypeIs[Svc]:
        return isinstance(c, Svc)

    async def method_false(self, c: Svc | Fake) -> None:
        if self.is_svc(c):
            return
        c.fetch()


class Loose:
    def is_svc(self, c: object) -> TypeIs[Svc]:
        return isinstance(c, Svc)

    async def overridden_false(self, c: Svc | Fake) -> None:
        if self.is_svc(c):
            return
        c.fetch()


class LooseSub(Loose):
    def is_svc(self, c: object) -> bool:
        return True
"#;

/// A call of a function declared `-> TypeIs[C]` narrows its first positional argument as
/// `isinstance(arg, C)` does: to `C` where it is true and away from `C` where it is false, from
/// another module, through a module member and through a method of `self` whose every
/// definition declares it. `TypeGuard[C]` narrows only where it is true. heki reads the
/// declaration as an annotation (an exact report rests on it as on a parameter's annotation)
/// and does not check the body. `TypeIs[None]` narrows to `None`, on which the call raises. An
/// argument passed by keyword, a `T` naming a class object, a receiver of no one class, and a
/// method a subclass overrides with a plain `bool` return narrow nothing. A false `TypeIs` of a
/// union of classes and `None` rules them out. A false `TypeIs` of a
/// class with type arguments (`Box[int]`, also through an alias of another module) rules
/// nothing out, as a `Box[str]` stays, though a true one narrows to `Box`. A `T` with a member
/// heki cannot resolve (`Svc | Literal[False] | None`) narrows nothing, not even to `None`.
#[test]
fn a_typeis_or_typeguard_call_narrows_its_first_argument() {
    let p = Project::new("typeis_narrowing");
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/services.py", PREDICATE_SERVICES)
        .write("pkg/predicates.py", PREDICATES)
        .write("pkg/use.py", PREDICATE_USE);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "pkg"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let all: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<_> = all
        .iter()
        .filter(|d| d["path"] == "pkg/use.py" && d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort_unstable();
    let expected: Vec<(String, String)> = [
        ("Loose.overridden_false", "heuristic"),
        ("aliased_false", "heuristic"),
        ("class_object", "heuristic"),
        ("keyword_argument", "heuristic"),
        ("parameterized_false", "heuristic"),
        ("typeguard_false", "heuristic"),
        ("typeguard_true", "exact"),
        ("typeis_true", "exact"),
        ("union_receiver", "exact"),
        ("unresolved_member", "exact"),
    ]
    .into_iter()
    .map(|(q, c)| (q.to_owned(), c.to_owned()))
    .collect();
    assert_eq!(found, expected);
}

const PREDICATE_GRAPH: &str = r#"from __future__ import annotations

from typing import Union

from typing_extensions import TypeIs


class Node:
    def __init__(self) -> None:
        self.parent: Union[Node, Holder, None] = None

    def swap(self, new: Node) -> None:
        parent = self.parent
        if is_holder(parent):
            parent.node = new

    def swap_unless(self, new: Node) -> None:
        parent = self.parent
        if not is_holder(parent):
            parent.node = new


class Holder:
    def __init__(self, node: Node) -> None:
        self.node = node


def is_holder(obj: object) -> TypeIs[Holder]:
    return isinstance(getattr(obj, "node", None), Node)
"#;

/// A write-owners table judges a write under a `TypeIs` call on the narrowed class: the write
/// where the predicate holds is one of `Holder.node`, which its contract allows, and the one
/// where it does not is of `Node.node`, which another contract guards.
#[test]
fn a_typeis_call_narrows_the_receiver_of_a_write() {
    let p = Project::new("typeis_write_owners");
    p.write("pyproject.toml", PYPROJECT)
        .write(
            "heki.toml",
            r#"[lint]
select = ["MUT201"]

[[write-owners]]
name = "rows"
targets = ["Node.parent", "Holder.node"]
allowed-writers = ["pkg.graph"]
unresolved = "ignore"
fail = true

[[write-owners]]
name = "nodes"
targets = ["Node.node"]
unresolved = "ignore"
fail = true
"#,
        )
        .write("pkg/__init__.py", "")
        .write("pkg/graph.py", PREDICATE_GRAPH);
    let found: Vec<_> = diagnostics(&p, "py312")
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["message"]
                    .as_str()
                    .unwrap()
                    .contains("writes `Node.node`"),
            )
        })
        .collect();
    assert_eq!(found, [(20, "Node.swap_unless".to_owned(), true)]);
}
