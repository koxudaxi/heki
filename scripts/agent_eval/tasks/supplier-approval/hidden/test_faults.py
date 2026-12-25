from collections.abc import Callable
from datetime import timedelta

from sqlalchemy.orm import Session

from depot.services.catalog.label_sheets import label_sheet
from tests.builders import MONDAY, Builder


def test_a_longer_sheet_needs_no_more_statements(
    session: Session, build: Builder, statements: Callable[[Callable[[], object]], int]
) -> None:
    for country, count in (("NL", 1), ("DK", 25)):
        for number in range(count):
            supplier = build.supplier(f"S{number}", country)
            build.approval(supplier, MONDAY - timedelta(days=number))
            build.product(supplier=supplier)
    session.expunge_all()
    few = statements(lambda: label_sheet(session, "NL"))
    session.expunge_all()
    many = statements(lambda: label_sheet(session, "DK"))
    assert many <= few + 2
