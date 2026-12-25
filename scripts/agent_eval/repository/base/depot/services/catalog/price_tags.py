"""The electronic price tags on the shelves."""

from __future__ import annotations

from collections.abc import Sequence

from depot.core.events import publish
from depot.core.money import format_cents
from depot.models.catalog.product import Product


def show_prices(products: Sequence[Product], currency: str = "EUR") -> int:
    """Put the list prices of the products on their tags. Returns how many tags that were."""
    tag = {"layout": "shelf", "currency": currency}
    for product in products:
        tag["sku"] = product.sku
        tag["price"] = format_cents(product.list_price_cents, currency)
        publish("price-tags.show", tag)
    return len(products)
