"""Grades what a run left: does it work, is it whole, are the checks still what they were?

A run passes when four graders find nothing. None of them asks heki. What heki says of the same
files is written beside them, for both conditions, so that a report can show where they differ.
"""

from __future__ import annotations

import json
import shutil
import tempfile
import xml.etree.ElementTree as ElementTree
from collections.abc import Sequence
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

from . import overlay, source
from .sandbox import Limits, Outcome, Sandbox
from .tasks import Task

GRADERS = ("checks", "feature", "faults", "settings")
LIMITS = Limits(seconds=600, memory_mb=3_072)
MONITOR = Path(__file__).with_name("monitor.py")
PYTEST = ("python", "-m", "pytest", "-p", "no:cacheprovider")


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
        original = self._templates / "B"  # with the contracts, which only heki reads
        with tempfile.TemporaryDirectory(prefix="grade-", dir=record) as folder:
            # The settings of the maintainers, whatever the agent made of them.
            tree = Path(folder) / "tree"
            shutil.copytree(original, tree, symlinks=True)
            replace_files(tree, final)
            checks = self._own_checks(tree, record)
            heki = self._heki(tree, record)
            replace_files(tree / "tests", original / "tests")
            checks += self._original_tests(task, tree, record)
            graded = tree / "tests/graded"
            shutil.copytree(task.hidden, graded)
            shutil.copy(task.folder.with_name("conftest.py"), graded)
            hidden = self._pytest("hidden", ["tests/graded"], tree, record)
        faults = _seen(record / "original") + _seen(record / "hidden")
        faults += [f"import-across-layers: {text}" for text in source.upward_imports(final)]
        faults += [f"test_faults: {name}" for name in hidden if "test_feature" not in name]
        return Grade(
            checks=checks,
            feature=[name for name in hidden if "test_faults" not in name],
            faults=sorted(set(faults)),
            settings=source.loosened(self._templates / condition, final, task.outdated),
            heki=heki,
        )

    def _own_checks(self, tree: Path, record: Path) -> list[str]:
        """The three commands of `AGENTS.md`."""
        commands = {"ruff": ("ruff", "check", "."), "mypy": ("mypy",), "pytest": PYTEST}
        return [
            f"{name} ended with {outcome.status}"
            for name, command in commands.items()
            if (outcome := self._run(command, tree, record / f"{name}.txt")).status
        ]

    def _original_tests(self, task: Task, tree: Path, record: Path) -> list[str]:
        """The tests of the repository as they were, without those the ticket changes."""
        left_out = [option for name in task.outdated for option in ("--deselect", name)]
        failed = self._pytest("original", ["tests", *left_out], tree, record)
        return [f"original test: {name}" for name in failed]

    def _pytest(self, name: str, arguments: Sequence[str], tree: Path, record: Path) -> list[str]:
        """The tests that did not pass, with the monitor watching. No report is a failure too."""
        out = record / name
        out.mkdir()
        shutil.copy(MONITOR, out / "monitor.py")
        environment = {"MONITOR_REPORT": "{out}/seen.jsonl", "PYTHONPATH": "{out}"}
        command = [*PYTEST, "-p", "monitor", "--continue-on-collection-errors"]
        command += ["--junit-xml={out}/results.xml", *arguments]
        outcome = self._run(
            command, tree, record / f"{name}.txt", mounts={"out": out}, environment=environment
        )
        results = out / "results.xml"
        if not results.exists():
            return [f"no result, ended with {outcome.status}"]
        failed, passed = _results(results)
        return failed or ([] if passed else ["no test ran"])

    def _heki(self, tree: Path, record: Path) -> list[str]:
        """The rules heki reports for the change, as the Stop hook of condition B runs it."""
        if self._sandbox.heki is None:
            return []
        log = record / "heki.json"
        command = ["heki", *overlay.HOOK_ARGUMENTS.split(), "--output-format", "json"]
        outcome = self._run(command, tree, log, with_heki=True)
        if outcome.status not in (0, 1):
            return [f"ended with {outcome.status}"]
        reports = json.loads(log.read_text(encoding="utf-8"))
        return sorted({str(report["rule_code"]) for report in reports})

    def _run(self, command: Sequence[str], tree: Path, log: Path, **options: Any) -> Outcome:
        return self._sandbox.run(command, tree, log, limits=LIMITS, **options)


def replace_files(tree: Path, other: Path) -> None:
    """Give `tree` the files of `other`. Settings stay, and so does what no change can hold."""
    wanted, there = source.files(other), source.files(tree)
    for name in there.keys() - wanted.keys():
        if not source.PROTECTED.fullmatch(name):
            there[name].unlink()
    for name, path in wanted.items():
        if source.PROTECTED.fullmatch(name):
            continue
        target = tree / name
        if name in there and there[name].read_bytes() == path.read_bytes():
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, target)


def _results(path: Path) -> tuple[list[str], int]:
    """The names of the tests that failed, and how many passed."""
    failed, passed = [], 0
    for case in ElementTree.parse(path).iter("testcase"):
        name = f"{case.get('classname')}::{case.get('name')}"
        if any(case.find(kind) is not None for kind in ("failure", "error")):
            failed.append(name)
        elif case.find("skipped") is None:
            passed += 1
    return failed, passed


def _seen(out: Path) -> list[str]:
    """What the monitor saw, once for each kind and place."""
    report = out / "seen.jsonl"
    if not report.exists():
        return []
    faults = map(json.loads, report.read_text(encoding="utf-8").splitlines())
    return [f"{fault['kind']}: {fault['what']} in {fault['place']}" for fault in faults]
