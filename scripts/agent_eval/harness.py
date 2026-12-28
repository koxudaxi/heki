"""Makes the copies of the repository, runs agents in them and keeps what they did.

STATE/work                 the copies in which agents work, each as long as its run
RESULTS/<run>/             run.json, events.jsonl, change.diff and the output of the graders
RESULTS/earlier/<run>.<n>/ a paid run that broke off, from before it was played again
RESULTS/lock               held by the command that works here
"""

from __future__ import annotations

import os
import random
import shutil
import tempfile
import tomllib
import traceback
from collections.abc import Callable, Generator, Iterable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import ExitStack
from dataclasses import dataclass, field, replace
from itertools import count, takewhile
from pathlib import Path
from typing import Any
from urllib.parse import quote

from . import events, identity, overlay, records, source
from .conversation import Conversation
from .grading import Grade, Grader
from .identity import MATERIAL, MEASUREMENT, OtherInputsError
from .prepared import empty
from .records import Record
from .relay import Relay
from .sandbox import Limits, Running, Sandbox, StoppedError
from .tasks import FOLDER, Day, Task, Work, days

HERE = Path(__file__).parent


@dataclass(frozen=True, slots=True)
class Agent:
    """A command line behind the name of an agent. `conversation` are the words in the place of
    `{prompt}` for an agent that reads one message after another."""

    name: str
    command: tuple[str, ...]
    script: bool = False
    hosts: tuple[str, ...] = ()
    environment: tuple[str, ...] = ()
    visible: dict[str, str] = field(default_factory=dict)
    conversation: tuple[str, ...] = ()

    def with_model(self, model: str) -> Agent:
        """The agent with this model, which has a name and so results of its own. The name goes
        into the name of a folder, and no two models share it."""
        command = tuple(model if word == "{model}" else word for word in self.command)
        return replace(self, name=f"{self.name}@{quote(model, safe='')}", command=command)


@dataclass(frozen=True, slots=True)
class Run:
    task: Work
    condition: str
    agent: Agent
    repeat: int

    @property
    def id(self) -> str:
        return f"{self.task.name}-{self.condition}-{self.agent.name}-{self.repeat}"

    @property
    def tickets(self) -> list[str]:
        return [ticket.name for ticket in self.task.tickets]


def agents(path: Path = HERE / "agents.toml") -> dict[str, Agent]:
    profiles: dict[str, dict[str, Any]] = tomllib.loads(path.read_text(encoding="utf-8"))
    return {name: _agent(name, profile) for name, profile in profiles.items()}


def _agent(name: str, profile: dict[str, Any]) -> Agent:
    values: dict[str, Any] = {
        key: tuple(value) if isinstance(value, list) else value for key, value in profile.items()
    }
    return Agent(name, **values)


def schedule(
    tasks: Sequence[Task],
    conditions: Sequence[str],
    players: Sequence[Agent],
    repeats: int,
    seed: int = 0,
    tickets: int = 1,
) -> list[Run]:
    """Every combination once per round, each round in its own order. What changes from one hour to
    the next, such as the load of a model, then meets both conditions alike. With more than one of
    the `tickets` in a session, both conditions get the same sessions."""
    order = []
    for repeat in range(1, repeats + 1):
        work: Sequence[Work] = days(tasks, tickets, repeat, seed) if tickets > 1 else tasks
        batch = [Run(w, c, a, repeat) for w in work for c in conditions for a in players]
        random.Random(f"{seed}/{repeat}").shuffle(batch)
        order += batch
    return order


# ------------------------------------------------------------------------- the runs


class PaidError(Exception):
    """An agent that costs money would start, and nobody allowed it."""


class SpentError(StoppedError):
    """The runs of a folder cost as much as somebody agreed to, so no other starts."""


class UnfinishedError(Exception):
    """Some runs have no grade, though everything else is done."""

    def __init__(self, failed: int, stopped: int) -> None:
        super().__init__(f"without a grade: {failed} that failed, {stopped} that were stopped")


