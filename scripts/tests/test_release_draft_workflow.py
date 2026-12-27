"""Tests of `.github/workflows/release-draft.yml`: triggers, write gating, pins, and the trusted checkout."""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
from pathlib import Path
from typing import Any

import pytest
from helpers import ROOT, FakeGitHub, Repository, outputs
from release_draft_common import ANALYZED_LABEL, BREAKING_LABEL

yaml = pytest.importorskip("yaml")

WORKFLOW_PATH = ROOT / ".github/workflows/release-draft.yml"
WRITE_GUARD = "github.ref == 'refs/heads/main' && !inputs.dry_run"
PLANNED = f"{WRITE_GUARD} && steps.plan.outputs.pr_numbers != ''"
WRITE_CONDITIONS = {
    "Create or update the draft release": PLANNED,
    "Label breaking pull requests": f"{WRITE_GUARD} && steps.plan.outputs.breaking_prs != ''",
    "Unlabel pull requests found not breaking": (
        f"{WRITE_GUARD} && steps.plan.outputs.stale_breaking_prs != ''"
    ),
    "Comment the analysis on each pull request": PLANNED,
    "Mark the pull requests analyzed": PLANNED,
}
"""The exact condition of every step that writes: a clause appended with `||` would bypass the guard."""
PINNED = re.compile(r"[\w.-]+/[\w./-]+@[0-9a-f]{40}")


@pytest.fixture(scope="module")
def workflow() -> dict[str, Any]:
    return yaml.safe_load(WORKFLOW_PATH.read_text(encoding="utf-8"))


def all_steps(workflow: dict[str, Any]) -> list[tuple[str, dict[str, Any]]]:
    return [(name, step) for name, job in workflow["jobs"].items() for step in job["steps"]]


def test_triggers(workflow: dict[str, Any]) -> None:
    # PyYAML reads the key `on` as True.
    triggers = workflow[True]
    assert triggers["push"] == {"branches": ["main"]}
    assert "pull_request_target" not in triggers
    inputs = triggers["workflow_dispatch"]["inputs"]
    assert inputs["pr_number"] == {
        "description": "Merged pull request to analyze",
        "type": "string",
        "required": True,
    }
    assert inputs["dry_run"]["type"] == "boolean"
    assert inputs["dry_run"]["default"] is False
    assert workflow["concurrency"]["cancel-in-progress"] is False
    assert workflow["concurrency"]["queue"] == "max"


def step(workflow: dict[str, Any], name: str) -> dict[str, Any]:
    return next(step for _, step in all_steps(workflow) if step.get("name") == name)


def test_every_write_is_skipped_off_main_and_in_a_dry_run(workflow: dict[str, Any]) -> None:
    writes = [
        (job, step["name"])
        for job, step in all_steps(workflow)
        if re.search(r"--method\s+(POST|PATCH|PUT|DELETE)", step.get("run", ""))
    ]
    assert writes == [("update-draft", name) for name in WRITE_CONDITIONS]
    for job, step in all_steps(workflow):
        if (job, step.get("name")) in writes:
            assert step["if"] == WRITE_CONDITIONS[step["name"]], step["name"]
        else:
            assert not re.search(r"\bgh\s+(release|pr|issue|label)\b", step.get("run", "")), (
                step.get("name")
            )


def test_only_the_update_job_may_write(workflow: dict[str, Any]) -> None:
    assert workflow["permissions"] == {}
    permissions = {name: job["permissions"] for name, job in workflow["jobs"].items()}
    assert permissions == {
        "resolve-pr": {"contents": "read", "pull-requests": "read"},
        "analyze": {"contents": "read", "pull-requests": "read"},
        "update-draft": {"contents": "write", "pull-requests": "write"},
    }


def test_a_failed_analysis_stops_neither_the_others_nor_the_draft(
    workflow: dict[str, Any],
) -> None:
    jobs = workflow["jobs"]
    assert jobs["analyze"]["strategy"]["fail-fast"] is False
    assert "continue-on-error" not in WORKFLOW_PATH.read_text(encoding="utf-8")
    # Without a status function in the condition, GitHub skips the job after a failed analysis.
    assert jobs["update-draft"]["if"] == (
        "${{ !cancelled() && needs.resolve-pr.result == 'success' "
        "&& needs.resolve-pr.outputs.pr_numbers != '' }}"
    )
    # Only a validated analysis is uploaded: no step of the job runs after a failure but the report.
    conditions = {step.get("name"): step.get("if", "") for step in jobs["analyze"]["steps"]}
    assert [name for name, condition in conditions.items() if "failure()" in condition] == [
        "Report Claude failure category"
    ]
    assert not re.search(r"always\(\)|cancelled\(\)", " ".join(conditions.values()))


