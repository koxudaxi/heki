The preview of an order promises too much when a product is on two lines: with 5 boxes in stock,
lines of 4 and 3 boxes are both shown as covered.

In `preview_allocation()` in `depot/services/stock/allocation.py`, the lines of one preview share the
stock: a line gets what the lines before it left, so the example gives 4 and 1. Add tests for it.
