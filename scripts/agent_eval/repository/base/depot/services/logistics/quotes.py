"""What a shipment costs the customer."""

from __future__ import annotations

from depot.domain.logistics.charges import parcel_charge_cents
from depot.models.logistics.shipment import Shipment


def shipment_charge_cents(shipment: Shipment) -> int:
    """The charges of all parcels of a shipment."""
    return sum(
        parcel_charge_cents(parcel.weight_g, shipment.country, express=shipment.express)
        for parcel in shipment.parcels
    )
