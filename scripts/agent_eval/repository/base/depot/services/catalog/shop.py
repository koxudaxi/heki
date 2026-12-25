"""What the services of the catalog share."""

from __future__ import annotations

from dataclasses import dataclass

from sqlalchemy.orm import Session

from depot.core.errors import NotFoundError
from depot.models.catalog.product import Product
from depot.services.catalog.search import SearchIndex


@dataclass(frozen=True, slots=True)
class Shop:
    """The database and the search of one installation."""

    session: Session
    index: SearchIndex

    def product(self, product_id: int) -> Product:
        product = self.session.get(Product, product_id)
        if product is None:
            raise NotFoundError(f"product {product_id} does not exist")
        return product
