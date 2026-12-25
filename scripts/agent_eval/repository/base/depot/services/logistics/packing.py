"""Advice for the packing table."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from depot.domain.logistics.charges import BULKY_FROM_G
from depot.integrations.warehouse.cartons import carton_sizes
from depot.models.logistics.shipment import Shipment

_CARTONS = ((2_000, "S"), (10_000, "M"), (BULKY_FROM_G, "L"))


@dataclass(frozen=True, slots=True)
class PackingAdvice:
    cartons: tuple[str, ...]
    needs_two_people: bool


class PackingAdvisor:
    def advise(self, shipment: Shipment) -> PackingAdvice:
        weights = [parcel.weight_g for parcel in shipment.parcels]
        return PackingAdvice(
            cartons=tuple(_carton(weight) for weight in weights),
            needs_two_people=_is_heavy(weights),
        )


def _carton(weight_g: int) -> str:
    return next((size.name for size in carton_sizes() if weight_g <= size.holds_g), "pallet")


def _is_heavy(weights: Sequence[int]) -> bool:
    return any(weight > BULKY_FROM_G for weight in weights)
