#!/usr/bin/env python3
"""Splits the archived tests of a CI run into shards that take equally long.

`plan` writes the nextest configuration of one shard (`--config-file`): the tests it runs, as the
profile's `default-filter`, and the order it starts the slow ones in, as priorities. Every shard
computes the same split from the duration table of its configuration, so no test is lost or run
twice. There is one table per configuration in `scripts/ci_test_durations/`, because the same test
takes a different time on each platform and at each optimization level:

- `linux-coverage`, `macos-pull-request`, `macos-full`, `windows-pull-request`, `windows-full`
  (a pull request builds macOS and Windows at a lower level and leaves `lsp_oracle` out; every
  other run is `full`).

The split:

- A test listed in the table (the slow ones) goes to the shard with the least work so far, slowest
  first.
- Every other test goes to the shard whose number is the length of the test's name modulo the
  number of shards. The names of the fast tests are spread evenly by their length, and a test the
  table does not list yet (a new one) is run by exactly one shard.
- A binary the run leaves out (`--skip-binary`) takes no part in the split, so the shards of the
  tests that do run stay balanced.

A table is a measurement and not an input of correctness: a stale one only unbalances the shards.
`durations --table NAME` writes it again from the logs of runs of that configuration (the
`nextest run` output of its shards; `gh api repos/OWNER/REPO/actions/jobs/ID/logs` fetches one).

    ci_test_shards.py plan --table NAME --shard K --shards N [--skip-binary BINARY_ID] --out nextest.toml
    ci_test_shards.py durations --table NAME LOG,LOG,... [LOG,LOG,...]
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

TABLES = Path(__file__).with_name("ci_test_durations")
# A test whose measured time is below this many seconds is left to the spread by name length.
SLOW_SECONDS = 5.0
ANSI = re.compile(r"\x1b\[[0-9;]*m")
RESULT = re.compile(r"\bPASS\s+\[\s*([\d.]+)s\]\s+\(\s*\d+/\d+\)\s+(\S+)\s+(\S+)")
NAME = re.compile(r"[A-Za-z0-9_:]+")
NAME_OF_TABLE = re.compile(r"[a-z]+(?:-[a-z]+)*")

SlowTest = tuple[float, str, str]


def table_path(name: str) -> Path:
    """The file of the table `name`; a name that is not a table's is an error, not a fallback."""
    path = TABLES / f"{name}.tsv"
    if not NAME_OF_TABLE.fullmatch(name) or not path.is_file():
        known = ", ".join(sorted(p.stem for p in TABLES.glob("*.tsv")))
        raise SystemExit(f"no duration table {name!r}; tables: {known}")
    return path


def read_table(path: Path) -> list[SlowTest]:
    tests = []
    for line in path.read_text().splitlines():
        if line and not line.startswith("#"):
            seconds, binary, name = line.split("\t")
            tests.append((float(seconds), binary, name))
    return tests


def assign(tests: list[SlowTest], shards: int) -> list[list[SlowTest]]:
    """Longest processing time first: each test goes to the shard with the least work."""
    loads = [0.0] * shards
    parts: list[list[SlowTest]] = [[] for _ in range(shards)]
    for test in sorted(tests, key=lambda t: (-t[0], t[1], t[2])):
        index = loads.index(min(loads))
        loads[index] += test[0]
        parts[index].append(test)
    return parts


def selector(test: SlowTest) -> str:
    _, binary, name = test
    assert NAME.fullmatch(binary) and NAME.fullmatch(name), test
    return f"(binary_id(={binary}) & test(={name}))"


def shard_filter(tests: list[SlowTest], shard: int, shards: int) -> str:
    """The filterset of shard `shard` (1-based) of `shards`."""
    mine = assign(tests, shards)[shard - 1]
    by_length = f"test(/^(?:.{{{shards}}})*.{{{shard - 1}}}$/)"
    unlisted = (
        f"not ({' | '.join(map(selector, tests))}) & {by_length}"
        if tests
        else by_length
    )
    return " | ".join([*map(selector, mine), f"({unlisted})"])


def plan(tests: list[SlowTest], shard: int, shards: int, skipped_binary: str) -> str:
    if skipped_binary:
        assert NAME.fullmatch(skipped_binary), skipped_binary
        tests = [t for t in tests if t[1] != skipped_binary]
    expression = shard_filter(tests, shard, shards)
    if skipped_binary:
        expression = f"({expression}) & not binary_id(={skipped_binary})"
    lines = ["[profile.default]", f"default-filter = '{expression}'"]
    longest = max((t[0] for t in tests), default=1.0)
    for test in assign(tests, shards)[shard - 1]:
        priority = max(1, round(100 * test[0] / longest))
        lines += [
            "",
            "[[profile.default.overrides]]",
            f"filter = '{selector(test)}'",
            f"priority = {priority}",
        ]
    return "\n".join(lines) + "\n"


def parse_durations(log: Path) -> dict[tuple[str, str], float]:
    found = {}
    for line in log.read_text(errors="replace").splitlines():
        if match := RESULT.search(ANSI.sub("", line)):
            found[(match[2], match[3])] = float(match[1])
    return found


def measure(groups: list[list[Path]]) -> list[SlowTest]:
    """Averages the groups' times, each group scaled to the total of the first one."""
    runs = []
    for group in groups:
        merged: dict[tuple[str, str], float] = {}
        for log in group:
            merged.update(parse_durations(log))
        runs.append(merged)
    scales = [sum(runs[0].values()) / sum(run.values()) for run in runs]
    names = set().union(*runs)
    averaged = {
        key: sum(run.get(key, 0.0) * scale for run, scale in zip(runs, scales))
        / len(runs)
        for key in names
    }
    slow = [(round(s, 1), b, n) for (b, n), s in averaged.items() if s >= SLOW_SECONDS]
    return sorted(slow, key=lambda t: (-t[0], t[1], t[2]))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    plan_parser = commands.add_parser("plan")
    plan_parser.add_argument(
        "--table", required=True, help="the configuration's duration table"
    )
    plan_parser.add_argument("--shard", type=int, required=True)
    plan_parser.add_argument("--shards", type=int, required=True)
    plan_parser.add_argument(
        "--skip-binary", default="", help="a binary id this run leaves out"
    )
    plan_parser.add_argument("--out", type=Path, required=True)
    durations_parser = commands.add_parser("durations")
    durations_parser.add_argument("--table", required=True, help="the table to write")
    durations_parser.add_argument(
        "groups", nargs="+", help="comma-separated logs of one platform"
    )
    args = parser.parse_args()
    if args.command == "plan":
        if not 1 <= args.shard <= args.shards:
            parser.error("--shard must be between 1 and --shards")
        args.out.write_text(
            plan(
                read_table(table_path(args.table)),
                args.shard,
                args.shards,
                args.skip_binary,
            )
        )
        return 0
    if not NAME_OF_TABLE.fullmatch(args.table):
        parser.error("--table is lower-case words joined by dashes")
    slow = measure([[Path(p) for p in group.split(",")] for group in args.groups])
    header = (
        "# Seconds of the slow tests of nextest runs, scaled to the first group of logs and averaged\n"
        "# over the groups; see scripts/ci_test_shards.py. seconds <TAB> binary id <TAB> test\n"
    )
    TABLES.mkdir(exist_ok=True)
    (TABLES / f"{args.table}.tsv").write_text(
        header + "".join(f"{s}\t{b}\t{n}\n" for s, b, n in slow)
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
