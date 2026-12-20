//! `IMP105` (`lazy-name-listed-twice`) and `IMP106` (`lazy-name-missing-from-dir`) end to end:
//! a module with a `__getattr__` (PEP 562) that lists its names by another rule than the hook
//! serves them. The request's modules (a list join in `__dir__` and in a module function, a
//! literal `__all__` with no `__dir__`, the fixed form), a submodule the package serves, a
//! deprecated name, a set and a `dict.fromkeys` listing, a hook testing names against a fixed set
//! or tuple of literals, and a factory-made pair of hooks.

mod common;

use common::Project;

const IMPL: &str = r#""""Values the lazy modules serve."""


class Engine:
    pass


class Loader:
    pass


def make_default() -> Engine:
    return Engine()
"#;

const LAZY_MISSING: &str = r#""""Request 53-2 (#7154 shape): __all__ names lazy names that __getattr__ serves, but dir() leaves them out.

REPORT 10 (`__all__` lists Loader and make_default; no __dir__ lists them). NOT REPORTED: lazy_ok.py.
"""

from __future__ import annotations

from typing import Any

__all__ = ["Loader", "eager", "make_default"]


def eager() -> int:
    return 1


def __getattr__(name: str) -> Any:
    if name == "Loader":
        from pkg._impl import Loader

        return Loader
    if name == "make_default":
        from pkg._impl import make_default

        return make_default
    raise AttributeError(name)
"#;

const LAZY_OK: &str = r#""""Request 53-2: the fixed form (one table read by __getattr__ and __dir__, each name once). NOT REPORTED."""

from __future__ import annotations

import sys
from importlib import import_module
from typing import Any

_LAZY = {"Engine": "pkg._impl", "Loader": "pkg._impl"}
__all__ = ["Engine", "Loader"]


def __getattr__(name: str) -> Any:
    if name not in _LAZY:
        raise AttributeError(name)
    value = getattr(import_module(_LAZY[name]), name)
    setattr(sys.modules[__name__], name, value)
    return value


def __dir__() -> list[str]:
    return sorted({*globals(), *_LAZY})
"#;

const LAZY_TWICE: &str = r#""""Request 53-2 (#7152 shape): __getattr__ caches a lazy name in the module; __dir__ and __all__ then list it twice.

