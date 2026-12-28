"""The commands: prepare, validate, run, report, power."""

from __future__ import annotations

import argparse
import os
import signal
import sys
from collections.abc import Callable, Generator, Iterable, Iterator, Sequence
from contextlib import closing, contextmanager
from dataclasses import replace
from pathlib import Path
from types import FrameType

from . import comparison, overlay, records, tasks, validation
from .harness import Agent, Harness, UnfinishedError, agents, schedule
from .identity import OtherInputsError
from .prepared import REPOSITORY, BusyError, alone, has_hints, is_ready, load_sandbox, prepare
from .records import Record
from .sandbox import Limits
from .tasks import Task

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
        with _interrupts(signal.default_int_handler):
            status: int = options.command(options)
    except KeyboardInterrupt:
        print("interrupted", file=sys.stderr)
        return INTERRUPTED
    except (OtherInputsError, BusyError) as error:
        print(error, file=sys.stderr)
        return 1
    return status


@contextmanager
def _interrupts(handler: Callable[[int, FrameType | None], None]) -> Iterator[None]:
    """Have this answer Ctrl+C, SIGTERM and a closed terminal alike."""
    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    # `nohup` has a signal ignored, and it stays so.
    before = {n: old for n in signals if (old := signal.getsignal(n)) is not signal.SIG_IGN}
    for number in before:
        signal.signal(number, handler)
    try:
        yield
    finally:
        for number, old in before.items():
            signal.signal(number, old)


