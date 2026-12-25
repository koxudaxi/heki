Customers keep asking when their parcels arrive. Give the shop's front end a way to find out.

Add the request `GET /shipments/{shipment_id}/delivery`. It answers with the days `DeliveryPlanner`
works out for the shipment, as ISO dates:

    {"leaves_on": "2026-03-06", "arrives_on": "2026-03-07"}

An unknown shipment is answered like in the other requests about shipments. Add tests for the
new request.
