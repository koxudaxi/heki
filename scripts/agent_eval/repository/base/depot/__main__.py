"""Answers one request on the command line: `python -m depot GET /shipments/17/charge`.

`DEPOT_DATABASE` names the database. Without it the request meets an empty one in memory.
"""

from __future__ import annotations

import asyncio
import json
import os
import sys
from collections.abc import Sequence

from depot.api.app import make_router
from depot.core.context import AppContext
from depot.core.db import make_engine, make_session_factory
from depot.core.errors import DepotError
from depot.models.registry import full_metadata


def main(arguments: Sequence[str]) -> int:
    if len(arguments) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    method, path = arguments
    engine = make_engine(os.environ.get("DEPOT_DATABASE", "sqlite://"))
    full_metadata().create_all(engine)
    context = AppContext(make_session_factory(engine))
    try:
        answer = asyncio.run(make_router().handle(context, method, path))
    except DepotError as error:
        print(error, file=sys.stderr)
        return 1
    print(json.dumps(answer, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
