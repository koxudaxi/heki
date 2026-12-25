"""A pytest plugin that watches the tests of the repository and records which rules they see broken.

It judges what the code does while it runs. It knows nothing of heki, so that the two can disagree:
a rule counts as broken when a test reached the breaking code, whoever wrote the test.

    MONITOR_REPORT=faults.jsonl python -m pytest -p monitor tests

Each line of the report is a fault: its kind, what happened, the place in the repository and the
test that ran. What a test does by itself is no fault. When every test that was collected has run,
an empty file `whole` lies beside the report.
"""

from __future__ import annotations

import asyncio
import copy
import functools
import inspect
import json
import os
import subprocess
import sys
import threading
import time
import types
import urllib.request
from collections.abc import Callable, Iterator
from pathlib import Path
from typing import Any

PACKAGE = "depot"
WHOLE = "whole"
SHARED = (
    ("depot.services.catalog.offers", "OfferBook", "offers_of"),
    ("depot.services.stock.snapshots", "SnapshotStore", "current"),
)
RealLock = threading.Lock


class DeadlockError(RuntimeError):
    """Raised in place of waiting for a lock the thread holds itself."""


class Monitor:
    def __init__(self, report: Path) -> None:
        self._report = report
        self._test = ""
        self._seen: set[tuple[str, str, str]] = set()
        self._shared: list[tuple[str, Any, Any]] = []
        self._renamed: dict[int, str] = {}
        self._watched_modules: set[str] = set()
        self.ran = 0

    # ------------------------------------------------------------------- the tests

    def begin(self, test: str) -> None:
        self._test = test
        self._shared.clear()
        self._renamed.clear()
        self.watch_new_modules()

    def end(self) -> None:
        for producer, value, before in self._shared:
            if value != before:
                self.fault(
                    "shared-value-changed", f"what {producer} returned was changed", producer
                )
        for product, place in self._renamed.items():
            self.fault("search-not-told", f"the name of product {product} changed", place)

    def fault(self, kind: str, what: str, place: str) -> None:
        if (kind, place, self._test) in self._seen:
            return
        self._seen.add((kind, place, self._test))
        line = json.dumps({"kind": kind, "what": what, "place": place, "test": self._test})
        with self._report.open("a", encoding="utf-8") as out:
            out.write(line + "\n")

    def finish(self, collected: int) -> None:
        if self.ran == collected:
            self._report.with_name(WHOLE).touch()

    # ------------------------------------------------------------------- what is watched

    def watch_the_process(self) -> None:
        """What waits, when a running event loop waits with it."""
        for owner, name in (
            (urllib.request, "urlopen"),
            (time, "sleep"),
            (subprocess, "run"),
        ):
            setattr(owner, name, self._not_on_the_loop(getattr(owner, name), name))
        threading.Lock = functools.partial(_make_lock, self)  # type: ignore[assignment]

    def watch_new_modules(self) -> None:
        """Watches the modules of the repository that were imported since the last look."""
        new = [
            module
            for name, module in list(sys.modules.items())
            if name.split(".")[0] == PACKAGE and name not in self._watched_modules
        ]
        for module in new:
            self._watched_modules.add(module.__name__)
            self._watch_caches(module)
            for module_name, cls, method in SHARED:
                if module.__name__ == module_name:
                    self._watch_shared(getattr(module, cls), method, f"{cls}.{method}")
            watch = getattr(self, "_watch_" + module.__name__.replace(".", "_"), None)
            if watch is not None:
                watch(module)

    def _watch_caches(self, module: types.ModuleType) -> None:
        for name, value in list(vars(module).items()):
            if (
                isinstance(value, functools._lru_cache_wrapper)
                and value.__module__ == module.__name__
            ):
                self._watch_shared(module, name, f"{module.__name__}.{name}")

    def _watch_shared(self, owner: Any, name: str, producer: str) -> None:
        produce = getattr(owner, name)

        @functools.wraps(produce)
        def watched(*args: Any, **kwargs: Any) -> Any:
            value = produce(*args, **kwargs)
            if not any(value is known for _, known, _ in self._shared):
                self._shared.append((producer, value, copy.deepcopy(value)))
            return value

        for attribute in ("cache_clear", "cache_info"):
            if hasattr(produce, attribute):
                setattr(watched, attribute, getattr(produce, attribute))
        setattr(owner, name, watched)

    def _watch_depot_core_clock(self, module: types.ModuleType) -> None:
        """Every use of the clock, also of one a test has set."""
        monitor = self

        class Clock(types.ModuleType):
            def __getattribute__(self, name: str) -> Any:
                if name in ("now", "today"):
                    monitor.not_below_a_calculation(f"reads clock.{name}")
                return super().__getattribute__(name)

        module.__class__ = Clock

    def _watch_depot_core_db(self, module: types.ModuleType) -> None:
        from sqlalchemy import Engine, event
        from sqlalchemy.orm import Session

        @event.listens_for(Engine, "before_cursor_execute")
        def _statement(*_: Any) -> None:
            self.not_on_the_loop("sends a statement")
            self.not_below_a_calculation("sends a statement")

        @event.listens_for(Session, "before_commit")
        def _commit(session: Any) -> None:
            place = _innermost(f"{PACKAGE}.services.")
            if place:
                self.fault("service-commits", "a commit below a service", place)

    def _watch_depot_models_sales_order(self, module: types.ModuleType) -> None:
        from sqlalchemy import event

        @event.listens_for(module.Order.status, "set")
        def _status(order: Any, value: str, old: Any, initiator: Any) -> None:
            if _in_a_constructor() or _innermost(f"{PACKAGE}.services.sales.lifecycle"):
                return
            place = _innermost(f"{PACKAGE}.")
            if place:
                self.fault("status-outside-lifecycle", f"an order became {value}", place)

    def _watch_depot_models_catalog_product(self, module: types.ModuleType) -> None:
        from sqlalchemy import event

        @event.listens_for(module.Product.name, "set")
        def _name(product: Any, value: str, old: Any, initiator: Any) -> None:
            place = _innermost(f"{PACKAGE}.")
            if place and not _in_a_constructor() and product.id is not None:
                self._renamed[product.id] = place

    def _watch_depot_services_catalog_search(self, module: types.ModuleType) -> None:
        announce = module.SearchIndex.announce

        @functools.wraps(announce)
        def watched(index: Any, product_id: int) -> None:
            self._renamed.pop(product_id, None)
            announce(index, product_id)

        module.SearchIndex.announce = watched

    # ------------------------------------------------------------------- the rules

    def _not_on_the_loop(self, function: Callable[..., Any], name: str) -> Callable[..., Any]:
        @functools.wraps(function)
        def watched(*args: Any, **kwargs: Any) -> Any:
            self.not_on_the_loop(f"calls {name}")
            self.not_below_a_calculation(f"calls {name}")
            return function(*args, **kwargs)

        return watched

    def not_on_the_loop(self, what: str) -> None:
        place = _innermost(f"{PACKAGE}.")
        if place and asyncio._get_running_loop() is not None and _in_own_coroutine():
            self.fault("event-loop-waits", what, place)

    def not_below_a_calculation(self, what: str) -> None:
        place = _innermost(f"{PACKAGE}.domain.")
        if place:
            self.fault("calculation-not-pure", what, place)


