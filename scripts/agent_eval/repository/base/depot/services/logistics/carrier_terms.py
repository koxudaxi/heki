"""What a service of the carriers costs a customer on top."""

from __future__ import annotations

from collections.abc import Mapping

from depot.core.context import Settings
from depot.core.errors import NotFoundError
from depot.domain.logistics.terms import agreed
from depot.integrations.carriers.services import length_limits, service_names, surcharges


def surcharge_percent(
    settings: Settings, country: str, service: str, less: Mapping[str, int]
) -> int:
    """The surcharge of a service for a customer whose contract takes `less` off."""
    percents = agreed(surcharges(settings.carrier_url, country), less)
    if service not in percents:
        raise NotFoundError(f"there is no service {service} in {country}")
    return percents[service]


def services_for(settings: Settings, country: str, length_cm: int) -> list[str]:
    """The names of the services that take a parcel of this length."""
    names = service_names(settings.carrier_url, country)
    limits = length_limits(settings.carrier_url, country)
    return sorted(names[code] for code, limit in limits.items() if length_cm <= limit)
