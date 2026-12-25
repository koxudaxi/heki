"""Waking the person on duty."""

from __future__ import annotations

from depot.core.events import publish


def raise_alarm(place: str, text: str) -> None:
    publish("duty.alarm", {"place": place, "text": text})
