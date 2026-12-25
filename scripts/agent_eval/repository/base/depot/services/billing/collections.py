"""Work for the people who collect open invoices."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from sqlalchemy.orm import Session

from depot.core.money import format_cents
from depot.repositories.billing.invoices import InvoiceRepository
from depot.repositories.sales.customers import CustomerRepository

REMINDER_FROM_CENTS = 2_500


@dataclass(frozen=True, slots=True)
class Reminder:
    customer_id: int
    text: str


def reminders(session: Session, customer_ids: Sequence[int]) -> list[Reminder]:
    """A reminder for each customer who owes enough to be worth the stamp."""
    owed = InvoiceRepository(session).open_cents(customer_ids)
    customers = CustomerRepository(session).by_id(customer_ids)
    return [
        Reminder(
            customer_id=customer_id,
            text=f"Dear {customers[customer_id].name}, {format_cents(cents)} are open.",
        )
        for customer_id, cents in sorted(owed.items())
        if cents >= REMINDER_FROM_CENTS and customer_id in customers
    ]
