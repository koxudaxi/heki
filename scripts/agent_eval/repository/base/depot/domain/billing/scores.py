"""Reading a credit score."""

from __future__ import annotations

GOOD_FROM = 70
WATCH_FROM = 40


def grade_of(score: int | None) -> str:
    """The word the desks use for a score."""
    if score is None:
        return "new"
    if score >= GOOD_FROM:
        return "good"
    return "watch" if score >= WATCH_FROM else "stop"
