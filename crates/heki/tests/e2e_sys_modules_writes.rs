//! Writes through a value that may be any module (`types.ModuleType`, the values of
//! `sys.modules`), end to end through the real binary: they write a name of a module heki does
//! not name, never an attribute of a project class, unless the class is a project subclass of
//! `types.ModuleType`. Such a store under a name known only at run time (the PEP 562 lazy import
//! `setattr(sys.modules[__name__], name, value)`) leaves `sys.modules` typed; one naming
//! `modules` may rebind it.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, message)` of every diagnostic, sorted.
fn found(p: &Project) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// A project of `pkg/m.py` and the other files, with an effect boundary over `pkg.m:f*` and
/// `pkg.m:g*` writing nothing of `universe` and reporting what it cannot tell.
fn project(name: &str, universe: &str, files: &[(&str, &str)], extra: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\nversion = \"0\"\nrequires-python = \">=3.11\"\n\n\
             [tool.heki.lint]\nselect = [\"EFF201\", \"MUT205\"]\n\n\
             [tool.heki.effect-boundaries-defaults]\nunresolved = \"report\"\nfail = true\n\
             write-universe = [\"{universe}\"]\n\n\
             [[tool.heki.effect-boundaries]]\nname = \"f\"\nscopes = [\"pkg.m:f*\", \"pkg.m:g*\"]\n\
             allow-writes = []\n{extra}"
        ),
    );
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

fn eff(line: u64, message: &str) -> (u64, String, String) {
    (line, "EFF201".to_owned(), message.to_owned())
}

const CANNOT: &str = "so effect boundary `f` cannot tell what it does there";

/// A computed name written through `sys.modules.get(name)`, `sys.modules[__name__]`,
/// `sys.modules[name]`, the values, `setdefault` and `pop`.
const SHAPES: &str = r#"import sys


class Node:
    def __init__(self) -> None:
        self.flag = False


def f03(name: str, child: str) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, child, None)


def f04(name: str, value: object) -> None:
    setattr(sys.modules[__name__], name, value)


def f05(name: str, child: str) -> None:
    setattr(sys.modules[name], child, None)


def f06(child: str) -> None:
    for module in list(sys.modules.values()):
        setattr(module, child, None)


def f07(name: str, child: str) -> None:
    setattr(sys.modules.setdefault(name, sys.modules[__name__]), child, None)


def f08(name: str, child: str) -> None:
    setattr(sys.modules.pop(name), child, None)


def g01(obj: object, child: str) -> None:
    setattr(obj, child, None)
"#;

#[test]
fn module_values_write_no_class_attribute() {
    let p = project("sysmod_shapes", "Node.flag", &[("pkg/m.py", SHAPES)], "");
    // Only the `object` receiver may be a `Node`.
    assert_eq!(
        found(&p),
        vec![eff(
            36,
            &format!(
                "`g01` writes an attribute named at run time on an object of unknown class (with `setattr`), {CANNOT}"
            )
        )]
    );
}

/// The PEP 562 lazy import of request 53, beside named writes through `sys.modules` and a
/// computed store through an `object` receiver: neither makes `sys.modules` hold anything.
const LAZY: &str = r#"from __future__ import annotations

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

const NAMED: &str = r#"import sys


class Node:
    def __init__(self) -> None:
        self.flag = False


def f10(name: str) -> None:
    sys.modules[name].flag = True


def f12(name: str) -> None:
    if (m := sys.modules.get(name)) is not None:
        m.flag = True


def f13() -> None:
    for m in list(sys.modules.values()):
        m.flag = True


def h(o: object, n: str) -> None:
    o.__dict__[n] = 1
"#;

#[test]
fn lazy_import_keeps_sys_modules_typed() {
    let files = [("pkg/m.py", NAMED), ("pkg/lazy_ok.py", LAZY)];
    let p = project("sysmod_lazy", "Node.flag", &files, "");
    assert_eq!(found(&p), vec![]);
}

