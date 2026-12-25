"""Tests of shipments: plans, charges, packing and splitting."""

from __future__ import annotations

from datetime import date
from typing import Any

import pytest
from sqlalchemy.orm import Session

from depot.core.context import AppContext, Settings
from depot.core.errors import IntegrationError, RuleError
from depot.integrations.carriers import timetable
from depot.jobs.logistics.arrivals import note_arrivals
from depot.repositories.sales.journal import JournalRepository
from depot.services.logistics.packing import PackingAdvisor
from depot.services.logistics.planner import DeliveryPlanner
from depot.services.logistics.quotes import shipment_charge_cents
from depot.services.logistics.splitting import ShipmentSplitter
from tests.builders import MONDAY, Builder

FRIDAY = date(2026, 3, 6)


@pytest.fixture
def carrier(monkeypatch: pytest.MonkeyPatch) -> dict[str, Any]:
    """What the carriers answer. A test may change it."""
    answer: dict[str, Any] = {"days": 2, "saturday": False}
    monkeypatch.setattr(timetable, "get_json", lambda url: answer)
    return answer


def test_a_parcel_at_home_arrives_the_next_day(build: Builder) -> None:
    plan = DeliveryPlanner(Settings()).plan(build.shipment(ships_on=FRIDAY))
    assert (plan.leaves_on, plan.arrives_on) == (FRIDAY, date(2026, 3, 7))


def test_a_parcel_abroad_waits_for_the_week(build: Builder, carrier: dict[str, Any]) -> None:
    plan = DeliveryPlanner(Settings()).plan(build.shipment(country="FR", ships_on=FRIDAY))
    assert plan.arrives_on == date(2026, 3, 9)
    carrier["days"] = "soon"
    with pytest.raises(IntegrationError):
        DeliveryPlanner(Settings()).plan(build.shipment(country="FR"))


def test_the_night_job_notes_the_arrivals(context: AppContext, carrier: dict[str, Any]) -> None:
    with context.unit_of_work() as session:
        shipment = Builder(session).shipment(country="FR")
        order_id = shipment.order_id
    assert note_arrivals(context, MONDAY) == 1
    with context.unit_of_work() as session:
        entries = JournalRepository(session).of_order(order_id)
        assert [entry.text for entry in entries] == ["arrives on 04.03.2026"]


def test_every_parcel_is_charged(build: Builder) -> None:
    assert shipment_charge_cents(build.shipment(weights=[1_000, 4_000])) == 420 + 540
    assert shipment_charge_cents(build.shipment(weights=[1_000], country="FR")) == 672
    assert shipment_charge_cents(build.shipment(weights=[1_000], express=True)) == 588


def test_heavy_parcels_need_two_people(build: Builder) -> None:
    advice = PackingAdvisor().advise(build.shipment(weights=[1_500, 40_000]))
    assert advice.cartons == ("S", "pallet")
    assert advice.needs_two_people


def test_a_split_moves_parcels(session: Session, build: Builder) -> None:
    shipment = build.shipment(weights=[1_000, 2_000, 3_000], country="FR")
    moved = shipment.parcels[2]
    other = ShipmentSplitter(session).split(shipment.id, [moved.id])
    assert [parcel.weight_g for parcel in shipment.parcels] == [1_000, 2_000]
    assert (other.country, other.parcels) == ("FR", [moved])


def test_a_split_keeps_a_parcel_on_each_side(session: Session, build: Builder) -> None:
    shipment = build.shipment(weights=[1_000, 2_000])
    splitter = ShipmentSplitter(session)
    ids = [parcel.id for parcel in shipment.parcels]
    for parcel_ids in ([], ids, [ids[0], -1]):
        with pytest.raises(RuleError):
            splitter.split(shipment.id, parcel_ids)
    shipment.parcels[0].label = "00340434161094042557"
    with pytest.raises(RuleError, match="label"):
        splitter.split(shipment.id, ids[:1])
