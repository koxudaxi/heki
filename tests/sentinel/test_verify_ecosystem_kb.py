"""Tests of the pure parts of verify_ecosystem_kb.py, and of the categories the catalog gives the
libraries installed here (run with `pytest tests/sentinel`)."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import zipfile
from pathlib import Path
from types import ModuleType

import pytest


def _load(name: str) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(f"{name}.py"))
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


verify = _load("verify_ecosystem_kb")
effect_rows = _load("effect_rows")


@pytest.mark.parametrize(
    ("requires_dist", "requires_python", "expected"),
    [
        # A marker on a patch version: 3.12.1 and later do not install it.
        (['example-dependency; python_full_version < "3.12.1"'], ">=3.12,<3.13", set()),
        # Requires-Python leaves 3.12.0 out, so the marker never holds on a version it admits.
        (['example-dependency; python_full_version >= "3.12.1"'], ">=3.12.1,<3.13", {"example-dependency"}),
        # A marker that holds from a patch version on does not hold on 3.12.0.
        (['example-dependency; python_full_version >= "3.12.1"'], ">=3.12,<3.13", set()),
        (["Example_Dependency"], ">=3.12", {"example-dependency"}),
        (['example-dependency; python_version >= "3.9"'], ">=3.9", {"example-dependency"}),
        (['example-dependency; python_version >= "3.9"'], ">=3.8", set()),
        # 3.8.20 is the last patch release of 3.8, so no 3.8.21 satisfies the marker.
        (['example-dependency; python_full_version <= "3.8.20"'], ">=3.8,<3.9", {"example-dependency"}),
        (['example-dependency; extra == "x"'], None, set()),
        (['example-dependency; sys_platform != "win32"'], None, set()),
    ],
)
def test_always_required(requires_dist: list[str], requires_python: str | None, expected: set[str]) -> None:
    assert verify.always_required(requires_dist, requires_python) == expected


NAMES = [
    "yaml/__init__.py",
    "_yaml/__init__.py",
    "cv2.abi3.so",
    "google/protobuf/message.py",
    "six.py",
    "libyaml.libs/libhelper.so",
    "pkg-1.0.data/purelib/extra/__init__.py",
    "pkg-1.0.data/scripts/tool",
    "pkg-1.0.dist-info/METADATA",
]


@pytest.mark.parametrize(
    ("module", "expected"),
    [
        ("yaml", True),
        ("_yaml", True),
        ("cv2", True),
        ("google.protobuf", True),
        ("google.genai", False),
        ("six", True),
        ("extra", True),
        ("tool", False),
        ("ya", False),
        # `libyaml.libs/libhelper.so` is not an extension of a module `libyaml`.
        ("libyaml", False),
        ("pkg-1.0", False),
    ],
)
def test_ships_module(tmp_path: Path, module: str, expected: bool) -> None:
    wheel = tmp_path / "pkg.whl"
    with zipfile.ZipFile(wheel, "w") as z:
        for n in NAMES:
            z.writestr(n, "")
    assert verify.ships_module(verify.shipped_names(wheel), module) is expected


def test_wheel_url_prefers_pure_python() -> None:
    files = [
        {"packagetype": "bdist_wheel", "filename": "a-1-cp312-cp312-win_amd64.whl", "url": "win"},
        {"packagetype": "bdist_wheel", "filename": "a-1-py3-none-any.whl", "url": "pure"},
        {"packagetype": "sdist", "filename": "a-1.tar.gz", "url": "sdist"},
    ]
    assert verify.wheel_url(files) == "pure"
    assert verify.wheel_url(files[:1]) == "win"
    assert verify.wheel_url(files[2:]) is None


def test_missing_provided_looks_back_for_a_dropped_module() -> None:
    wheels = {
        "3": ["setuptools/__init__.py"],
        "2": ["setuptools/__init__.py", "_distutils_hack/__init__.py"],
        "1": ["pkg_resources/__init__.py", "setuptools/__init__.py"],
    }
    asked: list[str] = []

    def names_of(files: list[dict]) -> list[str] | None:
        asked.append(files[0]["v"])
        return wheels[files[0]["v"]]

    finals = [(v, [{"v": v}]) for v in ("3", "2", "1")]
    modules = ["setuptools", "pkg_resources", "_distutils_hack"]
    assert verify.missing_provided("setuptools", finals, modules, names_of) == []
    assert asked == ["3", "2", "1"]
    assert verify.missing_provided("setuptools", finals, [*modules, "gone"], names_of) == [
        "gone is not shipped by setuptools 3 or the 29 releases before it"
    ]
    asked.clear()
    assert verify.missing_provided("setuptools", finals, ["setuptools"], names_of) == []
    assert asked == ["3"]
    assert verify.missing_provided("s", finals[:1], ["x"], lambda files: None) == [
        "s 3 has no wheel to read the modules from"
    ]


def test_missing_provided_stops_after_the_window() -> None:
    finals = [(str(i), [{"v": i}]) for i in range(40)]
    asked: list[int] = []

    def names_of(files: list[dict]) -> list[str]:
        asked.append(files[0]["v"])
        return ["x.py"]

    assert len(verify.missing_provided("p", finals, ["y"], names_of)) == 1
    assert len(asked) == verify.PROVIDES_LOOKBACK


def test_missing_provided_skips_a_release_without_a_wheel() -> None:
    wheels = {"3": None, "2": ["a.py"], "1": ["b.py"]}

    def names_of(files: list[dict]) -> list[str] | None:
        return wheels[files[0]["v"]]

    finals = [(v, [{"v": v}]) for v in ("3", "2", "1")]
    assert verify.missing_provided("p", finals, ["a", "b"], names_of) == []
    assert verify.missing_provided("p", finals, ["c"], names_of) == [
        "c is not shipped by p 3 or the 29 releases before it"
    ]


@pytest.mark.parametrize("name", effect_rows.RECIPES)
def test_the_rows_name_the_category_of_what_a_call_does(name: str) -> None:
    if not effect_rows.installed(name):
        pytest.skip(f"{name} is not installed")
    # The recipe patches the sockets of the interpreter it runs in.
    child = subprocess.run(
        [sys.executable, "-B", effect_rows.__file__, name], capture_output=True, text=True, timeout=120
    )
    assert child.returncode == 0, child.stdout + child.stderr


def test_a_row_that_names_another_category_is_found() -> None:
    watch = effect_rows.Watch.__new__(effect_rows.Watch)
    watch.seen = {"a.get": {"net"}, "a.build": set(), "a.load": {"fs"}, "a.new": {"net"}}
    watch.evidence = {symbol: {"what"} for symbol in watch.seen}
    rows = {"a.get": {"effects": ["blocking_net"]}, "a.build": {"effects": []}, "a.load": {"effects": ["net"]}}
    assert effect_rows.differences(watch, rows) == [
        "a.load: the row names ['net'], saw ['fs'] ['what']",
        "a.new: no row, saw ['net']",
    ]
