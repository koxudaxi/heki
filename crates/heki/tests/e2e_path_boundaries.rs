//! Path boundaries (`EFF202`), end to end through the real binary: a read, copy, or listing whose
//! path is built from a constant path below a root, placed through module constants, imports,
//! locals, loops over displays, unpacking, and the path operators; the result of a sanitizer may
//! be read and not listed; a path heki cannot place is reported only under
//! `unresolved = "report"`.

mod common;

use common::Project;
use serde_json::Value;

/// A module body is in the scopes a pattern naming its module gives, and out of them when
/// `exempt-scopes` names the module.
#[test]
fn a_module_body_is_judged_with_its_module() {
    let test = "from tests.conftest import EXPECTED\n\nTEXT = (EXPECTED / \"a.txt\").read_text()\n";
    let found = reports("path_module_body", "", test);
    assert_eq!(lines(&found), [3], "{found:?}");
    let exempt = "exempt-scopes = [\"tests.test_a\"]\n";
    let found = reports("path_module_body_exempt", exempt, test);
    assert_eq!(found, []);
}

const CONFTEST: &str = r#"from pathlib import Path

DATA = Path(__file__).parent / "data"
EXPECTED = DATA / "expected"


def stored_expected(name: str) -> Path:
    return EXPECTED / name
"#;

/// Line and message of each `EFF202` report of `test` (`tests/test_a.py`, beside the conftest
/// above) under one boundary with the keys `boundary`.
fn reports(name: &str, boundary: &str, test: &str) -> Vec<(u64, String)> {
    reports_of(&project(name, boundary, test))
}

/// The project [`reports`] checks, for a test that adds modules to it.
fn project(name: &str, boundary: &str, test: &str) -> Project {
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
    p
}

/// Line and message of each `EFF202` report of `tests/test_a.py` in `p`.
fn reports_of(p: &Project) -> Vec<(u64, String)> {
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
        (
            "roots = [\"data\"]\nforbid = [\"read\"]\nunresolved = \"always\"",
            "unknown `unresolved` value `always` in path-boundaries `b`",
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

#[test]
fn module_attributes_branches_and_operands_that_replace_the_path() {
    let test = r#"from pathlib import Path

from tests import conftest
from tests.conftest import DATA, EXPECTED, stored_expected

SUB = "b"


def test_f(flag: bool, name: str):
    (conftest.EXPECTED / "a.txt").read_text()
    if flag:
        p = EXPECTED / SUB
    else:
        p = EXPECTED / SUB / "x.txt"
    p.read_text()
    (EXPECTED / "a.txt").with_name(name).read_text()
    list((DATA / stored_expected("d")).iterdir())
    (DATA / stored_expected("a.txt")).read_text()
    here = __file__ if flag else __file__
    (EXPECTED / here).read_text()
    (EXPECTED / "a.txt").read_text()  # heki: ignore[EFF202]
"#;
    let found = reports("path_attributes", "", test);
    assert_eq!(lines(&found), [10, 15, 16, 17], "{found:?}");
    let says = |i: usize, text: &str| assert!(found[i].1.contains(text), "{found:?}");
    says(0, "the file of `tests.conftest` / `../data/expected/a.txt`");
    says(1, "the file of `tests.conftest` / `../data/expected/b/*`");
    says(
        2,
        "the file of `tests.conftest` / `../data/expected/a.txt/../*`",
    );
    says(3, "lists the result of a sanitizer");
}

#[test]
fn bases_and_modes_heki_cannot_place() {
    let test = r#"import os
from importlib.resources import files
from pathlib import Path

from tests.conftest import EXPECTED

MODE = "r"
FD = 3
LAST = 1


def test_g(name: str, raw: bytes, paths: list[Path]):
    open(EXPECTED / "a.txt", MODE).read()
    open(FD).read()
    open(str(raw, "utf-8")).read()
    open(os.path.join(files("tests"), "data", "a.txt")).read()
    for p in paths:
        p.read_text()
    parts = (EXPECTED / "a.txt", EXPECTED / "b.txt")
    parts[LAST].read_text()
    (EXPECTED / name).with_suffix(".txt").read_text()
    Path(__file__).parent.parent.parent.joinpath("x").read_text()
    open(os.path.join(EXPECTED, os.path.join("a", __file__))).read()
"#;
    assert_eq!(reports("path_unplaced_ignored", "", test), []);
    let found = reports("path_unplaced", "unresolved = \"report\"\n", test);
    assert_eq!(lines(&found), [13, 14, 15, 16, 18, 20, 21], "{found:?}");
    assert!(
        found.iter().all(|(_, m)| m.contains("cannot place")),
        "{found:?}"
    );
    assert!(
        found[3]
            .1
            .contains("the result of `importlib.resources.files` / `data/a.txt`")
            && found[6]
                .1
                .contains("the file of `tests.conftest` / `../data/expected/*/../*`"),
        "{found:?}"
    );
}

#[test]
fn a_constant_another_module_rebinds_is_not_placed() {
    let test = r#"from tests.conftest import DATA, EXPECTED


def test_h():
    (DATA / "expected" / "a.txt").read_text()
    (EXPECTED / "a.txt").read_text()
"#;
    assert_eq!(lines(&reports("path_not_rebound", "", test)), [5, 6]);
    let p = project("path_rebound", "", test);
    p.write(
        "tests/other.py",
        "from pathlib import Path\n\nfrom tests import conftest\n\nconftest.DATA = Path(\"elsewhere\")\n",
    );
    assert_eq!(lines(&reports_of(&p)), [6]);
    // A module that is no test module rebinds it for every reader.
    let p = project("path_rebound_in_production", "", test);
    p.write(
        "tools/regenerate.py",
        "from pathlib import Path\n\nfrom tests import conftest\n\nconftest.DATA = Path(\"elsewhere\")\n",
    );
    assert_eq!(lines(&reports_of(&p)), [6]);
}

#[test]
fn constants_built_past_the_hop_bound_are_not_placed() {
    let test = r#"from tests import c8, c9


def test_i():
    open(c8.B8)
    open(c9.B9)
"#;
    let p = project("path_constant_hops", "", test);
    p.write(
        "tests/c0.py",
        "from pathlib import Path\n\nB0 = Path(__file__).parent / \"data\" / \"expected\"\n",
    );
    for i in 1..=9 {
        let below = i - 1;
        p.write(
            &format!("tests/c{i}.py"),
            &format!("from tests.c{below} import B{below}\n\nB{i} = B{below} / \"s{i}\"\n"),
        );
    }
    let found = reports_of(&p);
    assert_eq!(lines(&found), [5], "{found:?}");
    assert!(
        found[0]
            .1
            .contains("the file of `tests.c0` / `../data/expected/s1/s2/s3/s4/s5/s6/s7/s8`"),
        "{found:?}"
    );
}
