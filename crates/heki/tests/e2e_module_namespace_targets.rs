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

/// Every read form of a name is a read of `pkg.api:LIMIT`, through the module object, an alias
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
            read(15, "Falls", "through an import"),
        ]
    );
    assert!(!warnings.contains("pkg.api:"), "{warnings}");
}

/// Every write form of a name writes `pkg.api:run`, also through `import pkg.api as a`; a store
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

const REGISTRY: &str = r#"HANDLERS = []
TABLE = {}
HANDLERS.append(print)


def register(f):
    HANDLERS.append(f)


def install(f):
    HANDLERS.append(f)


def extend(fs):
    global HANDLERS
    HANDLERS += fs
"#;

/// A change in place of the container a name holds writes the name, as a `Class.attr` target
/// counts the changes of the container the attribute holds: through the module object or an
/// alias of the container, through a name an import binds, and in a function of the module, one
/// rebinding the name under `global` reported once. The module body changing its own name's
/// container defines it, a read changes nothing, and the contract allows its writer.
#[test]
fn module_names_are_written_in_place() {
    let p = api_project(
        "namespace_in_place",
        r#"[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "registry"
targets = ["pkg.registry:HANDLERS", "pkg.registry:TABLE"]
allowed-writers = ["pkg.registry.install"]
"#,
    );
    p.write("pkg/registry.py", REGISTRY).write(
        "tests/test_c.py",
        r#"import pkg.registry
import pkg.registry as r
from pkg.registry import HANDLERS, TABLE


def test_changes(f):
    pkg.registry.HANDLERS.append(f)
    r.TABLE["k"] = f
    del r.TABLE["k"]
    alias = r.HANDLERS
    alias.append(f)
    HANDLERS.append(f)
    TABLE["k"].append(f)


def test_reads(f):
    return len(r.HANDLERS), HANDLERS[0], TABLE.get("k")


def test_closure(f):
    def add():
        HANDLERS.append(f)

    add()
"#,
    );
    let (diags, _) = found(&p);
    let handlers = |line, func, how| at(line, "MUT201", func, "pkg.registry:HANDLERS", how);
    let table = |line, func, how| at(line, "MUT201", func, "pkg.registry:TABLE", how);
    assert_eq!(
        diags,
        vec![
            handlers(7, "register", "in place"),
            handlers(7, "test_changes", "in place"),
            table(8, "test_changes", "in place"),
            table(9, "test_changes", "in place"),
            handlers(11, "test_changes", "in place"),
            handlers(12, "test_changes", "in place"),
            table(13, "test_changes", "in place inside an item"),
            handlers(16, "extend", "in place"),
            handlers(22, "test_closure.<locals>.add", "in place"),
        ]
    );
}

/// Writes of names outside the project by full name: a module attribute, the entries of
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

