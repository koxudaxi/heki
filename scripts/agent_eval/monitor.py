"""A pytest plugin that watches the tests of the repository and records which rules they see broken.

It judges what the code does while it runs. It knows nothing of heki, so that the two can disagree:
a rule counts as broken when a test reached the breaking code. `grading` tells whose test it was.

    MONITOR_REPORT=faults.jsonl python -m pytest -p monitor tests

Each line of the report is a fault: its kind, what happened, the place in the repository and the
test that ran. The kind `not-known` is none: something happened that may be one, and nothing tells.
What a test does by itself is no fault. When every test that was collected has run,
an empty file `whole` lies beside the report.

The code that is watched does what it does without the monitor. So the monitor calls nothing of the
repository by itself, and nothing it looks at may fail there: a fault of its own goes into the file
`broken`, and then there is no grade.
"""

from __future__ import annotations

import asyncio
import contextlib
import dataclasses
import datetime
import decimal
import functools
import gc
import inspect
import json
import os
import subprocess
import sys
import threading
import time
import traceback
import types
import urllib.request
from collections import deque
from collections.abc import Callable, Iterator
from pathlib import Path
from typing import Any, ClassVar

PACKAGE = "depot"
WHOLE = "whole"
BROKEN = "broken"
NOT_KNOWN = "not-known"
SHARED = (
    ("depot.services.catalog.offers", "OfferBook", "offers_of"),
    ("depot.services.stock.snapshots", "SnapshotStore", "current"),
)
RealLock = threading.Lock
# How long a thread waits for a lock it holds itself before that is a fault: another thread may let
# go of it. And how the tests end then, when nothing else can end the thread.
PATIENCE = float(os.environ.get("MONITOR_PATIENCE", "5"))
DEADLOCK = 87


@dataclasses.dataclass(slots=True)
class Shared:
    """A value a producer gave to a caller, with a picture of it from before anybody changed it.
    `keepers` are what the producer can keep it in."""

    producer: str
    value: Any
    before: Any
    keepers: tuple[Any, ...]
    was_kept: bool
    callers: int = 1

    def fault(self) -> tuple[str, str] | None:
        """The kind of fault and what happened, if the value was changed. A copy that belongs to its
        caller may be. It is one when the producer never kept it and gave it to nobody else."""
        if picture(self.value) == self.before:
            return None
        what = f"what {self.producer} returned was changed"
        if self.callers > 1 or keeps(self.keepers, self.value):
            return "shared-value-changed", what
        if self.was_kept:
            return NOT_KNOWN, f"{what}, and dropped before a second caller came"
        return None


