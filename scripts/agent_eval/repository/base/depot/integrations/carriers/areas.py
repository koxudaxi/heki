"""Where the carriers deliver, and from where."""

from __future__ import annotations

from depot.core.http import get_json


def remote_areas(base_url: str, country: str) -> list[str]:
    """How the postcodes begin that take the carriers a day longer."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/remote")
    return [str(prefix) for prefix in answer["prefixes"]]


def hubs(base_url: str, country: str) -> dict[str, str]:
    """The town of every hub, by the code on the parcel."""
    answer = get_json(f"{base_url}/v2/countries/{country.lower()}/hubs")
    return {str(code): str(town) for code, town in answer["hubs"].items()}
