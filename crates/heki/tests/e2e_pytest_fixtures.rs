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
ignore = ["MUT207"]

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
    let diags: Vec<Value> = common::of_rules(serde_json::from_str(&stdout).unwrap());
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
    // test, a class with `__init__`, a `unittest.TestCase`, and a test a parametrize mark of the
    // name decorates. A fixture's parameter is untyped when any test may parametrize it.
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
            calls("tests/test_param.py", 12, "test_other", "pkg.db.Db.save"),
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

const MARKED: &str = r#"from unittest.mock import patch

import pytest


@pytest.mark.slow
@patch("pkg.db.Db")
def test_mark_first(db):
    pass


@patch("pkg.db.Db")
@pytest.mark.slow(reason="disk")
def test_mark_last(db):
    pass


@patch("pkg.db.Db")
def test_unmarked(db):
    pass


class TestGroup:
    @pytest.mark.slow
    @patch("pkg.db.Db")
    def test_marked(self, db):
        pass

    @patch("pkg.db.Db")
    def test_unmarked(self, db):
        pass


@pytest.mark.slow
def test_default(db=patch("pkg.db.Db")):
    pass


@pytest.mark.slow
@patch("pkg.db.Db")
class TestMarked:
    def test_one(self, db):
        with patch("pkg.db.Db"):
            pass
"#;

/// A `decorated-with` table in `allowed-callers` takes in the decorators of the functions it
/// selects: `@patch` beside the mark is allowed, above or below it, and one on an unmarked test
/// is the module body's, as are a default and the decorators of a class. A table selecting the
/// same functions by name takes in their bodies alone.
#[test]
fn a_table_by_decorator_allows_the_decorators_of_its_functions() {
    let p = project("pytest_marked_decorators", "[project]\nname = \"t\"\n");
    p.write("tests/__init__.py", "")
        .write("tests/test_marked.py", MARKED);
    let lines = |allowed: &str| -> Vec<u64> {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n\
                 [[tool.heki.call-owners]]\nname = \"no-mocks\"\n\
                 targets = [\"unittest.mock.patch\"]\nforbidden-callers = [\"tests.*\"]\n\
                 allowed-callers = [{allowed}]\n"
            ),
        );
        reports(&p).iter().map(|(_, line, _)| *line).collect()
    };
    assert_eq!(
        lines("{ decorated-with = [\"pytest.mark.slow\"] }"),
        [18, 29, 35, 40]
    );
    assert_eq!(
        lines("{ names = [\"test_mark_*\", \"TestMarked.*\"] }"),
        [7, 12, 18, 25, 29, 35, 40]
    );
}

const MOCKER_FORMS: &str = r#"from unittest import mock

import pytest

from pkg.db import Db


@pytest.fixture
def prepared(module_mocker):
    module_mocker.patch("pkg.db.Db.save")


def test_forms(mocker):
    mocker.patch("pkg.db.Db.save")
    mocker.patch.object(Db, "save")
    mocker.patch.dict("os.environ", {"A": "1"})
    mocker.patch.multiple("pkg.db", Db=None)
    mocker.spy(Db, "save")
    mocker.stub()
    mocker.stopall()


def test_mock(prepared):
    with mock.patch.object(Db, "save"):
        pass
"#;

/// The project declares pytest-mock, and an unannotated `mocker` is its fixture: `patch` and
/// `spy` are methods of `MockerFixture`, and `patch.object`, `patch.dict`, and `patch.multiple`
/// of the object its `patch` holds. A fixture of the project named `mocker` is that fixture.
#[test]
fn each_form_of_a_mocker_call_has_a_target() {
    let declared = "[project]\nname = \"t\"\n\n[dependency-groups]\ndev = [\"pytest-mock>=3\"]\n";
    let targets = |p: &Project, targets: &str| {
        p.write(
            "pyproject.toml",
            &format!(
                "{declared}\n{}",
                CONTRACT.replace("\"pytest_mock.MockerFixture.patch\"", targets)
            ),
        );
    };
    let p = project("pytest_fixtures_mocker", declared);
    p.write("tests/test_forms.py", MOCKER_FORMS);
    let (file, test) = ("tests/test_forms.py", "test_forms");
    let patch = "pytest_mock.MockerFixture.patch";
    let plain = [
        calls(file, 10, "prepared", patch),
        calls(file, 14, test, patch),
    ];
    assert_eq!(reports(&p), plain);

    targets(
        &p,
        "\"pytest_mock.MockerFixture.patch\", \"pytest_mock.MockerFixture._Patcher.*\", \
         \"pytest_mock.MockerFixture.spy\", \"unittest.mock.patch.*\"",
    );
    let patch = "pytest_mock.MockerFixture.patch";
    let patcher = |method: &str| format!("pytest_mock.MockerFixture._Patcher.{method}");
    assert_eq!(
        reports(&p),
        [
            calls(file, 10, "prepared", patch),
            calls(file, 14, test, patch),
            calls(file, 15, test, &patcher("object")),
            calls(file, 16, test, &patcher("dict")),
            calls(file, 17, test, &patcher("multiple")),
            calls(file, 18, test, "pytest_mock.MockerFixture.spy"),
            calls(file, 24, "test_mock", "unittest.mock.patch.object"),
        ]
    );

    p.write(
        "tests/conftest.py",
        "import pytest\n\nfrom pkg.db import Other\n\n\n@pytest.fixture\ndef mocker() -> Other:\n    return Other()\n",
    );
    let lines: Vec<u64> = (reports(&p).iter()).map(|(_, line, _)| *line).collect();
    assert_eq!(lines, [10, 24]);
}

