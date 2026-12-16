//! Patch calls are writes of what they replace (`[[patches]]`): pytest's `monkeypatch.setattr`
//! and the rest, `unittest.mock.patch` and its attributes, pytest-mock's `mocker.patch*` and
//! `spy`, end to end through the real binary. An object and a name, a dotted string (the
//! longest module prefix, then attributes), or a container and a key name the target; a patcher
//! used in a `with` writes where it runs, one used as a decorator in the function it decorates.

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

/// The message of the diagnostic at `line`.
fn message_at(p: &Project, line: u64) -> String {
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let d = diags.iter().find(|d| d["line"] == line).unwrap();
    d["message"].as_str().unwrap().to_owned()
}

fn at(line: u64, code: &str, func: &str) -> (u64, String, String) {
    (line, code.to_owned(), func.to_owned())
}

const API: &str = "def run():\n    pass\n\n\nclass Client:\n    def send(self):\n        pass\n";

const CONTRACT: &str = r#"[project]
name = "patches"
version = "0"
dependencies = ["pytest", "pytest-mock"]

[[tool.heki.write-owners]]
name = "api"
targets = ["pkg.api.run", "pkg.api.Client.send", 'sys.modules["pkg.*"]', "os.environ"]
allowed-writers = ["pkg.*"]
"#;

fn project(name: &str, pyproject: &str, test: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject)
        .write("pkg/__init__.py", "")
        .write("pkg/api.py", API)
        .write("tests/__init__.py", "")
        .write("tests/helpers.py", "x = 1\n")
        .write("tests/test_api.py", test);
    p
}

const ISSUE: &str = r#"import sys

import pkg.api
import pytest
import pytest_mock


def f():
    pass


def test_a(monkeypatch: "pytest.MonkeyPatch", mocker: "pytest_mock.MockerFixture", m):
    monkeypatch.setattr("pkg.api.run", f)
    monkeypatch.setattr(pkg.api, "run", f)
    mocker.patch.object(pkg.api.Client, "send")
    monkeypatch.setitem(sys.modules, "pkg.api", m)
    monkeypatch.setattr("tests.helpers.x", f)
"#;

#[test]
fn the_patch_calls_of_the_issue_write_what_they_patch() {
    let p = project("patch_issue", CONTRACT, ISSUE);
    assert_eq!(
        found(&p),
        vec![
            at(13, "MUT201", "test_a"),
            at(14, "MUT201", "test_a"),
            at(15, "MUT201", "test_a"),
            at(16, "MUT201", "test_a"),
        ]
    );
}

const FORMS: &str = r#"from unittest import mock

import pkg.api
from pkg.api import Client


def f():
    pass


def test_with():
    with mock.patch("pkg.api.run"):
        pass


@mock.patch("pkg.api.run")
def test_decorated(run):
    pass


@mock.patch.object(Client, "send")
def test_decorated_object(send):
    pass


def test_fixtures(monkeypatch, mocker):
    monkeypatch.delattr(Client, "send")
    mocker.patch("pkg.api.Client.send")
    mocker.spy(pkg.api.Client, "send")
    mocker.patch.multiple(pkg.api, run=f)
    mock.patch.dict("os.environ", {"A": "1"})
    mock.patch.multiple("pkg.api", run=f)


def test_outside(monkeypatch):
    monkeypatch.setattr("os.getcwd", f)
    monkeypatch.setattr(pkg.api.Client, "other", f)
"#;

#[test]
fn with_decorator_and_fixture_forms_write_in_the_function_they_patch_for() {
    let p = project("patch_forms", CONTRACT, FORMS);
    assert_eq!(
        found(&p),
        vec![
            at(12, "MUT201", "test_with"),
            at(16, "MUT201", "test_decorated"),
            at(21, "MUT201", "test_decorated_object"),
            at(27, "MUT201", "test_fixtures"),
            at(28, "MUT201", "test_fixtures"),
            at(29, "MUT201", "test_fixtures"),
            at(30, "MUT201", "test_fixtures"),
            at(31, "MUT201", "test_fixtures"),
            at(32, "MUT201", "test_fixtures"),
        ]
    );
}

