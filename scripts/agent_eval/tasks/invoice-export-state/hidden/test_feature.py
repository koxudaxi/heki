from depot.services.billing.export import invoice_csv
from tests.builders import MONDAY, Builder


def test_the_state_of_every_invoice(build: Builder) -> None:
    customer = build.customer()
    invoices = [
        build.invoice(customer, 123_456),
        build.invoice(customer, 100, paid_on=MONDAY),
        build.invoice(customer, -100),
        build.invoice(customer, -100, paid_on=MONDAY),
        build.invoice(customer, 0),
    ]
    header, *lines = invoice_csv(invoices).splitlines()
    assert header == "number;customer;issued;due;paid;amount;state"
    assert [line.rsplit(";", 2)[1:] for line in lines] == [
        ["1234,56", "open"],
        ["1,00", "paid"],
        ["-1,00", "credit"],
        ["-1,00", "credit"],
        ["0,00", "open"],
    ]
