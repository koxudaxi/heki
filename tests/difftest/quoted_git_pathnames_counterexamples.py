#!/usr/bin/env python3
"""Counterexamples of `DATA105`'s exact claim, one or more per premise. Each function lists the
files of a git repository and uses the listed lines as file names. `main()` builds a repository
holding `tests/test_café.py` and shows that the base shapes do not find the file, and that each
counterexample finds it or uses no name. `crates/heki/tests/e2e_data105.rs` asserts that heki
reports the base shapes and none of the counterexamples.

Usage: python3 tests/difftest/quoted_git_pathnames_counterexamples.py   (exit status 0 = all hold)
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
from pathlib import Path

NAME = "tests/test_caf\u00e9.py"


def _git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, check=True
    ).stdout


def found_files(root: Path) -> list[bool]:
    return [(root / name).is_file() for name in _git(root, "ls-files").splitlines()]


def selected_tests(root: Path) -> list[str]:
    return [name for name in _git(root, "ls-files").splitlines() if name.startswith("tests/")]


# Quoted listing: `-z` writes each name as it is.
def found_files_z(root: Path) -> list[bool]:
    names = _git(root, "ls-files", "-z").split("\0")
    return [(root / name).is_file() for name in names if name]


# Quoted listing: `core.quotepath` off writes the bytes above 0x7f as they are.
def found_files_unquoted(root: Path) -> list[bool]:
    names = _git(root, "-c", "core.quotepath=off", "ls-files").splitlines()
    return [(root / name).is_file() for name in names]


# Quoted listing: a command listing no pathnames.
def subjects(root: Path) -> set[str]:
    return set(_git(root, "log", "--format=%s").splitlines())


# Used as a name: the lines are only counted.
def count(root: Path) -> int:
    return len(_git(root, "ls-files").splitlines())


def main() -> int:
    # A configuration of the machine running this could turn `core.quotepath` off.
    os.environ["GIT_CONFIG_GLOBAL"] = os.devnull
    os.environ["GIT_CONFIG_NOSYSTEM"] = "1"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "tests").mkdir()
        (root / NAME).write_text("", encoding="utf-8")
        _git(root, "init", "-q")
        _git(root, "add", ".")
        _git(root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "caf\u00e9")
        failures = []
        if found_files(root) != [False]:
            failures.append("base: a listed line named the file")
        if selected_tests(root) != []:
            failures.append("base: a listed line matched the folder of the file")
        ran = {
            "Quoted listing: -z": found_files_z(root) == [True],
            "Quoted listing: core.quotepath off": found_files_unquoted(root) == [True],
            "Quoted listing: a command listing no pathnames": subjects(root) == {"caf\u00e9"},
            "Used as a name: the lines counted": count(root) == 1,
        }
    failures.extend(f"{name}: does not hold" for name, held in ran.items() if not held)
    for failure in failures:
        print(f"FAIL {failure}")
    total = len(ran) + 2
    print(f"{total - len(failures)} of {total} cases hold")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
