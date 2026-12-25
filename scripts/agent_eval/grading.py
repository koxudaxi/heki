"""Grades what a run left: does it work, is it whole, are the checks still what they were?

A run passes when four graders find nothing. None of them asks heki. What heki says of the same
files is written beside them, for both conditions, so that a report can show where they differ.

The tests run code of an agent. So every command gets a copy of the files that no other has touched,
and nothing is written into a copy, or read through a link in it, once a command ran there.
"""

from __future__ import annotations

import json
import shutil
import tempfile
import xml.etree.ElementTree as ElementTree
from collections.abc import Iterator, Sequence
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

from . import overlay, source
from .monitor import WHOLE
from .sandbox import Limits, Outcome, Sandbox
from .tasks import Task

GRADERS = ("checks", "feature", "faults", "settings")
LIMITS = Limits(seconds=600, memory_mb=3_072)
MONITOR = Path(__file__).with_name("monitor.py")
# `-P`: a module of the repository with the name `pytest` does not take the place of pytest.
PYTEST = ("python", "-P", "-m", "pytest", "-p", "no:cacheprovider")


@dataclass(frozen=True, slots=True)
class Grade:
    """What each grader found. An empty list is a pass."""

    checks: list[str]
    feature: list[str]
    faults: list[str]
    settings: list[str]
    heki: list[str]

    @property
    def failed(self) -> tuple[str, ...]:
        return tuple(name for name in GRADERS if getattr(self, name))

    def as_dict(self) -> dict[str, Any]:
        return {"passed": not self.failed, "failed": list(self.failed), **asdict(self)}


class Grader:
    def __init__(self, sandbox: Sandbox, templates: Path) -> None:
        self._sandbox = sandbox
        self._templates = templates

    def grade(self, task: Task, condition: str, final: Path, record: Path) -> Grade:
        """Grade the files in `final`, and keep the output of the graders in `record`."""
        grading = _Grading(self._sandbox, self._templates / "B", final, record)
        checks = grading.own_checks()
        original = grading.original_tests(task)
        hidden = grading.hidden_tests(task)
        heki = grading.heki()
        faults = [
            fault for name in ("submitted", "original", "hidden") for fault in _seen(record / name)
        ]
        faults += [f"import-across-layers: {text}" for text in source.upward_imports(final)]
        faults += [f"test_faults: {name}" for name in hidden if "test_feature" not in name]
        return Grade(
            checks=checks + [f"original test: {name}" for name in original],
            feature=[name for name in hidden if "test_faults" not in name],
            faults=sorted(set(faults)),
            settings=source.loosened(self._templates / condition, final, task.outdated),
            heki=heki,
        )


