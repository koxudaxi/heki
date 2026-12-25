"""What a customer would pay."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass

from depot.core.errors import RuleError
from depot.models.sales.customer import Customer
from depot.services.pricing.tariffs import tariff_for


@dataclass(frozen=True, slots=True)
class QuotedLine:
    sku: str
    units: int
    unit_price_cents: int

    @property
    def total_cents(self) -> int:
        return self.units * self.unit_price_cents


@dataclass(frozen=True, slots=True)
class Quotation:
    customer: str
    lines: tuple[QuotedLine, ...]

    @property
    def total_cents(self) -> int:
        return sum(line.total_cents for line in self.lines)


def quote(customer: Customer, units: Mapping[str, int]) -> Quotation:
    """The prices of the customer's region for the units of each product."""
    tariff = tariff_for(customer.region)
    unknown = sorted(units.keys() - tariff.keys())
    if unknown:
        raise RuleError(f"no price for {', '.join(unknown)}")
    lines = tuple(QuotedLine(sku, count, tariff[sku]) for sku, count in units.items())
    return Quotation(customer=customer.name, lines=lines)
