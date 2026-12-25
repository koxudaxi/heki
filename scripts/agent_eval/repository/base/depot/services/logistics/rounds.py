"""Which parcels we drive ourselves, and which the carriers take."""

from __future__ import annotations

from collections.abc import Collection

from depot.core.context import Settings
from depot.integrations.carriers.areas import hubs, remote_areas


def takes_longer(settings: Settings, country: str, postcode: str, own: Collection[str]) -> bool:
    """Whether a parcel needs a day more, for a branch that drives to the areas `own` itself."""
    areas = _without(remote_areas(settings.carrier_url, country), own)
    return any(postcode.startswith(area) for area in areas)


def hub_town(settings: Settings, country: str, code: str) -> str:
    return hubs(settings.carrier_url, country).get(code, "unknown")


def _without(areas: list[str], own: Collection[str]) -> list[str]:
    for area in own:
        if area in areas:
            areas.remove(area)
    return areas
