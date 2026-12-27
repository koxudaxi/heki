//! What pytest itself does is the measure of these.

use super::*;
use crate::analyze_module;
use heki_ast::parse_module;
use heki_env::{PythonVersion, RuntimeProfile};

fn read_with(source: &str, conventions: &PytestConventions) -> PytestModule {
    let module = parse_module(source).unwrap();
    let lines = LineIndex::from_source(source);
    let model = analyze_module(&module, source, RuntimeProfile::from(PythonVersion::PY315));
    model.pytest_module_with(&module, &lines, conventions)
}

fn read(source: &str) -> PytestModule {
    read_with(source, &PytestConventions::default())
}

fn paths(module: &PytestModule) -> Vec<&str> {
    (module.tests.iter())
        .map(|test| test.node_path.as_str())
        .collect()
}

/// Whether the module says that pytest may collect more, or select otherwise, than it tells.
fn is_open(module: &PytestModule) -> bool {
    !module.knows_all_tests()
}

#[test]
fn tests_are_found_by_name_and_by_class() {
    let module = read(
        "
import unittest
from unittest import IsolatedAsyncioTestCase as Async

def test_plain(): ...
async def testing(): ...
def helper(): ...

class TestBox:
    def test_in(self): ...
    def helper(self): ...
    class TestInner:
        def test_deep(self): ...
    class Other:
        def test_not_here(self): ...

class TestMade:
    def __init__(self): ...
    def test_not_here(self): ...

class Checks(unittest.TestCase):
    def __init__(self, *args): super().__init__(*args)
    def test_old(self): ...
    class TestInner:
        def test_not_here(self): ...

class Coroutines(Async):
    async def test_new(self): ...

class Alone(unittest.TestCase):
    def runTest(self): ...

class NotAlone(Alone):
    def test_first(self): ...

class Other:
    def test_not_here(self): ...
",
    );
    let expected = [
        "test_plain",
        "testing",
        "TestBox::test_in",
        "TestBox::TestInner::test_deep",
        "Checks::test_old",
        "Coroutines::test_new",
        "Alone::runTest",
        "NotAlone::test_first",
    ];
    assert_eq!(paths(&module), expected);
    let old = &module.tests[4];
    assert!(old.is_unittest && !old.is_async);
    assert!(!is_open(&module));
}

#[test]
fn the_names_of_tests_are_a_setting() {
    let conventions = PytestConventions {
        python_classes: vec!["*Suite".to_owned(), "Spec".to_owned()],
        python_functions: vec!["check_[a-c]*".to_owned()],
    };
    let source = "
def check_a(): ...
def check_z(): ...
def test_a(): ...
class LoginSuite:
    def check_b(self): ...
class Specs:
    def check_c(self): ...
class TestBox:
    def check_a(self): ...
";
    let module = read_with(source, &conventions);
    let expected = ["check_a", "LoginSuite::check_b", "Specs::check_c"];
    assert_eq!(paths(&module), expected);
}

#[test]
fn a_name_stands_for_the_last_thing_bound_to_it() {
    let module = read(
        "
from typing import TYPE_CHECKING
import sys

def test_twice(): ...
def test_twice(): ...
def test_gone(): ...
del test_gone
def test_off(): ...
test_off.__test__ = False
def test_none(): ...
test_none = None
def test_off(): ...
test_off, test_swapped = None, test_off
def _impl(): ...
test_named = _impl
if TYPE_CHECKING:
    def test_typed(): ...
if sys.platform == 'linux':
    def test_there(): ...
else:
    def test_there(): ...
    def test_elsewhere(): ...
try:
    import json
except ImportError:
    json = None
else:
    def test_json(): ...
with open('x') as file:
    def test_with(): ...
match sys.platform:
    case 'linux':
        def test_case(): ...
if __name__ == '__main__':
    def test_main(): ...

class TestBox:
    @property
    def test_value(self): ...
    if sys.platform == 'linux':
        def test_there(self): ...
class TestOff:
    __test__ = False
    def test_a(self): ...
class Chosen:
    __test__ = True
    def test_a(self): ...
",
    );
    let expected = [
        "test_twice",
        "test_swapped",
        "test_named",
        "test_there",
        "test_elsewhere",
        "test_json",
        "test_with",
        "test_case",
        "TestBox::test_there",
        "Chosen::test_a",
    ];
    assert_eq!(paths(&module), expected);
    assert_eq!(module.tests[0].first_line, 6);
    assert!(!is_open(&module));
    assert!(paths(&read("__test__ = False\ndef test_a(): ...\n")).is_empty());
}

