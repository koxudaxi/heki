"""The functions the generated modules are put together from, each with the test that covers it.

A fragment is a `string.Template`. `$Cls`, `$name`, `$first` and the like come from the `Record`.
`uses` lists what the code imports, `needs` the other fragments it calls.
"""

from __future__ import annotations

from dataclasses import dataclass, replace


@dataclass(frozen=True)
class Fragment:
    name: str
    code: str
    test: str
    uses: tuple[str, ...] = ()
    needs: tuple[str, ...] = ()
    test_uses: tuple[str, ...] = ()


ITERABLE = "collections.abc.Iterable"
SEQUENCE = "collections.abc.Sequence"
DATE = "datetime.date"
TIMEDELTA = "datetime.timedelta"
REPLACE = "dataclasses.replace"

# --------------------------------------------------------------------------- calculations

DOMAIN = (
    Fragment(
        "total",
        '''
def total_$first(items: Iterable[$Figures]) -> int:
    """The $first of all $pwords together."""
    return sum(item.$first for item in items)
''',
        "    assert total_$first(ITEMS) == 12 + 30 + 7\n",
        (ITERABLE,),
    ),
    Fragment(
        "average",
        '''
def average_$first(items: Iterable[$Figures]) -> int:
    """The mean of $first, rounded to a whole number, and 0 when there is nothing to count."""
    values = [item.$first for item in items]
    if not values:
        return 0
    return round(sum(values) / len(values))
''',
        "    assert average_$first(ITEMS) == 16\n    assert average_$first([]) == 0\n",
        (ITERABLE,),
    ),
    Fragment(
        "by_group",
        '''
def ${first}_by_$group(items: Iterable[$Figures]) -> dict[str, int]:
    """The $first of each $group, the $group with the most first."""
    sums: dict[str, int] = {}
    for item in items:
        sums[item.$group] = sums.get(item.$group, 0) + item.$first
    return dict(sorted(sums.items(), key=lambda entry: (-entry[1], entry[0])))
''',
        '    assert ${first}_by_$group(ITEMS) == {"$g1": 30, "$g0": 19}\n',
        (ITERABLE,),
    ),
    Fragment(
        "largest",
        '''
def largest(items: Iterable[$Figures], count: int = $n) -> list[$Figures]:
    """The $pwords with the most $first, at most `count` of them."""
    return sorted(items, key=lambda item: (-item.$first, item.code))[:count]
''',
        '    assert [item.code for item in largest(ITEMS, 2)] == ["B-2", "A-1"]\n',
        (ITERABLE,),
    ),
    Fragment(
        "over_plan",
        '''
def over_plan(items: Iterable[$Figures]) -> list[str]:
    """The codes of the $pwords whose $first went past $second."""
    return sorted(item.code for item in items if item.$first > item.$second)
''',
        '    assert over_plan(ITEMS) == ["B-2"]\n',
        (ITERABLE,),
    ),
    Fragment(
        "merged",
        '''
def merged(items: Iterable[$Figures]) -> list[$Figures]:
    """One entry for each code, with the sums of the entries that share it."""
    found: dict[str, $Figures] = {}
    for item in items:
        seen = found.get(item.code)
        if seen is None:
            found[item.code] = item
            continue
        found[item.code] = replace(
            seen,
            $first=seen.$first + item.$first,
            $second=seen.$second + item.$second,
            $day=min(seen.$day, item.$day),
        )
    return [found[code] for code in sorted(found)]
''',
        "    assert merged([*ITEMS, ITEMS[0]])[0].$first == 24\n"
        "    assert len(merged([*ITEMS, *ITEMS])) == 3\n",
        (ITERABLE, REPLACE),
    ),
    Fragment(
        "running",
        '''
def running_$first(items: Sequence[$Figures]) -> list[int]:
    """The $first so far after each of the $pwords."""
    sums: list[int] = []
    so_far = 0
    for item in items:
        so_far += item.$first
        sums.append(so_far)
    return sums
''',
        "    assert running_$first(ITEMS) == [12, 42, 49]\n",
        (SEQUENCE,),
    ),
    Fragment(
        "share",
        '''
def share_by_$group(items: Sequence[$Figures]) -> dict[str, int]:
    """How many percent of the $first fall on each $group."""
    total = sum(item.$first for item in items)
    if total == 0:
        return {}
    shares: dict[str, int] = {}
    for item in items:
        shares[item.$group] = shares.get(item.$group, 0) + item.$first
    return {key: round(100 * value / total) for key, value in sorted(shares.items())}
''',
        '    assert share_by_$group(ITEMS) == {"$g0": 39, "$g1": 61}\n'
        "    assert share_by_$group([]) == {}\n",
        (SEQUENCE,),
    ),
    Fragment(
        "problems",
        '''
def problems(item: $Figures) -> list[str]:
    """What is wrong with one of the $pwords, in words for the person who entered it."""
    found: list[str] = []
    if not item.code.strip():
        found.append("the code is empty")
    if item.$first < 0:
        found.append("$first is below zero")
    if item.$second > $limit:
        found.append("$second is above $limit")
    if item.$group not in $GROUPS:
        found.append(f"{item.$group!r} is no $group")
    return found
''',
        "    assert problems(ITEMS[0]) == []\n"
        '    assert len(problems(replace(ITEMS[0], code="", $first=-1, $group="?"))) == 3\n',
        test_uses=(REPLACE,),
    ),
    Fragment(
        "as_row",
        '''
def as_row(item: $Figures) -> str:
    """One line of the printed list."""
    mark = "!" if item.$first > item.$second else " "
    return f"{item.code:<8}{mark} {item.$first:>8} / {item.$second:<8} {item.$group}"
''',
        '    assert as_row(ITEMS[1]).startswith("B-2")\n    assert "!" in as_row(ITEMS[1])\n',
    ),
    Fragment(
        "as_table",
        '''
def as_table(items: Iterable[$Figures]) -> str:
    """The printed list of the $pwords, sorted by code."""
    rows = [as_row(item) for item in sorted(items, key=lambda item: item.code)]
    return "\\n".join(rows) if rows else "no $pwords"
''',
        '    assert len(as_table(ITEMS).splitlines()) == 3\n    assert as_table([]) == "no $pwords"\n',
        (ITERABLE,),
        ("as_row",),
    ),
    Fragment(
        "weekly",
        '''
def weekly_$first(items: Iterable[$Figures]) -> dict[int, int]:
    """The $first of each calendar week."""
    weeks: dict[int, int] = {}
    for item in items:
        week = item.$day.isocalendar().week
        weeks[week] = weeks.get(week, 0) + item.$first
    return dict(sorted(weeks.items()))
''',
        "    assert weekly_$first(ITEMS) == {10: 42, 14: 7}\n",
        (ITERABLE,),
    ),
    Fragment(
        "late",
        '''
def late(items: Iterable[$Figures], on: date) -> list[str]:
    """The codes of the $pwords whose day is behind us, the longest overdue first."""
    behind = [item for item in items if item.$day < on]
    return [item.code for item in sorted(behind, key=lambda item: (item.$day, item.code))]
''',
        '    assert late(ITEMS, date(2026, 3, 20)) == ["A-1", "B-2"]\n',
        (ITERABLE,),
    ),
    Fragment(
        "days_left",
        '''
def days_left(item: $Figures, on: date) -> int:
    """The days until $day, and 0 once it is past."""
    return max(0, (item.$day - on).days)
''',
        "    assert days_left(ITEMS[2], date(2026, 3, 30)) == 1\n"
        "    assert days_left(ITEMS[0], date(2026, 3, 30)) == 0\n",
    ),
    Fragment(
        "difference",
        '''
def difference(
    before: Iterable[$Figures], after: Iterable[$Figures]
) -> dict[str, int]:
    """How far the $first of each code moved between two lists, where it did."""
    old = {item.code: item.$first for item in before}
    new = {item.code: item.$first for item in after}
    moved = {code: new.get(code, 0) - old.get(code, 0) for code in sorted(old.keys() | new.keys())}
    return {code: units for code, units in moved.items() if units}
''',
        '    assert difference(ITEMS, ITEMS[1:]) == {"A-1": -12}\n',
        (ITERABLE,),
    ),
    Fragment(
        "split",
        '''
def split_evenly(total: int, parts: int) -> list[int]:
    """`total` in whole parts that differ by one at most, the larger ones first."""
    if parts < 1:
        raise ValueError("there is at least one part")
    size, rest = divmod(total, parts)
    return [size + 1] * rest + [size] * (parts - rest)
''',
        "    assert split_evenly(11, 3) == [4, 4, 3]\n",
    ),
    Fragment(
        "median",
        '''
def median_$first(items: Iterable[$Figures]) -> int:
    """The $first of the one in the middle, the lower of the two for an even number."""
    values = sorted(item.$first for item in items)
    return values[(len(values) - 1) // 2] if values else 0
''',
        "    assert median_$first(ITEMS) == 12\n",
        (ITERABLE,),
    ),
    Fragment(
        "size_of",
        '''
def size_of(item: $Figures) -> str:
    """`small`, `medium` or `large`, by the $first."""
    if item.$first < $small:
        return "small"
    return "medium" if item.$first < $large else "large"
''',
        '    assert size_of(replace(ITEMS[0], $first=0)) == "small"\n'
        '    assert size_of(replace(ITEMS[0], $first=$large)) == "large"\n',
        test_uses=(REPLACE,),
    ),
    Fragment(
        "sizes",
        '''
def count_by_size(items: Iterable[$Figures]) -> dict[str, int]:
    """How many of the $pwords are small, medium and large."""
    counts = {"small": 0, "medium": 0, "large": 0}
    for item in items:
        counts[size_of(item)] += 1
    return counts
''',
        "    assert sum(count_by_size(ITEMS).values()) == 3\n",
        (ITERABLE,),
        ("size_of",),
    ),
    Fragment(
        "capped",
        '''
def capped(item: $Figures, limit: int = $limit) -> $Figures:
    """The same entry with no more $first than `limit`."""
    return item if item.$first <= limit else replace(item, $first=limit)
''',
        "    assert capped(ITEMS[1], 20).$first == 20\n    assert capped(ITEMS[0], 20) is ITEMS[0]\n",
        (REPLACE,),
    ),
    Fragment(
        "grouped",
        '''
def grouped(items: Iterable[$Figures]) -> dict[str, list[$Figures]]:
    """The $pwords of each $group, in the order they came."""
    groups: dict[str, list[$Figures]] = {}
    for item in items:
        groups.setdefault(item.$group, []).append(item)
    return groups
''',
        '    assert [item.code for item in grouped(ITEMS)["$g0"]] == ["A-1", "C-3"]\n',
        (ITERABLE,),
    ),
    Fragment(
        "rating",
        '''
def rating(item: $Figures) -> int:
    """0 to 100: how well the $first keep to the $second, full marks up to the plan."""
    if item.$first <= item.$second:
        return 100
    excess = item.$first - item.$second
    return max(0, 100 - round(100 * excess / max(item.$second, 1)))
''',
        "    assert rating(ITEMS[0]) == 100\n    assert rating(ITEMS[1]) == 50\n",
    ),
    Fragment(
        "parse",
        '''
def parse_line(line: str) -> $Figures:
    """One line of the exchange file: code, $group, two figures and the day, split by `;`."""
    parts = [part.strip() for part in line.split(";")]
    if len(parts) != 5:
        raise ValueError(f"expected 5 fields, got {len(parts)}: {line!r}")
    code, $group, $first, $second, day = parts
    return $Figures(code, $group, int($first), int($second), date.fromisoformat(day))
''',
        '    assert parse_line("A-1; $g0; 12; 20; 2026-03-02") == ITEMS[0]\n',
    ),
    Fragment(
        "gap",
        '''
def longest_gap_days(items: Iterable[$Figures]) -> int:
    """The most days between two $pwords that follow each other."""
    days = sorted(item.$day for item in items)
    return max((later - earlier).days for earlier, later in pairwise(days)) if days[1:] else 0
''',
        "    assert longest_gap_days(ITEMS) == 25\n    assert longest_gap_days(ITEMS[:1]) == 0\n",
        (ITERABLE, "itertools.pairwise"),
    ),
)