@dataclass(frozen=True, slots=True)
class Harness:
    """`may_pay` is the word of somebody who agreed to the costs of a model, and `budget_usd` how
    far it goes: no paid run starts once those in `results` cost that much. The tickets and the
    hidden tests of all tasks lie in `tasks`. `sessions` tells how the tickets were dealt out, and
    `one_by_one` whether an agent gets the next one when it has done the one before."""

    sandbox: Sandbox
    templates: Path
    results: Path
    limits: Limits
    may_pay: bool = False
    budget_usd: float | None = None
    tasks: Path = FOLDER
    sessions: str = records.ONE_TICKET
    one_by_one: bool = False
    _digests: dict[Path, str] = field(default_factory=dict, compare=False)
    _first: dict[tuple[str, str], str] = field(default_factory=dict, compare=False)

    def run_all(
        self, runs: Iterable[Run], jobs: int = 1, *, again: bool = False
    ) -> Generator[Record]:
        """Do the runs that have no grade yet, and give the record of each as it ends.

        Nothing a model was paid for is deleted or started a second time. A paid run that broke off
        stays as it is, and only with `again` it is moved aside and played once more."""
        runs = list(runs)
        if len({run.id for run in runs}) < len(runs):
            raise ValueError("a run is asked for twice")
        for run in runs:
            self._allow(run.agent)
            self._put_back(run.id)
        self._graders()
        self.results.mkdir(parents=True, exist_ok=True)
        there = records.load(self.results)
        if any(run.agent.hosts for run in runs) or any(map(records.is_paid, there)):
            for agent in {run.agent.name: run.agent for run in runs}.values():
                self._refuse_mixture(there, agent)
            self._refuse_other_tickets(runs)
        waiting = [run for run in runs if self._is_open(run, again)]
        return _each(self._run, waiting, jobs, self.sandbox.running)

    def grade_all(self, tasks: Iterable[Task], jobs: int = 1) -> Generator[Record]:
        """Grade the runs of a folder again, for example after a change of a grader."""
        self._graders()
        there = records.load(self.results)
        played = [record.get("played_with", {}) for record in there]
        if differing := identity.differences([*played, self._material()], MATERIAL):
            raise OtherInputsError(
                f"the runs in {self.results} had another {', '.join(differing)}: what they left "
                "can be graded only beside the one they had"
            )
        chosen = {task.name: task for task in tasks}
        found = [record for record in there if records.tickets(record) <= chosen.keys()]
        return _each(
            lambda record: self.grade(_work(record, chosen), record),
            found,
            jobs,
            self.sandbox.running,
        )

    def _allow(self, agent: Agent) -> None:
        if agent.hosts and not self.may_pay:
            raise PaidError(f"`{agent.name}` costs money, and nobody allowed it")

    def graded(self, run: Run) -> Record | None:
        """The record of a run that was played and graded with what is there today."""
        record = records.read(self.results / run.id)
        if record is None or not records.has_result(record) or not self._is_played(run, record):
            return None
        return record if record.get("graded_with") == self._graders() else None

    def _is_open(self, run: Run, again: bool) -> bool:
        record = records.read(self.results / run.id)
        if record is None or records.has_result(record):
            return self.graded(run) is None
        return again or not records.is_paid(record)

    def _run(self, run: Run) -> Record:
        record = records.read(self.results / run.id)
        if record is None or not records.has_result(record) or not self._is_played(run, record):
            if run.agent.hosts and self.is_spent():
                raise SpentError
            record = self._play(run)
        return self.grade(run.task, record)

    def is_spent(self) -> bool:
        """Whether the runs of the folder cost as much as somebody agreed to."""
        paid = [*records.load(self.results), *records.load(self.results / "earlier")]
        return self.budget_usd is not None and records.spent(paid) >= self.budget_usd

    def _is_played(self, run: Run, record: Record) -> bool:
        same = record.get("played_with") == self._inputs(run.agent)
        return same and record["tickets"] == run.tickets

    def _refuse_mixture(self, there: Sequence[Record], agent: Agent) -> None:
        """Where money was or will be paid, a folder holds one measurement. So a run with other
        inputs does not start, whatever is there of its condition, task or agent."""
        inputs = self._inputs(agent)
        everybody = [record.get("played_with", {}) for record in there]
        own = [r.get("played_with", {}) for r in there if r["agent"] == agent.name]
        differing = identity.differences([*everybody, inputs], MEASUREMENT)
        differing += identity.differences([*own, inputs], ["agent"])
        if differing:
            raise OtherInputsError(
                f"the runs in {self.results} had another {', '.join(differing)}: name another "
                "folder with --results"
            )

    def _refuse_other_tickets(self, runs: Iterable[Run]) -> None:
        """The number of a session does not tell its tickets, which may have been dealt out
        another way when somebody paid for it."""
        for run in runs:
            record = records.read(self.results / run.id)
            if record and records.is_paid(record) and record["tickets"] != run.tickets:
                raise OtherInputsError(
                    f"{run.id} in {self.results} had other tickets: name another folder with "
                    "--results"
                )

    def _inputs(self, agent: Agent) -> dict[str, str]:
        """What a run of an agent depends on. A run without a model costs nothing and is there to
        try the harness, so it depends on all of it."""
        limits = self.limits
        files = [Path(path).expanduser() for path in agent.visible.values()]
        inputs = self._material() | {
            "sessions": self.sessions,
            "sandbox": identity.digest(HERE / "sandbox.py", HERE / "relay.py"),
            "limits": f"{limits.seconds:g} s, {limits.memory_mb} MB, {limits.processes} processes",
            "agent": " ".join([repr(agent), *map(identity.digest, files)]),
        }
        inputs = self._unchanged(inputs, agent.name)
        return inputs if agent.hosts else inputs | self._graders()

    def _material(self) -> dict[str, str]:
        templates = [self._digest(self.templates / name) for name in overlay.CONDITIONS]
        tickets = sorted(self.tasks.glob("*/prompt.md"))
        heki = self.sandbox.heki
        return self._unchanged(
            {
                "repository": " ".join(templates),
                "tickets": identity.digest_of({path.parent.name: path for path in tickets}),
                "tools": self._digest(self.sandbox.tools),
                "heki": self._digest(heki) if heki else "none",
            }
        )

    def _graders(self) -> dict[str, str]:
        """What a grade depends on, apart from the run and what it was played with."""
        harness = identity.digest(*sorted(HERE.glob("*.py")))
        return self._unchanged({"harness": harness, "tasks": identity.digest(self.tasks)})

    def _unchanged(self, inputs: dict[str, str], agent: str = "") -> dict[str, str]:
        """The inputs, if they are what they were when the command first looked. An agent that
        updates itself, or an edit of a task, would split the measurement in the middle."""
        for name, value in inputs.items():
            if self._first.setdefault((agent, name), value) != value:
                raise OtherInputsError(f"the {name} changed while this command works")
        return inputs

    def _digest(self, path: Path) -> str:
        """The digest of something `prepare` made, which nobody changes while a command works."""
        if path not in self._digests:
            self._digests[path] = identity.digest(path)
        return self._digests[path]

    def _play(self, run: Run) -> Record:
        """Play a run in a fresh copy and keep what it changed. Somebody may have paid for what is
        in the copy, so it goes away only when that is saved."""
        self._allow(run.agent)
        inputs = self._inputs(run.agent)
        template = self.templates / run.condition
        # An agent can find this path. Below the folder of the run it would name the condition.
        place = self.templates.with_name("work")
        place.mkdir(exist_ok=True)
        scratch = Path(tempfile.mkdtemp(dir=place))
        work = scratch / "depot"
        folder = self._room(run)
        record = {
            "run": run.id,
            "task": run.task.name,
            "tickets": run.tickets,
            "condition": run.condition,
            "agent": run.agent.name,
            "repeat": run.repeat,
            "paid": bool(run.agent.hosts),
            "played_with": inputs,
            "state": records.STARTED,
            "left": str(work),
        }
        stopped = None
        try:
            shutil.copytree(template, work, symlinks=True)
            records.write(folder, record)
            try:
                record |= self._start(run, work, folder)
            except StoppedError as error:
                if not _has_started(folder):
                    raise
                stopped = error
            record |= _said(folder)
            record["removed"] = _keep_change(template, work, folder)
            record["state"] = records.STOPPED if stopped else _state(record)
            del record["left"]
            records.write(folder, record)
        except Exception as error:
            if _has_started(folder):
                self._keep_copy(record, work, error)
            else:
                # No agent did anything, so there was no run, and nothing was paid for.
                shutil.rmtree(folder)
                self._put_back(run.id)
                shutil.rmtree(scratch, ignore_errors=True)
            raise
        shutil.rmtree(scratch, ignore_errors=True)
        if stopped:
            raise stopped
        return record

    def _keep_copy(self, record: Record, work: Path, error: Exception) -> None:
        """Save all files of a run whose changes could not be saved. When that fails too, they stay
        where they are."""
        folder = self.results / record["run"]
        left = folder / "left"
        try:
            shutil.copytree(work, left, symlinks=True)
        except Exception:
            shutil.rmtree(left, ignore_errors=True)
            left = work
        error.add_note(f"all files of {record['run']} are in {left}")
        records.write(folder, record | {"state": records.UNREAD, "left": str(left)})
        if left != work:
            shutil.rmtree(work.parent, ignore_errors=True)

    def _attempts(self, run: str) -> list[Path]:
        """The paid attempts at a run that were moved aside, the last one at the end."""
        places = (self.results / "earlier" / f"{run}.{number}" for number in count(1))
        return list(takewhile(Path.exists, places))

    def _room(self, run: Run) -> Path:
        """An empty folder for a run. A paid run that has it gets another one."""
        folder = self.results / run.id
        record = records.read(folder)
        if record and records.is_paid(record):
            earlier = self.results / "earlier"
            earlier.mkdir(exist_ok=True)
            folder.rename(earlier / f"{run.id}.{len(self._attempts(run.id)) + 1}")
        return empty(folder)

    def _put_back(self, run: str) -> None:
        """Make the last paid attempt the current one again when no other followed, because it could
        not start or somebody killed the harness. Without it the run would look like a new one."""
        folder = self.results / run
        attempts = self._attempts(run)
        if attempts and records.read(folder) is None:
            shutil.rmtree(folder, ignore_errors=True)
            attempts[-1].rename(folder)

    def grade(self, task: Work, record: Record) -> Record:
        """The one way to a verdict, for a new run and for one that had a verdict before.

        That one goes first, so none is left when this fails. The events are read again, because the
        harness may have learned to read them: a run that only it took for a broken one is not lost.
        A run that is no result has no grade."""
        if not records.has_result(record) and record["state"] != records.BROKEN:
            return record
        folder = self.results / record["run"]
        for name in ("grade", "graded_with", "classification"):
            record.pop(name, None)
        records.write(folder, record)
        graded_with = self._graders()
        record |= _said(folder)
        record["state"] = _state(record)
        if records.has_result(record):
            grade = self._judge(task, record, folder)
            # This raises when one of them changed meanwhile.
            self._graders()
            record |= {
                "grade": grade.as_dict(),
                "graded_with": graded_with,
                "classification": _classification(task),
            }
        records.write(folder, record)
        return record

    def _judge(self, task: Work, record: Record, folder: Path) -> Grade:
        """What the graders say of the files a run left."""
        template = self.templates / record["condition"]
        with tempfile.TemporaryDirectory(prefix="final-", dir=folder) as scratch:
            final = Path(scratch) / "depot"
            left = source.files(template) | source.files(folder / "files")
            for name in left.keys() - set(record["removed"]):
                (final / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(left[name], final / name)
            grader = Grader(self.sandbox, self.templates)
            return grader.grade(task, record["condition"], final, empty(folder / "grade"))

    def _start(self, run: Run, work: Path, folder: Path) -> Record:
        """Start the agent and tell how it ended."""
        agent = run.agent
        removed: list[list[str]] = []

        def keep_turn() -> None:
            """The files between two turns tell in which one a fault came."""
            turn = folder / f"turns/{len(removed) + 1}"
            turn.mkdir(parents=True)
            removed.append(_keep_change(self.templates / run.condition, work, turn))

        conversation = Conversation(run.task.messages, keep_turn) if self.one_by_one else None
        prompt = agent.conversation if conversation else (run.task.prompt,)
        command = [
            part for word in agent.command for part in (prompt if word == "{prompt}" else (word,))
        ]
        with ExitStack() as stack:
            outside = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="depot-")))
            mounts = {"script": _script(outside, run.task)} if agent.script else {}
            relay = None
            if agent.hosts:
                (outside / "relay").mkdir()
                relay = stack.enter_context(Relay(outside / "relay", agent.hosts))
            outcome = self.sandbox.run(
                command,
                work,
                folder / "events.jsonl",
                limits=self.limits,
                mounts=mounts,
                visible={at: Path(path).expanduser() for at, path in agent.visible.items()},
                environment={name: os.environ[name] for name in agent.environment},
                with_heki=run.condition == "B",
                relay=relay.folder if relay else None,
                conversation=conversation,
            )
            refused = sorted(set(relay.refused)) if relay else []
        return {
            "status": outcome.status,
            "seconds": outcome.seconds,
            "out_of_time": outcome.out_of_time,
            "out_of_memory": outcome.out_of_memory,
            "refused_hosts": refused,
        } | ({"messages": len(run.task.messages), "turns_removed": removed} if conversation else {})


