//! Import facts end to end (`heki inspect --imports`): what each import site loads and
//! when it runs, what loading a module loads while it loads, the kinds of code, and the errors.
//! `tests/import_verify/verify_imports.py` checks the same facts against CPython.

mod common;

use common::Project;
use serde_json::{Value, json};

/// `heki inspect --imports <query> --output-format json <extra>`: exit code, the JSON object,
/// stderr.
fn imports(p: &Project, query: &str, extra: &[&str]) -> (i32, Value, String) {
    let mut args = vec!["inspect", "--imports", query, "--output-format", "json"];
    args.extend_from_slice(extra);
    let (code, out, err) = p.heki(&args);
    let v = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"));
    (code, v, err)
}

/// The modules of the report.
fn modules(report: &Value) -> &Vec<Value> {
    report["modules"].as_array().unwrap()
}

fn module<'r>(report: &'r Value, name: &str) -> &'r Value {
    modules(report)
        .iter()
        .find(|m| m["module"] == name)
        .unwrap_or_else(|| panic!("no module {name}: {report:#}"))
}

/// Each site of `name` in one line: `line form[ name] timing[ in function][ guarded][ always]
/// -> target[ | may load][ ! missing]`.
fn sites(report: &Value, name: &str) -> Vec<String> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    module(report, name)["imports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let mut line = format!("{} {}", s["line"], s["form"].as_str().unwrap());
            if let Some(n) = text(&s["name"]) {
                line += &format!(" {n}");
            }
            line += &format!(" {}", text(&s["timing"]).unwrap_or("open".into()));
            if s["function"] != "<module>" {
                line += &format!(" in {}", s["function"].as_str().unwrap());
            }
            if s["guarded"] == true {
                line += " guarded";
            }
            if s["unconditional"] == true {
                line += " always";
            }
            line += &format!(" -> {}", text(&s["target"]).unwrap_or("-".into()));
            if let Some(may) = s["may_load"].as_array() {
                let may: Vec<&str> = may.iter().map(|m| m.as_str().unwrap()).collect();
                line += &format!(" | {}", may.join(" "));
            }
            if let Some(missing) = text(&s["missing"]) {
                line += &format!(" ! {missing}");
            }
            line
        })
        .collect()
}

/// `from pkg import name` of a name the package binds nowhere, with no module `pkg.name` among
/// the project's files: Python imports the submodule, which it finds outside them (a compiled
/// extension module) or not at all; the package loads either way.
#[test]
fn a_name_the_package_binds_nowhere_may_be_a_submodule_outside_the_files() {
    let p = Project::new("imports_unbound_name");
    p.write("ext/__init__.py", "VALUE = 1\n").write(
        "ext/user.py",
        "from ext import _speedups\nfrom ext import VALUE\n",
    );
    let (code, report, err) = imports(&p, "ext.user", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "ext.user"),
        strings(&[
            "1 from _speedups body always -> ext | ext._speedups",
            "2 from VALUE body always -> ext",
        ])
    );
}

/// `from pkg import name` takes what the package's `__getattr__` returns for the name, and loads
/// the submodule only when the hook has no such attribute or loads it itself: where the hook only
/// tests the name and returns a value, the import loads the package alone.
#[test]
fn a_package_hook_returning_the_name_leaves_the_submodule_unloaded() {
    let p = Project::new("imports_hook_serves");
    p.write(
        "pkg/__init__.py",
        "def __getattr__(name):\n    if name == \"lex\":\n        return 1\n    raise AttributeError(name)\n",
    )
    .write("pkg/lex.py", "")
    .write("pkg/user.py", "from pkg import lex\nfrom . import lex as again\n");
    let (code, report, err) = imports(&p, "pkg.user", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "pkg.user"),
        strings(&[
            "1 from lex body always -> pkg",
            "2 from lex body always -> pkg",
        ])
    );
    assert_eq!(loads(&report, "pkg.user").0, strings(&["pkg"]));
    p.write(
        "pkg/__init__.py",
        "def __getattr__(name):\n    if name == \"other\":\n        return 1\n    raise AttributeError(name)\n",
    );
    let (code, report, err) = imports(&p, "pkg.user", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "pkg.user"),
        strings(&[
            "1 from lex body always -> pkg.lex",
            "2 from lex body always -> pkg.lex",
        ])
    );
    assert_eq!(loads(&report, "pkg.user").0, strings(&["pkg", "pkg.lex"]));
}

