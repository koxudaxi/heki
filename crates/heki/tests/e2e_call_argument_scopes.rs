//! The functions a call passes to one parameter of a callable as effect-boundary scopes end to
//! end through the real binary (`MODULE:CALLABLE(PARAM)`): functions and methods named
//! directly, bound methods, `functools.partial` objects, the argument of an identity-typed
//! wrapper, and lambdas, by keyword or by position, and the entries that select nothing.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = "\
from collections.abc import Callable
from dataclasses import dataclass
from typing import Generic, ParamSpec, TypeVar, dataclass_transform

P = TypeVar(\"P\")
Q = ParamSpec(\"Q\")
R = TypeVar(\"R\")


class Parser:
    config: int = 0
    results: list[int] = []


@dataclass(frozen=True)
class PassSpec(Generic[P]):
    name: str
    run: Callable[[P], None]
    when: Callable[[P], bool] | None = None


@dataclass_transform(frozen_default=True)
def record(cls):
    return dataclass(frozen=True)(cls)


@record
class Step:
    name: str
    run: Callable[[Parser], None]


def late(function: Callable[Q, R]) -> Callable[Q, R]:
    return function


def wrap(function: Callable[..., None]) -> Callable[..., None]:
    return function
";

const STEPS: &str = "\
from pkg.model import Parser


def by_keyword(parser: Parser) -> None:
    print(parser.results)


def by_position(parser: Parser) -> None:
    print(parser.results)


def through_late(parser: Parser) -> None:
    print(parser.results)


def through_partial(flag: int, parser: Parser) -> None:
    print(parser.results)


def nested(parser: Parser) -> None:
    print(parser.results)


def generic(parser: Parser) -> None:
    print(parser.results)


def wrapped(parser: Parser) -> None:
    print(parser.results)


def gate(parser: Parser) -> bool:
    return bool(parser.results)


def elsewhere(parser: Parser) -> None:
    print(parser.results)


class Steps:
    def build(self, parser: Parser) -> None:
        print(parser.results)

    def bound(self, parser: Parser) -> None:
        print(parser.results)


class Loud(Steps):
    def bound(self, parser: Parser) -> None:
        print(len(parser.results))

";

const TABLES: &str = "\
import functools

from pkg import steps
from pkg.model import Parser, PassSpec, Step, late, wrap
from pkg.steps import Steps, by_keyword, by_position, gate, generic, nested, through_late, through_partial, wrapped

PASSES = (
    PassSpec(\"a\", run=by_keyword, when=gate),
    Step(\"b\", by_position),
    PassSpec(\"c\", late(through_late)),
    PassSpec(\"d\", run=functools.partial(through_partial, 1)),
    (\"segment\", (PassSpec(\"e\", run=nested),)),
    PassSpec[Parser](\"f\", run=generic),
    PassSpec(\"g\", run=steps.Steps.build),
    PassSpec(\"i\", run=wrap(wrapped)),
    PassSpec(\"j\", run=lambda parser: print(parser.results)),
)


def table(chosen: Steps):
    return (PassSpec(\"h\", run=chosen.bound),)
";

const ELSEWHERE: &str = "\
from pkg.model import PassSpec
from pkg.steps import elsewhere

PASSES = (PassSpec(\"o\", run=elsewhere),)
";

const OTHER: &str = "\
import functools

from pkg.model import PassSpec, wrap
from pkg.steps import Steps, by_keyword, wrapped

RUNNERS = {}

PASSES = (
    PassSpec(\"w\", run=wrap(wrapped), when=by_keyword),
    PassSpec(\"x\", run=RUNNERS[\"x\"]),
    PassSpec(\"y\", run=Steps),
    PassSpec(\"z\", run=functools.cache(wrapped)),
)
";

const MISSHAPED: &str = "\
from pkg.model import PassSpec, late
from pkg.steps import wrapped

PASSES = (
    PassSpec(\"p\", run=late(wrapped, 1)),
    PassSpec(\"q\", run=late(function=wrapped, tag=1)),
)
";

fn project(name: &str, scopes: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = {scopes}\nlambda-parameters = [\"pkg.model.Parser\"]\nread-universe = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/steps.py", STEPS)
    .write("pkg/tables.py", TABLES)
    .write("pkg/elsewhere.py", ELSEWHERE)
    .write("pkg/other.py", OTHER)
    .write("pkg/misshaped.py", MISSHAPED);
    p
}

/// `(path, qualname)` of every `EFF201` report, sorted, and the run's warnings.
fn reports(p: &Project) -> (Vec<(String, String)>, Vec<String>) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, String)> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (text("path"), text("qualname"))
        })
        .collect();
    out.sort();
    let warnings = (stderr.lines())
        .filter(|l| l.starts_with("warning: "))
        .map(str::to_owned)
        .collect();
    (out, warnings)
}

fn report(path: &str, qualname: &str) -> (String, String) {
    (path.to_owned(), qualname.to_owned())
}

/// A function passed by keyword, by position to a `dataclass_transform` record, through an
/// identity-typed wrapper, through `functools.partial`, inside a nested display, through a
/// subscript of the class, a method named through its class, a bound method (every
/// implementation the receiver's declared class may run), and a lambda are scopes, each
/// reported where it is defined. The function passed to another parameter, the argument of a
/// wrapper not typed as identity, and the same call in another module are not.
#[test]
fn the_functions_a_call_passes_are_scopes() {
    let p = project(
        "call_argument_scopes",
        "[\"pkg.tables:PassSpec(run)\", \"pkg.tables:Step(run)\"]",
    );
    let (found, warnings) = reports(&p);
    let mut expected = vec![
        report("pkg/steps.py", "by_keyword"),
        report("pkg/steps.py", "by_position"),
        report("pkg/steps.py", "through_late"),
        report("pkg/steps.py", "through_partial"),
        report("pkg/steps.py", "nested"),
        report("pkg/steps.py", "generic"),
        report("pkg/steps.py", "Steps.build"),
        report("pkg/steps.py", "Steps.bound"),
        report("pkg/steps.py", "Loud.bound"),
        report("pkg/tables.py", "<module>.<locals>.<lambda>"),
    ];
    expected.sort();
    assert_eq!(found, expected, "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

const QUALIFIED: &str = "\
from pkg import model
from pkg.model import Parser, PassSpec

PASSES = (
    PassSpec(\"m\", run=model.late(by_module)),
    PassSpec(\"n\", run=model.late(function=by_module_keyword)),
    PassSpec(\"o\", run=model.wrap(not_identity)),
)


def by_module(parser: Parser) -> None:
    print(parser.results)


def by_module_keyword(parser: Parser) -> None:
    print(parser.results)


def not_identity(parser: Parser) -> None:
    print(parser.results)
";

const FACTORIES: &str = "\
from collections.abc import Callable

from pkg.model import Parser, PassSpec

PASSES = (
    PassSpec(\"a\", run=callback_factory),
    PassSpec(\"b\", run=lambda_factory),
)


def callback_factory(parser: Parser) -> Callable[[Parser], None]:
    def callback(other: Parser) -> None:
        print(other.results)

    return callback


def lambda_factory(parser: Parser) -> Callable[[Parser], int]:
    return lambda other: len(parser.results)
";

/// An identity-typed wrapper called through its module (`model.late(f)`) passes its argument on
/// as one called by name does, by position and by keyword. A wrapper not typed as identity,
/// called the same way, does not.
#[test]
fn a_wrapper_called_through_its_module_is_seen_through() {
    let p = project(
        "call_argument_scopes_module_wrapper",
        "[\"pkg.qualified:PassSpec(run)\"]",
    );
    p.write("pkg/qualified.py", QUALIFIED);
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/qualified.py", "by_module"),
            report("pkg/qualified.py", "by_module_keyword"),
        ],
        "{warnings:?}"
    );
}

/// A function a call passes covers the functions and lambdas defined in it, as a scope entry
/// naming the function does: a factory's inner callback is in scope although the factory never
/// calls it.
#[test]
fn the_functions_defined_in_a_passed_function_are_in_scope() {
    let p = project(
        "call_argument_scopes_factories",
        "[\"pkg.factories:PassSpec(run)\"]",
    );
    p.write("pkg/factories.py", FACTORIES);
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/factories.py", "callback_factory.<locals>.callback"),
            report("pkg/factories.py", "lambda_factory.<locals>.<lambda>"),
        ],
        "{warnings:?}"
    );
}

/// `<lambda>` keeps the lambdas among the functions passed there: a name passed there is no
/// scope, and an entry whose calls pass only names selects nothing.
#[test]
fn the_lambda_suffix_keeps_the_lambdas() {
    let p = project(
        "call_argument_scopes_lambdas",
        "[\"pkg.tables:PassSpec(run)<lambda>\", \"pkg.elsewhere:PassSpec(run)<lambda>\"]",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![report("pkg/tables.py", "<module>.<locals>.<lambda>")],
        "{warnings:?}"
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("`scopes` entry `pkg.elsewhere:PassSpec(run)<lambda>` of")
            && warnings[0].ends_with("names no lambda in the analyzed files"),
        "{warnings:?}"
    );
}

/// An entry selects nothing when the module makes no such call, when no call passes anything to
/// the parameter, or when what the calls pass there is no function heki can tie: the warning
/// says which, and the functions passed to another parameter stay out of the scope.
#[test]
fn an_entry_selecting_no_function_is_unmatched() {
    let p = project(
        "call_argument_scopes_unmatched",
        "[\"pkg.other:PassSpec(run)\", \"pkg.elsewhere:PassSpec(when)\", \"pkg.other:Missing(run)\", \"pkg.elsewhere:PassSpec(run)\"]",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![report("pkg/steps.py", "elsewhere")],
        "{warnings:?}"
    );
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    for (entry, names_no) in [
        (
            "pkg.other:PassSpec(run)",
            "function heki can tie to the values passed there (4 untied)",
        ),
        (
            "pkg.elsewhere:PassSpec(when)",
            "function or lambda passed there",
        ),
        ("pkg.other:Missing(run)", "function or lambda passed there"),
    ] {
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&format!("`scopes` entry `{entry}` of"))
                    && w.ends_with(&format!("names no {names_no} in the analyzed files"))),
            "{entry}: {warnings:?}"
        );
    }
}

/// An identity-typed wrapper is seen through only when the call passes it its one argument: a
/// call with a second argument, by position or by keyword, passes on nothing heki can tie.
#[test]
fn a_wrapper_called_with_another_argument_shape_is_not_seen_through() {
    let p = project(
        "call_argument_scopes_wrapper_shapes",
        "[\"pkg.misshaped:PassSpec(run)\"]",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(found, Vec::new(), "{warnings:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("`scopes` entry `pkg.misshaped:PassSpec(run)` of")
            && warnings[0].ends_with(
                "names no function heki can tie to the values passed there (2 untied) in the analyzed files"
            ),
        "{warnings:?}"
    );
}

/// A function passed twice in the tables, once to the scope's parameter and once to another,
/// is a scope; one passed to another parameter only is not.
#[test]
fn a_function_passed_to_another_parameter_is_no_scope() {
    let p = project(
        "call_argument_scopes_other_parameter",
        "[\"pkg.other:PassSpec(when)\"]",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![report("pkg/steps.py", "by_keyword")],
        "{warnings:?}"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}
