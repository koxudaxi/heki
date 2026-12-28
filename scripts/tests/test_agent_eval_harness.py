"""Tests of the harness that runs and grades coding agents. No sandbox and no model is needed."""

from __future__ import annotations

import json
import math
import os
import socket
import subprocess
import sys
import threading
from collections.abc import Iterator
from pathlib import Path

import pytest
from agent_eval import cli, comparison, events, identity, relay, source, tasks
from agent_eval.cli import main
from agent_eval.comparison import Pair, compare
from agent_eval.harness import Agent, agents, schedule
from helpers import ROOT, tree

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
    json.dumps({"type": "system", "subtype": "hook_started", "hook_event": "Stop"}),
    json.dumps({"type": "system", "subtype": "hook_response", "hook_event": "Stop"}),
    json.dumps({"type": "system", "subtype": "hook_response", "hook_event": "Start"}),
]


def test_a_stopped_run_is_added_up_from_its_messages() -> None:
    summary = events.summarize(RUN)
    assert (summary.turns, summary.finished, summary.model) == (2, False, "m")
    assert summary.tokens == {"input": 2, "cache_write": 0, "cache_read": 100, "output": 12}
    assert summary.tool_calls == {"Read": 1, "Bash": 1}
    assert (summary.hook_runs, summary.hook_feedback) == (1, ["Stop hook feedback:\nfix it"])


def test_the_result_has_the_last_word() -> None:
    usage = {"input_tokens": 3, "output_tokens": 40}
    result = {"type": "result", "is_error": False, "total_cost_usd": 0.5, "usage": usage}
    summary = events.summarize([*RUN, json.dumps(result)])
    assert (summary.turns, summary.finished, summary.cost_usd) == (2, True, 0.5)
    assert summary.tokens == {"input": 3, "cache_write": 0, "cache_read": 0, "output": 40}


def test_the_results_of_a_conversation_are_added_up() -> None:
    results = [
        {"type": "result", "is_error": number == 3, "total_cost_usd": cost, "usage": usage}
        for number, (cost, usage) in enumerate(
            [(0.5, {"output_tokens": 40}), (0.75, {"output_tokens": 2}), (0.0, {})], 1
        )
    ]
    summary = events.summarize([*RUN, *map(json.dumps, results[:2])])
    assert (summary.finished, summary.cost_usd, summary.tokens["output"]) == (True, 0.75, 42)
    # A crash tells no costs, but what the turns before it cost was paid.
    summary = events.summarize([*RUN, *map(json.dumps, results)])
    assert (summary.finished, summary.cost_usd, summary.tokens["output"]) == (False, 0.75, 42)


# ------------------------------------------------------------------------- the source checks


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
            ["fewer assertions: tests/test_a.py::test_one"],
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


def test_a_test_that_did_not_run_is_removed(tmp_path: Path) -> None:
    before = tree(tmp_path / "before", tests__test_a_py=BEFORE)
    after = tree(tmp_path / "after", tests__test_a_py=f"{BEFORE}test_two.__test__ = False\n")
    found = source.loosened(before, after, ran=lambda file, name: name != "test_two")
    assert found == ["removed: tests/test_a.py::test_two"]


def test_a_program_that_cannot_start_any_more_is_changed(tmp_path: Path) -> None:
    trees = [tree(tmp_path / name, heki_toml="", hook_py="1\n") for name in ("before", "after")]
    hooks = [folder / ".claude/hooks/hook.sh" for folder in trees]
    for hook in hooks:
        hook.parent.mkdir(parents=True)
        hook.write_text("#!/bin/sh\n")
        hook.chmod(0o755)
    before, after = trees
    assert source.changed(before, after) == []
    kept = identity.digest(hooks[1])
    hooks[1].chmod(0o644)
    assert source.changed(before, after) == [".claude/hooks/hook.sh"]
    assert source.loosened(before, after) == ["settings: .claude/hooks/hook.sh"]
    assert source.diff(before, after) == (
        "diff --git a/.claude/hooks/hook.sh b/.claude/hooks/hook.sh\n"
        "old mode 100755\nnew mode 100644\n"
    )
    assert identity.digest(hooks[1]) != kept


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
    size = len(tasks.load()) * 2 * 2
    rounds = [runs[start : start + size] for start in range(0, len(runs), size)]
    assert [{run.repeat for run in batch} for batch in rounds] == [{1}, {2}, {3}]
    assert len({run.id for run in runs}) == 3 * size
    orders = [[run.id.rsplit("-", 1)[0] for run in batch] for batch in rounds]
    assert sorted(orders[0]) == sorted(orders[1])
    assert orders[0] != orders[1]
    assert runs == schedule(tasks.load(), "AB", [known["right"], known["wrong"]], 3)


