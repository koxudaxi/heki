//! Writes of the process environment, end to end through the real binary: the
//! `writes-environment-variables` token of effect boundaries with the ecosystem catalog's list
//! (`os.putenv`, `os.unsetenv`, and the entries of `os.environ` and `os.environb`), and
//! `write-owners` contracts on `os.environ`, which count every change of its entries: item
//! stores and deletions, the mapping's in-place methods, and the patch calls of tests
//! (`monkeypatch.setenv`, `delenv`, `setitem`, `mock.patch.dict`).

mod common;

use common::Project;
use serde_json::Value;

const GENERATE: &str = r#"import os
from os import environ


def by_item(value: str) -> None:
    os.environ["A"] = value


def by_computed_key(name: str) -> None:
    os.environ[name] = "1"


def by_delete() -> None:
    del os.environ["A"]


def by_update() -> None:
    os.environ.update({"A": "1"})


def by_update_keywords() -> None:
    os.environ.update(A="1")


def by_pop() -> None:
    os.environ.pop("A", None)


def by_setdefault() -> None:
    os.environ.setdefault("A", "1")


def by_clear() -> None:
    os.environ.clear()


def by_popitem() -> None:
    os.environ.popitem()


def by_in_place_or() -> None:
    os.environ |= {"A": "1"}


def by_putenv() -> None:
    os.putenv("A", "1")


def by_unsetenv() -> None:
    os.unsetenv("A")


def by_environb() -> None:
    os.environb[b"A"] = b"1"


def by_alias() -> None:
    env = os.environ
    env["B"] = "2"


def by_imported_name() -> None:
    environ["C"] = "3"


def reads_only() -> str | None:
    return os.environ.get("A") or os.getenv("B") or os.environ["C"]


def changes_a_copy() -> dict[str, str]:
    env = os.environ.copy()
    env["A"] = "1"
    env.update(B="2")
    return env


def builds_a_child_environment() -> dict[str, str]:
    return {**os.environ, "A": "1"}


def rebinds_the_mapping() -> None:
    os.environ = {}
"#;

/// Line, target, and message of each report of `tree` (`(path, text)` pairs written next to
/// `pkg/__init__.py`) under the configuration `contracts`, which selects `rules`.
fn reports(
    name: &str,
    rules: &str,
    contracts: &str,
    tree: &[(&str, &str)],
) -> Vec<(String, u64, String, String)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [{rules}]\n\n{contracts}"),
    )
    .write("pkg/__init__.py", "");
    for (path, text) in tree {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap_or("").to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    found
}

const BOUNDARY: &str = "[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"pkg.generate.*\"]\nforbid = [\"writes-environment-variables\"]\n";

#[test]
fn writes_environment_reports_each_write_and_no_read() {
    let found = reports(
        "env_writes_shapes",
        "\"EFF201\"",
        BOUNDARY,
        &[("pkg/generate.py", GENERATE)],
    );
    let says = |f: &str, what: &str| {
        format!("`{f}` writes the environment ({what}), which effect boundary `env` forbids")
    };
    let expected = [
        (6, says("by_item", "changes `os.environ[\"A\"]`")),
        (10, says("by_computed_key", "changes `os.environ`")),
        (14, says("by_delete", "changes `os.environ[\"A\"]`")),
        (18, says("by_update", "changes `os.environ`")),
        (22, says("by_update_keywords", "changes `os.environ`")),
        (26, says("by_pop", "changes `os.environ[\"A\"]`")),
        (30, says("by_setdefault", "changes `os.environ[\"A\"]`")),
        (34, says("by_clear", "changes `os.environ`")),
        (38, says("by_popitem", "changes `os.environ`")),
        (42, says("by_in_place_or", "changes `os.environ`")),
        (46, says("by_putenv", "calls `os.putenv`")),
        (50, says("by_unsetenv", "calls `os.unsetenv`")),
        (54, says("by_environb", "changes `os.environb`")),
        (59, says("by_alias", "changes `os.environ[\"B\"]`")),
        (63, says("by_imported_name", "changes `os.environ[\"C\"]`")),
    ];
    let lines: Vec<(u64, &str)> = found.iter().map(|(_, l, _, m)| (*l, m.as_str())).collect();
    let expected: Vec<(u64, &str)> = expected.iter().map(|(l, m)| (*l, m.as_str())).collect();
    assert_eq!(lines, expected);
    assert!(
        found
            .iter()
            .all(|(_, _, target, _)| target == "env:writes-environment-variables")
    );
}

const HELPERS: &str = r#"import os

from pkg.low import set_mode


def configure() -> None:
    set_mode("fast")


def configure_allowed() -> None:
    os.putenv("MODE", "fast")
"#;

const LOW: &str = r#"import os


def set_mode(mode: str) -> None:
    os.environ["MODE"] = mode
