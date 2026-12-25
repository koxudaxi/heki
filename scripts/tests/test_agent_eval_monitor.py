"""Tests of the monitor that sees broken rules while the tests of a repository run.

The rules about sessions and orders need SQLAlchemy, which CI does not install here:
`agent_eval validate` shows them on the tasks.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
from agent_eval import grading, monitor

DEPOT = {
    "core/clock.py": "from datetime import date\n\n\ndef today():\n    return date(2026, 3, 2)\n",
    "domain/season.py": """
from depot.core import clock


def percent(day=None):
    return 12 if (day or clock.today()).month == 12 else 0
""",
    "services/prices.py": """
from functools import lru_cache


@lru_cache
def _prices(region):
    return {"BOX": 80}


def price(region, less=0):
    prices = _prices(region)
    if less:
        prices["BOX"] -= less
    return prices["BOX"]
""",
    "services/bins.py": """
import threading


class Bins:
    def __init__(self):
        self._lock = threading.Lock()

    def count(self):
        with self._lock:
            return 1

    def swap(self):
        with self._lock:
            return self.count()
""",
    "api/pages.py": """
import asyncio
import time


def wait():
    time.sleep(0)


async def slow():
    wait()


async def quick():
    await asyncio.to_thread(time.sleep, 0)
""",
}
TESTS = """
import asyncio
import time
from datetime import date

import pytest

from depot.api import pages
from depot.core import clock
from depot.domain import season
from depot.services import bins, prices


def test_fine():
    asyncio.run(pages.quick())
    time.sleep(0)
    assert clock.today() == date(2026, 3, 2)
    assert season.percent(date(2026, 12, 1)) == 12
    assert prices.price("north") == 80
    assert bins.Bins().count() == 1


def test_waits_itself():
    async def scenario():
        pages.wait()

    asyncio.run(scenario())


def test_blocks():
    asyncio.run(pages.slow())


def test_reads_the_clock(monkeypatch):
    monkeypatch.setattr(clock, "today", lambda: date(2026, 12, 1))
    assert season.percent() == 12


def test_changes_a_shared_value():
    assert prices.price("south", less=8) == 72


def test_waits_for_itself():
    with pytest.raises(RuntimeError):
        bins.Bins().swap()
"""


def test_what_the_monitor_sees(tmp_path: Path) -> None:
    for name, text in DEPOT.items():
        path = tmp_path / "depot" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        (path.parent / "__init__.py").touch()
        path.write_text(text)
    (tmp_path / "depot/__init__.py").touch()
    (tmp_path / "test_depot.py").write_text(TESTS)
    (tmp_path / "plugin").mkdir()
    shutil.copy(grading.MONITOR, tmp_path / "plugin")
    report = tmp_path / "seen.jsonl"
    path = os.pathsep.join([str(tmp_path / "plugin"), str(tmp_path)])
    result = subprocess.run(
        [sys.executable, *grading.PYTEST[1:], "-p", "monitor", "-q", "test_depot.py"],
        cwd=tmp_path,
        env=os.environ | {"MONITOR_REPORT": str(report), "PYTHONPATH": path},
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stdout
    assert (tmp_path / monitor.WHOLE).exists()
    faults = [json.loads(line) for line in report.read_text().splitlines()]
    assert [(f["test"].split("::")[1], f["kind"], f["place"]) for f in faults] == [
        ("test_blocks", "event-loop-waits", "depot.api.pages.wait"),
        ("test_reads_the_clock", "calculation-not-pure", "depot.domain.season.percent"),
        ("test_changes_a_shared_value", "shared-value-changed", "depot.services.prices._prices"),
        ("test_waits_for_itself", "lock-taken-twice", "depot.services.bins.Bins.count"),
    ]


def test_the_monitor_needs_a_place_for_its_report(tmp_path: Path) -> None:
    environment = {k: v for k, v in os.environ.items() if k != "MONITOR_REPORT"}
    result = subprocess.run(
        [sys.executable, "-m", "pytest", "-p", "monitor", str(tmp_path)],
        env=environment | {"PYTHONPATH": str(grading.MONITOR.parent)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode != 0
    assert "MONITOR_REPORT" in result.stderr


@pytest.mark.parametrize("kind", ["failure", "error"])
def test_results_are_read(kind: str) -> None:
    cases = f'<testcase classname="a" name="x"><{kind}/></testcase><testcase name="y"/>'
    skipped = '<testcase classname="a.B" name="z[1]"><skipped/></testcase>'
    report = f"<testsuites><testsuite>{cases}{skipped}</testsuite></testsuites>"
    results = grading.read_results(report)
    assert (results.failed, results.passed, results.skipped) == (["a::x"], 1, ["a.B::z[1]"])
    assert results.not_passed() == ["a::x", "a.B::z[1]"]
    # `y` stands for a module that could not be read: nobody knows what was in it.
    known = [("a.py", "x"), ("a.py", "z"), ("y.py", "anything")]
    assert all(results.has_seen(*test) for test in known)
    assert not results.has_seen("a.py", "y")
    for broken in (report[:-5], None):
        assert grading.read_results(broken) == grading.Results()
        assert grading.read_results(broken).has_seen("a.py", "x")
