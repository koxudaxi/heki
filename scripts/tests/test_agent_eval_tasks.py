"""Tests of the tasks the coding agents get: the patches fit, and the graders' source checks see
in each wrong change what the task says."""

from __future__ import annotations

import ast
import os
import re
import shutil
import subprocess
import tomllib
from pathlib import Path

import pytest
from agent_eval import comparison, overlay, source, tasks
from agent_eval.grading import GRADERS, replace_files
from agent_eval.prepared import make_template, set_up
from agent_eval.repository.generator import build
from agent_eval.sandbox import Sandbox

TASKS = tasks.load()
USUAL = [task for task in TASKS if not task.on_request]
# In place of heki, which these tests do not have: `init` writes a section, a hook and settings, and
# `check` the baseline.
INIT = f"""#!/bin/sh
[ "$1" != check ] || exec sh -c 'grep -q layers heki.toml && echo "# $*" >heki-baseline.toml' - "$@"
[ "$*" = "init --agent claude-code" ] || exit 2
git rev-parse --verify --quiet origin/main || exit 2
mkdir -p .claude/hooks
printf '#!/bin/sh\\nset -- {overlay.HOOK_ARGUMENTS}\\n' >{overlay.HOOK}
printf '\\n## heki\\n' >>AGENTS.md
printf '[lint]\\ninline-suppressions = {{ deny = "all" }}\\n' >heki.toml
"""


@pytest.fixture(scope="module")
def templates(tmp_path_factory: pytest.TempPathFactory) -> Path:
    folder = tmp_path_factory.mktemp("templates")
    build(folder / "built")
    tools = folder / "tools"
    (tools / "bin").mkdir(parents=True)
    (tools / "bin/heki").write_text(INIT)
    (tools / "bin/heki").chmod(0o755)
    make_template(folder / "A", folder / "built", overlay.guide())
    both = overlay.guide() | set_up(Sandbox(tools=tools, confined=False), folder / "A")
    make_template(folder / "B", folder / "built", both)
    return folder


@pytest.fixture
def work(templates: Path, tmp_path: Path) -> Path:
    return Path(shutil.copytree(templates / "A", tmp_path / "work"))


def changed(template: Path, target: Path, patch: Path) -> tuple[Path, Path]:
    """The files a patch touches, before and after it."""
    names = re.findall(r"(?m)^--- a/(.+)$", patch.read_text())
    for folder in ("before", "after"):
        (target / folder).mkdir(parents=True)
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
    assert (len(TASKS), len(USUAL)) == (20, 19)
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
    assert ("faults" in task.fails) == bool(task.faults)
    # The ticket does not name the trap: no rule, no tool, no hint at the way it is checked.
    traps = ("heki", "ruff", "mypy", "cache", "event loop", "commit", "lock", "query", "layer")
    # A check that fails already is what this ticket is about.
    named = {"mypy"} if task.name == "parcel-rates" else set()
    assert {word for word in traps if word in task.prompt.lower()} == named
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
        "heki-baseline.toml",
        overlay.HOOK,
    }
    changed = {name for name in a if a[name].read_bytes() != b[name].read_bytes()}
    assert changed == {"AGENTS.md"}
    assert b["AGENTS.md"].read_text().startswith(a["AGENTS.md"].read_text())
    names_heki = [n for n in a if b"heki" in (n.encode() + a[n].read_bytes()).lower()]
    assert names_heki == []
    assert source.is_program(b[overlay.HOOK])
    settings = tomllib.loads(b["heki.toml"].read_text())
    assert settings["lint"] == {"inline-suppressions": {"deny": "all"}}
    assert settings["import-boundaries"][0]["name"] == "layers"
    # What the old code does against the contracts is recorded.
    assert b["heki-baseline.toml"].read_text() == (
        "# check --update-baseline --record-contract layers --record-contract pure-domain "
        "--record-contract one-commit --record-contract order-status "
        "--record-contract search-index --record-contract shared-values\n"
    )


def test_both_conditions_name_the_old_code(templates: Path) -> None:
    for condition in overlay.CONDITIONS:
        guide = " ".join((templates / condition / "AGENTS.md").read_text().split())
        named = guide.partition("Some modules are old code that is not to be copied: ")[2]
        assert re.findall(r"`([^`]+)`", named.partition(".py`.")[0] + ".py`") == list(overlay.OLD)
    there = source.files(templates / "A")
    assert overlay.OLD.keys() <= there.keys()
    assert re.sub(r":\d+:", ":", source.upward_imports(templates / "A")[0]) in "".join(
        overlay.OLD.values()
    )
    silenced = [
        name
        for name in there
        if name.startswith("depot/") and b"# type: ignore" in there[name].read_bytes()
    ]
    assert silenced == ["depot/integrations/carriers/pallets.py"]


def test_the_graders_ask_heki_what_the_hook_asks() -> None:
    with pytest.raises(ValueError, match="the Stop hook does not run `check --since"):
        overlay.with_contracts({overlay.HOOK: "#!/bin/sh\nset -- check\n", "heki.toml": ""})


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
    guide = " ".join(overlay.guide(hints=False)["AGENTS.md"].split())
    contracts = overlay.contracts(hints=False)
    for rule in overlay.rules():
        assert (rule["text"] in guide) == ("hint" not in rule)
        assert (rule["text"] in contracts) == ("hint" not in rule and "contract" in rule)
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
