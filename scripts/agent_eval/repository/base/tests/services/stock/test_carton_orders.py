"""Tests of the orders of cartons."""

from __future__ import annotations

import pytest

from depot.core.errors import IntegrationError
from depot.integrations.warehouse import cartons
from depot.services.stock.carton_orders import cartons_to_order


def test_what_is_missing_is_ordered(monkeypatch: pytest.MonkeyPatch) -> None:
    left = {"S": 20, "M": 500, "L": 199}
    monkeypatch.setattr(cartons, "get_json", lambda url: {"left": left[url[-1]]})
    assert cartons_to_order() == {"S": 180, "L": 1}
    monkeypatch.setattr(cartons, "get_json", lambda url: {})
    with pytest.raises(IntegrationError):
        cartons_to_order()
