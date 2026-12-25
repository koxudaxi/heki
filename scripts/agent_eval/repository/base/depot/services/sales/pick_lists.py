"""What the pickers fetch from the shelves."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date

from sqlalchemy.orm import Session

from depot.repositories.sales.orders import OrderRepository
from depot.services.sales.states import OPEN


@dataclass(frozen=True, slots=True)
class PickRow:
    """One line of a pick list."""

    serial: int
    sku: str
    title: str
    quantity: int


def pick_list(session: Session, day: date) -> list[PickRow]:
    """The open lines of one day's orders, in the order the orders came in."""
    return [
        PickRow(
            serial=order.serial,
            sku=line.sku,
            title=line.title,
            quantity=line.quantity,
        )
        for order in OrderRepository(session).placed_on(day)
        if order.status in OPEN
        for line in order.lines
    ]


def as_text(rows: list[PickRow]) -> str:
    """The list as the hand scanners print it."""
    return "\n".join(
        f"{row.serial:>6}  {row.sku:<12} {row.quantity:>4}  {row.title}" for row in rows
    )
