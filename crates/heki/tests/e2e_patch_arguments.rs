//! The arguments of patch calls (`[[patches]]`) by keyword as by position, and `patch.dict` on
//! a container of unknown class or on a namespace, end to end through the real binary: a
//! keyword takes the position of the parameter it names, `patch.dict(d, values)` stores the
//! items of `values` as `d.update(values)` does, and a store into a namespace dictionary writes
//! the names it stores.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, function)` of every diagnostic, sorted.
fn found(p: &Project) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                message.split('`').nth(1).unwrap_or("").to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn at(line: u64, code: &str, func: &str) -> (u64, String, String) {
    (line, code.to_owned(), func.to_owned())
}

const API: &str = "def run():\n    pass\n\n\nclass Client:\n    def send(self):\n        pass\n\n\nREGISTRY = {}\n";

const CONTRACT: &str = r#"[project]
name = "patches"
version = "0"
dependencies = ["pytest", "pytest-mock"]

[[tool.heki.write-owners]]
name = "api"
targets = ["pkg.api.run", "pkg.api.REGISTRY", "pkg.api.Client.send", 'sys.modules["pkg.*"]', 'os.environ["APP_MODE"]']
allowed-writers = ["pkg.*"]
"#;

fn project(name: &str, pyproject: &str, test: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject)
        .write("pkg/__init__.py", "")
        .write("pkg/api.py", API)
        .write("tests/__init__.py", "")
        .write("tests/test_api.py", test);
    p
}

/// `strict`: the contract reports the writes heki cannot tie (`unresolved = "report"`), else none
/// (`"ignore"`).
fn contract(strict: bool) -> String {
    let unresolved = if strict {
        "unresolved = \"report\"\n"
    } else {
        "unresolved = \"ignore\"\n"
    };
    format!("{CONTRACT}{unresolved}")
}

const KEYWORDS: &str = r#"import os
import sys
from unittest import mock

import pkg.api
from pkg.api import Client


def f():
    pass


def test_keywords(monkeypatch, mocker):
    with mock.patch(target="pkg.api.run"):
        pass
    with mock.patch.object(target=pkg.api, attribute="run", new=f):
        pass
    monkeypatch.setattr(pkg.api, name="run", value=f)
    monkeypatch.setattr(target=Client, name="send", value=f)
    monkeypatch.delattr(target=Client, name="send")
    monkeypatch.setattr(target="pkg.api.run", name=f)
    monkeypatch.setenv(name="APP_MODE", value="test")
    monkeypatch.delenv(name="APP_MODE")
    monkeypatch.setitem(os.environ, name="APP_MODE", value="v")
    monkeypatch.setitem(dic=sys.modules, name="pkg.api", value=f)
    with mock.patch.dict(in_dict="pkg.api.REGISTRY", values={"a": 1}):
        pass
    with mock.patch.multiple(target="pkg.api", run=f):
        pass
    mocker.patch(target="pkg.api.run")
    mocker.patch.object(target=Client, attribute="send", new=f)


@mock.patch(target="pkg.api.run")
def test_decorated(run):
    pass


@mock.patch.object(target=Client, attribute="send")
def test_decorated_object(send):
    pass


def test_other_names(monkeypatch):
    with mock.patch(target="pkg.api.Client"):
        pass
    with mock.patch.object(target=pkg.api, attribute="Client", new=f):
        pass
    monkeypatch.setattr(pkg.api, name="Client", value=f)
    monkeypatch.setenv(name="OTHER", value="1")
    monkeypatch.delenv(name="OTHER", raising=False)
    monkeypatch.setitem(os.environ, name="OTHER", value="v")
    monkeypatch.setitem(dic=sys.modules, name="other", value=f)
    with mock.patch.multiple(target="pkg.api", Client=f):
        pass
"#;

