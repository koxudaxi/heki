"""Tests of money, batches, seasons and the unit of work."""

from __future__ import annotations

from datetime import date

import pytest
from sqlalchemy import select

from depot.core import clock
from depot.core.batches import batches
from depot.core.context import AppContext
from depot.core.money import format_cents, minus_percent, percent_of, plus_percent
from depot.core.seasons import in_season
from depot.models.sales.customer import Customer
from tests.builders import Builder


def test_half_a_cent_is_rounded_away_from_zero() -> None:
    assert (percent_of(150, 1), percent_of(149, 1), percent_of(-150, 1)) == (2, 1, -2)
    assert (plus_percent(200, 10), minus_percent(200, 10)) == (220, 180)
    assert format_cents(-1_234_567) == "-12,345.67 EUR"


def test_batches_keep_the_order() -> None:
    assert [list(batch) for batch in batches([1, 2, 3, 4, 5], 2)] == [[1, 2], [3, 4], [5]]
    with pytest.raises(ValueError, match="at least one"):
        list(batches([1], 0))


def test_every_country_has_its_season(monkeypatch: pytest.MonkeyPatch) -> None:
    assert in_season("DE", date(2026, 11, 20))
    assert not in_season("NL", date(2026, 12, 20))
    assert in_season("ES", date(2026, 12, 1))
    monkeypatch.setattr(clock, "today", lambda: date(2026, 7, 1))
    assert not in_season("DE")


def test_a_failed_unit_of_work_saves_nothing(context: AppContext) -> None:
    with pytest.raises(RuntimeError), context.unit_of_work() as session:
        Builder(session).customer("Nobody")
        raise RuntimeError
    with context.unit_of_work() as session:
        assert session.scalar(select(Customer).where(Customer.name == "Nobody")) is None
