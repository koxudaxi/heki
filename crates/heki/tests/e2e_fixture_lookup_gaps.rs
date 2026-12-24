//! The fixture pytest's lookup finds for a parameter in the shapes it decides by its own rules:
//! a `pytest_plugins` string split at its commas, a fixture registered by its `name=` whatever
//! name binds it, a parametrize mark scoped to the test it decorates, a fixture's parameter
//! looked up from the modules that register the fixture, `conftest.py` scope by the file's
//! directory, plugins registered for the whole session in order, and fixtures bound through a
//! module-level alias. A `call-owners` contract on the methods of the fixtures' classes shows
//! the type, as in `e2e_pytest_fixtures`.

mod common;

use common::Project;
use serde_json::Value;

const DB: &str = r#"class Db:
    def save(self) -> None: ...


class Other:
    def save(self) -> None: ...
"#;

const PYPROJECT: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]
ignore = ["MUT207"]

[[tool.heki.call-owners]]
name = "guarded"
targets = ["pkg.db.Db.save", "pkg.db.Other.save", "pathlib.Path.write_text"]
allowed-callers = ["pkg.db.*"]
"#;

const DB_FIXTURE: &str = r#"import pytest

from pkg.db import Db


@pytest.fixture
def db() -> Db:
    return Db()
"#;

const OTHER_FIXTURE: &str = r#"import pytest

from pkg.db import Other


@pytest.fixture
def db() -> Other:
    return Other()
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", PYPROJECT)
        .write("pkg/__init__.py", "")
        .write("pkg/db.py", DB);
    p
}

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

/// The report of `func` calling `target` on the line of `text` (the file `path`) holding
/// `needle`.
fn calls(path: &str, text: &str, needle: &str, func: &str, target: &str) -> (String, u64, String) {
    let at = text.find(needle).unwrap();
    let line = 1 + text[..at].matches('\n').count() as u64;
    let message = format!("`{func}` calls `{target}` outside the call owners of `guarded`");
    (path.to_owned(), line, message)
}

const PLUGIN_TEST: &str = "def test_a(db):\n    db.save()\n";

#[test]
fn a_pytest_plugins_string_names_the_modules_between_its_commas() {
    let conftest = |plugins: &str| format!("pytest_plugins = {plugins}\n");
    let p = project("fixture_gaps_plugins_string");
    p.write("pkg/plug_a.py", "")
        .write("pkg/plug_b.py", DB_FIXTURE)
        .write("tests/test_a.py", PLUGIN_TEST);
    let typed = [calls(
        "tests/test_a.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Db.save",
    )];
    p.write("tests/conftest.py", &conftest("\"pkg.plug_a,pkg.plug_b\""));
    assert_eq!(reports(&p), typed);
    // One entry of a list is one module name, commas included, which pytest cannot import.
    p.write(
        "tests/conftest.py",
        &conftest("[\"pkg.plug_a,pkg.plug_b\"]"),
    );
    assert_eq!(reports(&p), []);
}

const NAMED_HELPERS: &str = r#"import pytest

from pkg.db import Db


@pytest.fixture(name="db")
def db() -> Db:
    return Db()


@pytest.fixture
def plain() -> Db:
    return Db()
"#;

const NAMED_TESTS: &str = r#"from pkg.helpers import db as tmp_path
from pkg.helpers import plain as data


def test_named(tmp_path, db):
    tmp_path.write_text("")
    tmp_path.save()
    db.save()


def test_bound(data):
    data.save()
"#;

#[test]
fn a_fixture_named_by_name_registers_by_it_even_when_it_equals_the_functions() {
    let p = project("fixture_gaps_explicit_name");
    p.write("pkg/helpers.py", NAMED_HELPERS)
        .write("tests/test_named.py", NAMED_TESTS);
    let t = "tests/test_named.py";
    // `tmp_path` is pytest's own: the import registers `db` by its `name=`. Without `name=` the
    // name of the import registers the fixture (`data`).
    assert_eq!(
        reports(&p),
        [
            calls(
                t,
                NAMED_TESTS,
                "tmp_path.write_text",
                "test_named",
                "pathlib.Path.write_text"
            ),
            calls(
                t,
                NAMED_TESTS,
                "    db.save",
                "test_named",
                "pkg.db.Db.save"
            ),
            calls(t, NAMED_TESTS, "data.save", "test_bound", "pkg.db.Db.save"),
        ]
    );
}

const MARKED_TESTS: &str = r#"import pytest

marks = pytest.mark.parametrize("other", [1])


@pytest.mark.parametrize("db", [1, 2])
def test_marked(db):
    db.save()


def test_plain(db):
    db.save()


@marks
def test_named_mark(other):
    other.save()


class TestGroup:
    @pytest.mark.parametrize("db", [1])
    def test_method_marked(self, db):
        db.save()

    def test_method_plain(self, db):
        db.save()


