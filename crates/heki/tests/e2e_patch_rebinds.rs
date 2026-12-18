//! Patch calls (`[[patches]]`) bind the name they replace again, as an assignment of the same
//! target does, end to end through the real binary. A test's patch or assignment
//! (`monkeypatch.setattr`, `mock.patch` in a `with`, as a decorator or started, `mocker.patch`,
//! `api.run = f`) runs only under the test runner: a call through the name in test code may run
//! the double, so it has no single target, while production code keeps its reports. A patch or
//! an assignment in production code binds the name again for every caller. A patch of another
//! name, of an attribute of a local object, or of a name outside the project changes nothing.

mod common;

use common::Project;
use serde_json::Value;

/// `(file, line, code, certainty)` of every diagnostic, the file by its last two path parts,
/// sorted.
fn found(p: &Project) -> Vec<(String, u64, String, String)> {
    found_with(p, &[])
}

/// [`found`] of a check run with the arguments `extra` too.
fn found_with(p: &Project, extra: &[&str]) -> Vec<(String, u64, String, String)> {
    let (code, stdout, stderr) = p.check(&[&["--output-format", "json"], extra].concat());
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .map(|d| {
            let path = d["path"].as_str().unwrap().replace('\\', "/");
            let parts: Vec<&str> = path.rsplit('/').take(2).collect();
            (
                format!("{}/{}", parts[1], parts[0]),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// `fetch` and `Fetcher.get` wait on the event loop of `handler` (line 14), `build` (line 18)
/// and `stay` (line 22); `service.relay` (line 5) calls `fetch` through its own import.
const ADAPTER: &str = r#"import time


def fetch():
    time.sleep(1)


class Fetcher:
    def get(self):
        time.sleep(1)


async def handler():
    fetch()


async def build():
    Fetcher().get()


async def stay():
    time.sleep(1)
"#;

const SERVICE: &str = r#"from pkg.adapter import fetch


async def relay():
    fetch()
"#;

/// Test code calling through both names: `fetch` (line 5) and `Fetcher` (line 9).
const CALLS: &str = r#"from pkg import adapter


async def test_fetch():
    adapter.fetch()


async def test_build():
    adapter.Fetcher().get()
"#;

const HEAD: &str = r#"from unittest import mock
from unittest.mock import patch

import pytest

from pkg import adapter


def fake():
    pass


class Holder:
    fetch = None


"#;

/// A project whose tests report `EFF101` too; `test` goes into a test module, `production`
/// into `pkg/patching.py`.
fn project_with(name: &str, conftest: &str, test: &str, production: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\", \"pytest-mock\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/adapter.py", ADAPTER)
    .write("pkg/service.py", SERVICE)
    .write("pkg/patching.py", &format!("{HEAD}{production}"))
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", &format!("{HEAD}{conftest}"))
    .write("tests/test_adapter.py", &format!("{HEAD}{test}"))
    .write("tests/test_calls.py", CALLS);
    p
}

fn project(name: &str, conftest: &str, test: &str) -> Project {
    project_with(name, conftest, test, "")
}

fn eff101(lines: &[(&str, u64, &str)]) -> Vec<(String, u64, String, String)> {
    let mut out: Vec<_> = (lines.iter())
        .map(|(file, l, certainty)| {
            let file = (*file).to_owned();
            (file, *l, "EFF101".to_owned(), (*certainty).to_owned())
        })
        .collect();
    out.sort();
    out
}

const SERVICE_RELAY: (&str, u64, &str) = ("pkg/service.py", 5, "exact");
const HANDLER: (&str, u64, &str) = ("pkg/adapter.py", 14, "exact");
const BUILD: (&str, u64, &str) = ("pkg/adapter.py", 18, "exact");
const STAY: (&str, u64, &str) = ("pkg/adapter.py", 22, "exact");
const TEST_FETCH: (&str, u64, &str) = ("tests/test_calls.py", 5, "exact");
const TEST_BUILD: (&str, u64, &str) = ("tests/test_calls.py", 9, "exact");

/// The reports with no patch: `relay` in `pkg/service.py`, `handler`, `build` and `stay` in
/// `pkg/adapter.py`, and the two calls of `tests/test_calls.py`.
const ALL: &[(&str, u64, &str)] = &[SERVICE_RELAY, HANDLER, BUILD, STAY, TEST_FETCH, TEST_BUILD];

#[test]
fn a_test_patch_binds_the_name_again_for_test_code_alone() {
    let fetch_assigned = found(&project(
        "assigned_fetch",
        "",
        "def test_it():\n    adapter.fetch = fake\n",
    ));
    // Production code keeps every report; the test calling `adapter.fetch` may run the double.
    let test_fetch_open = [
        SERVICE_RELAY,
        HANDLER,
        BUILD,
        STAY,
        ("tests/test_calls.py", 5, "heuristic"),
        TEST_BUILD,
    ];
    assert_eq!(fetch_assigned, eff101(&test_fetch_open));
    let class_assigned = found(&project(
        "assigned_class",
        "",
        "def test_it():\n    adapter.Fetcher = Holder\n",
    ));
    // `adapter.Fetcher()` in test code may build the double, whose class heki cannot name.
    let test_build_open = [SERVICE_RELAY, HANDLER, BUILD, STAY, TEST_FETCH];
    assert_eq!(class_assigned, eff101(&test_build_open));
    let fetch_patched: &[(&str, &str, &str)] = &[
        (
            "monkeypatch_object",
            "",
            "def test_it(monkeypatch):\n    monkeypatch.setattr(adapter, \"fetch\", fake)\n",
        ),
        (
            "monkeypatch_keywords",
            "",
            "def test_it(monkeypatch):\n    monkeypatch.setattr(target=adapter, name=\"fetch\", value=fake)\n",
        ),
        (
            "monkeypatch_dotted",
            "",
            "def test_it(monkeypatch):\n    monkeypatch.setattr(\"pkg.adapter.fetch\", fake)\n",
        ),
        (
            "monkeypatch_delattr",
            "",
            "def test_it(monkeypatch):\n    monkeypatch.delattr(adapter, \"fetch\")\n",
        ),
        (
            "mock_with",
            "",
            "def test_it():\n    with mock.patch(\"pkg.adapter.fetch\", fake):\n        pass\n",
        ),
        (
            "mock_decorator",
            "",
            "@mock.patch(\"pkg.adapter.fetch\")\ndef test_it(fetched):\n    pass\n",
        ),
        (
            "mock_object_decorator",
            "",
            "@patch.object(adapter, \"fetch\")\ndef test_it(fetched):\n    pass\n",
        ),
        (
            "mock_started",
            "",
            "def test_it():\n    patcher = patch.object(adapter, \"fetch\", fake)\n    patcher.start()\n    patcher.stop()\n",
        ),
        (
            "mock_multiple",
            "",
            "def test_it():\n    with mock.patch.multiple(adapter, fetch=fake):\n        pass\n",
        ),
        (
            "mocker",
            "",
            "def test_it(mocker):\n    mocker.patch(\"pkg.adapter.fetch\")\n",
        ),
        (
            "mocker_object",
            "",
            "def test_it(mocker):\n    mocker.patch.object(adapter, \"fetch\", fake)\n",
        ),
        (
            "helper",
            "",
            "def swap(mp):\n    mp.setattr(adapter, \"fetch\", fake)\n\n\ndef test_it(monkeypatch):\n    swap(monkeypatch)\n",
        ),
        (
            "context",
            "",
            "def test_it():\n    with pytest.MonkeyPatch.context() as mp:\n        mp.setattr(adapter, \"fetch\", fake)\n",
        ),
        (
            "held_patcher",
            "",
            "class TestIt:\n    def setup_method(self):\n        self.patcher = mock.patch(\"pkg.adapter.fetch\")\n        self.patcher.start()\n\n    def test_it(self):\n        pass\n",
        ),
        (
            "fixture_in_conftest",
            "@pytest.fixture(autouse=True)\ndef no_fetch(monkeypatch):\n    monkeypatch.setattr(adapter, \"fetch\", fake)\n",
            "def test_it():\n    pass\n",
        ),
    ];
    for (name, conftest, test) in fetch_patched {
        let got = found(&project(name, conftest, test));
        assert_eq!(got, fetch_assigned, "{name}");
    }
    let class_patched: &[(&str, &str)] = &[
        (
            "class_monkeypatch",
            "def test_it(monkeypatch):\n    monkeypatch.setattr(adapter, \"Fetcher\", Holder)\n",
        ),
        (
            "class_mock",
            "def test_it():\n    with mock.patch(\"pkg.adapter.Fetcher\"):\n        pass\n",
        ),
        (
            "class_mocker",
            "def test_it(mocker):\n    mocker.patch.object(adapter, \"Fetcher\")\n",
        ),
    ];
    for (name, test) in class_patched {
        let got = found(&project(name, "", test));
        assert_eq!(got, class_assigned, "{name}");
    }
}

#[test]
fn a_production_patch_binds_the_name_again_for_every_caller() {
    let assigned = found(&project_with(
        "production_assigned",
        "",
        "",
        "def swap():\n    adapter.fetch = fake\n",
    ));
    // Both production callers of `fetch` may run the double: `relay` reads the object `fetch`
    // held when its module ran, which an earlier assignment replaced too.
    let fetch_open = [
        ("pkg/service.py", 5, "heuristic"),
        ("pkg/adapter.py", 14, "heuristic"),
        BUILD,
        STAY,
        ("tests/test_calls.py", 5, "heuristic"),
        TEST_BUILD,
    ];
    assert_eq!(assigned, eff101(&fetch_open));
    // A pytest plugin the package ships is production code: its patch is an assignment there.
    let patched = found(&project_with(
        "production_patched",
        "",
        "",
        "@pytest.fixture\ndef no_fetch(monkeypatch):\n    monkeypatch.setattr(adapter, \"fetch\", fake)\n",
    ));
    assert_eq!(patched, assigned);
}

#[test]
fn a_patch_of_another_object_keeps_the_single_target() {
    let kept: &[(&str, &str)] = &[
        ("no_patch", "def test_it():\n    adapter.fetch()\n"),
        (
            "another_name",
            "def test_it(monkeypatch):\n    monkeypatch.setattr(adapter, \"other\", fake)\n",
        ),
        (
            "another_dotted_name",
            "def test_it():\n    with mock.patch(\"pkg.adapter.other\", fake):\n        pass\n",
        ),
        (
            "local_object",
            "def test_it(monkeypatch):\n    holder = Holder()\n    monkeypatch.setattr(holder, \"fetch\", fake)\n",
        ),
        (
            "local_class",
            "def test_it(mocker):\n    mocker.patch.object(Holder, \"fetch\", fake)\n",
        ),
        (
            "http_client",
            "def test_it(client):\n    client.patch(\"/pkg/adapter.fetch\", json={})\n",
        ),
        (
            "outside_the_project",
            "def test_it():\n    with mock.patch(\"time.monotonic\"):\n        pass\n",
        ),
        (
            "an_item",
            "def test_it(monkeypatch):\n    monkeypatch.setenv(\"APP_MODE\", \"1\")\n",
        ),
    ];
    for (name, test) in kept {
        let got = found(&project(name, "", test));
        assert_eq!(got, eff101(ALL), "{name}");
    }
}

/// Helpers of the test module `tests/test_adapter.py` itself, after `HEAD`: `wait` waits on
/// the event loop of `test_wait` (line 30), `Waiter.get` on that of `test_get` (line 34).
const OWN: &str = r#"import time


def wait():
    time.sleep(1)


class Waiter:
    def get(self):
        time.sleep(1)


async def test_wait():
    wait()


async def test_get():
    Waiter().get()


"#;

const OWN_WAIT: (&str, u64, &str) = ("tests/test_adapter.py", 30, "exact");
const OWN_GET: (&str, u64, &str) = ("tests/test_adapter.py", 34, "exact");

/// A module's patch of its own function or class attribute, named by a string target or by a
/// decorator's argument, binds the name again for the module's calls as its own store does; a
/// patch of another of its names keeps them.
#[test]
fn a_patch_of_the_modules_own_name_binds_it_again() {
    let own = |name: &str, binding: &str| found(&project(name, "", &format!("{OWN}{binding}")));
    let none = own("own_none", "");
    let mut all = ALL.to_vec();
    all.extend([OWN_WAIT, OWN_GET]);
    assert_eq!(none, eff101(&all));
    let binds_again = |name: &str, assignment: &str, patches: &[(&str, &str)]| {
        let assigned = own(&format!("own_{name}_assigned"), assignment);
        assert_ne!(assigned, none, "{name}");
        for (case, patch) in patches {
            assert_eq!(own(case, patch), assigned, "{case}");
        }
    };
    binds_again(
        "wait",
        "def test_it():\n    global wait\n    wait = fake\n",
        &[
            (
                "own_wait_with",
                "def test_it():\n    with mock.patch(\"tests.test_adapter.wait\", fake):\n        pass\n",
            ),
            (
                "own_wait_decorator",
                "@patch(\"tests.test_adapter.wait\", fake)\ndef test_it():\n    pass\n",
            ),
            (
                "own_wait_monkeypatch",
                "def test_it(monkeypatch):\n    monkeypatch.setattr(\"tests.test_adapter.wait\", fake)\n",
            ),
        ],
    );
    binds_again(
        "get",
        "def test_it():\n    Waiter.get = fake\n",
        &[
            (
                "own_get_decorator",
                "@patch.object(Waiter, \"get\", fake)\ndef test_it():\n    pass\n",
            ),
            (
                "own_get_with",
                "def test_it():\n    with mock.patch(\"tests.test_adapter.Waiter.get\", fake):\n        pass\n",
            ),
            (
                "own_get_object_with",
                "def test_it():\n    with mock.patch.object(Waiter, \"get\", fake):\n        pass\n",
            ),
        ],
    );
    let kept = [
        (
            "own_other_name",
            "def test_it():\n    with mock.patch(\"tests.test_adapter.other\", fake):\n        pass\n",
        ),
        (
            "own_other_method",
            "@patch.object(Waiter, \"put\", fake)\ndef test_it():\n    pass\n",
        ),
    ];
    for (case, patch) in kept {
        assert_eq!(own(case, patch), none, "{case}");
    }
}

/// `pkg.props.Gauge.level` is a property whose getter waits on the event loop, `Gauge.wait` a
/// method that does; a test reads the property on line 5 of `tests/test_gauge.py` and calls the
/// method on line 9.
const GAUGE: &str = "import time\n\n\nclass Gauge:\n    @property\n    def level(self):\n        time.sleep(1)\n        return 1\n\n    def wait(self):\n        time.sleep(1)\n";
const GAUGE_TEST: &str = "from pkg.props import Gauge\n\n\nasync def test_level():\n    return Gauge().level\n\n\nasync def test_wait():\n    Gauge().wait()\n";

/// A test's patch of a property or a method of a project class, as its assignment does, leaves
/// a read of the property and a call of the method in test code without a single target.
#[test]
fn a_test_patch_of_a_member_binds_it_again_for_test_code() {
    let gauge = |name: &str, test: &str| {
        let p = project(
            name,
            "",
            &format!("from pkg.props import Gauge\n\n\n{test}"),
        );
        p.write("pkg/props.py", GAUGE)
            .write("tests/test_gauge.py", GAUGE_TEST);
        found(&p)
    };
    let none = gauge("member_none", "");
    let mut all = ALL.to_vec();
    all.extend([
        ("tests/test_gauge.py", 5, "exact"),
        ("tests/test_gauge.py", 9, "exact"),
    ]);
    assert_eq!(none, eff101(&all));
    let assigned = gauge(
        "member_assigned",
        "def test_it():\n    Gauge.level = property(fake)\n    Gauge.wait = fake\n",
    );
    assert_ne!(assigned, none);
    let patched = gauge(
        "member_patched",
        "def test_it(monkeypatch):\n    monkeypatch.setattr(Gauge, \"level\", property(fake))\n    monkeypatch.setattr(Gauge, \"wait\", fake)\n",
    );
    assert_eq!(patched, assigned);
}

/// `pkg.settings.QUIET` is `0`, a sleep of no time, until some module binds it again; the
/// production coroutine reads it on line 7 of `pkg/use.py`, the test on line 7 of
/// `tests/test_use.py`.
fn constant_project(name: &str, conftest: &str, production: &str) -> Project {
    let read = "import time\n\nfrom pkg import settings\n\n\nasync def ";
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/settings.py", "QUIET = 0\n")
    .write(
        "pkg/use.py",
        &format!("{read}quiet():\n    time.sleep(settings.QUIET)\n"),
    )
    .write("pkg/patching.py", &format!("from pkg import settings\n\n\n{production}"))
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", &format!("from pkg import settings\n\n\n{conftest}"))
    .write(
        "tests/test_use.py",
        &format!("{read}test_quiet():\n    time.sleep(settings.QUIET)\n"),
    );
    p
}

#[test]
fn a_test_rebinding_changes_a_constant_for_test_code_alone() {
    assert_eq!(found(&constant_project("constant_kept", "", "")), []);
    let in_tests = eff101(&[("tests/test_use.py", 7, "exact")]);
    for (name, conftest) in [
        (
            "constant_assigned_in_tests",
            "def louder():\n    settings.QUIET = 1\n",
        ),
        (
            "constant_patched_in_tests",
            "def louder(monkeypatch):\n    monkeypatch.setattr(settings, \"QUIET\", 1)\n",
        ),
    ] {
        assert_eq!(
            found(&constant_project(name, conftest, "")),
            in_tests,
            "{name}"
        );
    }
    let everywhere = eff101(&[
        ("pkg/use.py", 7, "exact"),
        ("tests/test_use.py", 7, "exact"),
    ]);
    let production = "def louder():\n    settings.QUIET = 1\n";
    assert_eq!(
        found(&constant_project("constant_assigned", "", production)),
        everywhere
    );
}

/// `Keys.KEY` names the guarded attribute `Model.guarded` until some module binds it again;
/// `model.__dict__[...]` writes through it on the class (line 5), on a subclass (line 6), and on
/// an instance that may be of a subclass (line 7), in `pkg/use.py` and in `tests/test_use.py`.
fn class_constant_project(name: &str, conftest: &str, production: &str) -> Project {
    let model = "from typing import ClassVar\n\n\nclass Model:\n    def __init__(self) -> None:\n        self.guarded = 0\n\n\nclass Keys:\n    KEY: ClassVar[str] = \"guarded\"\n\n\nclass Child(Keys):\n    pass\n";
    let imports = "from pkg.model import Child, Keys, Model\n\n\n";
    let writes = "(model: Model, keys: Keys) -> None:\n    model.__dict__[Keys.KEY] = 1\n    model.__dict__[Child.KEY] = 1\n    model.__dict__[keys.KEY] = 1\n";
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\"]\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.guarded\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", model)
    .write("pkg/use.py", &format!("{imports}def write{writes}"))
    .write("pkg/patching.py", &format!("{imports}{production}"))
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", &format!("{imports}{conftest}"))
    .write("tests/test_use.py", &format!("{imports}def test_write{writes}"));
    p
}

/// `(file, line, code, certainty)` of each write of `lines`, `MUT201` where the key names the
/// guarded attribute and `MUT205` where heki cannot tell the key.
fn writes(file: &str, codes: [&str; 3]) -> Vec<(String, u64, String, String)> {
    (5..)
        .zip(codes)
        .map(|(line, code)| {
            (
                file.to_owned(),
                line,
                code.to_owned(),
                "heuristic".to_owned(),
            )
        })
        .collect()
}

/// A test module storing on a class or patching it binds the class's string constant again
/// for test code alone: there a key read through it is unknown (`MUT205`), never the class
/// body's value, while production code keeps the constant (`MUT201`). A store on a subclass
/// changes what the subclass and an instance that may be of it read, not the base class. A
/// production store changes the constant for every reader.
#[test]
fn a_test_rebinding_changes_a_class_constant_for_test_code_alone() {
    let guarded = ["MUT201"; 3];
    let unknown = ["MUT205"; 3];
    let expect = |production: [&str; 3], tests: [&str; 3]| {
        let mut out = writes("pkg/use.py", production);
        out.extend(writes("tests/test_use.py", tests));
        out.sort();
        out
    };
    assert_eq!(
        found(&class_constant_project("class_constant_kept", "", "")),
        expect(guarded, guarded)
    );
    for (name, conftest, tests) in [
        (
            "class_constant_assigned_in_tests",
            "def rebind():\n    Keys.KEY = \"other\"\n",
            unknown,
        ),
        (
            "class_constant_patched_in_tests",
            "def rebind(monkeypatch):\n    monkeypatch.setattr(Keys, \"KEY\", \"other\")\n",
            unknown,
        ),
        (
            "subclass_constant_assigned_in_tests",
            "def rebind():\n    Child.KEY = \"other\"\n",
            ["MUT201", "MUT205", "MUT205"],
        ),
    ] {
        assert_eq!(
            found(&class_constant_project(name, conftest, "")),
            expect(guarded, tests),
            "{name}"
        );
    }
    let production = "def rebind():\n    Keys.KEY = \"other\"\n";
    let p = class_constant_project("class_constant_assigned", "", production);
    assert_eq!(found(&p), expect(unknown, unknown));
}

/// `pkg.model.Node()` makes a new object, so a write of its `flag` outside the owners right after
/// the construction is allowed (`fresh-objects`): in production on line 6 of `pkg/build.py`, in a
/// test on line 6 of `tests/test_build.py`.
fn fresh_project(name: &str, conftest: &str, production: &str) -> Project {
    let make = "from pkg.model import Node\n\n\ndef make() -> Node:\n    n = Node()\n    n.flag = True\n    return n\n";
    let head = "from pkg.model import REGISTRY, Node\n\n\n";
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n\n[[tool.heki.write-owners]]\nname = \"flags\"\ntargets = [\"Node.flag\"]\nallowed-writers = [\"pkg.model.*\"]\nfresh-objects = \"allow\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "REGISTRY: list[object] = []\n\n\nclass Node:\n    def __init__(self) -> None:\n        self.flag = False\n",
    )
    .write("pkg/build.py", make)
    .write("pkg/patching.py", &format!("{head}{production}"))
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", &format!("{head}{conftest}"))
    .write("tests/test_build.py", &make.replace("def make", "def test_make"));
    p
}

const PUBLISHING_INIT: &str = "def _publishing(self) -> None:\n    REGISTRY.append(self)\n\n\n";
const REUSING_NEW: &str = "def _reuse(cls):\n    return REGISTRY[0]\n\n\n";

/// A test's store or patch of a class's `__init__` or `__new__` makes what calling the class
/// gives unknown for test code: the test's construction is no new object any more, and after a
/// test's `__init__` the production one still is. A production store makes it unknown for both.
#[test]
fn a_test_rebinding_of_init_or_new_leaves_test_constructions_unknown() {
    assert_eq!(found(&fresh_project("fresh_kept", "", "")), []);
    for (dunder, define, value) in [
        ("__init__", PUBLISHING_INIT, "_publishing"),
        ("__new__", REUSING_NEW, "staticmethod(_reuse)"),
    ] {
        let stored = format!("{define}Node.{dunder} = {value}\n");
        let everywhere = found(&fresh_project("fresh_production", "", &stored));
        let at: Vec<(&str, u64)> = (everywhere.iter()).map(|r| (r.0.as_str(), r.1)).collect();
        assert_eq!(
            at,
            [("pkg/build.py", 6), ("tests/test_build.py", 6)],
            "{dunder}"
        );
        let in_tests: Vec<_> = (everywhere.iter())
            .filter(|r| r.0 == "tests/test_build.py")
            .cloned()
            .collect();
        let patched = format!(
            "{define}def swap(monkeypatch):\n    monkeypatch.setattr(Node, \"{dunder}\", {value})\n"
        );
        for (name, conftest) in [
            ("fresh_stored_in_tests", stored.as_str()),
            ("fresh_patched_in_tests", &patched),
        ] {
            let found = found(&fresh_project(name, conftest, ""));
            assert!(found.contains(&in_tests[0]), "{dunder} {name}: {found:?}");
            // A store of `__new__` on a class object is also one of the special methods some
            // module binds on a class (`StoresElsewhere::on_classes`), which production code
            // reads too.
            if dunder == "__init__" {
                assert_eq!(found, in_tests, "{dunder} {name}");
            }
        }
    }
}

/// A test's store or patch of another object as a model's `objects` replaces the manager the
/// catalog row gives for test code alone: the query per item in production (line 6 of
/// `app/use.py`) stays exact, the same loop in a test (line 6 of `tests/test_use.py`) is no
/// longer known.
#[test]
fn a_test_rebinding_of_a_manager_changes_it_for_test_code_alone() {
    let per_item = "from app.models import Stream\n\n\ndef per_item(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.count()\n";
    let counted = "from app.models import Stream\n\n\nclass Counted:\n    def count(self) -> int:\n        return 0\n\n\n";
    let check = |name: &str, conftest: &str| {
        let p = Project::new(name);
        // The reports in the test file are what the test looks at: keep slowdown reports there.
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nrelax-slowdown-in-tests = false\n",
        )
        .write("app/__init__.py", "")
        .write(
            "app/models.py",
            "from django.db import models\n\n\nclass Stream(models.Model):\n    pass\n",
        )
        .write("app/use.py", per_item)
        .write("tests/__init__.py", "")
        .write("tests/conftest.py", &format!("{counted}{conftest}"))
        .write(
            "tests/test_use.py",
            &per_item.replace("def per_item", "def test_per_item"),
        );
        found_with(&p, &["--select", "EFF103"])
    };
    let production = (
        "app/use.py".to_owned(),
        6,
        "EFF103".to_owned(),
        "exact".to_owned(),
    );
    let mut both = vec![
        production.clone(),
        (
            "tests/test_use.py".to_owned(),
            6,
            "EFF103".to_owned(),
            "exact".to_owned(),
        ),
    ];
    both.sort();
    assert_eq!(check("manager_kept", ""), both);
    for (name, conftest) in [
        ("manager_stored_in_tests", "Stream.objects = Counted()\n"),
        (
            "manager_patched_in_tests",
            "def swap(monkeypatch):\n    monkeypatch.setattr(Stream, \"objects\", Counted())\n",
        ),
    ] {
        let found = check(name, conftest);
        assert!(found.contains(&production), "{name}: {found:?}");
        assert!(
            !found
                .iter()
                .any(|r| r.0 == "tests/test_use.py" && r.3 == "exact"),
            "{name}: {found:?}"
        );
    }
}