const REBIND: &str = r#"import sys
import types


class Node:
    def __init__(self) -> None:
        self.flag = False


def rebind(m: types.ModuleType) -> None:
    m.modules = {"x": Node()}


def f20(name: str) -> None:
    sys.modules[name].flag = True
"#;

#[test]
fn a_store_naming_modules_rebinds_sys_modules() {
    let p = project("sysmod_rebind", "Node.flag", &[("pkg/m.py", REBIND)], "");
    assert_eq!(
        found(&p),
        vec![eff(
            15,
            &format!("`f20` writes `flag` on an object of unknown class (by attribute), {CANNOT}")
        )]
    );
    // Under a name known only at run time it rebinds nothing.
    let computed = REBIND.replace(
        "def rebind(m: types.ModuleType) -> None:\n    m.modules = {\"x\": Node()}",
        "def rebind(m: types.ModuleType, n: str) -> None:\n    setattr(m, n, {\"x\": Node()})",
    );
    let p = project(
        "sysmod_rebind_computed",
        "Node.flag",
        &[("pkg/m.py", &computed)],
        "",
    );
    assert_eq!(found(&p), vec![]);
}

const SUBCLASS: &str = r#"import sys
import types


class LazyModule(types.ModuleType):
    flag = False


def install() -> None:
    sys.modules[__name__].__class__ = LazyModule


def f30(name: str) -> None:
    sys.modules[name].flag = True


def f31(name: str, child: str) -> None:
    setattr(sys.modules[name], child, None)
"#;

#[test]
fn a_module_type_subclass_is_written_as_the_class() {
    let p = project(
        "sysmod_subclass",
        "LazyModule.flag",
        &[("pkg/m.py", SUBCLASS)],
        "",
    );
    assert_eq!(
        found(&p),
        vec![
            eff(
                14,
                "`f30` writes `LazyModule.flag` (by attribute), which effect boundary `f` does not allow"
            ),
            eff(
                18,
                &format!(
                    "`f31` writes an attribute named at run time on an instance of `pkg.m.LazyModule` (with `setattr`), {CANNOT}"
                )
            ),
        ]
    );
}

const GLOBALS: &str = r#"import sys
import types

X = 1


def f09(m: types.ModuleType, child: str) -> None:
    setattr(m, child, None)


def f14(m: types.ModuleType) -> None:
    m.X = 2


def f15(name: str) -> None:
    sys.modules[name].X = 2


def f04(name: str, value: object) -> None:
    setattr(sys.modules[__name__], name, value)


def f16(name: str) -> None:
    sys.modules[__package__].Y = 2
"#;

#[test]
fn module_values_write_namespace_targets() {
    let p = project("sysmod_globals", "pkg.m:X", &[("pkg/m.py", GLOBALS)], "");
    assert_eq!(
        found(&p),
        vec![
            eff(
                8,
                &format!(
                    "`f09` writes a name named at run time in a module heki cannot name (with `setattr`), {CANNOT}"
                )
            ),
            eff(
                12,
                &format!("`f14` writes `X` in a module heki cannot name (by attribute), {CANNOT}")
            ),
            eff(
                16,
                &format!("`f15` writes `X` in a module heki cannot name (by attribute), {CANNOT}")
            ),
            eff(
                20,
                &format!(
                    "`f04` writes a name named at run time in module `pkg.m` (with `setattr`), {CANNOT}"
                )
            ),
        ]
    );
    // A `write-owners` target: `sys.modules[__package__]` is the package, whose `Y` is no name
    // of `pkg.m`.
    let owners = "\n[[tool.heki.write-owners]]\nname = \"x\"\ntargets = [\"pkg.m:X\"]\nforbidden-writers = [\"pkg.m:f*\"]\nunresolved = \"report\"\n";
    let p = project(
        "sysmod_globals_owners",
        "pkg.m:Z",
        &[("pkg/m.py", GLOBALS)],
        owners,
    );
    let mut mut205: Vec<(u64, String)> = (found(&p).into_iter())
        .filter(|(_, code, _)| code == "MUT205" || code == "MUT201")
        .map(|(line, code, message)| (line, format!("{code} {message}")))
        .collect();
    mut205.sort();
    let lines: Vec<u64> = mut205.iter().map(|(l, _)| *l).collect();
    assert_eq!(lines, vec![8, 12, 16, 20], "{mut205:#?}");
    assert!(
        mut205[0].1.contains(
            "writes a name named at run time (with `setattr`) in a module heki cannot name"
        ),
        "{mut205:#?}"
    );
    assert!(
        mut205[1]
            .1
            .contains("writes `X` (by attribute) in a module heki cannot name"),
        "{mut205:#?}"
    );
}