@pytest.mark.parametrize(
    ("dry_run", "missing", "names"),
    [
        ("", "5", "The analysis of #5 failed or was refused, so the draft"),
        ("false", "5 12 7", "The analysis of #5, #12, #7 failed or was refused, so the draft"),
        ("true", "5", "The analysis of #5 failed or was refused, so this dry run"),
    ],
)
def test_the_last_step_fails_and_names_the_missing_pull_requests(
    workflow: dict[str, Any], dry_run: str, missing: str, names: str
) -> None:
    last = workflow["jobs"]["update-draft"]["steps"][-1]
    assert last["if"] == "${{ !cancelled() && steps.plan.outputs.missing_prs != '' }}"
    assert last["env"] == {
        "MISSING_PRS": "${{ steps.plan.outputs.missing_prs }}",
        "DRY_RUN": "${{ inputs.dry_run }}",
    }

    result = subprocess.run(
        ["bash", "-c", last["run"]],
        env={**os.environ, "MISSING_PRS": missing, "DRY_RUN": dry_run},
        capture_output=True,
        check=False,
        text=True,
    )

    assert result.returncode == 1
    assert result.stdout.startswith("::error title=Release Draft::")
    assert names in result.stdout
    # A dry run may analyze a pull request that the draft or a release holds: it claims neither.
    assert ("the draft release" in result.stdout and "Rerun" in result.stdout) == (dry_run != "true")


@pytest.mark.parametrize(
    ("dry_run", "planned"),
    [("", "6"), ("false", "6"), ("true", "5 6")],
    ids=["push", "replay", "dry run"],
)
def test_the_plan_leaves_out_recorded_pull_requests_except_in_a_dry_run(
    workflow: dict[str, Any], tmp_path: Path, dry_run: str, planned: str
) -> None:
    github = FakeGitHub(tmp_path / "fake-gh")
    analyses = tmp_path / "release-draft-analyses"
    analyses.mkdir()
    for number, labels in ((5, [ANALYZED_LABEL]), (6, []), (7, [])):
        github.respond(
            f"/repos/o/r/pulls/{number}", {"number": number, "title": "A change", "labels": labels}
        )
        github.respond(f"/repos/o/r/issues/{number}/comments?per_page=100", [])
    for number in (5, 6):
        analysis = {
            "has_breaking_changes": False,
            "breaking_changes_content": "",
            "experimental_changes_content": "",
            "reasoning": "Nothing changes.",
        }
        (analyses / f"analysis-{number}.json").write_text(json.dumps(analysis), encoding="utf-8")
    release = {"id": 1, "tag_name": "v0.1.0", "draft": False, "prerelease": False, "body": ""}
    github.respond("/repos/o/r/releases?per_page=100", [release])
    output = tmp_path / "output"

    result = subprocess.run(
        ["bash", "-c", step(workflow, "Plan the draft release")["run"]],
        cwd=ROOT,
        env={
            **github.environment(),
            "GITHUB_REPOSITORY": "o/r",
            "GITHUB_OUTPUT": str(output),
            "RUNNER_TEMP": str(tmp_path),
            "PR_NUMBERS": "5 6 7",
            "DRY_RUN": dry_run,
        },
        capture_output=True,
        check=False,
        text=True,
    )

    assert result.returncode == 0, result.stderr
    values = outputs(output)
    assert (values["pr_numbers"], values["missing_prs"]) == (planned, "7")


def test_labels_match_the_scripts(workflow: dict[str, Any]) -> None:
    steps = {step["name"]: step for _, step in all_steps(workflow)}
    assert f"'labels[]={BREAKING_LABEL}'" in steps["Label breaking pull requests"]["run"]
    assert (
        f'/labels/{BREAKING_LABEL}" --silent'
        in steps["Unlabel pull requests found not breaking"]["run"]
    )
    assert f"'labels[]={ANALYZED_LABEL}'" in steps["Mark the pull requests analyzed"]["run"]


