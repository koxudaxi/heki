"""Sending an order in more than one shipment."""

from __future__ import annotations

from collections.abc import Collection

from sqlalchemy.orm import Session

from depot.core.errors import RuleError
from depot.models.logistics.shipment import Shipment
from depot.repositories.logistics.shipments import ShipmentRepository


class ShipmentSplitter:
    def __init__(self, session: Session) -> None:
        self._session = session
        self._shipments = ShipmentRepository(session)

    def split(self, shipment_id: int, parcel_ids: Collection[int]) -> Shipment:
        """Move parcels into a new shipment of the same order and return it."""
        shipment = self._shipments.get(shipment_id)
        moved = [parcel for parcel in shipment.parcels if parcel.id in parcel_ids]
        if len(moved) != len(set(parcel_ids)):
            raise RuleError(f"shipment {shipment_id} does not hold all of these parcels")
        if not moved or len(moved) == len(shipment.parcels):
            raise RuleError("a split leaves at least one parcel on each side")
        if any(parcel.label is not None for parcel in moved):
            raise RuleError("a parcel with a label cannot change its shipment")
        other = Shipment(
            order_id=shipment.order_id,
            country=shipment.country,
            ships_on=shipment.ships_on,
            express=shipment.express,
        )
        self._session.add(other)
        for parcel in moved:
            shipment.parcels.remove(parcel)
            other.parcels.append(parcel)
        self._session.flush()
        return other
