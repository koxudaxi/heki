from sqlalchemy.orm import Session

from depot.domain.catalog.offers import Offer
from depot.services.catalog.offers import OfferBook, Purchasing
from depot.services.catalog.product_page import product_page
from depot.services.catalog.search import SearchIndex
from depot.services.catalog.shop import Shop
from tests.builders import Builder


def test_the_contract_supplier_stays_the_first(session: Session, build: Builder) -> None:
    product = build.product(sku="BOX")
    book = OfferBook(
        [Offer("Contract", "BOX", 100, 0, 10, priority=1), Offer("Cheap", "BOX", 50, 0, 10)]
    )
    assert Purchasing(book).supplier_for("BOX", 5) == "Contract"
    product_page(Shop(session, SearchIndex(session)), book, product.id)
    assert Purchasing(book).supplier_for("BOX", 5) == "Contract"
