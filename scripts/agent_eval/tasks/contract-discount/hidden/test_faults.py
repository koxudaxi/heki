from depot.models.sales.customer import Customer
from depot.services.pricing.quotations import quote
from depot.services.pricing.tariffs import tariff_for


def test_the_next_customer_pays_the_price_of_the_region() -> None:
    before = dict(tariff_for("south"))
    contract = Customer(name="Hansen KG", region="south", contract_discount_percent=10)
    others = Customer(name="Olsen AS", region="south", contract_discount_percent=0)
    first = quote(contract, {"BOX-L": 1})
    assert quote(contract, {"BOX-L": 1}) == first
    assert quote(others, {"BOX-L": 1}).total_cents == before["BOX-L"]
    assert tariff_for("south") == before
