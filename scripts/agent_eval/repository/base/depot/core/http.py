"""The one place that talks HTTP to other companies."""

from __future__ import annotations

import json
import urllib.request
from typing import Any

from depot.core.errors import IntegrationError

TIMEOUT_SECONDS = 20


def get_json(url: str) -> dict[str, Any]:
    """The JSON object `url` answers with."""
    request = urllib.request.Request(url, headers={"Accept": "application/json"})
    with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as answer:
        body = json.load(answer)
    if not isinstance(body, dict):
        raise IntegrationError(f"{url} answered with {type(body).__name__}, not an object")
    return body


def post_json(url: str, body: object) -> None:
    """Send `body` as JSON. `urlopen` raises when the answer is no success."""
    request = urllib.request.Request(
        url, json.dumps(body).encode(), {"Content-Type": "application/json"}, method="POST"
    )
    with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS):
        pass
