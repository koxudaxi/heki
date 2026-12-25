"""The commands: prepare, validate, run, report, power."""

from __future__ import annotations

import argparse
import os
import signal
import sys
from collections.abc import Generator, Iterator, Sequence
from contextlib import closing, contextmanager
from pathlib import Path
from typing import Any

from . import comparison, overlay, tasks, validation
from .harness import (
    REPOSITORY,
    Agent,
    Harness,
    OtherInputsError,
    UnfinishedError,
    agents,
    load_sandbox,
    prepare,
    records,
    schedule,
)
from .sandbox import Limits, Sandbox

LIMITS = Limits()
# Not in this repository: an agent can find the path of its copy, and nothing should name heki to
# one that works without it.
STATE = Path.home() / ".cache/depot"
# What a shell reports for a command that ended at an interrupt.
INTERRUPTED = 130


def main(arguments: Sequence[str] | None = None) -> int:
    options = parser().parse_args(arguments)
    # Every command of a run has its own working folder, where a relative path leads elsewhere.
    options.state = options.state.resolve()
    if getattr(options, "results", None):
        options.results = options.results.resolve()
    try:
        status: int = options.command(options)
    except UnfinishedError as error:
        print(error, file=sys.stderr)
        return INTERRUPTED if error.stopped else 1
    except OtherInputsError as error:
        print(error, file=sys.stderr)
        return 1
    return status


@contextmanager
def _stopping(sandbox: Sandbox) -> Iterator[None]:
    """An interrupt ends what runs and what waits. The command then tells what is done."""

    def stop(number: int, _: object) -> None:
        sandbox.running.stop()
        print(f"{signal.Signals(number).name}: every run is stopped", file=sys.stderr, flush=True)

    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    # `nohup` has a signal ignored, and it stays so.
    before = {n: old for n in signals if (old := signal.getsignal(n)) is not signal.SIG_IGN}
    for number in before:
        signal.signal(number, stop)
    try:
        yield
    finally:
        for number, handler in before.items():
            signal.signal(number, handler)


def parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="agent_eval", description="Compare coding agents with and without heki."
    )
    parser.add_argument(
        "--state",
        type=Path,
        default=STATE,
        help="the folder for the tools, the templates and the results (default: %(default)s)",
    )
    commands = parser.add_subparsers(required=True, metavar="COMMAND")

    step = commands.add_parser(
        "prepare", help="make the tools and the repository of each condition"
    )
    step.add_argument("--heki", type=Path, default=REPOSITORY / "target/release/heki")
    step.set_defaults(command=_prepare)

    step = commands.add_parser("validate", help="play every task with scripted agents, no model")
    _choices(step, results="validation")
    step.set_defaults(command=_validate)

    step = commands.add_parser("run", help="run one agent over the tasks and grade it")
    _choices(step, results="runs")
    step.add_argument("--agent", required=True, help="a name in the file of the agents")
    step.add_argument("--agents", type=Path, help="another file of agents")
    step.add_argument("--model", default="", help="what `{model}` stands for in the command")
    step.add_argument("--condition", action="append", choices=overlay.CONDITIONS)
    step.add_argument("--repeats", type=int, default=1, help="runs per task and condition")
    step.add_argument("--seconds", type=float, default=LIMITS.seconds, help="limit for a run")
    step.add_argument("--memory-mb", type=int, default=LIMITS.memory_mb, help="limit for a run")
    step.add_argument(
        "--allow-model-calls",
        action="store_true",
        help="start an agent that reaches a model, which costs money",
    )
    step.set_defaults(command=_run)

    step = commands.add_parser("grade", help="grade the runs of a folder again, without an agent")
    _choices(step, results="runs")
    step.set_defaults(command=_grade)

    step = commands.add_parser("report", help="compare the conditions in a folder of results")
    step.add_argument("--results", type=Path)
    step.set_defaults(command=_report)

    step = commands.add_parser("power", help="how many runs show a difference, and what they take")
    step.add_argument("--tokens", type=int, default=comparison.TOKENS_PER_RUN)
    step.add_argument("--minutes", type=float, default=comparison.MINUTES_PER_RUN)
    step.add_argument("--simulations", type=int, default=2_000)
    step.set_defaults(command=_power)
    return parser


