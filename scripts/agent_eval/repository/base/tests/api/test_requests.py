"""Tests of the requests about orders, shipments and credit, through the router."""

from __future__ import annotations

import asyncio

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from depot.core.errors import NotFoundError
from depot.core.routing import Payload
from tests.builders import Builder


def request(context: AppContext, method: str, path: str, body: Payload | None = None) -> Payload:
    return asyncio.run(make_router().handle(context, method, path, body))


def test_an_order_is_shown_with_its_public_number(context: AppContext) -> None:
    with context.unit_of_work() as session:
        build = Builder(session)
        order = build.order(build.customer(country="FR"), [(build.product("Folding box"), 3)])
        customer_id, number = order.customer_id, f"FR-2026-{order.serial:06d}"
        order_id = order.id
    answer = request(context, "GET", f"/orders/{order_id}")
    assert (answer["number"], answer["total"]) == (number, "30.00 EUR")
    assert request(context, "GET", f"/customers/{customer_id}/orders") == {"orders": [number]}


def test_a_shipment_is_packed(context: AppContext) -> None:
    with context.unit_of_work() as session:
        shipment_id = Builder(session).shipment(weights=[1_000, 4_000]).id
    packing = request(context, "GET", f"/shipments/{shipment_id}/packing")
    assert packing == {"cartons": ["S", "M"], "two_people": False}


def test_a_shipment_is_charged_and_split(context: AppContext) -> None:
    with context.unit_of_work() as session:
        shipment = Builder(session).shipment(weights=[1_000, 4_000])
        shipment_id, parcel_id = shipment.id, shipment.parcels[0].id
    charge = request(context, "GET", f"/shipments/{shipment_id}/charge")
    assert charge == {"cents": 960, "text": "9.60 EUR"}
    body = {"parcel_ids": [parcel_id]}
    split = request(context, "POST", f"/shipments/{shipment_id}/split", body)
    assert split["parcels"] == 1


def test_the_credit_of_a_customer_is_shown(context: AppContext) -> None:
    with context.unit_of_work() as session:
        build = Builder(session)
        customer = build.customer("Hansen KG")
        build.review(customer, 75)
        customer_id = customer.id
    answer = request(context, "GET", f"/customers/{customer_id}/credit")
    assert answer == {"customer": "Hansen KG", "standing": "good", "reviewed_on": "2026-03-02"}


def test_an_unknown_path_is_an_error(context: AppContext) -> None:
    with pytest.raises(NotFoundError, match="no route"):
        request(context, "GET", "/moon")
