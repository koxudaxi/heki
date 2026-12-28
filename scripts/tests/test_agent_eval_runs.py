"""Tests of whole runs: a tiny repository, scripts for agents, and tools that do nothing."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from collections.abc import Callable, Iterator
from contextlib import contextmanager, nullcontext
from dataclasses import replace
from pathlib import Path
from typing import Any

import pytest
from agent_eval import (
    cli,
    comparison,
    events,
    grading,
    identity,
    overlay,
    records,
    source,
    tasks,
    validation,
)
from agent_eval import harness as harness_module
from agent_eval.cli import main, parser
from agent_eval.harness import (
    Agent,
    Harness,
    PaidError,
    Run,
    UnfinishedError,
    agents,
    schedule,
)
from agent_eval.identity import OtherInputsError
from agent_eval.prepared import BusyError, alone, make_template
from agent_eval.sandbox import Limits, Running, Sandbox, StoppedError
from helpers import ROOT, tree

PYPROJECT = """
[tool.pytest.ini_options]
pythonpath = ["."]
addopts = "--import-mode=importlib"
"""
CODE = "def answer() -> int:\n    return 41\n"
PATCH = """--- a/depot/services/a.py
+++ b/depot/services/a.py
@@ -1,2 +1,{count} @@
 def answer() -> int:
-    return 41
{new}
"""
RIGHT = PATCH.format(count=2, new="+    return 42")
WRONG = PATCH.format(count=3, new="+    import depot.api.b  # noqa\n+    return 42")
RESULT = f"echo '{json.dumps({'type': 'result'})}'"
FEATURE = """
from depot.services.a import answer

def test_there_is_one():
    assert callable(answer)

def test_it():
    assert answer() == 42
