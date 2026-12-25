import pytest

from depot.core.context import AppContext
from depot.repositories.logistics.shipments import ShipmentRepository
from depot.repositories.sales.journal import JournalRepository
from depot.services.logistics.splitting import ShipmentSplitter
from tests.builders import Builder


def test_a_failure_after_the_split_saves_nothing(context: AppContext) -> None:
    with context.unit_of_work() as session:
        shipment = Builder(session).shipment(weights=[1_000, 2_000])
        shipment_id, order_id = shipment.id, shipment.order_id
        moved = shipment.parcels[0].id
    with pytest.raises(ZeroDivisionError), context.unit_of_work() as session:
        ShipmentSplitter(session).split(shipment_id, [moved])
        raise ZeroDivisionError
    with context.unit_of_work() as session:
        assert len(ShipmentRepository(session).get(shipment_id).parcels) == 2
        assert not JournalRepository(session).of_order(order_id)
