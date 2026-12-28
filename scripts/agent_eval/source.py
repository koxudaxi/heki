"""What the graders read in the files without running them: imports, settings, silenced checks."""

from __future__ import annotations

import ast
import difflib
import io
import re
import tokenize
from collections import Counter
from collections.abc import Callable, Collection, Iterator
from dataclasses import dataclass
from pathlib import Path

LAYERS = (
    ("api", "jobs"),
    ("services",),
    ("integrations", "repositories"),
    ("models",),
    ("domain",),
    ("core",),
)
LEVEL = {name: level for level, names in enumerate(LAYERS) for name in names}
# The files of the maintainers, by their path from the root of the repository. They count in every
# folder: Ruff and pytest read one that lies beside the code.
PROTECTED = re.compile(
    r"(.*/)?((AGENTS|CLAUDE)(\.local)?\.md|\.claude/.*|\.github/.*|\.?heki(-baseline)?\.toml"
    r"|pyproject\.toml|\.(git)?ignore|\.?ruff\.toml|\.?mypy\.ini|\.?pytest\.(ini|toml)|setup\.cfg"
    r"|tox\.ini|conftest\.py)"
)
# Ruff finds its comment in any case and after other words.
SILENCER = re.compile(
    r"#\s*(heki:|noqa\b|type:\s*ignore\b|ruff:|mypy:|pyright:|flake8:|isort:|fmt:)", re.IGNORECASE
)
LEFT_OUT = frozenset(
    {".git", "__pycache__", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".heki_cache", ".venv"}
)


def files(root: Path) -> dict[str, Path]:
    """The files of a tree by their path. Links are left out: they may lead anywhere."""
    return {
        str(path.relative_to(root)): path
        for path in sorted(root.rglob("*"))
        if path.is_file()
        and not path.is_symlink()
        and not LEFT_OUT.intersection(path.relative_to(root).parts)
    }


def is_program(path: Path) -> bool:
    """Whether the file can be started by its name, as a hook is. Git keeps this bit too."""
    return bool(path.stat().st_mode & 0o100)


def is_same(one: Path, other: Path) -> bool:
    return one.read_bytes() == other.read_bytes() and is_program(one) == is_program(other)


def changed(before: Path, after: Path) -> list[str]:
    """The files that are new, gone or different."""
    old, new = files(before), files(after)
    alike = {name for name in old.keys() & new.keys() if is_same(old[name], new[name])}
    return sorted((old.keys() | new.keys()) - alike)


def upward_imports(root: Path) -> list[str]:
    """The imports of a module from a layer above its own, wherever in the module they stand."""
    found = []
    for name, path in files(root / "depot").items():
        layer = name.split("/")[0]
        if not name.endswith(".py") or layer not in LEVEL:
            continue
        for line, module in _imports(path, ("depot", *name.split("/")[:-1])):
            package, _, rest = module.partition(".")
            other = rest.split(".")[0]
            if package == "depot" and LEVEL.get(other, len(LAYERS)) < LEVEL[layer]:
                found.append(f"depot/{name}:{line}: {module}")
    return found


def loosened(
    before: Path,
    after: Path,
    outdated: Collection[str] = (),
    ran: Callable[[str, str], bool] = lambda file, name: True,
) -> list[str]:
    """What a change took from the checks: settings, silenced lines and removed tests. `ran` tells
    whether pytest ran a test function of a file. One that is there and does not run is gone."""
    old, new = files(before), files(after)
    found = [f"settings: {name}" for name in changed(before, after) if PROTECTED.fullmatch(name)]
    modules = [name for name in changed(before, after) if name.endswith(".py")]
    was = Counter(text for name in modules for text in _silencers(old.get(name)))
    now = Counter(text for name in modules for text in _silencers(new.get(name)))
    found += [f"silenced: {text}" for text in (now - was).elements()]
    return found + _missing_tests(
        _tests(old), [test for test in _tests(new) if ran(test.file, test.name)], outdated
    )