/// A project whose contract owns `target`, with `model` as `pkg/n.py`, `body` as `pkg/use.py`
/// and, with `def ` renamed `def test_`, as `tests/test_use.py`, and `conftest` as
/// `tests/conftest.py` after its import of `Rows`.
fn reads_project(name: &str, target: &str, model: &str, body: &str, conftest: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n\n[[tool.heki.write-owners]]\nname = \"owned\"\ntargets = ['{target}']\nallowed-writers = []\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/n.py", model)
    .write("pkg/use.py", body)
    .write("tests/__init__.py", "")
    .write(
        "tests/conftest.py",
        &format!("from pkg.n import Rows\n\n\n{conftest}"),
    )
    .write("tests/test_use.py", &body.replace("def ", "def test_"));
    p
}

/// The `(line, certainty)` of what `found` reports in `file` of `p`.
fn lines_in(p: &Project, file: &str) -> Vec<(u64, String)> {
    (found(p).into_iter())
        .filter(|r| r.0 == file)
        .map(|r| (r.1, r.3))
        .collect()
}

/// A test's store or patch of how a library sequence base is iterated (`__iter__`) changes what
/// the loop over a `Rows` steps over for test code: the same loop in a test steps over
/// something else, so it writes no item of the declared class. Production code keeps its report
/// under the patch and under the store, which a test module makes for test code alone.
#[test]
fn a_test_rebinding_of_iteration_changes_the_items_for_test_code_alone() {
    let model = "class Rows(list[list[int]]):\n    pass\n";
    let body = "from pkg.n import Rows\n\n\ndef bump(rows: Rows) -> None:\n    for row in rows:\n        row.append(1)\n";
    let iterate = "def _iterate(self):\n    return iter([])\n\n\n";
    let target = "pkg.n.Rows[*]";
    let kept = reads_project("iter_kept", target, model, body, "");
    let production = lines_in(&kept, "pkg/use.py");
    assert!(!production.is_empty());
    assert!(!lines_in(&kept, "tests/test_use.py").is_empty());
    for (name, conftest) in [
        (
            "iter_stored_in_tests",
            format!("{iterate}Rows.__iter__ = _iterate\n"),
        ),
        (
            "iter_patched_in_tests",
            format!(
                "{iterate}def swap(monkeypatch):\n    monkeypatch.setattr(Rows, \"__iter__\", _iterate)\n"
            ),
        ),
    ] {
        let p = reads_project(name, target, model, body, &conftest);
        assert_eq!(lines_in(&p, "pkg/use.py"), production, "{name}");
        let in_tests = lines_in(&p, "tests/test_use.py");
        assert!(in_tests.is_empty(), "{name}: {in_tests:?}");
    }
}

