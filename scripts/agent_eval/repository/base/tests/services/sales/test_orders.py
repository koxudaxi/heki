"""Tests of the life of an order, the accounts, the pick lists and the mails."""

from __future__ import annotations

from datetime import date

import pytest
from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.core import clock
from depot.core.errors import NotFoundError, RuleError
from depot.models.sales.order import OrderStatus, OrderStatusChange
from depot.services.sales.accounts import AccountDesk
from depot.services.sales.lifecycle import OrderLifecycle
from depot.services.sales.notices import cancellation_notice, dispatch_notice
from depot.services.sales.pick_lists import as_text, pick_list
from depot.services.stock.reservations import ReservationDesk
from tests.builders import MONDAY, Builder


def test_an_order_goes_from_new_to_shipped(session: Session, build: Builder) -> None:
    box = build.product("Folding box")
    order = build.order(lines=[(box, 4)])
    reservations = ReservationDesk()
    lifecycle = OrderLifecycle(session, reservations)
    lifecycle.confirm(order)
    assert reservations.units_of(box.sku) == 4
    lifecycle.ship(order)
    assert reservations.units_of(box.sku) == 0
    assert order.status == OrderStatus.SHIPPED
    steps = session.scalars(select(OrderStatusChange).order_by(OrderStatusChange.id)).all()
    assert [(step.old, step.new) for step in steps] == [
        ("new", "confirmed"),
        ("confirmed", "shipped"),
    ]


def test_a_shipped_order_cannot_be_cancelled(session: Session, build: Builder) -> None:
    order = build.order(status=OrderStatus.SHIPPED)
    with pytest.raises(RuleError, match="cannot become cancelled"):
        OrderLifecycle(session, ReservationDesk()).cancel(order, "too late")


def test_an_account_is_closed_once(
    session: Session, build: Builder, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(clock, "today", lambda: MONDAY)
    customer = build.customer()
    desk = AccountDesk(session, ReservationDesk())
    assert desk.close(customer.id).closed_on == MONDAY
    assert desk.overview(customer.id).closed
    with pytest.raises(RuleError, match="closed already"):
        desk.close(customer.id)
    assert desk.reopen(customer.id).closed_on is None


def test_the_overview_counts_open_orders(session: Session, build: Builder) -> None:
    customer = build.customer("Hansen KG")
    order = build.order(customer, [(build.product(), 3)])
    build.order(customer, status=OrderStatus.SHIPPED)
    reservations = ReservationDesk()
    OrderLifecycle(session, reservations).confirm(order)
    overview = AccountDesk(session, reservations).overview(customer.id)
    assert (overview.open_orders, overview.reserved_units) == (1, 3)
    with pytest.raises(NotFoundError):
        AccountDesk(session, reservations).overview(-1)


def test_the_pick_list_has_the_open_lines_of_the_day(session: Session, build: Builder) -> None:
    box, foil = build.product("Folding box"), build.product("Stretch foil")
    order = build.order(lines=[(box, 2), (foil, 1)])
    build.order(status=OrderStatus.CANCELLED)
    build.order(placed_on=date(2026, 3, 3))
    rows = pick_list(session, MONDAY)
    assert [(row.serial, row.sku, row.quantity) for row in rows] == [
        (order.serial, box.sku, 2),
        (order.serial, foil.sku, 1),
    ]
    assert as_text(rows).splitlines()[1].endswith("Stretch foil")


def test_the_mails_name_the_customer(build: Builder) -> None:
    order = build.order(build.customer("Hansen KG"), [(build.product("Folding box"), 2)])
    shipment = build.shipment(order, weights=[800, 900])
    mail = dispatch_notice(order, shipment)
    assert "Dear Hansen KG," in mail
    assert "in 2 parcels." in mail
    assert "  2 x Folding box" in mail
    assert "nobody pays: " not in cancellation_notice(order, "nobody pays")
    assert "nobody pays." in cancellation_notice(order, "nobody pays")
