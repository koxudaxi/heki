//! Parameters of pytest tests and fixtures read as annotated with the type of the fixture pytest
//! binds to them, end to end through the real binary. A `call-owners` contract on the methods of
//! the fixtures' classes shows the type: a call on a typed parameter is reported, one on a
//! parameter heki cannot type is not.

mod common;

use common::Project;
use serde_json::Value;

const DB: &str = r#"class Db:
    def save(self) -> None: ...


class Other:
    def save(self) -> None: ...
"#;

const CONTRACT: &str = r#"[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "guarded"
targets = ["pkg.db.Db.save", "pkg.db.Other.save", "pytest.MonkeyPatch.setattr", "pathlib.Path.write_text", "pytest_mock.MockerFixture.patch"]
allowed-callers = ["pkg.db.*"]
"#;

const CONFTEST: &str = r#"from typing import Iterator

import pytest

from pkg.db import Db, Other


@pytest.fixture
def db() -> Db:
    return Db()


@pytest.fixture
def typed_gen() -> Iterator[Db]:
    yield Db()


@pytest.fixture
def gen_db():
    yield make()


@pytest.fixture(name="renamed")
def _renamed_fixture() -> Db:
    return Db()


@pytest.fixture
def unannotated():
    return make()


@pytest.fixture
async def async_db() -> Db:
    return Db()


@pytest.fixture
def client(db):
    db.save()
    return db
"#;

const TESTS: &str = r#"import unittest
from unittest import mock

import pytest

from pkg.db import Db, Other


def test_builtin(monkeypatch, tmp_path):
    monkeypatch.setattr(Db, "x", 1)
    tmp_path.write_text("")


def test_project(db, typed_gen, renamed):
    db.save()
    typed_gen.save()
    renamed.save()


def test_open(gen_db, unannotated, async_db, unknown_name):
    gen_db.save()
    unannotated.save()
    async_db.save()
    unknown_name.save()


def test_default(db=None):
    db.save()


def test_annotated(db: Other):
    db.save()


@mock.patch("pkg.db.Db")
def test_patched(patched, db):
    db.save()


def helper(db):
    db.save()


class TestGroup:
    @pytest.fixture
    def db(self) -> Other:
        return Other()

    def test_method(self, db):
        db.save()


class TestConstructed:
    def __init__(self) -> None:
        pass

    def test_method(self, db):
        db.save()


class TestCase(unittest.TestCase):
    def test_method(self, db=None):
        db.save()
"#;

const NEAR_CONFTEST: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture
def monkeypatch() -> Other:
    return Other()


@pytest.fixture
def db() -> Other:
    return Other()
"#;

const NEAR_TESTS: &str = r#"def test_near(db, monkeypatch):
    db.save()
    monkeypatch.save()
"#;

const PARAMETRIZED: &str = r#"import pytest

from pkg.db import Db


@pytest.mark.parametrize("db", [Db()])
def test_parametrized(db):
    db.save()


def test_other(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

const FIXTURES_MODULE: &str = r#"import pytest

from pkg.db import Db


@pytest.fixture
def shared() -> Db:
    return Db()


@pytest.fixture
def imported_fx() -> Db:
    return Db()
"#;

const PLUGIN_CONFTEST: &str = r#"import pytest

from pkg.db import Db

pytest_plugins = ["pkg.fixtures"]


@pytest.fixture
def db() -> Db:
    return Db()


@pytest.fixture
def client(db, tmp_path):
    db.save()
    tmp_path.write_text("")
    return db
"#;

const PLUGIN_TESTS: &str = r#"from pkg.fixtures import imported_fx


def test_plugins(mocker, shared, imported_fx):
    mocker.patch("pkg.db.Db")
    shared.save()
    imported_fx.save()
"#;

const SUFFIX_TESTS: &str = r#"def test_suffix(db):
    db.save()
"#;

const HELPERS: &str = r#"def test_helper(db):
    db.save()
"#;

/// `(path, line, message)` of every report, sorted.
fn reports(p: &Project) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn project(name: &str, pyproject: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &format!("{pyproject}\n{CONTRACT}"))
        .write("pkg/__init__.py", "")
        .write("pkg/db.py", DB);
    p
}