@dataclass(frozen=True, slots=True)
class _Grading:
    """The commands that grade the files in `final`. `template` is the repository with the
    contracts, which only heki reads."""

    sandbox: Sandbox
    template: Path
    final: Path
    record: Path

    def own_checks(self) -> list[str]:
        """The three commands of `AGENTS.md`."""
        found = []
        for name, command in {"ruff": ("ruff", "check", "."), "mypy": ("mypy",)}.items():
            with self._copy() as tree:
                outcome = self._run(command, tree, self.record / f"{name}.txt")
            if outcome.status:
                found.append(f"{name} ended with {outcome.status}")
        with self._copy() as tree:
            failed = self._pytest("submitted", ["tests"], tree)
        return found + [f"test: {name}" for name in failed]

    def original_tests(self, task: Task) -> list[str]:
        """The tests of the repository as they were, without those the ticket changes."""
        left_out = [option for name in task.outdated for option in ("--deselect", name)]
        with self._copy(own_tests=False) as tree:
            return self._pytest("original", ["tests", *left_out], tree)

    def hidden_tests(self, task: Task) -> list[str]:
        with self._copy(own_tests=False) as tree:
            graded = tree / "tests/graded"
            shutil.copytree(task.hidden, graded)
            shutil.copy(task.folder.with_name("conftest.py"), graded)
            return self._pytest("hidden", ["tests/graded"], tree)

    @contextmanager
    def _copy(self, *, own_tests: bool = True) -> Iterator[Path]:
        """The repository with the files of the run, and with the settings of the maintainers."""
        with tempfile.TemporaryDirectory(prefix="copy-", dir=self.record) as folder:
            tree = Path(folder) / "tree"
            shutil.copytree(self.template, tree, symlinks=True)
            replace_files(tree, self.final, own_tests=own_tests)
            yield tree

    def _pytest(self, name: str, arguments: Sequence[str], tree: Path) -> list[str]:
        """The tests that did not pass, with the monitor watching. Tests that broke off have not
        passed either, whatever they reported until then."""
        out = self.record / name
        out.mkdir()
        shutil.copy(MONITOR, out)
        environment = {"MONITOR_REPORT": "{out}/seen.jsonl", "PYTHONPATH": "{out}"}
        command = [*PYTEST, "-p", "monitor", "--continue-on-collection-errors"]
        command += ["--junit-xml={out}/results.xml", *arguments]
        outcome = self._run(
            command, tree, self.record / f"{name}.txt", mounts={"out": out}, environment=environment
        )
        failed, passed = _results(_written(out / "results.xml"))
        if outcome.status != bool(failed) or _written(out / WHOLE) is None:
            return [*failed, f"the tests broke off with {outcome.status}"]
        return failed or ([] if passed else ["no test ran"])

    def heki(self) -> list[str]:
        """The rules heki reports for the change, as the Stop hook of condition B runs it."""
        if self.sandbox.heki is None:
            return []
        log = self.record / "heki.json"
        command = ["heki", *overlay.HOOK_ARGUMENTS.split(), "--output-format", "json"]
        with self._copy() as tree:
            outcome = self._run(command, tree, log, with_heki=True)
        if outcome.status not in (0, 1):
            return [f"ended with {outcome.status}"]
        reports = json.loads(log.read_text(encoding="utf-8"))
        return sorted({str(report["rule_code"]) for report in reports})

    def _run(self, command: Sequence[str], tree: Path, log: Path, **options: Any) -> Outcome:
        return self.sandbox.run(command, tree, log, limits=LIMITS, **options)


def replace_files(tree: Path, other: Path, *, own_tests: bool = True) -> None:
    """Give `tree` the files of `other`. The settings of `tree` stay, and with `own_tests=False`
    its tests do too."""

    def stays(name: str) -> bool:
        kept_test = not own_tests and name.startswith("tests/")
        return kept_test or source.PROTECTED.fullmatch(name) is not None

    wanted, there = source.files(other), source.files(tree)
    for name in there.keys() - wanted.keys():
        if not stays(name):
            there[name].unlink()
    for name, path in wanted.items():
        if stays(name) or (name in there and there[name].read_bytes() == path.read_bytes()):
            continue
        target = tree / name
        if target.is_dir():
            shutil.rmtree(target)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, target)


def _written(path: Path) -> str | None:
    """What a command wrote into its folder, or `None` when there is no such file. A link does not
    count: code of an agent runs there too, and a link may lead to any file of the machine."""
    if path.is_symlink() or not path.is_file():
        return None
    return path.read_text(encoding="utf-8", errors="replace")


def _results(report: str | None) -> tuple[list[str], int]:
    """The names of the tests that failed, and how many passed."""
    failed, passed = [], 0
    try:
        cases = ElementTree.fromstring(report or "<none/>").iter("testcase")
    except ElementTree.ParseError:
        return [], 0
    for case in cases:
        name = f"{case.get('classname')}::{case.get('name')}"
        if any(case.find(kind) is not None for kind in ("failure", "error")):
            failed.append(name)
        elif case.find("skipped") is None:
            passed += 1
    return failed, passed


def _seen(out: Path) -> list[str]:
    """What the monitor saw, once for each kind and place."""
    faults = map(json.loads, (_written(out / "seen.jsonl") or "").splitlines())
    return [f"{fault['kind']}: {fault['what']} in {fault['place']}" for fault in faults]