/// A bulk change of a module's namespace through `vars(m)` or `m.__dict__`: `update` writes
/// its keywords and the keys of a constant mapping, as `|=` does, and a name no target names is
/// none. `clear`, `popitem`, `update` or `|=` with a mapping whose keys heki cannot read, a `*`
/// unpacking, and `setattr` with a computed name may write any name of the module (`MUT205`),
/// also for an effect boundary.
#[test]
fn bulk_namespace_writes_write_their_names_or_any() {
    let p = api_project(
        "namespace_bulk_writes",
        r#"[tool.heki.lint]
select = ["MUT201", "MUT205", "EFF201"]

[[tool.heki.write-owners]]
name = "limit"
targets = ["pkg.api:LIMIT"]
forbidden-writers = ["tests.*"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["tests.test_f:*"]
forbid = ["writes-targets"]
write-targets = ["pkg.api:LIMIT"]
unresolved = "report"
"#,
    );
    p.write(
        "tests/test_e.py",
        r#"import pkg.api
from pkg import api


def test_names(other):
    vars(api).update(LIMIT=1)
    api.__dict__.update({"LIMIT": 2})
    vars(api).update(**{"LIMIT": 3})
    vars(api).update(other, LIMIT=4)
    ns = vars(pkg.api)
    ns |= {"LIMIT": 5}
    vars(api).update(run=None)
    vars(api).update({"run": None})
    ns |= {"run": None}


def test_any(other, pairs, name):
    vars(api).clear()
    api.__dict__.popitem()
    api.__dict__.update(other)
    vars(api).update(*pairs)
    ns = vars(api)
    ns |= other
    setattr(api, name, 1)
"#,
    )
    .write(
        "tests/test_f.py",
        "from pkg import api\n\n\ndef test_wipe():\n    vars(api).clear()\n",
    );
    let (diags, _) = found(&p);
    let dict_item = "as a `__dict__` item";
    let named = |line, func| at(line, "MUT201", func, "pkg.api:LIMIT", dict_item);
    // The second quoted part of a `MUT205` message is the kind of write.
    let any = |line, func| at(line, "MUT205", func, "__dict__", dict_item);
    assert_eq!(
        diags,
        vec![
            at(5, "EFF201", "test_wipe", "clear", "`clear`"),
            at(5, "EFF201", "test_wipe", "pkg.api", dict_item),
            any(5, "test_wipe"),
            named(6, "test_names"),
            named(7, "test_names"),
            named(8, "test_names"),
            named(9, "test_names"),
            any(9, "test_names"),
            named(11, "test_names"),
            any(18, "test_any"),
            any(19, "test_any"),
            any(20, "test_any"),
            any(21, "test_any"),
            any(23, "test_any"),
            at(24, "MUT205", "test_any", "setattr", "with `setattr`"),
        ]
    );
    let (_, stdout, _) = p.check(&[]);
    for message in [
        "`test_any` writes a name named at run time (as a `__dict__` item) in module `pkg.api` \
         inside the forbidden writers of `limit`: heki cannot tell whether it writes \
         `pkg.api:LIMIT`",
        "`test_wipe` writes a name named at run time in module `pkg.api` (as a `__dict__` item), \
         so effect boundary `pure` cannot tell what it does there",
    ] {
        assert!(stdout.contains(message), "{stdout}");
    }
}

/// An effect boundary alone naming a module's name among its `write-targets`: a bulk change of
/// that module's namespace may write it, an unresolved write of the boundary as with an
/// ownership target too.
#[test]
fn boundary_write_target_alone_judges_bulk_namespace_writes() {
    let p = api_project(
        "namespace_bulk_boundary_alone",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["tests.test_f:*"]
forbid = ["writes-targets"]
write-targets = ["pkg.api:LIMIT"]
unresolved = "report"
"#,
    );
    p.write(
        "tests/test_f.py",
        "from pkg import api\n\n\ndef test_wipe():\n    vars(api).clear()\n\n\ndef test_set(name):\n    setattr(api, name, 1)\n",
    );
    let (diags, _) = found(&p);
    let dict_item = "as a `__dict__` item";
    assert_eq!(
        diags,
        vec![
            at(5, "EFF201", "test_wipe", "clear", "`clear`"),
            at(5, "EFF201", "test_wipe", "pkg.api", dict_item),
            at(9, "EFF201", "test_set", "pkg.api", "with `setattr`"),
        ]
    );
}

/// An effect boundary allowing a module's every name (`pkg.api:*`) allows a bulk change of that
/// module's namespace and a `setattr` with a computed name, and the allowance counts as used,
/// as `Box.*` allows a computed name of a `Box`. One naming a single name (`pkg.other:LIMIT`)
/// leaves a computed name of the module judged, as a `Class.attr` allowance leaves one of the
/// class, and so does an object of unknown class, which may be a module no allowance covers.
#[test]
fn boundary_namespace_allowance_allows_bulk_namespace_writes() {
    let p = api_project(
        "namespace_bulk_boundary_allowed",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["tests.test_f:*"]
write-universe = ["pkg.api:*", "pkg.other:*", "pkg.box.Box.*"]
allow-writes = ["pkg.api:*", "pkg.other:LIMIT", "pkg.box.Box.*"]
unresolved = "report"
unused-allowances = "warning"
"#,
    );
    p.write("pkg/other.py", "LIMIT = 1\n")
        .write("pkg/box.py", "class Box:\n    pass\n")
        .write(
            "tests/test_f.py",
            r#"from pkg import api, other
from pkg.box import Box


def test_wipe():
    vars(api).clear()


def test_set(name):
    setattr(api, name, 1)


def test_other():
    vars(other).clear()


def test_box(box: Box, name):
    setattr(box, name, 1)


def test_unknown(obj, name):
    setattr(obj, name, 1)
"#,
        );
    let (diags, warnings) = found(&p);
    let dict_item = "as a `__dict__` item";
    assert_eq!(
        diags,
        vec![
            at(6, "EFF201", "test_wipe", "clear", "`clear`"),
            at(14, "EFF201", "test_other", "clear", "`clear`"),
            at(14, "EFF201", "test_other", "pkg.other", dict_item),
            at(22, "EFF201", "test_unknown", "setattr", "with `setattr`"),
        ]
    );
    let unused: Vec<&str> = (warnings.lines())
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{warnings}");
    assert!(
        unused[0].contains("`allow-writes` entry `pkg.other:LIMIT`"),
        "{warnings}"
    );
}

/// An effect boundary judges the writes of a module's names its write entries name as it
/// judges attribute writes, in every form `MUT201` follows: a store through the module object,
/// a change in place through it, an import of the name, or a function of the module the scope
/// calls. A `write-universe` entry reports the name it names, a glob entry the name written,
/// and `allow-writes` allows a name and counts as used only where the boundary forbids the
/// write.
#[test]
fn boundary_judges_writes_of_module_names() {
    let p = api_project(
        "namespace_boundary_writes",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["tests.test_g:*"]
forbid = ["writes-targets"]
write-targets = ["pkg.registry:HANDLERS"]
write-universe = ["pkg.registry:*", "pkg.api:LIMIT"]
allow-writes = ["pkg.registry:TABLE", "pkg.api:run"]
unused-allowances = "warning"
"#,
    );
    p.write("pkg/registry.py", REGISTRY).write(
        "tests/test_g.py",
        r#"import pkg.api
import pkg.registry as r
from pkg.registry import HANDLERS, TABLE


def test_targets(f):
    r.HANDLERS = [f]
    r.HANDLERS.append(f)
    HANDLERS.append(f)
    r.register(f)


def test_universe(f):
    pkg.api.LIMIT = 1
    r.install = f
    TABLE["k"] = f
    pkg.api.run = f


def test_reads():
    return len(r.HANDLERS), TABLE.get("k")
"#,
    );
    let (diags, warnings) = found(&p);
    let handlers = |line, how| at(line, "EFF201", "test_targets", "pkg.registry:HANDLERS", how);
    assert_eq!(
        diags,
        vec![
            handlers(7, "by attribute"),
            handlers(8, "in place"),
            handlers(9, "in place"),
            handlers(10, "in place via `pkg.registry.register`"),
            at(
                14,
                "EFF201",
                "test_universe",
                "pkg.api:LIMIT",
                "by attribute"
            ),
            at(
                15,
                "EFF201",
                "test_universe",
                "pkg.registry.install",
                "by attribute"
            ),
        ]
    );
    let unused: Vec<&str> = (warnings.lines())
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{warnings}");
    assert!(
        unused[0].contains("`allow-writes` entry `pkg.api:run`"),
        "{warnings}"
    );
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

/// An access of a module's namespace or of a name outside the project is no read of the
/// environment: a function of a boundary forbidding `reads-environment` that only writes
/// `sys.stdin`, stores `pkg.api.run`, or reads `pkg.api.LIMIT` is clean, one calling
/// `os.getenv` is not.
#[test]
fn namespace_and_outside_writes_are_no_environment_reads() {
    let p = api_project(
        "namespace_environment",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "env"
scopes = ["pkg.generate.*"]
forbid = ["reads-environment"]

[[tool.heki.write-owners]]
name = "writers"
targets = ["sys.stdin", "pkg.api:run"]
allowed-writers = ["pkg.generate.*"]

[[tool.heki.read-owners]]
name = "readers"
targets = ["pkg.api:LIMIT"]
allowed-readers = ["pkg.generate.*"]
"#,
    );
    p.write(
        "pkg/generate.py",
        r#"import os
import sys

import pkg.api


def writes_stdin(stream):
    sys.stdin = stream


def stores_run(f):
    pkg.api.run = f


def reads_limit():
    return pkg.api.LIMIT


def reads_environ():
    return os.getenv("X")
"#,
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let messages: Vec<&str> = diags
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        vec![
            "`reads_environ` reads the environment (calls `os.getenv`), which effect boundary `env` forbids"
        ]
    );
}

/// The allowed writers a report names are the ones of its own contract: another contract's
/// allowed writer, which also writes the name the report is about, is not named.
#[test]
fn examples_of_allowed_writers_follow_their_contract() {
    let p = api_project(
        "namespace_examples",
        r#"[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "stdin"
targets = ["sys.stdin"]
allowed-writers = ["pkg.boot.install"]

[[tool.heki.write-owners]]
name = "run"
targets = ["pkg.api:run"]
allowed-writers = ["pkg.api.install"]
"#,
    );
    p.write(
        "pkg/boot.py",
        "import sys\n\nimport pkg.api\n\n\ndef install(stream):\n    sys.stdin = stream\n    pkg.api.run = stream\n",
    )
    .write(
        "tests/test_e.py",
        "import sys\n\n\ndef test_stdin(stream):\n    sys.stdin = stream\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let help = |qualname: &str| {
        let d = diags.iter().find(|d| d["qualname"] == qualname);
        d.unwrap_or_else(|| panic!("{qualname}: {stdout}"))["help"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let stdin = help("test_stdin");
    assert!(stdin.contains("`pkg.boot.install`"), "{stdin}");
    assert!(!stdin.contains("pkg.api.install"), "{stdin}");
    let run = help("reset");
    assert!(run.contains("`pkg.api.install`"), "{run}");
    assert!(!run.contains("pkg.boot.install"), "{run}");
}

/// A write made in a private helper is reported at the callers of the helper; a caller in a
/// file that `heki inspect` does not analyze has no report of its own.
#[test]
fn a_helper_write_is_reported_only_in_analyzed_callers() {
    let p = api_project(
        "namespace_unchecked_caller",
        r#"[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "run"
targets = ["pkg.api:run"]
forbidden-writers = ["tests.*"]
"#,
    );
    p.write(
        "tests/test_x.py",
        r#"import pkg.api


def _patch(f):
    pkg.api.run = f


def test_x(f):
    _patch(f)
"#,
    )
    .write(
        "tests/test_y.py",
        r#"from tests.test_x import _patch


def test_y(f):
    _patch(f)
"#,
    );
    let qualnames = |diags: &[Value]| -> Vec<String> {
        let mut names: Vec<String> = (diags.iter())
            .map(|d| d["qualname"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let checked: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(qualnames(&checked), vec!["test_x", "test_y"]);
    // `heki inspect` analyzes the file of the function it is asked about: the caller in the
    // other file is not one of the files it judges.
    let (code, stdout, stderr) =
        p.heki(&["inspect", "tests.test_x.test_x", "--output-format", "json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let inspected: Value = serde_json::from_str(&stdout).unwrap();
    let reports = inspected["reports"].as_array().unwrap();
    assert_eq!(qualnames(reports), vec!["test_x"]);
}

/// A glob over the names of a module outside the project names the entry a `sys.modules`
/// write binds, with its key, and the attribute another write binds without one.
#[test]
fn a_glob_target_names_the_entry_it_matched() {
    let p = Project::new("outside_glob_entries");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "m1"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "global-state"
targets = ["sys.*"]
forbidden-writers = ["pkg.*"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/boot.py",
        "import sys\n\n\ndef install(m, stream):\n    sys.modules[\"pkg.api\"] = m\n    sys.stdin = stream\n",
    );
    let (diags, _) = found(&p);
    assert_eq!(
        diags,
        vec![
            at(
                5,
                "MUT201",
                "install",
                "sys.modules[\"pkg.api\"]",
                "in place"
            ),
            at(6, "MUT201", "install", "sys.stdin", "by attribute"),
        ]
    );
}