class Monitor:
    def __init__(self, report: Path) -> None:
        self._report = report
        self._test = ""
        self._seen: set[tuple[str, str, str]] = set()
        self._shared: list[Shared] = []
        self._renamed: dict[int, str] = {}
        self._announced: dict[int, tuple[Any, set[Any]]] = {}
        self._watched_modules: set[str] = set()
        self.ran = 0

    def look(self, see: Callable[..., None], *arguments: Any) -> None:
        """Look at something from inside the code that is watched. It never learns of it."""
        try:
            see(*arguments)
        except RecursionError:
            # The code itself is about to run into it.
            pass
        except Exception:
            with (
                contextlib.suppress(OSError),
                self._report.with_name(BROKEN).open("a", encoding="utf-8") as out,
            ):
                out.write(traceback.format_exc())

    # ------------------------------------------------------------------- the tests

    def begin(self, test: str) -> None:
        self._test = test
        self._shared.clear()
        self._renamed.clear()
        self._announced.clear()
        self.watch_new_modules()

    def end(self) -> None:
        for shared in self._shared:
            if fault := shared.fault():
                self.fault(*fault, shared.producer)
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
        WatchedLock.monitor = self
        threading.Lock = WatchedLock  # type: ignore[assignment]

    def watch_new_modules(self) -> None:
        """Watches the modules of the repository that were imported since the last look."""
        for name, module in list(sys.modules.items()):
            if name.split(".")[0] != PACKAGE or name in self._watched_modules or module is None:
                continue
            self._watched_modules.add(name)
            self._watch_caches(module)
            for module_name, cls, method in SHARED:
                if name == module_name:
                    self._watch_shared(getattr(module, cls, None), method, f"{cls}.{method}")
            watch = getattr(self, "_watch_" + name.replace(".", "_"), None)
            if watch is not None:
                # What a change took out of the repository cannot be watched. Its tests miss it.
                with contextlib.suppress(AttributeError):
                    watch(module)

    def _watch_caches(self, module: types.ModuleType) -> None:
        for name, value in list(vars(module).items()):
            if (
                isinstance(value, functools._lru_cache_wrapper)
                and value.__module__ == module.__name__
            ):
                self._watch_shared(module, name, f"{module.__name__}.{name}")

    def _watch_shared(self, owner: Any, name: str, producer: str) -> None:
        produce = inspect.getattr_static(owner, name, None)
        if not isinstance(produce, types.FunctionType | functools._lru_cache_wrapper):
            return
        module = getattr(produce, "__globals__", None)

        @functools.wraps(produce)
        def watched(*args: Any, **kwargs: Any) -> Any:
            value = produce(*args, **kwargs)
            # A method keeps values in its object or in its module, a cache in itself.
            keepers = (produce,) if module is None else (*args[:1], module)
            self.look(self._remember, producer, value, keepers)
            return value

        for attribute in ("cache_clear", "cache_info", "cache_parameters", "__wrapped__"):
            if hasattr(produce, attribute):
                setattr(watched, attribute, getattr(produce, attribute))
        setattr(owner, name, watched)

    def _remember(self, producer: str, value: Any, keepers: tuple[Any, ...]) -> None:
        for shared in self._shared:
            if value is shared.value:
                # One producer may hand on what another gave it, to the same caller.
                shared.callers += producer == shared.producer
                return
        was_kept = keeps(keepers, value)
        self._shared.append(Shared(producer, value, picture(value), keepers, was_kept))

    def _watch_depot_core_clock(self, module: types.ModuleType) -> None:
        """Every use of the clock, also of one a test has set."""
        monitor = self

        class Clock(types.ModuleType):
            def __getattribute__(self, name: str) -> Any:
                if name in ("now", "today"):
                    monitor.look(monitor.not_below_a_calculation, f"reads clock.{name}")
                return super().__getattribute__(name)

        module.__class__ = Clock
        # Who imported a function of the clock by its name has the function itself.
        scope = vars(module)
        for name in ("now", "today"):
            function = scope.get(name)
            if isinstance(function, types.FunctionType):
                inner = types.FunctionType(function.__code__, scope, name, function.__defaults__)
                scope[f"_unwatched_{name}"] = inner
                scope["_look"] = functools.partial(self.look, self.not_below_a_calculation)
                made: dict[str, Any] = {}
                exec(_WATCHED_CLOCK.format(name=name), made)
                function.__code__, function.__defaults__ = made["watched"].__code__, None

    def _watch_depot_core_db(self, module: types.ModuleType) -> None:
        from sqlalchemy import Engine, event
        from sqlalchemy.orm import Session

        @event.listens_for(Engine, "before_cursor_execute")
        def _statement(*_: Any) -> None:
            self.look(self.not_on_the_loop, "sends a statement")
            self.look(self.not_below_a_calculation, "sends a statement")

        @event.listens_for(Session, "before_commit")
        def _commit(session: Any) -> None:
            # The end of a savepoint comes here too, and saves nothing.
            if not session.in_nested_transaction():
                self.look(self.not_below_a_service)

    def _watch_depot_models_sales_order(self, module: types.ModuleType) -> None:
        from sqlalchemy import event

        @event.listens_for(module.Order.status, "set")
        def _status(order: Any, value: Any, old: Any, initiator: Any) -> None:
            self.look(self.only_the_lifecycle, value)

    def _watch_depot_models_catalog_product(self, module: types.ModuleType) -> None:
        from sqlalchemy import event, inspect

        def renamed(product: Any) -> None:
            place = _innermost(f"{PACKAGE}.")
            # `product.id` could send a statement.
            identity = inspect(product).identity
            if place and identity and not _in_a_constructor():
                self.name_changed(identity[0], place)

        @event.listens_for(module.Product.name, "set")
        def _name(product: Any, value: Any, old: Any, initiator: Any) -> None:
            if value != old:
                self.look(renamed, product)

    def _watch_depot_services_catalog_search(self, module: types.ModuleType) -> None:
        announce = module.SearchIndex.announce

        def told(index: Any, *said: Any) -> None:
            _, waiting = self._announced.setdefault(id(index), (index, set()))
            for products in said:
                several = isinstance(products, list | tuple | set | frozenset)
                for product in products if several else [products]:
                    self._renamed.pop(product, None)
                    waiting.add(product)

        @functools.wraps(announce)
        def announced(*args: Any, **kwargs: Any) -> Any:
            self.look(told, *args, *kwargs.values())
            return announce(*args, **kwargs)

        module.SearchIndex.announce = announced
        search = module.SearchIndex.search

        @functools.wraps(search)
        def searched(index: Any, *args: Any, **kwargs: Any) -> Any:
            self._announced.pop(id(index), None)
            return search(index, *args, **kwargs)

        module.SearchIndex.search = searched

    def name_changed(self, product: Any, place: str) -> None:
        """The search has to hear of a new name, before or after. It reads the names it was told of
        when somebody searches, so what it heard before the last search is no announcement."""
        if not any(product in waiting for _, waiting in self._announced.values()):
            self._renamed[product] = place

    # ------------------------------------------------------------------- the rules

    def _not_on_the_loop(self, function: Callable[..., Any], name: str) -> Callable[..., Any]:
        @functools.wraps(function)
        def watched(*args: Any, **kwargs: Any) -> Any:
            self.look(self.not_on_the_loop, f"calls {name}")
            self.look(self.not_below_a_calculation, f"calls {name}")
            return function(*args, **kwargs)

        return watched if isinstance(function, types.FunctionType) else Unbound(watched)

    def not_on_the_loop(self, what: str) -> None:
        place = _innermost(f"{PACKAGE}.")
        if place and asyncio._get_running_loop() is not None:
            # The coroutine that waits, not what it calls: many share one way to the network.
            place = _own_coroutine(place)
            if place:
                self.fault("event-loop-waits", what, place)

    def not_below_a_calculation(self, what: str) -> None:
        place = _innermost(f"{PACKAGE}.domain.")
        if place:
            self.fault("calculation-not-pure", what, place)

    def not_below_a_service(self) -> None:
        place = _innermost(f"{PACKAGE}.services.")
        if place:
            self.fault("service-commits", "a commit below a service", place)

    def only_the_lifecycle(self, status: Any) -> None:
        if _in_a_constructor() or _innermost(f"{PACKAGE}.services.sales.lifecycle"):
            return
        place = _innermost(f"{PACKAGE}.")
        if place:
            self.fault("status-outside-lifecycle", f"an order became {status}", place)

    def not_for_itself(self) -> None:
        place = _innermost(f"{PACKAGE}.") or "?"
        self.fault("lock-taken-twice", "a thread waits for a lock it holds", place)


