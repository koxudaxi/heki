"""What is kept of a run, in `RESULTS/<run>/run.json`.

The harness writes it before the agent starts, so that a paid run is known even when the harness is
killed, and again when the agent has ended. `state` tells how far it came:

started      nobody saw its end
stopped      an interrupt ended it
broken       the agent did not come to an end of its own
unread       its changes could not be saved
finished, out of time    results: the final files are what the agent made of its task

As long as the changes of a run are not saved, `left` names the only copy of its files.

Only a result is graded. Everything else is neither a success nor a finding, and neither is an
answer heki did not give: `trouble` says so, and a command that meets it fails.
"""

from __future__ import annotations

import json
import os
from collections.abc import Iterable, Mapping
from pathlib import Path
from typing import Any

STARTED, STOPPED, BROKEN, UNREAD = "started", "stopped", "broken", "unread"
FINISHED, OUT_OF_TIME = "finished", "out of time"
# What a record says of its session when every ticket had one of its own.
ONE_TICKET = "one ticket"

Record = dict[str, Any]


def has_result(record: Mapping[str, Any]) -> bool:
    return record["state"] in (FINISHED, OUT_OF_TIME)


def state(status: int, finished: bool, out_of_time: bool) -> str:
    """How an agent came to its end. It has to say that it is done, and to end well."""
    if out_of_time:
        return OUT_OF_TIME
    return FINISHED if finished and status == 0 else BROKEN


def trouble(record: Mapping[str, Any]) -> str:
    """Why a run does not tell all it should. The text is empty when it does."""
    if not has_result(record):
        left = record.get("left")
        return {
            STARTED: "nobody saw its end" + (f", its files may be in {left}" if left else ""),
            STOPPED: "it was stopped",
            BROKEN: f"the agent broke off with {record.get('status')}",
            UNREAD: f"its changes could not be saved, they are in {left}",
        }[record["state"]]
    if "grade" not in record:
        return "it has no grade"
    if record["grade"]["heki"] is None:
        return f"heki gave no answer: {record['grade']['heki_error']}"
    return ""


def tickets(record: Mapping[str, Any]) -> set[str]:
    """The tasks whose tickets the agent of a run got."""
    return set(record["tickets"])


def is_paid(record: Mapping[str, Any]) -> bool:
    """Whether a model was paid for this. It is a fact of the run, whatever its agent is today. A
    record that does not tell counts as paid."""
    return bool(record.get("paid", True))


def spent(records: Iterable[Mapping[str, Any]]) -> float:
    """What the paid runs cost in USD, as their agents told it. One that told nothing, because it
    still runs or was stopped, counts as much as the dearest of the others."""
    costs = [record.get("cost_usd") for record in records if is_paid(record)]
    known = [cost for cost in costs if cost is not None]
    return sum(known) + (len(costs) - len(known)) * max(known, default=0.0)


def write(folder: Path, record: Mapping[str, Any]) -> None:
    """Replace the record at once. Whoever kills the harness leaves the old one or the new one."""
    new = folder / "run.json.new"
    new.write_text(f"{json.dumps(record, indent=2, ensure_ascii=False)}\n", encoding="utf-8")
    os.replace(new, folder / "run.json")


def read(folder: Path) -> Record | None:
    path = folder / "run.json"
    if not path.exists():
        return None
    record: Record = json.loads(path.read_text(encoding="utf-8"))
    # Without these it is from before a session could have several tickets.
    record.setdefault("tickets", [record["task"]])
    record.get("played_with", {}).setdefault("sessions", ONE_TICKET)
    return record


def load(results: Path) -> list[Record]:
    """The records of a folder of results, by the name of the run."""
    folders = sorted(path.parent for path in results.glob("*/run.json"))
    return [record for folder in folders if (record := read(folder)) is not None]
