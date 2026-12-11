//! `references = "calls"` on `call-owners` and on the `calls` token of effect boundaries, end to
//! end through the real binary: a reference handing a target on to be called later (passed, stored,
//! returned, yielded, held by a display; raising a class constructs it, a call) counts as a call of
//! it, while a use that only names a class (`isinstance`, `except`, a base class, `cast`, a typing
//! subscript, an annotation, a comparison) does not. Without the key only calls are reported. With
//! `references = "calls-and-bases"`, a class statement naming a class target among its bases counts
//! too.

mod common;

use common::Project;
use serde_json::Value;

const CORE: &str = r#"class Rule:
    def check(self) -> bool:
        return True


class Error(Exception):
    pass


def decide() -> int:
    return 1


def register(callback: object) -> None:
    pass
"#;

// A module alias of the function (`run` is `pkg.core.decide` wherever it is used).
const HELPERS: &str = "from pkg import core\n\nrun = core.decide\n";

const SITE: &str = r#"import functools
import itertools
from contextlib import suppress
from dataclasses import dataclass, field
from typing import Optional, TypeVar, cast

from pkg import core
from pkg.core import Error, Rule, decide, register
from pkg.core import decide as chosen
from pkg.helpers import run

T = TypeVar("T", bound=Rule)
Maybe = Optional[Rule]
HANDLERS = {"a": decide}
ALIAS = decide


@dataclass
class Holder:
    rule: Rule = field(default_factory=Rule)


class Sub(Rule):
    pass


def as_key(values: list[int]) -> list[int]:
    return sorted(values, key=decide)


def as_value() -> object:
    return decide


def in_display() -> list[object]:
    return [decide]


def as_partial() -> object:
    return functools.partial(decide)


def as_starmap(pairs: list[tuple[int, int]]) -> object:
    return itertools.starmap(decide, pairs)


def through_aliases() -> tuple[object, object, object]:
    return chosen, run, core.decide


def stored(obj: object) -> None:
    obj.callback = decide
    register(decide)


def yielded() -> object:
    yield decide


def raised() -> None:
    raise Error


def per_item_class(values: list[int]) -> object:
    return list(map(Rule, values))


def _make() -> object:
    return Rule


def build() -> object:
    return _make()


def method_refs(rule: Rule) -> tuple[object, object]:
    return rule.check, Rule.check


def names_only(x: object, kind: type, f: object) -> bool:
    try:
        cast(Rule, x)
    except (Error, OSError):
        pass
    with suppress(Error):
        print(decide)
    decide
    return isinstance(x, Rule) or isinstance(x, (Rule, Error)) or issubclass(kind, Rule) or f is decide


def annotated(rule: Rule) -> Rule:
    local: Optional[Rule] = rule
    return local


def called() -> int:
    return decide()


def not_targets(values: list[int]) -> object:
    register(T)
    register(len)
    return values.copy


def partial_key(values: list[int]) -> list[int]:
    return sorted(values, key=functools.partial(decide))


LATE = core.decide
LATER = [LATE]

if HANDLERS:
    PICKED = decide
else:
    PICKED = None
CHOSEN = [PICKED]


def unpacked() -> object:
    return {**HANDLERS}


# A class's own initialization hands its own method on, directly or through a private helper:
# allowed, as calling it there is.
class Registered(Rule):
    def __init__(self) -> None:
        register(self.check)


class Delegated(Rule):
    def __init__(self) -> None:
        _register_check(self)


def _register_check(rule: Rule) -> None:
    register(rule.check)


TWICE = [LATE, LATE]


class Shadowing:
    decide = decide
    register(decide)
"#;

fn project(name: &str, references: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.decide\", \"pkg.core.Rule\", \"pkg.core.Error\", \"Rule.check\"]\nallowed-callers = [\"pkg.core.*\"]\n{references}\n[[tool.heki.call-owners]]\nname = \"plain\"\ntargets = [\"decide\"]\nallowed-callers = [\"pkg.core.*\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", CORE)
    .write("pkg/helpers.py", HELPERS)
    .write("pkg/site.py", SITE);
    p
}

/// `(line, column, message)` of every `MUT204` report, sorted.
fn reports(p: &Project) -> Vec<(u64, u64, String)> {
    reports_with(p, &[])
}

