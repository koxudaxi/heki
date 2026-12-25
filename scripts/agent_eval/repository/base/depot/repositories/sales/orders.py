"""Queries of orders."""

from __future__ import annotations

from collections.abc import Sequence
from datetime import date

from sqlalchemy import select
from sqlalchemy.orm import Session, selectinload

from depot.core.errors import NotFoundError
from depot.models.sales.order import Order, OrderStatus


class OrderRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def get(self, order_id: int) -> Order:
        order = self._session.get(Order, order_id)
        if order is None:
            raise NotFoundError(f"order {order_id} does not exist")
        return order

    def placed_on(self, day: date) -> Sequence[Order]:
        """The orders of one day with their lines, in the order they came in."""
        statement = (
            select(Order)
            .where(Order.placed_on == day)
            .options(selectinload(Order.lines))
            .order_by(Order.serial)
        )
        return self._session.scalars(statement).all()

    def of_customer(self, customer_id: int, *statuses: OrderStatus) -> Sequence[Order]:
        """The customer's orders, only those in one of `statuses` when any is given."""
        statement = (
            select(Order)
            .where(Order.customer_id == customer_id)
            .options(selectinload(Order.lines))
            .order_by(Order.serial)
        )
        if statuses:
            statement = statement.where(Order.status.in_(statuses))
        return self._session.scalars(statement).all()
