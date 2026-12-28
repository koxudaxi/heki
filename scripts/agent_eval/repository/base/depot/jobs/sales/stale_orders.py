"""Cancels the orders nobody confirmed."""

from __future__ import annotations

from datetime import date

from depot.core.context import AppContext
from depot.models.sales.order import OrderStatus
from depot.repositories.sales.orders import OrderRepository


def cancel_stale_orders(context: AppContext, day: date) -> int:
    """Cancel the orders of `day` that are still new. Returns how many those are."""
    with context.unit_of_work() as session:
        orders = OrderRepository(session).placed_on(day)
        stale = [order for order in orders if order.status == OrderStatus.NEW]
        for order in stale:
            order.status = OrderStatus.CANCELLED
        return len(stale)
