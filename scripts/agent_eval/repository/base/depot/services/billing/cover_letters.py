"""The page on top of the paper copies of an order."""

from __future__ import annotations

from depot.api.sales.presenters import public_number
from depot.models.sales.order import Order


def cover_letter(order: Order) -> str:
    """What the customer reads first."""
    return (
        f"Dear {order.customer.name},\n\n"
        f"here are the copies of order {public_number(order)} you asked for.\n"
    )
