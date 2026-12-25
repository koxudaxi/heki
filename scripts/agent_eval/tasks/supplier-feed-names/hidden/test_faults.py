from sqlalchemy.orm import Session

from depot.services.catalog.feed import SupplierFeed
from depot.services.catalog.search import SearchIndex
from depot.services.catalog.shop import Shop
from tests.builders import Builder


def test_the_search_finds_the_new_name(session: Session, build: Builder) -> None:
    box = build.product("Bxo", sku="BOX-1")
    index = SearchIndex(session)
    assert index.search("bxo") == [box.id]
    SupplierFeed(Shop(session, index)).apply("sku,name\nBOX-1,Folding box\n")
    assert index.search("folding") == [box.id]
    assert index.search("bxo") == []
