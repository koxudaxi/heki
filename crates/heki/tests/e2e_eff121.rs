//! `EFF121` (`input-error-escapes-entry`) end to end: a catalog call raising on input from
//! outside whose exception no `except` takes on the way up to an entry point. The request's toy
//! (a console script, reports at the failing calls, the exit status note), then one shape per
//! premise that gives no report: no catalog row, constant arguments, a clause taking the class,
//! a clause heki cannot decide, a project `raise`, no entry point, a module body outside its
//! `__main__` block, test code; then the entries the `__main__` block and
//! `lint.exceptions.entries` add, and the `with` statements between a call and the clauses
//! around them.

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
        "{bare}\n[tool.heki.lint.exceptions]\nentries = [\"pkg.api.generate\", \"pkg.api.missing\", \"pkg.api.run\", \"pkg.api.stop\"]\n"
    );
    let p = project("eff121_configured", &configured, &files);
    let with = reports(&p);
    // The `__main__` block reaches `read` through its first call; `safe` takes `Exception`.
    // `pkg.api.missing` names no function: it is no entry and reaches nothing.
    let main_block = [
        "pkg/tool.py:6: `pathlib.Path.expanduser` can raise `RuntimeError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.tool` takes it: the program ends in a traceback",
        "pkg/tool.py:6: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError`, `UnicodeDecodeError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.tool` takes it: the program ends in a traceback",
    ];
    assert_eq!(without, main_block);
    let mut expected: Vec<&str> = vec![
        "pkg/api.py:12: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api.run` takes it: the program ends in a traceback; the entry `pkg.api.run` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/api.py:18: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api.stop` takes it: the program ends in a traceback; the entry `pkg.api.stop` also exits with 1 for a result, so a traceback reads as that result",
        "pkg/api.py:6: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the entry `pkg.api.generate` takes it: the program ends in a traceback",
    ];
    expected.extend(main_block);
    assert_eq!(with, expected);
    // The colon form, which named the same functions, is an error naming the dotted name of each
    // entry, a function nested in another too.
    let colon = format!(
        "{bare}\n[tool.heki.lint.exceptions]\nentries = [\"pkg.api:generate\", \"pkg.api:make.<locals>.handle\"]\n"
    );
    let p = project("eff121_colon", &colon, &files);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
    for written in [
        "`pkg.api:generate` -> `pkg.api.generate`",
        "`pkg.api:make.<locals>.handle` -> `pkg.api.make.<locals>.handle`",
    ] {
        assert!(stderr.contains(written), "{stderr}");
    }
}

