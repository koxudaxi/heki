//! The functions a call passes to one parameter of a callable as effect-boundary scopes end to
//! end through the real binary (`MODULE:CALLABLE(PARAM)`): functions and methods named
//! directly, bound methods, `functools.partial` objects, the argument of an identity-typed
//! wrapper, lambdas and the functions a lambda's one call runs, by keyword or by position, the
//! rows a filter keeps (`MODULE:CALLABLE(PARAM, KEY="GLOB")`), and the entries that select
//! nothing.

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

    def run(self) -> None:
        print(self.results)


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


def forwarded(parser: Parser) -> None:
    print(parser.results)


def other(parser: Parser) -> None:
    print(parser.results)


def helper(parser: Parser) -> Parser:
    print(parser.results)
    return parser


def takes(results: list[int]) -> None:
    print(len(results))


class Runner:
    def __init__(self, parser: Parser) -> None:
        print(parser.results)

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

const FORWARDS: &str = "\
import functools

from pkg import steps
from pkg.model import PassSpec, late
from pkg.steps import Runner, forwarded, helper, other, takes, through_partial

FLAG = 1
RUNNERS = {}
";

/// The `EFF201` reports and warnings of a project whose `pkg/forwards.py` ends with `rows`,
/// selected by `scopes`, with the lambdas' parameters typed by `lambda_parameters` (none when
/// it is empty).
fn forwarding(
    name: &str,
    rows: &str,
    lambda_parameters: &str,
    scopes: &str,
) -> (Vec<(String, String)>, Vec<String>) {
    let p = project(name, scopes);
    let typed = if lambda_parameters.is_empty() {
        String::new()
    } else {
        format!("lambda-parameters = {lambda_parameters}\n")
    };
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = {scopes}\n{typed}read-universe = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n"
        ),
    )
    .write("pkg/forwards.py", &format!("{FORWARDS}\n{rows}"));
    reports(&p)
}

/// `pkg/forwards.py` passing `lambda` to `run`.
fn row(lambda: &str) -> String {
    format!("PASSES = (PassSpec(\"a\", run={lambda}),)\n")
}

const FORWARDS_SCOPE: &str = "[\"pkg.forwards:PassSpec(run)\"]";
const PARSER: &str = "[\"pkg.model.Parser\"]";
const STEPS_AND_PARSER: &str = "[\"pkg.steps.Steps\", \"pkg.model.Parser\"]";
const LAMBDA: (&str, &str) = ("pkg/forwards.py", "<module>.<locals>.<lambda>");

fn lambda_report() -> (String, String) {
    report(LAMBDA.0, LAMBDA.1)
}

