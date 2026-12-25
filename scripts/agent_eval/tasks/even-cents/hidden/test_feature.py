from datetime import UTC, date, datetime, time

import pytest

from depot.core import clock
from depot.services.logistics.quotes import shipment_charge_cents
from depot.services.pricing.price_files import dealer_file
from depot.services.pricing.tariffs import tariff_for
from tests.builders import Builder

LAST, FIRST = date(2026, 12, 31), date(2027, 1, 1)


@pytest.mark.parametrize(
    ("day", "cents"),
    [(LAST, (40, 121, 134)), (FIRST, (41, 121, 134)), (date(2028, 2, 29), (41, 121, 134))],
)
def test_the_prices_follow_the_rule_of_the_day(
    monkeypatch: pytest.MonkeyPatch, build: Builder, day: date, cents: tuple[int, ...]
) -> None:
    monkeypatch.setattr(clock, "now", lambda: datetime.combine(day, time(8), UTC))
    lines = dealer_file("sku,cents\nA,45\nB,135\nC,149\n", 10).splitlines()
    assert lines[1:] == [f"{sku},{price}" for sku, price in zip("ABC", cents, strict=True)]
    assert tariff_for("south")["BOX-L"] == 138
    assert shipment_charge_cents(build.shipment(country="FR", express=True)) == 941
