from datetime import timedelta

import pytest
from sqlalchemy.orm import Session

from depot.services.catalog.label_sheets import label_sheet
from depot.services.catalog.labels import supplier_label
from tests.builders import MONDAY, Builder


@pytest.mark.parametrize(
    ("days", "remark"),
    [([], ""), ([0], ""), ([-1], ", approval expired"), ([-90, 5], ""), ([-9, -2], ", approval expired")],
)
def test_a_label_tells_when_the_approval_ended(
    session: Session, build: Builder, days: list[int], remark: str
) -> None:
    supplier = build.supplier("Folia BV", "NL")
    for count in days:
        build.approval(supplier, MONDAY + timedelta(days=count))
    product = build.product("Stretch foil", supplier, sku="FOIL-23")
    assert supplier_label(product) == f"Folia BV (NL){remark}"
    assert label_sheet(session, "NL") == [f"FOIL-23 Stretch foil | Folia BV (NL){remark}"]
