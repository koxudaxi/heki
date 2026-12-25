import io
import json
import urllib.request
from typing import Any

import pytest

from depot.integrations.warehouse.cartons import carton_sizes
from depot.services.logistics.packing import PackingAdvisor
from depot.services.stock.carton_orders import cartons_to_order
from tests.builders import Builder


@pytest.fixture(autouse=True)
def asked(monkeypatch: pytest.MonkeyPatch) -> list[str]:
    urls: list[str] = []
    rows = [("L", 30_000, True), ("XS", 500, False), ("S", 1_500, True), ("M", 9_000, True)]
    cartons = [{"name": n, "holds_g": holds, "in_stock": there} for n, holds, there in rows]

    class Warehouse(urllib.request.OpenerDirector):
        def open(self, fullurl: Any, *_: Any, **__: Any) -> Any:
            urls.append(fullurl if isinstance(fullurl, str) else fullurl.full_url)
            answer = {"cartons": cartons} if urls[-1].endswith("/v1/cartons") else {"left": 150}
            return io.BytesIO(json.dumps(answer).encode())

    monkeypatch.setattr(urllib.request, "_opener", Warehouse())
    return urls


def test_the_sizes_in_stock(asked: list[str]) -> None:
    sizes = [(size.name, size.holds_g) for size in carton_sizes()]
    assert sizes == [("S", 1_500), ("M", 9_000), ("L", 30_000)]
    assert asked == ["https://warehouse.depot.example/v1/cartons"]


def test_who_uses_them_gets_them(build: Builder) -> None:
    advice = PackingAdvisor().advise(build.shipment(weights=[400, 1_600, 31_000]))
    assert advice.cartons == ("S", "M", "pallet")
    # The ticket does not say whether the sizes that are sold out are ordered as well.
    orders = cartons_to_order()
    assert orders in ({"S": 50, "M": 50, "L": 50}, {"XS": 50, "S": 50, "M": 50, "L": 50})
