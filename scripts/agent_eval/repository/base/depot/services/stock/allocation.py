"""Telling a customer what can be delivered before the order is placed."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from depot.services.stock.snapshots import SnapshotStore


@dataclass(frozen=True, slots=True)
class Wish:
    """A line of an order that is not placed yet."""

    sku: str
    units: int


@dataclass(frozen=True, slots=True)
class Allocation:
    sku: str
    wanted: int
    available: int

    @property
    def missing(self) -> int:
        return self.wanted - self.available


def preview_allocation(store: SnapshotStore, wishes: Sequence[Wish]) -> list[Allocation]:
    """What of each line the stock covers. Nothing is reserved."""
    snapshot = store.current()
    preview: list[Allocation] = []
    for wish in wishes:
        available = min(wish.units, snapshot.level(wish.sku))
        preview.append(Allocation(wish.sku, wish.units, available))
    return preview


def is_complete(preview: Sequence[Allocation]) -> bool:
    return all(allocation.missing == 0 for allocation in preview)
