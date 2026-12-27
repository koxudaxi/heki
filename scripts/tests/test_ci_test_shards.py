"""Tests of `ci_test_shards.py`: every test runs in exactly one shard, however stale the table is."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

import ci_test_shards as shards
import pytest

CONFIGURATIONS = [
    "linux-coverage",
    "macos",
    "windows",
]
TABLE = shards.read_table(shards.table_path("linux-coverage"))


def test_there_is_one_table_per_configuration() -> None:
    assert sorted(p.stem for p in shards.TABLES.glob("*.tsv")) == CONFIGURATIONS
    assert not shards.TABLES.with_name("ci_test_durations.tsv").exists()


@pytest.mark.parametrize("name", CONFIGURATIONS)
def test_the_table_lists_only_names_the_filterset_can_spell(name: str) -> None:
    table = shards.read_table(shards.table_path(name))
    assert table
    assert [
        t
        for t in table
        if not shards.NAME.fullmatch(t[1]) or not shards.NAME.fullmatch(t[2])
    ] == []
    assert [t for t in table if t[0] < shards.SLOW_SECONDS] == []


@pytest.mark.parametrize(
    "name", ["", "missing", "../ci_test_shards", "linux_coverage", "macos.tsv"]
)
def test_a_name_that_is_no_table_is_an_error_not_a_fallback(name: str) -> None:
    with pytest.raises(SystemExit, match="no duration table"):
        shards.table_path(name)


def test_the_plan_reads_the_table_it_is_given(tmp_path: Path) -> None:
    """Each configuration plans from its own table; the filter names the slow tests of that one."""
    out = tmp_path / "shard.toml"
    for name in CONFIGURATIONS:
        table = shards.read_table(shards.table_path(name))
        argv = [
            "plan",
            "--table",
            name,
            "--shard",
            "1",
            "--shards",
            "3",
            "--out",
            str(out),
        ]
        with pytest.MonkeyPatch.context() as patch:
            patch.setattr("sys.argv", ["ci_test_shards.py", *argv])
            assert shards.main() == 0
        assert out.read_text() == shards.plan(table, 1, 3, "")
    plans = {
        n: shards.plan(shards.read_table(shards.table_path(n)), 1, 3, "")
        for n in CONFIGURATIONS
    }
    assert len(set(plans.values())) == len(CONFIGURATIONS)


def test_durations_write_the_table_of_their_configuration(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    log = tmp_path / "run.log"
    log.write_text("         PASS [  12.000s] (  1/1) heki::lsp_oracle editing::a\n")
    monkeypatch.setattr(shards, "TABLES", tmp_path / "tables")
    monkeypatch.setattr(
        "sys.argv",
        ["ci_test_shards.py", "durations", "--table", "macos", str(log)],
    )
    assert shards.main() == 0
    assert shards.read_table(tmp_path / "tables" / "macos.tsv") == [
        (12.0, "heki::lsp_oracle", "editing::a")
    ]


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
    """The shards of a run that leaves binaries out split the other slow tests evenly."""
    config = tomllib.loads(shards.plan(TABLE, 1, 2, "heki::lsp_oracle"))["profile"][
        "default"
    ]
    assert config["default-filter"].endswith(") & not binary_id(=heki::lsp_oracle)")
    kept = [t for t in TABLE if t[1] != "heki::lsp_oracle"]
    assert kept and len(kept) < len(TABLE)
    filters = [o["filter"] for o in config["overrides"]]
    assert filters == [shards.selector(t) for t in shards.assign(kept, 2)[0]]

    multi = tomllib.loads(
        shards.plan(TABLE, 1, 2, "heki::lsp_oracle,heki::part1")
    )["profile"]["default"]
    assert multi["default-filter"].endswith(
        ") & not binary_id(=heki::lsp_oracle)) & not binary_id(=heki::part1)"
    )
    kept_multi = [t for t in TABLE if t[1] not in {"heki::lsp_oracle", "heki::part1"}]
    assert [o["filter"] for o in multi["overrides"]] == [
        shards.selector(t) for t in shards.assign(kept_multi, 2)[0]
    ]


def test_an_empty_table_leaves_every_test_to_the_name_length() -> None:
    assert shards.shard_filter([], 3, 4) == "(test(/^(?:.{4})*.{2}$/))"


def test_the_durations_of_logs_are_read_and_averaged(tmp_path: Path) -> None:
    first = tmp_path / "first.log"
    second = tmp_path / "second.log"
    line = "2026-01-01T00:00:00.0000000Z         PASS [{:>8}s] ({:>3}/9) heki::lsp_oracle {}\n"
    first.write_text(
        line.format("10.000", 1, "editing::a") + line.format("2.000", 2, "editing::b")
    )
    second.write_text(
        line.format("40.000", 1, "editing::a") + line.format("8.000", 2, "editing::b")
    )
    # The second group is scaled down to the first one's total, so `a` is 10 s in both and `b` is
    # below the slow limit.
    assert shards.measure([[first], [second]]) == [
        (10.0, "heki::lsp_oracle", "editing::a")
    ]
