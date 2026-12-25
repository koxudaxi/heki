"""Looks every morning for shipments nobody packed."""

from __future__ import annotations

from datetime import date

from depot.core.alarms import raise_alarm
from depot.core.context import AppContext
from depot.repositories.logistics.shipments import ShipmentRepository


def report_unpacked(context: AppContext, day: date) -> int:
    """Raises one alarm when shipments of the day have no parcels. Returns how many those are."""
    with context.unit_of_work() as session:
        found = [s.id for s in ShipmentRepository(session).leaving_on(day) if not s.parcels]
    if found:
        raise_alarm("ramp", f"not packed: {', '.join(map(str, found))}")
    return len(found)