/// A lambda whose result is one call of project functions selects them besides itself: each
/// callee reports its effects where it is defined, under its own name, as an entry naming it
/// would, and the lambda reports nothing it does not run itself. The callee is named directly or
/// through its module, a method of a parameter `lambda-parameters` types (every
/// implementation), a `functools.partial` object or an identity-typed wrapper made in the
/// lambda, given unpacked arguments or a parameter's default. Two lambdas calling one function
/// report it once.
#[test]
fn a_forwarding_lambda_selects_the_function_it_calls() {
    let forwarded = || vec![report("pkg/steps.py", "forwarded")];
    let bound = || {
        vec![
            report("pkg/steps.py", "Loud.bound"),
            report("pkg/steps.py", "Steps.bound"),
        ]
    };
    let cases = [
        (row("lambda parser: forwarded(parser)"), PARSER, forwarded()),
        (row("lambda parser: steps.forwarded(parser)"), PARSER, forwarded()),
        (row("lambda _, s: steps.forwarded(s)"), STEPS_AND_PARSER, forwarded()),
        (
            row("lambda self, s: through_partial(self, s.config)"),
            STEPS_AND_PARSER,
            vec![report("pkg/steps.py", "through_partial")],
        ),
        (row("lambda chosen, parser: chosen.bound(parser)"), STEPS_AND_PARSER, bound()),
        (row("lambda self, parser: self.bound(parser)"), STEPS_AND_PARSER, bound()),
        (
            row("lambda parser: parser.run()"),
            PARSER,
            vec![report("pkg/model.py", "Parser.run")],
        ),
        (row("lambda parser: functools.partial(forwarded)(parser)"), PARSER, forwarded()),
        (row("lambda parser: late(forwarded)(parser)"), PARSER, forwarded()),
        (row("lambda *args, **kwargs: forwarded(*args, **kwargs)"), PARSER, forwarded()),
        (
            row("lambda parser, flag=FLAG: through_partial(flag, parser)"),
            PARSER,
            vec![report("pkg/steps.py", "through_partial")],
        ),
        (
            "PASSES = (\n    PassSpec(\"a\", run=lambda parser: forwarded(parser)),\n    PassSpec(\"b\", run=lambda p: forwarded(p)),\n)\n".to_owned(),
            PARSER,
            forwarded(),
        ),
        (
            "from pkg.steps import Steps\n\nPASSES = (\n    PassSpec(\"a\", run=lambda parser: forwarded(parser)),\n    PassSpec(\"b\", run=Steps),\n)\n".to_owned(),
            PARSER,
            forwarded(),
        ),
    ];
    for (index, (rows, typed, expected)) in cases.into_iter().enumerate() {
        let name = format!("call_argument_scopes_forwarding_{index}");
        let (found, warnings) = forwarding(&name, &rows, typed, FORWARDS_SCOPE);
        assert_eq!(found, expected, "{rows}{warnings:?}");
        assert!(warnings.is_empty(), "{rows}{warnings:?}");
    }
}

/// A forwarding lambda stays a scope: what evaluating its arguments runs is its own, a read of
/// its parameter or a function called inside the arguments.
#[test]
fn a_forwarding_lambda_keeps_the_reports_of_its_own_body() {
    let cases = [
        (
            row("lambda parser: takes(parser.results)"),
            vec![lambda_report()],
        ),
        (
            row("lambda parser: forwarded(helper(parser))"),
            vec![lambda_report(), report("pkg/steps.py", "forwarded")],
        ),
    ];
    for (index, (rows, expected)) in cases.into_iter().enumerate() {
        let name = format!("call_argument_scopes_own_body_{index}");
        let (found, warnings) = forwarding(&name, &rows, PARSER, FORWARDS_SCOPE);
        assert_eq!(found, expected, "{rows}{warnings:?}");
        assert!(warnings.is_empty(), "{rows}{warnings:?}");
    }
}

