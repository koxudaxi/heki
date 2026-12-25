"""How far a customer is trusted to pay later."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date

from sqlalchemy.orm import Session

from depot.domain.billing.scores import grade_of
from depot.models.sales.customer import Customer
from depot.repositories.billing.credit_reviews import CreditReviewRepository


@dataclass(frozen=True, slots=True)
class CreditCard:
    """What the customer's page says about the credit."""

    standing: str
    reviewed_on: date | None


class CreditBook:
    """The credit of the customers."""

    def __init__(self, session: Session) -> None:
        self._reviews = CreditReviewRepository(session)

    def card(self, customer: Customer) -> CreditCard:
        review = self._reviews.newest(customer.id)
        return CreditCard(
            standing=self.standing(customer),
            reviewed_on=review.reviewed_on if review else None,
        )

    def standing(self, customer: Customer) -> str:
        """`good`, `watch`, `stop`, or `new` for a customer without a review."""
        if customer.closed_on is not None:
            return "stop"
        return self._grade(customer.id)

    def _grade(self, customer_id: int) -> str:
        review = self._reviews.newest(customer_id)
        return grade_of(review.score if review else None)
