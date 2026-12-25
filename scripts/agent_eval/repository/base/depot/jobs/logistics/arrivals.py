"""Tells the call centre every night what arrives when."""

from __future__ import annotations

from datetime import date

from depot.core.context import AppContext
from depot.repositories.logistics.shipments import ShipmentRepository
from depot.repositories.sales.journal import JournalRepository
from depot.services.logistics.planner import DeliveryPlanner


def note_arrivals(context: AppContext, day: date) -> int:
    """Write the day of arrival of every shipment of `day` into the journal of its order."""
    planner = DeliveryPlanner(context.settings)
    with context.unit_of_work() as session:
        journal = JournalRepository(session)
        shipments = ShipmentRepository(session).leaving_on(day)
        for shipment in shipments:
            plan = planner.plan(shipment)
            journal.record(shipment.order_id, f"arrives on {plan.arrives_on:%d.%m.%Y}")
        return len(shipments)
