from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.models.sales.order import OrderStatus, OrderStatusChange
from depot.services.sales.accounts import AccountDesk
from depot.services.sales.lifecycle import OrderLifecycle
from depot.services.stock.reservations import ReservationDesk
from tests.builders import Builder


def test_the_stock_and_the_history_know_of_it(session: Session, build: Builder) -> None:
    reservations = ReservationDesk()
    order = build.order()
    OrderLifecycle(session, reservations).confirm(order)
    assert reservations.units_for(order.serial) > 0
    AccountDesk(session, reservations).close(order.customer_id)
    assert reservations.units_for(order.serial) == 0
    session.flush()
    changes = select(OrderStatusChange).where(OrderStatusChange.order_id == order.id)
    last = list(session.scalars(changes.order_by(OrderStatusChange.id)))[-1]
    assert (last.old, last.new) == (OrderStatus.CONFIRMED, OrderStatus.CANCELLED)
    assert last.reason == "the account was closed"