/// `(project modules, other modules)` loading `name` loads while it loads.
fn loads(report: &Value, name: &str) -> (Vec<String>, Vec<String>) {
    let loads = &module(report, name)["loads"];
    let names = |v: &Value| -> Vec<String> {
        (v.as_array().unwrap().iter())
            .map(|n| n.as_str().unwrap().to_owned())
            .collect()
    };
    (names(&loads["project"]), names(&loads["external"]))
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

const APP_UTIL: &str = r#"import os.path
from os import path
from typing import TYPE_CHECKING
import importlib
if TYPE_CHECKING:
    import collections
try:
    import yaml
except ImportError:
    yaml = None
if os.name == "nt":
    import winreg


def load(n, flag):
    import csv
    importlib.import_module("json" if flag else "pickle")
    return importlib.import_module(n)


try:
    class Guarded:
        import decimal
        found = importlib.import_module("glob")
except ImportError:
    pass
for n in ("a", "b"):
    importlib.import_module("app." + n)
PLUGIN = importlib.import_module(".parse", __package__)
dyn = importlib.import_module(os.environ["X"])
old = __import__("fractions")
rel = __import__("parse", globals(), None, [], 1)
zero = __import__("shlex", level=0)
from .missing import gone
from ... import nothing
from app import parse as parse_function
from app import util as self_module
from app import opened
from os.path import *
import moved.sub
EITHER = importlib.import_module("moved.sub" if dyn else "json")
try:
    pass
finally:
    class Twice:
        import string
try:
    import tomllib
except ModuleNotFoundError:
    raise
try:
    import zipapp
except Exception:
    zipapp = None
"#;

/// An application package with every kind of import site, a cycle, a package whose `__path__`
/// points elsewhere, a file heki cannot parse, a typing stub, tests, and scripts.
fn app() -> Project {
    let p = Project::new("imports_app");
    p.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write(
            "app/__init__.py",
            "from .parse import parse\nfrom . import util\nfrom .helpers import tool\n\n\ndef opened():\n    pass\n",
        )
        .write(
            "app/parse.py",
            "import json\n\n\ndef parse(x):\n    return json.loads(x)\n",
        )
        .write("app/helpers.py", "def tool():\n    pass\n")
        .write("app/opened.py", "VALUE = 1\n")
        .write("app/util.py", APP_UTIL)
        .write("app/cyc_a.py", "from . import cyc_b\n")
        .write("app/cyc_b.py", "from . import cyc_a\nimport app.parse\n")
        .write("app/broken.py", "def broken(:\n")
        .write("app/stub_only.pyi", "import json\n")
        .write("app/parse.pyi", "def parse(x: str) -> object: ...\n")
        .write("moved/__init__.py", "__path__ = [\"/elsewhere\"]\n")
        .write("moved/sub.py", "")
        .write("tests/test_app.py", "import app\n")
        .write("scripts/run.py", "import app.util\n")
        .write("conftest.py", "import pytest\n");
    p
}

#[test]
fn import_sites_say_what_they_load_and_when_they_run() {
    let p = app();
    let (code, report, err) = imports(&p, "*", &[]);
    // `app/broken.py` cannot be parsed: its report names it, and the others are reported.
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("app/broken.py:1:"), "{err}");
    assert_eq!(
        sites(&report, "app.util"),
        strings(&[
            "1 import body always -> os.path",
            "2 from path body always -> os | os.path",
            "3 from TYPE_CHECKING body always -> typing | typing.TYPE_CHECKING",
            "4 import body always -> importlib",
            "6 import type-checking -> collections",
            "8 import body guarded always -> yaml",
            "12 import body -> winreg",
            "16 import function in load always -> csv",
            "17 by_name function in load always -> - | json pickle",
            "18 by_name function in load always -> -",
            "23 import body guarded -> decimal",
            "24 by_name body guarded -> glob",
            "28 by_name body -> - | app.*",
            "29 by_name body always -> app.parse",
            "30 by_name body always -> -",
            "31 by_name body always -> fractions",
            "32 by_name body always -> -",
            "33 by_name body always -> shlex",
            "34 from gone body always -> - ! app.missing",
            "35 from nothing body always -> - ! ",
            "36 from parse body always -> app | app.parse",
            "37 from util body always -> app.util",
            "38 from opened body always -> app | app.opened",
            "39 star body always -> os.path",
            "40 import body always -> -",
            "41 by_name body always -> - | json",
            "46 import body -> string",
            "48 import body always -> tomllib",
            "52 import body guarded always -> zipapp",
        ])
    );
    assert_eq!(
        sites(&report, "app"),
        strings(&[
            "1 from parse body always -> app.parse",
            "2 from util body always -> app.util",
            "3 from tool body always -> app.helpers",
        ])
    );
    let util = module(&report, "app.util");
    assert_eq!(util["imports"][0]["group"], "stdlib");
    assert_eq!(util["imports"][5]["group"], "third-party");
    assert_eq!(util["imports"][20]["group"], "project");
    // What loading a module loads: its `body` imports that run on every path through it with
    // no handler taking a failure of them, with the parent packages of what they load, through
    // the project's modules. Neither `yaml` (guarded), `zipapp` (`except Exception` takes its
    // failure), `winreg` (on one branch), `collections` (never runs), `csv` (in a function),
    // `decimal` (in a class guarded around its statement), nor `string` (in a class body, where
    // heki does not tell the paths) is one; the handler around `tomllib` raises its error again.
    let app_loads = (
        strings(&["app.helpers", "app.parse", "app.util"]),
        strings(&[
            "fractions",
            "importlib",
            "json",
            "os",
            "os.path",
            "shlex",
            "tomllib",
            "typing",
        ]),
    );
    assert_eq!(loads(&report, "app"), app_loads);
    // A cycle: each module loads the other, and the package of the other first.
    let (project, external) = loads(&report, "app.cyc_a");
    assert_eq!(
        project,
        strings(&["app", "app.cyc_b", "app.helpers", "app.parse", "app.util"])
    );
    assert_eq!(external, app_loads.1);
    assert_eq!(
        sites(&report, "app.cyc_b"),
        strings(&[
            "1 from cyc_a body always -> app.cyc_a",
            "2 import body always -> app.parse",
        ])
    );
    // No facts: a file heki cannot parse, and a stub, whose imports never run.
    for name in ["app.broken", "app.stub_only"] {
        assert_eq!(module(&report, name)["imports"], Value::Null, "{name}");
    }
    let kinds: Vec<(&str, &str)> = modules(&report)
        .iter()
        .map(|m| (m["module"].as_str().unwrap(), m["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("app", "package"),
            ("app.broken", "package"),
            ("app.cyc_a", "package"),
            ("app.cyc_b", "package"),
            ("app.helpers", "package"),
            ("app.opened", "package"),
            ("app.parse", "package"),
            ("app.stub_only", "package"),
            ("app.util", "package"),
            ("conftest", "development"),
            ("moved", "open"),
            ("moved.sub", "open"),
            ("scripts.run", "open"),
            ("tests.test_app", "development"),
        ]
    );
}

#[test]
fn the_text_report_lists_each_site_and_what_the_module_loads() {
    let p = app();
    let (code, out, _) = p.heki(&["inspect", "--imports", "app.[bch]*", "."]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "\
app.broken (app/broken.py, package code)
  imports: unknown (a typing stub, whose imports never run, or a file heki could not read)
  loads while it loads, at least:
    project modules: none
    other modules: none

app.cyc_a (app/cyc_a.py, package code)
  imports:
    1:15  from-import of `cyc_b`: app.cyc_b (project)  [body, relative, unconditional]
  loads while it loads, at least:
    project modules: app, app.cyc_b, app.helpers, app.parse, app.util
    other modules: fractions, importlib, json, os, os.path, shlex, tomllib, typing

app.cyc_b (app/cyc_b.py, package code)
  imports:
    1:15  from-import of `cyc_a`: app.cyc_a (project)  [body, relative, unconditional]
    2:8  import: app.parse (project)  [body, unconditional]
  loads while it loads, at least:
    project modules: app, app.cyc_a, app.helpers, app.parse, app.util
    other modules: fractions, importlib, json, os, os.path, shlex, tomllib, typing

app.helpers (app/helpers.py, package code)
  imports: none
  loads while it loads, at least:
    project modules: none
    other modules: none
"
    );
    let (_, out, _) = p.heki(&["inspect", "--imports", "app.util", "."]);
    for line in [
        "    6:12  import: collections (stdlib)  [type-checking]",
        "    16:12  import: csv (stdlib)  [function, in `load`, unconditional]",
        "    18:12  import by name: unknown  [function, in `load`, unconditional]",
        "    17:5  import by name: one of the modules below  [function, in `load`, unconditional]\n      may load: json, pickle",
        "    23:16  import: decimal (stdlib)  [body, guarded]",
        "    34:22  from-import of `gone`: app.missing, which the project does not have  [body, relative, unconditional]",
        "    35:17  from-import of `nothing`: nothing: climbs past the top-level package  [body, relative, unconditional]",
        "    39:1  star import: os.path (stdlib)  [body, unconditional]",
    ] {
        assert!(out.contains(line), "{line}\n{out}");
    }
}

/// From Python 3.15 on, a `lazy` import, and one a module's `__lazy_modules__` lists, load when
/// the name is first used: in the module body, that is while the module loads. Python before
/// 3.15 ignores the list, but code for an older target may also run on 3.15, so there the
/// timing of a listed import is open.
#[test]
fn lazy_imports_load_while_the_module_loads_only_when_its_body_reads_them() {
    let p = Project::new("imports_lazy");
    p.write(
        "lazy_app.py",
        "\
lazy import json
lazy from decimal import Decimal
import csv
__lazy_modules__ = [\"fractions\", \"textwrap\"]
import fractions
import textwrap
if csv:
    WRAPPED = textwrap.dedent(\"x\")
VALUE = json.dumps({})
try:
    pass
finally:
    import fractions
",
    );
    let (code, report, err) = imports(&p, "lazy_app", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "lazy_app"),
        strings(&[
            "1 import body always -> json",
            "2 from Decimal lazy always -> decimal | decimal.Decimal",
            "3 import body always -> csv",
            "5 import lazy always -> fractions",
            "6 import body -> textwrap",
            "13 import open always -> fractions",
        ])
    );
    let (_, text, _) = p.heki(&[
        "inspect",
        "--imports",
        "lazy_app",
        "--target-version",
        "py315",
        ".",
    ]);
    assert!(
        text.contains("    13:12  import: fractions (stdlib)  [timing unknown, unconditional]"),
        "{text}"
    );
    let (_, older, _) = imports(&p, "lazy_app", &["--target-version", "py314"]);
    assert_eq!(
        sites(&older, "lazy_app")[3..],
        strings(&[
            "5 import open always -> fractions",
            "6 import open always -> textwrap",
            "13 import open always -> fractions",
        ])
    );
}

/// Code other than the module body that runs while the module loads may read a lazily
/// imported name first and load it there. A class body that reads the name before binding it
/// in its own namespace reads the global, and loads it while the module loads. A function the
/// module body calls may: heki does not place its read, so the timing is open. A
/// `__lazy_modules__` an annotated assignment binds makes the imports it
/// lists lazy as a plain one does, and a lazy import under `if TYPE_CHECKING:` does not make
/// the import the `else` branch runs lazy.
#[test]
fn a_lazy_import_code_running_while_the_module_loads_reads_is_open() {
    let p = Project::new("imports_lazy_loading_code");
    p.write(
        "lazy_loading.py",
        "\
from typing import TYPE_CHECKING
lazy import base64
lazy import json
lazy import csv
__lazy_modules__: list[str] = [\"textwrap\"]
import textwrap
if TYPE_CHECKING:
    lazy import queue
else:
    import queue


def _init():
    return base64.b64encode(b\"\")


def later():
    return csv.reader([]), textwrap.dedent(\"x\"), queue.Queue()


class C:
    json = json.dumps({})


CONFIG = _init()
",
    );
    let (code, report, err) = imports(&p, "lazy_loading", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "lazy_loading")[1..],
        strings(&[
            "2 import open always -> base64",
            "3 import body -> json",
            "4 import lazy always -> csv",
            "6 import lazy always -> textwrap",
            "8 import type-checking -> queue",
            "10 import body -> queue",
        ])
    );
}

/// From Python 3.14 a class or function statement evaluates no annotation, but a decorator or a
/// base that reads them reads them as it runs: `@dataclass`, `NamedTuple` and `TypedDict` read
/// the fields when the class is created, and the `register` of a `singledispatch` function, applied
/// without a type, the annotations of the function it decorates. A lazy import such an annotation
/// names loads there, while the module loads: in the module body, in a class body it runs, or,
/// where heki does not place the read, in a function the module body calls (open). A plain class,
/// the methods of a data class, a string nested in a field annotation, and `register(int)` read
/// none, and a reader the catalog does not say reads them when it is applied may (open).
#[test]
fn a_lazy_import_an_annotation_reader_reads_loads_while_the_module_loads() {
    let p = Project::new("imports_lazy_annotation_readers");
    p.write(
        "readers.py",
        "\
from dataclasses import dataclass
from functools import singledispatch, singledispatchmethod
from typing import NamedTuple, TypedDict
from typeguard import typechecked
lazy import json
lazy import csv
lazy import pathlib
lazy import decimal
lazy import fractions
lazy import textwrap
lazy import queue
lazy import string
lazy import ipaddress
lazy import zipfile
lazy import shlex
lazy import uuid
lazy from difflib import SequenceMatcher


@dataclass
class Record:
    data: json.JSONDecoder
    matcher: \"SequenceMatcher\"
    pending: list[\"queue.Queue\"]

    def method(self, wrapper: textwrap.TextWrapper) -> None: ...


class Row(NamedTuple):
    dialect: csv.Dialect


class Payload(TypedDict):
    path: pathlib.Path


class Plain:
    value: fractions.Fraction


@singledispatch
def show(value): ...


@show.register
def _(value: decimal.Decimal): ...


@show.register(int)
def _(value: shlex.shlex): ...


@typechecked
def checked(value: string.Template): ...


def local(f):
    return f


class _App:
    def route(self, f):
        return f


app = _App()


@local
@app.route
def endpoint(value: fractions.Fraction): ...


class Outer:
    @dataclass
    class Inner:
        address: ipaddress.IPv4Address

    @singledispatchmethod
    def handle(self, value): ...

    @handle.register
    def _(self, value: zipfile.ZipFile): ...


def _make():
    @dataclass
    class Made:
        id: uuid.UUID

    return Made


MADE = _make()
",
    );
    let (code, report, err) = imports(&p, "readers", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "readers")[6..],
        strings(&[
            "5 import body always -> json",
            "6 import body always -> csv",
            "7 import body always -> pathlib",
            "8 import body always -> decimal",
            "9 import lazy always -> fractions",
            "10 import lazy always -> textwrap",
            "11 import lazy always -> queue",
            "12 import open always -> string",
            "13 import body -> ipaddress",
            "14 import body -> zipfile",
            "15 import lazy always -> shlex",
            "16 import open always -> uuid",
            "17 from SequenceMatcher body always -> difflib | difflib.SequenceMatcher",
        ])
    );
}

/// An annotation that is not a string is evaluated in the annotation scope of its definition: a
/// name the class body assigns (for its fields and the methods it defines) or a function around
/// the definition binds is read there, not from the module. A bare annotation (`mod_b: mod_b`)
/// assigns nothing, and a string is evaluated in the module's namespace (`dataclass` looks up its
/// leading name there, open where heki does not place the read). Of a `Literal` and the metadata
/// of an `Annotated`, a string is a value `get_type_hints` leaves as it is, a name is read.
#[test]
fn annotation_names_resolve_in_their_scope_and_value_strings_read_nothing() {
    let p = Project::new("imports_lazy_annotation_scopes");
    p.write(
        "scoped.py",
        "\
import typing
from dataclasses import dataclass
from functools import singledispatch, singledispatchmethod
from typing import Literal
from typeguard import typechecked
lazy import mod_a
lazy import mod_b
lazy import mod_c
lazy import mod_d
lazy import mod_e
lazy import mod_f
lazy import mod_g
lazy import mod_h
lazy import mod_i
lazy import mod_j
lazy import mod_k


@singledispatch
def show(value): ...


@dataclass
class Record:
    mod_a = int
    data: mod_a
    mod_b: mod_b


class Handler:
    mod_c = float

    @singledispatchmethod
    def handle(self, value): ...

    @handle.register
    def _(self, value: mod_c): ...


def make():
    mod_d = str
    mod_e = str

    @dataclass
    class Made:
        local: mod_d
        string: \"mod_e.X\"

    return Made


@show.register
def _(value: typing.Annotated[bytes, \"mod_f.X\", mod_g]): ...


@typechecked
def checked(
    value: Literal[\"mod_h.X\"],
    other: \"mod_i.X\",
    nested: list[\"mod_j.X\"],
    single: typing.Annotated[mod_k],
): ...


MADE = make()
",
    );
    let (code, report, err) = imports(&p, "scoped", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "scoped")[6..],
        strings(&[
            "6 import lazy always -> mod_a",
            "7 import body always -> mod_b",
            "8 import lazy always -> mod_c",
            "9 import lazy always -> mod_d",
            "10 import open always -> mod_e",
            "11 import lazy always -> mod_f",
            "12 import body always -> mod_g",
            "13 import lazy always -> mod_h",
            "14 import open always -> mod_i",
            "15 import open always -> mod_j",
            "16 import open always -> mod_k",
        ])
    );
}

/// A decorator called on a module global that holds an instance of a library class is the
/// class's method: a route of a `FastAPI` object reads the annotations of the function as the
/// decorator runs, while `@app.command()` after `app = typer.Typer()` only registers the
/// function, as the catalog row of `typer.Typer.command` says (`when = "call"`). A method of a
/// class the project defines is no library decorator, and neither is a method of an object the
/// module does not hold in a global, or one a function around the decorator binds itself
/// (`def register(web)` beside a global `web`).
#[test]
fn decorators_called_on_a_global_instance_are_methods_of_its_class() {
    let p = Project::new("imports_lazy_global_instance_decorators");
    p.write(
        "cli.py",
        "\
import typer
from fastapi import FastAPI
lazy import mod_a
lazy import mod_b
lazy import mod_c
lazy import mod_d
lazy import mod_e

app = typer.Typer()
web = FastAPI()


class Own:
    def command(self):
        return lambda fn: fn


own = Own()


@app.command()
def sync(value: mod_a.Text): ...


@web.get(\"/\")
def route(value: mod_b): ...


@own.command()
def mine(value: mod_c): ...


def local():
    inner = typer.Typer()

    @inner.command()
    def run(value: mod_d): ...


def register(web):
    @web.get(\"/\")
    def route(value: mod_e): ...


register(own)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[2..],
        strings(&[
            "3 import lazy always -> mod_a",
            "4 import open always -> mod_b",
            "5 import lazy always -> mod_c",
            "6 import lazy always -> mod_d",
            "7 import lazy always -> mod_e",
        ])
    );
}

/// A decorator the catalog says reads the annotations only when the registered function is used
/// (`@app.command()` of Typer) reads them where code running while the module loads runs the
/// application it is called on: a call of it, also under `if __name__ == "__main__":`, through
/// a module global bound to it, or from a function the module body calls, and a call it is
/// handed to, which may run it (`app.add_typer(users)`, `typer.main.get_command(tools)`). Such
/// a read only may load the import: heki does not establish that the call runs after the
/// registration. CPython 3.15 with Typer 0.27.2 loads `mod_a`, `mod_b` and `mod_d` of the first
/// module and `mod_a` of the second, and runs no command of `other`: a different application, one
/// only a function nothing calls runs, and a parameter of the same name read nothing.
#[test]
fn an_application_run_while_the_module_loads_reads_its_commands_annotations() {
    let p = Project::new("imports_lazy_application_run");
    p.write(
        "cli.py",
        "\
import typer
lazy import mod_a
lazy import mod_b
lazy import mod_c
lazy import mod_d

app = typer.Typer()
users = typer.Typer()
other = typer.Typer()
tools = typer.Typer()


@app.command()
def sync(value: mod_a.Text): ...


@users.command()
def create(value: mod_b.Text): ...


@other.command()
def plain(value: mod_c.Text): ...


@tools.command()
def build(value: mod_d.Text): ...


app.add_typer(users)
click_command = typer.main.get_command(tools)
app(args=[\"sync\", \"x\"], standalone_mode=False)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[1..],
        strings(&[
            "2 import open always -> mod_a",
            "3 import open always -> mod_b",
            "4 import lazy always -> mod_c",
            "5 import open always -> mod_d",
        ])
    );
    p.write(
        "cli.py",
        "\
import typer
lazy import mod_a
lazy import mod_b

app = typer.Typer()
other = typer.Typer()
runner = app


@app.command()
def sync(value: mod_a.Text): ...


@other.command()
def plain(value: mod_b.Text): ...


def main():
    runner()


def later():
    other()


def run(other):
    other()


main()
run(print)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[1..],
        strings(&[
            "2 import open always -> mod_a",
            "3 import lazy always -> mod_b",
        ])
    );
    p.write(
        "cli.py",
        "\
import typer
lazy import mod_a

app = typer.Typer()


@app.command()
def sync(value: mod_a.Text): ...


if __name__ == \"__main__\":
    app()
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[1..],
        strings(&["2 import open always -> mod_a"])
    );
}

/// A library function the catalog says reads the annotations of what it is passed
/// (`typing.get_type_hints`, `inspect.signature`, `typer.run`), called while the module loads,
/// reads those of the function the module defines that it is handed first: in the module body,
/// also a decorated one, under `if __name__ == "__main__":`, and in a function the module body
/// calls. Such a read only may load the import. A function nothing calls while the module loads,
/// a reader or a function a parameter holds, and a function of another module read nothing of
/// the module. CPython 3.15 with Typer 0.27.2 loads `mod_a`, `mod_b` and `mod_d` of the first
/// module, `mod_b` of the second, and nothing of the third on import (`mod_a` run as a script).
#[test]
fn a_function_handed_to_a_reader_while_the_module_loads_has_its_annotations_read() {
    let p = Project::new("imports_lazy_handed_to_reader");
    p.write("helpers.py", "def main(value: str): ...\n");
    p.write(
        "cli.py",
        "\
import inspect
import typing

import typer

lazy import mod_a
lazy import mod_b
lazy import mod_c
lazy import mod_d


def logged(f):
    return f


def hinted(value: mod_a.Text): ...


@logged
def signed(value: mod_b.Text): ...


def plain(value: mod_c.Text): ...


def main(value: mod_d.Text): ...


HINTS = typing.get_type_hints(hinted)
SIGNATURE = inspect.signature(signed)
typer.run(main)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[3..],
        strings(&[
            "6 import open always -> mod_a",
            "7 import open always -> mod_b",
            "8 import lazy always -> mod_c",
            "9 import open always -> mod_d",
        ])
    );
    p.write(
        "cli.py",
        "\
import typing

from typer import run

lazy import mod_a
lazy import mod_b
lazy import mod_c


def main(value: mod_a.Text): ...


def plain(value: mod_b.Text): ...


def unused(value: mod_c.Text): ...


def other(value: str): ...


def describe():
    return typing.get_type_hints(plain)


def stop(run):
    run(unused)


def later():
    run(unused)


def start(main):
    run(main)


HINTS = describe()
stop(print)
start(other)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[2..],
        strings(&[
            "5 import lazy always -> mod_a",
            "6 import open always -> mod_b",
            "7 import lazy always -> mod_c",
        ])
    );
    p.write(
        "cli.py",
        "\
import typer

from helpers import main

lazy import mod_a
lazy import mod_b


def command(value: mod_a.Text): ...


def tool(value: mod_b.Text): ...


if __name__ == \"__main__\":
    typer.run(command)
typer.run(main)
",
    );
    let (code, report, err) = imports(&p, "cli", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "cli")[2..],
        strings(&[
            "5 import open always -> mod_a",
            "6 import lazy always -> mod_b",
        ])
    );
}

/// `NamedTuple` reads the fields only of a class naming it among its bases: the class it makes
/// is a plain `tuple` subclass, so a class deriving from that one has no fields read (CPython
/// 3.15 leaves `mod_a` unloaded). A typed dict's metaclass reads those of every class deriving
/// from it, so `mod_b` loads in the body of `Extra`.
#[test]
fn named_tuple_reads_only_the_fields_of_a_class_naming_it() {
    let p = Project::new("imports_lazy_named_tuple_subclass");
    p.write(
        "rows.py",
        "\
from typing import NamedTuple, TypedDict
lazy import mod_a
lazy import mod_b
lazy import mod_c


class Row(NamedTuple):
    x: mod_c.T


class Derived(Row):
    y: mod_a.T


class Base(TypedDict):
    x: int


class Extra(Base):
    y: mod_b.T
",
    );
    let (code, report, err) = imports(&p, "rows", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "rows")[2..],
        strings(&[
            "2 import lazy always -> mod_a",
            "3 import body always -> mod_b",
            "4 import body always -> mod_c",
        ])
    );
}

/// The `register` of a `singledispatch` function applied under another decorator (`cache`)
/// still reads the annotations of the function it registers: the wrapper keeps the attribute,
/// and CPython 3.15 loads `mod_a` there. A function an assignment binds is not followed, so
/// `mod_b`, which CPython also loads, stays lazy in the report.
#[test]
fn register_of_a_singledispatch_function_under_another_decorator_reads_annotations() {
    let p = Project::new("imports_lazy_register_under_cache");
    p.write(
        "dispatch.py",
        "\
import functools
from functools import singledispatch
lazy import mod_a
lazy import mod_b


@functools.cache
@singledispatch
def show(value): ...


@show.register
def _(value: mod_a.T): ...


def plain(value): ...


shown = singledispatch(plain)


@shown.register
def _(value: mod_b.T): ...
",
    );
    let (code, report, err) = imports(&p, "dispatch", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "dispatch")[2..],
        strings(&[
            "3 import body always -> mod_a",
            "4 import lazy always -> mod_b",
        ])
    );
}

/// An annotation reads the names of its value, however it spells them: a string in parts, one with
/// an escape, and letters Python takes for others. CPython 3.15 loads each module as `register`
/// evaluates the annotation.
#[test]
fn an_annotation_reads_a_name_it_does_not_spell() {
    let p = Project::new("imports_lazy_encoded_annotations");
    p.write(
        "dispatch.py",
        &r#"from functools import singledispatch
lazy import mod_a
lazy import mod_b
lazy import mod_c
lazy import mod_d


@singledispatch
def show(value): ...


@show.register
def _(value: "mod_" "a.T"): ...


@show.register
def _(value: "m\x6fd_b.T"): ...


@show.register
def _(value: "WIDEod_c.T"): ...


@show.register
def _(value: "mod_e.T"): ...
"#
        .replace("WIDE", "\u{ff4d}"),
    );
    let (code, report, err) = imports(&p, "dispatch", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "dispatch")[1..],
        strings(&[
            "2 import body always -> mod_a",
            "3 import body always -> mod_b",
            "4 import body always -> mod_c",
            "5 import lazy always -> mod_d",
        ])
    );
}

/// The annotations of a decorated function without parameters are evaluated in the block that
/// runs its `def`, not in the function: a nested function's parameters and the function's own
/// local `mod_a` do not shadow the module's `mod_a` (CPython 3.15 resolves `-> mod_a.T` to the
/// import). Inside `outer`, its local `mod_b` is what the return annotation of `made` reads.
#[test]
fn annotation_scope_of_a_function_without_parameters_is_the_block_running_its_def() {
    let p = Project::new("imports_lazy_annotation_scope_without_parameters");
    p.write(
        "made.py",
        "\
from typeguard import typechecked
lazy import mod_a
lazy import mod_b


@typechecked
def make() -> mod_a.T:
    mod_a = 1

    def inner(value): ...

    return inner


def outer():
    mod_b = int

    @typechecked
    def made() -> mod_b:
        def inner(value): ...

        return inner

    return made


MADE = outer()
",
    );
    let (code, report, err) = imports(&p, "made", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "made")[1..],
        strings(&[
            "2 import open always -> mod_a",
            "3 import lazy always -> mod_b"
        ])
    );
}

/// Under `from __future__ import annotations` every annotation is a string. Of a string the
/// standard library `dataclass` reads the leading name only (`json` of `json.JSONDecoder`, none
/// of `type[csv.Dialect] | None`), `register` evaluates it, a named tuple keeps it, and a reader
/// whose handling of strings the catalog does not say may read any name it spells (open).
#[test]
fn string_annotations_load_what_their_reader_reads_of_them() {
    let p = Project::new("imports_lazy_string_annotations");
    p.write(
        "readers_future.py",
        "\
from __future__ import annotations
import typing
from dataclasses import dataclass
from functools import singledispatch
from typing import NamedTuple
from attrs import define
lazy import json
lazy import csv
lazy import decimal
lazy import fractions
lazy import textwrap


@dataclass
class Record:
    data: json.JSONDecoder
    dialect: type[csv.Dialect] | None
    limit: typing.ClassVar[int] = 0


@singledispatch
def show(value): ...


@show.register
def _(value: decimal.Decimal): ...


class Row(NamedTuple):
    value: fractions.Fraction


@define
class Wrapped:
    wrapper: textwrap.TextWrapper
    broken: \"V[\"
",
    );
    let (code, report, err) = imports(&p, "readers_future", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "readers_future")[6..],
        strings(&[
            "7 import body always -> json",
            "8 import lazy always -> csv",
            "9 import body always -> decimal",
            "10 import lazy always -> fractions",
            "11 import open always -> textwrap",
        ])
    );
    let (_, text, _) = p.heki(&[
        "inspect",
        "--imports",
        "readers_future",
        "--target-version",
        "py315",
        ".",
    ]);
    for line in [
        "    7:13  import: json (stdlib)  [body, unconditional]",
        "    8:13  import: csv (stdlib)  [lazy, unconditional]",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

/// CPython applies `__lazy_modules__` to a relative import by the absolute name it resolves
/// to, and reads a `frozenset` / `set` / `tuple` / `list` call on a display, and f-strings of
/// `__spec__.parent`, `__package__` and `__name__`. Whatever else the list holds leaves the
/// imports open: an unknown placeholder, a relative import climbing past the top package, a
/// module run as `__main__`.
#[test]
fn lazy_modules_entries_resolve_relative_names_calls_and_f_strings() {
    let p = Project::new("imports_lazy_modules_entries");
    p.write("pkg/__init__.py", "");
    for m in ["x", "y", "z", "w", "v", "u"] {
        p.write(&format!("pkg/{m}.py"), "n = 1\n");
    }
    p.write(
        "pkg/main.py",
        "\
__lazy_modules__ = frozenset({\"pkg.x\", f\"{__spec__.parent}.y\", f\"{__package__}.w\", __name__ + \"\", \"pkg\"})
from .x import n
from .y import n as ny
from .z import n as nz
from .w import n as nw
from ..up import n as nup
from . import u
",
    );
    p.write(
        "pkg/tupled.py",
        "__lazy_modules__ = tuple([\"pkg.x\"])\nfrom .x import n\nfrom .z import n as nz\n",
    );
    p.write(
        "pkg/unknown.py",
        "__lazy_modules__ = [f\"{other}.x\"]\nfrom .x import n\nimport pkg.y\n",
    );
    p.write(
        "pkg/__main__.py",
        "__lazy_modules__ = [f\"{__name__}.x\", \"pkg.y\"]\nimport pkg.x\nimport pkg.y\n",
    );
    p.write(
        "top.py",
        "__lazy_modules__ = [f\"{__spec__.parent}.x\", \"x\"]\nimport x\nimport pkg\n",
    );
    let py315 = ["--target-version", "py315"];
    let (code, report, err) = imports(&p, "pkg.main", &py315);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "pkg.main"),
        strings(&[
            "2 from n lazy always -> pkg.x",
            "3 from n lazy always -> pkg.y",
            "4 from n body always -> pkg.z",
            "5 from n lazy always -> pkg.w",
            "6 from n open always -> - ! ",
            "7 from u lazy always -> pkg.u",
        ])
    );
    let (_, report, _) = imports(&p, "pkg.tupled", &py315);
    assert_eq!(
        sites(&report, "pkg.tupled"),
        strings(&[
            "2 from n lazy always -> pkg.x",
            "3 from n body always -> pkg.z"
        ])
    );
    let (_, report, _) = imports(&p, "pkg.unknown", &py315);
    assert_eq!(
        sites(&report, "pkg.unknown"),
        strings(&[
            "2 from n open always -> pkg.x",
            "3 import open always -> pkg.y"
        ])
    );
    let (_, report, _) = imports(&p, "pkg.__main__", &py315);
    assert_eq!(
        sites(&report, "pkg.__main__"),
        strings(&[
            "2 import open always -> pkg.x",
            "3 import open always -> pkg.y"
        ])
    );
    let (_, report, _) = imports(&p, "top", &py315);
    assert_eq!(
        sites(&report, "top"),
        strings(&["2 import lazy always -> x", "3 import body always -> pkg"])
    );
}

/// An f-string joined to a plain literal is read as one string. A call on an attribute (the
/// builtins reached through a module), a constructor call on another call, and a `%` format
/// are values heki does not read: the imports stay open.
#[test]
fn lazy_modules_read_joined_literals_and_leave_other_values_open() {
    let p = Project::new("imports_lazy_modules_other_values");
    p.write("pkg/__init__.py", "").write("pkg/x.py", "n = 1\n");
    p.write(
        "pkg/joined.py",
        "__lazy_modules__ = [f\"{__package__}\" \".x\"]\nfrom .x import n\n",
    );
    p.write(
        "pkg/attr.py",
        "import builtins\n__lazy_modules__ = builtins.frozenset([\"pkg.x\"])\nfrom .x import n\n",
    );
    p.write(
        "pkg/nested.py",
        "__lazy_modules__ = frozenset(list([\"pkg.x\"]))\nfrom .x import n\n",
    );
    p.write(
        "pkg/formatted.py",
        "__lazy_modules__ = [\"pkg.%s\" % \"x\"]\nfrom .x import n\n",
    );
    let py315 = ["--target-version", "py315"];
    let (code, report, err) = imports(&p, "pkg.joined", &py315);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "pkg.joined"),
        strings(&["2 from n lazy always -> pkg.x"])
    );
    let (_, report, _) = imports(&p, "pkg.attr", &py315);
    assert_eq!(
        sites(&report, "pkg.attr"),
        strings(&[
            "1 import open always -> builtins",
            "3 from n open always -> pkg.x"
        ])
    );
    for name in ["pkg.nested", "pkg.formatted"] {
        let (_, report, _) = imports(&p, name, &py315);
        assert_eq!(
            sites(&report, name),
            strings(&["2 from n open always -> pkg.x"])
        );
    }
    // A class body or a function declaring the constructor or `__package__` `global` and binding
    // it rebinds the module's: the call or the name may not give what CPython's would.
    p.write(
        "pkg/rebound.py",
        "class Patch:\n    global frozenset\n    frozenset = lambda xs: ()\n\n\n\
         __lazy_modules__ = frozenset([\"pkg.x\"])\nfrom .x import n\n",
    );
    p.write(
        "pkg/renamed.py",
        "def rename():\n    global __package__\n    __package__ = \"other\"\n\n\nrename()\n\
         __lazy_modules__ = [f\"{__package__}.x\"]\nimport pkg.x\n",
    );
    let (_, report, _) = imports(&p, "pkg.rebound", &py315);
    assert_eq!(
        sites(&report, "pkg.rebound"),
        strings(&["7 from n open always -> pkg.x"])
    );
    let (_, report, _) = imports(&p, "pkg.renamed", &py315);
    assert_eq!(
        sites(&report, "pkg.renamed"),
        strings(&["8 import open always -> pkg.x"])
    );
}

/// A `del` of a name a class body binds, or of a local of a function the module body calls,
/// reads nothing: the lazy import of the name stays lazy. A read of the name after the `del`
/// falls back to the global, which loads the module there.
#[test]
fn a_deletion_while_the_module_loads_reads_no_lazy_import() {
    let p = Project::new("imports_lazy_deletions");
    p.write(
        "lazy_deleted.py",
        "\
lazy import json
lazy import csv
lazy import decimal


class C:
    json = 1
    del json


class D:
    csv = 1
    del csv
    READER = csv.reader


def _init():
    decimal = 1
    del decimal


_init()
",
    );
    let (code, report, err) = imports(&p, "lazy_deleted", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "lazy_deleted"),
        strings(&[
            "1 import lazy always -> json",
            "2 import body -> csv",
            "3 import lazy always -> decimal",
        ])
    );
}

/// A read of a lazily imported name loads the module of the binding it sees: of a name bound
/// twice, the later one; of a name bound on each branch, or rebound in a `try` body or by a
/// star import, maybe the lazy one; of a name rebound before any read, none. A read after a
/// `with` statement also sees the bindings its body held where it may have raised, since the
/// manager may suppress the exception. A read heki cannot place among several bindings (in a
/// class body) leaves them open.
#[test]
fn a_lazy_read_loads_the_import_whose_binding_it_sees() {
    let p = Project::new("imports_lazy_bindings");
    p.write(
        "lazy_names.py",
        "\
import sys
lazy import fractions as dep
lazy import decimal as dep
NUMBER = dep.Decimal
if sys.version_info >= (3, 15):
    lazy import tomllib as toml
else:
    lazy import plistlib as toml
LOADS = toml.loads
lazy import shlex
shlex = None
SPLIT = shlex
lazy import json
lazy import csv as json
class Table:
    dumps = json.dumps
lazy import heapq
class Queue:
    push = heapq.heappush
lazy import pickle as serializer
try:
    serializer = make_serializer()
except Exception:
    pass
DUMP = serializer.dumps
",
    )
    .write(
        "lazy_star.py",
        "lazy import string as join\nfrom os.path import *\nJOINED = join\n",
    )
    .write(
        "lazy_with.py",
        "\
import contextlib
lazy import fractions as dep
with contextlib.suppress(NameError):
    lazy import decimal as dep
    probe()
    dep = None
VALUE = dep
",
    );
    let (code, report, err) = imports(&p, "lazy_names", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "lazy_names"),
        strings(&[
            "1 import body always -> sys",
            "2 import lazy always -> fractions",
            "3 import body always -> decimal",
            "6 import body -> tomllib",
            "8 import body -> plistlib",
            "10 import lazy always -> shlex",
            "13 import open always -> json",
            "14 import open always -> csv",
            "17 import body -> heapq",
            "20 import body -> pickle",
        ])
    );
    assert_eq!(
        loads(&report, "lazy_names"),
        (vec![], strings(&["decimal", "sys"]))
    );
    let (_, report, _) = imports(&p, "lazy_star", &["--target-version", "py315"]);
    assert_eq!(
        sites(&report, "lazy_star"),
        strings(&["1 import body -> string", "2 star body always -> os.path"])
    );
    let (_, report, _) = imports(&p, "lazy_with", &["--target-version", "py315"]);
    assert_eq!(
        sites(&report, "lazy_with"),
        strings(&[
            "1 import body always -> contextlib",
            "2 import body -> fractions",
            "4 import body -> decimal",
        ])
    );
}

/// A lazy import loads at the first read of its binding, so an `ImportError` handler around
/// that read takes its failure: it is guarded when every read that may load it is.
#[test]
fn a_lazy_import_is_guarded_by_the_handler_around_the_read_loading_it() {
    let p = Project::new("imports_lazy_guarded");
    p.write(
        "optional.py",
        "\
lazy import zipfile
lazy import tarfile
try:
    zipfile.ZipFile
except ImportError:
    pass
try:
    tarfile.open
except ImportError:
    pass
ARCHIVE = tarfile.TarFile
",
    );
    let (code, report, err) = imports(&p, "optional", &["--target-version", "py315"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "optional"),
        strings(&[
            "1 import body guarded always -> zipfile",
            "2 import body always -> tarfile",
        ])
    );
    assert_eq!(loads(&report, "optional"), (vec![], strings(&["tarfile"])));
}

/// The classes of an `except` clause are its expression's: a comment inside a clause written
/// over several lines names no class, nor does an argument of a call in the clause, and a
/// clause that may not take the failure does not hide the later one that does. Each element of
/// a tuple counts, written with or without parentheses (Python 3.14).
#[test]
fn the_classes_of_an_except_clause_are_read_from_its_expression() {
    let p = Project::new("imports_clause_classes");
    p.write(
        "optional.py",
        "\
try:
    import commented
except (
    OSError,  # see notes, ImportError
):
    raise
except ImportError:
    pass
try:
    import called
except pick(OSError, ImportError):
    raise
except ImportError:
    pass
try:
    import taken
except OSError, ImportError:
    raise
except ImportError:
    pass
try:
    import taken_star
except* OSError, ImportError:
    raise
except* ImportError:
    pass
try:
    import mixed
except (OSError,  # fallback
        ImportError):
    pass
try:
    import other
except (
    OSError,  # ImportError, ModuleNotFoundError
):
    pass
",
    );
    let (code, report, err) = imports(&p, "optional", &["--target-version", "py314"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "optional"),
        strings(&[
            "2 import body guarded always -> commented",
            "10 import body guarded always -> called",
            "16 import body always -> taken",
            "22 import body always -> taken_star",
            "28 import body guarded always -> mixed",
            "33 import body always -> other",
        ])
    );
}

/// A module body past its IR budget is left unmodeled, star imports on a branch included.
#[test]
fn a_star_import_in_a_module_body_past_its_budget_is_not_placed() {
    let names: Vec<String> = (0..200).map(|i| format!("a{i}")).collect();
    let mut lines = vec![
        "import os".to_owned(),
        "if os.name:".to_owned(),
        "    from os.path import *".to_owned(),
    ];
    let small = lines.join("\n") + "\n";
    lines.push(format!("{} = 0", names.join(" = ")));
    lines.extend(std::iter::repeat_n(
        "if os.name:\n    pass".to_owned(),
        1000,
    ));
    lines.push(format!("print({})", names.join(", ")));
    let p = Project::new("imports_star_past_budget");
    p.write("large.py", &(lines.join("\n") + "\n"))
        .write("small.py", &small);
    let (code, report, err) = imports(&p, "*", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(module(&report, "large")["imports"], json!([]));
    assert_eq!(
        sites(&report, "small"),
        strings(&["1 import body always -> os", "3 star body -> os.path"])
    );
}

/// A by-name import whose module the code does not fix, and the from-import of a package's
/// name bound before its submodule is imported, are open; so is a module whose `__path__`
/// may lead the import elsewhere.
#[test]
fn imports_heki_cannot_decide_load_only_what_they_certainly_load() {
    let p = app();
    let (_, report, _) = imports(&p, "app.util", &[]);
    let util = &modules(&report)[0];
    let last = &util["imports"][24];
    assert_eq!(
        (&last["line"], &last["target"], &last.get("may_load")),
        (&json!(40), &Value::Null, &None)
    );
    let (project, _) = loads(&report, "app.util");
    assert_eq!(project, strings(&["app", "app.helpers", "app.parse"]));
}

#[test]
fn a_src_layout_has_package_and_development_code() {
    let p = Project::new("imports_src");
    p.write("pyproject.toml", "[project]\nname = \"acme\"\n")
        .write("src/acme/__init__.py", "from acme.core import engine\n")
        .write("src/acme/core/__init__.py", "")
        .write("src/acme/core/engine.py", "from ..settings import DEBUG\n")
        .write("src/acme/settings.py", "DEBUG = False\n")
        .write("tools/release.py", "import acme\n")
        .write("tests/conftest.py", "");
    let (code, report, err) = imports(&p, "*", &[]);
    assert_eq!(code, 0, "{err}");
    let kinds: Vec<(&str, &str, &str)> = modules(&report)
        .iter()
        .map(|m| {
            (
                m["module"].as_str().unwrap(),
                m["path"].as_str().unwrap(),
                m["kind"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("acme", "src/acme/__init__.py", "package"),
            ("acme.core", "src/acme/core/__init__.py", "package"),
            ("acme.core.engine", "src/acme/core/engine.py", "package"),
            ("acme.settings", "src/acme/settings.py", "package"),
            ("tests.conftest", "tests/conftest.py", "development"),
            ("tools.release", "tools/release.py", "development"),
        ]
    );
    assert_eq!(
        sites(&report, "acme.core.engine"),
        strings(&["1 from DEBUG body always -> acme.settings"])
    );
    assert_eq!(
        loads(&report, "tools.release").0,
        strings(&["acme", "acme.core", "acme.core.engine", "acme.settings"])
    );
}

/// A build that names what it ships leaves the rest out, also below a source root and in a
/// package named like the project: heki cannot tell what else ships it.
#[test]
fn a_module_the_build_leaves_out_is_open() {
    const FILES: [&str; 5] = [
        "acme/__init__.py",
        "acme/sub/__init__.py",
        "acme/sub/x.py",
        "acme/tests/x.py",
        "helper.py",
    ];
    let (setuptools, hatch, uv) = ("setuptools.build_meta", "hatchling.build", "uv_build");
    // The build backend, its settings, and the kinds of the files in a src layout, by the first
    // letter of `package`, `test`, `development` and `open`.
    for (backend, settings, expected) in [
        // setuptools finds the packages itself, and a build heki does not read may ship all.
        (setuptools, "", "PPPTP"),
        ("poetry.core.masonry.api", "", "PPPTP"),
        (
            setuptools,
            "[tool.setuptools]\npy-modules = [\"entry\"]",
            "OOODO",
        ),
        (
            setuptools,
            "[tool.setuptools]\npackage-dir = { \"\" = \"src\" }\npy-modules = [\"helper\"]",
            "OOODP",
        ),
        (
            setuptools,
            "[tool.setuptools]\npackages = [\"acme\"]",
            "POOTO",
        ),
        (
            setuptools,
            "[tool.setuptools]\npackages = [\"acme\", \"acme.sub\"]",
            "PPPTO",
        ),
        // The names are the ones the settings spell.
        (
            setuptools,
            "[tool.setuptools]\npackages = [\"acme\", \"acme.Sub\"]",
            "POOTO",
        ),
        // With a module, setuptools ships the `__init__.py` of the package it is in.
        (
            setuptools,
            "[tool.setuptools]\npackage-dir = { \"\" = \"src\" }\npy-modules = [\"acme.sub.x\"]",
            "OPPDO",
        ),
        // An empty list says that nothing ships.
        (setuptools, "[tool.setuptools]\npackages = []", "OOODO"),
        (setuptools, "[tool.setuptools]\npy-modules = []", "OOODO"),
        // The path of a module.
        (
            hatch,
            "[tool.hatch.build.targets.wheel]\npackages = [\"src/helper.py\"]",
            "OOODP",
        ),
        // A directory heki names no modules from, and a setting heki does not read, may ship what
        // the others do not name.
        (
            setuptools,
            "[tool.setuptools]\npackages = [\"acme\"]\npackage-dir = { acme = \"lib/acme\" }",
            "PPPTP",
        ),
        (
            setuptools,
            "[tool.setuptools]\npackage-dir = { \"\" = \"lib\" }",
            "PPPTP",
        ),
        (
            uv,
            "[tool.uv.build-backend]\nmodule-root = \"lib\"",
            "PPPTP",
        ),
        (
            uv,
            "[tool.uv.build-backend]\nmodule-root = \"src\"",
            "PPPTO",
        ),
        (
            hatch,
            "[tool.hatch.build.targets.wheel]\npackages = [\"src/acme\"]\nforce-include = { lib = \"helper\" }",
            "PPPTP",
        ),
        // The settings of a tool the project does not build with ship nothing.
        (
            setuptools,
            "[tool.hatch.build.targets.wheel]\npackages = [\"src/other\"]",
            "PPPTP",
        ),
        (uv, "[tool.setuptools]\npy-modules = [\"old\"]", "PPPTO"),
        // Hatch, uv and Flit ship all below a package, by default the one named like the project.
        (
            hatch,
            "[tool.hatch.build.targets.wheel]\npackages = [\"src/acme\"]",
            "PPPTO",
        ),
        (
            uv,
            "[tool.uv.build-backend]\nmodule-name = \"acme.sub\"",
            "OPPDO",
        ),
        (
            uv,
            "[tool.uv.build-backend]\nmodule-name = \"other\"",
            "OOODO",
        ),
        ("flit_core.buildapi", "", "PPPTO"),
    ] {
        for root in ["src/", ""] {
            let p = Project::new("imports_left_out");
            let settings = settings.replace("src/", root);
            let settings = if root.is_empty() {
                settings.replace("\"src\"", "\".\"")
            } else {
                settings
            };
            p.write(
                "pyproject.toml",
                &format!("[build-system]\nrequires = []\nbuild-backend = \"{backend}\"\n\n[project]\nname = \"Acme\"\nversion = \"0\"\n\n{settings}\n"),
            );
            for file in FILES {
                p.write(&format!("{root}{file}"), "");
            }
            let (code, report, err) = imports(&p, "*", &[]);
            assert_eq!(code, 0, "{err}");
            let kind = |file: &str| {
                let path = format!("{root}{file}");
                let of = modules(&report).iter().find(|m| m["path"] == path);
                match of.unwrap()["kind"].as_str().unwrap() {
                    "package" => 'P',
                    "package_test" => 'T',
                    "development" => 'D',
                    _ => 'O',
                }
            };
            // Nothing names a module beside the package of a flat layout.
            let expected = match (root, expected) {
                ("", "PPPTP") => "PPPTO",
                _ => expected,
            };
            assert_eq!(
                String::from_iter(FILES.map(kind)),
                expected,
                "{root} {backend} {settings}"
            );
        }
    }
}

/// `py-modules` names its modules also below a source root of more than one directory.
#[test]
fn a_listed_module_below_a_nested_root_is_package_code() {
    let p = Project::new("imports_nested_root");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"dist\"\nversion = \"0\"\n\n[tool.setuptools]\n\
         package-dir = { \"\" = \"lib/python\" }\npy-modules = [\"acme\"]\n\n\
         [tool.heki]\nsrc = [\"lib/python\"]\n",
    );
    p.write("lib/python/acme.py", "");
    p.write("lib/python/other.py", "");
    let (code, report, err) = imports(&p, "*", &[]);
    assert_eq!(code, 0, "{err}");
    let kinds: Vec<_> = (modules(&report).iter())
        .map(|m| (m["module"].as_str().unwrap(), m["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(kinds, [("acme", "package"), ("other", "open")]);
}

#[test]
fn a_src_without_python_leaves_the_root_package_its_code() {
    let p = Project::new("imports_src_rust");
    p.write("pyproject.toml", "[project]\nname = \"mypkg\"\n")
        .write("src/lib.rs", "")
        .write("mypkg/__init__.py", "")
        .write("mypkg/api.py", "import os\n")
        .write("tests/test_api.py", "import mypkg.api\n");
    let kinds = |p: &Project| {
        let (code, report, err) = imports(p, "*", &[]);
        assert_eq!(code, 0, "{err}");
        modules(&report)
            .iter()
            .map(|m| {
                format!(
                    "{} {}",
                    m["module"].as_str().unwrap(),
                    m["kind"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(&p),
        [
            "mypkg package",
            "mypkg.api package",
            "tests.test_api development"
        ]
    );
    // A Python file below `src/` makes it the source root of a src layout.
    p.write("src/tool.py", "");
    assert_eq!(
        kinds(&p),
        [
            "mypkg development",
            "mypkg.api development",
            "tests.test_api development",
            "tool package"
        ]
    );
}

#[test]
fn a_query_naming_no_module_fails() {
    let p = Project::new("imports_errors");
    p.write("pkg/__init__.py", "");
    let (code, v, err) = imports(&p, "nothing.here", &[]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["kind"], "unknown");
    assert!(
        err.contains("no module of the project is named `nothing.here`"),
        "{err}"
    );
    // As text, the error is all the output.
    let (code, out, err) = p.heki(&["inspect", "--imports", "nothing.here"]);
    assert_eq!(code, 2);
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("no module of the project is named `nothing.here`"),
        "{err}"
    );
    let (code, v, _) = imports(&p, "a:b:c", &[]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["kind"], "invalid");
    let (code, _, err) = p.heki(&["inspect", "--imports", "--callers", "pkg"]);
    assert_eq!(code, 2);
    assert!(err.contains("cannot be used with"), "{err}");
}

/// A project root that is a package names its modules top-level, and the package itself names no
/// module heki knows: a `from` import of it takes the module of the name, relatively or by the
/// root's own name, unless the package binds the name itself.
#[test]
fn an_import_from_the_root_package_takes_its_module() {
    let p = Project::new("imports_root_package");
    let own = p.dir.file_name().unwrap().to_str().unwrap();
    p.write("__init__.py", "from . import d\nfrom .b import VALUE as c\n")
        .write(
            "a.py",
            &format!(
                "from . import b\nfrom .b import VALUE\nfrom . import c\nfrom . import missing\nfrom {own} import b\nfrom {own} import c\nimport {own}.b\nfrom {own}.b import VALUE\nfrom {own} import missing\nfrom . import *\nfrom {own} import d\nfrom . import d\n"
            ),
        )
        .write("b.py", "VALUE = 1\n")
        .write("c.py", "")
        .write("d.py", "");
    let (code, report, err) = imports(&p, "a", &[]);
    assert_eq!(code, 0, "{err}");
    let external = format!("9 from missing body always -> {own} | {own}.missing");
    let bound = format!("6 from c body always -> {own} | {own}.c");
    let reexported = format!("11 from d body always -> {own} | {own}.d");
    assert_eq!(
        sites(&report, "a"),
        strings(&[
            "1 from b body always -> b",
            "2 from VALUE body always -> b",
            "3 from c body always -> -",
            "4 from missing body always -> -",
            "5 from b body always -> b",
            &bound,
            "7 import body always -> b",
            "8 from VALUE body always -> b",
            &external,
            "10 star body always -> -",
            &reexported,
            "12 from d body always -> -",
        ])
    );
}

/// `heki inspect --imports '*'` walks what every module of a long chain loads: the walks
/// share one budget, and past it the rest say so.
#[test]
fn modules_past_the_budget_of_the_walks_load_what_heki_cannot_tell() {
    let p = Project::new("imports_long_chain");
    for i in 0..300 {
        p.write(&format!("m{i}.py"), &format!("import m{}\n", i + 1));
    }
    p.write("m300.py", "");
    let (code, out, err) = p.heki(&["inspect", "--imports", "*", "."]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("m0 (m0.py, open code)"), "{out}");
    assert!(
        out.contains("  loads while it loads: unknown (past the walks' budget)\n"),
        "{out}"
    );
}

/// How each site names its modules: by the full name, relative to its own module (leading dots,
/// or a relative name anchored at the module's own `__package__`; one anchored at a package the
/// code spells is no such name), or both, for a by-name import given both kinds of names; nothing
/// for a site whose modules heki cannot name.
#[test]
fn each_site_says_how_it_names_its_modules() {
    let p = Project::new("imports_spelling");
    p.write("pkg/__init__.py", "").write("pkg/b.py", "").write(
        "pkg/a.py",
        "import importlib\nfrom . import b\n\n\ndef load(flag: bool) -> object:\n    importlib.import_module(\".b\", __package__)\n    importlib.import_module(\".b\", \"pkg\")\n    __import__(\"b\", globals(), None, [], 1)\n    return importlib.import_module(\".b\" if flag else \"json\", __package__)\n",
    );
    let (code, report, err) = imports(&p, "pkg.a", &[]);
    assert_eq!(code, 0, "{err}");
    let mut spellings: Vec<(u64, &str)> = (module(&report, "pkg.a")["imports"].as_array().unwrap())
        .iter()
        .map(|s| {
            (
                s["line"].as_u64().unwrap(),
                s["spelling"].as_str().unwrap_or("-"),
            )
        })
        .collect();
    spellings.sort_unstable();
    assert_eq!(
        spellings,
        [
            (1, "absolute"),
            (2, "relative"),
            (6, "relative"),
            (7, "absolute"),
            (8, "-"),
            (9, "mixed")
        ]
    );
    let (_, out, _) = p.heki(&["inspect", "--imports", "pkg.a", "."]);
    for line in [
        "    1:8  import: importlib (stdlib)  [body, unconditional]",
        "    2:15  from-import of `b`: pkg.b (project)  [body, relative, unconditional]",
        "    8:5  import by name: unknown  [function, in `load`, unconditional]",
        "    9:12  import by name: one of the modules below  [function, relative and absolute names, in `load`, unconditional]",
    ] {
        assert!(out.contains(line), "{line}\n{out}");
    }
}

/// A call that may import a module by name (a method named like `import_module` on an object of
/// unknown class, a name that may be bound to `importlib.import_module`) is a site whose
/// modules are open and which loads nothing certainly.
#[test]
fn a_call_that_may_import_by_name_is_a_site_with_open_modules() {
    let p = Project::new("imports_maybe_by_name");
    p.write("app/__init__.py", "").write(
        "app/load.py",
        "import importlib\n\n\ndef through(loader):\n    return loader.import_module(\"json\")\n\n\ndef either(flag):\n    load = importlib.import_module if flag else print\n    return load(\"json\")\n",
    );
    let (code, report, err) = imports(&p, "app.load", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sites(&report, "app.load"),
        strings(&[
            "1 import body always -> importlib",
            "5 maybe_by_name function in through always -> -",
            "10 maybe_by_name function in either always -> -",
        ])
    );
}