/// A `with` statement lets an exception through to the clauses of the `try` around it, nested
/// and of any manager, a parameter included. A `contextlib.suppress` manager takes its classes
/// (imported by name or read off the module), and one whose classes come from a `*` argument
/// may take any. A `with` with no `try` around it still lets the exception out.
#[test]
fn with_statements_between_the_call_and_the_clauses() {
    let entries = [
        "run",
        "run_nested",
        "run_held",
        "run_given",
        "run_suppressed",
        "run_by_module",
        "run_starred",
        "run_bare",
    ];
    let pyproject = format!(
        "[project]\nname = \"pkg\"\nversion = \"0\"\n\n[tool.heki.lint.exceptions]\nentries = [{}]\n",
        (entries.iter())
            .map(|e| format!("\"pkg.cli.{e}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let cli = r#"import contextlib
import sys
import threading
from contextlib import nullcontext, suppress
from pathlib import Path

LOCK = threading.Lock()


def load(path: str, encoding: str) -> str:
    return Path(path).read_bytes().decode(encoding)


def read_nested(path: str) -> str:
    return Path(path).read_text()


def read_held(path: str) -> str:
    return Path(path).read_text()


def read_given(path: str) -> str:
    return Path(path).read_text()


def read_suppressed(path: str) -> str:
    return Path(path).read_text()


def read_by_module(path: str) -> str:
    return Path(path).read_text()


def read_starred(path: str) -> str:
    return Path(path).read_text()


def read_bare(path: str) -> str:
    return Path(path).read_text()


def run(argv: list[str]) -> int:
    try:
        with open(argv[2], "w") as out:
            out.write(load(argv[0], argv[1]))
    except Exception as e:
        print(e, file=sys.stderr)
        return 2
    return 0


def run_nested(argv: list[str]) -> str:
    try:
        with nullcontext(), open(argv[1]) as log:
            with LOCK:
                return read_nested(argv[0]) + log.read()
    except OSError:
        return ""


def run_held(path: str) -> str:
    try:
        with LOCK:
            return read_held(path)
    except (OSError, ValueError):
        return ""


def run_given(path: str, scope: contextlib.AbstractContextManager[None]) -> str:
    try:
        with scope:
            return read_given(path)
    except Exception:
        return ""


def run_suppressed(path: str) -> str:
    with suppress(OSError):
        return read_suppressed(path)
    return ""


def run_by_module(path: str) -> str:
    with contextlib.suppress(ValueError):
        return read_by_module(path)
    return ""


def run_starred(path: str, errors: tuple[type[Exception], ...]) -> str:
    with suppress(*errors):
        return read_starred(path)
    return ""


def run_bare(path: str) -> str:
    with nullcontext():
        return read_bare(path)
"#;
    let p = project("eff121_with", &pyproject, &[("pkg/cli.py", cli)]);
    // `run` and `run_held` take every class, `run_given` takes `Exception` around a manager it is
    // given, and `suppress(*errors)` may take any class. `except OSError` and `suppress(OSError)`
    // leave the `UnicodeDecodeError`, `suppress(ValueError)` takes only it.
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:15: `pathlib.Path.read_text` can raise `UnicodeDecodeError` on input from outside, and no `except` on the way from the entry `pkg.cli.run_nested` takes it: the program ends in a traceback",
            "pkg/cli.py:27: `pathlib.Path.read_text` can raise `UnicodeDecodeError` on input from outside, and no `except` on the way from the entry `pkg.cli.run_suppressed` takes it: the program ends in a traceback",
            "pkg/cli.py:31: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError` on input from outside, and no `except` on the way from the entry `pkg.cli.run_by_module` takes it: the program ends in a traceback",
            "pkg/cli.py:39: `pathlib.Path.read_text` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError`, `UnicodeDecodeError` on input from outside, and no `except` on the way from the entry `pkg.cli.run_bare` takes it: the program ends in a traceback",
        ]
    );
}

/// A clause that raises its exception again by another name hands it on: stored and raised
/// after a loop of attempts, or through `with_traceback`. A `contextlib.suppress` given a tuple
/// of classes takes those classes.
#[test]
fn clauses_raising_their_exception_by_another_name() {
    let cli = r#"import json
import sys
from contextlib import suppress
from pathlib import Path


def stored(path: str) -> object:
    for _ in range(3):
        try:
            with Path(path).open() as stream:
                return json.loads(stream.read())
        except ValueError as exc:
            last_error = exc
    raise last_error


def traced(text: str) -> object:
    try:
        with suppress(KeyError):
            return json.loads(text)
    except ValueError as exc:
        raise exc.with_traceback(None) from None


def grouped(text: str) -> object:
    with suppress((KeyError, IndexError)):
        return json.loads(text)["items"][0]
    return None


def fail(error: Exception) -> None:
    raise error


def main() -> int:
    stored(sys.argv[1])
    traced(sys.argv[2])
    grouped(sys.argv[3])
    return 0
"#;
    let p = project("eff121_handed_on", PYPROJECT, &[("pkg/cli.py", cli)]);
    // `except ValueError` takes the `json.JSONDecodeError` of `stored` and `traced` but hands
    // it on, and `suppress((KeyError, IndexError))` does not take it.
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:10: `pathlib.Path.open` can raise `FileNotFoundError`, `IsADirectoryError`, `PermissionError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback",
            "pkg/cli.py:11: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback",
            "pkg/cli.py:20: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback",
            "pkg/cli.py:27: `json.loads` can raise `json.JSONDecodeError` on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback",
        ]
    );
}

/// `LookupError` of `encode` and `decode` needs an unknown `encoding` or `errors`: only those
/// arguments make the row count, by position or by keyword, and a missing one is the default.
/// The `UnicodeError` row keeps counting the receiver. (A class is reported at four calls at
/// most, so the shapes are split over two modules.)
#[test]
fn encoding_arguments_cause_the_lookup_error() {
    let decode = r#"import sys


def default(data: bytes) -> str:
    return data.decode()


def literal(data: bytes) -> str:
    return data.decode("utf-8", "replace")


def given(data: bytes, name: str) -> str:
    return data.decode(name)


def main() -> int:
    default(b"x")
    literal(b"x")
    given(b"x", sys.argv[1])
    return 0
"#;
    let encode = r#"import sys


def keyword(text: str, handler: str) -> bytes:
    return text.encode(errors=handler)


def spread(text: str, args: list[str]) -> bytes:
    return text.encode(*args)


def positional(text: str, name: str) -> bytes:
    return text.encode(name)


def unbound(handler: str) -> bytes:
    return str.encode("caf\u00e9", "ascii", handler)


def main() -> int:
    keyword(sys.argv[1], sys.argv[2])
    spread(sys.argv[1], sys.argv[2:])
    positional(sys.argv[1], sys.argv[2])
    unbound(sys.argv[2])
    return 0
"#;
    let tail = " on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback";
    let line = |n: u32, what: &str| format!("pkg/cli.py:{n}: {what}{tail}");
    let p = project("eff121_decode", PYPROJECT, &[("pkg/cli.py", decode)]);
    let mut expected = vec![
        line(5, "`bytes.decode` can raise `UnicodeError`"),
        line(9, "`bytes.decode` can raise `UnicodeError`"),
        line(13, "`bytes.decode` can raise `LookupError`, `UnicodeError`"),
    ];
    expected.sort();
    assert_eq!(reports(&p), expected);
    let p = project("eff121_encode", PYPROJECT, &[("pkg/cli.py", encode)]);
    let mut expected = vec![
        line(5, "`str.encode` can raise `LookupError`, `UnicodeError`"),
        line(9, "`str.encode` can raise `LookupError`, `UnicodeError`"),
        line(13, "`str.encode` can raise `LookupError`, `UnicodeError`"),
        line(17, "`str.encode` can raise `LookupError`, `UnicodeError`"),
    ];
    expected.sort();
    assert_eq!(reports(&p), expected);
}

/// A flag the call is given as the constant `True` rules its class out (`ignore_errors` all three,
/// `missing_ok` the `FileNotFoundError`); the call without the flag, with a flag that is `False` or
/// no constant, and with a `**kwargs` that may carry it keeps its report. A function keeps four
/// ways per class, so each group of calls is a project of its own: `main` holds them from line 7.
#[test]
fn constant_flags_rule_their_exceptions_out() {
    let tail = " on input from outside, and no `except` on the way from the script `pkg` takes it: the program ends in a traceback";
    let all = "`FileNotFoundError`, `OSError`, `PermissionError`";
    let rmtree = format!("`shutil.rmtree` can raise {all}");
    let unlink = format!("`pathlib.Path.unlink` can raise {all}");
    let narrowed = "`pathlib.Path.unlink` can raise `OSError`, `PermissionError`".to_owned();
    let run = |name: &str, calls: [&str; 3], expected: Vec<(u32, &String)>| {
        let body: String = (calls.iter()).map(|c| format!("    {c}\n")).collect();
        let src = format!(
            "import shutil\nimport sys\nfrom pathlib import Path\n\n\ndef main() -> int:\n{body}    return 0\n"
        );
        let p = project(name, PYPROJECT, &[("pkg/cli.py", &src)]);
        let mut want: Vec<String> = (expected.iter())
            .map(|(n, what)| format!("pkg/cli.py:{n}: {what}{tail}"))
            .collect();
        want.sort();
        assert_eq!(reports(&p), want, "{name}");
    };
    run(
        "eff121_flag_true",
        [
            "shutil.rmtree(sys.argv[1], ignore_errors=True)",
            "shutil.rmtree(sys.argv[1], True)",
            "shutil.rmtree(sys.argv[1])",
        ],
        vec![(9, &rmtree)],
    );
    run(
        "eff121_flag_other",
        [
            "shutil.rmtree(sys.argv[1], ignore_errors=False)",
            "shutil.rmtree(sys.argv[1], ignore_errors=sys.argv[2] == 'x')",
            "shutil.rmtree(sys.argv[1], **{})",
        ],
        vec![(7, &rmtree), (8, &rmtree), (9, &rmtree)],
    );
    run(
        "eff121_flag_unlink",
        [
            "Path(sys.argv[1]).unlink(missing_ok=True)",
            "Path(sys.argv[1]).unlink(missing_ok=False)",
            "Path(sys.argv[1]).unlink()",
        ],
        vec![(7, &narrowed), (8, &unlink), (9, &unlink)],
    );
}

/// A function keeps at most four ways per exception class and kind of origin, so the project's own
/// `raise` statements of a class never push out the library calls that raise it (the issue's toy
/// with two raises, its control with one, and four raises beside one call under a handler that
/// does not take the class).
#[test]
fn project_raises_of_a_class_do_not_hide_library_origins() {
    let extract = r#"import sys
from pathlib import Path


def write(dest):
    return Path(dest).expanduser().absolute()


def main(argv):
    from .sess import Session
    source = Path(argv[0]).expanduser().resolve()
    with Session() as session:
        session.open(str(source))
    write(argv[1])
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
"#;
    let sess = |raises: &str| {
        format!(
            r#"class Session:
    def __init__(self):
        self.count = 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return None

    def open(self, path):
{raises}        self.count += 1
        return path
"#
        )
    };
    let budget = "        if self.count > 3:\n            raise RuntimeError(\"budget\")\n";
    let empty = "        if not path:\n            raise RuntimeError(\"empty\")\n";
    let bare = "[project]\nname = \"pkg\"\nversion = \"0\"\n";
    let from_main = "no `except` on the way from the `__main__` block of `pkg.extract` takes it: the program ends in a traceback";
    let expected = [
        format!(
            "pkg/extract.py:11: `pathlib.Path.expanduser` can raise `RuntimeError` on input from outside, and {from_main}"
        ),
        format!(
            "pkg/extract.py:11: `pathlib.Path.resolve` can raise `RuntimeError` on input from outside, and {from_main}"
        ),
        format!(
            "pkg/extract.py:6: `pathlib.Path.expanduser` can raise `RuntimeError` on input from outside, and {from_main}"
        ),
    ];
    for (name, raises) in [
        ("eff121_ways_one_raise", budget.to_owned()),
        ("eff121_ways_two_raises", format!("{budget}{empty}")),
    ] {
        let sess = sess(&raises);
        let files = [("pkg/extract.py", extract), ("pkg/sess.py", sess.as_str())];
        let p = project(name, bare, &files);
        assert_eq!(reports(&p), expected, "{name}");
    }

    let deploy = r#"import sys
from pathlib import Path


def deploy(root):
    if not root.is_dir():
        raise FileNotFoundError(root)
    if not (root / "bin").is_dir():
        raise FileNotFoundError("bin")
    if not (root / "lib").is_dir():
        raise FileNotFoundError("lib")
    if not (root / "etc").is_dir():
        raise FileNotFoundError("etc")
    try:
        with open(root / "VERSION") as f:
            print(f.read())
    except (IsADirectoryError, PermissionError):
        print("Unreadable version")


if __name__ == "__main__":
    deploy(Path(sys.argv[1]))
"#;
    let p = project(
        "eff121_ways_four_raises",
        bare,
        &[("pkg/deploy.py", deploy)],
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/deploy.py:15: `open` can raise `FileNotFoundError` on input from outside, and no `except` on the way from the `__main__` block of `pkg.deploy` takes it: the program ends in a traceback"
        ]
    );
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