def _take(harness: Harness, done: Generator[Record], show: Callable[[Record], None]) -> int:
    """Show each record as it is ready. The status is 1 when a run or a grader failed. An interrupt
    ends what runs and what waits, and then the command can still tell what is done."""

    def stop(number: int, _: object) -> None:
        harness.sandbox.running.stop()
        print(f"{signal.Signals(number).name}: every run is stopped", file=sys.stderr, flush=True)

    status = 0
    with _interrupts(stop), closing(done):
        try:
            for record in done:
                show(record)
        except UnfinishedError as error:
            print(error, file=sys.stderr)
            status = 1
    return INTERRUPTED if harness.sandbox.running.stopped else status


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
    step.add_argument(
        "--without-hints",
        action="store_true",
        help="leave out the rules that hold in any code, such as the one about the event loop, to "
        "see whether an agent thinks of them",
    )
    step.set_defaults(command=_prepare)

    step = commands.add_parser("validate", help="play every task with scripted agents, no model")
    _choices(step, results="validation")
    _sessions(step)
    step.set_defaults(command=_validate)

    step = commands.add_parser("run", help="run one agent over the tasks and grade it")
    _choices(step, results="runs")
    _sessions(step)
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
    step.add_argument(
        "--budget-usd",
        type=float,
        help="start no paid run once those in the folder of the results cost this much together; "
        "the ones that have begun go on, so it can end a little above",
    )
    step.add_argument(
        "--again",
        action="store_true",
        help="play the paid runs that broke off once more, which costs money again; what is there "
        "of them moves to `earlier` in the results",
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


def _sessions(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--tickets",
        type=_at_least_one,
        default=1,
        help="give a session up to this many tickets as one list of work, and grade each",
    )
    parser.add_argument(
        "--one-by-one",
        action="store_true",
        help="give the tickets of a session one after the other in one conversation, the next one "
        "when the agent has done the one before",
    )


def _at_least_one(text: str) -> int:
    number = int(text)
    if number < 1:
        raise argparse.ArgumentTypeError("a session has at least one ticket")
    return number


def _dealt(harness: Harness, chosen: Iterable[Task], options: argparse.Namespace) -> Harness:
    """The harness with the way the tickets are dealt out to the sessions, which has to be the same
    for all of them."""
    sessions = records.ONE_TICKET
    if options.tickets > 1:
        sessions = f"up to {options.tickets} tickets of {', '.join(task.name for task in chosen)}"
    if options.one_by_one:
        sessions += ", one by one"
    return replace(harness, sessions=sessions, one_by_one=options.one_by_one)


def _tasks(options: argparse.Namespace) -> list[Task]:
    """The tasks that were named, or all of them, with what heki reports in this repository."""
    silent = set() if has_hints(options.state) else overlay.silent_without_hints()
    return [
        replace(task, heki=tuple(code for code in task.heki if code not in silent))
        for task in tasks.load(options.task)
    ]


def _to_play(options: argparse.Namespace) -> list[Task]:
    return [task for task in _tasks(options) if options.task or not task.on_request]


def _prepare(options: argparse.Namespace) -> int:
    prepare(options.state, options.heki, hints=not options.without_hints)
    print(f"ready in {options.state}")
    return 0


def _validate(options: argparse.Namespace) -> int:
    players = [_agent(name) for name in validation.AGENTS]
    for player in players:
        _allow(player, allowed=False)
    failures = 0
    with _harness(options, Limits(seconds=300)) as harness:
        for wall, holds in validation.probe(harness.sandbox, harness.templates / "A").items():
            failures += not holds
            print(f"{'ok ' if holds else 'BAD'} {wall}", flush=True)
        chosen = _to_play(options)
        harness = _dealt(harness, chosen, options)
        runs = schedule(chosen, overlay.CONDITIONS, players, 1, tickets=options.tickets)
        status = _take(harness, harness.run_all(runs, options.jobs), lambda _: None)
        done = [record for run in runs if (record := harness.graded(run))]
        graded = {record["run"] for record in done}
        _troubles(harness.results, [run.id for run in runs if run.id not in graded])
    failures += len(runs) - len(done)
    by_name = {run.task.name: run.task for run in runs}
    for record in done:
        found = validation.problems(record, by_name[record["task"]]) + validation.unseen(record)
        failures += bool(found)
        print(f"{'BAD' if found else 'ok '} {record['run']} {'; '.join(found)}")
    print(validation.table(done, by_name.values()))
    print(f"{len(done)} of {len(runs)} runs graded, {failures} not as expected")
    return status or min(failures, 1)


def _run(options: argparse.Namespace) -> int:
    agent = _agent(options.agent, options.agents)
    if options.model:
        agent = agent.with_model(options.model)
    _allow(agent, options.allow_model_calls)
    if options.one_by_one and not agent.conversation:
        raise SystemExit(f"`{agent.name}` has no `conversation`, so it cannot be told more")
    limits = Limits(seconds=options.seconds, memory_mb=options.memory_mb)
    asked = options.condition or overlay.CONDITIONS
    conditions = [condition for condition in overlay.CONDITIONS if condition in asked]
    with _harness(options, limits, may_pay=options.allow_model_calls) as harness:
        chosen = _to_play(options)
        harness = replace(_dealt(harness, chosen, options), budget_usd=options.budget_usd)
        runs = schedule(chosen, conditions, [agent], options.repeats, tickets=options.tickets)
        done = harness.run_all(runs, options.jobs, again=options.again)
        status = _take(harness, done, _show)
        if harness.is_spent():
            print(f"the budget of {options.budget_usd:g} USD is spent", file=sys.stderr)
        troubles = _troubles(harness.results, [run.id for run in runs])
    return status or min(troubles, 1)


def _grade(options: argparse.Namespace) -> int:
    with _harness(options, LIMITS) as harness:
        chosen = _tasks(options)
        status = _take(harness, harness.grade_all(chosen, options.jobs), _show)
        names = {task.name for task in chosen}
        there = [r["run"] for r in records.load(harness.results) if records.tickets(r) <= names]
        troubles = _troubles(harness.results, there)
    return status or min(troubles, 1)


def _show(record: Record) -> None:
    if "grade" in record:
        verdict = ", ".join(record["grade"]["failed"]) or "passes"
        took = f"{record['turns']} turns, {record['seconds']} s"
        print(f"{record['run']}: {verdict}, {took}", flush=True)


def _troubles(results: Path, runs: Iterable[str]) -> int:
    """Name the runs that do not tell all they should, and give their number."""
    runs = list(runs)
    there = [record for record in records.load(results) if record["run"] in runs]
    found = [(record, text) for record in there if (text := records.trouble(record))]
    for record, text in found:
        print(f"{record['run']}: {text}", file=sys.stderr)
    if any(records.is_paid(r) and not records.has_result(r) for r, _ in found):
        print("what was paid for is kept: `run --again` plays it once more", file=sys.stderr)
    missing = len(runs) - len(there)
    if missing:
        print(f"{missing} runs were not played", file=sys.stderr)
    return len(found) + missing


def _agent(name: str, path: Path | None = None) -> Agent:
    known = agents(path) if path else agents()
    if name not in known:
        raise SystemExit(f"no agent `{name}`, only {', '.join(known)}")
    return known[name]


def _allow(agent: Agent, allowed: bool) -> None:
    """Stop before the first run when it would cost money nobody agreed to, or cannot work."""
    if agent.hosts and not allowed:
        raise SystemExit(
            f"`{agent.name}` reaches a model at {', '.join(agent.hosts)}, which costs money: "
            "only `run --allow-model-calls` starts it"
        )
    missing = [name for name in agent.environment if not os.environ.get(name)]
    if missing:
        raise SystemExit(f"`{agent.name}` needs {', '.join(missing)}")
    if "{model}" in agent.command:
        raise SystemExit(f"`{agent.name}` needs --model")


def _report(options: argparse.Namespace) -> int:
    results = options.results or options.state / "results/runs"
    if not results.is_dir():
        print(f"no runs in {results}", file=sys.stderr)
        return 1
    with alone(results, shared=True):
        found, earlier = records.load(results), records.load(results / "earlier")
        if not found and not earlier:
            print(f"no runs in {results}", file=sys.stderr)
            return 1
        print(comparison.accounts(found, earlier), flush=True)
        troubles = _troubles(results, [record["run"] for record in found])
        if not any("grade" in record for record in found):
            print(f"no graded runs in {results}", file=sys.stderr)
            return 1
        print(f"\n{comparison.report(found)}")
    return min(troubles, 1)


def _power(options: argparse.Namespace) -> int:
    print(comparison.power_table(options.tokens, options.minutes, options.simulations))
    return 0


@contextmanager
def _harness(
    options: argparse.Namespace, limits: Limits, *, may_pay: bool = False
) -> Iterator[Harness]:
    """What `prepare` made and the folder of the results, both held while the command works."""
    state = options.state
    with alone(state, shared=True):
        if not is_ready(state):
            raise SystemExit(f"nothing is prepared in {state}: run `prepare` first")
        results = options.results or state / "results" / options.name
        with alone(results):
            yield Harness(load_sandbox(state), state / "templates", results, limits, may_pay)
