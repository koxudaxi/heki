"""The event system and the printers, as the tests see them."""

from __future__ import annotations

import io
import json
import urllib.request
from typing import Any


class EventSystem(urllib.request.OpenerDirector):
    """Keeps what the listeners got. `requests` counts the requests that brought it."""

    def __init__(self) -> None:
        super().__init__()
        self.messages: list[tuple[str, dict[str, Any]]] = []
        self.requests = 0

    def open(self, fullurl: Any, data: Any = None, timeout: Any = None) -> Any:
        if isinstance(fullurl, str) or fullurl.data is None:
            return io.BytesIO(b'{"number": "L-1"}')
        body = json.loads(fullurl.data)
        self.requests += 1
        self.messages += [(m["topic"], m["message"]) for m in body.get("messages", [body])]
        return io.BytesIO(b"{}")