/// A test's store or patch of `__class__` on a model makes `obj.__class__.model_fields` no
/// longer the model's own fields for test code alone: a stale entry stays reported when
/// production code reads the fields (and when a test does without the rebinding), and a test
/// reading them after the rebinding may name any attribute.
#[test]
fn a_test_rebinding_of_class_changes_what_class_reads_give_for_test_code_alone() {
    let model = "from pydantic import BaseModel\n\n\nclass Own(BaseModel):\n    kind: str = \"str\"\n\n\nclass Other(BaseModel):\n    other: str = \"str\"\n";
    let copy = "from pkg.n import Own\n\n\ndef copy(new: Own, old: Own) -> None:\n    for name in old.__class__.model_fields:\n        setattr(new, name, None)\n";
    let entry = "`targets` entry `pkg.n.Own.gone` of write-owners `owned` ";
    let stale_in = |name: &str, conftest: &str, test_code: bool| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"owned\"\ntargets = [\"pkg.n.Own.gone\"]\nallowed-writers = [\"pkg.*\", \"tests.*\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/n.py", model)
        .write("tests/__init__.py", "")
        .write(
            "tests/conftest.py",
            &format!("from pkg.n import Other, Own\n\n\n{conftest}"),
        );
        match test_code {
            true => p.write("tests/test_copy.py", &copy.replace("def ", "def test_")),
            false => p.write("pkg/copies.py", copy),
        };
        // The stale entry, an error, fails the run.
        let (code, stdout, stderr) = p.heki(&["check"]);
        let stale = stderr.lines().any(|l| l.contains(entry));
        assert_eq!(code, i32::from(stale), "{stdout}{stderr}");
        stale
    };
    let store = "Own.__class__ = Other\n";
    let patch = "def swap(monkeypatch):\n    monkeypatch.setattr(Own, \"__class__\", Other)\n";
    assert!(stale_in("class_kept_production", "", false));
    assert!(stale_in("class_kept_test", "", true));
    for (name, conftest) in [("class_stored", store), ("class_patched", patch)] {
        assert!(
            stale_in(&format!("{name}_production"), conftest, false),
            "{name}"
        );
        assert!(!stale_in(&format!("{name}_test"), conftest, true), "{name}");
    }
}

#[test]
fn a_test_store_under_an_unreadable_name_opens_every_global_for_test_code_alone() {
    let stores: &[(&str, &str)] = &[
        (
            "computed_name",
            "def test_it(name):\n    setattr(adapter, name, fake)\n",
        ),
        (
            "helper_name",
            "def swap(name):\n    setattr(adapter, name, fake)\n\n\ndef test_it():\n    swap(\"fetch\")\n",
        ),
    ];
    // Production code keeps every report: the store runs only under the test runner. The test
    // call that builds `Fetcher` may build another class, so it reports nothing.
    let opened = [
        SERVICE_RELAY,
        HANDLER,
        BUILD,
        STAY,
        ("tests/test_calls.py", 5, "heuristic"),
    ];
    for (name, test) in stores {
        assert_eq!(found(&project(name, "", test)), eff101(&opened), "{name}");
    }
}

