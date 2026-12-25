"""Opening and closing the accounts of customers."""

from __future__ import annotations

from dataclasses import dataclass

from sqlalchemy.orm import Session

from depot.core import clock
from depot.core.errors import RuleError
from depot.models.sales.customer import Customer
from depot.repositories.sales.customers import CustomerRepository
from depot.repositories.sales.orders import OrderRepository
from depot.services.sales.states import OPEN
from depot.services.stock.reservations import ReservationDesk


@dataclass(frozen=True, slots=True)
class AccountOverview:
    number: str
    name: str
    open_orders: int
    reserved_units: int
    closed: bool


class AccountDesk:
    """What the account managers do."""

    def __init__(self, session: Session, reservations: ReservationDesk) -> None:
        self._session = session
        self._reservations = reservations
        self._customers = CustomerRepository(session)
        self._orders = OrderRepository(session)

    def overview(self, customer_id: int) -> AccountOverview:
        customer = self._customers.get(customer_id)
        open_orders = self._orders.of_customer(customer.id, *OPEN)
        return AccountOverview(
            number=customer.number,
            name=customer.name,
            open_orders=len(open_orders),
            reserved_units=sum(self._reservations.units_for(order.serial) for order in open_orders),
            closed=customer.closed_on is not None,
        )

    def close(self, customer_id: int) -> Customer:
        """Close an account. The customer cannot order any more."""
        customer = self._customers.get(customer_id)
        if customer.closed_on is not None:
            raise RuleError(f"the account of {customer.name} is closed already")
        customer.closed_on = clock.today()
        self._session.flush()
        return customer

    def reopen(self, customer_id: int) -> Customer:
        customer = self._customers.get(customer_id)
        customer.closed_on = None
        self._session.flush()
        return customer
