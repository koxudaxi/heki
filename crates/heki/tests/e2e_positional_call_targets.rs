//! Call targets naming a constant by position (`builtins.str.split("#")`, `*(0="#")`), end to
//! end through the real binary: a position binds the parameter the callee's signature has there
//! where heki knows it (a project function, a library function's stubs), so a constant passed by
//! position and one passed by keyword to that parameter match the same target.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, message)` of every report of `p` in `pkg/refs.py`, sorted.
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

const REFS: &str = r##"from collections.abc import Callable


def positional(reference: str) -> str:
    return reference.split("#")[0]


def keyword(reference: str) -> str:
    return reference.split(sep="#")[0]


def through_class(reference: str) -> list[str]:
    return str.split(reference, "#")


def other_constant(reference: str) -> list[str]:
    return reference.split("/")


def no_constant(reference: str) -> list[str]:
    return reference.split()


def head(reference: str) -> str:
    return reference.partition("#")[0]


def head_keyword(reference: str) -> object:
    return reference.partition(sep="#")


def unknown(factory: Callable[..., object], reference: str) -> object:
    return factory("#", reference)


def second(factory: Callable[..., object], reference: str) -> object:
    return factory(reference, "#")


def project(reference: str) -> list[str]:
    return cut(reference, sep="#")


def cut(text: str, sep: str = "/") -> list[str]:
    return [text]


def printed() -> None:
    print("#")
    print("x", sep="#")


def bound_method(reference: str) -> list[str]:
    split = reference.split
    return split("#")
"##;

fn project(name: &str, targets: &str) -> Project {
    project_of(name, targets, REFS)
}

fn project_of(name: &str, targets: &str, refs: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"hash\"\ntargets = {targets}\nforbidden-callers = [\"pkg.refs.*\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/refs.py", refs);
    p
}

/// The report of `caller` at `line` calling `target`.
fn calls(line: u64, caller: &str, target: &str) -> (u64, String) {
    (
        line,
        format!("`{caller}` calls `{target}` inside the forbidden callers of `hash`"),
    )
}

#[test]
fn a_library_position_and_its_keyword_match_the_same_target() {
    for (i, (split, partition)) in [
        (
            r##"builtins.str.split("#")"##,
            r##"builtins.str.partition("#")"##,
        ),
        (
            r##"builtins.str.split(sep="#")"##,
            r##"builtins.str.partition(0="#")"##,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let targets = format!("['{split}', '{partition}']");
        let p = project(&format!("positional_call_targets_library_{i}"), &targets);
        // Another constant, no constant, and a keyword naming the positional-only `sep` of
        // `str.partition` (which raises `TypeError`) are no match.
        let expected = vec![
            calls(5, "positional", split),
            calls(9, "keyword", split),
            calls(13, "through_class", split),
            calls(25, "head", partition),
            calls(55, "bound_method", split),
        ];
        assert_eq!(reports(&p), expected, "{targets}");
    }
}

#[test]
fn a_position_after_a_bare_glob_names_every_callee() {
    let first = r##"*(0="#")"##;
    let p = project("positional_call_targets_any", &format!("['{first}']"));
    // A callee heki knows no signature of (`factory`) passes the position written, and a
    // position past the named parameters is in `*args` (`print("#")`).
    let expected = vec![
        calls(5, "positional", first),
        calls(9, "keyword", first),
        calls(13, "through_class", first),
        calls(25, "head", first),
        calls(33, "unknown", first),
        calls(49, "printed", first),
        calls(55, "bound_method", first),
    ];
    assert_eq!(reports(&p), expected);
    let second = r##"*(1="#")"##;
    let p = project("positional_call_targets_second", &format!("['{second}']"));
    // `cut(reference, sep="#")` binds `sep`, the project function's second parameter; the
    // report names the function called.
    assert_eq!(
        reports(&p),
        vec![
            calls(37, "second", second),
            calls(41, "project", r##"pkg.refs.cut(1="#")"##)
        ]
    );
}

#[test]
fn a_parameter_after_a_bare_glob_is_bound_by_position_too() {
    let sep = r##"*(sep="#")"##;
    let p = project("positional_call_targets_any_keyword", &format!("['{sep}']"));
    // `sep` of `print` is keyword-only: only the keyword binds it.
    let expected = vec![
        calls(5, "positional", sep),
        calls(9, "keyword", sep),
        calls(13, "through_class", sep),
        calls(25, "head", sep),
        calls(41, "project", r##"pkg.refs.cut(sep="#")"##),
        calls(50, "printed", sep),
        calls(55, "bound_method", sep),
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn a_project_function_position_and_its_keyword_match_the_same_target() {
    let target = r##"pkg.refs.cut(1="#")"##;
    let p = project("positional_call_targets_project", &format!("['{target}']"));
    assert_eq!(reports(&p), vec![calls(41, "project", target)]);
}

#[test]
fn a_parameter_bound_twice_binds_no_constant_of_a_library_call() {
    // `sep` is passed twice, by a mapping or by position and keyword, so the call raises
    // `TypeError` and no value is passed for it, whereas the mapping alone binds `sep`.
    let refs = r##"def repeated_keyword(reference: str) -> list[str]:
    extra = {"sep": "#"}
    return reference.split(sep="#", **extra)


def unpacked_keyword(reference: str) -> list[str]:
    extra = {"sep": "#"}
    return reference.split(**extra)


def position_and_keyword(reference: str) -> list[str]:
    return reference.split("#", sep="#")
"##;
    let targets = [
        r##"builtins.str.split(sep="#")"##,
        r##"builtins.str.split("#")"##,
    ];
    for (i, target) in targets.into_iter().enumerate() {
        let p = project_of(
            &format!("positional_call_targets_repeated_{i}"),
            &format!("['{target}']"),
            refs,
        );
        assert_eq!(
            reports(&p),
            vec![calls(8, "unpacked_keyword", target)],
            "{target}"
        );
    }
}
