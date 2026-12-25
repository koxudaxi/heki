"""Tests of the stickers for the shelves."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.services.catalog.label_sheets import label_sheet
from tests.builders import Builder


def test_a_sheet_has_the_products_of_a_country(session: Session, build: Builder) -> None:
    folia = build.supplier("Folia BV", "NL")
    build.product("Stretch foil", folia, sku="FOIL-23")
    build.product("Bubble wrap", folia, sku="BUB-50")
    build.product("Old foil", folia, sku="FOIL-1", active=False)
    build.product("Folding box", sku="BOX-1")
    assert label_sheet(session, "NL") == [
        "BUB-50 Bubble wrap | Folia BV (NL)",
        "FOIL-23 Stretch foil | Folia BV (NL)",
    ]
