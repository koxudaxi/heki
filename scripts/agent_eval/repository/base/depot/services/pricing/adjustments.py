"""Changes that go over a whole price list."""

from __future__ import annotations

from collections.abc import Iterable

from depot.core.money import minus_percent


def without_retired(prices: dict[str, int], retired: Iterable[str]) -> dict[str, int]:
    """The prices of the products still sold."""
    gone = set(retired)
    return {sku: cents for sku, cents in prices.items() if sku not in gone}


def lowered(prices: dict[str, int], percent: int) -> dict[str, int]:
    """The prices, each lower by `percent`."""
    if not 0 <= percent < 100:
        raise ValueError("a discount is between 0 and 99 percent")
    for sku, cents in prices.items():
        prices[sku] = minus_percent(cents, percent)
    return prices
