"""Queries of credit reviews."""

from __future__ import annotations

from collections.abc import Sequence

from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.models.billing.invoice import CreditReview


class CreditReviewRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def newest(self, customer_id: int) -> CreditReview | None:
        """The review that counts, or none for a customer never reviewed."""
        statement = (
            select(CreditReview)
            .where(CreditReview.customer_id == customer_id)
            .order_by(CreditReview.reviewed_on.desc(), CreditReview.id.desc())
            .limit(1)
        )
        return self._session.scalar(statement)

    def history(self, customer_id: int) -> Sequence[CreditReview]:
        statement = (
            select(CreditReview)
            .where(CreditReview.customer_id == customer_id)
            .order_by(CreditReview.reviewed_on, CreditReview.id)
        )
        return self._session.scalars(statement).all()
