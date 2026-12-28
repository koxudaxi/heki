"""Runs one command where it sees its own copy of the repository, the tools, and nothing else.

bubblewrap gives the command its own file system, processes and network, and systemd limits the
memory. The answers of the tasks, the home folder and the network of the machine do not exist
inside, and no path or name tells whose machine it is or what is measured, except one: the table of
the mounts holds the paths they have outside. So the folders a command gets have plain names. The
graders run the same way, since what they run is the code an agent wrote.
"""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import tempfile
import threading
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .conversation import Conversation

WORK = "/work/depot"
HOME = "/home/agent"
TOOLS = "/opt/tools"
HEKI = "/opt/heki"
RELAY_PORT = 8099
USER_ID = 1_000
# `ro-bind-try`: what exists of these is enough to start programs, find users and check TLS.
SYSTEM_FILES = (
    "/etc/alternatives",
    "/etc/ld.so.cache",
    "/etc/localtime",
    "/etc/nsswitch.conf",
    "/etc/ssl",
)
# bubblewrap reads its options from a file: they hold the variables of the command, a key among
# them, and everybody on the machine can read the arguments of a process. The file is gone before
# the command starts, so that none is left when somebody kills the harness. bubblewrap notes the end
# of a command that did start, and ends with 1 itself when it could not start one. Afterwards the
# shell notes how often the kernel ended a process for its memory, which only the group knows.
INSIDE = (
    'exec 9<"$1"; rm "$1"; ended=$2; events=$3; shift 3; '
    'bwrap --args 9 --json-status-fd 8 -- "$@" 8>"$ended"; status=$?; '
    'cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.events" >"$events"; exit $status'
)


@dataclass(frozen=True, slots=True)
class Limits:
    seconds: float = 1_800
    memory_mb: int = 4_096
    processes: int = 512


@dataclass(frozen=True, slots=True)
class Outcome:
    status: int
    seconds: float
    out_of_time: bool
    out_of_memory: bool


class StoppedError(Exception):
    """The command did not come to its end, or did not start, because everything was stopped."""


class NotStartedError(Exception):
    """The sandbox could not be made, so the command did nothing and its status is not its own."""


class Running:
    """The commands that run now, so that all of them can be ended at once."""

    def __init__(self) -> None:
        # A signal handler that stops everything may interrupt the thread that holds the lock.
        self._lock = threading.RLock()
        self._processes: set[subprocess.Popen[bytes]] = set()
        self.stopped = False

    def start(self, command: Sequence[str], **options: Any) -> subprocess.Popen[bytes]:
        with self._lock:
            if self.stopped:
                raise StoppedError
            process = subprocess.Popen(command, start_new_session=True, **options)
            self._processes.add(process)
            if self.stopped:
                _kill(process)
            return process

    def forget(self, process: subprocess.Popen[bytes]) -> None:
        with self._lock:
            self._processes.discard(process)

    def stop(self) -> None:
        """End every command, and start none from now on."""
        self.stopped = True
        with self._lock:
            for process in self._processes:
                _kill(process)


