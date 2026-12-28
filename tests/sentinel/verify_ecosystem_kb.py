#!/usr/bin/env python3
"""Layer 2 sentinel: verify the catalog rows of each `[[distributions]]` entry of
`kb/ecosystem/*.toml` against releases of the distribution.

For each distribution, the releases checked are the oldest and the newest its `verified` range
admits and the first and the last of each major release in between (final releases only, not
yanked). Each is installed in a throwaway virtual environment of its own, with its dependencies
as they were a day after its upload (`uv pip install --exclude-newer`), and checked in a child
interpreter there:
  1. Every `[[attributes]]` row under the distribution's packages: reading the attribute on an
     instance of the row's class gives an instance of exactly the row's `type` (`Self`: the class of the instance read). The instances
     come from the constructors below (`CONSTRUCTORS`, which do no I/O) and from the rows
     themselves, followed from them; a row no instance reaches fails.
  2. Every `[[entries]]` row resolves, and each of its `aliases` is the row's own object. A
     method listed `async_safe` is a coroutine or async generator function, unless it is a
     builder (3); one with a blocking effect is neither. A row for iterating the result of a
     call (`watchfiles.watch().__iter__`) names a generator function or one annotated to return
     an iterator, and a row for entering it (`httpx2.stream().__enter__`) a generator function
     made a context manager.
  3. A method with `return_type = "Self"` returns an instance of the receiver's class, also on
     an instance of a subclass. A receiver the constructors cannot build comes from a chain of
     calls on a constructed root (`CHAINS`), and a subclass instance is that receiver re-classed.
  4. Every `[[held_classes]]` row under the distribution's packages: the attribute is the row's
     class itself.
  5. Every `[[fixtures]]` row of the distribution: pytest, run on a generated test requesting the
     fixture, passes it an instance of the row's `type`. An `[[attributes]]` row of a class only
     a fixture makes (`pytest_mock.MockerFixture.patch`) is read on the fixture's value.
  6. Every `[[getattr_objects]]` row under the packages: the object is an instance of exactly
     the row's `class`, which defines `__getattr__` (itself or a base other than `object`).
  7. Every `[[patches]]` row under the packages: the positions it names are positional
     parameters of the callable, and its value keyword is a parameter (`patch_rows.py`); a
     symbol an `[[attributes]]` row types is called through its class's `__call__`.
  8. Every `task_scope` row: cancelling the scope a `with` over it enters cancels the task
     inside (a library context manager: the task running the body of its `with` is inside a
     scope the library entered); every `wraps_generator` row: the call runs a generator function it is handed to its
     `yield` before the code it wraps and resumes it after (`task_scope_rows.py`).
  9. Every `context_token` row: the `with` over the call's result, or the call until its token
     is reset, sets a value of the current context and puts the earlier one back, in that
     context only (`context_token_rows.py`).
 10. Every `data_value` row: the loader builds a JSON value from a document of its format,
     `true` and `1` kept apart as a `bool` and an `int` (`data_value_rows.py`).
 11. Every `[[requires]]` row, on the releases its `verified` range selects as above, from
     their metadata on PyPI with nothing installed: each distribution the row lists is
     required without an extra on every platform of `PLATFORMS` and every Python version from
     3.8 on that the release's `Requires-Python` admits (a requirement whose marker holds there).
     Every patch version of each minor version is tried (`PATCH_VERSIONS`), so a marker on
     `python_full_version` is decided the way pip decides it for that interpreter.
 12. Every `[[provides]]` row: the distribution exists on PyPI, and a wheel of its newest final
     release (not yanked), or else of one of the 29 before it, ships each module the row
     lists, as a package, a module or an extension module.
The constructors and the builders run with every network connection refused: they do no network
I/O.

Usage:
  python3 tests/sentinel/verify_ecosystem_kb.py [--only DIST] [--version DIST==VERSION ...]
(exit status 0 = no failure; needs `uv` and access to PyPI.)
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
import tomllib
import zipfile
import urllib.error
import urllib.request
from datetime import datetime, timedelta
from pathlib import Path

KB_DIR = Path(__file__).resolve().parents[2] / "kb" / "ecosystem"
# The interpreter of the environments: every release checked has wheels for it.
PYTHON = "3.12"
BLOCKING = {
    "blocking_net",
    "blocking_db",
    "blocking_subprocess",
    "blocking_sync",
    "sleep",
    "blocking_fs",
}

# `async_safe` rows that are plain calls made from async code and not awaited.
SYNC_ASYNC_SAFE = {
    "anyio.create_task_group",
    "anyio.abc.TaskGroup.start_soon",
    # `async with` over the result sends the request.
    "openai.resources.chat.AsyncCompletions.stream",
    "openai.resources.responses.AsyncResponses.stream",
    "anthropic.resources.AsyncMessages.stream",
    "anthropic.resources.beta.AsyncMessages.stream",
}

# How the sentinel builds an instance of a client class without I/O: keyword arguments of its
# constructor (credentials that are never sent, an endpoint that is never contacted).
CONSTRUCTORS: dict[str, dict[str, str]] = {
    "openai.OpenAI": {"api_key": "sk-sentinel"},
    "openai.AsyncOpenAI": {"api_key": "sk-sentinel"},
    "openai.AzureOpenAI": {
        "api_key": "sentinel",
        "api_version": "2024-10-21",
        "azure_endpoint": "https://sentinel.invalid",
    },
    "openai.AsyncAzureOpenAI": {
        "api_key": "sentinel",
        "api_version": "2024-10-21",
        "azure_endpoint": "https://sentinel.invalid",
    },
    "anthropic.Anthropic": {"api_key": "sentinel"},
    "anthropic.AsyncAnthropic": {"api_key": "sentinel"},
    "google.genai.Client": {"api_key": "sentinel"},
    "elasticsearch.Elasticsearch": {"hosts": "https://sentinel.invalid:9200"},
    "google.cloud.storage.Bucket": {"client": "sentinel"},
    "google.cloud.storage.Blob": {"name": "sentinel", "bucket": "sentinel"},
    "postgrest.SyncPostgrestClient": {"base_url": "https://sentinel.invalid"},
}

# A builder class that keyword arguments cannot build comes from a short chain of calls on a
# constructed root: `[root, steps]`, where a step is `[method, arguments]` called on the object so
# far, or `["wrap", class]`, which builds `class(obj.request)`. The calls only assemble a request.
CHAINS: dict[str, list] = {
    "postgrest._sync.request_builder.SyncSelectRequestBuilder": [
        "postgrest.SyncPostgrestClient",
        [["from_", ["sentinel"]], ["select", ["*"]]],
    ],
    "postgrest._sync.request_builder.SyncFilterRequestBuilder": [
        "postgrest.SyncPostgrestClient",
        [
            ["from_", ["sentinel"]],
            ["select", ["*"]],
            ["wrap", "postgrest._sync.request_builder.SyncFilterRequestBuilder"],
        ],
    ],
    "postgrest._sync.request_builder.SyncRPCFilterRequestBuilder": [
        "postgrest.SyncPostgrestClient",
        [["rpc", ["sentinel", {}]]],
    ],
}

# The arguments of a builder method, by parameter name: every parameter without a default takes
# the value here.
ARGUMENTS: dict[str, object] = {
    "column": "c",
    "operator": "eq",
    "criteria": "1",
    "value": "1",
    "values": ["1"],
    "pattern": "p",
    "filters": "c.eq.1",
    "query": {"c": "1"},
    "range": ["1", "2"],
    "size": 1,
    "start": 1,
    "end": 2,
}

# Runs inside the environment of one release: reads the rows as JSON on stdin, prints a JSON list
# of failures.
# The check of the `[[patches]]` rows, which the child defines first.
PATCH_ROWS = (Path(__file__).with_name("patch_rows.py")).read_text()
TASK_SCOPE_ROWS = (Path(__file__).with_name("task_scope_rows.py")).read_text()
CONTEXT_TOKEN_ROWS = (Path(__file__).with_name("context_token_rows.py")).read_text()
DATA_VALUE_ROWS = (Path(__file__).with_name("data_value_rows.py")).read_text()

# A row whose name a release renamed: the catalog lists both names (code written for either
# release reads the row), and a release that has only one of the two is checked through it.
TWINS = {
    "mcp.client.streamable_http.streamablehttp_client": "mcp.client.streamable_http.streamable_http_client",
    "mcp.client.streamable_http.streamable_http_client": "mcp.client.streamable_http.streamablehttp_client",
}

CHILD = r"""
import ast, importlib, inspect, json, socket, sys

