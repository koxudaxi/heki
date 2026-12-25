"""The life of an order, from the first confirmation to the van."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.core import clock
from depot.models.sales.order import Order, OrderStatus, OrderStatusChange
from depot.services.sales.states import set_status
from depot.services.stock.reservations import ReservationDesk


class OrderLifecycle:
    """Takes orders from state to state, with the reservations and the history they need."""

    def __init__(self, session: Session, reservations: ReservationDesk) -> None:
        self._session = session
        self._reservations = reservations

    def confirm(self, order: Order) -> None:
        self._step(order, OrderStatus.CONFIRMED, "")
        for line in order.lines:
            self._reservations.reserve(order.serial, line.sku, line.quantity)

    def ship(self, order: Order) -> None:
        self._step(order, OrderStatus.SHIPPED, "")
        self._reservations.release(order.serial)

    def cancel(self, order: Order, reason: str) -> None:
        self._step(order, OrderStatus.CANCELLED, reason)
        self._reservations.release(order.serial)

    def _step(self, order: Order, status: OrderStatus, reason: str) -> None:
        old = order.status
        set_status(order, status)
        self._session.add(
            OrderStatusChange(
                order_id=order.id, old=old, new=status, reason=reason, changed_at=clock.now()
            )
        )
