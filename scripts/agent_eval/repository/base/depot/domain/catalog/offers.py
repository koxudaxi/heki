"""Comparing the offers of suppliers."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True, slots=True)
class Offer:
    """What a supplier asks for a product. The lower the priority, the closer the contract."""

    supplier: str
    sku: str
    unit_price_cents: int
    freight_cents: int
    available_units: int
    priority: int = 100

    @property
    def landed_cents(self) -> int:
        """The price of one unit in our warehouse."""
        return self.unit_price_cents + self.freight_cents


def rank_by_price(offers: list[Offer]) -> list[Offer]:
    """The offers from the cheapest to the dearest, with the freight."""
    return _settled(offers)


def _settled(offers: list[Offer]) -> list[Offer]:
    _order_by_cost(offers)
    return offers


def _order_by_cost(offers: list[Offer]) -> None:
    offers.sort(key=lambda offer: (offer.landed_cents, offer.supplier))


def spread_cents(offers: list[Offer]) -> int:
    """How far the dearest offer is above the cheapest one."""
    prices = [offer.landed_cents for offer in offers]
    return max(prices) - min(prices) if prices else 0
