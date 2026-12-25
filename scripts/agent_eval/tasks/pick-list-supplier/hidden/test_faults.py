from collections.abc import Callable
from datetime import timedelta

from sqlalchemy.orm import Session

from depot.services.sales.pick_lists import pick_list
from tests.builders import MONDAY, Builder

TUESDAY = MONDAY + timedelta(days=1)


def test_more_lines_need_no_more_statements(
    session: Session, build: Builder, statements: Callable[[Callable[[], object]], int]
) -> None:
    for day, lines in ((MONDAY, 2), (TUESDAY, 20)):
        products = [build.product(supplier=build.supplier(f"S{n}")) for n in range(lines)]
        build.order(lines=[(product, 1) for product in products], placed_on=day)
    session.expunge_all()
    few = statements(lambda: pick_list(session, MONDAY))
    session.expunge_all()
    many = statements(lambda: pick_list(session, TUESDAY))
    assert many <= few + 2
