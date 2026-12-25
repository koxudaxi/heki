"""Runs one command where it sees its own copy of the repository, the tools, and nothing else.

bubblewrap gives the command its own file system, processes and network, and systemd limits the
memory. The answers of the tasks, the home folder and the network of the machine do not exist
inside. The graders run the same way, since what they run is the code an agent wrote.
"""

from __future__ import annotations

import os
import signal
import subprocess
import sys
import tempfile
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

WORK = "/work/depot"
HOME = "/home/agent"
RELAY_PORT = 8099
SYSTEM = ("/usr",)
# `ro-bind-try`: what exists of these is enough to start programs, find users and check TLS.
SYSTEM_FILES = (
    "/etc/alternatives",
    "/etc/group",
    "/etc/ld.so.cache",
    "/etc/localtime",
    "/etc/nsswitch.conf",
    "/etc/passwd",
    "/etc/ssl",
)
# Notes how often the kernel ended a process for its memory, which only the group itself knows.
COUNT_KILLS = (
    'out=$1; shift; "$@"; status=$?; '
    'cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.events" >"$out"; exit $status'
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


@dataclass(frozen=True, slots=True)
class Sandbox:
    """The tools a command finds. `confined=False` runs it without walls, for the tests of the
    harness itself."""

    tools: Path
    heki: Path | None = None
    confined: bool = True

    def run(
        self,
        command: Sequence[str],
        work: Path,
        log: Path,
        *,
        limits: Limits | None = None,
        mounts: Mapping[str, Path] | None = None,
        visible: Sequence[str] = (),
        environment: Mapping[str, str] | None = None,
        with_heki: bool = False,
        relay: Path | None = None,
    ) -> Outcome:
        """Run a command in `work` and keep what it prints in `log` and `log` + `.err`.

        `{name}` in an argument or a variable stands for the place of `mounts[name]`. The command
        may write below `work` and the mount `out`.
        """
        limits = limits or Limits()
        mounts = dict(mounts or {})
        places = {name: f"/{name}" if self.confined else str(p) for name, p in mounts.items()}
        filled = [_fill(argument, places) for argument in command]
        variables = self._environment(with_heki)
        variables |= {name: _fill(text, places) for name, text in (environment or {}).items()}
        with tempfile.TemporaryDirectory(prefix="agent-eval-") as scratch:
            events = Path(scratch) / "memory.events"
            if self.confined:
                if relay is not None:
                    variables["HTTPS_PROXY"] = f"http://127.0.0.1:{RELAY_PORT}"
                    mounts["relay"] = relay
                    filled = [
                        "python", "/relay/relay.py", str(RELAY_PORT), "/relay/socket", *filled
                    ]
                walls = self._walls(work, mounts, visible, variables, with_heki)
                filled = [*_memory(limits), "sh", "-c", COUNT_KILLS, "sh", str(events)] + [
                    *walls, *filled
                ]
                variables = dict(os.environ)
            started = time.monotonic()
            status, out_of_time = _wait(filled, work, log, variables, limits.seconds)
            seconds = time.monotonic() - started
            return Outcome(status, round(seconds, 2), out_of_time, _killed_for_memory(events))

    def _environment(self, with_heki: bool) -> dict[str, str]:
        folders = [str(self.tools / "bin")]
        if with_heki and self.heki:
            folders.append(str(self.heki.parent))
        return {
            "PATH": ":".join([*folders, "/usr/bin", "/bin"]),
            "HOME": HOME if self.confined else str(self.tools),
            "LANG": "C.UTF-8",
            "TERM": "dumb",
            "NO_COLOR": "1",
            "USER": "agent",
        }

    def _walls(
        self,
        work: Path,
        mounts: Mapping[str, Path],
        visible: Sequence[str],
        variables: Mapping[str, str],
        with_heki: bool,
    ) -> list[str]:
        walls = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]
        for name, text in variables.items():
            walls += ["--setenv", name, text]
        for path in SYSTEM:
            walls += ["--ro-bind", path, path]
        for name in ("bin", "sbin", "lib", "lib64"):
            walls += ["--symlink", f"usr/{name}", f"/{name}"]
        for path in SYSTEM_FILES:
            walls += ["--ro-bind-try", path, path]
        walls += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", HOME]
        tools = [str(self.tools), *_interpreter(self.tools), *visible]
        if with_heki and self.heki:
            tools.append(str(self.heki.parent))
        for path in tools:
            walls += ["--ro-bind", path, path]
        for name, path in mounts.items():
            walls += ["--bind" if name == "out" else "--ro-bind", str(path), f"/{name}"]
        return [*walls, "--bind", str(work), WORK, "--chdir", WORK, "--"]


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


def _interpreter(tools: Path) -> list[str]:
    """The folder of the Python the environment was made from, unless the system has it."""
    settings = (tools / "pyvenv.cfg").read_text(encoding="utf-8")
    home = next(line.split("=")[1] for line in settings.splitlines() if line.startswith("home"))
    base = Path(home.strip()).resolve().parent
    return [] if base.is_relative_to("/usr") else [str(base), str(Path(home.strip()).parent)]


def _wait(
    command: Sequence[str], work: Path, log: Path, variables: Mapping[str, str], seconds: float
) -> tuple[int, bool]:
    errors = log.with_name(f"{log.name}.err")
    with log.open("wb") as out, errors.open("wb") as err:
        process = subprocess.Popen(
            command,
            cwd=work,
            env=dict(variables),
            stdin=subprocess.DEVNULL,
            stdout=out,
            stderr=err,
            start_new_session=True,
        )
        try:
            return process.wait(seconds), False
        except subprocess.TimeoutExpired:
            return _end(process), True
        except BaseException:
            _end(process)
            raise


def _end(process: subprocess.Popen[bytes]) -> int:
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        print("the command ended by itself in the last moment", file=sys.stderr)
    return process.wait()


def _killed_for_memory(events: Path) -> bool:
    if not events.exists():
        return False
    counts = dict(line.split() for line in events.read_text(encoding="utf-8").splitlines())
    return int(counts.get("oom_kill", 0)) > 0