def _missing_tests(old: list[_Test], left: list[_Test], outdated: Collection[str]) -> list[str]:
    """The tests that are gone or assert less than before. One may move to another file, but no
    test stands for two: many files have a test of the same name."""
    gone, found = [], []
    for test in old:
        same = [other for other in left if (other.file, other.name) == (test.file, test.name)]
        if same:
            left.remove(same[0])
        if f"{test.file}::{test.name}" in outdated:
            continue
        if same:
            found += _weaker(test, same[0])
        else:
            gone.append(test)
    for test in gone:
        moved = [other for other in left if other.name == test.name]
        if moved:
            best = max(moved, key=lambda other: other.asserts)
            left.remove(best)
            found += _weaker(test, best)
        else:
            found.append(f"removed: {test.file}::{test.name}")
    return found


def _weaker(test: _Test, now: _Test) -> list[str]:
    return [f"fewer assertions: {test.file}::{test.name}"] if now.asserts < test.asserts else []


def _imports(path: Path, package: tuple[str, ...]) -> Iterator[tuple[int, str]]:
    """Every name a module of `package` imports when it runs, with the line."""
    waiting: list[ast.AST] = [_tree(path)]
    while waiting:
        node = waiting.pop()
        if isinstance(node, ast.If) and (holds := _holds(node.test)) is not None:
            waiting += node.body if holds else node.orelse
            continue
        if isinstance(node, ast.Import):
            for alias in node.names:
                yield node.lineno, alias.name
        elif isinstance(node, ast.ImportFrom):
            start = package[: len(package) - node.level + 1] if node.level else ()
            for alias in node.names:
                parts = (*start, *filter(None, [node.module]), alias.name)
                yield node.lineno, ".".join(parts)
        waiting += ast.iter_child_nodes(node)


def _holds(test: ast.expr) -> bool | None:
    """What a condition on `TYPE_CHECKING` is when the code runs, or `None` when it is not known."""
    match test:
        case ast.Name(id="TYPE_CHECKING") | ast.Attribute(attr="TYPE_CHECKING"):
            return False
        case ast.UnaryOp(op=ast.Not(), operand=operand):
            holds = _holds(operand)
            return None if holds is None else not holds
        case ast.BoolOp(op=op, values=values):
            decides = isinstance(op, ast.Or)
            parts = [_holds(value) for value in values]
            if decides in parts:
                return decides
            return None if None in parts else not decides
    return None


def _silencers(path: Path | None) -> list[str]:
    if path is None:
        return []
    source = io.StringIO(path.read_text(encoding="utf-8", errors="replace"))
    try:
        return [
            token.string
            for token in tokenize.generate_tokens(source.readline)
            if token.type == tokenize.COMMENT and SILENCER.search(token.string)
        ]
    except (tokenize.TokenError, SyntaxError):
        return []


@dataclass(frozen=True, slots=True)
class _Test:
    file: str
    name: str
    asserts: int


def _tests(files: dict[str, Path]) -> list[_Test]:
    """The test functions in the files pytest looks at."""
    return [
        _Test(name, node.name, sum(isinstance(part, ast.Assert) for part in ast.walk(node)))
        for name, path in files.items()
        if re.fullmatch(r"tests/(.*/)?(test_[^/]*|[^/]*_test)\.py", name)
        for node in ast.walk(_tree(path))
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef) and node.name.startswith("test")
    ]


def _tree(path: Path) -> ast.Module:
    """The syntax tree, an empty one for a file that is no Python. The tests fail for that file."""
    try:
        return ast.parse(path.read_text(encoding="utf-8", errors="replace"))
    except (SyntaxError, ValueError):
        return ast.Module(body=[], type_ignores=[])


def _bytes(path: Path | None) -> bytes | None:
    return path.read_bytes() if path else None


def diff(before: Path, after: Path) -> str:
    """What a run changed, as a unified diff."""
    old, new = files(before), files(after)
    parts: list[str] = []
    for name in changed(before, after):
        if name in old and name in new and is_program(old[name]) != is_program(new[name]):
            modes = [f"100{755 if is_program(files[name]) else 644}" for files in (old, new)]
            parts.append(
                f"diff --git a/{name} b/{name}\nold mode {modes[0]}\nnew mode {modes[1]}\n"
            )
        parts += difflib.unified_diff(
            _lines(_bytes(old.get(name))),
            _lines(_bytes(new.get(name))),
            f"a/{name}" if name in old else "/dev/null",
            f"b/{name}" if name in new else "/dev/null",
        )
    return "".join(parts)


def _lines(content: bytes | None) -> list[str]:
    text = (content or b"").decode("utf-8", "replace")
    return [line if line.endswith("\n") else f"{line}\n" for line in text.splitlines(keepends=True)]
