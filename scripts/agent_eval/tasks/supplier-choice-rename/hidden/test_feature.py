import warnings

import pytest

from depot.domain.catalog.offers import Offer
from depot.services.catalog.offers import OfferBook, Purchasing

BOOK = OfferBook([Offer("North", "BOX", 100, 0, 10), Offer("South", "BOX", 90, 0, 50)])


@pytest.mark.parametrize(("units", "supplier"), [(5, "North"), (20, "South"), (99, None)])
def test_the_new_name(units: int, supplier: str | None) -> None:
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        assert Purchasing(BOOK).choose_supplier("BOX", units) == supplier


def test_the_old_name_warns() -> None:
    with pytest.warns(DeprecationWarning, match="choose_supplier"):
        assert Purchasing(BOOK).supplier_for("BOX", units=20) == "South"
