//! `EFF124` (`retry-repeats-or-loses-effects`) end to end: a second attempt of a call over the
//! same input that repeats what the first attempt changed before it raised, or, silenced, loses
//! the output the first attempt never reached. The issue's toy with one shape per case (a
//! handler retry, a redo, a retry loop, the silencing managers, module globals, an argument, the
//! receiver, a silenced retry that also repeats, managers that silence nothing), the shapes that
//! give no report (a function writing all its output before its raises, recorded warnings, a
//! silenced redo, another input, a fresh object per attempt, a clause whose classes heki cannot
//! tell, a new list built from the input), and
//! the request's toy, where an object constructed per attempt holds the shared list through an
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
fn second_attempts_report_what_they_repeat_or_lose() {
    let p = Project::new("eff124_toy");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/warned.py", WARNED);
    p.write("pkg/attempts.py", ATTEMPTS);
    // No report: `quiet_checked` (every warning before the raise), `recorded` (recorded
    // warnings), `quiet_redo` (a silenced redo), `fallback` (another input), `fill_fresh` (a
    // list per attempt), `Retrying.load` (a clause naming `self.retry_on`), `load_cleaned` (the
    // retry sorts a new list built from the input), and in the request's toy the attempts on
    // `Parser(diagnostics)`, which holds the shared list through an attribute of an object made
    // per attempt.
    let expected = [
        "pkg/attempts.py:61: This second attempt of `parse` over the same input may repeat what the call at line 59 changed before it raised `Refused`: `parser.diagnostics`, `parser.models`",
        "pkg/warned.py:117: This second attempt of `remember` over the same input may repeat what the call at line 115 changed before it raised `Refused`: module globals",
        "pkg/warned.py:134: This second attempt of `fill` over the same input may repeat what the call at line 130 changed before it raised `Refused`: `into`",
        "pkg/warned.py:162: This second attempt of `load` over the same input may repeat what the call at line 160 changed before it raised `Refused`: `self.rows`",
        "pkg/warned.py:184: This second attempt of `collect` over the same input may repeat what the call at line 181 changed before it raised `Refused`: module globals, and it runs silenced and loses what the first never reached past its raise of `Refused`, which neither attempt writes: the output",
        "pkg/warned.py:199: This second attempt of `parse` over the same input may repeat what the call at line 196 changed before it raised `Refused`: the output",
        "pkg/warned.py:208: This second attempt of `parse` over the same input may repeat what the call at line 204 changed before it raised `Refused`: the output",
        "pkg/warned.py:232: This second attempt of `add_all` over the same input may repeat what the call at line 230 changed before it raised `Refused`: `self`",
        "pkg/warned.py:26: This second attempt of `parse` over the same input may repeat what the call at line 24 changed before it raised `Refused`: the output",
        "pkg/warned.py:32: This second call of `parse` over the same input repeats what the call at line 30, whose result it replaces, changed: the output",
        "pkg/warned.py:39: This retried call of `parse` may repeat in its next iteration what it changed before it raised `Refused`: the output",
        "pkg/warned.py:51: This silenced second attempt of `parse` over the same input loses what the call at line 47 never reached past its raise of `Refused`, which neither attempt writes: the output",
        "pkg/warned.py:85: This silenced second attempt of `parse` over the same input loses what the call at line 82 never reached past its raise of `Refused`, which neither attempt writes: the output",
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
