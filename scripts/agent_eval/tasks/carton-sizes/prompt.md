The purchasers change the cartons more often than we release, and some are sold out for weeks.

`carton_sizes()` in `depot/integrations/warehouse/cartons.py` returns a fixed list. The system of the
warehouse knows better. `GET {WAREHOUSE}/v1/cartons` answers

    {"cartons": [{"name": "M", "holds_g": 10000, "in_stock": true}, {"name": "S", "holds_g": 2000, "in_stock": false}]}

Return the sizes that are in stock there, the smallest first. Add or change the tests.