const COMPUTED: &str = r#"import pkg.api


def f():
    pass


def test_computed(monkeypatch, name, obj):
    monkeypatch.setattr(pkg.api, name, f)
    monkeypatch.setattr(f"pkg.api.{name}", f)
    monkeypatch.setattr(obj, "send", f)
"#;

#[test]
fn a_patch_heki_cannot_tie_is_unresolved_under_report() {
    let p = project("patch_computed", CONTRACT, COMPUTED);
    assert_eq!(found(&p), vec![]);
    let strict = CONTRACT.replace(
        "allowed-writers = [\"pkg.*\"]\n",
        "allowed-writers = [\"pkg.*\"]\nunresolved = \"report\"\n",
    );
    let p = project("patch_computed_report", &strict, COMPUTED);
    assert_eq!(
        found(&p),
        vec![
            at(9, "MUT205", "test_computed"),
            at(10, "MUT205", "test_computed"),
            at(11, "MUT205", "test_computed"),
        ]
    );
}

const MULTIPLE: &str = r#"from unittest import mock


def f():
    pass


def test_multiple(mocker):
    with mock.patch.multiple("pkg.api", create=True, autospec=True):
        pass
    mocker.patch.multiple("pkg.api", spec=True, new_callable=None, spec_set=True)
    mocker.patch.multiple("pkg.api", run=f, create=True)
"#;

/// The keywords configuring `patch.multiple` (`create`, `spec`, `spec_set`, `autospec`,
/// `new_callable`) name no attribute: a module binding a name like that keeps it unwritten.
#[test]
fn the_options_of_patch_multiple_write_no_attribute() {
    let contract = CONTRACT.replace("targets = [\"pkg.api.run\",", "targets = [\"pkg.api.*\",");
    let p = project("patch_multiple", &contract, MULTIPLE);
    let names = [
        "run",
        "create",
        "spec",
        "spec_set",
        "autospec",
        "new_callable",
    ];
    let api: String = names
        .iter()
        .map(|n| format!("def {n}():\n    pass\n\n\n"))
        .collect();
    p.write("pkg/api.py", &api);
    assert_eq!(found(&p), vec![at(12, "MUT201", "test_multiple")]);
}

const DECORATORS: &str = r#"from unittest import mock

import pkg.api

name = "run"
options = {}


def f():
    pass


@mock.patch(
    "pkg.api.run",
    new=f,
)
def test_keyword():
    pass


@mock.patch("pkg.api.run", **options)
def test_unpacked():
    pass


@mock.patch(f"pkg.api.{name}")
def test_computed():
    pass


@mock.patch.dict("os.environ", {"A": "1"})
def test_dict():
    pass


@mock.patch.object(options, "send")
def test_object_of_a_value():
    pass


@mock.patch.multiple("pkg.api", run=f)
def test_multiple_keyword():
    pass


@mock.patch.multiple("pkg.api", **options)
def test_multiple_unpacked():
    pass
"#;

/// A decorator's arguments are read from its text: a trailing comma, a keyword and `**options`
/// leave the target where it is, an f-string target is unresolved, and `patch.dict` changes
/// the items of what it names.
#[test]
fn a_decorator_names_its_target_whatever_else_it_passes() {
    let p = project("patch_decorators", CONTRACT, DECORATORS);
    assert_eq!(
        found(&p),
        vec![
            at(13, "MUT201", "test_keyword"),
            at(21, "MUT201", "test_unpacked"),
            at(31, "MUT201", "test_dict"),
            at(41, "MUT201", "test_multiple_keyword"),
        ]
    );
    let strict = CONTRACT.replace(
        "allowed-writers = [\"pkg.*\"]\n",
        "allowed-writers = [\"pkg.*\"]\nunresolved = \"report\"\n",
    );
    let p = project("patch_decorators_report", &strict, DECORATORS);
    assert_eq!(
        found(&p),
        vec![
            at(13, "MUT201", "test_keyword"),
            at(21, "MUT201", "test_unpacked"),
            at(26, "MUT205", "test_computed"),
            at(31, "MUT201", "test_dict"),
            at(36, "MUT205", "test_object_of_a_value"),
            at(41, "MUT201", "test_multiple_keyword"),
            at(46, "MUT205", "test_multiple_unpacked"),
        ]
    );
}

