"""Tests of tariffs, quotations and the files for dealers."""

from __future__ import annotations

import pytest

from depot.core.errors import NotFoundError, RuleError
from depot.models.sales.customer import Customer
from depot.services.pricing.price_files import dealer_file, read_price_file
from depot.services.pricing.quotations import quote
from depot.services.pricing.tariffs import tariff_for


def customer(region: str) -> Customer:
    return Customer(name="Hansen KG", region=region, contract_discount_percent=0)


def test_a_region_has_its_surcharge_and_specials() -> None:
    assert tariff_for("north")["PALLET-EU"] == 1_100
    assert tariff_for("islands")["PALLET-EU"] == 1_232
    assert tariff_for("abroad")["PALLET-EU"] == 1_450
    with pytest.raises(NotFoundError):
        tariff_for("moon")


def test_a_quotation_adds_up() -> None:
    quotation = quote(customer("north"), {"BOX-M": 10, "TAPE-48": 2})
    assert [line.total_cents for line in quotation.lines] == [800, 238]
    assert quotation.total_cents == 1_038
    with pytest.raises(RuleError, match="no price for ANVIL"):
        quote(customer("north"), {"ANVIL": 1})


def test_a_dealer_file_has_the_discount() -> None:
    text = "sku,cents\nBOX-M,80\nBOX-S,45\nOLD,10\n"
    assert dealer_file(text, 10, retired=["OLD"]) == "sku,cents\nBOX-M,72\nBOX-S,40\n"
    with pytest.raises(ValueError, match="between 0 and 99"):
        dealer_file(text, 100)
    with pytest.raises(RuleError, match="is no number"):
        read_price_file("sku,cents\nBOX-M,cheap\n")
