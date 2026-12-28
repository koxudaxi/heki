"""Tests of the requests about labels."""

from __future__ import annotations

import asyncio

from depot.api.app import make_router
from depot.core.context import AppContext


def test_the_number_of_a_label_is_shown(context: AppContext) -> None:
    answer = asyncio.run(make_router().handle(context, "GET", "/parcels/7/label"))
    assert answer == {"parcel": 7, "number": "L-1"}