@pytest.mark.parametrize("db", [1])
class TestMarked:
    def test_in_marked_class(self, db):
        db.save()
"#;

const MARKED_CONFTEST: &str = r#"import pytest

from pkg.db import Db, Other


@pytest.fixture
def db() -> Db:
    return Db()


@pytest.fixture
def other() -> Other:
    return Other()


@pytest.fixture
def client(db):
    db.save()
    return db
"#;

const MODULE_MARKED: &str = r#"import pytest

pytestmark = pytest.mark.parametrize("db", [1])


def test_module_marked(db):
    db.save()
"#;

const MARKED_BASE: &str = r#"import pytest


@pytest.mark.parametrize("db", [1])
class BaseMarked:
    pass
"#;

const MARKED_CHILD: &str = r#"from pkg.bases import BaseMarked


class TestChild(BaseMarked):
    def test_child(self, db):
        db.save()
"#;

const OTHER_MARKED: &str = "def test_other_module(other):\n    other.save()\n";

#[test]
fn a_parametrize_mark_applies_to_the_test_it_decorates() {
    let p = project("fixture_gaps_scoped_marks");
    p.write("tests/conftest.py", MARKED_CONFTEST)
        .write("tests/test_marked.py", MARKED_TESTS)
        .write("tests/test_module_marked.py", MODULE_MARKED)
        .write("tests/test_other.py", OTHER_MARKED)
        .write("pkg/bases.py", MARKED_BASE)
        .write("tests/test_child.py", MARKED_CHILD);
    let t = "tests/test_marked.py";
    // The marked tests, the class a mark decorates and its subclasses in other modules, a
    // module's `pytestmark`, a mark bound to a name first (any test of its module may use it),
    // and the conftest fixture's `db` (any test may parametrize it) stay untyped.
    let plain = "db.save()\n\n\n@marks";
    let method = "db.save()\n\n\n@pytest.mark.parametrize(\"db\", [1])\nclass";
    let other = "tests/test_other.py";
    assert_eq!(
        reports(&p),
        [
            calls(t, MARKED_TESTS, plain, "test_plain", "pkg.db.Db.save"),
            calls(
                t,
                MARKED_TESTS,
                method,
                "TestGroup.test_method_plain",
                "pkg.db.Db.save"
            ),
            calls(
                other,
                OTHER_MARKED,
                "other.save",
                "test_other_module",
                "pkg.db.Other.save"
            ),
        ]
    );
}

const NESTED_BASES: &str = r#"import pytest

from pkg.db import Other


@pytest.mark.parametrize("db", [1])
class MarkedBase:
    pass


class BodyBase:
    pytestmark = [pytest.mark.parametrize("db", [1])]


class FixtureBase:
    @pytest.fixture
    def db(self) -> Other:
        return Other()
"#;

const NESTED_TESTS: &str = r#"import pytest

from pkg.bases import BodyBase, FixtureBase, MarkedBase
from pkg.db import Other


class TestPlain:
    class TestInner:
        def test_plain(self, db):
            db.save()


@pytest.mark.parametrize("db", [1])
class TestOuter:
    class TestInner:
        def test_nested(self, db):
            db.save()


@pytest.mark.parametrize("db", [1])
class TestA:
    class TestB:
        class TestC:
            def test_deep(self, db):
                db.save()


class TestMarkedBase(MarkedBase):
    class TestInner:
        def test_marked_base(self, db):
            db.save()


class TestBodyBase(BodyBase):
    class TestInner:
        def test_body_base(self, db):
            db.save()


class TestFixture:
    @pytest.fixture
    def db(self) -> Other:
        return Other()

    class TestInner:
        def test_enclosing_fixture(self, db):
            db.save()


class TestFixtureBase(FixtureBase):
    class TestInner:
        def test_enclosing_base_fixture(self, db):
            db.save()


class TestConstructed:
    def __init__(self):
        pass

    class TestInner:
        def test_not_collected(self, db):
            db.save()


class TestOutside(Exception):
    class TestInner:
        def test_outside_base(self, db):
            db.save()

"#;

#[test]
fn a_test_in_a_nested_class_gets_the_marks_and_fixtures_of_each_enclosing_class() {
    let p = project("fixture_gaps_nested_classes");
    p.write("tests/conftest.py", DB_FIXTURE)
        .write("pkg/bases.py", NESTED_BASES)
        .write("tests/test_nested.py", NESTED_TESTS);
    let t = "tests/test_nested.py";
    // A parametrize mark of an enclosing class, of a class deeper out, or of a base of an
    // enclosing class (on it or in its body's `pytestmark`) applies to the nested test; a
    // fixture of an enclosing class or of its base is the nearest; a constructed enclosing
    // class or one with a base outside the project leaves the test uncollected or open.
    assert_eq!(
        reports(&p),
        [
            calls(
                t,
                NESTED_TESTS,
                "db.save",
                "TestPlain.TestInner.test_plain",
                "pkg.db.Db.save"
            ),
            calls(
                t,
                NESTED_TESTS,
                "db.save()\n\n\nclass TestFixtureBase",
                "TestFixture.TestInner.test_enclosing_fixture",
                "pkg.db.Other.save"
            ),
            calls(
                t,
                NESTED_TESTS,
                "db.save()\n\n\nclass TestConstructed",
                "TestFixtureBase.TestInner.test_enclosing_base_fixture",
                "pkg.db.Other.save"
            ),
        ]
    );
}

