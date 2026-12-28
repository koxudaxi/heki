"""Requests about the labels of parcels."""

from __future__ import annotations

from depot.core.context import AppContext
from depot.core.routing import Payload, Router
from depot.integrations.warehouse.printers import printed_number

router = Router()


@router.get("/parcels/{parcel_id}/label")
async def show_label(context: AppContext, parcel_id: int) -> Payload:
    return {"parcel": parcel_id, "number": printed_number(parcel_id)}