"#;

const SCOPE: &str = r#"from pkg.helpers import configure, configure_allowed


def run() -> None:
    configure()


def run_allowed() -> None:
    configure_allowed()


def run_nothing() -> int:
    return 1
"#;

#[test]
fn writes_environment_follows_callees_in_other_modules_and_allows_named_callees() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"pkg.scope.*\"]\nforbid = [\"writes-environment-variables\"]\n";
    let tree = [
        ("pkg/scope.py", SCOPE),
        ("pkg/helpers.py", HELPERS),
        ("pkg/low.py", LOW),
    ];
    let found = reports("env_writes_reach", "\"EFF201\"", boundary, &tree);
    let messages: Vec<(u64, &str)> = found.iter().map(|(_, l, _, m)| (*l, m.as_str())).collect();
    assert_eq!(
        messages,
        [
            (
                5,
                "`run` writes the environment (changes `os.environ[\"MODE\"]` via `pkg.helpers.configure`), which effect boundary `env` forbids"
            ),
            (
                9,
                "`run_allowed` writes the environment (calls `os.putenv` via `pkg.helpers.configure_allowed`), which effect boundary `env` forbids"
            ),
        ]
    );
    // `allow-calls` names the library function, or the helper writing.
    let allowed = format!("{boundary}allow-calls = [\"os.putenv\", \"pkg.low.set_mode\"]\n");
    assert!(reports("env_writes_allowed", "\"EFF201\"", &allowed, &tree).is_empty());
}

#[test]
fn writes_environment_skips_an_excluded_catalog_entry() {
    let contracts = format!(
        "{BOUNDARY}\n[[tool.heki.ecosystem]]\nsymbol = \"os.putenv\"\nexcluded = true\n\n[[tool.heki.ecosystem]]\nsymbol = \"os.environb\"\nexcluded = true\n"
    );
    let found = reports(
        "env_writes_excluded",
        "\"EFF201\"",
        &contracts,
        &[("pkg/generate.py", GENERATE)],
    );
    let lines: Vec<u64> = found.iter().map(|(_, l, ..)| *l).collect();
    assert_eq!(lines, [6, 10, 14, 18, 22, 26, 30, 34, 38, 42, 50, 59, 63]);
}

#[test]
fn reads_environment_does_not_forbid_writes_by_calls() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"pkg.generate.by_putenv\", \"pkg.generate.by_unsetenv\"]\nforbid = [\"reads-environment\"]\n";
    let found = reports(
        "env_reads_no_writes",
        "\"EFF201\"",
        boundary,
        &[("pkg/generate.py", GENERATE)],
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn both_environment_tokens_report_reads_and_writes_apart() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"pkg.generate.reads_only\", \"pkg.generate.by_putenv\", \"pkg.generate.by_item\"]\nforbid = [\"reads-environment\", \"writes-environment-variables\"]\n";
    let found = reports(
        "env_reads_and_writes",
        "\"EFF201\"",
        boundary,
        &[("pkg/generate.py", GENERATE)],
    );
    let targets: Vec<(u64, &str)> = found.iter().map(|(_, l, t, _)| (*l, t.as_str())).collect();
    assert_eq!(
        targets,
        [
            (6, "env:reads-environment"),
            (6, "env:writes-environment-variables"),
            (46, "env:writes-environment-variables"),
            (67, "env:reads-environment"),
        ]
    );
}

const TESTS: &str = r#"import os
from unittest import mock


def test_setenv(monkeypatch):
    monkeypatch.setenv("A", "1")


def test_delenv(monkeypatch):
    monkeypatch.delenv("A", raising=False)


def test_setenv_other(monkeypatch):
    monkeypatch.setenv("OTHER", "1")


def test_setitem(monkeypatch):
    monkeypatch.setitem(os.environ, "A", "1")


def test_patch_dict():
    with mock.patch.dict(os.environ, {"A": "1"}):
        pass


def test_patch_dict_by_name():
    with mock.patch.dict("os.environ", {"A": "1"}):
        pass


def test_reads(monkeypatch):
    monkeypatch.setattr("os.getcwd", lambda: "/")
    assert os.environ.get("A") is None


@mock.patch.dict(os.environ, {"A": "1"})
def test_decorated_object():
    pass


@mock.patch.dict("os.environ", {"A": "1"})
def test_decorated_by_name():
    pass
"#;

const CLI: &str = r#"import os


def main() -> None:
    os.environ.update(MODE="cli")
    os.environ.pop("DEBUG", None)
"#;

/// The function of each `MUT201` report, by file and line.
fn writers(found: &[(String, u64, String, String)]) -> Vec<(&str, u64, &str)> {
    found
        .iter()
        .map(|(path, line, _, message)| {
            (
                path.as_str(),
                *line,
                message.split('`').nth(1).unwrap_or(""),
            )
        })
        .collect()
}

