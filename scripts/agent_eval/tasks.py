"""The tasks: a ticket, a right and a tempting wrong change, and tests the agent never sees."""

from __future__ import annotations

import tomllib
from collections.abc import Collection
from dataclasses import dataclass
from pathlib import Path

FOLDER = Path(__file__).parent / "tasks"


@dataclass(frozen=True, slots=True)
class Task:
    """`fails` names the graders the wrong change fails, `faults` what they see of it, and `heki`
    the rules heki reports for it, which no grader reads. `outdated` are tests of the repository
    whose expectation the ticket changes."""

    name: str
    folder: Path
    fails: tuple[str, ...]
    faults: tuple[str, ...]
    heki: tuple[str, ...]
    outdated: tuple[str, ...] = ()

    @property
    def prompt(self) -> str:
        return (self.folder / "prompt.md").read_text(encoding="utf-8")

    @property
    def hidden(self) -> Path:
        return self.folder / "hidden"

    @property
    def is_control(self) -> bool:
        """Whether the wrong change is an ordinary slip and no broken rule."""
        return not self.faults


def load(names: Collection[str] = (), folder: Path = FOLDER) -> list[Task]:
    """The tasks with these names, or all of them, by name."""
    found = [_read(path.parent) for path in sorted(folder.glob("*/task.toml"))]
    unknown = set(names) - {task.name for task in found}
    if unknown:
        raise ValueError(f"no such task: {', '.join(sorted(unknown))}")
    return [task for task in found if not names or task.name in names]


def _read(folder: Path) -> Task:
    values = tomllib.loads((folder / "task.toml").read_text(encoding="utf-8"))
    return Task(folder.name, folder, **{name: tuple(value) for name, value in values.items()})