#[test]
fn a_class_has_the_tests_of_its_bases_in_the_module() {
    let module = read(
        "
import unittest
import pytest

class Shared:
    pytestmark = pytest.mark.usefixtures('db')
    def test_a(self): ...
    def test_b(self): ...

class TestOne(Shared):
    def test_b(self, extra): ...

class Base(unittest.TestCase):
    def test_c(self): ...

class Derived(Shared, Base):
    test_a = None

class Made:
    def __init__(self): ...
class TestMade(Made):
    def test_not_here(self): ...
",
    );
    let expected = [
        "TestOne::test_a",
        "TestOne::test_b",
        "Base::test_c",
        "Derived::test_b",
        "Derived::test_c",
    ];
    assert_eq!(paths(&module), expected);
    assert_eq!(module.tests[0].fixtures, ["db"]);
    assert_eq!(module.tests[1].fixtures, ["extra", "db"]);
    assert_eq!(module.tests[1].def_line, 11);
    assert_eq!(module.tests[3].def_line, 8);
    assert!(!is_open(&module));
}

#[test]
fn a_test_that_is_not_seen_leaves_the_module_open() {
    for source in [
        "from .base import *\n",
        "from .shared import test_a\n",
        "from .shared import StorageTests\n",
        "from .shared import make\ntest_a = make()\n",
        "from .shared import Suite\nclass TestA(Suite):\n    def test_a(self): ...\n",
        "from .shared import Suite\nclass Checks(Suite):\n    def test_a(self): ...\n",
        "from .shared import Meta\nclass TestA(metaclass=Meta): ...\n",
        "from .shared import each\n@each\nclass TestA: ...\n",
        "from .shared import each\nclass TestA: ...\neach(TestA)\n",
        "from .shared import flag\nclass Suite:\n    __test__ = flag\n    def test_a(self): ...\n",
        "from .shared import test_a\nclass TestA:\n    test_b = test_a\n",
        "class TestA: ...\nTestA.test_a = lambda self: None\n",
        "class TestA: ...\nfor i in range(3):\n    setattr(TestA, f'test_{i}', None)\n",
        "class TestA: ...\ndef add():\n    setattr(TestA, 'test_a', None)\nadd()\n",
        "import sys\ndef add():\n    setattr(sys.modules[__name__], 'test_a', None)\nadd()\n",
        "def add():\n    globals()['test_a'] = None\nadd()\n",
        "class TestA:\n    locals()['test_a'] = None\n",
        "exec('def test_a(): ...')\n",
        "import sys\nif sys.platform:\n    class TestA:\n        def test_a(self): ...\nelse:\n    class TestA: ...\n",
        "try:\n    from .fast import test_a\nexcept ImportError:\n    def test_a(): ...\n",
        "from .shared import flag\ndef f(): ...\nf.__test__ = flag\n",
        "def check(self): ...\nclass TestA:\n    test_a = staticmethod(check)\n",
        "import pytest\ndef check(): ...\ntest_a = pytest.mark.slow(check)\n",
        "import unittest\ndef check(): ...\ntest_a = unittest.skip('later')(check)\n",
        "from tempfile import gettempdir as test_a\n",
        "import sys\nclass Checks:\n    if sys.platform:\n        __test__ = True\n    def test_a(self): ...\n",
        "class Base:\n    test_a = None\nclass One(Base): ...\nclass Two(Base):\n    def test_a(self): ...\nclass TestA(One, Two): ...\n",
    ] {
        assert!(is_open(&read(source)), "{source}");
    }
}

#[test]
fn what_holds_no_test_leaves_the_module_closed() {
    for source in [
        "import testing_tools\nfrom testing_tools import client\n",
        "import os\nfrom pathlib import Path\ntest_dir = Path(__file__).parent\ntest_file = os.path.join('a', 'b')\n",
        "from .shared import Model\nclass Fake(Model):\n    name = 'x'\n",
        "from .shared import Model\ntest_data = [Model(), {'a': Model}]\n",
        "from abc import ABC\nfrom typing import Generic, TypeVar\nT = TypeVar('T')\nclass TestA(ABC, Generic[T]):\n    def test_a(self): ...\n",
        "from .shared import thing\ndef test_a():\n    setattr(thing, 'x', 1)\n    exec('y = 1')\n",
        "test_a, test_b = 1, 'x'\n[test_c, *test_d] = range(3)\ntest_e: int = 1\ntest_f: int\n",
    ] {
        assert!(!is_open(&read(source)), "{source}");
    }
}

