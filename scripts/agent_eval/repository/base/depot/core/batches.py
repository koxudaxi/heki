"""Splitting long lists for the database, which limits the values of one statement."""

from __future__ import annotations

from collections.abc import Iterator, Sequence

STATEMENT_LIMIT = 500


def batches[T](items: Sequence[T], size: int = STATEMENT_LIMIT) -> Iterator[Sequence[T]]:
    """The items in order, at most `size` at a time."""
    if size < 1:
        raise ValueError("a batch holds at least one item")
    for start in range(0, len(items), size):
        yield items[start : start + size]