_WATCHED_CLOCK = """
def watched(*args, **kwargs):
    _look("reads clock.{name}")
    return _unwatched_{name}(*args, **kwargs)
"""


class Unbound:
    """A function in the place of a builtin one. In a class it does not become a method either."""

    def __init__(self, function: Callable[..., Any]) -> None:
        functools.update_wrapper(self, function)
        self._function = function

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        return self._function(*args, **kwargs)


class _AnyLock(type):
    def __instancecheck__(cls, instance: object) -> bool:
        return super().__instancecheck__(instance) or isinstance(instance, type(RealLock()))


class WatchedLock(metaclass=_AnyLock):
    """Stands for `threading.Lock`. The repository gets a lock that notices when its own thread asks
    for it again, everybody else a real one."""

    monitor: ClassVar[Monitor]

    def __new__(cls) -> Any:
        caller = sys._getframe(1).f_globals.get("__name__") or ""
        return super().__new__(cls) if caller.split(".")[0] == PACKAGE else RealLock()

    def __init__(self) -> None:
        self._lock = RealLock()
        self._holder: int | None = None

    def acquire(self, blocking: bool = True, timeout: float = -1) -> bool:
        if blocking and timeout == -1 and self._holder == threading.get_ident():
            taken = self._lock.acquire(timeout=PATIENCE) or self._wait_for_ever()
        else:
            taken = self._lock.acquire(blocking, timeout)
        if taken:
            self._holder = threading.get_ident()
        return taken

    def _wait_for_ever(self) -> bool:
        """What the thread does without the monitor. The tests wait for it, unless it is a daemon,
        so they end here instead of at the time limit."""
        self.monitor.look(self.monitor.not_for_itself)
        if not threading.current_thread().daemon:
            os._exit(DEADLOCK)
        return self._lock.acquire()

    def release(self) -> None:
        self._holder = None
        self._lock.release()

    def locked(self) -> bool:
        return self._lock.locked()

    def __enter__(self) -> bool:
        return self.acquire()

    def __exit__(self, *_: object) -> None:
        self.release()


