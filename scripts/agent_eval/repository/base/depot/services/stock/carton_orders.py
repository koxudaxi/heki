"""Which cartons have to be bought."""

from __future__ import annotations

from depot.integrations.warehouse.cartons import carton_sizes, cartons_left

ENOUGH = 200


def cartons_to_order() -> dict[str, int]:
    """How many cartons of each size are missing."""
    left = {size.name: cartons_left(size.name) for size in carton_sizes()}
    return {name: ENOUGH - count for name, count in left.items() if count < ENOUGH}