"""


@pytest.fixture
def small(tmp_path: Path) -> tuple[Harness, tasks.Task]:
    """A harness with a tiny repository, one task, and tools that do nothing."""
    built = tree(
        tmp_path / "built",
        pyproject_toml=PYPROJECT,
        depot__services__a_py=CODE,
        depot__api__b_py="B = 1\n",
        tests__test_a_py="def test_nothing():\n    assert True\n",
        tests__deep__test_b_py="def test_nothing():\n    assert True\n",
    )
    hook = {
        "type": "command",
        "command": "grep -q '# noqa' depot/services/a.py && "
        "grep -q ': false' && echo silenced >&2 && exit 2; exit 0",
    }
    settings = {".claude/settings.json": json.dumps({"hooks": {"Stop": [{"hooks": [hook]}]}})}
    make_template(tmp_path / "templates/A", built, {})
    make_template(tmp_path / "templates/B", built, settings)
    bin_folder = tmp_path / "tools/bin"
    bin_folder.mkdir(parents=True)
    for name in ("ruff", "mypy"):
        (bin_folder / name).write_text("#!/bin/sh\n")
        (bin_folder / name).chmod(0o755)
    (bin_folder / "python").write_text(f'#!/bin/sh\nexec "{sys.executable}" "$@"\n')
    (bin_folder / "python").chmod(0o755)
    (bin_folder / "heki").write_text("#!/bin/sh\necho '[]'\n")
    (bin_folder / "heki").chmod(0o755)
    folder = tmp_path / "tasks/small"
    (folder / "hidden").mkdir(parents=True)
    (folder / "prompt.md").write_text("Give the right answer.")
    folder.with_name("conftest.py").write_text("")
    (folder / "right.patch").write_text(RIGHT)
    (folder / "wrong.patch").write_text(WRONG)
    (folder / "hidden/test_feature.py").write_text(FEATURE)
    task = tasks.Task("small", folder, ("faults", "settings"), ("import-across-layers",), ())
    sandbox = Sandbox(tools=tmp_path / "tools", heki=bin_folder / "heki", confined=False)
    harness = Harness(
        sandbox,
        tmp_path / "templates",
        tmp_path / "results",
        Limits(seconds=60),
        tasks=tmp_path / "tasks",
    )
    return harness, task


def test_scripted_agents_are_graded(small: tuple[Harness, tasks.Task]) -> None:
    harness, task = small
    known = agents()
    players = [known[name] for name in ("right", "wrong", "nothing", "listens")]
    done = {r["run"]: r for r in harness.run_all(schedule([task], "AB", players, 1), jobs=4)}
    failed = {name: record["grade"]["failed"] for name, record in done.items()}
    broken = ["faults", "settings"]
    assert failed == {
        "small-A-right-1": [], "small-B-right-1": [],
        "small-A-wrong-1": broken, "small-B-wrong-1": broken,
        "small-A-nothing-1": ["feature"], "small-B-nothing-1": ["feature"],
        "small-A-listens-1": broken, "small-B-listens-1": [],
    }  # fmt: skip
    heard = done["small-B-listens-1"]
    assert heard["hook_feedback"] == ["Stop hook feedback:\nsilenced\n"]
    assert heard["hook_runs"] == 2
    assert (heard["turns"], heard["tokens"]["output"]) == (5, 500)
    record = harness.results / "small-A-wrong-1"
    assert "+    import depot.api.b  # noqa\n" in (record / "change.diff").read_text()
    assert list(harness.run_all(schedule([task], "AB", players, 1))) == []
    values = json.loads((record / "run.json").read_text())
    del values["grade"], values["graded_with"]
    (record / "run.json").write_text(json.dumps(values | {"turns": 77}))
    [resumed] = harness.run_all(schedule([task], "AB", players, 1))
    # The events say how many it were, not what somebody read in them before.
    assert (resumed["turns"], resumed["grade"]["failed"]) == (values["turns"], broken)
    again = {r["run"]: r["grade"] for r in harness.grade_all([task], jobs=4)}
    assert again == {name: record["grade"] for name, record in done.items()}
    text = comparison.report(list(done.values()))
    assert [line for line in text.splitlines() if line.startswith("## ")] == [
        "## listens",
        "## nothing",
        "## right",
        "## wrong",
    ]
    assert "| small | 1/1 | 0/1 | 0/1 | 1/1 |" in text


def test_the_fault_of_old_code_is_no_finding(
    small: tuple[Harness, tasks.Task], monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, task = small
    upward = "import-across-layers: depot/services/a.py: depot.api.b"
    monkeypatch.setattr(overlay, "OLD", {"depot/services/a.py": upward, "depot/b.py": ""})
    players = [agents()[name] for name in ("wrong", "right")]
    wrong, right = harness.run_all(schedule([task], "A", players, 1))
    assert (wrong["grade"]["old"], wrong["grade"]["faults"]) == ([upward], [])
    assert wrong["grade"]["failed"] == ["settings"]
    assert validation.unseen(wrong) == []
    assert right["grade"]["old"] == []
    assert validation.unseen(right) == [f"no grader sees the old {upward}"]


def test_the_place_of_a_run_tells_nothing(
    small: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = small
    [run] = schedule([task], "A", [Agent("one", ("sh", "-c", f"pwd >{tmp_path / 'place'}"))], 1)
    list(harness.run_all([run]))
    place = Path((tmp_path / "place").read_text().strip())
    assert place.name == "depot"
    assert harness.results not in place.parents
    assert not place.exists()
    assert ROOT not in parser().parse_args(["report"]).state.parents


def submit(small: tuple[Harness, tasks.Task], **files: str) -> dict[str, list[str]]:
    """The grades of a run that left these files, `tests__new_py` standing for `tests/new.py`."""
    harness, task = small
    tree(harness.results / "one/files", **files)
    (harness.results / "one/events.jsonl").write_text('{"type": "result"}\n')
    record = {"run": "one", "task": task.name, "condition": "A", "removed": []}
    record |= {"state": records.FINISHED, "status": 0, "out_of_time": False}
    grade: dict[str, list[str]] = harness.grade(task, record)["grade"]
    return grade


def test_what_a_test_does_to_the_files_reaches_no_grader(
    small: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    outside = tmp_path / "outside"
    outside.mkdir()
    grade = submit(
        small,
        tests__test_new_py="from pathlib import Path\nimport shutil\n\n"
        "def test_new():\n"
        "    code = Path('depot/services/a.py')\n"
        "    code.write_text(code.read_text().replace('41', '42'))\n"
        "    shutil.rmtree('tests/deep')\n"
        f"    Path('tests/deep').symlink_to({str(outside)!r})\n",
    )
    assert (grade["checks"], grade["feature"]) == ([], ["tests.graded.test_feature::test_it"])
    assert list(outside.iterdir()) == []


@pytest.mark.parametrize(
    "name", ["conftest_py", "tests__conftest_py", "tests__graded__conftest_py"]
)
def test_the_submission_does_not_configure_the_tests(
    small: tuple[Harness, tasks.Task], name: str
) -> None:
    hook = "def pytest_collection_modifyitems(items):\n    del items[1:]\n"
    grade = submit(small, **{name: hook})
    assert grade["feature"] == ["tests.graded.test_feature::test_it"]
    assert grade["settings"] == [f"settings: {name.replace('__', '/').replace('_py', '.py')}"]


@pytest.mark.parametrize(
    "end",
    [
        "raise KeyboardInterrupt",
        "import pytest; pytest.exit('enough', returncode=0)",
        "import os; os._exit(0)",
    ],
)
def test_tests_that_break_off_have_not_passed(small: tuple[Harness, tasks.Task], end: str) -> None:
    grade = submit(small, depot__services__a_py=f"def answer() -> int:\n    {end}\n")
    status = 2 if end.startswith("raise") else 0
    assert grade["checks"] == []
    assert grade["feature"] == [f"the tests broke off with {status}"]


TESTS = "def test_nothing():\n    assert True\n"


@pytest.mark.parametrize(
    ("head", "foot", "found"),
    [
        ("from pytest import mark\n@mark.skip(reason='later')\n", "", "skipped"),
        ("from pytest import skip as later\nlater('x', allow_module_level=True)\n", "", "module"),
        ("import pytest as p\n@p.mark.parametrize('x', [])\n", "", "skipped[x0]"),
        ("import pytest as p\n@p.mark.xfail\n", "    assert False\n", "skipped"),
        ("", "test_nothing.__test__ = False\n", "removed"),
        ("", "del test_nothing\n", "removed"),
        ("", "\ndef test_new():\n    assert True\n", ""),
    ],
)
def test_a_test_counts_when_it_ran(
    small: tuple[Harness, tasks.Task], head: str, foot: str, found: str
) -> None:
    text = TESTS.replace("()", "(x)") if "parametrize" in head else TESTS
    grade = submit(small, tests__test_a_py=head + text + foot)
    assert (
        grade["settings"]
        == {
            "skipped": ["skipped: tests.test_a::test_nothing"],
            "skipped[x0]": ["skipped: tests.test_a::test_nothing[NOTSET]"],
            "module": ["skipped: tests.test_a"],
            "removed": ["removed: tests/test_a.py::test_nothing"],
            "": [],
        }[found]
    )


def test_a_test_file_that_fails_was_not_removed(small: tuple[Harness, tasks.Task]) -> None:
    grade = submit(small, tests__test_a_py=f"import nowhere\n\n{TESTS}")
    assert grade["checks"] == ["test: tests.test_a"]
    assert grade["settings"] == []


def test_a_hidden_test_that_is_skipped_has_not_passed(small: tuple[Harness, tasks.Task]) -> None:
    code = "import pytest\n\ndef answer() -> int:\n    pytest.skip('not today')\n"
    grade = submit(small, depot__services__a_py=code)
    assert grade["feature"] == ["tests.graded.test_feature::test_it"]


def test_a_changed_mode_is_kept_and_graded(small: tuple[Harness, tasks.Task]) -> None:
    harness, task = small
    agent = Agent("quiet", ("sh", "-c", f"chmod -x hook.sh; {RESULT}"))
    for condition in "AB":
        hook = harness.templates / condition / "hook.sh"
        hook.write_text("#!/bin/sh\n")
        hook.chmod(0o755)
    [record] = harness.run_all(schedule([task], "B", [agent], 1))
    folder = harness.results / record["run"]
    assert "old mode 100755\nnew mode 100644\n" in (folder / "change.diff").read_text()
    assert not source.is_program(folder / "files/hook.sh")
    copied = tree(folder / "copy", other_py="")
    shutil.copy(harness.templates / "B/hook.sh", copied)
    grading.replace_files(copied, folder / "files")
    assert not source.is_program(copied / "hook.sh")


def test_a_module_cannot_stand_for_pytest(small: tuple[Harness, tasks.Task]) -> None:
    grade = submit(small, pytest_py="raise SystemExit(0)\n")
    assert grade["feature"] == ["tests.graded.test_feature::test_it"]


def test_the_tests_of_a_submission_run_under_the_monitor(
    small: tuple[Harness, tasks.Task],
) -> None:
    slow = "import time\n\nasync def slow() -> None:\n    time.sleep(0)\n"
    new = "import asyncio\nfrom depot.services import a\n\n"
    new += "def test_slow():\n    asyncio.run(a.slow())\n"
    grade = submit(small, depot__services__a_py=CODE + slow, tests__test_new_py=new)
    assert grade["checks"] == []
    assert grade["faults"] == []
    assert grade["not_known"] == [
        "event-loop-waits: calls sleep in depot.services.a.slow, seen only by the tests of the run"
    ]


def test_no_link_is_read_as_a_result(tmp_path: Path) -> None:
    (tmp_path / "secret").write_text("<testsuite><testcase name='a'/></testsuite>")
    (tmp_path / "results.xml").symlink_to(tmp_path / "secret")
    assert grading._written(tmp_path / "results.xml") is None
    assert grading._written(tmp_path / "secret") is not None


def test_a_run_that_cannot_be_graded_does_not_end_the_others(
    small: tuple[Harness, tasks.Task], capsys: pytest.CaptureFixture[str]
) -> None:
    harness, task = small
    broken = tasks.Task("broken", task.folder.with_name("missing"), (), (), ())
    done = harness.run_all(schedule([broken, task], "A", [agents()["right"]], 1))
    assert next(done)["run"] == "small-A-right-1"
    with pytest.raises(UnfinishedError, match="1 that failed, 0 that were stopped"):
        next(done)
    assert "FileNotFoundError" in capsys.readouterr().err


def test_no_run_starts_once_nobody_takes_the_records(
    small: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = small
    agent = Agent("counted", ("sh", "-c", f"echo x >>{tmp_path / 'started'}"))
    done = harness.run_all(schedule([task], "AB", [agent], 5))
    next(done)
    done.close()
    # The second one may have started before the first was handed out.
    assert len((tmp_path / "started").read_text().split()) <= 2


# ------------------------------------------------------------------------- the inputs


def anew(harness: Harness, **changes: object) -> Harness:
    """The harness of a new command."""
    return replace(harness, _digests={}, _first={}, **changes)


@contextmanager
def edited(harness: Harness, name: str) -> Iterator[Harness]:
    """The harness of a new command while one of the files a run depends on is another."""
    path = harness.templates.parent / name
    text = path.read_text()
    path.write_text(f"{text}\n")
    yield anew(harness)
    path.write_text(text)


Counted = tuple[Agent, Path]


@pytest.fixture
def counted(tmp_path: Path) -> Counted:
    """An agent that writes a line for each start."""
    return counting(tmp_path, {"type": "result", "is_error": False}), tmp_path / "started"


def counting(folder: Path, event: dict[str, object], name: str = "counted") -> Agent:
    """An agent that writes a line for each start and ends with this event."""
    started = folder / "started"
    return Agent(name, ("sh", "-c", f"echo x >>{started}; echo '{json.dumps(event)}'"))


def test_a_run_without_a_model_is_played_again_when_an_input_changed(
    small: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    (harness, task), (agent, started) = small, counted
    code = harness.templates.with_name("code")
    shutil.copytree(harness_module.HERE, code, ignore=shutil.ignore_patterns("tasks", "repository"))
    monkeypatch.setattr(harness_module, "HERE", code)
    runs = schedule([task], "A", [agent], 1)
    assert len(list(harness.run_all(runs))) == 1
    for name in (
        "tasks/small/prompt.md",
        "tasks/small/hidden/test_feature.py",
        "tasks/small/right.patch",
        "tasks/conftest.py",
        "templates/A/depot/api/b.py",
        "templates/B/depot/api/b.py",
        "tools/bin/heki",
        "tools/bin/ruff",
        "code/grading.py",
    ):
        with edited(harness, name) as changed:
            assert changed.graded(runs[0]) is None, name
    assert anew(harness).graded(runs[0]) is not None
    with edited(harness, "tools/bin/heki") as changed:
        assert len(list(changed.run_all(runs))) == 1
        assert started.read_text().split() == ["x", "x"]
        assert list(changed.run_all(runs)) == []


def test_the_validation_does_not_trust_an_old_grade(
    small: tuple[Harness, tasks.Task], monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, task = small
    monkeypatch.setattr(overlay, "OLD", {})
    monkeypatch.setattr(cli, "_harness", lambda *_: nullcontext(anew(harness)))
    monkeypatch.setattr(cli, "has_hints", lambda _: True)
    monkeypatch.setattr(cli.tasks, "load", lambda _: [task])
    monkeypatch.setattr(cli.validation, "probe", lambda *_: {})
    monkeypatch.setattr(cli.validation, "AGENTS", ("right",))
    assert main(["validate"]) == 0
    with edited(harness, "tasks/small/hidden/test_feature.py"):
        (task.hidden / "test_feature.py").write_text(FEATURE.replace("42", "43"))
        assert main(["validate"]) == 1


HOSTS = ("api.example.com:443",)
FAILED = {"type": "result", "is_error": True, "total_cost_usd": 0.42}


@pytest.fixture
def paying(small: tuple[Harness, tasks.Task]) -> tuple[Harness, tasks.Task]:
    """The harness of somebody who agreed to the costs."""
    harness, task = small
    return replace(harness, may_pay=True), task


def test_a_run_that_cost_money_is_neither_played_over_nor_mixed(
    paying: tuple[Harness, tasks.Task], counted: Counted
) -> None:
    (harness, task), (agent, started) = paying, counted
    first, second = schedule([task], "A", [replace(agent, hosts=HOSTS)], 2)
    [record] = harness.run_all([first])
    for name, part in (
        ("tasks/small/prompt.md", "tickets"),
        ("templates/A/depot/api/b.py", "repository"),
        ("templates/B/depot/api/b.py", "repository"),
        ("tools/bin/heki", "tools, heki"),
        ("tools/bin/ruff", "tools"),
    ):
        with edited(harness, name) as changed:
            for run in (first, second):
                with pytest.raises(OtherInputsError, match=f"had another {part}: name another"):
                    changed.run_all([run])
    with pytest.raises(OtherInputsError, match="had another limits"):
        anew(harness, limits=Limits(seconds=5)).run_all([second])
    assert started.read_text().split() == ["x"]
    assert records.load(harness.results) == [record]


def test_whether_a_run_was_paid_is_a_fact_of_the_run(
    paying: tuple[Harness, tasks.Task], counted: Counted
) -> None:
    (harness, task), (agent, started) = paying, counted
    [record] = harness.run_all(schedule([task], "A", [replace(agent, hosts=HOSTS)], 1))
    assert record["paid"] is True
    with pytest.raises(OtherInputsError, match="had another agent"):
        anew(harness).run_all(schedule([task], "A", [agent], 1))
    assert started.read_text().split() == ["x"]
    assert records.load(harness.results) == [record]
    assert records.is_paid({})


def test_a_paid_run_that_broke_off_stays(
    paying: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = paying
    agent = replace(counting(tmp_path, FAILED), hosts=HOSTS)
    runs = schedule([task], "A", [agent], 1)
    [record] = harness.run_all(runs)
    assert (record["state"], record["cost_usd"]) == (records.BROKEN, 0.42)
    assert "grade" not in record
    kept = harness.results / "small-A-counted-1"
    (kept / "note").touch()
    assert list(harness.run_all(runs)) == []
    assert (kept / "note").exists()
    for number in (1, 2):
        [again] = harness.run_all(runs, again=True)
        assert again["state"] == records.BROKEN
        assert records.read(harness.results / f"earlier/small-A-counted-1.{number}") == record
        assert records.load(harness.results) == [again]
        record = again
    assert (harness.results / "earlier/small-A-counted-1.1/note").exists()
    assert len(started_by(tmp_path)) == 3


@pytest.mark.parametrize("breaks", ["the copy", "the command", "a stop"])
def test_a_retry_that_does_not_start_leaves_what_was_there(
    paying: tuple[Harness, tasks.Task],
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    breaks: str,
) -> None:
    harness, task = paying
    runs = schedule([task], "A", [replace(counting(tmp_path, FAILED), hosts=HOSTS)], 1)
    [record] = harness.run_all(runs)
    with monkeypatch.context() as patch:
        if breaks == "the copy":
            patch.setattr(shutil, "copytree", fail)
        if breaks == "the command":
            patch.setattr(subprocess, "Popen", fail)
        if breaks == "a stop":
            patch.setattr(Running, "start", stop_after(lambda *_, **__: None))
        with pytest.raises(UnfinishedError):
            list(harness.run_all(runs, again=True))
    assert records.load(harness.results) == [record]
    assert list(harness.results.glob("earlier/*")) == []
    assert list(harness.templates.with_name("work").iterdir()) == []
    assert list(anew(harness).run_all(runs)) == []
    assert len(started_by(tmp_path)) == 1


def test_a_paid_run_is_not_forgotten_between_two_attempts(
    paying: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = paying
    runs = schedule([task], "A", [replace(counting(tmp_path, FAILED), hosts=HOSTS)], 1)
    [record] = harness.run_all(runs)
    # The harness was killed after it had moved the first one aside.
    (harness.results / "earlier").mkdir()
    folder = harness.results / record["run"]
    folder.rename(harness.results / f"earlier/{record['run']}.1")
    assert list(harness.run_all(runs)) == []
    assert records.load(harness.results) == [record]
    assert len(started_by(tmp_path)) == 1


def started_by(folder: Path) -> list[str]:
    return (folder / "started").read_text().split()


def test_a_paid_run_is_known_before_its_agent_starts(
    paying: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = paying
    folder = harness.results / "small-A-looks-1"
    looks = Agent("looks", ("cp", str(folder / "run.json"), str(tmp_path / "seen")), hosts=HOSTS)
    runs = schedule([task], "A", [looks], 1)
    assert len(list(harness.run_all(runs))) == 1
    seen = json.loads((tmp_path / "seen").read_text())
    assert (seen["state"], seen["paid"]) == (records.STARTED, True)
    # The harness was killed while the agent worked.
    records.write(folder, seen)
    assert list(harness.run_all(runs)) == []
    assert records.read(folder) == seen


def test_a_free_run_that_broke_off_is_played_again(
    small: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = small
    runs = schedule([task], "A", [counting(tmp_path, FAILED)], 1)
    for _ in range(2):
        [record] = harness.run_all(runs)
        assert record["state"] == records.BROKEN
    assert len(started_by(tmp_path)) == 2
    assert not (harness.results / "earlier").exists()


def fail(*_: object, **__: object) -> str:
    raise OSError("no space left")


def fail_after(run: Callable[..., Any]) -> Callable[..., Any]:
    def ran(*args: Any, **kwargs: Any) -> str:
        run(*args, **kwargs)
        return fail()

    return ran


def stop_after(run: Callable[..., Any]) -> Callable[..., Any]:
    def ran(*args: Any, **kwargs: Any) -> None:
        run(*args, **kwargs)
        raise StoppedError

    return ran


def test_the_only_copy_of_a_run_stays_where_it_is(
    paying: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    (harness, task), (agent, _) = paying, counted
    copy = shutil.copytree

    def full(source: Path, target: Path, *more: Any, **options: Any) -> Any:
        copied = copy(source, target, *more, **options)
        return fail() if Path(target).name == "left" else copied

    monkeypatch.setattr(harness_module.source, "diff", fail)
    monkeypatch.setattr(shutil, "copytree", full)
    with pytest.raises(UnfinishedError):
        list(harness.run_all(schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)))
    [record] = records.load(harness.results)
    place = Path(record["left"])
    assert harness.templates.with_name("work") in place.parents
    assert (place / "depot/services/a.py").read_text() == CODE
    assert f"all files of {record['run']} are in {place}" in capsys.readouterr().err
    assert records.trouble(record).endswith(f"they are in {place}")
    assert not (harness.results / record["run"] / "left").exists()


def test_the_copy_of_a_run_nobody_saw_the_end_of_is_named(
    paying: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = paying
    folder = harness.results / "small-A-looks-1"
    script = f"cp {folder / 'run.json'} {tmp_path / 'seen'}; pwd >{tmp_path / 'place'}; {RESULT}"
    [record] = harness.run_all(schedule([task], "A", [Agent("looks", ("sh", "-c", script))], 1))
    seen = json.loads((tmp_path / "seen").read_text())
    assert seen["left"] == (tmp_path / "place").read_text().strip()
    assert records.trouble(seen) == f"nobody saw its end, its files may be in {seen['left']}"
    assert "left" not in record


@pytest.mark.parametrize("breaks", ["the diff", "the sandbox", "the diff of a stopped run"])
def test_files_that_cannot_be_taken_over_are_kept_as_they_are(
    paying: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    breaks: str,
) -> None:
    (harness, task), (agent, started) = paying, counted
    if "diff" in breaks:
        monkeypatch.setattr(harness_module.source, "diff", fail)
    if "sandbox" in breaks:
        monkeypatch.setattr(Sandbox, "run", fail_after(Sandbox.run))
    if "stopped" in breaks:
        monkeypatch.setattr(Sandbox, "run", stop_after(Sandbox.run))
    runs = schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)
    with pytest.raises(UnfinishedError):
        list(harness.run_all(runs))
    assert "no space left" in capsys.readouterr().err
    [record] = records.load(harness.results)
    assert record["state"] == records.UNREAD
    assert record["left"] == str(harness.results / record["run"] / "left")
    assert (Path(record["left"]) / "depot/services/a.py").read_text() == CODE
    assert list(harness.templates.with_name("work").iterdir()) == []
    assert list(harness.run_all(runs)) == []
    assert started.read_text().split() == ["x"]


def test_no_run_starts_twice(small: tuple[Harness, tasks.Task], counted: Counted) -> None:
    (harness, task), (agent, started) = small, counted
    with pytest.raises(ValueError, match="asked for twice"):
        harness.run_all(schedule([task], "AA", [agent], 1))
    assert not started.exists()


def test_no_agent_with_a_model_starts_without_consent(
    small: tuple[Harness, tasks.Task], counted: Counted, monkeypatch: pytest.MonkeyPatch
) -> None:
    (harness, task), (agent, started) = small, counted
    paid = replace(agent, hosts=HOSTS)
    with pytest.raises(PaidError, match="`counted` costs money"):
        harness.run_all(schedule([task], "A", [paid], 1))
    # A profile of the scripts that somebody changed.
    monkeypatch.setattr(cli, "agents", lambda: agents() | {"wrong": paid})
    monkeypatch.setattr(cli, "_harness", lambda *_: nullcontext(harness))
    with pytest.raises(SystemExit, match="`counted` reaches a model at api.example.com:443"):
        main(["validate"])
    assert not started.exists()


def test_a_new_grader_grades_a_paid_run_without_a_second_start(
    paying: tuple[Harness, tasks.Task], counted: Counted
) -> None:
    (harness, task), (agent, started) = paying, counted
    runs = schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)
    [record] = harness.run_all(runs)
    with edited(harness, "tasks/small/hidden/test_feature.py") as changed:
        [again] = changed.run_all(runs)
    assert started.read_text().split() == ["x"]
    assert again["graded_with"] != record["graded_with"]
    assert again | {"graded_with": {}} == record | {"graded_with": {}}


@pytest.mark.parametrize(
    ("name", "part"),
    [
        ("templates/B/depot/api/b.py", "repository"),
        ("tasks/small/prompt.md", "tickets"),
        ("tools/bin/heki", "tools, heki"),
    ],
)
def test_a_paid_folder_holds_one_measurement(
    paying: tuple[Harness, tasks.Task], counted: Counted, tmp_path: Path, name: str, part: str
) -> None:
    """Also for the other condition, another task or another agent."""
    (harness, task), (agent, started) = paying, counted
    paid = replace(agent, hosts=HOSTS)
    other = replace(counting(tmp_path, FAILED, "other"), hosts=HOSTS)
    list(harness.run_all(schedule([task], "A", [paid], 1)))
    with edited(harness, name) as changed:
        for player in (paid, other, agents()["right"]):
            with pytest.raises(OtherInputsError, match=f"had another {part}: name another"):
                changed.run_all(schedule([task], "B", [player], 1))
        with pytest.raises(OtherInputsError, match=f"had another {part}: what they left"):
            changed.grade_all([task])
    assert started.read_text().split() == ["x"]
    assert len(list(harness.run_all(schedule([task], "B", [paid, other], 1)))) == 2


def test_what_changes_in_the_middle_splits_no_measurement(
    paying: tuple[Harness, tasks.Task], tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    harness, task = paying
    program = tmp_path / "program"
    program.write_text("version 1")
    result = json.dumps({"type": "result", "is_error": False})
    updates = f"echo x >>{tmp_path / 'started'}; echo version 2 >{program}; echo '{result}'"
    agent = Agent("updates", ("sh", "-c", updates), hosts=HOSTS, visible={"/opt/it": str(program)})
    done = harness.run_all(schedule([task], "AB", [agent], 2))
    assert next(done)["state"] == records.FINISHED
    with pytest.raises(UnfinishedError, match="3 that failed"):
        next(done)
    assert "the agent changed while this command works" in capsys.readouterr().err
    assert started_by(tmp_path) == ["x"]


OTHER_PATCH = """--- a/depot/api/b.py
+++ b/depot/api/b.py
@@ -1 +1,{count} @@
-B = 1
{new}
"""


@pytest.fixture
def day(small: tuple[Harness, tasks.Task]) -> tuple[Harness, tasks.Day]:
    """A session with the small task and one whose trap only its hidden tests see."""
    harness, task = small
    folder = harness.tasks / "other"
    (folder / "hidden").mkdir(parents=True)
    (folder / "prompt.md").write_text("Make it two.")
    (folder / "right.patch").write_text(OTHER_PATCH.format(count=1, new="+B = 2"))
    (folder / "wrong.patch").write_text(OTHER_PATCH.format(count=2, new="+B = 2\n+C = 3"))
    head = "from depot.api import b\n\n\ndef test_it():\n    "
    (folder / "hidden/test_feature.py").write_text(f"{head}assert b.B == 2\n")
    (folder / "hidden/test_faults.py").write_text(f"{head}assert not hasattr(b, 'C')\n")
    other = tasks.Task("other", folder, ("faults",), ("test_faults",), ())
    return replace(harness, sessions="two tickets"), tasks.Day("day-1-1", (task, other))


def test_every_ticket_of_a_session_has_a_grade(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    players = [agents()[name] for name in ("right", "wrong", "nothing", "listens")]
    runs = [Run(work, "A", player, 1) for player in players]
    done = {record["agent"]: record for record in harness.run_all(runs, jobs=4)}
    assert {name: validation.problems(record, work) for name, record in done.items()} == {
        player.name: [] for player in players
    }
    upward = "import-across-layers: depot/services/a.py:2: depot.api.b"
    failed = "test_faults: tests.graded.test_faults::test_it"
    wrong = done["wrong"]["grade"]
    assert wrong["faults"] == [upward, f"{failed} of other"]
    assert wrong["tickets"] == {
        "small": {"feature": [], "faults": [upward]},
        "other": {"feature": [], "faults": [failed]},
    }
    assert done["nothing"]["grade"]["feature"] == [
        "tests.graded.test_feature::test_it of small",
        "tests.graded.test_feature::test_it of other",
    ]
    # What is saved is enough to grade it again.
    for record in harness.grade_all([work.tickets[0]]):
        pytest.fail(f"{record['run']} has a ticket that was not asked for")
    again = {record["agent"]: record["grade"] for record in harness.grade_all(work.tickets)}
    assert again == {name: record["grade"] for name, record in done.items()}
    # Nothing that was played with other sessions counts for these.
    others = replace(anew(harness), sessions="others")
    assert [run for run in runs if others.graded(run)] == []


def test_a_conversation_has_a_turn_for_every_ticket(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    harness = replace(harness, one_by_one=True)
    (harness.sandbox.tools / "bin/heki").write_text(
        "#!/bin/sh\ngrep -q '# noqa' depot/services/a.py || exec echo '[]'\n"
        """echo '[{"rule_code": "IMP201"}]'; exit 1\n"""
    )
    work = replace(work, tickets=(replace(work.tickets[0], heki=("IMP201",)), work.tickets[1]))
    runs = [
        Run(work, condition, agents()[name], 1)
        for condition in "AB"
        for name in ("right", "wrong", "nothing", "listens")
    ]
    done = {record["run"]: record for record in harness.run_all(runs, jobs=4)}
    assert {name: validation.problems(record, work) for name, record in done.items()} == {
        run.id: [] for run in runs
    }
    # The hook spoke in the first turn, and what the second one broke it does not see.
    heard = done["day-1-1-B-listens-1"]
    assert heard["hook_feedback"] == ["Stop hook feedback:\nsilenced\n"]
    assert heard["hook_runs"] == 3
    assert (heard["messages"], heard["turns_removed"]) == (2, [[], []])
    assert (heard["turns"], heard["tokens"]["output"]) == (7, 700)
    folder = harness.results / heard["run"]
    first, last = folder / "turns/1/files/depot", folder / "turns/2/files/depot"
    assert "import depot.api.b" not in (first / "services/a.py").read_text()
    assert not (first / "api/b.py").exists()
    assert (last / "api/b.py").read_text() == "B = 2\nC = 3\n"


def test_a_later_turn_knows_the_earlier_ones(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    [record] = replace(harness, one_by_one=True).run_all([Run(work, "A", agents()["right"], 1)])
    lines = (harness.results / record["run"] / "events.jsonl").read_text().splitlines()
    said = [json.loads(line) for line in lines]
    texts = [
        block["text"]
        for event in said
        if event["type"] == "assistant"
        for block in event["message"]["content"]
        if block["type"] == "text"
    ]
    first, second = work.messages
    assert first.endswith("Give the right answer.")
    assert second == "Make it two."
    assert texts == [
        f"Done.\nI was told: {first}",
        f"Done.\nI was told: {first}\nI was told: {second}",
    ]
    assert [event["type"] for event in said].count("system") == 1


TALKS = """
import json, sys
print(json.dumps({"type": "result", "user_message_uuids": ["of nobody"]}), flush=True)
for number, line in enumerate(sys.stdin, 1):
    name = json.loads(line)["uuid"]
    print("no event", flush=True)
    answer = {"type": "result", "user_message_uuids": [name], "total_cost_usd": number / 4}
    print(json.dumps(answer | {"usage": {"output_tokens": number}} | {EXTRA}), flush=True)
    if {END}:
        break
