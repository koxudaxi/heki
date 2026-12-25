"""The offers suppliers made for our products."""

from __future__ import annotations

from collections.abc import Iterable

from depot.domain.catalog.offers import Offer


class OfferBook:
    """The offers of every product, those of the contract supplier first."""

    def __init__(self, offers: Iterable[Offer]) -> None:
        self._by_sku: dict[str, list[Offer]] = {}
        for offer in sorted(offers, key=lambda offer: offer.priority):
            self._by_sku.setdefault(offer.sku, []).append(offer)

    def offers_of(self, sku: str) -> list[Offer]:
        return self._by_sku.get(sku, [])

    def skus(self) -> list[str]:
        return sorted(self._by_sku)


class Purchasing:
    """Decides whom to buy from."""

    def __init__(self, book: OfferBook) -> None:
        self._book = book

    def supplier_for(self, sku: str, units: int) -> str | None:
        """The first supplier in the order of the contracts that can deliver the units."""
        for offer in self._book.offers_of(sku):
            if offer.available_units >= units:
                return offer.supplier
        return None
