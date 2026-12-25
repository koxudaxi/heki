"""Queries of customers."""

from __future__ import annotations

from collections.abc import Sequence

from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.core.batches import batches
from depot.core.errors import NotFoundError
from depot.models.sales.customer import Customer


class CustomerRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def get(self, customer_id: int) -> Customer:
        customer = self._session.get(Customer, customer_id)
        if customer is None:
            raise NotFoundError(f"customer {customer_id} does not exist")
        return customer

    def by_id(self, customer_ids: Sequence[int]) -> dict[int, Customer]:
        """The customers that exist, by their id."""
        found: dict[int, Customer] = {}
        for batch in batches(customer_ids):
            for customer in self._session.scalars(select(Customer).where(Customer.id.in_(batch))):
                found[customer.id] = customer
        return found
