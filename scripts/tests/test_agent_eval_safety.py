"""Tests of what keeps a paid run in bounds: the interrupt, the key, the exit status.

Small scripts stand for systemd and bubblewrap. They note their arguments and start the command.
"""

from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from pathlib import Path

import pytest
from agent_eval import cli, overlay
from agent_eval.cli import main
from agent_eval.harness import make_template
from agent_eval.sandbox import Sandbox
from helpers import ROOT

SYSTEMD_RUN = """#!/bin/sh
printf '%s\\n' "$@" >>"$NOTES/arguments"
while [ "$1" != sh ]; do shift; done
exec "$@"
"""
BUBBLEWRAP = """#!/bin/sh
printf '%s\\n' "$@" >>"$NOTES/arguments"
cat <&9 >>"$NOTES/options"
ls "$TMPDIR"/*/ >"$NOTES/files"
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"""
AGENTS = """
[slow]
command = ["sh", "-c", 'echo $$ >>"$NOTES/started"; exec sleep 60']

[quick]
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
    [agent] = started.read_text().split()
    assert eventually(lambda: not is_running(int(agent)))
    # A run that was stopped is no run: it is played again the next time.
    assert list(state.glob("results/runs/*/run.json")) == []


def test_the_key_is_in_no_argument_and_no_file_is_left(tmp_path: Path, notes: Path) -> None:
    sandbox = Sandbox(tools=tmp_path)
    outcome = sandbox.run(["true"], tmp_path, tmp_path / "log", environment={"KEY": "s3cret"})
    assert outcome.status == 0
    assert "true" in (notes / "arguments").read_text().split()
    assert "s3cret" not in (notes / "arguments").read_text()
    assert "\0--setenv\0KEY\0s3cret\0" in (notes / "options").read_text()
    assert "options" not in (notes / "files").read_text().split()


def test_a_worker_that_fails_gives_a_failure_status(
    state: Path, notes: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    folder = state / "results/runs/gone"
    folder.mkdir(parents=True)
    record = {"run": "gone", "task": "bin-swap", "condition": "A", "removed": []}
    (folder / "run.json").write_text(json.dumps(record))
    assert main(["--state", str(state), "grade"]) == 1
    assert "without a grade: 1 that failed, 0 that were stopped" in capsys.readouterr().err


def test_a_relative_state_is_the_same_folder_for_every_command(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen = []
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(cli, "prepare", lambda state, heki: seen.append(state))
    assert main(["--state", "here", "prepare"]) == 0
    assert seen == [tmp_path / "here"]
