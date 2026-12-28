"""Printing the labels of a shipment once more."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.repositories.logistics.shipments import ShipmentRepository


def drop_labels(session: Session, shipment_id: int) -> int:
    """Take the labels off all parcels of a shipment. Returns how many there were."""
    shipment = ShipmentRepository(session).get(shipment_id)
    labelled = [parcel for parcel in shipment.parcels if parcel.label is not None]
    for parcel in labelled:
        parcel.label = None
    session.commit()
    return len(labelled)
