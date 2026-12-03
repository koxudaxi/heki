//! Lambdas as effect-boundary scopes end to end through the real binary: `MODULE:<lambda>` and
//! `MODULE:VALUE:<lambda>`, the first parameter typed by `lambda-parameters` or by the annotation of the
//! value holding the lambda, the lambdas of the same function that no scope selects, entries
//! that select no lambda, and the configuration errors.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = "\
class Options:
    flag = True


class Parser:
    config = Options()
    results: list[int] = []
";

const GATES: &str = "\
from pkg.model import Parser

GATES = (
    (\"option\", lambda self, _: self.config.flag),
    (\"fact\", lambda self, _: bool(self.results)),
)

LATER = sorted([3, 1], key=lambda n: Parser.results.count(n))
";

fn config(scopes: &str, extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = {scopes}\nread-universe = [\"Parser.*\"]\nallow-reads = [\"Parser.config\"]\n{extra}"
    )
}

fn project(name: &str, gates: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/gates.py", gates);
    p
}

/// `(line, target, sites)` of every `EFF201` report.
fn reports(p: &Project) -> Vec<(u64, String, u64)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let (line, sites) = (
                d["line"].as_u64().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            );
            (line, d["target"].as_str().unwrap().to_owned(), sites)
        })
        .collect()
}

/// A report of the reads of `Parser.attr` at `sites` sites, at the first one's `line`.
fn read(line: u64, attr: &str, sites: u64) -> (u64, String, u64) {
    (line, format!("gate:reads:Parser.{attr}"), sites)
}

/// `lambda-parameters` types the first parameter of the lambdas a value's displays hold: the read of
/// `self.results` is judged against `read-universe`, and `self.config` is allowed. The lambda
/// of the same module outside the value is not in the scope; `MODULE:<lambda>` takes it too
/// (every lambda of the module body is one function to the reports).
#[test]
fn lambda_parameters_judge_the_lambdas_of_a_value() {
    let typed = "lambda-parameters = [\"Parser\"]\n";
    let p = project(
        "lambda_scopes_typed",
        GATES,
        &config("[\"pkg.gates:GATES:<lambda>\"]", typed),
    );
    assert_eq!(reports(&p), [read(5, "results", 1)]);
    p.write("pyproject.toml", &config("[\"pkg.gates:<lambda>\"]", typed));
    assert_eq!(reports(&p), [read(8, "results", 2)]);
    // Without a type the parameter's reads are of an unknown class.
    p.write(
        "pyproject.toml",
        &config("[\"pkg.gates:GATES:<lambda>\"]", ""),
    );
    assert_eq!(reports(&p), []);
}

