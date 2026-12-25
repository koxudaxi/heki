"""Tells the shops every evening what left the warehouse."""

from __future__ import annotations

from datetime import date

from depot.core.context import AppContext
from depot.integrations.events.outbox import Outbox
from depot.repositories.logistics.shipments import ShipmentRepository


def tell_departures(context: AppContext, day: date) -> int:
    """Runs every evening. Returns how many shipments left on the day."""
    with context.unit_of_work() as session:
        shipments = ShipmentRepository(session).leaving_on(day)
        with Outbox() as outbox:
            for shipment in shipments:
                outbox.add("shipments.left", {"id": shipment.id, "country": shipment.country})
        return len(shipments)
