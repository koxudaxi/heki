"""The label printers of the warehouse."""

from __future__ import annotations

from depot.core.errors import IntegrationError
from depot.core.http import get_json
from depot.integrations.warehouse.cartons import WAREHOUSE


def printed_number(parcel_id: int) -> str:
    """The number on the label that was printed for a parcel."""
    answer = get_json(f"{WAREHOUSE}/v1/labels/{parcel_id}")
    number = answer.get("number")
    if not isinstance(number, str):
        raise IntegrationError(f"no label for parcel {parcel_id}: {number!r}")
    return number
