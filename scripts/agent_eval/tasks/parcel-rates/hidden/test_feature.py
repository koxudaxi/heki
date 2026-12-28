import io
import json
import urllib.request
from typing import Any

import pytest

from depot.integrations.carriers.parcel_rates import parcel_rate_cents


def test_every_started_kilogram_is_paid(monkeypatch: pytest.MonkeyPatch) -> None:
    urls: list[str] = []

    class Carriers(urllib.request.OpenerDirector):
        def open(self, fullurl: Any, *_: Any, **__: Any) -> Any:
            urls.append(fullurl if isinstance(fullurl, str) else fullurl.full_url)
            return io.BytesIO(json.dumps({"base_cents": 390, "cents_per_kilogram": 45}).encode())

    monkeypatch.setattr(urllib.request, "_opener", Carriers())
    prices = [parcel_rate_cents("https://carriers.example", "NL", g) for g in (1, 1000, 1001)]
    assert prices == [435, 435, 480]
    assert set(urls) == {"https://carriers.example/v2/rates/nl"}
