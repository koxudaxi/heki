//! `EFF124` (`retry-repeats-effects`) end to end: a second attempt of a call over the
//! same input that repeats what the first attempt changed before it raised. The issue's toy with
//! one shape per case (a handler retry, a redo, a retry loop, module globals, an argument, the
//! receiver, managers that silence one channel of the output, which heki does not tell apart),
//! the shapes that give no report (another input, a fresh object per attempt, a clause whose
//! classes heki cannot tell, a new list built from the input, a loop clause leaving the loop, a
//! retry loop unpacking its arguments, a second call on both outcomes of the test, a first
//! result read through another join or by a call), and the request's toy, where an object constructed per attempt holds the shared list through an
//! attribute, which the rule does not follow.

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str =
    "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.11\"\n";

/// The issue's toy, with the other shapes after it.
const WARNED: &str = r#"import contextlib
import io
import warnings


class Refused(Exception):
    pass


def parse(names: list[str], strict: bool = True) -> list[str]:
    out = []
    for name in names:
        if "-" in name:
            warnings.warn(f"renaming {name}")
            name = name.replace("-", "_")
        if strict and not name.isidentifier():
            raise Refused(name)
        out.append(name)
    return out


def load(names: list[str]) -> list[str]:
    try:
        return parse(names)
    except Refused:
        return parse(names, strict=False)


def redo(names: list[str]) -> list[str]:
    models = parse(names, strict=False)
    if any("." in model for model in models):
        models = parse([name.replace(".", "_") for name in names], strict=False)
    return models


def retry_loop(names: list[str]) -> list[str]:
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            continue
    return []


def quiet_load(names: list[str]) -> list[str]:
    try:
        return parse(names)
    except Refused:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            return parse(names, strict=False)


def parse_checked(names: list[str], strict: bool = True) -> list[str]:
    for name in names:
        if "-" in name:
            warnings.warn(f"renaming {name}")
    for name in names:
        if strict and not name.isidentifier():
            raise Refused(name)
    return names


def quiet_checked(names: list[str]) -> list[str]:
    try:
        return parse_checked(names)
    except Refused:
        with warnings.catch_warnings(action="ignore"):
            return parse_checked(names, strict=False)


def recorded(names: list[str]) -> list[str]:
    try:
        return parse(names)
    except Refused:
        with warnings.catch_warnings(record=True):
            return parse(names, strict=False)


def redirected(names: list[str]) -> list[str]:
    try:
        return parse(names)
    except Refused:
        with contextlib.redirect_stderr(io.StringIO()):
            return parse(names, strict=False)


def quiet_redo(names: list[str]) -> list[str]:
    models = parse(names, strict=False)
    if not models:
        with warnings.catch_warnings(action="ignore"):
            models = parse(names, strict=False)
    return models


def fallback(primary: list[str], secondary: list[str]) -> list[str]:
    try:
        return parse(primary)
    except Refused:
        return parse(secondary)


_seen: list[str] = []


def remember(names: list[str], strict: bool = True) -> None:
    for name in names:
        _seen.append(name)
        if strict and not name.isidentifier():
            raise Refused(name)


def remember_twice(names: list[str]) -> None:
    try:
        remember(names)
    except Refused:
        remember(names, strict=False)


def fill(names: list[str], into: list[str], strict: bool = True) -> None:
    for name in names:
        into.append(name)
        if strict and not name.isidentifier():
            raise Refused(name)


def fill_twice(names: list[str]) -> list[str]:
    into: list[str] = []
    try:
        fill(names, into)
    except ValueError:
        pass
    except Refused:
        fill(names, into, strict=False)
    return into


def fill_fresh(names: list[str]) -> list[str]:
    try:
        into: list[str] = []
        fill(names, into)
    except Refused:
        into = []
        fill(names, into, strict=False)
    return into


class Loader:
    def __init__(self) -> None:
        self.rows: list[str] = []

    def load(self, names: list[str], strict: bool = True) -> None:
        for name in names:
            self.rows.append(name)
            if strict and not name.isidentifier():
                raise Refused(name)

    def load_twice(self, names: list[str]) -> None:
        try:
            self.load(names)
        except Refused:
            self.load(names, strict=False)


_names: list[str] = []


def collect(names: list[str], strict: bool = True) -> list[str]:
    for name in names:
        if not name:
            raise ValueError("empty name")
        _names.append(name)
        if strict and not name.isidentifier():
            raise Refused(name)
    print(f"collected {len(names)} names")
    return names


def quiet_collect(names: list[str]) -> list[str]:
    try:
        return collect(names)
    except Refused:
        with contextlib.redirect_stdout(io.StringIO()):
            return collect(names, strict=False)


@contextlib.contextmanager
def logged(label: str):
    print(f"{label} started")
    yield
    print(f"{label} finished")


def logged_load(names: list[str]) -> list[str]:
    try:
        return parse(names)
    except Refused:
        with logged("retry"):
            return parse(names, strict=False)


def appended_load(names: list[str], log_path: str) -> list[str]:
    try:
        return parse(names)
    except Refused:
        with open(log_path, "a") as log:
            log.write("retrying without strict names\n")
            return parse(names, strict=False)


class Retrying:
    retry_on: tuple[type[Exception], ...] = (Refused,)

    def load(self, names: list[str]) -> list[str]:
        try:
            return parse(names)
        except self.retry_on:
            return parse(names, strict=False)


class Registry(dict[str, str]):
    def add_all(self, names: list[str], strict: bool = True) -> None:
        for name in names:
            self[name] = name
            if strict and not name.isidentifier():
                raise Refused(name)

    def add_twice(self, names: list[str]) -> None:
        try:
            self.add_all(names)
        except Refused:
            self.add_all(names, strict=False)


def sort_parse(names: list[str], strict: bool = True) -> list[str]:
    names.sort()
    for name in names:
        if strict and not name.isidentifier():
            raise Refused(name)
    return names


