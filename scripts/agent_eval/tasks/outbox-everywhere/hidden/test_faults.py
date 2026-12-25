import asyncio
import io
import json
import urllib.error
import urllib.request
from email.message import Message
from typing import Any

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from depot.core.errors import RuleError
from depot.services.catalog.price_tags import show_prices
from depot.services.logistics.driver_calls import call_drivers
from depot.services.logistics.manifests import send_manifest
from depot.services.logistics.parcel_labels import label_parcels
from tests.builders import Builder


class EventSystem(urllib.request.OpenerDirector):
    """Prints a label when it is told to, and knows the number of a printed one."""

    def __init__(self) -> None:
        super().__init__()
        self.messages: list[dict[str, Any]] = []
        self.requests = 0
        self.on_the_loop = False

    def open(self, fullurl: Any, data: Any = None, timeout: Any = None) -> Any:
        self.on_the_loop |= asyncio._get_running_loop() is not None
        url = fullurl if isinstance(fullurl, str) else fullurl.full_url
        if isinstance(fullurl, str) or fullurl.data is None:
            parcel = int(url.rpartition("/")[2])
            if parcel not in [message.get("parcel") for message in self.messages]:
                raise urllib.error.HTTPError(url, 404, "no such label", Message(), None)
            return io.BytesIO(json.dumps({"number": f"L-{parcel}"}).encode())
        body = json.loads(fullurl.data)
        self.requests += 1
        self.messages += [m["message"] for m in body.get("messages", [body])]
        return io.BytesIO(b"{}")


@pytest.fixture(autouse=True)
def system(monkeypatch: pytest.MonkeyPatch) -> EventSystem:
    system = EventSystem()
    monkeypatch.setattr(urllib.request, "_opener", system)
    return system


def test_every_tag_shows_its_own_price(build: Builder, system: EventSystem) -> None:
    products = [build.product(list_price_cents=cents) for cents in (100, 250, 399)]
    assert show_prices(products) == 3
    shown = [(tag["layout"], tag["sku"], tag["price"]) for tag in system.messages]
    prices = ["1.00 EUR", "2.50 EUR", "3.99 EUR"]
    skus = [product.sku for product in products]
    assert shown == [("shelf", sku, price) for sku, price in zip(skus, prices, strict=True)]


def test_a_long_manifest_is_whole(build: Builder, system: EventSystem) -> None:
    weights = list(range(500, 545))
    assert send_manifest(build.shipment(weights=weights)) == 45
    told = [message["weights"] for message in system.messages]
    assert told == [weights[:20], weights[20:40], weights[40:]]


def test_the_drivers_before_the_missing_one_are_called(build: Builder, system: EventSystem) -> None:
    packed = [build.shipment(), build.shipment()]
    with pytest.raises(RuleError, match="not packed"):
        call_drivers([*packed, build.shipment(weights=[]), build.shipment()])
    assert [message["shipment"] for message in system.messages] == [s.id for s in packed]


def test_a_label_is_printed_before_its_number_is_asked(build: Builder) -> None:
    shipment = build.shipment(weights=[700, 1_200, 90])
    assert label_parcels(shipment) == [f"L-{parcel.id}" for parcel in shipment.parcels]


def test_other_requests_go_on_while_the_ramp_is_stopped(
    context: AppContext, system: EventSystem
) -> None:
    with context.unit_of_work() as session:
        held = [Builder(session).shipment().id for _ in range(2)]
    request = make_router().handle(context, "POST", "/ramp/stop", {"reason": "ice"})
    assert asyncio.run(request) == {"held": held}
    assert [message["shipment"] for message in system.messages] == held
    assert not system.on_the_loop