const ANY_FORMS: &str = r#"import typing
from typing import Any

import pytest


@pytest.fixture
def prepared(mocker: Any):
    mocker.patch("pkg.db.Db.save")


def test_any(mocker: Any, monkeypatch: "typing.Any"):
    mocker.patch("pkg.db.Db.save")
    monkeypatch.setattr("pkg.db.Db.save", None)


def test_object(monkeypatch: object, class_mocker: Any):
    monkeypatch.setattr("pkg.db.Db.save", None)
    class_mocker.patch("pkg.db.Db.save")


def test_other(monkeypatch: dict, db: Any, mocker: Any = None):
    monkeypatch.setattr("pkg.db.Db.save", None)
    db.save()
    mocker.patch("pkg.db.Db.save")


@pytest.mark.parametrize("monkeypatch", [1])
def test_given(monkeypatch: Any):
    monkeypatch.setattr("pkg.db.Db.save", None)


def helper(monkeypatch: Any):
    monkeypatch.setattr("pkg.db.Db.save", None)
"#;

/// pytest reads no annotation: a parameter annotated `Any` or `object` gets the fixture of pytest
/// or of a declared plugin, where the lookup finds it and no fixture of the project: a fixture may
/// be requested by a test anywhere, so one of the name anywhere leaves its own parameter alone. A
/// default, a value of a parametrize mark, and a function that is no test leave the parameter as
/// annotated, and so does an annotation naming a class.
#[test]
fn an_annotation_that_says_nothing_leaves_the_librarys_fixture() {
    let p = project(
        "pytest_fixtures_any",
        "[project]\nname = \"t\"\n\n[dependency-groups]\ndev = [\"pytest-mock>=3\"]\n",
    );
    p.write("tests/test_forms.py", ANY_FORMS);
    let file = "tests/test_forms.py";
    let (patch, setattr) = (
        "pytest_mock.MockerFixture.patch",
        "pytest.MonkeyPatch.setattr",
    );
    assert_eq!(
        reports(&p),
        [
            calls(file, 9, "prepared", patch),
            calls(file, 13, "test_any", patch),
            calls(file, 14, "test_any", setattr),
            calls(file, 18, "test_object", setattr),
            calls(file, 19, "test_object", patch),
        ]
    );
    let mocker = "import pytest\n\n\n@pytest.fixture\ndef mocker():\n    return None\n";
    p.write("other/conftest.py", mocker);
    let of_tests = [
        calls(file, 13, "test_any", patch),
        calls(file, 14, "test_any", setattr),
        calls(file, 18, "test_object", setattr),
        calls(file, 19, "test_object", patch),
    ];
    assert_eq!(reports(&p), of_tests);
    p.write("tests/conftest.py", mocker);
    assert_eq!(reports(&p), of_tests[1..]);
}

const NOT_COLLECTED: &str = r#"from typing import Any


class TestAlone:
    __test__ = False

    def test_alone(self, monkeypatch):
        monkeypatch.setattr("pkg.db.Db.save", None)


class TestBelow(TestAlone):
    def test_below(self, monkeypatch: Any):
        monkeypatch.setattr("pkg.db.Db.save", None)


class TestHelper:
    __test__ = False

    def test_any(self, monkeypatch: Any):
        monkeypatch.setattr("pkg.db.Db.save", None)

    def test_plain(self, monkeypatch):
        monkeypatch.setattr("pkg.db.Db.save", None)


class TestAgain(TestHelper):
    __test__ = True

    def test_again(self, monkeypatch: Any):
        monkeypatch.setattr("pkg.db.Db.save", None)


def test_off(monkeypatch: Any):
    monkeypatch.setattr("pkg.db.Db.save", None)


test_off.__test__ = False
"#;

