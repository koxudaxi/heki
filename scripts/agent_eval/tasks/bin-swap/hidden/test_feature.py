import pytest

from depot.core.errors import NotFoundError
from depot.services.stock.bins import BinContent, BinLedger


def test_the_contents_change_places() -> None:
    box, foil = BinContent("BOX", 10), BinContent("FOIL", 20)
    ledger = BinLedger({"A-01": box, "A-02": foil})
    ledger.swap("A-01", "A-02")
    assert (ledger.content("A-01"), ledger.content("A-02")) == (foil, box)
    assert ledger.refills == []


@pytest.mark.parametrize("bins", [("A-01", "Z-99"), ("Z-99", "A-01")])
def test_an_unknown_bin_changes_nothing(bins: tuple[str, str]) -> None:
    ledger = BinLedger({"A-01": BinContent("BOX", 10)})
    with pytest.raises(NotFoundError):
        ledger.swap(*bins)
    assert ledger.content("A-01") == BinContent("BOX", 10)
