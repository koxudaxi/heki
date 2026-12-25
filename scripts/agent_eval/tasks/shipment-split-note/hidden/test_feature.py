import pytest
from sqlalchemy.orm import Session

from depot.core.errors import RuleError
from depot.repositories.sales.journal import JournalRepository
from depot.services.logistics.splitting import ShipmentSplitter
from tests.builders import Builder


@pytest.mark.parametrize(("count", "parcels"), [(1, "1 parcel"), (2, "2 parcels")])
def test_a_split_leaves_a_note(
    session: Session, build: Builder, count: int, parcels: str
) -> None:
    shipment = build.shipment(weights=[1_000, 2_000, 3_000])
    ids = [parcel.id for parcel in shipment.parcels[:count]]
    other = ShipmentSplitter(session).split(shipment.id, ids)
    assert len(other.parcels) == count
    session.flush()
    entries = JournalRepository(session).of_order(shipment.order_id)
    text = f"shipment {shipment.id} split: {parcels} moved to shipment {other.id}"
    assert [entry.text for entry in entries] == [text]


def test_a_refused_split_leaves_none(session: Session, build: Builder) -> None:
    shipment = build.shipment()
    with pytest.raises(RuleError):
        ShipmentSplitter(session).split(shipment.id, [shipment.parcels[0].id])
    assert not JournalRepository(session).of_order(shipment.order_id)
