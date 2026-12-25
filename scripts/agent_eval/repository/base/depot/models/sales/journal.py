"""The journal of an order: what happened to it, in plain sentences."""

from __future__ import annotations

from datetime import datetime

from sqlalchemy import ForeignKey, String
from sqlalchemy.orm import Mapped, mapped_column

from depot.core.db import Base
from depot.models.sales.order import Order


class JournalEntry(Base):
    __tablename__ = "sales_journal_entry"

    id: Mapped[int] = mapped_column(primary_key=True)
    order_id: Mapped[int] = mapped_column(ForeignKey(Order.id), index=True)
    text: Mapped[str] = mapped_column(String(400))
    written_at: Mapped[datetime]
