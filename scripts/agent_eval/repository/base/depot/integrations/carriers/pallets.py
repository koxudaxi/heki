"""What the carriers ask for pallets."""

from __future__ import annotations

from depot.core.http import get_json


def pallet_rate_cents(base_url: str, country: str, pallets: int) -> int:
    """The price of some pallets to a country."""
    answer = get_json(f"{base_url}/v2/pallets/{country.lower()}")
    return answer.get("cents_per_pallet") * pallets  # type: ignore[operator]