#[test]
fn write_owners_on_os_environ_count_in_place_methods_and_test_patches() {
    let owners = "[[tool.heki.write-owners]]\nname = \"env\"\ntargets = [\"os.environ\"]\nallowed-writers = [\"pkg.cli.main\"]\n";
    let tree = [
        ("pkg/generate.py", GENERATE),
        ("pkg/cli.py", CLI),
        ("tests/__init__.py", ""),
        ("tests/test_env.py", TESTS),
    ];
    let found = reports("env_write_owners", "\"MUT201\"", owners, &tree);
    assert_eq!(
        writers(&found),
        [
            ("pkg/generate.py", 6, "by_item"),
            ("pkg/generate.py", 10, "by_computed_key"),
            ("pkg/generate.py", 14, "by_delete"),
            ("pkg/generate.py", 18, "by_update"),
            ("pkg/generate.py", 22, "by_update_keywords"),
            ("pkg/generate.py", 26, "by_pop"),
            ("pkg/generate.py", 30, "by_setdefault"),
            ("pkg/generate.py", 34, "by_clear"),
            ("pkg/generate.py", 38, "by_popitem"),
            ("pkg/generate.py", 42, "by_in_place_or"),
            ("pkg/generate.py", 59, "by_alias"),
            ("pkg/generate.py", 63, "by_imported_name"),
            ("pkg/generate.py", 82, "rebinds_the_mapping"),
            ("tests/test_env.py", 6, "test_setenv"),
            ("tests/test_env.py", 10, "test_delenv"),
            ("tests/test_env.py", 14, "test_setenv_other"),
            ("tests/test_env.py", 18, "test_setitem"),
            ("tests/test_env.py", 22, "test_patch_dict"),
            ("tests/test_env.py", 27, "test_patch_dict_by_name"),
            ("tests/test_env.py", 36, "test_decorated_object"),
            ("tests/test_env.py", 41, "test_decorated_by_name"),
        ]
    );
    // Tests allowed: only the code writes.
    let allowing = owners.replace("[\"pkg.cli.main\"]", "[\"pkg.cli.main\", \"tests.*\"]");
    let found = reports("env_write_owners_tests", "\"MUT201\"", &allowing, &tree);
    assert!(found.iter().all(|(path, ..)| path == "pkg/generate.py"));
    assert_eq!(found.len(), 13);
}

#[test]
fn a_keyed_os_environ_target_counts_the_writes_of_its_key() {
    let owners = "[[tool.heki.write-owners]]\nname = \"env\"\ntargets = ['os.environ[\"A\"]']\nallowed-writers = [\"pkg.cli.main\"]\n";
    let tree = [
        ("pkg/generate.py", GENERATE),
        ("tests/__init__.py", ""),
        ("tests/test_env.py", TESTS),
    ];
    let found = reports("env_write_owners_key", "\"MUT201\"", owners, &tree);
    assert_eq!(
        writers(&found),
        [
            ("pkg/generate.py", 6, "by_item"),
            ("pkg/generate.py", 14, "by_delete"),
            ("pkg/generate.py", 26, "by_pop"),
            ("pkg/generate.py", 30, "by_setdefault"),
            ("tests/test_env.py", 6, "test_setenv"),
            ("tests/test_env.py", 10, "test_delenv"),
            ("tests/test_env.py", 18, "test_setitem"),
        ]
    );
}

#[test]
fn writes_environment_in_test_scopes_sees_monkeypatch() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"tests.*\"]\nforbid = [\"writes-environment-variables\"]\n";
    let tree = [("tests/__init__.py", ""), ("tests/test_env.py", TESTS)];
    let found = reports("env_writes_tests", "\"EFF201\"", boundary, &tree);
    let messages: Vec<(u64, &str)> = found.iter().map(|(_, l, _, m)| (*l, m.as_str())).collect();
    let says = |f: &str, what: &str| {
        format!(
            "`{f}` writes the environment (changes `{what}`), which effect boundary `env` forbids"
        )
    };
    let expected = [
        (6, says("test_setenv", "os.environ[\"A\"]")),
        (10, says("test_delenv", "os.environ[\"A\"]")),
        (14, says("test_setenv_other", "os.environ[\"OTHER\"]")),
        (18, says("test_setitem", "os.environ[\"A\"]")),
        (22, says("test_patch_dict", "os.environ")),
        (27, says("test_patch_dict_by_name", "os.environ")),
        (36, says("test_decorated_object", "os.environ")),
        (41, says("test_decorated_by_name", "os.environ")),
    ];
    let expected: Vec<(u64, &str)> = expected.iter().map(|(l, m)| (*l, m.as_str())).collect();
    assert_eq!(messages, expected);
}
