"""Tests of `action.yml`: the heki release the GitHub Action runs."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import pytest
import yaml
from helpers import ROOT

ACTION = yaml.safe_load((ROOT / "action.yml").read_text(encoding="utf-8"))
STEP = next(step for step in ACTION["runs"]["steps"] if step["name"] == "Run heki check")


def uvx_arguments(tmp_path: Path, **inputs: str) -> list[str]:
    """The arguments the step passes to `uvx`, with the step's environment set from `inputs`."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    uvx = bin_dir / "uvx"
    uvx.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n', encoding="utf-8")
    uvx.chmod(0o755)
    script = tmp_path / "step.sh"
    script.write_text(STEP["run"], encoding="utf-8")
    environment = {name: "" for name in STEP["env"]} | {"HEKI_ACTION_PATHS": "."} | inputs
    assert set(environment) == set(STEP["env"])
    done = subprocess.run(
        ["bash", "--noprofile", "--norc", "-eo", "pipefail", str(script)],
        cwd=tmp_path,
        env={"PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", **environment},
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.splitlines()


def test_the_step_reads_the_ref_the_workflow_uses_the_action_at() -> None:
    assert STEP["env"]["HEKI_ACTION_REF"] == "${{ github.action_ref }}"
    assert STEP["env"]["HEKI_ACTION_VERSION"] == "${{ inputs.version }}"


@pytest.mark.parametrize(
    ("ref", "package"),
    [
        ("v0.36.0", "heki==0.36.0"),
        ("v1.2.3-rc.1", "heki==1.2.3-rc.1"),
        ("main", "heki"),
        ("v0", "heki"),
        ("3d3c42e5aac5ba805825da76410c181273ba90b1", "heki"),
        ("", "heki"),
    ],
)
def test_a_release_tag_runs_its_release(tmp_path: Path, ref: str, package: str) -> None:
    assert uvx_arguments(tmp_path, HEKI_ACTION_REF=ref) == [package, "check", "."]


def test_the_version_input_wins_over_the_ref(tmp_path: Path) -> None:
    arguments = uvx_arguments(tmp_path, HEKI_ACTION_REF="v0.36.0", HEKI_ACTION_VERSION="0.35.0")
    assert arguments == ["heki==0.35.0", "check", "."]
