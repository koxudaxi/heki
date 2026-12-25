"""Tests of what we do with the answers of the carriers."""

from __future__ import annotations

import io
import json
import urllib.request
from datetime import date
from typing import Any

import pytest

from depot.core.context import Settings
from depot.core.errors import NotFoundError
from depot.services.logistics.carrier_terms import services_for, surcharge_percent
from depot.services.logistics.ramp import next_pickup, ramp_is_open, vans_drive
from depot.services.logistics.rounds import hub_town, takes_longer

ANSWERS: dict[str, dict[str, Any]] = {
    "closed/2026": {"days": ["2026-05-14", "2026-12-25"]},
    "pickups": {"hours": [16, 9, 12]},
    "remote": {"prefixes": ["25", "18"]},
    "hubs": {"hubs": {"H1": "Hamburg"}},
    "services": {"names": {"EX": "Express", "ST": "Standard"}},
    "surcharges": {"percent": {"EX": 40, "ST": 5}},
    "limits": {"length_cm": {"EX": 120, "ST": 200}},
}


class Carriers(urllib.request.OpenerDirector):
    """Answers for every country the same."""

    def open(self, fullurl: Any, *_: Any, **__: Any) -> Any:
        url = fullurl if isinstance(fullurl, str) else fullurl.full_url
        _, _, question = url.partition("/v2/countries/")
        return io.BytesIO(json.dumps(ANSWERS[question.partition("/")[2]]).encode())


@pytest.fixture(autouse=True)
def carriers(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(urllib.request, "_opener", Carriers())


def test_the_ramp_is_shut_on_a_bridge_day() -> None:
    assert ramp_is_open(Settings(), "DE", date(2026, 5, 13))
    assert not ramp_is_open(Settings(), "DE", date(2026, 5, 15))
    assert not ramp_is_open(Settings(), "DE", date(2026, 5, 16))


def test_the_vans_drive_on_every_other_day() -> None:
    assert not vans_drive(Settings(), "AT", date(2026, 12, 25))
    assert vans_drive(Settings(), "AT", date(2026, 5, 15))


def test_the_next_van() -> None:
    assert [next_pickup(Settings(), "DE", hour) for hour in (8, 12, 17)] == [9, 12, None]


def test_a_contract_lowers_a_surcharge() -> None:
    assert surcharge_percent(Settings(), "FR", "EX", {"EX": 15}) == 25
    assert surcharge_percent(Settings(), "BE", "ST", {"ST": 10}) == 0
    with pytest.raises(NotFoundError):
        surcharge_percent(Settings(), "FR", "XX", {})


def test_the_services_for_a_long_parcel() -> None:
    assert services_for(Settings(), "FR", 150) == ["Standard"]
    assert services_for(Settings(), "FR", 90) == ["Express", "Standard"]


def test_our_own_rounds_are_quick() -> None:
    assert takes_longer(Settings(), "DE", "25845", own=[])
    assert not takes_longer(Settings(), "DK", "25845", own=["25"])
    assert hub_town(Settings(), "DE", "H1") == "Hamburg"
    assert hub_town(Settings(), "DE", "H2") == "unknown"
