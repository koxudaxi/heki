"""Invoices and the credit reviews of customers."""

from __future__ import annotations

from datetime import date

from sqlalchemy import ForeignKey, String
from sqlalchemy.orm import Mapped, mapped_column

from depot.core.db import Base
from depot.models.sales.customer import Customer


class Invoice(Base):
    __tablename__ = "billing_invoice"

    id: Mapped[int] = mapped_column(primary_key=True)
    number: Mapped[str] = mapped_column(String(20), unique=True)
    customer_id: Mapped[int] = mapped_column(ForeignKey(Customer.id), index=True)
    amount_cents: Mapped[int]
    issued_on: Mapped[date]
    due_on: Mapped[date]
    paid_on: Mapped[date | None] = mapped_column(default=None)


class CreditReview(Base):
    """A yearly look at how a customer pays. The newest one counts."""

    __tablename__ = "billing_credit_review"

    id: Mapped[int] = mapped_column(primary_key=True)
    customer_id: Mapped[int] = mapped_column(ForeignKey(Customer.id), index=True)
    reviewed_on: Mapped[date]
    score: Mapped[int]