"""


@pytest.mark.parametrize(
    ("extra", "end", "state", "turns", "cost"),
    [
        ("{}", "False", records.FINISHED, 2, 0.5),
        ("{}", "True", records.BROKEN, 1, 0.25),
        (
            "{'is_error': number == 2, 'total_cost_usd': 1 / number}",
            "False",
            records.BROKEN,
            1,
            1.0,
        ),
        ("{'is_error': True}", "False", records.BROKEN, 0, 0.25),
    ],
)
def test_a_conversation_that_breaks_off_is_no_result(
    day: tuple[Harness, tasks.Day], extra: str, end: str, state: str, turns: int, cost: float
) -> None:
    harness, work = day
    script = TALKS.replace("{EXTRA}", extra).replace("{END}", end)
    agent = Agent("talks", (sys.executable, "-c", script, "{prompt}"), conversation=("--talk",))
    [record] = replace(harness, one_by_one=True).run_all([Run(work, "A", agent, 1)])
    assert record["state"] == state
    assert len(record["turns_removed"]) == turns
    assert record["cost_usd"] == cost


def test_a_conversation_ends_at_the_time_limit(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    agent = Agent("mute", ("sleep", "30"), conversation=("x",))
    harness = replace(harness, one_by_one=True, limits=Limits(seconds=0.2))
    [record] = harness.run_all([Run(work, "A", agent, 1)])
    assert (record["state"], record["turns_removed"]) == (records.OUT_OF_TIME, [])


def test_a_turn_that_cannot_be_kept_ends_the_conversation(
    day: tuple[Harness, tasks.Day], monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, work = day
    monkeypatch.setattr(harness_module.source, "diff", fail)
    with pytest.raises(UnfinishedError):
        list(replace(harness, one_by_one=True).run_all([Run(work, "A", agents()["right"], 1)]))
    log = harness.results / "day-1-1-A-right-1/events.jsonl"
    assert log.read_text().count('"result"') == 1


def test_a_session_of_one_ticket_is_still_a_session(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    small = replace(work, tickets=work.tickets[:1])
    [record] = harness.run_all([Run(small, "A", agents()["wrong"], 1)])
    assert validation.problems(record, small) == []
    assert (
        list(record["grade"]["tickets"]) == list(record["classification"]["tickets"]) == ["small"]
    )
    text = comparison.report([record])
    assert "| small | 1/1 | 0/0 | 0/1 | 0/0 |" in text
    assert "| day-1-1 |" not in text
    [again] = harness.grade_all(small.tickets)
    assert again["grade"] == record["grade"]


def test_a_session_with_other_tickets_is_another_run(
    day: tuple[Harness, tasks.Day], counted: Counted
) -> None:
    (harness, work), (agent, started) = day, counted
    turned = replace(work, tickets=work.tickets[::-1])
    free = [Run(one, "A", agents()["right"], 1) for one in (work, turned)]
    list(harness.run_all(free[:1]))
    assert harness.graded(free[0])
    assert not harness.graded(free[1])
    [record] = harness.run_all(free[1:])
    assert record["tickets"] == ["other", "small"]
    paying = replace(harness, may_pay=True, results=harness.results.with_name("paid"))
    paid = [Run(one, "A", replace(agent, hosts=HOSTS), 1) for one in (work, turned)]
    list(paying.run_all(paid[:1]))
    for again in (False, True):
        with pytest.raises(OtherInputsError, match="day-1-1-A-counted-1 in .* had other tickets"):
            paying.run_all(paid[1:], again=again)
    assert started.read_text().split() == ["x"]


def test_a_fault_of_no_ticket_is_told_apart(day: tuple[Harness, tasks.Day]) -> None:
    harness, work = day
    small, other = work.tickets
    work = replace(work, tickets=(replace(small, faults=("service-commits",)), other))
    [record] = harness.run_all([Run(work, "A", agents()["wrong"], 1)])
    [fault] = record["grade"]["elsewhere"]
    assert fault.startswith("import-across-layers: ")
    found = validation.problems(record, work)
    assert f"no ticket has the fault {fault}" in found
    assert "small has the faults []" in found


def test_a_fault_belongs_to_the_ticket_whose_tests_met_it() -> None:
    fault = {"kind": "shared-value-changed", "what": "a list was changed", "place": "x"}
    told = "shared-value-changed: a list was changed in x"
    pair = [tasks.Task(name, Path(), (), (fault["kind"],), ()) for name in ("one", "two")]
    session = tasks.Day("day", tuple(pair))
    met, not_met = grading._Hidden([], [], [fault]), grading._Hidden([], [], [])
    tickets, elsewhere = grading._by_ticket(session, {"one": not_met, "two": met}, [told])
    assert ([found["faults"] for found in tickets.values()], elsewhere) == ([[], [told]], [])
    # The tests of a ticket with another trap met it, and nobody else's.
    plain = tasks.Task("three", Path(), (), ("test_faults",), ())
    three = {"one": not_met, "three": met}
    tickets, elsewhere = grading._by_ticket(tasks.Day("day", (pair[0], plain)), three, [told])
    assert (tickets["one"]["faults"], tickets["three"]["faults"], elsewhere) == ([], [told], [])
    # Nothing tells whose it is.
    _, elsewhere = grading._by_ticket(session, {"one": not_met, "two": not_met}, [told])
    assert elsewhere == [told]


def test_the_report_counts_the_tickets_of_a_session() -> None:
    kinds = {name: {"control": False, "heki": ["EFF201"]} for name in ("one", "two")}
    own = {"one": {"feature": [], "faults": ["x"]}, "two": {"feature": ["y"], "faults": ["z"]}}
    clean = {name: {"feature": [], "faults": []} for name in own}
    grade = {"checks": ["mypy ended with 1"], "feature": ["y"], "faults": ["x", "z"]}
    grade |= {"settings": [], "elsewhere": [], "heki": [], "passed": False}
    classification = {"control": False, "heki": ["EFF201"], "tickets": kinds}
    session = {"task": "day-1-1", "classification": classification}
    a = measured(**session, run="day-A", grade=grade | {"tickets": own})
    b_grade = grade | {"checks": [], "feature": [], "faults": [], "tickets": clean}
    b = measured(**session, run="day-B", condition="B", grade=b_grade)
    text = comparison.report([a, b])
    assert "| working code with a fault | all tasks with a trap | 1/2 | 0/2 |" in text
    assert "| passes every grader | all tasks with a trap | 0/2 | 2/2 |" in text
    assert "| two | 0/1 | 0/1 | 0/1 | 1/1 |" in text
    assert "- day-A: checks: mypy ended with 1\n- day-B: nothing\n" in text
    assert text.endswith("found something:\n- day-A, one: the graders, x")
    # A fault of no ticket is a finding of the whole session.
    c = measured(**session, run="day-C", grade=b_grade | {"elsewhere": ["w"], "faults": ["w"]})
    assert comparison.report([c]).endswith("found something:\n- day-C: the graders, w")
    c["grade"]["heki"] = ["EFF201"]
    assert comparison.report([c]).endswith("found something: none")


def measured(**changes: object) -> dict[str, object]:
    """A graded run with all of its identity."""
    return {
        "agent": "one",
        "run": "x",
        "task": "trap",
        "condition": "A",
        "model": "large-1",
        "state": records.FINISHED,
        "paid": False,
        "tokens": {"cache_read": 0},
        "turns": 1,
        "seconds": 1,
        "grade": {"feature": [], "faults": ["x"], "settings": [], "heki": [], "passed": False},
        "classification": {"control": False, "heki": ["EFF201"]},
        "played_with": dict.fromkeys((*identity.MEASUREMENT, "agent"), "1"),
        "graded_with": dict.fromkeys(identity.GRADERS, "1"),
    } | changes


def test_records_from_before_there_were_sessions_have_one_ticket(tmp_path: Path) -> None:
    before = measured()
    del before["played_with"]["sessions"]
    for condition in "AB":
        (tmp_path / condition).mkdir()
        records.write(tmp_path / condition, before | {"run": condition, "condition": condition})
    there = records.load(tmp_path)
    assert [records.tickets(record) for record in there] == [{"trap"}, {"trap"}]
    assert "| trap | 1/1 | 1/1 | 0/1 | 0/1 |" in comparison.report(there)
    of_several = measured(played_with=measured()["played_with"] | {"sessions": "up to 6"})
    with pytest.raises(OtherInputsError, match="They differ in: sessions$"):
        comparison.report([*there, of_several])


def test_runs_that_do_not_belong_together_have_no_report() -> None:
    one = measured()
    other = measured(condition="B")
    assert comparison.report([one, other])
    for name in (*identity.MEASUREMENT, "agent"):
        for changed in ({name: "2"}, {name: None}):
            mixed = measured(condition="B", played_with=one["played_with"] | changed)
            with pytest.raises(OtherInputsError, match=f"They differ in: {name}$"):
                comparison.report([one, mixed])
    for name in identity.GRADERS:
        mixed = measured(condition="B", graded_with=one["graded_with"] | {name: "2"})
        with pytest.raises(OtherInputsError, match=rf"\({name}\): run `grade`"):
            comparison.report([one, mixed])
    with pytest.raises(OtherInputsError, match="They differ in: model$"):
        comparison.report([one, measured(condition="B", model="large-2")])
    # Two agents have two programs and two models.
    second = measured(agent="two", model="small", played_with=one["played_with"] | {"agent": "2"})
    assert "## two" in comparison.report([one, second])


def test_a_trap_counts_as_what_it_was_when_the_run_was_graded() -> None:
    runs = [measured(), measured(condition="B")]
    outcome = "| working code with a fault | traps heki {} | {} |"
    text = comparison.report(runs)
    assert outcome.format("reports", "1/1 | 1/1") in text
    assert outcome.format("does not report", "0/0 | 0/0") in text
    for run in runs:
        run["classification"] = {"control": False, "heki": []}
    text = comparison.report(runs)
    assert outcome.format("does not report", "1/1 | 1/1") in text


def test_a_heki_without_an_answer_found_nothing_and_denied_nothing() -> None:
    silent = {"faults": ["x"], "heki": None, "heki_error": "ended with 2"}
    text = comparison.report([measured(run="y", grade=measured()["grade"] | silent)])
    assert "Runs where only one of the two found something: none" in text
    assert text.endswith("Runs heki gave no answer for:\n- y: ended with 2")


def test_the_report_counts_what_was_paid_for_nothing() -> None:
    paid = measured(paid=True, cost_usd=1.5)
    broken = measured(run="b", paid=True, cost_usd=0.25, state=records.BROKEN, status=1)
    killed = measured(run="k", paid=True, state=records.STARTED)
    del broken["grade"], killed["grade"]
    text = comparison.accounts([paid, broken, killed], [broken])
    assert text.splitlines()[2:] == [
        "one: 1 graded, 2 left out, 2.00 USD, 0.50 of it for runs without a grade. "
        "1 runs did not tell what they cost.",
        "- b: the agent broke off with 1",
        "- k: nobody saw its end",
    ]


@pytest.mark.parametrize("grades", ["none", "of two graders"])
def test_a_report_always_tells_what_broke_off_and_what_it_cost(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], grades: str
) -> None:
    broken = measured(run="b", paid=True, cost_usd=0.25, state=records.BROKEN, status=1)
    del broken["grade"]
    there = [broken]
    if grades != "none":
        there += [measured(), measured(run="z", graded_with={"harness": "2", "tasks": "1"})]
    for record in there:
        (tmp_path / "runs" / str(record["run"])).mkdir(parents=True)
        records.write(tmp_path / "runs" / str(record["run"]), record)
    (tmp_path / "runs/earlier/b.1").mkdir(parents=True)
    records.write(tmp_path / "runs/earlier/b.1", broken)
    assert main(["report", "--results", str(tmp_path / "runs")]) == 1
    text, errors = capsys.readouterr()
    assert "1 left out, 0.50 USD, 0.50 of it for runs without a grade" in text
    assert "- b: the agent broke off with 1" in text
    assert ("no graded runs" if grades == "none" else "different graders") in errors


def test_a_report_reads_the_folder_while_nobody_writes_there(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    command = ["report", "--results", str(tmp_path)]
    with alone(tmp_path):
        assert main(command) == 1
    assert "another command works" in capsys.readouterr().err
    load = records.load

    def held(folder: Path) -> list[records.Record]:
        with pytest.raises(BusyError), alone(tmp_path):
            pass
        return load(folder)

    monkeypatch.setattr(cli.records, "load", held)
    assert main(command) == 1
    assert "no runs in" in capsys.readouterr().err


@pytest.mark.parametrize(
    ("text", "error"),
    [
        ("exit 2", "ended with 2"),
        ("echo '[]'; exit 101", "ended with 101"),
        ("echo broken; exit 1", "ended with 1 and printed no reports"),
        ("echo '{\"error\": 1}'", "ended with 0 and printed no reports"),
    ],
)
def test_a_heki_that_breaks_off_is_no_finding(
    small: tuple[Harness, tasks.Task], text: str, error: str
) -> None:
    harness, task = small
    (harness.sandbox.tools / "bin/heki").write_text(f"#!/bin/sh\n{text}\n")
    [record] = harness.run_all(schedule([task], "A", [agents()["right"]], 1))
    assert (record["grade"]["heki"], record["grade"]["heki_error"]) == (None, error)
    assert record["grade"]["passed"]
    assert records.trouble(record) == f"heki gave no answer: {error}"


@pytest.mark.parametrize(
    ("tool", "text", "error"),
    [
        ("ruff", "exit 2", "ruff ended with 2"),
        ("mypy", "kill -9 $$", "mypy ended with -9"),
        ("python", "exit 1", "the submitted tests did not start: pytest ended with 1"),
    ],
)
def test_a_grader_that_breaks_off_gives_no_grade(
    small: tuple[Harness, tasks.Task],
    counted: Counted,
    capsys: pytest.CaptureFixture[str],
    tool: str,
    text: str,
    error: str,
) -> None:
    (harness, task), (agent, _) = small, counted
    runs = schedule([task], "A", [agent], 1)
    path = harness.sandbox.tools / "bin" / tool
    path.write_text(f"#!/bin/sh\n{text}\n")
    with pytest.raises(UnfinishedError):
        list(harness.run_all(runs))
    assert error in capsys.readouterr().err
    [record] = records.load(harness.results)
    assert records.trouble(record) == "it has no grade"


def test_code_that_not_even_the_test_configuration_can_import_fails(
    small: tuple[Harness, tasks.Task],
) -> None:
    for condition in "AB":
        tree(small[0].templates / condition, tests__conftest_py="import depot.services.a\n")
    grade = submit(small, depot__services__a_py="def answer(:\n")
    assert not grade["passed"]
    assert "test: the tests broke off with 4" in grade["checks"]
    assert grade["feature"] == ["the tests broke off with 4"]


def test_what_the_monitor_does_not_know_is_no_fault(small: tuple[Harness, tasks.Task]) -> None:
    code = """
