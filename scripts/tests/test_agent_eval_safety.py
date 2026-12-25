"""Tests of what keeps a paid run in bounds: the interrupt, the key, the exit status.

Small scripts stand for systemd and bubblewrap. They note their arguments and start the command.
"""

from __future__ import annotations

import os
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable
from pathlib import Path

import pytest
from agent_eval import cli, harness, overlay, prepared, records, tasks
from agent_eval.cli import main, parser
from agent_eval.prepared import make_template
from agent_eval.sandbox import Sandbox
from helpers import ROOT

SYSTEMD_RUN = """#!/bin/sh
printf '%s\\n' "$@" >>"$NOTES/arguments"
while [ "$1" != sh ]; do shift; done
exec "$@"
"""
# The real one says on this descriptor how a command ended that did start.
BUBBLEWRAP = """#!/bin/sh
[ -e "$NOTES/broken" ] && { echo "no user namespace" >&2; exit 1; }
printf '%s\\n' "$@" >>"$NOTES/arguments"
cat <&9 >>"$NOTES/options"
ls "$TMPDIR"/*/ >"$NOTES/files"
while [ "$1" != -- ]; do shift; done
shift
"$@"
status=$?
[ -e "$NOTES/full" ] || echo "{ \\"exit-code\\": $status }" >&8
exit $status
"""
AGENTS = """
[slow]
command = ["sh", "-c", 'echo $$ >>"$NOTES/started"; exec sleep 60']

[quick]
command = ["sh", "-c", 'echo $$ >>"$NOTES/started"']

[done]
command = ["echo", '{"type": "result"}']

[talks]
command = ["sh", "-c", "echo working; echo tired >&2; exit 1"]

[fails]
command = ["sh", "-c", "exit 7"]

[paid]
hosts = ["api.example.com:443"]
command = ["sh", "-c", 'echo $$ >>"$NOTES/started"']
"""


@pytest.fixture
def notes(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """The folder where the two scripts and the agents write what they did."""
    folder = tmp_path / "notes"
    (folder / "bin").mkdir(parents=True)
    (tmp_path / "temporary").mkdir()
    monkeypatch.setenv("TMPDIR", str(tmp_path / "temporary"))
    monkeypatch.setattr(tempfile, "tempdir", None)
    for name, text in (("systemd-run", SYSTEMD_RUN), ("bwrap", BUBBLEWRAP)):
        (folder / "bin" / name).write_text(text)
        (folder / "bin" / name).chmod(0o755)
    monkeypatch.setenv("NOTES", str(folder))
    monkeypatch.setenv("PATH", f"{folder / 'bin'}:{os.environ['PATH']}")
    return folder


@pytest.fixture
def state(tmp_path: Path) -> Path:
    """A prepared folder with an almost empty repository."""
    (tmp_path / "built").mkdir()
    (tmp_path / "built/pyproject.toml").touch()
    for condition in overlay.CONDITIONS:
        make_template(tmp_path / "state/templates" / condition, tmp_path / "built", {})
    (tmp_path / "state/tools/bin").mkdir(parents=True)
    (tmp_path / "state/heki").mkdir()
    (tmp_path / "state/heki/heki").touch()
    (tmp_path / "state/ready").touch()
    (tmp_path / "agents.toml").write_text(AGENTS)
    return tmp_path / "state"


def run_command(state: Path, agent: str, *more: str) -> list[str]:
    agents = str(state.with_name("agents.toml"))
    command = ["--state", str(state), "run", "--agent", agent, "--agents", agents]
    return [*command, "--task", "bin-swap", *more]


def eventually(holds: Callable[[], bool], seconds: float = 20) -> bool:
    end = time.monotonic() + seconds
    while not holds() and time.monotonic() < end:
        time.sleep(0.05)
    return holds()


def is_running(process: int) -> bool:
    try:
        status = Path(f"/proc/{process}/stat").read_text()
    except (FileNotFoundError, ProcessLookupError):
        return False
    return status.rpartition(")")[2].split()[0] != "Z"


@pytest.mark.parametrize("number", [signal.SIGINT, signal.SIGTERM, signal.SIGHUP])
def test_an_interrupt_ends_what_runs_and_what_waits(
    state: Path, notes: Path, number: signal.Signals
) -> None:
    command = [sys.executable, "-B", ROOT / "scripts/agent_eval"]
    command += run_command(state, "slow", "--repeats", "5", "--jobs", "1")
    started = notes / "started"
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True) as harness:
        try:
            assert eventually(lambda: started.exists() and started.read_text().endswith("\n"))
            harness.send_signal(number)
            _, errors = harness.communicate(timeout=20)
        finally:
            harness.kill()
    assert harness.returncode == cli.INTERRUPTED
    assert "without a grade: 0 that failed, 10 that were stopped" in errors
    assert "bin-swap-" in errors
    assert "9 runs were not played" in errors
    [agent] = started.read_text().split()
    assert eventually(lambda: not is_running(int(agent)))
    assert [record["state"] for record in records.load(state / "results/runs")] == ["stopped"]


