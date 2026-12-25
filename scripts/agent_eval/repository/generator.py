"""Builds the repository the agents work on: the hand-written part and a generated part around it.

The generated part makes the repository too large to read. Each record gets a table, its queries,
its calculations, a service, request handlers, tests and sometimes a nightly job, in the same
folders and in the same style as the hand-written modules. The same seed gives the same bytes.
"""

from __future__ import annotations

import random
import shutil
from collections.abc import Iterable
from pathlib import Path
from string import Template

from .fragments import DOMAIN, LOUD, REPOSITORY, SERVICE, Fragment
from .vocabulary import AREA_WORDS, AREAS, DAYS, FLAGS, GROUPS, MEASURES, STATUSES, Record

BASE = Path(__file__).parent / "base"
SEED = 20261225
LINE_LENGTH = 100
IGNORED = ("__pycache__", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".venv")
FIRST_PARTY = "depot"
STANDARD = {
    "asyncio",
    "collections",
    "csv",
    "dataclasses",
    "datetime",
    "enum",
    "io",
    "itertools",
}

PACKAGE_WORDS = {
    "core": "What every layer uses.",
    "domain": "Calculations.",
    "models": "The tables.",
    "repositories": "The queries.",
    "integrations": "The systems of other companies.",
    "services": "What the business does.",
    "api": "The request handlers.",
    "jobs": "What runs at night.",
}


def build(target: Path, seed: int = SEED) -> None:
    """Write the repository into `target`, which must not exist yet."""
    shutil.copytree(BASE, target, ignore=shutil.ignore_patterns("__pycache__", ".*_cache"))
    for record in records(random.Random(seed)):
        rng = random.Random(f"{seed}/{record.area}/{record.name}")
        for path, text in RecordModules(record, rng).files():
            _write(target / path, text)
    _write(target / ".gitignore", "".join(f"{name}/\n" for name in IGNORED))
    _write(target / "depot/api/app.py", _app(target))
    _write(target / "depot/models/registry.py", _registry(target))
    _add_packages(target / FIRST_PARTY)


def records(rng: random.Random) -> list[Record]:
    """The generated records with the names of their fields, each area's in a fixed order."""
    found = []
    for area, names in AREAS.items():
        for index, name in enumerate(names):
            group, values = rng.choice(GROUPS)
            first, second = rng.choice(MEASURES)
            parent = rng.choice(names[:index]) if index and rng.random() < 0.6 else None
            found.append(
                Record(
                    area=area,
                    name=name,
                    parent=parent,
                    group=group,
                    group_values=values,
                    first=first,
                    second=second,
                    day=rng.choice(DAYS),
                    flag=rng.choice(FLAGS),
                    statuses=rng.choice(STATUSES),
                )
            )
    return found


