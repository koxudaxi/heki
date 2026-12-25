"""Requests of the people at the ramp."""

from __future__ import annotations

from depot.core import clock
from depot.core.context import AppContext
from depot.core.events import publish
from depot.core.offload import offload
from depot.core.routing import Payload, Router
from depot.repositories.logistics.shipments import ShipmentRepository

router = Router()


@router.post("/ramp/stop")
async def stop_the_ramp(context: AppContext, reason: str) -> Payload:
    """Hold back every shipment of today."""
    held = await offload(_leaving_today, context)
    for shipment_id in held:
        await offload(publish, "ramp.stop", {"shipment": shipment_id, "reason": reason})
    return {"held": held}


def _leaving_today(context: AppContext) -> list[int]:
    with context.unit_of_work() as session:
        return [shipment.id for shipment in ShipmentRepository(session).leaving_on(clock.today())]
