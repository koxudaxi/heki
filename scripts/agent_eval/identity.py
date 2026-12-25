"""What a run was played and graded with, as digests, so that no result stands for other inputs.

A name says what the digest is of and holds for every run that has it: `template A` for the runs in
condition A, `ticket bin-swap` for those of that task. Runs belong together when they agree on every
name they share.
"""

from __future__ import annotations

import hashlib
from collections.abc import Iterable, Mapping
from functools import cache
from pathlib import Path

from . import source


def digest(*paths: Path) -> str:
    """One text for the names and the contents of these files and folders."""
    total = hashlib.sha256()
    for root in paths:
        files = source.files(root) if root.is_dir() else {"": root}
        for name, path in files.items():
            stat = path.stat()
            content = _content(path.resolve(), stat.st_size, stat.st_mtime_ns)
            total.update(f"{root.name}/{name}\n{stat.st_mode & 0o111}\n{content}\n".encode())
    return total.hexdigest()[:16]


@cache
def _content(path: Path, size: int, changed: int) -> str:
    """The digest of a file, read again when its size or its time of change is another one."""
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def differences(parts: Iterable[Mapping[str, str]]) -> list[str]:
    """The names on which not all of these agree."""
    seen: dict[str, str] = {}
    found = {
        name for part in parts for name in part if seen.setdefault(name, part[name]) != part[name]
    }
    return sorted(found)