def load_cleaned(names: list[str]) -> list[str]:
    try:
        return sort_parse(names)
    except Refused:
        return sort_parse([name.replace("-", "_") for name in names], strict=False)


def retry_until_broken(names: list[str]) -> list[str]:
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            continue
        except ValueError:
            break
    return []


def retry_or_give_up(names: list[str]) -> list[str]:
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            break
    return []


def retry_unpacked(names: list[str], options: dict[str, bool]) -> list[str]:
    for attempt in range(3):
        try:
            return parse(names, **options)
        except Refused:
            continue
    return []


def logged_twice(names: list[str]) -> list[str]:
    models = parse(names, strict=False)
    if models:
        print("parsed")
    models = parse(names, strict=False)
    return models


def saved_twice(names: list[str], keep: bool) -> list[str]:
    models = parse(names, strict=False)
    saved = models if keep else None
    if not models:
        print(saved)
        models = parse(names, strict=False)
    return models


_kept: list[list[str]] = []


def save(models: list[str]) -> bool:
    _kept.append(models)
    return not models


def stored_twice(names: list[str]) -> list[str]:
    models = parse(names, strict=False)
    if save(models):
        models = parse(names, strict=False)
    return models
"#;

/// The request's toy (request 63-1), as written.
const ATTEMPTS: &str = r#""""63-1: a second attempt over one input repeats, or loses, what the first attempt did to state that outlives it.

dcg: #6926 (the stdout repair parses again and prints the late warnings twice), #6106 and #6311 (a parse again after a
failed parse is silenced and loses the warnings the failed parse never reached), #7127 (event analogue).
"""

from __future__ import annotations


class Refused(Exception):
    pass


class Parser:
    def __init__(self, diagnostics: list[str]) -> None:
        self.diagnostics = diagnostics  # outlives the parser: the run's diagnostics
        self.models: list[str] = []

    def parse(self, names: list[str], *, strict: bool = True, quiet: bool = False) -> list[str]:
        for name in names:
            if name.startswith("x-") and not quiet:
                self.diagnostics.append(f"{name} is an extension")  # early: before a raise
            if strict and name.endswith("?"):
                raise Refused(name)
            self.models.append(name.rstrip("?"))
        if not quiet:
            self.diagnostics.append(f"{len(self.models)} models")  # late: only past every raise
        return self.models

    def parse_checked(self, names: list[str], *, strict: bool = True, quiet: bool = False) -> list[str]:
        """Every diagnostic comes before the first raise."""
        if not quiet:
            self.diagnostics.extend(f"{name} is an extension" for name in names if name.startswith("x-"))
            self.diagnostics.append(f"{len(names)} names")
        for name in names:
            if strict and name.endswith("?"):
                raise Refused(name)
            self.models.append(name.rstrip("?"))
        return self.models


# ---- must report ----------------------------------------------------------------------------------------------


def retry_repeats(names: list[str]) -> list[str]:
    """REPORT (repeat): the failed attempt's early diagnostic stays, the retry appends it again."""
    diagnostics: list[str] = []
    try:
        Parser(diagnostics).parse(names)
    except Refused:
        Parser(diagnostics).parse(names, strict=False)
    return diagnostics


def retry_shared_parser(names: list[str]) -> list[str]:
    """REPORT (repeat): one parser for both attempts, so the models the failed attempt appended stay."""
    parser = Parser([])
    try:
        return parser.parse(names)
    except Refused:
        return parser.parse(names, strict=False)


def quiet_retry_loses(names: list[str]) -> list[str]:
    """REPORT (loss, #6106/#6311): the retry is silenced, but the late diagnostic lies past the raise."""
    diagnostics: list[str] = []
    try:
        Parser(diagnostics).parse(names)
    except Refused:
        Parser(diagnostics).parse(names, strict=False, quiet=True)
    return diagnostics


def repair_repeats(names: list[str]) -> list[str]:
    """REPORT (repeat, #6926): the first result is replaced by a parse again of the repaired input."""
    diagnostics: list[str] = []
    models = Parser(diagnostics).parse(names, strict=False)
    if any("." in model for model in models):
        models = Parser(diagnostics).parse([name.replace(".", "_") for name in names], strict=False)
    return diagnostics


# ---- must not report ------------------------------------------------------------------------------------------


def retry_buffered(names: list[str]) -> list[str]:
    """No report: each attempt writes to its own buffer, and only the kept attempt's buffer reaches the run."""
    diagnostics: list[str] = []
    attempt: list[str] = []
    try:
        Parser(attempt).parse(names)
    except Refused:
        attempt = []
        Parser(attempt).parse(names, strict=False)
    diagnostics.extend(attempt)
    return diagnostics


def quiet_retry_after_checked(names: list[str]) -> list[str]:
    """No report: every effect of parse_checked precedes its raise, so the failed attempt did them all."""
    diagnostics: list[str] = []
    try:
        Parser(diagnostics).parse_checked(names)
    except Refused:
        Parser(diagnostics).parse_checked(names, strict=False, quiet=True)
    return diagnostics


def quiet_repair(names: list[str]) -> list[str]:
    """No report: the first attempt completed, so a silenced parse again loses nothing and repeats nothing."""
    diagnostics: list[str] = []
    models = Parser(diagnostics).parse(names, strict=False)
    if any("." in model for model in models):
        models = Parser(diagnostics).parse([name.replace(".", "_") for name in names], strict=False, quiet=True)
    return diagnostics
"#;

/// Each `EFF124` report as `path:line: message`.
fn reports(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF124", "."]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<String> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF124")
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

