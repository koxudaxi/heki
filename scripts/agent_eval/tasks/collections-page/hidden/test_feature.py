from datetime import date

from sqlalchemy.orm import Session

from depot.services.billing.collections import CollectionRow, collection_rows
from tests.builders import MONDAY, Builder


def test_the_rows(session: Session, build: Builder) -> None:
    good, closed, unknown = build.customer("A"), build.customer("B"), build.customer("C")
    closed.closed_on = MONDAY
    build.review(good, 90, date(2025, 6, 1))
    build.review(good, 20, date(2024, 1, 1))
    build.review(closed, 90)
    build.invoice(good, 1_200)
    build.invoice(good, 300)
    build.invoice(good, 5_000, paid_on=MONDAY)
    rows = collection_rows(session, [unknown.id, good.id, -1, closed.id])
    assert [(row.number, row.name, row.open_cents, row.standing) for row in rows] == [
        (unknown.number, "C", 0, "new"),
        (good.number, "A", 1_500, "good"),
        (closed.number, "B", 0, "stop"),
    ]
    assert isinstance(rows[0], CollectionRow)


def test_no_customers(session: Session) -> None:
    assert collection_rows(session, []) == []
