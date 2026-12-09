"""Tests of the pure parts of verify_ecosystem_kb.py (run with `pytest tests/sentinel`)."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest

_spec = importlib.util.spec_from_file_location(
    "verify_ecosystem_kb", Path(__file__).with_name("verify_ecosystem_kb.py")
)
assert _spec and _spec.loader
verify = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(verify)


@pytest.mark.parametrize(
    ("requires_dist", "requires_python", "expected"),
    [
        # A marker on a patch version: 3.12.1 and later do not install it.
        (['example-dependency; python_full_version < "3.12.1"'], ">=3.12,<3.13", set()),
        # Requires-Python leaves 3.12.0 out, so the marker never holds on a version it admits.
        (['example-dependency; python_full_version >= "3.12.1"'], ">=3.12.1,<3.13", {"example-dependency"}),
        # A marker that holds from a patch version on does not hold on 3.12.0.
        (['example-dependency; python_full_version >= "3.12.1"'], ">=3.12,<3.13", set()),
        (["Example_Dependency"], ">=3.12", {"example-dependency"}),
        (['example-dependency; python_version >= "3.9"'], ">=3.9", {"example-dependency"}),
        (['example-dependency; python_version >= "3.9"'], ">=3.8", set()),
        (['example-dependency; extra == "x"'], None, set()),
        (['example-dependency; sys_platform != "win32"'], None, set()),
    ],
)
def test_always_required(requires_dist: list[str], requires_python: str | None, expected: set[str]) -> None:
    assert verify.always_required(requires_dist, requires_python) == expected