rows = json.load(sys.stdin)
failures = []


# The constructors and the builders run below do no network I/O: any attempt raises.
def no_network(*args, **kwargs):
    raise OSError("the sentinel allows no network I/O")


socket.socket.connect = no_network
socket.socket.connect_ex = no_network
socket.getaddrinfo = no_network
socket.create_connection = no_network


def resolve(path):
    parts = path.split(".")
    for i in range(len(parts), 0, -1):
        try:
            obj = importlib.import_module(".".join(parts[:i]))
        except ImportError:
            continue
        for name in parts[i:]:
            obj = getattr(obj, name)
        return obj
    raise ImportError(path)


instances = {}
for cls, kwargs in rows["constructors"].items():
    try:
        instances[cls] = resolve(cls)(**kwargs)
    except Exception as e:
        failures.append(f"{cls}: cannot construct: {e!r}")

def build(owner, cls):
    # An instance of `cls`, a class of `owner`, built by its constructor or by its chain.
    if owner in rows["constructors"]:
        return cls(**rows["constructors"][owner])
    root, steps = rows["chains"][owner]
    obj = resolve(root)(**rows["constructors"][root])
    for step in steps:
        if step[0] == "wrap":
            obj = resolve(step[1])(obj.request)
        else:
            obj = getattr(obj, step[0])(*step[1])
    if type(obj) is not resolve(owner):
        raise TypeError(f"the chain of {owner} gives {type(obj).__qualname__}")
    obj.__class__ = cls
    return obj


