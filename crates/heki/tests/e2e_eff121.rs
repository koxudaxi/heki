//! `EFF121` (`input-error-escapes-entry`) end to end: a catalog call raising on input from
//! outside whose exception no `except` takes on the way up to an entry point. The request's toy
//! (a console script, reports at the failing calls, the exit status note), then one shape per
//! premise that gives no report: no catalog row, constant arguments, a clause taking the class,
//! a clause heki cannot decide, a project `raise`, no entry point, a module body outside its
//! `__main__` block, test code; then the entries the `__main__` block and
//! `lint.exceptions.entries` add.

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str = r#"[project]
name = "pkg"
version = "0"
requires-python = ">=3.11"

[project.scripts]
pkg = "pkg.cli:main"
"#;

/// The request's toy (request 47-2), as written.
const TOY: &str = r#""""Request 47-2: a failure of user input that escapes the console script as a traceback."""

from __future__ import annotations

import json
import sys
import tomllib
from pathlib import Path


class AppError(Exception):
    """The errors main() prints as a message."""


def load_config(path: Path) -> dict[str, object]:
    return tomllib.loads(path.read_text(encoding="utf-8"))  # TOMLDecodeError, OSError (#6844, #5803)


def config_path(value: str) -> Path:
    return Path(value).expanduser()  # RuntimeError for ~nouser (#6027)


def encoded(text: str, encoding: str) -> bytes:
    return text.encode(encoding)  # UnicodeEncodeError, LookupError (#4556)


def interval(value: str) -> float:
    return float(value)  # ValueError


def load_config_fine(path: Path) -> dict[str, object]:
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        msg = f"cannot read {path}: {exc}"
        raise AppError(msg) from exc


def defaults() -> dict[str, object]:
    return json.loads('{"strict": false}')  # no report: a constant cannot fail


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    try:
        config = load_config(Path(args[0]))  # report: TOMLDecodeError, OSError escape main
        target = config_path(args[1])  # report: RuntimeError escapes main
        data = encoded(args[2], args[3])  # report: UnicodeEncodeError, LookupError escape main
        delay = interval(args[4])  # report: ValueError escapes main
        fine = load_config_fine(Path(args[0]))  # no report: converted to AppError
        base = defaults()  # no report
    except AppError as exc:
        print(exc, file=sys.stderr)
        return 1
    print(config, target, data, delay, fine, base)
    return 0


if __name__ == "__main__":
    sys.exit(main())
"#;

/// Each `EFF121` report as `path:line: message`.
fn reports(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF121", "."]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<String> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF121")
        .map(|d| {
            format!(
                "{}:{}: {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["message"].as_str().unwrap()
            )
        })
        .collect();
    out.sort();
    out
}

fn project(name: &str, pyproject: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject);
    p.write("pkg/__init__.py", "");
    for (rel, text) in files {
        p.write(rel, text);
    }
    p
}

#[test]
fn the_toy_reports_at_the_failing_calls() {
    let p = project("eff121_toy", PYPROJECT, &[("pkg/cli.py", TOY)]);
    // `float` has no catalog row yet (line 28), and `defaults` passes a constant (line 40). The
    // `except (OSError, tomllib.TOMLDecodeError)` of `load_config_fine` lets the
    // `UnicodeDecodeError` of a config file that is no UTF-8 through (line 33).
    let expected = [
        "pkg/cli.py:16: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError`, `UnicodeDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback (2 entry points reach it); the script `pkg` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/cli.py:16: `tomllib.loads` can raise `tomllib.TOMLDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback (2 entry points reach it); the script `pkg` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/cli.py:20: `pathlib.Path.expanduser` can raise `RuntimeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback (2 entry points reach it); the script `pkg` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/cli.py:24: `str.encode` can raise `LookupError`, `UnicodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback (2 entry points reach it); the script `pkg` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/cli.py:33: `pathlib.Path.read_text` can raise `UnicodeDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback (2 entry points reach it); the script `pkg` also exits with 1 for a result, so a traceback reads as that result",
    ];
    assert_eq!(reports(&p), expected);
}

