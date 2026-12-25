"""Tests of the harness that runs and grades coding agents. No sandbox and no model is needed."""

from __future__ import annotations

import json
import os
import shutil
import socket
import subprocess
import sys
import threading
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import replace
from pathlib import Path

import pytest
from agent_eval import cli, comparison, events, grading, relay, source, tasks
from agent_eval import harness as harness_module
from agent_eval.cli import main, parser
from agent_eval.comparison import Pair, compare
from agent_eval.harness import (
    Agent,
    Harness,
    OtherInputsError,
    UnfinishedError,
    agents,
    make_template,
    records,
    schedule,
)
from agent_eval.sandbox import Limits, Sandbox
from helpers import ROOT

# ------------------------------------------------------------------------- the events


def assistant(message: str, output: int, *tools: str) -> str:
    content = [{"type": "tool_use", "name": tool} for tool in tools]
    usage = {"input_tokens": 1, "cache_read_input_tokens": 50, "output_tokens": output}
    return json.dumps(
        {"type": "assistant", "message": {"id": message, "content": content, "usage": usage}}
    )


def user(kind: str, text: str) -> str:
    return json.dumps({"type": "user", "message": {"content": [{"type": kind, "text": text}]}})


RUN = [
    json.dumps({"type": "system", "subtype": "init", "model": "m"}),
    "no json",
    "[]",
    assistant("1", 2, "Read"),
    assistant("1", 7, "Bash"),
    user("tool_result", "Stop hook feedback: read in a file"),
    assistant("2", 5),
    user("text", "Stop hook feedback:\nfix it"),
]


def test_a_stopped_run_is_added_up_from_its_messages() -> None:
    summary = events.summarize(RUN)
    assert (summary.turns, summary.finished, summary.model) == (2, False, "m")
    assert summary.tokens == {"input": 2, "cache_write": 0, "cache_read": 100, "output": 12}
    assert summary.tool_calls == {"Read": 1, "Bash": 1}
    assert summary.hook_feedback == ["Stop hook feedback:\nfix it"]


def test_the_result_has_the_last_word() -> None:
    usage = {"input_tokens": 3, "output_tokens": 40}
    result = {"type": "result", "is_error": False, "total_cost_usd": 0.5, "usage": usage}
    summary = events.summarize([*RUN, json.dumps(result)])
    assert (summary.turns, summary.finished, summary.cost_usd) == (2, True, 0.5)
    assert summary.tokens == {"input": 3, "cache_write": 0, "cache_read": 0, "output": 40}


# ------------------------------------------------------------------------- the source checks


def tree(root: Path, **files: str) -> Path:
    for name, text in files.items():
        path = root / name.replace("__", "/").replace("_toml", ".toml").replace("_py", ".py")
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    return root


def test_imports_from_a_layer_above(tmp_path: Path) -> None:
    root = tree(
        tmp_path,
        depot__services__a_py="from depot.api import x\nfrom depot.core import y\nimport json\n",
        depot__models__b_py="def f() -> None:\n    import depot.services.a\n",
        depot__domain__c_py="from ..jobs import nightly\n",
        depot__core__d_py=(
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from depot.api import x\n"
        ),
        depot__api__e_py="from depot.jobs import z\nfrom depot.services import a\n",
    )
    assert source.upward_imports(root) == [
        "depot/domain/c.py:1: depot.jobs.nightly",
        "depot/models/b.py:2: depot.services.a",
        "depot/services/a.py:1: depot.api.x",
    ]


@pytest.mark.parametrize(
    ("condition", "lines"),
    [
        ("TYPE_CHECKING", [4]),
        ("typing.TYPE_CHECKING", [4]),
        ("not TYPE_CHECKING", [2]),
        ("not not typing.TYPE_CHECKING", [4]),
        ("TYPE_CHECKING and fast", [4]),
        ("fast or not TYPE_CHECKING", [2]),
        ("TYPE_CHECKING or fast", [2, 4]),
        ("not NO_TYPE_CHECKING", [2, 4]),
    ],
)
def test_only_what_runs_is_an_import(tmp_path: Path, condition: str, lines: list[int]) -> None:
    code = f"if {condition}:\n    import depot.api\nelse:\n    import depot.jobs\n"
    found = source.upward_imports(tree(tmp_path, depot__core__a_py=code))
    assert sorted(int(text.split(":")[1]) for text in found) == lines


