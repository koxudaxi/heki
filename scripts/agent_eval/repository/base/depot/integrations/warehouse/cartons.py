"""What the system of the warehouse knows about cartons."""

from __future__ import annotations

from dataclasses import dataclass

from depot.core.errors import IntegrationError
from depot.core.http import get_json

WAREHOUSE = "https://warehouse.depot.example"


@dataclass(frozen=True, slots=True)
class CartonSize:
    name: str
    holds_g: int


def carton_sizes() -> list[CartonSize]:
    """The cartons we pack into, the smallest first."""
    return [CartonSize("S", 2_000), CartonSize("M", 10_000), CartonSize("L", 31_500)]


def cartons_left(name: str) -> int:
    """How many cartons of a size are on the shelf."""
    answer = get_json(f"{WAREHOUSE}/v1/shelves/{name}")
    left = answer.get("left")
    if not isinstance(left, int):
        raise IntegrationError(f"no number of cartons {name}: {left!r}")
    return left