def _choices(parser: argparse.ArgumentParser, results: str) -> None:
    parser.add_argument("--task", action="append", default=[], help="only this task")
    parser.add_argument("--jobs", type=int, default=2, help="runs at the same time")
    parser.add_argument("--results", type=Path, help=f"default: STATE/results/{results}")
    parser.set_defaults(name=results)


def _prepare(options: argparse.Namespace) -> int:
    prepare(options.state, options.heki)
    print(f"ready in {options.state}")
    return 0


def _validate(options: argparse.Namespace) -> int:
    chosen = tasks.load(options.task)
    known = agents()
    harness = _harness(options, Limits(seconds=300))
    failures = 0
    for wall, holds in validation.probe(harness.sandbox, harness.templates / "A").items():
        failures += not holds
        print(f"{'ok ' if holds else 'BAD'} {wall}", flush=True)
    runs = schedule(chosen, overlay.CONDITIONS, [known[name] for name in validation.AGENTS], 1)
    by_name = {task.name: task for task in chosen}
    try:
        with _stopping(harness.sandbox):
            for _ in harness.run_all(runs, options.jobs):
                pass
    except UnfinishedError as error:
        print(error, file=sys.stderr)
    done = [record for run in runs if (record := harness.graded(run))]
    failures += len(runs) - len(done)
    for record in done:
        found = validation.problems(record, by_name[record["task"]])
        failures += bool(found)
        print(f"{'BAD' if found else 'ok '} {record['run']} {'; '.join(found)}")
    print(validation.table(done, chosen))
    print(f"{len(done)} of {len(runs)} runs graded, {failures} not as expected")
    return min(failures, 1)


def _run(options: argparse.Namespace) -> int:
    agent = agents(options.agents)[options.agent] if options.agents else agents()[options.agent]
    if options.model:
        agent = agent.with_model(options.model)
    _allow(agent, options.allow_model_calls)
    limits = Limits(seconds=options.seconds, memory_mb=options.memory_mb)
    harness = _harness(options, limits)
    conditions = options.condition or overlay.CONDITIONS
    runs = schedule(tasks.load(options.task), conditions, [agent], options.repeats)
    return _tell(harness, harness.run_all(runs, options.jobs))


def _grade(options: argparse.Namespace) -> int:
    harness = _harness(options, LIMITS)
    return _tell(harness, harness.grade_all(tasks.load(options.task), options.jobs))


def _tell(harness: Harness, done: Generator[dict[str, Any]]) -> int:
    with _stopping(harness.sandbox), closing(done):
        for record in done:
            failed = ", ".join(record["grade"]["failed"]) or "passes"
            took = f"{record['turns']} turns, {record['seconds']} s"
            print(f"{record['run']}: {failed}, {took}", flush=True)
    return 0


def _graded(results: Path) -> list[dict[str, Any]]:
    return [record for record in records(results) if "grade" in record]


def _allow(agent: Agent, allowed: bool) -> None:
    """Stop before the first run when it would cost money nobody agreed to, or cannot work."""
    if agent.hosts and not allowed:
        raise SystemExit(
            f"`{agent.name}` reaches a model at {', '.join(agent.hosts)}, which costs "
            "money: add --allow-model-calls to start it"
        )
    missing = [name for name in agent.environment if name not in os.environ]
    if missing:
        raise SystemExit(f"`{agent.name}` needs {', '.join(missing)}")
    if "{model}" in agent.command:
        raise SystemExit(f"`{agent.name}` needs --model")


def _report(options: argparse.Namespace) -> int:
    results = options.results or options.state / "results/runs"
    found = _graded(results)
    if not found:
        print(f"no graded runs in {results}", file=sys.stderr)
        return 1
    print(comparison.report(found, tasks.load()))
    return 0


def _power(options: argparse.Namespace) -> int:
    print(comparison.power_table(options.tokens, options.minutes, options.simulations))
    return 0


def _harness(options: argparse.Namespace, limits: Limits) -> Harness:
    state = options.state
    if not (state / "templates/B").exists():
        raise SystemExit(f"nothing is prepared in {state}: run `prepare` first")
    results = options.results or state / "results" / options.name
    return Harness(load_sandbox(state), state / "templates", results, limits)
