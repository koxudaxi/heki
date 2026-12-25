"""The days between a holiday and the weekend."""

from __future__ import annotations

from datetime import date, timedelta

_THURSDAY = 3


def with_bridges(days: list[date]) -> list[date]:
    """The days, and the Friday after each one that is a Thursday."""
    for day in tuple(days):
        if day.weekday() == _THURSDAY:
            days.append(day + timedelta(days=1))
    return days
