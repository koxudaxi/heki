"""The states an order can be in, and the steps between them."""

from __future__ import annotations

from depot.core.errors import RuleError
from depot.models.sales.order import Order, OrderStatus

NEXT = {
    OrderStatus.NEW: {OrderStatus.CONFIRMED, OrderStatus.CANCELLED},
    OrderStatus.CONFIRMED: {OrderStatus.SHIPPED, OrderStatus.CANCELLED},
    OrderStatus.SHIPPED: set[OrderStatus](),
    OrderStatus.CANCELLED: set[OrderStatus](),
}
OPEN = (OrderStatus.NEW, OrderStatus.CONFIRMED)


def can_become(order: Order, status: OrderStatus) -> bool:
    return status in NEXT[OrderStatus(order.status)]


def set_status(order: Order, status: OrderStatus) -> None:
    """Put the order into a state, if that is a step it can take."""
    if not can_become(order, status):
        raise RuleError(f"order {order.serial} is {order.status} and cannot become {status}")
    order.status = status
