from datetime import date

import pytest

from depot.core import clock
from depot.services.logistics.quotes import shipment_charge_cents
from tests.builders import Builder


@pytest.mark.parametrize(
    ("country", "day", "express", "cents"),
    [
        ("DE", date(2026, 12, 1), False, 470),
        ("DE", date(2026, 12, 1), True, 659),
        ("DE", date(2026, 7, 1), False, 420),
        ("FR", date(2026, 12, 28), False, 753),
        ("NL", date(2026, 12, 28), False, 672),
    ],
)
def test_the_season_costs_more(
    build: Builder,
    monkeypatch: pytest.MonkeyPatch,
    country: str,
    day: date,
    express: bool,
    cents: int,
) -> None:
    monkeypatch.setattr(clock, "today", lambda: day)
    shipment = build.shipment(weights=[1_000, 1_000], country=country, ships_on=day, express=express)
    assert shipment_charge_cents(shipment) == 2 * cents


@pytest.mark.parametrize(
    ("today", "ships_on", "cents"),
    [(date(2026, 9, 1), date(2026, 12, 1), 470), (date(2026, 12, 1), date(2027, 2, 1), 420)],
)
def test_the_day_of_the_shipment_counts(
    build: Builder, monkeypatch: pytest.MonkeyPatch, today: date, ships_on: date, cents: int
) -> None:
    monkeypatch.setattr(clock, "today", lambda: today)
    assert shipment_charge_cents(build.shipment(ships_on=ships_on)) == cents
