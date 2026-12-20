//! `EFF125` (`path-changed-while-open`) end to end: a path renamed, replaced or deleted while a
//! `with` of the same function holds a handle on it, or on a path below it, open. The request's
//! toy (a helper replacing the path one call down), the shapes reported (a deletion, a directory
//! above, a listing's directory, a temporary file kept on disk, a replace onto the held file, a
//! path built twice, a helper two calls down, a keyword argument, a memory map, a database, an
//! archive), and the shapes left out (the `with` ended, the handle closed or used in a way that
//! may close it, a listing iterated to its end, a call given a file object or an opener, a change
//! gated off Windows by a test of the platform alone or joined by `and` or `or`, a retry on
//! `PermissionError`, a temporary file sharing delete, two literals, a file deleted inside a
//! listed directory, a name bound again, a helper changing the path on some paths only or in some
//! implementations only). A second project keeps changes off Windows through helpers returning a
//! test of the platform (and every way their names are bound again), a set kept in a local
//! variable, a module tuple, and a helper raising on Windows before the change. It leaves out
//! changes after the working directory moves, and reports changes after loops joining two tests.
//! A third reports changes in a loop over a listing and after a loop only `break` leaves, and
//! leaves out changes after a loop that can run out of items.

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


def compact_while_reading(path: Path) -> None:
    journal = Journal(path)
    with open(path, encoding="utf-8") as handle:
        handle.read()
        journal.compact()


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


LOG = Path("app.log")