const CALLS: &str = r#"import sys
from unittest import mock

import pkg.api
from pkg.api import Client


def f():
    pass


def test_calls(target, options, module):
    mock.patch(target)
    mock.patch(target="pkg.api.run")
    mock.patch("pkg.api.client.send")
    mock.patch.multiple(pkg.api, **options)
    client = Client()
    mock.patch.multiple(client, send=f)
    mock.patch.multiple(client, **options)
    mock.patch.dict(sys.modules, {"pkg.api": module})
    sys.modules.update({"pkg.api": module})
    sys.modules["pkg.api"] = module
"#;

/// A target that is no constant string (a name), the attribute of a global
/// instance, a module or an instance with keywords `**options` spells, are unresolved. A
/// `patch.dict` of a container variable changes it in place as its `update` does (line 20 and
/// 21 report alike), while the item store reports. A target passed by keyword is read as one by
/// position (line 14). Patching an attribute of an instance the function has just made and
/// nothing holds yet (line 18, `client = Client()`) writes into a new object, which
/// `fresh-objects` allows, as it allows `client.send = f`.
#[test]
fn patch_calls_name_what_they_hold_in_every_spelling() {
    let api = format!("{API}\n\nclient = Client()\nREGISTRY = {{}}\n");
    let contract = CONTRACT.replace("\"pkg.api.run\",", "\"pkg.api.run\", \"pkg.api.REGISTRY\",");
    let p = project("patch_calls", &contract, CALLS);
    p.write("pkg/api.py", &api);
    assert_eq!(
        found(&p),
        vec![
            at(14, "MUT201", "test_calls"),
            at(22, "MUT201", "test_calls")
        ]
    );
    let strict = contract.replace(
        "allowed-writers = [\"pkg.*\"]\n",
        "allowed-writers = [\"pkg.*\"]\nunresolved = \"report\"\n",
    );
    let p = project("patch_calls_report", &strict, CALLS);
    p.write("pkg/api.py", &api);
    assert_eq!(
        found(&p),
        vec![
            at(13, "MUT205", "test_calls"),
            at(14, "MUT201", "test_calls"),
            at(15, "MUT205", "test_calls"),
            at(16, "MUT205", "test_calls"),
            at(19, "MUT205", "test_calls"),
            at(22, "MUT201", "test_calls"),
        ]
    );
}

const DICT_PARAMETER: &str = r#"from collections.abc import Mapping
from unittest import mock


def apply(settings):
    with mock.patch.dict(settings, {"a": 1}):
        pass


def run(config: Mapping[str, int]):
    apply(config)
"#;

/// `patch.dict(container, ...)` changes the container it is given in place, as its `update` does.
#[test]
fn a_patch_dict_of_a_parameter_changes_it_in_place() {
    let p = project("patch_dict_parameter", CONTRACT, DICT_PARAMETER);
    assert_eq!(found(&p), vec![at(11, "MUT110", "run")]);
}

const DECORATED_REGISTRY: &str = r#"from unittest import mock


@mock.patch.dict("pkg.api.REGISTRY", {"A": "1"})
def test_dict():
    pass


@mock.patch("pkg.api.REGISTRY")
def test_replaced():
    pass
"#;

/// A decorator with `patch.dict` changes the items of the container, one with `patch` replaces it.
#[test]
fn a_decorator_with_patch_dict_changes_the_container_in_place() {
    let contract = CONTRACT.replace("\"pkg.api.run\",", "\"pkg.api.REGISTRY\",");
    let p = project("patch_dict_decorator", &contract, DECORATED_REGISTRY);
    p.write("pkg/api.py", &format!("{API}\n\nREGISTRY = {{}}\n"));
    assert!(message_at(&p, 4).contains("(in place)"));
    assert!(message_at(&p, 9).contains("(with `setattr`)"));
}