/// [`reports`] of a check given the further arguments `args`.
fn reports_with(p: &Project, args: &[&str]) -> Vec<(u64, u64, String)> {
    let (code, stdout, stderr) = p.check(&[&["--output-format", "json"], args].concat());
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn references_handing_a_target_on_count_as_calls_only_with_the_key() {
    let calls_only = [
        (
            28,
            12,
            "`as_key` calls `pkg.core.decide` outside the call owners of `home`",
        ),
        (
            28,
            12,
            "`as_key` calls `decide` outside the call owners of `plain`",
        ),
        (
            44,
            12,
            "`as_starmap` calls `pkg.core.decide` outside the call owners of `home`",
        ),
        (
            44,
            12,
            "`as_starmap` calls `decide` outside the call owners of `plain`",
        ),
        (
            97,
            12,
            "`called` calls `pkg.core.decide` outside the call owners of `home`",
        ),
        (
            97,
            12,
            "`called` calls `decide` outside the call owners of `plain`",
        ),
        // Raising a class constructs it: a call, no reference.
        (
            61,
            11,
            "`raised` constructs `pkg.core.Error` outside the call owners of `home`",
        ),
        // The partial object is the callable `sorted` calls: one call, no reference.
        (
            107,
            12,
            "`partial_key` calls `pkg.core.decide` outside the call owners of `home`",
        ),
        (
            107,
            12,
            "`partial_key` calls `decide` outside the call owners of `plain`",
        ),
    ];
    let mut without: Vec<(u64, u64, String)> = calls_only
        .iter()
        .map(|(l, c, m)| (*l, *c, (*m).to_owned()))
        .collect();
    without.sort();
    assert_eq!(reports(&project("references_ignored", "")), without);
    assert_eq!(
        reports(&project(
            "references_ignored_explicitly",
            "references = \"ignore\"\n"
        )),
        without
    );

    // Only the contract with the key counts references; `plain` still reports only calls.
    let hands = |line: u64, column: u64, func: &str, target: &str| {
        (
            line,
            column,
            format!("`{func}` hands on `{target}` outside the call owners of `home`"),
        )
    };
    let mut with = vec![
        // The names the module binds are read without a load: where they are handed on.
        hands(14, 1, "<module>", "pkg.core.decide"),
        hands(20, 40, "Holder", "pkg.core.Rule"),
        hands(32, 12, "as_value", "pkg.core.decide"),
        hands(36, 13, "in_display", "pkg.core.decide"),
        hands(40, 30, "as_partial", "pkg.core.decide"),
        hands(48, 12, "through_aliases", "pkg.core.decide"),
        hands(48, 20, "through_aliases", "pkg.core.decide"),
        hands(48, 25, "through_aliases", "pkg.core.decide"),
        hands(52, 20, "stored", "pkg.core.decide"),
        hands(53, 14, "stored", "pkg.core.decide"),
        hands(57, 11, "yielded", "pkg.core.decide"),
        hands(65, 21, "per_item_class", "pkg.core.Rule"),
        (
            73,
            12,
            "`build` hands on `pkg.core.Rule` via `pkg.site._make` outside the call owners of `home`"
                .to_owned(),
        ),
        hands(77, 12, "method_refs", "Rule.check"),
        hands(77, 24, "method_refs", "Rule.check"),
        hands(111, 1, "<module>", "pkg.core.decide"),
        hands(117, 1, "<module>", "pkg.core.decide"),
        // One value reached twice (a display holding it twice), and a name a class body reads
        // before binding it.
        hands(140, 1, "<module>", "pkg.core.decide"),
        hands(144, 14, "Shadowing", "pkg.core.decide"),
    ];
    with.extend(without);
    with.sort();
    assert_eq!(
        reports(&project("references_counted", "references = \"calls\"\n")),
        with
    );

    // The bases of the class statements count too: `Rule` is a name an import binds, read
    // without a load of its own, so each is reported at its class statement.
    let subclasses = |line: u64| {
        (
            line,
            1,
            "`<module>` subclasses `pkg.core.Rule` outside the call owners of `home`".to_owned(),
        )
    };
    with.extend([subclasses(23), subclasses(126), subclasses(131)]);
    with.sort();
    assert_eq!(
        reports(&project(
            "references_counted_with_bases",
            "references = \"calls-and-bases\"\n"
        )),
        with
    );

    // Every other use counts too, as a read: the uses that only name a target, a subscript, a
    // receiver of an attribute load, an `except` clause, a test of a display holding one, and a
    // module binding another name to one (`ALIAS = decide`). A name nothing uses and the
    // annotations stay silent.
    let reads = |line: u64, column: u64, func: &str, target: &str| {
        (
            line,
            column,
            format!("`{func}` reads `{target}` outside the call owners of `home`"),
        )
    };
    with.extend([
        // The helpers module binds `run` to `core.decide`: a binding is a read.
        reads(3, 7, "<module>", "pkg.core.decide"),
        reads(12, 5, "<module>", "pkg.core.Rule"),
        reads(13, 9, "<module>", "pkg.core.Rule"),
        reads(15, 1, "<module>", "pkg.core.decide"),
        reads(77, 24, "method_refs", "pkg.core.Rule"),
        reads(82, 14, "names_only", "pkg.core.Rule"),
        reads(83, 13, "names_only", "pkg.core.Error"),
        reads(85, 19, "names_only", "pkg.core.Error"),
        reads(86, 15, "names_only", "pkg.core.decide"),
        reads(88, 26, "names_only", "pkg.core.Rule"),
        reads(88, 50, "names_only", "pkg.core.Rule"),
        reads(88, 56, "names_only", "pkg.core.Error"),
        reads(88, 84, "names_only", "pkg.core.Rule"),
        reads(88, 98, "names_only", "pkg.core.decide"),
        reads(113, 4, "<module>", "pkg.core.decide"),
        reads(114, 5, "<module>", "pkg.core.decide"),
    ]);
    with.sort();
    assert_eq!(
        reports(&project(
            "references_counted_with_reads",
            "references = \"reads\"\n"
        )),
        with
    );
}

/// A `functools.partial` object the function makes and calls, and one it returns uncalled.
const PARTIAL_CALLED: &str = r#"import functools

from pkg.core import decide


def called_where_made() -> int:
    make = functools.partial(decide)
    return make()


def returned() -> object:
    return functools.partial(decide)
"#;

/// Calling a `functools.partial` object calls the callable it holds where the object is called:
/// the `partial(...)` call making an object the function calls hands nothing on, while one
/// making an object the function returns does.
#[test]
fn a_partial_object_called_where_it_is_made_is_no_reference() {
    let p = Project::new("references_partial_called");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.decide\"]\nallowed-callers = [\"pkg.core.*\"]\nreferences = \"calls\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", CORE)
    .write("pkg/site.py", PARTIAL_CALLED);
    assert_eq!(
        reports(&p),
        [
            (
                8,
                12,
                "`called_where_made` calls `pkg.core.decide` outside the call owners of `home`"
                    .to_owned()
            ),
            (
                12,
                30,
                "`returned` hands on `pkg.core.decide` outside the call owners of `home`"
                    .to_owned()
            ),
        ]
    );
}

