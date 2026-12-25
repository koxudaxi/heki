"""Makes the copies of the repository, runs agents in them and keeps what they did.

STATE/tools           a Python of its own with Ruff, mypy, pytest and SQLAlchemy
STATE/heki/heki       the heki under test
STATE/templates/A, B  the repository as every run finds it
STATE/work            the copies in which agents work, each as long as its run
RESULTS/<run>/        run.json, events.jsonl, change.diff and the output of the graders
"""

from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
import tempfile
import tomllib
import traceback
from collections import ChainMap
from collections.abc import Callable, Collection, Generator, Iterable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import ExitStack
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any
from urllib.parse import quote

from . import events, identity, overlay, source
from .grading import PYTEST, Grader
from .relay import Relay
from .repository.generator import build
from .sandbox import TOOLS, Limits, Running, Sandbox, StoppedError
from .tasks import Task

HERE = Path(__file__).parent
REPOSITORY = HERE.parent.parent
MAIN = "refs/remotes/origin/main"
PYTHON = "3.13.18"
AUTHOR = {
    f"GIT_{who}_{what}": value
    for who in ("AUTHOR", "COMMITTER")
    for what, value in (
        ("NAME", "Depot"),
        ("EMAIL", "depot@example.com"),
        ("DATE", "2026-03-02T08:00:00Z"),
    )
}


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


# ------------------------------------------------------------------------- the templates


def prepare(state: Path, heki: Path) -> Sandbox:
    """Make the tools and the two templates. The commands `AGENTS.md` names have to pass there."""
    state.mkdir(parents=True, exist_ok=True)
    _install_tools(state / "tools")
    (state / "heki").mkdir(exist_ok=True)
    shutil.copy(heki, state / "heki/heki")
    sandbox = load_sandbox(state)
    templates = _empty(state / "templates")
    with tempfile.TemporaryDirectory(prefix="built-", dir=state) as folder:
        built = Path(folder) / "depot"
        build(built)
        subprocess.run([state / "tools/bin/ruff", "format", "--quiet", built], check=True)
        for condition in overlay.CONDITIONS:
            make_template(templates / condition, built, overlay.files(condition, REPOSITORY))
            _check_template(sandbox, templates / condition, with_heki=condition == "B")
    return sandbox


def _install_tools(tools: Path) -> None:
    """A Python that needs nothing outside its folder, so that the sandbox can show it elsewhere."""
    subprocess.run(
        ["uv", "python", "install", "--quiet", "--no-bin", "--install-dir", _empty(tools), PYTHON],
        check=True,
    )
    [installed] = (path for path in tools.glob("cpython-*") if not path.is_symlink())
    requirements = HERE / "conditions/requirements.txt"
    install = ["uv", "pip", "install", "--quiet", "--break-system-packages"]
    subprocess.run(
        [*install, "--python", installed / "bin/python3", "-r", requirements], check=True
    )
    for script in (installed / "bin").iterdir():
        if script.is_symlink() or not script.read_bytes().startswith(b"#!"):
            continue
        _, _, rest = script.read_text(encoding="utf-8").partition("\n")
        script.write_text(f"#!{TOOLS}/bin/python3\n{rest}", encoding="utf-8")
    for part in installed.iterdir():
        part.rename(tools / part.name)


def _empty(folder: Path) -> Path:
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir()
    return folder


def make_template(target: Path, built: Path, files: dict[str, str]) -> None:
    """The repository with the files of a condition, as one commit that `origin/main` has too."""
    shutil.copytree(built, target, ignore=shutil.ignore_patterns(*source.LEFT_OUT))
    for name, text in files.items():
        path = target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        if path.suffix == ".sh":
            path.chmod(0o755)
    for command in (
        ("init", "--quiet", "--initial-branch", "main"),
        ("add", "--all"),
        ("-c", "commit.gpgsign=false", "commit", "--quiet", "--message", "The back office"),
        ("update-ref", MAIN, "HEAD"),
    ):
        subprocess.run(["git", *command], cwd=target, env=os.environ | AUTHOR, check=True)


def load_sandbox(state: Path) -> Sandbox:
    return Sandbox(tools=state.resolve() / "tools", heki=state.resolve() / "heki/heki")


def _check_template(sandbox: Sandbox, template: Path, *, with_heki: bool) -> None:
    """Run every check once, which also fills the caches all copies start with."""
    commands = [("ruff", "check", "."), ("mypy",), PYTEST]
    if with_heki:
        commands += [("heki", "check"), ("heki", *overlay.HOOK_ARGUMENTS.split())]
    for command in commands:
        log = template.with_name(f"{template.name}.log")
        outcome = sandbox.run(command, template, log, with_heki=with_heki)
        if outcome.status:
            raise RuntimeError(f"`{' '.join(command)}` fails in {template}:\n{log.read_text()}")


# ------------------------------------------------------------------------- the runs


class OtherInputsError(Exception):
    """The results in a folder were made with other inputs than those of today."""


class UnfinishedError(Exception):
    """Some runs have no grade, though everything else is done."""

    def __init__(self, failed: int, stopped: int) -> None:
        super().__init__(f"without a grade: {failed} that failed, {stopped} that were stopped")
        self.stopped = stopped