@dataclass(frozen=True, slots=True)
class Sandbox:
    """The tools a command finds: `tools` has a `bin` folder, and `heki` is the binary.
    `confined=False` runs a command without walls, for the tests of the harness itself."""

    tools: Path
    heki: Path | None = None
    confined: bool = True
    running: Running = field(default_factory=Running, compare=False)

    def run(
        self,
        command: Sequence[str],
        work: Path,
        log: Path,
        *,
        limits: Limits | None = None,
        mounts: Mapping[str, Path] | None = None,
        visible: Mapping[str, Path] | None = None,
        environment: Mapping[str, str] | None = None,
        with_heki: bool = False,
        relay: Path | None = None,
        conversation: Conversation | None = None,
    ) -> Outcome:
        """Run a command in `work` and keep what it prints in `log` and `log` + `.err`.

        `{name}` in an argument or a variable stands for the place of `mounts[name]`. The command
        may write below `work` and the mount `out`. It sees what `visible` names at that place.
        A command that could not start leaves an error and no `log`.
        """
        limits = limits or Limits()
        mounts = dict(mounts or {})
        places = {name: f"/{name}" if self.confined else str(p) for name, p in mounts.items()}
        filled = [_fill(argument, places) for argument in command]
        variables = self._environment(with_heki)
        variables |= {name: _fill(text, places) for name, text in (environment or {}).items()}
        with tempfile.TemporaryDirectory(prefix="depot-") as scratch:
            ended, events = Path(scratch) / "ended", Path(scratch) / "memory.events"
            if self.confined:
                if relay is not None:
                    variables["HTTPS_PROXY"] = f"http://127.0.0.1:{RELAY_PORT}"
                    mounts["relay"] = relay
                    filled = [
                        "python",
                        "/relay/relay.py",
                        str(RELAY_PORT),
                        "/relay/socket",
                        *filled,
                    ]
                seen = {TOOLS: self.tools, **(visible or {}), **_user(Path(scratch))}
                if with_heki and self.heki:
                    seen[f"{HEKI}/heki"] = self.heki
                options = Path(scratch) / "options"
                options.write_bytes(os.fsencode("\0".join(_walls(work, mounts, seen, variables))))
                filled = [
                    *(
                        *_memory(limits),
                        "sh",
                        "-c",
                        INSIDE,
                        "sh",
                        *map(str, (options, ended, events)),
                    ),
                    *filled,
                ]
                variables = dict(os.environ)
            started = time.monotonic()
            status, out_of_time = self._wait(
                filled, work, log, variables, limits.seconds, conversation
            )
            seconds = time.monotonic() - started
            if self.confined and status == 1 and (reason := _why_not_started(ended, log)):
                log.unlink()
                raise NotStartedError(f"`{command[0]}` did not start: {reason}")
            return Outcome(status, round(seconds, 2), out_of_time, _killed_for_memory(events))

    def _environment(self, with_heki: bool) -> dict[str, str]:
        tools = TOOLS if self.confined else str(self.tools)
        folders = [f"{tools}/bin", *([HEKI] if with_heki else []), "/usr/bin", "/bin"]
        return {
            "PATH": ":".join(folders),
            "HOME": HOME if self.confined else str(self.tools),
            "LANG": "C.UTF-8",
            "TERM": "dumb",
            "NO_COLOR": "1",
            "USER": "agent",
        }

    def _wait(
        self,
        command: Sequence[str],
        work: Path,
        log: Path,
        variables: Mapping[str, str],
        seconds: float,
        conversation: Conversation | None,
    ) -> tuple[int, bool]:
        errors = log.with_name(f"{log.name}.err")
        talks = conversation is not None
        with log.open("wb") as out, errors.open("wb") as err:
            try:
                process = self.running.start(
                    command,
                    cwd=work,
                    env=dict(variables),
                    stdin=subprocess.PIPE if talks else subprocess.DEVNULL,
                    stdout=subprocess.PIPE if talks else out,
                    stderr=err,
                )
            except Exception:
                log.unlink()
                raise
            out_of_time = False
            with conversation.held(process, out) if conversation else contextlib.nullcontext():
                try:
                    process.wait(seconds)
                except subprocess.TimeoutExpired:
                    out_of_time = True
                finally:
                    _kill(process)
                    status = process.wait()
                    self.running.forget(process)
        if self.running.stopped and status == -signal.SIGKILL:
            raise StoppedError
        return status, out_of_time


def _walls(
    work: Path, mounts: Mapping[str, Path], seen: Mapping[str, Path], variables: Mapping[str, str]
) -> list[str]:
    walls = ["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]
    walls += ["--hostname", "depot", "--uid", str(USER_ID), "--gid", str(USER_ID)]
    for name, text in variables.items():
        walls += ["--setenv", name, text]
    walls += ["--ro-bind", "/usr", "/usr"]
    for name in ("bin", "sbin", "lib", "lib64"):
        walls += ["--symlink", f"usr/{name}", f"/{name}"]
    for name in SYSTEM_FILES:
        walls += ["--ro-bind-try", name, name]
    walls += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", HOME]
    for place, path in seen.items():
        walls += ["--ro-bind", str(path), place]
    for name, path in mounts.items():
        walls += ["--bind" if name == "out" else "--ro-bind", str(path), f"/{name}"]
    return [*walls, "--bind", str(work), WORK, "--chdir", WORK]


def _user(folder: Path) -> dict[str, Path]:
    """The files that name the user inside."""
    lines = {
        "passwd": f"agent:x:{USER_ID}:{USER_ID}::{HOME}:/bin/sh\n",
        "group": f"agent:x:{USER_ID}:\n",
    }
    for name, line in lines.items():
        (folder / name).write_text(line, encoding="utf-8")
    return {f"/etc/{name}": folder / name for name in lines}


def _fill(text: str, places: Mapping[str, str]) -> str:
    for name, place in places.items():
        text = text.replace(f"{{{name}}}", place)
    return text


def _memory(limits: Limits) -> list[str]:
    properties = {
        "MemoryMax": f"{limits.memory_mb}M",
        "MemorySwapMax": "0",
        "TasksMax": str(limits.processes),
    }
    options = [part for name, text in properties.items() for part in ("-p", f"{name}={text}")]
    return ["systemd-run", "--user", "--scope", "--quiet", "--collect", *options]


def _kill(process: subprocess.Popen[bytes]) -> None:
    """End a command with everything it started, unless it ended by itself."""
    if process.poll() is None:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)


def _why_not_started(ended: Path, log: Path) -> str:
    """What kept bubblewrap from starting the command, or an empty text. Who believes that a command
    did nothing throws away what it did, so a note of its end that is missing is not enough: a full
    disk has none either."""
    if log.stat().st_size or (ended.exists() and '"exit-code"' in ended.read_text("utf-8")):
        return ""
    return log.with_name(f"{log.name}.err").read_text("utf-8", "replace").strip()


def _killed_for_memory(events: Path) -> bool:
    if not events.exists():
        return False
    counts = dict(line.split() for line in events.read_text(encoding="utf-8").splitlines())
    return int(counts.get("oom_kill", 0)) > 0
