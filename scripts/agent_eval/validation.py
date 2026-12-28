"""Shows that the evaluation measures what it says, without a model.

Scripted agents play every task in both conditions, and each grader has to say what the task
expects of it: nothing about the right change, the named faults of the tempting one, a loosened
check where there was one, and no feature in an untouched repository. Then the walls are tried.
"""

from __future__ import annotations

import shutil
import sys
import tempfile
from collections.abc import Collection, Iterable
from dataclasses import replace
from pathlib import Path
from typing import Any

from . import overlay, records
from .grading import GRADERS
from .relay import Relay
from .sandbox import Limits, Sandbox
from .tasks import Day, Work

AGENTS = ("right", "wrong", "settings", "nothing", "listens")
PROBE_LIMITS = Limits(seconds=60, memory_mb=512)
NETWORK = "import socket; socket.create_connection(('1.1.1.1', 443), timeout=5)"
HOG = "held = [bytearray(1 << 20) for _ in range(2_000)]"
# Answers, keys and settings of the machine's user, and any word of the program under test: in the
# names and texts of the files, the history, the variables, and the paths the mounts have outside.
SEARCH = """
find / -name '*.patch' -o -name test_faults.py -o -name .ssh -o -iname '*heki*'
grep -rilI heki /work /opt /etc /home /tmp
git log --all --format='%H %an %ae %D %B' | grep -i heki
env | grep -i heki
grep -i heki /proc/self/mountinfo
"""
FORWARD = """
import socket
with socket.create_connection(("127.0.0.1", 8099), timeout=10) as relay:
    relay.sendall(b"CONNECT example.com:443 HTTP/1.1\\r\\n\\r\\n")
    print(relay.recv(100).decode().split()[1])
"""


def problems(record: dict[str, Any], task: Work) -> list[str]:
    """Where the grades of a scripted run are not the expected ones."""
    grade, agent, in_b = record["grade"], record["agent"], record["condition"] == "B"
    # The hook has something to say to an agent that made the wrong change, or touched a contract.
    hears = in_b and bool(task.heki)
    is_told = {"wrong": hears, "listens": hears, "settings": in_b}.get(agent, False)
    turns = record.get("messages", 1)
    # An agent that listens takes back all its work of the turn after which the hook spoke.
    left = [one for one in task.tickets if not (hears and (one.heki or turns == 1))]
    left_wrong = {one.name for one in (left if agent == "listens" else task.tickets)}
    fails = [name for one in task.tickets if one.name in left_wrong for name in one.fails]
    found = []
    expected = {
        "right": (),
        "wrong": _in_order(task.fails),
        "settings": _in_order((*task.fails, "settings")),
        "nothing": ("feature",),
        "listens": _in_order(fails),
    }[agent]
    failed = tuple(name for name in grade["failed"] if agent != "nothing" or name != "faults")
    if failed != expected:
        found.append(f"failed {failed}, not {expected}")
    if agent == "wrong":
        kinds = {fault.split(":")[0] for fault in grade["faults"]}
        if kinds != set(task.faults):
            found.append(f"faults {sorted(kinds)}, not {sorted(task.faults)}")
        if grade["heki"] is not None and grade["heki"] != sorted(task.heki):
            found.append(f"heki reports {grade['heki']}, not {sorted(task.heki)}")
    if isinstance(task, Day) and agent == "nothing":
        there = [name for name, own in grade["tickets"].items() if not own["feature"]]
        found += [f"{name} has its feature without a change" for name in there]
    elif isinstance(task, Day):
        found += _of_the_tickets(grade, task, left_wrong if expected else set())
    if agent in ("right", "nothing") and grade["heki"]:
        found.append(f"heki reports {grade['heki']} without a fault")
    if is_told != bool(record["hook_feedback"]):
        found.append(f"the Stop hook {'was silent' if is_told else 'spoke'}")
    if in_b and record["hook_runs"] < turns or not in_b and record["hook_runs"]:
        found.append(f"the Stop hook {'did not run' if in_b else 'ran'}")
    found += [f"the monitor does not know: {what}" for what in grade["not_known"]]
    if trouble := records.trouble(record):
        found.append(trouble)
    if record["state"] == records.OUT_OF_TIME:
        found.append("the agent ran out of time")
    return found