const OVERRIDING_HELPERS: &str = r#"import pytest

from pkg.db import Db


@pytest.fixture
def tmp_path() -> Db:
    return Db()


@pytest.fixture
def client(tmp_path):
    tmp_path.write_text("")
    return tmp_path
"#;

#[test]
fn a_fixtures_parameter_is_looked_up_from_the_modules_registering_it() {
    let p = project("fixture_gaps_importer_lookup");
    p.write("pkg/helpers.py", OVERRIDING_HELPERS).write(
        "tests/test_client.py",
        "from pkg.helpers import client\n\n\ndef test_c(client):\n    pass\n",
    );
    let h = "pkg/helpers.py";
    // The importer has no `tmp_path` of its own: pytest gives the fixture its builtin one.
    assert_eq!(
        reports(&p),
        [calls(
            h,
            OVERRIDING_HELPERS,
            "tmp_path.write_text",
            "client",
            "pathlib.Path.write_text"
        )]
    );
    // An importer binding the override too gives it the override.
    p.write(
        "tests/test_client.py",
        "from pkg.helpers import client, tmp_path\n\n\ndef test_c(client):\n    pass\n",
    );
    assert_eq!(reports(&p), []);
}

const OVERRIDING_TMP_PATH: &str = r#"import pytest

from pkg.db import Db


@pytest.fixture
def tmp_path(tmp_path) -> Db:
    tmp_path.write_text("")
    return Db()
"#;

#[test]
fn each_module_registering_a_fixture_by_importing_it_gives_its_parameter() {
    let p = project("fixture_gaps_binders");
    let test = |head: &str| format!("{head}\n\n\ndef test_c(client):\n    pass\n");
    let import = "from pkg.helpers import client";
    p.write("pkg/helpers.py", OVERRIDING_HELPERS)
        .write("tests/test_a.py", &test(import))
        .write("tests/test_b.py", &test(import));
    let h = "pkg/helpers.py";
    let needle = "tmp_path.write_text";
    let path_write = calls(
        h,
        OVERRIDING_HELPERS,
        needle,
        "client",
        "pathlib.Path.write_text",
    );
    // Two test modules registering `client`, then a test module and a plugin, each give it
    // pytest's `tmp_path`.
    assert_eq!(reports(&p), std::slice::from_ref(&path_write));
    p.write("pkg/plug.py", &format!("{import}\n"))
        .write("tests/test_b.py", &test("pytest_plugins = [\"pkg.plug\"]"));
    assert_eq!(reports(&p), [path_write]);
    // A registering module binding `tmp_path` to an object heki does not follow leaves it open.
    p.write(
        "tests/test_a.py",
        &test(&format!("{import}\n\ntmp_path = object()")),
    );
    assert_eq!(reports(&p), []);

    // A registered fixture requesting its own name starts past the registering module.
    let p = project("fixture_gaps_overriding_binder");
    p.write("pkg/over.py", OVERRIDING_TMP_PATH).write(
        "tests/test_over.py",
        "from pkg.over import tmp_path\n\n\ndef test_t(tmp_path):\n    pass\n",
    );
    let over = "pkg/over.py";
    assert_eq!(
        reports(&p),
        [calls(
            over,
            OVERRIDING_TMP_PATH,
            needle,
            "tmp_path",
            "pathlib.Path.write_text"
        )]
    );
}

fn src_project(name: &str) -> Project {
    let p = project(name);
    p.write("src/conftest.py", OTHER_FIXTURE)
        .write("src/app/__init__.py", "")
        .write("src/app/test_inside.py", PLUGIN_TEST)
        .write("tests/sub/test_outside.py", PLUGIN_TEST);
    p
}

#[test]
fn conftest_scope_follows_the_files_directory_in_a_src_layout() {
    // Only the tests below `src/` see `src/conftest.py`: no fixture `db` reaches the test
    // below `tests/`.
    let inside = calls(
        "src/app/test_inside.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Other.save",
    );
    assert_eq!(
        reports(&src_project("fixture_gaps_src_conftest")),
        std::slice::from_ref(&inside)
    );
    // The conftest of `tests/` gives it one.
    let p = src_project("fixture_gaps_src_and_tests_conftest");
    p.write("tests/conftest.py", DB_FIXTURE);
    let outside = calls(
        "tests/sub/test_outside.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Db.save",
    );
    assert_eq!(reports(&p), [inside, outside]);
}

