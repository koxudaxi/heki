//! `EFF125` (`path-changed-while-open`) end to end: a path renamed, replaced or deleted while a
//! `with` of the same function holds a handle on it, or on a path below it, open. The request's
//! toy (a helper replacing the path one call down), the shapes reported (a deletion, a directory
//! above, a listing's directory, a temporary file kept on disk, a replace onto the held file, a
//! path built twice, a helper two calls down, a keyword argument, a memory map, a database, an
//! archive), and the shapes left out (the `with` ended or the handle closed or handed to a call,
//! a change gated off Windows, a retry on `PermissionError`, a temporary file sharing delete, two
//! literals, a file deleted inside a listed directory, a name bound again, a helper changing the
//! path on some paths only).

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str =
    "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.11\"\n";

/// The request's toy: the replace runs in a helper, inside the caller's `with`.
const PUBLISH: &str = r#""""Atomic publication."""

from __future__ import annotations

import os
from pathlib import Path


def publish(target: Path, text: str) -> None:
    """Write next to the target, then replace it in one step."""
    staged = target.with_name(f".{target.name}.staged")
    staged.write_text(text, encoding="utf-8")
    os.replace(staged, target)
"#;

const JOURNAL: &str = r#"from __future__ import annotations

from pathlib import Path

from pkg.publish import publish