/// One read of each kind past a call of the name: a module alias (`run`), a class body alias
/// read as a value (`Holder.run`), a `Final` constant (`QUIET`, a sleep of zero seconds), a
/// table (`HANDLERS`), the special methods of iteration and item access (`Rows`), and what a
/// method returns (`Pool.first`), and what a function returns by its `return` alone (`make`, a
/// `Client` the module global names). `handler` reads each in production code (lines 45-54), and
/// `test_call` in `tests/test_api.py` reads each through the module (lines 15-24). `other`,
/// `Holder.other`, `LOUD`, `OTHERS`, `Rows.__len__` and `Pool.second` are names no read reads.
const READS: &str = r#"import time
from collections.abc import Iterator
from typing import Final


def blocking():
    time.sleep(1)


class Conn:
    def fetch(self):
        time.sleep(1)


class Holder:
    run = staticmethod(blocking)
    other = staticmethod(blocking)


class Rows:
    def __iter__(self) -> Iterator[Conn]:
        return iter([Conn()])

    def __getitem__(self, i: int) -> Conn:
        return Conn()


class Pool:
    def first(self) -> Conn:
        return Conn()

    def second(self) -> Conn:
        return Conn()


run = blocking
other = blocking
QUIET: Final = 0
LOUD: Final = 0
HANDLERS = {"run": blocking}
OTHERS = {"run": blocking}


async def handler():
    run()
    f = Holder.run
    f()
    time.sleep(QUIET)
    HANDLERS["run"]()
    for c in Rows():
        c.fetch()
    Rows()[0].fetch()
    Pool().first().fetch()
    make().run()


class Client:
    def run(self):
        time.sleep(1)


def make():
    return Client()
"#;

/// `tests/test_api.py`: `test_patch` runs `{patch}`, then `test_call` reads every name.
const READ_IN_TESTS: &str = r#"import time

from pkg import api


def fake(*args):
    pass


def test_patch(monkeypatch, mocker):
    {patch}


async def test_call():
    api.run()
    f = api.Holder.run
    f()
    time.sleep(api.QUIET)
    api.HANDLERS["run"]()
    for c in api.Rows():
        c.fetch()
    api.Rows()[0].fetch()
    api.Pool().first().fetch()
    api.make().run()
"#;

/// The reports of `handler` (line 45 on) and of `test_call` (line 15 on) with the reads of the
/// lines `gone` (either file) unreported and the sleep of `test_call` (line 18) reported once a
/// test may have changed `QUIET`.
fn reads_found(gone: &[u64], test_sleep: bool) -> Vec<(String, u64, String, String)> {
    let production = [45, 47, 49, 51, 52, 53, 54].map(|l| ("pkg/api.py", l));
    let tests = [15, 17, 19, 21, 22, 23, 24].map(|l| ("tests/test_api.py", l));
    let sleep = test_sleep.then_some(("tests/test_api.py", 18));
    let lines: Vec<_> = (production.into_iter().chain(tests).chain(sleep))
        .filter(|(file, l)| !(gone.contains(l) && (*l < 40) == file.starts_with("tests/")))
        .map(|(file, l)| (file, l, "exact"))
        .collect();
    eff101(&lines)
}

fn rebound_reads_project(name: &str, patch: &str, more: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\", \"pytest-mock\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", READS)
    .write("tests/__init__.py", "")
    .write("tests/test_api.py", &READ_IN_TESTS.replace("{patch}", patch));
    for (file, text) in more {
        p.write(file, text);
    }
    p
}

/// A test's store or patch reaches the reads of test code past a call of the name: what a
/// module alias or a class body alias holds, a `Final` constant, the items of a table, what a
/// special method or a method gives, what a function returns by the global it returns. Production
/// code keeps every report, and a patch of a name no read reads changes nothing.
#[test]
fn a_test_rebinding_reaches_every_read_of_test_code_alone() {
    assert_eq!(
        found(&rebound_reads_project("reads_kept", "pass", &[])),
        reads_found(&[], false)
    );
    let cases: &[(&str, &str, &[u64], bool)] = &[
        ("alias_store", "api.run = fake", &[15], false),
        (
            "alias_patch",
            "monkeypatch.setattr(api, \"run\", fake)",
            &[15],
            false,
        ),
        ("alias_other", "api.other = fake", &[], false),
        (
            "class_alias_patch",
            "monkeypatch.setattr(api.Holder, \"run\", fake)",
            &[17],
            false,
        ),
        ("class_alias_store", "api.Holder.run = fake", &[17], false),
        (
            "class_alias_other",
            "monkeypatch.setattr(api.Holder, \"other\", fake)",
            &[],
            false,
        ),
        (
            "final_patch",
            "monkeypatch.setattr(api, \"QUIET\", 1)",
            &[],
            true,
        ),
        ("final_store", "api.QUIET = 1", &[], true),
        (
            "final_other",
            "monkeypatch.setattr(api, \"LOUD\", 1)",
            &[],
            false,
        ),
        ("table_item", "api.HANDLERS[\"run\"] = fake", &[19], false),
        (
            "table_store",
            "api.HANDLERS = {\"run\": fake}",
            &[19],
            false,
        ),
        ("table_other", "api.OTHERS[\"run\"] = fake", &[], false),
        (
            "iter_patch",
            "monkeypatch.setattr(api.Rows, \"__iter__\", fake)",
            &[21],
            false,
        ),
        ("iter_store", "api.Rows.__iter__ = fake", &[21], false),
        (
            "getitem_patch",
            "mocker.patch.object(api.Rows, \"__getitem__\", fake)",
            &[22],
            false,
        ),
        (
            "special_other",
            "monkeypatch.setattr(api.Rows, \"__len__\", fake)",
            &[],
            false,
        ),
        (
            "method_patch",
            "monkeypatch.setattr(api.Pool, \"first\", fake)",
            &[23],
            false,
        ),
        (
            "method_other",
            "monkeypatch.setattr(api.Pool, \"second\", fake)",
            &[],
            false,
        ),
        (
            "returned_patch",
            "monkeypatch.setattr(api, \"Client\", fake)",
            &[24],
            false,
        ),
        ("returned_store", "api.Client = fake", &[24], false),
    ];
    for (name, patch, gone, test_sleep) in cases {
        let p = rebound_reads_project(&format!("reads_{name}"), patch, &[]);
        let expected = match *name {
            "table_item" => reads_found_table_changed(),
            _ => reads_found(gone, *test_sleep),
        };
        assert_eq!(found(&p), expected, "{name}");
    }
}

/// [`reads_found`] where a test changes the table in place (`api.HANDLERS["run"] = fake`): test
/// code reads its item as one of the handler and the fake, as production code reads such a
/// change, so the call at line 19 may wait.
fn reads_found_table_changed() -> Vec<(String, u64, String, String)> {
    let mut out = reads_found(&[19], false);
    out.extend(eff101(&[("tests/test_api.py", 19, "heuristic")]));
    out.sort();
    out
}

/// A store through what a call returns (`get_api().run = fake`) binds the global again as a
/// store by name does: for test code alone when a test makes it, for every caller when
/// production code makes it. A change in place of another global through such a call
/// (`get_api().HANDLERS["run"] = fake`) reaches only the reads of that global.
#[test]
fn a_store_through_what_a_call_returns_binds_the_global_again() {
    let getter = "from pkg import api\n\n\ndef fake(*args):\n    pass\n\n\ndef get_api():\n    return api\n\n\n";
    let cases: &[(&str, &str, &str, &[u64])] = &[
        (
            "call_store_test",
            "tests/test_store.py",
            "def test_store():\n    get_api().run = fake\n",
            &[15],
        ),
        (
            "call_store_table",
            "tests/test_store.py",
            "def test_store():\n    get_api().HANDLERS[\"run\"] = fake\n",
            &[19],
        ),
        (
            "call_store_production",
            "pkg/patching.py",
            "def install():\n    get_api().run = fake\n",
            &[15, 45],
        ),
    ];
    for (name, file, store, gone) in cases {
        let text = format!("{getter}{store}");
        let p = rebound_reads_project(name, "pass", &[(file, &text)]);
        let expected = match *name {
            "call_store_table" => reads_found_table_changed(),
            _ => reads_found(gone, false),
        };
        assert_eq!(found(&p), expected, "{name}");
    }
}

/// A store binding a method's name on an instance (`api.service.fetch = fake`) makes calls of
/// the method on the class's instances open: in the class's module or another production module
/// for every caller, in a test for test code alone. A store through a global of another module
/// is filed by the class of what the global holds, through the module, the name an import binds,
/// or `setattr`. A store on the class object keeps opening the calls. A deletion, a store of
/// another name, and a special method, which Python looks up on the class (`Slow()` runs
/// `Slow.__init__`), leave the calls exact. A call through the class object
/// (`api.Service.fetch(api.service)`) never reads the instance's own attributes: only a store on
/// the class object opens it.
#[test]
fn a_store_on_an_instance_binds_the_method_again() {
    let api = "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Slow:\n    def __init__(self):\n        time.sleep(1)\n\n\nservice = Service()\nslow = Slow()\n\n\nasync def handler():\n    service.fetch()\n\n\nasync def build():\n    Slow()\n";
    let views = "from pkg import api\n\n\nasync def view():\n    api.service.fetch()\n";
    let direct =
        "from pkg import api\n\n\nasync def direct():\n    api.Service.fetch(api.service)\n";
    let test = "from pkg import api\n\n\nasync def test_call():\n    api.Service().fetch()\n";
    let store = |body: &str| format!("from pkg import api\n\n\ndef install():\n    {body}\n");
    let calls_through = |handler: &'static str, in_tests: &'static str, direct: &'static str| {
        eff101(&[
            ("pkg/api.py", 19, handler),
            ("pkg/api.py", 23, "exact"),
            ("pkg/direct.py", 5, direct),
            ("pkg/views.py", 5, handler),
            ("tests/test_api.py", 5, in_tests),
        ])
    };
    let calls =
        |handler: &'static str, in_tests: &'static str| calls_through(handler, in_tests, "exact");
    let same_module = format!("{api}\n\ndef install():\n    service.fetch = lambda: None\n");
    let same_body = format!("{api}\n\nservice.fetch = lambda: None\n");
    let by_name =
        "from pkg.api import service\n\n\ndef install():\n    service.fetch = lambda: None\n";
    let cases = [
        (
            "instance_kept",
            "pkg/patching.py",
            store("pass"),
            calls("exact", "exact"),
        ),
        (
            "instance_store_production",
            "pkg/patching.py",
            store("api.service.fetch = lambda: None"),
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_store_by_name",
            "pkg/patching.py",
            by_name.to_owned(),
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_setattr",
            "pkg/patching.py",
            store("setattr(api.service, \"fetch\", lambda: None)"),
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_store_local",
            "pkg/patching.py",
            store("s = api.Service()\n    s.fetch = lambda: None"),
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_store_own_module",
            "pkg/api.py",
            same_module,
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_store_own_body",
            "pkg/api.py",
            same_body,
            calls("heuristic", "heuristic"),
        ),
        (
            "instance_store_test",
            "tests/test_store.py",
            store("api.service.fetch = lambda: None").replace("install", "test_store"),
            calls("exact", "heuristic"),
        ),
        (
            "instance_store_test_by_name",
            "tests/test_store.py",
            by_name.replace("install", "test_store"),
            calls("exact", "heuristic"),
        ),
        (
            "class_object_store",
            "pkg/patching.py",
            store("api.Service.fetch = lambda self: None"),
            calls_through("heuristic", "heuristic", "heuristic"),
        ),
        (
            "instance_delete",
            "pkg/patching.py",
            store("del api.service.fetch"),
            calls("exact", "exact"),
        ),
        (
            "instance_store_other_name",
            "pkg/patching.py",
            store("api.service.timeout = 1"),
            calls("exact", "exact"),
        ),
        (
            "instance_store_special_method",
            "pkg/patching.py",
            store("api.slow.__init__ = lambda: None"),
            calls("exact", "exact"),
        ),
        (
            "instance_store_special_method_local",
            "pkg/patching.py",
            store("s = api.Slow()\n    s.__init__ = lambda: None"),
            calls("exact", "exact"),
        ),
    ];
    for (name, file, text, expected) in cases {
        let mut files = vec![
            ("pkg/api.py", api),
            ("pkg/views.py", views),
            ("pkg/direct.py", direct),
            ("tests/test_api.py", test),
        ];
        files.retain(|(f, _)| *f != file);
        files.push((file, &text));
        assert_eq!(found(&tests_project(name, &files)), expected, "{name}");
    }
}

