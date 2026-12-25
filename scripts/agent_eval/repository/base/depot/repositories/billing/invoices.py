"""Queries of invoices."""

from __future__ import annotations

from collections.abc import Sequence
from datetime import date

from sqlalchemy import func, select
from sqlalchemy.orm import Session

from depot.core.batches import batches
from depot.models.billing.invoice import Invoice


class InvoiceRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def issued_between(self, first: date, last: date) -> Sequence[Invoice]:
        statement = (
            select(Invoice)
            .where(Invoice.issued_on.between(first, last))
            .order_by(Invoice.issued_on, Invoice.number)
        )
        return self._session.scalars(statement).all()

    def open_cents(self, customer_ids: Sequence[int]) -> dict[int, int]:
        """What each customer still owes. A customer without an open invoice is left out."""
        owed: dict[int, int] = {}
        for batch in batches(customer_ids):
            statement = (
                select(Invoice.customer_id, func.sum(Invoice.amount_cents))
                .where(Invoice.customer_id.in_(batch), Invoice.paid_on.is_(None))
                .group_by(Invoice.customer_id)
            )
            for customer_id, cents in self._session.execute(statement):
                owed[customer_id] = int(cents)
        return owed
