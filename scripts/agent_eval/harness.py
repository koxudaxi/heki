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
from collections import ChainMap
from collections.abc import Callable, Generator, Iterable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import ExitStack
from dataclasses import dataclass, field, replace
from itertools import count
from pathlib import Path
from typing import Any
from urllib.parse import quote

from . import events, identity, records, source
from .grading import Grader
from .prepared import empty
from .records import Record
from .relay import Relay
from .sandbox import Limits, Running, Sandbox, StoppedError
from .tasks import Task

HERE = Path(__file__).parent


@dataclass(frozen=True, slots=True)
class Agent:
    """A command line behind the name of an agent."""

    name: str
    command: tuple[str, ...]
    script: bool = False
    hosts: tuple[str, ...] = ()
    environment: tuple[str, ...] = ()
    visible: dict[str, str] = field(default_factory=dict)

    def with_model(self, model: str) -> Agent:
        """The agent with this model, which has a name and so results of its own. The name goes
        into the name of a folder, and no two models share it."""
        command = tuple(model if word == "{model}" else word for word in self.command)
        return replace(self, name=f"{self.name}@{quote(model, safe='')}", command=command)


@dataclass(frozen=True, slots=True)
class Run:
    task: Task
    condition: str
    agent: Agent
    repeat: int

    @property
    def id(self) -> str:
        return f"{self.task.name}-{self.condition}-{self.agent.name}-{self.repeat}"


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
) -> list[Run]:
    """Every combination once per round, each round in its own order. What changes from one hour to
    the next, such as the load of a model, then meets both conditions alike."""
    order = []
    for repeat in range(1, repeats + 1):
        batch = [Run(t, c, a, repeat) for t in tasks for c in conditions for a in players]
        random.Random(f"{seed}/{repeat}").shuffle(batch)
        order += batch
    return order


# ------------------------------------------------------------------------- the runs


class OtherInputsError(Exception):
    """The results in a folder were made with other inputs than those of today."""


class PaidError(Exception):
    """An agent that costs money would start, and nobody allowed it."""


class UnfinishedError(Exception):
    """Some runs have no grade, though everything else is done."""

    def __init__(self, failed: int, stopped: int) -> None:
        super().__init__(f"without a grade: {failed} that failed, {stopped} that were stopped")
        self.stopped = stopped