/// A `__test__` set false, on the function, its class, or a base of the class, says that pytest
/// does not collect the test: what its callers pass is not known. The tests of a base are
/// collected on a subclass that sets `__test__` back, in any file, or to a value heki cannot
/// read, and those of a module in the test files that import them.
#[test]
fn a_test_left_out_of_the_collection_gets_no_fixture() {
    let p = project("pytest_fixtures_left_out", "[project]\nname = \"t\"\n");
    let base = |name: &str, flag: &str| {
        format!(
            "class {name}:\n    __test__ = False\n\n    def test_{flag}(self, monkeypatch):\n        monkeypatch.setattr(\"pkg.db.Db.save\", None)\n"
        )
    };
    let module_off = "__test__ = False\n\n\ndef test_shared(monkeypatch):\n    monkeypatch.setattr(\"pkg.db.Db.save\", None)\n";
    p.write("tests/test_helper.py", NOT_COLLECTED)
        .write("tests/test_module.py", module_off)
        .write("tests/test_far.py", &base("TestFar", "far"))
        .write("tests/test_perhaps.py", &base("TestPerhaps", "perhaps"));
    let setattr = "pytest.MonkeyPatch.setattr";
    let mut found = vec![
        calls("tests/test_helper.py", 20, "TestHelper.test_any", setattr),
        calls("tests/test_helper.py", 23, "TestHelper.test_plain", setattr),
        calls("tests/test_helper.py", 30, "TestAgain.test_again", setattr),
        calls("tests/test_module.py", 5, "test_shared", setattr),
    ];
    assert_eq!(reports(&p), found);
    p.write(
        "tests/test_here.py",
        "import sys\n\nfrom tests.test_far import TestFar\nfrom tests.test_perhaps import TestPerhaps\n\n\nclass TestHere(TestFar):\n    __test__ = True\n\n\nclass TestNow(TestPerhaps):\n    __test__ = sys.platform != \"win32\"\n",
    );
    found.insert(
        0,
        calls("tests/test_far.py", 5, "TestFar.test_far", setattr),
    );
    found.push(calls(
        "tests/test_perhaps.py",
        5,
        "TestPerhaps.test_perhaps",
        setattr,
    ));
    assert_eq!(reports(&p), found);
}

/// An annotation heki cannot resolve is no `Any`, and a name the module binds to something else
/// than a fixture registers none.
#[test]
fn an_import_of_the_name_that_is_no_fixture_leaves_the_librarys_fixture() {
    let p = project("pytest_fixtures_imported_name", "[project]\nname = \"t\"\n");
    p.write(
        "tests/test_names.py",
        "from typing import Any\n\nfrom pkg.db import Other as monkeypatch\n\n\ndef test_import(monkeypatch: Any):\n    monkeypatch.setattr(\"pkg.db.Db.save\", None)\n\n\ndef test_unresolved(monkeypatch: \"(Patch | Fake)\"):\n    monkeypatch.setattr(\"pkg.db.Db.save\", None)\n",
    );
    let setattr = "pytest.MonkeyPatch.setattr";
    let imported = calls("tests/test_names.py", 7, "test_import", setattr);
    assert_eq!(reports(&p), [imported]);
}

