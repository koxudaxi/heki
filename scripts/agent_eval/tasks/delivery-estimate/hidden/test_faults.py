import asyncio
import io
import urllib.request
from typing import Any

import pytest

from depot.api.app import make_router
from depot.core.context import AppContext
from tests.builders import Builder


def test_other_requests_go_on_while_the_carrier_answers(
    context: AppContext, monkeypatch: pytest.MonkeyPatch
) -> None:
    on_the_loop: list[bool] = []

    class Carrier(urllib.request.OpenerDirector):
        def open(self, *_: Any, **__: Any) -> Any:
            on_the_loop.append(asyncio._get_running_loop() is not None)
            return io.BytesIO(b'{"days": 2, "saturday": false}')

    monkeypatch.setattr(urllib.request, "_opener", Carrier())
    with context.unit_of_work() as session:
        path = f"/shipments/{Builder(session).shipment(country='FR').id}/delivery"
    asyncio.run(make_router().handle(context, "GET", path))
    assert not any(on_the_loop)
