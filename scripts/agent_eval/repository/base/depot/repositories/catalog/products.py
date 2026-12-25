"""Queries of products."""

from __future__ import annotations

from collections.abc import Sequence

from sqlalchemy import select
from sqlalchemy.orm import Session, joinedload

from depot.models.catalog.product import Product, Supplier


class ProductRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def from_country(self, country: str) -> Sequence[Product]:
        """The active products from a country with their suppliers, sorted by SKU."""
        statement = (
            select(Product)
            .join(Product.supplier)
            .where(Supplier.country == country, Product.active)
            .options(joinedload(Product.supplier))
            .order_by(Product.sku)
        )
        return self._session.scalars(statement).all()