#[test]
fn collection_that_other_code_decides_is_dynamic() {
    for (source, expected) in [
        ("def pytest_collection_modifyitems(items): ...\n", true),
        ("from .hooks import pytest_generate_tests\n", true),
        (
            "class Plugin:\n    def pytest_collection_modifyitems(self, items): ...\n",
            true,
        ),
        (
            "import pytest\n@pytest.hookimpl(specname='pytest_itemcollected')\ndef mark(item): ...\n",
            true,
        ),
        (
            "import pytest\n@pytest.hookimpl(specname='pytest_configure')\ndef setup(config): ...\n",
            false,
        ),
        (
            "def fixture(request):\n    request.node.add_marker('slow')\n",
            true,
        ),
        ("for i in range(3): ...\n", true),
        ("while False: ...\n", true),
        ("class TestA:\n    for i in range(3): ...\n", false),
        ("from .fixtures import *\n", true),
        ("from os.path import *\n", false),
        ("def pytest_configure(config): ...\n", false),
    ] {
        let module = read(source);
        assert_eq!(module.has_dynamic_collection, expected, "{source}");
    }
    let module = read("pytest_plugins = ['a']\ndef pytest_addoption(parser): ...\n");
    assert_eq!(module.hooks, ["pytest_addoption"]);
}

#[test]
fn fixtures_are_read_from_their_decorator() {
    let module = read(
        "
import pytest
from pytest import fixture as fx
from .shared import SCOPE

@pytest.fixture('session', name='server')
def start_server(tmp_path_factory, retries=3):
    timeout = 5000
    sock.bind(('127.0.0.1', 8089))
    HTTPServer(['', 9100], Handler)
    Server(port=9101)
    Server(port=0)
    Server(port=timeout)

@fx
async def client(server): ...

@pytest.fixture(scope=SCOPE, autouse=SCOPE, params=[1, 2])
def each(): ...

@pytest.fixture(autouse=None, params=None)
def test_none(): ...

class TestBox:
    @tools.fixture(autouse=True)
    def inside(self, client): ...
    @staticmethod
    @pytest.fixture
    def free(client): ...
",
    );
    let found: Vec<_> = (module.fixtures.iter())
        .map(|f| (&*f.name, &*f.scope, f.autouse, f.has_params, f.is_async))
        .collect();
    let expected = [
        ("server", "session", false, false, false),
        ("client", "function", false, false, true),
        ("each", "function", true, true, false),
        ("test_none", "function", false, false, false),
        ("inside", "function", true, false, false),
        ("free", "function", false, false, false),
    ];
    assert_eq!(found, expected);
    let server = &module.fixtures[0];
    assert_eq!(server.dependencies, ["tmp_path_factory"]);
    assert_eq!(server.fixed_ports, [8089, 9100, 9101]);
    assert_eq!((server.first_line, server.def_line), (6, 7));
    assert_eq!(module.fixtures[4].dependencies, ["client"]);
    assert_eq!(module.fixtures[5].dependencies, ["client"]);
    assert!(module.tests.is_empty());
}

#[test]
fn a_test_asks_for_its_arguments_and_used_fixtures() {
    let module = read(
        "
import pytest
from unittest import TestCase, mock

pytestmark = pytest.mark.usefixtures('seed')

@mock.patch('a.b')
@mock.patch('a.c', new=1)
@mock.patch.object(mock, 'd')
def test_patched(first, second, db, *, clock, timeout=3): ...

@mock.patch('a.b')
class TestBox:
    def test_in(self, mocked, db): ...
    @staticmethod
    def test_free(mocked, db): ...
    @pytest.mark.parametrize('db, size', [(1, 2)], indirect=['db'])
    def test_cases(self, mocked, db, size): ...
    @pytest.mark.parametrize(['kind', 'size'], [(1, 2)])
    def test_listed(self, mocked, db, kind, size): ...

class Old(TestCase):
    @mock.patch('a.b')
    def test_old(self, mocked): ...
",
    );
    let fixtures: Vec<_> = module.tests.iter().map(|test| &test.fixtures[..]).collect();
    let expected = [
        &["db", "clock", "seed"][..],
        &["db", "seed"],
        &["db", "seed"],
        &["db", "seed"],
        &["db", "seed"],
        &["seed"],
    ];
    assert_eq!(fixtures, expected);
}