def test_an_earlier_analysis_comment_is_updated(workflow: dict[str, Any], tmp_path: Path) -> None:
    plan = tmp_path / "plan"
    plan.mkdir()
    for number, comment_id in (("5", "77"), ("6", "")):
        (plan / f"comment-{number}.json").write_text('{"body": "x"}\n', encoding="utf-8")
        (plan / f"comment-{number}.id").write_text(f"{comment_id}\n", encoding="utf-8")
    github = FakeGitHub(tmp_path / "fake-gh")
    github.respond("/repos/o/r/issues/comments/77", {})
    github.respond("/repos/o/r/issues/6/comments", {})

    result = subprocess.run(
        ["bash", "-c", step(workflow, "Comment the analysis on each pull request")["run"]],
        env={
            **github.environment(),
            "GITHUB_REPOSITORY": "o/r",
            "PR_NUMBERS": "5 6",
            "PLAN_DIR": str(plan),
        },
        capture_output=True,
        check=False,
        text=True,
    )

    assert result.returncode == 0, result.stderr
    assert github.requests() == ["/repos/o/r/issues/comments/77", "/repos/o/r/issues/6/comments"]


def test_every_action_is_pinned_by_commit(workflow: dict[str, Any]) -> None:
    uses = [step["uses"] for _, step in all_steps(workflow) if "uses" in step]
    assert uses and all(PINNED.fullmatch(use) for use in uses), uses


def test_the_token_reaches_only_the_claude_step(workflow: dict[str, Any]) -> None:
    text = WORKFLOW_PATH.read_text(encoding="utf-8")
    assert text.count("secrets.") == 1
    claude = next(step for _, step in all_steps(workflow) if step.get("id") == "claude")
    assert claude["with"]["claude_code_oauth_token"] == "${{ secrets.CLAUDE_CODE_OAUTH_TOKEN }}"
    assert claude["uses"].startswith("anthropics/claude-code-action/base-action@")
    assert claude["with"]["show_full_output"] is False


def test_claude_can_only_read_the_prepared_artifacts(workflow: dict[str, Any]) -> None:
    claude = next(step for _, step in all_steps(workflow) if step.get("id") == "claude")
    arguments = shlex.split(claude["with"]["claude_args"])
    option = {
        arguments[i]: arguments[i + 1]
        for i in range(0, len(arguments) - 1)
        if arguments[i].startswith("--")
    }
    assert option["--model"] == "claude-opus-5-5"
    assert option["--tools"] == "Read"
    assert option["--allowedTools"] == "Read(/${{ steps.pr-diff.outputs.claude_working_dir }}/**)"
    assert option["--permission-mode"] == "dontAsk"
    assert option["--setting-sources"] == "user"


def test_every_job_checks_out_and_verifies_the_workflow_commit(workflow: dict[str, Any]) -> None:
    verifications = set()
    for name, job in workflow["jobs"].items():
        checkout, verify = job["steps"][0], job["steps"][1]
        assert checkout["uses"].startswith("actions/checkout@"), name
        assert checkout["with"]["persist-credentials"] is False, name
        assert "ref" not in checkout["with"], name
        assert verify["name"] == "Verify trusted checkout", name
        assert verify["env"] == {"TRUSTED_SHA": "${{ github.workflow_sha }}"}, name
        verifications.add(verify["run"])
    assert len(verifications) == 1, "every job runs the same verification"


def test_untrusted_values_reach_scripts_only_through_the_environment(
    workflow: dict[str, Any],
) -> None:
    for _, step in all_steps(workflow):
        expressions = re.findall(r"\$\{\{(.*?)\}\}", step.get("run", ""))
        assert expressions == [], (step["name"], expressions)


@pytest.mark.parametrize(
    ("case", "expected"),
    [("workflow", 0), ("other", 1), ("missing", 1), ("not a repository", 1)],
)
def test_the_verification_rejects_other_commits(
    tmp_path: Path, workflow: dict[str, Any], case: str, expected: int
) -> None:
    repository = Repository(tmp_path / "repository")
    other = repository.commit("other")
    head = repository.commit("workflow")
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    trusted, cwd = {
        "workflow": (head, repository.path),
        "other": (other, repository.path),
        "missing": ("", repository.path),
        "not a repository": (head, elsewhere),
    }[case]
    step = workflow["jobs"]["analyze"]["steps"][1]

    result = subprocess.run(
        ["bash", "-c", step["run"]],
        cwd=cwd,
        env={**os.environ, "TRUSTED_SHA": trusted, "GIT_CEILING_DIRECTORIES": str(tmp_path)},
        capture_output=True,
        check=False,
        text=True,
    )

    assert result.returncode == expected, result.stderr
