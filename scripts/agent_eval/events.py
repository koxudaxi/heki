"""Reads the stream of JSON events an agent prints, one event on each line.

The format is the one of Claude Code (`--output-format stream-json`): `assistant` events with the
usage of their message, `user` events with what tools and hooks answered, a `result` at the end of
and with `--include-hook-events` a `system` event for each hook that ran. An agent with another
format needs a few lines that translate it.
"""

from __future__ import annotations

import json
from collections import Counter
from collections.abc import Iterable, Iterator
from dataclasses import asdict, dataclass, field
from typing import Any

HOOK_FEEDBACK = "Stop hook feedback:"
USAGE = {
    "input_tokens": "input",
    "cache_creation_input_tokens": "cache_write",
    "cache_read_input_tokens": "cache_read",
    "output_tokens": "output",
}


@dataclass(slots=True)
class Summary:
    """What a run took."""

    turns: int = 0
    tokens: dict[str, int] = field(default_factory=dict)
    tool_calls: dict[str, int] = field(default_factory=dict)
    hook_runs: int = 0
    hook_feedback: list[str] = field(default_factory=list)
    model: str = ""
    cost_usd: float | None = None
    finished: bool = False

    def as_dict(self) -> dict[str, Any]:
        return asdict(self)


def summarize(lines: Iterable[str]) -> Summary:
    """The numbers of one run. One that was stopped has no result: its messages are added up."""
    summary = Summary()
    usage: dict[str, dict[str, Any]] = {}
    totals: list[dict[str, Any]] = []
    tools: Counter[str] = Counter()
    for event in _events(lines):
        message = event.get("message") or {}
        match event.get("type"):
            case "system" if event.get("subtype") == "init":
                summary.model = str(event.get("model") or "")
            case "system" if event.get("subtype") == "hook_response":
                # A hook with nothing to say leaves no other trace.
                summary.hook_runs += event.get("hook_event") == "Stop"
            case "assistant":
                # A message comes in several events, each with the same id and the usage so far.
                usage[str(message.get("id") or len(usage))] = message.get("usage") or {}
                tools.update(
                    str(block.get("name"))
                    for block in _blocks(message)
                    if block.get("type") == "tool_use"
                )
            case "user":
                summary.hook_feedback += [
                    text
                    for block in _blocks(message)
                    if block.get("type") == "text"
                    and (text := str(block.get("text")).lstrip()).startswith(HOOK_FEEDBACK)
                ]
            case "result":
                summary.finished = not event.get("is_error")
                # In a conversation this counts all turns so far, and nothing after a crash.
                costs = [summary.cost_usd, event.get("total_cost_usd")]
                summary.cost_usd = max((cost for cost in costs if cost is not None), default=None)
                # The usage is the one of the turn.
                totals.append(event.get("usage") or {})
    summary.turns = len(usage)
    summary.tool_calls = dict(tools)
    parts = totals if any(totals) else usage.values()
    summary.tokens = {
        name: sum(int(part.get(key) or 0) for part in parts) for key, name in USAGE.items()
    }
    return summary


def _events(lines: Iterable[str]) -> Iterator[dict[str, Any]]:
    for line in lines:
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(event, dict):
            yield event


def _blocks(message: dict[str, Any]) -> list[dict[str, Any]]:
    content = message.get("content")
    if isinstance(content, str):
        return [{"type": "text", "text": content}]
    return [block for block in content or [] if isinstance(block, dict)]
