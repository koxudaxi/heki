"""The prices of a sales region."""

from __future__ import annotations

from functools import lru_cache

from depot.core.errors import NotFoundError
from depot.core.money import plus_percent
from depot.services.pricing.regions import BASE_PRICES, REGIONS


def tariff_for(region: str) -> dict[str, int]:
    """The price in cents of every product in a region."""
    if region not in REGIONS:
        raise NotFoundError(f"there is no sales region {region!r}")
    return _with_specials(region)


def _with_specials(region: str) -> dict[str, int]:
    prices = _regional_prices(region)
    specials = REGIONS[region].specials
    return {**prices, **specials} if specials else prices


@lru_cache(maxsize=64)
def _regional_prices(region: str) -> dict[str, int]:
    surcharge = REGIONS[region].surcharge_percent
    return {sku: plus_percent(cents, surcharge) for sku, cents in BASE_PRICES.items()}