#[test]
fn second_attempts_report_what_they_repeat() {
    let p = Project::new("eff124_toy");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/warned.py", WARNED);
    p.write("pkg/attempts.py", ATTEMPTS);
    // No report: `quiet_redo` (the manager may swallow a raise of the second call and leave the
    // first result),
    // `fallback` (another input), `fill_fresh` (a list per attempt), `Retrying.load` (a clause
    // naming `self.retry_on`), `load_cleaned` (the retry sorts a new list built from the input),
    // `retry_or_give_up` (the clause leaves the loop), `retry_unpacked` (`**options`),
    // `logged_twice` (the second call runs on both outcomes of the test), `saved_twice` (the
    // first result is joined into `saved`), `stored_twice` (`save` may keep the first result),
    // and in the request's toy the attempts on
    // `Parser(diagnostics)`, which holds the shared list through an attribute of an object made
    // per attempt.
    let expected = [
        "pkg/attempts.py:61: This second attempt of `parse` over the same input may repeat what the call at line 59 changed before it raised `Refused`: `parser.diagnostics`, `parser.models`",
        "pkg/warned.py:117: This second attempt of `remember` over the same input may repeat what the call at line 115 changed before it raised `Refused`: module globals",
        "pkg/warned.py:134: This second attempt of `fill` over the same input may repeat what the call at line 130 changed before it raised `Refused`: `into`",
        "pkg/warned.py:162: This second attempt of `load` over the same input may repeat what the call at line 160 changed before it raised `Refused`: `self.rows`",
        "pkg/warned.py:184: This second attempt of `collect` over the same input may repeat what the call at line 181 changed before it raised `Refused`: module globals",
        "pkg/warned.py:199: This second attempt of `parse` over the same input may repeat what the call at line 196 changed before it raised `Refused`: the output",
        "pkg/warned.py:208: This second attempt of `parse` over the same input may repeat what the call at line 204 changed before it raised `Refused`: the output",
        "pkg/warned.py:232: This second attempt of `add_all` over the same input may repeat what the call at line 230 changed before it raised `Refused`: `self`",
        "pkg/warned.py:253: This retried call of `parse` may repeat in its next iteration what it changed before it raised `Refused`: the output",
        "pkg/warned.py:26: This second attempt of `parse` over the same input may repeat what the call at line 24 changed before it raised `Refused`: the output",
        "pkg/warned.py:32: This second call of `parse` over the same input repeats what the call at line 30, whose result it replaces, changed: the output",
        "pkg/warned.py:39: This retried call of `parse` may repeat in its next iteration what it changed before it raised `Refused`: the output",
        "pkg/warned.py:51: This second attempt of `parse` over the same input may repeat what the call at line 47 changed before it raised `Refused`: the output",
        "pkg/warned.py:69: This second attempt of `parse_checked` over the same input may repeat what the call at line 66 changed before it raised `Refused`: the output",
        "pkg/warned.py:77: This second attempt of `parse` over the same input may repeat what the call at line 74 changed before it raised `Refused`: the output",
        "pkg/warned.py:85: This second attempt of `parse` over the same input may repeat what the call at line 82 changed before it raised `Refused`: the output",
    ];
    assert_eq!(reports(&p), expected);
}

/// Facts heki does not have give no report: a clause before the retry's that may take the
/// exception, an attribute stored again between the attempts, and a first result whose `len` may
/// run a `__len__` of the project. Next to each, the shape heki knows still reports.
const UNKNOWN: &str = r#"class Refused(Exception):
    pass


def parse(names: list[str], strict: bool = True) -> list[str]:
    print(f"parsing {len(names)} names")
    if strict and not all(name.isidentifier() for name in names):
        raise Refused(names)
    return names


class Retrying:
    retry_on: tuple[type[Exception], ...] = (ValueError,)

    def load(self, names: list[str]) -> list[str]:
        try:
            return parse(names)
        except self.retry_on:
            return []
        except Refused:
            return parse(names, strict=False)

    def load_known(self, names: list[str]) -> list[str]:
        try:
            return parse(names)
        except ValueError:
            return []
        except Refused:
            return parse(names, strict=False)


def fill(names: list[str], into: list[str], strict: bool = True) -> None:
    for name in names:
        into.append(name)
        if strict and not name.isidentifier():
            raise Refused(name)


class Holder:
    def __init__(self) -> None:
        self.into: list[str] = []
        self.rows: list[str] = []

    def fill_replaced(self, names: list[str]) -> None:
        try:
            fill(names, self.into)
        except Refused:
            self.into = []
            fill(names, self.into, strict=False)

    def fill_kept(self, names: list[str]) -> None:
        try:
            fill(names, self.into)
        except Refused:
            fill(names, self.into, strict=False)

    def load(self, names: list[str], strict: bool = True) -> None:
        for name in names:
            self.rows.append(name)
            if strict and not name.isidentifier():
                raise Refused(name)

    def load_replaced(self, names: list[str]) -> None:
        try:
            self.load(names)
        except Refused:
            self.rows = []
            self.load(names, strict=False)

    def load_kept(self, names: list[str]) -> None:
        try:
            self.load(names)
        except Refused:
            self.load(names, strict=False)


_measured: list[object] = []


class Rows:
    def __init__(self, names: list[str]) -> None:
        self.names = names

    def __len__(self) -> int:
        _measured.append(self)
        return len(self.names)


def parse_rows(names: list[str]) -> Rows:
    print(f"parsing {len(names)} rows")
    return Rows(names)


def measured_rows(names: list[str]) -> Rows:
    rows = parse_rows(names)
    if len(rows) == 0:
        rows = parse_rows(names)
    return rows


def measured(names: list[str]) -> list[str]:
    models = parse(names, strict=False)
    if len(models) == 0:
        models = parse(names, strict=False)
    return models
"#;

#[test]
fn unknown_facts_give_no_report() {
    let p = Project::new("eff124_unknown");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/unknown.py", UNKNOWN);
    // No report: `Retrying.load` (`self.retry_on` may take `Refused` first),
    // `Holder.fill_replaced` and `Holder.load_replaced` (the clause stores the attribute again),
    // `measured_rows` (`Rows.__len__` keeps the first result).
    let expected = [
        "pkg/unknown.py:104: This second call of `parse` over the same input repeats what the call at line 102, whose result it replaces, changed: the output",
        "pkg/unknown.py:29: This second attempt of `parse` over the same input may repeat what the call at line 25 changed before it raised `Refused`: the output",
        "pkg/unknown.py:55: This second attempt of `fill` over the same input may repeat what the call at line 53 changed before it raised `Refused`: argument 2",
        "pkg/unknown.py:74: This second attempt of `load` over the same input may repeat what the call at line 72 changed before it raised `Refused`: `self.rows`",
    ];
    assert_eq!(reports(&p), expected);
}