#[test]
fn the_root_conftest_and_a_source_roots_conftest_are_two_modules() {
    // pytest imports both as `conftest`; each gives `db` to the tests below its directory.
    let p = src_project("fixture_gaps_root_and_src_conftest");
    p.write("conftest.py", DB_FIXTURE);
    let inside = calls(
        "src/app/test_inside.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Other.save",
    );
    let outside = calls(
        "tests/sub/test_outside.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Db.save",
    );
    assert_eq!(reports(&p), [inside.clone(), outside.clone()]);
    // Without its own `db`, the conftest below `src/` leaves the root's to its tests.
    p.write("src/conftest.py", "");
    let inherited = calls(
        "src/app/test_inside.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Db.save",
    );
    assert_eq!(reports(&p), [inherited, outside]);
}

const LOADER_TEST: &str = "pytest_plugins = [\"pkg.loader\"]\n\n\ndef test_loader():\n    pass\n";

#[test]
fn a_test_modules_plugins_and_the_plugins_they_load_reach_every_test() {
    let p = project("fixture_gaps_session_plugins");
    p.write("pkg/loader.py", "pytest_plugins = [\"pkg.plug\"]\n")
        .write("pkg/plug.py", DB_FIXTURE)
        .write("tests/test_loader.py", LOADER_TEST)
        .write("tests/test_other.py", PLUGIN_TEST);
    // pytest registers a plugin for the session: a test collected after the loader gets the
    // fixture, one collected before it gets none and fails.
    let typed = calls(
        "tests/test_other.py",
        PLUGIN_TEST,
        "db.save",
        "test_a",
        "pkg.db.Db.save",
    );
    assert_eq!(reports(&p), [typed]);
    // A plugin giving a builtin fixture's name: the tests collected before the loader get the
    // builtin one.
    let builtin = "def test_a(tmp_path):\n    tmp_path.write_text(\"\")\n";
    p.write(
        "pkg/plug.py",
        &DB_FIXTURE.replace("def db()", "def tmp_path()"),
    )
    .write("tests/test_other.py", builtin);
    let joined = calls(
        "tests/test_other.py",
        builtin,
        "tmp_path.write_text",
        "test_a",
        "pathlib.Path.write_text",
    );
    assert_eq!(reports(&p), [joined]);
    // A plugin no `pytest_plugins` names registers nothing.
    p.write("pkg/loader.py", "")
        .write("tests/test_other.py", PLUGIN_TEST)
        .write("pkg/plug.py", DB_FIXTURE);
    assert_eq!(reports(&p), []);
}

#[test]
fn the_later_of_two_plugins_of_one_list_gives_the_fixture() {
    let p = project("fixture_gaps_later_plugin");
    p.write("pkg/first.py", OTHER_FIXTURE)
        .write("pkg/second.py", DB_FIXTURE)
        .write(
            "tests/conftest.py",
            "pytest_plugins = [\"pkg.first\", \"pkg.second\"]\n",
        )
        .write("tests/test_a.py", PLUGIN_TEST);
    let t = "tests/test_a.py";
    assert_eq!(
        reports(&p),
        [calls(t, PLUGIN_TEST, "db.save", "test_a", "pkg.db.Db.save")]
    );
    // When another list names one of them, the order depends on which pytest reads first:
    // either may give the fixture.
    p.write("conftest.py", "pytest_plugins = [\"pkg.second\"]\n");
    let either = "pkg.db.Db.save` or `pkg.db.Other.save";
    assert_eq!(
        reports(&p),
        [calls(t, PLUGIN_TEST, "db.save", "test_a", either)]
    );
}

const BRIDGE_TEST: &str =
    "from pkg.bridge import exported as db\n\n\ndef test_a(db):\n    db.save()\n";

#[test]
fn a_fixture_bound_through_a_module_level_alias_registers() {
    let p = project("fixture_gaps_alias");
    p.write("pkg/helpers.py", DB_FIXTURE)
        .write(
            "pkg/bridge.py",
            "from pkg.helpers import db\n\nexported = db\n",
        )
        .write("tests/test_a.py", BRIDGE_TEST);
    assert_eq!(
        reports(&p),
        [calls(
            "tests/test_a.py",
            BRIDGE_TEST,
            "db.save",
            "test_a",
            "pkg.db.Db.save"
        )]
    );
    // An alias of a value heki cannot tell is no fixture leaves the name open.
    p.write(
        "pkg/bridge.py",
        "from pkg.helpers import db\n\nexported = make(db)\n",
    );
    assert_eq!(reports(&p), []);
}