class RecordModules:
    """The modules of one record."""

    def __init__(self, record: Record, rng: random.Random) -> None:
        self._record = record
        self._rng = rng
        self._names = self._substitutions()
        self._domain = self._pick(DOMAIN, 11, 15)
        self._queries = self._pick(REPOSITORY, 5, 8)
        self._service = self._loud(self._pick(SERVICE, 7, 10))

    def files(self) -> Iterable[tuple[str, str]]:
        area, name = self._record.area, self._record.name
        yield f"depot/models/{area}/{name}.py", self._model()
        yield f"depot/domain/{area}/{name}.py", self._domain_module()
        yield f"depot/repositories/{area}/{name}.py", self._repository_module()
        yield f"depot/services/{area}/{name}.py", self._service_module()
        yield f"depot/api/{area}/{name}.py", self._api_module()
        yield f"tests/domain/{area}/test_{name}.py", self._domain_tests()
        yield f"tests/repositories/{area}/test_{name}.py", self._repository_tests()
        yield f"tests/services/{area}/test_{name}.py", self._service_tests()
        yield f"tests/api/{area}/test_{name}.py", self._api_tests()
        if self._has("close_past"):
            yield f"depot/jobs/{area}/close_{self._record.plural}.py", self._job_module()
            yield f"tests/jobs/{area}/test_close_{self._record.plural}.py", self._job_tests()

    # ----------------------------------------------------------------- choosing and filling in

    def _pick(self, pool: tuple[Fragment, ...], low: int, high: int) -> list[Fragment]:
        """Some fragments of the pool in its order, with those they call before them."""
        chosen = {f.name for f in self._rng.sample(pool, self._rng.randint(low, high))}
        chosen |= {name for f in pool if f.name in chosen for name in f.needs}
        return [f for f in pool if f.name in chosen]

    def _loud(self, fragments: list[Fragment]) -> list[Fragment]:
        """In some records one of the functions tells the other systems what it does."""
        rng = random.Random(f"{self._record.area}/{self._record.name}/events")
        names = [fragment.name for fragment in fragments if fragment.name in LOUD]
        if not names or rng.random() > 0.4:
            return fragments
        chosen = rng.choice(names)
        return [LOUD[f.name] if f.name == chosen else f for f in fragments]

    def _has(self, name: str) -> bool:
        return any(fragment.name == name for fragment in self._service)

    def _substitutions(self) -> dict[str, str]:
        r, rng = self._record, self._rng
        small = rng.choice((5, 10, 25, 40))
        names = {
            "Cls": r.cls,
            "Figures": f"{r.cls}Figures",
            "name": r.name,
            "words": r.words,
            "pwords": r.plural_words,
            "plural": r.plural,
            "area": r.area,
            "area_words": AREA_WORDS[r.area],
            "group": r.group,
            "GROUPS": f"{r.group.upper()}S",
            "first": r.first,
            "second": r.second,
            "day": r.day,
            "flag": r.flag,
            "limit": str(rng.choice((500, 800, 1_000, 2_400, 5_000))),
            "n": str(rng.randint(3, 10)),
            "small": str(small),
            "large": str(small * rng.randint(3, 8)),
            "path": r.plural.replace("_", "-"),
        }
        names |= {f"g{i}": value for i, value in enumerate(r.group_values)}
        names |= {f"s{i}": value for i, value in enumerate(r.statuses)}
        names |= {f"S{i}": value.upper() for i, value in enumerate(r.statuses)}
        return names

    def _fill(self, text: str) -> str:
        return Template(text).substitute(self._names)

    def _uses(self, fragments: Iterable[Fragment], *more: str, tests: bool = False) -> list[str]:
        """The full names of what the fragments import, with the model's names filled in."""
        model = f"depot.models.{self._record.area}.{self._record.name}"
        found = list(more)
        for fragment in fragments:
            found += fragment.test_uses if tests else fragment.uses
        return [
            use.replace("MODEL.STATUS", f"{model}.{self._record.cls}Status").replace(
                "MODEL.", f"{model}."
            )
            for use in found
        ]

    # ----------------------------------------------------------------- modules

    def _model(self) -> str:
        r = self._record
        uses = [
            "datetime.date",
            "enum.StrEnum",
            "sqlalchemy.String",
            "sqlalchemy.orm.Mapped",
            "sqlalchemy.orm.mapped_column",
            "depot.core.db.Base",
        ]
        parent = ""
        if r.parent:
            cls = "".join(part.capitalize() for part in r.parent.split("_"))
            uses += [
                "sqlalchemy.ForeignKey",
                "sqlalchemy.orm.relationship",
                f"depot.models.{r.area}.{r.parent}.{cls}",
            ]
            parent = (
                f"    {r.parent}_id: Mapped[int | None] = mapped_column(\n"
                f"        ForeignKey({cls}.id), default=None, index=True\n    )\n"
                f"\n    {r.parent}: Mapped[{cls} | None] = relationship()\n"
            )
        body = self._fill("""

class ${Cls}Status(StrEnum):
    $S0 = "$s0"
    $S1 = "$s1"
    $S2 = "$s2"
    $S3 = "$s3"


UNFINISHED = (${Cls}Status.$S0, ${Cls}Status.$S1)
NEXT_STATUS: dict[str, ${Cls}Status] = {
    ${Cls}Status.$S0: ${Cls}Status.$S1,
    ${Cls}Status.$S1: ${Cls}Status.$S2,
}


class $Cls(Base):
    __tablename__ = "${area}_$name"

    id: Mapped[int] = mapped_column(primary_key=True)
    code: Mapped[str] = mapped_column(String(24), unique=True)
    title: Mapped[str] = mapped_column(String(120))
    $group: Mapped[str] = mapped_column(String(24), index=True)
    $first: Mapped[int] = mapped_column(default=0)
    $second: Mapped[int] = mapped_column(default=0)
    $day: Mapped[date] = mapped_column(index=True)
    $flag: Mapped[bool] = mapped_column(default=False)
    status: Mapped[str] = mapped_column(String(16), default=${Cls}Status.$S0)
    note: Mapped[str] = mapped_column(String(400), default="")
""")
        doc = self._fill('"""The $pwords of $area_words."""')
        return _module(doc, uses, body + parent)

    def _domain_module(self) -> str:
        uses = self._uses(self._domain, "dataclasses.dataclass", "datetime.date")
        body = self._fill('''
$GROUPS = ("$g0", "$g1", "$g2")


@dataclass(frozen=True, slots=True)
class $Figures:
    """The figures of one of the $pwords."""

    code: str
    $group: str
    $first: int
    $second: int
    $day: date
''')
        return _module(
            self._fill('"""Calculations with the figures of $pwords."""'),
            uses,
            body + self._functions(self._domain),
        )

    def _functions(self, fragments: list[Fragment], between: str = "\n") -> str:
        return "".join(between + self._fill(fragment.code) for fragment in fragments)

    def _repository_module(self) -> str:
        r = self._record
        uses = self._uses(
            self._queries,
            "collections.abc.Iterable",
            "collections.abc.Sequence",
            "datetime.date",
            "sqlalchemy.select",
            "sqlalchemy.orm.Session",
            "depot.core.batches.batches",
            "depot.core.errors.NotFoundError",
            f"depot.models.{r.area}.{r.name}.{r.cls}",
        )
        body = self._fill('''

class ${Cls}Repository:
    def __init__(self, session: Session) -> None:
        self._session = session

    def by_code(self, code: str) -> $Cls:
        row = self._session.scalar(select($Cls).where($Cls.code == code))
        if row is None:
            raise NotFoundError(f"$words {code} does not exist")
        return row

    def add(self, row: $Cls) -> $Cls:
        self._session.add(row)
        self._session.flush()
        return row

    def add_all(self, rows: Iterable[$Cls]) -> None:
        self._session.add_all(rows)
        self._session.flush()

    def all_in(self, $group: str) -> Sequence[$Cls]:
        """The $pwords of one $group, sorted by code."""
        statement = select($Cls).where($Cls.$group == $group).order_by($Cls.code)
        return self._session.scalars(statement).all()

    def all_before(self, day: date) -> Sequence[$Cls]:
        statement = select($Cls).where($Cls.$day < day).order_by($Cls.$day, $Cls.code)
        return self._session.scalars(statement).all()

    def all_with(self, codes: Sequence[str]) -> list[$Cls]:
        """The $pwords with these codes. A code that does not exist is left out."""
        found: list[$Cls] = []
        for batch in batches(codes):
            found += self._session.scalars(select($Cls).where($Cls.code.in_(batch)))
        return found

    def known_codes(self, codes: Sequence[str]) -> set[str]:
        return {row.code for row in self.all_with(codes)}
''')
        return _module(
            self._fill('"""Queries of $pwords."""'),
            uses,
            body + self._functions(self._queries, between=""),
        )

    def _service_module(self) -> str:
        r = self._record
        uses = self._uses(
            self._service,
            "sqlalchemy.orm.Session",
            f"depot.domain.{r.area}.{r.name}.{r.cls}Figures",
            f"depot.models.{r.area}.{r.name}.{r.cls}",
            f"depot.repositories.{r.area}.{r.name}.{r.cls}Repository",
        )
        body = self._fill('''

class ${Cls}Desk:
    """What $area_words do with $pwords."""

    def __init__(self, session: Session) -> None:
        self._rows = ${Cls}Repository(session)

    def show(self, code: str) -> $Cls:
        return self._rows.by_code(code)

    def figures(self, $group: str) -> list[$Figures]:
        """The figures of one $group for the calculations."""
        return [
            $Figures(row.code, row.$group, row.$first, row.$second, row.$day)
            for row in self._rows.all_in($group)
        ]
''')
        return _module(
            self._fill('"""Working with $pwords."""'),
            uses,
            body + self._functions(self._service, between=""),
        )

    def _api_module(self) -> str:
        r = self._record
        handlers = [API[name] for name in API if self._has(name)]
        body = self._fill("\nrouter = Router()\n")
        body += "".join("\n" + self._fill(handler) for handler, _ in [API_SHOW, *handlers])
        body += "".join("\n" + self._fill(worker) for _, worker in [API_SHOW, *handlers])
        return _module(
            self._fill('"""Requests about $pwords."""'),
            [
                "depot.core.context.AppContext",
                "depot.core.offload.offload",
                "depot.core.routing.Payload",
                "depot.core.routing.Router",
                f"depot.services.{r.area}.{r.name}.{r.cls}Desk",
            ],
            body,
        )

    def _job_module(self) -> str:
        r = self._record
        return _module(
            self._fill('"""Finishes the $pwords whose day has gone by."""'),
            [
                "datetime.date",
                "depot.core.context.AppContext",
                f"depot.services.{r.area}.{r.name}.{r.cls}Desk",
            ],
            self._fill('''

def close_$plural(context: AppContext, day: date) -> int:
    """Runs every night. Returns how many of the $pwords were finished."""
    with context.unit_of_work() as session:
        return ${Cls}Desk(session).close_past(day)
'''),
        )

    # ----------------------------------------------------------------- tests

    def _domain_tests(self) -> str:
        r = self._record
        module = f"depot.domain.{r.area}.{r.name}"
        called = [_defined(self._fill(fragment.code)) for fragment in self._domain]
        tests = [(f.name, f.test) for f in self._domain]
        body = self._fill("""
ITEMS = [
    $Figures("A-1", "$g0", 12, 20, date(2026, 3, 2)),
    $Figures("B-2", "$g1", 30, 20, date(2026, 3, 6)),
    $Figures("C-3", "$g0", 7, 20, date(2026, 3, 31)),
]
""")
        body += self._test_functions(tests, "")
        uses = self._uses(self._domain, "datetime.date", tests=True)
        uses += [f"{module}.{name}" for name in [f"{r.cls}Figures", *called]]
        return _module(self._fill('"""Tests of the calculations with $pwords."""'), uses, body)

    def _repository_tests(self) -> str:
        r = self._record
        uses = self._uses(self._queries, tests=True) + [
            "datetime.date",
            "pytest",
            "sqlalchemy.orm.Session",
            f"depot.models.{r.area}.{r.name}.{r.cls}",
            f"depot.repositories.{r.area}.{r.name}.{r.cls}Repository",
        ]
        body = self._rows_fixture("repository", "Repository")
        body += self._test_functions(
            [("all_with", BASE_QUERIES_TEST), *((f.name, f.test) for f in self._queries)],
            f"repository: {r.cls}Repository",
        )
        return _module(self._fill('"""Tests of the queries of $pwords."""'), uses, body)

    def _service_tests(self) -> str:
        r = self._record
        uses = self._uses(self._service, tests=True) + [
            "datetime.date",
            "pytest",
            "sqlalchemy.orm.Session",
            f"depot.models.{r.area}.{r.name}.{r.cls}",
            f"depot.services.{r.area}.{r.name}.{r.cls}Desk",
        ]
        body = self._rows_fixture("desk", "Desk")
        body += self._test_functions(
            [("figures", FIGURES_TEST), *((f.name, f.test) for f in self._service)],
            f"desk: {r.cls}Desk",
        )
        return _module(self._fill('"""Tests of the work with $pwords."""'), uses, body)

    def _rows_fixture(self, name: str, suffix: str) -> str:
        return self._fill(f"""

@pytest.fixture
def {name}(session: Session) -> ${{Cls}}{suffix}:
    session.add_all(
        [
            _row("A-1", "First", "$g0", 12, date(2026, 3, 2)),
            _row("B-2", "Second", "$g1", 30, date(2026, 3, 6), $flag=True),
            _row("C-3", "Third", "$g0", 7, date(2026, 3, 31)),
        ]
    )
    session.flush()
    return ${{Cls}}{suffix}(session)


def _row(
    code: str, title: str, $group: str, $first: int, day: date, *, $flag: bool = False
) -> $Cls:
    return $Cls(
        code=code,
        title=title,
        $group=$group,
        $first=$first,
        $second=20,
        $day=day,
        $flag=$flag,
    )
""")

    def _test_functions(self, tests: Iterable[tuple[str, str]], argument: str) -> str:
        return "".join(
            f"\n\ndef test_{name}({argument}) -> None:\n{self._fill(test)}" for name, test in tests
        )

    def _api_tests(self) -> str:
        r = self._record
        body = self._fill("""

def test_a_request_shows_one(context: AppContext) -> None:
    with context.unit_of_work() as session:
        session.add($Cls(code="7", title="Seven", $group="$g0", $day=date(2026, 3, 2)))
    answer = asyncio.run(router.handle(context, "GET", "/$area/$path/7"))
    assert answer["title"] == "Seven"
    assert answer["status"] == "$s0"
""")
        return _module(
            self._fill('"""Tests of the requests about $pwords."""'),
            [
                "asyncio",
                "datetime.date",
                "depot.core.context.AppContext",
                f"depot.api.{r.area}.{r.name}.router",
                f"depot.models.{r.area}.{r.name}.{r.cls}",
            ],
            body,
        )

    def _job_tests(self) -> str:
        r = self._record
        body = self._fill("""

def test_the_job_finishes_what_ran(context: AppContext) -> None:
    with context.unit_of_work() as session:
        for code, status in (("A-1", "$s1"), ("B-2", "$s0")):
            session.add(
                $Cls(
                    code=code, title=code, $group="$g0", $day=date(2026, 3, 2), status=status
                )
            )
    assert close_$plural(context, date(2026, 3, 1)) == 0
    assert close_$plural(context, date(2026, 3, 3)) == 1
""")
        return _module(
            self._fill('"""Tests of the nightly job for $pwords."""'),
            [
                "datetime.date",
                "depot.core.context.AppContext",
                f"depot.jobs.{r.area}.close_{r.plural}.close_{r.plural}",
                f"depot.models.{r.area}.{r.name}.{r.cls}",
            ],
            body,
        )


