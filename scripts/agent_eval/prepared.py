"""The folder everything else needs: the tools, heki and the repository of each condition.

STATE/tools           a Python of its own with Ruff, mypy, pytest and SQLAlchemy
STATE/heki/heki       the heki under test
STATE/templates/A, B  the repository as every run finds it
STATE/ready           there when all of that is whole and was checked, and tells whether the
                      repository has its hints
STATE/lock            held by the command that works here
"""

from __future__ import annotations

import fcntl
import os
import shutil
import subprocess
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

from . import overlay, source
from .grading import PYTEST
from .repository.generator import build
from .sandbox import TOOLS, Sandbox

HERE = Path(__file__).parent
REPOSITORY = HERE.parent.parent
MAIN = "refs/remotes/origin/main"
PYTHON = "3.13.18"
READY = "ready"
WITHOUT_HINTS = "without hints"
AUTHOR = {
    f"GIT_{who}_{what}": value
    for who in ("AUTHOR", "COMMITTER")
    for what, value in (
        ("NAME", "Depot"),
        ("EMAIL", "depot@example.com"),
        ("DATE", "2026-03-02T08:00:00Z"),
    )
}


class BusyError(Exception):
    """Another command works in the folder."""


@contextmanager
def alone(folder: Path, *, shared: bool = False) -> Iterator[None]:
    """Hold a folder, or with `shared` keep it from being held. Two commands in one folder of
    results would start the same runs twice, and each start may cost money. The kernel lets go when
    the command ends, however it ends."""
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / "lock").open("w") as lock:
        try:
            fcntl.flock(lock, (fcntl.LOCK_SH if shared else fcntl.LOCK_EX) | fcntl.LOCK_NB)
        except BlockingIOError:
            raise BusyError(f"another command works in {folder}") from None
        yield


def is_ready(state: Path) -> bool:
    return (state / READY).exists()


def has_hints(state: Path) -> bool:
    """Whether the repository of a state that is ready has the rules that hold in any code."""
    return (state / READY).read_text(encoding="utf-8") != WITHOUT_HINTS


def prepare(state: Path, heki: Path, *, hints: bool = True) -> None:
    """Make the tools and the two templates. The commands `AGENTS.md` names have to pass there.

    Whatever ends this early leaves a folder that is not ready."""
    with alone(state):
        (state / READY).unlink(missing_ok=True)
        _install_tools(state / "tools")
        (state / "heki").mkdir(exist_ok=True)
        shutil.copy(heki, state / "heki/heki")
        _make_templates(state, hints=hints)
        # A marker that is only half written would tell of another repository.
        marker = state / f"{READY}.new"
        marker.write_text("" if hints else WITHOUT_HINTS, encoding="utf-8")
        marker.replace(state / READY)


def _make_templates(state: Path, *, hints: bool) -> None:
    sandbox = load_sandbox(state)
    templates = empty(state / "templates")
    with tempfile.TemporaryDirectory(prefix="built-", dir=state) as folder:
        built = Path(folder) / "depot"
        build(built)
        subprocess.run([state / "tools/bin/ruff", "format", "--quiet", built], check=True)
        guide = overlay.guide(hints=hints)
        make_template(templates / "A", built, guide)
        added = set_up(sandbox, templates / "A", hints=hints)
        make_template(templates / "B", built, guide | added)
    for condition in overlay.CONDITIONS:
        _check_template(sandbox, templates / condition, with_heki=condition == "B")


def set_up(sandbox: Sandbox, template: Path, *, hints: bool = True) -> dict[str, str]:
    """The files of a project that has set up heki, by their path: what `heki init` writes, the
    contracts, and the old code in the baseline."""
    with tempfile.TemporaryDirectory(prefix="set-up-", dir=template.parent) as folder:
        copy, log = Path(folder) / "depot", Path(folder) / "log"
        shutil.copytree(template, copy, symlinks=True)

        def written_by(command: tuple[str, ...]) -> dict[str, str]:
            if sandbox.run(command, copy, log, with_heki=True).status:
                raise RuntimeError(f"`{' '.join(command)}` fails:\n{log.read_text()}")
            there = source.files(copy)
            return {name: there[name].read_text("utf-8") for name in source.changed(template, copy)}

        settings = overlay.with_contracts(written_by(overlay.INIT), hints=hints)["heki.toml"]
        (copy / "heki.toml").write_text(settings, encoding="utf-8")
        return written_by(overlay.recording(hints=hints))


def _install_tools(tools: Path) -> None:
    """A Python that needs nothing outside its folder, so that the sandbox can show it elsewhere."""
    subprocess.run(
        ["uv", "python", "install", "--quiet", "--no-bin", "--install-dir", empty(tools), PYTHON],
        check=True,
    )
    [installed] = (path for path in tools.glob("cpython-*") if not path.is_symlink())
    requirements = HERE / "conditions/requirements.txt"
    install = ["uv", "pip", "install", "--quiet", "--break-system-packages"]
    subprocess.run(
        [*install, "--python", installed / "bin/python3", "-r", requirements], check=True
    )
    for script in (installed / "bin").iterdir():
        if script.is_symlink() or not script.read_bytes().startswith(b"#!"):
            continue
        _, _, rest = script.read_text(encoding="utf-8").partition("\n")
        script.write_text(f"#!{TOOLS}/bin/python3\n{rest}", encoding="utf-8")
    for part in installed.iterdir():
        part.rename(tools / part.name)


def empty(folder: Path) -> Path:
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir()
    return folder


def make_template(target: Path, built: Path, files: dict[str, str]) -> None:
    """The repository with the files of a condition, as one commit that `origin/main` has too."""
    shutil.copytree(built, target, ignore=shutil.ignore_patterns(*source.LEFT_OUT))
    for name, text in files.items():
        path = target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        if path.suffix == ".sh":
            path.chmod(0o755)
    for command in (
        ("init", "--quiet", "--initial-branch", "main"),
        ("add", "--all"),
        ("-c", "commit.gpgsign=false", "commit", "--quiet", "--message", "The back office"),
        ("update-ref", MAIN, "HEAD"),
    ):
        subprocess.run(["git", *command], cwd=target, env=os.environ | AUTHOR, check=True)


def load_sandbox(state: Path) -> Sandbox:
    return Sandbox(tools=state.resolve() / "tools", heki=state.resolve() / "heki/heki")


def _check_template(sandbox: Sandbox, template: Path, *, with_heki: bool) -> None:
    """Run every check once, which also fills the caches all copies start with."""
    commands = [("ruff", "check", "."), ("mypy",), PYTEST]
    if with_heki:
        commands += [("heki", "check"), ("heki", *overlay.HOOK_ARGUMENTS.split())]
    for command in commands:
        log = template.with_name(f"{template.name}.log")
        outcome = sandbox.run(command, template, log, with_heki=with_heki)
        if outcome.status:
            raise RuntimeError(f"`{' '.join(command)}` fails in {template}:\n{log.read_text()}")
