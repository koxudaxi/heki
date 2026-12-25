"""Requests about shipments."""

from __future__ import annotations

from collections.abc import Sequence

from depot.core.context import AppContext
from depot.core.money import format_cents
from depot.core.offload import offload
from depot.core.routing import Payload, Router
from depot.models.logistics.shipment import Shipment
from depot.repositories.logistics.shipments import ShipmentRepository
from depot.services.logistics.packing import PackingAdvisor
from depot.services.logistics.quotes import shipment_charge_cents
from depot.services.logistics.splitting import ShipmentSplitter

router = Router()


@router.get("/shipments/{shipment_id}/packing")
async def show_packing(context: AppContext, shipment_id: int) -> Payload:
    shipment = await offload(_load, context, shipment_id)
    advice = PackingAdvisor().advise(shipment)
    return {"cartons": list(advice.cartons), "two_people": advice.needs_two_people}


@router.get("/shipments/{shipment_id}/charge")
async def show_charge(context: AppContext, shipment_id: int) -> Payload:
    shipment = await offload(_load, context, shipment_id)
    cents = shipment_charge_cents(shipment)
    return {"cents": cents, "text": format_cents(cents, context.settings.currency)}


@router.post("/shipments/{shipment_id}/split")
async def split_shipment(
    context: AppContext, shipment_id: int, parcel_ids: Sequence[int]
) -> Payload:
    return await offload(_split, context, shipment_id, parcel_ids)


def _load(context: AppContext, shipment_id: int) -> Shipment:
    with context.unit_of_work() as session:
        return ShipmentRepository(session).get(shipment_id)


def _split(context: AppContext, shipment_id: int, parcel_ids: Sequence[int]) -> Payload:
    with context.unit_of_work() as session:
        other = ShipmentSplitter(session).split(shipment_id, parcel_ids)
        return {"shipment": other.id, "parcels": len(other.parcels)}