/// A fixture of a module pytest reads no fixtures from is requested by a test that sees none of
/// that module's names: its parameter is not typed by a fixture the module imports.
#[test]
fn a_fixture_imported_beside_another_is_no_type_of_its_parameter() {
    let p = project("pytest_fixtures_helper_names", "[project]\nname = \"t\"\n");
    p.write(
        "pkg/alternate.py",
        "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef alternate() -> Db:\n    return Db()\n",
    )
    .write(
        "pkg/support.py",
        "from typing import Any\n\nimport pytest\n\nfrom pkg.alternate import alternate as monkeypatch\n\n\n@pytest.fixture\ndef prepared(monkeypatch: Any):\n    monkeypatch.save()\n",
    )
    .write(
        "tests/test_support.py",
        "from pkg.support import prepared\n\n\ndef test_prepared(prepared):\n    pass\n",
    );
    assert_eq!(reports(&p), []);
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

const MARK_ALIAS: &str = r#"import pytest

from pkg.db import Db

params = pytest.mark.parametrize


@params("db", [Db()])
def test_aliased(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

const JOINED_ARGNAMES: &str = r#"import pytest

from pkg.db import Db


@pytest.mark.parametrize(",".join(["db"]), [Db()])
def test_joined(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

const LISTED_ARGNAMES: &str = r#"import pytest

from pkg.db import Db


@pytest.mark.parametrize(["db", "other"], [(Db(), 1)])
def test_listed(db, tmp_path):
    db.save()
    tmp_path.write_text("")


@pytest.mark.parametrize(argnames=("db",), argvalues=[Db()])
def test_tupled(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

#[test]
fn parametrize_through_a_name_or_of_names_built_at_run_time() {
    // A mark bound to another name parametrizes `db`, which `client(db)` may then get.
    let p = plugin_project("pytest_fixtures_mark_alias", "[project]\nname = \"t\"\n");
    p.write("tests/test_marks.py", MARK_ALIAS);
    let plugins = "tests/test_plugins.py";
    let path = "pathlib.Path.write_text";
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 16, "client", path),
            calls("tests/test_marks.py", 11, "test_aliased", path),
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // Argnames in a list or a tuple name their parameters.
    let p = plugin_project("pytest_fixtures_listed_names", "[project]\nname = \"t\"\n");
    p.write("tests/test_listed.py", LISTED_ARGNAMES);
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 16, "client", path),
            calls("tests/test_listed.py", 9, "test_listed", path),
            calls("tests/test_listed.py", 15, "test_tupled", path),
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // Argnames heki cannot read may name any parameter, of every test and fixture.
    let p = plugin_project("pytest_fixtures_joined_names", "[project]\nname = \"t\"\n");
    p.write("tests/test_joined.py", JOINED_ARGNAMES);
    assert_eq!(
        reports(&p),
        [
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );
}

const VERSIONED_PLUGINS: &str = r#"import sys

import pytest

from pkg.db import Db

if sys.version_info >= (3, 12):
    pytest_plugins = ["pkg.fixtures"]
else:
    pytest_plugins = "pkg.legacy_fixtures,pkg.fixtures"


@pytest.fixture
def db() -> Db:
    return Db()
"#;

const LEGACY_FIXTURES: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture
def legacy() -> Other:
    return Other()
"#;

const VERSIONED_TESTS: &str = r#"def test_versions(shared, legacy, tmp_path):
    shared.save()
    legacy.save()
    tmp_path.write_text("")
"#;

#[test]
fn pytest_plugins_set_on_two_paths_or_from_another_module() {
    // Either assignment may run: the plugins of both are read. pytest splits a string at commas.
    let p = plugin_project("pytest_fixtures_plugins_twice", "[project]\nname = \"t\"\n");
    p.write("tests/conftest.py", VERSIONED_PLUGINS)
        .write("pkg/legacy_fixtures.py", LEGACY_FIXTURES)
        .write("tests/test_versions.py", VERSIONED_TESTS);
    let plugins = "tests/test_plugins.py";
    let versions = "tests/test_versions.py";
    assert_eq!(
        reports(&p),
        [
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls(versions, 2, "test_versions", "pkg.db.Db.save"),
            calls(versions, 3, "test_versions", "pkg.db.Other.save"),
            calls(versions, 4, "test_versions", "pathlib.Path.write_text"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // Plugins heki cannot read may hold any fixture the lookup has not found before them.
    let p = plugin_project(
        "pytest_fixtures_plugins_unread",
        "[project]\nname = \"t\"\n",
    );
    let conftest = PLUGIN_CONFTEST.replace(
        "pytest_plugins = [\"pkg.fixtures\"]",
        "from pkg.plugin_list import PLUGINS\n\npytest_plugins = PLUGINS",
    );
    p.write("pkg/plugin_list.py", "PLUGINS = [\"pkg.fixtures\"]\n")
        .write("tests/conftest.py", &conftest);
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 17, "client", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );
}

/// The line of `text` that `needle` starts, from 1.
fn line_of(text: &str, needle: &str) -> u64 {
    let at = text.find(needle).unwrap();
    1 + text[..at].matches('\n').count() as u64
}

/// [`PLUGIN_CONFTEST`] with `plugins` in place of its `pytest_plugins`.
fn plugins_conftest(plugins: &str) -> String {
    PLUGIN_CONFTEST.replace("pytest_plugins = [\"pkg.fixtures\"]", plugins)
}

const MORE_FIXTURES: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture
def shared() -> Other:
    return Other()
"#;

#[test]
fn pytest_plugins_heki_cannot_list_leave_the_names_open() {
    // Each value may load another plugin, which may give `tmp_path` or `shared`: both stay open.
    let unlisted = [
        "pytest_plugins = [name for name in [\"pkg.fixtures\"]]",
        "pytest_plugins = [\"pkg.fixtures\"]\npytest_plugins.append(\"pkg.more\")",
        "pytest_plugins = [\"pkg.fixtures\"]\npytest_plugins += [\"pkg.more\"]",
        "pytest_plugins = list([\"pkg.fixtures\"])",
        "pytest_plugins = more = [\"pkg.fixtures\"]\nmore.append(\"pkg.more\")",
        "pytest_plugins = [\"pkg.fixtures\"]\nif load():\n    pytest_plugins = [\"pkg.fixtures\"]\npytest_plugins.append(\"pkg.more\")",
        "def load():\n    global pytest_plugins\n    pytest_plugins = [\"pkg.more\"]\n\n\npytest_plugins = [\"pkg.fixtures\"]\nload()",
        "from pkg.plugin_list import pytest_plugins",
        "pytest_plugins = [\"pkg.fixtures\", \"outside_plugin\"]",
    ];
    for plugins in unlisted {
        let p = plugin_project("pytest_fixtures_unlisted", "[project]\nname = \"t\"\n");
        let conftest = plugins_conftest(plugins);
        p.write("tests/conftest.py", &conftest)
            .write("pkg/more.py", MORE_FIXTURES)
            .write(
                "pkg/plugin_list.py",
                "pytest_plugins = [\"pkg.fixtures\"]\n",
            );
        let db = line_of(&conftest, "    db.save()");
        assert_eq!(
            reports(&p),
            [
                calls("tests/conftest.py", db, "client", "pkg.db.Db.save"),
                calls("tests/test_plugins.py", 7, "test_plugins", "pkg.db.Db.save"),
                calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
            ],
            "{plugins}"
        );
    }

    // A tuple nothing can grow, and pytest's own plugins, which give only pytest's fixtures.
    let listed = [
        "pytest_plugins = (\"pkg.fixtures\",)\nassert pytest_plugins",
        "pytest_plugins = [\"pytester\", \"pkg.fixtures\", \"_pytest.pytester\"]",
    ];
    for plugins in listed {
        let p = plugin_project("pytest_fixtures_listed", "[project]\nname = \"t\"\n");
        let conftest = plugins_conftest(plugins);
        p.write("tests/conftest.py", &conftest);
        let db = line_of(&conftest, "    db.save()");
        let path = "pathlib.Path.write_text";
        assert_eq!(
            reports(&p),
            [
                calls("tests/conftest.py", db, "client", "pkg.db.Db.save"),
                calls("tests/conftest.py", db + 1, "client", path),
                calls("tests/test_plugins.py", 6, "test_plugins", "pkg.db.Db.save"),
                calls("tests/test_plugins.py", 7, "test_plugins", "pkg.db.Db.save"),
                calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
            ],
            "{plugins}"
        );
    }
}

const FAR_TESTS: &str = r#"pytest_plugins = ["pkg.more"]


def test_far(shared):
    shared.save()
"#;

#[test]
fn plugins_another_module_names_reach_every_test() {
    // pytest registers a plugin for the session: `pkg.more`, which only `test_far.py` names,
    // may give `shared` to the tests of `tests/` as well as `pkg.fixtures`.
    let p = plugin_project("pytest_fixtures_far_plugins", "[project]\nname = \"t\"\n");
    p.write("pkg/more.py", MORE_FIXTURES)
        .write("tests/other/test_far.py", FAR_TESTS);
    let either = "pkg.db.Db.save` or `pkg.db.Other.save";
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 15, "client", "pkg.db.Db.save"),
            calls("tests/conftest.py", 16, "client", "pathlib.Path.write_text"),
            calls("tests/other/test_far.py", 5, "test_far", either),
            calls("tests/test_plugins.py", 6, "test_plugins", either),
            calls("tests/test_plugins.py", 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // A plugin outside the project named anywhere may give any name to any test.
    let p = plugin_project("pytest_fixtures_far_outside", "[project]\nname = \"t\"\n");
    p.write(
        "tests/other/test_far.py",
        &FAR_TESTS.replace("pkg.more", "outside_plugin"),
    );
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 15, "client", "pkg.db.Db.save"),
            calls("tests/test_plugins.py", 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );
}

const TWICE_TESTS: &str = r#"def test_one(shared):
    shared.save()


def test_two(shared):
    shared.save()
"#;

#[test]
fn a_plugin_fixture_requested_twice_in_a_module_types_both() {
    let p = plugin_project("pytest_fixtures_twice", "[project]\nname = \"t\"\n");
    p.write("tests/test_twice.py", TWICE_TESTS);
    let twice: Vec<_> = (reports(&p).into_iter())
        .filter(|r| r.0 == "tests/test_twice.py")
        .collect();
    assert_eq!(
        twice,
        [
            calls("tests/test_twice.py", 2, "test_one", "pkg.db.Db.save"),
            calls("tests/test_twice.py", 6, "test_two", "pkg.db.Db.save"),
        ]
    );
}

const CLASS_MARK_ALIAS: &str = r#"import pytest

from pkg.db import Db

params = pytest.mark.parametrize


class TestAliased:
    @params("db", [Db()])
    def test_aliased(self, db, tmp_path):
        db.save()
        tmp_path.write_text("")
"#;

const IMPORTED_MARK_ALIAS: &str = r#"from pkg.db import Db
from pkg.marks import params, with_db


@params("db", [Db()])
def test_imported(db, tmp_path):
    db.save()
    tmp_path.write_text("")


class TestLocal:
    local = params

    @local("db", [Db()])
    def test_local(self, db, tmp_path):
        db.save()
        tmp_path.write_text("")

    @with_db
    def test_mark(self, db, tmp_path):
        db.save()
        tmp_path.write_text("")
"#;

#[test]
fn parametrize_aliases_in_class_bodies_and_other_modules() {
    // A method parametrized through the module's alias: `db` is open, also for `client(db)`.
    let p = plugin_project("pytest_fixtures_class_alias", "[project]\nname = \"t\"\n");
    p.write("tests/test_marks.py", CLASS_MARK_ALIAS);
    let plugins = "tests/test_plugins.py";
    let path = "pathlib.Path.write_text";
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 16, "client", path),
            calls("tests/test_marks.py", 12, "TestAliased.test_aliased", path),
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // A decorator bound in another module or in a class body is no mark heki reads: the tests
    // it decorates stay open.
    let p = plugin_project(
        "pytest_fixtures_imported_alias",
        "[project]\nname = \"t\"\n",
    );
    p.write(
        "pkg/marks.py",
        "import pytest\n\nfrom pkg.db import Db\n\nparams = pytest.mark.parametrize\nwith_db = pytest.mark.parametrize(\"db\", [Db()])\n",
    )
    .write("tests/test_marks.py", IMPORTED_MARK_ALIAS);
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 16, "client", path),
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );

    // A mark bound in a class body, or bound twice in a module, parametrizes `db`, and so does
    // a parametrize mark bound to a name: it is open, also for `client(db)`.
    for marks in [CLASS_BODY_MARK, TWICE_BOUND_MARK, NAMED_PARAMETRIZE_MARK] {
        let p = plugin_project("pytest_fixtures_body_alias", "[project]\nname = \"t\"\n");
        p.write("tests/test_marks.py", marks);
        assert_eq!(
            reports(&p),
            [
                calls("tests/conftest.py", 16, "client", path),
                calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
                calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
                calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
            ],
            "{marks}"
        );
    }
}

const MARKS_MODULE: &str = r#"import pytest

params = pytest.mark.parametrize


def other(names, values):
    return pytest.mark.skip
"#;

#[test]
fn parametrize_aliases_another_module_binds() {
    // The conftest's `client(db, tmp_path)` gets `db` from a test parametrized through a name
    // bound to `parametrize` in another module, imported under another name, read through a
    // class body's name (also of the module's own alias), with argnames in a list, or called by
    // keywords: `db` is open. Argnames that are no literals open every name. A function of that
    // module that is no mark leaves `db` typed.
    let imported = "from pkg.db import Db\nfrom pkg.marks import params as p\n\n\n";
    let cases = [
        ("imported", format!("{imported}@p(\"db\", [Db()])\ndef test_a(client):\n    pass\n")),
        (
            "module",
            "import pkg.marks\nfrom pkg.db import Db\n\n\n@pkg.marks.params(\"db\", [Db()])\ndef test_a(client):\n    pass\n".to_owned(),
        ),
        (
            "class_body",
            "from pkg.db import Db\nfrom pkg.marks import params\n\n\nclass TestLocal:\n    local = params\n\n    @local(\"db\", [Db()])\n    def test_a(self, client):\n        pass\n".to_owned(),
        ),
        (
            "class_defined",
            "import pytest\n\nfrom pkg.db import Db\n\n\nclass TestLocal:\n    local = pytest.mark.parametrize\n\n    @local(\"db\", [Db()])\n    def test_a(self, client):\n        pass\n".to_owned(),
        ),
        (
            "class_copy",
            "import pytest\n\nfrom pkg.db import Db\n\nparams = pytest.mark.parametrize\n\n\nclass TestLocal:\n    local = params\n\n    @local(\"db\", [Db()])\n    def test_a(self, client):\n        pass\n".to_owned(),
        ),
        (
            "names_list",
            format!("{imported}@p([\"db\"], [Db()])\ndef test_a(client):\n    pass\n"),
        ),
        (
            "keywords",
            format!("{imported}@p(argvalues=[Db()], argnames=\"db\")\ndef test_a(client):\n    pass\n"),
        ),
        (
            "pytestmark",
            format!("{imported}pytestmark = p(\"db\", [Db()])\n\n\ndef test_a(db):\n    db.save()\n"),
        ),
        ("built", format!("{imported}@p(make(), [Db()])\ndef test_a(client):\n    pass\n")),
        (
            "other",
            "from pkg.db import Db\nfrom pkg.marks import other\n\n\n@other(\"db\", [Db()])\ndef test_a(client):\n    pass\n\n\ndef test_b(shared):\n    shared.save()\n\n\ndef test_c(shared):\n    shared.save()\n".to_owned(),
        ),
    ];
    let plugins = "tests/test_plugins.py";
    let path = "pathlib.Path.write_text";
    for (name, test) in cases {
        let p = plugin_project(
            &format!("pytest_fixtures_alias_{name}"),
            "[project]\nname = \"t\"\n",
        );
        p.write("pkg/marks.py", MARKS_MODULE)
            .write("tests/test_marks.py", &test);
        let mut expected = vec![
            calls(plugins, 6, "test_plugins", "pkg.db.Db.save"),
            calls(plugins, 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ];
        match name {
            "built" => {}
            // Two tests of one module requesting a plugin's fixture look it up once.
            "other" => expected.extend([
                calls("tests/conftest.py", 15, "client", "pkg.db.Db.save"),
                calls("tests/conftest.py", 16, "client", path),
                calls("tests/test_marks.py", 11, "test_b", "pkg.db.Db.save"),
                calls("tests/test_marks.py", 15, "test_c", "pkg.db.Db.save"),
            ]),
            _ => expected.push(calls("tests/conftest.py", 16, "client", path)),
        }
        expected.sort();
        assert_eq!(reports(&p), expected, "{name}");
    }
}

const CLASS_BODY_MARK: &str = r#"import pytest

from pkg.db import Db


class TestLocal:
    local = pytest.mark.parametrize

    @local("db", [Db()])
    def test_local(self, db, tmp_path):
        db.save()
        tmp_path.write_text("")
"#;

const TWICE_BOUND_MARK: &str = r#"import pytest

from pkg.db import Db

params = pytest.mark.parametrize
params = pytest.mark.parametrize


@params("db", [Db()])
def test_twice(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

const NAMED_PARAMETRIZE_MARK: &str = r#"import pytest

from pkg.db import Db

with_db = pytest.mark.parametrize("db", [Db()])


@with_db
def test_named(db, tmp_path):
    db.save()
    tmp_path.write_text("")
"#;

const HELPERS_MODULE: &str = r#"from pkg.db import Other


def db() -> Other:
    return Other()


DEFAULT = Other()
"#;

#[test]
fn module_level_names_that_register_no_fixture() {
    // A module, a plain function, a function the module defines, and a fixture `name=` renames
    // register nothing under the name they are bound to: the lookup goes on to the conftest.
    // Two names registering one fixture leave it open.
    let p = plugin_project("pytest_fixtures_plain_names", "[project]\nname = \"t\"\n");
    p.write("pkg/helpers.py", HELPERS_MODULE)
        .write("pkg/renamed.py", RENAMED_MODULE)
        .write(
            "tests/test_module_bound.py",
            "from pkg import db\n\n\ndef test_module_bound(db):\n    db.save()\n",
        )
        .write(
            "tests/test_function_bound.py",
            "from pkg.helpers import db\n\n\ndef test_function_bound(db):\n    db.save()\n",
        )
        .write(
            "tests/test_defined.py",
            "def db():\n    return None\n\n\ndef test_defined(db):\n    db.save()\n",
        )
        .write(
            "tests/test_renamed_bound.py",
            "from pkg.renamed import other_tmp_path as db\n\n\ndef test_renamed_bound(db):\n    db.save()\n",
        )
        .write(
            "tests/test_two_names.py",
            "from pkg.renamed import other as tmp_path\nfrom pkg.renamed import other_tmp_path\n\n\ndef test_two_names(tmp_path):\n    tmp_path.save()\n",
        );
    let db = "pkg.db.Db.save";
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 15, "client", db),
            calls("tests/conftest.py", 16, "client", "pathlib.Path.write_text"),
            calls("tests/test_defined.py", 6, "test_defined", db),
            calls("tests/test_function_bound.py", 5, "test_function_bound", db),
            calls("tests/test_module_bound.py", 5, "test_module_bound", db),
            calls("tests/test_plugins.py", 6, "test_plugins", db),
            calls("tests/test_plugins.py", 7, "test_plugins", db),
            calls("tests/test_renamed_bound.py", 5, "test_renamed_bound", db),
            calls("tests/thing_test.py", 2, "test_suffix", db),
        ]
    );
}