const BASES: &str = r#"from dataclasses import dataclass

import pkg.core as core
from pkg.core import Rule, Strict


class Plain(Rule):
    pass


@dataclass
class Dotted(core.Rule):
    pass


class Parametrized(Rule[int]):  # type: ignore[misc]
    pass


class FromSubclass(Strict):
    pass


class WithMetaclass(metaclass=Rule):  # type: ignore[misc]
    pass


class Outer:
    class Nested(Rule):
        pass


def factory() -> type:
    class Local(Rule):
        class Inner(core.Rule):
            pass

    return Local


def _private_factory() -> None:
    class Hidden(Rule):
        pass


def calls_the_private_factory() -> None:
    _private_factory()


def tagged() -> type:
    tag = "local"

    class Tagged(Rule):
        name = tag

    return Tagged


import enum


class Color(enum.Enum):
    RED = 1
"#;

/// `(line, column, message)` of the `MUT204` reports of [`BASES`] with `subclasses` (a line of
/// the contract, or nothing).
fn base_reports(subclasses: &str) -> Vec<(u64, u64, String)> {
    let p = Project::new(&format!("references_bases_{}", subclasses.len()));
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.Rule\"]\nallowed-callers = [\"pkg.core.*\"]\nreferences = \"calls-and-bases\"\n{subclasses}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/core.py",
        &format!("{CORE}\n\nclass Strict(Rule):\n    pass\n"),
    )
    .write("pkg/bases.py", BASES);
    reports(&p)
}

