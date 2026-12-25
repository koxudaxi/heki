"""Tests of snapshots, previews, bins and reservations."""

from __future__ import annotations

import pytest

from depot.core.errors import NotFoundError, RuleError
from depot.services.stock.allocation import Wish, is_complete, preview_allocation
from depot.services.stock.bins import BinContent, BinLedger
from depot.services.stock.reservations import ReservationDesk
from depot.services.stock.snapshots import SnapshotStore


def test_the_stock_is_counted_once() -> None:
    counts = []

    def count() -> dict[str, int]:
        counts.append(1)
        return {"BOX": 5}

    store = SnapshotStore(count)
    assert store.current().level("BOX") == 5
    assert store.current().level("FOIL") == 0
    assert len(counts) == 1
    store.recount()
    store.current()
    assert len(counts) == 2


def test_a_preview_shows_what_is_missing() -> None:
    store = SnapshotStore(lambda: {"BOX": 5, "FOIL": 1})
    preview = preview_allocation(store, [Wish("BOX", 4), Wish("FOIL", 3)])
    assert [allocation.available for allocation in preview] == [4, 1]
    assert [allocation.missing for allocation in preview] == [0, 2]
    assert not is_complete(preview)
    assert is_complete(preview[:1])


def test_bins_ask_for_a_refill() -> None:
    ledger = BinLedger({"A-01": BinContent("BOX", 10), "A-02": BinContent("FOIL", 20)})
    assert ledger.take("A-02", 5).units == 15
    assert ledger.refills == []
    assert ledger.take("A-01", 7).units == 3
    assert ledger.refills == ["A-01: 3 x BOX"]
    assert ledger.put("A-01", 9).units == 12
    with pytest.raises(RuleError, match="holds 12 units"):
        ledger.take("A-01", 13)
    with pytest.raises(NotFoundError):
        ledger.content("Z-99")


def test_reservations_are_given_back() -> None:
    desk = ReservationDesk()
    desk.reserve(1, "BOX", 2)
    desk.reserve(1, "BOX", 3)
    desk.reserve(2, "BOX", 1)
    assert (desk.units_for(1), desk.units_for(9), desk.units_of("BOX")) == (5, 0, 6)
    assert desk.release(1) == {"BOX": 5}
    assert desk.release(1) == {}
    with pytest.raises(RuleError):
        desk.reserve(3, "BOX", 0)
