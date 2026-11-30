//! `lambda-parameters` of an effect boundary end to end through the real binary: the classes of
//! the parameters of the lambdas its lambda scopes select, by position (a class, a protocol, or
//! the classes of a module by a pattern), where the callable's annotation gives them none (the
//! type variables of a generic class), and a call through a subscripted class
//! (`PassSpec[Parser, State](...)`) selected like a plain call.

mod common;

use common::Project;
use serde_json::Value;

const HOST: &str = "\
from typing import Protocol


class Options:
    flag = True


class Parser:
    config = Options()
    results: list[int] = []


class HostLike(Protocol):
    config: Options
    results: list[int]
";

const STATE: &str = "\
class State:
    with_import: bool = True
    models: list[int] = []


class Snapshot:
    with_import: bool = False
    models: list[int] = []
";

const PIPELINE: &str = "\
from collections.abc import Callable
from dataclasses import dataclass
from typing import Generic, TypeVar

P = TypeVar(\"P\")
S = TypeVar(\"S\")


@dataclass(frozen=True)
class PassSpec(Generic[P, S]):
    name: str
    run: Callable[[P, S], object]
    when: Callable[[P, S], bool] | None = None
";

const TABLES: &str = "\
from pkg import pipeline
from pkg.host import Parser
from pkg.pipeline import PassSpec
from pkg.state import State


def run_pass(parser: Parser, state: State) -> None:
    return None


PASSES: tuple[PassSpec[Parser, State], ...] = (
    PassSpec(\"option\", run_pass, when=lambda self, _: self.config.flag),
    PassSpec(\"fact\", run_pass, when=lambda self, _: bool(self.results)),
    PassSpec(\"state_option\", run_pass, when=lambda _, state: state.with_import),
    PassSpec(\"state_fact\", run_pass, when=lambda _, state: bool(state.models)),
)
EXPLICIT = (
    PassSpec[Parser, State](\"explicit_option\", run_pass, when=lambda self, _: self.config.flag),
    PassSpec[Parser, State](\"explicit_fact\", run_pass, when=lambda self, _: bool(self.results)),
    pipeline.PassSpec[Parser, State](\"through_module\", run_pass, when=lambda self, _: bool(self.results)),
)
HANDLERS = {\"spec\": PassSpec}
ITEM = HANDLERS[\"spec\"](\"item\", run_pass, when=lambda self, _: bool(self.results))
";

const UNIVERSE: &str = "read-universe = [\"pkg.host.Parser.*\", \"pkg.host.HostLike.*\", \"pkg.state.State.*\", \"pkg.state.Snapshot.*\"]\nallow-reads = [\"pkg.host.Parser.config\", \"pkg.host.HostLike.config\", \"pkg.state.State.with_import\", \"pkg.state.Snapshot.with_import\"]\nunresolved = \"report\"\n";

fn config(extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [\"pkg.tables:PassSpec(when)<lambda>\"]\n{UNIVERSE}{extra}"
    )
}

fn project(name: &str, extra: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &config(extra))
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", HOST)
        .write("pkg/state.py", STATE)
        .write("pkg/pipeline.py", PIPELINE)
        .write("pkg/tables.py", TABLES);
    p
}

/// `(line, target, message head)` of every `EFF201` report, sorted.
fn reports(p: &Project) -> Vec<(u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String)> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let target = d["target"].as_str().unwrap_or_default().to_owned();
            (d["line"].as_u64().unwrap(), target)
        })
        .collect();
    out.sort();
    out
}

fn read(line: u64, target: &str) -> (u64, String) {
    (line, format!("gate:reads:{target}"))
}

/// The issue's tables: the field's `Callable[[P, S], bool]` gives the gates' parameters no
/// class, `lambda-parameters` gives them one by position (the second by a pattern of the classes
/// of `pkg.state`), and the gates of a subscripted class are selected like the others, through
/// its module too. A subscript of a dict of classes calls an item and is not selected.
#[test]
fn lambda_parameters_type_the_gates_by_position() {
    let p = project(
        "lambda_parameter_classes_issue",
        "lambda-parameters = [\"Parser\", \"pkg.state.*\"]\n",
    );
    assert_eq!(
        reports(&p),
        vec![
            read(13, "pkg.host.Parser.results"),
            read(15, "pkg.state.Snapshot.models"),
            read(15, "pkg.state.State.models"),
            read(19, "pkg.host.Parser.results"),
            read(20, "pkg.host.Parser.results"),
        ]
    );
}

/// A protocol types a parameter as its annotation would: the read of a member the boundary does
/// not allow is reported, the allowed one is not. `_` leaves the second parameter as it is, so
/// the state gate reading through it cannot tell.
#[test]
fn a_protocol_and_a_position_left_as_it_is() {
    let p = project(
        "lambda_parameter_classes_protocol",
        "lambda-parameters = [\"pkg.host.HostLike\", \"_\"]\n",
    );
    let found = reports(&p);
    for line in [13, 19, 20] {
        assert!(
            found.contains(&read(line, "pkg.host.HostLike.results")),
            "{found:?}"
        );
    }
    for line in [12, 18] {
        assert!(!found.iter().any(|(l, _)| *l == line), "{found:?}");
    }
    assert!(
        found
            .iter()
            .any(|(l, t)| *l == 15 && !t.contains("State.models")),
        "{found:?}"
    );
}

/// Without `lambda-parameters` the gates of `PASSES` cannot tell the class they read, and a
/// pattern matching more classes than an annotated union holds types nothing either.
#[test]
fn untyped_gates_and_a_pattern_of_too_many_classes_cannot_tell() {
    let many: String = (0..9)
        .map(|i| format!("class C{i}:\n    results: list[int] = []\n\n\n"))
        .collect();
    for (name, extra) in [
        ("lambda_parameter_classes_none", ""),
        (
            "lambda_parameter_classes_many",
            "lambda-parameters = [\"pkg.many.*\"]\n",
        ),
    ] {
        let p = project(name, extra);
        p.write("pkg/many.py", &many);
        let found = reports(&p);
        assert!(
            found
                .iter()
                .any(|(l, t)| *l == 13 && !t.contains("Parser.results")),
            "{found:?}"
        );
    }
}

/// Configuration errors: the key on a boundary without a lambda scope, an entry or a pattern
/// naming no class of the lambdas' module, and both `self-type` and `lambda-parameters`.
#[test]
fn lambda_parameters_configuration_errors() {
    let p = project("lambda_parameter_classes_errors", "");
    for (scopes, extra, error) in [
        (
            "[\"pkg.tables.*\"]",
            "lambda-parameters = [\"Parser\"]\n",
            "effect-boundaries `gate` sets `lambda-parameters` but has no lambda scope",
        ),
        (
            "[\"pkg.tables:PassSpec(when)<lambda>\"]",
            "lambda-parameters = [\"_\", \"Parsr\"]\n",
            "`lambda-parameters` `Parsr` of effect-boundaries `gate` names no class in `pkg.tables`",
        ),
        (
            "[\"pkg.tables:PassSpec(when)<lambda>\"]",
            "lambda-parameters = [\"pkg.state.Missing*\"]\n",
            "`lambda-parameters` `pkg.state.Missing*` of effect-boundaries `gate` names no class in `pkg.tables`",
        ),
        (
            "[\"pkg.tables:PassSpec(when)<lambda>\"]",
            "lambda-parameters = [\"pkg.nowhere.*\"]\n",
            "`lambda-parameters` `pkg.nowhere.*` of effect-boundaries `gate` names no class in `pkg.tables`",
        ),
        (
            "[\"pkg.tables:PassSpec(when)<lambda>\"]",
            "self-type = \"Parser\"\nlambda-parameters = [\"Parser\"]\n",
            "effect-boundaries `gate` sets both `self-type` and `lambda-parameters`",
        ),
    ] {
        let config = config(extra).replace("[\"pkg.tables:PassSpec(when)<lambda>\"]", scopes);
        p.write("pyproject.toml", &config);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains(error), "{stderr}");
    }
}
