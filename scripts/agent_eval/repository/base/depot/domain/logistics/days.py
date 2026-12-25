"""Counting the days a carrier works."""

from __future__ import annotations

from datetime import date, timedelta

SATURDAY = 5
SUNDAY = 6


def next_delivery_day(day: date, *, saturdays: bool) -> date:
    """`day` itself, or the first day after it on which a carrier rings the bell."""
    while day.weekday() == SUNDAY or (day.weekday() == SATURDAY and not saturdays):
        day += timedelta(days=1)
    return day


def next_departure(day: date) -> date:
    """The van comes from Monday to Friday."""
    while day.weekday() >= SATURDAY:
        day += timedelta(days=1)
    return day
