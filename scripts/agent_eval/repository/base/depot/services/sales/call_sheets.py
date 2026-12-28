"""Whom customer care calls today."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from sqlalchemy.orm import Session

from depot.repositories.sales.customers import CustomerRepository
from depot.repositories.sales.orders import OrderRepository
from depot.services.sales.states import OPEN


@dataclass(frozen=True, slots=True)
class CallRow:
    name: str
    open_orders: int


def call_sheet(session: Session, customer_ids: Sequence[int]) -> list[CallRow]:
    """The customers in this order, with the number of orders they wait for."""
    customers, orders = CustomerRepository(session), OrderRepository(session)
    rows = []
    for customer_id in customer_ids:
        customer = customers.get(customer_id)
        rows.append(CallRow(customer.name, len(orders.of_customer(customer_id, *OPEN))))
    return rows