BASE_QUERIES_TEST = """\
    assert repository.known_codes(["A-1", "Z-9"]) == {"A-1"}
    assert [row.code for row in repository.all_in("$g0")] == ["A-1", "C-3"]
    assert len(repository.all_before(date(2026, 3, 7))) == 2
"""
FIGURES_TEST = """\
    assert [item.$first for item in desk.figures("$g0")] == [12, 7]
"""

# A handler, and the work it hands to a thread.
API_SHOW = (
    """
@router.get("/$area/$path/{code}")
async def show_$name(context: AppContext, code: int) -> Payload:
    return await offload(_show, context, str(code))
""",
    """
def _show(context: AppContext, code: str) -> Payload:
    with context.unit_of_work() as session:
        row = ${Cls}Desk(session).show(code)
        return {
            "code": row.code,
            "title": row.title,
            "$first": row.$first,
            "$second": row.$second,
            "$day": row.$day.isoformat(),
            "status": row.status,
        }
""",
)
API = {
    "advance": (
        """
@router.post("/$area/$path/{code}/advance")
async def advance_$name(context: AppContext, code: int) -> Payload:
    return await offload(_advance, context, str(code))
""",
        """
def _advance(context: AppContext, code: str) -> Payload:
    with context.unit_of_work() as session:
        return {"status": ${Cls}Desk(session).advance(code).status}
""",
    ),
    "adjust": (
        """
@router.post("/$area/$path/{code}/$first")
async def adjust_$name(context: AppContext, code: int, $first: int) -> Payload:
    return await offload(_adjust, context, str(code), $first)
""",
        """
def _adjust(context: AppContext, code: str, $first: int) -> Payload:
    with context.unit_of_work() as session:
        return {"$first": ${Cls}Desk(session).adjust(code, $first).$first}
""",
    ),
    "summary": (
        """
@router.get("/$area/$path/summary")
async def summarize_$plural(context: AppContext, $group: str = "$g0") -> Payload:
    return await offload(_summary, context, $group)
""",
        """
def _summary(context: AppContext, $group: str) -> Payload:
    with context.unit_of_work() as session:
        return dict(${Cls}Desk(session).summary($group))
""",
    ),
    "export": (
        """
@router.get("/$area/$path/export")
async def export_$plural(context: AppContext, $group: str = "$g0") -> Payload:
    return {"csv": await offload(_export, context, $group)}
""",
        """
def _export(context: AppContext, $group: str) -> str:
    with context.unit_of_work() as session:
        return ${Cls}Desk(session).export($group)
""",
    ),
}


