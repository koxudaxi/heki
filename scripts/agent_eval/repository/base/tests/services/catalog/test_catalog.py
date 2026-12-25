"""Tests of the catalog: search, feeds, offers and the product page."""

from __future__ import annotations

import pytest
from sqlalchemy.orm import Session

from depot.core.errors import NotFoundError, RuleError
from depot.domain.catalog.offers import Offer
from depot.services.catalog.feed import SupplierFeed
from depot.services.catalog.maintenance import CatalogDesk
from depot.services.catalog.offers import OfferBook, Purchasing
from depot.services.catalog.product_page import product_page
from depot.services.catalog.search import SearchIndex
from depot.services.catalog.shop import Shop
from depot.services.catalog.tenders import decide
from tests.builders import Builder


@pytest.fixture
def shop(session: Session) -> Shop:
    return Shop(session, SearchIndex(session))


def offer(supplier: str, price: int, priority: int, sku: str = "BOX", units: int = 100) -> Offer:
    return Offer(supplier, sku, price, 0, units, priority)


def test_a_search_needs_every_word(shop: Shop, build: Builder) -> None:
    folding, plain = build.product("Folding box large"), build.product("Box plain")
    assert shop.index.search("BOX folding") == [folding.id]
    assert shop.index.search("box") == [folding.id, plain.id]
    assert shop.index.search("") == []


def test_a_new_name_is_found(shop: Shop, build: Builder) -> None:
    product = build.product("Folding box")
    assert shop.index.search("carton") == []
    CatalogDesk(shop).rename(product.id, "  Folding   carton ")
    assert product.name == "Folding carton"
    assert shop.index.search("carton") == [product.id]
    with pytest.raises(RuleError):
        CatalogDesk(shop).rename(product.id, " ")


def test_a_retired_product_is_inactive(shop: Shop, build: Builder) -> None:
    assert not CatalogDesk(shop).retire(build.product().id).active
    with pytest.raises(NotFoundError):
        CatalogDesk(shop).retire(-1)


def test_a_feed_updates_what_it_names(shop: Shop, build: Builder) -> None:
    box = build.product(sku="BOX-1", list_price_cents=100, weight_g=50)
    text = "sku,price_cents,weight_g\nBOX-1,120,\nGONE-9,1,1\n"
    result = SupplierFeed(shop).apply(text)
    assert (box.list_price_cents, box.weight_g) == (120, 50)
    assert (result.updated, result.unknown_skus) == (1, ("GONE-9",))
    with pytest.raises(RuleError, match="is no number"):
        SupplierFeed(shop).apply("sku,price_cents\nBOX-1,cheap\n")


def test_purchasing_follows_the_contracts() -> None:
    book = OfferBook([offer("Cheap", 80, 50), offer("Contract", 100, 1, units=10)])
    assert Purchasing(book).supplier_for("BOX", 5) == "Contract"
    assert Purchasing(book).supplier_for("BOX", 50) == "Cheap"
    assert Purchasing(book).supplier_for("FOIL", 1) is None
    assert book.skus() == ["BOX"]


def test_a_tender_goes_to_the_cheapest() -> None:
    answers = [
        {"supplier": "North", "sku": "BOX", "price_cents": "100", "freight_cents": "30"},
        {"supplier": "South", "sku": "BOX", "price_cents": "110"},
    ]
    assert [(result.winner, result.spread_cents) for result in decide(answers)] == [("South", 20)]


def test_the_product_page_counts_the_offers(shop: Shop, build: Builder) -> None:
    supplier = build.supplier("Nordlicht GmbH", "DE")
    product = build.product("Folding box", supplier, sku="BOX", list_price_cents=1_250)
    page = product_page(shop, OfferBook([offer("Cheap", 80, 50)]), product.id)
    assert page.origin == "Nordlicht GmbH (DE)"
    assert (page.list_price, page.offers) == ("12.50 EUR", 1)
