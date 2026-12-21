//! What counts as a read of a contract's target, end to end through the real binary:
//! `hasattr(obj, "NAME")` with a constant name reads `NAME` as `getattr` does, and with
//! `references = "all"` a class-body or module-level binding of a target is a read of it (the
//! uses of a class attribute or a global are not all followed back to the target), while a
//! local, an import, and an annotation are not.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, column, rule, message)` of every report of `heki check`, sorted.
fn found(p: &Project) -> Vec<(u64, u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "pkg"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const BACKEND: &str = "class Backend:\n    SPECIAL = 1\n\n\nclass Model:\n    pass\n";

const PARSER: &str = r#"from pkg.model import Backend


def by_getattr(model: Backend):
    return getattr(model, "SPECIAL")


def by_hasattr(model: Backend):
    return hasattr(model, "SPECIAL")


def by_hasattr_unknown(model):
    return hasattr(model, "SPECIAL")


def by_other_name(model: Backend):
    return hasattr(model, "OTHER")


def by_computed_name(model: Backend, name: str):
    return hasattr(model, name)
"#;

#[test]
fn hasattr_with_a_constant_name_is_a_read() {
    let p = Project::new("binding_reads_hasattr");
    p.write(
        "heki.toml",
        r#"[lint]
select = ["MUT203", "MUT206"]

[[read-owners]]
name = "backend-attribute"
targets = ["pkg.model.Backend.SPECIAL"]
forbidden-readers = ["pkg.parser"]
unresolved = "report"
attribution = "lexical"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", BACKEND)
    .write("pkg/parser.py", PARSER);
    let reads = |line, column, rule, reader: &str, how: &str, on: &str| {
        (
            line,
            column,
            rule,
            format!(
                "`{reader}` reads `{on}` ({how}) inside the forbidden readers of `backend-attribute`"
            ),
        )
    };
    let typed = |line, reader: &str, how: &str| {
        let (line, column, rule, message) =
            reads(line, 12, "MUT203", reader, how, "pkg.model.Backend.SPECIAL");
        (line, column, rule.to_owned(), message)
    };
    let found = found(&p);
    assert_eq!(found.len(), 3, "{found:#?}");
    assert_eq!(found[0], typed(5, "by_getattr", "with `getattr`"));
    assert_eq!(found[1], typed(9, "by_hasattr", "with `hasattr`"));
    assert_eq!(
        found[2],
        (
            13,
            12,
            "MUT206".to_owned(),
            "`by_hasattr_unknown` reads `SPECIAL` (with `hasattr`) on an object of unknown class inside the forbidden readers of `backend-attribute`: heki cannot tell whether it reads `pkg.model.Backend.SPECIAL`".to_owned()
        )
    );
}

const CONFIG: &str = r#"from pkg import backend
from pkg.backend import Model
from pkg.backend import Model as Imported

Alias = Model


class Config:
    model_type: type = backend.Model
    imported = Model
    same_name = Model
    held = [backend.Model]
    named = backend.Model.__name__
    nothing = 1
    from pkg.backend import Model as InBody

    def method(self) -> type:
        local = backend.Model
        return local


MODULE_LEVEL = backend.Model


def default():
    local = backend.Model
    return local


def annotated(kind: backend.Model) -> backend.Model:
    value: backend.Model = kind
    return value


def called():
    return backend.make()
"#;

const BACKEND_MODULE: &str = "class Model:\n    pass\n\n\ndef make():\n    return Model()\n";

fn config_project(name: &str, references: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "heki.toml",
        &format!(
            r#"[lint]
select = ["MUT204"]

[[call-owners]]
name = "config-backend-reference"
targets = ["pkg.backend.Model"]
forbidden-callers = ["pkg.config", "pkg.config.<module>"]
{references}attribution = "lexical"
"#
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/backend.py", BACKEND_MODULE)
    .write("pkg/config.py", CONFIG);
    p
}

fn lines(p: &Project) -> Vec<(u64, String)> {
    found(p)
        .into_iter()
        .map(|(line, _, _, message)| (line, message))
        .collect()
}

#[test]
fn a_class_body_or_module_level_binding_of_a_target_is_a_read() {
    let reads = |line: u64, function: &str| {
        (
            line,
            format!(
                "`{function}` reads `pkg.backend.Model` inside the forbidden callers of `config-backend-reference`"
            ),
        )
    };
    let hands = |line: u64, function: &str| {
        (
            line,
            format!(
                "`{function}` hands on `pkg.backend.Model` inside the forbidden callers of `config-backend-reference`"
            ),
        )
    };
    let p = config_project("binding_reads_on", "references = \"all\"\n");
    assert_eq!(
        lines(&p),
        [
            // The class-body bindings, the module-level one, and an alias of an imported name.
            reads(5, "<module>"),
            reads(9, "Config"),
            reads(10, "Config"),
            reads(11, "Config"),
            reads(12, "Config"),
            reads(13, "Config"),
            // A local keeps its rule: its own use counts.
            hands(18, "Config.method"),
            reads(22, "<module>"),
            hands(26, "default"),
        ],
        "{:#?}",
        found(&p)
    );
    // Without the key only calls count, and with `calls` the bindings are no use handing it on.
    let calls = config_project("binding_reads_off", "");
    assert_eq!(lines(&calls), [], "{:#?}", found(&calls));
}

const DISCARDED: &str = r#"from pkg import backend

backend.Model


class Config:
    backend.Model
    model_type: type = backend.Model
    [*backend.Model]
    held = [backend.Model]


DEFAULT = backend.Model
"#;

#[test]
fn a_discarded_expression_is_no_binding() {
    let p = config_project("binding_reads_discarded", "references = \"all\"\n");
    p.write("pkg/config.py", DISCARDED);
    let read = |line: u64, function: &str| {
        (
            line,
            format!(
                "`{function}` reads `pkg.backend.Model` inside the forbidden callers of `config-backend-reference`"
            ),
        )
    };
    assert_eq!(
        lines(&p),
        [read(8, "Config"), read(10, "Config"), read(13, "<module>")],
        "{:#?}",
        found(&p)
    );
}

/// The contracts naming what [`READS`] reads, one per line of it, and [`REBINDS`].
const NAMED_READS: &str = r#"[lint]
select = ["EFF201", "IMP201", "MUT203", "MUT204"]

[[effect-boundaries]]
name = "environment"
scopes = ["pkg.*"]
forbid = ["reads-environment"]
forbid-reads = ["pkg.store.CACHE", "os.sep"]

[[read-owners]]
name = "state"
targets = ["pkg.store.CACHE", "pkg.store.Model.KIND", "os.sep"]
allowed-readers = ["pkg.store"]

[[call-owners]]
name = "build"
targets = ["pkg.store.build", "pkg.store.Model", "pkg.sub.helper"]
allowed-callers = ["pkg.store"]
references = "all"

[[import-boundaries]]
name = "impl"
importers = ["pkg.*"]
forbid-imports = ["pkg.sub._impl"]
module-reads = "report"
"#;

const READS: &str = r#"import os
import sys
from os import environ

import pkg.store
from pkg import store, sub
from pkg.store import Model, build


def by_module():
    return os.environ.get("HOME")


def by_item():
    return os.environ["HOME"]


def by_name():
    return environ.get("HOME")


def platform():
    return sys.platform


def separator():
    return os.sep


def cache():
    return store.CACHE


def cache_by_package():
    return pkg.store.CACHE


def cache_by_getattr():
    return getattr(store, "CACHE")


def kind():
    return Model.KIND


def handed_on():
    return [build, Model]


def module_by_value():
    return sub._impl


def imported_again():
    return sub.helper
"#;

/// What a module caching the names its `__getattr__` serves adds to [`READS`].
const CACHES_NAMES: &str = r#"

def __getattr__(name):
    value = store.build()
    globals()[name] = value
    return value
"#;

/// `swap` binds `store` to another module, so `cache` reads the name of either.
const REBINDS: &str = r#"from pkg import other, store


def swap():
    global store
    store = other


def cache():
    return store.CACHE
"#;

/// A module that may bind its import names again (`globals()[name] = value`, or `global` in a
/// function) reads through them what the imports bound, as its calls do: a contract reports the
/// same reads as in a module that binds them once, each as heuristic.
#[test]
fn a_read_through_an_import_name_the_module_may_bind_again_is_a_read() {
    let p = Project::new("binding_reads_rebound_import");
    p.write("heki.toml", NAMED_READS)
        .write("pkg/__init__.py", "")
        .write(
            "pkg/sub/__init__.py",
            "from pkg.store import build as helper\nfrom pkg.sub import _impl\n",
        )
        .write("pkg/sub/_impl.py", "LIMIT = 1\n")
        .write("pkg/other.py", "CACHE = {}\n")
        .write(
            "pkg/store.py",
            "CACHE = {}\n\n\nclass Model:\n    KIND = 1\n\n\ndef build():\n    return 1\n",
        )
        .write("pkg/plain.py", READS)
        .write("pkg/lazy.py", &format!("{READS}{CACHES_NAMES}"))
        .write("pkg/rebinds.py", REBINDS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "pkg"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of = |file: &str| -> Vec<(u64, u64, String, String)> {
        let mut out: Vec<_> = (diags.iter())
            .filter(|d| d["path"].as_str().unwrap().ends_with(file))
            .map(|d| {
                let expected_certainty = if file == "plain.py" && d["rule_code"] == "IMP201" {
                    "exact"
                } else {
                    "heuristic"
                };
                assert_eq!(d["certainty"], expected_certainty, "{d}");
                (
                    d["line"].as_u64().unwrap(),
                    d["column"].as_u64().unwrap(),
                    d["rule_code"].as_str().unwrap().to_owned(),
                    d["message"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        out.sort();
        out
    };
    let rules = |found: &[(u64, u64, String, String)]| -> Vec<(u64, String)> {
        found.iter().map(|(l, _, r, _)| (*l, r.clone())).collect()
    };
    let plain = of("plain.py");
    let expected = [
        (3, "EFF201"),
        (11, "EFF201"),
        (15, "EFF201"),
        (19, "EFF201"),
        (23, "EFF201"),
        (27, "EFF201"),
        (27, "MUT203"),
        (31, "EFF201"),
        (31, "MUT203"),
        (35, "EFF201"),
        (35, "MUT203"),
        (39, "EFF201"),
        (39, "MUT203"),
        (43, "MUT203"),
        (43, "MUT204"),
        (47, "MUT204"),
        (47, "MUT204"),
        (51, "IMP201"),
        (55, "MUT204"),
    ]
    .map(|(line, rule)| (line, rule.to_owned()));
    assert_eq!(rules(&plain), expected, "{plain:#?}");
    let lazy: Vec<_> = (of("lazy.py").into_iter())
        .filter(|(line, ..)| *line <= 55)
        .collect();
    assert_eq!(lazy, plain);
    assert_eq!(
        rules(&of("rebinds.py")),
        [(10, "EFF201".to_owned()), (10, "MUT203".to_owned())]
    );
}