@dataclass(frozen=True, slots=True)
class Harness:
    sandbox: Sandbox
    templates: Path
    results: Path
    limits: Limits
    _digests: dict[Path, str] = field(default_factory=dict, compare=False)

    def run_all(self, runs: Iterable[Run], jobs: int = 1) -> Generator[dict[str, Any]]:
        """Do the runs that have no grade yet, and give the record of each as it ends."""
        runs = list(runs)
        self.results.mkdir(parents=True, exist_ok=True)
        for name in {run.agent.name for run in runs if run.agent.hosts}:
            there = [r for r in records(self.results) if r["agent"] == name and _ended(r)]
            inputs = [self._inputs(run) for run in runs if run.agent.name == name]
            self._refuse_other_inputs(there, dict(ChainMap(*inputs)))
        return _each(
            self.run,
            [run for run in runs if self.graded(run) is None],
            jobs,
            self.sandbox.running,
        )

    def grade_all(self, tasks: Iterable[Task], jobs: int = 1) -> Generator[dict[str, Any]]:
        """Grade the runs of a folder again, for example after a change of a grader."""
        chosen = {task.name: task for task in tasks}
        found = [record for record in records(self.results) if record["task"] in chosen]

        def grade(record: dict[str, Any]) -> dict[str, Any]:
            return self.grade(chosen[record["task"]], record)

        return _each(grade, found, jobs, self.sandbox.running)

    def run(self, run: Run) -> dict[str, Any]:
        return self.grade(run.task, self._played(run) or self._record(run))

    def graded(self, run: Run) -> dict[str, Any] | None:
        """The record of a run when it was played and graded with what is there today."""
        record = self._played(run)
        return record if record and record.get("graded_with") == self._graders(run.task) else None

    def _played(self, run: Run) -> dict[str, Any] | None:
        """The record of a run that came to its end. One that broke off is played again, and so is
        one with other inputs, unless it cost money."""
        path = self.results / run.id / "run.json"
        if not path.exists():
            return None
        record: dict[str, Any] = json.loads(path.read_text(encoding="utf-8"))
        if not _ended(record):
            return None
        inputs = self._inputs(run)
        if run.agent.hosts:
            self._refuse_other_inputs([record], inputs)
        return record if record["played_with"] == inputs else None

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

    def _record(self, run: Run) -> dict[str, Any]:
        """Play a run in a fresh copy and keep what it changed."""
        folder = _empty(self.results / run.id)
        template = self.templates / run.condition
        # An agent can find this path. Below the folder of the run it would name the condition.
        place = self.templates.with_name("work")
        place.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=place) as scratch:
            work = Path(scratch) / "depot"
            shutil.copytree(template, work, symlinks=True)
            inputs = self._inputs(run)
            record = self._play(run, work, folder) | {"played_with": inputs}
            record["removed"] = _keep_change(template, work, folder)
        _write(folder, record)
        return record

    def grade(self, task: Task, record: dict[str, Any]) -> dict[str, Any]:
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
            grade = grader.grade(task, record["condition"], final, _empty(folder / "grade"))
        record |= {"grade": grade.as_dict(), "graded_with": self._graders(task)}
        _write(folder, record)
        return record

    def _play(self, run: Run, work: Path, record: Path) -> dict[str, Any]:
        """Start the agent and tell what it took."""
        agent = run.agent
        log = record / "events.jsonl"
        command = [run.task.prompt if word == "{prompt}" else word for word in agent.command]
        with ExitStack() as stack:
            folder = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="depot-")))
            mounts = {"script": _script(folder, run.task)} if agent.script else {}
            relay = None
            if agent.hosts:
                (folder / "relay").mkdir()
                relay = stack.enter_context(Relay(folder / "relay", agent.hosts))
            outcome = self.sandbox.run(
                command,
                work,
                log,
                limits=self.limits,
                mounts=mounts,
                visible={at: Path(path).expanduser() for at, path in agent.visible.items()},
                environment={name: os.environ[name] for name in agent.environment},
                with_heki=run.condition == "B",
                relay=relay.folder if relay else None,
            )
            refused = sorted(set(relay.refused)) if relay else []
        with log.open(encoding="utf-8", errors="replace") as lines:
            summary = events.summarize(lines)
        return {
            "run": run.id,
            "task": run.task.name,
            "condition": run.condition,
            "agent": agent.name,
            "repeat": run.repeat,
            "status": outcome.status,
            "seconds": outcome.seconds,
            "out_of_time": outcome.out_of_time,
            "out_of_memory": outcome.out_of_memory,
            "refused_hosts": refused,
            **summary.as_dict(),
        }


def _each[Item](
    do: Callable[[Item], dict[str, Any]], items: Sequence[Item], jobs: int, running: Running
) -> Generator[dict[str, Any]]:
    """The records in the order they are ready. One that fails is told and does not end the rest,
    but in the end it is an error."""

    def unless_stopped(item: Item) -> dict[str, Any]:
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
    kept = _empty(folder / "files")
    removed = []
    for name in source.changed(before, after):
        if name in left:
            (kept / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(left[name], kept / name)
        else:
            removed.append(name)
    return removed


def _ended(record: dict[str, Any]) -> bool:
    return bool(record["finished"] or record["out_of_time"])


def _write(folder: Path, record: dict[str, Any]) -> None:
    text = json.dumps(record, indent=2, ensure_ascii=False)
    (folder / "run.json").write_text(f"{text}\n", encoding="utf-8")


def _script(folder: Path, task: Task) -> Path:
    """What a scripted agent needs. An agent with a model never gets it."""
    script = folder / "script"
    script.mkdir()
    shutil.copy(HERE / "scripted.py", script)
    for kind in ("right", "wrong"):
        shutil.copy(task.folder / f"{kind}.patch", script)
    return script


def records(
    results: Path, conditions: Collection[str] = overlay.CONDITIONS
) -> list[dict[str, Any]]:
    """The records of a folder of results, by the name of the run."""
    found = [json.loads(p.read_text(encoding="utf-8")) for p in sorted(results.glob("*/run.json"))]
    return [record for record in found if record["condition"] in conditions]