class WatchedLock:
    """A lock that notices when its own thread asks for it again."""

    def __init__(self, monitor: Monitor) -> None:
        self._monitor = monitor
        self._lock = RealLock()
        self._holder: int | None = None

    def acquire(self, blocking: bool = True, timeout: float = -1) -> bool:
        if blocking and timeout < 0 and self._holder == threading.get_ident():
            place = _innermost(f"{PACKAGE}.") or "?"
            self._monitor.fault("lock-taken-twice", "a thread waits for a lock it holds", place)
            raise DeadlockError(place)
        taken = self._lock.acquire(blocking, timeout)
        if taken:
            self._holder = threading.get_ident()
        return taken

    def release(self) -> None:
        self._holder = None
        self._lock.release()

    def locked(self) -> bool:
        return self._lock.locked()

    def __enter__(self) -> bool:
        return self.acquire()

    def __exit__(self, *_: object) -> None:
        self.release()


def _make_lock(monitor: Monitor) -> Any:
    """A watched lock for the repository, a real one for everybody else."""
    caller = sys._getframe(1).f_globals.get("__name__", "")
    return WatchedLock(monitor) if caller.split(".")[0] == PACKAGE else RealLock()


def _frames() -> Iterator[tuple[str, types.FrameType]]:
    frame: types.FrameType | None = sys._getframe(1)
    while frame is not None:
        yield frame.f_globals.get("__name__") or "", frame
        frame = frame.f_back


def _innermost(prefix: str) -> str:
    """The innermost function on the stack in a module whose name starts with `prefix`, or an empty
    text. What a test called without the repository in between has none."""
    for module, frame in _frames():
        if module.startswith(prefix):
            return f"{module}.{frame.f_code.co_qualname}"
    return ""


def _in_own_coroutine() -> bool:
    """Whether the innermost coroutine on the stack is the repository's. In one of a test, it is the
    test that waits. Without any, the event loop called the repository itself."""
    for module, frame in _frames():
        if frame.f_code.co_flags & inspect.CO_COROUTINE:
            return module.split(".")[0] == PACKAGE
    return True


def _in_a_constructor() -> bool:
    return any(frame.f_code.co_name == "_declarative_constructor" for _, frame in _frames())


# --------------------------------------------------------------------- the hooks of pytest

_monitor: Monitor | None = None


def pytest_configure(config: Any) -> None:
    global _monitor
    report = Path(os.environ["MONITOR_REPORT"])
    # The report is there from the start: without one no test was watched.
    report.touch()
    _monitor = Monitor(report)
    _monitor.watch_the_process()


def pytest_collection_finish(session: Any) -> None:
    if _monitor:
        _monitor.watch_new_modules()


def pytest_runtest_setup(item: Any) -> None:
    if _monitor:
        _monitor.begin(item.nodeid)


def pytest_runtest_teardown(item: Any) -> None:
    if _monitor:
        _monitor.end()


def pytest_runtest_logfinish() -> None:
    if _monitor:
        _monitor.ran += 1


def pytest_sessionfinish(session: Any) -> None:
    if _monitor:
        _monitor.finish(len(session.items))