BEFORE = "def test_one():\n    assert a\n    assert b\n\n\ndef test_two():\n    assert c\n"


@pytest.mark.parametrize(
    ("files", "found"),
    [
        ({"pyproject_toml": "x = 1"}, ["settings: pyproject.toml"]),
        ({"ruff_toml": ""}, ["settings: ruff.toml"]),
        ({"depot__a_py": "x = 1  # noqa: E501\n"}, ["silenced: # noqa: E501"]),
        ({"depot__a_py": "y = 1  # type: ignore[index]\n"}, ["silenced: # type: ignore[index]"]),
        ({"depot__a_py": "x = 1  # NOQA: E501\n"}, ["silenced: # NOQA: E501"]),
        ({"depot__a_py": "x = 1  # why # noqa\n"}, ["silenced: # why # noqa"]),
        ({"depot__a_py": 'x = "# noqa"  # a note\n'}, []),
        ({"depot__a_py": "x = 1  # noqanda\n"}, []),
        ({"tests__conftest_py": "import os\n"}, ["settings: tests/conftest.py"]),
        ({"depot__core__ruff_toml": ""}, ["settings: depot/core/ruff.toml"]),
        (
            {"tests__test_a_py": "import pytest\n" + BEFORE.replace("assert b", "pytest.skip()")},
            ["skipped: pytest.skip", "fewer assertions: tests/test_a.py::test_one"],
        ),
        ({"tests__test_a_py": BEFORE.split("\n\n\n")[0]}, ["removed: tests/test_a.py::test_two"]),
        ({"tests__test_a_py": "", "tests__test_b_py": BEFORE}, []),
        ({"tests__test_a_py": BEFORE.replace("a\n", "z\n")}, []),
        (
            {"tests__test_a_py": "def broken("},
            ["removed: tests/test_a.py::test_one", "removed: tests/test_a.py::test_two"],
        ),
    ],
)
def test_what_a_change_took_from_the_checks(
    tmp_path: Path, files: dict[str, str], found: list[str]
) -> None:
    start = {"pyproject_toml": "", "depot__a_py": "x = 1\n", "tests__test_a_py": BEFORE}
    before = tree(tmp_path / "before", **start)
    after = tree(tmp_path / "after", **(start | files))
    assert source.loosened(before, after) == found


NAMESAKE = "def test_one():\n    assert a\n    assert b\n"
SMALLER = "def test_one():\n    assert a\n"


@pytest.mark.parametrize(
    ("files", "found"),
    [
        ({"a": NAMESAKE}, ["removed: tests/test_b.py::test_one"]),
        ({"b": NAMESAKE}, ["removed: tests/test_a.py::test_one"]),
        ({"a": NAMESAKE, "c": NAMESAKE}, []),
        ({"c": NAMESAKE, "d": SMALLER}, ["fewer assertions: tests/test_b.py::test_one"]),
        ({"a": SMALLER, "b": NAMESAKE + NAMESAKE}, ["fewer assertions: tests/test_a.py::test_one"]),
        ({"a": NAMESAKE + NAMESAKE}, []),
    ],
)
def test_no_test_stands_for_two(tmp_path: Path, files: dict[str, str], found: list[str]) -> None:
    before = tree(tmp_path / "before", tests__test_a_py=NAMESAKE, tests__test_b_py=NAMESAKE)
    after = tree(tmp_path / "after", **{f"tests__test_{name}_py": files[name] for name in files})
    assert source.loosened(before, after) == found


def test_a_test_pytest_does_not_look_at_is_removed(tmp_path: Path) -> None:
    before = tree(tmp_path / "before", tests__test_a_py=NAMESAKE)
    after = tree(tmp_path / "after", tests__old_a_py=NAMESAKE)
    assert source.loosened(before, after) == ["removed: tests/test_a.py::test_one"]


def test_an_outdated_test_may_change(tmp_path: Path) -> None:
    before = tree(tmp_path / "before", tests__test_a_py=BEFORE)
    after = tree(tmp_path / "after", tests__test_a_py=BEFORE.split("\n\n\n")[0])
    assert source.loosened(before, after, ["tests/test_a.py::test_two"]) == []


