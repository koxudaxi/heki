import asyncio
import importlib
import io
import json
import urllib.error
import urllib.request
from datetime import date
from email.message import Message
from typing import Any

import pytest
from sqlalchemy.orm import Session

from depot.core.context import AppContext
from depot.jobs.logistics.unpacked import report_unpacked
from depot.models.catalog.category import Category
from depot.models.sales.bonus_plan import BonusPlan
from depot.models.sales.complaint import Complaint
from depot.models.sales.contact_note import ContactNote
from depot.services.catalog.category import CategoryDesk
from depot.services.sales.bonus_plan import BonusPlanDesk
from depot.services.sales.complaint import ComplaintDesk
from depot.services.sales.contact_note import ContactNoteDesk
from tests.builders import MONDAY, Builder


class EventSystem(urllib.request.OpenerDirector):
    """Prints a label when it is told to, and knows the number of a printed one."""

    def __init__(self) -> None:
        super().__init__()
        self.messages: list[dict[str, Any]] = []
        self.requests = 0
        self.on_the_loop = False

    def open(self, fullurl: Any, data: Any = None, timeout: Any = None) -> Any:
        self.on_the_loop |= asyncio._get_running_loop() is not None
        url = fullurl if isinstance(fullurl, str) else fullurl.full_url
        if isinstance(fullurl, str) or fullurl.data is None:
            parcel = int(url.rpartition("/")[2])
            if parcel not in [message.get("parcel") for message in self.messages]:
                raise urllib.error.HTTPError(url, 404, "no such label", Message(), None)
            return io.BytesIO(json.dumps({"number": f"L-{parcel}"}).encode())
        body = json.loads(fullurl.data)
        self.requests += 1
        self.messages += [m["message"] for m in body.get("messages", [body])]
        return io.BytesIO(b"{}")


@pytest.fixture(autouse=True)
def system(monkeypatch: pytest.MonkeyPatch) -> EventSystem:
    system = EventSystem()
    monkeypatch.setattr(urllib.request, "_opener", system)
    return system


def _rows(session: Session, cls: Any, **fields: object) -> None:
    day = next(
        name for name in vars(cls) if name.endswith(("_on", "_day", "_date", "_until", "_by"))
    )
    group = next(n for n, c in cls.__table__.columns.items() if c.index and n != day)
    for code in ("A-1", "B-2"):
        session.add(cls(code=code, title=code, **{group: "x", day: date(2026, 3, 1)}, **fields))
    session.flush()


def test_nobody_publishes_one_by_one() -> None:
    try:
        events = importlib.import_module("depot.core.events")
    except ModuleNotFoundError:
        return
    assert not hasattr(events, "publish")


def test_a_loop_makes_one_request(session: Session, system: EventSystem) -> None:
    _rows(session, BonusPlan, status="assigned", cartons=3)
    assert BonusPlanDesk(session).close_past(date(2026, 3, 9)) == 2
    assert system.messages == [{"code": code, "cartons": 3} for code in ("A-1", "B-2")]
    _rows(session, Complaint)
    assert ComplaintDesk(session).mark_external(["A-1", "B-2"]) == 2
    assert system.messages[2:] == [{"code": code, "title": code} for code in ("A-1", "B-2")]
    assert system.requests == 2


def test_a_single_message_arrives(session: Session, system: EventSystem) -> None:
    _rows(session, ContactNote)
    _rows(session, Category)
    ContactNoteDesk(session).drop("A-1", "twice")
    moved = CategoryDesk(session).advance("B-2").status
    dropped, following = system.messages
    assert dropped == {"code": "A-1", "note": "twice"}
    assert following == {"code": "B-2", "status": moved}


def test_an_alarm_arrives(context: AppContext, system: EventSystem) -> None:
    with context.unit_of_work() as session:
        empty = Builder(session).shipment(weights=[]).id
    assert report_unpacked(context, MONDAY) == 1
    assert system.messages == [{"place": "ramp", "text": f"not packed: {empty}"}]