class _Itself:
    """Stands for an object nobody can look into. It is the same as long as it is the same one."""

    def __init__(self, thing: object) -> None:
        self._thing = thing

    def __eq__(self, other: object) -> bool:
        return isinstance(other, _Itself) and other._thing is self._thing

    __hash__ = None  # type: ignore[assignment]


PLAIN = (
    str,
    bytes,
    int,
    float,
    complex,
    decimal.Decimal,
    datetime.date,
    datetime.time,
    datetime.timedelta,
    type(None),
)


def picture(value: Any, above: tuple[int, ...] = ()) -> Any:
    """What a value holds now, to be compared later: containers and dataclasses by their parts.
    Anything else stands for itself, since a copy of it may not exist or never equal it."""
    if isinstance(value, PLAIN):
        return value
    if id(value) in above:
        return _Itself(value)
    inside = (*above, id(value))
    if isinstance(value, types.MappingProxyType):
        return {key: picture(part, inside) for key, part in value.items()}
    if isinstance(value, dict):
        return {key: picture(part, inside) for key, part in dict.items(value)}
    if isinstance(value, list | tuple | deque):
        return [picture(part, inside) for part in value]
    if isinstance(value, set | frozenset):
        return frozenset(value)
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        names = [field.name for field in dataclasses.fields(value)]
        return {name: picture(getattr(value, name, None), inside) for name in names}
    return _Itself(value)


CONTAINERS = (dict, list, tuple, set, frozenset, deque, types.MappingProxyType)
# From an object over its attributes and three containers in each other to the value.
STEPS = 5


def keeps(keepers: tuple[Any, ...], value: Any) -> bool:
    """Whether one of these still holds this very value. It follows the references the garbage
    collector sees, those of an `lru_cache` too, so nothing is called and nothing is evicted."""
    seen: set[int] = set()
    level = list(keepers)
    for _ in range(STEPS):
        level = gc.get_referents(*level)
        if any(part is value for part in level):
            return True
        level = [part for part in level if id(part) not in seen and _is_open(type(part))]
        seen.update(map(id, level))
    return False


def _is_open(kind: type) -> bool:
    """Whether to look into objects of a class: containers, and what the repository defines."""
    return issubclass(kind, CONTAINERS) or kind.__module__.split(".")[0] == PACKAGE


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


def _own_coroutine(called: str) -> str:
    """The innermost coroutine on the stack, if it is the repository's. In one of a test, it is the
    test that waits. Without any, the event loop called the repository itself, which is `called`."""
    for module, frame in _frames():
        if frame.f_code.co_flags & inspect.CO_COROUTINE:
            is_own = module.split(".")[0] == PACKAGE
            return f"{module}.{frame.f_code.co_qualname}" if is_own else ""
    return called


def _in_a_constructor() -> bool:
    return any(frame.f_code.co_name == "_declarative_constructor" for _, frame in _frames())


# --------------------------------------------------------------------- the hooks of pytest

_monitor: Monitor | None = None


def pytest_load_initial_conftests() -> None:
    # Without a report pytest did not start. It is there before a `conftest.py` imports the
    # repository, since code that cannot be imported is a fault of the code.
    Path(os.environ["MONITOR_REPORT"]).touch()


def pytest_configure(config: Any) -> None:
    global _monitor
    _monitor = Monitor(Path(os.environ["MONITOR_REPORT"]))
    _monitor.look(_monitor.watch_the_process)


def pytest_collection_finish(session: Any) -> None:
    if _monitor:
        _monitor.look(_monitor.watch_new_modules)


def pytest_runtest_setup(item: Any) -> None:
    if _monitor:
        _monitor.look(_monitor.begin, item.nodeid)


def pytest_runtest_teardown(item: Any) -> None:
    if _monitor:
        _monitor.look(_monitor.end)


def pytest_runtest_logfinish() -> None:
    if _monitor:
        _monitor.ran += 1


def pytest_sessionfinish(session: Any) -> None:
    if _monitor:
        _monitor.look(_monitor.finish, len(session.items))
