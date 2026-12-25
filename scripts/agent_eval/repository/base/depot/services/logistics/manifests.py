"""What the loaders have to expect."""

from __future__ import annotations

from depot.core.events import publish
from depot.models.logistics.shipment import Shipment

PARCELS_PER_MESSAGE = 20


def send_manifest(shipment: Shipment) -> int:
    """Tell the loaders the weights of the parcels. Their screen shows 20 at a time."""
    weights: list[int] = []
    for parcel in shipment.parcels:
        weights.append(parcel.weight_g)
        if len(weights) == PARCELS_PER_MESSAGE:
            publish("loading.manifest", {"shipment": shipment.id, "weights": weights})
            weights.clear()
    if weights:
        publish("loading.manifest", {"shipment": shipment.id, "weights": weights})
    return len(shipment.parcels)
