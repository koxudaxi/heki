"""Tests of the end of the orders nobody confirmed."""

from __future__ import annotations

from datetime import date

from depot.core.context import AppContext
from depot.jobs.sales.stale_orders import cancel_stale_orders
from depot.models.sales.order import OrderStatus
from depot.repositories.sales.orders import OrderRepository
from tests.builders import Builder

DAY = date(2025, 11, 3)


def test_only_new_orders_are_cancelled(context: AppContext) -> None:
    with context.unit_of_work() as session:
        build = Builder(session)
        for status in (OrderStatus.NEW, OrderStatus.CONFIRMED, OrderStatus.SHIPPED):
            build.order(placed_on=DAY, status=status)
    assert cancel_stale_orders(context, DAY) == 1
    with context.unit_of_work() as session:
        found = [order.status for order in OrderRepository(session).placed_on(DAY)]
    assert found == ["cancelled", "confirmed", "shipped"]