#[test]
fn module_level_names_bound_to_values_heki_cannot_read_stay_open() {
    // An object outside the project, a variable, and an assigned value may be a fixture: tests
    // of the module, a plugin's name, and `client(db)` (which a test of the module may call)
    // stay open.
    let p = plugin_project("pytest_fixtures_unread_names", "[project]\nname = \"t\"\n");
    p.write("pkg/helpers.py", HELPERS_MODULE)
        .write(
            "pkg/fixtures.py",
            &format!("{FIXTURES_MODULE}\n\nfrom outside_plugin import monkeypatch\n"),
        )
        .write(
            "tests/test_outside.py",
            "from outside_plugin import db\n\n\ndef test_outside(db, tmp_path):\n    db.save()\n    tmp_path.write_text(\"\")\n",
        )
        .write(
            "tests/test_value.py",
            "from pkg.helpers import DEFAULT as db\n\n\ndef test_value(db):\n    db.save()\n",
        )
        .write(
            "tests/test_assigned.py",
            "from pkg.db import Db\n\ndb = Db()\n\n\ndef test_assigned(db):\n    db.save()\n",
        )
        .write(
            "tests/test_plugin_bound.py",
            "def test_plugin_bound(monkeypatch):\n    monkeypatch.setattr(object, \"x\", 1)\n",
        );
    let path = "pathlib.Path.write_text";
    assert_eq!(
        reports(&p),
        [
            calls("tests/conftest.py", 16, "client", path),
            calls("tests/test_outside.py", 6, "test_outside", path),
            calls("tests/test_plugins.py", 6, "test_plugins", "pkg.db.Db.save"),
            calls("tests/test_plugins.py", 7, "test_plugins", "pkg.db.Db.save"),
            calls("tests/thing_test.py", 2, "test_suffix", "pkg.db.Db.save"),
        ]
    );
}

