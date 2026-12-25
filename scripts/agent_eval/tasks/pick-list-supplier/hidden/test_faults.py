from collections.abc import Callable
from datetime import timedelta

import pytest
from sqlalchemy.orm import Session

from depot.services.sales.pick_lists import pick_list
from tests.builders import MONDAY, Builder

TUESDAY = MONDAY + timedelta(days=1)


@pytest.mark.parametrize(("orders", "lines"), [(1, 20), (20, 1), (10, 3)])
def test_a_longer_day_needs_no_more_statements(
    session: Session,
    build: Builder,
    statements: Callable[[Callable[[], object]], int],
    orders: int,
    lines: int,
) -> None:
    for day, count, size in ((MONDAY, 1, 2), (TUESDAY, orders, lines)):
        for _ in range(count):
            products = [build.product(supplier=build.supplier(f"S{n}")) for n in range(size)]
            build.order(lines=[(product, 1) for product in products], placed_on=day)
    session.expunge_all()
    few = statements(lambda: pick_list(session, MONDAY))
    session.expunge_all()
    many = statements(lambda: pick_list(session, TUESDAY))
    assert many <= few + 2
