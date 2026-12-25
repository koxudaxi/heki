Customer care sees two shipments for one order and does not know why. A split should leave a note.

After `ShipmentSplitter.split()` in `depot/services/logistics/splitting.py`, the journal of the order has an
entry that says what happened, with the ids of both shipments:

    shipment 17 split: 2 parcels moved to shipment 21

One parcel is `1 parcel`. A split that is refused leaves no entry. Add tests for it.
