"""Tests of `ci_test_shards.py`: every test runs in exactly one shard, however stale the table is."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

import ci_test_shards as shards
import pytest

TABLE = shards.read_table(shards.TABLE)


def test_the_table_lists_only_names_the_filterset_can_spell() -> None:
    assert TABLE
    assert [t for t in TABLE if not shards.NAME.fullmatch(t[2])] == []
    assert [t for t in TABLE if t[0] < shards.SLOW_SECONDS] == []


@pytest.mark.parametrize("count", [1, 2, 4, 6, 12])
def test_the_slow_tests_are_split_without_loss_or_repeat(count: int) -> None:
    parts = shards.assign(TABLE, count)
    assert sorted(t for part in parts for t in part) == sorted(TABLE)


@pytest.mark.parametrize("count", [4, 12])
def test_the_split_is_balanced(count: int) -> None:
    loads = [sum(t[0] for t in part) for part in shards.assign(TABLE, count)]
    assert max(loads) - min(loads) <= TABLE[0][0]


@pytest.mark.parametrize("count", [1, 3, 5])
def test_a_test_the_table_lacks_is_in_exactly_one_shard(count: int) -> None:
    """The fast tests are told by the length of their names modulo the number of shards."""
    names = [f"module::test_{'x' * length}" for length in range(1, 40)]
    for name in names:
        owners = []
        for shard in range(1, count + 1):
            expression = shards.shard_filter(TABLE, shard, count)
            (regex,) = re.findall(r"test\(/(.*?)/\)", expression)
            if re.search(regex, name):
                owners.append(shard)
        assert len(owners) == 1


def test_the_plan_is_a_nextest_configuration(tmp_path: Path) -> None:
    config = tomllib.loads(shards.plan(TABLE, 2, 5, ""))["profile"]["default"]
    priorities = [o["priority"] for o in config["overrides"]]
    assert priorities == sorted(priorities, reverse=True)
    assert len(priorities) == len(shards.assign(TABLE, 5)[1])
    assert all(1 <= p <= 100 for p in priorities)


def test_a_skipped_binary_takes_no_part_in_the_split() -> None:
    """The shards of a run that leaves `lsp_oracle` out split the other slow tests evenly."""
    config = tomllib.loads(shards.plan(TABLE, 1, 2, "heki::lsp_oracle"))["profile"]["default"]
    assert config["default-filter"].endswith(") & not binary_id(=heki::lsp_oracle)")
    kept = [t for t in TABLE if t[1] != "heki::lsp_oracle"]
    assert kept and len(kept) < len(TABLE)
    filters = [o["filter"] for o in config["overrides"]]
    assert filters == [shards.selector(t) for t in shards.assign(kept, 2)[0]]


def test_an_empty_table_leaves_every_test_to_the_name_length() -> None:
    assert shards.shard_filter([], 3, 4) == "(test(/^(?:.{4})*.{2}$/))"


def test_the_durations_of_logs_are_read_and_averaged(tmp_path: Path) -> None:
    first = tmp_path / "first.log"
    second = tmp_path / "second.log"
    line = "2026-01-01T00:00:00.0000000Z         PASS [{:>8}s] ({:>3}/9) heki::lsp_oracle {}\n"
    first.write_text(line.format("10.000", 1, "editing::a") + line.format("2.000", 2, "editing::b"))
    second.write_text(line.format("40.000", 1, "editing::a") + line.format("8.000", 2, "editing::b"))
    # The second group is scaled down to the first one's total, so `a` is 10 s in both and `b` is
    # below the slow limit.
    assert shards.measure([[first], [second]]) == [(10.0, "heki::lsp_oracle", "editing::a")]