const IN_PLACE: &str = r#"import sys


class Node:
    REGISTRY: list[object] = []


def f40(name: str, plugin: object) -> None:
    module = sys.modules[name]
    module.REGISTRY.append(plugin)


def f41(name: str, more: list[object]) -> None:
    module = sys.modules[name]
    module.REGISTRY += more


def f42(name: str, plugin: object) -> None:
    registry = sys.modules[name].REGISTRY
    registry.append(plugin)
    sys.modules[name].TABLE["k"] = plugin
    sys.modules[name].TABLE["k"].append(plugin)
"#;

/// A change in place of the container a name holds, through a value that may be any module,
/// writes that name of any module, as a store does: no class attribute, and a namespace target
/// naming the name (`EFF201`, `MUT205`).
#[test]
fn module_values_change_in_place_no_class_attribute() {
    let p = project(
        "sysmod_in_place",
        "Node.REGISTRY",
        &[("pkg/m.py", IN_PLACE)],
        "",
    );
    let unresolved_call = |line, f: &str| {
        eff(
            line,
            &format!("`{f}` reaches a call heki cannot resolve (`append`), {CANNOT}"),
        )
    };
    assert_eq!(
        found(&p),
        vec![
            unresolved_call(10, "f40"),
            unresolved_call(20, "f42"),
            unresolved_call(22, "f42"),
        ]
    );
    let owners = "\n[[tool.heki.write-owners]]\nname = \"registry\"\ntargets = [\"pkg.m:REGISTRY\", \"pkg.m:TABLE\"]\nforbidden-writers = [\"pkg.m:f*\"]\nunresolved = \"report\"\n";
    let p = project(
        "sysmod_in_place_names",
        "pkg.m:REGISTRY",
        &[("pkg/m.py", IN_PLACE)],
        owners,
    );
    let writes = |line, f: &str, how: &str| {
        eff(
            line,
            &format!("`{f}` writes `REGISTRY` in a module heki cannot name ({how}), {CANNOT}"),
        )
    };
    let table = |line, how: &str| {
        (
            line,
            "MUT205".to_owned(),
            format!(
                "`f42` writes `TABLE` ({how}) in a module heki cannot name outside the write owners of `registry`: heki cannot tell whether it writes `pkg.m:TABLE`"
            ),
        )
    };
    let registry = |line, f: &str, how: &str| {
        (
            line,
            "MUT205".to_owned(),
            format!(
                "`{f}` writes `REGISTRY` ({how}) in a module heki cannot name outside the write owners of `registry`: heki cannot tell whether it writes `pkg.m:REGISTRY`"
            ),
        )
    };
    assert_eq!(
        found(&p),
        vec![
            unresolved_call(10, "f40"),
            writes(10, "f40", "in place"),
            registry(10, "f40", "in place"),
            writes(15, "f41", "by attribute"),
            registry(15, "f41", "by attribute"),
            unresolved_call(20, "f42"),
            writes(20, "f42", "in place"),
            registry(20, "f42", "in place"),
            table(21, "in place"),
            unresolved_call(22, "f42"),
            table(22, "in place inside an item"),
        ]
    );
}
