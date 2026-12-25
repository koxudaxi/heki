"""The labels on the parcels."""

from __future__ import annotations

from depot.core.events import publish
from depot.integrations.warehouse.printers import printed_number
from depot.models.logistics.shipment import Shipment


def label_parcels(shipment: Shipment) -> list[str]:
    """Print a label for each parcel and note its number. Returns the numbers."""
    numbers: list[str] = []
    for parcel in shipment.parcels:
        publish("labels.print", {"parcel": parcel.id, "country": shipment.country})
        parcel.label = printed_number(parcel.id)
        numbers.append(parcel.label)
    return numbers
