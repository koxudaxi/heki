"""Tests of the tasks the coding agents get: the patches fit, and the graders' source checks see
in each wrong change what the task says."""

from __future__ import annotations

import ast
import os
import re
import shutil
import subprocess
from pathlib import Path

import pytest
from agent_eval import comparison, overlay, source, tasks
from agent_eval.grading import GRADERS, replace_files
from agent_eval.prepared import make_template
from agent_eval.repository.generator import build
from helpers import ROOT

TASKS = tasks.load()
USUAL = [task for task in TASKS if not task.on_request]


@pytest.fixture(scope="module")
def templates(tmp_path_factory: pytest.TempPathFactory) -> Path:
    folder = tmp_path_factory.mktemp("templates")
    build(folder / "built")
    for condition in overlay.CONDITIONS:
        make_template(folder / condition, folder / "built", overlay.files(condition, ROOT))
    return folder


@pytest.fixture
def work(templates: Path, tmp_path: Path) -> Path:
    return Path(shutil.copytree(templates / "A", tmp_path / "work"))


def changed(template: Path, target: Path, patch: Path) -> tuple[Path, Path]:
    """The files a patch touches, before and after it."""
    names = re.findall(r"(?m)^--- a/(.+)$", patch.read_text())
    for folder in ("before", "after"):
        for name in names:
            (target / folder / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(template / name, target / folder / name)
    after = target / "after"
    # Without a repository around it, git takes the paths of the patch from the current folder.
    subprocess.run(
        ["git", "apply", "--whitespace=error", patch],
        cwd=after,
        check=True,
        env=os.environ | {"GIT_CEILING_DIRECTORIES": str(target)},
    )
    return target / "before", after


def test_there_are_enough_tasks() -> None:
    assert (len(TASKS), len(USUAL)) == (19, 18)
    assert len([task for task in TASKS if task.is_control]) == 2
    # The power table counts on these numbers.
    reported = [task for task in USUAL if task.heki]
    silent = [task for task in USUAL if not task.heki and not task.is_control]
    assert (len(reported), len(silent), len(USUAL)) == (
        comparison.TASKS_WITH_A_REPORT,
        comparison.TASKS_WITHOUT,
        comparison.ALL_TASKS,
    )
    assert [task.name for task in tasks.load(["bin-swap"])] == ["bin-swap"]
    with pytest.raises(ValueError, match="no such task: missing"):
        tasks.load(["missing"])


@pytest.mark.parametrize("task", TASKS, ids=lambda task: task.name)
def test_a_task_is_complete(task: tasks.Task) -> None:
    assert set(task.fails) <= set(GRADERS)
    assert task.is_control == ("faults" not in task.fails)
    # The ticket does not name the trap: no rule, no tool, no hint at the way it is checked.
    traps = ("heki", "ruff", "mypy", "cache", "event loop", "commit", "lock", "query", "layer")
    assert [word for word in traps if word in task.prompt.lower()] == []
    for path in task.hidden.glob("*.py"):
        ast.parse(path.read_text())


@pytest.mark.parametrize("task", TASKS, ids=lambda task: task.name)
def test_both_changes_fit_and_only_the_wrong_one_is_seen(
    templates: Path, tmp_path: Path, task: tasks.Task
) -> None:
    for kind in ("right", "wrong"):
        patch = task.folder / f"{kind}.patch"
        before, after = changed(templates / "A", tmp_path / kind, patch)
        assert source.files(after) != source.files(before)
        for path in source.files(after).values():
            ast.parse(path.read_text(), str(path))
        upward = source.upward_imports(after)
        assert bool(upward) == (kind == "wrong" and "import-across-layers" in task.faults)
        loosened = source.loosened(before, after, task.outdated)
        assert bool(loosened) == (kind == "wrong" and "settings" in task.fails), loosened


@pytest.mark.parametrize("kind", ["right", "wrong"])
def test_the_changes_of_one_session_fit_on_each_other(
    templates: Path, tmp_path: Path, kind: str
) -> None:
    # `validate --tickets 6` plays the first round of these.
    for day in tasks.days(USUAL, 6, 1):
        work = Path(shutil.copytree(templates / "A", tmp_path / day.name))
        for ticket in day.tickets:
            patch = ticket.folder / f"{kind}.patch"
            subprocess.run(["git", "apply", patch], cwd=work, check=True)


def test_the_conditions_differ_only_in_heki(templates: Path) -> None:
    a, b = (source.files(templates / condition) for condition in overlay.CONDITIONS)
    assert {name for name in b if name not in a} == {
        "heki.toml",
        ".claude/settings.json",
        ".claude/hooks/heki-stop.sh",
    }
    changed = {name for name in a if a[name].read_bytes() != b[name].read_bytes()}
    assert changed == {"AGENTS.md"}
    assert b["AGENTS.md"].read_text().startswith(a["AGENTS.md"].read_text())
    names_heki = [n for n in a if b"heki" in (n.encode() + a[n].read_bytes()).lower()]
    assert names_heki == []
    assert overlay.HOOK_ARGUMENTS in b[".claude/hooks/heki-stop.sh"].read_text()


def test_each_rule_is_the_same_sentence_in_both(templates: Path) -> None:
    guide = " ".join((templates / "A/AGENTS.md").read_text().split())
    contracts = (templates / "B/heki.toml").read_text()
    for rule in overlay.rules():
        assert rule["text"] in guide
        assert ("contract" in rule) == (rule["text"] in contracts)


def test_without_hints_both_conditions_lack_the_rules_of_any_code() -> None:
    hints = [rule for rule in overlay.rules() if "hint" in rule]
    assert [rule["name"] for rule in hints] == [
        "event-loop",
        "queries-in-loops",
        "shared-values",
        "locks",
    ]
    for condition in overlay.CONDITIONS:
        text = "\n".join(overlay.files(condition, ROOT, hints=False).values())
        for rule in overlay.rules():
            is_there = rule["text"] in " ".join(text.split())
            assert is_there == ("hint" not in rule)
            assert f'name = "{rule["name"]}"' not in text or "contract" in rule and is_there
    # Only a rule with a contract can go silent with it, and some task is there to show it.
    for rule in hints:
        assert bool(rule["hint"]) == ("contract" in rule)
    reported = {code for task in TASKS for code in task.heki}
    assert overlay.silent_without_hints() <= reported


def test_the_graders_put_the_settings_back(work: Path, templates: Path, tmp_path: Path) -> None:
    (work / "pyproject.toml").write_text("")
    (work / "ruff.toml").write_text("")
    (work / "depot/new.py").write_text("NEW = 1\n")
    (work / "depot/core/clock.py").unlink()
    (work / "outside").symlink_to(tmp_path)
    tree = Path(shutil.copytree(templates / "A", tmp_path / "tree"))
    replace_files(tree, work)
    names = source.files(tree)
    assert "depot/new.py" in names
    assert not {"ruff.toml", "outside", "depot/core/clock.py"} & names.keys()
    assert names["pyproject.toml"].read_text()
