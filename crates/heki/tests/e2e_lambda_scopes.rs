//! Lambdas of a module body as effect-boundary scopes end to end through the real binary,
//! selected by a passed-to table (`{ passed-to = "pkg.gates.gate", parameter = "check" }`):
//! the first parameter typed by a `lambda-parameters` table, a module scope taking them whole, the
//! lambdas of the same function that no scope selects, and a call of a lambda through a global.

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


def gate(name, check):
    return name, check


GATES = (
    gate(\"option\", lambda self, _: self.config.flag),
    gate(\"fact\", lambda self, _: bool(self.results)),
)

LATER = sorted([3, 1], key=lambda n: Parser.results.count(n))
";

/// The lambdas passed to `gate`.
const SCOPE: &str = "[{ passed-to = \"pkg.gates.gate\", parameter = \"check\" }]";

fn config(scopes: &str, extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = {scopes}\nforbid-reads = [\"Parser.*\"]\nallow-reads = [\"Parser.config\"]\n{extra}"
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

/// A `lambda-parameters` table typing the lambdas passed to `check` of `gate` with `Parser`.
const TYPED: &str = "\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.gates.gate\"\nparameter = \"check\"\nclasses = [\"Parser\"]\n";

/// `lambda-parameters` types the first parameter of the lambdas passed to `gate`: the read of
/// `self.results` is judged against `forbid-reads`, and `self.config` is allowed. The `sorted`
/// key of the same module is not in the scope. Without a type the parameter's reads are of an
/// unknown class.
#[test]
fn lambda_parameters_judge_the_passed_lambdas() {
    let typed = TYPED;
    let p = project("lambda_scopes_typed", GATES, &config(SCOPE, typed));
    assert_eq!(reports(&p), [read(10, "results", 1)]);
    p.write("pyproject.toml", &config(SCOPE, ""));
    assert_eq!(reports(&p), []);
}

/// A scope naming the module selects the lambdas' function whole: the passed-to table adds
/// nothing, and the `sorted` key's read is the first of the two sites.
#[test]
fn a_module_scope_takes_the_lambdas_whole() {
    let typed = TYPED;
    let scopes = format!("[\"pkg.gates\", {}", &SCOPE[1..]);
    let p = project("lambda_scopes_module", GATES, &config(&scopes, typed));
    assert_eq!(reports(&p), [read(13, "results", 2)]);
}

const SIBLINGS: &str = "\
import os
import time
from pkg.model import P, helper


def gate(check):
    return check


def other(check):
    return check


GATES = (gate(lambda self, xs: len(xs)),)
OTHER = (
    other(lambda self, xs: xs.append(1)),
    other(lambda self, xs: time.sleep(1)),
    other(lambda self, xs: helper()),
    other(lambda self, xs: xs.append(helper)),
    other(lambda self, xs: setattr(P, \"results\", [])),
    other(lambda self, xs: getattr(P, xs)),
    other(lambda self, xs: xs.results),
    other(lambda self, xs: undefined()),
    other(lambda self, xs: setattr(xs, \"results\", 1)),
    other(lambda self, xs: os.environ.get(\"HOME\")),
    other(lambda self, xs: xs(module=\"pkg.backend\")),
)
";

fn siblings_config(scopes: &str) -> String {
    config(
        scopes,
        "forbid = [\"sleep\", \"mutates-params\", \"reads-environment\"]\nforbid-calls = [\"pkg.model.helper\"]\nforbid-writes = [\"Parser.results\"]\nreferences = \"calls\"\nunresolved = \"report\"\n",
    )
}

/// The lambdas of the module body share one function, and so one summary: the facts of the
/// lambdas no scope selects (those passed to `other`) are none of the selected ones'. Selected,
/// the same lambdas report each of them.
#[test]
fn the_lambdas_outside_the_scope_count_for_nothing() {
    let model = format!("{MODEL}\nP = Parser()\n\n\ndef helper():\n    return 1\n");
    let p = project(
        "lambda_scopes_siblings",
        SIBLINGS,
        &siblings_config("[{ passed-to = \"pkg.gates.gate\", parameter = \"check\" }]"),
    );
    p.write("pkg/model.py", &model);
    assert_eq!(reports(&p), []);
    p.write(
        "pyproject.toml",
        &siblings_config("[{ passed-to = \"pkg.gates.other\", parameter = \"check\" }]"),
    );
    let mut targets: Vec<String> = reports(&p).into_iter().map(|(_, t, _)| t).collect();
    targets.sort();
    let each = [
        "gate:Parser.results",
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


def register(check):
    return check


HELPER = lambda: time.sleep(1)
GATES = (register(lambda self, _: HELPER()),)


def gate():
    return HELPER()
";
    let extra = "forbid = [\"sleep\"]\nunresolved = \"report\"\n";
    let p = project(
        "lambda_scopes_helper",
        gates,
        &config(
            "[{ passed-to = \"pkg.gates.register\", parameter = \"check\" }]",
            extra,
        ),
    );
    let unresolved = [(9, "gate:unresolved-calls".to_owned(), 1)];
    assert_eq!(reports(&p), unresolved);
    p.write("pyproject.toml", &config("[\"pkg.gates.gate\"]", extra));
    assert_eq!(reports(&p), [(13, "gate:unresolved-calls".to_owned(), 1)]);
}
