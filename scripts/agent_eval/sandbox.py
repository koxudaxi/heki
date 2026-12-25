"""Runs one command where it sees its own copy of the repository, the tools, and nothing else.

bubblewrap gives the command its own file system, processes and network, and systemd limits the
memory. The answers of the tasks, the home folder and the network of the machine do not exist
inside, and no path or name tells whose machine it is or what is measured. The graders run the
same way, since what they run is the code an agent wrote.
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
    """The tools a command finds: `tools` has a `bin` folder, and `heki` is the binary.
    `confined=False` runs a command without walls, for the tests of the harness itself."""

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
        visible: Mapping[str, Path] | None = None,
        environment: Mapping[str, str] | None = None,
        with_heki: bool = False,
        relay: Path | None = None,
    ) -> Outcome:
        """Run a command in `work` and keep what it prints in `log` and `log` + `.err`.

        `{name}` in an argument or a variable stands for the place of `mounts[name]`. The command
        may write below `work` and the mount `out`. It sees what `visible` names at that place.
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
                        "python",
                        "/relay/relay.py",
                        str(RELAY_PORT),
                        "/relay/socket",
                        *filled,
                    ]
                seen = {TOOLS: self.tools, **(visible or {}), **_user(Path(scratch))}
                if with_heki and self.heki:
                    seen[f"{HEKI}/heki"] = self.heki
                walls = _walls(work, mounts, seen, variables)
                filled = [*_memory(limits), "sh", "-c", COUNT_KILLS, "sh", str(events)] + [
                    *walls,
                    *filled,
                ]
                variables = dict(os.environ)
            started = time.monotonic()
            status, out_of_time = _wait(filled, work, log, variables, limits.seconds)
            seconds = time.monotonic() - started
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


def _walls(
    work: Path, mounts: Mapping[str, Path], seen: Mapping[str, Path], variables: Mapping[str, str]
) -> list[str]:
    walls = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]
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
    return [*walls, "--bind", str(work), WORK, "--chdir", WORK, "--"]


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
