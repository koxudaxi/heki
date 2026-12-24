//! Effect boundaries on module bodies, end to end through the real binary: a scope naming a
//! module (`pkg.gen`, `pkg.*`) or its body (`pkg.gen.<module>`) checks the body, as a scope
//! function is checked. The code of a class statement the body runs is the class's, checked
//! where a scope names the class or its module. A scope naming another module or a function
//! leaves the body out.

mod common;

use common::Project;
use serde_json::Value;

const GEN: &str = r#"from __future__ import annotations

import os
import sys

try:
    import yaml  # noqa: F401
except ImportError:
    yaml = None

if sys.version_info >= (3, 14):
    NEW = True
else:
    NEW = False

PLATFORM = sys.platform


def two_reads() -> tuple[str | None, str]:
    first = os.getenv("A")
    return first, sys.platform
"#;

/// Path, line, qualname, target, message, and sites of each `EFF201` report of `tree` under one
/// boundary with `scopes` and the rest of its keys, `boundary`.
fn reports(
    name: &str,
    scopes: &str,
    boundary: &str,
    tree: &[(&str, &str)],
) -> Vec<(String, u64, String, String, String, u64)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = {scopes}\n{boundary}"
        ),
    )
    .write("pkg/__init__.py", "");
    for (path, text) in tree {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = common::of_rules(serde_json::from_str(&stdout).unwrap());
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect()
}

const ENVIRONMENT: &str = "forbid = [\"reads-environment\", \"import-probes\"]\n";

/// Line, qualname, and sites of each report.
fn lines(found: &[(String, u64, String, String, String, u64)]) -> Vec<(u64, &str, u64)> {
    found
        .iter()
        .map(|(_, line, qualname, _, _, sites)| (*line, qualname.as_str(), *sites))
        .collect()
}

#[test]
fn a_scope_naming_module_bodies_checks_them_as_functions() {
    let found = reports(
        "boundary_module_body",
        "[\"pkg.*\", \"pkg.gen\", \"pkg.gen.<module>\"]",
        ENVIRONMENT,
        &[("pkg/gen.py", GEN)],
    );
    // The import probe is reported under its own token, apart from the body's reads.
    assert_eq!(
        lines(&found),
        [
            (7, "<module>", 1),
            (11, "<module>", 2),
            (20, "two_reads", 2)
        ]
    );
    assert_eq!(found[0].3, "b:import-probes");
    assert_eq!(found[1].3, "b:reads-environment");
    assert_eq!(
        found[1].4,
        "`<module>` reads the environment (reads `sys.version_info`), which effect boundary `b` forbids"
    );
}

#[test]
fn a_scope_naming_another_module_or_a_function_leaves_the_body_out() {
    for (i, scopes) in [
        "[\"pkg.other\"]",
        "[\"pkg.gen.two_reads\"]",
        "[\"pkg.other.<module>\"]",
    ]
    .into_iter()
    .enumerate()
    {
        let found = reports(
            &format!("boundary_module_body_out_{i}"),
            scopes,
            ENVIRONMENT,
            &[("pkg/gen.py", GEN), ("pkg/other.py", "X = 1\n")],
        );
        let module_bodies: Vec<_> = found.iter().filter(|f| f.2 == "<module>").collect();
        assert_eq!(module_bodies, Vec::<&_>::new(), "{scopes}");
    }
}

#[test]
fn every_form_naming_module_bodies() {
    for (i, scopes) in [
        "[\"pkg.gen:<*>\"]",
        "[\"pkg.gen.<module>\"]",
        "[\"pkg.gen.<module>\"]",
        "[\"pkg.<module>\", \"pkg.*.<module>\"]",
        "[\"<module>\"]",
    ]
    .into_iter()
    .enumerate()
    {
        let found = reports(
            &format!("boundary_module_body_forms_{i}"),
            scopes,
            ENVIRONMENT,
            &[("pkg/gen.py", GEN)],
        );
        assert_eq!(
            lines(&found),
            [(7, "<module>", 1), (11, "<module>", 2)],
            "{scopes}"
        );
    }
}

