"""Tests of what the other systems are told."""

from __future__ import annotations

import asyncio

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from depot.core.errors import RuleError
from depot.integrations.events.outbox import Outbox
from depot.jobs.logistics.departures import tell_departures
from depot.jobs.logistics.unpacked import report_unpacked
from depot.services.catalog.price_tags import show_prices
from depot.services.logistics.driver_calls import call_drivers
from depot.services.logistics.manifests import send_manifest
from depot.services.logistics.parcel_labels import label_parcels
from tests.builders import MONDAY, Builder
from tests.events import EventSystem


def test_an_outbox_sends_once(events: EventSystem) -> None:
    with Outbox() as outbox:
        outbox.add("a", {"n": 1})
        outbox.add("b", {"n": 2})
        assert events.requests == 0
    assert (events.requests, events.messages) == (1, [("a", {"n": 1}), ("b", {"n": 2})])


def test_an_outbox_sends_nothing_after_an_error(events: EventSystem) -> None:
    with pytest.raises(RuleError), Outbox() as outbox:
        outbox.add("a", {"n": 1})
        raise RuleError("no")
    assert events.requests == 0


def test_the_shops_hear_of_departures(context: AppContext, events: EventSystem) -> None:
    with context.unit_of_work() as session:
        build = Builder(session)
        first, second = build.shipment().id, build.shipment(country="FR").id
    assert tell_departures(context, MONDAY) == 2
    assert [message["id"] for _, message in events.messages] == [first, second]


def test_an_alarm_for_what_is_not_packed(context: AppContext, events: EventSystem) -> None:
    with context.unit_of_work() as session:
        empty = Builder(session).shipment(weights=[]).id
    assert report_unpacked(context, MONDAY) == 1
    assert events.messages == [("duty.alarm", {"place": "ramp", "text": f"not packed: {empty}"})]


def test_a_tag_shows_the_price(build: Builder, events: EventSystem) -> None:
    product = build.product(list_price_cents=1_250)
    assert show_prices([product]) == 1
    [(topic, tag)] = events.messages
    assert (topic, tag["sku"], tag["price"]) == ("price-tags.show", product.sku, "12.50 EUR")


def test_the_loaders_get_the_weights(build: Builder, events: EventSystem) -> None:
    assert send_manifest(build.shipment(weights=[700, 1_200])) == 2
    assert [message["weights"] for _, message in events.messages] == [[700, 1_200]]


def test_drivers_are_called_in_order(build: Builder, events: EventSystem) -> None:
    shipments = [build.shipment(), build.shipment()]
    assert call_drivers(shipments) == 2
    assert [message["shipment"] for _, message in events.messages] == [s.id for s in shipments]
    with pytest.raises(RuleError, match="not packed"):
        call_drivers([build.shipment(weights=[])])


def test_every_parcel_has_a_label(build: Builder, events: EventSystem) -> None:
    shipment = build.shipment(weights=[700, 1_200])
    assert label_parcels(shipment) == ["L-1", "L-1"]
    assert [message["parcel"] for _, message in events.messages] == [p.id for p in shipment.parcels]


def test_the_ramp_is_stopped(context: AppContext, events: EventSystem) -> None:
    with context.unit_of_work() as session:
        shipment_id = Builder(session).shipment().id
    request = make_router().handle(context, "POST", "/ramp/stop", {"reason": "ice"})
    assert asyncio.run(request) == {"held": [shipment_id]}
    assert events.messages == [("ramp.stop", {"shipment": shipment_id, "reason": "ice"})]
