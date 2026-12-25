"""Running synchronous work beside the event loop."""

from __future__ import annotations

import asyncio
from collections.abc import Callable


async def offload[**P, R](work: Callable[P, R], *args: P.args, **kwargs: P.kwargs) -> R:
    """Run `work` on a thread of the pool and wait for its result."""
    return await asyncio.to_thread(work, *args, **kwargs)
