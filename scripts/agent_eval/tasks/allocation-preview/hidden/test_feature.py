import pytest

from depot.services.stock.allocation import Wish, is_complete, preview_allocation
from depot.services.stock.snapshots import SnapshotStore


@pytest.mark.parametrize(
    ("wishes", "available"),
    [
        ([("BOX", 4), ("BOX", 3)], [4, 1]),
        ([("BOX", 4), ("FOIL", 1), ("BOX", 3), ("BOX", 1)], [4, 1, 1, 0]),
        ([("BOX", 2), ("BOX", 3)], [2, 3]),
        ([("NONE", 2), ("NONE", 1)], [0, 0]),
        ([], []),
    ],
)
def test_lines_share_the_stock(wishes: list[tuple[str, int]], available: list[int]) -> None:
    store = SnapshotStore(lambda: {"BOX": 5, "FOIL": 1})
    preview = preview_allocation(store, [Wish(sku, units) for sku, units in wishes])
    assert [line.available for line in preview] == available
    assert [(line.sku, line.wanted) for line in preview] == wishes
    assert is_complete(preview) == (available == [units for _, units in wishes])
