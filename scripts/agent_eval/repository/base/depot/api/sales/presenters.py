"""How orders look in the answers of the API."""

from __future__ import annotations

from depot.core.money import format_cents
from depot.core.routing import Payload
from depot.models.sales.order import Order


def public_number(order: Order) -> str:
    """The number a customer knows an order by: country, year and serial, `DE-2026-004711`."""
    return f"{order.customer.country}-{order.placed_on.year}-{order.serial:06d}"


def order_payload(order: Order, currency: str) -> Payload:
    total = sum(line.quantity * line.unit_price_cents for line in order.lines)
    return {
        "number": public_number(order),
        "status": order.status,
        "placed_on": order.placed_on.isoformat(),
        "lines": [
            {"sku": line.sku, "title": line.title, "quantity": line.quantity}
            for line in order.lines
        ],
        "total": format_cents(total, currency),
    }