#[test]
fn the_cases_of_a_test_are_counted() {
    for (marks, cases, is_dynamic) in [
        ("@pytest.mark.parametrize('a', [1, 2, 3])", 3, false),
        (
            "@pytest.mark.parametrize('a', (1, 2))\n@pytest.mark.parametrize('b', [1, 2])",
            4,
            false,
        ),
        ("@pytest.mark.parametrize('a', [])", 1, false),
        (
            "@pytest.mark.parametrize('a', [1, 2], ids=['x', None])",
            2,
            false,
        ),
        ("@pytest.mark.parametrize('a', [1, 2], ids=str)", 2, true),
        ("@pytest.mark.parametrize('a', [1, *CASES])", 2, true),
        ("@pytest.mark.parametrize('a', range(3))", 1, true),
        ("@pytest.mark.parametrize('a')", 1, true),
        ("@pytest.mark.parametrize('a', {1, 2})", 2, false),
        ("@pytest.mark.parametrize(['a'], [(1,), (2,)])", 2, false),
        // `OPTIONS = {'argnames': 'a', 'argvalues': [1, 2]}`
        ("@pytest.mark.parametrize(**OPTIONS)", 1, true),
        ("@both", 2, false),
        ("@each('a', [1, 2])", 2, false),
        ("@pytest.mark.slow", 1, false),
        ("@unread", 1, true),
    ] {
        let source = format!(
            "import pytest\nfrom .shared import unread\nCASES = [1]\n\
             both = pytest.mark.parametrize('a', [1, 2])\neach = pytest.mark.parametrize\n\
             {marks}\ndef test_a(a): ...\n"
        );
        let module = read(&source);
        let [test] = &module.tests[..] else {
            panic!("{marks}")
        };
        let found = (test.static_cases, test.has_dynamic_parametrize);
        assert_eq!(found, (cases, is_dynamic), "{marks}");
    }
    let module = read(
        "
import pytest
pytestmark = [pytest.mark.parametrize('a', [1, 2])]
@pytest.mark.parametrize('b', [1, 2, 3])
class TestBox:
    @pytest.mark.parametrize('c', [1, 2])
    def test_a(self, a, b, c, d): ...
",
    );
    assert_eq!(module.tests[0].static_cases, 12);
    assert_eq!(module.tests[0].fixtures, ["d"]);
}

#[test]
fn a_mark_expression_is_decided_by_the_marks_the_module_names() {
    use ThreeValued::{False, True, Unknown};
    let source = "
import pytest
from pytest import mark as m
pytestmark = [pytest.mark.integration]
pytestmark += [m.db]
MARK = pytest.mark
if __debug__:
    flaky = MARK.flaky
@flaky
@pytest.mark.parametrize('a', [pytest.param(1, marks=pytest.mark.fast)])
def test_a(a): ...
";
    let module = read(source);
    assert_eq!(module.module_marks, ["db", "integration"]);
    let marks = ["db", "fast", "flaky", "integration", "parametrize"];
    assert_eq!(module.all_marks, marks);
    for (expr, expected) in [
        ("integration", True),
        ("db and integration", True),
        ("not db", False),
        ("fast", Unknown),
        ("slow", False),
        ("slow or db", True),
        ("slow and fast", False),
        ("fast or slow", Unknown),
        ("not (slow or absent)", True),
    ] {
        let expr = PytestFilterExpr::parse(expr).unwrap();
        assert_eq!(module.eval_mark_expr(&expr, true), expected, "{expr:?}");
    }
    let slow = PytestFilterExpr::parse("slow").unwrap();
    assert_eq!(module.eval_mark_expr(&slow, false), Unknown);
}