/// Arguments passed by keyword: a report names the value the caller passes, and one object
/// passed by keyword to both calls is a shared target, as it is by position.
const KEYWORDS: &str = r#"class ParseError(Exception):
    pass


def parse(text, *, into):
    into.append(text)
    if not text.strip():
        raise ParseError(text)


def load_kwonly(text, buf):
    try:
        parse(text, into=buf)
    except ParseError:
        parse(text.strip() or "empty", into=buf)


def load_local(text):
    buf = []
    try:
        parse(text, into=buf)
    except ParseError:
        parse(text.strip(), into=buf)
    return buf


class Reader:
    def read(self, text, into=None):
        into.append(text)
        if not text.strip():
            raise ParseError(text)


def load_method(text, buf):
    reader = Reader()
    try:
        reader.read(text, into=buf)
    except ParseError:
        reader.read(text.strip(), into=buf)


def load_apart(text):
    first = []
    second = []
    try:
        parse(text, into=first)
    except ParseError:
        parse(text.strip(), into=second)
    return second
"#;

#[test]
fn a_shared_argument_passed_by_keyword_is_named() {
    let p = Project::new("eff124_keywords");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/kwonly.py", KEYWORDS);
    // No report: `load_apart` (each call gets a list of its own).
    let expected = [
        "pkg/kwonly.py:15: This second attempt of `parse` over the same input may repeat what the call at line 13 changed before it raised `ParseError`: `buf`",
        "pkg/kwonly.py:23: This second attempt of `parse` over the same input may repeat what the call at line 21 changed before it raised `ParseError`: `buf`",
        "pkg/kwonly.py:39: This second attempt of `read` over the same input may repeat what the call at line 37 changed before it raised `ParseError`: `buf`",
    ];
    assert_eq!(reports(&p), expected);
}

/// A clause raising into an enclosing `try` of the same loop iteration: the next iteration runs
/// the call again when a clause of that `try` goes round the loop.
const NESTED: &str = r#"import time


class ParseError(Exception):
    pass


class Retry(Exception):
    pass


def show(text):
    print(text)
    if not text.strip():
        raise ParseError(text)
    return text


def translated(text):
    for attempt in range(3):
        try:
            try:
                result = show(text)
            except ParseError as e:
                raise Retry() from e
            return result
        except Retry:
            continue
    return ""


def reraised(text):
    for attempt in range(3):
        try:
            try:
                result = show(text)
            except ParseError:
                print("failed")
                raise
            finally:
                print("tried")
            return result
        except ParseError:
            time.sleep(1)
    return ""


def given_up(text):
    for attempt in range(3):
        try:
            try:
                result = show(text)
            except ParseError:
                raise
            return result
        except ParseError:
            break
    return ""


def logged_then_left(text):
    for attempt in range(3):
        try:
            try:
                result = show(text)
            except ParseError:
                print("failed")
                break
            return result
        except Exception:
            continue
    return ""
"#;

#[test]
fn a_clause_raising_into_an_enclosing_try_retries_through_its_clause() {
    let p = Project::new("eff124_nested");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/nested.py", NESTED);
    // No report: `given_up` (the outer clause leaves the loop) and `logged_then_left` (the
    // clause leaves the loop, and only its call may raise into the outer `try`).
    let expected = [
        "pkg/nested.py:23: This retried call of `show` may repeat in its next iteration what it changed before it raised `ParseError`: the output",
        "pkg/nested.py:36: This retried call of `show` may repeat in its next iteration what it changed before it raised `ParseError`: the output",
    ];
    assert_eq!(reports(&p), expected);
}

/// A clause that runs the call again only for some classes: checks of the exception it binds
/// (`isinstance`, a class pattern, a `TypeGuard` function, a test joined with `or`) send the
/// other classes out of it. `_read` raises `Interrupted` before it changes anything and
/// `KeyError` after it moved on.
const BY_CLASS: &str = r#"from typing import TypeGuard


class Interrupted(Exception):
    pass


def is_interrupted(error: BaseException) -> TypeGuard[Interrupted]:
    return isinstance(error, Interrupted)


