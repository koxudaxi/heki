"""The sales regions and the base prices, as the yearly price round set them."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass, field


@dataclass(frozen=True, slots=True)
class Region:
    name: str
    surcharge_percent: int
    specials: Mapping[str, int] = field(default_factory=dict)


REGIONS: Mapping[str, Region] = {
    "north": Region("North", 0),
    "south": Region("South", 2),
    "west": Region("West", 0, {"PALLET-EU": 990}),
    "islands": Region("Islands", 12),
    "abroad": Region("Abroad", 7, {"PALLET-EU": 1450, "STRAP-50": 610}),
}

BASE_PRICES: Mapping[str, int] = {
    "BOX-S": 45,
    "BOX-M": 80,
    "BOX-L": 135,
    "CRATE-40": 1290,
    "CRATE-60": 1690,
    "FOIL-23": 899,
    "PALLET-EU": 1100,
    "PALLET-HALF": 740,
    "STRAP-25": 380,
    "STRAP-50": 560,
    "TAPE-48": 119,
    "TROLLEY": 8900,
}
