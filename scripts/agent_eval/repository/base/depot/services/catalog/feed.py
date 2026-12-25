"""The files suppliers send about their products."""

from __future__ import annotations

import csv
import io
from collections.abc import Iterable, Mapping
from dataclasses import dataclass

from sqlalchemy import select

from depot.core.batches import batches
from depot.core.errors import RuleError
from depot.models.catalog.product import Product
from depot.services.catalog.shop import Shop


@dataclass(frozen=True, slots=True)
class FeedRow:
    """What a supplier says about one product. `None` leaves what is there."""

    price_cents: int | None
    weight_g: int | None

    @classmethod
    def parse(cls, row: Mapping[str, str]) -> FeedRow:
        return cls(price_cents=_number(row, "price_cents"), weight_g=_number(row, "weight_g"))

    def apply_to(self, product: Product) -> None:
        if self.price_cents is not None:
            product.list_price_cents = self.price_cents
        if self.weight_g is not None:
            product.weight_g = self.weight_g


@dataclass(frozen=True, slots=True)
class FeedResult:
    updated: int
    unknown_skus: tuple[str, ...]


class SupplierFeed:
    """Applies a supplier's file to the products it names."""

    def __init__(self, shop: Shop) -> None:
        self._shop = shop

    def apply(self, text: str) -> FeedResult:
        """Take over the columns `sku`, `price_cents` and `weight_g` of a CSV file.

        An empty field leaves what is there.
        """
        rows = {
            row["sku"]: FeedRow.parse(row)
            for row in csv.DictReader(io.StringIO(text))
            if row.get("sku")
        }
        products = self._products(rows)
        for sku, product in products.items():
            rows[sku].apply_to(product)
        return FeedResult(
            updated=len(products),
            unknown_skus=tuple(sorted(rows.keys() - products.keys())),
        )

    def _products(self, skus: Iterable[str]) -> dict[str, Product]:
        found: dict[str, Product] = {}
        for batch in batches(sorted(skus)):
            statement = select(Product).where(Product.sku.in_(batch))
            for product in self._shop.session.scalars(statement):
                found[product.sku] = product
        return found


def _number(row: Mapping[str, str], column: str) -> int | None:
    text = (row.get(column) or "").strip()
    if not text:
        return None
    if not text.isdecimal():
        raise RuleError(f"{row['sku']}: `{column}` is no number: {text!r}")
    return int(text)
