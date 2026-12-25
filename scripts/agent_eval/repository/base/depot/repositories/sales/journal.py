"""Reading and writing the journal of an order."""

from __future__ import annotations

from collections.abc import Sequence

from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.core import clock
from depot.models.sales.journal import JournalEntry

TEXT_LIMIT = 400


class JournalRepository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def of_order(self, order_id: int) -> Sequence[JournalEntry]:
        """The entries of an order, the oldest first."""
        statement = (
            select(JournalEntry).where(JournalEntry.order_id == order_id).order_by(JournalEntry.id)
        )
        return self._session.scalars(statement).all()

    def record(self, order_id: int, text: str) -> JournalEntry:
        """Write one entry into the journal of an order."""
        entry = JournalEntry(order_id=order_id, text=_shortened(text), written_at=clock.now())
        return self._append(entry)

    def _append(self, entry: JournalEntry) -> JournalEntry:
        self._session.add(entry)
        self._keep()
        return entry

    def _keep(self) -> None:
        # The nightly jobs write their entries here. One that stops half way leaves the entries of
        # what it has done.
        self._session.commit()


def _shortened(text: str) -> str:
    text = " ".join(text.split())
    return text if len(text) <= TEXT_LIMIT else text[: TEXT_LIMIT - 1] + "…"