#[test]
fn a_class_base_naming_a_target_counts_with_calls_and_bases() {
    let at = |line: u64, column: u64, func: &str| {
        (
            line,
            column,
            format!("`{func}` subclasses `pkg.core.Rule` outside the call owners of `home`"),
        )
    };
    let via = |line: u64, column: u64| {
        (
            line,
            column,
            "`calls_the_private_factory` subclasses `pkg.core.Rule` via `pkg.bases._private_factory` outside the call owners of `home`"
                .to_owned(),
        )
    };
    // At the base where the statement loads it (`core.Rule`, `Rule[int]`, a base read in a class
    // body or a function), else at the class statement. A keyword is no base, a nested class is
    // reported under its own qualname, and a private helper's base
    // at its caller, as every reference. A class capturing a local of its function names its
    // base after the capture, and a base outside the project names no target.
    let named = [
        at(7, 1, "<module>"),
        at(12, 14, "Dotted"),
        at(16, 20, "Parametrized"),
        at(29, 18, "Outer.Nested"),
        at(34, 17, "factory"),
        at(35, 21, "factory"),
        via(47, 5),
        at(53, 18, "tagged"),
    ];
    let mut covered = named.to_vec();
    // By default a class target covers its subclasses, also as a base.
    covered.push(at(20, 1, "<module>"));
    covered.sort();
    assert_eq!(base_reports(""), covered);
    let mut exact = named.to_vec();
    exact.sort();
    assert_eq!(base_reports("subclasses = false\n"), exact);
}

// The bases a class statement passes, each named in the scope the statement runs in: a
// parameter, a local, a closure cell, or a class-body name of the same name as the imported
// target is another value.
const SCOPED: &str = r#"import pkg.core as core
from pkg.core import Error, Rule


def from_parameter(Rule):
    class Derived(Rule):
        pass

    return Derived


def from_module_parameter(core):
    class Derived(core.Rule):
        pass

    return Derived


def from_local(make):
    Rule = make()

    class Derived(Rule):
        pass

    return Derived


def from_one_path(flag, other):
    if flag:
        Rule = other

    class Derived(Rule):
        pass

    return Derived


def from_enclosing_parameter(Rule):
    def inner():
        class Derived(Rule):
            pass

        return Derived

    return inner


def from_call(make):
    class Derived(make()):
        pass

    return Derived


class Holder:
    Rule = Error

    class Derived(Rule):
        pass


def through_alias():
    Base = Rule

    class Derived(Base):
        pass

    return Derived


def through_enclosing_alias():
    Base = Rule

    def inner():
        class Derived(Base):
            pass

        return Derived

    return inner


def reading_the_module_class():
    def inner():
        class Derived(Rule):
            pass

        return Derived

    return inner


class AliasHolder:
    Base = Rule

    class Derived(Base):
        pass
"#;

// The module rebinds the imported name: a class statement before the rebinding subclasses the
// import, one after it (or in a function, which runs once the module has run) the new value.
const REBOUND: &str = r#"from pkg.core import Error, Rule


class Before(Rule):
    pass


def later():
    class Derived(Rule):
        pass

    return Derived


Rule = Error


class After(Rule):
    pass
"#;

// The name holds the target on one path and another class on the other: no established base.
const FALLBACK: &str = r#"try:
    from pkg.core import Rule
except ImportError:
    Rule = object


class Fallback(Rule):
    pass
"#;