for owner in rows["chains"]:
    try:
        instances[owner] = build(owner, resolve(owner))
    except Exception as e:
        failures.append(f"{owner}: cannot build from its chain: {e!r}")

pending = dict(rows["attributes"])
while True:
    progressed = False
    for symbol, type_path in list(pending.items()):
        owner, _, attr = symbol.rpartition(".")
        if owner not in instances:
            continue
        del pending[symbol]
        progressed = True
        try:
            value = getattr(instances[owner], attr)
            # `Self`: the owner's own class (`not_` of a filter builder gives the builder).
            expected = type(instances[owner]) if type_path == "Self" else resolve(type_path)
        except Exception as e:
            failures.append(f"{symbol}: {e!r}")
            continue
        if type(value) is not expected:
            failures.append(f"{symbol}: {type(value).__module__}.{type(value).__qualname__}, not {type_path}")
            continue
        if type_path != "Self":
            instances.setdefault(type_path, value)
    if not progressed:
        break
for symbol, row in rows["patches"].items():
    try:
        # A call of an attribute holding a library object calls its class's `__call__`
        # (`mocker.patch(...)`).
        if symbol in rows["attributes"]:
            owner, name = resolve(rows["attributes"][symbol]), "__call__"
        else:
            owner_path, _, name = symbol.rpartition(".")
            owner = resolve(owner_path)
        failures += patch_row_failures(symbol, row, owner, name)
    except Exception as e:
        failures.append(f"{symbol}: {e!r}")

for symbol, class_path in rows["held_classes"].items():
    try:
        held, cls = resolve(symbol), resolve(class_path)
    except Exception as e:
        failures.append(f"{symbol}: {e!r}")
        continue
    if held is not cls:
        failures.append(f"{symbol}: {held!r}, not {class_path}")


def returns_an_iterator(annotation):
    # Whether the returned type, or a member of its union, is `Iterator`. The names an annotation
    # written as a string uses may not exist at run time, so its text is read.
    text = annotation if isinstance(annotation, str) else inspect.formatannotation(annotation)
    try:
        node = ast.parse(text, mode="eval").body
    except SyntaxError:
        return False
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
        return any(returns_an_iterator(ast.unparse(side)) for side in (node.left, node.right))
    if isinstance(node, ast.Constant):
        return isinstance(node.value, str) and returns_an_iterator(node.value)
    outer = node.value if isinstance(node, ast.Subscript) else node
    name = getattr(outer, "attr", getattr(outer, "id", None))
    if name in ("Union", "Optional") and outer is not node:
        members = node.slice.elts if isinstance(node.slice, ast.Tuple) else [node.slice]
        return any(returns_an_iterator(ast.unparse(member)) for member in members)
    return name == "Iterator"


def runs_the_call(function, member):
    # Whether the method `member` of what `function` returns runs the work of the call: the body of
    # a generator function, or of one `contextlib.contextmanager` wraps. A function that returns
    # an iterator for some arguments says so (`ollama.Client.chat(stream=True)`). A coroutine
    # function returns an awaitable, whatever its annotation names.
    body = inspect.unwrap(function)
    if member == "__enter__":
        # Another wrapper (`functools.lru_cache`) returns the generator, which cannot be entered.
        wrapper = getattr(function, "__globals__", {}).get("__name__")
        return wrapper == "contextlib" and inspect.isgeneratorfunction(body)
    if member != "__iter__" or any(map(inspect.iscoroutinefunction, (function, body))):
        return False
    returned = inspect.signature(function).return_annotation
    return inspect.isgeneratorfunction(function) or returns_an_iterator(returned)