def delete_while_open(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
        if len(text) > 80:
            print(len(text))
        os.remove(path)
    return text


def joined(directory: str) -> None:
    with open(os.path.join(directory, "state.json"), encoding="utf-8") as handle:
        handle.read()
        os.remove(os.path.join(directory, "state.json"))


def joined_path(base: Path) -> None:
    with base.joinpath("a", "b.txt").open("rb") as handle:
        handle.read()
        (base / "a" / "b.txt").unlink()


def _staging(base: Path) -> Path:
    return base / "staging.txt"


def staged_path(base: Path) -> None:
    path = _staging(base)
    with open(path, "rb") as handle:
        handle.read()
        os.remove(path)


def _drop_log() -> None:
    os.remove(LOG)


def read_log() -> None:
    with open(LOG, encoding="utf-8") as handle:
        handle.read()
        _drop_log()


class Settings:
    def __init__(self, name: Path) -> None:
        self.name = name

    def reset_while_reading(self) -> None:
        with open(self.name, encoding="utf-8") as handle:
            handle.read()
            os.remove(self.name)


def remove_directory_above(base: Path) -> None:
    with open(base / "x.txt", "rb") as handle:
        handle.read()
        shutil.rmtree(base)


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


def checked_through_its_name(path: str, data: bytes) -> None:
    def private(name: str, flags: int) -> int:
        return os.open(name, flags, 0o600)

    with open(path, "xb", opener=private) as out:
        out.write(data)
        out.flush()
        with open(out.name, "rb") as check:
            if not check.read(1):
                os.remove(path)
"#;

/// Tests of the platform before a change: those that keep it off Windows, and those that let a
/// run there reach it.
const GATED: &str = r#"from __future__ import annotations

import os
import platform
import sys
from pathlib import Path


def other_platforms(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if sys.platform in ("linux", "darwin"):
            os.remove(path)
        return handle.read()


def posix_and_read(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        if os.name != "nt" and handle.read():
            os.remove(path)


def read_and_posix(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        if handle.read() and sys.platform != "win32":
            os.remove(path)


def not_among_windows_names(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if sys.platform not in {"win32", "cygwin"}:
            os.remove(path)
        return handle.read()


def systems_listed(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if platform.system() in ["Linux", "Darwin"]:
            os.remove(path)
        return handle.read()


def literal_first(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if "nt" != os.name:
            os.remove(path)
        return handle.read()


def part_of_the_name(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if "win" not in sys.platform:
            os.remove(path)
        return handle.read()


def posix_and_either(path: Path, force: bool, quick: bool) -> None:
    with open(path, encoding="utf-8") as handle:
        if os.name != "nt" and (force or quick):
            os.remove(path)
        handle.read()


def posix_kept(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        posix = os.name != "nt" and bool(handle.read())
        if posix:
            os.remove(path)


def posix_or_forced(path: Path, force: bool) -> str:
    with open(path, encoding="utf-8") as handle:
        if os.name == "posix" or force:
            os.remove(path)
        return handle.read()


def windows_among(path: Path) -> str:
    with open(path, encoding="utf-8") as handle:
        if sys.platform in ("win32", "cygwin"):
            os.remove(path)
        return handle.read()


def among_given(path: Path, platforms: list[str]) -> str:
    with open(path, encoding="utf-8") as handle:
        if sys.platform in set(platforms):
            os.remove(path)
        return handle.read()


def any_line(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        seen = False
        for line in handle:
            seen = seen or bool(line.strip())
        if os.name != "nt" and seen:
            os.remove(path)


def posix_by_name(path: Path) -> str:
    posix = ("linux", "darwin")
    with open(path, encoding="utf-8") as handle:
        if sys.platform in posix:
            os.remove(path)
        return handle.read()


def platforms_grown(path: Path, force: bool) -> str:
    platforms = ["linux", "darwin"]
    if force:
        platforms.append("win32")
    with open(path, encoding="utf-8") as handle:
        if sys.platform in platforms:
            os.remove(path)
        return handle.read()
"#;

/// The shapes left out, one per function.
const SILENT: &str = r#"from __future__ import annotations

import io
import json
import mmap
import os
import platform
import sys
import tarfile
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


def computed_names(base: Path, name: str) -> None:
    with open(base / name, "rb") as handle:
        handle.read()
        os.remove(base / name)


def joined_computed(directory: str, name: str) -> None:
    with open(os.path.join(directory, name), "rb") as handle:
        handle.read()
        os.remove(os.path.join(directory, name))


def joinpath_computed(base: Path, name: str) -> None:
    with base.joinpath(name).open("rb") as handle:
        handle.read()
        base.joinpath(name).unlink()


def path_computed(base: Path, name: str) -> None:
    with Path(base, name).open("rb") as handle:
        handle.read()
        Path(base, name).unlink()


class Session:
    def __enter__(self) -> "Session":
        return self

    def __exit__(self, *exc: object) -> None:
        return None


def project_manager(path: Path) -> None:
    with Session():
        os.remove(path)


def temporary_unpacked(target: Path, options: dict) -> None:
    with tempfile.NamedTemporaryFile("w", **options) as staged:
        staged.write("x")
        os.replace(staged.name, target)


def listed_here() -> None:
    with os.scandir() as entries:
        for entry in entries:
            print(entry.name)
        os.rmdir(".")


def linux_only(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        if sys.platform.startswith("linux"):
            os.remove(path)


def unbound_unlink(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        Path.unlink(path)


def _remove(path: Path) -> None:
    os.remove(path)


def remove_child(base: Path) -> None:
    _remove(base / "x")


def remove_after_listing(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
        os.rmdir(directory)


def _close_and_remove(handle, *, path: Path) -> None:
    handle.close()
    os.unlink(path)


def handed_with_its_path(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        _close_and_remove(handle, path=path)


def archive_in_memory(path: Path) -> bytes:
    data = io.BytesIO()
    with tarfile.open(name=path, mode="w", fileobj=data):
        os.unlink(path)
    return data.getvalue()


def closed_by_a_closure(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        def finish() -> None:
            handle.close()

        finish()
        os.unlink(path)


def closed_through_its_buffer(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.buffer.close()
        os.unlink(path)


def closed_by_a_bound_method(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        close = handle.close
        close()
        os.unlink(path)


def opened_by_an_opener(path: str) -> str:
    def opener(name: str, flags: int) -> int:
        return os.open(name + ".bak", flags)

    with open(path, opener=opener) as handle:
        os.unlink(path)
        return handle.read()


class Local:
    def clean(self, *, source: Path, backup: Path) -> None:
        os.unlink(source)


class Remote:
    def clean(self, *, backup: Path, source: Path) -> None:
        os.unlink(backup)


def keywords_in_another_order(path: Path, backup: Path, store: Local | Remote) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        store.clean(source=path, backup=backup)


def archive_with_options(path: Path, options: dict) -> None:
    with tarfile.open(path, **options) as archive:
        archive.getnames()
        path.unlink()


def _drop_log_file(path: Path = Path("app.log")) -> None:
    os.remove(path)


def default_path_of_a_helper(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        _drop_log_file()


def _remove_off_windows(path: Path) -> None:
    if os.name == "nt":
        raise NotImplementedError("the file is open on Windows")
    os.remove(path)


def helper_raising_on_windows(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        try:
            _remove_off_windows(path)
        except NotImplementedError:
            pass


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


def mapped_through_an_opener(path: str) -> bytes:
    def backup(name: str, flags: int) -> int:
        return os.open(name + ".bak", flags)

    with open(path, "rb", opener=backup) as stream:
        with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            os.remove(path)
            return data[:]
"#;

/// Tests of the platform kept in helpers (`gated_calls.py` calls them), and a method the class body binds again.
const COMPAT: &str = r#""""Tests of the platform kept in helpers."""

import os
import platform
import sys


def can_unlink_open():
    return sys.platform in ("linux", "darwin")


def on_windows():
    return os.name == "nt"


def posix_by_branches():
    if platform.system() == "Windows":
        return False
    return True


def lets_windows_in():
    return sys.platform in ("linux", "win32")


def posix_or_forced(force):
    return force or os.name != "nt"


class Platform:
    def posix(self):
        return os.name != "nt"

    def rebound(self):
        return os.name != "nt"

    rebound = lambda self: True  # noqa: E731
"#;

/// Helpers testing the platform whose names the module, a function under `global`, an import, or `patch.py` bind again.
const REBOUND: &str = r#""""Helpers testing the platform whose names are bound again."""

import sys


def rebound_after():
    return sys.platform != "win32"


rebound_after = lambda: True  # noqa: E731


def set_from_a_function():
    return sys.platform != "win32"


def force_everywhere():
    global set_from_a_function
    set_from_a_function = lambda: True  # noqa: E731


def replaced_by_an_import():
    return sys.platform != "win32"


from os.path import isabs as replaced_by_an_import  # noqa: E402,F811


def patched_elsewhere():
    return sys.platform != "win32"
"#;

/// Another module storing `rebound.patched_elsewhere`.
const PATCH: &str = r#"import pkg.rebound

pkg.rebound.patched_elsewhere = lambda: True
"#;

/// A helper a star import after it binds again (to the function of `star_source.py`).
const STARRED: &str = r#""""A helper testing the platform that a star import binds again."""

import sys


def star_rebound():
    return sys.platform != "win32"


from pkg.star_source import *  # noqa: E402,F403
"#;

/// The module whose `*` import binds `starred.star_rebound` again.
const STAR_SOURCE: &str = r#"def star_rebound():
    return True
"#;

/// A helper bound again through `globals()`, which may bind any name of its module.
const DYNAMIC: &str = r#""""A helper testing the platform bound again through `globals()`."""

import sys


def set_through_globals():
    return sys.platform != "win32"


globals()["set_through_globals"] = lambda: True
"#;

/// Changes behind a call of a helper testing the platform, or a test with `in` a display of platform names kept in a variable or a module constant.
const GATED_CALLS: &str = r#""""Changes behind a call of a helper testing the platform, or a display of platforms."""

import os
import sys
from pathlib import Path

from pkg import compat
from pkg.compat import (
    Platform,
    can_unlink_open,
    lets_windows_in,
    on_windows,
    posix_by_branches,
    posix_or_forced,
)
from pkg.dynamic import set_through_globals
from pkg.rebound import (
    patched_elsewhere,
    rebound_after,
    replaced_by_an_import,
    set_from_a_function,
)
from pkg.starred import star_rebound

POSIX = ("linux", "darwin")


def helper_test(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if can_unlink_open():
            os.remove(path)
        return stream.read()


def helper_negated(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if not on_windows():
            os.remove(path)
        return stream.read()


def helper_branches(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if posix_by_branches():
            os.remove(path)
        return stream.read()


def helper_on_its_module(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if compat.can_unlink_open():
            os.remove(path)
        return stream.read()


def helper_method(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if Platform().posix():
            os.remove(path)
        return stream.read()


def helper_letting_windows_in(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if lets_windows_in():
            os.remove(path)
        return stream.read()


def helper_given_a_flag(path: Path, force: bool) -> str:
    with open(path, encoding="utf-8") as stream:
        if posix_or_forced(force):
            os.remove(path)
        return stream.read()


def helper_rebound_after(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if rebound_after():
            os.remove(path)
        return stream.read()


def helper_set_from_a_function(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if set_from_a_function():
            os.remove(path)
        return stream.read()


def helper_replaced_by_an_import(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if replaced_by_an_import(path):
            os.remove(path)
        return stream.read()


def helper_patched_elsewhere(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if patched_elsewhere():
            os.remove(path)
        return stream.read()


def helper_star_rebound(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if star_rebound():
            os.remove(path)
        return stream.read()


def helper_set_through_globals(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if set_through_globals():
            os.remove(path)
        return stream.read()


def helper_method_rebound(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if Platform().rebound():
            os.remove(path)
        return stream.read()


def local_set(path: Path) -> str:
    unix = {"linux", "darwin"}
    with open(path, encoding="utf-8") as stream:
        if sys.platform in unix:
            os.unlink(path)
        return stream.read()


def local_set_handed_on(path: Path) -> str:
    unix = {"linux", "darwin"}
    print(unix)
    with open(path, encoding="utf-8") as stream:
        if sys.platform in unix:
            os.unlink(path)
        return stream.read()


def local_set_grown_by_a_closure(path: Path) -> str:
    unix = {"linux", "darwin"}

    def allow_windows() -> None:
        unix.add("win32")

    allow_windows()
    with open(path, encoding="utf-8") as stream:
        if sys.platform in unix:
            os.unlink(path)
        return stream.read()


def module_tuple(path: Path) -> str:
    with open(path, encoding="utf-8") as stream:
        if sys.platform in POSIX:
            os.remove(path)
        return stream.read()
"#;

/// Helpers whose change a test of the platform keeps off Windows, or not.
const CLEANUP: &str = r#""""Helpers whose change of the path a test of the platform keeps off Windows, or not."""

import os
from pathlib import Path


def _unlink(path: Path) -> None:
    os.unlink(path)


def _remove_posix(path: Path) -> None:
    if os.name == "nt":
        raise NotImplementedError("the file is open on Windows")
    _unlink(path)


def _remove_logged(path: Path) -> None:
    if os.name == "nt":
        print("removing a file open on Windows")
    _unlink(path)


def through_a_guarded_helper(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        try:
            _remove_posix(path)
        except NotImplementedError:
            pass


def through_a_logged_helper(path: Path) -> None:
    with open(path, encoding="utf-8") as handle:
        handle.read()
        _remove_logged(path)
"#;

/// Changes of a relative path after the working directory moved, or before.
const CWD: &str = r#""""Changes of a relative path after the working directory changed."""

import contextlib
import os
from contextlib import chdir


def rotate(name: str, archive_dir: str) -> None:
    with open(name, "rb") as log:
        data = log.read()
        with chdir(archive_dir):
            if os.path.exists(name):
                os.remove(name)
            with open(name, "wb") as out:
                out.write(data)


def rotate_by_os_chdir(name: str, archive_dir: str) -> bytes:
    with open(name, "rb") as log:
        data = log.read()
        os.chdir(archive_dir)
        os.remove(name)
    return data


def removed_before_the_move(name: str, archive_dir: str) -> None:
    with open(name, "rb") as log:
        log.read()
        os.remove(name)
        with contextlib.chdir(archive_dir):
            print(os.listdir("."))


def _archive(name: str, archive_dir: str) -> None:
    os.chdir(archive_dir)
    os.remove(name)


def through_a_helper_moving(name: str, archive_dir: str) -> None:
    with open(name, "rb") as log:
        log.read()
        _archive(name, archive_dir)
"#;

/// Changes after a loop whose test joins two tests by `and` or `or`: the path stays the parameter.
const LOOPS: &str = r#""""Changes after a loop whose test joins two tests."""

import os


def drain(path: str, attempts: int) -> None:
    with open(path, encoding="utf-8") as handle:
        done = False
        while not done and attempts > 0:
            done = bool(handle.read())
        os.remove(path)


def drain_either(path: str, first: str, second: str) -> None:
    with open(path, encoding="utf-8") as handle:
        while first or second:
            first = handle.read()
        os.remove(path)
"#;

/// Changes around loops over a listing (`os.scandir`), which closes itself where it runs out of
/// items, and over a file, which a loop never closes.
const LISTINGS: &str = r#""""Changes around the loops of a handle held by a `with`."""

import os
import shutil


def listing_deleted_in_the_loop(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
            shutil.rmtree(directory)


def listing_deleted_in_an_inner_loop(directory: str, names: list[str]) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            for name in names:
                shutil.rmtree(directory)


def listing_left_only_by_break(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            if entry.is_file():
                break
        else:
            return
        shutil.rmtree(directory)


def listing_left_only_by_break_or_a_raise(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            if entry.is_file():
                break
        else:
            raise FileNotFoundError(directory)
        shutil.rmtree(directory)


def listing_run_out_before_the_change(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
        shutil.rmtree(directory)


def listing_left_by_break_or_run_out(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            if entry.is_file():
                break
        shutil.rmtree(directory)


def listing_run_out_in_the_else(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            print(entry.name)
        else:
            shutil.rmtree(directory)


def listing_run_out_before_the_end_of_the_else(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            if entry.is_dir():
                continue
            print(entry.name)
        else:
            print("done")
        shutil.rmtree(directory)


def listing_run_out_after_a_return(directory: str) -> str | None:
    with os.scandir(directory) as entries:
        for entry in entries:
            if entry.is_dir():
                return entry.name
        shutil.rmtree(directory)
    return None


def listing_run_out_in_nested_loops(directory: str, names: list[str]) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            for name in names:
                print(name)
        shutil.rmtree(directory)


def listing_taken_item_by_item(directory: str) -> None:
    with os.scandir(directory) as entries:
        while next(entries, None) is not None:
            continue
        shutil.rmtree(directory)


def listing_closed_after_break(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            break
        entries.close()
        shutil.rmtree(directory)


def listing_deleted_after_its_with(directory: str) -> None:
    with os.scandir(directory) as entries:
        for entry in entries:
            break
    shutil.rmtree(directory)


def listing_failing_before_the_change(directory: str) -> None:
    with os.scandir(directory) as entries:
        try:
            for entry in entries:
                print(entry.name)
        except OSError:
            shutil.rmtree(directory)


def listing_failing_before_the_cleanup(directory: str) -> None:
    with os.scandir(directory) as entries:
        try:
            for entry in entries:
                print(entry.name)
        finally:
            shutil.rmtree(directory)


def file_deleted_after_the_loop(path: str) -> None:
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            print(line)
        os.remove(path)


def file_deleted_after_break(path: str) -> None:
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            break
        os.remove(path)


def file_deleted_in_the_loop(path: str) -> None:
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            os.remove(path)


def file_deleted_in_the_else(path: str) -> None:
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            print(line)
        else:
            os.remove(path)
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
    p.write("pkg/gated.py", GATED);
    // No report: `upper_after_close` (the `with` ends first), every function of `silent.py`, the
    // tests of `gated.py` that keep the change off Windows, `Journal.compact`, whose handle an
    // attribute keeps open from `__init__`, which the rule does not follow yet, and
    // `compact_while_reading`, whose path reaches the helper as an attribute of a local object.
    let expected = [
        "pkg/gated.py:114: `platforms_grown` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 112) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated.py:73: `posix_or_forced` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 71) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated.py:80: `windows_among` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 78) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated.py:87: `among_given` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 85) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/journal.py:32: `upper_in_place` calls `pkg.publish.publish`, which replaces `path` (`os.replace`), while the handle from `pathlib.Path.open` (line 31) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/journal.py:43: `upper_by_keyword` calls `pkg.publish.publish`, which replaces `path` (`os.replace`), while the handle from `builtins.open` (line 42) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:102: `mapped` deletes `path` (`os.remove`) while the handle from `mmap.mmap` (line 99) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:108: `database` deletes `path` (`os.remove`) while the handle from `sqlite3.connect` (line 106) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:114: `archive` deletes `path` (`pathlib.Path.unlink`) while the handle from `zipfile.ZipFile` (line 112) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:128: `through_two_calls` calls `pkg.reported._drop_twice_removed`, which deletes `path` (`os.remove`), while the handle from `builtins.open` (line 126) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:141: `Store.discard_while_reading` calls `pkg.reported.Store._discard_index`, which deletes `self.root / \"index.json\"` (`os.remove`), while the handle from `builtins.open` (line 139) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:153: `checked_through_its_name` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 151) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:20: `delete_while_open` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 16) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:27: `joined` deletes `directory / \"state.json\"` (`os.remove`) while the handle from `builtins.open` (line 25) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:33: `joined_path` deletes `base / \"a\" / \"b.txt\"` (`pathlib.Path.unlink`) while the handle from `pathlib.Path.open` (line 31) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:44: `staged_path` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 42) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:54: `read_log` calls `pkg.reported._drop_log`, which deletes `pkg.reported.LOG` (`os.remove`), while the handle from `builtins.open` (line 52) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:64: `Settings.reset_while_reading` deletes `self.name` (`os.remove`) while the handle from `builtins.open` (line 62) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:70: `remove_directory_above` deletes `base` (`shutil.rmtree`) while the handle from `builtins.open` (line 68) holds `base / \"x.txt\"` below it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:76: `publish_temporary` moves `staged.name` (`os.replace`) while the handle from `tempfile.NamedTemporaryFile` (line 74) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:82: `replace_onto_open` replaces `path` (`os.replace`) while the handle from `pathlib.Path.open` (line 80) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:88: `built_twice` deletes `base / \"a\" / \"b.txt\"` (`pathlib.Path.unlink`) while the handle from `builtins.open` (line 86) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/reported.py:94: `converted` deletes `base / \"data.bin\"` (`os.unlink`) while the handle from `builtins.open` (line 92) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn a_change_kept_off_windows_by_a_helper_or_after_a_move_of_the_working_directory() {
    let p = Project::new("eff125_helpers");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/compat.py", COMPAT);
    p.write("pkg/rebound.py", REBOUND);
    p.write("pkg/patch.py", PATCH);
    p.write("pkg/starred.py", STARRED);
    p.write("pkg/star_source.py", STAR_SOURCE);
    p.write("pkg/dynamic.py", DYNAMIC);
    p.write("pkg/gated_calls.py", GATED_CALLS);
    p.write("pkg/cleanup.py", CLEANUP);
    p.write("pkg/cwd.py", CWD);
    p.write("pkg/loops.py", LOOPS);
    // No report: the helpers of `compat.py` that keep Windows out (in their module, through a
    // module import, a method), a local set only tested, a module tuple, a helper raising on
    // Windows before it calls the one making the change, changes after the holder or a helper
    // changes the working directory.
    let expected = [
        "pkg/cleanup.py:35: `through_a_logged_helper` calls `pkg.cleanup._remove_logged`, which deletes `path` (`os.unlink`), while the handle from `builtins.open` (line 33) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/cwd.py:29: `removed_before_the_move` deletes `name` (`os.remove`) while the handle from `builtins.open` (line 27) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:101: `helper_patched_elsewhere` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 99) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:108: `helper_star_rebound` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 106) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:115: `helper_set_through_globals` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 113) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:122: `helper_method_rebound` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 120) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:139: `local_set_handed_on` deletes `path` (`os.unlink`) while the handle from `builtins.open` (line 137) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:152: `local_set_grown_by_a_closure` deletes `path` (`os.unlink`) while the handle from `builtins.open` (line 150) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:66: `helper_letting_windows_in` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 64) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:73: `helper_given_a_flag` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 71) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:80: `helper_rebound_after` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 78) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:87: `helper_set_from_a_function` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 85) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/gated_calls.py:94: `helper_replaced_by_an_import` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 92) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/loops.py:11: `drain` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 7) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/loops.py:18: `drain_either` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 15) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn a_listing_stays_open_until_its_loop_runs_out_of_items() {
    let p = Project::new("eff125_listings");
    p.write("pyproject.toml", PYPROJECT);
    p.write("pkg/__init__.py", "");
    p.write("pkg/listings.py", LISTINGS);
    // No report: a change after a loop over a listing that can run out of items (the listing
    // closes itself there), also one `break` can leave, a change in the `else` clause, after a
    // `while` taking the items by `next`, after `close()` and after the `with`, and a change in
    // a handler or a `finally` of a `try` around the loop (the listing closes itself when it
    // fails). A loop over a file never closes it.
    let expected = [
        "pkg/listings.py:11: `listing_deleted_in_the_loop` deletes `directory` (`shutil.rmtree`) while the handle from `os.scandir` (line 8) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:136: `file_deleted_after_the_loop` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 133) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:143: `file_deleted_after_break` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 140) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:149: `file_deleted_in_the_loop` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 147) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:157: `file_deleted_in_the_else` deletes `path` (`os.remove`) while the handle from `builtins.open` (line 153) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:18: `listing_deleted_in_an_inner_loop` deletes `directory` (`shutil.rmtree`) while the handle from `os.scandir` (line 15) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:28: `listing_left_only_by_break` deletes `directory` (`shutil.rmtree`) while the handle from `os.scandir` (line 22) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
        "pkg/listings.py:38: `listing_left_only_by_break_or_a_raise` deletes `directory` (`shutil.rmtree`) while the handle from `os.scandir` (line 32) holds it open: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)",
    ];
    assert_eq!(reports(&p), expected);
}