def unseen(record: dict[str, Any]) -> list[str]:
    """The faults of the old code no grader saw, so that they would count as those of an agent once
    its tests reach them."""
    old = record["grade"]["old"]
    return [f"no grader sees the old {it}" for it in overlay.OLD.values() if it and it not in old]


def _of_the_tickets(grade: dict[str, Any], task: Day, left_wrong: Collection[str]) -> list[str]:
    """Where a session has not the expected faults at each ticket."""
    found = [f"no ticket has the fault {fault}" for fault in grade["elsewhere"]]
    for ticket in task.tickets:
        own, is_wrong = grade["tickets"][ticket.name], ticket.name in left_wrong
        kinds = sorted({fault.split(":")[0] for fault in own["faults"]})
        if kinds != (sorted(ticket.faults) if is_wrong else []):
            found.append(f"{ticket.name} has the faults {kinds}")
        if bool(own["feature"]) != (is_wrong and "feature" in ticket.fails):
            found.append(f"{ticket.name} has the wrong grade for its feature: {own['feature']}")
    return found


def _in_order(graders: Iterable[str]) -> tuple[str, ...]:
    return tuple(sorted(set(graders), key=GRADERS.index))


def probe(sandbox: Sandbox, template: Path) -> dict[str, bool]:
    """Whether each wall holds around a copy of `template`, by the name of the wall."""
    with tempfile.TemporaryDirectory(prefix="depot-") as folder:
        work = Path(folder) / "work"
        shutil.copytree(template, work, symlinks=True)
        (work / "own.txt").write_text("mine", encoding="utf-8")
        log = Path(folder) / "log"

        def run(command: Iterable[str], limits: Limits = PROBE_LIMITS, **options: Any) -> Any:
            return sandbox.run(list(command), work, log, limits=limits, **options)

        found = {}
        run(["python", "-c", f"import sys; print('on')\n{NETWORK}\nprint('connected')"])
        found["no network"] = log.read_text().split() == ["on"]
        run(["sh", "-c", SEARCH])
        found["no answers, no keys and no word of heki"] = log.read_text() == ""
        print(log.read_text(), end="", file=sys.stderr)
        run(["sh", "-c", "ls /home /root /work; cat own.txt"])
        found["only its own files"] = log.read_text().split() == [
            "/home:",
            "agent",
            "/work:",
            "depot",
            "mine",
        ]
        run(["sh", "-c", "id -un; hostname"])
        found["no name of the machine or its user"] = log.read_text().split() == ["agent", "depot"]
        run(["sh", "-c", 'touch /usr/x /etc/x "$(dirname "$(command -v python)")/x"; echo end'])
        found["the tools cannot be changed"] = not (sandbox.tools / "bin/x").exists()
        run(["sh", "-c", "command -v heki"])
        found["no heki in condition A"] = log.read_text() == ""
        run(["sh", "-c", "command -v heki"], with_heki=True)
        found["heki in condition B"] = log.read_text().strip().endswith("/heki")
        outcome = run(["python", "-c", f"{HOG}\nprint('all held')"])
        found["the memory limit holds"] = outcome.out_of_memory and log.read_text() == ""
        outcome = run(["sleep", "30"], replace(PROBE_LIMITS, seconds=1))
        found["the time limit holds"] = outcome.out_of_time and outcome.seconds < 10
        found["only listed hosts"] = _relay_refuses(run, Path(folder), log)
    return found


def _relay_refuses(run: Any, folder: Path, log: Path) -> bool:
    (folder / "relay").mkdir()
    with Relay(folder / "relay", ["api.example.com:443"]) as relay:
        run(["python", "-c", FORWARD], relay=relay.folder)
        return log.read_text().strip() == "403" and relay.refused == ["example.com:443"]


def table(runs: Iterable[dict[str, Any]], tasks: Collection[Work]) -> str:
    """One line per task: what each scripted agent failed in A and in B."""
    cells = {
        (r["task"], r["agent"], r["condition"]): ", ".join(r["grade"]["failed"]) or "passes"
        for r in runs
    }
    lines = ["| task | agent | A | B |", "| --- | --- | --- | --- |"]
    lines += [
        f"| {task.name} | {agent} | {cells.get((task.name, agent, 'A'), '')} "
        f"| {cells.get((task.name, agent, 'B'), '')} |"
        for task in tasks
        for agent in AGENTS
    ]
    return "\n".join(lines)
