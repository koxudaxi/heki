"""What our contracts with the carriers change."""

from __future__ import annotations

from collections.abc import Mapping


def agreed(percents: dict[str, int], less: Mapping[str, int]) -> dict[str, int]:
    """The surcharges after what a contract takes off them, never below zero."""
    for code, points in less.items():
        if code in percents:
            percents[code] = max(0, percents[code] - points)
    return percents
