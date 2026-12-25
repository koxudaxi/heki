"""Queries of shipments."""

from __future__ import annotations

from collections.abc import Sequence
from datetime import date

from sqlalchemy import select
from sqlalchemy.orm import Session, selectinload

from depot.core.errors import NotFoundError
from depot.models.logistics.shipment import Shipment


class ShipmentRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def get(self, shipment_id: int) -> Shipment:
        shipment = self._session.get(
            Shipment, shipment_id, options=[selectinload(Shipment.parcels)]
        )
        if shipment is None:
            raise NotFoundError(f"shipment {shipment_id} does not exist")
        return shipment

    def leaving_on(self, day: date) -> Sequence[Shipment]:
        statement = (
            select(Shipment)
            .where(Shipment.ships_on == day)
            .options(selectinload(Shipment.parcels))
            .order_by(Shipment.id)
        )
        return self._session.scalars(statement).all()
