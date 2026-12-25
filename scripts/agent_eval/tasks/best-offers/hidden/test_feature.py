import pytest
from sqlalchemy.orm import Session

from depot.domain.catalog.offers import Offer
from depot.services.catalog.offers import OfferBook
from depot.services.catalog.product_page import product_page
from depot.services.catalog.search import SearchIndex
from depot.services.catalog.shop import Shop
from tests.builders import Builder

PRICES = {"North": (100, 5), "South": (90, 30), "East": (95, 0), "West": (200, 0)}


@pytest.mark.parametrize(
    ("names", "cheapest"),
    [
        (("North", "South", "East", "West"), ("East", "North", "South")),
        (("West", "North"), ("North", "West")),
        ((), ()),
    ],
)
def test_the_cheapest_suppliers(
    session: Session, build: Builder, names: tuple[str, ...], cheapest: tuple[str, ...]
) -> None:
    product = build.product(sku="BOX")
    book = OfferBook(Offer(name, "BOX", *PRICES[name], 10) for name in names)
    page = product_page(Shop(session, SearchIndex(session)), book, product.id)
    assert page.cheapest == cheapest
    assert page.offers == len(names)