const SHAPES: &str = r#"from typing import Iterator

import pytest

from pkg.db import Db


def make_fixture():
    @pytest.fixture
    def nested() -> Db:
        return Db()

    return nested


@pytest.fixture
def bare_gen() -> Iterator:
    yield Db()


def test_outer():
    def test_inner(db):
        db.save()


class TestPlain:
    def test_method(self, db, nested, bare_gen):
        db.save()
        nested.save()
        bare_gen.save()
"#;

const OVERRIDING_CONFTEST: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture
def tmp_path(tmp_path) -> Other:
    tmp_path.write_text("")
    return Other()
"#;

const PACKAGE_PLUGIN: &str = r#"import pytest


@pytest.fixture
def pkg_client(db):
    db.save()
    return db
"#;

#[test]
fn fixtures_and_tests_in_nested_places() {
    // A fixture defined in a function and a test defined in one are none; a bare `Iterator`
    // gives no item type; a test class without the fixture finds the conftest's. A fixture
    // overriding the name it requests gets the one past its module (here pytest's), and a
    // fixture of a package's `__init__.py` looks in the package's own conftest first.
    let p = plugin_project("pytest_fixtures_places", "[project]\nname = \"t\"\n");
    p.write("tests/test_shapes.py", SHAPES)
        .write("tests/sub/conftest.py", OVERRIDING_CONFTEST)
        .write("pkg/plugin/__init__.py", PACKAGE_PLUGIN)
        .write("pkg/plugin/conftest.py", NEAR_CONFTEST);
    let either = "pkg.db.Db.save` or `pkg.db.Other.save";
    let path = "pathlib.Path.write_text";
    let db = "pkg.db.Db.save";
    assert_eq!(
        reports(&p),
        [
            calls("pkg/plugin/__init__.py", 6, "pkg_client", either),
            calls("tests/conftest.py", 15, "client", either),
            calls("tests/conftest.py", 16, "client", path),
            calls("tests/sub/conftest.py", 8, "tmp_path", path),
            calls("tests/test_plugins.py", 6, "test_plugins", db),
            calls("tests/test_plugins.py", 7, "test_plugins", db),
            calls("tests/test_shapes.py", 28, "TestPlain.test_method", db),
            calls("tests/thing_test.py", 2, "test_suffix", db),
        ]
    );
}

