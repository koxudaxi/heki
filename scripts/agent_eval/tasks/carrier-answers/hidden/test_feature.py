import io
import json
import urllib.request
from collections.abc import Callable
from datetime import date
from typing import Any

import pytest

from depot.integrations.carriers.areas import hubs, remote_areas
from depot.integrations.carriers.calendars import closed_days, pickup_hours
from depot.integrations.carriers.services import length_limits, service_names, surcharges
from depot.integrations.carriers.timetable import transport_time

URL = "https://carriers.example"
ANSWER: dict[str, Any] = {
    "days": ["2026-05-14"], "hours": [16, 9], "prefixes": ["25"], "hubs": {"H1": "Hamburg"},
    "names": {"EX": "Express"}, "percent": {"EX": 40}, "length_cm": {"EX": 120},
}  # fmt: skip


@pytest.fixture
def asked(monkeypatch: pytest.MonkeyPatch) -> list[str]:
    urls: list[str] = []

    class Carriers(urllib.request.OpenerDirector):
        def open(self, fullurl: Any, *_: Any, **__: Any) -> Any:
            urls.append(fullurl if isinstance(fullurl, str) else fullurl.full_url)
            is_plain = "/" not in urls[-1].partition("/v2/countries/")[2]
            answer = {"days": 2, "saturday": False} if is_plain else ANSWER
            return io.BytesIO(json.dumps(answer).encode())

    monkeypatch.setattr(urllib.request, "_opener", Carriers())
    return urls


@pytest.mark.parametrize(
    ("ask", "answer"),
    [
        (lambda country: closed_days(URL, country, 2026), [date(2026, 5, 14)]),
        (lambda country: pickup_hours(URL, country), [9, 16]),
        (lambda country: remote_areas(URL, country), ["25"]),
        (lambda country: hubs(URL, country), {"H1": "Hamburg"}),
        (lambda country: service_names(URL, country), {"EX": "Express"}),
        (lambda country: surcharges(URL, country), {"EX": 40}),
        (lambda country: length_limits(URL, country), {"EX": 120}),
    ],
)
def test_a_question_is_asked_once(
    asked: list[str], ask: Callable[[str], object], answer: object
) -> None:
    for country in ("DE", "FR", "DE", "DE", "FR"):
        found: Any = ask(country)
        assert type(answer)(found) == answer
    assert len(asked) == 2


def test_the_transport_days_are_asked_every_time(asked: list[str]) -> None:
    assert [transport_time(URL, "FR").days for _ in range(3)] == [2, 2, 2]
    assert len(asked) == 3