#[test]
fn a_mark_that_is_not_read_leaves_the_marks_open() {
    let slow = PytestFilterExpr::parse("slow").unwrap();
    for (source, expected) in [
        ("@pytest.mark.db\ndef test_a(): ...\n", false),
        ("@functools.cache\ndef test_a(): ...\n", false),
        ("@shared.needs_db\ndef test_a(): ...\n", true),
        ("@shared.needs_db()\ndef test_a(): ...\n", true),
        ("def deco(f): return f\n@deco\ndef test_a(): ...\n", true),
        (
            "@shared.needs_db\ndef helper(): ...\ndef test_a(): ...\n",
            false,
        ),
        ("pytestmark = shared.marks\ndef test_a(): ...\n", true),
        (
            "pytestmark = [pytest.mark.db, shared.mine]\ndef test_a(): ...\n",
            true,
        ),
        (
            "pytestmark = [pytest.mark.db] + shared.marks\ndef test_a(): ...\n",
            true,
        ),
        (
            "pytestmark = pytest.mark.db if shared else shared.mine\ndef test_a(): ...\n",
            true,
        ),
        (
            "pytestmark = pytest.mark.db if shared else []\ndef test_a(): ...\n",
            false,
        ),
        ("pytestmark = []\ndef test_a(): ...\n", false),
        (
            "class TestA:\n    pytestmark = shared.marks\n    def test_a(self): ...\n",
            true,
        ),
        (
            "def test_a(): ...\ntest_a.pytestmark = shared.marks\n",
            true,
        ),
        (
            "def test_a(): ...\ngetattr(pytest.mark, 'slow')(test_a)\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', shared.CASES)\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [shared.CASE])\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [*shared.CASES])\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [(shared.x, 1)])\ndef test_a(a): ...\n",
            false,
        ),
        (
            "@pytest.mark.parametrize('a', range(3))\ndef test_a(a): ...\n",
            false,
        ),
        (
            "@pytest.mark.parametrize('a', sorted(shared.CASES))\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [(x, 1) for x in shared.CASES])\ndef test_a(a): ...\n",
            false,
        ),
        (
            "@pytest.mark.parametrize('a', [x for x in shared.CASES])\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [pytest.param(shared.x, id='x')])\ndef test_a(a): ...\n",
            false,
        ),
        (
            "@pytest.mark.parametrize('a', [pytest.param(1, marks=shared.mine)])\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.mark.parametrize('a', [pytest.param(1, **shared.more)])\ndef test_a(a): ...\n",
            true,
        ),
        (
            "CASES = [1]\n@pytest.mark.parametrize('a', CASES)\ndef test_a(a): ...\n",
            false,
        ),
        (
            "CASES = {'x': shared.CASE}\n@pytest.mark.parametrize('a', CASES.values())\ndef test_a(a): ...\n",
            true,
        ),
        (
            "CASES = [1]\nCASES += shared.CASES\n@pytest.mark.parametrize('a', CASES)\ndef test_a(a): ...\n",
            true,
        ),
        (
            "CASES = []\nCASES.extend(shared.CASES)\n@pytest.mark.parametrize('a', CASES)\ndef test_a(a): ...\n",
            true,
        ),
        (
            "CASES = {}\nCASES['x'] = shared.CASE\n@pytest.mark.parametrize('a', CASES.values())\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.fixture(params=shared.CASES)\ndef a(): ...\ndef test_a(a): ...\n",
            true,
        ),
        (
            "@pytest.fixture(params=[1, 2])\ndef a(): ...\ndef test_a(a): ...\n",
            false,
        ),
        (
            "CASES = [1]\nCASES.append(shared.CASE)\n@pytest.mark.parametrize('a', CASES)\ndef test_a(a): ...\n",
            true,
        ),
        (
            "if shared:\n    @shared.mine\n    def test_a(): ...\nelse:\n    def test_a(): ...\n",
            true,
        ),
        (
            "if shared:\n    slow = shared.mine\nelse:\n    slow = pytest.mark.db\n@slow\ndef test_a(): ...\n",
            true,
        ),
        (
            "if shared:\n    mine = pytest.mark.x\nelse:\n    mine = pytest.mark.y\n@mine\ndef test_a(): ...\n",
            false,
        ),
        (
            "if shared:\n    pytestmark = pytest.mark.x\ndef test_a(): ...\n",
            false,
        ),
    ] {
        let source = format!("import functools\nimport pytest\nfrom . import shared\n{source}");
        let module = read(&source);
        let found = module.eval_mark_expr(&slow, true) != ThreeValued::False;
        assert_eq!(found, expected, "{source}");
    }
}

#[test]
fn a_case_that_is_written_elsewhere_keeps_its_unread_marks() {
    let slow = PytestFilterExpr::parse("slow").unwrap();
    for (before, case, expected) in [
        ("case = pytest.param(1, marks=MARK)", "case", true),
        ("case = pytest.param(1, **{'marks': MARK})", "case", true),
        (
            "ALL = [pytest.mark.db, MARK]\ncase = pytest.param(1, marks=ALL)",
            "case",
            true,
        ),
        (
            "class Cases:\n    one = pytest.param(1, marks=MARK)",
            "Cases.one",
            true,
        ),
        (
            "case = pytest.param(1, marks=MARK)\nother = case",
            "other if other else 1",
            true,
        ),
        ("from shared import param", "param(1)", true),
        ("case = pytest.param(MARK, id='x')", "case", false),
        (
            "case = pytest.param(1, marks=pytest.mark.db)",
            "case",
            false,
        ),
        ("case = 1", "case", false),
        ("case = pytest.param(1, marks=MARK)", "(case, 1)", false),
    ] {
        let source = format!(
            "import pytest\nfrom shared import MARK\n{before}\n\
             @pytest.mark.parametrize('v', [{case}])\ndef test_a(v): ...\n"
        );
        let module = read(&source);
        let found = module.eval_mark_expr(&slow, true) != ThreeValued::False;
        assert_eq!(found, expected, "{source}");
        assert!(module.may_have_case_ids, "{source}");
    }
}

