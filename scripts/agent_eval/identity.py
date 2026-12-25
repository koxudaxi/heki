"""What a run was played and graded with, as digests, so that no result stands for other inputs.

A folder of results holds one measurement. Each of its runs records all of `MEASUREMENT`, also what
only the other condition uses: a run with heki and one without belong together when they come from
the same repository, tickets and heki. `GRADERS` say what judged the run, and with it which traps
count as reported. A grader may change afterwards, for all runs at once.
"""

from __future__ import annotations

import hashlib
from collections.abc import Collection, Iterable, Mapping
from functools import cache
from pathlib import Path

from . import source

# What a run left can be graded only beside these, the ones its agent worked with.
MATERIAL = ("repository", "tickets", "tools", "heki")
MEASUREMENT = (*MATERIAL, "sessions", "sandbox", "limits")
GRADERS = ("harness", "tasks")


class OtherInputsError(Exception):
    """Runs that would stand side by side were not made from the same things."""


def digest(*paths: Path) -> str:
    """One text for the names and the contents of these files and folders."""
    found: dict[str, Path] = {}
    for root in paths:
        files = source.files(root) if root.is_dir() else {"": root}
        found |= {f"{root.name}/{name}": path for name, path in files.items()}
    return digest_of(found)


def digest_of(files: Mapping[str, Path]) -> str:
    total = hashlib.sha256()
    for name, path in files.items():
        stat = path.stat()
        content = _content(path.resolve(), stat.st_size, stat.st_mtime_ns)
        total.update(f"{name}\n{source.is_program(path)}\n{content}\n".encode())
    return total.hexdigest()[:16]


@cache
def _content(path: Path, size: int, changed: int) -> str:
    """The digest of a file, read again when its size or its time of change is another one."""
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def differences(parts: Iterable[Mapping[str, str]], names: Collection[str]) -> list[str]:
    """Those of `names` on which not all of these agree. One that is missing agrees with nothing."""
    parts = list(parts)
    values = {name: {part.get(name) for part in parts} for name in names}
    return [name for name, found in values.items() if len(found) > 1 or None in found]
