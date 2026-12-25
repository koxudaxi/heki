"""The ways from the warehouse to the customers."""

from __future__ import annotations

from datetime import date, timedelta

from depot.core.context import Settings
from depot.domain.logistics.days import next_delivery_day
from depot.integrations.carriers.timetable import TransportTime, transport_time


class RouteBook:
    """Knows how long a parcel is on its way."""

    def __init__(self, settings: Settings) -> None:
        self._settings = settings

    def arrival(self, country: str, leaves_on: date) -> date:
        """The day a parcel that leaves on `leaves_on` is delivered."""
        time = self._time_to(country)
        return next_delivery_day(
            leaves_on + timedelta(days=time.days), saturdays=time.saturday_delivery
        )

    def _time_to(self, country: str) -> TransportTime:
        if country == self._settings.home_country:
            return TransportTime(country, 1, True)
        return transport_time(self._settings.carrier_url, country)
