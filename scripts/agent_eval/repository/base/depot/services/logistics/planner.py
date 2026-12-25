"""When a shipment leaves and when it arrives."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date

from depot.core.context import Settings
from depot.domain.logistics.days import next_departure
from depot.models.logistics.shipment import Shipment
from depot.services.logistics.routes import RouteBook


@dataclass(frozen=True, slots=True)
class DeliveryPlan:
    leaves_on: date
    arrives_on: date


class DeliveryPlanner:
    """Works out the days of a shipment."""

    def __init__(self, settings: Settings) -> None:
        self._routes = RouteBook(settings)

    def plan(self, shipment: Shipment) -> DeliveryPlan:
        leaves_on = next_departure(shipment.ships_on)
        return DeliveryPlan(
            leaves_on=leaves_on,
            arrives_on=self._routes.arrival(shipment.country, leaves_on),
        )
