"""Tests of `action.yml`: the heki release the GitHub Action runs, and the commit it compares with."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import pytest
import yaml
from helpers import ROOT

ACTION = yaml.safe_load((ROOT / "action.yml").read_text(encoding="utf-8"))
STEP = next(step for step in ACTION["runs"]["steps"] if step["name"] == "Run heki check")


def uvx_arguments(tmp_path: Path, checkout: Path | None = None, **inputs: str) -> list[str]:
    """The arguments the step passes to `uvx` in `checkout`, with the step's environment set from
    `inputs`."""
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
        cwd=checkout or tmp_path,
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


NO_COMMIT = "0" * 40
"""`github.event.before` of a push that creates a branch or a tag."""


def git(directory: Path, *arguments: str) -> str:
    identity = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
    done = subprocess.run(
        ["git", *identity, *arguments], cwd=directory, capture_output=True, text=True, check=True
    )
    return done.stdout.strip()


@pytest.fixture
def origin(tmp_path: Path) -> Path:
    """A repository of two commits that serves a commit by its id, as GitHub does."""
    origin = tmp_path / "origin"
    origin.mkdir()
    git(origin, "init", "-q", "-b", "main")
    git(origin, "config", "uploadpack.allowReachableSHA1InWant", "true")
    git(origin, "commit", "-q", "--allow-empty", "-m", "one")
    git(origin, "commit", "-q", "--allow-empty", "-m", "two")
    return origin


@pytest.mark.parametrize("depth", [["--depth=1"], []])
def test_a_push_compares_with_the_commit_before_it(
    tmp_path: Path, origin: Path, depth: list[str]
) -> None:
    before = git(origin, "rev-parse", "HEAD~1")
    git(tmp_path, "clone", "-q", *depth, origin.as_uri(), "checkout")
    checkout = tmp_path / "checkout"
    arguments = uvx_arguments(tmp_path, checkout, HEKI_PUSH_BEFORE=before)
    assert arguments == ["heki", "check", "--since", before, "."]
    # The fetch of the one commit leaves a full checkout full.
    assert git(checkout, "rev-parse", "--is-shallow-repository") == ("true" if depth else "false")


@pytest.mark.parametrize("before", [NO_COMMIT, "1" * 40])
def test_a_push_without_a_commit_before_it_checks_the_whole_project(
    tmp_path: Path, origin: Path, before: str
) -> None:
    git(tmp_path, "clone", "-q", origin.as_uri(), "checkout")
    arguments = uvx_arguments(tmp_path, tmp_path / "checkout", HEKI_PUSH_BEFORE=before)
    assert arguments == ["heki", "check", "."]


def test_the_since_input_and_a_pull_request_win_over_the_commit_before(
    tmp_path: Path, origin: Path
) -> None:
    base, before = git(origin, "rev-parse", "HEAD"), git(origin, "rev-parse", "HEAD~1")
    for case, inputs, since in [
        ("none", {"HEKI_ACTION_SINCE": "none"}, []),
        ("given", {"HEKI_ACTION_SINCE": "main"}, ["--since", "main"]),
        ("base", {"HEKI_PR_BASE_SHA": base}, ["--since", base]),
    ]:
        directory = tmp_path / case
        directory.mkdir()
        arguments = uvx_arguments(directory, origin, HEKI_PUSH_BEFORE=before, **inputs)
        assert arguments == ["heki", "check", *since, "."]