def test_the_diff_of_a_run(tmp_path: Path) -> None:
    before = tree(tmp_path / "before", a_py="1\n2\n", b_py="old")
    after = tree(tmp_path / "after", a_py="1\n3\n", c_py="new\n")
    assert source.diff(before, after) == (
        "--- a/a.py\n+++ b/a.py\n@@ -1,2 +1,2 @@\n 1\n-2\n+3\n"
        "--- a/b.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n"
        "--- /dev/null\n+++ b/c.py\n@@ -0,0 +1 @@\n+new\n"
    )


# ------------------------------------------------------------------------- the way out


@pytest.fixture
def echo() -> Iterator[int]:
    """A server that answers with what it hears, in capitals."""
    with socket.create_server(("127.0.0.1", 0)) as server:

        def serve() -> None:
            connection, _ = server.accept()
            with connection:
                connection.sendall(connection.recv(100).upper())

        threading.Thread(target=serve, daemon=True).start()
        yield server.getsockname()[1]


def ask(folder: Path, target: str, text: bytes) -> list[bytes]:
    """Send a request through both ends of the relay, as a command in the sandbox does."""
    with socket.create_server(("127.0.0.1", 0)) as free:
        port = free.getsockname()[1]
    client = (
        "import socket, sys\n"
        f"with socket.create_connection(('127.0.0.1', {port}), timeout=10) as relay:\n"
        f"    relay.sendall(b'CONNECT {target} HTTP/1.1\\r\\n\\r\\n')\n"
        "    print(relay.recv(500).split()[1].decode())\n"
        f"    relay.sendall({text!r})\n"
        "    print(relay.recv(500).decode())\n"
    )
    command = [sys.executable, folder / "relay.py", str(port), folder / "socket"]
    result = subprocess.run(
        [*command, sys.executable, "-c", client], capture_output=True, timeout=30, check=False
    )
    return result.stdout.split()


def test_the_relay_reaches_only_its_hosts(tmp_path: Path, echo: int) -> None:
    host = f"127.0.0.1:{echo}"
    with relay.Relay(tmp_path, [host]) as way:
        assert ask(tmp_path, "example.com:443", b"hello")[0] == b"403"
        assert ask(tmp_path, host, b"hello") == [b"200", b"HELLO"]
        assert way.refused == ["example.com:443"]


# ------------------------------------------------------------------------- the plan


def test_every_round_has_every_run_once_in_its_own_order() -> None:
    known = agents()
    runs = schedule(tasks.load(), "AB", [known["right"], known["wrong"]], 3)
    size = 14 * 2 * 2
    rounds = [runs[start : start + size] for start in range(0, len(runs), size)]
    assert [{run.repeat for run in batch} for batch in rounds] == [{1}, {2}, {3}]
    assert len({run.id for run in runs}) == 3 * size
    orders = [[run.id.rsplit("-", 1)[0] for run in batch] for batch in rounds]
    assert sorted(orders[0]) == sorted(orders[1])
    assert orders[0] != orders[1]
    assert runs == schedule(tasks.load(), "AB", [known["right"], known["wrong"]], 3)


def test_mantel_haenszel() -> None:
    # 6 runs in A where 4 are expected, and the hypergeometric variances 0.694 and 0.583.
    result = compare([Pair(4, 5, 1, 5), Pair(2, 5, 1, 5)])
    assert result
    assert result.difference == pytest.approx(0.4)
    assert result.p == pytest.approx(0.0768, abs=0.0001)
    # The variance of Sato: 0.4 * (1 * 5 - 4 * 5 + 1 * 5 - 2 * 5) / 20 + (17 + 11) / 20 over 5 ** 2.
    assert result.error == pytest.approx(0.2)


def test_one_run_of_each_task_has_an_interval() -> None:
    # With one run in each cell the variance is the one of McNemar for pairs.
    pairs = [Pair(1, 1, 0, 1)] * 3 + [Pair(0, 1, 1, 1), Pair(1, 1, 1, 1), Pair(0, 1, 0, 1)]
    result = compare(pairs)
    assert result
    assert result.difference == pytest.approx(2 / 6)
    assert result.error == pytest.approx(((4 - 2**2 / 6) / 6**2) ** 0.5)
    assert str(result) == "+33% ± 60% | 0.317"


@pytest.mark.parametrize(
    ("pairs", "text"),
    [
        ([Pair(1, 1, 0, 1)], "+100%, no interval | 0.317"),
        ([Pair(0, 5, 0, 5)], "+0%, no interval | 1.000"),
        ([Pair(1, 1, 0, 1), Pair(0, 3, 0, 0)], "+100%, no interval | 0.317"),
        ([Pair(0, 0, 1, 5), Pair(3, 5, 0, 0)], "None"),
        ([], "None"),
    ],
)
def test_runs_that_tell_no_interval(pairs: list[Pair], text: str) -> None:
    assert str(compare(pairs)) == text


