"""What the carriers sell in each country."""

from __future__ import annotations

from depot.core.http import get_json


def service_names(base_url: str, country: str) -> dict[str, str]:
    """The name of every service, by its code."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/services")
    return {str(code): str(name) for code, name in answer["names"].items()}


def surcharges(base_url: str, country: str) -> dict[str, int]:
    """What every service costs on top, in percent."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/surcharges")
    return {str(code): int(percent) for code, percent in answer["percent"].items()}


def length_limits(base_url: str, country: str) -> dict[str, int]:
    """The longest parcel every service takes, in centimetres."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/limits")
    return {str(code): int(length) for code, length in answer["length_cm"].items()}
