"""The days and hours of the carriers in each country."""

from __future__ import annotations

from datetime import date

from depot.core.http import get_json


def closed_days(base_url: str, country: str, year: int) -> list[date]:
    """The days on which no van drives."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/closed/{year}")
    return [date.fromisoformat(day) for day in answer["days"]]


def pickup_hours(base_url: str, country: str) -> list[int]:
    """The hours at which a van comes to the ramp, the first one of the day first."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/pickups")
    return sorted(int(hour) for hour in answer["hours"])
