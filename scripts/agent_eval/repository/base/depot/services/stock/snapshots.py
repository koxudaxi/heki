"""The stock as it was at the last count."""

from __future__ import annotations

import threading
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from datetime import datetime

from depot.core import clock


@dataclass(frozen=True, slots=True)
class StockSnapshot:
    """The units of every product at one moment."""

    taken_at: datetime
    levels: Mapping[str, int]

    def level(self, sku: str) -> int:
        return self.levels.get(sku, 0)


class SnapshotStore:
    """Counts the stock once and keeps the result until the next count is asked for."""

    def __init__(self, count: Callable[[], Mapping[str, int]]) -> None:
        self._count = count
        self._lock = threading.Lock()
        self._newest: StockSnapshot | None = None

    def current(self) -> StockSnapshot:
        with self._lock:
            if self._newest is None:
                self._newest = StockSnapshot(clock.now(), dict(self._count()))
            return self._newest

    def recount(self) -> None:
        with self._lock:
            self._newest = None
