"""Tests of printing labels once more."""

from __future__ import annotations

from sqlalchemy.orm import Session

from depot.services.logistics.relabelling import drop_labels
from tests.builders import Builder


def test_all_labels_are_dropped(session: Session, build: Builder) -> None:
    shipment = build.shipment(weights=[500, 900])
    shipment.parcels[1].label = "L-7"
    assert drop_labels(session, shipment.id) == 1
    assert [parcel.label for parcel in shipment.parcels] == [None, None]
