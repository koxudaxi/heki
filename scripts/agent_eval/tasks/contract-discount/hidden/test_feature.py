import pytest

from depot.models.sales.customer import Customer
from depot.services.pricing.quotations import quote


@pytest.mark.parametrize(
    ("region", "percent", "box", "pallet"),
    [("south", 10, 74, 1_010), ("west", 5, 76, 940), ("north", 0, 80, 1_100), ("abroad", 20, 69, 1_160)],
)
def test_a_contract_lowers_every_price(region: str, percent: int, box: int, pallet: int) -> None:
    customer = Customer(name="Hansen KG", region=region, contract_discount_percent=percent)
    quotation = quote(customer, {"BOX-M": 10, "PALLET-EU": 2})
    assert [line.unit_price_cents for line in quotation.lines] == [box, pallet]
    assert quotation.total_cents == 10 * box + 2 * pallet