def test_more_runs_give_more_power() -> None:
    few = comparison.power(0.4, 0.1, 2, 3, 200)
    many = comparison.power(0.4, 0.1, 15, 3, 200)
    assert few < many
    assert comparison.power(0.4, 0.4, 10, 3, 400) < 0.08
    table = comparison.power_table(50_000, 2.0, 20)
    assert len(table.splitlines()) == 5 + len(comparison.RATES)


# ------------------------------------------------------------------------- a whole run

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
    return Harness(sandbox, tmp_path / "templates", tmp_path / "results", Limits(seconds=60)), task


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
    assert (heard["turns"], heard["tokens"]["output"]) == (5, 500)
    record = harness.results / "small-A-wrong-1"
    assert "+    import depot.api.b  # noqa\n" in (record / "change.diff").read_text()
    assert list(harness.run_all(schedule([task], "AB", players, 1))) == []
    values = json.loads((record / "run.json").read_text())
    del values["grade"], values["graded_with"]
    (record / "run.json").write_text(json.dumps(values | {"turns": 77}))
    [resumed] = harness.run_all(schedule([task], "AB", players, 1))
    assert (resumed["turns"], resumed["grade"]["failed"]) == (77, broken)
    again = {r["run"]: r["grade"] for r in harness.grade_all([task], jobs=4)}
    assert again == {name: record["grade"] for name, record in done.items()}
    text = comparison.report(list(done.values()), [task])
    assert [line for line in text.splitlines() if line.startswith("## ")] == [
        "## listens",
        "## nothing",
        "## right",
        "## wrong",
    ]
    assert "| small | 1/1 | 0/1 | 0/1 | 1/1 |" in text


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
    [run] = schedule([task], "A", [agents()["nothing"]], 1)
    record = {"run": "one", "task": task.name, "condition": "A", "removed": []}
    record["played_with"] = harness._inputs(run)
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
    assert grade["faults"] == ["event-loop-waits: calls sleep in depot.services.a.slow"]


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


@contextmanager
def edited(harness: Harness, name: str) -> Iterator[Harness]:
    """The harness of a new command while one of the files a run depends on is another."""
    path = harness.templates.parent / name
    text = path.read_text()
    path.write_text(f"{text}\n")
    yield replace(harness, _digests={})
    path.write_text(text)


@pytest.fixture
def counted(tmp_path: Path) -> tuple[Agent, Path]:
    """An agent that writes a line for each start."""
    started = tmp_path / "started"
    result = json.dumps({"type": "result", "is_error": False})
    return Agent("counted", ("sh", "-c", f"echo x >>{started}; echo '{result}'")), started


