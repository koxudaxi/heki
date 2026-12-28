"""Tests of the prices for pallets."""

from __future__ import annotations

import pytest

from depot.integrations.carriers import pallets


def test_every_pallet_costs_the_same(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pallets, "get_json", lambda url: {"cents_per_pallet": 4_500})
    assert pallets.pallet_rate_cents("https://carriers.example", "NL", 3) == 13_500
