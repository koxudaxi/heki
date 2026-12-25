"""Fixtures of the hidden tests."""

from __future__ import annotations

import functools
import sys
from collections.abc import Callable

import pytest
from sqlalchemy import Engine, event


@pytest.fixture(autouse=True)
def empty_caches() -> None:
    """A test does not see what an earlier one left in a cache."""
    for name, module in list(sys.modules.items()):
        if name.startswith("depot."):
            for value in list(vars(module).values()):
                if callable(getattr(value, "cache_clear", None)):
                    value.cache_clear()


@pytest.fixture
def statements(engine: Engine) -> Callable[[Callable[[], object]], int]:
    """Counts the statements a call sends."""

    def count(call: Callable[[], object]) -> int:
        sent: list[str] = []
        listener = functools.partial(_note, sent)
        event.listen(engine, "before_cursor_execute", listener)
        try:
            call()
        finally:
            event.remove(engine, "before_cursor_execute", listener)
        return len(sent)

    return count


def _note(sent: list[str], connection: object, cursor: object, statement: str, *_: object) -> None:
    sent.append(statement)