for symbol, entry in rows["entries"].items():
    # A row for a value of a class made with arguments names the method of the class in `api`.
    path = entry.get("api", symbol)
    call, made, member = path.partition("().")
    if made:
        try:
            runs = runs_the_call(resolve(call), member)
        except Exception as e:
            failures.append(f"{symbol}: does not resolve: {e!r}")
            continue
        if not runs:
            failures.append(f"{symbol}: {member} does not run what the call returns")
        if entry.get("async_safe") or entry.get("aliases"):
            failures.append(f"{symbol}: async_safe and aliases are not checked for such a row")
        continue
    try:
        obj = resolve(path)
    except Exception as e:
        if symbol in rows["twins"]:
            try:
                resolve(rows["twins"][symbol])
                continue
            except Exception:
                pass
        failures.append(f"{symbol}: does not resolve: {e!r}")
        continue
    for alias in entry.get("aliases", []):
        try:
            if resolve(alias) is not obj:
                failures.append(f"{alias}: not {symbol}")
        except Exception as e:
            failures.append(f"{alias}: {e!r}")
    if inspect.isclass(obj):
        if entry.get("task_scope"):
            failures += task_scope_failures(symbol, obj)
        if "wraps_generator" in entry:
            failures += wraps_generator_failures(symbol, obj, entry["wraps_generator"])
        continue
    # A decorator validating the arguments (`openai._utils.required_args`) wraps the definition.
    body = inspect.unwrap(obj)
    is_async = inspect.iscoroutinefunction(body) or inspect.isasyncgenfunction(body)
    builder = entry.get("return_type") == "Self"
    # A function returning an awaitable (`anyio.wait_readable`) is awaited as a coroutine
    # function is. Calls made from async code that are not awaited are listed in `rows`.
    returns_awaitable = str(inspect.signature(body).return_annotation).startswith(
        ("Awaitable", "typing.Awaitable", "collections.abc.Awaitable", "Coroutine")
    )
    if (
        entry.get("async_safe")
        and not builder
        and not is_async
        and not returns_awaitable
        and symbol not in rows["sync_async_safe"]
    ):
        failures.append(f"{symbol}: async_safe, but no coroutine or async generator function")
    if set(entry.get("effects", [])) & set(rows["blocking"]) and is_async:
        failures.append(f"{symbol}: blocking, but a coroutine or async generator function")
    if entry.get("task_scope"):
        failures += task_scope_failures(symbol, obj)
    if "wraps_generator" in entry:
        failures += wraps_generator_failures(symbol, obj, entry["wraps_generator"])
    if "context_token" in entry:
        failures += context_token_failures(symbol, obj, entry["context_token"])
    if "data_value" in entry:
        failures += data_value_failures(symbol, obj, entry["data_value"])
    if builder:
        owner, _, method = symbol.rpartition(".")
        if owner not in rows["constructors"] and owner not in rows["chains"]:
            failures.append(f"{symbol}: no constructor or chain for {owner}")
            continue
        base = resolve(owner)
        sub = type("SentinelSubclass", (base,), {})
        for cls in (base, sub):
            try:
                receiver = build(owner, cls)
                if isinstance(inspect.getattr_static(base, method), property):
                    result = getattr(receiver, method)
                else:
                    function = getattr(receiver, method)
                    args = []
                    for name, parameter in inspect.signature(function).parameters.items():
                        if parameter.default is not parameter.empty or parameter.kind in (
                            parameter.VAR_POSITIONAL,
                            parameter.VAR_KEYWORD,
                        ):
                            continue
                        args.append(rows["arguments"][name])
                    result = function(*args)
            except Exception as e:
                failures.append(f"{symbol}: on {cls.__qualname__}: {e!r}")
                continue
            if type(result) is not cls:
                failures.append(f"{symbol}: on {cls.__qualname__} returns {type(result).__qualname__}")

FIXTURE_TEST = '''
import importlib


def resolve(path):
    parts = path.split(".")
    for i in range(len(parts), 0, -1):
        try:
            obj = importlib.import_module(".".join(parts[:i]))
        except ImportError:
            continue
        for part in parts[i:]:
            obj = getattr(obj, part)
        return obj
    raise ImportError(path)
'''