/// A method call on a global of another module (`api.service.fetch()`) may change its object in
/// place but leaves the name bound to it: test code reads the global as production code does,
/// through the module, the name an import binds, and a function returning it. A test that binds
/// the global again (`api.service = Other()`) leaves it unknown for test code alone.
#[test]
fn a_method_call_on_a_global_keeps_its_object_for_test_code() {
    let api = "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nservice = Service()\n";
    let through_module = "from pkg import api\n\n\ndef get_service():\n    return api.service\n\n\nasync def test_call():\n    api.service.fetch()\n";
    let by_name = "from pkg.api import service\n\n\nasync def test_two():\n    service.fetch()\n";
    let returned = "from pkg import api\n\n\ndef get_service():\n    return api.service\n\n\nasync def test_three():\n    get_service().fetch()\n";
    let views = "from pkg import api\n\n\nasync def view():\n    api.service.fetch()\n";
    let rebind = "from pkg import api\n\n\nclass Other:\n    def fetch(self):\n        return 1\n\n\ndef setup_module():\n    api.service = Other()\n";
    let calls = [
        ("pkg/api.py", api),
        ("pkg/views.py", views),
        ("tests/test_api.py", through_module),
        ("tests/test_two.py", by_name),
        ("tests/test_three.py", returned),
    ];
    let reported = [
        ("pkg/views.py", 5, "exact"),
        ("tests/test_api.py", 9, "exact"),
        ("tests/test_two.py", 5, "exact"),
        ("tests/test_three.py", 9, "exact"),
    ];
    let p = tests_project("global_call_test", &calls);
    assert_eq!(found(&p), eff101(&reported));
    // A function of a test module returning the global (`tests/test_three.py`) is left out: it
    // reads the global without the test's binding, as before.
    let mut files = calls[..4].to_vec();
    files.push(("tests/test_rebind.py", rebind));
    let p = tests_project("global_call_rebound", &files);
    assert_eq!(found(&p), eff101(&reported[..1]));
}

/// What a method production code binds again (`Tools._resolve = other`) returns may be another
/// value than it declares: a call on that result, on an attribute of it, on an item of it or on a
/// local holding it may run another implementation, so its report is heuristic, as the direct
/// call of a method bound again is. The result passed to a parameter declared `Path` is read as
/// the declaration says, and an undeclared one holds no known type. A class-object call of the
/// method has no known result. Without the binding, or with it in a test alone, production
/// reports stay exact, whether tests relax async rules or not.
#[test]
fn a_production_rebinding_of_a_method_leaves_what_it_returns_open() {
    const TOOLS: &str = r#"from pathlib import Path


def _write(p, text: str) -> None:
    p.write_text(text)


def _write_declared(p: Path, text: str) -> None:
    p.write_text(text)


class Tools:
    def _resolve(self, path: str) -> Path:
        return Path(path)

    def _all(self) -> list[Path]:
        return [Path("a")]

    async def write(self, path: str, text: str) -> None:
        self._resolve(path).write_text(text)

    async def write_direct(self, path: str, text: str) -> None:
        self._touch(path)

    def _touch(self, path: str) -> None:
        Path(path).write_text("")

    async def write_parent(self, path: str, text: str) -> None:
        self._resolve(path).parent.write_text(text)

    async def write_local(self, path: str, text: str) -> None:
        p = self._resolve(path)
        p.write_text(text)

    async def write_each(self) -> None:
        for p in self._all():
            p.write_text("")

    async def write_passed(self, path: str, text: str) -> None:
        _write(self._resolve(path), text)

    async def write_passed_declared(self, path: str, text: str) -> None:
        _write_declared(self._resolve(path), text)

    async def write_on_class(self, path: str, text: str) -> None:
        Tools._resolve(self, path).write_text(text)


class Sub(Tools):
    async def write_super(self, path: str, text: str) -> None:
        super()._resolve(path).write_text(text)
"#;
    const PATCH: &str = r#"from pkg.tools import Tools


def _other(self, path):
    return path


def install() -> None:
    Tools._resolve = _other
    Tools._touch = _other
    Tools._all = _other
"#;
    const TEST: &str = r#"from pkg.tools import Tools


def _other(self, path):
    return path


def test_write() -> None:
    Tools._resolve = _other


async def test_call() -> None:
    Tools()._resolve("x").write_text("t")
"#;
    let expected = |lines: &[(u64, &str)]| {
        (lines.iter())
            .map(|(line, certainty)| {
                let file = "pkg/tools.py".to_owned();
                (file, *line, "EFF105".to_owned(), (*certainty).to_owned())
            })
            .collect::<Vec<_>>()
    };
    let exact = expected(&[
        (20, "exact"),
        (23, "exact"),
        (29, "exact"),
        (33, "exact"),
        (37, "exact"),
        (43, "exact"),
        (46, "exact"),
        (51, "exact"),
    ]);
    let installed = tests_project(
        "open_result_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/patch.py", PATCH)],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected(&[
            (20, "heuristic"),
            (23, "heuristic"),
            (29, "heuristic"),
            (33, "heuristic"),
            (37, "heuristic"),
            (43, "exact"),
            (51, "heuristic"),
        ])
    );
    let kept = tests_project("open_result_not_installed", &[("pkg/tools.py", TOOLS)]);
    assert_eq!(found_with(&kept, &["--select", "EFF105"]), exact);
    let in_tests = [("pkg/tools.py", TOOLS), ("tests/test_tools.py", TEST)];
    let strict = tests_project("open_result_test_only", &in_tests);
    assert_eq!(found_with(&strict, &["--select", "EFF105"]), exact);
    let relaxed = tests_project("open_result_test_only_relaxed", &in_tests);
    relaxed.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\"]\n",
    );
    assert_eq!(found_with(&relaxed, &["--select", "EFF105"]), exact);
}

/// What a method production code binds again returns stays open in every shape a declaration
/// gives it: awaited from an `async def`, as a class object (`-> type[Writer]`, constructed or
/// asked for a class method), as a module, and called through a stored bound method of an open
/// receiver (`m = r.next; m()`), whose own call is heuristic too. Without the binding all stay
/// exact.
#[test]
fn a_rebound_method_leaves_awaited_class_object_module_and_stored_method_results_open() {
    const TOOLS: &str = r#"from pathlib import Path


class Writer:
    def write(self) -> None:
        Path("w").write_text("")

    @classmethod
    def create(cls) -> "Writer":
        return cls()


class Reader:
    def next(self) -> Path:
        return Path("n")

    def touch(self) -> None:
        Path("x").write_text("")


class Tools:
    async def _resolve(self, path: str) -> Path:
        return Path(path)

    def _next(self, path: str) -> Path:
        return Path(path)

    def kind(self) -> type[Writer]:
        return Writer

    def _reader(self) -> Reader:
        return Reader()

    async def write_awaited(self, path: str) -> None:
        (await self._resolve(path)).write_text("t")

    async def write_awaited_local(self, path: str) -> None:
        p = await self._resolve(path)
        p.write_text("t")

    async def write_stored(self, path: str) -> None:
        m = self._next
        m(path).write_text("t")

    async def write_open_receiver(self) -> None:
        r = self._reader()
        m = r.next
        m().write_text("t")

    async def touch_open_receiver(self) -> None:
        r = self._reader()
        m = r.touch
        m()

    async def write_kind(self) -> None:
        self.kind()().write()

    async def write_kind_local(self) -> None:
        k = self.kind()
        k().write()

    async def write_kind_create(self) -> None:
        self.kind().create().write()

    async def touch_direct(self) -> None:
        self._reader().touch()

    def fs(self):
        import shutil

        return shutil

    async def copy(self) -> None:
        self.fs().copyfile("a", "b")
"#;
    const PATCH: &str = r#"from pkg.tools import Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools._resolve = _other
    Tools._next = _other
    Tools.kind = _other
    Tools._reader = _other
    Tools.fs = _other
"#;
    let lines = [35, 39, 43, 48, 53, 56, 60, 63, 66, 74];
    let expected = |certainty: &str| {
        (lines.iter())
            .map(|line| {
                let file = "pkg/tools.py".to_owned();
                (file, *line, "EFF105".to_owned(), certainty.to_owned())
            })
            .collect::<Vec<_>>()
    };
    let installed = tests_project(
        "open_result_shapes_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/patch.py", PATCH)],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected("heuristic")
    );
    let kept = tests_project(
        "open_result_shapes_not_installed",
        &[("pkg/tools.py", TOOLS)],
    );
    assert_eq!(
        found_with(&kept, &["--select", "EFF105"]),
        expected("exact")
    );
}

