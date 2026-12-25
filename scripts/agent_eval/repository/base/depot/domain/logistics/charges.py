"""What sending a parcel costs."""

from __future__ import annotations

from depot.core.money import plus_percent

HOME = "DE"
NEIGHBOURS = frozenset({"AT", "BE", "CH", "CZ", "DK", "FR", "LU", "NL", "PL"})
BULKY_FROM_G = 31_500
EXPRESS_PERCENT = 40

_STEPS = ((2_000, 420), (5_000, 540), (10_000, 760), (BULKY_FROM_G, 1_190))
_BULKY_CENTS = 2_900
_NEIGHBOUR_PERCENT = 60
_FAR_PERCENT = 150


def base_charge_cents(weight_g: int) -> int:
    """The charge for a parcel that stays in the country."""
    if weight_g <= 0:
        raise ValueError("a parcel weighs something")
    for up_to_g, cents in _STEPS:
        if weight_g <= up_to_g:
            return cents
    return _BULKY_CENTS


def parcel_charge_cents(weight_g: int, country: str, *, express: bool = False) -> int:
    """The charge for one parcel to a country."""
    cents = base_charge_cents(weight_g)
    if country != HOME:
        cents = plus_percent(cents, _NEIGHBOUR_PERCENT if country in NEIGHBOURS else _FAR_PERCENT)
    if express:
        cents = plus_percent(cents, EXPRESS_PERCENT)
    return cents
