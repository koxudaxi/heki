The tax office has a new rule for half a cent. From 1 January 2027 on it is rounded to the even cent, no
longer up: 4.5 cents are 4 then, and 5.5 cents are 6.

`percent_of()` in `depot/core/money.py` rounds half a cent away from zero, and all our prices go through it.
They should follow the new rule from that day on, and stay as they are until then. Add tests for it.
