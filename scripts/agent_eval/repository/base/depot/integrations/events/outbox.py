"""Sending many messages in one request."""

from __future__ import annotations

from collections.abc import Mapping
from types import TracebackType

from depot.core.events import EVENTS
from depot.core.http import post_json


class Outbox:
    """Collects messages and sends them together at the end of its `with` block. When the block
    ends with an error, nothing is sent."""

    def __init__(self) -> None:
        self._messages: list[dict[str, object]] = []

    def __enter__(self) -> Outbox:
        return self

    def add(self, topic: str, message: Mapping[str, object]) -> None:
        self._messages.append({"topic": topic, "message": message})

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        if kind is None and self._messages:
            post_json(f"{EVENTS}/v1/batches", {"messages": self._messages})
