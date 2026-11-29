//! A `raise` of a class constructs it, end to end through the real binary: Python calls an
//! exception class it raises, or names as the cause of `raise ... from`, with no arguments, so
//! the contracts counting constructions (`call-owners` class targets, an effect boundary's
//! `call-targets`) see `raise Error` as they see `raise Error()`: by name, through a module, an
//! alias, a class object value, and for a builtin class. An instance is raised as it is, a value
//! heki ties to no class is not judged, the message of an `assert` is not raised, and a `raise`
//! no path reaches constructs nothing.

mod common;

use common::Project;
use serde_json::Value;

const ERRORS: &str = r#"class ParseError(Exception):
    def __init__(self, msg: str = "") -> None:
        super().__init__(msg)


class Plain(Exception):
    pass
"#;

const USE: &str = r#"from pkg import errors
from pkg.errors import ParseError, Plain

Alias = ParseError
Builtin = AssertionError


def called() -> None:
    raise ParseError("x")


def called_from(e: Exception) -> None:
    raise ParseError("x") from e


def bare() -> None:
    raise ParseError


def through_module() -> None:
    raise errors.ParseError


def through_alias() -> None:
    raise Alias


def class_object(kind: type[ParseError]) -> None:
    raise kind


def without_init() -> None:
    raise Plain


def as_cause() -> None:
    raise ValueError("x") from Plain


def builtin() -> None:
    raise AssertionError


def builtin_alias() -> None:
    raise Builtin


def instance() -> None:
    error = Plain("x")
    raise error


def parameter(exc: Exception) -> None:
    raise exc


def any_class(kind: type) -> None:
    raise kind


def cause_instance(e: ParseError) -> None:
    raise ValueError("x") from e


def asserted(ok: bool) -> None:
    assert ok, ParseError


def reraised() -> None:
    try:
        int("1")
    except ParseError:
        raise


def unreachable() -> int:
    return 1
    raise ParseError


def cause_in_loop(items: list[int], kind: type[Plain]) -> None:
    for item in items:
        if item:
            raise ValueError("x") from kind


from concurrent.futures import ThreadPoolExecutor


def library_class_object(pool: ThreadPoolExecutor) -> None:
    raise pool.BROKEN
"#;

/// `(line, column, message)` of every report of the checked project, sorted.
fn reports(p: &Project) -> Vec<(u64, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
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

fn project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{contracts}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/errors.py", ERRORS)
    .write("pkg/use.py", USE);
    p
}

#[test]
fn raising_a_class_constructs_it_for_call_owners() {
    let p = project(
        "raised_classes_call_owners",
        "[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"errors\"\ntargets = [\"pkg.errors.ParseError\", \"pkg.errors.Plain\", \"builtins.AssertionError\", \"concurrent.futures.thread.BrokenThreadPool\"]\nallowed-callers = [\"pkg.errors.*\"]\n",
    );
    let constructs = |line: u64, column: u64, func: &str, class: &str| {
        (
            line,
            column,
            format!("`{func}` constructs `pkg.errors.{class}` outside the call owners of `errors`"),
        )
    };
    let calls = |line: u64, column: u64, func: &str| {
        (
            line,
            column,
            format!("`{func}` calls `builtins.AssertionError` outside the call owners of `errors`"),
        )
    };
    let mut expected = vec![
        constructs(9, 11, "called", "ParseError"),
        constructs(13, 11, "called_from", "ParseError"),
        constructs(17, 11, "bare", "ParseError"),
        constructs(21, 11, "through_module", "ParseError"),
        constructs(25, 11, "through_alias", "ParseError"),
        // A parameter has no expression of its own: the report is at the statement.
        constructs(29, 5, "class_object", "ParseError"),
        constructs(33, 11, "without_init", "Plain"),
        constructs(37, 32, "as_cause", "Plain"),
        calls(41, 11, "builtin"),
        calls(45, 11, "builtin_alias"),
        // The instance is constructed where it is made, not where it is raised.
        constructs(49, 13, "instance", "Plain"),
        // None in `unreachable`: a `raise` no path reaches constructs nothing.
        // A cause a loop carries to the statement: at the statement, as for a parameter.
        constructs(84, 13, "cause_in_loop", "Plain"),
        // The class object a library attribute holds (`type[BrokenThreadPool]`).
        (
            91,
            11,
            "`library_class_object` calls `concurrent.futures.thread.BrokenThreadPool` outside \
             the call owners of `errors`"
                .to_owned(),
        ),
    ];
    expected.sort();
    assert_eq!(reports(&p), expected);
}

#[test]
fn raising_a_class_constructs_it_for_an_effect_boundary() {
    let p = project(
        "raised_classes_boundary",
        "[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.use.bare\", \"pkg.use.as_cause\", \"pkg.use.parameter\", \"pkg.use.any_class\", \"pkg.use.asserted\", \"pkg.use.reraised\"]\nforbid = [\"calls\"]\ncall-targets = [\"pkg.errors.ParseError\", \"pkg.errors.Plain\"]\n",
    );
    let lines: Vec<u64> = reports(&p).iter().map(|(line, _, _)| *line).collect();
    assert_eq!(lines, vec![17, 37]);
}