@pytest.mark.parametrize("command", ["validate", "prepare", "report"])
@pytest.mark.parametrize("number", [signal.SIGINT, signal.SIGTERM, signal.SIGHUP])
def test_an_interrupt_has_one_status_in_every_command(
    state: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    command: str,
    number: signal.Signals,
) -> None:
    def interrupted(*_: object) -> None:
        signal.raise_signal(number)
        raise AssertionError("still at work")

    monkeypatch.setattr(cli.validation, "probe", interrupted)
    monkeypatch.setattr(prepared, "_install_tools", interrupted)
    monkeypatch.setattr(cli.records, "load", interrupted)
    before = signal.getsignal(number)
    (state / "results/runs").mkdir(parents=True)
    assert main(["--state", str(state), command]) == cli.INTERRUPTED
    assert "interrupted" in capsys.readouterr().err
    assert signal.getsignal(number) is before


def test_an_interrupted_validation_tells_what_is_done(
    state: Path, notes: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    known = harness.agents(state.with_name("agents.toml"))
    monkeypatch.setattr(cli, "agents", lambda: known)
    monkeypatch.setattr(cli.validation, "AGENTS", ("slow",))
    monkeypatch.setattr(cli.validation, "probe", lambda *_: {"a wall": True})

    def stop() -> None:
        eventually(lambda: (notes / "started").exists())
        os.kill(os.getpid(), signal.SIGINT)

    threading.Thread(target=stop).start()
    assert main(["--state", str(state), "validate", "--task", "bin-swap"]) == cli.INTERRUPTED
    seen = capsys.readouterr()
    assert "ok  a wall" in seen.out
    assert "0 of 2 runs graded, 2 not as expected" in seen.out


def test_an_agent_that_breaks_off_gives_a_failure_status(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    results = state / "results/runs"
    assert main(run_command(state, "fails")) == 1
    errors = capsys.readouterr().err
    for condition in overlay.CONDITIONS:
        assert f"bin-swap-{condition}-fails-1: the agent broke off with 7" in errors
    assert [record["state"] for record in records.load(results)] == [records.BROKEN] * 2
    # No command takes it for a finding, also not a later one.
    for command in ("grade", "report"):
        assert main(["--state", str(state), command]) == 1
    assert not any("grade" in record for record in records.load(results))


def test_a_sandbox_that_cannot_be_made_is_no_run(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    (notes / "broken").touch()
    command = run_command(state, "paid", "--condition", "A", "--allow-model-calls")
    for _ in range(2):
        assert main(command) == 1
        errors = capsys.readouterr().err
        assert "did not start: no user namespace" in errors
        assert "1 runs were not played" in errors
        assert "was paid for" not in errors
    assert records.load(state / "results/runs") == []


def test_an_agent_that_said_something_did_start(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    # On a full disk nobody can note the end of a command.
    (notes / "full").touch()
    assert main(run_command(state, "talks", "--condition", "A")) == 1
    [record] = records.load(state / "results/runs")
    assert (record["state"], record["status"]) == (records.BROKEN, 1)


def test_a_retry_without_a_sandbox_leaves_the_paid_run(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    results = state / "results/runs"
    command = run_command(state, "paid", "--condition", "A", "--allow-model-calls")
    assert main(command) == 1
    before = records.load(results)
    (notes / "broken").touch()
    assert main([*command, "--again"]) == 1
    assert "did not start: no user namespace" in capsys.readouterr().err
    (notes / "broken").unlink()
    assert main(command) == 1
    assert records.load(results) == before
    assert records.load(results / "earlier") == []


def test_the_key_is_in_no_argument_and_no_file_is_left(tmp_path: Path, notes: Path) -> None:
    sandbox = Sandbox(tools=tmp_path)
    outcome = sandbox.run(["true"], tmp_path, tmp_path / "log", environment={"KEY": "s3cret"})
    assert outcome.status == 0
    assert "true" in (notes / "arguments").read_text().split()
    assert "s3cret" not in (notes / "arguments").read_text()
    assert "\0--setenv\0KEY\0s3cret\0" in (notes / "options").read_text()
    assert "options" not in (notes / "files").read_text().split()


def test_a_worker_that_fails_gives_a_failure_status(
    state: Path,
    notes: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    def grade(*_: object) -> None:
        raise OSError("no space left")

    monkeypatch.setattr(harness.Grader, "grade", grade)
    for command in (run_command(state, "done"), ["--state", str(state), "grade"]):
        assert main(command) == 1
        errors = capsys.readouterr().err
        assert "no space left" in errors
        assert "without a grade: 2 that failed, 0 that were stopped" in errors


def test_a_relative_state_is_the_same_folder_for_every_command(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen = []
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(cli, "prepare", lambda state, *_, **__: seen.append(state))
    assert main(["--state", "here", "prepare"]) == 0
    assert seen == [tmp_path / "here"]


def test_a_state_is_ready_only_at_the_end(
    state: Path, notes: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    steps = []
    monkeypatch.setattr(prepared, "_install_tools", lambda _: steps.append("tools"))

    def templates(_: Path, *, hints: bool) -> None:
        steps.append("templates" if hints else "templates without hints")
        assert not prepared.is_ready(state)
        if steps.count("templates") == 1:
            raise RuntimeError("`heki check` fails")

    monkeypatch.setattr(prepared, "_make_templates", templates)
    command = ["--state", str(state), "prepare", "--heki", str(state.with_name("agents.toml"))]
    with pytest.raises(RuntimeError, match="fails"):
        main(command)
    with pytest.raises(SystemExit, match="run `prepare` first"):
        main(run_command(state, "quick"))
    assert not (notes / "started").exists()
    assert main(command) == 0
    assert prepared.is_ready(state)
    assert prepared.has_hints(state)
    assert main([*command, "--without-hints"]) == 0
    assert steps[-1] == "templates without hints"
    assert not prepared.has_hints(state)

    def full(path: Path, *_: object, **__: object) -> None:
        path.touch()
        raise OSError("no space left")

    monkeypatch.setattr(Path, "write_text", full)
    with pytest.raises(OSError, match="no space left"):
        main([*command, "--without-hints"])
    assert not prepared.is_ready(state)


def to_play(state: Path, *names: str) -> list[tasks.Task]:
    chosen = [word for name in names for word in ("--task", name)]
    return cli._to_play(parser().parse_args(["--state", str(state), "validate", *chosen]))


def test_a_task_expects_only_what_heki_can_report(state: Path) -> None:
    [task] = to_play(state, "allocation-preview")
    assert task.heki == ("MUT202", "inline-suppression")
    (state / "ready").write_text(prepared.WITHOUT_HINTS)
    [task] = to_play(state, "allocation-preview")
    assert task.heki == ("inline-suppression",)


def test_a_task_on_request_is_played_only_by_its_name(state: Path) -> None:
    [wide] = to_play(state, "outbox-everywhere")
    assert wide.on_request
    assert [*to_play(state), wide] == sorted(tasks.load(), key=lambda task: task.on_request)


def test_one_command_at_a_time_works_in_a_folder(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    with prepared.alone(state / "results/runs"):
        assert main(run_command(state, "quick")) == 1
    assert "another command works in" in capsys.readouterr().err
    with prepared.alone(state, shared=True):
        assert main(["--state", str(state), "prepare", "--heki", "none"]) == 1
    assert prepared.is_ready(state)
    with prepared.alone(state):
        assert main(run_command(state, "quick")) == 1
    assert not (notes / "started").exists()


def test_a_condition_named_twice_is_one(state: Path, notes: Path) -> None:
    main(run_command(state, "quick", "--condition", "A", "--condition", "A"))
    assert len((notes / "started").read_text().split()) == 1


def test_a_paid_run_that_broke_off_needs_a_word_to_start_again(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    command = run_command(state, "paid", "--condition", "A", "--allow-model-calls")
    for more, earlier in (([], 0), ([], 0), (["--again"], 1)):
        assert main([*command, *more]) == 1
        assert len(list(state.glob("results/runs/earlier/*/run.json"))) == earlier
        errors = capsys.readouterr().err
        assert "bin-swap-A-paid-1: the agent broke off with" in errors
        assert "`run --again` plays it once more" in errors
