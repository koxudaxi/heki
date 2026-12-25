"""What is promised to orders and has not left the building yet."""

from __future__ import annotations

from collections import defaultdict

from depot.core.errors import RuleError


class ReservationDesk:
    """The units reserved for each order."""

    def __init__(self) -> None:
        self._by_order: defaultdict[int, dict[str, int]] = defaultdict(dict)

    def reserve(self, serial: int, sku: str, units: int) -> None:
        if units < 1:
            raise RuleError("a reservation needs at least one unit")
        reserved = self._by_order[serial]
        reserved[sku] = reserved.get(sku, 0) + units

    def release(self, serial: int) -> dict[str, int]:
        """Give back what is reserved for an order. An order without a reservation is fine."""
        return self._by_order.pop(serial, {})

    def units_for(self, serial: int) -> int:
        return sum(self._by_order[serial].values()) if serial in self._by_order else 0

    def units_of(self, sku: str) -> int:
        return sum(reserved.get(sku, 0) for reserved in self._by_order.values())