/// One shape per premise, each keeping every other premise: none reports.
#[test]
fn each_premise_stripped_gives_no_report() {
    let cli = r#"import sys
import tomllib
from pathlib import Path

from third_party import ParseError


def no_row(value: str) -> str:
    return value.strip()


def constant() -> dict[str, object]:
    with open("/etc/app.toml", "rb") as handle:
        return tomllib.loads("a = 1") | {"file": handle}


def taken(text: str) -> dict[str, object]:
    try:
        return tomllib.loads(text)
    except ValueError:
        return {}


def undecided(text: str, errors: type[Exception]) -> dict[str, object]:
    try:
        return tomllib.loads(text)
    except errors:
        return {}


def own(text: str) -> None:
    if not text:
        raise ValueError(text)


def main() -> int:
    no_row(sys.argv[1])
    constant()
    taken(sys.argv[1])
    undecided(sys.argv[1], ParseError)
    own(sys.argv[1])
    return 0
"#;
    let unreached = r#"import tomllib


def helper(text: str) -> dict[str, object]:
    return tomllib.loads(text)


CONFIG = helper(open("x").read())

if __name__ == "__main__":
    print(CONFIG)
"#;
    let tested = r#"import tomllib

from pkg.cli import main


def test_main(text: str) -> None:
    tomllib.loads(text)
    main()
"#;
    let p = project(
        "eff121_premises",
        PYPROJECT,
        &[
            ("pkg/cli.py", cli),
            ("pkg/unreached.py", unreached),
            ("tests/test_cli.py", tested),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    // No entry point: the toy with no script declared and without its `__main__` block.
    let bare = "[project]\nname = \"pkg\"\nversion = \"0\"\n";
    let no_block = TOY.split("\nif __name__").next().unwrap();
    let p = project("eff121_no_entry", bare, &[("pkg/cli.py", no_block)]);
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// A `__main__` block is an entry (its calls only), and so is a function
/// `lint.exceptions.entries` lists; a handler of `Exception` takes everything.
#[test]
fn main_blocks_and_configured_entries() {
    let tool = r#"import sys
from pathlib import Path


def read(path: str) -> str:
    return Path(path).expanduser().read_text()


def safe(path: str) -> str:
    try:
        return read(path)
    except Exception as exc:
        print(exc, file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    print(read(sys.argv[1]))
    print(safe(sys.argv[1]))
"#;
    let api = r#"import json
import sys


def generate(text: str) -> object:
    return json.loads(text)


def run(text: str) -> object:
    if not text:
        sys.exit(1)
    return json.loads(text)


def stop(text: str) -> object:
    if not text:
        raise SystemExit(1)
    return json.loads(text)
"#;
    let bare = "[project]\nname = \"pkg\"\nversion = \"0\"\n";
    let files = [("pkg/tool.py", tool), ("pkg/api.py", api)];
    let p = project("eff121_entries", bare, &files);
    let without = reports(&p);
    let configured = format!(
        "{bare}\n[tool.heki.lint.exceptions]\nentries = [\"pkg.api:generate\", \"pkg.api:missing\", \"pkg.api:run\", \"pkg.api:stop\"]\n"
    );
    let p = project("eff121_configured", &configured, &files);
    let with = reports(&p);
    // The `__main__` block reaches `read` through its first call; `safe` takes `Exception`.
    // `pkg.api:missing` names no function: it is no entry and reaches nothing.
    let main_block = [
        "pkg/tool.py:6: `pathlib.Path.expanduser` can raise `RuntimeError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.tool` takes it: the program ends in a traceback",
        "pkg/tool.py:6: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError`, `UnicodeDecodeError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.tool` takes it: the program ends in a traceback",
    ];
    assert_eq!(without, main_block);
    let mut expected: Vec<&str> = vec![
        "pkg/api.py:12: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api:run` takes it: the program ends in a traceback; the entry `pkg.api:run` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/api.py:18: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api:stop` takes it: the program ends in a traceback; the entry `pkg.api:stop` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/api.py:6: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api:generate` takes it: the program ends in a traceback",
    ];
    expected.extend(main_block);
    assert_eq!(with, expected);
}

/// A script naming a function its package re-exports reaches that function, and a `__main__`
/// block keeps the calls it makes when the module body makes the same call before it.
#[test]
fn reexported_scripts_and_main_blocks_after_the_same_call() {
    let pyproject =
        "[project]\nname = \"pkg\"\nversion = \"0\"\n\n[project.scripts]\npkg = \"pkg:main\"\n";
    let cli =
        "import json\nimport sys\n\n\ndef main() -> None:\n    print(json.loads(sys.argv[1]))\n";
    let cmd = "import sys\nfrom pathlib import Path\n\n\ndef read(path: str) -> str:\n    return Path(path).read_text()\n\n\nDEFAULT = read(sys.argv[0])\n\n\nif __name__ == \"__main__\":\n    print(read(sys.argv[1]))\n";
    let files = [
        ("pkg/__init__.py", "from .cli import main\n"),
        ("pkg/cli.py", cli),
        ("pkg/cmd.py", cmd),
    ];
    let p = project("eff121_reexported", pyproject, &files);
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:6: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback",
            "pkg/cmd.py:6: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError`, `UnicodeDecodeError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.cmd` takes it: the program ends in a traceback",
        ]
    );
}