if rows["fixtures"]:
    import contextlib
    import io
    import os
    import tempfile

    import pytest

    class Collect:
        def __init__(self):
            self.passed = set()

        def pytest_runtest_logreport(self, report):
            if report.when == "call" and report.passed:
                self.passed.add(report.nodeid.rpartition("::")[2])
            elif report.failed:
                text = report.longreprtext.strip().splitlines()
                failures.append(f"fixture {report.nodeid}: {text[-1] if text else report.when}")

    with tempfile.TemporaryDirectory() as tmp:
        source = [FIXTURE_TEST]
        # An attribute row of a class only a fixture makes is read on the fixture's value.
        read_on_fixture = {}
        for name, type_path in rows["fixtures"].items():
            source.append(
                f"\n\ndef test_{name}({name}):\n"
                f"    assert isinstance({name}, resolve({type_path!r})), type({name})\n"
            )
            for i, symbol in enumerate(s for s in pending if s.rpartition(".")[0] == type_path):
                attr, expected = symbol.rpartition(".")[2], pending[symbol]
                read_on_fixture[f"test_{name}_attribute_{i}"] = symbol
                source.append(
                    f"\n\ndef test_{name}_attribute_{i}({name}):\n"
                    f"    value = getattr({name}, {attr!r})\n"
                    f"    assert type(value) is resolve({expected!r}), type(value)\n"
                )
        with open(os.path.join(tmp, "test_fixtures.py"), "w") as f:
            f.write("".join(source))
        ini = os.path.join(tmp, "pytest.ini")
        with open(ini, "w") as f:
            f.write("[pytest]\n")
        collect = Collect()
        with contextlib.redirect_stdout(io.StringIO()):
            pytest.main(
                [tmp, "-q", "-c", ini, "--rootdir", tmp, "-o", f"cache_dir={tmp}/.cache"],
                plugins=[collect],
            )
        for name in rows["fixtures"]:
            if f"test_{name}" not in collect.passed:
                failures.append(f"fixture {name}: no passing test")
        for test, symbol in read_on_fixture.items():
            # Fixtures of one class read the same row.
            if test in collect.passed:
                pending.pop(symbol, None)

for symbol in pending:
    failures.append(f"{symbol}: no instance of its class is reached")

for symbol, class_path in rows["getattr_objects"].items():
    try:
        cls = type(resolve(symbol))
    except Exception as e:
        failures.append(f"{symbol}: does not resolve: {e!r}")
        continue
    if f"{cls.__module__}.{cls.__qualname__}" != class_path:
        failures.append(f"{symbol}: {cls.__module__}.{cls.__qualname__}, not {class_path}")
    elif not any("__getattr__" in vars(c) for c in cls.__mro__ if c is not object):
        failures.append(f"{symbol}: {class_path} defines no __getattr__")

