//! `read-owners` and `write-owners` targets naming the names of a module's namespace
//! (`pkg.api:LIMIT`, `pkg.api:*`) and names outside the project (`sys.stdin`,
//! `sys.modules["pkg.*"]`, `pathlib.Path.*`), end to end through the real binary. An access
//! through the module object is judged at that module, an import of the name at the module
//! defining it; the module's own body binding a name defines it, and a function storing it
//! under `global` writes it.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, function, target, how)` of a diagnostic.
type Found = (u64, String, String, String, String);

/// Every diagnostic ([`Found`]), sorted, and the warnings.
fn found(p: &Project) -> (Vec<Found>, String) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let quoted: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
            let how = message
                .split_once(" (")
                .and_then(|(_, rest)| rest.split_once(')'))
                .map_or("", |(how, _)| how);
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                quoted[0].to_owned(),
                quoted[1].to_owned(),
                how.to_owned(),
            )
        })
        .collect();
    out.sort();
    (out, stderr)
}

fn at(line: u64, code: &str, func: &str, target: &str, how: &str) -> Found {
    (
        line,
        code.to_owned(),
        func.to_owned(),
        target.to_owned(),
        how.to_owned(),
    )
}

const API: &str = r#"LIMIT = 10


def run():
    return LIMIT


def install(f):
    global run
    run = f


def reset():
    global run
    del run


LIMIT = 20
"#;

fn api_project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"m1\"\nversion = \"0\"\nrequires-python = \">=3.11\"\n\n{contracts}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", API)
    .write("tests/__init__.py", "");
    p
}

/// Every read form of #740 is a read of `pkg.api:LIMIT`, through the module object, an alias
/// of it, its namespace, or an import of the name and its uses; an instance's attribute of the
/// same name, a call of a name, and the module's own code are none.
#[test]
fn module_names_are_read_through_the_module_and_imports() {
    let p = api_project(
        "namespace_reads",
        r#"[tool.heki.lint]
select = ["MUT203"]

[[tool.heki.read-owners]]
name = "limit"
targets = ["pkg.api:LIMIT", "pkg.api:run"]
forbidden-readers = ["tests.*"]
"#,
    );
    p.write(
        "tests/test_a.py",
        r#"import pkg.api
import pkg.api as a
from pkg.api import LIMIT


class Box:
    LIMIT = 1


def test_reads():
    x = pkg.api.LIMIT
    y = getattr(pkg.api, "LIMIT")
    z = vars(pkg.api)["LIMIT"]
    w = a.LIMIT
    return x, y, z, w, LIMIT


def test_not_reads(box: Box):
    pkg.api.run()
    return box.LIMIT
"#,
    );
    let (diags, warnings) = found(&p);
    let read = |line, func, how| at(line, "MUT203", func, "pkg.api:LIMIT", how);
    assert_eq!(
        diags,
        vec![
            read(3, "<module>", "through an import"),
            read(11, "test_reads", "by attribute"),
            read(12, "test_reads", "with `getattr`"),
            read(13, "test_reads", "as a `__dict__` item"),
            read(14, "test_reads", "by attribute"),
            read(15, "test_reads", "through an import"),
        ]
    );
    assert!(!warnings.contains("pkg.api:"), "{warnings}");
}

/// A function binding and deleting a local of the imported name's spelling reads nothing the
/// import binds, nor does a class body deleting its own binding; a class body reading the name
/// before it binds its own falls back to the module's, the import's. A character class glob
/// names the name as a written-out name does.
#[test]
fn only_loads_of_the_imported_binding_read_it() {
    let p = api_project(
        "namespace_local_names",
        r#"[tool.heki.lint]
select = ["MUT203"]

[[tool.heki.read-owners]]
name = "limit"
targets = ["pkg.api:LIMI[A-Z]"]
forbidden-readers = ["tests.*"]
"#,
    );
    p.write(
        "tests/test_b.py",
        r#"from pkg.api import LIMIT


def test_local():
    LIMIT = 0
    del LIMIT


class Own:
    LIMIT = 0
    del LIMIT


class Falls:
    x = LIMIT
    LIMIT = 1
"#,
    );
    let (diags, warnings) = found(&p);
    let read = |line, func, how| at(line, "MUT203", func, "pkg.api.LIMIT", how);
    assert_eq!(
        diags,
        vec![
            read(1, "<module>", "through an import"),
            read(15, "<module>", "through an import"),
        ]
    );
    assert!(!warnings.contains("pkg.api:"), "{warnings}");
}

/// Every write form of #740 writes `pkg.api:run`, also through `import pkg.api as a`; a store
/// under `global` in a function of the module writes it, unless the contract allows the
/// function; the module body rebinding its own name defines it.
#[test]
fn module_names_are_written_through_the_module_and_global() {
    let p = api_project(
        "namespace_writes",
        r#"[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "run"
targets = ["pkg.api:run", "pkg.api:LIMIT"]
allowed-writers = ["pkg.api.install"]
"#,
    );
    p.write(
        "tests/test_b.py",
        r#"import pkg.api
import pkg.api as a


class Box:
    run = None


def test_writes(f, box: Box):
    pkg.api.run = f
    del pkg.api.run
    setattr(pkg.api, "run", f)
    delattr(a, "run")
    vars(pkg.api)["run"] = f
    box.run = f


def _patch(f):
    a.run = f


def test_through_helper(f):
    _patch(f)
"#,
    );
    let (diags, _) = found(&p);
    let write = |line, func, how| at(line, "MUT201", func, "pkg.api:run", how);
    assert_eq!(
        diags,
        vec![
            write(10, "test_writes", "by attribute"),
            write(11, "test_writes", "by deleting the attribute"),
            write(12, "test_writes", "with `setattr`"),
            write(13, "test_writes", "by deleting the attribute"),
            write(14, "test_writes", "as a `__dict__` item"),
            write(15, "reset", "under `global`"),
            write(23, "test_through_helper", "by attribute"),
        ]
    );
}

