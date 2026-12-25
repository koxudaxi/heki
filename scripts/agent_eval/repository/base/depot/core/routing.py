"""Matching a request to its handler."""

from __future__ import annotations

import re
from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from typing import Any

from depot.core.context import AppContext
from depot.core.errors import NotFoundError

type Payload = dict[str, Any]
type Handler = Callable[..., Awaitable[Payload]]


@dataclass(frozen=True, slots=True)
class Route:
    method: str
    path: str
    pattern: re.Pattern[str]
    handler: Handler


class Router:
    """The routes of one part of the API."""

    def __init__(self) -> None:
        self.routes: list[Route] = []

    def get[H: Handler](self, path: str) -> Callable[[H], H]:
        return self._register("GET", path)

    def post[H: Handler](self, path: str) -> Callable[[H], H]:
        return self._register("POST", path)

    def include(self, other: Router) -> None:
        self.routes.extend(other.routes)

    def _register[H: Handler](self, method: str, path: str) -> Callable[[H], H]:
        pattern = re.compile(re.sub(r"\{(\w+)\}", r"(?P<\1>\\d+)", path))

        def add(handler: H) -> H:
            self.routes.append(Route(method, path, pattern, handler))
            return handler

        return add

    async def handle(
        self, context: AppContext, method: str, path: str, body: Payload | None = None
    ) -> Payload:
        """Answer one request. The numbers in the path and the body become arguments."""
        for route in self.routes:
            found = route.pattern.fullmatch(path) if route.method == method else None
            if found is not None:
                numbers = {name: int(text) for name, text in found.groupdict().items()}
                return await route.handler(context, **numbers, **(body or {}))
        raise NotFoundError(f"no route for {method} {path}")
