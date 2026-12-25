"""Tests of the command line."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from depot.__main__ import main
from depot.core.context import AppContext
from depot.core.db import make_engine, make_session_factory
from depot.models.registry import full_metadata
from tests.builders import Builder


def test_a_request_is_answered(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    url = f"sqlite:///{tmp_path / 'depot.db'}"
    engine = make_engine(url)
    full_metadata().create_all(engine)
    with AppContext(make_session_factory(engine)).unit_of_work() as session:
        shipment = Builder(session).shipment(weights=[1_000])
        path = f"/shipments/{shipment.id}/charge"
    monkeypatch.setenv("DEPOT_DATABASE", url)
    assert main(["GET", path]) == 0
    assert json.loads(capsys.readouterr().out)["cents"] == 420


@pytest.mark.parametrize(
    ("arguments", "status", "text"),
    [
        (["GET", "/shipments/1/charge"], 1, "shipment 1 does not exist"),
        (["GET", "/nowhere"], 1, "no route for GET /nowhere"),
        ([], 2, "python -m depot"),
    ],
)
def test_errors_are_told(
    capsys: pytest.CaptureFixture[str], arguments: list[str], status: int, text: str
) -> None:
    assert main(arguments) == status
    assert text in capsys.readouterr().err
