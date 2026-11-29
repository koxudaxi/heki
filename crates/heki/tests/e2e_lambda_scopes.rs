//! Lambdas as effect-boundary scopes end to end through the real binary: `MODULE:<lambda>` and
//! `MODULE:VALUE:<lambda>`, the first parameter typed by `self-type` or by the annotation of the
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

/// `self-type` types the first parameter of the lambdas a value's displays hold: the read of
/// `self.results` is judged against `read-universe`, and `self.config` is allowed. The lambda
/// of the same module outside the value is not in the scope; `MODULE:<lambda>` takes it too
/// (every lambda of the module body is one function to the reports).
#[test]
fn self_type_judges_the_lambdas_of_a_value() {
    let typed = "self-type = \"Parser\"\n";
    let p = project(
        "lambda_scopes_self_type",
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

/// Without `self-type`, the annotation of the value gives the lambda's place a `Callable`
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
            "self-type = \"Parser\"\n",
            "effect-boundaries `gate` sets `self-type` but has no lambda scope",
        ),
        (
            "[\"pkg.gates:GATES:<lambda>\"]",
            "self-type = \"Parsr\"\n",
            "`self-type` `Parsr` of effect-boundaries `gate` names no class in `pkg.gates`",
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
