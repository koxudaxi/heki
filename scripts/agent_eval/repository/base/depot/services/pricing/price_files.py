"""The price files dealers download."""

from __future__ import annotations

import csv
import io
from collections.abc import Iterable

from depot.core.errors import RuleError
from depot.services.pricing.adjustments import lowered, without_retired


def read_price_file(text: str) -> dict[str, int]:
    """The prices in a CSV file with the columns `sku` and `cents`."""
    prices: dict[str, int] = {}
    for row in csv.DictReader(io.StringIO(text)):
        if not row["cents"].isdecimal():
            raise RuleError(f"{row['sku']}: the price {row['cents']!r} is no number")
        prices[row["sku"]] = int(row["cents"])
    return prices


def dealer_file(text: str, discount_percent: int, retired: Iterable[str] = ()) -> str:
    """A price file with a dealer's discount and without the products no longer sold."""
    prices = lowered(without_retired(read_price_file(text), retired), discount_percent)
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(["sku", "cents"])
    writer.writerows(sorted(prices.items()))
    return out.getvalue()