/// What is read from a rebound method's open result stays open when it is the result of another
/// rebound method, and a partial object holding it stays open however many partial objects
/// wrap it (`partial(partial(self.factory()))` of a function another module defines). Without
/// the binding all stay exact.
#[test]
fn a_rebound_method_result_stays_open_through_reopened_reads() {
    const TOOLS: &str = r#"import functools
from collections.abc import Callable
from pathlib import Path

from pkg.lib import build


def blocking(path):
    Path(path).write_text("")


class Writer:
    def write(self) -> None:
        Path("w").write_text("")


class Reader:
    handler = functools.partial(blocking, "x")

    def next(self) -> Writer:
        return Writer()


class Tools:
    def reader(self) -> Reader:
        return Reader()

    def kind(self) -> type[Writer]:
        return Writer

    async def run_reopened(self) -> None:
        self.reader().next().write()

    def factory(self) -> Callable[[], Path]:
        return build

    async def write_nested_partial(self) -> None:
        made = functools.partial(functools.partial(self.factory()))
        made().write_text("")
"#;
    const PATCH: &str = r#"from pkg.tools import Reader, Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools.reader = _other
    Tools.kind = _other
    Tools.factory = _other
    Reader.next = _other
"#;
    let lines = [32, 39];
    let expected = |certainty: &str| {
        (lines.iter())
            .map(|line| {
                let file = "pkg/tools.py".to_owned();
                (file, *line, "EFF105".to_owned(), certainty.to_owned())
            })
            .collect::<Vec<_>>()
    };
    const LIB: &str =
        "from pathlib import Path\n\n\ndef build() -> Path:\n    return Path(\"b\")\n";
    let installed = tests_project(
        "open_result_partial_installed",
        &[
            ("pkg/tools.py", TOOLS),
            ("pkg/patch.py", PATCH),
            ("pkg/lib.py", LIB),
        ],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected("heuristic")
    );
    let kept = tests_project(
        "open_result_partial_not_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/lib.py", LIB)],
    );
    assert_eq!(
        found_with(&kept, &["--select", "EFF105"]),
        expected("exact")
    );
}

/// A rebound method's open result keeps its type where four readers used to lose it: a
/// module's member called through it (`self.paths().Path(...)`), a returned callable whose
/// result is a class object (`Callable[[], type[Writer]]`), a class object joined with a read
/// of the class's name, and the items of a list holding it and another class object of the
/// same class. Each call is heuristic with the binding and exact without it.
#[test]
fn a_rebound_method_result_keeps_its_type_through_a_module_a_callable_and_a_join() {
    const TOOLS: &str = r#"from collections.abc import Callable
from pathlib import Path


class Writer:
    def write(self) -> None:
        Path("w").write_text("")


class Tools:
    def paths(self):
        import pathlib

        return pathlib

    def factory(self) -> Callable[[], type[Writer]]:
        return lambda: Writer

    def kind(self) -> type[Writer]:
        return Writer

    async def write_module_made(self) -> None:
        self.paths().Path("p").write_text("t")

    async def write_factory(self) -> None:
        self.factory()()().write()

    async def write_joined(self, flag: bool) -> None:
        k = Writer
        if flag:
            k = self.kind()
        k().write()

    def stable_kind(self) -> type[Writer]:
        return Writer

    async def write_listed(self, i: int) -> None:
        [self.kind(), self.stable_kind()][i]().write()
"#;
    const PATCH: &str = r#"from pkg.tools import Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools.paths = _other
    Tools.factory = _other
    Tools.kind = _other
"#;
    let lines = [23, 26, 32, 38];
    let expected = |certainty: &str| {
        (lines.iter())
            .map(|line| {
                let file = "pkg/tools.py".to_owned();
                (file, *line, "EFF105".to_owned(), certainty.to_owned())
            })
            .collect::<Vec<_>>()
    };
    let kept = tests_project(
        "open_result_typed_not_installed",
        &[("pkg/tools.py", TOOLS)],
    );
    assert_eq!(
        found_with(&kept, &["--select", "EFF105"]),
        expected("exact")
    );
    let installed = tests_project(
        "open_result_typed_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/patch.py", PATCH)],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected("heuristic")
    );
}

/// A rebound method's open result keeps its type, open, through a read of a member that is
/// not called at once: an attribute of a module (`self.paths().Path.cwd()`), `getattr` on a
/// module or on an instance, an entry of `sys.modules`, and `type()` of an instance (`type(self._writer())()`). Each
/// call is heuristic with the binding and exact without it.
#[test]
fn a_rebound_method_result_stays_open_through_attribute_subscript_getattr_and_type() {
    const TOOLS: &str = r#"import sys
from pathlib import Path


class Writer:
    def write(self) -> None:
        Path("w").write_text("")


class Tools:
    def paths(self):
        import pathlib

        return pathlib

    def mods(self):
        return sys

    def _resolve(self, p: Path) -> Path:
        return p

    def _writer(self) -> Writer:
        return Writer()

    async def write_attribute(self) -> None:
        self.paths().Path.cwd().write_text("t")

    async def write_getattr_module(self) -> None:
        getattr(self.paths(), "Path")("p").write_text("t")

    async def write_getattr_value(self, p: Path) -> None:
        getattr(self._resolve(p), "parent").write_text("t")

    async def write_loaded(self) -> None:
        self.mods().modules["pathlib"].Path("p").write_text("t")

    async def write_type(self) -> None:
        type(self._writer())().write()
"#;
    const PATCH: &str = r#"from pkg.tools import Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools.paths = _other
    Tools.mods = _other
    Tools._resolve = _other
    Tools._writer = _other
"#;
    let lines = [26, 29, 32, 35, 38];
    let expected = |certainty: &str| {
        (lines.iter())
            .map(|line| {
                let file = "pkg/tools.py".to_owned();
                (file, *line, "EFF105".to_owned(), certainty.to_owned())
            })
            .collect::<Vec<_>>()
    };
    let kept = tests_project("open_member_not_installed", &[("pkg/tools.py", TOOLS)]);
    assert_eq!(
        found_with(&kept, &["--select", "EFF105"]),
        expected("exact")
    );
    let installed = tests_project(
        "open_member_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/patch.py", PATCH)],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected("heuristic")
    );
}

/// A rebound method's open result is open wherever a reader takes it: a bound method of it
/// handed to a function another module defines or to a local one (directly, through a local,
/// through `getattr`), or to `functools.partial`; a partial object it holds in a class attribute
/// or in a list its constructor stores, read through a list or a subscript; `object.__new__`
/// of an open class object; an in-place operator; an item of an unpacked tuple; and an
/// attribute `getattr` reads. The iterator a catalog method of it returns (`rglob`) is open too,
/// iterated by `sorted` or by a `for` loop. Each call is heuristic with the binding and exact
/// without it, but for the `for` loop, heuristic in both.
#[test]
fn a_rebound_method_result_stays_open_where_it_is_handed_on_or_read_through() {
    const TOOLS: &str = r#"import functools
from pathlib import Path

from pkg.lib import invoke


def blocking():
    Path("b").write_text("")


def local_invoke(f):
    f()


class Reader:
    path: Path
    handler = staticmethod(functools.partial(blocking))

    def __init__(self) -> None:
        self.path = Path("p")
        self.handlers = [functools.partial(blocking)]

    def touch(self) -> None:
        Path("x").write_text("")


class Tools:
    def reader(self) -> Reader:
        return Reader()

    def path_of(self) -> Path:
        return Path("p")

    def pair(self) -> tuple[Reader, Reader]:
        return Reader(), Reader()

    def kind(self) -> type[Reader]:
        return Reader

    async def via_getattr(self) -> None:
        getattr(self.reader(), "path").write_text("")

    async def handed(self) -> None:
        invoke(self.reader().touch)

    async def handed_local(self) -> None:
        local_invoke(self.reader().touch)

    async def handed_held(self) -> None:
        r = self.reader()
        invoke(r.touch)

    async def handed_getattr(self) -> None:
        invoke(getattr(self.reader(), "touch"))

    async def partial_bound(self) -> None:
        functools.partial(self.reader().touch)()

    async def listed_partial(self) -> None:
        callbacks = [self.reader().handler]
        callbacks[0]()

    async def table(self) -> None:
        self.reader().handlers[0]()

    async def allocated(self) -> None:
        object.__new__(self.kind()).touch()

    async def in_place(self) -> None:
        p = self.path_of()
        p /= "x"
        p.write_text("")

    async def unpacked(self) -> None:
        a, _ = self.pair()
        a.touch()

    async def walked(self) -> None:
        for p in self.path_of().rglob("*"):
            print(p)

    async def walked_sorted(self) -> None:
        print(sorted(self.path_of().rglob("*")))
"#;
    const LIB: &str = "def invoke(f):\n    f()\n";
    const PATCH: &str = r#"from pkg.tools import Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools.reader = _other
    Tools.path_of = _other
    Tools.pair = _other
    Tools.kind = _other
"#;
    let lines = [41, 44, 47, 51, 54, 57, 61, 64, 67, 72, 76, 79, 83];
    // A `for` loop's iteration is heuristic either way.
    let expected = |certainty: &str| {
        (lines.iter())
            .map(|line| {
                let file = "pkg/tools.py".to_owned();
                let certainty = if *line == 79 { "heuristic" } else { certainty };
                (file, *line, "EFF105".to_owned(), certainty.to_owned())
            })
            .collect::<Vec<_>>()
    };
    let kept = tests_project(
        "open_reader_not_installed",
        &[("pkg/tools.py", TOOLS), ("pkg/lib.py", LIB)],
    );
    assert_eq!(
        found_with(&kept, &["--select", "EFF105"]),
        expected("exact")
    );
    let installed = tests_project(
        "open_reader_installed",
        &[
            ("pkg/tools.py", TOOLS),
            ("pkg/lib.py", LIB),
            ("pkg/patch.py", PATCH),
        ],
    );
    assert_eq!(
        found_with(&installed, &["--select", "EFF105"]),
        expected("heuristic")
    );
}

/// A method called on a module variable read from a rebound method's open module result
/// (`self.sys().stdout.write(text)`) takes the type the variable's stub declares, as it does
/// without the binding: only the call of a member the class lacks (`nope`) stays unresolved.
#[test]
fn a_rebound_method_result_keeps_the_declared_type_of_a_module_variable() {
    const M: &str = r#"import sys


class Tools:
    def sys(self):
        return sys

    def stream(self, text: str) -> int:
        return self.sys().stdout.write(text).bit_length()

    def unresolved(self, text: str) -> int:
        return self.sys().stdout.write(text).nope().bit_length()
"#;
    const PATCH: &str = r#"from pkg.m import Tools


def _other(self, *args):
    return args


def install() -> None:
    Tools.sys = _other
"#;
    let unresolved = |name: &str, files: &[(&str, &str)]| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\nversion = \"0\"\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.m.*\"]\nforbid = [\"blocking-fs\"]\nunresolved = \"report\"\n",
        )
        .write("pkg/__init__.py", "");
        for (file, text) in files {
            p.write(file, text);
        }
        (found(&p).into_iter())
            .filter(|(_, _, code, _)| code == "EFF201")
            .map(|(file, line, ..)| (file, line))
            .collect::<Vec<_>>()
    };
    let expected = vec![("pkg/m.py".to_owned(), 12)];
    assert_eq!(
        unresolved("open_module_variable_kept", &[("pkg/m.py", M)]),
        expected
    );
    assert_eq!(
        unresolved(
            "open_module_variable_installed",
            &[("pkg/m.py", M), ("pkg/patch.py", PATCH)]
        ),
        expected
    );
}