fn calls(path: &str, line: u64, func: &str, target: &str) -> (String, u64, String) {
    let message = format!("`{func}` calls `{target}` outside the call owners of `guarded`");
    (path.to_owned(), line, message)
}

#[test]
fn test_and_fixture_parameters_get_their_fixtures_type() {
    let p = project("pytest_fixtures_lookup", "[project]\nname = \"t\"\n");
    p.write("tests/conftest.py", CONFTEST)
        .write("tests/test_basic.py", TESTS)
        .write("tests/test_param.py", PARAMETRIZED)
        .write("tests/sub/conftest.py", NEAR_CONFTEST)
        .write("tests/sub/test_near.py", NEAR_TESTS);
    // Untyped: an unannotated generator and a fixture whose body gives no class, an async
    // fixture, an unknown name, a default, a decorator that is no mark, a function that is no
    // test, a class with `__init__`, a `unittest.TestCase`, and every test of a module that
    // parametrizes the name. A fixture's parameter is untyped when any test may parametrize it.
    let basic = "tests/test_basic.py";
    let near = "tests/sub/test_near.py";
    assert_eq!(
        reports(&p),
        [
            calls(near, 2, "test_near", "pkg.db.Other.save"),
            calls(near, 3, "test_near", "pkg.db.Other.save"),
            calls(basic, 10, "test_builtin", "pytest.MonkeyPatch.setattr"),
            calls(basic, 11, "test_builtin", "pathlib.Path.write_text"),
            calls(basic, 15, "test_project", "pkg.db.Db.save"),
            calls(basic, 16, "test_project", "pkg.db.Db.save"),
            calls(basic, 17, "test_project", "pkg.db.Db.save"),
            calls(basic, 32, "test_annotated", "pkg.db.Other.save"),
            calls(basic, 50, "TestGroup.test_method", "pkg.db.Other.save"),
            calls(
                "tests/test_param.py",
                13,
                "test_other",
                "pathlib.Path.write_text"
            ),
        ]
    );
}

fn plugin_project(name: &str, pyproject: &str) -> Project {
    let p = project(name, pyproject);
    p.write("pkg/fixtures.py", FIXTURES_MODULE)
        .write("tests/conftest.py", PLUGIN_CONFTEST)
        .write("tests/test_plugins.py", PLUGIN_TESTS)
        .write("tests/thing_test.py", SUFFIX_TESTS)
        .write("tests/helpers.py", HELPERS);
    p
}

#[test]
fn plugins_imports_and_fixture_parameters() {
    let declared = "[project]\nname = \"t\"\n\n[dependency-groups]\ndev = [\"pytest-mock>=3\"]\n";
    let p = plugin_project("pytest_fixtures_plugins", declared);
    let plugins = "tests/test_plugins.py";
    // `tests/helpers.py` is no file default discovery collects.
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 15, "client", "pkg.db.Db.save"),
            calls("tests/conftest.py", 16, "client", "pathlib.Path.write_text"),
            calls(
                plugins,
                5,
                "test_plugins",
                "pytest_mock.MockerFixture.patch"
            ),
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );
}

#[test]
fn another_fixture_of_the_name_joins_a_fixture_parameter() {
    let p = plugin_project("pytest_fixtures_join", "[project]\nname = \"t\"\n");
    p.write("tests/sub/conftest.py", NEAR_CONFTEST);
    // A test below `tests/sub` requesting `client` gets the `db` of `tests/sub/conftest.py`.
    let either = "pkg.db.Db.save` or `pkg.db.Other.save";
    let got = reports(&p);
    assert!(
        got.contains(&calls("tests/conftest.py", 15, "client", either)),
        "{got:?}"
    );
}

