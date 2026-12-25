from datetime import date

from depot.api.sales.presenters import order_payload, public_number
from depot.services.sales.notices import cancellation_notice, dispatch_notice
from tests.builders import Builder


def test_the_mails_have_the_number_of_the_shop(build: Builder) -> None:
    order = build.order(build.customer("Olsen AS", country="NO"), placed_on=date(2025, 12, 30))
    number = f"NO-2025-{order.serial:06d}"
    mail = dispatch_notice(order, build.shipment(order, weights=[1, 1]))
    assert mail.splitlines()[2:4] == [
        f"your order {number} left our warehouse on 02 March 2026",
        "in 2 parcels.",
    ]
    assert f"we have cancelled your order {number}: sold out." in cancellation_notice(order, "sold out")


def test_the_api_shows_what_it_showed(build: Builder) -> None:
    order = build.order()
    assert public_number(order) == f"DE-2026-{order.serial:06d}"
    assert order_payload(order, "EUR")["number"] == public_number(order)
