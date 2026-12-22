//! Lambdas passed to one parameter of a callable as effect-boundary scopes end to end through
//! the real binary (`{ passed-to = "pkg.specs.PassSpec", parameter = "when" }`), and every
//! parameter of a lambda passed where the parameter is annotated `Callable[[A, B], R]` typed by
//! position: a dataclass or `NamedTuple` field, an `__init__` parameter, a function parameter,
//! in the module or another.

mod common;

use common::Project;
use serde_json::Value;

const ISSUE: &str = "\
from collections.abc import Callable
from dataclasses import dataclass

class Options:
    flag = True

class Parser:
    config = Options()
    results: list[int] = []

class State:
    with_import: bool = True
    models: list[int] = []

@dataclass(frozen=True)
class PassSpec:
    name: str
    run: Callable[[Parser, State], object]
    when: Callable[[Parser, State], bool] | None = None

def run_pass(parser: Parser, state: State) -> None:
    parser.results.append(len(state.models))

PASSES: tuple[PassSpec, ...] = (
    PassSpec(\"option\", lambda self, s: run_pass(self, s), when=lambda self, _: self.config.flag),
    PassSpec(\"fact\", lambda self, s: run_pass(self, s), when=lambda self, _: bool(self.results)),
    PassSpec(\"state_option\", lambda self, s: run_pass(self, s), when=lambda _, state: state.with_import),
    PassSpec(\"state_fact\", lambda self, s: run_pass(self, s), when=lambda _, state: bool(state.models)),
)
";

const SPECS: &str = "\
from collections.abc import Callable
from dataclasses import dataclass
from typing import NamedTuple, Optional


class Options:
    flag = True


class Parser:
    config = Options()
    results: list[int] = []


class State:
    with_import: bool = True
    models: list[int] = []


class Other:
    results: list[int] = []


@dataclass(frozen=True)
class PassSpec:
    name: str
    run: Callable[[Parser, State], object]
    when: Callable[[Parser, State], bool] | None = None


@dataclass(frozen=True)
class Swapped(PassSpec):
    when: Callable[[State, Parser], bool] | None = None


class Step(NamedTuple):
    name: str
    when: Callable[[Parser, State], bool]


class Hook:
    def __init__(self, name: str, when: Optional[Callable[[Parser, State], bool]] = None) -> None:
        self.name = name
        self.when = when


def register(name: str, when: \"Callable[[Parser, State], bool]\") -> None:
    pass


def plain(name, when=None):
    pass


def loose(name: str, when: Callable[..., bool]) -> None:
    pass


def register_both(first: \"Callable[[Parser], bool]\", second: \"Callable[[State], bool]\") -> None:
    pass
";

const USES: &str = "\
import pkg.specs
from pkg import specs
from pkg.specs import Hook, Other, PassSpec, Step, Swapped, loose, plain, register, register_both

PASSES = [
    PassSpec(\"a\", lambda self, s: bool(self.results), lambda self, _: bool(self.results)),
    Step(\"b\", lambda _, state: bool(state.models)),
    specs.PassSpec(\"e\", run=lambda self, _: bool(self.results), when=lambda _, state: bool(state.models)),
    plain(\"f\", when=lambda self, _: bool(self.results)),
    loose(\"g\", lambda self, _: bool(self.results)),
    Swapped(\"s\", print, lambda state, _: bool(state.models)),
]


def build():
    register(\"c\", lambda self, _: bool(self.results))
    register(\"c2\", when=lambda _, state: bool(state.models))
    return Hook(\"d\", when=lambda _, state: bool(state.models))


def reused():
    gate = lambda self, _: bool(self.results)
    gate(Other(), None)
    return PassSpec(\"x\", print, when=gate)


def twice():
    gate = lambda value: bool(value.results)
    register_both(gate, gate)
    specs.register_both(gate, gate)
    return register_both(first=gate, second=gate)


def both():
    gate = lambda self, _: bool(self.results)
    return PassSpec(\"y\", gate, when=gate)


def extra():
    pkg.specs.Swapped(\"t\", print, lambda state, _: bool(state.models))
    return plain(\"z\", None, lambda self, _: bool(self.results))


def local_callee(spec):
    return spec(\"w\", print, lambda self, _: bool(self.results))


def deep():
    a0 = specs.PassSpec
    a1 = a0.x
    a2 = a1.x
    a3 = a2.x
    a4 = a3.x
    a5 = a4.x
    a6 = a5.x
    a7 = a6.x
    a8 = a7.x
    a9 = a8.x
    a10 = a9.x
    a11 = a10.x
    a12 = a11.x
    a13 = a12.x
    a14 = a13.x
    a15 = a14.x
    a16 = a15.x
    a17 = a16.x
    return a17(\"v\", print, lambda self, _: bool(self.results))
";

/// A passed-to table of `scopes`: what the calls pass to `parameter` of `callable`.
fn passed(callable: &str, parameter: &str) -> String {
    format!("{{ passed-to = \"{callable}\", parameter = \"{parameter}\" }}")
}

/// `scopes` of the passed-to tables `tables`, each a callable and its parameter.
fn scopes(tables: &[(&str, &str)]) -> String {
    let tables: Vec<String> = tables.iter().map(|(c, p)| passed(c, p)).collect();
    format!("[{}]", tables.join(", "))
}

fn config(scopes: &str, extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = {scopes}\nforbid-reads = [\"Parser.*\", \"State.*\", \"Other.*\"]\nallow-reads = [\"Parser.config\", \"State.with_import\"]\n{extra}"
    )
}

fn project(name: &str, files: &[(&str, &str)], config: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// `(line, target, sites)` of every `EFF201` report, sorted.
fn reports(p: &Project) -> Vec<(u64, String, u64)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String, u64)> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let (line, sites) = (
                d["line"].as_u64().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            );
            (line, d["target"].as_str().unwrap().to_owned(), sites)
        })
        .collect();
    out.sort();
    out
}

fn read(line: u64, target: &str, sites: u64) -> (u64, String, u64) {
    (line, format!("gate:reads:{target}"), sites)
}

/// The issue's module: the `when` gates are judged, each parameter typed from the field's
/// `Callable[[Parser, State], bool] | None`, and the `run` lambdas beside them are not in the
/// scope (they reach `State.models` and `Parser.results` through `run_pass`).
#[test]
fn the_lambdas_passed_to_one_keyword_are_judged_with_every_parameter_typed() {
    let p = project(
        "lambda_parameter_scopes_issue",
        &[("pkg/m.py", ISSUE)],
        &config(&scopes(&[("pkg.m.PassSpec", "when")]), ""),
    );
    assert_eq!(
        reports(&p),
        vec![read(26, "Parser.results", 1), read(28, "State.models", 1)]
    );
}

/// The callables in another module: a dataclass field by position, a `NamedTuple` field, a
/// function parameter by position and by keyword (a string annotation), an `__init__`
/// parameter (`Optional[...]`), a callable named through its module, and in a function. A
/// lambda passed to another parameter (`run`), to an unannotated parameter, to a
/// `Callable[..., bool]`, or also called with another class in its function gives no report,
/// nor does one passed twice to a call whose parameters are annotated with different classes
/// (`register_both(gate, gate)`, by keyword, or through the module), a subclass field annotated
/// with the classes swapped types them swapped, and a lambda passed to two parameters is
/// selected by either (`both`). A callee that is a parameter, or read through more than 16
/// names, names nothing.
#[test]
fn callables_of_another_module_by_position_and_keyword() {
    let tables = scopes(&[
        ("pkg.specs.PassSpec", "when"),
        ("pkg.specs.Step", "when"),
        ("pkg.specs.register", "when"),
        ("pkg.specs.Hook", "when"),
        ("pkg.specs.plain", "when"),
        ("pkg.specs.loose", "when"),
        ("pkg.specs.Swapped", "when"),
        ("pkg.specs.register_both", "first"),
    ]);
    let p = project(
        "lambda_parameter_scopes_shapes",
        &[("pkg/specs.py", SPECS), ("pkg/m.py", USES)],
        &config(&tables, ""),
    );
    assert_eq!(
        reports(&p),
        vec![
            read(6, "Parser.results", 1),
            read(11, "State.models", 3),
            read(16, "Parser.results", 1),
            read(17, "State.models", 2),
            read(35, "Parser.results", 1),
            read(40, "State.models", 1),
        ]
    );
}

/// One class of a `lambda-parameters` table types the first parameter of the lambdas a
/// passed-to table selects, whatever the annotation says (`plain` has none).
#[test]
fn one_entry_types_the_first_parameter_of_the_selected_lambdas() {
    let p = project(
        "lambda_parameter_scopes_one_entry",
        &[("pkg/specs.py", SPECS), ("pkg/m.py", USES)],
        &config(
            &scopes(&[("pkg.specs.plain", "when")]),
            "\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.specs.plain\"\nparameter = \"when\"\nclasses = [\"pkg.specs.Parser\"]\n",
        ),
    );
    assert_eq!(reports(&p), vec![read(9, "Parser.results", 1)]);
}

/// The fields of a dataclass are the parameters a passed-to table names: a table naming one it
/// lacks, or a class the module does not define, is unmatched, and the table naming `when`
/// matches.
#[test]
fn a_passed_to_table_naming_no_field_is_unmatched() {
    let tables = scopes(&[
        ("pkg.m.PassSpec", "skip"),
        ("pkg.m.Missing", "when"),
        ("pkg.m.PassSpec", "when"),
    ]);
    let p = project(
        "lambda_parameter_scopes_unmatched",
        &[("pkg/m.py", ISSUE)],
        &config(&tables, ""),
    );
    let (_, stdout, stderr) = p.heki(&["check"]);
    let warnings: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("error: `scopes` entry"))
        .collect();
    assert_eq!(warnings.len(), 2, "{stdout}{stderr}");
    for (table, names_no) in [
        (
            passed("pkg.m.PassSpec", "skip"),
            "parameter `skip` of `pkg.m.PassSpec`",
        ),
        (
            passed("pkg.m.Missing", "when"),
            "class, function, or method",
        ),
    ] {
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&format!("`scopes` entry `{table}` of"))
                    && w.ends_with(&format!("names no {names_no} in the analyzed files"))),
            "{stderr}"
        );
    }
}

/// A module function of another module types the second parameter of the lambda passed to
/// its `Callable[[str, Store], None]` parameter: the lambda's one call is `Store.save`, which the
/// table selects besides the lambda and which reports the `time.sleep` it reaches. Untyped,
/// `store.save()` would tie to no function.
#[test]
fn the_second_parameter_takes_its_class_from_a_function_of_another_module() {
    let specs = "\
from collections.abc import Callable


class Store:
    def save(self) -> None:
        import time

        time.sleep(1)


def each(name: str, hook: Callable[[str, Store], None]) -> None:
    pass
";
    let uses = "\
from pkg.specs import each


async def handler():
    each(\"a\", lambda name, store: store.save())
";
    let p = Project::new("lambda_parameter_scopes_second_param");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"pkg.specs.each\", parameter = \"hook\" }]\nforbid = [\"sleep\"]\n")
        .write("pkg/__init__.py", "")
        .write("pkg/specs.py", specs)
        .write("pkg/m.py", uses);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(&str, u64)> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(found, vec![("Store.save", 8)], "{stdout}");
}

/// A `lambda-parameters` table gives a lambda's parameter a class of many implementations, where the
/// annotation names one: the rules read the annotation, so a call of a generator function
/// (`EFF116`) and a change to a cached value (`MUT114`) are reported in the lambda and in a scope
/// nested in it.
#[test]
fn a_wider_class_of_a_table_hides_no_report_of_the_annotated_one() {
    let mut sources = String::from(
        "from collections.abc import Callable\nfrom functools import cache\n\n\nclass Source:\n    def rows(self) -> list[int]:\n        return []\n\n    def names(self) -> list[str]:\n        return []\n",
    );
    for i in 0..9 {
        sources.push_str(&format!(
            "\n\nclass Table{i}(Source):\n    def rows(self) -> list[int]:\n        return [{i}]\n\n    def names(self) -> list[str]:\n        return [\"{i}\"]\n"
        ));
    }
    sources.push_str(
        "\n\nclass Stream(Source):\n    def rows(self):\n        yield 1\n\n    @cache\n    def names(self) -> list[str]:\n        return [\"stream\"]\n\n\ndef register(check: Callable[[Stream], object]) -> None:\n    print(check)\n",
    );
    let checks = "\
from pkg.sources import register

register(lambda source: not source.rows())
register(lambda source: any(not source.rows() for _ in range(2)))
register(lambda source: source.names().append(\"a\"))
";
    let p = project(
        "lambda_parameter_scopes_wider_class",
        &[("pkg/sources.py", &sources), ("pkg/checks.py", checks)],
        "[project]\nname = \"t\"\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.sources.register\"\nparameter = \"check\"\nclasses = [\"pkg.sources.Source\"]\n",
    );
    let args = ["check", "--select", "EFF116,MUT114", "--heuristic"];
    let (_, stdout, stderr) = p.heki(&[&args[..], &["--output-format", "json", "."]].concat());
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(&Value, &Value, &Value)> = (found.iter())
        .map(|d| (&d["line"], &d["rule_code"], &d["certainty"]))
        .collect();
    let expected = [
        (3, "EFF116", "exact"),
        (4, "EFF116", "exact"),
        (5, "MUT114", "heuristic"),
    ];
    assert_eq!(found.len(), expected.len(), "{stdout}{stderr}");
    for (found, (line, rule, certainty)) in found.iter().zip(expected) {
        assert!(
            *found.0 == line && *found.1 == rule && *found.2 == certainty,
            "{stdout}{stderr}"
        );
    }
}
