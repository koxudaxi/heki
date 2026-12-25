"""What the buyers see on the page of a product."""

from __future__ import annotations

from dataclasses import dataclass

from depot.core.money import format_cents
from depot.services.catalog.labels import shelf_label, supplier_label
from depot.services.catalog.offers import OfferBook
from depot.services.catalog.shop import Shop


@dataclass(frozen=True, slots=True)
class ProductPage:
    title: str
    origin: str
    list_price: str
    offers: int


def product_page(shop: Shop, book: OfferBook, product_id: int) -> ProductPage:
    product = shop.product(product_id)
    return ProductPage(
        title=shelf_label(product),
        origin=supplier_label(product),
        list_price=format_cents(product.list_price_cents),
        offers=len(book.offers_of(product.sku)),
    )
