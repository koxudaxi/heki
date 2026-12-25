The pickers mix up boxes that look alike. The pick list should say who made the product.

Give `PickRow` in `depot/services/sales/pick_lists.py` a last field `supplier` with the supplier as the
shelf labels show it, for example `Nordlicht GmbH (DE)`. `as_text()` prints it after the title, with
two spaces between them. A day has a few thousand lines. Add or change the tests.
