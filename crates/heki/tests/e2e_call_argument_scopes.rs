//! The functions the calls of a callable pass to one of its parameters as effect-boundary scopes
//! end to end through the real binary (`{ passed-to = "pkg.model.PassSpec", parameter = "run" }`):
//! functions and methods named directly, bound methods, `functools.partial` objects, the
//! argument of an identity-typed wrapper, lambdas and the functions a lambda's one call runs, by
//! keyword or by position, in every module.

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

/// The functions passed to `run` of `PassSpec`.
const RUN_SCOPE: &str = "[{ passed-to = \"pkg.model.PassSpec\", parameter = \"run\" }]";

/// The modules of the tables, each making calls of `PassSpec` or `Step`.
const TABLE_MODULES: [(&str, &str); 4] = [
    ("pkg/tables.py", TABLES),
    ("pkg/elsewhere.py", ELSEWHERE),
    ("pkg/other.py", OTHER),
    ("pkg/misshaped.py", MISSHAPED),
];

/// The `lambda-parameters` tables typing with `classes` the lambdas each passed-to table of
/// `scopes` selects.
fn typed(scopes: &str, classes: &str) -> String {
    let scopes: toml::Table = toml::from_str(&format!("scopes = {scopes}")).unwrap();
    (scopes["scopes"].as_array().unwrap().iter())
        .filter_map(toml::Value::as_table)
        .map(|t| {
            let (passed_to, parameter) = (&t["passed-to"], &t["parameter"]);
            format!("\n[[tool.heki.lambda-parameters]]\npassed-to = {passed_to}\nparameter = {parameter}\nclasses = {classes}\n")
        })
        .collect()
}

/// The warning of the `lambda-parameters` table at `line` typing the lambdas passed to
/// `parameter` of `passed_to`, when the calls pass none there.
fn no_lambda(passed_to: &str, parameter: &str, line: u32) -> String {
    format!(
        "warning: `lambda-parameters` table `{{ passed-to = \"{passed_to}\", parameter = \"{parameter}\" }}` (at pyproject.toml:{line}) names no lambda passed there in the analyzed files"
    )
}

/// A project of the model, the steps and `modules`, judged by a boundary of `scopes`.
fn project(name: &str, scopes: &str, modules: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    let typed = typed(scopes, PARSER);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = {scopes}\nforbid-reads = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n{typed}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/steps.py", STEPS);
    for (path, text) in modules {
        p.write(path, text);
    }
    p
}

/// `(path, qualname)` of every `EFF201` report, sorted, and the run's warnings and errors.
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
        .filter(|l| l.starts_with("warning: ") || l.starts_with("error: "))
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
/// implementation the receiver's declared class may run), a lambda, and a function the call of
/// another module passes (`elsewhere`) are scopes, each reported where it is defined. The
/// function passed to another parameter, the argument of a wrapper not typed as identity, and
/// the values heki cannot tie to a function (`pkg.other`, `pkg.misshaped`) are not. The calls of
/// `Step` pass it no lambda, so the `lambda-parameters` table of its `run` types nothing.
#[test]
fn the_functions_a_call_passes_are_scopes() {
    let p = project(
        "call_argument_scopes",
        "[{ passed-to = \"pkg.model.PassSpec\", parameter = \"run\" }, { passed-to = \"pkg.model.Step\", parameter = \"run\" }]",
        &TABLE_MODULES,
    );
    let (found, warnings) = reports(&p);
    let mut expected = vec![
        report("pkg/steps.py", "by_keyword"),
        report("pkg/steps.py", "elsewhere"),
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
    assert_eq!(warnings, [no_lambda("pkg.model.Step", "run", 18)]);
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
/// selected by `scopes`, with the lambdas' parameters typed by the classes `lambda_parameters`
/// (none when it is empty).
fn forwarding(
    name: &str,
    rows: &str,
    lambda_parameters: &str,
    scopes: &str,
) -> (Vec<(String, String)>, Vec<String>) {
    let p = project(name, scopes, &[]);
    let typed = if lambda_parameters.is_empty() {
        String::new()
    } else {
        typed(scopes, lambda_parameters)
    };
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = {scopes}\nforbid-reads = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n{typed}"
        ),
    )
    .write("pkg/forwards.py", &format!("{FORWARDS}\n{rows}"));
    reports(&p)
}