#[test]
fn a_class_base_is_named_in_the_scope_of_its_class_statement() {
    let p = Project::new("references_scoped_bases");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.Rule\"]\nallowed-callers = [\"pkg.core.*\"]\nreferences = \"calls-and-bases\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", CORE)
    .write("pkg/scoped.py", SCOPED)
    .write("pkg/rebound.py", REBOUND)
    .write("pkg/fallback.py", FALLBACK);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<(String, u64, u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    let at = |path: &str, line: u64, column: u64, func: &str| {
        (
            path.to_owned(),
            line,
            column,
            format!("`{func}` subclasses `pkg.core.Rule` outside the call owners of `home`"),
        )
    };
    let scoped = |line: u64, column: u64, func: &str| at("pkg/scoped.py", line, column, func);
    // The target through a local alias, a closure cell holding it, a module global read in a
    // nested function, and a class-body alias; the import before the module rebinds it. None of
    // the bases shadowing the import (a parameter, a module parameter, a local, a local bound on
    // one path, an enclosing function's parameter, a call's result, a class-body name) is it.
    let mut expected = vec![
        at("pkg/rebound.py", 4, 1, "<module>"),
        scoped(65, 5, "through_alias"),
        scoped(75, 23, "through_enclosing_alias.<locals>.inner"),
        scoped(85, 23, "reading_the_module_class.<locals>.inner"),
        scoped(96, 5, "AliasHolder"),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

// Scopes nested in a function read the names it binds through their cells: a local import is
// handed on wherever such a scope hands it on, as a module import is.
const NESTED: &str = r#"from pkg.core import Rule as ModuleRule
from pkg.core import register


def class_body() -> type:
    from pkg.core import Rule

    class Config:
        rule = staticmethod(Rule)

    return Config


def class_body_module_import() -> type:
    class Config:
        rule = staticmethod(ModuleRule)

    return Config


def function_body() -> object:
    from pkg.core import Rule

    return staticmethod(Rule)


def nested_def() -> object:
    from pkg.core import decide

    def inner() -> None:
        register(decide)

    return inner


def in_lambda() -> object:
    from pkg.core import decide

    return lambda: register(decide)


def in_comprehension(values: list[int]) -> list[object]:
    from pkg.core import decide

    return [register(decide) for _ in values]


def in_generator(values: list[int]) -> list[object]:
    from pkg.core import decide

    return list(register(decide) for _ in values)


def nested_class() -> type:
    from pkg.core import Rule

    class Outer:
        class Inner:
            rule = staticmethod(Rule)

    return Outer


def class_body_scopes() -> type:
    from pkg.core import decide

    class Config:
        hooks = [register(decide) for _ in range(3)]
        hook = lambda: register(decide)  # noqa: E731

    return Config


def unread() -> type:
    from pkg.core import Rule  # noqa: F401

    class Config:
        rule = staticmethod(int)

    return Config


def shadowed_in_class() -> type:
    from pkg.core import Rule

    class Config:
        Rule = int
        rule = staticmethod(Rule)

    return Config


def rebound_after() -> object:
    from pkg.core import decide

    def inner() -> None:
        register(decide)

    decide = len
    return inner


def rebound_inside() -> object:
    from pkg.core import decide

    def inner() -> None:
        nonlocal decide
        decide = len
        register(decide)

    return inner


def names_only() -> object:
    from pkg.core import Rule

    return lambda value: isinstance(value, Rule)
"#;

#[test]
fn a_scope_nested_in_a_function_hands_on_the_names_it_imports() {
    let p = Project::new("references_nested_scopes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.decide\", \"pkg.core.Rule\"]\nallowed-callers = [\"pkg.core.*\"]\nreferences = \"calls\"\nattribution = \"lexical\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", CORE)
    .write("pkg/nested.py", NESTED);
    let hands = |line: u64, column: u64, func: &str, target: &str| {
        (
            line,
            column,
            format!("`{func}` hands on `{target}` outside the call owners of `home`"),
        )
    };
    // A class body counts for the function running its class statement, and so do the lambdas
    // and comprehensions it holds. The name a nested scope reads is a load of its own; the
    // function's own reads of its import are the import's value, reported at the use. Silent:
    // an import no scope reads, a class-body name shadowing it, a cell the function or a nested
    // scope binds again to another value, and a use that only names it.
    let expected = [
        hands(9, 29, "class_body", "pkg.core.Rule"),
        hands(16, 29, "class_body_module_import", "pkg.core.Rule"),
        hands(24, 12, "function_body", "pkg.core.Rule"),
        hands(31, 18, "nested_def.<locals>.inner", "pkg.core.decide"),
        hands(39, 29, "in_lambda", "pkg.core.decide"),
        hands(51, 26, "in_generator", "pkg.core.decide"),
        hands(59, 33, "nested_class", "pkg.core.Rule"),
        hands(68, 27, "class_body_scopes", "pkg.core.decide"),
        hands(69, 33, "class_body_scopes", "pkg.core.decide"),
    ];
    // Before 3.12 a comprehension is a scope of its own reading the cell; from 3.12 on it runs
    // in the function (PEP 709) and reads the import's value.
    for (version, comprehension) in [("py311", (45, 22)), ("py312", (45, 13))] {
        let mut want = expected.to_vec();
        want.push(hands(
            comprehension.0,
            comprehension.1,
            "in_comprehension",
            "pkg.core.decide",
        ));
        want.sort();
        let found = reports_with(&p, &["--target-version", version]);
        assert_eq!(found, want, "{version}");
    }
}

const READ_CORE: &str = r#"from dataclasses import dataclass
from enum import Enum


@dataclass
class Keys:
    names: tuple[str, ...]

    @classmethod
    def of(cls, names: list[str]) -> "Keys":
        return cls(tuple(names))


class Code(Enum):
    OK = 0


class Error(Exception):
    pass


def decide(func: object) -> object:
    return func


def register(callback: object) -> None:
    pass
"#;

// The uses of a target's value besides calling it and handing it on. The annotations (of
// functions, module and class names, also subscripted and joined with `|`) are evaluated before
// 3.14 and deferred from then on: neither is a read.
const READS: &str = r#"from typing import TypeAlias

import pkg.core
from pkg.core import Code, Error, Keys, decide, register

Pair: TypeAlias = tuple[Keys, int]
FIELDS = tuple(Keys.__annotations__)
Alias = Keys
Keys
LOOKUP = {Keys: "keys"}


def receiver(names: list[str]) -> Keys:
    return Keys.of(names)


def attributes() -> object:
    Keys.cache = {}
    del Keys.cache
    return Code.OK


def tests(value: object, f: object) -> bool:
    if decide:
        pass
    return isinstance(value, Keys) or f is decide or value == Code.OK


def pattern(value: object) -> str:
    match value:
        case Keys():
            return "keys"
        case Code.OK:
            return "ok"
    return "other"


def operands() -> object:
    members = [member for member in Code]
    return Keys | None, f"{Keys}", members


def handled() -> None:
    try:
        register(1)
    except Error:
        pass


def never_raised() -> None:
    try:
        pass
    except Error:
        pass


def keyed() -> dict[object, int]:
    return {Keys: 1}


def decorated() -> object:
    @decide
    def inner() -> None:
        pass

    def defaulted(kind: object = Keys) -> object:
        return kind

    return inner, defaulted


class Base:
    def __init_subclass__(cls, kind: object = None) -> None:
        pass


class Child(Base, kind=Keys):
    pass


def caused() -> None:
    raise ValueError("bad") from Error


def nested() -> object:
    from pkg.core import Keys as Local

    return lambda names: Local.of(names)


def _helper(names: list[str]) -> object:
    return Keys.of(names)


def through_helper(names: list[str]) -> object:
    return _helper(names)


def handed_on() -> None:
    register(Keys)


def silent(keys: Keys, values: list[int]) -> Keys:
    local: Keys = keys
    alias = Keys
    keys.names
    Keys(("a",))
    sorted(values, key=decide)
    pkg.core
    return local


from dataclasses import dataclass, field

LIMITS: list[Keys] = []


@dataclass
class Holder:
    keys: Keys
    code: Code = Code.OK
    others: list[Keys] = field(default_factory=list)


def annotated(value: list[Keys], other: "Keys | None" = None) -> Keys | None:
    return None
"#;

#[test]
fn every_other_use_of_a_target_counts_with_reads() {
    let p = Project::new("references_reads");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.Keys\", \"pkg.core.Code\", \"pkg.core.Error\", \"pkg.core.decide\"]\nallowed-callers = [\"pkg.core.*\"]\nreferences = \"reads\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", READ_CORE)
    .write("pkg/uses.py", READS);
    let reads = |line: u64, column: u64, func: &str, target: &str| {
        (
            line,
            column,
            format!("`{func}` reads `pkg.core.{target}` outside the call owners of `home`"),
        )
    };
    // At the load, or for a name the module's import binds, at the expression using it (the
    // subscript, the attribute, the display a module name holds, the class keyword). An `except`
    // clause no exception reaches never runs. A private helper's read counts at its caller, a
    // value handed on is a hand-on only, and a call is a call.
    let mut expected = vec![
        reads(6, 19, "<module>", "Keys"),
        reads(7, 16, "<module>", "Keys"),
        // A module binding another name to a target (`Alias = Keys`) is a read of it, as the
        // class body's bindings are.
        reads(8, 1, "<module>", "Keys"),
        reads(10, 1, "<module>", "Keys"),
        reads(14, 12, "receiver", "Keys"),
        reads(18, 5, "attributes", "Keys"),
        reads(19, 9, "attributes", "Keys"),
        reads(20, 12, "attributes", "Code"),
        reads(24, 8, "tests", "decide"),
        reads(26, 30, "tests", "Keys"),
        reads(26, 44, "tests", "decide"),
        reads(26, 63, "tests", "Code"),
        reads(31, 14, "pattern", "Keys"),
        reads(33, 14, "pattern", "Code"),
        reads(39, 37, "operands", "Code"),
        reads(40, 12, "operands", "Keys"),
        reads(40, 28, "operands", "Keys"),
        reads(46, 12, "handled", "Error"),
        reads(58, 13, "keyed", "Keys"),
        reads(62, 6, "decorated", "decide"),
        reads(66, 34, "decorated", "Keys"),
        reads(77, 24, "Child", "Keys"),
        // A class named as the cause of `raise ... from` is constructed: a call.
        (
            82,
            34,
            "`caused` constructs `pkg.core.Error` outside the call owners of `home`".to_owned(),
        ),
        reads(88, 26, "nested.<locals>.<lambda>", "Keys"),
        (
            96,
            12,
            "`through_helper` reads `pkg.core.Keys` via `pkg.uses._helper` outside the call owners of `home`"
                .to_owned(),
        ),
        (
            100,
            14,
            "`handed_on` hands on `pkg.core.Keys` outside the call owners of `home`".to_owned(),
        ),
        (
            107,
            5,
            "`silent` constructs `pkg.core.Keys` outside the call owners of `home`".to_owned(),
        ),
        (
            108,
            5,
            "`silent` calls `pkg.core.decide` outside the call owners of `home`".to_owned(),
        ),
        // A class-body default is a value; the annotations around it, evaluated or not, are
        // none.
        reads(121, 18, "Holder", "Code"),
    ];
    expected.sort();
    for version in ["py311", "py314"] {
        assert_eq!(
            reports_with(&p, &["--target-version", version]),
            expected,
            "{version}"
        );
    }
}

#[test]
fn an_effect_boundary_counts_references_for_calls_only_with_the_key() {
    let boundary = |references: &str| {
        let p = Project::new(&format!("references_boundary_{}", references.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.pure\"]\nforbid-calls = [\"pkg.core.decide\"]\n{references}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", CORE)
        .write(
            "pkg/pure_ops.py",
            "from pkg.core import decide\n\n\ndef helper() -> object:\n    return decide\n",
        )
        .write(
            "pkg/pure.py",
            "from pkg.pure_ops import helper\n\n\ndef render() -> object:\n    return helper()\n",
        );
        p.check(&["--output-format", "concise"])
    };
    let (code, stdout, stderr) = boundary("");
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stdout, stderr) = boundary("references = \"calls\"\n");
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "pkg/pure.py:5:12: EFF201 [error, heuristic] `render` hands on `pkg.core.decide` (via `pkg.pure_ops.helper`), which effect boundary `pure` forbids"
        ),
        "{stdout}"
    );
}