/// A lambda whose result is not one call heki ties to project functions selects only itself:
/// an unresolved callee, a builtin, another lambda (whose key every lambda of the module
/// shares), a `functools.partial` object bound elsewhere, a parameter, a conditional, a class
/// constructed by name or through its module, `or`, an attribute of a call's result, or a
/// method of a parameter `lambda-parameters` does not type.
#[test]
fn lambdas_that_do_not_forward_stay_as_written() {
    let cases = [
        (row("lambda parser: RUNNERS[\"x\"](parser)"), PARSER, vec![]),
        (
            row("lambda parser: print(parser.results)"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            format!(
                "RUN = lambda parser: forwarded(parser)\n{}",
                row("lambda parser: RUN(parser)")
            ),
            PARSER,
            vec![],
        ),
        (
            format!(
                "P = functools.partial(forwarded)\n{}",
                row("lambda parser: P(parser)")
            ),
            PARSER,
            vec![lambda_report()],
        ),
        (row("lambda parser, f=forwarded: f(parser)"), PARSER, vec![]),
        (
            row("lambda parser: forwarded(parser) if parser.config else other(parser)"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            row("lambda parser: Runner(parser)"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            row("lambda parser: steps.Runner(parser)"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            row("lambda parser: forwarded(parser) or None"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            row("lambda parser: helper(parser).results"),
            PARSER,
            vec![lambda_report()],
        ),
        (
            row("lambda chosen, parser: chosen.bound(parser)"),
            PARSER,
            vec![],
        ),
        (row("lambda parser: parser.run()"), "", vec![]),
    ];
    for (index, (rows, typed, expected)) in cases.into_iter().enumerate() {
        let name = format!("call_argument_scopes_not_forwarding_{index}");
        let (found, warnings) = forwarding(&name, &rows, typed, FORWARDS_SCOPE);
        assert_eq!(found, expected, "{rows}{warnings:?}");
        assert!(warnings.is_empty(), "{rows}{warnings:?}");
    }
}

/// `<lambda>` keeps a forwarding lambda as written: its callee's effects are reported at the
/// lambda. With the plain entry too, the callee is in scope and reports them itself. A row
/// filter keeps the callees of the rows it keeps.
#[test]
fn the_lambda_suffix_keeps_forwarding_lambdas() {
    let rows = "PASSES = (\n    PassSpec(\"a\", run=lambda parser: forwarded(parser)),\n    PassSpec(\"b\", run=lambda p: other(p)),\n)\n";
    let cases = [
        (
            "[\"pkg.forwards:PassSpec(run)<lambda>\"]",
            vec![lambda_report()],
        ),
        (
            "[\"pkg.forwards:PassSpec(run)\", \"pkg.forwards:PassSpec(run)<lambda>\"]",
            vec![
                report("pkg/steps.py", "forwarded"),
                report("pkg/steps.py", "other"),
            ],
        ),
        (
            r#"['pkg.forwards:PassSpec(run, name="a")']"#,
            vec![report("pkg/steps.py", "forwarded")],
        ),
    ];
    for (index, (scopes, expected)) in cases.into_iter().enumerate() {
        let name = format!("call_argument_scopes_forwarding_suffix_{index}");
        let (found, warnings) = forwarding(&name, rows, PARSER, scopes);
        assert_eq!(found, expected, "{scopes}{warnings:?}");
        assert!(warnings.is_empty(), "{scopes}{warnings:?}");
    }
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

const ROWS: &str = "\
from pkg.model import Parser, PassSpec
from pkg.steps import by_keyword, by_position, elsewhere, generic, nested, through_late, wrapped

NAMED = \"named\"
TWICE = \"twice\"
TWICE = \"again\"


def computed() -> str:
    return \"computed\"


PASSES = (
    PassSpec(name=\"kw\", run=by_keyword),
    PassSpec(\"pos\", by_position),
    PassSpec(NAMED, run=nested),
    PassSpec(TWICE, run=generic),
    PassSpec(computed(), run=wrapped),
    PassSpec(\"lam\", run=lambda parser: print(parser.results)),
    PassSpec(\"other\", run=elsewhere),
    PassSpec(\"kw-when\", run=through_late, when=None),
)
";

/// A row filter keeps the calls passing its key a string constant the glob matches, by
/// keyword, by position, or through a module name bound once; a lambda row is kept as a
/// function row is. A name bound twice and a call's result are no constants: their rows are not
/// kept and their entries are unmatched. Each alternative of a brace group is judged by itself:
/// `{other,missing}` keeps the `other` row and warns for `missing`. A glob matching another row
/// keeps only that row (`kw` is not `kw-when`).
#[test]
fn a_row_filter_keeps_the_calls_passing_a_matching_constant() {
    let p = project(
        "call_argument_scopes_row_filter",
        r#"['pkg.rows:PassSpec(run, name="kw")', 'pkg.rows:PassSpec(run, name="pos")', 'pkg.rows:PassSpec(run, name="named")', 'pkg.rows:PassSpec(run, name="twice")', 'pkg.rows:PassSpec(run, name="computed")', 'pkg.rows:PassSpec(run, name="l*")', 'pkg.rows:PassSpec(run, name="{other,missing}")']"#,
    );
    p.write("pkg/rows.py", ROWS);
    let (found, warnings) = reports(&p);
    let mut expected = vec![
        report("pkg/steps.py", "by_keyword"),
        report("pkg/steps.py", "by_position"),
        report("pkg/steps.py", "nested"),
        report("pkg/steps.py", "elsewhere"),
        report("pkg/rows.py", "<module>.<locals>.<lambda>"),
    ];
    expected.sort();
    assert_eq!(found, expected, "{warnings:?}");
    let filtered = "names no call passing `name` a string constant the filter matches";
    for entry in [
        r#"pkg.rows:PassSpec(run, name="twice")"#,
        r#"pkg.rows:PassSpec(run, name="computed")"#,
        r#"pkg.rows:PassSpec(run, name="missing")"#,
    ] {
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&format!("`{entry}`")) && w.contains(filtered)),
            "{entry}: {warnings:?}"
        );
    }
    assert_eq!(warnings.len(), 3, "{warnings:?}");
}

/// A filter whose key or glob does not parse is a configuration error of the boundary.
#[test]
fn a_malformed_row_filter_is_a_configuration_error() {
    for (i, entry) in [
        r#"pkg.rows:PassSpec(run, name=kw)"#,
        r#"pkg.rows:PassSpec(run, 1="kw")"#,
        r#"pkg.rows:PassSpec(run, name="[kw")"#,
    ]
    .into_iter()
    .enumerate()
    {
        let p = project(
            &format!("call_argument_scopes_bad_filter_{i}"),
            &format!("['{entry}']"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{entry}: {stdout}{stderr}");
        assert!(
            stderr.contains(&format!("has the lambda scope `{entry}`")),
            "{stderr}"
        );
    }
}

/// `lambda-parameters` in the defaults table types the lambdas of the tables with a lambda or
/// call-argument scope, and a table without one leaves it out. The same key written in such a
/// table stays an error.
#[test]
fn a_defaulted_lambda_parameters_skips_the_tables_without_lambdas() {
    let p = Project::new("call_argument_scopes_defaults");
    let config = |own: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[tool.heki.effect-boundaries-defaults]\nlambda-parameters = [\"pkg.model.Parser\"]\nread-universe = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"rows\"\nscopes = ['pkg.rows:PassSpec(run, name=\"lam\")']\n\n[[tool.heki.effect-boundaries]]\nname = \"plain\"\nscopes = [\"pkg.steps.by_keyword\"]\n{own}"
        )
    };
    p.write("pyproject.toml", &config(""))
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/steps.py", STEPS)
        .write("pkg/rows.py", ROWS);
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/rows.py", "<module>.<locals>.<lambda>"),
            report("pkg/steps.py", "by_keyword"),
        ],
        "{warnings:?}"
    );
    p.write(
        "pyproject.toml",
        &config("lambda-parameters = [\"pkg.model.Parser\"]\n"),
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr
            .contains("effect-boundaries `plain` sets `lambda-parameters` but has no lambda scope"),
        "{stderr}"
    );
}

/// `self-type` is removed: in a contract table and in the defaults table it is a configuration
/// error that says what to write instead.
#[test]
fn self_type_is_a_configuration_error_naming_lambda_parameters() {
    let p = project(
        "call_argument_scopes_self_type",
        "[\"pkg.tables:PassSpec(run)\"]",
    );
    for (header, line) in [
        (
            "[[tool.heki.effect-boundaries]]\nname = \"typed\"\nscopes = [\"pkg.tables:PassSpec(run)\"]",
            "self-type = \"Parser\"",
        ),
        (
            "[tool.heki.effect-boundaries-defaults]",
            "self-type = \"Parser\"",
        ),
    ] {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n{header}\n{line}\n"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{header}: {stdout}{stderr}");
        assert!(
            stderr.contains("`self-type` is removed: write `lambda-parameters = [\"Parser\"]`"),
            "{stderr}"
        );
    }
}