/// A target, a name, a key, or a value passed by keyword is read as the one in its position.
#[test]
fn patch_calls_read_their_arguments_by_keyword() {
    let p = project("patch_keywords", &contract(false), KEYWORDS);
    let mut expected: Vec<_> = (14..=31)
        .filter(|line| ![15, 17, 27, 29].contains(line))
        .map(|line| at(line, "MUT201", "test_keywords"))
        .collect();
    expected.extend([
        at(34, "MUT201", "test_decorated"),
        at(39, "MUT201", "test_decorated_object"),
    ]);
    assert_eq!(found(&p), expected);
}

const DICTS: &str = r#"from unittest import mock

import pkg.api
from pkg.api import Client


def f():
    pass


def test_unknown(settings):
    with mock.patch.dict(settings, {"a": 1}):
        pass
    with mock.patch.dict(in_dict=settings, values={"a": 1}):
        pass


def test_known(d: dict[str, int]):
    with mock.patch.dict(d, {"a": 1}):
        pass


def test_instance(client: Client):
    with mock.patch.dict(client.__dict__, {"send": f}):
        pass
    with mock.patch.dict(vars(client), values={"send": f}):
        pass
    with mock.patch.dict(client.__dict__, {"other": f}):
        pass


def test_module():
    with mock.patch.dict(vars(pkg.api), {"run": f}):
        pass
    with mock.patch.dict(pkg.api.__dict__, run=f):
        pass
    with mock.patch.dict(pkg.api.__dict__, {"other": f}):
        pass


@mock.patch.dict(vars(pkg.api), {"run": f})
def test_decorated_namespace():
    pass


def test_display_changed(client: Client, name):
    values = {"other": f}
    values[name] = f
    with mock.patch.dict(client.__dict__, values):
        pass
    client.__dict__.update({"send": f})


def test_wrapped_display_changed(client: Client):
    values = dict({"send": f})
    values.clear()
    client.__dict__.update(values)


def test_wrapped_display(client: Client):
    client.__dict__.update(dict({"send": f}))


def test_unpacked_values(client: Client, extra):
    with mock.patch.dict(vars(client), {**extra, "send": f}):
        pass
    vars(client).update({**extra, "send": f})


def test_unpacked_keywords(client: Client, extra):
    with mock.patch.dict(vars(client), **extra):
        pass
"#;

/// `patch.dict` takes the branches of a subscript store: a container of unknown class is an
/// unresolved item write, a namespace dictionary writes the names its values and keywords give
/// (an unresolved write when a decorator's text, or a display or a copy of it changed after it is made, does not
/// give them), and a builtin dictionary writes no name. A namespace's own `update` given a display
/// writes its keys too.
#[test]
fn patch_dict_writes_what_its_container_holds() {
    // The items of a dictionary class, which a container of unknown class may be.
    let api = format!("{API}\n\nclass Registry(dict):\n    pass\n");
    let contract =
        |strict| contract(strict).replace("targets = [", "targets = [\"pkg.api.Registry[*]\", ");
    let project = |name: &str, pyproject: &str| {
        let p = project(name, pyproject, DICTS);
        p.write("pkg/api.py", &api);
        p
    };
    let p = project("patch_dicts", &contract(false));
    let names = vec![
        at(24, "MUT201", "test_instance"),
        at(26, "MUT201", "test_instance"),
        at(33, "MUT201", "test_module"),
        at(35, "MUT201", "test_module"),
        at(51, "MUT201", "test_display_changed"),
        at(61, "MUT201", "test_wrapped_display"),
    ];
    assert_eq!(found(&p), names);
    let p = project("patch_dicts_report", &contract(true));
    let mut strict = vec![
        at(12, "MUT205", "test_unknown"),
        at(14, "MUT205", "test_unknown"),
        at(41, "MUT205", "test_decorated_namespace"),
        at(49, "MUT205", "test_display_changed"),
        at(57, "MUT205", "test_wrapped_display_changed"),
        at(65, "MUT205", "test_unpacked_values"),
        at(67, "MUT205", "test_unpacked_values"),
        at(71, "MUT205", "test_unpacked_keywords"),
    ];
    strict.extend(names);
    strict.sort();
    assert_eq!(found(&p), strict);
}
