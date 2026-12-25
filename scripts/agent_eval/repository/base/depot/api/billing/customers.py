"""Requests about the credit of customers."""

from __future__ import annotations

from depot.core.context import AppContext
from depot.core.offload import offload
from depot.core.routing import Payload, Router
from depot.repositories.sales.customers import CustomerRepository
from depot.services.billing.credit import CreditBook

router = Router()


@router.get("/customers/{customer_id}/credit")
async def show_credit(context: AppContext, customer_id: int) -> Payload:
    return await offload(_credit, context, customer_id)


def _credit(context: AppContext, customer_id: int) -> Payload:
    with context.unit_of_work() as session:
        customer = CustomerRepository(session).get(customer_id)
        card = CreditBook(session).card(customer)
        reviewed_on = card.reviewed_on.isoformat() if card.reviewed_on else None
        return {"customer": customer.name, "standing": card.standing, "reviewed_on": reviewed_on}
