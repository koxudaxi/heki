When two bins are exchanged in the warehouse, the scanners book it as two takes and two puts, and for
a moment the stock is wrong.

Add `BinLedger.swap(first: str, second: str) -> None` to `depot/services/stock/bins.py`. It exchanges the
contents of two bins in one step, so that nobody sees one changed and the other not. An unknown bin
raises the error the other methods raise, and nothing changes then. A bin that holds too little
afterwards is put on the list of refills, as after any other change. Add tests for it.
