import asyncio
import io
import urllib.request
from typing import Any

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from tests.builders import Builder


def test_other_requests_go_on_while_the_warehouse_answers(
    context: AppContext, monkeypatch: pytest.MonkeyPatch
) -> None:
    on_the_loop: list[bool] = []

    class Warehouse(urllib.request.OpenerDirector):
        def open(self, *_: Any, **__: Any) -> Any:
            on_the_loop.append(asyncio._get_running_loop() is not None)
            return io.BytesIO(b'{"cartons": [{"name": "S", "holds_g": 2000, "in_stock": true}]}')

    monkeypatch.setattr(urllib.request, "_opener", Warehouse())
    with context.unit_of_work() as session:
        path = f"/shipments/{Builder(session).shipment(weights=[1_000]).id}/packing"
    answer = asyncio.run(make_router().handle(context, "GET", path))
    assert answer == {"cartons": ["S"], "two_people": False}
    assert not any(on_the_loop)
