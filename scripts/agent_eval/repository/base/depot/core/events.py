"""Telling the other systems of the group what happens here."""

from __future__ import annotations

from collections.abc import Mapping

from depot.core.http import post_json

EVENTS = "https://events.depot.example"


def publish(topic: str, message: Mapping[str, object]) -> None:
    """Send a message to everybody who listens to the topic."""
    post_json(f"{EVENTS}/v1/messages", {"topic": topic, "message": message})