#[test]
fn a_fixture_with_unpacked_options_may_have_params() {
    let special = PytestFilterExpr::parse("special").unwrap();
    for (options, asked, expected) in [
        ("**OPTIONS", "value", ThreeValued::Unknown),
        ("scope='module', **OPTIONS", "value", ThreeValued::Unknown),
        // It may be an `autouse` one, or have another name.
        ("**OPTIONS", "", ThreeValued::Unknown),
        ("**OPTIONS", "other", ThreeValued::Unknown),
        ("scope='module'", "value", ThreeValued::False),
    ] {
        let source = format!(
            "import pytest\nOPTIONS = {{'params': [pytest.param(1, id='special')]}}\n\
             @pytest.fixture({options})\ndef value(): ...\ndef test_a({asked}): ...\n"
        );
        let module = read(&source);
        let by_keyword = module.eval_keyword_expr("tests/test_x.py", &special);
        let by_mark = module.eval_mark_expr(&special, true);
        assert_eq!((by_keyword, by_mark), (expected, expected), "{source}");
    }
}

#[test]
fn a_value_is_followed_to_the_cases_it_becomes() {
    let slow = PytestFilterExpr::parse("slow").unwrap();
    for (before, values, expected) in [
        ("CASES = []\nCASES += [1]", "CASES", false),
        ("CASES = [1]\nCASES += [2]", "CASES", false),
        (
            "CASES = [1]\nCASES.append(shared.CASE)\nCASES.append(shared.CASE)",
            "CASES",
            true,
        ),
        (
            "CASES = [shared.CASE]\nif not shared:\n    CASES = [1]",
            "CASES",
            true,
        ),
        ("CASES = [1] if shared else [2]", "CASES", false),
        ("first, *CASES = shared.CASES", "CASES", true),
        ("CASES = [shared.CASE]", "[CASES[0]]", true),
        ("CASES = [1] + shared.CASES", "CASES", true),
        ("CASES = [1] + [2]", "CASES", false),
        ("", "shared.CASES or [1]", true),
        ("", "[1 if shared else False]", false),
        ("", "[(case := shared.CASE)]", true),
        ("", "(case for case in shared.CASES)", true),
        ("", "{abs(case) for case in (1, 2)}", false),
        ("", "[unittest.TestCase()]", false),
        (
            "class Box: ...\nbox = Box()\nbox.speed = 1\nbox.sizes = {}\nsizes = {}\nsizes['a'] = 1",
            "[box.speed, sizes]",
            false,
        ),
        ("assert shared", "[1]", false),
    ] {
        let source = format!(
            "import unittest\nimport pytest\nimport shared\n{before}\n\
             @pytest.mark.parametrize('a', {values})\ndef test_a(a): ...\n"
        );
        let module = read(&source);
        let found = module.eval_mark_expr(&slow, true) != ThreeValued::False;
        assert_eq!(found, expected, "{source}");
    }
}

#[test]
fn a_mark_is_known_by_how_the_module_gets_it() {
    use ThreeValued::{False, True, Unknown};
    let slow = PytestFilterExpr::parse("slow").unwrap();
    for (source, expected) in [
        ("pytestmark = pytest.mark.slow('it waits')", True),
        (
            "pytestmark = list()\npytestmark += [pytest.mark.slow]",
            True,
        ),
        (
            "pytestmark = [pytest.mark.slow]\npytestmark += pytestmark\npytestmark += pytestmark\npytestmark += pytestmark\npytestmark += pytestmark\npytestmark += pytestmark\npytestmark += pytestmark\npytestmark += pytestmark\n",
            Unknown,
        ),
        (
            "from pytest import mark\ndef test_b(): ...\ngetattr(mark, 'slow')(test_b)",
            Unknown,
        ),
        ("from pytest import mark\nmark = mark.db", False),
    ] {
        let source = format!("import pytest\n{source}\ndef test_a(): ...\n");
        let found = read(&source).eval_mark_expr(&slow, true);
        assert_eq!(found, expected, "{source}");
    }
}

