"""Comparing the answers to a tender."""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from dataclasses import dataclass

from depot.domain.catalog.offers import Offer, rank_by_price, spread_cents


@dataclass(frozen=True, slots=True)
class TenderResult:
    sku: str
    winner: str
    unit_price_cents: int
    spread_cents: int


def decide(answers: Iterable[Mapping[str, str]]) -> list[TenderResult]:
    """The cheapest answer for each product of a tender."""
    offers: dict[str, list[Offer]] = {}
    for answer in answers:
        offer = Offer(
            supplier=answer["supplier"],
            sku=answer["sku"],
            unit_price_cents=int(answer["price_cents"]),
            freight_cents=int(answer.get("freight_cents") or 0),
            available_units=int(answer.get("units") or 0),
        )
        offers.setdefault(offer.sku, []).append(offer)
    return [
        TenderResult(sku, best.supplier, best.landed_cents, spread_cents(ranked))
        for sku in sorted(offers)
        for ranked in [rank_by_price(offers[sku])]
        for best in ranked[:1]
    ]