print(json.dumps(failures))
"""


def load_catalog() -> tuple[
    list[dict],
    dict[str, dict],
    dict[str, str],
    dict[str, str],
    list[dict],
    dict[str, str],
    dict[str, dict],
]:
    distributions: list[dict] = []
    entries: dict[str, dict] = {}
    attributes: dict[str, str] = {}
    held_classes: dict[str, str] = {}
    fixtures: list[dict] = []
    getattr_objects: dict[str, str] = {}
    patches: dict[str, dict] = {}
    for path in sorted(KB_DIR.glob("*.toml")):
        data = tomllib.loads(path.read_text())
        distributions += data.get("distributions", [])
        entries.update({e["symbol"]: e for e in data.get("entries", [])})
        attributes.update({a["symbol"]: a["type"] for a in data.get("attributes", [])})
        held_classes.update({h["symbol"]: h["class"] for h in data.get("held_classes", [])})
        fixtures += data.get("fixtures", [])
        getattr_objects.update({o["symbol"]: o["class"] for o in data.get("getattr_objects", [])})
        patches.update({p["symbol"]: p for p in data.get("patches", [])})
    return distributions, entries, attributes, held_classes, fixtures, getattr_objects, patches


def load_requires() -> list[dict]:
    rows: list[dict] = []
    for path in sorted(KB_DIR.glob("*.toml")):
        rows += tomllib.loads(path.read_text()).get("requires", [])
    return rows


# The platforms a `[[requires]]` row holds on, as environment markers see them.
PLATFORMS = [
    {
        "sys_platform": "linux",
        "platform_system": "Linux",
        "os_name": "posix",
        "platform_machine": "x86_64",
    },
    {
        "sys_platform": "linux",
        "platform_system": "Linux",
        "os_name": "posix",
        "platform_machine": "aarch64",
    },
    {
        "sys_platform": "darwin",
        "platform_system": "Darwin",
        "os_name": "posix",
        "platform_machine": "arm64",
    },
    {
        "sys_platform": "win32",
        "platform_system": "Windows",
        "os_name": "nt",
        "platform_machine": "AMD64",
    },
    {
        "sys_platform": "emscripten",
        "platform_system": "Emscripten",
        "os_name": "posix",
        "platform_machine": "wasm32",
    },
]


# Every patch version `3.M.0` to `3.M.(PATCH_VERSIONS[M] - 1)` of a minor version is a Python
# version a requirement may be installed on. A minor version that no longer gets releases lists
# its real count (the last patch release of 3.8 is 3.8.20, of 3.9 3.9.25), so that a marker like
# `python_full_version <= "3.8.20"` is not met by a patch release that does not exist. The
# others use `PATCH_VERSIONS_DEFAULT`, a bound above their patch releases.
PATCH_VERSIONS = {8: 21, 9: 26}
PATCH_VERSIONS_DEFAULT = 40


def always_required(requires_dist: list[str] | None, requires_python: str | None) -> set[str]:
    """The distributions (normalized) that requirements `requires_dist` require without an extra
    on every platform of `PLATFORMS` and every Python version from 3.8 on that
    `requires_python` admits."""
    from packaging.requirements import Requirement
    from packaging.specifiers import SpecifierSet
    from packaging.utils import canonicalize_name

    admitted = SpecifierSet(requires_python or "")
    requirements = [Requirement(r) for r in requires_dist or []]
    required: set[str] | None = None
    for minor in range(8, 16):
        for patch in range(PATCH_VERSIONS.get(minor, PATCH_VERSIONS_DEFAULT)):
            full = f"3.{minor}.{patch}"
            if not admitted.contains(full, prereleases=True):
                continue
            for platform in PLATFORMS:
                environment = {
                    **platform,
                    "python_version": f"3.{minor}",
                    "python_full_version": full,
                    "extra": "",
                }
                held = {
                    canonicalize_name(r.name)
                    for r in requirements
                    if r.marker is None or r.marker.evaluate(environment)
                }
                required = held if required is None else required & held
    return required or set()


def check_requires(row: dict, version: str) -> list[str]:
    """The distributions of the `[[requires]]` row `row` that its release `version` does not
    always require."""
    from packaging.utils import canonicalize_name

    request = urllib.request.Request(
        f"https://pypi.org/pypi/{row['distribution']}/{version}/json",
        headers={"User-Agent": "heki-sentinel"},
    )
    with urllib.request.urlopen(request) as response:
        info = json.load(response)["info"]
    required = always_required(info["requires_dist"], info["requires_python"])
    return [
        f"{d} is not required without an extra on every platform and Python version"
        for d in row["distributions"]
        if canonicalize_name(d) not in required
    ]


def shipped_names(wheel: Path) -> list[str]:
    """The paths a wheel installs into site-packages (`.data/purelib` and `.data/platlib` as
    their own roots)."""
    names = []
    for name in zipfile.ZipFile(wheel).namelist():
        head, _, rest = name.partition("/")
        if head.endswith(".data"):
            kind, _, rest = rest.partition("/")
            if kind not in ("purelib", "platlib"):
                continue
            name = rest
        names.append(name)
    return names


def ships_module(names: list[str], module: str) -> bool:
    """Whether the paths `names` of a wheel hold the module `module` (dotted): a package
    directory, a `.py` file, or an extension module."""
    path = module.replace(".", "/")
    return any(
        n.startswith(path + "/")
        or n == path + ".py"
        # An extension module is a file next to the module name, not a file in a sibling
        # directory such as `yaml.libs/`.
        or (n.startswith(path + ".") and "/" not in n[len(path) :] and n.endswith((".so", ".pyd")))
        for n in names
    )


def wheel_url(files: list[dict]) -> str | None:
    """The wheel to read the modules from: a pure Python one, else a CPython 3.12 or ABI3 one,
    else any."""
    wheels = [f for f in files if f["packagetype"] == "bdist_wheel" and not f.get("yanked")]
    for wanted in ("-none-any.whl", "-cp312-", "-abi3-", ""):
        for f in wheels:
            if wanted in f["filename"]:
                return f["url"]
    return None


def check_provides(row: dict) -> list[str]:
    """The modules of the `[[provides]]` row `row` that a wheel of the newest final release of
    its distribution does not ship."""
    from packaging.version import InvalidVersion, Version

    name = row["distribution"]
    request = urllib.request.Request(
        f"https://pypi.org/pypi/{name}/json", headers={"User-Agent": "heki-sentinel"}
    )
    try:
        with urllib.request.urlopen(request) as response:
            data = json.load(response)
    except urllib.error.HTTPError as e:
        return [f"{name} is not on PyPI: {e}"]
    finals = []
    for version, files in data["releases"].items():
        try:
            parsed = Version(version)
        except InvalidVersion:
            continue
        if files and not parsed.is_prerelease and not any(f.get("yanked") for f in files):
            finals.append((parsed, files))
    if not finals:
        return [f"{name} has no final release"]
    finals.sort(key=lambda vf: vf[0], reverse=True)

    def names_of(files: list[dict]) -> list[str] | None:
        url = wheel_url(files)
        if url is None:
            return None
        with tempfile.TemporaryDirectory(prefix="heki-sentinel-") as tmp:
            wheel = Path(tmp) / "package.whl"
            download = urllib.request.Request(url, headers={"User-Agent": "heki-sentinel"})
            with urllib.request.urlopen(download) as response:
                wheel.write_bytes(response.read())
            return shipped_names(wheel)

    return missing_provided(name, [(str(v), f) for v, f in finals], row["modules"], names_of)


PROVIDES_LOOKBACK = 30


def missing_provided(name: str, finals: list, modules: list[str], names_of) -> list[str]:
    """The `modules` that no wheel of the newest `PROVIDES_LOOKBACK` releases `finals` (newest
    first, pairs of version and files) ships. The newest wheel is read first; a module it lacks
    is looked for in earlier releases, newest first, stopping at the first wheel that has it
    (a project importing `pkg_resources` gets it from an older setuptools)."""
    newest = finals[0][0]
    window = finals[:PROVIDES_LOOKBACK]
    # A release with only an sdist has no wheel to read: the reading starts at the newest
    # release that has one.
    missing: list[str] | None = None
    for version, files in window:
        if missing is not None and not missing:
            break
        names = names_of(files)
        if names is None:
            continue
        found = missing if missing is not None else modules
        missing = [m for m in found if not ships_module(names, m)]
    if missing is None:
        return [f"{name} {newest} has no wheel to read the modules from"]
    return [f"{m} is not shipped by {name} {newest} or the {PROVIDES_LOOKBACK - 1} releases before it" for m in missing]


def load_provides() -> list[dict]:
    rows: list[dict] = []
    for path in sorted(KB_DIR.glob("*.toml")):
        rows += tomllib.loads(path.read_text()).get("provides", [])
    return rows


def under(symbol: str, packages: list[str]) -> bool:
    return any(symbol == p or symbol.startswith(p + ".") for p in packages)


def releases(name: str) -> dict[str, datetime]:
    """Final, not yanked releases of `name` on PyPI, with the time from which they can be installed
    here: some projects upload the files of a release over several days."""
    from packaging.tags import sys_tags
    from packaging.utils import InvalidWheelFilename, parse_wheel_filename

    supported = frozenset(sys_tags())

    def installs_here(filename: str) -> bool:
        try:
            return not supported.isdisjoint(parse_wheel_filename(filename)[3])
        except InvalidWheelFilename:
            return False

    request = urllib.request.Request(
        f"https://pypi.org/pypi/{name}/json", headers={"User-Agent": "heki-sentinel"}
    )
    with urllib.request.urlopen(request) as response:
        data = json.load(response)
    out = {}
    for version, files in data["releases"].items():
        if files and not any(f.get("yanked") for f in files):
            wheels = [f for f in files if installs_here(f["filename"])]
            out[version] = min(datetime.fromisoformat(f["upload_time"]) for f in wheels or files)
    return out


def checked_versions(name: str, verified: str) -> dict[str, datetime]:
    """The oldest and newest releases `verified` admits, and the first and last of each major."""
    from packaging.specifiers import SpecifierSet
    from packaging.version import InvalidVersion, Version

    spec = SpecifierSet(verified)
    admitted = []
    for text, uploaded in releases(name).items():
        try:
            version = Version(text)
        except InvalidVersion:
            # PyPI keeps old names such as `2.0.1rc2-git`, which no installer selects.
            continue
        if not version.is_prerelease and version in spec:
            admitted.append((version, uploaded))
    admitted.sort(key=lambda vt: vt[0])
    by_major: dict[int, list] = {}
    for v, t in admitted:
        by_major.setdefault(v.major, []).append((v, t))
    chosen = {}
    for group in by_major.values():
        for v, t in (group[0], group[-1]):
            chosen[str(v)] = t
    return chosen


def check_release(name: str, version: str, uploaded: datetime, rows: dict) -> list[str]:
    with tempfile.TemporaryDirectory(prefix="heki-sentinel-") as tmp:
        venv = Path(tmp) / "venv"
        subprocess.run(["uv", "venv", "-q", "--python", PYTHON, str(venv)], check=True)
        python = venv / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        cutoff = (uploaded + timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ")
        subprocess.run(
            [
                "uv",
                "pip",
                "install",
                "-q",
                "--python",
                str(python),
                "--exclude-newer",
                cutoff,
                f"{name}=={version}",
            ],
            check=True,
        )
        # `-I`: nothing from the working directory is imported.
        child = subprocess.run(
            [
                str(python),
                "-I",
                "-c",
                PATCH_ROWS + TASK_SCOPE_ROWS + CONTEXT_TOKEN_ROWS + DATA_VALUE_ROWS + CHILD,
            ],
            input=json.dumps(rows),
            capture_output=True,
            text=True,
            check=False,
        )
        if child.returncode != 0:
            return [f"the check failed: {child.stderr.strip()}"]
        return json.loads(child.stdout)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--only", help="check this distribution only")
    parser.add_argument(
        "--version", action="append", default=[], help="DIST==VERSION: check this release instead"
    )
    args = parser.parse_args()
    pinned: dict[str, list[str]] = {}
    for spec in args.version:
        dist, _, version = spec.partition("==")
        pinned.setdefault(dist, []).append(version)
    distributions, entries, attributes, held_classes, fixtures, getattr_objects, patches = (
        load_catalog()
    )
    failed = 0
    for dist in distributions:
        name = dist["name"]
        if args.only and name != args.only:
            continue
        packages = dist["packages"]
        rows = {
            "constructors": {c: k for c, k in CONSTRUCTORS.items() if under(c, packages)},
            "chains": {c: k for c, k in CHAINS.items() if under(c, packages)},
            "arguments": ARGUMENTS,
            "attributes": {s: t for s, t in attributes.items() if under(s, packages)},
            "entries": {s: e for s, e in entries.items() if under(s, packages)},
            "held_classes": {s: c for s, c in held_classes.items() if under(s, packages)},
            "patches": {s: p for s, p in patches.items() if under(s, packages)},
            "fixtures": {f["name"]: f["type"] for f in fixtures if f["distribution"] == name},
            "getattr_objects": {s: c for s, c in getattr_objects.items() if under(s, packages)},
            "blocking": sorted(BLOCKING),
            "twins": TWINS,
            "sync_async_safe": sorted(SYNC_ASYNC_SAFE),
        }
        if name in pinned:
            known = releases(name)
            versions = {v: known[v] for v in pinned[name]}
        else:
            versions = checked_versions(name, dist["verified"])
        if not versions:
            # A range that selects no published release would leave every row of the
            # distribution unchecked while the sentinel passes.
            print(f"{name}: `verified = {dist['verified']!r}` selects no published release")
            failed += 1
            continue
        for version, uploaded in versions.items():
            failures = check_release(name, version, uploaded, rows)
            status = "ok" if not failures else f"{len(failures)} failure(s)"
            print(
                f"{name} {version}: {len(rows['attributes'])} attribute rows, "
                f"{len(rows['held_classes'])} held classes, "
                f"{len(rows['fixtures'])} fixtures, "
                f"{len(rows['patches'])} patch rows, "
                f"{len(rows['entries'])} entries: {status}"
            )
            for f in failures:
                print(f"  {f}")
            failed += len(failures)
    for row in load_requires():
        name = row["distribution"]
        if args.only and name != args.only:
            continue
        if name in pinned:
            versions = {v: datetime.min for v in pinned[name]}
        else:
            versions = checked_versions(name, row["verified"])
        if not versions:
            print(f"{name}: `verified = {row['verified']!r}` selects no published release")
            failed += 1
            continue
        for version in versions:
            failures = check_requires(row, version)
            status = "ok" if not failures else f"{len(failures)} failure(s)"
            print(f"{name} {version}: {len(row['distributions'])} required distributions: {status}")
            for f in failures:
                print(f"  {f}")
            failed += len(failures)
    for row in load_provides():
        name = row["distribution"]
        if args.only and name != args.only:
            continue
        failures = check_provides(row)
        status = "ok" if not failures else f"{len(failures)} failure(s)"
        print(f"{name}: {len(row['modules'])} provided modules: {status}")
        for f in failures:
            print(f"  {f}")
        failed += len(failures)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