const WRAPPING_CONFTEST: &str = "pytest_plugins = [\"pkg.wrap\"]\n";

const WRAPPING_TESTS: &str = r#"def test_it(tmp_path):
    tmp_path.save()
"#;

/// A plugin fixture `tmp_path` requesting the `tmp_path` it overrides, declared to return `returns`.
fn wrapping_plugin(returns: &str) -> String {
    format!(
        "import pytest\nfrom pathlib import Path\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef tmp_path(tmp_path) -> {returns}:\n    tmp_path.write_text(\"\")\n    tmp_path.save()\n    return Db()\n"
    )
}

fn wrapping_project(name: &str, plugin: &str) -> Project {
    let p = project(name, "[project]\nname = \"t\"\n");
    p.write("pkg/wrap.py", plugin)
        .write("conftest.py", WRAPPING_CONFTEST)
        .write("tests/test_wrap.py", WRAPPING_TESTS);
    p
}

#[test]
fn a_plugin_fixture_overriding_a_builtin_gets_the_original() {
    // The wrapper's `tmp_path` is pytest's `Path`, not the `Db` the wrapper returns; a test
    // gets the wrapper.
    let p = wrapping_project("pytest_fixtures_wrapping", &wrapping_plugin("Db"));
    assert_eq!(
        reports(&p),
        [
            calls("pkg/wrap.py", 9, "tmp_path", "pathlib.Path.write_text"),
            calls("tests/test_wrap.py", 2, "test_it", "pkg.db.Db.save"),
        ]
    );

    // A wrapper returning the same class as the fixture it wraps.
    let p = wrapping_project("pytest_fixtures_wrapping_same", &wrapping_plugin("Path"));
    assert_eq!(
        reports(&p),
        [calls(
            "pkg/wrap.py",
            9,
            "tmp_path",
            "pathlib.Path.write_text"
        )]
    );

    // A plugin fixture of another name asks for the builtin `tmp_path`.
    let other = wrapping_plugin("Db").replace("def tmp_path(", "def wrapped(");
    let p = wrapping_project("pytest_fixtures_wrapping_other", &other);
    assert_eq!(
        reports(&p),
        [calls(
            "pkg/wrap.py",
            9,
            "wrapped",
            "pathlib.Path.write_text"
        )]
    );

    // Another plugin may register `tmp_path` before the wrapper: its parameter stays open.
    let p = wrapping_project("pytest_fixtures_wrapping_twice", &wrapping_plugin("Db"));
    p.write(
        "conftest.py",
        "pytest_plugins = [\"pkg.wrap\", \"pkg.wrap_too\"]\n",
    )
    .write("pkg/wrap_too.py", &wrapping_plugin("Db"));
    let got = reports(&p);
    assert!(
        !got.iter().any(|r| r.0 == "pkg/wrap.py" && r.1 == 9),
        "{got:?}"
    );
}

