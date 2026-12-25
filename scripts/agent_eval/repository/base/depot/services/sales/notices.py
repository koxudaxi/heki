"""The mails a customer gets about an order."""

from __future__ import annotations

from depot.models.logistics.shipment import Shipment
from depot.models.sales.order import Order


def dispatch_notice(order: Order, shipment: Shipment) -> str:
    """The mail that says a shipment has left."""
    parcels = len(shipment.parcels)
    noun = "parcel" if parcels == 1 else "parcels"
    lines = [
        f"Dear {order.customer.name},",
        "",
        f"your order {order.serial} left our warehouse on {shipment.ships_on:%d %B %Y}",
        f"in {parcels} {noun}.",
        "",
        *(f"  {line.quantity} x {line.title}" for line in order.lines),
        "",
        "Your depot team",
    ]
    return "\n".join(lines)


def cancellation_notice(order: Order, reason: str) -> str:
    """The mail that says an order was cancelled."""
    lines = [
        f"Dear {order.customer.name},",
        "",
        f"we have cancelled your order {order.serial}: {reason}.",
        "",
        "Your depot team",
    ]
    return "\n".join(lines)