/// A project of test modules alone, whose tests report `EFF101` too.
fn tests_project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\", \"pytest-mock\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    )
    .write("pkg/__init__.py", "")
    .write("tests/__init__.py", "");
    for (file, text) in files {
        p.write(file, text);
    }
    p
}

/// What a function of a test module returns by its module global (`def make(): return
/// Client()`) is unknown for test code once another test patches the global, as a direct call
/// of the global is.
#[test]
fn a_test_patch_reaches_what_a_test_modules_function_returns() {
    let client = "import time\n\n\nclass Client:\n    def run(self):\n        time.sleep(1)\n\n\ndef make():\n    return Client()\n\n\nasync def test_make():\n    make().run()\n";
    let patching = |body: &str| {
        format!(
            "from tests import test_client\n\n\nclass Quiet:\n    def run(self):\n        pass\n\n\ndef test_patch(monkeypatch):\n    {body}\n\n\nasync def test_call():\n    test_client.make().run()\n"
        )
    };
    let kept = tests_project(
        "returned_by_test_kept",
        &[
            ("tests/test_client.py", client),
            ("tests/test_patch.py", &patching("pass")),
        ],
    );
    let both = [
        ("tests/test_client.py", 14, "exact"),
        ("tests/test_patch.py", 14, "exact"),
    ];
    assert_eq!(found(&kept), eff101(&both));
    let patched = tests_project(
        "returned_by_test_patched",
        &[
            ("tests/test_client.py", client),
            (
                "tests/test_patch.py",
                &patching("monkeypatch.setattr(test_client, \"Client\", Quiet)"),
            ),
        ],
    );
    assert_eq!(found(&patched), eff101(&[]));
}

/// A property a test patches with `PropertyMock` may run the mock's getter: a test's read of
/// it may wait, so it is reported as heuristic, and exact with no patch.
#[test]
fn a_property_mock_patch_leaves_the_getter_open_for_test_code() {
    let gauge = "import time\n\n\nclass Gauge:\n    @property\n    def level(self) -> int:\n        time.sleep(1)\n        return 1\n";
    let reading = |body: &str| {
        format!(
            "from unittest.mock import PropertyMock\n\nfrom pkg import api\n\n\ndef test_patch(mocker):\n    {body}\n\n\nasync def test_read():\n    api.Gauge().level\n"
        )
    };
    let cases = [
        ("property_kept", "pass", "exact"),
        (
            "property_mocked",
            "mocker.patch.object(api.Gauge, \"level\", new_callable=PropertyMock)",
            "heuristic",
        ),
    ];
    for (name, body, certainty) in cases {
        let p = tests_project(
            name,
            &[
                ("pkg/api.py", gauge),
                ("tests/test_gauge.py", &reading(body)),
            ],
        );
        let read = [("tests/test_gauge.py", 11, certainty)];
        assert_eq!(found(&p), eff101(&read), "{name}");
    }
}

/// A test module without imports patches by a dotted name, which needs none. A production
/// module's store of the same method makes the call on what the method returns heuristic for
/// both kinds of code, since the method may return another value than it declares, and changes
/// nothing else: what a test stores is the only rebinding that test code sees and production
/// code does not.
#[test]
fn a_dotted_patch_in_a_module_without_imports_rebinds_for_test_code() {
    let cases: &[(&str, &str, &[u64])] = &[
        ("mock_alias", "pkg.api.run", &[15]),
        ("mock_method", "pkg.api.Pool.first", &[23]),
        ("mock_other", "pkg.api.other", &[]),
    ];
    for (name, target, gone) in cases {
        let mock = format!("def test_it(mocker):\n    mocker.patch(\"{target}\")\n");
        let p = rebound_reads_project(
            &format!("reads_{name}"),
            "pass",
            &[("tests/test_mock.py", &mock)],
        );
        assert_eq!(found(&p), reads_found(gone, false), "{name}");
    }
    let install = "from pkg import api\n\n\ndef fake(*args):\n    pass\n\n\ndef install():\n    api.Pool.first = fake\n";
    let p = rebound_reads_project(
        "reads_store_in_production",
        "pass",
        &[("pkg/patching.py", install)],
    );
    let mut open = reads_found(&[], false);
    for (file, line, _, certainty) in &mut open {
        if (file.as_str(), *line) == ("pkg/api.py", 53)
            || (file.as_str(), *line) == ("tests/test_api.py", 23)
        {
            *certainty = "heuristic".to_owned();
        }
    }
    assert_eq!(found(&p), open);
}

/// `super().first()` calls a base's method, whatever a test binds on the class that calls it: a
/// test's patch of `Child.first` from another test module leaves the call through `super()` exact, while `self.first()` in
/// the same class may run the double and is not reported.
#[test]
fn a_test_patch_of_a_method_leaves_super_calls_of_the_base_exact() {
    let api = "import time\n\n\nclass Conn:\n    def fetch(self) -> None:\n        time.sleep(1)\n\n\nclass Base:\n    def first(self) -> Conn:\n        return Conn()\n";
    let test = "from pkg.api import Base, Conn\n\n\nclass Child(Base):\n    def first(self) -> Conn:\n        return Conn()\n\n    async def via_super(self) -> None:\n        super().first().fetch()\n\n    async def via_self(self) -> None:\n        self.first().fetch()\n";
    let patch = "from tests.test_child import Child\n\n\ndef test_patch(monkeypatch):\n    monkeypatch.setattr(Child, \"first\", lambda self: None)\n";
    let p = Project::new("rebinds_super");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", api)
    .write("tests/__init__.py", "")
    .write("tests/test_child.py", test)
    .write("tests/test_patch.py", patch);
    assert_eq!(found(&p), eff101(&[("tests/test_child.py", 9, "exact")]));
}

/// A project whose `Skill.__init__` stores `value` as the `__class__` of `self` (line 8), with
/// `imports` on line 2, the bases `bases` of `Skill`, and the further modules `extra`:
/// `Sleeper.run` reaches `time.sleep` through `self.helper()` (line 16). With `value` empty
/// the line stores nothing; a `value` holding the store itself is the line as written (the
/// statements building a namespace before it).
fn class_swap_project(
    name: &str,
    imports: &str,
    bases: &str,
    value: &str,
    extra: &[(&str, &str)],
) -> Project {
    let store = if value.is_empty() {
        "pass".to_owned()
    } else if value.contains("self.__class__ = ") {
        value.to_owned()
    } else {
        format!("self.__class__ = {value}")
    };
    let skills = format!(
        "import time\n{imports}\n\n\nclass Skill{bases}:\n    def __init__(self, name: str | None = None, ns: dict | None = None) -> None:\n        if name is not None:\n            {store}\n\n\nclass Sleeper(Skill):\n    def helper(self) -> None:\n        time.sleep(1)\n\n    async def run(self) -> None:\n        self.helper()\n"
    );
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/skills.py", &skills);
    for (file, text) in extra {
        p.write(file, text);
    }
    p
}

/// A store giving `self` a new subclass of its own class (`type(name, (type(self),), {})`, or
/// with `self.__class__` and a namespace of string keys and constant values) binds only the
/// names its namespace binds: `self.helper()` stays exact, as without the store.
#[test]
fn a_subclass_of_the_own_class_with_a_literal_namespace_rebinds_no_method() {
    let values = [
        "type(name, (type(self),), {})",
        "type(name, (self.__class__,), {\"__doc__\": \"text\", \"__module__\": f\"{name}.skills\", \"__annotations__\": {}})",
        "",
    ];
    for (i, value) in values.iter().enumerate() {
        let p = class_swap_project(&format!("class_swap_exact_{i}"), "", "", value, &[]);
        assert_eq!(
            found(&p),
            eff101(&[("pkg/skills.py", 16, "exact")]),
            "{value}"
        );
    }
}

/// `(name, imports, bases, value, extra modules)` of a [`class_swap_project`].
type SwapCase<'a> = (&'a str, &'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);

