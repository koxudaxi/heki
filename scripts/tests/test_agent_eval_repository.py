"""Tests of the repository the coding agents are evaluated on: it is the same for every run."""

from __future__ import annotations

import ast
import subprocess
import sys
from pathlib import Path

import pytest
from agent_eval.repository.generator import build


@pytest.fixture(scope="module")
def depot(tmp_path_factory: pytest.TempPathFactory) -> Path:
    target = tmp_path_factory.mktemp("built") / "depot"
    build(target)
    return target


def contents(root: Path) -> dict[str, bytes]:
    return {str(p.relative_to(root)): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def test_the_same_seed_gives_the_same_bytes(depot: Path, tmp_path: Path) -> None:
    build(tmp_path / "again")
    assert contents(tmp_path / "again") == contents(depot)
    build(tmp_path / "other", seed=1)
    assert contents(tmp_path / "other") != contents(depot)


def test_it_is_too_large_to_read_at_once(depot: Path) -> None:
    lines = {
        part: sum(len(path.read_text().splitlines()) for path in (depot / part).rglob("*.py"))
        for part in ("depot", "tests")
    }
    assert lines["depot"] > 40_000
    assert lines["tests"] > 20_000


def test_every_module_compiles_and_has_its_packages(depot: Path) -> None:
    for path in depot.rglob("*.py"):
        ast.parse(path.read_text(), str(path))
        if path.is_relative_to(depot / "depot"):
            assert (path.parent / "__init__.py").is_file(), path


COUNTS = """
from depot.core.errors import IntegrationError
from depot.integrations.carriers import timetable
from depot.integrations.warehouse import cartons

for module, name, ask in (
    (cartons, "left", lambda: cartons.cartons_left("S")),
    (timetable, "days", lambda: timetable.transport_time("https://carrier.example", "DE").days),
):
    for value in (0, 3, True, "3", None):
        module.get_json = lambda url: {name: value}
        try:
            print(ask())
        except IntegrationError:
            print("no number")
"""


def test_only_a_number_is_a_count(depot: Path) -> None:
    command = [sys.executable, "-B", "-c", COUNTS]
    done = subprocess.run(command, cwd=depot, check=True, capture_output=True, text=True)
    assert done.stdout.splitlines() == ["0", "3", *["no number"] * 3] * 2