#[test]
fn an_effect_boundary_counts_class_bases_with_calls_and_bases() {
    let boundary = |references: &str| {
        let p = Project::new(&format!("references_boundary_bases_{}", references.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.pure\"]\nforbid-calls = [\"pkg.core.Rule\"]\n{references}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", CORE)
        .write(
            "pkg/pure_ops.py",
            "from pkg.core import Rule\n\n\ndef helper() -> None:\n    class Local(Rule):\n        pass\n\n\ndef shadowed(Rule: type) -> None:\n    class Local(Rule):\n        pass\n",
        )
        .write(
            "pkg/pure.py",
            "from pkg.pure_ops import helper, shadowed\n\n\ndef render() -> None:\n    helper()\n\n\ndef paint() -> None:\n    shadowed(dict)\n",
        );
        p.check(&["--output-format", "concise"])
    };
    let (code, stdout, stderr) = boundary("references = \"calls\"\n");
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stdout, stderr) = boundary("references = \"calls-and-bases\"\n");
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "pkg/pure.py:5:5: EFF201 [error, heuristic] `render` subclasses `pkg.core.Rule` (via `pkg.pure_ops.helper`), which effect boundary `pure` forbids"
        ),
        "{stdout}"
    );
    // A parameter of the imported class's name is another class.
    assert!(!stdout.contains("`paint`"), "{stdout}");
}

