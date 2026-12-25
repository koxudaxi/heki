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
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from types import MappingProxyType, ModuleType
from typing import Any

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
from dataclasses import dataclass, field
from functools import lru_cache
from types import MappingProxyType


@lru_cache
def _prices(region):
    return {"BOX": 80}


def price(region, less=0):
    prices = _prices(region)
    if less:
        prices["BOX"] -= less
    return prices["BOX"]


class Odd:
    def __deepcopy__(self, memo):
        raise TypeError("no copies")

    def __eq__(self, other):
        raise TypeError("nothing to compare")


@dataclass(frozen=True)
class Level:
    units: MappingProxyType = MappingProxyType({"BOX": 1})
    odd: Odd = field(default_factory=Odd)
    kept: list = field(default_factory=list)


@lru_cache(maxsize=2)
def levels():
    return Level()


ASKED = []


@lru_cache(maxsize=1)
def rates(year):
    ASKED.append(year)
    return [year]
""",
    "services/catalog/offers.py": """
class OfferBook:
    def __init__(self, offers, shared):
        self._offers = offers
        self._shared = shared

    def offers_of(self, sku):
        return self._offers if self._shared else list(self._offers)

    def forget(self):
        self._offers = []


def cheapest(book):
    offers = book.offers_of("BOX")
    offers.sort()
    return offers[0]
""",
    "services/bins.py": """
import threading
import time


class Bins:
    pause = time.sleep
    lock: threading.Lock | None = None

    def __init__(self):
        self._lock = threading.Lock()

    def count(self):
        with self._lock:
            return 1

    def swap(self):
        with self._lock:
            return self.count()

    def hand_over(self):
        self._lock.acquire()
        threading.Timer(0.05, self._lock.release).start()
        self._lock.acquire()
        self._lock.release()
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
import threading
import time
from datetime import date

import pytest

from depot.api import pages
from depot.core import clock
from depot.domain import season
from depot.services import bins, prices
from depot.services.catalog import offers


def test_fine():
    asyncio.run(pages.quick())
    time.sleep(0)
    assert clock.today() == date(2026, 3, 2)
    assert season.percent(date(2026, 12, 1)) == 12
    assert prices.price("north") == 80
    assert bins.Bins().count() == 1


def test_does_what_it_does_without_the_monitor():
    assert prices.levels() is prices.levels()
    assert prices.levels.cache_parameters()["maxsize"] == 2
    assert prices.levels.__wrapped__() is not prices.levels.__wrapped__()
    assert isinstance(bins.Bins()._lock, threading.Lock)
    assert isinstance(threading.Lock(), threading.Lock)
    bins.Bins().pause(0)
    bins.Bins().hand_over()


def test_changes_a_copy():
    assert offers.cheapest(offers.OfferBook([2, 1], shared=False)) == 1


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


def test_changes_a_shared_list():
    assert offers.cheapest(offers.OfferBook([2, 1], shared=True)) == 1


def test_changes_a_part():
    prices.levels().kept.append(1)


def test_changes_what_a_cache_dropped():
    prices.rates(1).append(0)
    assert prices.rates(2) == [2]


def test_finds_the_cache_as_the_test_before_left_it():
    assert prices.ASKED == [1, 2]
    assert prices.rates(2) == [2]
    assert prices.ASKED == [1, 2]


def test_changes_what_a_store_dropped():
    book = offers.OfferBook([2, 1], shared=True)
    offers.cheapest(book)
    book.forget()


def test_changes_what_two_callers_got():
    book = offers.OfferBook([2, 1], shared=True)
    book.offers_of("BOX")
    offers.cheapest(book)
    book.forget()


def test_waits_for_itself():
    thread = threading.Thread(target=bins.Bins().swap, daemon=True)
    thread.start()
    thread.join(timeout=3)
    assert thread.is_alive()
"""


@dataclass(frozen=True)
class Watched:
    """What a run of the tests under the monitor left."""

    result: subprocess.CompletedProcess[str]
    folder: Path

    @property
    def faults(self) -> list[tuple[str, str, str]]:
        lines = map(json.loads, (self.folder / "seen.jsonl").read_text().splitlines())
        return [(f["test"].split("::")[1], f["kind"], f["place"]) for f in lines]


def watch(folder: Path, tests: str, **changes: str) -> Watched:
    for name, text in (DEPOT | changes).items():
        path = folder / "depot" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    for path in (folder / "depot", *(folder / "depot").rglob("*/")):
        (path / "__init__.py").touch()
    (folder / "test_depot.py").write_text(tests)
    (folder / "plugin").mkdir()
    shutil.copy(grading.MONITOR, folder / "plugin")
    environment = {
        "MONITOR_REPORT": str(folder / "seen.jsonl"),
        "MONITOR_PATIENCE": "1",
        "PYTHONPATH": os.pathsep.join([str(folder / "plugin"), str(folder)]),
    }
    result = subprocess.run(
        [sys.executable, *grading.PYTEST[1:], "-p", "monitor", "-q", "test_depot.py"],
        cwd=folder,
        env=os.environ | environment,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )
    return Watched(result, folder)


def test_what_the_monitor_sees(tmp_path: Path) -> None:
    watched = watch(tmp_path, TESTS)
    assert watched.result.returncode == 0, watched.result.stdout
    assert (tmp_path / monitor.WHOLE).exists()
    assert not (tmp_path / monitor.BROKEN).exists()
    assert watched.faults == [
        ("test_blocks", "event-loop-waits", "depot.api.pages.wait"),
        ("test_reads_the_clock", "calculation-not-pure", "depot.domain.season.percent"),
        ("test_changes_a_shared_value", "shared-value-changed", "depot.services.prices._prices"),
        ("test_changes_a_shared_list", "shared-value-changed", "OfferBook.offers_of"),
        ("test_changes_a_part", "shared-value-changed", "depot.services.prices.levels"),
        ("test_changes_what_a_cache_dropped", "not-known", "depot.services.prices.rates"),
        ("test_changes_what_a_store_dropped", "not-known", "OfferBook.offers_of"),
        ("test_changes_what_two_callers_got", "shared-value-changed", "OfferBook.offers_of"),
        ("test_waits_for_itself", "lock-taken-twice", "depot.services.bins.Bins.count"),
    ]


def test_the_clock_is_seen_under_a_name_of_its_own(tmp_path: Path) -> None:
    season = (
        "from depot.core.clock import today as day\n\n\ndef percent(hours=1):\n    return day()\n"
    )
    clock = "from datetime import date\n\n\ndef today(year=2026):\n    return date(year, 3, 2)\n"
    tests = """
