"""Tests of credit, reminders and the file for the accountants."""

from __future__ import annotations

from datetime import date

from sqlalchemy.orm import Session

from depot.services.billing.collections import reminders
from depot.services.billing.credit import CreditBook
from depot.services.billing.export import invoice_csv
from tests.builders import MONDAY, Builder


def test_the_newest_review_decides(session: Session, build: Builder) -> None:
    customer, unknown = build.customer(), build.customer()
    build.review(customer, 80, date(2024, 1, 10))
    build.review(customer, 50, date(2025, 1, 10))
    book = CreditBook(session)
    assert book.standing(customer) == "watch"
    assert book.card(customer).reviewed_on == date(2025, 1, 10)
    assert book.standing(unknown) == "new"
    assert book.card(unknown).reviewed_on is None


def test_a_closed_account_gets_no_credit(session: Session, build: Builder) -> None:
    customer = build.customer(closed_on=MONDAY)
    build.review(customer, 95)
    assert CreditBook(session).standing(customer) == "stop"


def test_small_sums_get_no_reminder(session: Session, build: Builder) -> None:
    big, small, paid = build.customer("Big"), build.customer("Small"), build.customer("Paid")
    build.invoice(big, 2_000)
    build.invoice(big, 1_500)
    build.invoice(small, 900)
    build.invoice(paid, 9_000, paid_on=MONDAY)
    found = reminders(session, [big.id, small.id, paid.id])
    assert [reminder.text for reminder in found] == ["Dear Big, 35.00 EUR are open."]


def test_the_export_has_one_line_per_invoice(build: Builder) -> None:
    customer = build.customer()
    invoices = [
        build.invoice(customer, 123_456),
        build.invoice(customer, -500, paid_on=date(2026, 3, 9)),
    ]
    header, first, second = invoice_csv(invoices).splitlines()
    assert header.startswith("number;customer;issued;due;paid;amount")
    assert first == f"{invoices[0].number};{customer.id};2026-03-02;2026-04-01;;1234,56"
    assert second.endswith(";2026-03-09;-5,00")