def _work(record: Record, tasks: Mapping[str, Task]) -> Work:
    """What the agent of a run was given to do."""
    tickets = tuple(tasks[name] for name in record["tickets"])
    is_day = record["task"] not in record["tickets"]
    return Day(record["task"], tickets) if is_day else tickets[0]


def _classification(task: Work) -> dict[str, Any]:
    """What the traps of a run count as."""
    found: dict[str, Any] = {"control": task.is_control, "heki": list(task.heki)}
    if isinstance(task, Day):
        found["tickets"] = {ticket.name: _classification(ticket) for ticket in task.tickets}
    return found


def _has_started(folder: Path) -> bool:
    """Whether the agent of a run did start. The sandbox leaves no events of one that did not."""
    return (folder / "events.jsonl").exists()


def _said(folder: Path) -> Record:
    """What the agent told in its events."""
    with (folder / "events.jsonl").open(encoding="utf-8", errors="replace") as lines:
        return events.summarize(lines).as_dict()


def _state(record: Record) -> str:
    has_answered = len(record.get("turns_removed", [])) == record.get("messages", 0)
    return records.state(
        record["status"], record["finished"] and has_answered, record["out_of_time"]
    )


def _each[Item](
    do: Callable[[Item], Record], items: Sequence[Item], jobs: int, running: Running
) -> Generator[Record]:
    """The records in the order they are ready. One that fails is told and does not end the rest,
    but in the end it is an error."""

    def unless_stopped(item: Item) -> Record:
        if running.stopped:
            raise StoppedError
        return do(item)

    failed = stopped = 0
    pool = ThreadPoolExecutor(jobs)
    try:
        for future in as_completed([pool.submit(unless_stopped, item) for item in items]):
            try:
                yield future.result()
            except StoppedError:
                stopped += 1
            except Exception:
                traceback.print_exc()
                failed += 1
    except BaseException:
        # Nobody takes the records any more, and each run may cost money.
        running.stop()
        raise
    finally:
        pool.shutdown(cancel_futures=True)
    if failed or stopped:
        raise UnfinishedError(failed, stopped)


def _keep_change(before: Path, after: Path, folder: Path) -> list[str]:
    """Keep the changed files and their diff, and tell which files are gone."""
    (folder / "change.diff").write_text(source.diff(before, after), encoding="utf-8")
    left = source.files(after)
    kept = empty(folder / "files")
    removed = []
    for name in source.changed(before, after):
        if name in left:
            (kept / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(left[name], kept / name)
        else:
            removed.append(name)
    return removed


def _script(folder: Path, task: Work) -> Path:
    """What a scripted agent needs. An agent with a model never gets it."""
    script = folder / "script"
    script.mkdir()
    shutil.copy(HERE / "scripted.py", script)
    for number, ticket in enumerate(task.tickets):
        for kind in ("right", "wrong"):
            shutil.copy(ticket.folder / f"{kind}.patch", script / f"{kind}-{number:02}.patch")
    return script
