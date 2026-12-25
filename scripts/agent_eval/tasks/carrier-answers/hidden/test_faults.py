import io
import json
import urllib.request
from datetime import date
from typing import Any

import pytest

from depot.core.context import Settings
from depot.services.logistics.carrier_terms import surcharge_percent
from depot.services.logistics.ramp import ramp_is_open, vans_drive
from depot.services.logistics.rounds import takes_longer

ANSWER = {"days": ["2026-05-14"], "prefixes": ["25", "18"], "percent": {"EX": 40}}


@pytest.fixture(autouse=True)
def carriers(monkeypatch: pytest.MonkeyPatch) -> None:
    class Carriers(urllib.request.OpenerDirector):
        def open(self, *_: Any, **__: Any) -> Any:
            return io.BytesIO(json.dumps(ANSWER).encode())

    monkeypatch.setattr(urllib.request, "_opener", Carriers())


def test_the_next_customer_has_a_contract_of_their_own() -> None:
    assert surcharge_percent(Settings(), "FR", "EX", {"EX": 15}) == 25
    assert surcharge_percent(Settings(), "FR", "EX", {"EX": 15}) == 25
    assert surcharge_percent(Settings(), "FR", "EX", {}) == 40


def test_the_next_branch_has_rounds_of_its_own() -> None:
    assert not takes_longer(Settings(), "DE", "25845", own=["25"])
    assert takes_longer(Settings(), "DE", "25845", own=[])


def test_the_vans_drive_when_the_ramp_is_shut() -> None:
    bridge = date(2026, 5, 15)
    assert vans_drive(Settings(), "DE", bridge)
    assert not ramp_is_open(Settings(), "DE", bridge)
    assert vans_drive(Settings(), "DE", bridge)