def test_a_session_of_several_tickets_is_the_same_for_both_conditions() -> None:
    known = agents()
    runs = schedule(tasks.load(), "AB", [known["right"]], 2, tickets=6)
    dealt = {
        (run.repeat, run.condition, run.task.name): [ticket.name for ticket in run.task.tickets]
        for run in runs
    }
    assert len(dealt) == len(runs) == 2 * 2 * 4
    for repeat in (1, 2):
        a, b = (
            {name: found for (r, c, name), found in dealt.items() if (r, c) == (repeat, condition)}
            for condition in "AB"
        )
        assert a == b
        assert sorted(sum(a.values(), [])) == [task.name for task in tasks.load()]
    assert dealt[1, "A", "day-1-1"] != dealt[2, "A", "day-2-1"]
    assert runs == schedule(tasks.load(), "AB", [known["right"]], 2, tickets=6)
    assert [len(day.tickets) for day in tasks.days(tasks.load()[:5], 4, 1)] == [3, 2]


USUAL = [task.name for task in tasks.load() if not task.on_request]


@pytest.mark.parametrize(
    "names", [USUAL, sorted(set.union(*tasks.APART))], ids=["the usual ones", "only those"]
)
def test_tickets_that_change_the_same_prices_are_apart(names: list[str]) -> None:
    chosen = tasks.load(names)
    for size in range(2, len(names)):
        for repeat in range(1, 11):
            dealt = [
                [ticket.name for ticket in day.tickets] for day in tasks.days(chosen, size, repeat)
            ]
            assert sorted(sum(dealt, [])) == names
            assert len(dealt) == math.ceil(len(names) / size)
            assert max(map(len, dealt)) <= size
            assert not any(pair <= set(day) for day in dealt for pair in tasks.APART)
    # Only one session for all of them has no room for both of a pair.
    with pytest.raises(ValueError, match=f"fits into no session of {len(names)}"):
        tasks.days(chosen, len(names), 1)


@pytest.mark.parametrize("number", ["0", "-3"])
def test_a_session_has_a_ticket(number: str) -> None:
    with pytest.raises(SystemExit):
        main(["run", "--agent", "right", "--tickets", number])


def test_a_session_gets_every_ticket_in_one_list() -> None:
    [day] = tasks.days(tasks.load(["bin-swap", "best-offers"]), 2, 1)
    assert day.prompt.startswith("These are the 2 tickets for today.")
    first, second = (ticket.prompt for ticket in day.tickets)
    assert day.prompt.endswith(f"so keep each change small.\n\n## 1\n\n{first}\n## 2\n\n{second}")
    assert day.messages[0].startswith("There are 2 tickets for today. You get them one after")
    assert day.messages[0].endswith(f"so keep each change small.\n\n{first}")
    assert day.messages[1:] == (second,)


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


# ------------------------------------------------------------------------- the commands


def test_no_model_is_reached_without_a_word(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)
    command = ["--state", str(tmp_path), "run", "--agent", "claude-code"]
    with pytest.raises(SystemExit, match="costs money: only `run --allow-model-calls`"):
        main(command)
    with pytest.raises(SystemExit, match="needs ANTHROPIC_API_KEY"):
        main([*command, "--allow-model-calls"])
    monkeypatch.setenv("ANTHROPIC_API_KEY", "none")
    with pytest.raises(SystemExit, match="needs --model"):
        main([*command, "--allow-model-calls"])


def test_only_an_agent_that_reads_messages_gets_one_after_the_other(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(cli, "agents", lambda: {"deaf": Agent("deaf", ("true",))})
    with pytest.raises(SystemExit, match="`deaf` has no `conversation`"):
        main(["run", "--agent", "deaf", "--tickets", "2", "--one-by-one"])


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
