"""Customers and their accounts."""

from __future__ import annotations

from datetime import date

from sqlalchemy import String
from sqlalchemy.orm import Mapped, mapped_column

from depot.core.db import Base


class Customer(Base):
    __tablename__ = "sales_customer"

    id: Mapped[int] = mapped_column(primary_key=True)
    number: Mapped[str] = mapped_column(String(16), unique=True)
    name: Mapped[str] = mapped_column(String(120))
    country: Mapped[str] = mapped_column(String(2), default="DE")
    region: Mapped[str] = mapped_column(String(16), default="north")
    contract_discount_percent: Mapped[int] = mapped_column(default=0)
    closed_on: Mapped[date | None] = mapped_column(default=None)
