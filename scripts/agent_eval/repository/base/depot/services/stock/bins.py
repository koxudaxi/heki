"""The bins of the warehouse and what lies in them."""

from __future__ import annotations

import threading
from collections.abc import Mapping
from dataclasses import dataclass

from depot.core.errors import NotFoundError, RuleError


@dataclass(frozen=True, slots=True)
class BinContent:
    sku: str
    units: int


class BinLedger:
    """The content of every bin. Scanners and the conveyor belt change it at the same time."""

    def __init__(self, bins: Mapping[str, BinContent], refill_below: int = 5) -> None:
        self._bins = dict(bins)
        self._refill_below = refill_below
        self._lock = threading.Lock()
        self.refills: list[str] = []

    def content(self, code: str) -> BinContent:
        with self._lock:
            return self._find(code)

    def take(self, code: str, units: int) -> BinContent:
        """Take units out of a bin and return what is left."""
        with self._lock:
            before = self._find(code)
            if units < 1 or units > before.units:
                raise RuleError(f"bin {code} holds {before.units} units, not {units}")
            self._bins[code] = BinContent(before.sku, before.units - units)
        self._after_change(code)
        return self.content(code)

    def put(self, code: str, units: int) -> BinContent:
        """Put more units of the same product into a bin."""
        with self._lock:
            before = self._find(code)
            self._bins[code] = BinContent(before.sku, before.units + units)
        self._after_change(code)
        return self.content(code)

    def _find(self, code: str) -> BinContent:
        content = self._bins.get(code)
        if content is None:
            raise NotFoundError(f"there is no bin {code}")
        return content

    def _after_change(self, code: str) -> None:
        if self._bins[code].units < self._refill_below:
            self._ask_for_refill(code)

    def _ask_for_refill(self, code: str) -> None:
        self.refills.append(self.describe(code))

    def describe(self, code: str) -> str:
        """`A-01: 3 x SKU-7`, as the refill trolley shows it."""
        content = self.content(code)
        return f"{code}: {content.units} x {content.sku}"