# --------------------------------------------------------------------------- queries

REPOSITORY = (
    Fragment(
        "page",
        '''
    def page(self, number: int, size: int = 50) -> Sequence[$Cls]:
        """The $pwords of one page, counted from 1, sorted by code."""
        if number < 1:
            raise ValueError("pages are counted from 1")
        statement = (
            select($Cls).order_by($Cls.code).offset((number - 1) * size).limit(size)
        )
        return self._session.scalars(statement).all()
''',
        '    assert [row.code for row in repository.page(2, 2)] == ["C-3"]\n',
        (SEQUENCE,),
    ),
    Fragment(
        "between",
        '''
    def between(self, first: date, last: date) -> Sequence[$Cls]:
        """The $pwords of a span of days, both ends included."""
        statement = (
            select($Cls)
            .where($Cls.$day.between(first, last))
            .order_by($Cls.$day, $Cls.code)
        )
        return self._session.scalars(statement).all()
''',
        "    assert len(repository.between(date(2026, 3, 1), date(2026, 3, 31))) == 3\n",
        (SEQUENCE, DATE),
        test_uses=(DATE,),
    ),
    Fragment(
        "count_by_status",
        """
    def count_by_status(self) -> dict[str, int]:
        statement = (
            select($Cls.status, func.count()).group_by($Cls.status).order_by($Cls.status)
        )
        counts: dict[str, int] = {}
        for status, count in self._session.execute(statement):
            counts[status] = count
        return counts
""",
        '    assert repository.count_by_status() == {"$s0": 3}\n',
        ("sqlalchemy.func",),
    ),
    Fragment(
        "sum_first",
        '''
    def total_$first(self, $group: str) -> int:
        """The $first of one $group, 0 when it has none."""
        statement = select(func.sum($Cls.$first)).where($Cls.$group == $group)
        return self._session.scalar(statement) or 0
''',
        '    assert repository.total_$first("$g0") == 19\n'
        '    assert repository.total_$first("nowhere") == 0\n',
        ("sqlalchemy.func",),
    ),
    Fragment(
        "overdue",
        '''
    def overdue(self, on: date) -> Sequence[$Cls]:
        """The $pwords that are not finished although their day is past."""
        statement = (
            select($Cls)
            .where($Cls.$day < on, $Cls.status.in_(UNFINISHED))
            .order_by($Cls.$day, $Cls.code)
        )
        return self._session.scalars(statement).all()
''',
        "    assert len(repository.overdue(date(2026, 3, 10))) == 2\n",
        (SEQUENCE, DATE, "MODEL.UNFINISHED"),
        test_uses=(DATE,),
    ),
    Fragment(
        "titled",
        '''
    def titled(self, start: str) -> Sequence[$Cls]:
        """The $pwords whose title starts with `start`, whatever the case."""
        statement = (
            select($Cls)
            .where($Cls.title.istartswith(start, autoescape=True))
            .order_by($Cls.title)
        )
        return self._session.scalars(statement).all()
''',
        '    assert [row.title for row in repository.titled("sec")] == ["Second"]\n',
        (SEQUENCE,),
    ),
    Fragment(
        "newest",
        """
    def newest(self) -> $Cls | None:
        statement = select($Cls).order_by($Cls.$day.desc(), $Cls.id.desc()).limit(1)
        return self._session.scalar(statement)
""",
        "    newest = repository.newest()\n"
        '    assert newest is not None and newest.code == "C-3"\n',
    ),
    Fragment(
        "flagged",
        """
    def only_$flag(self) -> Sequence[$Cls]:
        statement = select($Cls).where($Cls.$flag.is_(True)).order_by($Cls.code)
        return self._session.scalars(statement).all()
""",
        '    assert [row.code for row in repository.only_$flag()] == ["B-2"]\n',
        (SEQUENCE,),
    ),
    Fragment(
        "exists",
        """
    def has(self, code: str) -> bool:
        return self._session.scalar(select($Cls.id).where($Cls.code == code)) is not None
""",
        '    assert repository.has("A-1")\n    assert not repository.has("Z-9")\n',
    ),
)

