Suppliers correct the names of their products in the files they send, and we drop that column.

`SupplierFeed` in `depot/services/catalog/feed.py` should take over the column `name` as well. White space
at the ends is cut and white space between words becomes one blank. An empty field, or a file without
the column, leaves the name as it is. Add tests for it.