/// Every other `__class__` store keeps every member open: a fixed base (a `Sleeper` made with a
/// name becomes a subclass of `Skill`, whose lookups miss `Sleeper.helper`), several bases, a
/// namespace naming the method, a key or value heki cannot read, a namespace that is no dict
/// display (a dict comprehension included), a display changed after it is built (an item store,
/// `update`, `setdefault`, a call it is handed to) or read otherwise (`d or ns` branches on it), a
/// namespace naming a special method that changes every lookup (`__getattribute__`, `__getattr__`)
/// or binds another name (`__eq__` unbinds `__hash__`), another call, a `type` the module binds
/// itself, and a family whose classes may run code when the subclass is made or the class is
/// stored: `__init_subclass__` (also in another module), `__setattr__`, a metaclass, or a base
/// outside the project.
#[test]
fn other_class_stores_keep_every_member_open() {
    let hooked = "from pkg.skills import Skill\n\n\nclass Hooked(Skill):\n    def __init_subclass__(cls, **kwargs) -> None:\n        super().__init_subclass__(**kwargs)\n";
    let guarded = "from pkg.skills import Skill\n\n\nclass Guarded(Skill):\n    def __setattr__(self, name: str, value: object) -> None:\n        object.__setattr__(self, name, value)\n";
    let swap = "type(name, (type(self),), {})";
    let wide: &[SwapCase] = &[
        ("fixed_base", "", "", "type(name, (Skill,), {})", &[]),
        (
            "two_bases",
            "",
            "",
            "type(name, (type(self), Skill), {})",
            &[],
        ),
        (
            "names_member",
            "",
            "",
            "type(name, (type(self),), {\"helper\": None})",
            &[],
        ),
        (
            "computed_key",
            "",
            "",
            "type(name, (type(self),), {name: None})",
            &[],
        ),
        (
            "unpacked",
            "",
            "",
            "type(name, (type(self),), {**(ns or {})})",
            &[],
        ),
        (
            "unread_value",
            "",
            "",
            "type(name, (type(self),), {\"__doc__\": name})",
            &[],
        ),
        (
            "namespace_variable",
            "",
            "",
            "type(name, (type(self),), ns or {})",
            &[],
        ),
        (
            "namespace_call",
            "",
            "",
            "type(name, (type(self),), dict())",
            &[],
        ),
        (
            "comprehension",
            "",
            "",
            "type(name, (type(self),), {k: None for k in (ns or {})})",
            &[],
        ),
        (
            "item_store",
            "",
            "",
            "d = {}; d[\"helper\"] = lambda self: None; self.__class__ = type(name, (type(self),), d)",
            &[],
        ),
        (
            "update",
            "",
            "",
            "d = {}; d.update(ns or {}); self.__class__ = type(name, (type(self),), d)",
            &[],
        ),
        (
            "setdefault",
            "",
            "",
            "d = {\"__doc__\": \"text\"}; d.setdefault(\"helper\", print); self.__class__ = type(name, (type(self),), d)",
            &[],
        ),
        (
            "handed_on",
            "from pkg.fill import fill",
            "",
            "d = {}; fill(d); self.__class__ = type(name, (type(self),), d)",
            &[("pkg/fill.py", "def fill(d):\n    d[\"helper\"] = print\n")],
        ),
        (
            "branch_read",
            "",
            "",
            "d = {}; e = d or ns; self.__class__ = type(name, (type(self),), d)",
            &[],
        ),
        (
            "getattribute",
            "",
            "",
            "type(name, (type(self),), {\"__getattribute__\": None})",
            &[],
        ),
        (
            "getattr",
            "",
            "",
            "type(name, (type(self),), {\"__getattr__\": None})",
            &[],
        ),
        (
            "eq",
            "",
            "",
            "type(name, (type(self),), {\"__eq__\": None})",
            &[],
        ),
        ("one_argument", "", "", "type(self)", &[]),
        ("other_base", "", "", "type(name, (Sleeper,), {})", &[]),
        ("no_call", "", "", "Sleeper", &[]),
        ("type_bound", "from builtins import type", "", swap, &[]),
        ("init_subclass", "", "", swap, &[("pkg/hooked.py", hooked)]),
        ("setattr", "", "", swap, &[("pkg/guarded.py", guarded)]),
        (
            "metaclass",
            "from pkg.meta import Meta",
            "(metaclass=Meta)",
            swap,
            &[("pkg/meta.py", "class Meta(type):\n    pass\n")],
        ),
        (
            "library_base",
            "import json",
            "(json.JSONEncoder)",
            swap,
            &[],
        ),
    ];
    for (name, imports, bases, value, extra) in wide {
        let p = class_swap_project(
            &format!("class_swap_wide_{name}"),
            imports,
            bases,
            value,
            extra,
        );
        assert_eq!(
            found(&p),
            eff101(&[("pkg/skills.py", 16, "heuristic")]),
            "{name}"
        );
        // Without the store the report is exact: the store alone opens the method.
        let p = class_swap_project(
            &format!("class_swap_none_{name}"),
            imports,
            bases,
            "",
            extra,
        );
        assert_eq!(
            found(&p),
            eff101(&[("pkg/skills.py", 16, "exact")]),
            "{name} without the store"
        );
    }
}

/// `pkg/waits.py`: `retry_delay` waits on the event loop of each `async def` calling it, and
/// `load` reads a file there.
const WAITS: &str = "import time\n\n\ndef retry_delay():\n    time.sleep(1)\n\n\ndef load():\n    with open(\"app.toml\") as f:\n        return f.read()\n";

/// The imports of `pkg/checks.py`, a module outside the test paths, on lines 1-6: the
/// functions after them start on line 10.
const CHECKS_HEAD: &str = "import time\nimport unittest\nfrom unittest import mock\nfrom unittest.mock import patch\n\nfrom pkg.waits import load, retry_delay\n\n\n\n";

/// A call made while a patch the function applies is in force (a decorator of the function, or
/// of its class for a `test` method, a `with` statement entering it, a patch call before the
/// call) may run a double of any name it rests on: here the `time.sleep` `retry_delay` makes,
/// the `open` of `load`, or another name. So it establishes no wait, nor does a sync function's
/// call for the `async def` calling it. A function applying no patch keeps its exact report, and
/// so do a method a class decorator does not patch and a call before a patch or after the `with`
/// statement of one.
#[test]
fn a_function_applying_a_patch_establishes_no_wait_through_its_calls() {
    let heuristic = |line| vec![("pkg/checks.py", line, "EFF101", "heuristic")];
    let exact = |line| vec![("pkg/checks.py", line, "EFF101", "exact")];
    let cases: &[(&str, &str, Vec<Expected>)] = &[
        (
            "dotted",
            "@patch(\"time.sleep\")\nasync def test_it(sleep):\n    retry_delay()\n",
            heuristic(12),
        ),
        (
            "object",
            "@patch.object(time, \"sleep\")\nasync def test_it(sleep):\n    retry_delay()\n",
            heuristic(12),
        ),
        (
            "import_spelling",
            "@mock.patch(\"pkg.waits.time.sleep\")\nasync def test_it(sleep):\n    retry_delay()\n",
            heuristic(12),
        ),
        (
            "multiple",
            "@patch.multiple(\"time\", sleep=mock.DEFAULT)\nasync def test_it(sleep):\n    retry_delay()\n",
            heuristic(12),
        ),
        (
            "another_name",
            "@patch(\"pkg.waits.notify\", create=True)\nasync def test_it(notify):\n    retry_delay()\n",
            heuristic(12),
        ),
        (
            "with",
            "async def test_it():\n    with patch(\"time.sleep\"):\n        retry_delay()\n",
            heuristic(12),
        ),
        (
            "class_decorator",
            "@patch(\"time.sleep\")\nclass TestIt(unittest.IsolatedAsyncioTestCase):\n    async def test_it(self, sleep):\n        retry_delay()\n",
            heuristic(13),
        ),
        (
            "class_decorator_other_method",
            "@patch(\"time.sleep\")\nclass TestIt(unittest.IsolatedAsyncioTestCase):\n    async def helper(self):\n        retry_delay()\n",
            exact(13),
        ),
        (
            "sync_caller",
            "def quiet():\n    with patch(\"time.sleep\"):\n        retry_delay()\n\n\nasync def test_it():\n    quiet()\n",
            heuristic(16),
        ),
        (
            "sync_waiter",
            "def nap():\n    with patch(\"pkg.waits.notify\", create=True):\n        time.sleep(1)\n\n\nasync def test_it():\n    nap()\n",
            heuristic(16),
        ),
        (
            "file",
            "@patch(\"builtins.open\", mock.mock_open(read_data=\"x\"))\nasync def test_it(m):\n    load()\n",
            vec![("pkg/checks.py", 12, "EFF105", "heuristic")],
        ),
        (
            "after_with",
            "async def test_it():\n    with patch(\"time.sleep\"):\n        pass\n    retry_delay()\n",
            exact(13),
        ),
        (
            "before_with",
            "def warm_up():\n    retry_delay()\n    with patch(\"builtins.input\", return_value=\"y\"):\n        return input(\"Continue?\")\n\n\nasync def test_it():\n    warm_up()\n",
            exact(17),
        ),
        (
            "started",
            "async def test_it():\n    fast = patch(\"time.sleep\")\n    fast.start()\n    retry_delay()\n",
            heuristic(13),
        ),
        (
            "stopped",
            "async def test_it():\n    fast = patch(\"time.sleep\")\n    fast.start()\n    fast.stop()\n    retry_delay()\n",
            exact(14),
        ),
        (
            "entered_twice",
            "async def test_it():\n    fast = patch(\"time.sleep\")\n    with fast:\n        pass\n    with fast:\n        retry_delay()\n",
            heuristic(15),
        ),
        (
            "items",
            "async def test_it():\n    with patch.dict(\"os.environ\", {\"MODE\": \"offline\"}):\n        retry_delay()\n",
            exact(12),
        ),
        (
            "no_patch",
            "async def test_it():\n    retry_delay()\n",
            exact(11),
        ),
    ];
    for (name, checks, expected) in cases {
        let p = applying_project(name, checks);
        let got = found_with(&p, &["--extend-select", "EFF105"]);
        assert_eq!(got, expected_reports(expected), "{name}");
    }
    // The premise the patch leaves open, told once also where the patch binds the called name
    // again, which leaves the call's targets incomplete by itself.
    let rebinding = "from pkg import waits\n\n\n@patch(\"pkg.waits.retry_delay\")\nasync def test_it(delay):\n    waits.retry_delay()\n";
    for (name, checks) in [("premise", cases[0].1), ("premise_rebinding", rebinding)] {
        let p = applying_project(name, checks);
        let (code, out, err) = p.heki(&["dump-open-premises", "--select", "EFF101", "."]);
        assert_eq!(code, 0, "{out}{err}");
        let out: Value = serde_json::from_str(&out).unwrap();
        let open = &out["reports"][0]["open_premises"];
        assert_eq!(out["reports"].as_array().unwrap().len(), 1, "{name}: {out}");
        assert_eq!(open.as_array().unwrap().len(), 1, "{name}: {out}");
        assert_eq!(open[0]["premise"], "Every implementation", "{name}");
        assert_eq!(open[0]["cause"], "incomplete-targets", "{name}");
    }
    // A call of pytest's `monkeypatch` or pytest-mock's `mocker` fixture, typed by its
    // annotation.
    let fixtures: &[(&str, &str)] = &[
        (
            "monkeypatch",
            "async def test_it(monkeypatch: pytest.MonkeyPatch):\n    monkeypatch.setattr(time, \"sleep\", print)\n    retry_delay()\n",
        ),
        (
            "mocker",
            "async def test_it(mocker: pytest_mock.MockerFixture):\n    mocker.patch(\"time.sleep\")\n    retry_delay()\n",
        ),
    ];
    for (name, checks) in fixtures {
        let checks = format!("import pytest\nimport pytest_mock\n\n\n{checks}");
        let p = applying_project(name, &checks);
        let expected = [("pkg/checks.py", 16, "EFF101", "heuristic")];
        assert_eq!(found(&p), expected_reports(&expected), "{name}");
    }
}

/// A project whose `pkg/checks.py` holds `checks` after [`CHECKS_HEAD`], beside `pkg/waits.py`.
fn applying_project(name: &str, checks: &str) -> Project {
    let p = Project::new(&format!("applies_{name}"));
    p.write(
        "pyproject.toml",
        "[project]\nname = \"applies\"\nversion = \"0\"\ndependencies = [\"pytest\", \"pytest-mock\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/waits.py", WAITS)
    .write("pkg/checks.py", &format!("{CHECKS_HEAD}{checks}"));
    p
}

/// `(file, line, code, certainty)` of an expected report.
type Expected = (&'static str, u64, &'static str, &'static str);

fn expected_reports(reports: &[Expected]) -> Vec<(String, u64, String, String)> {
    (reports.iter())
        .map(|(f, l, c, t)| ((*f).to_owned(), *l, (*c).to_owned(), (*t).to_owned()))
        .collect()
}
