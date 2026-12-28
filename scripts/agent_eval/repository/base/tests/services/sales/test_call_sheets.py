"""Tests of the calls of customer care."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.models.sales.order import OrderStatus
from depot.services.sales.call_sheets import CallRow, call_sheet
from tests.builders import Builder


def test_open_orders_are_counted(session: Session, build: Builder) -> None:
    waiting, served = build.customer("Hansen KG"), build.customer("Maler Voss")
    build.order(waiting)
    build.order(waiting, status=OrderStatus.CONFIRMED)
    build.order(served, status=OrderStatus.SHIPPED)
    rows = call_sheet(session, [served.id, waiting.id])
    assert rows == [CallRow("Maler Voss", 0), CallRow("Hansen KG", 2)]