/// #737: writes of names outside the project by full name: a module attribute, the entries of
/// `sys.modules` under a key glob, and a class attribute outside the project; another key, an
/// instance of the class, and a name no target names are none.
#[test]
fn names_outside_the_project_are_written() {
    let p = Project::new("outside_writes");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "m1"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "no-global-writes"
targets = ["sys.stdin", 'sys.modules["pkg.*"]', "pathlib.Path.*"]
forbidden-writers = ["tests.*"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/boot.py",
        r#"import sys


def install(stream):
    sys.stdin = stream
"#,
    )
    .write("tests/__init__.py", "")
    .write(
        "tests/test_c.py",
        r#"import io
import pathlib
import sys

KEY = "pkg.api"


def test_outside(m):
    sys.stdin = io.StringIO("x")
    del sys.stdin
    setattr(sys, "stdin", None)
    sys.modules["pkg.api"] = m
    del sys.modules[KEY]
    sys.modules["other"] = m
    pathlib.Path.home = lambda: None
    sys.stdout = None
    path = pathlib.Path("x")
    path.home = None
"#,
    );
    let (diags, warnings) = found(&p);
    assert_eq!(
        diags,
        vec![
            at(9, "MUT201", "test_outside", "sys.stdin", "by attribute"),
            at(
                10,
                "MUT201",
                "test_outside",
                "sys.stdin",
                "by deleting the attribute"
            ),
            at(11, "MUT201", "test_outside", "sys.stdin", "with `setattr`"),
            at(
                12,
                "MUT201",
                "test_outside",
                "sys.modules[\"pkg.*\"]",
                "in place"
            ),
            at(
                13,
                "MUT201",
                "test_outside",
                "sys.modules[\"pkg.*\"]",
                "in place"
            ),
            at(
                15,
                "MUT201",
                "test_outside",
                "pathlib.Path.home",
                "by attribute"
            ),
        ]
    );
    assert!(!warnings.contains("names no"), "{warnings}");
}

/// With `unresolved = "report"`, a written-out name of a namespace target counts on an object
/// of unknown class (`MUT205`, `MUT206`), and a glob naming only a module's names matches none
/// there.
#[test]
fn an_untyped_receiver_is_unresolved() {
    let p = api_project(
        "namespace_unresolved",
        r#"[tool.heki.lint]
select = ["MUT201", "MUT203", "MUT205", "MUT206"]

[[tool.heki.write-owners]]
name = "run"
targets = ["pkg.api:run"]
forbidden-writers = ["tests.*"]
unresolved = "report"

[[tool.heki.read-owners]]
name = "limit"
targets = ["pkg.api:LIMIT", "pkg.api:*"]
forbidden-readers = ["tests.*"]
unresolved = "report"
"#,
    );
    p.write(
        "tests/test_d.py",
        r#"import pkg.api


def test_untyped(m, g):
    m.run = g
    m.other = g
    return m.LIMIT, m.something


def test_glob():
    return pkg.api.run
"#,
    );
    let (diags, _) = found(&p);
    let codes: Vec<(u64, &str)> = diags.iter().map(|d| (d.0, d.1.as_str())).collect();
    assert_eq!(codes, vec![(5, "MUT205"), (7, "MUT206"), (11, "MUT203")]);
    assert_eq!(diags[2].3, "pkg.api.run");
}

/// `delattr` with a constant name deletes the attribute, as `del obj.attr` does, for a class
/// target too.
#[test]
fn delattr_writes_a_class_attribute() {
    let p = Project::new("delattr_class_target");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "m1"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "box"
targets = ["Box.run"]
allowed-writers = ["Box.*"]
"#,
    )
    .write(
        "pkg.py",
        r#"class Box:
    def __init__(self):
        self.run = None


def clear(box: Box):
    delattr(box, "run")
"#,
    );
    let (diags, _) = found(&p);
    assert_eq!(
        diags,
        vec![at(
            7,
            "MUT201",
            "clear",
            "Box.run",
            "by deleting the attribute"
        )]
    );
}

/// A namespace target naming no name the module binds, and one naming no project module, are
/// unmatched entries; a submodule bound on its package is a name of it.
#[test]
fn unmatched_namespace_targets_are_warned() {
    let p = api_project(
        "namespace_unmatched",
        r#"[tool.heki.lint]
select = ["MUT201", "MUT203"]

[[tool.heki.read-owners]]
name = "limit"
targets = ["pkg.api:LIMT", "pkg.nowhere:LIMIT", "pkg:api", "pkg.api:LIMIT"]
forbidden-readers = ["tests.*"]
"#,
    );
    let (_, warnings) = found(&p);
    assert!(warnings.contains("`pkg.api:LIMT`"), "{warnings}");
    assert!(warnings.contains("`pkg.api:LIMIT` exists"), "{warnings}");
    assert!(warnings.contains("`pkg.nowhere:LIMIT`"), "{warnings}");
    assert!(!warnings.contains("`pkg:api`"), "{warnings}");
    assert!(!warnings.contains("`pkg.api:LIMIT` names"), "{warnings}");
}
