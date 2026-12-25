"""When the ramp of the warehouse is open."""

from __future__ import annotations

from datetime import date

from depot.core.context import Settings
from depot.domain.logistics.bridges import with_bridges
from depot.integrations.carriers.calendars import closed_days, pickup_hours


def ramp_is_open(settings: Settings, country: str, day: date) -> bool:
    """Whether parcels to a country are loaded on a day. On a bridge day the ramp stays shut."""
    closed = closed_days(settings.carrier_url, country, day.year)
    return day.weekday() < 5 and day not in with_bridges(closed)


def vans_drive(settings: Settings, country: str, day: date) -> bool:
    """Whether the carriers deliver in a country on a day."""
    return day not in closed_days(settings.carrier_url, country, day.year)


def next_pickup(settings: Settings, country: str, hour: int) -> int | None:
    """The hour of the next van, or `None` when none comes that day."""
    hours = pickup_hours(settings.carrier_url, country)
    return next((pickup for pickup in hours if pickup >= hour), None)