/// Without `lambda-parameters`, the annotation of the value gives the lambda's place a `Callable`
/// whose first parameter types it: a tuple by position or by its item, a list, and a dict's
/// values, through `Final`.
#[test]
fn the_holders_annotation_types_the_first_parameter() {
    let gates = "\
from typing import Callable, Final
from pkg.model import Parser

Gate = Callable[[Parser, object], bool]

GATES: tuple[tuple[str, Callable[[Parser, object], bool]], ...] = (
    (\"option\", lambda self, _: self.config.flag),
    (\"fact\", lambda self, _: bool(self.results)),
)
CHECKS: Final[list[Callable[[\"Parser\"], int]]] = [lambda p: len(p.results)]
TABLE: dict[str, Callable[[Parser], bool]] = {\"a\": lambda p: bool(p.results)}
NAMES: dict[Callable[[Parser], bool], str] = {lambda p: bool(p.results): \"none\"}
UNTYPED: tuple[str, int] = (\"x\", lambda p: p.results)
";
    let scopes = "[\"pkg.gates:GATES:<lambda>\", \"pkg.gates:CHECKS:<lambda>\", \"pkg.gates:TABLE:<lambda>\", \"pkg.gates:NAMES:<lambda>\", \"pkg.gates:UNTYPED:<lambda>\"]";
    let p = project("lambda_scopes_annotation", gates, &config(scopes, ""));
    assert_eq!(reports(&p), [read(8, "results", 4)]);
}

/// An entry selecting no lambda matches nothing: a value holding none, and a module without
/// lambdas.
#[test]
fn a_lambda_scope_selecting_none_is_unmatched() {
    let scopes = "[\"pkg.gates:GATES:<lambda>\", \"pkg.gates:LATER:<lambda>\", \"pkg.model:<lambda>\", \"pkg.gates:<lambda>\"]";
    let p = project("lambda_scopes_unmatched", GATES, &config(scopes, ""));
    let (_, stdout, stderr) = p.heki(&["check"]);
    let warnings: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: ") && l.contains("<lambda>"))
        .collect();
    assert_eq!(warnings.len(), 2, "{stdout}{stderr}");
    for entry in ["pkg.gates:LATER:<lambda>", "pkg.model:<lambda>"] {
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
fn lambda_scope_configuration_errors() {
    let p = project(
        "lambda_scopes_errors",
        GATES,
        &config("[\"pkg.gates:*\"]", ""),
    );
    for (scopes, extra, error) in [
        (
            "[\"pkg.gates:*\"]",
            "lambda-parameters = [\"Parser\"]\n",
            "effect-boundaries `gate` sets `lambda-parameters` but has no lambda scope",
        ),
        (
            "[\"pkg.gates:GATES:<lambda>\"]",
            "lambda-parameters = [\"Parsr\"]\n",
            "`lambda-parameters` `Parsr` of effect-boundaries `gate` names no class in `pkg.gates`",
        ),
        (
            "[\"pkg.*:<lambda>\"]",
            "",
            "effect-boundaries `gate` has the lambda scope `pkg.*:<lambda>`, which names no module",
        ),
    ] {
        p.write("pyproject.toml", &config(scopes, extra));
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains(error), "{stderr}");
    }
}

/// A tuple read through `Sequence`, and annotations giving no `Callable` (a head naming
/// nothing, a dict for a tuple, a list for the lambda) type no parameter.
#[test]
fn annotations_giving_no_callable_type_nothing() {
    let gates = "\
from typing import Callable, Sequence
from pkg.model import Parser

SEQUENCE: Sequence[Callable[[Parser], bool]] = (lambda p: bool(p.results),)
UNNAMED: Unknown[Callable[[Parser], bool]] = (lambda p: bool(p.results),)
MAPPED: dict[str, Callable[[Parser], bool]] = (lambda p: bool(p.results),)
LISTED: tuple[list[Parser], ...] = (lambda p: bool(p.results),)
";
    let scopes = "[\"pkg.gates:SEQUENCE:<lambda>\", \"pkg.gates:UNNAMED:<lambda>\", \"pkg.gates:MAPPED:<lambda>\", \"pkg.gates:LISTED:<lambda>\"]";
    let p = project("lambda_scopes_no_callable", gates, &config(scopes, ""));
    assert_eq!(reports(&p), [read(4, "results", 1)]);
}

/// A scope naming the module selects the lambdas' function whole: the lambda scope adds
/// nothing.
#[test]
fn a_module_scope_takes_the_lambdas_whole() {
    let typed = "lambda-parameters = [\"Parser\"]\n";
    let scopes = "[\"pkg.gates\", \"pkg.gates:GATES:<lambda>\"]";
    let p = project("lambda_scopes_module", GATES, &config(scopes, typed));
    assert_eq!(reports(&p), [read(8, "results", 2)]);
}

const SIBLINGS: &str = "\
import os
import time
from pkg.model import P, helper

GATES = (lambda self, xs: len(xs),)
OTHER = (
    lambda self, xs: xs.append(1),
    lambda self, xs: time.sleep(1),
    lambda self, xs: helper(),
    lambda self, xs: xs.append(helper),
    lambda self, xs: setattr(P, \"results\", []),
    lambda self, xs: getattr(P, xs),
    lambda self, xs: xs.results,
    lambda self, xs: undefined(),
    lambda self, xs: setattr(xs, \"results\", 1),
    lambda self, xs: os.environ.get(\"HOME\"),
    lambda self, xs: xs(module=\"pkg.backend\"),
)
";

fn siblings_config(scopes: &str) -> String {
    config(
        scopes,
        "forbid = [\"sleep\", \"mutates-params\", \"calls\", \"writes-targets\", \"reads-environment\"]\ncall-targets = [\"pkg.model.helper\", '*(module=\"pkg.backend\")']\nwrite-targets = [\"Parser.results\"]\nreferences = \"calls\"\nunresolved = \"report\"\n",
    )
}

/// The lambdas of the module body share one function, and so one summary: the facts of the
/// lambdas no scope selects are none of the selected ones'. Selected, the same lambdas report
/// each of them.
#[test]
fn the_lambdas_outside_the_scope_count_for_nothing() {
    let model = format!("{MODEL}\nP = Parser()\n\n\ndef helper():\n    return 1\n");
    let p = project(
        "lambda_scopes_siblings",
        SIBLINGS,
        &siblings_config("[\"pkg.gates:GATES:<lambda>\"]"),
    );
    p.write("pkg/model.py", &model);
    assert_eq!(reports(&p), []);
    p.write(
        "pyproject.toml",
        &siblings_config("[\"pkg.gates:OTHER:<lambda>\"]"),
    );
    let mut targets: Vec<String> = reports(&p).into_iter().map(|(_, t, _)| t).collect();
    targets.sort();
    let each = [
        "gate:Parser.results",
        "gate:calls:*(module=\"pkg.backend\")",
        "gate:calls:pkg.model.helper",
        "gate:mutates-params",
        "gate:reads-environment",
        "gate:sleep",
        "gate:unresolved-calls",
        "gate:unresolved-reads:*",
        "gate:unresolved-reads:results",
        "gate:unresolved-writes:results",
    ];
    assert_eq!(targets, each);
}

/// A call of a lambda through the global bound to it binds to no function, from a lambda as from
/// a function: `unresolved = "report"` lists it.
#[test]
fn a_call_of_a_global_lambda_is_unresolved() {
    let gates = "\
import time

HELPER = lambda: time.sleep(1)
GATES = (lambda self, _: HELPER(),)


def gate():
    return HELPER()
";
    let extra = "forbid = [\"sleep\"]\nunresolved = \"report\"\n";
    let p = project(
        "lambda_scopes_helper",
        gates,
        &config("[\"pkg.gates:GATES:<lambda>\"]", extra),
    );
    let unresolved = [(4, "gate:unresolved-calls".to_owned(), 1)];
    assert_eq!(reports(&p), unresolved);
    p.write("pyproject.toml", &config("[\"pkg.gates.gate\"]", extra));
    assert_eq!(reports(&p), [(8, "gate:unresolved-calls".to_owned(), 1)]);
}
