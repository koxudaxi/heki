"""The file the accountants import."""

from __future__ import annotations

import csv
import io
from collections.abc import Iterable

from depot.models.billing.invoice import Invoice

COLUMNS = ("number", "customer", "issued", "due", "paid", "amount")


def invoice_csv(invoices: Iterable[Invoice]) -> str:
    """One line per invoice, amounts with a decimal comma as their program wants them."""
    out = io.StringIO()
    writer = csv.writer(out, delimiter=";", lineterminator="\n")
    writer.writerow(COLUMNS)
    for invoice in invoices:
        writer.writerow(
            (
                invoice.number,
                invoice.customer_id,
                invoice.issued_on.isoformat(),
                invoice.due_on.isoformat(),
                invoice.paid_on.isoformat() if invoice.paid_on else "",
                _amount(invoice.amount_cents),
            )
        )
    return out.getvalue()


def _amount(cents: int) -> str:
    sign = "-" if cents < 0 else ""
    whole, rest = divmod(abs(cents), 100)
    return f"{sign}{whole},{rest:02d}"