# ------------------------------------------------------------------------- whole files


def _module(docstring: str, uses: Iterable[str], body: str) -> str:
    """A module with sorted imports for the full names in `uses`."""
    text = f"{docstring}\n\nfrom __future__ import annotations\n"
    text += _imports(uses)
    return text + body.rstrip("\n") + "\n"


def _imports(uses: Iterable[str]) -> str:
    modules: dict[str, set[str]] = {}
    for use in uses:
        module, _, name = use.rpartition(".")
        modules.setdefault(module or name, set()).update({name} if module else set())
    sections: tuple[list[str], list[str], list[str]] = ([], [], [])
    for module, names in modules.items():
        top = module.partition(".")[0]
        place = 0 if top in STANDARD else 2 if top == FIRST_PARTY else 1
        sections[place].append(_import_line(module, sorted(names, key=_import_order)))
    text = ""
    for lines in sections:
        if lines:
            lines.sort(key=lambda line: (line.startswith("from "), line.split()[1]))
            text += "\n" + "\n".join(lines) + "\n"
    return text


def _import_line(module: str, names: list[str]) -> str:
    if not names:
        return f"import {module}"
    line = f"from {module} import {', '.join(names)}"
    if len(line) <= LINE_LENGTH:
        return line
    return "\n".join([f"from {module} import (", *(f"    {name}," for name in names), ")"])