# --------------------------------------------------------------------------- services

SERVICE = (
    Fragment(
        "advance",
        '''
    def advance(self, code: str) -> $Cls:
        """Move one of the $pwords to its next state."""
        row = self._rows.by_code(code)
        following = NEXT_STATUS.get(row.status)
        if following is None:
            raise RuleError(f"$words {code} is {row.status} and stays that way")
        row.status = following
        return row
''',
        '    assert desk.advance("A-1").status == "$s1"\n'
        '    assert desk.advance("A-1").status == "$s2"\n'
        '    with pytest.raises(RuleError, match="stays that way"):\n        desk.advance("A-1")\n',
        ("depot.core.errors.RuleError", "MODEL.NEXT_STATUS"),
        test_uses=("pytest", "depot.core.errors.RuleError"),
    ),
    Fragment(
        "drop",
        '''
    def drop(self, code: str, note: str) -> $Cls:
        """Take one of the $pwords out of the running, with a note that says why."""
        row = self._rows.by_code(code)
        if row.status not in UNFINISHED:
            raise RuleError(f"$words {code} is {row.status} already")
        row.status = ${Cls}Status.$S3
        row.note = f"{row.note}\\n{note}".strip()
        return row
''',
        '    assert desk.drop("B-2", "not needed").note == "not needed"\n',
        ("depot.core.errors.RuleError", "MODEL.UNFINISHED", "MODEL.STATUS"),
    ),
    Fragment(
        "adjust",
        '''
    def adjust(self, code: str, $first: int) -> $Cls:
        """Correct the $first of one of the $pwords."""
        if $first < 0:
            raise RuleError("$first cannot be below zero")
        row = self._rows.by_code(code)
        row.$first = $first
        return row
''',
        '    assert desk.adjust("A-1", 5).$first == 5\n'
        '    with pytest.raises(RuleError):\n        desk.adjust("A-1", -1)\n',
        ("depot.core.errors.RuleError",),
        test_uses=("pytest", "depot.core.errors.RuleError"),
    ),
    Fragment(
        "postpone",
        '''
    def postpone(self, code: str, days: int) -> date:
        """Move the day of one of the $pwords back and return the new one."""
        if not 0 < days <= 90:
            raise RuleError("a delay is between 1 and 90 days")
        row = self._rows.by_code(code)
        row.$day += timedelta(days=days)
        return row.$day
''',
        '    assert desk.postpone("A-1", 7) == date(2026, 3, 9)\n',
        ("depot.core.errors.RuleError", DATE, TIMEDELTA),
        test_uses=(DATE,),
    ),
    Fragment(
        "import_rows",
        '''
    def import_rows(self, text: str) -> list[str]:
        """Add the $pwords of a CSV file and return the codes that were there already."""
        rows = list(csv.DictReader(io.StringIO(text)))
        known = self._rows.known_codes([row["code"] for row in rows])
        self._rows.add_all(
            $Cls(
                code=row["code"],
                title=row["title"],
                $group=row["$group"],
                $first=int(row["$first"]),
                $second=int(row["$second"]),
                $day=date.fromisoformat(row["$day"]),
            )
            for row in rows
            if row["code"] not in known
        )
        return sorted(known)
''',
        '    header = "code,title,$group,$first,$second,$day"\n'
        '    rows = ["A-1,x,$g0,1,2,2026-04-01", "D-4,y,$g2,1,2,2026-04-01"]\n'
        '    known = desk.import_rows("\\n".join([header, *rows]))\n'
        '    assert known == ["A-1"]\n'
        '    assert desk.show("D-4").title == "y"\n',
        ("csv", "io", DATE),
    ),
    Fragment(
        "export",
        '''
    def export(self, $group: str) -> str:
        """The $pwords of one $group as a CSV file."""
        out = io.StringIO()
        writer = csv.writer(out, lineterminator="\\n")
        writer.writerow(["code", "title", "$first", "$second", "$day", "status"])
        for row in self._rows.all_in($group):
            writer.writerow(
                [row.code, row.title, row.$first, row.$second, row.$day.isoformat(), row.status]
            )
        return out.getvalue()
''',
        '    assert len(desk.export("$g0").splitlines()) == 3\n',
        ("csv", "io"),
    ),
    Fragment(
        "close_past",
        '''
    def close_past(self, on: date) -> int:
        """Finish what was running when its day went by. Returns how many that were."""
        closed = 0
        for row in self._rows.all_before(on):
            if row.status == ${Cls}Status.$S1:
                row.status = ${Cls}Status.$S2
                closed += 1
        return closed
''',
        '    desk.show("A-1").status = "$s1"\n    assert desk.close_past(date(2026, 3, 10)) == 1\n',
        (DATE, "MODEL.STATUS"),
        test_uses=(DATE,),
    ),
    Fragment(
        "flag",
        '''
    def mark_$flag(self, codes: Sequence[str]) -> int:
        """Mark the $pwords with these codes and return how many are new."""
        rows = self._rows.all_with(codes)
        changed = [row for row in rows if not row.$flag]
        for row in changed:
            row.$flag = True
        return len(changed)
''',
        '    assert desk.mark_$flag(["A-1", "B-2"]) == 1\n',
        (SEQUENCE,),
    ),
    Fragment(
        "summary",
        '''
    def summary(self, $group: str) -> dict[str, int]:
        """The figures of one $group for the page of the team."""
        figures = self.figures($group)
        return {
            "count": len(figures),
            "$first": sum(item.$first for item in figures),
            "$second": sum(item.$second for item in figures),
            "over_plan": sum(item.$first > item.$second for item in figures),
        }
''',
        '    assert desk.summary("$g0")["count"] == 2\n',
    ),
    Fragment(
        "copy",
        '''
    def copy(self, code: str, new_code: str, $day: date) -> $Cls:
        """Start another one like it on another day."""
        row = self._rows.by_code(code)
        return self._rows.add(
            $Cls(
                code=new_code,
                title=row.title,
                $group=row.$group,
                $first=0,
                $second=row.$second,
                $day=$day,
            )
        )
''',
        '    assert desk.copy("A-1", "D-4", date(2026, 5, 4)).title == "First"\n',
        (DATE,),
        test_uses=(DATE,),
    ),
    Fragment(
        "headline",
        '''
    def headline(self, code: str) -> str:
        """One line about one of the $pwords for the mail of the morning."""
        row = self._rows.by_code(code)
        plan = "within" if row.$first <= row.$second else "over"
        figures = f"$first {row.$first}, {plan} the plan of {row.$second}"
        return f"{row.code} {row.title}: {figures}"
''',
        '    assert "within" in desk.headline("A-1")\n    assert "over" in desk.headline("B-2")\n',
    ),
)


# What some of the services do instead: the same, and the other systems hear of it.
PUBLISH = "depot.core.events.publish"
_LOUD = {
    "advance": (
        "        row.status = following\n",
        '        publish("$path.moved", {"code": code, "status": following})\n',
    ),
    "drop": (
        '        row.note = f"{row.note}\\n{note}".strip()\n',
        '        message = {"code": code, "note": note}\n        publish("$path.dropped", message)\n',
    ),
    "close_past": (
        "                row.status = ${Cls}Status.$S2\n",
        '                message = {"code": row.code, "$first": row.$first}\n'
        '                publish("$path.closed", message)\n',
    ),
    "flag": (
        "            row.$flag = True\n",
        '            publish("$path.$flag", {"code": row.code, "title": row.title})\n',
    ),
}
LOUD = {
    fragment.name: replace(
        fragment, code=fragment.code.replace(line, line + more), uses=(*fragment.uses, PUBLISH)
    )
    for fragment in SERVICE
    for line, more in [_LOUD.get(fragment.name, ("", ""))]
    if line
}
