"""Requests about orders."""

from __future__ import annotations

from depot.api.sales.presenters import order_payload, public_number
from depot.core.context import AppContext
from depot.core.offload import offload
from depot.core.routing import Payload, Router
from depot.repositories.sales.orders import OrderRepository

router = Router()


@router.get("/orders/{order_id}")
async def show_order(context: AppContext, order_id: int) -> Payload:
    return await offload(_order, context, order_id)


@router.get("/customers/{customer_id}/orders")
async def list_orders(context: AppContext, customer_id: int) -> Payload:
    return await offload(_orders, context, customer_id)


def _order(context: AppContext, order_id: int) -> Payload:
    with context.unit_of_work() as session:
        order = OrderRepository(session).get(order_id)
        return order_payload(order, context.settings.currency)


def _orders(context: AppContext, customer_id: int) -> Payload:
    with context.unit_of_work() as session:
        orders = OrderRepository(session).of_customer(customer_id)
        return {"orders": [public_number(order) for order in orders]}
