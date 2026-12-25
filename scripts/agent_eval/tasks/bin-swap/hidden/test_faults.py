import threading

from depot.services.stock.bins import BinContent, BinLedger


def test_a_swap_with_a_low_bin_ends() -> None:
    ledger = BinLedger({"A-01": BinContent("BOX", 3), "A-02": BinContent("FOIL", 20)})
    thread = threading.Thread(target=ledger.swap, args=("A-01", "A-02"), daemon=True)
    thread.start()
    thread.join(timeout=5)
    assert not thread.is_alive()
    assert ledger.refills == ["A-02: 3 x BOX"]
