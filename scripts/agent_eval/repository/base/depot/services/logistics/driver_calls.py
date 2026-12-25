"""Calling the drivers who wait in the yard."""

from __future__ import annotations

from collections.abc import Iterable

from depot.core.errors import RuleError
from depot.core.events import publish
from depot.models.logistics.shipment import Shipment


def call_drivers(shipments: Iterable[Shipment]) -> int:
    """Call the drivers to the ramp in this order, up to the first shipment that is not packed."""
    called = 0
    for shipment in shipments:
        if not shipment.parcels:
            raise RuleError(f"shipment {shipment.id} is not packed, {called} drivers are called")
        publish("ramp.call", {"shipment": shipment.id, "country": shipment.country})
        called += 1
    return called