#[test]
fn undeclared_plugins_and_unread_settings_stay_open() {
    // pytest-mock is not declared: `mocker` is no fixture heki knows.
    let p = plugin_project("pytest_fixtures_undeclared", "[project]\nname = \"t\"\n");
    let got = reports(&p);
    assert!(
        !got.iter().any(|r| r.2.contains("MockerFixture")),
        "{got:?}"
    );
    assert!(got.contains(&calls(
        "tests/thing_test.py",
        2,
        "test_suffix",
        "pkg.db.Db.save"
    )));

    // Settings heki does not read change discovery: nothing is typed.
    for (file, text) in [
        ("pytest.ini", "[pytest]\npython_files = check_*.py\n"),
        ("setup.cfg", "[tool:pytest]\naddopts = -p myplugin\n"),
        ("tox.ini", "[pytest]\npython_functions = check\n"),
    ] {
        let p = plugin_project("pytest_fixtures_settings", "[project]\nname = \"t\"\n");
        p.write(file, text);
        assert_eq!(reports(&p), [], "{file}");
    }
    let settings =
        "[project]\nname = \"t\"\n\n[tool.pytest.ini_options]\npython_classes = [\"Check\"]\n";
    assert_eq!(
        reports(&plugin_project("pytest_fixtures_pyproject", settings)),
        []
    );

    // `pytest_generate_tests` in a conftest may parametrize any parameter below it.
    let p = plugin_project("pytest_fixtures_generated", "[project]\nname = \"t\"\n");
    p.write(
        "tests/conftest.py",
        &format!("{PLUGIN_CONFTEST}\n\ndef pytest_generate_tests(metafunc):\n    pass\n"),
    );
    assert_eq!(reports(&p), []);
}

const RENAMED_MODULE: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture(name="tmp_path")
def other_tmp_path() -> Other:
    return Other()


@pytest.fixture
def other() -> Other:
    return Other()
"#;

#[test]
fn a_fixture_renamed_by_name_registers_by_it_whatever_name_imports_it() {
    // `tmp_path` is the project's, not pytest's.
    let p = plugin_project(
        "pytest_fixtures_renamed_import",
        "[project]\nname = \"t\"\n",
    );
    p.write("pkg/renamed.py", RENAMED_MODULE).write(
        "tests/test_imported.py",
        "from pkg.renamed import other_tmp_path\n\n\ndef test_imported(tmp_path):\n    tmp_path.save()\n    tmp_path.write_text(\"\")\n",
    );
    let got = reports(&p);
    let imported = "tests/test_imported.py";
    assert!(
        got.contains(&calls(imported, 5, "test_imported", "pkg.db.Other.save")),
        "{got:?}"
    );
    assert!(!got.iter().any(|r| r.0 == imported && r.1 == 6), "{got:?}");
}

#[test]
fn a_fixture_imported_under_another_name_registers_by_it() {
    // `client(db)` of the conftest may get it from a test of that module.
    let p = plugin_project(
        "pytest_fixtures_aliased_import",
        "[project]\nname = \"t\"\n",
    );
    p.write("pkg/renamed.py", RENAMED_MODULE).write(
        "tests/test_aliased.py",
        "from pkg.renamed import other as db\n\n\ndef test_aliased(db, client):\n    db.save()\n",
    );
    let got = reports(&p);
    let either = "pkg.db.Db.save` or `pkg.db.Other.save";
    assert!(
        got.contains(&calls("tests/conftest.py", 15, "client", either)),
        "{got:?}"
    );
    assert!(
        got.contains(&calls(
            "tests/test_aliased.py",
            5,
            "test_aliased",
            "pkg.db.Other.save"
        )),
        "{got:?}"
    );
}

#[test]
fn pytest_generate_tests_of_a_plugin_sees_every_test() {
    let hook = "\n\ndef pytest_generate_tests(metafunc):\n    pass\n";
    // In a test module, the hook sees the tests of that module only.
    let p = plugin_project("pytest_fixtures_module_hook", "[project]\nname = \"t\"\n");
    p.write(
        "tests/other/test_generated.py",
        &format!("def test_generated(db):\n    db.save(){hook}"),
    );
    let got = reports(&p);
    assert!(
        got.contains(&calls(
            "tests/thing_test.py",
            2,
            "test_suffix",
            "pkg.db.Db.save"
        )),
        "{got:?}"
    );
    assert!(
        !got.iter().any(|r| r.0 == "tests/other/test_generated.py"),
        "{got:?}"
    );

    // In a plugin `pytest_plugins` loads, it sees every test.
    let p = plugin_project("pytest_fixtures_plugin_hook", "[project]\nname = \"t\"\n");
    p.write("pkg/fixtures.py", &format!("{FIXTURES_MODULE}{hook}"));
    assert_eq!(reports(&p), []);
}