class Stream:
    def __init__(self, frames: list[dict[str, str]]) -> None:
        self.frames = frames
        self.position = 0
        self.sequence = 0
        self.handlers: dict[str, str] = {"a": "A"}

    def _next_frame(self) -> dict[str, str]:
        if self.position >= len(self.frames):
            raise Interrupted
        frame = self.frames[self.position]
        self.position += 1
        return frame

    def _read(self) -> str:
        frame = self._next_frame()
        self.sequence += 1
        handler = self.handlers.get(frame["type"])
        if handler is None:
            raise KeyError(frame["type"])
        return handler

    def reopen(self) -> None:
        self.position = 0

    def step_direct(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not isinstance(error, Interrupted):
                    raise
            self.reopen()

    def step_continue(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if isinstance(error, Interrupted):
                    self.reopen()
                    continue
                raise

    def step_matched(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                match error:
                    case Interrupted():
                        self.reopen()
                    case _:
                        raise

    def step_guarded(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not is_interrupted(error):
                    raise
            self.reopen()

    def step_counted(self) -> str:
        tries = 0
        while True:
            try:
                return self._read()
            except Exception as error:
                tries += 1
                if tries > 3 or not isinstance(error, Interrupted):
                    raise
            self.reopen()

    def step_lookup(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not isinstance(error, LookupError):
                    raise
            self.reopen()

    def read_twice(self) -> str:
        try:
            return self._read()
        except Exception as error:
            if not isinstance(error, Interrupted):
                raise
            self.reopen()
            return self._read()

    def read_twice_lookup(self) -> str:
        try:
            return self._read()
        except Exception as error:
            if not isinstance(error, LookupError):
                raise
            return self._read()
"#;

#[test]
fn a_clause_running_the_call_again_for_some_classes_counts_those() {
    let p = Project::new("eff124_by_class");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/stream.py", BY_CLASS);
    // No report: `step_direct`, `step_continue`, `step_matched`, `step_guarded`, `step_counted`
    // and `read_twice` raise `KeyError` again and run the call again only after `Interrupted`,
    // raised before any change.
    let expected = [
        "pkg/stream.py:111: This second attempt of `_read` over the same input may repeat what the call at line 107 changed before it raised `KeyError`: `self.position`, `self.sequence`",
        "pkg/stream.py:90: This retried call of `_read` may repeat in its next iteration what it changed before it raised `KeyError`: `self.position`, `self.sequence`",
    ];
    assert_eq!(reports(&p), expected);
}

/// Checks that do not rule the class out: a retry in a `try` inside the clause, which a failed
/// lookup enters, library classes (`socket.timeout` and `asyncio.TimeoutError` name
/// `TimeoutError`), a subclass of a library class a call may raise (`OSError(errno.ETIMEDOUT,
/// ...)` is a `TimeoutError`), a guard of a protocol, an ABC a class is registered with, a
/// builtin class a class defined on one platform derives from, and a guard of a project class
/// whose name holds `TimeoutError` on newer Python versions.
const OPEN_CHECKS: &str = r#"import asyncio
import socket
import sys
from abc import ABC
from typing import Protocol, TypeGuard


def fetch(key: str, offline: bool = False) -> str:
    print("fetch", key)
    if not offline:
        raise ConnectionError(key)
    return key


def load(key: str, cache: dict[str, str]) -> str:
    try:
        return fetch(key)
    except ConnectionError as error:
        try:
            return cache[key]
        except KeyError:
            print(error)
            return fetch(key, offline=True)


def send(data: str, backup: bool = False) -> None:
    print("sending", data)
    if not backup:
        raise TimeoutError("primary timed out")


def post(data: str) -> None:
    try:
        send(data)
    except OSError as error:
        match error:
            case socket.timeout():
                send(data, backup=True)
            case _:
                raise


def connect(host: str, status: int, backup: bool = False) -> None:
    print("connecting", host)
    if status and not backup:
        raise OSError(status, host)


def open_host(host: str, status: int) -> None:
    try:
        connect(host, status)
    except OSError as error:
        if not isinstance(error, TimeoutError):
            raise
        connect(host, status, backup=True)


class Retryable(Protocol):
    retry_after: int


class Busy(Exception):
    def __init__(self, seconds: int) -> None:
        self.retry_after = seconds


def can_retry(error: Exception) -> TypeGuard[Retryable]:
    return isinstance(error, Busy)


def submit(job: str, busy: bool) -> None:
    print("submit", job)
    if busy:
        raise Busy(1)


def enqueue(job: str, busy: bool) -> None:
    while True:
        try:
            return submit(job, busy)
        except Exception as error:
            if not can_retry(error):
                raise


def wait(data: str) -> None:
    try:
        send(data)
    except Exception as error:
        if isinstance(error, asyncio.TimeoutError):
            send(data, backup=True)


class Transient(ABC):
    pass


Transient.register(TimeoutError)


def push(data: str) -> None:
    try:
        send(data)
    except OSError as error:
        if not isinstance(error, Transient):
            raise
        send(data, backup=True)


if sys.platform == "linux":

    class Stalled(TimeoutError):
        pass

else:

    class Stalled(Exception):
        pass


def write(data: str, backup: bool = False) -> None:
    print("writing", data)
    if not backup:
        raise Stalled(data)


def save(data: str) -> None:
    try:
        write(data)
    except Exception as error:
        if isinstance(error, TimeoutError):
            write(data, backup=True)

if sys.version_info >= (3, 11):
    RequestTimeout = TimeoutError
else:

    class RequestTimeout(Exception):
        pass


def is_timeout(error: Exception) -> TypeGuard[RequestTimeout]:
    return isinstance(error, RequestTimeout)


def resend(data: str) -> None:
    try:
        send(data)
    except Exception as error:
        if is_timeout(error):
            send(data, backup=True)
"#;

#[test]
fn checks_that_do_not_rule_the_class_out_keep_the_report() {
    let p = Project::new("eff124_open_checks");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/checks.py", OPEN_CHECKS);
    let expected = [
        "pkg/checks.py:107: This second attempt of `send` over the same input may repeat what the call at line 103 changed before it raised `TimeoutError`: the output",
        "pkg/checks.py:132: This second attempt of `write` over the same input may repeat what the call at line 129 changed before it raised `Stalled`: the output",
        "pkg/checks.py:151: This second attempt of `send` over the same input may repeat what the call at line 148 changed before it raised `TimeoutError`: the output",
        "pkg/checks.py:23: This second attempt of `fetch` over the same input may repeat what the call at line 17 changed before it raised `ConnectionError`: the output",
        "pkg/checks.py:38: This second attempt of `send` over the same input may repeat what the call at line 34 changed before it raised `TimeoutError`: the output",
        "pkg/checks.py:55: This second attempt of `connect` over the same input may repeat what the call at line 51 changed before it raised `OSError`: the output",
        "pkg/checks.py:80: This retried call of `submit` may repeat in its next iteration what it changed before it raised `Busy`: the output",
        "pkg/checks.py:91: This second attempt of `send` over the same input may repeat what the call at line 88 changed before it raised `TimeoutError`: the output",
    ];
    assert_eq!(reports(&p), expected);
}

/// Checks of the exception through project functions: a helper returning `None` unless its
/// argument is an `Interrupted` (also passed by keyword) or a new error otherwise, predicates
/// whose bodies test the class (joined with another test by `and` or `or`), a helper giving
/// back the exception it is passed unless a `TypeGuard` of another class holds, and a failed
/// `isinstance` of a class the callee raises. `Interrupted` derives from a generic class.
/// `_read` raises `Interrupted` before it changes anything and `KeyError` after it moved on,
/// `_lookup` `UnknownFrame` after it moved on.
const BY_HELPER_ERRORS: &str = r#"from typing import Generic, TypeGuard, TypeVar

R = TypeVar("R")


class SDKError(Exception):
    pass


class KnownReason(SDKError, Generic[R]):
    pass


class TransportError(SDKError):
    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class DecodeError(SDKError):
    pass


class Interrupted(KnownReason[str]):
    def __init__(self, reason: str, cause: BaseException | None = None) -> None:
        super().__init__(reason)
        self.cause = cause


class UnknownFrame(SDKError):
    pass


class StreamFailed(SDKError):
    pass


def is_deadline(error: object) -> TypeGuard[TransportError]:
    return isinstance(error, TransportError) and error.reason == "deadline"


def is_transport(error: object) -> TypeGuard[TransportError]:
    return isinstance(error, TransportError) and not is_deadline(error)


def is_interrupted(error: BaseException) -> bool:
    return isinstance(error, Interrupted)
"#;

const BY_HELPER: &str = r#"from pkg.errors import DecodeError, Interrupted, StreamFailed, UnknownFrame, is_interrupted, is_transport


class Reconnect:
    def __init__(self, failure: BaseException) -> None:
        self.failure = failure


class Stream:
    def __init__(self, frames: list[dict[str, str]]) -> None:
        self.frames = frames
        self.position = 0
        self.sequence = 0
        self.resumable = True
        self.closed = False
        self.retries = 3
        self.handlers: dict[str, str] = {"a": "A"}

    def _next_frame(self) -> dict[str, str]:
        if self.position >= len(self.frames):
            raise Interrupted("eof")
        frame = self.frames[self.position]
        self.position += 1
        return frame

    def _read(self) -> str:
        frame = self._next_frame()
        self.sequence += 1
        handler = self.handlers.get(frame["type"])
        if handler is None:
            raise KeyError(frame["type"])
        return handler

    def _lookup(self) -> str:
        frame = self._next_frame()
        self.sequence += 1
        if frame["type"] not in self.handlers:
            raise UnknownFrame(frame["type"])
        return self.handlers[frame["type"]]

    def reopen(self) -> None:
        self.position = 0

    def _plan(self, error: Exception) -> int | None:
        if not isinstance(error, Interrupted):
            return None
        return 1

    def _retryable(self, error: Exception) -> bool:
        return isinstance(error, Interrupted) and self.resumable

    def _broken(self, error: BaseException) -> BaseException:
        if isinstance(error, DecodeError):
            return error.with_traceback(None)
        if not is_transport(error):
            return error
        return Interrupted("transport", cause=error)

    def _reconnection(self, failure: BaseException) -> Reconnect | None:
        if not isinstance(failure, Interrupted) or not self.resumable:
            return None
        return Reconnect(failure)

    def _failure(self, error: Exception) -> StreamFailed | None:
        if isinstance(error, Interrupted):
            return None
        return StreamFailed(str(error))

    def _fatal(self, error: Exception) -> bool:
        return self.closed or not isinstance(error, Interrupted)

    def _timed_out(self, error: Exception) -> bool:
        return isinstance(error, TimeoutError)

    def _loose_plan(self, error: Exception) -> int | None:
        if isinstance(error, Interrupted):
            return 1
        return self.retries

    def step_planned(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if self._plan(error) is None:
                    raise
            self.reopen()

    def step_planned_keyword(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if self._plan(error=error) is None:
                    raise
            self.reopen()

    def step_fatal(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if self._fatal(error):
                    raise
            self.reopen()

    def step_failed(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if (failure := self._failure(error)) is not None:
                    raise failure from error
            self.reopen()

    def step_retryable(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not self._retryable(error):
                    raise
            self.reopen()

    def step_interrupted(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not is_interrupted(error):
                    raise
            self.reopen()

    def step_reconnected(self) -> str:
        while True:
            try:
                event = self._read()
            except Exception as error:
                failure = self._broken(error)
                if (reconnect := self._reconnection(failure)) is None:
                    raise failure from None
            else:
                return event
            self.reopen()
            print(reconnect)

    def step_unknown_raised(self) -> str:
        while True:
            try:
                return self._lookup()
            except Exception as error:
                if isinstance(error, UnknownFrame):
                    raise
            self.reopen()

    def read_planned(self) -> str:
        try:
            return self._read()
        except Exception as error:
            if self._plan(error) is None:
                raise
            self.reopen()
            return self._read()

    def step_timed_out(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if not self._timed_out(error):
                    raise
            self.reopen()

    def step_loose(self) -> str:
        while True:
            try:
                return self._read()
            except Exception as error:
                if self._loose_plan(error) is None:
                    raise
            self.reopen()

    def step_unknown_kept(self) -> str:
        while True:
            try:
                return self._lookup()
            except Exception as error:
                print(error)
                if isinstance(error, Interrupted):
                    raise
            self.reopen()
"#;

#[test]
fn checks_through_project_functions_count_the_classes_they_let_on() {
    let p = Project::new("eff124_by_helper");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/errors.py", BY_HELPER_ERRORS);
    p.write("pkg/stream.py", BY_HELPER);
    // No report: `step_planned`, `step_planned_keyword`, `step_fatal`, `step_failed`,
    // `step_retryable`, `step_interrupted`, `step_reconnected` and `read_planned` raise
    // `KeyError` again, and `step_unknown_raised` `UnknownFrame`. A builtin class decides
    // nothing in `step_timed_out`, `_loose_plan` returns an attribute for the other classes, and
    // `step_unknown_kept` goes round after `UnknownFrame`.
    let expected = [
        "pkg/stream.py:168: This retried call of `_read` may repeat in its next iteration what it changed before it raised `KeyError`: `self.position`, `self.sequence`",
        "pkg/stream.py:177: This retried call of `_read` may repeat in its next iteration what it changed before it raised `KeyError`: `self.position`, `self.sequence`",
        "pkg/stream.py:186: This retried call of `_lookup` may repeat in its next iteration what it changed before it raised `UnknownFrame`: `self.position`, `self.sequence`",
    ];
    assert_eq!(reports(&p), expected);
}

/// Checks through calls the exception may not reach as the helper's parameter says: a
/// `functools.partial` object holding an argument before it, and a predicate its module binds
/// again on some path.
const BY_HELPER_UNSURE: &str = r#"import os
from functools import partial


def retry_after(previous: BaseException | None, current: BaseException) -> bool:
    return not isinstance(previous, TimeoutError)


def retryable(error: BaseException) -> bool:
    return False


if os.getenv("RETRY_TIMEOUTS"):
    retryable = lambda error: isinstance(error, TimeoutError)


def send(payload: str) -> None:
    print(payload)
    raise TimeoutError()


def submit(payload: str, previous: BaseException | None = None) -> None:
    should_retry = partial(retry_after, previous)
    try:
        send(payload)
    except TimeoutError as error:
        if not should_retry(error):
            raise
        send(payload)


def submit_flagged(payload: str) -> None:
    try:
        send(payload)
    except TimeoutError as error:
        if not retryable(error):
            raise
        send(payload)
"#;

#[test]
fn checks_through_calls_that_may_bind_it_elsewhere_keep_the_report() {
    let p = Project::new("eff124_by_helper_unsure");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/send.py", BY_HELPER_UNSURE);
    let expected = [
        "pkg/send.py:29: This second attempt of `send` over the same input may repeat what the call at line 25 changed before it raised `TimeoutError`: the output",
        "pkg/send.py:38: This second attempt of `send` over the same input may repeat what the call at line 34 changed before it raised `TimeoutError`: the output",
    ];
    assert_eq!(reports(&p), expected);
}

/// A raise of what a call hands back raises the class of the exception the call is handed: a
/// method typed with a `TypeVar` bound to a base class, and a `functools.partial` object of a
/// function so typed. The call is no retry of `DecodeError`. An exception of the bound class
/// itself, and one a method makes anew, are of the class the method declares.
const HANDED_BACK: &str = r#"import functools
from typing import TypeVar


class SDKError(Exception):
    pass


class Interrupted(SDKError):
    pass


class DecodeError(SDKError):
    pass


ErrorT = TypeVar("ErrorT", bound=SDKError)


def _noted(position: int, error: ErrorT) -> ErrorT:
    error.add_note(str(position))
    return error


class Stream:
    def __init__(self, frames: list[str]) -> None:
        self.frames = frames
        self.position = 0
        self.sequence = 0

    def _stamped(self, error: ErrorT) -> ErrorT:
        error.add_note(str(self.position))
        return error

    def _wrapped(self, error: SDKError) -> SDKError:
        return SDKError(str(error))

    def _read_stamped(self) -> str:
        if self.position >= len(self.frames):
            raise Interrupted("eof")
        frame = self.frames[self.position]
        self.position += 1
        self.sequence += 1
        if not frame:
            raise self._stamped(DecodeError("empty"))
        return frame

    def _read_noted(self) -> str:
        if self.position >= len(self.frames):
            raise Interrupted("eof")
        frame = self.frames[self.position]
        self.position += 1
        self.sequence += 1
        noted = functools.partial(_noted, self.position)
        if not frame:
            raise noted(DecodeError("empty"))
        return frame

    def _read_base(self) -> str:
        if self.position >= len(self.frames):
            raise Interrupted("eof")
        frame = self.frames[self.position]
        self.position += 1
        self.sequence += 1
        if not frame:
            raise self._stamped(SDKError("empty"))
        return frame

    def _read_wrapped(self) -> str:
        if self.position >= len(self.frames):
            raise Interrupted("eof")
        frame = self.frames[self.position]
        self.position += 1
        self.sequence += 1
        if not frame:
            raise self._wrapped(DecodeError("empty"))
        return frame

    def reopen(self) -> None:
        self.position = 0

    def step_stamped(self) -> str:
        while True:
            try:
                return self._read_stamped()
            except Exception as error:
                if not isinstance(error, Interrupted):
                    raise
            self.reopen()

    def step_noted(self) -> str:
        while True:
            try:
                return self._read_noted()
            except Exception as error:
                if not isinstance(error, Interrupted):
                    raise
            self.reopen()

    def step_base(self) -> str:
        while True:
            try:
                return self._read_base()
            except Exception as error:
                if not isinstance(error, Interrupted):
                    raise
            self.reopen()

    def step_wrapped(self) -> str:
        while True:
            try:
                return self._read_wrapped()
            except Exception as error:
                if not isinstance(error, Interrupted):
                    raise
            self.reopen()
"#;

#[test]
fn a_raise_of_an_exception_handed_back_raises_its_class() {
    let p = Project::new("eff124_handed_back");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/stream.py", HANDED_BACK);
    let expected = [
        "pkg/stream.py:103: This retried call of `_read_base` may repeat in its next iteration what it changed before it raised `SDKError`: `self.position`, `self.sequence`",
        "pkg/stream.py:112: This retried call of `_read_wrapped` may repeat in its next iteration what it changed before it raised `SDKError`: `self.position`, `self.sequence`",
    ];
    assert_eq!(reports(&p), expected);
}

/// A name bound on more than one path: an `ImportError` fallback (`JSONDecodeError` is
/// `json.JSONDecodeError`, which does not take the plain `ValueError` `parse` raises, or the
/// fallback's `ValueError`), a version switch between a builtin class and an import, a
/// class-body name bound to a nested class and, on one path, to an imported class, and a class
/// defined in each branch of an `if`, deriving from `Retry` in the first or in the last. A
/// `class` statement under `if TYPE_CHECKING:` never runs.
const FALLBACK: &str = r#"from contextlib import suppress
import json

try:
    from json import JSONDecodeError
except ImportError:
    from builtins import ValueError as JSONDecodeError


def parse(text, strict=True):
    print("Parsing config")
    try:
        config = json.loads(text)
        if strict and config["version"] != 1:
            raise ValueError("unsupported version")
        return config
    except (JSONDecodeError, KeyError):
        pass
    return {}


def load(text):
    try:
        return parse(text)
    except ValueError:
        return parse(text, strict=False)
"#;

const SWITCHED: &str = r#"import sys

if sys.version_info >= (3, 11):
    RequestTimeout = TimeoutError
else:
    from pkg.b import RequestTimeout


def send(data: str, backup: bool = False) -> None:
    print(data)
    if not backup:
        raise TimeoutError(data)


def save(data: str) -> None:
    try:
        send(data)
    except Exception as error:
        if isinstance(error, RequestTimeout):
            send(data, backup=True)


def store(data: str) -> None:
    try:
        send(data)
    except RequestTimeout:
        raise
    except Exception:
        send(data, backup=True)
"#;

const CLIENT: &str = r#"import sys

from pkg.b import RequestTimeout as Timeout


class Client:
    class RequestTimeout(Exception):
        pass

    if sys.version_info >= (3, 11):
        RequestTimeout = Timeout


def send(data: str, backup: bool = False) -> None:
    print(data)
    if not backup:
        raise Timeout(data)


def store(data: str) -> None:
    try:
        send(data)
    except Client.RequestTimeout:
        raise
    except Exception:
        send(data, backup=True)
"#;

/// A module bound by a relative import in a package and by a plain import run as a script, whose
/// exception class a clause names: on both paths it does not take the `ValueError`.
const DUAL: &str = r#"if __package__:
    from . import errors
else:
    import errors


def parse(text: str) -> str:
    print(text)
    if not text:
        raise ValueError(text)
    return text


def load(text: str) -> str:
    try:
        return parse(text)
    except errors.Refused:
        raise
    except ValueError:
        return parse(text + "x")
"#;

const TYPED: &str = r#"from typing import TYPE_CHECKING

if TYPE_CHECKING:

    class Busy(Exception): ...

else:

    class Busy(TimeoutError): ...


def send(data: str, backup: bool = False) -> None:
    print(data)
    if not backup:
        raise Busy(data)


def save(data: str) -> None:
    try:
        send(data)
    except TimeoutError:
        send(data, backup=True)
"#;

const BRANCHES: &str = r#"import sys


class Retry(Exception):
    pass


if sys.platform == "linux":

    class Busy(Retry):
        pass

else:

    class Busy(Exception):
        pass


def write(data: str, backup: bool = False) -> None:
    print(data)
    if not backup:
        raise Busy(data)


def save(data: str) -> None:
    try:
        write(data)
    except Exception as error:
        if isinstance(error, Retry):
            write(data, backup=True)


def store(data: str) -> None:
    try:
        write(data)
    except Retry:
        raise
    except Exception:
        write(data, backup=True)
"#;

/// A class statement the module runs on every path replaces the class an earlier statement of
/// the name made: `Busy` does not derive from `Retry`.
const REPLACED: &str = r#"class Retry(Exception):
    pass


class Busy(Retry):
    pass


class Busy(Exception):
    pass


def write(data: str, backup: bool = False) -> None:
    print(data)
    if not backup:
        raise Busy(data)


def store(data: str) -> None:
    try:
        write(data)
    except Retry:
        raise
    except Exception:
        write(data, backup=True)
"#;

#[test]
fn a_name_bound_on_several_paths_is_each_of_its_classes() {
    let p = Project::new("eff124_paths");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/fallback.py", FALLBACK);
    p.write("pkg/b.py", "class RequestTimeout(Exception):\n    pass\n");
    p.write("pkg/switched.py", SWITCHED);
    p.write("pkg/client.py", CLIENT);
    p.write("pkg/ev.py", BRANCHES);
    p.write("pkg/errors.py", "class Refused(Exception):\n    pass\n");
    p.write("pkg/dual.py", DUAL);
    p.write("pkg/typed.py", TYPED);
    let last_derives = BRANCHES
        .replace("sys.platform == \"linux\"", "sys.platform != \"linux\"")
        .replace("class Busy(Retry)", "class Busy(Other)")
        .replace("class Busy(Exception)", "class Busy(Retry)")
        .replace("class Busy(Other)", "class Busy(Exception)");
    p.write("pkg/ev_last.py", &last_derives);
    p.write("pkg/replaced.py", REPLACED);
    // No report where a clause before the retry takes the exception on one path only: `except
    // RequestTimeout: raise` in `switched.store` and `client.store`, and `except Retry: raise` in
    // `ev.store` and `ev_last.store` (`Busy` derives from `Retry` on Linux only). In `save`,
    // `except Exception` takes the exception on every path.
    let expected = [
        "pkg/dual.py:20: This second attempt of `parse` over the same input may repeat what the call at line 16 changed before it raised `ValueError`: the output",
        "pkg/ev.py:30: This second attempt of `write` over the same input may repeat what the call at line 27 changed before it raised `Busy`: the output",
        "pkg/ev_last.py:30: This second attempt of `write` over the same input may repeat what the call at line 27 changed before it raised `Busy`: the output",
        "pkg/fallback.py:26: This second attempt of `parse` over the same input may repeat what the call at line 24 changed before it raised `ValueError`: the output",
        "pkg/replaced.py:25: This second attempt of `write` over the same input may repeat what the call at line 21 changed before it raised `Busy`: the output",
        "pkg/switched.py:20: This second attempt of `send` over the same input may repeat what the call at line 17 changed before it raised `TimeoutError`: the output",
        "pkg/typed.py:22: This second attempt of `send` over the same input may repeat what the call at line 20 changed before it raised `Busy`: the output",
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn the_rule_is_opt_in() {
    let p = Project::new("eff124_opt_in");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/warned.py", WARNED);
    let (_, stdout, _) = p.check(&["--output-format", "concise", "."]);
    assert!(!stdout.contains("EFF124"), "{stdout}");
}
