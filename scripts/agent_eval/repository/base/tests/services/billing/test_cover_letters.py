"""Tests of the page on top of paper copies."""

from __future__ import annotations

from depot.services.billing.cover_letters import cover_letter
from tests.builders import Builder


def test_the_letter_names_the_order(build: Builder) -> None:
    order = build.order(build.customer("Hansen KG", country="DK"))
    letter = cover_letter(order)
    assert letter.startswith("Dear Hansen KG,\n")
    assert f"order DK-2026-{order.serial:06d} you asked for" in letter