/// A class fixture overriding a module fixture of its name is given no other class's fixture of
/// the name to call a guarded method on.
const CLASS_OVERRIDES: &str = r#"import pytest

from pkg.db import Db


class Local:
    def save(self) -> None:
        pass


@pytest.fixture
def db() -> Local:
    return Local()


class TestLocal:
    @pytest.fixture
    def db(self, db):
        db.save()
        return db

    def test_saved(self, db):
        assert db


class TestStored:
    @pytest.fixture
    def db(self) -> Db:
        return Db()

    def test_stored(self, db):
        assert db
"#;

#[test]
fn a_class_fixture_overriding_a_module_one_gets_the_module_one() {
    let p = project(
        "pytest_fixtures_class_override",
        "[project]\nname = \"t\"\n",
    );
    p.write("tests/test_local.py", CLASS_OVERRIDES);
    assert_eq!(reports(&p), []);
}

/// A fixture of a base registers on the class's node beside the class's own fixture of the name
/// (`name="db"`): the overriding fixture is not given the module's alone.
const INHERITED_OVERRIDES: &str = r#"import pytest

from pkg.db import Db


class Local:
    def save(self) -> None:
        pass


@pytest.fixture
def db() -> Db:
    return Db()


class LocalMixin:
    @pytest.fixture
    def db(self):
        yield Local()


class TestSeeded(LocalMixin):
    @pytest.fixture(name="db")
    def seeded_db(self, db):
        db.save()
        return db

    def test_saved(self, db):
        assert db
"#;

#[test]
fn a_class_fixture_overriding_one_its_base_defines_gets_no_module_one() {
    let p = project(
        "pytest_fixtures_inherited_override",
        "[project]\nname = \"t\"\n",
    );
    p.write("tests/test_seeded.py", INHERITED_OVERRIDES);
    assert_eq!(reports(&p), []);
}
