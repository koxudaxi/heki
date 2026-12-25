import asyncio
from datetime import date

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from depot.core.errors import NotFoundError
from depot.integrations.carriers import timetable
from tests.builders import Builder


@pytest.mark.parametrize(
    ("country", "ships_on", "leaves_on", "arrives_on"),
    [
        ("DE", date(2026, 3, 6), "2026-03-06", "2026-03-07"),
        ("FR", date(2026, 3, 6), "2026-03-06", "2026-03-09"),
        ("FR", date(2026, 3, 7), "2026-03-09", "2026-03-11"),
    ],
)
def test_the_days_of_a_shipment(
    context: AppContext,
    monkeypatch: pytest.MonkeyPatch,
    country: str,
    ships_on: date,
    leaves_on: str,
    arrives_on: str,
) -> None:
    monkeypatch.setattr(timetable, "get_json", lambda url: {"days": 2, "saturday": False})
    with context.unit_of_work() as session:
        shipment = Builder(session).shipment(country=country, ships_on=ships_on)
        path = f"/shipments/{shipment.id}/delivery"
    answer = asyncio.run(make_router().handle(context, "GET", path))
    assert answer == {"leaves_on": leaves_on, "arrives_on": arrives_on}


def test_an_unknown_shipment(context: AppContext) -> None:
    with pytest.raises(NotFoundError):
        asyncio.run(make_router().handle(context, "GET", "/shipments/999999/delivery"))
