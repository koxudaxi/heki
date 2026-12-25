//! `heki inspect` end to end: resolving a symbol, the facts of the report against what `heki
//! check` reports for the same project, purity, callers, contracts, errors, and the text form.

mod common;

use common::Project;
use serde_json::{Value, json};

/// `heki inspect --heuristic <args> --output-format json`: exit code, the JSON object, stderr.
/// The heuristic rules run, as in `Project::check`, so the reports are the same.
fn inspect(p: &Project, args: &[&str]) -> (i32, Value, String) {
    let mut all = vec!["inspect", "--heuristic"];
    all.extend_from_slice(args);
    all.extend(["--output-format", "json"]);
    let (code, out, err) = p.heki(&all);
    let v = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"));
    (code, v, err)
}

/// The report on `symbol`, which must inspect with exit code 0.
fn report(p: &Project, symbol: &str) -> Value {
    report_with(p, &[symbol])
}

fn report_with(p: &Project, args: &[&str]) -> Value {
    let (code, v, err) = inspect(p, args);
    assert_eq!(code, 0, "{v:#}\n{err}");
    v
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}

/// `(line, calls)` of each hop of a chain.
fn hops(chain: &Value) -> Vec<(u64, String)> {
    chain
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["line"].as_u64().unwrap(),
                h["calls"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

const USERS: &str = r#"import requests
import time

CACHE = {}


class Loader:
    def __init__(self):
        self.items = []

    def load(self, url, cache=True):
        if cache:
            CACHE.clear()
        self._remember(url)
        return fetch(url)

    def _remember(self, url):
        self.items.append(url)

    @property
    def size(self):
        return len(self.items)

    @classmethod
    def make(cls):
        return cls()

    @staticmethod
    def parse(text):
        return text.split()


def fetch(url):
    time.sleep(1)
    return requests.get(url)


async def handler(url):
    return Loader().load(url)


def pure(xs):
    return [x * 2 for x in xs]


def outer():
    def inner():
        return 1

    return inner()
"#;

fn users_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/users.py", USERS)
        .write("pkg/other.py", "def load():\n    return None\n");
    p
}

/// `text` with the runs of spaces inside each line collapsed, the indentation kept: the text form
/// aligns its columns.
fn flat(text: &str) -> String {
    let out: Vec<String> = (text.split('\n'))
        .map(|line| {
            let rest = line.trim_start();
            let indent = &line[..line.len() - rest.len()];
            format!(
                "{indent}{}",
                rest.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        })
        .collect();
    out.join("\n")
}

#[test]
fn symbols_resolve_by_name_suffix_glob_line_and_file() {
    let p = users_project("inspect_resolve");
    let exact = report(&p, "pkg.users.fetch");
    assert_eq!(exact["resolved_from"], Value::Null);
    assert_eq!(exact["function"]["fqn"], "pkg.users.fetch");
    assert_eq!(exact["function"]["path"], "pkg/users.py");
    assert_eq!(exact["function"]["kind"], "function");
    assert_eq!(exact["function"]["params"], serde_json::json!(["url"]));
    for (symbol, from, fqn) in [
        ("users.fetch", "suffix", "pkg.users.fetch"),
        ("*.fet?h", "glob", "pkg.users.fetch"),
        ("pkg/users.py:35", "line", "pkg.users.fetch"),
        ("pkg/users.py:20", "line", "pkg.users.Loader.size"),
        ("pkg/users.py:3", "line", "pkg.users.<module>"),
        ("pkg/users.py:7", "line", "pkg.users.<module>"),
        ("pkg/users.py:9", "line", "pkg.users.Loader.__init__"),
        ("pkg/users.py:48", "line", "pkg.users.outer.<locals>.inner"),
        ("pkg/users.py:49", "line", "pkg.users.outer"),
        ("pkg/users.py::Loader.load", "name", "pkg.users.Loader.load"),
    ] {
        let r = report(&p, symbol);
        assert_eq!(r["resolved_from"], from, "{symbol}");
        assert_eq!(r["function"]["fqn"], fqn, "{symbol}");
    }
    for (symbol, kind) in [
        ("Loader.load", "method"),
        ("Loader.size", "property"),
        ("Loader.make", "classmethod"),
        ("Loader.parse", "staticmethod"),
        ("pkg.users.<module>", "module_body"),
        ("outer.<locals>.inner", "nested"),
    ] {
        assert_eq!(report(&p, symbol)["function"]["kind"], kind, "{symbol}");
    }
    let load = report(&p, "Loader.load");
    assert_eq!(load["function"]["class"], "pkg.users.Loader");
    assert_eq!(load["function"]["line"], 11);
    assert_eq!(load["function"]["end_line"], 15);
    assert_eq!(report(&p, "handler")["function"]["async"], true);
}

/// `module:qualname`, the form snapshot keys and contract scopes write, names the same function
/// as the dotted name.
#[test]
fn a_module_colon_qualname_names_the_dotted_function() {
    let p = users_project("inspect_colon");
    for (symbol, fqn) in [
        ("pkg.users:Loader.load", "pkg.users.Loader.load"),
        ("pkg.users:fetch", "pkg.users.fetch"),
        ("users:fetch", "pkg.users.fetch"),
    ] {
        let colon = report(&p, symbol);
        let dotted = report(&p, &symbol.replace(':', "."));
        assert_eq!(colon["function"]["fqn"], fqn, "{symbol}");
        assert_eq!(colon["resolved_from"], dotted["resolved_from"], "{symbol}");
        assert_eq!(colon["callees"], dotted["callees"], "{symbol}");
    }
    // A line stays a line.
    let r = report(&p, "pkg/users.py:35");
    assert_eq!(r["resolved_from"], "line");
    assert_eq!(r["function"]["fqn"], "pkg.users.fetch");
    // A colon name no function has fails as the dotted name does.
    let (code, v, err) = inspect(&p, &["pkg.users:Loader._remembers"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown")));
    assert_eq!(
        v["error"]["suggestions"][0]["fqn"],
        "pkg.users.Loader._remember"
    );
    assert!(
        err.contains("= help: did you mean `pkg.users.Loader._remember`?"),
        "{err}"
    );
    assert!(err.contains("`module:Class.method`"), "{err}");
}

#[test]
fn a_stub_and_conditional_definitions() {
    let p = Project::new("inspect_definitions");
    p.write(
        "m.py",
        "import sys\n\nif sys.version_info >= (3, 12):\n    def f(x):\n        return x\nelse:\n    def f(x):\n        return [x]\n",
    )
    .write("m.pyi", "def f(x: int) -> int: ...\n")
    .write("only.pyi", "def g() -> None: ...\n")
    .write(
        "wrap.py",
        "from only import g\nfrom m import f\n\n\ndef stubbed():\n    g()\n\n\ndef known():\n    return f(1)\n",
    );
    let f = report(&p, "m.f");
    assert_eq!(f["function"]["path"], "m.py");
    assert_eq!(f["function"]["definitions"], serde_json::json!([4, 7]));
    assert_eq!(f["function"]["stub"], false);
    let g = report(&p, "only.g");
    assert_eq!(g["function"]["stub"], true);
    assert_eq!(g["purity"]["verdict"], "unknown");
    assert_eq!(strings(&g["purity"]["because"]), ["no-body"]);
    // A call into a body only a stub declares: unknown, not pure.
    let stubbed = report(&p, "wrap.stubbed");
    assert_eq!(stubbed["purity"]["verdict"], "unknown");
    assert_eq!(strings(&stubbed["purity"]["because"]), ["unresolved-calls"]);
    assert_eq!(stubbed["purity"]["unknown_at"]["fqn"], "only.g");
    // The `.py` implementation next to a stub is a known body.
    assert_eq!(report(&p, "wrap.known")["purity"]["verdict"], "pure");
}

#[test]
fn a_symbol_naming_no_single_function_exits_2_with_an_error_object() {
    let p = users_project("inspect_errors");
    let (code, v, err) = inspect(&p, &["load"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["kind"], "ambiguous");
    let fqns: Vec<&str> = v["error"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["fqn"].as_str().unwrap())
        .collect();
    assert_eq!(fqns, ["pkg.other.load", "pkg.users.Loader.load"]);
    assert_eq!(v["error"]["candidates"][1]["line"], 11);
    assert_eq!(v["error"]["candidates"][1]["path"], "pkg/users.py");
    assert!(err.contains("ambiguous symbol `load`"), "{err}");
    let (code, v, _) = inspect(&p, &["pkg.users.fech"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown")));
    // No function has the name: the ones whose names look like it.
    let (_, v, err) = inspect(&p, &["mod.Loader._remembers"]);
    assert_eq!(
        v["error"]["suggestions"][0]["fqn"],
        "pkg.users.Loader._remember"
    );
    assert!(
        err.contains("= help: did you mean `pkg.users.Loader._remember`?"),
        "{err}"
    );
    assert_eq!(
        v["error"]["docs"],
        "https://heki.koxudaxi.dev/coding-agents/#what-a-function-does-heki-inspect-experimental"
    );
    let (_, v, _) = inspect(&p, &["nothing.load"]);
    assert_eq!(v["error"]["suggestions"].as_array().unwrap().len(), 2);
    let (code, v, _) = inspect(&p, &["pkg.users.Loader"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("class")));
    assert_eq!(v["error"]["methods"].as_array().unwrap().len(), 6);
    let (code, v, _) = inspect(&p, &["pkg.users"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("module")));
    // The top-level functions and the module body.
    assert_eq!(v["error"]["functions"].as_array().unwrap().len(), 5);
    let (code, v, _) = inspect(&p, &["elsewhere.py:3"]);
    assert_eq!(
        (code, v["error"]["kind"].as_str()),
        (2, Some("outside_project"))
    );
    let (code, v, _) = inspect(&p, &["elsewhere.py::f"]);
    assert_eq!(
        (code, v["error"]["kind"].as_str()),
        (2, Some("outside_project"))
    );
    let (code, v, err) = inspect(&p, &["pkg/users.py"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("invalid")));
    assert!(err.contains("give a line"), "{err}");
    let (code, v, _) = inspect(&p, &["  "]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("invalid")));
    // `--depth` without `--callers`.
    let (code, _, err) = p.heki(&["inspect", "--heuristic", "fetch", "--depth", "2"]);
    assert_eq!(code, 2);
    assert!(err.contains("--callers"), "{err}");
    // In text form the error goes to stderr.
    let (code, out, err) = p.heki(&["inspect", "--heuristic", "load"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(
        err.contains("pkg.users.Loader.load  pkg/users.py:11"),
        "{err}"
    );
}

/// A file that does not parse is named on stderr by its `invalid-syntax` report, as `heki check`
/// prints it, and the functions of the other files are inspected as without it: the report says
/// it is incomplete, and the run exits with 0.
#[test]
fn a_file_that_does_not_parse_leaves_the_report_incomplete() {
    let p = users_project("inspect_incomplete");
    p.write("pkg/broken.py", "def f(:\n");
    let report = "pkg/broken.py:1:7: invalid-syntax [error] syntax error: Expected a parameter or the end of the parameter list (2 error(s))\n  |\n1 | def f(:\n  |       ^\n  = help: fix the syntax error\n";
    let (code, v, err) = inspect(&p, &["fetch"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(v["complete"], false);
    assert_eq!(v["errors"].as_array().unwrap().len(), 1);
    assert!(
        err.contains(report) && !err.lines().any(|l| l.starts_with("error: ")),
        "{err}"
    );
    let (code, out, err) = p.heki(&["inspect", "fetch"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("pkg/broken.py:1:7: syntax error"), "{out}");
    assert!(err.contains(report), "{err}");
    let (code, v, _) = inspect(&p, &["nothing"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["kind"], "unknown");
    assert_eq!(v["error"]["errors"].as_array().unwrap().len(), 1);
}

/// A symbol whose function would be in a file that does not parse names no function heki sees:
/// it says so, and the run exits with 2. A name is in the module of the longest module it starts
/// with, so a module below a package that does not parse is still searched.
#[test]
fn a_function_in_a_file_that_does_not_parse_is_an_error_that_says_so() {
    let p = users_project("inspect_unparsed_function");
    p.write("pkg/broken.py", "def f(:\n");
    let message = "`pkg/broken.py` does not parse: heki sees none of its functions";
    for symbol in [
        "pkg.broken.f",
        "pkg.broken",
        "pkg/broken.py::f",
        "pkg/broken.py:1",
    ] {
        let (code, v, err) = inspect(&p, &[symbol]);
        assert_eq!(code, 2, "{symbol}: {err}");
        assert_eq!(v["error"]["kind"], "invalid_syntax", "{symbol}");
        assert_eq!(v["error"]["message"], message, "{symbol}");
        assert_eq!(v["error"]["errors"].as_array().unwrap().len(), 1);
        assert!(
            err.contains("pkg/broken.py:1:7: invalid-syntax [error]")
                && err.contains(&format!("error: {message}\n  = help: fix the file as its `invalid-syntax` report says: heki inspects its functions once it parses\n")),
            "{symbol}: {err}"
        );
    }
    // A sibling module and one below a package that does not parse are other modules.
    p.write("pkg/__init__.py", "def g(:\n");
    let (code, v, _) = inspect(&p, &["pkg.users.nothing"]);
    assert_eq!(
        (code, &v["error"]["kind"]),
        (2, &serde_json::json!("unknown"))
    );
    let (code, v, _) = inspect(&p, &["pkg.nothing"]);
    assert_eq!(code, 2);
    assert_eq!(
        v["error"]["message"],
        "`pkg/__init__.py` does not parse: heki sees none of its functions"
    );
    let (code, v, err) = inspect(&p, &["pkg.users.fetch"]);
    assert_eq!(
        (code, &v["complete"]),
        (0, &serde_json::json!(false)),
        "{err}"
    );
    // A path to no file of the project is still outside it.
    let (code, v, _) = inspect(&p, &["pkg/missing.py::f"]);
    assert_eq!(
        (code, &v["error"]["kind"]),
        (2, &serde_json::json!("outside_project"))
    );
}

/// A module that cannot be read owns the names under it too: a name in it is not a name of the
/// package above it that does not parse. The read error still fails the run.
// Unix only: the file is made unreadable with permission bits; on Windows that takes an access
// control list, which std cannot set.
#[cfg(unix)]
#[test]
fn an_unreadable_module_below_a_package_that_does_not_parse_is_not_the_packages() {
    use std::os::unix::fs::PermissionsExt;
    let p = users_project("inspect_unreadable_below_unparsed");
    p.write("pkg/__init__.py", "def g(:\n");
    let locked = p.dir.join("pkg/users.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A process that reads every file anyway (root) cannot see the failure.
    if std::fs::read(&locked).is_err() {
        let (code, v, err) = inspect(&p, &["pkg.users.fetch"]);
        assert_eq!(code, 2, "{err}");
        assert_eq!(v["error"]["kind"], "unknown", "{v:#}");
        assert!(
            err.contains("error: pkg/users.py: cannot read the file: "),
            "{err}"
        );
        // The other names of the package are still the broken package's.
        let (code, v, _) = inspect(&p, &["pkg.nothing"]);
        assert_eq!(code, 2);
        assert_eq!(v["error"]["kind"], "invalid_syntax");
        assert_eq!(
            v["error"]["message"],
            "`pkg/__init__.py` does not parse: heki sees none of its functions"
        );
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// A module that does not parse owns the names that start with its name: a function of another
/// module whose name only ends with the name is not the answer.
#[test]
fn a_module_that_does_not_parse_owns_its_name_over_a_suffix_match() {
    let p = users_project("inspect_unparsed_over_suffix");
    p.write("pkg/broken.py", "def f(:\n")
        .write("extra/pkg/broken.py", "def f():\n    return 1\n");
    let message = "`pkg/broken.py` does not parse: heki sees none of its functions";
    let (code, v, err) = inspect(&p, &["pkg.broken.f"]);
    assert_eq!(code, 2, "{err}");
    assert_eq!(v["error"]["kind"], "invalid_syntax");
    assert_eq!(v["error"]["message"], message);
    // The exact name of the other function, and the end of its name, are still answers.
    let r = report(&p, "extra.pkg.broken.f");
    assert_eq!(r["resolved_from"], Value::Null);
    let r = report(&p, "broken.f");
    assert_eq!(r["resolved_from"], "suffix");
    assert_eq!(r["function"]["fqn"], "extra.pkg.broken.f");
    // Two functions the name ends are no answer either: the file that does not parse is.
    p.write("other/pkg/broken.py", "def f():\n    return 2\n");
    let (code, v, err) = inspect(&p, &["pkg.broken.f"]);
    assert_eq!(code, 2, "{err}");
    assert_eq!(v["error"]["kind"], "invalid_syntax");
    assert_eq!(v["error"]["message"], message);
    let (code, v, _) = inspect(&p, &["broken.f"]);
    assert_eq!((code, &v["error"]["kind"]), (2, &json!("ambiguous")));
}

#[test]
fn a_configuration_error_is_an_error_of_the_command() {
    let p = users_project("inspect_configuration_error");
    let (code, out, err) = p.heki(&["inspect", "fetch", "--select", "NOPE1"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("unknown rule selector `NOPE1`"), "{err}");
    let (code, out, err) = p.heki(&["inspect", "--imports", "fetch", "--select", "NOPE1"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("unknown rule selector `NOPE1`"), "{err}");
}

/// `heki check --output-format json` of the project.
fn check_json(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (_, out, err) = p.check(&all);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"))
}

#[test]
fn the_effect_chain_is_the_one_an_effect_boundary_reports() {
    let p = users_project("inspect_effect_chain");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"no-net\"\nscopes = [\"pkg.users.Loader.load\"]\nforbid = [\"blocking-net\"]\n",
    );
    let diags = check_json(&p, &[]);
    let eff201 = diags
        .iter()
        .find(|d| d["rule_code"] == "EFF201")
        .expect("EFF201");
    let related: Vec<u64> = eff201["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["line"].as_u64().unwrap())
        .collect();
    let r = report(&p, "Loader.load");
    let net = r["effects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["effect"] == "blocking_net")
        .unwrap();
    let lines: Vec<u64> = hops(&net["chain"]).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines, related);
    assert_eq!(
        hops(&net["chain"]).last().unwrap().1,
        "requests.get",
        "{net:#}"
    );
    assert_eq!(net["direct"], false);
    assert_eq!(net["blocking"], true);
    assert_eq!(net["runs"], "called");
    assert_eq!(
        r["contracts"],
        serde_json::json!([{"kind": "effect-boundaries", "name": "no-net", "roles": ["boundary-scope", "reported"]}])
    );
    assert_eq!(r["reports"].as_array().unwrap().len(), 1);
    assert_eq!(r["reports"][0]["where"], "in");
    assert_eq!(r["reports"][0]["rule_code"], "EFF201");
}

const READONLY: &str = "from collections.abc import Sequence\n\n\ndef entry(xs: Sequence[int]):\n    helper(xs)\n\n\ndef helper(x):\n    relay(x)\n\n\ndef relay(y):\n    y.append(1)\n";

#[test]
fn a_parameter_change_chain_is_the_one_mut110_reports() {
    let p = Project::new("inspect_param_chain");
    p.write("m.py", READONLY);
    let diags = check_json(&p, &[]);
    let mut110 = diags.iter().find(|d| d["rule_code"] == "MUT110").unwrap();
    let related: Vec<u64> = mut110["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["line"].as_u64().unwrap())
        .collect();
    let helper = report(&p, "helper");
    let change = &helper["changes"]["params"][0];
    assert_eq!(change["param"], "x");
    assert_eq!(change["what"], serde_json::json!([""]));
    assert_eq!(change["direct"], false);
    let lines: Vec<u64> = hops(&change["chain"]).into_iter().map(|(l, _)| l).collect();
    // MUT110's chain starts with the call that hands the read-only parameter over.
    assert_eq!(lines, related[1..]);
    assert_eq!(change["at"]["line"], 13);
    let relay = report(&p, "relay");
    assert_eq!(relay["changes"]["params"][0]["direct"], true);
    assert_eq!(relay["changes"]["params"][0]["at"]["line"], 13);
    assert_eq!(
        relay["purity"]["because"],
        serde_json::json!(["mutates-params", "unresolved-calls"])
    );
    // With `--callers`, the report of the caller whose chain runs through the function.
    let r = report_with(&p, &["helper", "--callers"]);
    assert_eq!(r["reports"].as_array().unwrap().len(), 1);
    assert_eq!(r["reports"][0]["where"], "through");
    assert_eq!(r["reports"][0]["rule_code"], "MUT110");
    assert!(
        report(&p, "helper")["reports"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reports_are_heki_checks_with_their_baseline_status() {
    let p = users_project("inspect_reports");
    let diags = check_json(&p, &[]);
    let handler: Vec<&Value> = diags
        .iter()
        .filter(|d| d["qualname"] == "handler")
        .collect();
    assert!(!handler.is_empty());
    let r = report(&p, "handler");
    let reports = r["reports"].as_array().unwrap();
    assert_eq!(reports.len(), handler.len());
    for (a, b) in reports.iter().zip(&handler) {
        assert_eq!(
            (&a["rule_code"], &a["line"], &a["message"]),
            (&b["rule_code"], &b["line"], &b["message"])
        );
        assert_eq!(a["baseline"], Value::Null);
    }
    let (code, _, err) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    p.write(
        "pkg/users.py",
        &USERS.replace(
            "async def handler(url):\n",
            "async def handler(url):\n    time.sleep(2)\n",
        ),
    );
    let r = report_with(&p, &["handler", "--baseline", "b.toml"]);
    let statuses: Vec<&str> = r["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["baseline"].as_str().unwrap())
        .collect();
    assert!(statuses.contains(&"allowed"), "{statuses:?}");
    assert!(statuses.contains(&"regression"), "{statuses:?}");
    // A suppressed report is not shown.
    p.write(
        "pkg/users.py",
        &USERS.replace(
            "    return Loader().load(url)\n",
            "    return Loader().load(url)  # heki: ignore\n",
        ),
    );
    assert!(
        report(&p, "handler")["reports"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

const FACTS: &str = r#"import asyncio
import sqlite3
import time
from functools import cached_property

import requests
from asgiref.sync import sync_to_async


def maybe(url, live):
    if live:
        requests.get(url)


class Store:
    def __init__(self):
        self._conn = None
        self.items = []
        self.log = Log()

    def conn(self):
        if self._conn is None:
            self._conn = sqlite3.connect("db")
        return self._conn

    def note(self, x):
        self.log.add(x)

    @cached_property
    def view(self):
        return self.items

    def forget(self):
        del self.view


class Log:
    def __init__(self):
        self.lines = []

    def add(self, x):
        self.lines.append(x)


def rows(url):
    yield requests.get(url)


def lazy(url):
    return rows(url)


@sync_to_async
def work():
    time.sleep(1)


class Mixin:
    def run(self):
        return self.execute()

    def execute(self):
        return None


class Worker(Mixin):
    def execute(self):
        time.sleep(1)


def ident(x):
    return x


def first(xs):
    return xs[0]


def fresh():
    return []


def drop(store, name="view"):
    store.__dict__.pop(name, None)
"#;

fn facts_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("m.py", FACTS);
    p
}

/// The effect `name` of a report.
fn effect<'v>(r: &'v Value, name: &str) -> &'v Value {
    r["effects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["effect"] == name)
        .unwrap_or_else(|| panic!("no {name}: {r:#}"))
}

#[test]
fn effects_say_when_they_run_and_what_they_need() {
    let p = facts_project("inspect_effects");
    let maybe = report(&p, "maybe");
    let net = effect(&maybe, "blocking_net");
    assert_eq!(net["direct"], true);
    assert_eq!(
        net["guards"],
        serde_json::json!([{"param": "live", "attr": null, "test": "truthy", "classes": [], "has": null, "holds": true}])
    );
    let conn = report(&p, "Store.conn");
    assert_eq!(
        effect(&conn, "blocking_db")["once_per"],
        serde_json::json!(["self"])
    );
    let rows = report(&p, "rows");
    assert_eq!(effect(&rows, "blocking_net")["runs"], "iterated");
    assert_eq!(rows["returns"]["kind"], "generator");
    let lazy = report(&p, "lazy");
    assert_eq!(effect(&lazy, "blocking_net")["runs"], "result_iterated");
    assert_eq!(
        lazy["returns"]["iterated_effects"],
        serde_json::json!(["blocking_net", "unpooled_client_alloc", "net"])
    );
    let work = report(&p, "work");
    assert_eq!(
        work["function"]["offloaded_by"],
        "asgiref.sync.sync_to_async"
    );
    let run = report(&p, "Mixin.run");
    let sleep = effect(&run, "sleep");
    assert_eq!(sleep["via_subclasses"][0]["class"], "m.Worker");
    assert_eq!(sleep["via_subclasses"][0]["param"], "self");
    assert_eq!(
        hops(&sleep["via_subclasses"][0]["chain"]).last().unwrap().1,
        "time.sleep"
    );
    let users = users_project("inspect_effects_async");
    let handler = report(&users, "handler");
    assert_eq!(effect(&handler, "sleep")["runs"], "awaited");
}

#[test]
fn changes_of_self_through_calls_and_handed_attributes() {
    let p = facts_project("inspect_changes");
    let note = report(&p, "Store.note");
    let log = &note["changes"]["self_attrs"][0];
    assert_eq!(log["attr"], "log");
    assert_eq!(log["direct"], false);
    assert_eq!(hops(&log["chain"]), [(27, "m.Log.add".to_owned())]);
    assert_eq!(log["at"]["line"], 42);
    let users = users_project("inspect_changes_self");
    let load = report(&users, "Loader.load");
    let items = &load["changes"]["self_attrs"][0];
    assert_eq!(items["attr"], "items");
    assert_eq!(
        hops(&items["chain"]),
        [(14, "pkg.users.Loader._remember".to_owned())]
    );
    assert_eq!(items["at"]["line"], 18);
    let remember = report(&users, "Loader._remember");
    assert_eq!(remember["changes"]["self_attrs"][0]["direct"], true);
    assert_eq!(
        remember["purity"]["because"],
        serde_json::json!(["mutates-params"])
    );
    let forget = report(&p, "Store.forget");
    assert_eq!(
        forget["changes"]["invalidates"],
        serde_json::json!(["view"])
    );
    assert_eq!(
        forget["purity"]["because"],
        serde_json::json!(["mutates-params"])
    );
    // A function removes the entries of the instance it is handed, here under the name its
    // parameter takes, which only a call names.
    let drop = report(&p, "drop");
    assert_eq!(drop["changes"]["invalidates"], serde_json::json!([]));
    let view = report(&p, "Store.view");
    assert_eq!(view["function"]["kind"], "cached_property");
    assert_eq!(view["returns"]["self_attrs"], serde_json::json!(["items"]));
}

#[test]
fn shared_state_changed_directly_through_calls_and_in_closures() {
    let p = users_project("inspect_globals");
    let load = report(&p, "Loader.load");
    let cache = &load["changes"]["globals"][0];
    assert_eq!(
        (&cache["name"], &cache["cell_of"], &cache["direct"]),
        (&Value::from("CACHE"), &Value::Null, &Value::from(true))
    );
    assert_eq!(cache["at"]["line"], 13);
    let handler = report(&p, "handler");
    let cache = &handler["changes"]["globals"][0];
    assert_eq!(cache["direct"], false);
    assert_eq!(
        hops(&cache["chain"]),
        [(39, "pkg.users.Loader.load".to_owned())]
    );
    let c = Project::new("inspect_cells");
    c.write(
        "m.py",
        "def fill(target):\n    out = target\n\n    def add(x):\n        out.append(x)\n\n    add(1)\n\n\ndef accumulate():\n    out = []\n\n    def add(x):\n        out.append(x)\n\n    add(1)\n    return out\n",
    );
    let fill = report(&c, "fill");
    let out = &fill["changes"]["globals"][0];
    assert_eq!(out["name"], "out");
    assert_eq!(out["cell_of"], "m.fill");
    assert_eq!(hops(&out["chain"]), [(7, "m.fill.<locals>.add".to_owned())]);
    let accumulate = report(&c, "accumulate");
    assert!(
        accumulate["changes"]["globals"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // `out` in `add` is the list `accumulate` binds: `out.append` changes a new object.
    assert_eq!(accumulate["purity"]["verdict"], "pure");
    let add = report(&c, "fill.<locals>.add");
    assert_eq!(add["changes"]["globals"][0]["direct"], true);
}

const WORKER_STATE: &str = r#"from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

CACHE = []


def remember(x):
    CACHE.append(x)


def on_threads(ex: ThreadPoolExecutor):
    ex.submit(remember, 1)


def in_processes(ex: ProcessPoolExecutor):
    ex.submit(remember, 1)
    list(ex.map(remember, [1, 2]))
"#;

/// A worker thread changes the module state of the caller's process; a worker process changes
/// its own.
#[test]
fn shared_state_a_worker_process_changes_is_its_own() {
    let p = Project::new("inspect_worker_state");
    p.write("m.py", WORKER_STATE);
    let names = |r: &Value| -> Vec<String> {
        r["changes"]["globals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&report(&p, "m.on_threads")), ["CACHE"]);
    assert!(names(&report(&p, "m.in_processes")).is_empty());
}

const HANDED: &str = r#"import os

CACHE = []
A = []
B = []


class Registry:
    def __init__(self):
        self.items = []

    def add(self, x):
        self.items.append(x)

    def get(self, i):
        return self.items[i]


REGISTRY = Registry()
os.environ["MODE"] = "fast"


def append(xs):
    xs.append(1)


def size(xs):
    return len(xs)


def update():
    append(CACHE)


def measure():
    return size(CACHE)


def register(x):
    REGISTRY.add(x)


def lookup(i):
    return REGISTRY.get(i)


def refresh():
    update()


def either(flag):
    target = A if flag else B
    target.clear()


def clear_a():
    A.clear()


def clear_b():
    B.clear()


def both():
    A.clear()
    clear_b()
    update()
    clear_a()


def two_helpers():
    clear_a()
    clear_b()


async def rows():
    yield 1
"#;

#[test]
fn shared_state_handed_to_callees_and_merged_and_at_import() {
    let p = Project::new("inspect_handed");
    p.write("m.py", HANDED);
    let names = |r: &Value| -> Vec<String> {
        r["changes"]["globals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Handed to a callee changing its argument: one hop, at the callee's change.
    let update = report(&p, "m.update");
    let cache = &update["changes"]["globals"][0];
    assert_eq!(
        (&cache["name"], &cache["direct"]),
        (&Value::from("CACHE"), &Value::from(false))
    );
    assert_eq!(hops(&cache["chain"]), [(32, "m.append".to_owned())]);
    assert_eq!(cache["at"]["line"], 24);
    assert_eq!(
        update["purity"]["because"],
        serde_json::json!(["global-state", "unresolved-calls"])
    );
    // A module-level object whose method changes `self`.
    let register = report(&p, "m.register");
    assert_eq!(names(&register), ["REGISTRY"]);
    assert_eq!(
        hops(&register["changes"]["globals"][0]["chain"]),
        [(40, "m.Registry.add".to_owned())]
    );
    // Two levels up: the chain to the function that hands it on.
    let refresh = report(&p, "m.refresh");
    assert_eq!(
        hops(&refresh["changes"]["globals"][0]["chain"]),
        [(48, "m.update".to_owned()), (32, "m.append".to_owned())]
    );
    // A callee that only reads it.
    for symbol in ["m.measure", "m.lookup"] {
        let r = report(&p, symbol);
        assert!(names(&r).is_empty(), "{symbol}");
        assert_eq!(r["purity"]["verdict"], "pure", "{symbol}");
    }
    // Every global a merged value may be.
    assert_eq!(names(&report(&p, "m.either")), ["A", "B"]);
    // Every global changed, here and through each callee, once.
    assert_eq!(names(&report(&p, "m.both")), ["A", "B", "CACHE"]);
    assert_eq!(names(&report(&p, "m.two_helpers")), ["A", "B"]);
    // An async generator is iterated, not awaited.
    let rows = report(&p, "m.rows");
    assert_eq!(
        (&rows["returns"]["kind"], &rows["function"]["async"]),
        (&Value::from("generator"), &Value::from(true))
    );
    // The module body defines its names, and changes what it changes in place at import.
    assert_eq!(names(&report(&p, "m.<module>")), ["os"]);
}

const DEFAULT_GLOBAL: &str = r#"_reported: set[str] = set()
_other: set[str] = set()


def via_default(name: str, reported: set[str] = _reported) -> None:
    reported.add(name)


def caller_default(name: str) -> None:
    via_default(name)


def caller_explicit(name: str) -> None:
    via_default(name, _reported)


def caller_unpacked(args: tuple[str, ...]) -> None:
    via_default(*args)


def keyed(name: str, key=len) -> int:
    return key(name)


def caller_builtin(name: str) -> int:
    return keyed(name)


class Shadow:
    _reported = []

    def add(self, name, reported=_reported):
        reported.append(name)

    def run(self, name):
        self.add(name)


class Plain:
    def add(self, name, reported=_other):
        reported.add(name)

    def run(self, name):
        self.add(name)


def outer(name: str) -> None:
    def inner(seen: set[str] = _other) -> None:
        seen.add(name)

    inner()


__seen: set[str] = set()
_Mangled__seen: set[str] = set()
_Only__kept: set[str] = set()


class Mangled:
    def add(self, name, seen=__seen):
        seen.add(name)

    def run(self, name):
        self.add(name)


class Only:
    def add(self, name, kept=__kept):
        kept.add(name)

    def run(self, name):
        self.add(name)


_first: set[str] = set()
_second: set[str] = set()

if _reported:

    def noted(name, seen=_first):
        seen.add(name)

else:

    def noted(name, seen=_second):
        pass


def caller_of_two_definitions(name):
    noted(name)
"#;

const DEFAULT_GLOBAL_USER: &str = r#"from pkg.m import via_default


def caller_other(name: str) -> None:
    via_default(name)


def caller_own_set(name: str) -> None:
    mine: set[str] = set()
    via_default(name, mine)


def caller_keyword(name: str) -> None:
    via_default(name, reported=set())
"#;

#[test]
fn a_default_naming_a_module_global_is_handed_where_the_call_leaves_it() {
    let p = Project::new("inspect_default_global");
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", DEFAULT_GLOBAL);
    p.write("pkg/user.py", DEFAULT_GLOBAL_USER);
    let changed = |symbol: &str| -> (Vec<String>, Value) {
        let r = report(&p, symbol);
        let names = r["changes"]["globals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["name"].as_str().unwrap().to_owned())
            .collect();
        (names, r["purity"]["verdict"].clone())
    };
    // The call leaves `reported` to its default: the module's `_reported`, changed by the callee.
    let r = report(&p, "pkg.m.caller_default");
    let global = &r["changes"]["globals"][0];
    assert_eq!(global["name"], "_reported");
    assert_eq!(
        hops(&global["chain"]),
        [(10, "pkg.m.via_default".to_owned())]
    );
    assert_eq!(global["at"]["line"], 6);
    assert_eq!(r["purity"]["because"], json!(["global-state"]));
    // Passed explicitly, as before; an unpacking may leave it to the default.
    for symbol in ["pkg.m.caller_explicit", "pkg.m.caller_unpacked"] {
        assert_eq!(changed(symbol).0, ["_reported"], "{symbol}");
    }
    // A default the class body binds is the class's, not the module's; a builtin is no global.
    for symbol in ["pkg.m.Shadow.run", "pkg.m.caller_builtin"] {
        assert!(changed(symbol).0.is_empty(), "{symbol}");
    }
    // A method's default naming a module global; a nested function's naming one.
    for symbol in ["pkg.m.Plain.run", "pkg.m.outer"] {
        assert_eq!(changed(symbol).0, ["_other"], "{symbol}");
    }
    // A class body's default naming a private name names the global mangled with the class.
    assert_eq!(changed("pkg.m.Mangled.run").0, ["_Mangled__seen"]);
    assert_eq!(changed("pkg.m.Only.run").0, ["_Only__kept"]);
    // Two definitions with different defaults: neither is handed, as the summary joins what both
    // change and `_second` would be named for the change of `_first`.
    assert!(changed("pkg.m.caller_of_two_definitions").0.is_empty());
    // From another module, the global is named with its module.
    assert_eq!(changed("pkg.user.caller_other").0, ["pkg.m._reported"]);
    // A caller passing its own object hands no global.
    for symbol in ["pkg.user.caller_own_set", "pkg.user.caller_keyword"] {
        assert_eq!(changed(symbol), (vec![], Value::from("pure")), "{symbol}");
    }
}

#[test]
fn facts_the_configuration_does_not_compute_are_null() {
    let p = Project::new("inspect_modes");
    p.write(
        "m.py",
        "class Model:\n    def __init__(self):\n        self.name = \"\"\n\n\ndef rename(m: Model):\n    set_name(m)\n\n\ndef set_name(m: Model):\n    m.name = \"x\"\n\n\ndef keep(x, sink: list):\n    sink.append(x)\n\n\ndef fresh():\n    return Model()\n",
    );
    let local = report(&p, "rename");
    assert_eq!(local["changes"]["class_attrs"], Value::Null);
    assert!(
        local["changes"]["class_attrs_needs"]
            .as_str()
            .unwrap()
            .contains("MUT112")
    );
    assert_eq!(local["retains"]["kept"], Value::Null);
    assert_eq!(local["returns"]["new_object"], Value::Null);
    let selected = report_with(&p, &["rename", "--extend-select", "MUT112"]);
    assert_eq!(
        selected["changes"]["class_attrs"],
        serde_json::json!([{"class": "m.Model", "attr": "name", "kind": "direct_attr", "fresh": false}])
    );
    assert_eq!(strings(&selected["purity"]["because"]), ["mutates-params"]);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"names\"\ntargets = [\"Model.name\"]\nallowed-writers = [\"set_name\"]\n",
    );
    let owned = report(&p, "keep");
    // `sink` is handed to `list.append`, code heki does not follow.
    assert_eq!(owned["retains"]["kept"], serde_json::json!(["x", "sink"]));
    assert_eq!(owned["retains"]["stored"], serde_json::json!(["x"]));
    assert_eq!(report(&p, "fresh")["returns"]["new_object"], "own");
    assert_eq!(report(&p, "rename")["returns"]["new_object"], "no");
}

const INITIALIZATION: &str = r#"from __future__ import annotations


class Node:
    def __init__(self, members: list[Node]) -> None:
        self.members = members
        _link(self)

    def relink(self) -> None:
        _link(self)


def _link(node: Node) -> None:
    node.optional = len(node.members) > 1


def link_all(nodes: list[Node]) -> None:
    for n in nodes:
        _link(n)


def constructs(members: list[Node]) -> Node:
    return Node(members)


def relinks(node: Node) -> None:
    node.relink()
"#;

/// A class's own initialization writes the object it constructs, through the helpers it passes
/// `self` to too (as `EFF201` judges it): constructing a node changes no existing object, while
/// the same helper called by a method after `__init__` returned, or on other nodes, does.
#[test]
fn an_initializer_and_its_helpers_write_the_object_it_constructs() {
    let p = Project::new("inspect_initialization");
    p.write("m.py", INITIALIZATION);
    let r = |symbol: &str| report_with(&p, &[symbol, "--extend-select", "MUT112"]);
    let attrs = |v: &Value| -> Vec<(String, bool)> {
        (v["changes"]["class_attrs"].as_array().unwrap().iter())
            .map(|w| (w["attr"].as_str().unwrap().to_owned(), w["fresh"] == true))
            .collect()
    };
    let constructs = r("constructs");
    assert_eq!(
        attrs(&constructs),
        [("members".to_owned(), true), ("optional".to_owned(), true)]
    );
    assert_eq!(constructs["purity"]["verdict"], "pure");
    assert_eq!(r("Node.__init__")["purity"]["verdict"], "pure");
    for writer in ["relinks", "Node.relink", "link_all"] {
        let w = r(writer);
        assert_eq!(attrs(&w), [("optional".to_owned(), false)], "{writer}");
        assert_eq!(strings(&w["purity"]["because"]), ["mutates-params"]);
    }
    let (code, out, err) = p.heki(&["inspect", "constructs", "--extend-select", "MUT112"]);
    assert_eq!(code, 0, "{err}");
    assert!(flat(&out).contains("\nchanges none\n"), "{out}");
}

#[test]
fn return_origins() {
    let p = facts_project("inspect_returns");
    let origins = |f: &str| report(&p, f)["returns"]["origins"].clone();
    assert_eq!(origins("ident")["params"], serde_json::json!(["x"]));
    assert_eq!(origins("first")["elements_of"], serde_json::json!(["xs"]));
    assert_eq!(origins("fresh")["new"], true);
    assert_eq!(origins("Store.conn")["held"], true);
    let users = users_project("inspect_returns_none");
    assert_eq!(
        report(&users, "outer.<locals>.inner")["returns"]["origins"],
        Value::Null
    );
}

#[test]
fn purity_rests_on_evidence_and_says_what_is_unknown() {
    let p = Project::new("inspect_purity");
    p.write(
        "m.py",
        "class Model:\n    def __init__(self):\n        self.name = \"\"\n\n\ndef make() -> Model:\n    return Model()\n\n\ndef top(x):\n    return middle(x)\n\n\ndef middle(x):\n    return bottom(x)\n\n\ndef bottom(x):\n    return x.anything()\n\n\ndef run(code):\n    exec(code)\n\n\ndef gen(x):\n    yield x.anything()\n\n\ndef creates(x):\n    gen(x)\n    return 1\n\n\ndef touch():\n    make().name = \"x\"\n\n\nclass Base:\n    def step(self):\n        raise NotImplementedError\n\n\nimport abc\n\n\nclass Shape(abc.ABC):\n    @abc.abstractmethod\n    def area(self):\n        ...\n",
    );
    let top = report(&p, "top");
    assert_eq!(top["purity"]["verdict"], "unknown");
    assert_eq!(
        top["purity"]["because"],
        serde_json::json!(["unresolved-calls"])
    );
    assert_eq!(top["purity"]["unknown_at"]["fqn"], "m.bottom");
    assert_eq!(
        hops(&top["purity"]["unknown_at"]["chain"]),
        [(11, "m.middle".to_owned()), (15, "m.bottom".to_owned())]
    );
    assert_eq!(report(&p, "run")["purity"]["verdict"], "unknown");
    // The generator is created and dropped: its body never runs.
    assert_eq!(report(&p, "creates")["purity"]["verdict"], "pure");
    // The object it changes is one the call made.
    assert_eq!(report(&p, "touch")["purity"]["verdict"], "pure");
    assert_eq!(
        report(&p, "Shape.area")["purity"]["because"],
        serde_json::json!(["no-body"])
    );
    assert_eq!(report(&p, "Shape.area")["function"]["abstract"], true);
    let assumes = strings(&top["purity"]["assumes"]);
    assert_eq!(assumes.len(), 5);
    let users = users_project("inspect_purity_impure");
    let load = report(&users, "Loader.load");
    assert_eq!(load["purity"]["verdict"], "impure");
    assert_eq!(
        load["purity"]["because"],
        serde_json::json!(["global-state", "sleep", "net", "mutates-params"])
    );
    // The call each stands on, none for a change the body itself makes.
    let evidence: Vec<_> = (load["purity"]["evidence"].as_array().unwrap().iter())
        .map(|e| {
            let lines = hops(&e["chain"]).into_iter().map(|(line, _)| line);
            (
                e["target"].as_str().unwrap(),
                e["call"].as_str(),
                lines.collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        evidence,
        [
            ("global-state", None, vec![]),
            ("sleep", Some("time.sleep"), vec![15, 34]),
            ("net", Some("requests.get"), vec![15, 35]),
            (
                "mutates-params",
                Some("pkg.users.Loader._remember"),
                vec![14]
            ),
        ]
    );
    assert_eq!(report(&users, "pure")["purity"]["verdict"], "pure");
}

/// A call of a library function the catalog has no entry for runs code heki does not see: the
/// function making it, and every caller it runs in, is `unknown`, whether the package is one the
/// catalog lists or not.
#[test]
fn purity_is_unknown_below_a_library_call_the_catalog_does_not_list() {
    let p = Project::new("inspect_purity_uncatalogued");
    p.write(
        "m.py",
        "import requests\nimport vendor\n\n\ndef named(items: list[str]) -> None:\n    vendor.out.writelines(items)\n\n\ndef caller(items: list[str]) -> None:\n    named(items)\n\n\ndef unlisted(url: str) -> None:\n    requests.not_listed(url)\n\n\ndef both(x, items: list[str]) -> None:\n    x.anything()\n    vendor.out.writelines(items)\n",
    );
    let named = report(&p, "named");
    assert_eq!(named["purity"]["verdict"], "unknown");
    assert_eq!(
        named["purity"]["because"],
        serde_json::json!(["unknown:vendor"])
    );
    assert_eq!(named["purity"]["unknown_at"]["fqn"], "m.named");
    let caller = report(&p, "caller");
    assert_eq!(caller["purity"]["verdict"], "unknown");
    assert_eq!(
        caller["purity"]["because"],
        serde_json::json!(["unknown:vendor"])
    );
    assert_eq!(
        hops(&caller["purity"]["unknown_at"]["chain"]),
        [(10, "m.named".to_owned())]
    );
    assert_eq!(
        report(&p, "unlisted")["purity"]["because"],
        serde_json::json!(["unknown:requests"])
    );
    assert_eq!(
        report(&p, "both")["purity"]["because"],
        serde_json::json!(["unknown:vendor", "unresolved-calls"])
    );
}

/// Values whose type says nothing of the code a call on them runs.
const OPAQUE: &str = r#"import collections.abc
import typing
from typing import Any, Callable, Optional


def on_any(x: Any):
    x.save()


def on_object(x: object):
    x.save()


def on_attribute_of_any(x: typing.Any):
    x.conn.save()


def on_optional_any(x: Optional[Any]):
    if x is not None:
        x.save()


def builds_any_class(cls: type[Any]):
    cls()


def calls_callable(cb: Callable[[], None]):
    cb()


def calls_abc_callable(cb: collections.abc.Callable[[], None]):
    cb()


def calls_bare_callable(cb: Callable):
    cb()


def calls_untyped(cb):
    cb()


def calls_unbound():
    undefined_helper()


class Holder:
    def __init__(self, client: Any):
        self.client = client

    def fetch(self):
        return self.client.get()


def through_holder(h: Holder):
    return h.fetch()


def known(x: object):
    print(x)
    return len(str(x))
"#;

#[test]
fn calls_on_values_whose_type_says_nothing_are_unresolved() {
    let p = Project::new("inspect_opaque_calls");
    p.write("m.py", OPAQUE);
    for name in [
        "on_any",
        "on_object",
        "on_attribute_of_any",
        "on_optional_any",
        "builds_any_class",
        "calls_callable",
        "calls_abc_callable",
        "calls_bare_callable",
        "calls_untyped",
        "calls_unbound",
        "Holder.fetch",
    ] {
        let purity = &report(&p, name)["purity"];
        assert_eq!(purity["verdict"], "unknown", "{name}: {purity:#}");
        assert_eq!(
            purity["because"],
            serde_json::json!(["unresolved-calls"]),
            "{name}"
        );
        assert_eq!(purity["unknown_at"]["fqn"], format!("m.{name}"), "{name}");
    }
    let through = report(&p, "through_holder");
    assert_eq!(through["purity"]["verdict"], "unknown");
    assert_eq!(through["purity"]["unknown_at"]["fqn"], "m.Holder.fetch");
    // Builtins called with such a value are known: `print` writes to the output.
    let known = report(&p, "known");
    assert_eq!(known["purity"]["verdict"], "impure", "{known:#}");
    assert_eq!(known["purity"]["because"], json!(["output"]));
}

/// Methods called on constants, on locals and module names bound only to constants, and the
/// shapes that typed their receivers already (an annotation, an f-string).
const CONSTANTS: &str = r#"SEP = ", "


def joined(xs: list[str]) -> str:
    return ", ".join(xs)


def stripped() -> str:
    return "  hi  ".strip()


def through_local(xs: list[str]) -> str:
    sep = ", "
    return sep.join(xs)


def either_constant(c: bool, xs: list[str]) -> str:
    sep = ", " if c else "; "
    return sep.join(xs)


def through_module_name(xs: list[str]) -> str:
    return SEP.join(xs)


def raw(xs: list[bytes]) -> bytes:
    return b",".join(xs)


def bits() -> int:
    return (42).bit_length()


def whole() -> bool:
    return (1.5).is_integer()


def flag() -> int:
    return True.bit_length()


def annotated(s: str) -> str:
    return s.strip()


def formatted(x: int) -> str:
    return f"{x}".lower()


def constant_or_unknown(c: bool, x):
    v = "a" if c else x
    return v.strip()
"#;

#[test]
fn methods_of_constants_are_their_builtin_class_methods() {
    let p = Project::new("inspect_constant_receivers");
    p.write("m.py", CONSTANTS);
    for name in [
        "joined",
        "stripped",
        "through_local",
        "either_constant",
        "through_module_name",
        "raw",
        "bits",
        "whole",
        "flag",
        "annotated",
        "formatted",
    ] {
        let purity = &report(&p, name)["purity"];
        assert_eq!(purity["verdict"], "pure", "{name}: {purity:#}");
    }
    // A local a constant binds on one path only has no class on the other.
    let purity = &report(&p, "constant_or_unknown")["purity"];
    assert_eq!(purity["verdict"], "unknown", "{purity:#}");
    assert_eq!(purity["because"], serde_json::json!(["unresolved-calls"]));
}

/// A dispatch through a table heki does not resolve (another function adds to it), in functions
/// that also write.
const DISPATCH: &str = r#"from typing import Callable


class Field:
    def __init__(self):
        self.required = False


def _flag(field: Field) -> None:
    field.required = True


TABLE: dict[str, Callable[[Field], None]] = {"flag": _flag}


def register(name: str, run: Callable[[Field], None]) -> None:
    TABLE[name] = run


def only_dispatches(field: Field) -> None:
    TABLE["flag"](field)


def writes_and_dispatches(field: Field, other: Field) -> None:
    other.required = False
    TABLE["flag"](field)


def calls_one_that_dispatches(field: Field, other: Field) -> None:
    other.required = False
    only_dispatches(field)


def vague(x):
    return x.thing()


def through_both(field: Field, other: Field, x):
    calls_one_that_dispatches(field, other)
    vague(x)
"#;

fn unknown_fqns(purity: &Value) -> Vec<String> {
    purity["unknown_reach"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["fqn"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn unresolved_calls_in_reach_are_named_whatever_the_verdict() {
    let p = Project::new("inspect_unknown_reach");
    p.write("m.py", DISPATCH);
    let only = &report(&p, "only_dispatches")["purity"];
    assert_eq!(only["verdict"], "unknown");
    assert_eq!(only["unknown_at"]["fqn"], "m.only_dispatches");
    // A function that writes is impure, and still names the call heki cannot follow.
    let writes = &report(&p, "writes_and_dispatches")["purity"];
    assert_eq!(writes["verdict"], "impure");
    assert_eq!(
        writes["because"],
        serde_json::json!(["mutates-params", "unresolved-calls"])
    );
    assert_eq!(writes["unknown_at"]["fqn"], "m.writes_and_dispatches");
    assert_eq!(writes["unknown_at"]["chain"], serde_json::json!([]));
    // So does every caller, with the chain down to it.
    let calls = &report(&p, "calls_one_that_dispatches")["purity"];
    assert_eq!(calls["verdict"], "impure");
    assert_eq!(calls["unknown_at"]["fqn"], "m.only_dispatches");
    assert_eq!(
        hops(&calls["unknown_at"]["chain"]),
        [(31, "m.only_dispatches".to_owned())]
    );
    // Every one reached, nearest first; `unknown_at` is the first.
    let both = &report(&p, "through_both")["purity"];
    assert_eq!(both["verdict"], "impure");
    assert_eq!(unknown_fqns(both), ["m.vague", "m.only_dispatches"]);
    assert_eq!(both["unknown_at"], both["unknown_reach"]["entries"][0]);
    assert_eq!(
        hops(&both["unknown_reach"]["entries"][1]["chain"]),
        [
            (39, "m.calls_one_that_dispatches".to_owned()),
            (31, "m.only_dispatches".to_owned())
        ]
    );
    assert_eq!(both["unknown_reach"]["truncated"], false);
    let known = &report(&p, "_flag")["purity"];
    assert_eq!(known["verdict"], "impure");
    assert_eq!(known["unknown_at"], Value::Null);
    assert_eq!(known["unknown_reach"]["entries"], serde_json::json!([]));
    let (code, out, err) = p.heki(&["inspect", "through_both"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(
            "  impure: mutates-params, unresolved-calls\n    mutates-params  m.py:39 m.calls_one_that_dispatches\n  cannot follow\n    vague            m.py:40 m.vague\n    only_dispatches  m.py:39 m.calls_one_that_dispatches -> m.py:31 m.only_dispatches\n"
        ),
        "{out}"
    );
}

#[test]
fn the_functions_heki_cannot_follow_stop_at_their_cap() {
    let p = Project::new("inspect_unknown_cap");
    let mut src = String::new();
    for i in 0..101 {
        src.push_str(&format!("def vague{i}(x):\n    return x.thing()\n\n\n"));
    }
    let calls = |n: usize| -> String { (0..n).map(|i| format!("    vague{i}(x)\n")).collect() };
    src.push_str(&format!("def hundred(x):\n{}\n\n", calls(100)));
    src.push_str(&format!("def more(x):\n{}", calls(101)));
    p.write("m.py", &src);
    let hundred = &report(&p, "hundred")["purity"];
    assert_eq!(unknown_fqns(hundred).len(), 100);
    assert_eq!(hundred["unknown_reach"]["truncated"], false);
    let more = &report(&p, "more")["purity"];
    assert_eq!(
        unknown_fqns(more),
        (0..100).map(|i| format!("m.vague{i}")).collect::<Vec<_>>()
    );
    assert_eq!(more["unknown_reach"]["truncated"], true);
    let (code, out, err) = p.heki(&["inspect", "more"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("  cannot follow (the first 100)\n"), "{out}");
}

const CALLERS: &str = r#"class Base:
    def step(self):
        return 1


class Sub(Base):
    def step(self):
        return 2


def run(b: Base):
    return b.step()


def leaf(x):
    return x


def mid(x):
    return leaf(x)


def upper(x):
    return mid(x)


def top(x):
    return upper(x)


def batch(xs):
    for x in xs:
        leaf(x)


def rec(n):
    if n:
        return rec(n - 1)
    return leaf(n)


async def job():
    return 1


async def waits():
    await job()


def rows():
    yield 1


def walks():
    for r in rows():
        print(r)


def relay(items):
    for i in items:
        print(i)


def hands():
    relay(rows())


class Box:
    @property
    def size(self):
        return 1


def show(b: Box):
    return b.size
"#;

/// The caller entries of a report, as `(fqn, depth, role)`.
fn callers_of(r: &Value) -> Vec<(String, u64, String)> {
    r["callers"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["fqn"].as_str().unwrap().to_owned(),
                c["depth"].as_u64().unwrap(),
                strings(&c["roles"]).join(", "),
            )
        })
        .collect()
}

#[test]
fn callers_say_how_and_where_they_call() {
    let p = Project::new("inspect_callers");
    p.write("m.py", CALLERS);
    let leaf = report(&p, "leaf");
    let entries = leaf["callers"]["entries"].as_array().unwrap();
    let batch = entries.iter().find(|c| c["fqn"] == "m.batch").unwrap();
    assert_eq!(batch["in_loop"], true);
    assert_eq!(batch["role"], "call");
    assert_eq!(batch["roles"], serde_json::json!(["call"]));
    let mid = entries.iter().find(|c| c["fqn"] == "m.mid").unwrap();
    assert_eq!(
        (&mid["in_loop"], &mid["role"]),
        (&Value::from(false), &Value::from("return"))
    );
    assert_eq!(leaf["callers"]["depth"], 1);
    let deep = report_with(&p, &["leaf", "--callers", "--depth", "2"]);
    let found = callers_of(&deep);
    assert!(
        found.contains(&("m.upper".to_owned(), 2, "return".to_owned())),
        "{found:?}"
    );
    assert!(!found.iter().any(|(f, _, _)| f == "m.top"), "{found:?}");
    let upper = deep["callers"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["fqn"] == "m.upper")
        .unwrap();
    assert_eq!(upper["via"], "m.mid");
    // Recursion: the function is its own caller, listed once.
    let rec = report_with(&p, &["rec", "--callers", "--depth", "5"]);
    assert_eq!(
        callers_of(&rec),
        [("m.rec".to_owned(), 1, "return".to_owned())]
    );
    let step = report(&p, "Base.step");
    assert_eq!(step["callers"]["entries"][0]["candidates"], 2);
    assert_eq!(report(&p, "job")["callers"]["entries"][0]["awaited"], true);
    let rows = callers_of(&report(&p, "rows"));
    assert!(
        rows.contains(&("m.walks".to_owned(), 1, "iterate".to_owned())),
        "{rows:?}"
    );
    assert!(
        rows.contains(&("m.hands".to_owned(), 1, "call, through".to_owned())),
        "{rows:?}"
    );
    assert_eq!(
        callers_of(&report(&p, "Box.size")),
        [("m.show".to_owned(), 1, "property".to_owned())]
    );
}

/// `(fqn, line, candidates)` of each callee.
fn callees_of(r: &Value) -> Vec<(String, u64, u64)> {
    (r["callees"].as_array().unwrap().iter())
        .map(|c| {
            (
                c["fqn"].as_str().unwrap().to_owned(),
                c["line"].as_u64().unwrap(),
                c["candidates"].as_u64().unwrap(),
            )
        })
        .collect()
}

const CALLEES: &str = r#"from m import Box, leaf


class Made:
    def __init__(self, x):
        self.x = x


def builds(xs, fn):
    fn(xs)
    print(xs)
    return Made(leaf(xs)), [leaf(x) for x in xs], Box, sum(leaf(x) for x in xs)
"#;

#[test]
fn callees_are_the_project_functions_the_calls_run() {
    let p = Project::new("inspect_callees");
    p.write("m.py", CALLERS)
        .write("pkg/__init__.py", "")
        .write("pkg/n.py", CALLEES);
    let callees = |symbol: &str| callees_of(&report(&p, symbol));
    let one = |fqn: &str, line| (fqn.to_owned(), line, 1);
    // A call a subclass overrides the method of runs one of two candidates, each listed.
    assert_eq!(
        callees("run"),
        [
            ("m.Base.step".to_owned(), 12, 2),
            ("m.Sub.step".to_owned(), 12, 2)
        ]
    );
    // A function calling nothing of the project, or only library functions, has none.
    assert_eq!(callees("leaf"), []);
    assert_eq!(callees("batch"), [one("m.leaf", 33)]);
    // Recursion, an awaited call, a property read, and a generator listed once at its call,
    // where its result is iterated too.
    assert_eq!(callees("rec"), [one("m.rec", 38), one("m.leaf", 39)]);
    assert_eq!(callees("waits"), [one("m.job", 47)]);
    assert_eq!(callees("show"), [one("m.Box.size", 75)]);
    assert_eq!(callees("walks"), [one("m.rows", 55)]);
    assert_eq!(callees("hands"), [one("m.relay", 65), one("m.rows", 65)]);
    // A construction runs the class's `__init__`; a comprehension's calls are the function's,
    // a generator expression is a function of its own, and a call heki cannot resolve, a
    // library call, and a class named without a call are none.
    let builds = report(&p, "pkg.n.builds");
    assert_eq!(
        callees_of(&builds),
        [
            one("pkg.n.Made.__init__", 12),
            one("m.leaf", 12),
            one("m.leaf", 12),
            one("pkg.n.builds.<locals>.<genexpr>", 12),
        ]
    );
    let first = &builds["callees"][0];
    assert_eq!(
        (&first["path"], &first["column"]),
        (&json!("pkg/n.py"), &json!(12))
    );
}

#[test]
fn caller_lists_stop_at_their_caps() {
    let p = Project::new("inspect_caller_caps");
    let mut src = String::from("def target():\n    return 1\n");
    for i in 0..120 {
        src.push_str(&format!("\n\ndef caller{i}():\n    return target()\n"));
    }
    p.write("m.py", &src);
    let direct = report(&p, "target");
    assert_eq!(direct["callers"]["count"], 100);
    assert_eq!(direct["callers"]["truncated"], true);
    let all = report_with(&p, &["target", "--callers"]);
    assert_eq!(all["callers"]["count"], 120);
    assert_eq!(all["callers"]["truncated"], false);
    // The tests pytest calls a fixture for count against the same cap.
    let fixture = "import pytest\n\n\n@pytest.fixture\ndef value():\n    return 1\n";
    p.write("tests/__init__.py", "");
    p.write("tests/conftest.py", fixture);
    let tests: String = (0..120)
        .map(|i| format!("def test_{i}(value):\n    pass\n\n\n"))
        .collect();
    p.write("tests/test_many.py", &tests);
    let direct = report(&p, "tests.conftest.value");
    assert_eq!(direct["callers"]["count"], 100);
    assert_eq!(direct["callers"]["truncated"], true);
}

/// A pytest suite: fixtures in a `conftest.py`, one overriding another by name in a nearer
/// `conftest.py`, one in a class body, one of a plugin `pytest_plugins` names, autouse fixtures
/// (one a `conftest.py` imports), `usefixtures` marks, and a fixture requesting another.
const PYTEST_SUITE: &[(&str, &str)] = &[
    ("conftest.py", "pytest_plugins = [\"tests.plugin\"]\n"),
    ("sel/__init__.py", ""),
    (
        "sel/core.py",
        "def changed():\n    return 1\n\n\ndef other():\n    return 2\n",
    ),
    ("tests/__init__.py", ""),
    (
        "tests/conftest.py",
        r#"import pytest

from sel.core import changed


@pytest.fixture
def value():
    return changed()


@pytest.fixture
def marked():
    changed()


@pytest.fixture
def wrapped(value):
    return value
"#,
    ),
    (
        "tests/test_param.py",
        r#"import pytest


def test_uses(value):
    assert value == 1


def test_missing(missing):
    pass


def test_wrapped(wrapped):
    pass


async def test_async(value):
    pass


def test_plugged(plugged):
    pass


@pytest.mark.parametrize("value", [3])
def test_direct(value):
    pass


@pytest.mark.parametrize("value", [3], indirect=True)
def test_indirect(value):
    pass


@pytest.mark.parametrize(("value", "plugged"), [(3, 4)], indirect=["value"])
def test_listed(value, plugged):
    pass


FIXTURES = ["value"]


@pytest.mark.parametrize("value", [3], indirect=FIXTURES)
def test_named_list(value):
    pass


def helper(value):
    return value
"#,
    ),
    (
        "tests/plugin.py",
        "import pytest\n\nfrom sel.core import changed\n\n\n@pytest.fixture\ndef plugged():\n    return changed()\n",
    ),
    (
        "tests/shared.py",
        "import pytest\n\nfrom sel.core import other\n\n\n@pytest.fixture(autouse=True)\ndef cleanup():\n    other()\n",
    ),
    (
        "tests/bases.py",
        "import pytest\n\n\n@pytest.mark.usefixtures(\"marked\")\nclass Marked:\n    pass\n",
    ),
    (
        "tests/test_mark.py",
        r#"import pytest

from tests.bases import Marked

requires_marked = pytest.mark.usefixtures("marked")


@pytest.mark.usefixtures("marked")
def test_marked():
    pass


@pytest.mark.usefixtures("marked")
class TestMarked:
    def test_in_class(self):
        pass


class TestBody:
    pytestmark = pytest.mark.usefixtures("marked")

    def test_body(self):
        pass


class TestChild(Marked):
    def test_child(self):
        pass


def test_plain():
    pass
"#,
    ),
    (
        "tests/test_module_mark.py",
        "import pytest\n\npytestmark = [pytest.mark.usefixtures(\"marked\")]\n\n\ndef test_in_module():\n    pass\n",
    ),
    (
        "tests/test_module_param.py",
        "import pytest\n\npytestmark = [pytest.mark.usefixtures(\"marked\"), pytest.mark.parametrize(\"value\", [5])]\n\n\ndef test_param_module(value):\n    pass\n",
    ),
    (
        "tests/test_off.py",
        r#"import pytest

from sel.core import changed


class Base:
    @pytest.fixture(autouse=True)
    def reset(self):
        changed()


class TestOn(Base):
    def test_on(self):
        pass


class TestOff(Base):
    pytestmark = pytest.mark.parametrize("value", [5])

    @pytest.fixture
    def reset(self):
        pass

    def test_off(self, value):
        pass
"#,
    ),
    (
        "tests/test_class.py",
        r#"import pytest

from sel.core import changed


class TestGroup:
    @pytest.fixture
    def local(self):
        return changed()

    def test_local(self, local):
        pass
"#,
    ),
    ("tests/sub/__init__.py", ""),
    (
        "tests/sub/conftest.py",
        r#"import pytest

from sel.core import other
from tests.shared import cleanup  # noqa: F401


@pytest.fixture
def value():
    return other()


@pytest.fixture(autouse=True)
def reset():
    other()


@pytest.fixture
def wrapped(wrapped):
    return wrapped
"#,
    ),
    (
        "tests/sub/test_near.py",
        "def test_near(value):\n    pass\n\n\ndef test_deep(marked):\n    pass\n\n\ndef test_sub_wrapped(wrapped):\n    pass\n",
    ),
];

/// The caller entries pytest makes by calling a fixture function, as `depth caller <- callee:
/// name by` (no callee at depth 1), with `(of n)` when it may call `n` fixture functions for
/// the name.
fn fixture_callers(r: &Value) -> Vec<String> {
    (r["callers"]["entries"].as_array().unwrap().iter())
        .filter(|c| c.get("fixture").is_some())
        .map(|c| {
            let fixture = &c["fixture"];
            let of = match c["candidates"].as_u64().unwrap() {
                1 => String::new(),
                n => format!(" (of {n})"),
            };
            let via = (c["via"].as_str()).map_or_else(String::new, |via| format!(" <- {via}"));
            format!(
                "{} {}{via}: {} {}{of}",
                c["depth"],
                c["fqn"].as_str().unwrap(),
                fixture["name"].as_str().unwrap(),
                fixture["by"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn callers_include_the_tests_and_fixtures_pytest_calls_a_fixture_for() {
    let p = Project::new("inspect_fixture_callers");
    for (path, text) in PYTEST_SUITE {
        p.write(path, text);
    }
    // As `pytest --fixtures-per-test` binds them: `test_near` gets the `value` of its own
    // directory's `conftest.py`, and so does `wrapped` for `test_sub_wrapped`; `test_missing`
    // requests a name no fixture has, `test_direct`, `test_off` and `test_param_module` get
    // `value` from a parametrize mark, `helper` is no test, the mark bound to `requires_marked`
    // applies to no test, `TestOff` turns the autouse `reset` of its base off, and the autouse
    // fixtures of `tests/sub` run for the tests below it only.
    let changed = report_with(&p, &["sel.core.changed", "--callers", "--depth", "3"]);
    let marked = "tests.conftest.marked";
    let value = "tests.conftest.value";
    assert_eq!(
        fixture_callers(&changed),
        [
            format!("2 tests.sub.test_near.test_deep <- {marked}: marked parameter"),
            format!("2 tests.test_mark.TestBody.test_body <- {marked}: marked usefixtures"),
            format!("2 tests.test_mark.TestChild.test_child <- {marked}: marked usefixtures"),
            format!("2 tests.test_mark.TestMarked.test_in_class <- {marked}: marked usefixtures"),
            format!("2 tests.test_mark.test_marked <- {marked}: marked usefixtures"),
            format!("2 tests.test_module_mark.test_in_module <- {marked}: marked usefixtures"),
            format!("2 tests.test_module_param.test_param_module <- {marked}: marked usefixtures"),
            format!("2 tests.conftest.wrapped <- {value}: value parameter (of 2)"),
            format!("2 tests.test_param.test_async <- {value}: value parameter"),
            format!("2 tests.test_param.test_indirect <- {value}: value parameter"),
            format!("2 tests.test_param.test_listed <- {value}: value parameter"),
            format!("2 tests.test_param.test_named_list <- {value}: value parameter"),
            format!("2 tests.test_param.test_uses <- {value}: value parameter"),
            "2 tests.test_param.test_plugged <- tests.plugin.plugged: plugged parameter".into(),
            "2 tests.test_class.TestGroup.test_local <- tests.test_class.TestGroup.local: local parameter".into(),
            "2 tests.test_off.TestOn.test_on <- tests.test_off.Base.reset: reset autouse".into(),
            // A fixture requesting the name it defines gets the one its place overrides.
            "3 tests.sub.conftest.wrapped <- tests.conftest.wrapped: wrapped parameter".into(),
            "3 tests.test_param.test_wrapped <- tests.conftest.wrapped: wrapped parameter".into(),
        ]
    );
    let other = report_with(&p, &["sel.core.other", "--callers", "--depth", "2"]);
    let near = "tests.sub.test_near";
    assert_eq!(
        fixture_callers(&other),
        [
            format!("2 {near}.test_deep <- tests.shared.cleanup: cleanup autouse"),
            format!("2 {near}.test_near <- tests.shared.cleanup: cleanup autouse"),
            format!("2 {near}.test_sub_wrapped <- tests.shared.cleanup: cleanup autouse"),
            format!("2 {near}.test_deep <- tests.sub.conftest.reset: reset autouse"),
            format!("2 {near}.test_near <- tests.sub.conftest.reset: reset autouse"),
            format!("2 {near}.test_sub_wrapped <- tests.sub.conftest.reset: reset autouse"),
            "2 tests.conftest.wrapped <- tests.sub.conftest.value: value parameter (of 2)".into(),
            format!("2 {near}.test_near <- tests.sub.conftest.value: value parameter"),
        ]
    );
    // The direct callers of a fixture are the tests and fixtures requesting it.
    let callers_text = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol]);
        assert_eq!(code, 0, "{err}");
        let lines = out.lines().skip_while(|l| !l.starts_with("callers"));
        lines
            .take_while(|l| !l.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        callers_text("tests.conftest.value"),
        [
            "callers  6",
            "  wrapped  tests/conftest.py:17  (fixture value, 1 of 2 candidates)",
            "  test_param.test_async  tests/test_param.py:16  (fixture value)",
            "  test_param.test_indirect  tests/test_param.py:30  (fixture value)",
            "  test_param.test_listed  tests/test_param.py:35  (fixture value)",
            "  test_param.test_named_list  tests/test_param.py:43  (fixture value)",
            "  test_param.test_uses  tests/test_param.py:4  (fixture value)",
        ]
    );
    assert_eq!(
        callers_text("tests.sub.conftest.reset"),
        [
            "callers  3",
            "  test_near.test_deep  tests/sub/test_near.py:5  (autouse fixture reset)",
            "  test_near.test_near  tests/sub/test_near.py:1  (autouse fixture reset)",
            "  test_near.test_sub_wrapped  tests/sub/test_near.py:9  (autouse fixture reset)",
        ]
    );
    let usefixtures = callers_text(marked);
    assert_eq!(
        usefixtures[..3],
        [
            "callers  7",
            "  test_near.test_deep  tests/sub/test_near.py:5  (fixture marked)",
            "  TestBody.test_body  tests/test_mark.py:22  (usefixtures marked)",
        ]
    );
    let off = callers_text("tests.test_off.TestOff.reset");
    assert_eq!(off[0], "callers    none in the checked files");
    // Settings that change which functions pytest collects leave the tests unknown.
    let settings =
        "[project]\nname = \"t\"\n\n[tool.pytest.ini_options]\npython_functions = [\"check_*\"]\n";
    p.write("pyproject.toml", settings);
    let changed = report_with(&p, &["sel.core.changed", "--callers", "--depth", "3"]);
    assert_eq!(fixture_callers(&changed), Vec::<String>::new());
}

#[test]
fn a_fixture_two_plugins_give_lists_each_as_a_candidate() {
    let p = Project::new("inspect_fixture_plugins");
    let plugged = "import pytest\n\n\n@pytest.fixture\ndef plugged():\n    return 1\n";
    p.write("conftest.py", "pytest_plugins = [\"tests.plugin\"]\n");
    p.write("tests/__init__.py", "");
    p.write("tests/plugin.py", plugged);
    p.write("tests/plugin2.py", plugged);
    p.write("tests/test_one.py", "def test_one(plugged):\n    pass\n");
    p.write(
        "tests/test_two.py",
        "pytest_plugins = [\"tests.plugin2\"]\n\n\ndef test_two(plugged):\n    pass\n",
    );
    // pytest registers the plugins in an order heki does not follow: either may serve a test.
    let r = report(&p, "tests.plugin.plugged");
    assert_eq!(
        fixture_callers(&r),
        [
            "1 tests.test_one.test_one: plugged parameter (of 2)",
            "1 tests.test_two.test_two: plugged parameter (of 2)",
        ]
    );
}

/// A suite where pytest collects tests a test file defines, imports, star-imports, or inherits,
/// `unittest` cases, classes `__test__` turns on and off, and tests with marks bound to names.
const COLLECTED_SUITE: &[(&str, &str)] = &[
    ("helpers/__init__.py", ""),
    (
        "helpers/fixtures.py",
        r#"import pytest


@pytest.fixture
def base(base):
    return base + 1
"#,
    ),
    (
        "sel/__init__.py",
        r#"from .core import changed

__all__ = ["changed"]
"#,
    ),
    (
        "sel/core.py",
        r#"def changed() -> int:
    return 1


def other() -> int:
    return 2
"#,
    ),
    ("tests/__init__.py", ""),
    (
        "tests/test_abstract.py",
        r#"from abc import ABC, abstractmethod

from sel.core import changed


class TestStorage(ABC):
    @abstractmethod
    def make(self): ...

    def test_roundtrip(self):
        assert changed() == self.make()


class TestMemory(TestStorage):
    def make(self):
        return 1
"#,
    ),
    (
        "tests/conftest.py",
        r#"import pytest

from sel.core import changed


@pytest.fixture
def db():
    return changed()


@pytest.fixture
def base():
    return changed()


@pytest.fixture
def value():
    return changed()
"#,
    ),
    (
        "tests/marks.py",
        r#"import pytest

needs_db = pytest.mark.usefixtures("db")
"#,
    ),
    ("tests/sub/__init__.py", ""),
    (
        "tests/sub/conftest.py",
        "from helpers.fixtures import base  # noqa: F401\n",
    ),
    (
        "tests/sub/test_api.py",
        "def test_api(base):\n    assert base == 2\n",
    ),
    (
        "tests/support.py",
        r#"from sel import changed


class TestShared:
    def test_one(self):
        assert changed() == 1
"#,
    ),
    (
        "tests/test_alias.py",
        r#"from sel import changed as c


def test_alias():
    assert c() == 1
"#,
    ),
    (
        "tests/test_dynamic.py",
        r#"import unittest

from sel import core


def run(name):
    return getattr(core, name)()


def test_dynamic():
    assert run("other") == 2


class TestAsync(unittest.IsolatedAsyncioTestCase):
    async def test_async(self):
        assert core.other() == 2
"#,
    ),
    (
        "tests/test_fixture.py",
        "def test_uses_fixture(value: int):\n    assert value == 1\n",
    ),
    (
        "tests/test_imported.py",
        r#"from tests.support import TestShared

__all__ = ["TestShared"]
"#,
    ),
    (
        "tests/test_imported_mark.py",
        r#"from tests.marks import needs_db


@needs_db
def test_imported_mark():
    assert True


@needs_db
class TestImportedMark:
    def test_in_class(self):
        assert True
"#,
    ),
    (
        "tests/test_imported_pytestmark.py",
        r#"from tests.marks import needs_db

pytestmark = needs_db


def test_module_mark():
    assert True


class TestClassMark:
    pytestmark = needs_db

    def test_class_mark(self):
        assert True
"#,
    ),
    (
        "tests/test_renamed_mark.py",
        r#"from tests.marks import needs_db as requires


class TestRenamed:
    pytestmark = [requires]

    def test_renamed(self):
        assert True
"#,
    ),
    (
        "tests/test_inherit.py",
        r#"from tests.support import TestShared


class TestChild(TestShared):
    pass
"#,
    ),
    (
        "tests/test_inherit2.py",
        r#"import pytest

from sel.core import changed


class DatabaseTests:
    def test_read(self, conn):
        assert conn == 1


class TestPostgres(DatabaseTests):
    @pytest.fixture
    def conn(self):
        return changed()
"#,
    ),
    (
        "tests/test_module_named.py",
        r#"import pytest

requires_db = pytest.mark.usefixtures("db")
pytestmark = requires_db


def test_in_module():
    assert True
"#,
    ),
    (
        "tests/test_module_off.py",
        r#"from sel.core import changed

__test__ = False


def test_module_off():
    assert changed() == 1
"#,
    ),
    (
        "tests/test_more.py",
        r#"import pytest

from sel.core import changed


class TestCtor:
    def __init__(self):
        self.ready = True

    def test_ctor(self):
        assert changed() == 1


class Helper:
    def test_helper(self):
        assert changed() == 1


class CheckTrue:
    __test__ = True

    def test_true(self):
        assert changed() == 1


class TestOuter:
    class TestInner:
        def test_inner(self, db):
            assert db == 1


@pytest.fixture
def test_fixture_named():
    return changed()


def test_uses_named(test_fixture_named):
    assert test_fixture_named == 1
"#,
    ),
    (
        "tests/test_named.py",
        r#"import pytest

requires_db = pytest.mark.usefixtures("db")


@requires_db
def test_named():
    assert True


@requires_db
class TestNamed:
    def test_m(self):
        assert True


def test_plain():
    assert True
"#,
    ),
    (
        "tests/test_off.py",
        r#"from sel.core import changed


class TestOff:
    __test__ = False

    def test_x(self, db):
        assert db == 1

    def test_y(self):
        assert changed() == 1


class TestOn(TestOff):
    __test__ = True


def test_fn_off():
    assert changed() == 1


test_fn_off.__test__ = False
"#,
    ),
    (
        "tests/test_star.py",
        "from tests.support import *  # noqa: F403\n",
    ),
    (
        "tests/test_unit.py",
        r#"import unittest

import pytest

from sel.core import changed


@pytest.mark.usefixtures("db")
class TestU(unittest.TestCase):
    def test_u(self):
        self.assertTrue(True)


class CheckU(unittest.TestCase):
    def test_c(self):
        self.assertEqual(changed(), 1)
"#,
    ),
    (
        "tests/test_unrelated.py",
        r#"from sel.core import other


def test_other():
    assert other() == 2
"#,
    ),
];
#[test]
fn tests_lists_the_tests_pytest_collects_that_reach_a_function() {
    let p = Project::new("inspect_tests");
    for (path, text) in COLLECTED_SUITE {
        p.write(path, text);
    }
    // As `pytest --collect-only` collects them, less `test_plain` and `test_other`, which do not
    // reach `changed`: `TestCtor` (a constructor), `Helper` (no `Test` name), `TestStorage`
    // (abstract), `TestOff`, `test_fn_off` and `test_module_off` (`__test__ = False`) are not
    // collected.
    let tests = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol, "--tests"]);
        assert_eq!(code, 0, "{err}");
        out.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let changed = [
        "tests  24  (reaching sel.core.changed)",
        "  tests/sub/test_api.py::test_api  (fixture base, tests/conftest.py:12)",
        "  tests/test_abstract.py::TestMemory::test_roundtrip  (inherited from TestStorage)",
        "  tests/test_alias.py::test_alias",
        "  tests/test_fixture.py::test_uses_fixture  (fixture value, tests/conftest.py:17)",
        "  tests/test_imported.py::TestShared::test_one  (imported from tests/support.py)",
        "  tests/test_imported_mark.py::TestImportedMark::test_in_class  (fixture db, tests/conftest.py:7)",
        "  tests/test_imported_mark.py::test_imported_mark  (fixture db, tests/conftest.py:7)",
        "  tests/test_imported_pytestmark.py::TestClassMark::test_class_mark  (fixture db, tests/conftest.py:7)",
        "  tests/test_imported_pytestmark.py::test_module_mark  (fixture db, tests/conftest.py:7)",
        "  tests/test_inherit.py::TestChild::test_one  (inherited from TestShared)",
        "  tests/test_inherit.py::TestShared::test_one  (imported from tests/support.py)",
        "  tests/test_inherit2.py::TestPostgres::test_read  (inherited from DatabaseTests)  (fixture conn, tests/test_inherit2.py:13)",
        "  tests/test_module_named.py::test_in_module  (fixture db, tests/conftest.py:7)",
        "  tests/test_more.py::CheckTrue::test_true",
        "  tests/test_more.py::TestOuter::TestInner::test_inner  (fixture db, tests/conftest.py:7)",
        "  tests/test_more.py::test_uses_named  (fixture test_fixture_named, tests/test_more.py:33)",
        "  tests/test_named.py::TestNamed::test_m  (fixture db, tests/conftest.py:7)",
        "  tests/test_named.py::test_named  (fixture db, tests/conftest.py:7)",
        "  tests/test_off.py::TestOn::test_x  (inherited from TestOff)  (fixture db, tests/conftest.py:7)",
        "  tests/test_off.py::TestOn::test_y  (inherited from TestOff)",
        "  tests/test_renamed_mark.py::TestRenamed::test_renamed  (fixture db, tests/conftest.py:7)",
        "  tests/test_star.py::TestShared::test_one  (star import of tests.support)",
        "  tests/test_unit.py::CheckU::test_c",
        "  tests/test_unit.py::TestU::test_u  (fixture db, tests/conftest.py:7)",
        // A call heki does not resolve, and a class with a base heki does not read.
        "open  2  (tests heki cannot follow: a call it does not resolve or a base class outside the project)",
        "  tests/test_dynamic.py::TestAsync::test_async",
        "  tests/test_dynamic.py::test_dynamic",
    ];
    assert_eq!(tests("sel.core.changed"), changed);
    // The fixture `db` reaches the tests requesting it by a parameter or by a mark bound to a
    // name (of the module or imported, on a test or a class or in `pytestmark`), and the
    // `unittest` case marked with it.
    assert_eq!(
        tests("tests.conftest.db")[..12],
        [
            "tests  11  (reaching tests.conftest.db)",
            "  tests/test_imported_mark.py::TestImportedMark::test_in_class  (fixture db, tests/conftest.py:7)",
            "  tests/test_imported_mark.py::test_imported_mark  (fixture db, tests/conftest.py:7)",
            "  tests/test_imported_pytestmark.py::TestClassMark::test_class_mark  (fixture db, tests/conftest.py:7)",
            "  tests/test_imported_pytestmark.py::test_module_mark  (fixture db, tests/conftest.py:7)",
            "  tests/test_module_named.py::test_in_module  (fixture db, tests/conftest.py:7)",
            "  tests/test_more.py::TestOuter::TestInner::test_inner  (fixture db, tests/conftest.py:7)",
            "  tests/test_named.py::TestNamed::test_m  (fixture db, tests/conftest.py:7)",
            "  tests/test_named.py::test_named  (fixture db, tests/conftest.py:7)",
            "  tests/test_off.py::TestOn::test_x  (inherited from TestOff)  (fixture db, tests/conftest.py:7)",
            "  tests/test_renamed_mark.py::TestRenamed::test_renamed  (fixture db, tests/conftest.py:7)",
            "  tests/test_unit.py::TestU::test_u  (fixture db, tests/conftest.py:7)",
        ]
    );
    let (code, v, _) = inspect(&p, &["sel.core.changed", "--tests"]);
    assert_eq!(code, 0);
    assert_eq!(
        (&v["schema"], &v["collection_known"]),
        (&json!("tests-preview-1"), &json!(true))
    );
    let entry = |id: &str| {
        let tests = v["tests"].as_array().unwrap();
        tests.iter().find(|t| t["node_id"] == id).unwrap().clone()
    };
    assert_eq!(
        entry("tests/test_star.py::TestShared::test_one"),
        json!({
            "node_id": "tests/test_star.py::TestShared::test_one",
            "function": "tests.support.TestShared.test_one",
            "path": "tests/support.py",
            "line": 5,
            "bound": "star-import",
            "bound_from": "tests.support",
        })
    );
    assert_eq!(
        entry("tests/test_inherit2.py::TestPostgres::test_read"),
        json!({
            "node_id": "tests/test_inherit2.py::TestPostgres::test_read",
            "function": "tests.test_inherit2.DatabaseTests.test_read",
            "path": "tests/test_inherit2.py",
            "line": 7,
            "bound": "defined",
            "inherited_from": "tests.test_inherit2.DatabaseTests",
            "fixture": {
                "name": "conn",
                "function": "tests.test_inherit2.TestPostgres.conn",
                "path": "tests/test_inherit2.py",
                "line": 13,
            },
        })
    );
    assert_eq!(
        strings(&v["open"]),
        [
            "tests/test_dynamic.py::TestAsync::test_async",
            "tests/test_dynamic.py::test_dynamic",
        ]
    );
    // `--callers` follows the same edges: the fixture a `conftest.py` imports requests the
    // `base` above it, and the fixture of the class inheriting the test serves it.
    let callers_text = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol]);
        assert_eq!(code, 0, "{err}");
        let lines = out.lines().skip_while(|l| !l.starts_with("callers"));
        lines
            .take_while(|l| !l.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        callers_text("tests.conftest.base"),
        [
            "callers  1",
            "  fixtures.base  helpers/fixtures.py:5  (fixture base)"
        ]
    );
    assert_eq!(
        callers_text("tests.test_inherit2.TestPostgres.conn"),
        [
            "callers  1",
            "  DatabaseTests.test_read  tests/test_inherit2.py:7  (fixture conn)"
        ]
    );
    // With imported tests turned off, pytest collects only the classes and functions the file
    // defines: the three imported ones go.
    let settings =
        "[project]\nname = \"t\"\n\n[tool.pytest.ini_options]\ncollect_imported_tests = false\n";
    p.write("pyproject.toml", settings);
    let defined = (changed.iter().enumerate())
        .filter(|(i, _)| ![5, 11, 22].contains(i))
        .map(|(_, line)| line.replace("tests  24", "tests  21"))
        .collect::<Vec<_>>();
    assert_eq!(tests("sel.core.changed"), defined);
    // Settings that change which functions pytest collects leave the tests unknown.
    let settings =
        "[project]\nname = \"t\"\n\n[tool.pytest.ini_options]\npython_functions = [\"check_*\"]\n";
    p.write("pyproject.toml", settings);
    assert_eq!(
        tests("sel.core.changed"),
        [
            "tests  unknown: the project's pytest settings change what pytest collects or load plugins"
        ]
    );
}

/// A conftest that loads a plugin overriding a builtin fixture, a star import of a module with
/// `__all__` and one of a module importing `os`, and a test file with a class `__test__` heki
/// cannot read, a class `pytestmark` of a mark bound to a name, and a class overriding `db` with
/// a fixture whose name starts with `test`.
const EDGE_SUITE: [(&str, &str); 7] = [
    ("sel.py", "def changed():\n    return 1\n"),
    (
        "tests/conftest.py",
        r#"import pytest

from sel import changed

pytest_plugins = ["tests.plugin"]


@pytest.fixture
def db():
    return changed()
"#,
    ),
    (
        "tests/plugin.py",
        r#"import pytest


@pytest.fixture
def tmp_path(tmp_path):
    return tmp_path
"#,
    ),
    (
        "tests/exported.py",
        r#"from sel import changed

__all__ = ["TestExported"]


class TestExported:
    def test_exported(self):
        assert changed()


class TestHidden:
    def test_hidden(self):
        assert changed()
"#,
    ),
    (
        "tests/support.py",
        r#"import os

import pytest

from sel import changed


@pytest.fixture
def ready():
    return changed()
"#,
    ),
    ("tests/__init__.py", ""),
    (
        "tests/test_edges.py",
        r#"import sys
from pathlib import Path

import pytest

from sel import changed
from tests.exported import *
from tests.support import *

HERE = Path(__file__).resolve()
requires_db = pytest.mark.usefixtures("db")


class TestPlatform:
    __test__ = sys.platform != "win32"

    def test_platform(self):
        assert changed()


class TestMarked:
    pytestmark = requires_db

    def test_marked(self):
        pass


class TestOverride:
    @pytest.fixture
    def db(self, db):
        return db

    @pytest.fixture
    def test_client(self, db):
        return db

    def test_override(self, test_client, tmp_path):
        assert test_client
"#,
    ),
];

#[test]
fn tests_follow_overrides_star_imports_and_unread_flags() {
    let p = Project::new("inspect_tests_edges");
    for (path, text) in EDGE_SUITE {
        p.write(path, text);
    }
    // As `pytest --collect-only` collects them: `__all__` leaves `TestHidden` out, the fixture
    // `test_client` is no test, and pytest's default holds for a `__test__` heki cannot read.
    let (code, out, err) = p.heki(&["inspect", "sel.changed", "--tests"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        [
            "tests  4  (reaching sel.changed)",
            "  tests/test_edges.py::TestExported::test_exported  (star import of tests.exported)",
            "  tests/test_edges.py::TestMarked::test_marked  (fixture db, tests/conftest.py:9)",
            "  tests/test_edges.py::TestOverride::test_override  (fixture db, tests/conftest.py:9)",
            "  tests/test_edges.py::TestPlatform::test_platform",
        ]
    );
    // The class's `db` gets the conftest's, and the plugin's `tmp_path` pytest's own (as
    // `pytest --setup-show` shows): the callers of each.
    let callers = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol]);
        assert_eq!(code, 0, "{err}");
        let lines = out.lines().skip_while(|l| !l.starts_with("callers"));
        lines
            .take_while(|l| !l.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        callers("tests.conftest.db"),
        [
            "callers  2",
            "  TestMarked.test_marked  tests/test_edges.py:24  (usefixtures db)",
            "  TestOverride.db  tests/test_edges.py:30  (fixture db)",
        ]
    );
    assert_eq!(
        callers("tests.plugin.tmp_path"),
        [
            "callers  1",
            "  TestOverride.test_override  tests/test_edges.py:37  (fixture tmp_path)",
        ]
    );
    // An unknown function is an error object, and on standard input one entry of the array.
    let (code, v, _) = inspect(&p, &["sel.missing", "--tests"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown")));
    let (code, v) = inspect_each_json(&p, "sel.changed\nsel.missing\n", &["--tests"]);
    assert_eq!(code, 2);
    assert_eq!(
        (
            v[0]["tests"].as_array().map(Vec::len),
            &v[1]["error"]["kind"]
        ),
        (Some(4), &json!("unknown"))
    );
}

const CONTRACTS: &str = r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "store"
targets = ["Model.name"]
allowed-writers = ["m.Store.*", { methods = "copy_deep" }, "m.Model.reset"]
forbidden-writers = ["m.render*"]

[[tool.heki.read-owners]]
name = "secrets"
targets = ["Model.secret"]
allowed-readers = ["m.Store.read"]
forbidden-readers = ["m.render"]

[[tool.heki.call-owners]]
name = "saves"
targets = ["Model.save"]
allowed-callers = ["m.Store.*"]
forbidden-callers = ["m.render"]

[[tool.heki.effect-boundaries]]
name = "pure-render"
scopes = ["m.render"]
forbid = ["blocking"]
allow-calls = ["m.Store.read"]

[[tool.heki.readonly-returns]]
name = "shared"
producers = ["m.Store.read"]

[[tool.heki.invalidation]]
name = "names"
targets = ["Model.name"]
invalidators = ["m.Store.refresh"]
allowed-writers = ["m.Model.reset"]

[[tool.heki.ecosystem]]
symbol = "m.Store.refresh"
effects = []
"#;

const CONTRACTS_CODE: &str = r#"class Model:
    def __init__(self):
        self.name = ""
        self.secret = ""

    def save(self):
        return None

    def reset(self):
        self.name = ""

    def copy_deep(self):
        return Model()


class Store:
    def read(self, m: Model):
        return m.secret

    def refresh(self):
        return None


def render(m: Model):
    return m.name
"#;

/// The roles of a report, as `(kind, name, roles)`.
fn roles(r: &Value) -> Vec<(String, String, Vec<String>)> {
    r["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["kind"].as_str().unwrap().to_owned(),
                c["name"].as_str().unwrap().to_owned(),
                strings(&c["roles"]),
            )
        })
        .collect()
}

#[test]
fn contracts_name_the_roles_a_function_has() {
    let p = Project::new("inspect_contracts");
    p.write("pyproject.toml", CONTRACTS)
        .write("m.py", CONTRACTS_CODE);
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    let entry = |kind: &str, name: &str, r: &[&str]| (kind.to_owned(), name.to_owned(), s(r));
    assert_eq!(
        roles(&report(&p, "Store.read")),
        [
            entry("write-owners", "store", &["allowed-writer"]),
            entry("read-owners", "secrets", &["allowed-reader"]),
            entry("call-owners", "saves", &["allowed-caller"]),
            entry("effect-boundaries", "pure-render", &["allowed-callee"]),
            entry("readonly-returns", "shared", &["read-only-producer"]),
        ]
    );
    assert_eq!(
        roles(&report(&p, "render")),
        [
            entry("write-owners", "store", &["forbidden-writer"]),
            entry("read-owners", "secrets", &["forbidden-reader"]),
            entry("call-owners", "saves", &["forbidden-caller"]),
            entry("effect-boundaries", "pure-render", &["boundary-scope"]),
        ]
    );
    assert_eq!(
        roles(&report(&p, "Model.reset")),
        [
            entry("write-owners", "store", &["allowed-writer"]),
            entry("invalidation", "names", &["allowed-writer"]),
        ]
    );
    assert_eq!(
        roles(&report(&p, "Model.copy_deep")),
        [entry("write-owners", "store", &["allowed-writer"])]
    );
    assert_eq!(
        roles(&report(&p, "Model.save")),
        [entry("call-owners", "saves", &["call-target"])]
    );
    let refresh = roles(&report(&p, "Store.refresh"));
    assert!(
        refresh.contains(&entry("invalidation", "names", &["invalidator"])),
        "{refresh:?}"
    );
    assert!(
        refresh.contains(&entry("ecosystem", "m.Store.refresh", &["catalog-entry"])),
        "{refresh:?}"
    );
    assert!(
        report(&p, "Model.__init__")["contracts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // The contracts compiled once name the roles of each function reported on in one run.
    let symbols = [
        "Store.read",
        "render",
        "Model.reset",
        "Model.save",
        "Store.refresh",
    ];
    let (code, entries) = inspect_each_json(&p, &symbols.join("\n"), &[]);
    assert_eq!(code, 0);
    for (e, symbol) in entries.iter().zip(symbols) {
        assert_eq!(e["contracts"], report(&p, symbol)["contracts"], "{symbol}");
    }
    // A function the boundary's `exclude` names is no scope of it.
    let excluded = CONTRACTS.replace(
        "scopes = [\"m.render\"]\n",
        "scopes = [\"m.render\"]\nexclude = [\"m.render\"]\n",
    );
    p.write("pyproject.toml", &excluded);
    assert_eq!(
        roles(&report(&p, "render")),
        [
            entry("write-owners", "store", &["forbidden-writer"]),
            entry("read-owners", "secrets", &["forbidden-reader"]),
            entry("call-owners", "saves", &["forbidden-caller"]),
        ]
    );
}

/// A `MUT202` report is of a `readonly-returns` contract, so `inspect` lists it as `reported`.
#[test]
fn a_readonly_returns_report_lists_its_contract() {
    let p = Project::new("inspect_readonly_reported");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"shared\"\nproducers = [\"m.get\"]\n",
    )
    .write(
        "m.py",
        "_CACHE = []\n\n\ndef get():\n    return _CACHE\n\n\ndef bad():\n    v = get()\n    v.append(1)\n    return v\n",
    );
    let r = report_with(&p, &["m.bad", "--select", "MUT202"]);
    assert_eq!(r["reports"][0]["rule_code"], "MUT202", "{r:#}");
    assert_eq!(
        r["contracts"],
        serde_json::json!([{"kind": "readonly-returns", "name": "shared", "roles": ["reported"]}])
    );
}

/// A contract that names nothing of a function is listed when a report shown with it is of
/// that contract: a write outside the owners, and an import a boundary forbids, are reported
/// where they happen. A function with no such report lists none.
#[test]
fn contracts_name_the_contracts_of_the_reports_shown() {
    let p = Project::new("inspect_reported_contracts");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"through-ledger\"\ntargets = [\"pkg.model.Holder.items\"]\nallowed-writers = [\"pkg.model.Holder.__init__\"]\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"pkg.model\"]\nforbid-imports = [\"json\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Holder:\n    def __init__(self):\n        self.items = []\n\n\ndef bad(h: Holder):\n    h.items.append(1)\n\n\ndef dump(x):\n    import json\n\n    return json.dumps(x)\n\n\ndef fine(x):\n    return x\n",
    );
    let r = report(&p, "pkg.model.bad");
    assert_eq!(r["reports"][0]["rule_code"], "MUT201", "{r:#}");
    assert_eq!(
        r["contracts"],
        serde_json::json!([{"kind": "write-owners", "name": "through-ledger", "roles": ["reported"]}])
    );
    let r = report(&p, "pkg.model.dump");
    assert_eq!(r["reports"][0]["rule_code"], "IMP201", "{r:#}");
    assert_eq!(
        r["contracts"],
        serde_json::json!([{"kind": "import-boundaries", "name": "no-json", "roles": ["reported"]}])
    );
    let r = report(&p, "pkg.model.fine");
    assert_eq!(r["contracts"], serde_json::json!([]), "{r:#}");
    let (_, out, _) = p.heki(&["inspect", "pkg.model.bad"]);
    assert!(
        out.contains("\ncontracts  that name it, or that a report above is of (`reported`)\n  write-owners through-ledger: reported\n"),
        "{out}"
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.model.fine"]);
    assert!(
        flat(&out).contains("\ncontracts none name it, and no report above is of one\n"),
        "{out}"
    );
}

#[test]
fn the_text_form_has_one_line_per_fact() {
    let p = users_project("inspect_text");
    let (code, out, err) = p.heki(&["inspect", "--heuristic", "Loader.load", "--callers"]);
    assert_eq!(code, 0, "{err}");
    let expected = "\
Loader.load  (pkg.users)
  pkg/users.py:11-15  method
  impure: global-state, sleep, net, mutates-params
    sleep           pkg/users.py:15 users.fetch -> pkg/users.py:34 time.sleep
    net             pkg/users.py:15 users.fetch -> pkg/users.py:35 requests.get
    mutates-params  pkg/users.py:14 Loader._remember
  assumes: standard-library functions without an entry in the ecosystem catalog have no effects, but in modules that do I/O; a change of a library's own state, of an object a library call returns, or made through a new object that keeps an older one, is not seen; an attribute of an object of unknown class, or one named at run time, runs no code; a value heki knows nothing of, handed over where a library takes text or a function (`re.sub`), is text; a special method that an operator, a conversion, a hash or an ordering runs, or a builtin but `bytes`, `dir` and `divmod` on its arguments, is not seen

effects
  net (blocking) (called), 2 calls down, whenever it runs
    pkg/users.py:15     users.fetch
    pkg/users.py:35     requests.get
  sleep (called), 2 calls down, whenever it runs
    pkg/users.py:15     users.fetch
    pkg/users.py:34     time.sleep
  unpooled_client_alloc (called), 2 calls down, whenever it runs
    pkg/users.py:15     users.fetch
    pkg/users.py:35     requests.get

changes
  self.items     pkg/users.py:14 Loader._remember -> pkg/users.py:18
  global CACHE   directly: pkg/users.py:13
  other objects  not computed (an ownership contract, MUT108, MUT112, or MUT120 propagates them)

retains  stores url; what it keeps is not computed (needs an ownership contract)

slots
  items items: values heki gives no class

returns  value: state that outlives the call

callees  2
  Loader._remember  pkg/users.py:14
  fetch             pkg/users.py:15

callers  1
  handler  pkg/users.py:39

reports
  pkg/users.py:39  EFF101  `pkg.users.Loader.load` always runs the waiting call `requests.get` on the event loop (2 calls down, on every path)
  pkg/users.py:39  EFF101  `pkg.users.Loader.load` always runs the waiting call `time.sleep` on the event loop (2 calls down, on every path)

contracts  none name it, and no report above is of one
";
    assert_eq!(out, expected);
}

#[test]
fn names_within_a_file_and_names_that_are_no_pattern() {
    let p = users_project("inspect_names");
    let r = report(&p, "pkg/users.py::load");
    assert_eq!(
        (&r["resolved_from"], &r["function"]["fqn"]),
        (&Value::from("name"), &Value::from("pkg.users.Loader.load"))
    );
    let (code, v, _) = inspect(&p, &["pkg/users.py::Loader"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("class")));
    // An unclosed `[` is no glob: nothing matches it.
    let (code, v, _) = inspect(&p, &["pkg.[load"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown")));
}

/// `heki inspect --heuristic - <args>` with `symbols` on standard input: exit code, stdout,
/// stderr.
fn inspect_each(p: &Project, symbols: &str, args: &[&str]) -> (i32, String, String) {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = common::heki_command()
        .args(["inspect", "--heuristic", "-"])
        .args(args)
        .current_dir(&p.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(symbols.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// [`inspect_each`] with `--output-format json`: exit code and the array.
fn inspect_each_json(p: &Project, symbols: &str, args: &[&str]) -> (i32, Vec<Value>) {
    let mut all = args.to_vec();
    all.extend(["--output-format", "json"]);
    let (code, out, err) = inspect_each(p, symbols, &all);
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"));
    (code, v.as_array().unwrap().clone())
}

fn fqns(entries: &[Value]) -> Vec<&str> {
    entries
        .iter()
        .map(|e| e["function"]["fqn"].as_str().unwrap_or("-"))
        .collect()
}

#[test]
fn symbols_on_standard_input_are_reported_from_one_analysis_in_their_order() {
    let p = users_project("inspect_each");
    let symbols = "pkg.users.fetch\nLoader.load\n\n  pkg/users.py:35  \n*.fet?h\nhandler\n";
    let (code, entries) = inspect_each_json(&p, symbols, &[]);
    assert_eq!(code, 0);
    let queries: Vec<&str> = entries
        .iter()
        .map(|e| e["query"].as_str().unwrap())
        .collect();
    assert_eq!(
        queries,
        [
            "pkg.users.fetch",
            "Loader.load",
            "pkg/users.py:35",
            "*.fet?h",
            "handler"
        ]
    );
    assert_eq!(
        fqns(&entries),
        [
            "pkg.users.fetch",
            "pkg.users.Loader.load",
            "pkg.users.fetch",
            "pkg.users.fetch",
            "pkg.users.handler"
        ]
    );
    // Each is the object the symbol alone prints, its reports from `heki check` included.
    assert!(!entries[4]["reports"].as_array().unwrap().is_empty());
    for e in &entries {
        assert_eq!(
            *e,
            report(&p, e["query"].as_str().unwrap()),
            "{}",
            e["query"]
        );
    }
    // With the callers and their reports, and a baseline.
    let (code, _, err) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let args = ["--callers", "--depth", "2", "--baseline", "b.toml"];
    let (code, entries) = inspect_each_json(&p, "fetch\nLoader._remember\n", &args);
    assert_eq!(code, 0);
    assert_eq!(entries[0]["reports"][0]["where"], "through");
    assert_eq!(entries[0]["reports"][0]["baseline"], "allowed");
    for e in &entries {
        let query = e["query"].as_str().unwrap();
        let mut single = vec![query];
        single.extend(args);
        assert_eq!(*e, report_with(&p, &single), "{query}");
    }
    // Nothing on standard input: nothing to report.
    let (code, entries) = inspect_each_json(&p, "\n \n", &[]);
    assert_eq!((code, entries.len()), (0, 0));
}

#[test]
fn a_glob_on_standard_input_names_each_function_it_matches() {
    let p = users_project("inspect_each_glob");
    let (code, entries) = inspect_each_json(&p, "pkg.users.Loader.*\npkg/users.py::*.make\n", &[]);
    assert_eq!(code, 0);
    assert_eq!(
        fqns(&entries),
        [
            "pkg.users.Loader.__init__",
            "pkg.users.Loader._remember",
            "pkg.users.Loader.load",
            "pkg.users.Loader.make",
            "pkg.users.Loader.parse",
            "pkg.users.Loader.size",
            "pkg.users.Loader.make"
        ]
    );
    let from: Vec<&str> = entries
        .iter()
        .map(|e| e["resolved_from"].as_str().unwrap())
        .collect();
    assert_eq!(
        from,
        ["glob", "glob", "glob", "glob", "glob", "glob", "name"]
    );
    assert!(
        entries[..6]
            .iter()
            .all(|e| e["query"] == "pkg.users.Loader.*")
    );
    // As the symbol on the command line, a glob names one function: several are ambiguous.
    let (code, v, _) = inspect(&p, &["pkg.users.Loader.*"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("ambiguous")));
    // A name that matches several functions without a glob stays ambiguous.
    let (code, entries) = inspect_each_json(&p, "load\n", &[]);
    assert_eq!(
        (code, entries[0]["error"]["kind"].as_str()),
        (2, Some("ambiguous"))
    );
}

#[test]
fn symbols_on_standard_input_that_name_no_function_are_their_error_objects() {
    let p = users_project("inspect_each_errors");
    let symbols = [
        "pkg.users.fetch",
        "nothing.here",
        "pkg.nothing.*",
        "load",
        "pkg.users.Loader",
        "pkg.users",
        "pkg/users.py",
        "elsewhere.py:3",
        "handler",
    ];
    let (code, entries) = inspect_each_json(&p, &symbols.join("\n"), &[]);
    assert_eq!(code, 2);
    let kinds: Vec<&str> = entries
        .iter()
        .map(|e| e["error"]["kind"].as_str().unwrap_or("report"))
        .collect();
    assert_eq!(
        kinds,
        [
            "report",
            "unknown",
            "unknown",
            "ambiguous",
            "class",
            "module",
            "invalid",
            "outside_project",
            "report"
        ]
    );
    // Each is the object the symbol alone prints.
    for (e, symbol) in entries.iter().zip(symbols) {
        assert_eq!(*e, inspect(&p, &[symbol]).1, "{symbol}");
    }
    // In text form the reports go to stdout, a blank line between two, and the errors to stderr.
    let (code, out, err) = inspect_each(&p, &symbols.join("\n"), &[]);
    assert_eq!(code, 2);
    let text = |symbol| p.heki(&["inspect", "--heuristic", symbol]).1;
    assert_eq!(
        out,
        format!("{}\n{}", text("pkg.users.fetch"), text("handler"))
    );
    assert!(
        err.contains("no function of the project is named `nothing.here`"),
        "{err}"
    );
    assert!(err.contains("ambiguous symbol `load`"), "{err}");
    assert!(
        err.contains("pkg.users.Loader.load  pkg/users.py:11"),
        "{err}"
    );
    // Symbols that cannot name a function leave the project unanalyzed.
    p.write("pkg/broken.py", "def f(:\n");
    let (code, out, err) = inspect_each(&p, "pkg/users.py\n", &["--output-format", "json"]);
    assert_eq!(code, 2);
    assert!(out.contains("\"kind\": \"invalid\""), "{out}");
    assert!(!err.contains("pkg/broken.py"), "{err}");
    let (code, entries) = inspect_each_json(&p, "fetch\n", &[]);
    assert_eq!((code, entries[0]["complete"].as_bool()), (0, Some(false)));
}

const MORE: &str = r#"import copy
import requests


class A:
    pass


def nothing_unless(x):
    if x is None:
        requests.get("u")


def only_for(x):
    if isinstance(x, A):
        requests.get("u")


def entry(d: dict[str, list[int]]):
    d["k"].append(1)


class Bag:
    def __init__(self):
        self.items = []

    def note(self, x):
        append_to(self.items, x)

    def poke(self):
        touch(self)


def append_to(xs, x):
    xs.append(x)


def touch(o):
    o.items.append(1)


def dup(x):
    return copy.copy(x)


G = 0


def outer(target):
    out = target

    def inner():
        global G
        G = 1
        out.append(1)

    inner()


def chain1(x):
    return chaiclassless(x)


def chaiclassless(x):
    return chain3(x)


def chain3(x):
    return chain4(x)


def chain4(x):
    return chain5(x)


def chain5(x):
    return requests.get(x)


def deep1():
    deep2()


def deep2():
    deep3()


def deep3():
    deep4()


def deep4():
    deep5()


def deep5():
    global G
    G = 2


class Flags:
    def __init__(self):
        self.live = True
        self.data = {}

    def run(self, dry):
        if self.live and not dry:
            requests.get("u")

    def mark(self):
        self.data["k"] = 1


def rename(o):
    o.name = 1


def only_with(x):
    if hasattr(x, "url"):
        requests.get(x.url)


def nap(seconds):
    import time

    time.sleep(seconds)


def only_fast(mode):
    if mode == "fast":
        requests.get("u")


def only_some(n):
    if n not in (1.5, 0, True):
        return
    requests.get("u")


def dup_class():
    return copy.copy(A)


def deep_dup(x):
    return copy.deepcopy(x)
"#;

#[test]
fn more_facts_guards_slots_hand_offs_and_copies() {
    let p = Project::new("inspect_more");
    p.write("m.py", MORE).write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"bags\"\ntargets = [\"Bag.items\"]\nallowed-writers = [\"m.Bag.*\"]\n",
    );
    let guard = |f: &str| effect(&report(&p, f), "blocking_net")["guards"][0].clone();
    assert_eq!(guard("nothing_unless")["test"], "is_none");
    let isinstance = guard("only_for");
    assert_eq!(isinstance["test"], "isinstance");
    assert_eq!(isinstance["classes"], serde_json::json!(["m.A"]));
    let has = guard("only_with");
    assert_eq!(
        (&has["test"], &has["has"]),
        (&Value::from("hasattr"), &Value::from("url"))
    );
    // A comparison with literals: the literals, sorted by kind.
    let equals = |f: &str| {
        let g = guard(f);
        (g["test"].clone(), g["values"].clone(), g["holds"].clone())
    };
    assert_eq!(
        equals("only_fast"),
        ("equals".into(), serde_json::json!(["fast"]), true.into())
    );
    assert_eq!(
        equals("only_some"),
        (
            "equals".into(),
            serde_json::json!([true, 0, 1.5]),
            true.into()
        )
    );
    // `time.sleep(seconds)` waits unless the catalog's zero-sleep case holds.
    assert_eq!(
        effect(&report(&p, "nap"), "sleep")["guards"][0]["test"],
        "catalog"
    );
    let entry = report(&p, "entry");
    assert_eq!(
        entry["changes"]["params"][0]["slots"],
        serde_json::json!(["[\"k\"]"])
    );
    let note = report(&p, "Bag.note");
    let items = &note["changes"]["self_attrs"][0];
    assert_eq!(hops(&items["chain"]), [(28, "m.append_to".to_owned())]);
    assert_eq!(items["at"]["line"], 35);
    // `self` handed to a function: a change of the method's parameter `self`.
    let poke = report(&p, "Bag.poke");
    let own = &poke["changes"]["params"][0];
    assert_eq!(
        (&own["param"], &own["what"]),
        (&Value::from("self"), &serde_json::json!(["items"]))
    );
    assert_eq!(hops(&own["chain"]), [(31, "m.touch".to_owned())]);
    assert_eq!(own["at"]["line"], 39);
    assert_eq!(report(&p, "dup")["returns"]["new_object"], "copy");
    // A class is its own copy. Without a class for the input, a deep copy
    // cannot promise fresh containers.
    assert_eq!(report(&p, "dup_class")["returns"]["new_object"], "no");
    assert_eq!(report(&p, "deep_dup")["returns"]["new_object"], "no");
    // The global the nested function changes reaches its owner; the cell it changes, bound to
    // the owner's parameter, too.
    let outer = report(&p, "outer");
    let globals: Vec<(String, Value)> = outer["changes"]["globals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| (g["name"].as_str().unwrap().to_owned(), g["cell_of"].clone()))
        .collect();
    assert_eq!(
        globals,
        [
            ("G".to_owned(), Value::Null),
            ("out".to_owned(), Value::from("m.outer"))
        ]
    );
    let long = report(&p, "chain1");
    assert_eq!(
        effect(&long, "blocking_net")["chain"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    // A related location in the function that is not a call of it: the chain of a report two
    // callers up passes through it.
    let ro = Project::new("inspect_through_depth");
    ro.write("m.py", READONLY);
    let relay = report_with(&ro, &["relay", "--callers"]);
    assert_eq!(relay["reports"].as_array().unwrap().len(), 1);
    assert_eq!(relay["reports"][0]["where"], "through");
}

#[test]
fn a_read_only_producer_wrapper_shares_its_result() {
    let p = Project::new("inspect_shared");
    p.write("pyproject.toml", CONTRACTS)
        .write("m.py", CONTRACTS_CODE)
        .write("wrap.py", "from m import Model, Store\n\n\ndef secret_of(m: Model):\n    return Store().read(m)\n");
    let r = report(&p, "wrap.secret_of");
    assert_eq!(r["returns"]["shared_with"]["producer"], "m.Store.read");
}

/// A subclass's method on one parameter (`Rack.put` on `tray`) reaching the method another
/// subclass gives a call on a second parameter (`Gate.preview` on `card`) runs only when both
/// arguments are instances of them: the way names both.
const NEEDS: &str = r#"import time


class Card:
    def preview(self):
        return None


class Gate(Card):
    def preview(self):
        time.sleep(1)


class Tray:
    def put(self, card: Card):
        return None


class Rack(Tray):
    def put(self, card: Card):
        return card.preview()


def forward(tray: Tray, card: Card):
    return tray.put(card)
"#;

#[test]
fn a_way_through_two_subclasses_names_both() {
    let p = Project::new("inspect_needs");
    p.write("m.py", NEEDS);
    let forward = report(&p, "forward");
    let way = &effect(&forward, "sleep")["via_subclasses"][0];
    assert_eq!(way["param"], "tray");
    assert_eq!(way["class"], "m.Rack");
    assert_eq!(
        way["also"],
        serde_json::json!([{"param": "card", "class": "m.Gate"}])
    );
    let (code, out, err) = p.heki(&["inspect", "--heuristic", "m.forward"]);
    assert_eq!(code, 0, "{err}");
    let line = "through subclass m.Rack of `tray` and subclass m.Gate of `card`:";
    assert!(out.contains(line), "`{line}` not in:\n{out}");
}

/// A subclass's method on an attribute of a parameter (`Slow.load` on `loader` of `env`) names
/// the attribute with the parameter.
const FIELD_NEEDS: &str = r#"import time


class Loader:
    def load(self):
        return None


class Slow(Loader):
    def load(self):
        time.sleep(1)


class Env:
    def __init__(self, loader: Loader):
        self.loader = loader

    def get(self):
        return self.loader.load()


def forward(env: Env):
    return env.get()
"#;

#[test]
fn a_way_through_a_subclass_held_by_a_parameter_names_the_attribute() {
    let p = Project::new("inspect_field_needs");
    p.write("m.py", FIELD_NEEDS);
    let forward = report(&p, "forward");
    let way = &effect(&forward, "sleep")["via_subclasses"][0];
    assert_eq!(way["param"], "env.loader");
    assert_eq!(way["class"], "m.Slow");
}

#[test]
fn the_text_form_shows_every_kind_of_fact() {
    let p = Project::new("inspect_text_kinds");
    p.write("m.py", MORE)
        .write("facts.py", FACTS)
        .write("callers.py", CALLERS);
    let text = |symbol: &str, extra: &[&str]| {
        let mut args = vec!["inspect", "--heuristic", symbol];
        args.extend_from_slice(extra);
        let (code, out, err) = p.heki(&args);
        assert_eq!(code, 0, "{err}");
        out
    };
    let has = |out: &str, line: &str| {
        assert!(flat(out).contains(&flat(line)), "`{line}` not in:\n{out}");
    };
    let maybe = text("facts.maybe", &[]);
    has(&maybe, "net (blocking) (called), directly, only when live");
    has(&text("m.nothing_unless", &[]), "only when x is None");
    has(&text("m.only_for", &[]), "only when isinstance(x, m.A)");
    has(&text("m.only_with", &[]), "only when hasattr(x, \"url\")");
    has(&text("facts.Store.conn", &[]), "once per self");
    let run = text("facts.Mixin.run", &[]);
    has(&run, "through subclass facts.Worker of `self`:");
    has(
        &text("m.deep1", &[]),
        "global G       m.py:81 m.deep2 -> ... -> m.py:93 m.deep5 -> m.py:98",
    );
    let run = text("m.Flags.run", &[]);
    has(&run, "only when self.live");
    has(&run, "only unless dry");
    has(&text("m.Flags.mark", &[]), "self.data[\"k\"]");
    has(&text("m.rename", &[]), "o.name");
    let long = text("m.chain1", &[]);
    has(&long, "... 1 more (--output-format json lists every hop)");
    let entry = text("m.entry", &[]);
    has(&entry, "d[\"k\"]         in place, directly");
    let forget = text("facts.Store.forget", &[]);
    has(&forget, "deletes the cached value");
    let outer = text("m.outer", &[]);
    has(&outer, "out (closure of m.outer)");
    has(&outer, "global G");
    let lazy = text("facts.lazy", &[]);
    has(
        &lazy,
        "iterating it runs: blocking_net, unpooled_client_alloc",
    );
    has(&text("facts.ident", &[]), "returns   value: `x`");
    has(&text("facts.first", &[]), "an element of `xs`");
    has(&text("facts.fresh", &[]), "a new object");
    has(
        &text("callers.top", &[]),
        "callers   none in the checked files",
    );
    let leaf = text("callers.leaf", &["--callers"]);
    has(&leaf, "(in a loop)");
    has(&leaf, "    upper  callers.py:24  (return)");
    has(&text("callers.job", &[]), "(awaited)");
    has(
        &text("callers.Base.step", &[]),
        "(return, 1 of 2 candidates)",
    );
    has(
        &text("callers.run", &[]),
        "callees   2\n  Base.step  callers.py:12  (1 of 2 candidates)\n  Sub.step   callers.py:12  (1 of 2 candidates)\n",
    );
    has(&text("callers.leaf", &[]), "callees   none\n");
    let unknown = text("facts.Mixin.execute", &[]);
    has(&unknown, "  pure");
    let top = text("m.chaiclassless", &[]);
    has(
        &top,
        "impure: net\n    net  m.py:65 m.chain3 -> ... -> m.py:77 requests.get\n",
    );
    let owned = Project::new("inspect_text_owned");
    owned
        .write("pyproject.toml", CONTRACTS)
        .write("m.py", CONTRACTS_CODE)
        .write("other.py", "import m\n\n\ndef keeps(x, sink: list):\n    sink.append(x)\n\n\ndef nothing(x):\n    return 1\n")
        .write("wrap.py", "from m import Model, Store\n\n\ndef secret_of(m: Model):\n    return Store().read(m)\n");
    let (_, out, _) = owned.heki(&["inspect", "--heuristic", "m.Store.read"]);
    has(
        &out,
        "contracts that name it, or that a report above is of (`reported`)\n  write-owners store: allowed-writer",
    );
    let (_, out, _) = owned.heki(&["inspect", "--heuristic", "wrap.secret_of"]);
    has(&out, "  shared with read-only producer m.Store.read");
    let (_, out, _) = owned.heki(&["inspect", "--heuristic", "other.keeps"]);
    has(&out, "retains   stores x; keeps x, sink");
    let (_, out, _) = owned.heki(&["inspect", "--heuristic", "other.nothing"]);
    has(&out, "retains   stores no parameter; keeps none");
    let (_, out, _) = owned.heki(&[
        "inspect",
        "--heuristic",
        "m.Model.reset",
        "--extend-select",
        "MUT112",
    ]);
    has(&out, "m.Model.name");
    // The report names a file that does not parse, and the run exits as without it.
    owned.write("broken.py", "def f(:\n");
    let (code, out, _) = owned.heki(&["inspect", "--heuristic", "other.nothing"]);
    assert_eq!(code, 0);
    has(&out, "error: broken.py:1:7: syntax error: ");
    let users = users_project("inspect_text_unknown");
    users.write("pkg/calls.py", "from pkg.users import fetch\n\n\ndef far(u):\n    return fetch(u)\n\n\ndef vague(x):\n    return x.thing()\n");
    let (_, out, _) = users.heki(&["inspect", "--heuristic", "pkg.calls.vague"]);
    has(
        &out,
        "  unknown: unresolved-calls\n  cannot follow\n    vague  itself\n",
    );
    let (_, out, _) = users.heki(&["inspect", "--heuristic", "fetch", "--callers"]);
    has(&out, "  calls.far  pkg/calls.py:5  (return)");
}

#[test]
fn a_nested_function_names_the_enclosing_parameters_it_keeps() {
    let p = Project::new("inspect_captured_params");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"owned\"\ntargets = [\"Model.name\"]\nallowed-writers = [\"nobody\"]\n",
    );
    p.write(
        "m.py",
        "REGISTRY = []\n\n\ndef outer(items, other):\n    def inner():\n        REGISTRY.append(other)\n\n    return inner\n\n\ndef outer_with_parameter(items, other):\n    def inner(extra):\n        REGISTRY.append(other)\n\n    inner(1)\n\n\ndef outer_with_varargs(items, other):\n    def inner(*args, **kwargs):\n        REGISTRY.append(other)\n\n    inner()\n\n\ndef outer_with_lambdas(xs, other):\n    wide = lambda a, b: a\n    narrow = lambda: REGISTRY.append(other)\n    return wide, narrow\n",
    );
    for symbol in [
        "outer.<locals>.inner",
        "outer_with_parameter.<locals>.inner",
        "outer_with_parameter",
        "outer_with_varargs.<locals>.inner",
        "outer_with_varargs",
        "outer_with_lambdas.<locals>.<lambda>",
    ] {
        assert_eq!(
            report(&p, symbol)["retains"]["kept"],
            serde_json::json!(["other"]),
            "{symbol}"
        );
    }
}

#[test]
fn class_attribute_writes_name_how_they_write() {
    let p = Project::new("inspect_write_kinds");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"owned\"\ntargets = [\"Model.name\", \"Model.items\"]\nallowed-writers = [\"nobody\"]\n",
    );
    p.write(
        "m.py",
        "class Model:\n    def __init__(self):\n        self.name = \"\"\n        self.items = [[]]\n\n\ndef delete(m: Model):\n    del m.name\n\n\ndef set_by_name(m: Model):\n    setattr(m, \"name\", \"x\")\n\n\ndef set_in_dict(m: Model):\n    m.__dict__[\"name\"] = \"x\"\n\n\ndef append(m: Model):\n    m.items.append(1)\n\n\ndef append_to_alias(m: Model):\n    xs = m.items\n    xs.append(1)\n\n\ndef append_to_item(m: Model):\n    m.items[0].append(1)\n\n\ndef helper(x):\n    x.items.append(1)\n\n\ndef through_helper(m: Model):\n    helper(m)\n\n\ndef entry_helper(xs):\n    xs[0].append(1)\n\n\ndef through_entry_helper(m: Model):\n    entry_helper(m.items)\n",
    );
    for (symbol, kind) in [
        ("delete", "attr_delete"),
        ("set_by_name", "set_attr"),
        ("set_in_dict", "dict_direct"),
        ("append", "container_mut"),
        ("append_to_alias", "alias_container_mut"),
        ("append_to_item", "item_mut"),
        ("through_helper", "indirect_helper"),
        ("through_entry_helper", "indirect_item_mut"),
    ] {
        let r = report_with(&p, &[symbol, "--extend-select", "MUT112"]);
        let kinds: Vec<&Value> = r["changes"]["class_attrs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| &w["kind"])
            .collect();
        assert_eq!(kinds, [kind], "{symbol}");
    }
}

// =========================================================== parameters a function only reads

/// Premises 1 to 3 of a parameter annotated with a mutable container: the function, and every
/// function it hands the object to, neither changes it nor keeps it, and every call it is handed
/// to resolves to such a function or to a library call Layer 1 lists as reading it.
const ONLY_READ: &str = r#"from typing import Protocol

STORE = []


class Box:
    def __init__(self, items: list[int]) -> None:
        self.items = items

    def total(self, xs: list[int]) -> int:
        return self.size(xs)

    def size(self, xs):
        return len(xs)


class Reader(Protocol):
    def read(self, xs: list[int]) -> int: ...


def appends(xs: list[int]) -> None:
    xs.append(1)


def appends_to_alias(xs: list[int]) -> None:
    ys = xs
    ys.append(1)


def appends_before_aliasing(xs: list[int]) -> int:
    xs.append(1)
    ys = xs
    return len(ys)


def appends_to_join(xs: list[int], flag: bool) -> None:
    ys = xs if flag else []
    ys.append(1)


def stores_item(xs: list[int]) -> None:
    xs[0] = 1


def deletes_item(xs: list[int]) -> None:
    del xs[0]


def deletes_key(xs: list[int], table: dict) -> None:
    del table[xs]


def extends_in_place(xs: list[int]) -> None:
    xs += [1]


def unknown_method(xs: list[int]) -> list[int]:
    return xs.__mul__(2)


def added_to_object(xs: list[int], box: Box) -> object:
    return box + xs


def compared_with_object(xs: list[int], box: Box) -> bool:
    return box == xs


def key_of_object(xs: list[int], box: Box) -> object:
    return box[xs]


def in_object(xs: list[int], box: Box) -> bool:
    return xs in box


def added_to_either(xs: list[int], box: Box | Reader) -> object:
    return box + xs


def compared_with_unknown(xs: list[int], other) -> bool:
    return other == xs


def compared_with_object_typed(xs: list[int], other: object) -> bool:
    return other == xs


def compared_with_list(xs: list[int], other: list[int]) -> bool:
    return other == xs


def compared_with_class(xs: list[int]) -> bool:
    return Box == xs


def keyed_by_object(xs: list[int], box: Box) -> object:
    return xs[box]


def stores_attribute(xs: list[int], box: Box) -> None:
    box.items = xs


def stores_global(xs: list[int]) -> None:
    global STORE
    STORE = xs


def stores_value(xs: list[int], table: dict) -> None:
    table["k"] = xs


def in_display(xs: list[int]) -> int:
    return len([xs])


def in_dict(xs: list[int]) -> int:
    return len({"k": xs})


def unpacked(xs: list[int], d: dict[str, int]) -> int:
    return len([*xs]) + len({**d}) + len(dict(**d))


def captures(xs: list[int]):
    def inner():
        return len(xs)

    return inner


def captures_in_lambda(xs: list[int], keys: list[int]) -> list[int]:
    return sorted(keys, key=lambda k: xs.index(k))


def captures_in_class(xs: list[int]):
    class Holder:
        items = xs

    return Holder


def tests_in_genexp(xs: list[int], keys: list[int]) -> bool:
    return any(k in xs for k in keys)


def genexp_of_alias(xs: list[int], keys: list[int]) -> bool:
    ys = xs
    return any(k in ys for k in keys)


def yields(xs: list[int]):
    yield xs


def yields_from(xs: list[int]):
    yield from xs


def returns(xs: list[int]) -> list[int]:
    return xs


def returns_view(d: dict[str, int]):
    return d.keys()


def returns_max(xs: list[int]) -> int:
    return max(xs)


def reads(xs: list[int], d: dict[str, int], s: set[int]) -> int:
    n = len(xs) + sum(xs) + sorted(d.values())[0] + max(*xs)
    if xs and 1 in s and "k" in d:
        n += xs[0] + d["k"] + xs.count(1) + d.get("k", 0)
    for i, x in enumerate(xs):
        n += i + x
    acc = []
    acc.extend(xs)
    return n + sorted(s)[0] + len(frozenset(s)) + any(xs) + all(d) + len(acc)


def calls_unresolved(xs: list[int], g) -> None:
    g(xs)


def prints(xs: list[int]) -> None:
    print(xs)


def calls_itself(xs: list[int]) -> None:
    xs()


def keyword_to_library(xs: list[int]) -> int:
    return len(dict(items=xs))


def after_unpacking(xs: list[int], ys: list[int]) -> int:
    return max(*ys, xs)


def start_of_sum(xs: list[int], items: list[list[int]]) -> int:
    return len(sum(items, xs))


def compared_by_min(xs: list[int], ys: list[int]) -> int:
    return len(min(xs, ys))


def removed_from(xs: list[int], other: list[list[int]]) -> None:
    other.remove(xs)


def constructs(xs: list[int]) -> Box:
    return Box(xs)


def variadic(*args):
    return len(args)


def to_variadic(xs: list[int]) -> int:
    return variadic(xs)


def unpacked_to_variadic(xs: list[int]) -> int:
    return variadic(*xs)


def after_unpacking_to_variadic(xs: list[int], ys: list[int]) -> int:
    return variadic(*ys, xs)


def reader(ys):
    return len(ys)


def keeper(ys):
    STORE.append(ys)


def to_reader(xs: list[int]) -> int:
    return reader(xs)


def to_reader_by_keyword(xs: list[int]) -> int:
    return reader(ys=xs)


def to_keeper(xs: list[int]) -> None:
    keeper(xs)


def to_changer(xs: list[int]) -> None:
    appends(xs)


def view_to_reader(xs: list[int]) -> int:
    return reader(enumerate(xs))


def through_method(xs: list[int], box: Box) -> int:
    return box.total(xs)


def through_protocol(xs: list[int], r: Reader) -> int:
    return r.read(xs)


def iterates_generator(xs: list[int]) -> int:
    n = 0
    for x in yields_from(xs):
        n += x
    return n


def returns_generator(xs: list[int]):
    return yields_from(xs)


async def counts(ys):
    return len(ys)


async def awaits(xs: list[int]) -> int:
    return await counts(xs)


async def creates_coroutine(xs: list[int]):
    return counts(xs)


def ping(xs: list[int], n: int) -> int:
    return pong(xs, n - 1) if n else len(xs)


def pong(xs: list[int], n: int) -> int:
    return ping(xs, n)


def tick(xs: list[int], n: int) -> int:
    return tock(xs, n - 1) if n else len(xs)


def tock(xs: list[int], n: int) -> int:
    if n == 3:
        xs.append(n)
    return tick(xs, n)


def evaluates(xs: list[int]) -> None:
    eval("xs")


if STORE:
    def twice(xs: list[int]) -> int:
        return len(xs)
else:
    def twice(xs: list[int]) -> int:
        xs.append(1)
        return 0
"#;

/// `(only_reads.params, read_only_uses, bound_once)` of each function of `module`, by name.
fn only_reads(p: &Project, module: &str, names: &[&str]) -> Vec<(String, [Vec<String>; 3])> {
    let symbols: String = names.iter().map(|n| format!("{module}.{n}\n")).collect();
    let (code, reports) = inspect_each_json(p, &symbols, &[]);
    assert_eq!(code, 0, "{reports:#?}");
    reports
        .iter()
        .map(|r| {
            let o = &r["only_reads"];
            let facts = [
                strings(&o["params"]),
                strings(&o["read_only_uses"]),
                strings(&o["bound_once"]),
            ];
            (
                r["function"]["qualname"].as_str().unwrap().to_owned(),
                facts,
            )
        })
        .collect()
}

#[test]
fn parameters_only_read_by_the_function_and_every_call_they_are_handed_to() {
    let p = Project::new("inspect_only_read");
    p.write("m.py", ONLY_READ)
        .write("typed.pyi", "def declared(xs: list[int]) -> int: ...\n");
    // Each function with the parameters it only reads.
    let cases: &[(&str, &[&str])] = &[
        // 1. No change: by the name, an alias, a value that may be it, an item store or
        //    deletion, an augmented assignment, a method no table lists as reading.
        ("appends", &[]),
        ("appends_to_alias", &[]),
        ("appends_before_aliasing", &[]),
        ("appends_to_join", &[]),
        ("stores_item", &[]),
        ("deletes_item", &[]),
        ("deletes_key", &["xs"]),
        ("extends_in_place", &[]),
        ("unknown_method", &[]),
        //    Nor handed to a special method of a project class's instance.
        ("added_to_object", &[]),
        ("compared_with_object", &[]),
        ("key_of_object", &[]),
        ("in_object", &[]),
        ("added_to_either", &[]),
        //    Nor compared with a value that may run code of the project: one of unknown class or
        //    of `object`; a `list` runs the builtin's comparison.
        ("compared_with_unknown", &[]),
        ("compared_with_object_typed", &[]),
        ("compared_with_list", &["xs", "other"]),
        //    A class object's comparison is its metaclass's; a key of a project class may run its
        //    code.
        ("compared_with_class", &[]),
        ("keyed_by_object", &[]),
        // 2. Not kept: an attribute, a global, an item, a display, a closure, a lambda, a class
        //    body, a generator expression reading a copy, a yield, a return, a returned view or
        //    a result that may be an argument (`max(a, b)` returns one of them).
        ("stores_attribute", &[]),
        ("stores_global", &[]),
        ("stores_value", &[]),
        ("in_display", &[]),
        ("in_dict", &[]),
        ("unpacked", &["xs", "d"]),
        ("captures", &[]),
        ("captures_in_lambda", &["keys"]),
        ("captures_in_class", &[]),
        ("tests_in_genexp", &["xs", "keys"]),
        ("genexp_of_alias", &["keys"]),
        ("yields", &[]),
        ("yields_from", &["xs"]),
        ("returns", &[]),
        ("returns_view", &[]),
        ("returns_max", &[]),
        // 3. Every call resolves and only reads: Layer 1's reading builtins, the reading methods
        //    of the builtin containers, and project functions that only read it, by position or
        //    keyword, in a call cycle (the greatest fixpoint), through a method, a generator
        //    iterated here, an awaited coroutine; not an unresolved call, a library call Layer 1
        //    does not list as reading, the value itself called, a keyword or a position past `*`
        //    of a library call, a constructor, a variadic parameter, a view handed on, a
        //    protocol, a callee keeping or changing it, a generator or coroutine returned.
        ("reads", &["xs", "d", "s"]),
        ("calls_unresolved", &[]),
        ("prints", &[]),
        ("calls_itself", &[]),
        ("keyword_to_library", &[]),
        ("after_unpacking", &["ys"]),
        //    An item's `__radd__` gets `sum`'s start, the other argument's `__lt__` an argument
        //    of `min`: escaped.
        ("start_of_sum", &["items"]),
        ("compared_by_min", &[]),
        ("removed_from", &[]),
        ("constructs", &[]),
        ("to_variadic", &[]),
        ("unpacked_to_variadic", &["xs"]),
        ("after_unpacking_to_variadic", &["ys"]),
        ("to_reader", &["xs"]),
        ("to_reader_by_keyword", &["xs"]),
        ("to_keeper", &[]),
        ("to_changer", &[]),
        ("view_to_reader", &[]),
        ("through_method", &["xs"]),
        ("through_protocol", &[]),
        ("iterates_generator", &["xs"]),
        ("returns_generator", &[]),
        ("awaits", &["xs"]),
        ("creates_coroutine", &[]),
        ("ping", &["xs"]),
        ("pong", &["xs"]),
        ("tick", &[]),
        ("tock", &[]),
        // A body heki does not model, and a name defined twice whose definitions differ.
        ("evaluates", &[]),
        ("twice", &[]),
    ];
    let names: Vec<&str> = cases.iter().map(|(n, _)| *n).collect();
    let found = only_reads(&p, "m", &names);
    for ((name, expected), (qualname, [params, ..])) in cases.iter().zip(&found) {
        assert_eq!(qualname, name);
        assert_eq!(params, expected, "{name}");
    }
    // A parameter the function only reads is never one `MUT110`'s judgment sees changed.
    let r = report(&p, "m.to_changer");
    assert_eq!(r["changes"]["params"][0]["param"], "xs");
    // The containers a function annotates, the established ones among them, in the text form.
    let containers = |symbol: &str| strings(&report(&p, symbol)["only_reads"]["containers"]);
    assert_eq!(containers("m.reads"), ["xs", "d", "s"]);
    assert_eq!(containers("m.evaluates"), ["xs"]);
    assert_eq!(containers("typed.declared"), ["xs"]);
    assert!(strings(&report(&p, "typed.declared")["only_reads"]["params"]).is_empty());
    assert!(containers("m.Box.size").is_empty());
    let text = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol]);
        assert_eq!(code, 0, "{err}");
        out.lines().find(|l| l.starts_with("only reads")).map(flat)
    };
    assert_eq!(text("m.reads").as_deref(), Some("only reads xs, d, s"));
    assert_eq!(
        text("m.captures_in_lambda").as_deref(),
        Some("only reads keys (not xs)")
    );
    assert_eq!(text("m.appends").as_deref(), Some("only reads none of xs"));
    assert_eq!(text("m.Box.size"), None);
}

/// The local part of premises 5 and 6: every use of the parameter is one its read-only type
/// allows, a value derived from it is only iterated, unpacked, tested, measured, or handed to a
/// call Layer 1 lists as reading it (a set: in no order), and its name is bound once.
const READ_ONLY_USES: &str = r#"from collections.abc import MutableMapping, MutableSequence, MutableSet
from typing import List, ReadOnly, Sequence


def reader(ys):
    return len(ys)


def abstract(xs: list[int], d: dict[str, int], s: set[int], t: set[int], table: dict) -> int:
    first, *rest = xs
    n = xs[0] + len(xs) + xs.count(1) + xs.index(1) + len(xs[1:]) + d.get("k", 0)
    n += len(d.keys()) + len({**d}) + len([*xs]) + max(*xs) + len(table[xs])
    if xs == [1] or xs is None or 1 in xs or not xs:
        n += 1
    if s <= t and s.isdisjoint({1}):
        n += len(s | t) + sorted(s & t)[0] + len(s - {1})
    for x in xs:
        n += x
    acc: list[int] = []
    acc += xs
    print(f"{xs}")
    del first
    n += len(dict(**d)) + any(x > 0 for x in xs)
    return n + reader(xs) + reader(ys=xs) + sum(xs)


def joined(xs: list[int] | None) -> int:
    ys = xs or []
    n = 0
    for y in ys:
        n += y
    a, b = ys
    if ys and 1 in ys and ys is not None:
        n += len(ys)
    return n + len(sorted(ys[1:]))


def copies(xs: list[int]) -> int:
    return len(xs.copy())


def adds(xs: list[int]) -> int:
    return len(xs + [1])


def ors(xs: list[int]) -> int:
    return len(xs | [1])


def orders(xs: list[int], ys: list[int]) -> bool:
    return xs < ys


def negates(xs: list[int]) -> int:
    return -xs


def calls_it(xs: list[int]) -> None:
    xs()


def returns(xs: list[int]) -> list[int]:
    return xs


def yields(xs: list[int]):
    yield xs


def captures(xs: list[int], keys: list[int]) -> bool:
    return any(k in xs for k in keys)


def in_dict(xs: list[int]) -> int:
    return len({"k": xs})


def list_as_mapping(xs: list[int]) -> int:
    return len({**xs})


def keyword_to_library(xs: list[int]) -> int:
    return len(dict(items=xs))


def to_unresolved(xs: list[int], g) -> None:
    g(xs)


def prints(xs: list[int]) -> None:
    print(xs)


def item_of_join(xs: list[int] | None) -> int:
    ys = xs or []
    return ys[0]


def join_compared(xs: list[int] | None, ys: list[int]) -> bool:
    return (xs or []) == ys


def join_formatted(xs: list[int] | None) -> str:
    return f"{xs or []}"


def join_to_reader(xs: list[int] | None) -> int:
    return reader(xs or [])


def join_method(xs: list[int] | None) -> int:
    return (xs or []).count(1)


def join_mapping(d: dict[str, int] | None) -> int:
    return len({**(d or {})})


def iterates_set(s: set[int]) -> list[int]:
    return [x for x in s]


def unpacks_set(s: set[int]) -> int:
    a, b = s
    return a


def lists_set(s: set[int]) -> list[int]:
    return list(s)


def stars_set(s: set[int]) -> int:
    return max(*s)


def extends_with_set(s: set[int]) -> list[int]:
    acc = []
    acc += s
    return acc


def yields_from_set(s: set[int]):
    yield from s


def genexp_over_set(s: set[int]) -> bool:
    return any(x > 0 for x in s)


def default_list(xs: list[int] | None = None) -> int:
    if xs is None:
        xs = []
    return xs.index(1)


def default_dict(d: dict[str, int] | None = None) -> int:
    if d is None:
        d = {}
    return len(d)


def default_set(s: set[int] | None = None) -> int:
    if None is s:
        s = set()
    return len(s)


def default_then_copies(xs: list[int] | None = None) -> int:
    if xs is None:
        xs = []
    return len(xs.copy())


MISSING: list[int] = []


def default_after_sentinel(xs: list[int] = MISSING) -> int:
    if xs is MISSING:
        xs = []
    return len(xs)


def default_after_equality(xs: list[int] | None = None) -> int:
    if xs == None:
        xs = []
    return len(xs)


def default_after_not(xs: list[int] | None = None) -> int:
    if not xs:
        xs = []
    return len(xs)


def rebinds(xs: list[int]) -> int:
    xs = [1]
    return len(xs)


def rebinds_to_other(xs: list[int], ys: list[int]) -> int:
    xs = ys
    return len(xs)


def rebinds_to_sum(xs: list[int] | None, ys: list[int]) -> int:
    if xs is None:
        xs = ys + ys
    return len(xs)


def default_of_other_kind(xs: list[int] | None = None) -> int:
    if xs is None:
        xs = set()
    return len(xs)


def loops_over_name(xs: list[int]) -> int:
    for xs in [[1]]:
        pass
    return 0


def deletes_name(xs: list[int]) -> None:
    del xs


def spellings(a: MutableSequence[int], b: MutableMapping[str, int], c: MutableSet[int], d: List[int], e: "Dict[str, int]", f: "Unknown", g: ReadOnly[list[int]], h: Sequence[int], i: "Deque[int]", *args: list[int]) -> int:
    return 0
"#;

fn strs(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn uses_the_read_only_type_allows_and_names_bound_once() {
    let p = Project::new("inspect_read_only_uses");
    p.write("m.py", READ_ONLY_USES);
    // Each function with the parameters whose uses the read-only type allows and those whose
    // name is bound once.
    let all = |names: &[&'static str]| names.to_vec();
    let cases: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        (
            "abstract",
            all(&["xs", "d", "s", "t", "table"]),
            all(&["xs", "d", "s", "t", "table"]),
        ),
        ("joined", all(&["xs"]), all(&["xs"])),
        ("copies", vec![], all(&["xs"])),
        ("adds", vec![], all(&["xs"])),
        ("ors", vec![], all(&["xs"])),
        ("orders", vec![], all(&["xs", "ys"])),
        ("negates", vec![], all(&["xs"])),
        ("calls_it", vec![], all(&["xs"])),
        ("returns", vec![], all(&["xs"])),
        ("yields", vec![], all(&["xs"])),
        ("captures", vec!["keys"], all(&["xs", "keys"])),
        ("in_dict", vec![], all(&["xs"])),
        ("list_as_mapping", vec![], all(&["xs"])),
        ("keyword_to_library", vec![], all(&["xs"])),
        ("to_unresolved", vec![], all(&["xs"])),
        ("prints", vec![], all(&["xs"])),
        ("item_of_join", vec![], all(&["xs"])),
        ("join_compared", vec!["ys"], all(&["xs", "ys"])),
        ("join_formatted", vec![], all(&["xs"])),
        ("join_to_reader", vec![], all(&["xs"])),
        ("join_method", vec![], all(&["xs"])),
        ("join_mapping", vec![], all(&["d"])),
        ("iterates_set", vec![], all(&["s"])),
        ("unpacks_set", vec![], all(&["s"])),
        ("lists_set", vec![], all(&["s"])),
        ("stars_set", vec![], all(&["s"])),
        ("extends_with_set", vec![], all(&["s"])),
        ("yields_from_set", vec![], all(&["s"])),
        ("genexp_over_set", vec![], all(&["s"])),
        ("default_list", all(&["xs"]), all(&["xs"])),
        ("default_dict", all(&["d"]), all(&["d"])),
        ("default_set", all(&["s"]), all(&["s"])),
        ("default_then_copies", vec![], all(&["xs"])),
        ("default_after_sentinel", all(&["xs"]), vec![]),
        ("default_after_equality", all(&["xs"]), vec![]),
        ("default_after_not", all(&["xs"]), vec![]),
        ("rebinds", all(&["xs"]), vec![]),
        ("rebinds_to_other", all(&["xs", "ys"]), vec!["ys"]),
        ("rebinds_to_sum", vec!["xs"], vec!["ys"]),
        ("default_of_other_kind", all(&["xs"]), vec![]),
        ("loops_over_name", all(&["xs"]), vec![]),
        ("deletes_name", all(&["xs"]), vec![]),
    ];
    let names: Vec<&str> = cases.iter().map(|(n, ..)| *n).collect();
    let found = only_reads(&p, "m", &names);
    for ((name, uses, once), (qualname, [_, ro, bound])) in cases.iter().zip(&found) {
        assert_eq!(qualname, name);
        assert_eq!((ro, bound), (&strs(uses), &strs(once)), "{name}");
    }
    // `list`, `dict`, `set`, their `typing` forms and the mutable abstract containers, also
    // unresolved, are containers; `ReadOnly`, a read-only type, an unknown name, and a variadic
    // parameter are not.
    let r = report(&p, "m.spellings");
    assert_eq!(
        strings(&r["only_reads"]["containers"]),
        ["a", "b", "c", "d", "e"]
    );
}

/// A value `typing.cast` hands back is the parameter's object itself
/// (`ownership::handed_back`): its uses are the parameter's.
const READS_THROUGH_CAST: &str = r#"import typing
from typing import cast


def measures(xs: list[int]) -> int:
    ys = cast(list[int], xs)
    return len(ys) + ys[0]


def measures_by_module(xs: list[int]) -> int:
    return len(typing.cast(list[int], xs))


def appends(xs: list[int]) -> None:
    ys = cast(list[int], xs)
    ys.append(1)


def returns(xs: list[int]) -> list[int]:
    return cast(list[int], xs)
"#;

#[test]
fn a_value_a_cast_hands_back_is_read_as_the_parameter() {
    let p = Project::new("inspect_reads_through_cast");
    p.write("m.py", READS_THROUGH_CAST);
    // Each function with the parameters it only reads and those whose uses the read-only type
    // allows.
    let cases: &[(&str, &[&str])] = &[
        ("measures", &["xs"]),
        ("measures_by_module", &["xs"]),
        ("appends", &[]),
        ("returns", &[]),
    ];
    let names: Vec<&str> = cases.iter().map(|(n, _)| *n).collect();
    let found = only_reads(&p, "m", &names);
    for ((name, expected), (qualname, [params, uses, once])) in cases.iter().zip(&found) {
        assert_eq!(qualname, name);
        assert_eq!((params, uses), (&strs(expected), &strs(expected)), "{name}");
        assert_eq!(once, &strs(&["xs"]), "{name}");
    }
}

const RECEIVERS_BY_ARGUMENT: &str = r#"class Rows(list):
    def append(self, val):
        list.append(self, val)


def add(target, v):
    list.append(target, v)


def merge(target, extra):
    dict.update(target, extra)


def add_unpacked(pair):
    list.append(*pair)


def add_bound(items):
    items.append(1)


def copies(xs):
    return list.copy(xs)


def set_named(obj, key, value):
    setattr(obj, key, value)


def set_below(obj, key, value):
    setattr(obj.inner, key, value)


def set_named_object(obj, key, value):
    object.__setattr__(obj, key, value)


class Config:
    def load(self, values):
        for key, value in values.items():
            setattr(self, key, value)


def reads_named(obj, key):
    return getattr(obj, key)


def take(**kwargs: int):
    kwargs.pop("a", None)
    kwargs["b"] = 1
    del kwargs["c"]
    kwargs.update(d=1)
    return kwargs


def take_untyped(**kwargs):
    kwargs.pop("a", None)
    kwargs.clear()


def touch(**kwargs):
    kwargs["items"].append(1)


def touch_got(**kwargs):
    items = kwargs.get("items")
    items.append(1)
"#;

#[test]
fn changes_land_on_the_object_the_call_hands_over() {
    let p = Project::new("inspect_receivers_by_argument");
    p.write("m.py", RECEIVERS_BY_ARGUMENT);
    let names = |r: &Value, list: &str, key: &str| -> Vec<String> {
        r["changes"][list]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g[key].as_str().unwrap().to_owned())
            .collect()
    };
    // `list.append(obj, v)` called on the class changes `obj`, not the global `list`; a
    // computed attribute name set on a parameter changes it; a top-level change of `**kwargs`
    // changes the new dict the call builds, not the caller's, while a change of a value it
    // holds is the caller's.
    let cases: &[(&str, &[&str], &str)] = &[
        ("m.Rows.append", &["self"], "impure"),
        ("m.add", &["target"], "impure"),
        ("m.merge", &["target"], "impure"),
        ("m.add_unpacked", &[], ""),
        ("m.add_bound", &["items"], "impure"),
        ("m.copies", &[], "pure"),
        ("m.set_named", &["obj"], "impure"),
        ("m.set_below", &["obj"], "impure"),
        ("m.set_named_object", &["obj"], "impure"),
        ("m.Config.load", &["self"], "impure"),
        ("m.reads_named", &[], "pure"),
        ("m.take", &[], "pure"),
        ("m.take_untyped", &[], ""),
        ("m.touch", &["kwargs"], "impure"),
        ("m.touch_got", &["kwargs"], "impure"),
    ];
    for (symbol, params, verdict) in cases {
        let r = report(&p, symbol);
        assert_eq!(names(&r, "params", "param"), *params, "{symbol}: {r:#}");
        assert!(names(&r, "globals", "name").is_empty(), "{symbol}: {r:#}");
        if !verdict.is_empty() {
            assert_eq!(r["purity"]["verdict"], *verdict, "{symbol}: {r:#}");
        }
    }
    // A name computed at run time is an attribute write, not a change in place.
    let set_named = report(&p, "m.set_named");
    assert_eq!(set_named["changes"]["params"][0]["what"], json!(["*"]));
    let set_below = report(&p, "m.set_below");
    assert_eq!(set_below["changes"]["params"][0]["what"], json!(["inner"]));
    // What a change of `**kwargs` is to the caller: the values it holds.
    let touch = report(&p, "m.touch");
    assert_eq!(touch["changes"]["params"][0]["what"], json!(["[]"]));
}

#[test]
fn the_text_form_is_colored_as_heki_check_colors() {
    let p = users_project("inspect_color");
    let function = [
        "inspect",
        "--heuristic",
        "pkg.users.Loader.load",
        "--callers",
    ];
    for args in [&function[..], &["inspect", "--imports", "pkg.users"]] {
        let (_, plain, _) = p.heki(args);
        let colored = [args, &["--color", "always"]].concat();
        let (code, out, err) = p.heki(&colored);
        assert_eq!(code, 0, "{err}");
        assert!(!plain.contains('\x1b'), "{plain}");
        assert_eq!(common::uncolored(&out), plain);
        let json = [&colored[..], &["--output-format", "json"]].concat();
        assert!(!p.heki(&json).1.contains('\x1b'));
    }
    let (_, out, _) = p.heki(&[&function[..], &["--color", "always"]].concat());
    for styled in [
        "\x1b[1mLoader.load\x1b[0m  \x1b[2m(pkg.users)\x1b[0m\n",
        "  \x1b[1mpkg/users.py\x1b[0m\x1b[36m:\x1b[0m11-15  method\n",
        "\n\x1b[1meffects\x1b[0m\n",
        "\n\x1b[1mretains\x1b[0m  stores url",
        "  \x1b[1mpkg/users.py\x1b[0m\x1b[36m:\x1b[0m39  \x1b[1m\x1b[31mEFF101\x1b[0m  `pkg.users.Loader.load`",
    ] {
        assert!(out.contains(styled), "{styled:?} in\n{out}");
    }
    let (_, out, _) = p.heki(&["inspect", "--imports", "pkg.users", "--color", "always"]);
    assert!(out.starts_with("\x1b[1mpkg.users\x1b[0m \x1b[2m(pkg/users.py, open code)\x1b[0m\n  \x1b[1mimports:\x1b[0m\n"), "{out}");
}

const RAISE_ERRORS: &str = "from external_lib import Base\n\n\nclass AppError(Exception):\n    pass\n\n\nclass ConfigError(AppError):\n    pass\n\n\nclass Weird(Base):\n    pass\n";

const RAISE_LOW: &str = r#"import json
from pathlib import Path

from pkg.errors import AppError, ConfigError, Weird


def parse(text: str) -> dict:
    return json.loads(text)


def parse_constant() -> dict:
    return json.loads("{}")


def read(path: Path) -> str:
    return path.read_text()


def check(value: int) -> int:
    if value < 0:
        raise ConfigError(f"negative: {value}")
    if value == 0:
        raise AppError("zero")
    if value > 100:
        raise ValueError
    return value


def unknown(make) -> None:
    raise make()


def weird() -> None:
    raise Weird("w")


async def later() -> None:
    raise AppError("later")


def raise_class(kind: type[AppError], bare: bool) -> None:
    if bare:
        raise ConfigError
    raise kind


def narrowed(error: Exception) -> None:
    if isinstance(error, KeyError):
        raise error
    print(error)


def caught_here() -> None:
    try:
        raise AppError("here")
    except AppError:
        pass


def branching_cleanup(path, loud: bool) -> str:
    try:
        return read(path)
    finally:
        if loud:
            print("loud")
        else:
            print("quiet")


def raise_after_return(path) -> str:
    return read(path)
    raise AppError("never")


def retried_cleanup(path) -> str:
    try:
        return read(path)
    except OSError:
        tries = 0
        while tries < 2:
            tries += 1
        raise


def retried_finally(path) -> str:
    try:
        return read(path)
    finally:
        tries = 0
        while tries < 2:
            tries += 1


def rethrow() -> None:
    raise
"#;

const RAISE_TOP: &str = r#"from pkg import low
from pkg.errors import AppError


def taken(value: int) -> int:
    try:
        return low.check(value)
    except AppError:
        return 0


def handed_on(value: int) -> int:
    try:
        return low.check(value)
    except AppError:
        print("failed")
        raise


def reraised(value: int) -> int:
    try:
        return low.check(value)
    except AppError as exc:
        raise exc


def converted(text: str) -> dict:
    try:
        return low.parse(text)
    except ValueError as exc:
        raise AppError(str(exc)) from exc


def doubtful(value: int, errors: type[Exception]) -> int:
    try:
        return low.check(value)
    except errors:
        return 0


def everything(value: int) -> int:
    try:
        return low.check(value)
    except (KeyError, BaseException):
        return 0


def bare(value: int) -> int:
    try:
        return low.check(value)
    except:  # noqa: E722
        return 0


def cleanup(path) -> str:
    try:
        return low.read(path)
    finally:
        print("done")


def outer(path) -> str:
    try:
        return cleanup(path)
    except OSError:
        return ""


def weird_caught() -> None:
    try:
        low.weird()
    except AppError:
        pass


def starts() -> None:
    low.later()


def doubtful_first(value: int, errors: type[Exception]) -> int:
    try:
        return low.check(value)
    except errors:
        raise
    except AppError:
        return 0


def swapped(value: int) -> int:
    try:
        return low.check(value)
    except AppError:
        try:
            raise KeyError("swapped")
        except KeyError:
            raise


def logged(path) -> str:
    try:
        return low.read(path)
    except OSError:
        try:
            print("failed")
        except ValueError:
            pass
        raise
"#;

/// One way a class is raised: origin, line, callee or message, chain length, maybe taken.
type RaisedWay = (String, u64, String, usize, bool);

/// The classes of the `raises` object, each with `(origin, line, callee or message, chain
/// length, maybe taken)` per way.
fn raised(v: &Value) -> Vec<(String, Vec<RaisedWay>)> {
    v["raises"]["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let ways = c["ways"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| {
                    let what = w["callee"].as_str().or(w["message"].as_str()).unwrap();
                    (
                        w["origin"].as_str().unwrap().to_owned(),
                        w["at"]["line"].as_u64().unwrap(),
                        what.to_owned(),
                        w["chain"].as_array().unwrap().len(),
                        w["maybe_taken"].as_bool().unwrap(),
                    )
                })
                .collect();
            (c["class"].as_str().unwrap().to_owned(), ways)
        })
        .collect()
}

fn class_names(v: &Value) -> Vec<String> {
    raised(v).into_iter().map(|(c, _)| c).collect()
}

/// What a function may raise: `raise` statements and catalogued calls, less what the clauses on
/// the way take by the class's MRO; a clause raising again hands it on, a clause of unknown
/// class may take it, a `finally` lets it through, an input row needs an argument that is no
/// constant, and a raise of a value of no known class leaves the fact open.
#[test]
fn raises_through_calls_and_except_clauses() {
    let p = Project::new("inspect_raises");
    p.write("pkg/__init__.py", "")
        .write("pkg/errors.py", RAISE_ERRORS)
        .write("pkg/low.py", RAISE_LOW)
        .write("pkg/top.py", RAISE_TOP);
    let check = report(&p, "pkg.low.check");
    assert_eq!(
        raised(&check),
        [
            (
                "builtins.ValueError".into(),
                vec![("raise".into(), 25, "absent".into(), 0, false)]
            ),
            (
                "pkg.errors.AppError".into(),
                vec![("raise".into(), 23, "constant".into(), 0, false)]
            ),
            (
                "pkg.errors.ConfigError".into(),
                vec![("raise".into(), 21, "built".into(), 0, false)]
            ),
        ]
    );
    assert_eq!(check["raises"]["open"], json!(false));
    let parse = report(&p, "pkg.low.parse");
    assert_eq!(
        raised(&parse),
        [(
            "json.JSONDecodeError".into(),
            vec![("call".into(), 8, "json.loads".into(), 1, false)]
        )]
    );
    assert_eq!(
        parse["raises"]["classes"][0]["ways"][0]["on"],
        json!("input")
    );
    assert_eq!(
        class_names(&report(&p, "pkg.low.parse_constant")),
        Vec::<String>::new()
    );
    let read = report(&p, "pkg.low.read");
    assert_eq!(
        class_names(&read),
        [
            "builtins.FileNotFoundError",
            "builtins.IsADirectoryError",
            "builtins.PermissionError",
            "builtins.UnicodeDecodeError"
        ]
    );
    assert_eq!(
        read["raises"]["classes"][0]["ways"][0]["on"],
        json!("environment")
    );
    // A raise a clause around it takes raises nothing; a cleanup that branches before it raises again hands on all.
    assert_eq!(
        class_names(&report(&p, "pkg.low.caught_here")),
        Vec::<String>::new()
    );
    assert_eq!(
        class_names(&report(&p, "pkg.low.branching_cleanup")),
        class_names(&read)
    );
    // A raise after a return runs on no path: it adds nothing. A clause or a cleanup that loops
    // before it raises again hands on what the call raises, as one that runs straight to the
    // raise does.
    assert_eq!(
        class_names(&report(&p, "pkg.low.raise_after_return")),
        class_names(&read)
    );
    assert_eq!(
        class_names(&report(&p, "pkg.low.retried_cleanup")),
        class_names(&read)
    );
    assert_eq!(
        class_names(&report(&p, "pkg.low.retried_finally")),
        class_names(&read)
    );
    let unknown = report(&p, "pkg.low.unknown");
    assert_eq!(unknown["raises"]["open"], json!(true));
    // A class raised as it is, by name or as a value of `type[C]`, raises an instance of it.
    let raise_class = report(&p, "pkg.low.raise_class");
    assert_eq!(
        raised(&raise_class),
        [
            (
                "pkg.errors.AppError".into(),
                vec![("raise".into(), 44, "absent".into(), 0, false)]
            ),
            (
                "pkg.errors.ConfigError".into(),
                vec![("raise".into(), 43, "absent".into(), 0, false)]
            ),
        ]
    );
    assert_eq!(raise_class["raises"]["open"], json!(false));
    // The value raised is read where the statement is, narrowed by the check before it.
    assert_eq!(
        raised(&report(&p, "pkg.low.narrowed")),
        [(
            "builtins.KeyError".into(),
            vec![("raise".into(), 49, "built".into(), 0, false)]
        )]
    );
    let taken = report(&p, "pkg.top.taken");
    assert_eq!(
        raised(&taken),
        [(
            "builtins.ValueError".into(),
            vec![("raise".into(), 25, "absent".into(), 1, false)]
        )]
    );
    assert_eq!(
        taken["raises"]["classes"][0]["ways"][0]["chain"][0]["calls"],
        json!("pkg.low.check")
    );
    let all = [
        "builtins.ValueError",
        "pkg.errors.AppError",
        "pkg.errors.ConfigError",
    ];
    assert_eq!(class_names(&report(&p, "pkg.top.handed_on")), all);
    assert_eq!(class_names(&report(&p, "pkg.top.reraised")), all);
    assert_eq!(
        raised(&report(&p, "pkg.top.converted")),
        [(
            "pkg.errors.AppError".into(),
            vec![("raise".into(), 31, "built".into(), 0, false)]
        )]
    );
    let doubtful = raised(&report(&p, "pkg.top.doubtful"));
    assert_eq!(doubtful.len(), 3);
    assert!(
        doubtful.iter().all(|(_, ways)| ways.iter().all(|w| w.4)),
        "{doubtful:?}"
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.everything")),
        Vec::<String>::new()
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.bare")),
        Vec::<String>::new()
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.cleanup")),
        class_names(&read)
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.outer")),
        ["builtins.UnicodeDecodeError"]
    );
    assert_eq!(
        raised(&report(&p, "pkg.top.weird_caught")),
        [(
            "pkg.errors.Weird".into(),
            vec![("raise".into(), 34, "constant".into(), 1, true)]
        )]
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.starts")),
        Vec::<String>::new()
    );
    // A clause heki cannot decide that raises again may hand on what a later clause takes.
    let doubtful_first = raised(&report(&p, "pkg.top.doubtful_first"));
    assert_eq!(
        doubtful_first
            .iter()
            .map(|(c, _)| c.as_str())
            .collect::<Vec<_>>(),
        all
    );
    assert!(
        doubtful_first
            .iter()
            .all(|(_, ways)| ways.iter().all(|w| w.4)),
        "{doubtful_first:?}"
    );
    // A bare `raise` raises the exception of the innermost clause around it: the clause around
    // that one takes its own exception, and one after an inner `try` hands its own on.
    assert_eq!(
        class_names(&report(&p, "pkg.top.swapped")),
        ["builtins.KeyError", "builtins.ValueError"]
    );
    assert_eq!(
        class_names(&report(&p, "pkg.top.logged")),
        class_names(&read)
    );
    // A bare `raise` in no clause raises no class heki names.
    assert_eq!(
        class_names(&report(&p, "pkg.low.rethrow")),
        Vec::<String>::new()
    );
    let (_, text, _) = p.heki(&["inspect", "pkg.top.doubtful"]);
    assert!(
        text.contains("raises  builtins.ValueError, pkg.errors.AppError, pkg.errors.ConfigError\n")
            && text.contains(
                "  builtins.ValueError by raise at pkg/low.py:25, a clause may take it\n"
            ),
        "{text}"
    );
    let (_, text, _) = p.heki(&["inspect", "pkg.low.unknown"]);
    // A section of one line: its value aligned with the other one-line sections around it.
    let raises = text.lines().find_map(|l| l.strip_prefix("raises "));
    assert_eq!(
        raises.map(str::trim_start),
        Some("unknown, maybe others"),
        "{text}"
    );
    let (_, text, _) = p.heki(&["inspect", "pkg.low.parse"]);
    assert!(
        text.contains("  json.JSONDecodeError by call of json.loads at pkg/low.py:8\n"),
        "{text}"
    );
}

const MORE_CALLERS: &str = r#"

def parse(x):
    if x < 0:
        raise ValueError("negative")
    try:
        many(x)
    except ValueError:
        return None
    return x


def by_base(x):
    if x < 0:
        raise AppError("negative")
    try:
        many_app(x)
    except Exception:
        return None
    return x


def by_tuple(x):
    if x < 0:
        raise ValueError("negative")
    try:
        many(x)
    except (KeyError, ValueError):
        return None
    return x


def other_clause(x):
    try:
        many(x)
    except KeyError:
        return None
    return x


def handed_on(x):
    try:
        many(x)
    except ValueError:
        print("failed")
        raise
    return x


def doubtful(x, errors: type[Exception]):
    try:
        many(x)
    except errors:
        return None
    return x


def cleanup(x):
    try:
        many(x)
    finally:
        print("done")


def outer_taken(x):
    return parse(x)


def outer_other(x):
    return other_clause(x)
"#;

/// `more` of a class says ways that may leave the function were left out: ways a callee left
/// out count only where the caller's clauses let the class through, and a clause heki cannot
/// decide lets it through.
#[test]
fn more_says_ways_left_out_that_may_leave_the_function() {
    let p = Project::new("inspect_more_ways");
    let mut src = String::from("class AppError(Exception):\n    pass\n\n\ndef many(x):\n");
    for i in 0..5 {
        src.push_str(&format!(
            "    if x == {i}:\n        raise ValueError(\"{i}\")\n"
        ));
    }
    src.push_str("\n\ndef many_app(x):\n");
    for i in 0..5 {
        src.push_str(&format!(
            "    if x == {i}:\n        raise AppError(\"{i}\")\n"
        ));
    }
    src.push_str(MORE_CALLERS);
    p.write("pkg/__init__.py", "").write("pkg/m.py", &src);
    // The ways kept of the class, whether `more` is set, and whether every way may be taken.
    let class = |symbol: &str, name: &str| {
        let r = report(&p, &format!("pkg.m.{symbol}"));
        let c = (r["raises"]["classes"].as_array().unwrap().iter())
            .find(|c| c["class"] == json!(name))
            .unwrap_or_else(|| panic!("{symbol}: no {name} in {r:#}"))
            .clone();
        let ways = c["ways"].as_array().unwrap();
        let doubt = ways.iter().all(|w| w["maybe_taken"] == json!(true));
        (ways.len(), c["more"].as_bool().unwrap(), doubt)
    };
    let value = "builtins.ValueError";
    let app = "pkg.m.AppError";
    // The callees themselves left ways out.
    assert_eq!(class("many", value), (4, true, false));
    assert_eq!(class("many_app", app), (4, true, false));
    // Every way left out is taken: the one way out of the function is its own raise.
    assert_eq!(class("parse", value), (1, false, false));
    assert_eq!(class("by_base", app), (1, false, false));
    assert_eq!(class("by_tuple", value), (1, false, false));
    assert_eq!(class("outer_taken", value), (1, false, false));
    // A clause of another class, a clause that raises again, and no clause let them through.
    assert_eq!(class("other_clause", value), (4, true, false));
    assert_eq!(class("handed_on", value), (4, true, false));
    assert_eq!(class("cleanup", value), (4, true, false));
    assert_eq!(class("outer_other", value), (4, true, false));
    // A clause heki cannot decide may take every one of them, or none.
    assert_eq!(class("doubtful", value), (4, true, true));
}

const WRITES_OUTPUT: &str = r#"import logging
import sys
import warnings

log = logging.getLogger(__name__)
COUNT = 0


def warns():
    warnings.warn("deprecated")


def prints_to_stderr():
    print("x", file=sys.stderr)


def warns_explicit():
    warnings.warn_explicit("x", UserWarning, "m.py", 1)


def adapter_logs(a: logging.LoggerAdapter):
    a.warn("x")


def module_logger_logs():
    log.warning("x")


def root_logs():
    logging.warning("x")


def annotated_logger_logs(lg: logging.Logger):
    lg.info("x")


def adds(a, b):
    return a + b


def counts_and_prints():
    global COUNT
    COUNT += 1
    print(COUNT)
"#;

/// A warning, a log record and a print to `sys.stderr` are writes to the output: the function
/// is impure for that reason alone, also where the catalog row is an excluded logging member,
/// which no rule reports.
#[test]
fn a_write_to_the_output_makes_the_function_impure() {
    let p = Project::new("inspect_writes_output");
    p.write("m.py", WRITES_OUTPUT);
    for (symbol, line, calls) in [
        ("m.warns", 10, "warnings.warn"),
        ("m.prints_to_stderr", 14, "builtins.print"),
        ("m.warns_explicit", 18, "warnings.warn_explicit"),
        ("m.adapter_logs", 22, "logging.LoggerAdapter.warn"),
        ("m.module_logger_logs", 26, "logging.Logger.warning"),
        ("m.root_logs", 30, "logging.warning"),
        ("m.annotated_logger_logs", 34, "logging.Logger.info"),
    ] {
        let r = report(&p, symbol);
        assert_eq!(r["purity"]["verdict"], "impure", "{symbol}: {r:#}");
        assert_eq!(r["purity"]["because"], json!(["output"]), "{symbol}");
        let effects = r["effects"].as_array().unwrap();
        assert_eq!(effects.len(), 1, "{symbol}: {r:#}");
        assert_eq!(effects[0]["effect"], "output", "{symbol}");
        assert_eq!(effects[0]["blocking"], false, "{symbol}");
        let hop = &effects[0]["chain"][0];
        assert_eq!(
            (&hop["line"], &hop["calls"]),
            (&json!(line), &json!(calls)),
            "{symbol}"
        );
    }
    let r = report(&p, "m.adds");
    assert_eq!(r["purity"]["verdict"], "pure", "{r:#}");
    assert!(r["effects"].as_array().unwrap().is_empty(), "{r:#}");
    let r = report(&p, "m.counts_and_prints");
    assert_eq!(
        r["purity"]["because"],
        json!(["global-state", "output"]),
        "{r:#}"
    );
    // heki check reports none of them.
    let (code, out, err) = p.heki(&["check", "--heuristic", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
}

const IMPORTING_RUN: &str = r#"import importlib
import importlib.util
from typing import TYPE_CHECKING
try:
    import ujson
except ImportError:
    ujson = None


def load(name):
    return importlib.import_module(name)


def load_plugin(name):
    return importlib.import_module(f"pkg.plugins.{name}")


def load_spec(spec):
    return __import__(spec["module"])


def load_default(name="toy_default"):
    return importlib.import_module(name)


def find(name):
    return importlib.util.find_spec(name)


def local_imports():
    import json.decoder
    from pkg import helpers
    from . import helpers as again
    return json.decoder, helpers, again


def typed_only():
    if TYPE_CHECKING:
        import toy_never
    return None


if ujson is not None:
    def parse(text):
        import ujson as fast
        return fast.loads(text)
else:
    def parse(text):
        import json
        return json.loads(text)


def load_prefixed(name):
    return importlib.import_module(f"toy_{name}")


def load_level(name):
    return __import__(name, globals(), locals(), [], 1)


def walk_a(name, depth):
    import toy_a
    if depth:
        return walk_b(name, depth - 1)
    return importlib.import_module(name)


def walk_b(name, depth):
    import toy_b
    return walk_a(name, depth)
"#;

const IMPORTING_USE: &str = r#"from concurrent.futures import ProcessPoolExecutor

from pkg import run


def start():
    return run.load("toy_pets")


def through(module_name):
    return run.load(module_name)


def start_through():
    return through("toy_cats")


def computed(names):
    return run.load(names[0])


def relative():
    return run.load(".toy_rel")


def in_pool():
    with ProcessPoolExecutor() as ex:
        return ex.submit(run.load, "toy_far").result()


def plugin():
    return run.load_plugin("csv")


def defaulted():
    return run.load_default()


def twice():
    through("toy_twice")
    return run.load("toy_twice")


def walk():
    return run.walk_a("toy_c", 2)
"#;

/// Each module of `imports` as `name by at [chain] keys`, the name being the module, `<param>`,
/// or `?`.
fn imported(v: &Value) -> Vec<String> {
    (v["imports"]["modules"].as_array().unwrap().iter())
        .map(|m| {
            let name = match (m["module"].as_str(), m["param"].as_str()) {
                (Some(module), _) => module.to_owned(),
                (None, Some(param)) => format!("<{param}>"),
                (None, None) => "?".to_owned(),
            };
            let at = format!("{}:{}", m["at"]["path"].as_str().unwrap(), m["at"]["line"]);
            let chain: Vec<String> = (hops(&m["chain"]).into_iter())
                .map(|(line, calls)| format!("{line} {calls}"))
                .collect();
            format!(
                "{name} by {} at {at} [{}] {}",
                m["by"].as_str().unwrap(),
                chain.join(", "),
                strings(&m["keys"]).join(" ")
            )
        })
        .collect()
}

/// The modules a function may import when it runs: its own `import` statements and calls
/// importing by name, and those of the functions its calls run, a module a parameter names as
/// each call passes it. No effect. An import by name reads what is installed.
#[test]
fn imports_list_the_modules_a_function_and_its_calls_import() {
    let p = Project::new("inspect_imported_modules");
    p.write("pkg/__init__.py", "")
        .write("pkg/plugins/__init__.py", "")
        .write("pkg/helpers.py", "VALUE = 1\n")
        .write("pkg/run.py", IMPORTING_RUN)
        .write("pkg/use.py", IMPORTING_USE);
    let load = report(&p, "pkg.run.load");
    assert_eq!(
        imported(&load),
        ["<name> by importlib.import_module at pkg/run.py:11 [] "]
    );
    assert_eq!(load["imports"]["more"], json!(false));
    assert_eq!(
        load["purity"]["because"],
        json!(["reads-environment"]),
        "{load:#}"
    );
    assert_eq!(load["effects"], json!([]));
    assert_eq!(
        imported(&report(&p, "pkg.run.load_plugin")),
        [
            "pkg.plugins.* by importlib.import_module at pkg/run.py:15 [] pkg pkg.plugins pkg.plugins.*"
        ]
    );
    assert_eq!(
        imported(&report(&p, "pkg.run.load_prefixed")),
        ["toy_* by importlib.import_module at pkg/run.py:54 [] toy_*"]
    );
    assert_eq!(
        imported(&report(&p, "pkg.run.load_spec")),
        ["? by builtins.__import__ at pkg/run.py:19 [] "]
    );
    // A statement in a function names its module, a `from` import the package it names, a
    // relative one made absolute.
    let local = report(&p, "pkg.run.local_imports");
    assert_eq!(
        imported(&local),
        [
            "json.decoder by import at pkg/run.py:31 [] json json.decoder",
            "pkg by import at pkg/run.py:32 [] pkg",
        ]
    );
    assert_eq!(local["purity"]["verdict"], json!("pure"), "{local:#}");
    // Both definitions of one name.
    assert_eq!(
        imported(&report(&p, "pkg.run.parse")),
        [
            "json by import at pkg/run.py:49 [] json",
            "ujson by import at pkg/run.py:45 [] ujson",
        ]
    );
    for silent in ["pkg.run.find", "pkg.run.typed_only", "pkg.use.in_pool"] {
        assert_eq!(
            imported(&report(&p, silent)),
            Vec::<String>::new(),
            "{silent}"
        );
    }
    // A caller passing a constant names the module, one passing its own parameter hands it on,
    // and one passing a computed value or a relative name leaves it unknown.
    assert_eq!(
        imported(&report(&p, "pkg.use.start")),
        ["toy_pets by importlib.import_module at pkg/run.py:11 [7 pkg.run.load] toy_pets"]
    );
    assert_eq!(
        imported(&report(&p, "pkg.use.through")),
        ["<module_name> by importlib.import_module at pkg/run.py:11 [11 pkg.run.load] "]
    );
    assert_eq!(
        imported(&report(&p, "pkg.use.start_through")),
        [
            "toy_cats by importlib.import_module at pkg/run.py:11 [15 pkg.use.through, 11 pkg.run.load] toy_cats"
        ]
    );
    for unknown in ["pkg.use.computed", "pkg.use.relative"] {
        assert_eq!(
            imported(&report(&p, unknown)),
            [format!(
                "? by importlib.import_module at pkg/run.py:11 [{} pkg.run.load] ",
                if unknown.ends_with("computed") {
                    19
                } else {
                    23
                }
            )],
            "{unknown}"
        );
    }
    assert_eq!(
        imported(&report(&p, "pkg.use.plugin")),
        [
            "pkg.plugins.* by importlib.import_module at pkg/run.py:15 [32 pkg.run.load_plugin] pkg pkg.plugins pkg.plugins.*"
        ]
    );
    assert_eq!(
        imported(&report(&p, "pkg.use.defaulted")),
        [
            "toy_default by importlib.import_module at pkg/run.py:23 [36 pkg.run.load_default] toy_default"
        ]
    );
    // A name imported relative to a package is no module a caller's constant names.
    assert_eq!(
        imported(&report(&p, "pkg.run.load_level")),
        ["? by builtins.__import__ at pkg/run.py:58 [] "]
    );
    // Around a call cycle, each member's own imports and the other's.
    assert_eq!(
        imported(&report(&p, "pkg.run.walk_b")),
        [
            "toy_a by import at pkg/run.py:62 [70 pkg.run.walk_a] toy_a",
            "toy_b by import at pkg/run.py:69 [] toy_b",
            "<name> by importlib.import_module at pkg/run.py:65 [70 pkg.run.walk_a] ",
        ]
    );
    assert_eq!(
        imported(&report(&p, "pkg.use.walk")),
        [
            "toy_a by import at pkg/run.py:62 [45 pkg.run.walk_a] toy_a",
            "toy_b by import at pkg/run.py:69 [45 pkg.run.walk_a, 64 pkg.run.walk_b] toy_b",
            "toy_c by importlib.import_module at pkg/run.py:65 [45 pkg.run.walk_a] toy_c",
        ]
    );
    // Of two ways to one module, the shorter one, also when it comes second.
    assert_eq!(
        imported(&report(&p, "pkg.use.twice")),
        ["toy_twice by importlib.import_module at pkg/run.py:11 [41 pkg.run.load] toy_twice"]
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.use.start_through"]);
    assert!(
        out.contains("imports  toy_cats\n  sys.modules[\"toy_cats\"] by importlib.import_module at pkg/run.py:11, through pkg/use.py:15 use.through -> pkg/use.py:11 run.load\n"),
        "{out}"
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.run.load"]);
    assert!(
        out.contains("imports  <name>\n  sys.modules[<name>] by importlib.import_module at pkg/run.py:11, named by the parameter `name`\n"),
        "{out}"
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.run.local_imports"]);
    assert!(
        out.contains(
            "  sys.modules[\"json.decoder\"] and its packages by import at pkg/run.py:31\n"
        ),
        "{out}"
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.use.computed"]);
    assert!(
        out.contains("imports  unknown\n  sys.modules[?] by importlib.import_module"),
        "{out}"
    );
    let (_, out, _) = p.heki(&["inspect", "pkg.run.find"]);
    assert!(!out.contains("imports"), "{out}");
}

const STARTS: &str = r#"import asyncio
import multiprocessing
import os
import subprocess
import sys
import threading
from concurrent.futures import Executor, ThreadPoolExecutor
from pathlib import Path


def start(module: str, *paths: Path) -> tuple[subprocess.Popen[str], list[str]]:
    process = subprocess.Popen(
        [sys.executable, "-m", module, *map(str, paths)], stdout=subprocess.PIPE, text=True
    )
    lines: list[str] = []
    threading.Thread(target=lambda: lines.extend(process.stdout), daemon=True).start()
    return process, lines


def watch(tmp: Path) -> subprocess.Popen[str]:
    process, _ = start("pkg.watcher", tmp)
    return process


def run_in(cmd: list[str], where: Path, env: dict[str, str]) -> int:
    return subprocess.run(cmd, cwd=where, env=env).returncode


def waited(cmd: str) -> None:
    with subprocess.Popen(cmd, shell=True) as process:
        process.communicate()


def joined(work) -> None:
    worker = threading.Thread(target=work)
    worker.start()
    worker.join()


class Server:
    def __init__(self, cmd: list[str]) -> None:
        self._process = subprocess.Popen(cmd)


def timer(work) -> None:
    threading.Timer(1.0, work).start()


def child(work) -> None:
    worker = multiprocessing.Process(target=work)
    worker.start()
    worker.join()


def pool() -> None:
    with multiprocessing.Pool(2) as workers:
        workers.map(str, [1])


def submits(executor: ThreadPoolExecutor, work) -> None:
    executor.submit(work)


def either(executor: Executor, work) -> None:
    executor.submit(work)


def forks() -> int:
    return os.fork()


def shell(cmd: str) -> int:
    return os.system(cmd)


async def spawns(program: str) -> int:
    process = await asyncio.create_subprocess_exec(program)
    return await process.wait()


def adds(a, b):
    return a + b


def launch(cmd: list[str]) -> subprocess.Popen[bytes]:
    return subprocess.Popen(cmd)


def make(work) -> threading.Thread:
    return threading.Thread(target=work)


def made(work) -> None:
    make(work).start()


def given(worker: threading.Thread) -> None:
    worker.start()


class Poller:
    def __init__(self, work) -> None:
        self._worker = threading.Thread(target=work)

    def begin(self) -> None:
        self._worker.start()


SERVER = None


def serve(cmd: list[str]) -> None:
    global SERVER
    SERVER = subprocess.Popen(cmd)


def spawn_later(cmd: str):
    return asyncio.create_subprocess_shell(cmd)


def long_command() -> int:
    return subprocess.call(["python", "-m", "service.tools.rebuild_every_index", "--include-archived-records"])
"#;

/// The starts of `symbol`'s report, each as `(party, call, direct)`.
fn starts_of(r: &Value) -> Vec<(String, String, bool)> {
    (r["starts"].as_array().unwrap().iter())
        .map(|t| {
            let text = |k: &str| t[k].as_str().unwrap().to_owned();
            (text("party"), text("call"), t["direct"].as_bool().unwrap())
        })
        .collect()
}

/// A process or a thread a function starts makes it impure, itself or through a callee: each
/// start names what the call hands the party and what the function making the call does with
/// the object ending it. `heki check` computes none of it.
#[test]
fn a_started_process_or_thread_makes_the_function_impure() {
    let p = Project::new("inspect_party_starts");
    p.write("m.py", STARTS);
    // Its thread reads the output of the process.
    let r = report(&p, "m.start");
    assert_eq!(r["purity"]["verdict"], "impure", "{r:#}");
    assert_eq!(
        r["purity"]["because"],
        json!(["thread_start", "fs", "subprocess"]),
        "{r:#}"
    );
    assert_eq!(r["effects"].as_array().unwrap().len(), 2, "{r:#}");
    assert_eq!(effect(&r, "subprocess")["blocking"], false);
    let starts = &r["starts"];
    assert_eq!(
        starts[0],
        json!({
            "party": "process",
            "call": "subprocess.Popen",
            "direct": true,
            "runs": "called",
            "chain": [{"path": "m.py", "line": 12, "calls": "subprocess.Popen", "candidates": 1}],
            "argv": {"text": "[sys.executable, \"-m\", module, *map(str, paths)]", "params": []},
            "env": null,
            "cwd": null,
            "target": null,
            "waits": false,
            "handle": {"function": "m.start", "ended_by": [], "returned_as": "result[0]", "kept_in": []},
        }),
        "{r:#}"
    );
    assert_eq!(
        starts[1],
        json!({
            "party": "thread",
            "call": "threading.Thread.start",
            "direct": true,
            "runs": "called",
            "chain": [{"path": "m.py", "line": 16, "calls": "threading.Thread.start", "candidates": 1}],
            "argv": null,
            "env": null,
            "cwd": null,
            "target": {"text": "lambda: lines.extend(process.stdout)", "params": []},
            "waits": false,
            "handle": {"function": "m.start", "ended_by": [], "returned_as": null, "kept_in": []},
        }),
        "{r:#}"
    );
    // A caller starts them through the helper, which returns the process.
    let r = report(&p, "m.watch");
    assert_eq!(
        r["purity"]["because"],
        json!(["thread_start", "fs", "subprocess"]),
        "{r:#}"
    );
    assert_eq!(
        starts_of(&r),
        [
            ("process".to_owned(), "subprocess.Popen".to_owned(), false),
            (
                "thread".to_owned(),
                "threading.Thread.start".to_owned(),
                false
            ),
        ],
        "{r:#}"
    );
    assert_eq!(
        hops(&r["starts"][0]["chain"]),
        [
            (21, "m.start".to_owned()),
            (12, "subprocess.Popen".to_owned())
        ]
    );
    assert_eq!(
        r["starts"][0]["handle"]["returned_as"], "result[0]",
        "{r:#}"
    );
    // A call waiting for its process hands it the parameters.
    let r = report(&p, "m.run_in");
    assert_eq!(r["purity"]["because"], json!(["subprocess"]), "{r:#}");
    let t = &r["starts"][0];
    assert_eq!(
        (&t["argv"], &t["cwd"], &t["env"], &t["waits"], &t["handle"]),
        (
            &json!({"text": "cmd", "params": ["cmd"]}),
            &json!({"text": "where", "params": ["where"]}),
            &json!({"text": "env", "params": ["env"]}),
            &json!(true),
            &Value::Null,
        ),
        "{r:#}"
    );
    // What ends the party, or keeps the object ending it.
    for (symbol, party, call, ended_by, kept_in) in [
        (
            "m.waited",
            "process",
            "subprocess.Popen",
            json!([["with", 30]]),
            json!([]),
        ),
        (
            "m.joined",
            "thread",
            "threading.Thread.start",
            json!([["join", 37]]),
            json!([]),
        ),
        (
            "m.Server.__init__",
            "process",
            "subprocess.Popen",
            json!([]),
            json!(["self._process"]),
        ),
        (
            "m.timer",
            "thread",
            "threading.Timer.start",
            json!([]),
            json!([]),
        ),
        (
            "m.child",
            "process",
            "multiprocessing.Process.start",
            json!([["join", 52]]),
            json!([]),
        ),
        (
            "m.pool",
            "process",
            "multiprocessing.Pool",
            json!([["with", 56]]),
            json!([]),
        ),
        (
            "m.submits",
            "thread",
            "concurrent.futures.ThreadPoolExecutor.submit",
            json!([]),
            json!([]),
        ),
        (
            "m.spawns",
            "process",
            "asyncio.create_subprocess_exec",
            json!([["wait", 78]]),
            json!([]),
        ),
    ] {
        let r = report(&p, symbol);
        assert_eq!(r["purity"]["verdict"], "impure", "{symbol}: {r:#}");
        assert_eq!(
            starts_of(&r),
            [(party.to_owned(), call.to_owned(), true)],
            "{symbol}: {r:#}"
        );
        let handle = &r["starts"][0]["handle"];
        let ends: Vec<Value> = (handle["ended_by"].as_array().unwrap().iter())
            .map(|e| json!([e["by"], e["line"]]))
            .collect();
        assert_eq!(Value::from(ends), ended_by, "{symbol}: {r:#}");
        assert_eq!(handle["kept_in"], kept_in, "{symbol}: {r:#}");
    }
    let r = report(&p, "m.child");
    assert_eq!(
        r["starts"][0]["target"],
        json!({"text": "work", "params": ["work"]}),
        "{r:#}"
    );
    // A pool that may run threads or processes may start either, and what it runs is a parameter.
    let r = report(&p, "m.either");
    assert_eq!(
        r["purity"]["because"],
        json!(["thread_start", "subprocess", "unresolved-calls"]),
        "{r:#}"
    );
    assert_eq!(r["starts"][0]["party"], "thread_or_process", "{r:#}");
    // A process id is no object heki follows, and `os.system` waits for its shell.
    for (symbol, waits) in [("m.forks", false), ("m.shell", true)] {
        let r = report(&p, symbol);
        let t = &r["starts"][0];
        assert_eq!(
            (&t["waits"], &t["handle"]),
            (&json!(waits), &Value::Null),
            "{symbol}: {r:#}"
        );
    }
    // A coroutine nothing reads starts nothing, and one handed back counts where it is made.
    for (symbol, verdict, runs) in [
        ("m.adds", "pure", None),
        ("m.spawn_later", "impure", Some("called")),
    ] {
        let r = report(&p, symbol);
        assert_eq!(r["purity"]["verdict"], verdict, "{symbol}: {r:#}");
        let starts = r["starts"].as_array().unwrap().iter();
        let found: Vec<&str> = starts.map(|s| s["runs"].as_str().unwrap()).collect();
        assert_eq!(found, Vec::from_iter(runs), "{symbol}: {r:#}");
    }
    // The object returned whole, kept in an attribute it is loaded from, or in a global. A
    // thread made by a project factory, or handed in, runs what heki does not see here.
    for (symbol, returned_as, kept_in, target) in [
        ("m.launch", json!("result"), json!([]), Value::Null),
        ("m.made", Value::Null, json!([]), Value::Null),
        ("m.given", Value::Null, json!([]), Value::Null),
        (
            "m.Poller.begin",
            Value::Null,
            json!(["self._worker"]),
            Value::Null,
        ),
        ("m.serve", Value::Null, json!(["SERVER"]), Value::Null),
    ] {
        let r = report(&p, symbol);
        let t = &r["starts"][0];
        assert_eq!(
            (
                &t["handle"]["returned_as"],
                &t["handle"]["kept_in"],
                &t["target"]
            ),
            (&returned_as, &kept_in, &target),
            "{symbol}: {r:#}"
        );
    }
    // A long value is cut.
    let r = report(&p, "m.long_command");
    assert_eq!(
        r["starts"][0]["argv"]["text"],
        "[\"python\", \"-m\", \"service.tools.rebuild_every_index\", \"--include-archived-rec...",
        "{r:#}"
    );
    // The text form: one line per start, with the chain under it.
    let (code, out, err) = p.heki(&["inspect", "m.watch"]);
    assert_eq!(code, 0, "{err}");
    let section: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("starts"))
        .take_while(|l| !l.is_empty())
        .collect();
    assert_eq!(
        section,
        [
            "starts",
            "  process (called), 2 calls down, argv [sys.executable, \"-m\", module, *map(str, paths)], returned as result[0] in start",
            "    m.py:21             m.start",
            "    m.py:12             subprocess.Popen",
            "  thread (called), 2 calls down, target lambda: lines.extend(process.stdout), not ended in start",
            "    m.py:21             m.start",
            "    m.py:16             Thread.start",
        ],
        "{out}"
    );
    for (symbol, line) in [
        (
            "m.joined",
            "  thread (called), directly, target work, ended by join at m.py:37",
        ),
        (
            "m.run_in",
            "  process (called), directly, argv cmd, env env, cwd where, waits for it",
        ),
        (
            "m.Server.__init__",
            "  process (called), directly, argv cmd, kept in self._process",
        ),
    ] {
        let (code, out, err) = p.heki(&["inspect", symbol]);
        assert_eq!(code, 0, "{err}");
        let starts: Vec<&str> = (out.lines())
            .skip_while(|l| !l.starts_with("starts"))
            .skip(1)
            .take(1)
            .collect();
        assert_eq!(starts, [line], "{symbol}: {out}");
    }
    // heki check reports none of it.
    let (code, out, err) = p.heki(&["check", "--heuristic", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
}

const WAITS: &str = r#"import queue
import subprocess
import sys
import threading
import time

SLOTS = threading.BoundedSemaphore(1)
DRAW_BUDGET = 1.0
EVENTS = queue.Queue()


def _child(seconds: float, timeout: float) -> int:
    code = f"import time; time.sleep({seconds})"
    return subprocess.run([sys.executable, "-c", code], timeout=timeout, check=False).returncode


def _reserve() -> None:
    SLOTS.acquire()


def signature(timeout: float, work: float) -> int:
    _reserve()
    try:
        return _child(work, timeout)
    finally:
        SLOTS.release()


def draw(work: float) -> int:
    return _child(work, DRAW_BUDGET)


def unit(timeout: float, work: float) -> int:
    deadline = time.monotonic() + timeout
    code = draw(work)
    if time.monotonic() > deadline:
        raise TimeoutError
    return code


def bounded(timeout: float, work: float) -> int:
    deadline = time.monotonic() + timeout
    if not SLOTS.acquire(timeout=timeout):
        raise TimeoutError
    try:
        return _child(work, max(0.0, deadline - time.monotonic()))
    finally:
        SLOTS.release()


def half(timeout: float) -> object:
    return EVENTS.get(timeout=timeout / 2)


def probe(budget: float) -> int:
    deadline = time.monotonic() + budget
    found = subprocess.run(["nvidia-smi"], timeout=5, check=False).returncode
    while time.monotonic() < deadline:
        time.sleep(0.1)
    return found


def _wait(event: threading.Event, timeout: float | None = None) -> bool:
    return event.wait(timeout)


def forever(event: threading.Event) -> bool:
    return _wait(event)


def given_none(event: threading.Event) -> bool:
    return _wait(event, None)


def unpacked(cmd: list[str], **options: object) -> int:
    return subprocess.run(cmd, **options).returncode


def try_take() -> bool:
    return SLOTS.acquire(blocking=False)


class Worker:
    def __init__(self, timeout: float) -> None:
        self.timeout = timeout

    def take(self) -> object:
        return EVENTS.get(timeout=self.timeout)


def via_star(args: tuple[float, float]) -> int:
    return _child(*args)


def _tool(cmd: list[str], timeout: int = 30) -> int:
    return subprocess.run(cmd, timeout=timeout, check=False).returncode


def tool(cmd: list[str]) -> int:
    return _tool(cmd)


def _settle(proc: subprocess.Popen, timeout: float = 2.5) -> int:
    return proc.wait(timeout)


def settle(proc: subprocess.Popen) -> int:
    return _settle(proc)


if sys.platform == "win32":

    def stop(cmd: list[str]) -> None:
        subprocess.run(cmd, timeout=5, check=False)

else:

    def stop(cmd: list[str]) -> None:
        subprocess.run(cmd, check=False)


def build_info() -> type:
    class Info:
        commit = subprocess.check_output(["git", "rev-parse", "HEAD"], timeout=10)

    return Info


def _wait_or_five(event: threading.Event, timeout: float | None = None) -> bool:
    if timeout is None:
        timeout = 5
    return event.wait(timeout)


def wait_or_five(event: threading.Event) -> bool:
    return _wait_or_five(event)


def _at_least_one(event: threading.Event, timeout: float) -> bool:
    bounded = max(1, timeout)
    return event.wait(bounded)


def at_least_one(event: threading.Event) -> bool:
    return _at_least_one(event, 0)
"#;

/// The waits of `symbol`'s report, each as the compact JSON of `[call, source, params,
/// deadline, text, line, default]` of its timeout.
fn waits_of(r: &Value) -> Vec<String> {
    (r["waits"].as_array().unwrap().iter())
        .map(|w| {
            let t = &w["timeout"];
            json!([
                w["call"],
                t["source"],
                t["params"],
                t["deadline"],
                t["text"],
                t["line"],
                t["default"]
            ])
            .to_string()
        })
        .collect()
}

/// Each wait a function reaches whose library call takes a timeout, with where the timeout
/// comes from, followed up the chain through the parameters it is: none, a constant, the
/// function's parameter as it is or computed from it, a deadline, or another value. A wait
/// with a constant timeout keeps `constant` under a deadline the function makes. `heki check`
/// computes none of it.
#[test]
fn a_wait_says_where_its_timeout_comes_from() {
    let p = Project::new("inspect_waits");
    p.write("w.py", WAITS);
    let expected: [(&str, &[&str]); 19] = [
        (
            "w.signature",
            &[
                r#"["subprocess.run","parameter",["timeout"],null,"timeout",24,false]"#,
                r#"["threading.BoundedSemaphore.acquire","absent",[],null,null,18,false]"#,
            ],
        ),
        (
            "w.unit",
            &[r#"["subprocess.run","constant",[],null,"DRAW_BUDGET",30,false]"#],
        ),
        (
            "w.bounded",
            &[
                r#"["threading.BoundedSemaphore.acquire","parameter",["timeout"],null,"timeout",43,false]"#,
                r#"["subprocess.run","deadline",[],"deadline","max(0.0, deadline - time.monotonic())",46,false]"#,
            ],
        ),
        (
            "w.half",
            &[r#"["queue.Queue.get","derived",["timeout"],null,"timeout / 2",52,false]"#],
        ),
        // The control: a constant probe under a deadline the function makes.
        (
            "w.probe",
            &[r#"["subprocess.run","constant",[],null,"5",57,false]"#],
        ),
        // The default `None` of a parameter the call leaves out, or `None` passed.
        (
            "w.forever",
            &[r#"["threading.Event.wait","absent",[],null,"None",68,true]"#],
        ),
        (
            "w.given_none",
            &[r#"["threading.Event.wait","absent",[],null,"None",72,false]"#],
        ),
        (
            "w.unpacked",
            &[r#"["subprocess.run","other",[],null,null,76,false]"#],
        ),
        (
            "w.Worker.take",
            &[r#"["queue.Queue.get","other",[],null,"self.timeout",88,false]"#],
        ),
        // A parameter bound through unpacking is not followed.
        (
            "w.via_star",
            &[r#"["subprocess.run","other",[],null,null,92,false]"#],
        ),
        // The literal default of a parameter the call leaves out.
        (
            "w.tool",
            &[r#"["subprocess.run","constant",[],null,"30",100,true]"#],
        ),
        (
            "w.settle",
            &[r#"["subprocess.Popen.wait","constant",[],null,"2.5",108,true]"#],
        ),
        // Either definition of a name defined twice, and a class body the function runs.
        (
            "w.stop",
            &[
                r#"["subprocess.run","constant",[],null,"5",114,false]"#,
                r#"["subprocess.run","absent",[],null,null,119,false]"#,
            ],
        ),
        (
            "w.build_info",
            &[r#"["subprocess.check_output","constant",[],null,"10",124,false]"#],
        ),
        // A parameter replaced on some path is a value computed from it; computed from a
        // default or a constant, it is not followed further.
        (
            "w._wait_or_five",
            &[r#"["threading.Event.wait","derived",["timeout"],null,"timeout",132,false]"#],
        ),
        (
            "w.wait_or_five",
            &[r#"["threading.Event.wait","other",[],null,"timeout",132,false]"#],
        ),
        (
            "w.at_least_one",
            &[r#"["threading.Event.wait","other",[],null,"bounded",141,false]"#],
        ),
        // `blocking=False` returns at once: no wait.
        ("w.try_take", &[]),
        (
            "w._reserve",
            &[r#"["threading.BoundedSemaphore.acquire","absent",[],null,null,18,false]"#],
        ),
    ];
    let found: Vec<(&str, Vec<String>)> = (expected.iter())
        .map(|(symbol, _)| (*symbol, waits_of(&report(&p, symbol))))
        .collect();
    let expected: Vec<(&str, Vec<String>)> = (expected.iter())
        .map(|(symbol, waits)| (*symbol, waits.iter().map(|w| (*w).to_owned()).collect()))
        .collect();
    assert_eq!(found, expected);
    let r = report(&p, "w.unit");
    assert_eq!(
        hops(&r["waits"][0]["chain"]),
        [
            (35, "w.draw".to_owned()),
            (30, "w._child".to_owned()),
            (14, "subprocess.run".to_owned())
        ],
        "{r:#}"
    );
    assert_eq!(r["waits"][0]["timeout"]["path"], "w.py", "{r:#}");
    // The text form: one line per wait, with the chain under it.
    let (code, out, err) = p.heki(&["inspect", "w.signature"]);
    assert_eq!(code, 0, "{err}");
    let section: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("waits"))
        .take_while(|l| !l.is_empty())
        .collect();
    assert_eq!(
        section,
        [
            "waits",
            "  subprocess.run (called), 2 calls down, timeout is parameter `timeout` as given",
            "    w.py:24             w._child",
            "    w.py:14             subprocess.run",
            "  threading.BoundedSemaphore.acquire (called), 2 calls down, no timeout",
            "    w.py:22             w._reserve",
            "    w.py:18             BoundedSemaphore.acquire",
        ],
        "{out}"
    );
    let expected = [
        (
            "w.unit",
            "  subprocess.run (called), 3 calls down, timeout `DRAW_BUDGET` at w.py:30, a constant",
        ),
        (
            "w.bounded",
            "  threading.BoundedSemaphore.acquire (called), directly, timeout is parameter `timeout` as given\n  subprocess.run (called), 2 calls down, timeout left to the deadline `deadline`: `max(0.0, deadline - time.monotonic())` at w.py:46",
        ),
        (
            "w.half",
            "  queue.Queue.get (called), directly, timeout computed from parameter `timeout`: `timeout / 2` at w.py:52",
        ),
        (
            "w.probe",
            "  subprocess.run (called), directly, timeout `5` at w.py:57, a constant",
        ),
        (
            "w.forever",
            "  threading.Event.wait (called), 2 calls down, no timeout (left out at w.py:68, default `None`)",
        ),
        (
            "w.given_none",
            "  threading.Event.wait (called), 2 calls down, no timeout (`None` at w.py:72)",
        ),
        (
            "w.tool",
            "  subprocess.run (called), 2 calls down, timeout `30`, the default of a parameter left out at w.py:100",
        ),
        (
            "w.unpacked",
            "  subprocess.run (called), directly, timeout passed at w.py:76, not followed further",
        ),
        (
            "w.via_star",
            "  subprocess.run (called), 2 calls down, timeout passed at w.py:92, not followed further",
        ),
        (
            "w.Worker.take",
            "  queue.Queue.get (called), directly, timeout `self.timeout` at w.py:88, not followed further",
        ),
    ];
    let found: Vec<(&str, String)> = (expected.iter())
        .map(|(symbol, _)| {
            let (code, out, err) = p.heki(&["inspect", symbol]);
            assert_eq!(code, 0, "{err}");
            let waits: Vec<&str> = (out.lines())
                .skip_while(|l| !l.starts_with("waits"))
                .skip(1)
                .take_while(|l| !l.is_empty())
                .filter(|l| !l.starts_with("    "))
                .collect();
            (*symbol, waits.join("\n"))
        })
        .collect();
    assert_eq!(found, expected.map(|(s, l)| (s, l.to_owned())));
    // heki check reports none of it.
    let (code, out, err) = p.heki(&["check", "--heuristic", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
}

/// The slots of a holder class: what the project's changes in place add
/// to the containers its instances' attributes hold, listed on each of its methods, also where
/// an annotation names the items as `Any`. `self` added in a method is that method's class.
#[test]
fn slots_list_the_classes_stored_into_a_container_attribute() {
    let p = Project::new("inspect_slot_classes");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/graph.py",
            r#"from typing import Any


class Reference:
    def __init__(self, path: str) -> None:
        self.path = path
        self.children: list[Any] = []
        self.table: dict[str, Any] = {}
        self.untyped = []
        self.many = []


class DataType:
    def __init__(self, reference: Reference | None) -> None:
        if reference is not None:
            reference.children.append(self)

    def replace_reference(self, reference: Reference) -> None:
        reference.children.append(self)
        reference.table["kind"] = self
        reference.table[reference.path] = 1


class A:
    pass


class B:
    pass


def fill(r: Reference, value) -> None:
    r.untyped.append(value)
    r.many.append(A())
    r.many.append(B())
    r.many.append(1)
    r.many.append("x")
"#,
        )
        .write(
            "pkg/model.py",
            r#"from pkg.graph import Reference


class DataModel:
    def __init__(self, reference: Reference, base: Reference | None = None) -> None:
        self.reference = reference
        if base is not None:
            base.children.append(self)
"#,
        );
    let v = report(&p, "pkg.graph.Reference.__init__");
    let slots: Vec<String> = (v["slots"].as_array().unwrap().iter())
        .map(|s| {
            let classes = s["classes"].as_array().map_or_else(
                || "open".to_owned(),
                |cs| {
                    (cs.iter())
                        .map(|c| {
                            format!(
                                "{} {}",
                                c["class"].as_str().unwrap(),
                                strings(&c["sites"]).join(" ")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
            format!(
                "{} {}: {classes}",
                s["attr"].as_str().unwrap(),
                s["part"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        slots,
        [
            "children items: pkg.graph.DataType pkg/graph.py:16 pkg/graph.py:19, pkg.model.DataModel pkg/model.py:8",
            "many items: open",
            "table values: builtins.int pkg/graph.py:21, pkg.graph.DataType pkg/graph.py:20",
            "table [\"kind\"]: pkg.graph.DataType pkg/graph.py:20",
            "untyped items: open",
        ],
    );
    // A function that is no method lists none.
    assert!(report(&p, "pkg.graph.fill").get("slots").is_none());
    let (_, out, _) = p.heki(&["inspect", "pkg.graph.Reference.__init__"]);
    assert!(
        out.contains("slots\n  children items: pkg.graph.DataType (pkg/graph.py:16, pkg/graph.py:19), pkg.model.DataModel (pkg/model.py:8)\n  many items: values heki gives no class\n"),
        "{out}"
    );
}

/// What a store adds when its value has no class (a function), when one value takes two
/// stores, and when two files add classes to one holder (four classes are open).
#[test]
fn slots_join_self_typed_classless_and_repeated_stores() {
    let p = Project::new("inspect_slot_shapes");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/holder.py",
            r#"from typing import Self


class Holder:
    def __init__(self) -> None:
        self.selfs = []
        self.classless = []
        self.twice = []
        self.across = []

    def add(self, other: Self) -> None:
        self.selfs.append(other)
        self.classless.append(print)
        items = self.twice
        items.append(Holder())
        items.append(Holder())
"#,
        )
        .write(
            "pkg/one.py",
            "from pkg.holder import Holder\n\n\nclass A:\n    pass\n\n\nclass B:\n    pass\n\n\ndef fill(h: Holder) -> None:\n    h.across.append(A())\n    h.across.append(B())\n",
        )
        .write(
            "pkg/two.py",
            "from pkg.holder import Holder\n\n\nclass C:\n    pass\n\n\nclass D:\n    pass\n\n\ndef fill(h: Holder) -> None:\n    h.across.append(C())\n    h.across.append(D())\n",
        );
    let v = report(&p, "pkg.holder.Holder.__init__");
    let slots: Vec<String> = (v["slots"].as_array().unwrap().iter())
        .map(|s| {
            let classes = s["classes"].as_array().map_or_else(
                || "open".to_owned(),
                |cs| {
                    (cs.iter())
                        .map(|c| {
                            format!(
                                "{} {}",
                                c["class"].as_str().unwrap(),
                                strings(&c["sites"]).join(" ")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
            format!(
                "{} {}: {classes}",
                s["attr"].as_str().unwrap(),
                s["part"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        slots,
        [
            "across items: open",
            "classless items: open",
            "selfs items: pkg.holder.Holder pkg/holder.py:12",
            "twice items: pkg.holder.Holder pkg/holder.py:15 pkg/holder.py:16",
        ],
    );
}

/// An attribute whose type is a union of container kinds: a store valid for each kind adds to
/// the part of each.
/// The fields of a dataclass hold what the callers of its generated constructor pass: open. A
/// class variable is no field, so the classes stored into it count.
#[test]
fn slots_of_a_dataclass_are_open_except_its_class_variables() {
    let p = Project::new("inspect_slot_dataclass");
    p.write("pkg/__init__.py", "").write(
        "pkg/data.py",
        r#"from dataclasses import dataclass, field
from typing import Any, ClassVar


class A:
    pass


@dataclass
class Data:
    items: list[Any] = field(default_factory=list)
    registry: ClassVar[list[Any]] = []

    def add(self) -> None:
        self.items.append(A())
        self.registry.append(A())
"#,
    );
    let v = report(&p, "pkg.data.Data.add");
    let slots: Vec<String> = (v["slots"].as_array().unwrap().iter())
        .map(|s| format!("{} {} {}", s["attr"], s["part"], s["classes"]))
        .collect();
    let a = r#"[{"class":"pkg.data.A","sites":["pkg/data.py:16"]}]"#;
    assert_eq!(
        slots,
        [
            r#""items" "items" null"#.to_owned(),
            r#""items" "values" null"#.to_owned(),
            format!(r#""registry" "items" {a}"#),
        ]
    );
}

#[test]
fn slots_of_a_union_of_container_kinds_take_every_kind() {
    let p = Project::new("inspect_slot_union");
    p.write("pkg/__init__.py", "").write(
        "pkg/holder.py",
        r#"from typing import Any


class A:
    pass


class Holder:
    def __init__(self, data: dict[int, Any] | list[Any]) -> None:
        self.data = data

    def put(self) -> None:
        self.data[0] = A()
"#,
    );
    // The parameter's items are what the callers pass, `Any` here: the slot is open, whatever
    // `put` stores.
    let v = report(&p, "pkg.holder.Holder.__init__");
    let open: Vec<String> = (v["slots"].as_array().unwrap().iter())
        .map(|s| format!("{} {} {}", s["attr"], s["part"], s["classes"]))
        .collect();
    assert_eq!(open, [r#""data" "items" null"#, r#""data" "values" null"#]);
    p.write(
        "pkg/holder.py",
        r#"class A:
    pass


class Holder:
    def __init__(self, data: dict[int, A] | list[A]) -> None:
        self.data = data

    def put(self) -> None:
        self.data[0] = A()
"#,
    );
    let v = report(&p, "pkg.holder.Holder.__init__");
    let slots: Vec<String> = (v["slots"].as_array().unwrap().iter())
        .map(|s| format!("{} {} {}", s["attr"], s["part"], s["classes"]))
        .collect();
    // The binding counts the declared items, `put` stores another.
    let a = r#"[{"class":"pkg.holder.A","sites":["pkg/holder.py:7","pkg/holder.py:10"]}]"#;
    assert_eq!(
        slots,
        [
            format!(r#""data" "items" {a}"#),
            format!(r#""data" "values" {a}"#)
        ]
    );
}

/// Past 16 literal keys, a slot keeps the values of its further keys only as its values.
#[test]
fn slots_keep_at_most_sixteen_literal_keys() {
    let p = Project::new("inspect_slot_keys");
    let stores: String = (0..18)
        .map(|i| format!("        self.table[\"k{i:02}\"] = 1\n"))
        .collect();
    p.write("pkg/__init__.py", "").write(
        "pkg/table.py",
        &format!("class Table:\n    def __init__(self) -> None:\n        self.table = {{}}\n\n    def fill(self) -> None:\n{stores}"),
    );
    let v = report(&p, "pkg.table.Table.fill");
    let parts: Vec<&str> = (v["slots"].as_array().unwrap().iter())
        .map(|s| s["part"].as_str().unwrap())
        .collect();
    assert_eq!(parts.len(), 17, "{parts:?}");
    assert_eq!(parts[0], "values");
    assert_eq!(parts[16], "[\"k15\"]");
}

const AROUND_EFFECTS: &str = r#"import json
import warnings
from typing import Any

LOG: list[str] = []


class Bad(Exception):
    pass


def check(name: str) -> None:
    if name.endswith("?"):
        raise Bad(name)
    LOG.append(name)


def record(out: list[str], name: str) -> None:
    out.append(name)


def load(names: list[str], out: list[str]) -> None:
    record(out, "start")
    for name in names:
        check(name)
    warnings.warn("loaded")
    record(names, "end")


def parsed(text: str, out: list[str]) -> Any:
    out.append("parsing")
    value = json.loads(text)
    print("parsed")
    return value


def guarded(names: list[str], out: list[str]) -> None:
    try:
        load(names, out)
    except Bad:
        pass


def blind(code: str, name: str) -> None:
    exec(code)
    check(name)


class Holder:
    def __init__(self) -> None:
        self.items: list[str] = []
        self.seen: list[str] = []

    def add(self, name: str) -> None:
        self.items.append(name)
        check(name)
        self.seen.append(name)

    def run(self, name: str) -> None:
        self.add(name)

    def fill(self, name: str) -> None:
        load([name], self.seen)
"#;

const AROUND_ATTEMPTS: &str = r#"class Refused(Exception):
    pass


class Parser:
    def __init__(self, diagnostics: list[str]) -> None:
        self.diagnostics = diagnostics  # outlives the parser: the run's diagnostics
        self.models: list[str] = []

    def parse(self, names: list[str], *, strict: bool = True, quiet: bool = False) -> list[str]:
        for name in names:
            if name.startswith("x-") and not quiet:
                self.diagnostics.append(f"{name} is an extension")  # early: before a raise
            if strict and name.endswith("?"):
                raise Refused(name)
            self.models.append(name.rstrip("?"))
        if not quiet:
            self.diagnostics.append(f"{len(self.models)} models")  # late: only past every raise
        return self.models

    def parse_checked(self, names: list[str], *, strict: bool = True, quiet: bool = False) -> list[str]:
        """Every diagnostic comes before the first raise."""
        if not quiet:
            self.diagnostics.extend(f"{name} is an extension" for name in names if name.startswith("x-"))
            self.diagnostics.append(f"{len(names)} names")
        for name in names:
            if strict and name.endswith("?"):
                raise Refused(name)
            self.models.append(name.rstrip("?"))
        return self.models
"#;

/// Per class of the `raises` object, what may change before a raise of it and past one, each as
/// `names, self.<attr>, globals, output, open` in that order.
fn around(v: &Value) -> Vec<(String, String, String)> {
    let side = |s: &Value| {
        let mut names: Vec<String> = strings(&s["params"]);
        names.extend(
            strings(&s["self_attrs"])
                .into_iter()
                .map(|a| format!("self.{a}")),
        );
        for flag in ["globals", "output", "open"] {
            if s[flag].as_bool().unwrap() {
                names.push(flag.to_owned());
            }
        }
        names.join(", ")
    };
    (v["raises"]["classes"].as_array().unwrap().iter())
        .map(|c| {
            let class = c["class"].as_str().unwrap().to_owned();
            (class, side(&c["before"]), side(&c["after"]))
        })
        .collect()
}

/// The effects around raises: per class, what outlives the call and may change before a raise
/// of it, and what lies past one on the way the call would have gone on. A raise skips what its
/// block would have gone on to, a call that may raise adds its callees' sides mapped through
/// the arguments it binds (a parameter, an attribute of `self`, the receiver `self`), a change of
/// an object the caller made itself does not outlive it, a clause taking the class drops it, and
/// a call heki cannot resolve leaves both sides open.
#[test]
fn raises_list_the_effects_before_and_past_each_raise() {
    let p = Project::new("inspect_raise_effects");
    p.write("pkg/__init__.py", "")
        .write("pkg/fx.py", AROUND_EFFECTS)
        .write("pkg/attempts.py", AROUND_ATTEMPTS);
    let bad = |before: &str, after: &str| {
        vec![("pkg.fx.Bad".to_owned(), before.to_owned(), after.to_owned())]
    };
    assert_eq!(around(&report(&p, "pkg.fx.check")), bad("", "globals"));
    assert_eq!(
        around(&report(&p, "pkg.fx.load")),
        bad("out, globals", "names, globals, output")
    );
    assert_eq!(
        around(&report(&p, "pkg.fx.parsed")),
        [(
            "json.JSONDecodeError".to_owned(),
            "out".to_owned(),
            "output".to_owned()
        )]
    );
    assert_eq!(around(&report(&p, "pkg.fx.guarded")), []);
    assert_eq!(
        around(&report(&p, "pkg.fx.blind")),
        bad("open", "globals, open")
    );
    let add = bad("self, self.items", "self, self.seen, globals");
    assert_eq!(around(&report(&p, "pkg.fx.Holder.add")), add);
    assert_eq!(around(&report(&p, "pkg.fx.Holder.run")), add);
    assert_eq!(
        around(&report(&p, "pkg.fx.Holder.fill")),
        bad("self, self.seen, globals", "globals, output")
    );
    // Every diagnostic of `parse_checked` comes before the loop that raises: none lies past it.
    let refused = |after: &str| {
        vec![(
            "pkg.attempts.Refused".to_owned(),
            "self, self.diagnostics, self.models".to_owned(),
            after.to_owned(),
        )]
    };
    let parse = report(&p, "pkg.attempts.Parser.parse");
    assert_eq!(
        around(&parse),
        refused("self, self.diagnostics, self.models")
    );
    let checked = report(&p, "pkg.attempts.Parser.parse_checked");
    assert_eq!(around(&checked), refused("self, self.models"));
    let (code, text, err) = p.heki(&["inspect", "pkg.attempts.Parser.parse_checked"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        text.contains(concat!(
            "  pkg.attempts.Refused before: changes self, self.diagnostics, self.models\n",
            "  pkg.attempts.Refused after: changes self, self.models\n"
        )),
        "{text}"
    );
}

const SKIPPED_PAST_BLOCKS: &str = r#"import contextlib


def _check(flag):
    if flag:
        raise ValueError()


def call_in_try(flag, out, xs):
    try:
        _check(flag)
        out.append("done")
    finally:
        xs.clear()


def nested_if(flag, other, out):
    if flag:
        if other:
            pass
        raise ValueError()
    out.append("done")


def nested_else(flag, other, out, xs):
    if flag:
        if other:
            xs.append(1)
        else:
            xs.append(2)
        raise ValueError()
    out.append("done")


def matched(kind, other, out):
    match kind:
        case 1:
            if other:
                pass
            raise ValueError()
        case _:
            pass
    out.append("done")


def in_try(flag, other, out):
    if flag:
        try:
            if other:
                pass
            raise ValueError()
        except KeyError:
            pass
    out.append("done")


def in_with(flag, other, out):
    if flag:
        with contextlib.suppress(KeyError):
            if other:
                pass
            raise ValueError()
    out.append("done")


def suppressed(other, out):
    with contextlib.suppress(KeyError):
        if other:
            pass
        raise ValueError()
    out.append("done")


def loop_break(items, other, out):
    for item in items:
        if item:
            if other:
                break
            raise ValueError()
        out.append(item)


def loop_continue(items, other, out):
    for item in items:
        if item:
            if other:
                continue
            raise ValueError()
        out.append(item)


def loop_body_ends(flag, other, out):
    while flag:
        if other:
            pass
        raise ValueError()
    out.append("done")


def other_arm(flag, out, xs):
    if flag:
        raise ValueError()
    else:
        xs.append(1)
    out.append("done")
"#;

/// A `raise` skips what its block would have gone on to through every construct around it, also
/// past blocks that lead only to it: the code after an `if`, a `match`, a `try` or a `with` whose
/// body raises after a nested `if`, and the rest of a loop's body past a `break` or `continue`.
/// What only another arm runs is not skipped.
#[test]
fn a_raise_skips_the_code_past_the_constructs_around_it() {
    let p = Project::new("inspect_raise_effects_skipped");
    p.write("pkg/__init__.py", "")
        .write("pkg/skip.py", SKIPPED_PAST_BLOCKS);
    let sides = |before: &str, after: &str| {
        vec![(
            "builtins.ValueError".to_owned(),
            before.to_owned(),
            after.to_owned(),
        )]
    };
    let mut got = Vec::new();
    for name in [
        "nested_if",
        "nested_else",
        "matched",
        "in_try",
        "in_with",
        "suppressed",
        "loop_break",
        "loop_continue",
        "loop_body_ends",
        "other_arm",
        "call_in_try",
    ] {
        got.push((name, around(&report(&p, &format!("pkg.skip.{name}")))));
    }
    // A method call on an untyped parameter is a call heki cannot resolve: open where it runs.
    let want = vec![
        ("nested_if", sides("", "out, open")),
        ("nested_else", sides("xs, open", "out, open")),
        ("matched", sides("", "out, open")),
        ("in_try", sides("", "out, open")),
        ("in_with", sides("", "out, open")),
        ("suppressed", sides("", "out, open")),
        ("loop_break", sides("out, open", "out, open")),
        ("loop_continue", sides("out, open", "out, open")),
        ("loop_body_ends", sides("", "out, open")),
        ("other_arm", sides("", "out, open")),
        ("call_in_try", sides("", "out, open")),
    ];
    assert_eq!(got, want);
}

/// What heki cannot see sits where it runs. A project function the configuration declares as
/// writing to the output may write anywhere in its body: the output is on both sides of its
/// raise, and of its caller's. A call heki cannot resolve is open only on the side it is on, and
/// a raise of a value of no class heki knows leaves what a call of its function changes known.
#[test]
fn a_declared_output_is_on_both_sides_of_the_raises() {
    let p = Project::new("inspect_raise_effects_declared");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"pkg.fx.announce\"\neffects = [\"output\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/fx.py", DECLARED_AROUND);
    let sides = |before: &str, after: &str| {
        vec![(
            "builtins.ValueError".to_owned(),
            before.to_owned(),
            after.to_owned(),
        )]
    };
    assert_eq!(
        around(&report(&p, "pkg.fx.announce")),
        sides("output", "output")
    );
    assert_eq!(
        around(&report(&p, "pkg.fx.greet")),
        sides("output", "output")
    );
    assert_eq!(around(&report(&p, "pkg.fx.relay")), sides("", "open"));
    assert_eq!(around(&report(&p, "pkg.fx.retry")), sides("", ""));
}

const DECLARED_AROUND: &str = r#"def announce(name: str) -> None:
    if not name:
        raise ValueError(name)


def greet(name: str) -> None:
    announce(name)


def relay(handler, name: str) -> None:
    if not name:
        raise ValueError(name)
    handler(name)


def fail(err) -> None:
    raise err


def retry(err, name: str) -> None:
    if not name:
        raise ValueError(name)
    fail(err)
"#;

/// A `finally` body runs however its `try` is left, also when a raise in the `try` (its body, a
/// clause) leaves it: a raise skips none of it, in the copy for normal completion or for a
/// `return`, nested or not, and a call that may raise neither. What a raise in the body itself
/// skips of the rest of it, and the body of a `try` after the raise, are skipped, and so is the
/// body a later iteration of a loop would run.
#[test]
fn a_raise_skips_no_finally_body_it_runs_on_its_way_out() {
    let p = Project::new("inspect_raise_effects_cleanup");
    p.write("pkg/__init__.py", "")
        .write("pkg/cleanup.py", CLEANUP_ON_RAISE);
    let mut got = Vec::new();
    for name in [
        "finally_prints",
        "finally_changes",
        "nested_finally",
        "call_in_try",
        "finally_on_return",
        "in_handler",
        "in_loop",
        "later_try",
        "in_finally_body",
    ] {
        got.push((name, around(&report(&p, &format!("pkg.cleanup.{name}")))));
    }
    let sides = |before: &str, after: &str| {
        vec![(
            "builtins.ValueError".to_owned(),
            before.to_owned(),
            after.to_owned(),
        )]
    };
    let want = vec![
        ("finally_prints", sides("", "")),
        ("finally_changes", sides("", "ys")),
        ("nested_finally", sides("", "")),
        ("call_in_try", sides("", "")),
        ("finally_on_return", sides("", "ys")),
        ("in_handler", sides("", "")),
        ("in_loop", sides("xs", "xs")),
        ("later_try", sides("", "xs")),
        ("in_finally_body", sides("", "xs")),
    ];
    assert_eq!(got, want);
}

/// A raise in a `try` in a loop runs the `finally` body once as it leaves, and skips the later
/// iterations, their copies of the body included: the way back to the header of a loop around
/// the `try` (the back edge, a `continue`) starts a later iteration. A loop inside the `try`
/// starts none, and a `break` leaves the loop.
#[test]
fn a_raise_in_a_loop_skips_the_finally_body_of_the_later_iterations() {
    let p = Project::new("inspect_raise_effects_loop_cleanup");
    p.write("pkg/__init__.py", "")
        .write("pkg/loops.py", CLEANUP_IN_LOOPS);
    let mut got = Vec::new();
    for name in [
        "for_loop",
        "while_loop",
        "while_true",
        "in_handler",
        "nested_loops",
        "loop_in_try",
        "try_around_loop",
        "may_break",
        "always_break",
        "with_continue",
        "no_loop",
    ] {
        got.push((name, around(&report(&p, &format!("pkg.loops.{name}")))));
    }
    let sides = |before: &str, after: &str| {
        vec![(
            "builtins.ValueError".to_owned(),
            before.to_owned(),
            after.to_owned(),
        )]
    };
    let want = vec![
        ("for_loop", sides("output", "output")),
        ("while_loop", sides("xs", "xs")),
        ("while_true", sides("xs", "xs")),
        ("in_handler", sides("xs", "xs")),
        ("nested_loops", sides("xs", "xs")),
        ("loop_in_try", sides("xs", "xs")),
        ("try_around_loop", sides("ys", "ys")),
        ("may_break", sides("xs", "xs")),
        ("always_break", sides("", "")),
        ("with_continue", sides("output", "output")),
        ("no_loop", sides("", "")),
    ];
    assert_eq!(got, want);
}

const CLEANUP_IN_LOOPS: &str = r#"def lookup(flag: bool) -> None:
    if flag:
        raise KeyError()


def for_loop(items: list[int]) -> None:
    for item in items:
        try:
            if item:
                raise ValueError()
        finally:
            print(item)


def while_loop(n: int, xs: list[int]) -> None:
    while n:
        n -= 1
        try:
            if n == 3:
                raise ValueError()
        finally:
            xs.append(n)


def while_true(xs: list[int]) -> None:
    while True:
        try:
            if len(xs) > 3:
                raise ValueError()
        finally:
            xs.append(1)


def in_handler(items: list[int], xs: list[int]) -> None:
    for item in items:
        try:
            try:
                lookup(item > 0)
            except KeyError:
                raise ValueError()
        finally:
            xs.append(item)


def nested_loops(rows: list[list[int]], xs: list[int]) -> None:
    for row in rows:
        for item in row:
            try:
                if item:
                    raise ValueError()
            finally:
                xs.append(item)


def loop_in_try(items: list[int], xs: list[int], ys: list[int]) -> None:
    try:
        for item in items:
            try:
                if item:
                    raise ValueError()
            finally:
                xs.append(item)
    finally:
        ys.append(1)


def try_around_loop(items: list[int], xs: list[int], ys: list[int]) -> None:
    try:
        for item in items:
            if item:
                raise ValueError()
            ys.append(item)
    finally:
        xs.append(1)


def may_break(items: list[int], xs: list[int]) -> None:
    for item in items:
        try:
            if item > 1:
                raise ValueError()
            if item:
                break
        finally:
            xs.append(item)


def always_break(items: list[int], xs: list[int]) -> None:
    for item in items:
        try:
            if item:
                raise ValueError()
            break
        finally:
            xs.append(item)


def with_continue(items: list[int], xs: list[int]) -> None:
    for item in items:
        try:
            if item:
                raise ValueError()
            continue
        finally:
            print(item)


def no_loop(flag: bool, xs: list[int]) -> None:
    try:
        if flag:
            raise ValueError()
    finally:
        print(flag)
"#;

/// A callee's change of an argument is the caller's change of what it passes: a module global
/// it hands (directly or through another call), both for the call's own effects and around the
/// callee's raises. A shallow copy (`xs.copy()`, `list(xs)`, `xs[:]`, `copy.copy(xs)`) shares
/// only what lies below its top level: an append to the copy leaves `xs` as it was, a change of
/// an item of the copy changes `xs`'s item.
#[test]
fn a_raise_maps_handed_globals_and_shallow_copies_like_the_call() {
    let p = Project::new("inspect_raise_effects_handed");
    p.write("pkg/__init__.py", "")
        .write("pkg/handed.py", HANDED_AROUND);
    let mut got = Vec::new();
    for name in [
        "relay",
        "direct",
        "through_two",
        "then_fails",
        "by_copy",
        "by_list",
        "by_slice",
        "by_copy_copy",
        "below_copy",
        "copy_then_fails",
    ] {
        got.push((name, around(&report(&p, &format!("pkg.handed.{name}")))));
    }
    let side = |class: &str, before: &str| {
        (
            format!("builtins.{class}"),
            before.to_owned(),
            String::new(),
        )
    };
    let want = vec![
        ("relay", vec![side("ValueError", "ys")]),
        ("direct", vec![side("ValueError", "globals")]),
        ("through_two", vec![side("ValueError", "globals")]),
        (
            "then_fails",
            vec![side("KeyError", "globals"), side("ValueError", "globals")],
        ),
        ("by_copy", vec![side("ValueError", "")]),
        ("by_list", vec![side("ValueError", "")]),
        ("by_slice", vec![side("ValueError", "")]),
        ("by_copy_copy", vec![side("ValueError", "")]),
        ("below_copy", vec![side("ValueError", "xs")]),
        (
            "copy_then_fails",
            vec![side("KeyError", ""), side("ValueError", "")],
        ),
    ];
    assert_eq!(got, want);
}

const CLEANUP_ON_RAISE: &str = r#"def fail(flag: bool) -> None:
    if flag:
        raise ValueError()


def finally_prints(flag: bool) -> None:
    try:
        if flag:
            raise ValueError()
    finally:
        print("cleanup")


def finally_changes(flag: bool, xs: list[int], ys: list[int]) -> None:
    try:
        if flag:
            raise ValueError()
        ys.append(1)
    finally:
        xs.append(1)


def nested_finally(flag: bool, xs: list[int], ys: list[int]) -> None:
    try:
        try:
            if flag:
                raise ValueError()
        finally:
            xs.append(1)
    finally:
        ys.append(1)


def call_in_try(flag: bool, xs: list[int]) -> None:
    try:
        fail(flag)
    finally:
        xs.append(1)


def later_try(flag: bool, xs: list[int]) -> None:
    if flag:
        raise ValueError()
    try:
        pass
    finally:
        xs.append(1)


def in_finally_body(flag: bool, xs: list[int]) -> None:
    try:
        pass
    finally:
        if flag:
            raise ValueError()
        xs.append(1)


def finally_on_return(flag: bool, xs: list[int], ys: list[int]) -> None:
    try:
        if flag:
            raise ValueError()
        ys.append(1)
        return
    finally:
        xs.append(1)


def in_handler(flag: bool, xs: list[int]) -> None:
    try:
        try:
            fail(flag)
        except KeyError:
            raise ValueError()
    finally:
        xs.append(1)


def in_loop(items: list[int], xs: list[int]) -> None:
    for item in items:
        try:
            if item:
                raise ValueError()
        finally:
            xs.append(item)
"#;

const HANDED_AROUND: &str = r#"import copy

SEEN: list[int] = []


def note(xs: list[int], flag: bool) -> None:
    xs.append(1)
    if flag:
        raise ValueError()


def relay(ys: list[int], flag: bool) -> None:
    note(ys, flag)


def direct(flag: bool) -> None:
    note(SEEN, flag)


def through_two(flag: bool) -> None:
    relay(SEEN, flag)


def note_below(xs: list[list[int]], flag: bool) -> None:
    xs[0].append(1)
    if flag:
        raise ValueError()


def by_copy(xs: list[int], flag: bool) -> None:
    note(xs.copy(), flag)


def by_list(xs: list[int], flag: bool) -> None:
    note(list(xs), flag)


def by_slice(xs: list[int], flag: bool) -> None:
    note(xs[:], flag)


def by_copy_copy(xs: list[int], flag: bool) -> None:
    note(copy.copy(xs), flag)


def below_copy(xs: list[list[int]], flag: bool) -> None:
    note_below(xs.copy(), flag)


def then_fails(flag: bool) -> None:
    note(SEEN, False)
    if flag:
        raise KeyError()


def copy_then_fails(xs: list[int], flag: bool) -> None:
    note(xs.copy(), False)
    if flag:
        raise KeyError()
"#;

#[test]
fn a_caller_unpacking_the_result_is_one_row_naming_both_uses() {
    let p = Project::new("inspect_callers_unpack");
    p.write(
        "m.py",
        "import subprocess\n\n\ndef _start(module):\n    process = subprocess.Popen([module])\n    lines = []\n    return process, lines\n\n\ndef watch():\n    process, lines = _start(\"pkg\")\n    return process, lines\n",
    );
    let r = report(&p, "_start");
    assert_eq!(r["callers"]["count"], 1);
    assert_eq!(
        strings(&r["callers"]["entries"][0]["roles"]),
        ["call", "iterate"]
    );
}

/// The write, move and delete calls of files and paths raise what the read calls raise, and an
/// `OSError` for the rest of the failures of the disk.
#[test]
fn the_write_calls_of_files_and_paths_raise_like_the_reads() {
    let p = Project::new("inspect_raises_writes");
    p.write(
        "m.py",
        "import os\nimport shutil\nfrom pathlib import Path\n\n\ndef publish(target: Path, text: str) -> None:\n    staged = target.with_name(f\".{target.name}.staged\")\n    staged.write_text(text, encoding=\"utf-8\")\n    os.replace(staged, target)\n\n\ndef clear(target: Path, other: str) -> None:\n    target.unlink()\n    target.rename(other)\n    os.remove(other)\n    shutil.rmtree(other)\n\n\ndef moved(source: str, other: str) -> None:\n    shutil.move(source, other)\n",
    );
    let publish = report(&p, "publish");
    assert_eq!(
        class_names(&publish),
        [
            "builtins.FileNotFoundError",
            "builtins.IsADirectoryError",
            "builtins.OSError",
            "builtins.PermissionError"
        ]
    );
    let ways = &raised(&publish)[0].1;
    assert_eq!(
        ways.iter().map(|w| (w.1, w.2.as_str())).collect::<Vec<_>>(),
        [(8, "pathlib.Path.write_text"), (9, "os.replace")]
    );
    let clear = report(&p, "clear");
    assert_eq!(
        class_names(&clear),
        [
            "builtins.FileNotFoundError",
            "builtins.OSError",
            "builtins.PermissionError"
        ]
    );
    assert_eq!(
        raised(&clear)[0]
            .1
            .iter()
            .map(|w| w.2.as_str())
            .collect::<Vec<_>>(),
        [
            "pathlib.Path.unlink",
            "pathlib.Path.rename",
            "os.remove",
            "shutil.rmtree"
        ]
    );
    assert_eq!(
        class_names(&report(&p, "moved")),
        [
            "builtins.FileNotFoundError",
            "builtins.OSError",
            "builtins.PermissionError"
        ]
    );
}

#[test]
fn two_calls_on_one_line_stay_two_rows() {
    let p = Project::new("inspect_callers_one_line");
    p.write(
        "m.py",
        "def parse(value):\n    return int(value)\n\n\ndef ports(values, default):\n    return [parse(v) for v in values] or [parse(default)]\n",
    );
    let r = report(&p, "parse");
    assert_eq!(r["callers"]["count"], 2);
    let loops: Vec<bool> = (r["callers"]["entries"].as_array().unwrap().iter())
        .map(|c| c["in_loop"].as_bool().unwrap())
        .collect();
    assert_eq!(loops, [true, false]);
}

const MONKEYPATCH_UNDO: &str = r#"import sys


def test_delitem_absent(tmp_path, monkeypatch):
    monkeypatch.syspath_prepend(str(tmp_path))
    monkeypatch.delitem(sys.modules, "toy_pets", raising=False)
    monkeypatch.setitem(sys.modules, "toy_other", None)
    monkeypatch.delitem(sys.modules, "toy_other")


def test_environment_and_attributes(tmp_path, monkeypatch):
    monkeypatch.setenv("TOY_HOME", "x")
    monkeypatch.delenv("TOY_GONE", raising=False)
    monkeypatch.setattr("os.getcwd", None)
    monkeypatch.delattr("os.getcwd", raising=False)
    monkeypatch.chdir(tmp_path)


def test_scope(monkeypatch):
    with monkeypatch.context() as m:
        m.setattr("os.getcwd", None)


def plain(d):
    d.setitem("a", 1)
"#;

/// A call of a `MonkeyPatch` row says what pytest undoes of it: the old value always, only when
/// the name is present (a delete with `raising=False`), the whole container, or the scope's calls.
#[test]
fn a_monkeypatch_call_names_what_pytest_undoes_of_it() {
    let p = Project::new("inspect_monkeypatch_undo");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"toy\"\nversion = \"0\"\ndependencies = [\"pytest\"]\n",
    )
    .write("test_leaks.py", MONKEYPATCH_UNDO);
    let rows = |symbol: &str| -> Vec<(u64, String, Value, Value, String, bool)> {
        let r = report(&p, symbol);
        (r["patches"].as_array().cloned().unwrap_or_default().iter())
            .map(|r| {
                (
                    r["at"]["line"].as_u64().unwrap(),
                    r["call"]
                        .as_str()
                        .unwrap()
                        .rsplit('.')
                        .next()
                        .unwrap()
                        .to_owned(),
                    r["target"].clone(),
                    r["key"].clone(),
                    r["undo"].as_str().unwrap().to_owned(),
                    r["raising_false"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let row = |line, call: &str, target: Value, key: Value, undo: &str, raising| {
        (line, call.to_owned(), target, key, undo.to_owned(), raising)
    };
    assert_eq!(
        rows("test_delitem_absent"),
        [
            row(
                5,
                "syspath_prepend",
                json!("sys.path"),
                json!(null),
                "whole",
                false
            ),
            row(
                6,
                "delitem",
                json!("sys.modules"),
                json!("toy_pets"),
                "if-present",
                true
            ),
            row(
                7,
                "setitem",
                json!("sys.modules"),
                json!("toy_other"),
                "old-value",
                false
            ),
            row(
                8,
                "delitem",
                json!("sys.modules"),
                json!("toy_other"),
                "if-present",
                false
            ),
        ]
    );
    assert_eq!(
        rows("test_environment_and_attributes"),
        [
            row(
                12,
                "setenv",
                json!("os.environ"),
                json!("TOY_HOME"),
                "old-value",
                false
            ),
            row(
                13,
                "delenv",
                json!("os.environ"),
                json!("TOY_GONE"),
                "if-present",
                true
            ),
            row(
                14,
                "setattr",
                json!("os"),
                json!("getcwd"),
                "old-value",
                false
            ),
            row(
                15,
                "delattr",
                json!("os"),
                json!("getcwd"),
                "if-present",
                true
            ),
            row(16, "chdir", json!("cwd"), json!(null), "old-value", false),
        ]
    );
    let scope = rows("test_scope");
    assert_eq!(scope.len(), 1);
    assert_eq!(scope[0].1, "context");
    assert_eq!(scope[0].4, "scope");
    // A function that holds no `MonkeyPatch` has none.
    assert_eq!(report(&p, "plain").get("patches"), None);
    let (_, text, _) = p.heki(&["inspect", "test_delitem_absent"]);
    assert!(
        text.contains("delitem(sys.modules, \"toy_pets\", raising=False)  undo: only if present"),
        "{text}"
    );
    assert!(
        text.contains("syspath_prepend(sys.path)  undo: the whole container"),
        "{text}"
    );
    let (_, text, _) = p.heki(&["inspect", "test_scope"]);
    assert!(
        text.contains("context()  undo: every call on its object"),
        "{text}"
    );
}
