"""The stickers for the shelves, a sheet for each country."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.repositories.catalog.products import ProductRepository
from depot.services.catalog.labels import shelf_label, supplier_label


def label_sheet(session: Session, country: str) -> list[str]:
    """A line for every product from a country."""
    products = ProductRepository(session).from_country(country)
    return [f"{shelf_label(product)} | {supplier_label(product)}" for product in products]
