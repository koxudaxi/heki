//! Patch calls (`[[patches]]`) bind the name they replace again, as an assignment of the same
//! target does, end to end through the real binary: a call through a name some test patches
//! (`monkeypatch.setattr`, `mock.patch` in a `with`, as a decorator or started, `mocker.patch`)
//! may run the double, so it has no single target, in production code too; a patch of another
//! name, of an attribute of a local object, or of a name outside the project keeps it.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, certainty)` of every diagnostic of `pkg/`, sorted.
fn found(p: &Project) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = (diags.iter())
        .filter(|d| d["path"].as_str().unwrap().contains("pkg"))
        .map(|d| {
            (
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

const HEAD: &str = r#"from unittest import mock
from unittest.mock import patch

import pytest

from pkg import adapter


def fake():
    pass


class Holder:
    fetch = None


"#;

fn project(name: &str, conftest: &str, test: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"rebinds\"\nversion = \"0\"\ndependencies = [\"pytest\", \"pytest-mock\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/adapter.py", ADAPTER)
    .write("pkg/service.py", SERVICE)
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", &format!("{HEAD}{conftest}"))
    .write("tests/test_adapter.py", &format!("{HEAD}{test}"));
    p
}

fn eff101(lines: &[(u64, &str)]) -> Vec<(u64, String, String)> {
    let mut out: Vec<_> = (lines.iter())
        .map(|(l, certainty)| (*l, "EFF101".to_owned(), (*certainty).to_owned()))
        .collect();
    out.sort();
    out
}

/// The reports with no patch: `relay` in `pkg/service.py` (5), and `handler`, `build` and
/// `stay` in `pkg/adapter.py` (14, 18, 22).
const ALL: &[(u64, &str)] = &[(5, "exact"), (14, "exact"), (18, "exact"), (22, "exact")];

#[test]
fn a_patched_name_is_bound_again_as_an_assignment_binds_it() {
    let fetch_assigned = found(&project(
        "assigned_fetch",
        "",
        "def test_it():\n    adapter.fetch = fake\n",
    ));
    // Both callers of `fetch` may run the double: `relay` reads the object `fetch` held when
    // its module ran, which a test assigning earlier replaced too.
    let both_open = [
        (5, "heuristic"),
        (14, "heuristic"),
        (18, "exact"),
        (22, "exact"),
    ];
    assert_eq!(fetch_assigned, eff101(&both_open));
    let class_assigned = found(&project(
        "assigned_class",
        "",
        "def test_it():\n    adapter.Fetcher = Holder\n",
    ));
    // `Fetcher()` may build the double, whose class heki cannot name: no report.
    let build_open = [(5, "exact"), (14, "exact"), (22, "exact")];
    assert_eq!(class_assigned, eff101(&build_open));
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