/// A helper module deriving a class from one outside the project, and a test module deriving
/// from both ([`outside_base_reports`]).
const OUTSIDE_HELPERS: &str = "import unittest\n\n\nclass Base(unittest.TestCase):\n    pass\n";

const OUTSIDE_TESTS: &str = r#"import unittest
from unittest import TestCase

from helpers import Base


class T1(unittest.TestCase): ...


class T2(Base): ...


class T3(TestCase): ...


def factory(base: type) -> type:
    class T4(base): ...

    return T4


def built() -> object:
    return Base()


def typed_factory(base: type[unittest.TestCase]) -> type:
    class T5(base): ...

    return T5
"#;

/// `(line, column, message)` of the `MUT204` reports of [`OUTSIDE_TESTS`] under a contract
/// naming `unittest.TestCase` with `keys`.
fn outside_base_reports(keys: &str) -> Vec<(u64, u64, String)> {
    let p = Project::new(&format!("references_outside_bases_{}", keys.len()));
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"no-testcase\"\ntargets = [\"unittest.TestCase\"]\nforbidden-callers = [\"test_*\"]\n{keys}"
        ),
    )
    .write("helpers.py", OUTSIDE_HELPERS)
    .write("test_a.py", OUTSIDE_TESTS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, u64, String)> = (diags.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_class_outside_the_project_counts_as_a_base_with_calls_and_bases() {
    let at = |line: u64, column: u64, owner: &str| {
        (
            line,
            column,
            format!(
                "`{owner}` subclasses `unittest.TestCase` inside the forbidden callers of `no-testcase`"
            ),
        )
    };
    // The class itself, by its module or imported, and a project class deriving from it in
    // another module; an imported name is reported at the class statement. A base heki cannot
    // name (a parameter, also one typed `type[unittest.TestCase]`) stays open, and constructing
    // a project subclass calls no outside class.
    let every = vec![
        at(7, 10, "T1"),
        at(10, 1, "<module>"),
        at(13, 1, "<module>"),
    ];
    assert_eq!(
        outside_base_reports("references = \"calls-and-bases\"\n"),
        every
    );
    assert_eq!(outside_base_reports("references = \"reads\"\n"), every);
    assert_eq!(
        outside_base_reports("references = \"calls-and-bases\"\nsubclasses = false\n"),
        vec![at(7, 10, "T1"), at(13, 1, "<module>")]
    );
    assert_eq!(outside_base_reports("references = \"calls\"\n"), Vec::new());
    assert_eq!(outside_base_reports(""), Vec::new());
}

#[test]
fn an_effect_boundary_counts_a_class_outside_the_project_as_a_base() {
    let p = Project::new("references_boundary_outside_bases");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.pure\"]\nforbid-calls = [\"unittest.TestCase\"]\nreferences = \"calls-and-bases\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/bases.py", OUTSIDE_HELPERS.replace("Base", "Case").as_str())
    .write(
        "pkg/pure.py",
        "from pkg.bases import Case\n\n\ndef render() -> type:\n    class Local(Case):\n        pass\n\n    return Local\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "pkg/pure.py:5:17: EFF201 [error, heuristic] `render` subclasses `unittest.TestCase`, which effect boundary `pure` forbids"
        ),
        "{stdout}"
    );
}

