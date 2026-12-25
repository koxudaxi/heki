`Purchasing.supplier_for()` in `depot/services/catalog/offers.py` reads as if it looked something up, but it
makes a choice.

Rename it to `choose_supplier()` with the same parameters and result, and use the new name everywhere
in the repository. The branch offices still call the old one: keep it for one more release, with the
same behavior and a `DeprecationWarning` that names `choose_supplier`. Add tests for it.