REPORT 28 (__dir__) and 32 (the same join for the public names). NOT REPORTED: 18-24 (__getattr__ itself).
"""

from __future__ import annotations

from importlib import import_module
from typing import Any

_LAZY = {"Engine": "pkg._impl", "Loader": "pkg._impl"}


def eager() -> int:
    return 1


def __getattr__(name: str) -> Any:
    if name not in _LAZY:
        msg = f"module {__name__!r} has no attribute {name!r}"
        raise AttributeError(msg)
    value = getattr(import_module(_LAZY[name]), name)
    globals()[name] = value
    return value


def __dir__() -> list[str]:
    return sorted([*globals(), *_LAZY])  # report: a name read before is in globals() and in _LAZY


def public_names() -> list[str]:
    return [n for n in [*globals(), *_LAZY] if not n.startswith("_")]  # report: same join, read after a lazy read
"#;

/// A table of module paths read by the hook (the keys alone decide what it serves), and no
/// `__dir__`.
const TABLE_MISSING: &str = r#"from importlib import import_module

_LAZY = {"Engine": "pkg._impl", "Loader": "pkg._impl"}
__all__ = ["Engine", "Loader", "eager"]


def eager():
    return 1


def __getattr__(name):
    if name in _LAZY:
        return getattr(import_module(_LAZY[name]), name)
    raise AttributeError(name)
"#;

/// Another module adds a key to the table of `pkg.table_patched`, a copy of [`TABLE_MISSING`]:
/// what its hook serves is no longer the key set its module binds. It also rebinds the
/// `__all__` of `pkg.all_rebound`, another copy, and of `pkg.twice_cleared`, a copy of
/// [`TWICE_CHAIN`]: what they list is no longer the display their module binds.
const PATCHES: &str = r#"from pkg import all_rebound, table_patched, twice_cleared

table_patched._LAZY["Extra"] = "pkg._impl"
all_rebound.__all__ = ["eager"]
twice_cleared.__all__ = []
"#;

/// A function of `pkg.table_self_patched`, a copy of [`TABLE_MISSING`], imports the table of its
/// own module and adds a key: the import binds the table without reading the module's name, and
/// what the hook serves is no longer the key set the module binds.
const SELF_PATCH: &str = r#"

def extend() -> None:
    from pkg.table_self_patched import _LAZY

    _LAZY["Extra"] = "pkg._impl"
"#;

/// A hook deciding by literal tests that caches what it serves.
const TWICE_CHAIN: &str = r#"__all__ = ["Engine", "eager"]


def eager():
    return 1


def __getattr__(name):
    if name == "Engine":
        from pkg._impl import Engine

        globals()[name] = Engine
        return Engine
    raise AttributeError(name)


def __dir__():
    return sorted([*globals(), *__all__])


def public_names():
    return [n for n in [*globals(), *__all__] if not n.startswith("_")]


def as_set():
    return sorted({*globals(), *__all__})


def from_keys():
    return list(dict.fromkeys([*globals(), *__all__]))
"#;

const DEPRECATED: &str = r#"import warnings

__all__ = ["Loader", "eager"]


def eager():
    return 1


def __getattr__(name):
    if name == "Loader":
        warnings.warn("Loader moved to pkg._impl", DeprecationWarning, stacklevel=2)
        from pkg._impl import Loader

        return Loader
    raise AttributeError(name)
"#;

const SUB_INIT: &str = r#"import importlib

__all__ = ["tools"]


def __getattr__(name):
    if name == "tools":
        return importlib.import_module(".tools", __name__)
    raise AttributeError(name)


def __dir__():
    return list(globals()) + __all__
"#;

const HOOKS: &str = r#"from importlib import import_module


def make_hooks(module, table):
    def __getattr__(name):
        if name in table:
            return table[name]()
        raise AttributeError(name)

    def __dir__():
        return sorted({*table})

    return __getattr__, __dir__


def make_getattr(table):
    def __getattr__(name):
        if name in table:
            return table[name]
        raise AttributeError(name)

    return __getattr__
"#;

/// A factory-made hook serving the values of a table of strings, and no `__dir__`.
const FACTORY_VALUES: &str = r#"from pkg.hooks import make_getattr

_VALUES = {"VERSION": "1.0"}
__all__ = ["VERSION"]
__getattr__ = make_getattr(_VALUES)
"#;

const FACTORY_MADE: &str = r#"from pkg.hooks import make_hooks


def _loader():
    from pkg._impl import Loader

    return Loader


_LAZY = {"Loader": _loader}
__all__ = ["Loader"]
__getattr__, __dir__ = make_hooks(__name__, _LAZY)
"#;

fn project() -> Project {
    let p = Project::new("lazy-listing");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.12\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/stub.pyi", "def __getattr__(name: str) -> int: ...\n");
    p.write("pkg/_impl.py", IMPL);
    p.write("pkg/lazy_missing.py", LAZY_MISSING);
    p.write("pkg/lazy_ok.py", LAZY_OK);
    p.write("pkg/lazy_twice.py", LAZY_TWICE);
    p.write("pkg/twice_chain.py", TWICE_CHAIN);
    p.write("pkg/table_missing.py", TABLE_MISSING);
    p.write("pkg/table_patched.py", TABLE_MISSING);
    p.write(
        "pkg/table_self_patched.py",
        &format!("{TABLE_MISSING}{SELF_PATCH}"),
    );
    p.write("pkg/all_rebound.py", TABLE_MISSING);
    // The hook tests the name against a fixed set or tuple of literals instead of a table's keys.
    let keyed = |source: &str, names: &str| {
        source
            .replace(
                r#"_LAZY = {"Engine": "pkg._impl", "Loader": "pkg._impl"}"#,
                &format!("_LAZY = {names}"),
            )
            .replace(
                "import_module(_LAZY[name])",
                r#"import_module("pkg._impl")"#,
            )
    };
    p.write(
        "pkg/set_missing.py",
        &keyed(TABLE_MISSING, r#"frozenset({"Engine", "Loader"})"#),
    );
    p.write(
        "pkg/tuple_twice.py",
        &keyed(LAZY_TWICE, r#"("Engine", "Loader")"#),
    );
    p.write("pkg/twice_cleared.py", TWICE_CHAIN);
    p.write("pkg/patches.py", PATCHES);
    p.write("pkg/deprecated.py", DEPRECATED);
    p.write("pkg/sub/__init__.py", SUB_INIT);
    p.write("pkg/sub/tools.py", "def run():\n    return 1\n");
    p.write("pkg/hooks.py", HOOKS);
    p.write("pkg/factory_made.py", FACTORY_MADE);
    p.write("pkg/factory_values.py", FACTORY_VALUES);
    p
}

/// Each report of the two rules as `path:line CODE`.
fn reports(p: &Project, select: &str) -> Vec<String> {
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache", "--select", select, "."]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let mut found: Vec<String> = (stdout.lines())
        .filter(|l| l.starts_with("pkg/") && l.contains(": IMP10"))
        .map(|l| {
            let mut parts = l.splitn(4, ':');
            let (path, line) = (parts.next().unwrap(), parts.next().unwrap());
            let code = l.split(": ").nth(1).unwrap().split(' ').next().unwrap();
            format!("{path}:{line} {code}")
        })
        .collect();
    found.sort();
    found
}

#[test]
fn lazy_listings_report_where_the_listing_and_the_hook_disagree() {
    let p = project();
    assert_eq!(
        reports(&p, "IMP105,IMP106"),
        [
            "pkg/factory_values.py:4 IMP106",
            "pkg/lazy_missing.py:10 IMP106",
            "pkg/lazy_twice.py:28 IMP105",
            "pkg/lazy_twice.py:32 IMP105",
            "pkg/set_missing.py:4 IMP106",
            "pkg/sub/__init__.py:13 IMP105",
            "pkg/table_missing.py:4 IMP106",
            "pkg/tuple_twice.py:28 IMP105",
            "pkg/tuple_twice.py:32 IMP105",
            "pkg/twice_chain.py:18 IMP105",
            "pkg/twice_chain.py:22 IMP105",
        ]
    );
}

#[test]
fn each_rule_reports_only_when_selected() {
    let p = project();
    assert_eq!(
        reports(&p, "IMP106"),
        [
            "pkg/factory_values.py:4 IMP106",
            "pkg/lazy_missing.py:10 IMP106",
            "pkg/set_missing.py:4 IMP106",
            "pkg/table_missing.py:4 IMP106",
        ]
    );
    assert_eq!(
        reports(&p, "IMP105"),
        [
            "pkg/lazy_twice.py:28 IMP105",
            "pkg/lazy_twice.py:32 IMP105",
            "pkg/sub/__init__.py:13 IMP105",
            "pkg/tuple_twice.py:28 IMP105",
            "pkg/tuple_twice.py:32 IMP105",
            "pkg/twice_chain.py:18 IMP105",
            "pkg/twice_chain.py:22 IMP105",
        ]
    );
}

/// The modules of `tests/difftest/lazy_listing_counterexamples.py`, whose base shapes make each
/// claim true on CPython and whose counterexamples, each with one premise false, make it false.
const ORACLE_HOOK: &str = r#"
from importlib import import_module

_LAZY = {"Engine": "lazypkg._impl"}
__all__ = ["Engine"]


def __getattr__(name):
    if name not in _LAZY:
        raise AttributeError(name)
    value = getattr(import_module(_LAZY[name]), name)
    CACHE
    return value
"#;

#[test]
fn the_oracle_base_shapes_report_and_its_counterexamples_do_not() {
    let hook = |cache: bool| {
        ORACLE_HOOK.replace(
            "CACHE",
            if cache {
                "globals()[name] = value"
            } else {
                "pass"
            },
        )
    };
    let dir = |body: &str| format!("\n\ndef __dir__():\n    return {body}\n");
    let lines = |body: &str| format!("\n\ndef __dir__():\n    {body}\n");
    let modules = [
        (
            "twice_display",
            hook(true) + &dir("sorted([*globals(), *_LAZY])"),
        ),
        (
            "twice_concat",
            hook(true) + &dir("list(globals()) + __all__"),
        ),
        (
            "twice_tuple",
            hook(true) + &dir("sorted((*globals(), *__all__))"),
        ),
        (
            "twice_filtered",
            hook(true) + &dir("[n for n in [*globals(), *_LAZY] if not n.startswith('_')]"),
        ),
        (
            "once_unbound",
            hook(false) + &dir("sorted([*globals(), *_LAZY])"),
        ),
        (
            "once_set",
            hook(true) + &dir("sorted({*globals(), *_LAZY})"),
        ),
        (
            "once_fromkeys",
            hook(true) + &dir("list(dict.fromkeys([*globals(), *_LAZY]))"),
        ),
        // Lists no join reads, under a hook that binds nothing: another builtin or a method
        // other than `keys`, `list` of no operand, the table on the left of `+` or on both
        // sides, `sorted` of no operand, a comprehension's list copied or read again, an
        // element no loop takes, a filter other than `not n.startswith(...)`; and a `setattr`
        // on no module.
        (
            "other_builtin",
            hook(false) + &dir("sorted([*vars(), *_LAZY])"),
        ),
        (
            "keys",
            hook(false) + &dir("sorted([*globals().keys(), *_LAZY])"),
        ),
        (
            "listed_table",
            hook(false) + &dir("[*globals(), *list(_LAZY)]"),
        ),
        ("empty_list", hook(false) + &dir("[*globals(), *list()]")),
        (
            "table_first",
            hook(false) + &dir("__all__ + list(globals())"),
        ),
        ("tables", hook(false) + &dir("__all__ + __all__")),
        ("sorted_nothing", hook(false) + &dir("sorted()")),
        (
            "copied",
            hook(false)
                + &lines(
                    "names = [n for n in [*globals(), *_LAZY]]\n    kept = names\n    return kept",
                ),
        ),
        (
            "read_again",
            hook(false)
                + &lines(
                    "names = [n for n in [*globals(), *_LAZY]]\n    print(names)\n    return names",
                ),
        ),
        (
            "constant",
            hook(false) + &lines("names = []\n    names.append(1)\n    return names"),
        ),
        (
            "compared",
            hook(false) + &dir("[n for n in [*globals(), *_LAZY] if n != '_x']"),
        ),
        (
            "not_name",
            hook(false) + &dir("[n for n in [*globals(), *_LAZY] if not n]"),
        ),
        (
            "endswith",
            hook(false) + &dir("[n for n in [*globals(), *_LAZY] if not n.endswith('_')]"),
        ),
        (
            "setattr_value",
            ORACLE_HOOK.replace("CACHE", "setattr(value, name, value)")
                + &dir("sorted({*globals(), *_LAZY})"),
        ),
        ("missing", hook(false)),
        ("listed", hook(false) + &dir("sorted({*globals(), *_LAZY})")),
        (
            "bound",
            hook(false) + "\n\nfrom lazypkg._impl import Engine\n",
        ),
    ];
    let p = Project::new("lazy-listing-oracle");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"lazypkg\"\nversion = \"0\"\nrequires-python = \">=3.12\"\n",
    );
    p.write("lazypkg/__init__.py", "");
    p.write("lazypkg/_impl.py", "class Engine:\n    pass\n");
    for (name, text) in &modules {
        p.write(&format!("lazypkg/{name}.py"), text);
    }
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache", "--select", "IMP105,IMP106", "."]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let mut found: Vec<&str> = (stdout.lines())
        .filter(|l| l.starts_with("lazypkg/") && l.contains(": IMP10"))
        .map(|l| l.split(": ").next().unwrap())
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            "lazypkg/missing.py:5:1",
            "lazypkg/twice_concat.py:17:12",
            "lazypkg/twice_display.py:17:19",
            "lazypkg/twice_filtered.py:17:24",
            "lazypkg/twice_tuple.py:17:19",
        ],
        "{stdout}"
    );
}

#[test]
fn a_list_a_comprehension_builds_is_read_through_sorted_and_list() {
    let twice = [
        (
            "sorted_filtered",
            "return sorted([n for n in [*globals(), *_LAZY] if not n.startswith('_')])",
        ),
        (
            "sorted_all",
            "return sorted([n for n in [*globals(), *_LAZY]])",
        ),
        (
            "sorted_by_key",
            "return sorted([n for n in [*globals(), *_LAZY]], key=str.lower)",
        ),
        (
            "sorted_generator",
            "return sorted(n for n in [*globals(), *_LAZY] if not n.startswith('_'))",
        ),
        (
            "sorted_in_place",
            "names = [n for n in [*globals(), *_LAZY]]\n    names.sort()\n    return names",
        ),
        (
            "listed",
            "names = [n for n in [*globals(), *_LAZY]]\n    return list(names)",
        ),
    ];
    let once = [
        (
            "read_before_it_is_filled",
            "names = []\n    out = sorted(names)\n    for n in [*globals(), *_LAZY]:\n        \
             names.append(n)\n    return out",
        ),
        (
            "joined_as_a_set",
            "return sorted([n for n in {*globals(), *_LAZY}])",
        ),
        (
            "other_filter",
            "return sorted([n for n in [*globals(), *_LAZY] if n not in globals()])",
        ),
        (
            "set_of_the_list",
            "return sorted(set([n for n in [*globals(), *_LAZY]]))",
        ),
        (
            "handed_on_before",
            "names = [n for n in [*globals(), *_LAZY]]\n    _seen.append(names)\n    return \
             sorted(names)",
        ),
        (
            "generator_read_before",
            "names = (n for n in [*globals(), *_LAZY])\n    len(list(names))\n    return \
             sorted(names)",
        ),
        (
            "generator_read_in_a_loop",
            "names = (n for n in [*globals(), *_LAZY])\n    while True:\n        out = sorted(names)\n        \
             if not out:\n            return out",
        ),
    ];
    // Before Python 3.12 a comprehension is a function of its own.
    for version in ["3.11", "3.12", "3.14"] {
        let p = Project::new(&format!("lazy-listing-sorted-{version}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">={version}\"\n"
            ),
        );
        p.write("pkg/__init__.py", "").write("pkg/_impl.py", IMPL);
        let hook = ORACLE_HOOK
            .replace("lazypkg", "pkg")
            .replace("CACHE", "globals()[name] = value");
        for (name, body) in twice.iter().chain(&once) {
            p.write(
                &format!("pkg/{name}.py"),
                &format!("{hook}\n\ndef __dir__():\n    {body}\n"),
            );
        }
        let found = reports(&p, "IMP105");
        let mut found: Vec<&str> = (found.iter())
            .map(|r| r.split(['/', '.']).nth(1).unwrap())
            .collect();
        found.sort_unstable();
        let mut expected: Vec<&str> = twice.iter().map(|(name, _)| *name).collect();
        expected.sort_unstable();
        assert_eq!(found, expected, "{version}");
    }
}
