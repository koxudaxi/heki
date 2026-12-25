"""What the catalog team changes by hand."""

from __future__ import annotations

from depot.core.errors import RuleError
from depot.models.catalog.product import Product
from depot.services.catalog.shop import Shop

NAME_LIMIT = 120


class CatalogDesk:
    def __init__(self, shop: Shop) -> None:
        self._shop = shop

    def rename(self, product_id: int, name: str) -> Product:
        name = " ".join(name.split())
        if not name or len(name) > NAME_LIMIT:
            raise RuleError(f"a product name has 1 to {NAME_LIMIT} characters")
        product = self._shop.product(product_id)
        product.name = name
        self._shop.index.announce(product.id)
        return product

    def retire(self, product_id: int) -> Product:
        product = self._shop.product(product_id)
        product.active = False
        return product