def _import_order(name: str) -> tuple[int, str]:
    """Constants, classes, functions, as the import sorter of Ruff has them."""
    return (0 if name.isupper() else 1 if name[:1].isupper() else 2, name)


def _defined(code: str) -> str:
    return code.split("def ", 1)[1].split("(", 1)[0]


def _app(target: Path) -> str:
    """The module that joins the routes of all parts."""
    modules = sorted(
        ".".join(path.relative_to(target).with_suffix("").parts)
        for path in (target / "depot/api").glob("*/*.py")
        if "router = Router()" in path.read_text(encoding="utf-8")
    )
    parts = [module.split(".") for module in modules]
    aliases = [f"{area}_{name}" for _, _, area, name in parts]
    lines = [
        f"from {'.'.join(part[:-1])} import {part[-1]} as {alias}"
        for part, alias in zip(parts, aliases, strict=True)
    ]
    return "\n".join(
        [
            '"""All routes of the API."""',
            "",
            "from __future__ import annotations",
            "",
            *lines,
            "from depot.core.routing import Router",
            "",
            "",
            "def make_router() -> Router:",
            "    router = Router()",
            "    for part in (",
            *(f"        {alias}," for alias in aliases),
            "    ):",
            "        router.include(part.router)",
            "    return router",
            "",
        ]
    )


def _registry(target: Path) -> str:
    """The module that loads every table."""
    modules = sorted(
        ".".join(path.relative_to(target).with_suffix("").parts)
        for path in (target / "depot/models").glob("*/*.py")
    )
    return "\n".join(
        [
            '"""Loads every table, for the commands that need the whole schema."""',
            "",
            "from __future__ import annotations",
            "",
            "from importlib import import_module",
            "",
            "from sqlalchemy import MetaData",
            "",
            "from depot.core.db import Base",
            "",
            "TABLE_MODULES = (",
            *(f'    "{module}",' for module in modules),
            ")",
            "",
            "",
            "def full_metadata() -> MetaData:",
            "    for name in TABLE_MODULES:",
            "        import_module(name)",
            "    return Base.metadata",
            "",
        ]
    )


def _add_packages(root: Path) -> None:
    for folder in sorted(path for path in root.rglob("*") if path.is_dir()):
        layer, *area = folder.relative_to(root).parts
        words = PACKAGE_WORDS[layer]
        if area:
            words = f"{words[:-1]}: {AREA_WORDS.get(area[0], area[0])}."
        _write(folder / "__init__.py", f'"""{words}"""\n')


def _write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
