//! Lambdas passed to one parameter of a callable as effect-boundary scopes end to end through
//! the real binary (`MODULE:CALLABLE(PARAM)<lambda>`), and every parameter of a lambda passed
//! where the parameter is annotated `Callable[[A, B], R]` typed by position: a dataclass or
//! `NamedTuple` field, an `__init__` parameter, a function parameter, in the module or another.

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

const SCOPES: &str = "[\"pkg.m:PassSpec(when)<lambda>\", \"pkg.m:specs.PassSpec(when)<lambda>\", \"pkg.m:Step(when)<lambda>\", \"pkg.m:register(when)<lambda>\", \"pkg.m:Hook(when)<lambda>\", \"pkg.m:plain(when)<lambda>\", \"pkg.m:loose(when)<lambda>\", \"pkg.m:pkg.specs.Swapped(when)<lambda>\", \"pkg.m:register_both(first)<lambda>\"]";

fn config(scopes: &str, extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = {scopes}\nread-universe = [\"Parser.*\", \"State.*\", \"Other.*\"]\nallow-reads = [\"Parser.config\", \"State.with_import\"]\n{extra}"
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
        &config("[\"pkg.m:PassSpec(when)<lambda>\"]", ""),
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
    let p = project(
        "lambda_parameter_scopes_shapes",
        &[("pkg/specs.py", SPECS), ("pkg/m.py", USES)],
        &config(SCOPES, ""),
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

/// One `lambda-parameters` entry types the first parameter of the lambdas such a scope
/// selects, whatever the annotation says (`plain` has none).
#[test]
fn one_entry_types_the_first_parameter_of_the_selected_lambdas() {
    let p = project(
        "lambda_parameter_scopes_one_entry",
        &[("pkg/specs.py", SPECS), ("pkg/m.py", USES)],
        &config(
            "[\"pkg.m:plain(when)<lambda>\"]",
            "lambda-parameters = [\"pkg.specs.Parser\"]\n",
        ),
    );
    assert_eq!(reports(&p), vec![read(9, "Parser.results", 1)]);
}

/// An entry whose parameter takes no lambda of the module names no lambda, and the display
/// form keeps its meaning: `PASSES:<lambda>` names the lambdas of a display, not those passed
/// to a call inside it.
#[test]
fn a_parameter_scope_selecting_none_is_unmatched() {
    let scopes = "[\"pkg.m:PassSpec(skip)<lambda>\", \"pkg.m:PASSES:<lambda>\", \"pkg.m:Missing(when)<lambda>\", \"pkg.m:PassSpec(when)<lambda>\"]";
    let p = project(
        "lambda_parameter_scopes_unmatched",
        &[("pkg/m.py", ISSUE)],
        &config(scopes, ""),
    );
    let (_, stdout, stderr) = p.heki(&["check"]);
    let warnings: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: ") && l.contains("<lambda>"))
        .collect();
    assert_eq!(warnings.len(), 3, "{stdout}{stderr}");
    for entry in [
        "pkg.m:PassSpec(skip)<lambda>",
        "pkg.m:PASSES:<lambda>",
        "pkg.m:Missing(when)<lambda>",
    ] {
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&format!("`scopes` entry `{entry}` of"))
                    && w.ends_with("names no lambda in the analyzed files")),
            "{stderr}"
        );
    }
}

#[test]
fn parameter_scope_configuration_errors() {
    let p = project(
        "lambda_parameter_scopes_errors",
        &[("pkg/m.py", ISSUE)],
        &config("[\"pkg.m:*\"]", ""),
    );
    for entry in [
        "pkg.m:PassSpec()<lambda>",
        "pkg.m:PassSpec(when-x)<lambda>",
        "pkg.m:(when)<lambda>",
    ] {
        p.write("pyproject.toml", &config(&format!("[\"{entry}\"]"), ""));
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{entry}: {stdout}{stderr}");
        let error = format!(
            "effect-boundaries `gate` has the lambda scope `{entry}`, which names no module"
        );
        assert!(stderr.contains(&error), "{stderr}");
    }
}

/// A module function of another module types the second parameter of the lambda passed to
/// its `Callable[[str, Store], None]` parameter: the call through it reaches `time.sleep`.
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
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [\"pkg.m:each(hook)<lambda>\"]\nforbid = [\"sleep\"]\n")
        .write("pkg/__init__.py", "")
        .write("pkg/specs.py", specs)
        .write("pkg/m.py", uses);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let lines: Vec<u64> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![5], "{stdout}");
}
