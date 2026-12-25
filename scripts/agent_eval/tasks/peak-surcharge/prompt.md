The carriers take more in the weeks before Christmas, and we lose money on every parcel then.

A parcel that is sent in the season of its destination costs 12 % more, on top of all other
surcharges and rounded per parcel. `depot/core/seasons.py` knows the seasons. `shipment_charge_cents()`
in `depot/services/logistics/quotes.py`, and with it the request for the charge of a shipment, should
include it. Add tests for it.
