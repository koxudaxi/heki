"""Amounts in whole cents."""

from __future__ import annotations


def percent_of(amount_cents: int, percent: int) -> int:
    """`percent` of the amount, half a cent rounded away from zero."""
    scaled = abs(amount_cents) * percent
    share = (scaled * 2 + 100) // 200
    return share if amount_cents >= 0 else -share


def plus_percent(amount_cents: int, percent: int) -> int:
    return amount_cents + percent_of(amount_cents, percent)


def minus_percent(amount_cents: int, percent: int) -> int:
    return amount_cents - percent_of(amount_cents, percent)


def format_cents(amount_cents: int, currency: str = "EUR") -> str:
    """`1234567` as `12,345.67 EUR`."""
    sign = "-" if amount_cents < 0 else ""
    whole, cents = divmod(abs(amount_cents), 100)
    return f"{sign}{whole:,}.{cents:02d} {currency}"
