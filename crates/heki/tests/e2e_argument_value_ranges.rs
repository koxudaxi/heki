//! Call targets naming the values of an argument beyond one constant, end to end through the
//! real binary: a comparison (`*(stacklevel>2)`), an exclusion (`*(stacklevel!=1,2)`), and a
//! value heki cannot bound (`*(stacklevel=<dynamic>)`), by keyword or by position.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, message)` of every report of `p`, sorted.
fn reports(p: &Project) -> Vec<(u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const WARN: &str = r#"import warnings

LEVEL = 2


def constant() -> None:
    warnings.warn("x", stacklevel=3)


def call(depth: int) -> None:
    warnings.warn("x", stacklevel=max(depth, 3))


def computed(depth: int) -> None:
    warnings.warn("x", stacklevel=depth + 2)


def low() -> None:
    warnings.warn("x", stacklevel=1)


def fixed() -> None:
    warnings.warn("x", stacklevel=LEVEL + 1)


def positional(depth: int) -> None:
    warnings.warn("x", UserWarning, depth)


def positional_constant() -> None:
    warnings.warn("x", UserWarning, 4)


def floating() -> None:
    warnings.warn("x", stacklevel=2.5)


def omitted() -> None:
    warnings.warn("x")


def project_default() -> None:
    emit("x")


def emit(message: str, stacklevel: int = 2) -> None:
    warnings.warn(message, stacklevel=stacklevel + 1)


def either(flag: bool) -> None:
    options = {"stacklevel": 2} if flag else {"stacklevel": 3}
    warnings.warn("x", **options)


def same(flag: bool) -> None:
    options = {"stacklevel": 3} if flag else {"stacklevel": 3}
    warnings.warn("x", **options)


RATE = 2.5


def module_float() -> None:
    warnings.warn("x", stacklevel=RATE)
"#;

fn project(name: &str, targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"warn\"\ntargets = {targets}\nforbidden-callers = [\"pkg.warn.*\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/warn.py", WARN);
    p
}

/// The report of `caller` at `line` calling `target`.
fn calls(line: u64, caller: &str, target: &str) -> (u64, String) {
    (
        line,
        format!("`{caller}` calls `{target}` inside the forbidden callers of `warn`"),
    )
}

#[test]
fn a_comparison_and_the_dynamic_form_catch_every_value_out_of_range() {
    let above = "*(stacklevel>2)";
    let dynamic = "*(stacklevel=<dynamic>)";
    let p = project(
        "argument_value_ranges_issue",
        &format!("['{above}', '{dynamic}']"),
    );
    // `LEVEL + 1` is fixed, a float (`2.5`, `RATE`) and a call passing nothing match neither,
    // and mappings passing different constants on two paths pass no one constant.
    let expected = vec![
        calls(7, "constant", above),
        calls(11, "call", dynamic),
        calls(15, "computed", dynamic),
        calls(23, "fixed", above),
        calls(27, "positional", dynamic),
        calls(31, "positional_constant", above),
        calls(47, "emit", dynamic),
        calls(52, "either", dynamic),
        calls(57, "same", above),
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn an_exclusion_and_a_position_judge_constants_only() {
    for (i, target) in ["*(stacklevel!=1,2)", "*(2>=3)"].into_iter().enumerate() {
        let p = project(
            &format!("argument_value_ranges_except_{i}"),
            &format!("['{target}']"),
        );
        // Position 2 of `warnings.warn` is `stacklevel` in the stubs, by keyword too.
        let expected = vec![
            calls(7, "constant", target),
            calls(23, "fixed", target),
            calls(31, "positional_constant", target),
            calls(57, "same", target),
        ];
        assert_eq!(reports(&p), expected, "{target}");
    }
    let low = "*(stacklevel<=1)";
    let p = project("argument_value_ranges_low", &format!("['{low}']"));
    assert_eq!(reports(&p), vec![calls(19, "low", low)]);
}

#[test]
fn an_effect_boundary_forbids_the_calls_a_comparison_names() {
    let p = Project::new("argument_value_ranges_boundary");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.warn.*\"]\nforbid = [\"calls\"]\ncall-targets = [\"warnings.warn(stacklevel<2)\", \"warnings.warn(2=<dynamic>)\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/warn.py", WARN);
    let forbids = |line: u64, scope: &str, target: &str| {
        (
            line,
            format!("`{scope}` calls `{target}`, which effect boundary `quiet` forbids"),
        )
    };
    let below = "warnings.warn(stacklevel<2)";
    let dynamic = "warnings.warn(2=<dynamic>)";
    let expected = vec![
        forbids(11, "call", dynamic),
        forbids(15, "computed", dynamic),
        forbids(19, "low", below),
        forbids(27, "positional", dynamic),
        forbids(47, "emit", dynamic),
        forbids(52, "either", dynamic),
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn a_constant_another_module_rebinds_and_a_held_keyword_pass_a_dynamic_value() {
    let warn = r#"import functools
import sys
import warnings

LEVEL = 3


def plain() -> None:
    warnings.warn("x", stacklevel=LEVEL)


def shifted() -> None:
    warnings.warn("x", stacklevel=LEVEL + 1)


def emit(message: str, stacklevel: int = 2) -> None:
    print(message, stacklevel)


class Emitter:
    held = functools.partial(emit, stacklevel=len(sys.argv))


def through_partial() -> None:
    Emitter.held("x")


RATE = 2.5


def float_shifted() -> None:
    warnings.warn("x", stacklevel=RATE + 1)


def through_open(options: dict) -> None:
    Emitter.held("x", **options)
"#;
    let above = "*(stacklevel>2)";
    let dynamic = "*(stacklevel=<dynamic>)";
    let held = "pkg.warn.emit(stacklevel=<dynamic>)";
    for rebound in [false, true] {
        let p = Project::new(&format!("argument_value_ranges_rebound_{rebound}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"warn\"\ntargets = ['{above}', '{dynamic}']\nforbidden-callers = [\"pkg.warn.*\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/warn.py", warn);
        if rebound {
            p.write(
                "pkg/tune.py",
                "from pkg import warn\n\n\ndef configure() -> None:\n    warn.LEVEL = 1\n",
            );
        }
        // `LEVEL` is a constant only while no module rebinds it, a keyword a partial object
        // holds passes its value as the call making the object does (by a value heki cannot
        // bound when a mapping the call unpacks may replace it), and a float is no operand.
        let level = if rebound { dynamic } else { above };
        let expected = vec![
            calls(9, "plain", level),
            calls(13, "shifted", level),
            calls(21, "<module>", dynamic),
            calls(25, "through_partial", held),
            calls(32, "float_shifted", dynamic),
            calls(36, "through_open", held),
        ];
        assert_eq!(reports(&p), expected, "rebound: {rebound}");
    }
}
