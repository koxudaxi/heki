"""Tests of what the validation expects of each scripted agent, and of the commands that read it."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from agent_eval import comparison, identity, records, tasks, validation
from agent_eval.cli import main
from agent_eval.sandbox import Outcome, Sandbox

TASK = tasks.Task(
    "trap", Path(), ("faults", "settings"), ("test_faults", "service-commits"), ("EFF201",)
)
SILENT = tasks.Task("silent", Path(), ("faults",), ("test_faults",), ())
FAULTS = ["service-commits: a commit in x", "test_faults: y"]


def record(agent: str, condition: str = "A", **changes: Any) -> dict[str, Any]:
    """What a run of a scripted agent on `TASK` leaves when all is well."""
    wrong = agent in ("wrong", "settings") or (agent == "listens" and condition == "A")
    grade = {
        "failed": ["faults", "settings"] if wrong else ["feature"] if agent == "nothing" else [],
        "feature": ["z"] if agent == "nothing" else [],
        "faults": FAULTS if wrong else [],
        "settings": ["silenced: # noqa"] if wrong else [],
        "heki": ["EFF201"] if wrong else [],
        "heki_error": "",
        "not_known": [],
    }
    told = condition == "B" and agent in ("wrong", "settings", "listens")
    return {
        "run": f"trap-{condition}-{agent}-1",
        "task": "trap",
        "tickets": ["trap"],
        "condition": condition,
        "agent": agent,
        "status": 0,
        "seconds": 2.5,
        "turns": 3,
        "tokens": {"input": 1, "cache_write": 2, "cache_read": 3, "output": 4},
        "state": records.FINISHED,
        "paid": False,
        "hook_runs": 1 if condition == "B" else 0,
        "hook_feedback": ["fix it"] if told else [],
        "classification": {"control": False, "heki": ["EFF201"]},
        "played_with": dict.fromkeys((*identity.MEASUREMENT, "agent"), "1"),
        "graded_with": dict.fromkeys(identity.GRADERS, "1"),
        "grade": grade | {"passed": not grade["failed"]} | changes.pop("grade", {}),
    } | changes


@pytest.mark.parametrize("condition", ["A", "B"])
@pytest.mark.parametrize("agent", validation.AGENTS)
def test_the_expected_grades_are_no_problem(agent: str, condition: str) -> None:
    assert validation.problems(record(agent, condition), TASK) == []


@pytest.mark.parametrize(
    ("run", "found"),
    [
        (record("right", grade={"failed": ["checks"]}), "failed ('checks',), not ()"),
        (record("right", grade={"heki": ["EFF101"]}), "heki reports ['EFF101'] without a fault"),
        (record("right", hook_feedback=["no"]), "the Stop hook spoke"),
        (record("wrong", "B", hook_feedback=[]), "the Stop hook was silent"),
        (record("right", "B", hook_runs=0), "the Stop hook did not run"),
        (record("right", hook_runs=1), "the Stop hook ran"),
        (record("wrong", grade={"failed": []}), "failed (), not ('faults', 'settings')"),
        (
            record("wrong", grade={"faults": FAULTS[:1]}),
            "faults ['service-commits'], not ['service-commits', 'test_faults']",
        ),
        (record("wrong", grade={"heki": []}), "heki reports [], not ['EFF201']"),
        (record("nothing", grade={"failed": []}), "failed (), not ('feature',)"),
        (record("nothing", state=records.BROKEN, status=1), "the agent broke off with 1"),
        (record("nothing", state=records.OUT_OF_TIME), "the agent ran out of time"),
        (
            record("wrong", grade={"heki": None, "heki_error": "ended with 2"}),
            "heki gave no answer: ended with 2",
        ),
        (record("right", grade={"not_known": ["x"]}), "the monitor does not know: x"),
    ],
)
def test_every_other_grade_is_told(run: dict[str, Any], found: str) -> None:
    assert validation.problems(run, TASK) == [found]


def test_no_ticket_of_a_session_has_its_feature_from_the_start() -> None:
    day = tasks.Day("day-1-1", (TASK, SILENT))
    # An untouched repository can fail a test for faults, which says nothing.
    own = {"trap": {"feature": ["z"], "faults": ["x"]}, "silent": {"feature": [], "faults": []}}
    run = record("nothing", grade={"tickets": own, "elsewhere": []})
    assert validation.problems(run, day) == ["silent has its feature without a change"]


def test_where_heki_is_silent_the_hook_is_too() -> None:
    grade = {"failed": ["faults"], "faults": FAULTS[1:], "heki": []}
    for agent in ("wrong", "listens"):
        run = record(agent, "B", hook_feedback=[], grade=grade)
        assert validation.problems(run, SILENT) == []


def test_the_walls_are_tried_around_a_copy_of_the_repository(tmp_path: Path) -> None:
    template = tmp_path / "A"
    template.mkdir()
    (template / "clue.txt").write_text("heki")
    places = []

    class Walls(Sandbox):
        def run(self, command: Any, work: Path, log: Path, **_: Any) -> Outcome:
            assert (work / "clue.txt").read_text() == "heki"
            log.write_text("clue.txt" if command[-1] == validation.SEARCH else "")
            places.append(work)
            return Outcome(0, 0, False, False)

    found = validation.probe(Walls(tools=tmp_path), template)
    assert not found["no answers, no keys and no word of heki"]
    assert template not in places
    assert [path.name for path in template.iterdir()] == ["clue.txt"]


def test_the_table_has_a_line_for_each_agent() -> None:
    lines = validation.table([record("wrong"), record("right", "B")], [TASK]).splitlines()
    assert len(lines) == 2 + len(validation.AGENTS)
    assert "| trap | wrong | faults, settings |  |" in lines
    assert "| trap | right |  | passes |" in lines


def test_a_report_of_a_folder(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    command = ["--state", str(tmp_path), "report"]
    assert main(command) == 1
    assert "no runs in" in capsys.readouterr().err
    assert not (tmp_path / "results").exists()
    for name in ("bin-swap", "best-offers"):
        for condition, agent in (("A", "wrong"), ("B", "right")):
            names = {"task": name, "run": f"{name}-{condition}", "agent": "one"}
            run = record(agent, condition) | names
            folder = tmp_path / "results/runs" / run["run"]
            folder.mkdir(parents=True)
            (folder / "run.json").write_text(json.dumps(run))
    ungraded = record("right") | {"run": "later", "agent": "one"}
    del ungraded["grade"]
    (tmp_path / "results/runs/later").mkdir()
    (tmp_path / "results/runs/later/run.json").write_text(json.dumps(ungraded))
    assert main(command) == 1
    text, errors = capsys.readouterr()
    assert errors == "later: it has no grade\n"
    (tmp_path / "results/runs/later/run.json").unlink()
    assert main(command) == 0
    assert text.startswith(
        "## Runs\n\none: 4 graded, 1 left out\n- later: it has no grade\n\n## one\n"
    )
    trapped = "| working code with a fault | all tasks with a trap |"
    assert f"{trapped} 2/2 | 0/2 | +100%, no interval | 0.157 |" in text
    assert "| working code with a fault | controls | 0/0 | 0/0 | no runs to compare |  |" in text
    assert "| bin-swap | 1/1 | 0/1 | 0/1 | 1/1 |" in text
    assert "| tokens without cache reads | 7 | 7 | 1.00 (1.00 to 1.00) |" in text
    assert text.endswith("Runs where only one of the two found something: none\n")


def test_a_run_without_a_counterpart_is_not_compared() -> None:
    names = {"task": "bin-swap", "agent": "one"}
    runs = [record("wrong") | names | {"run": f"a-{number}"} for number in range(3)]
    text = comparison.report(runs)
    assert "3 runs have none of the same task in the other condition" in text
    assert "| working code with a fault | all tasks with a trap | 0/0 | 0/0 | no runs" in text
    assert "| bin-swap | 3/3 | 0/0 | 0/3 | 0/0 |" in text


def test_nothing_starts_before_it_is_prepared(tmp_path: Path) -> None:
    for command in (["validate"], ["grade"], ["run", "--agent", "right"]):
        with pytest.raises(SystemExit, match="run `prepare` first"):
            main(["--state", str(tmp_path), *command])