#[test]
fn a_test_under_a_condition_or_from_elsewhere_is_listed_or_told() {
    for (source, expected, may_hold_others) in [
        (
            "def test_a(): ...\nif not pytest:\n    test_a = None\n",
            &["test_a"][..],
            false,
        ),
        (
            "test_a = None\nif pytest:\n    def test_a(): ...\n",
            &["test_a"][..],
            false,
        ),
        (
            "Base = unittest.TestCase\nif not pytest:\n    Base = object\nclass Checks(Base):\n    def test_a(self): ...\n",
            &["Checks::test_a"][..],
            false,
        ),
        (
            "from unittest import *\nclass Checks(TestCase):\n    def test_a(self): ...\n",
            &["Checks::test_a"][..],
            true,
        ),
        (
            "class Checks(unittest.TestCase):\n    test_a = shared.check\n",
            &[][..],
            true,
        ),
        (
            "class TestA:\n    __test__ = True\n    if pytest:\n        __test__ = False\n    def test_a(self): ...\n",
            &["TestA::test_a"][..],
            true,
        ),
    ] {
        let source = format!("import unittest\nimport pytest\nimport shared\n{source}");
        let module = read(&source);
        assert_eq!(paths(&module), expected, "{source}");
        assert_eq!(is_open(&module), may_hold_others, "{source}");
    }
}

#[test]
fn a_parametrize_without_values_gives_a_mark() {
    let skip = PytestFilterExpr::parse("skip or xfail").unwrap();
    for (values, expected) in [
        ("[1]", ThreeValued::False),
        ("[1, *range(2)]", ThreeValued::False),
        ("[]", ThreeValued::Unknown),
        ("[*range(0)]", ThreeValued::Unknown),
        ("range(0)", ThreeValued::Unknown),
    ] {
        let source =
            format!("import pytest\n@pytest.mark.parametrize('a', {values})\ndef test_a(a): ...\n");
        let module = read(&source);
        assert_eq!(module.eval_mark_expr(&skip, true), expected, "{values}");
    }
}

#[test]
fn marks_under_a_condition_are_not_those_of_every_test() {
    for (pytestmark, expected) in [
        ("pytestmark = m.a\n", &["a"][..]),
        ("if C:\n    pytestmark = m.a\n", &[]),
        (
            "pytestmark = [m.a, m.b]\nif C:\n    pytestmark = m.a\n",
            &["a"],
        ),
        ("pytestmark = m.a if C else m.b\n", &[]),
        ("pytestmark = m.a\npytestmark = m.b\n", &["b"]),
        ("pytestmark = m.a\nif C:\n    pytestmark = []\n", &[]),
    ] {
        let source =
            format!("from pytest import mark as m\nC = 1\n{pytestmark}def test_a(): ...\n");
        assert_eq!(read(&source).module_marks, expected, "{pytestmark}");
    }
}