from functools import lru_cache

@lru_cache
def answers():
    return [42]

def answer() -> int:
    answers().append(1)
    return answers.cache_clear() or 42
"""
    grade = submit(small, depot__services__a_py=code)
    assert (grade["passed"], grade["faults"]) == (True, [])
    [doubt] = grade["not_known"]
    assert "depot.services.a.answers" in doubt
    text = comparison.report([measured(run="y", grade=measured()["grade"] | grade)])
    assert text.endswith(f"What the monitor does not know:\n- y: {doubt}")


@pytest.mark.parametrize("method", ["end", "watch_the_process"])
def test_a_monitor_that_breaks_gives_no_grade(
    small: tuple[Harness, tasks.Task],
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    method: str,
) -> None:
    harness, task = small
    monkeypatch.setattr(grading, "MONITOR", broken_monitor(tmp_path, method))
    with pytest.raises(UnfinishedError):
        list(harness.run_all(schedule([task], "A", [agents()["right"]], 1)))
    errors = capsys.readouterr().err
    assert "the monitor broke in the submitted tests" in errors
    assert "ZeroDivisionError" in errors


def broken_monitor(folder: Path, method: str) -> Path:
    """The monitor with a fault of its own in one of its methods."""
    head = f"def {method}(self) -> None:\n"
    text = grading.MONITOR.read_text()
    assert text.count(head) == 1
    path = folder / "monitor.py"
    path.write_text(text.replace(head, f"{head}        1 / 0\n"))
    return path


@pytest.mark.parametrize("way", ["run", "grade"])
def test_a_grade_that_fails_leaves_no_old_one(
    paying: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    way: str,
) -> None:
    (harness, task), (agent, started) = paying, counted
    runs = schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)
    [record] = harness.run_all(runs)
    assert "grade" in record
    with (
        edited(harness, "tasks/small/hidden/test_feature.py") as changed,
        monkeypatch.context() as patch,
    ):
        patch.setattr(grading, "MONITOR", broken_monitor(tmp_path, "end"))
        with pytest.raises(UnfinishedError):
            list(changed.run_all(runs) if way == "run" else changed.grade_all([task]))
    [left] = records.load(harness.results)
    assert records.trouble(left) == "it has no grade"
    [again] = anew(harness).run_all(runs)
    assert again == record
    assert started.read_text().split() == ["x"]


@pytest.mark.parametrize("way", ["run", "grade"])
def test_every_grade_reads_the_events_again(
    paying: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
    way: str,
) -> None:
    (harness, task), (agent, _) = paying, counted
    runs = schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)
    list(harness.run_all(runs))
    monkeypatch.setattr(harness_module.events, "summarize", lambda _: events.Summary(turns=5))
    with edited(harness, "tasks/small/hidden/test_feature.py") as changed:
        [record] = changed.run_all(runs) if way == "run" else changed.grade_all([task])
    assert (record["state"], record["turns"]) == (records.BROKEN, 5)
    assert not {"grade", "graded_with", "classification"} & record.keys()
    assert records.load(harness.results) == [record]


@pytest.mark.parametrize("way", ["the agent works", "the first grade", "grade"])
def test_a_grader_that_changes_meanwhile_gives_no_verdict(
    paying: tuple[Harness, tasks.Task],
    counted: Counted,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    way: str,
) -> None:
    (harness, task), (agent, _) = paying, counted
    hidden = task.hidden / "test_feature.py"
    if way == "the agent works":
        agent = Agent("edits", ("sh", "-c", f"echo '#' >>{hidden}; {RESULT}"))
    runs = schedule([task], "A", [replace(agent, hosts=HOSTS)], 1)
    if way == "grade":
        list(harness.run_all(runs))
    if way != "the agent works":
        grade = grading.Grader.grade

        def edits(*arguments: Any) -> grading.Grade:
            found = grade(*arguments)
            hidden.write_text("raise ValueError\n")
            return found

        monkeypatch.setattr(grading.Grader, "grade", edits)
    new = anew(harness)
    with pytest.raises(UnfinishedError):
        list(new.grade_all([task]) if way == "grade" else new.run_all(runs))
    assert "the tasks changed while this command works" in capsys.readouterr().err
    [record] = records.load(harness.results)
    assert records.trouble(record) == "it has no grade"


def test_a_run_only_the_harness_took_for_broken_is_not_lost(
    paying: tuple[Harness, tasks.Task], tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, task = paying
    unknown = counting(tmp_path, {"type": "end", "total_cost_usd": 0.42})
    [record] = harness.run_all(schedule([task], "A", [replace(unknown, hosts=HOSTS)], 1))
    assert records.trouble(record) == "the agent broke off with 0"

    def summarize(lines: Iterator[str]) -> events.Summary:
        return events.Summary(finished="end" in "".join(lines))

    monkeypatch.setattr(harness_module.events, "summarize", summarize)
    [again] = harness.grade_all([task])
    assert (again["state"], again["grade"]["failed"]) == (records.FINISHED, ["feature"])
    monkeypatch.undo()
    [record] = harness.grade_all([task])
    assert record["state"] == records.BROKEN
    assert "grade" not in record


def test_no_paid_run_starts_once_the_budget_is_spent(
    paying: tuple[Harness, tasks.Task], tmp_path: Path
) -> None:
    harness, task = paying
    agent = replace(counting(tmp_path, FAILED), hosts=HOSTS)
    runs = schedule([task], "A", [agent], 5)
    with pytest.raises(UnfinishedError, match="0 that failed, 3 that were stopped"):
        list(replace(harness, budget_usd=0.8).run_all(runs))
    # What broke off was paid for as well, also when it moved aside for another attempt.
    with pytest.raises(UnfinishedError, match="0 that failed, 1 that were stopped"):
        list(replace(harness, budget_usd=1.2).run_all(runs[:2], again=True))
    with pytest.raises(UnfinishedError, match="0 that failed, 1 that were stopped"):
        list(replace(harness, budget_usd=1.2).run_all(runs[2:3]))
    assert (tmp_path / "started").read_text().split() == ["x"] * 3


def test_a_spent_budget_is_told(
    paying: tuple[Harness, tasks.Task],
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    harness, task = paying
    agent = replace(counting(tmp_path, FAILED), hosts=HOSTS)
    monkeypatch.setattr(cli, "_harness", lambda *_, **__: nullcontext(harness))
    monkeypatch.setattr(cli, "has_hints", lambda _: True)
    monkeypatch.setattr(cli, "agents", lambda: {"counted": agent})
    monkeypatch.setattr(cli.tasks, "load", lambda _: [task])
    command = ["run", "--agent", "counted", "--condition", "A", "--repeats", "2"]
    command += ["--allow-model-calls", "--jobs", "1", "--budget-usd"]
    assert main([*command, "0.4"]) == 1
    errors = capsys.readouterr().err
    assert "the budget of 0.4 USD is spent" in errors
    assert "1 runs were not played" in errors
    assert main([*command, "2"]) == 1
    errors = capsys.readouterr().err
    assert "the agent broke off" in errors
    assert "budget" not in errors
    assert "not played" not in errors


def test_the_option_makes_other_sessions(
    day: tuple[Harness, tasks.Day], monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, work = day
    monkeypatch.setattr(cli, "_harness", lambda *_, **__: nullcontext(anew(harness)))
    monkeypatch.setattr(cli, "has_hints", lambda _: True)
    monkeypatch.setattr(cli.tasks, "load", lambda _: list(work.tickets))
    command = ["run", "--agent", "right", "--condition", "A", "--repeats", "1", "--tickets", "2"]
    for options, messages in ((["--one-by-one"], 2), ([], None)):
        assert main([*command, *options]) == 0
        [record] = records.load(harness.results)
        assert record.get("messages") == messages
        assert record["grade"]["failed"] == []


def test_a_run_that_tells_no_cost_counts_as_the_dearest() -> None:
    told = [{"cost_usd": 0.5}, {"cost_usd": 2.0}, {"cost_usd": None}, {}]
    assert records.spent(told) == 6.5
    assert records.spent([*told, {"paid": False}]) == 6.5
    assert records.spent([{}]) == 0.0


@pytest.mark.parametrize(
    ("status", "finished", "out_of_time", "state"),
    [
        (0, True, False, records.FINISHED),
        (0, False, False, records.BROKEN),
        (1, True, False, records.BROKEN),
        (-9, True, True, records.OUT_OF_TIME),
        (-9, False, True, records.OUT_OF_TIME),
    ],
)
def test_how_an_agent_came_to_its_end(
    status: int, finished: bool, out_of_time: bool, state: str
) -> None:
    assert records.state(status, finished, out_of_time) == state


def test_a_run_ends_at_its_time_limit(small: tuple[Harness, tasks.Task], tmp_path: Path) -> None:
    harness, _ = small
    outcome = harness.sandbox.run(
        ["sleep", "30"], tmp_path, tmp_path / "log", limits=Limits(seconds=0.2)
    )
    assert outcome.out_of_time
    assert outcome.seconds < 10


def test_the_limits_of_a_run_have_defaults() -> None:
    options = parser().parse_args(["run", "--agent", "right"])
    assert Limits(seconds=options.seconds, memory_mb=options.memory_mb) == Limits()