#[test]
fn an_effect_boundary_counts_reads_with_reads() {
    let boundary = |references: &str| {
        let p = Project::new(&format!("references_boundary_reads_{}", references.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.pure\"]\nforbid-calls = [\"pkg.core.Keys\"]\nreferences = \"{references}\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", READ_CORE)
        .write(
            "pkg/pure_ops.py",
            "from pkg.core import Keys\n\n\ndef helper(value: object) -> bool:\n    return isinstance(value, Keys)\n",
        )
        .write(
            "pkg/pure.py",
            "from pkg.pure_ops import helper\n\n\ndef render(value: object) -> bool:\n    return helper(value)\n",
        );
        p.check(&["--output-format", "concise"])
    };
    let (code, stdout, stderr) = boundary("calls-and-bases");
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stdout, stderr) = boundary("reads");
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "pkg/pure.py:5:12: EFF201 [error, heuristic] `render` reads `pkg.core.Keys` (via `pkg.pure_ops.helper`), which effect boundary `pure` forbids"
        ),
        "{stdout}"
    );
}

#[test]
fn an_unknown_references_value_is_a_configuration_error() {
    for (section, keys) in [
        (
            "call-owners",
            "targets = [\"pkg.core.decide\"]\nallowed-callers = [\"pkg.core.*\"]",
        ),
        (
            "effect-boundaries",
            "scopes = [\"pkg.site\"]\nforbid-calls = [\"pkg.core.decide\"]",
        ),
    ] {
        let p = Project::new(&format!("references_unknown_{}", section.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\", \"EFF201\"]\n\n[[tool.heki.{section}]]\nname = \"c\"\n{keys}\nreferences = \"always\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", CORE);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains("references"), "{stderr}");
    }
}