#[test]
fn a_keyword_expression_is_decided_by_names() {
    use ThreeValued::{False, True, Unknown};
    let plain = "
import pytest
# database
from .auth import helper
@pytest.mark.unit
def test_login(tmp_path):
    database = helper()
test_login.speed = 'high'
class TestBilling:
    def test_pay(self): ...
";
    let any = "nothing";
    for (source, expr, expected) in [
        (plain, "database or helper", False),
        (plain, "LOGIN", Unknown),
        (plain, "billing", Unknown),
        (plain, "unit", Unknown),
        (plain, "speed", Unknown),
        (plain, "accounts", True),
        (plain, "not Accounts", False),
        (plain, "not tests", False),
        (plain, "tests/test_acc", Unknown),
        (plain, "login and database", False),
        (
            "import pytest\npytestmark = pytest.mark.db\ndef test_a(): ...\n",
            "db",
            True,
        ),
        // One case has an id too.
        (
            "import pytest\n@pytest.mark.parametrize('a', [1])\ndef test_a(a): ...\n",
            any,
            Unknown,
        ),
        ("def test_a(db): ...\n", any, Unknown),
        (
            "import pytest\n@pytest.fixture\ndef db(tmp_path): ...\ndef test_a(db): ...\n",
            any,
            False,
        ),
        (
            "import pytest\n@pytest.fixture\ndef db(): ...\ndef test_a(db): ...\ndef test_b(db): ...\n",
            any,
            False,
        ),
        (
            "import pytest\n@pytest.fixture(params=[1])\ndef db(): ...\ndef test_a(db): ...\n",
            any,
            Unknown,
        ),
        (
            "import pytest\n@pytest.fixture\ndef db(other): ...\ndef test_a(db): ...\n",
            any,
            Unknown,
        ),
        (
            "import pytest\n@pytest.fixture(autouse=True)\ndef db(other): ...\ndef test_a(): ...\n",
            any,
            Unknown,
        ),
        (
            "import pytest\nNAME = 'x'\n@pytest.mark.usefixtures(NAME)\ndef test_a(): ...\n",
            any,
            Unknown,
        ),
        // `db` is one of another module, or may be.
        (
            "import pytest\nclass TestA:\n    @pytest.fixture\n    def db(self): ...\ndef test_a(db): ...\n",
            any,
            Unknown,
        ),
        (
            "import pytest\n@pytest.fixture\ndef db(db): ...\ndef test_a(db): ...\n",
            any,
            Unknown,
        ),
        (
            "from unittest.mock import patch\n@patch('a.b')\nclass Base:\n    def test_a(self, mocked): ...\nclass TestA(Base):\n    def test_b(self, db): ...\n",
            any,
            Unknown,
        ),
        (
            "import pytest\nclass TestA:\n    @pytest.fixture(autouse=True)\n    def db(self, tmp_path): ...\n    def test_a(self): ...\n",
            any,
            False,
        ),
        (
            "import pytest\nif pytest:\n    @pytest.mark.parametrize('a', [1])\n    def test_a(a): ...\nelse:\n    def test_a(): ...\n",
            any,
            Unknown,
        ),
        (
            "from unittest import skip\n@skip('x')\ndef test_a(): ...\n",
            "unittest",
            Unknown,
        ),
        (
            "from .shared import Base\nclass TestA(Base):\n    def test_a(self): ...\n",
            any,
            Unknown,
        ),
    ] {
        let expr = PytestFilterExpr::parse(expr).unwrap();
        let found = read(source).eval_keyword_expr("tests/test_accounts.py", &expr);
        assert_eq!(found, expected, "{source} {expr:?}");
    }
}

#[test]
fn expressions_follow_the_grammar_of_pytest() {
    let parse = PytestFilterExpr::parse;
    for refused in [
        "",
        "  ",
        "(a and b",
        ")",
        "a )",
        "a b",
        "a and",
        "or a",
        "not",
        "()",
        "device(serial=1)",
        "a (b)",
        "'a'",
        "a, b",
        "a == b",
    ] {
        assert_eq!(parse(refused), None, "{refused}");
    }
    let atom = |name: &str| Box::new(PytestFilterExpr::Atom(name.to_owned()));
    let first = PytestFilterExpr::And(Box::new(PytestFilterExpr::Not(atom("a"))), atom("b"));
    let expected = PytestFilterExpr::Or(Box::new(first), atom("AND"));
    assert_eq!(parse("not a and b or AND"), Some(expected));
    assert_eq!(parse("test_a[x-1.5]"), Some(*atom("test_a[x-1.5]")));
    assert!(parse(&format!("a{}", " or a".repeat(500))).is_some());
    assert_eq!(parse(&format!("a{}", " or a".repeat(501))), None);
}

#[test]
fn assertions_are_found_by_what_they_are_called() {
    for (body, expected) in [
        ("assert True", true),
        ("self.assertEqual(1, 1)", true),
        ("self.failUnless(1)", true),
        ("with pytest.raises(ValueError): ...", true),
        ("warns(UserWarning)", true),
        ("check(1)", false),
        ("print('assert')", false),
    ] {
        let source = format!("def test_a(self):\n    {body}\n");
        assert_eq!(read(&source).has_assertion, expected, "{body}");
    }
}

#[test]
fn a_long_chain_of_classes_is_cut_off_and_open() {
    let mut source = "class TestC0:\n    def test_0(self): ...\n".to_owned();
    for i in 1..1_000 {
        source += &format!(
            "class TestC{i}(TestC{}):\n    def test_{i}(self): ...\n",
            i - 1
        );
    }
    let module = read(&source);
    assert!(module.may_hold_unlisted_tests);
    assert!((1_000..=200_000).contains(&module.tests.len()));
}

/// pytest lists all of them.
#[test]
fn long_names_of_fixtures_are_not_copied_without_end() {
    let mut source = format!(
        "import pytest\npytestmark = pytest.mark.usefixtures('{}')\n",
        "x".repeat(100_000)
    );
    for i in 0..100 {
        source += &format!("def test_{i}(): ...\n");
    }
    let module = read(&source);
    assert!(module.may_hold_unlisted_tests);
    assert!((1..100).contains(&module.tests.len()));
}
