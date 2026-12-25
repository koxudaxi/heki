from depot.services.stock.allocation import Wish, preview_allocation
from depot.services.stock.snapshots import SnapshotStore


def test_a_preview_takes_nothing() -> None:
    counted = {"BOX": 5}
    store = SnapshotStore(lambda: counted)
    wishes = [Wish("BOX", 4), Wish("BOX", 3)]
    first = preview_allocation(store, wishes)
    assert preview_allocation(store, wishes) == first
    assert store.current().level("BOX") == 5
    assert counted == {"BOX": 5}
