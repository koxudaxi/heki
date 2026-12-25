import pytest
from sqlalchemy.orm import Session

from depot.services.catalog.feed import SupplierFeed
from depot.services.catalog.search import SearchIndex
from depot.services.catalog.shop import Shop
from tests.builders import Builder


@pytest.mark.parametrize(
    ("text", "name", "price"),
    [
        ("sku,name\nBOX-1,  Folding \t box \n", "Folding box", 1_000),
        ("sku,name,price_cents\nBOX-1,,900\n", "Bxo", 900),
        ("sku,name,price_cents\nBOX-1,Box,900\n", "Box", 900),
        ("sku,weight_g\nBOX-1,20\n", "Bxo", 1_000),
    ],
)
def test_a_feed_brings_names(
    session: Session, build: Builder, text: str, name: str, price: int
) -> None:
    box, other = build.product("Bxo", sku="BOX-1"), build.product("Foil", sku="FOIL-1")
    assert SupplierFeed(Shop(session, SearchIndex(session))).apply(text).updated == 1
    assert (box.name, box.list_price_cents, other.name) == (name, price, "Foil")
