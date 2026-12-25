"""The weeks of a year in which carriers are short of vans."""

from __future__ import annotations

from datetime import date

from depot.core import clock

_FIRST_AND_LAST = {
    "AT": ((11, 20), (12, 24)),
    "BE": ((11, 25), (12, 24)),
    "DE": ((11, 20), (12, 24)),
    "FR": ((11, 25), (12, 31)),
    "NL": ((11, 15), (12, 6)),
}
_ELSEWHERE = ((12, 1), (12, 24))


def in_season(country: str, on: date | None = None) -> bool:
    """Whether carriers to `country` are short of vans on a day, today unless one is given."""
    day = _day(on)
    first, last = _FIRST_AND_LAST.get(country, _ELSEWHERE)
    return first <= (day.month, day.day) <= last


def _day(on: date | None) -> date:
    return clock.today() if on is None else on
