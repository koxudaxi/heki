"""Short ways to make the records the tests need."""

from __future__ import annotations

from collections.abc import Sequence
from datetime import date
from itertools import count

from sqlalchemy.orm import Session

from depot.models.billing.invoice import CreditReview, Invoice
from depot.models.catalog.product import Product, Supplier, SupplierApproval
from depot.models.logistics.shipment import Parcel, Shipment
from depot.models.sales.customer import Customer
from depot.models.sales.order import Order, OrderLine, OrderStatus

MONDAY = date(2026, 3, 2)
_numbers = count(1)


class Builder:
    """Adds records to a session and flushes, so that they have their ids."""

    def __init__(self, session: Session) -> None:
        self.session = session

    def customer(self, name: str = "Hansen KG", **fields: object) -> Customer:
        customer = Customer(number=f"K{next(_numbers):05d}", name=name, **fields)
        return self._added(customer)

    def supplier(self, name: str = "Nordlicht GmbH", country: str = "DE") -> Supplier:
        return self._added(Supplier(name=name, country=country))

    def approval(self, supplier: Supplier, valid_until: date) -> SupplierApproval:
        return self._added(SupplierApproval(supplier_id=supplier.id, valid_until=valid_until))

    def product(
        self, name: str = "Folding box", supplier: Supplier | None = None, **fields: object
    ) -> Product:
        supplier = supplier or self.supplier()
        values = {"sku": f"SKU-{next(_numbers)}", "list_price_cents": 1_000, "weight_g": 500}
        return self._added(Product(name=name, supplier_id=supplier.id, **(values | fields)))

    def order(
        self,
        customer: Customer | None = None,
        lines: Sequence[tuple[Product, int]] = (),
        placed_on: date = MONDAY,
        status: OrderStatus = OrderStatus.NEW,
    ) -> Order:
        customer = customer or self.customer()
        order = Order(
            serial=next(_numbers), placed_on=placed_on, status=status, customer_id=customer.id
        )
        for product, quantity in lines or [(self.product(), 1)]:
            order.lines.append(
                OrderLine(
                    product_id=product.id,
                    sku=product.sku,
                    title=product.name,
                    quantity=quantity,
                    unit_price_cents=product.list_price_cents,
                )
            )
        return self._added(order)

    def shipment(
        self,
        order: Order | None = None,
        weights: Sequence[int] = (1_000,),
        country: str = "DE",
        ships_on: date = MONDAY,
        express: bool = False,
    ) -> Shipment:
        order = order or self.order()
        shipment = Shipment(order_id=order.id, country=country, ships_on=ships_on, express=express)
        shipment.parcels.extend(Parcel(weight_g=weight) for weight in weights)
        return self._added(shipment)

    def invoice(self, customer: Customer, amount_cents: int, **fields: object) -> Invoice:
        values = {"issued_on": MONDAY, "due_on": date(2026, 4, 1)}
        number = f"R{next(_numbers):05d}"
        return self._added(
            Invoice(
                number=number,
                customer_id=customer.id,
                amount_cents=amount_cents,
                **(values | fields),
            )
        )

    def review(self, customer: Customer, score: int, reviewed_on: date = MONDAY) -> CreditReview:
        return self._added(
            CreditReview(customer_id=customer.id, score=score, reviewed_on=reviewed_on)
        )

    def _added[R](self, record: R) -> R:
        self.session.add(record)
        self.session.flush()
        return record