class Journal:
    """An append-only log keeping its file open between calls."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self._handle = path.open("a", encoding="utf-8")

    def compact(self) -> None:
        lines = self.path.read_text(encoding="utf-8").splitlines()
        publish(self.path, "\n".join(dict.fromkeys(lines)) + "\n")

    def close(self) -> None:
        self._handle.close()


def upper_in_place(path: Path) -> None:
    with path.open(encoding="utf-8") as handle:
        publish(path, handle.read().upper())


def upper_after_close(path: Path) -> None:
    with path.open(encoding="utf-8") as handle:
        text = handle.read()
    publish(path, text.upper())


def upper_by_keyword(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        publish(text=handle.read().upper(), target=path)
"#;

/// The shapes reported, one per function.
const REPORTED: &str = r#"from __future__ import annotations

import mmap
import os
import shutil
import sqlite3
import tempfile
import zipfile
from pathlib import Path


def delete_while_open(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
        os.remove(path)
    return text


def remove_directory_above(base: Path) -> None:
    with open(base / "x.txt", "rb") as handle:
        handle.read()
        shutil.rmtree(base)


def remove_listed_directory(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
        os.rmdir(directory)


def publish_temporary(target: Path, text: str) -> None:
    with tempfile.NamedTemporaryFile("w", delete=False, dir=target.parent) as staged:
        staged.write(text)
        os.replace(staged.name, target)


def replace_onto_open(source: Path, path: Path) -> None:
    with path.open("rb") as handle:
        handle.read()
        os.replace(source, path)


def built_twice(base: Path) -> None:
    with open(base / "a" / "b.txt", "rb") as handle:
        handle.read()
        Path(base, "a/b.txt").unlink()


def converted(base: Path) -> None:
    with open(base / "data.bin", "rb") as handle:
        handle.read()
        os.unlink(str(base / "data.bin"))


def mapped(path: Path) -> None:
    with open(path, "r+b") as handle:
        with mmap.mmap(handle.fileno(), 0) as view:
            handle.close()
            view.read()
            os.remove(path)


def database(path: str) -> None:
    with sqlite3.connect(path) as conn:
        conn.execute("select 1")
        os.remove(path)


def archive(path: Path, into: Path) -> None:
    with zipfile.ZipFile(path) as zipped:
        zipped.extractall(into)
        path.unlink()


def _drop(path: Path) -> None:
    os.remove(path)


def _drop_twice_removed(path: Path) -> None:
    _drop(path)


def through_two_calls(path: Path) -> None:
    with open(path, "rb") as handle:
        handle.read()
        _drop_twice_removed(path)


class Store:
    def __init__(self, root: Path) -> None:
        self.root = root

    def _discard_index(self) -> None:
        os.remove(self.root / "index.json")

    def discard_while_reading(self) -> None:
        with open(self.root / "index.json", encoding="utf-8") as handle:
            handle.read()
            self._discard_index()
"#;

/// The shapes left out, one per function.
const SILENT: &str = r#"from __future__ import annotations

import json
import os
import platform
import sys
import tempfile
import time
from pathlib import Path


def closed_first(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        handle.close()
        os.remove(path)


def after_the_with(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
    os.remove(path)


def handed_to_a_call(path: Path, data: dict) -> None:
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(data, handle)
        os.remove(path)


def posix_only(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        if sys.platform != "win32":
            os.remove(path)


def returns_on_windows(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        if os.name == "nt":
            return
        os.remove(path)


def not_on_windows(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        if not platform.system() == "Windows":
            os.remove(path)


def retried(path: Path, target: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        for attempt in range(3):
            try:
                os.replace(path, target)
                break
            except PermissionError:
                time.sleep(0.1)


def temporary_sharing_delete(target: Path) -> None:
    with tempfile.NamedTemporaryFile("w", dir=target.parent) as staged:
        staged.write("x")
        os.replace(staged.name, target)


def temporary_closed(target: Path) -> None:
    with tempfile.NamedTemporaryFile("w", delete=False, dir=target.parent) as staged:
        staged.write("x")
        staged.close()
        os.replace(staged.name, target)


def two_literals() -> None:
    with open("log.txt", encoding="utf-8") as handle:
        handle.read()
        os.remove("log.txt")


def file_in_listed_directory(directory: Path) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
        os.remove(directory / "stale.lock")


def replace_onto_directory_above(source: Path, directory: Path) -> None:
    with open(directory / "x.txt", "rb") as handle:
        handle.read()
        os.replace(source, directory)


class Holder:
    def __init__(self, path: Path) -> None:
        self.path = path

    def rebound(self, other: Path) -> None:
        with open(self.path, encoding="utf-8") as handle:
            handle.read()
            self.path = other
            os.remove(self.path)


def _maybe_remove(path: Path, really: bool) -> None:
    if really:
        os.remove(path)


def some_paths_only(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        _maybe_remove(path, True)


def _posix_cleanup(path: Path) -> None:
    if os.name != "nt":
        os.remove(path)


def helper_gated_off_windows(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        _posix_cleanup(path)
"#;

fn reports(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF125", "."]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<String> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF125")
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
fn a_change_of_a_path_a_with_holds_open_is_reported() {
    let p = Project::new("eff125_toy");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/publish.py", PUBLISH);
    p.write("pkg/journal.py", JOURNAL);
    p.write("pkg/reported.py", REPORTED);
    p.write("pkg/silent.py", SILENT);
    // No report: `upper_after_close` (the `with` ends first), every function of `silent.py`, and
    // `Journal.compact`, whose handle an attribute keeps open from `__init__`, which the rule does
    // not follow yet.
    let expected = [
        "pkg/journal.py:25: `upper_in_place` calls `pkg.publish.publish`, which replaces `path` (`os.replace`), while the handle from `pathlib.Path.open` (line 24) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/journal.py:36: `upper_by_keyword` calls `pkg.publish.publish`, which replaces `path` (`os.replace`), while the handle from `builtins.open` (line 35) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:100: `Store.discard_while_reading` calls `pkg.reported.Store._discard_index`, which deletes `self.root / \"index.json\"` (`os.remove`), while the handle from `builtins.open` (line 98) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:15: `delete_while_open` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 13) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:22: `remove_directory_above` deletes `base` (`shutil.rmtree`) while the handle from `builtins.open` (line 20) holds `base / \"x.txt\"` below it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:29: `remove_listed_directory` deletes `directory` (`os.rmdir`) while the handle from `os.scandir` (line 26) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:35: `publish_temporary` moves `staged.name` (`os.replace`) while the handle from `tempfile.NamedTemporaryFile` (line 33) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:41: `replace_onto_open` replaces `path` (`os.replace`) while the handle from `pathlib.Path.open` (line 39) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:47: `built_twice` deletes `base / \"a\" / \"b.txt\"` (`pathlib.Path.unlink`) while the handle from `builtins.open` (line 45) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:53: `converted` deletes `base / \"data.bin\"` (`os.unlink`) while the handle from `builtins.open` (line 51) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:61: `mapped` deletes `path` (`os.remove`) while the handle from `mmap.mmap` (line 58) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:67: `database` deletes `path` (`os.remove`) while the handle from `sqlite3.connect` (line 65) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:73: `archive` deletes `path` (`pathlib.Path.unlink`) while the handle from `zipfile.ZipFile` (line 71) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:87: `through_two_calls` calls `pkg.reported._drop_twice_removed`, which deletes `path` (`os.remove`), while the handle from `builtins.open` (line 85) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
    ];
    assert_eq!(reports(&p), expected);
}