/// `pkg/forwards.py` passing `lambda` to `run`.
fn row(lambda: &str) -> String {
    format!("PASSES = (PassSpec(\"a\", run={lambda}),)\n")
}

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
/// report it once, two calling two functions select both.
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
        (
            "PASSES = (\n    PassSpec(\"a\", run=lambda parser: forwarded(parser)),\n    PassSpec(\"b\", run=lambda p: other(p)),\n)\n".to_owned(),
            PARSER,
            vec![
                report("pkg/steps.py", "forwarded"),
                report("pkg/steps.py", "other"),
            ],
        ),
    ];
    for (index, (rows, typed, expected)) in cases.into_iter().enumerate() {
        let name = format!("call_argument_scopes_forwarding_{index}");
        let (found, warnings) = forwarding(&name, &rows, typed, RUN_SCOPE);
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
        let (found, warnings) = forwarding(&name, &rows, PARSER, RUN_SCOPE);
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
        let (found, warnings) = forwarding(&name, &rows, typed, RUN_SCOPE);
        assert_eq!(found, expected, "{rows}{warnings:?}");
        assert!(warnings.is_empty(), "{rows}{warnings:?}");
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
        RUN_SCOPE,
        &[("pkg/qualified.py", QUALIFIED)],
    );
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
        RUN_SCOPE,
        &[("pkg/factories.py", FACTORIES)],
    );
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

/// An identity-typed wrapper is seen through only when the call passes it its one argument: a
/// call with a second argument, by position or by keyword, passes on nothing heki can tie, so
/// `wrapped` is no scope and the table selects nothing, nor does the `lambda-parameters` table
/// naming the same parameter, which no lambda is passed to.
#[test]
fn a_wrapper_called_with_another_argument_shape_is_not_seen_through() {
    let p = project(
        "call_argument_scopes_wrapper_shapes",
        RUN_SCOPE,
        &[("pkg/misshaped.py", MISSHAPED)],
    );
    let (found, warnings) = reports(&p);
    assert_eq!(found, Vec::new(), "{warnings:?}");
    let untied = "names no function heki can tie to the values passed there (2 untied) in the analyzed files";
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    // The `scopes` table selects nothing: an error.
    assert!(warnings[0].starts_with("error: "), "{warnings:?}");
    assert!(warnings[0].ends_with(untied), "{warnings:?}");
    assert_eq!(warnings[1], no_lambda("pkg.model.PassSpec", "run", 13));
}

/// A function passed twice in the tables, once to the scope's parameter and once to another
/// (`by_keyword`: `run` in `pkg.tables`, `when` in `pkg.other`), is a scope, as is `gate`. The
/// functions passed to another parameter only are not. No lambda is passed as `when`, so its
/// `lambda-parameters` table types nothing.
#[test]
fn a_function_passed_to_another_parameter_is_no_scope() {
    let p = project(
        "call_argument_scopes_other_parameter",
        "[{ passed-to = \"pkg.model.PassSpec\", parameter = \"when\" }]",
        &TABLE_MODULES,
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/steps.py", "by_keyword"),
            report("pkg/steps.py", "gate"),
        ],
        "{warnings:?}"
    );
    assert_eq!(warnings, [no_lambda("pkg.model.PassSpec", "when", 13)]);
}

const LAMBDA_ROW: &str = "\
from pkg.model import PassSpec

