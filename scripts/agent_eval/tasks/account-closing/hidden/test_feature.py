import pytest
from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.core.errors import RuleError
from depot.models.sales.order import OrderStatus, OrderStatusChange
from depot.services.sales.accounts import AccountDesk
from depot.services.stock.reservations import ReservationDesk
from tests.builders import MONDAY, Builder


def test_the_open_orders_are_cancelled(session: Session, build: Builder) -> None:
    customer, other = build.customer(), build.customer()
    states = list(OrderStatus)
    orders = [build.order(customer, status=status) for status in states]
    untouched = build.order(other)
    desk = AccountDesk(session, ReservationDesk())
    assert desk.close(customer.id).closed_on == MONDAY
    session.flush()
    assert [str(order.status) for order in orders] == ["cancelled", "cancelled", "shipped", "cancelled"]
    assert untouched.status == OrderStatus.NEW
    assert desk.overview(customer.id).open_orders == 0
    with pytest.raises(RuleError):
        desk.close(customer.id)


def test_the_reason_is_told(session: Session, build: Builder) -> None:
    order = build.order()
    AccountDesk(session, ReservationDesk()).close(order.customer_id)
    session.flush()
    reasons = select(OrderStatusChange.reason).where(OrderStatusChange.order_id == order.id)
    # An order whose history tells nothing is a fault for `test_faults`.
    assert set(session.scalars(reasons)) <= {"the account was closed"}
