//! Path boundaries (`EFF202`), end to end through the real binary: a read, copy, or listing whose
//! path is built from a constant path below a root, placed through module constants, imports,
//! locals, loops over displays, unpacking, and the path operators; the result of a sanitizer may
//! be read and not listed; a path heki cannot place is reported only under
//! `unresolved = "report"`.

mod common;

use common::Project;
use serde_json::Value;

const CONFTEST: &str = r#"from pathlib import Path

DATA = Path(__file__).parent / "data"
EXPECTED = DATA / "expected"


def stored_expected(name: str) -> Path:
    return EXPECTED / name
"#;

/// Line and message of each `EFF202` report of `test` (`tests/test_a.py`, beside the conftest
/// above) under one boundary with the keys `boundary`.
fn reports(name: &str, boundary: &str, test: &str) -> Vec<(u64, String)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.path-boundaries]]\nname = \"expected\"\nroots = [\"tests/data/expected\"]\nscopes = [\"tests.test_a.*\"]\nforbid = [\"read\", \"copy\", \"list\"]\nsanitizers = [\"tests.conftest.stored_expected\"]\n{boundary}"
        ),
    )
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", CONFTEST)
    .write("tests/test_a.py", test);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF202")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn lines(found: &[(u64, String)]) -> Vec<u64> {
    found.iter().map(|(l, _)| *l).collect()
}

#[test]
fn the_shapes_of_the_issue() {
    let test = r#"from pathlib import Path

from tests.conftest import stored_expected

EXPECTED = Path(__file__).parent / "data" / "expected"


def test_a():
    (EXPECTED / "a.txt").read_text()
    stored_expected("a.txt").read_text()
    list(stored_expected("d").glob("*"))
"#;
    let found = reports("path_issue", "", test);
    assert_eq!(lines(&found), [9, 11], "{found:?}");
    assert!(
        found[0]
            .1
            .contains("`pathlib.Path.read_text` reads a path below the root `tests/data/expected`")
            && found[0]
                .1
                .contains("the file of `tests.test_a` / `../data/expected/a.txt`"),
        "{found:?}"
    );
    assert!(
        found[1].1.contains("lists the result of a sanitizer"),
        "{found:?}"
    );
}

#[test]
fn constants_of_another_module_locals_and_operators() {
    let test = r#"import os
import shutil
from pathlib import Path

from tests.conftest import DATA, EXPECTED


def test_b(tmp_path):
    here = EXPECTED
    open(here / "a.txt").read()
    open(here / "a.txt", "w").write("x")
    shutil.copy(str(EXPECTED / "a.txt"), tmp_path)
    os.listdir(os.path.join(DATA, "expected"))
    (DATA / "other" / "x.txt").read_text()
    (EXPECTED / "a.txt").with_suffix(".json").resolve().read_bytes()
    (DATA / "expected").joinpath("sub", "x.txt").open().read()
    (EXPECTED / "..").iterdir()
"#;
    let found = reports("path_operators", "", test);
    assert_eq!(lines(&found), [10, 12, 13, 15, 16], "{found:?}");
}

#[test]
fn imported_bases_text_and_name_changes() {
    let test = r#"import os
from pathlib import Path

from tests import conftest
from tests.conftest import DATA, EXPECTED

MINE = DATA / "expected" / "m.txt"
THEIRS = conftest.DATA / "expected" / "t.txt"
HERE = os.path.dirname(__file__)
LEAF = "tests/data/expected/z.txt"
SUFFIX = "/s.txt"


def test_d():
    open(MINE)
    open(THEIRS)
    open(os.path.join(HERE, "data", "expected", "j.txt"))
    open(str(EXPECTED) + "/c.txt")
    open(str(EXPECTED) + ".bak")
    (EXPECTED / "a").with_name("b.txt").read_text()
    (EXPECTED / "a").with_suffix(".txt").read_text()
    (EXPECTED / "/etc/passwd").read_text()
    parts = ("a.txt", "b.txt")
    (EXPECTED / parts[-1]).read_text()
    open(str(EXPECTED) + SUFFIX)
    open(LEAF)
    open(Path())
    EXPECTED.parent.with_suffix(".x").read_text()
"#;
    let found = reports("path_imported_bases", "", test);
    assert_eq!(lines(&found), [15, 16, 17, 18, 20, 21, 24, 25], "{found:?}");
    assert!(
        found[0]
            .1
            .contains("the file of `tests.conftest` / `../data/expected/m.txt`")
            && found[1]
                .1
                .contains("the file of `tests.conftest` / `../data/expected/t.txt`"),
        "{found:?}"
    );
}

#[test]
fn loops_unpacking_and_unknown_names() {
    let test = r#"from tests.conftest import DATA, EXPECTED


def test_c(name: str):
    for leaf in ("a.txt", "b.txt"):
        (EXPECTED / leaf).read_text()
    first, second = EXPECTED / "a.txt", DATA / "other.txt"
    first.read_text()
    second.read_text()
    (EXPECTED / name).read_text()
    for p in (EXPECTED / "a.txt", DATA / "other.txt"):
        p.read_text()
"#;
    let found = reports("path_loops", "", test);
    assert_eq!(lines(&found), [6, 8, 10], "{found:?}");
}

#[test]
fn unresolved_paths_only_under_report() {
    let test = r#"from pathlib import Path

from tests.conftest import EXPECTED


def test_d(path, mode, flag):
    Path(path).read_text()
    open(EXPECTED / "a.txt", mode).read()
    Path("tests/data/expected/a.txt").read_text()
    p = EXPECTED / "a.txt"
    while flag:
        p = p / "x"
    p.read_text()
    open(EXPECTED / ".." / "other.txt", mode).read()
"#;
    assert_eq!(reports("path_unresolved_ignored", "", test), []);
    let found = reports("path_unresolved", "unresolved = \"report\"\n", test);
    assert_eq!(lines(&found), [7, 8, 9, 13], "{found:?}");
    assert!(
        found.iter().all(|(_, m)| m.contains("cannot place")),
        "{found:?}"
    );
}

#[test]
fn exempt_scopes_and_forbidden_operations() {
    let test = r#"import shutil

from tests.conftest import EXPECTED


def test_e(tmp_path):
    (EXPECTED / "a.txt").read_text()
    shutil.copytree(EXPECTED, tmp_path)


def helper():
    (EXPECTED / "a.txt").read_text()
"#;
    let found = reports(
        "path_exempt",
        "exempt-scopes = [\"tests.test_a.helper\"]\n",
        test,
    );
    assert_eq!(lines(&found), [7, 8], "{found:?}");
    let p = Project::new("path_copy_only");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.path-boundaries]]\nroots = [\"tests/data/expected\"]\nscopes = [\"tests.*\"]\nforbid = [\"copy\"]\n",
    )
    .write("tests/__init__.py", "")
    .write("tests/conftest.py", CONFTEST)
    .write("tests/test_a.py", test);
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let copies: Vec<u64> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF202")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(copies, [8], "{stdout}");
}

#[test]
fn invalid_entries_are_configuration_errors() {
    for (keys, said) in [
        (
            "roots = [\"data\"]\nforbid = [\"write\"]",
            "invalid `forbid` entry `write`",
        ),
        (
            "roots = [\"../outside\"]\nforbid = [\"read\"]",
            "invalid `roots` entry `../outside`",
        ),
    ] {
        let p = Project::new("path_invalid");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.path-boundaries]]\nname = \"b\"\nscopes = [\"pkg.*\"]\n{keys}\n"
            ),
        )
        .write("pkg/__init__.py", "");
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains(said), "{stderr}");
    }
}