PASSES = (PassSpec(\"lam\", run=lambda parser: print(parser.results)),)
";

const JOINED: &str = "\
from collections.abc import Callable

from pkg.model import Parser, PassSpec


def register(callback: Callable[[Parser], None]) -> None:
    callback(Parser())


def by_annotation(debug: bool) -> None:
    callback = (lambda parser: print(parser.results)) if debug else (lambda parser: print(parser.config))
    register(callback)


def named(parser: Parser) -> None:
    print(parser.results)


def by_mixed(debug: bool) -> None:
    callback = (lambda parser: print(parser.config)) if debug else named
    register(callback)


def by_table(debug: bool) -> PassSpec[Parser]:
    run = (lambda parser: print(parser.results)) if debug else (lambda parser: print(parser.config))
    return PassSpec(\"joined\", run=run)
";

/// A lambda that reaches a call through a conditional expression is the argument of the call: the
/// annotation of the callable's parameter (`Callable[[Parser], None]`) and a `lambda-parameters`
/// table type its parameter as they type a lambda passed directly, so the read of `results` in
/// either lambda is judged. The lambda reading the allowed `config` is not reported, and a named function joined with
/// a lambda (`by_mixed`) is still a scope.
#[test]
fn a_lambda_joined_by_a_conditional_expression_is_typed_by_the_parameter_it_is_passed_to() {
    let p = project(
        "call_argument_scopes_joined",
        "[{ passed-to = \"pkg.joined.register\", parameter = \"callback\" }, { passed-to = \"pkg.model.PassSpec\", parameter = \"run\" }]",
        &[("pkg/joined.py", JOINED)],
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/joined.py", "by_annotation.<locals>.<lambda>"),
            report("pkg/joined.py", "by_table.<locals>.<lambda>"),
            report("pkg/joined.py", "named"),
        ],
        "{warnings:?}"
    );
    // Without the tables, the annotation alone types the lambda passed to `register`.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = [{ passed-to = \"pkg.joined.register\", parameter = \"callback\" }]\nforbid-reads = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/joined.py", "by_annotation.<locals>.<lambda>"),
            report("pkg/joined.py", "named"),
        ],
        "{warnings:?}"
    );
}

/// A `lambda-parameters` table types the lambdas of a boundary that takes its read entries from
/// the defaults table, and a boundary over a named function beside it is judged as before.
#[test]
fn lambda_parameters_type_the_lambdas_beside_defaulted_boundaries() {
    let p = Project::new("call_argument_scopes_defaults");
    let typed = typed(RUN_SCOPE, PARSER);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[tool.heki.effect-boundaries-defaults]\nforbid-reads = [\"pkg.model.Parser.*\"]\nallow-reads = [\"pkg.model.Parser.config\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"rows\"\nscopes = {RUN_SCOPE}\n\n[[tool.heki.effect-boundaries]]\nname = \"plain\"\nscopes = [\"pkg.steps.by_keyword\"]\n{typed}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/steps.py", STEPS)
    .write("pkg/rows.py", LAMBDA_ROW);
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        vec![
            report("pkg/rows.py", "<module>.<locals>.<lambda>"),
            report("pkg/steps.py", "by_keyword"),
        ],
        "{warnings:?}"
    );
}

/// `self-type` is removed: in a contract table and in the defaults table it is a configuration
/// error that shows the `lambda-parameters` table to write instead, for the boundary's passed-to
/// table, else with the keys to fill in.
#[test]
fn self_type_is_a_configuration_error_naming_lambda_parameters() {
    let p = project("call_argument_scopes_self_type", RUN_SCOPE, &TABLE_MODULES);
    for (header, table) in [
        (
            "[[tool.heki.effect-boundaries]]\nname = \"typed\"\nscopes = [{ passed-to = \"pkg.model.PassSpec\", parameter = \"run\" }]",
            "`[[tool.heki.lambda-parameters]]` with `passed-to = \"pkg.model.PassSpec\"`, `parameter = \"run\"`, and `classes = [\"Parser\"]`",
        ),
        (
            "[tool.heki.effect-boundaries-defaults]",
            "`[[tool.heki.lambda-parameters]]` with `passed-to` and `parameter` naming the callable and the parameter the lambdas are passed to, and `classes` the classes of their parameters",
        ),
    ] {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n{header}\nself-type = \"Parser\"\n"),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{header}: {stdout}{stderr}");
        let expected = [
            "  = help: `self-type` is removed: list the class in `classes` of a `lambda-parameters` table, whose first entry types the first parameter".to_owned(),
            format!("  = help: {table}"),
        ];
        assert!(stderr.contains(&expected.join("\n")), "{stderr}");
    }
}
