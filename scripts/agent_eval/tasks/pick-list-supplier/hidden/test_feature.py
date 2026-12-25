from sqlalchemy.orm import Session

from depot.models.sales.order import OrderStatus
from depot.services.sales.pick_lists import as_text, pick_list
from tests.builders import MONDAY, Builder


def test_the_rows_name_the_supplier(session: Session, build: Builder) -> None:
    foil = build.product("Stretch foil", build.supplier("Folia BV", "NL"), sku="FOIL-23")
    first = build.order(lines=[(build.product("Folding box", sku="BOX-1"), 1), (foil, 2)])
    build.order(lines=[(foil, 9)], status=OrderStatus.SHIPPED)
    rows = pick_list(session, MONDAY)
    assert [(row.serial, row.sku, row.quantity, row.supplier) for row in rows] == [
        (first.serial, "BOX-1", 1, "Nordlicht GmbH (DE)"),
        (first.serial, "FOIL-23", 2, "Folia BV (NL)"),
    ]
    assert as_text(rows).splitlines() == [
        f"{first.serial:>6}  BOX-1           1  Folding box  Nordlicht GmbH (DE)",
        f"{first.serial:>6}  FOIL-23         2  Stretch foil  Folia BV (NL)",
    ]