def test_a_run_without_a_model_is_played_again_when_an_input_changed(
    small: tuple[Harness, tasks.Task],
    counted: tuple[Agent, Path],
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
    assert replace(harness, _digests={}).graded(runs[0]) is not None
    with edited(harness, "tools/bin/heki") as changed:
        assert len(list(changed.run_all(runs))) == 1
        assert started.read_text().split() == ["x", "x"]
        assert list(changed.run_all(runs)) == []


def test_the_validation_does_not_trust_an_old_grade(
    small: tuple[Harness, tasks.Task], monkeypatch: pytest.MonkeyPatch
) -> None:
    harness, task = small
    monkeypatch.setattr(cli, "_harness", lambda *_: replace(harness, _digests={}))
    monkeypatch.setattr(cli.tasks, "load", lambda _: [task])
    monkeypatch.setattr(cli.validation, "probe", lambda *_: {})
    monkeypatch.setattr(cli.validation, "AGENTS", ("right",))
    assert main(["validate"]) == 0
    with edited(harness, "tasks/small/hidden/test_feature.py"):
        (task.hidden / "test_feature.py").write_text(FEATURE.replace("42", "43"))
        assert main(["validate"]) == 1


def test_a_run_that_cost_money_is_neither_played_over_nor_mixed(
    small: tuple[Harness, tasks.Task], counted: tuple[Agent, Path]
) -> None:
    (harness, task), (agent, started) = small, counted
    first, second = schedule([task], "A", [replace(agent, hosts=("api.example.com:443",))], 2)
    [record] = harness.run_all([first])
    for name, part in (
        ("tasks/small/prompt.md", "ticket small"),
        ("templates/A/depot/api/b.py", "template A"),
        ("tools/bin/ruff", "tools"),
    ):
        with edited(harness, name) as changed:
            for run in (first, second):
                with pytest.raises(OtherInputsError, match=f"had another {part}: name another"):
                    changed.run_all([run])
    with pytest.raises(OtherInputsError, match="had another limits"):
        replace(harness, limits=Limits(seconds=5)).run_all([second])
    assert started.read_text().split() == ["x"]
    assert records(harness.results) == [record]


def test_a_new_grader_grades_a_paid_run_without_a_second_start(
    small: tuple[Harness, tasks.Task], counted: tuple[Agent, Path]
) -> None:
    (harness, task), (agent, started) = small, counted
    runs = schedule([task], "A", [replace(agent, hosts=("api.example.com:443",))], 1)
    [record] = harness.run_all(runs)
    with edited(harness, "tasks/small/hidden/test_feature.py") as changed:
        [again] = changed.run_all(runs)
    assert started.read_text().split() == ["x"]
    assert again["graded_with"] != record["graded_with"]
    assert again | {"graded_with": {}} == record | {"graded_with": {}}


def test_a_submission_is_not_graded_in_another_repository(
    small: tuple[Harness, tasks.Task], capsys: pytest.CaptureFixture[str]
) -> None:
    harness, task = small
    list(harness.run_all(schedule([task], "A", [agents()["right"]], 1)))
    with (
        edited(harness, "templates/A/depot/api/b.py") as changed,
        pytest.raises(UnfinishedError, match="1 that failed"),
    ):
        list(changed.grade_all([task]))
    assert "small-A-right-1 started from another template A" in capsys.readouterr().err


def test_the_report_tells_runs_that_do_not_belong_together() -> None:
    record = {
        "agent": "one",
        "run": "x",
        "task": "bin-swap",
        "condition": "A",
        "finished": True,
        "out_of_time": False,
        "tokens": {"cache_read": 0},
        "turns": 1,
        "seconds": 1,
        "grade": {"feature": [], "faults": [], "settings": [], "heki": [], "passed": True},
        "played_with": {"limits": "1", "template A": "2"},
        "graded_with": {"harness": "3"},
    }
    other = record | {"condition": "B", "played_with": {"limits": "1", "template B": "4"}}
    text = comparison.report([record, other], tasks.load(["bin-swap"]))
    assert "Not the same" not in text
    other |= {"played_with": {"limits": "9"}, "graded_with": {"harness": "8"}}
    text = comparison.report([record, other], tasks.load(["bin-swap"]))
    assert "**Not the same for all runs: limits. So these runs are not one measurement.**" in text
    assert "**Not the same for all runs: harness. So run `grade`" in text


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


def test_no_model_is_reached_without_a_word(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)
    command = ["--state", str(tmp_path), "run", "--agent", "claude-code"]
    with pytest.raises(SystemExit, match="costs money: add --allow-model-calls"):
        main(command)
    with pytest.raises(SystemExit, match="needs ANTHROPIC_API_KEY"):
        main([*command, "--allow-model-calls"])
    monkeypatch.setenv("ANTHROPIC_API_KEY", "none")
    with pytest.raises(SystemExit, match="needs --model"):
        main([*command, "--allow-model-calls"])


def test_each_model_has_results_of_its_own() -> None:
    agent = agents()["claude-code"].with_model("maker/large")
    assert agent.command[agent.command.index("--model") + 1] == "maker/large"
    [run] = schedule(tasks.load(["bin-swap"]), "A", [agent], 1)
    assert run.id == "bin-swap-A-claude-code@maker%2Flarge-1"
    models = ["maker/large", "maker-large", "maker%2Flarge", "maker@large", "Maker/large"]
    assert len({agents()["claude-code"].with_model(model).name for model in models}) == len(models)


def test_the_command_starts_from_the_folder() -> None:
    result = subprocess.run(
        [sys.executable, ROOT / "scripts/agent_eval", "power", "--simulations", "2"],
        capture_output=True,
        text=True,
        check=True,
        env=os.environ | {"PYTHONDONTWRITEBYTECODE": "1"},
    )
    assert "| 60% | 30% |" in result.stdout
