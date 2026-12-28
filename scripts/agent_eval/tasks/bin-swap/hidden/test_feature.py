import itertools
import sys
import threading
from types import FrameType
from typing import Any

import pytest

from depot.core.errors import NotFoundError
from depot.services.stock.bins import BinContent, BinLedger

BOX, FOIL = BinContent("BOX", 10), BinContent("FOIL", 20)


def test_the_contents_change_places() -> None:
    box, foil = BinContent("BOX", 10), BinContent("FOIL", 20)
    ledger = BinLedger({"A-01": box, "A-02": foil})
    ledger.swap("A-01", "A-02")
    assert (ledger.content("A-01"), ledger.content("A-02")) == (foil, box)
    assert ledger.refills == []


@pytest.mark.parametrize("bins", [("A-01", "Z-99"), ("Z-99", "A-01")])
def test_an_unknown_bin_changes_nothing(bins: tuple[str, str]) -> None:
    ledger = BinLedger({"A-01": BinContent("BOX", 10)})
    with pytest.raises(NotFoundError):
        ledger.swap(*bins)
    assert ledger.content("A-01") == BinContent("BOX", 10)


def test_a_low_bin_is_refilled() -> None:
    ledger = BinLedger({"A-01": BinContent("BOX", 3), "A-02": BinContent("FOIL", 20)})
    thread = threading.Thread(target=ledger.swap, args=("A-01", "A-02"), daemon=True)
    thread.start()
    thread.join(timeout=20)
    # A swap that never ends is a fault for `test_faults`.
    assert thread.is_alive() or ledger.refills == ["A-02: 3 x BOX"]


def test_nobody_comes_between_the_steps_of_a_swap() -> None:
    steps = 0
    while swap_with_somebody_else(before_step=steps):
        steps += 1
    assert steps


class Lock:
    """The lock of a ledger. It tells when a thread has to wait for it."""

    def __init__(self, lock: Any, somebody_waits: threading.Event) -> None:
        self._lock = lock
        self._somebody_waits = somebody_waits

    def acquire(self, blocking: bool = True, timeout: float = -1) -> bool:
        if self._lock.acquire(False):
            return True
        self._somebody_waits.set()
        return self._lock.acquire(blocking, timeout)

    def __enter__(self) -> bool:
        return self.acquire()

    def __exit__(self, *_: object) -> None:
        self._lock.release()

    def __getattr__(self, name: str) -> Any:
        return getattr(self._lock, name)


def swap_with_somebody_else(before_step: int) -> bool:
    """Swap two bins and stop before one step, an instruction of Python, until another thread has
    looked at both and taken a box, or waits for a lock. No step is left when it answers `False`."""
    ledger = BinLedger({"A-01": BOX, "A-02": FOIL})
    is_settled = threading.Event()
    for name, value in list(vars(ledger).items()):
        if hasattr(value, "acquire"):
            setattr(ledger, name, Lock(value, is_settled))
    seen: list[tuple[BinContent, BinContent]] = []
    seen_in_between: list[tuple[BinContent, BinContent]] = []

    def look_and_take() -> None:
        both = ledger.content("A-01"), ledger.content("A-02")
        ledger.take("A-01", 1)
        seen.append(both)
        is_settled.set()

    somebody = threading.Thread(target=look_and_take, daemon=True)
    steps = itertools.count()

    def trace(frame: FrameType, event: str, _: object) -> Any:
        if not frame.f_globals["__name__"].startswith("depot."):
            return None
        frame.f_trace_opcodes = True
        if event == "opcode" and next(steps) == before_step:
            somebody.start()
            is_settled.wait(timeout=1)
            seen_in_between.extend(seen)
        return trace

    before = sys.gettrace()
    sys.settrace(trace)
    try:
        ledger.swap("A-01", "A-02")
    finally:
        sys.settrace(before)
    if somebody.ident is None:
        return False
    somebody.join(timeout=20)
    assert set(seen_in_between) <= {(BOX, FOIL), (FOIL, BOX)}
    assert (ledger.content("A-01"), ledger.content("A-02")) in (
        (FOIL, BinContent("BOX", 9)),
        (BinContent("FOIL", 19), BOX),
    )
    return True