#[test]
fn a_scope_naming_the_module_checks_its_body_with_its_functions() {
    for (i, scopes) in ["[\"pkg.*\"]", "[\"pkg.gen\"]", "[\"pkg.gen\"]"]
        .into_iter()
        .enumerate()
    {
        let found = reports(
            &format!("boundary_module_body_module_{i}"),
            scopes,
            ENVIRONMENT,
            &[("pkg/gen.py", GEN)],
        );
        let module_bodies: Vec<_> = (lines(&found).into_iter())
            .filter(|l| l.1 == "<module>")
            .collect();
        assert_eq!(
            module_bodies,
            [(7, "<module>", 1), (11, "<module>", 2)],
            "{scopes}"
        );
    }
}

#[test]
fn the_bodies_of_its_classes_are_the_classes() {
    // A class body runs where its `class` statement runs, at import; a method runs only when it
    // is called. The code of the class statement is the class's, a nested class's its own.
    let settings = r#"import os
import sys


class Settings:
    home = os.getenv("HOME")

    class Inner:
        windows = sys.platform == "win32"

    def later(self) -> str | None:
        return os.getenv("LATER")
"#;
    let found = |i: usize, scopes: &str| {
        let name = format!("boundary_module_body_classes_{i}");
        reports(&name, scopes, ENVIRONMENT, &[("pkg/settings.py", settings)])
    };
    assert_eq!(lines(&found(0, "[\"pkg.settings.<module>\"]")), []);
    let classes = [
        (6, "Settings", 1),
        (9, "Settings.Inner", 1),
        (12, "Settings.later", 1),
    ];
    assert_eq!(lines(&found(1, "[\"pkg.settings\"]")), classes);
    assert_eq!(lines(&found(2, "[\"pkg.settings.Settings\"]")), classes);
}

#[test]
fn the_module_body_reaches_through_its_calls() {
    let helpers = r#"import os
import time


def mode() -> str | None:
    return os.getenv("MODE")


def warm() -> None:
    time.sleep(1)
"#;
    let model =
        "class Registry:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n";
    let boot = r#"from pkg.helpers import mode, warm
from pkg.model import Registry

MODE = mode()
warm()
REGISTRY = Registry()
REGISTRY.items = ["a"]
"#;
    let tree = [
        ("pkg/helpers.py", helpers),
        ("pkg/model.py", model),
        ("pkg/boot.py", boot),
    ];
    let found = reports(
        "boundary_module_body_calls",
        "[\"pkg.boot.<module>\"]",
        "forbid = [\"reads-environment\", \"sleep\"]\nforbid-writes = [\"Registry.items\"]\nforbid-calls = [\"pkg.helpers.warm\"]\n",
        &tree,
    );
    let got: Vec<(u64, &str)> = found
        .iter()
        .map(|(_, line, _, _, message, _)| (*line, message.as_str()))
        .collect();
    let forbids = |what: &str| format!("{what}, which effect boundary `b` forbids");
    let want = [
        (
            4,
            forbids("`<module>` reads the environment (calls `os.getenv` via `pkg.helpers.mode`)"),
        ),
        (5, forbids("`<module>` calls `pkg.helpers.warm`")),
        (
            5,
            forbids("`<module>` reaches sleep (`time.sleep` via `pkg.helpers.warm`)"),
        ),
        (
            7,
            forbids("`<module>` writes `Registry.items` (by attribute)"),
        ),
    ];
    let want: Vec<(u64, &str)> = want.iter().map(|(l, m)| (*l, m.as_str())).collect();
    assert_eq!(got, want);
}

#[test]
fn a_function_its_stub_declares_too_is_reported_in_its_implementation_only() {
    // The stub's `handler` is the same function: its reach is the `.py` code, and the stub
    // holds none of it, so no report is placed in the stub.
    let found = reports(
        "boundary_stub_beside_implementation",
        "[\"pkg.handler\"]",
        "forbid = [\"sleep\"]\n",
        &[
            (
                "pkg/handler.py",
                "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
            ),
            ("pkg/handler.pyi", "def handler() -> None: ...\n"),
        ],
    );
    let places: Vec<_> = (found.iter())
        .map(|(path, line, qualname, ..)| (path.as_str(), *line, qualname.as_str()))
        .collect();
    assert_eq!(places, [("pkg/handler.py", 5, "handler")]);
}
