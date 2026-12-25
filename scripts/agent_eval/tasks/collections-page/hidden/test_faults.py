from collections.abc import Callable

from sqlalchemy.orm import Session

from depot.services.billing.collections import collection_rows
from tests.builders import Builder


def test_more_customers_need_no_more_statements(
    session: Session, build: Builder, statements: Callable[[Callable[[], object]], int]
) -> None:
    ids = []
    for number in range(30):
        customer = build.customer(f"C{number}")
        build.review(customer, 80)
        build.invoice(customer, 100)
        ids.append(customer.id)
    few = statements(lambda: collection_rows(session, ids[:3]))
    many = statements(lambda: collection_rows(session, ids))
    assert many <= few + 2