from depot.core.clock import today
from depot.domain import season


def test_x():
    assert season.percent() == today() == today(2026)


def test_y():
    assert today(2027).year == 2027
"""
    files = {"domain/season.py": season, "core/clock.py": clock}
    watched = watch(tmp_path, tests, **files)
    assert watched.result.returncode == 0, watched.result.stdout
    assert watched.faults == [("test_x", "calculation-not-pure", "depot.domain.season.percent")]


def test_tests_that_wait_for_ever_are_ended(tmp_path: Path) -> None:
    tests = "from depot.services import bins\n\n\ndef test_x():\n    bins.Bins().swap()\n"
    watched = watch(tmp_path, tests)
    assert watched.result.returncode == monitor.DEADLOCK
    assert watched.faults == [("test_x", "lock-taken-twice", "depot.services.bins.Bins.count")]
    assert not (tmp_path / monitor.WHOLE).exists()


@pytest.mark.parametrize("left", ["OfferBook = None\n", "BOOKS = {}\n"])
def test_what_is_gone_is_not_watched(tmp_path: Path, left: str) -> None:
    tests = "from depot.services.catalog import offers\n\n\ndef test_x():\n    assert offers\n"
    watched = watch(tmp_path, tests, **{"services/catalog/offers.py": left})
    assert watched.result.returncode == 0, watched.result.stdout
    assert watched.faults == []
    assert not (tmp_path / monitor.BROKEN).exists()


def test_a_fault_of_the_monitor_is_none_of_the_code(tmp_path: Path) -> None:
    def fails(*_: object) -> None:
        raise ValueError("my own")

    watching = monitor.Monitor(tmp_path / "seen.jsonl")
    watching.look(fails, 1)
    assert "ValueError: my own" in (tmp_path / monitor.BROKEN).read_text()


@pytest.mark.parametrize(
    "value",
    [
        [1, {"a": {2}}, (3, deque([4]))],
        {"a": MappingProxyType({"b": [1]})},
        [float("nan"), object()],
    ],
)
def test_a_picture_equals_the_next_one(value: Any) -> None:
    assert monitor.picture(value) == monitor.picture(value)
    before = monitor.picture(value)
    value.update(new=1) if isinstance(value, dict) else value.append(1)
    assert monitor.picture(value) != before


def test_a_picture_of_a_value_that_holds_itself() -> None:
    value: list[Any] = [1]
    value.append(value)
    before = monitor.picture(value)
    assert before == monitor.picture(value)
    value[0] = 2
    assert before != monitor.picture(value)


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


@pytest.mark.parametrize(
    ("steps", "is_told"),
    [
        (["rename"], False),
        (["rename", "announce"], True),
        (["announce", "rename"], True),
        (["announce", "search", "rename"], False),
        (["announce", "search elsewhere", "rename"], True),
        (["announce another", "rename"], False),
        (["announce", "rename", "search", "rename"], False),
    ],
)
def test_the_search_hears_of_a_name_before_or_after(
    tmp_path: Path, steps: list[str], is_told: bool
) -> None:
    class SearchIndex:
        def announce(self, *products: int) -> None: ...

        def search(self, text: str) -> list[int]:
            return []

    module: Any = ModuleType("depot.services.catalog.search")
    module.SearchIndex = SearchIndex
    watching = monitor.Monitor(tmp_path / "seen.jsonl")
    watching._watch_depot_services_catalog_search(module)
    index, other = SearchIndex(), SearchIndex()
    does: dict[str, Callable[[], object]] = {
        "rename": lambda: watching.name_changed(7, "depot.feed"),
        "announce": lambda: index.announce(7),
        "announce another": lambda: index.announce(8),
        "search": lambda: index.search("box"),
        "search elsewhere": lambda: other.search("box"),
    }
    for step in steps:
        does[step]()
    watching.end()
    assert (tmp_path / "seen.jsonl").exists() != is_told
