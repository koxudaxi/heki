"""The transport days carriers promise."""

from __future__ import annotations

from dataclasses import dataclass

from depot.core.errors import IntegrationError
from depot.core.http import get_json


@dataclass(frozen=True, slots=True)
class TransportTime:
    country: str
    days: int
    saturday_delivery: bool


def transport_time(base_url: str, country: str) -> TransportTime:
    """What the carriers promise for a country. They change it during the day."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}")
    days = answer.get("days")
    if not isinstance(days, int) or days < 0:
        raise IntegrationError(f"no transport days for {country}: {days!r}")
    return TransportTime(country, days, bool(answer.get("saturday", False)))