@dataclass(frozen=True, slots=True)
class Harness:
    """`may_pay` is the word of somebody who agreed to the costs of a model."""

    sandbox: Sandbox
    templates: Path
    results: Path
    limits: Limits
    may_pay: bool = False
    _digests: dict[Path, str] = field(default_factory=dict, compare=False)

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
        self.results.mkdir(parents=True, exist_ok=True)
        there = records.load(self.results)
        paid = {run.agent.name for run in runs if run.agent.hosts}
        for name in paid | {record["agent"] for record in there if records.is_paid(record)}:
            inputs = [self._inputs(run) for run in runs if run.agent.name == name]
            others = [record for record in there if record["agent"] == name]
            self._refuse_other_inputs(others, dict(ChainMap(*inputs)))
        waiting = [run for run in runs if self._is_open(run, again)]
        return _each(self._run, waiting, jobs, self.sandbox.running)

    def grade_all(self, tasks: Iterable[Task], jobs: int = 1) -> Generator[Record]:
        """Grade the runs of a folder again, for example after a change of a grader."""
        chosen = {task.name: task for task in tasks}
        found = [
            record
            for record in records.load(self.results)
            if record["task"] in chosen and records.has_result(record)
        ]

        def grade(record: Record) -> Record:
            return self.grade(chosen[record["task"]], record)

        return _each(grade, found, jobs, self.sandbox.running)

    def _allow(self, agent: Agent) -> None:
        if agent.hosts and not self.may_pay:
            raise PaidError(f"`{agent.name}` costs money, and nobody allowed it")

    def graded(self, run: Run) -> Record | None:
        """The record of a run that was played and graded with what is there today."""
        record = records.read(self.results / run.id)
        if record is None or not records.has_result(record) or not self._is_played(run, record):
            return None
        return record if record.get("graded_with") == self._graders(run.task) else None

    def _is_open(self, run: Run, again: bool) -> bool:
        record = records.read(self.results / run.id)
        if record is None or records.has_result(record):
            return self.graded(run) is None
        return again or not records.is_paid(record)

    def _run(self, run: Run) -> Record:
        record = records.read(self.results / run.id)
        if record is None or not records.has_result(record) or not self._is_played(run, record):
            record = self._play(run)
        return self.grade(run.task, record) if records.has_result(record) else record

    def _is_played(self, run: Run, record: Record) -> bool:
        return bool(record["played_with"] == self._inputs(run))

    def _refuse_other_inputs(
        self, there: Iterable[dict[str, Any]], inputs: Mapping[str, str]
    ) -> None:
        """Runs that cost money are never played over, nor mixed with runs of other inputs."""
        pairs = ([record["played_with"], inputs] for record in there)
        differing = {name for pair in pairs for name in identity.differences(pair)}
        if differing:
            raise OtherInputsError(
                f"the runs in {self.results} had another {', '.join(sorted(differing))}: name "
                "another folder with --results"
            )

    def _inputs(self, run: Run) -> dict[str, str]:
        """What a run depends on. A run without a model costs nothing and is there to try the
        harness, so it depends on all of it."""
        agent, limits = run.agent, self.limits
        files = [Path(path).expanduser() for path in agent.visible.values()]
        inputs = {
            f"ticket {run.task.name}": identity.digest(run.task.folder / "prompt.md"),
            f"template {run.condition}": self._digest(self.templates / run.condition),
            "sandbox": identity.digest(HERE / "sandbox.py", HERE / "relay.py"),
            "tools": self._digest(self.sandbox.tools),
            "agent": " ".join([repr(agent), *map(identity.digest, files)]),
            "limits": f"{limits.seconds:g} s, {limits.memory_mb} MB, {limits.processes} processes",
        }
        if run.condition == "B" and self.sandbox.heki:
            inputs["heki"] = self._digest(self.sandbox.heki)
        return inputs if agent.hosts else inputs | self._graders(run.task)

    def _graders(self, task: Task) -> dict[str, str]:
        """What a grade depends on, apart from the run."""
        return {
            "harness": identity.digest(*sorted(HERE.glob("*.py"))),
            f"task {task.name}": identity.digest(task.folder, task.folder.with_name("conftest.py")),
            "template B": self._digest(self.templates / "B"),
            "tools": self._digest(self.sandbox.tools),
            "heki": self._digest(self.sandbox.heki) if self.sandbox.heki else "none",
        }

    def _digest(self, path: Path) -> str:
        """The digest of something `prepare` made, which no run changes."""
        if path not in self._digests:
            self._digests[path] = identity.digest(path)
        return self._digests[path]

    def _play(self, run: Run) -> Record:
        """Play a run in a fresh copy and keep what it changed."""
        self._allow(run.agent)
        folder = self._room(run)
        template = self.templates / run.condition
        record = {
            "run": run.id,
            "task": run.task.name,
            "condition": run.condition,
            "agent": run.agent.name,
            "repeat": run.repeat,
            "paid": bool(run.agent.hosts),
            "played_with": self._inputs(run),
            "state": records.STARTED,
        }
        # An agent can find this path. Below the folder of the run it would name the condition.
        place = self.templates.with_name("work")
        place.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=place, ignore_cleanup_errors=True) as scratch:
            work = Path(scratch) / "depot"
            shutil.copytree(template, work, symlinks=True)
            records.write(folder, record)
            stopped = None
            try:
                record |= self._start(run, work, folder)
            except StoppedError as error:
                record["state"] = records.STOPPED
                stopped = error
            with (folder / "events.jsonl").open(encoding="utf-8", errors="replace") as lines:
                record |= events.summarize(lines).as_dict()
            if not stopped:
                record["state"] = _state(record)
            try:
                record["removed"] = _keep_change(template, work, folder)
            except Exception:
                shutil.move(work, folder / "left")
                record["state"] = records.UNREAD
                raise
            finally:
                records.write(folder, record)
        if stopped:
            raise stopped
        return record

    def _room(self, run: Run) -> Path:
        """An empty folder for a run. A paid run that has it gets another one."""
        folder = self.results / run.id
        record = records.read(folder)
        if record and records.is_paid(record):
            earlier = self.results / "earlier"
            earlier.mkdir(exist_ok=True)
            places = (earlier / f"{run.id}.{number}" for number in count(1))
            folder.rename(next(place for place in places if not place.exists()))
        return empty(folder)

    def grade(self, task: Task, record: Record) -> Record:
        """Grade what was kept of a run, and write it into the record of the run."""
        folder = self.results / record["run"]
        template = self.templates / record["condition"]
        # What a run left alone is not kept with it. It is the same only in the same template.
        name = f"template {record['condition']}"
        if record["played_with"][name] != self._digest(template):
            raise OtherInputsError(f"{record['run']} started from another {name}")
        with tempfile.TemporaryDirectory(prefix="final-", dir=folder) as scratch:
            final = Path(scratch) / "depot"
            left = source.files(template) | source.files(folder / "files")
            for name in left.keys() - set(record["removed"]):
                (final / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(left[name], final / name)
            grader = Grader(self.sandbox, self.templates)
            grade = grader.grade(task, record["condition"], final, empty(folder / "grade"))
        record |= {"grade": grade.as_dict(), "graded_with": self._graders(task)}
        records.write(folder, record)
        return record

    def _start(self, run: Run, work: Path, folder: Path) -> Record:
        """Start the agent and tell how it ended."""
        agent = run.agent
        command = [run.task.prompt if word == "{prompt}" else word for word in agent.command]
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
            )
            refused = sorted(set(relay.refused)) if relay else []
        return {
            "status": outcome.status,
            "seconds": outcome.seconds,
            "out_of_time": outcome.out_of_time,
            "out_of_memory": outcome.out_of_memory,
            "refused_hosts": refused,
        }


def _state(record: Record) -> str:
    """How a run came to its end."""
    if record["out_of_time"]:
        return records.OUT_OF_TIME
    return records.FINISHED if record["finished"] else records.BROKEN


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


def _script(folder: Path, task: Task) -> Path:
    """What a scripted agent needs. An agent with a model never gets it."""
    script = folder / "script"
    script.mkdir()
    shutil.copy(HERE / "scripted.py", script)
    for kind in ("right", "wrong"):
        shutil.copy(task.folder / f"{kind}.patch", script)
    return script
