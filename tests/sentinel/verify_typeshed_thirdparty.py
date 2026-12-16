#!/usr/bin/env python3
"""Layer 2 sentinel for `kb/ecosystem/typeshed_thirdparty.tsv`, the declarations heki bundles
from typeshed's stubs of a few libraries.

The table's layout, which heki's lazy decoding relies on:
  1. A `D <namespace> <distribution> <range> <revision>` row per namespace of the builder's
     `THIRD_PARTY`, at the builder's pinned revision, opens the table, and nothing else does.
  2. Each row is a type or a signature (`A`, `C`, `F`, `R`, `V`, `P`): no row states an effect,
     which comes from the catalog alone.
  3. Every row is named under one namespace of a `D` row, and each namespace's rows are one run,
     in the order of the `D` rows; the header's digest is the rows' (heki keys caches by it).
Against a release the range admits, installed in a throwaway virtual environment
(`uv pip install`), and imported in a child interpreter there:
  4. Every class (`C`), module function (`F` of kind `f`) and module variable (`V`) the rows name
     publicly (no part of the name private) is there at run time, by the name of the row, unless
     its module needs a distribution the library leaves optional or another platform
     (`OTHER_PLATFORM` names the rest).
`--layout-only` checks 1-3 alone; `--only NAMESPACE` checks 4 for that namespace alone
(`tensorflow` is checked only when named, for its size).

Usage: python3 tests/sentinel/verify_typeshed_thirdparty.py [--layout-only] [--only NAMESPACE]
(exit status 0 = no failure; 4 needs `uv` and access to PyPI.)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
TABLE = REPO / "kb" / "ecosystem" / "typeshed_thirdparty.tsv"
BUILDER = REPO / "scripts" / "build_typeshed_kb.py"
ROW_TAGS = {"A", "C", "F", "M", "R", "V", "P"}
LARGE = {"tensorflow"}
# Names the stubs declare that a library binds only on another platform.
OTHER_PLATFORM = {
    "dateutil.tz.tzwinbase": "bound on Windows only",
    "pexpect.utils.InterruptedError": "the builtin, bound by the module on Python 2 only",
}

CHILD = r"""
import importlib, importlib.util, json, sys

class Optional(Exception):
    pass

def is_module(name):
    try:
        return importlib.util.find_spec(name) is not None
    except ImportError:
        return False

def lookup(name):
    parts = name.split(".")
    for cut in range(len(parts), 0, -1):
        try:
            value = importlib.import_module(".".join(parts[:cut]))
        except ImportError as error:
            # The module is there but needs an optional distribution or another platform.
            if is_module(".".join(parts[:cut])):
                raise Optional from error
            continue
        for part in parts[cut:]:
            value = getattr(value, part)
        return value
    raise ImportError(name)

missing = []
for name in json.load(sys.stdin):
    try:
        lookup(name)
    except Optional:
        pass
    except Exception as error:
        missing.append(f"{name}: {type(error).__name__}")
json.dump(missing, sys.stdout)
"""


def builder_constants() -> tuple[str, set[str]]:
    text = BUILDER.read_text(encoding="utf-8")
    commit = re.search(r'^TYPESHED_COMMIT = "([0-9a-f]+)"', text, re.M).group(1)
    block = re.search(r"^THIRD_PARTY = \{(.*?)^\}", text, re.M | re.S).group(1)
    return commit, set(re.findall(r'^\s+"([^"]+)":', block, re.M))


def read_table() -> tuple[list[list[str]], list[list[str]]]:
    sources, rows = [], []
    for line in TABLE.read_text(encoding="utf-8").splitlines():
        if line.startswith("#"):
            continue
        fields = line.split("\t")
        (sources if fields[0] == "D" and not rows else rows).append(fields)
    return sources, rows


def check_layout(sources: list[list[str]], rows: list[list[str]]) -> list[str]:
    failures = []
    commit, namespaces = builder_constants()
    if {s[1] for s in sources} != namespaces:
        failures.append(f"D rows {sorted(s[1] for s in sources)} differ from THIRD_PARTY {sorted(namespaces)}")
    for source in sources:
        if len(source) != 5 or source[4] != commit:
            failures.append(f"D row {source} is not `D <namespace> <distribution> <range> {commit}`")
    order = [s[1] for s in sources]
    lines = TABLE.read_text(encoding="utf-8").splitlines()
    declared = [l.split()[3].rstrip(":") for l in lines if l.startswith("# Rows sha256 ")]
    digest = hashlib.sha256("\n".join(l for l in lines if not l.startswith("#")).encode()).hexdigest()
    if declared != [digest]:
        failures.append(f"the header's digest {declared} is not the rows' {digest}")
    seen: list[str] = []
    for fields in rows:
        if fields[0] not in ROW_TAGS or len(fields) < 2:
            failures.append(f"row {fields[:3]} is no type or signature row")
            continue
        top = fields[1].partition(".")[0]
        if top not in order:
            failures.append(f"row {fields[:2]} is under no D namespace")
        elif not seen or seen[-1] != top:
            if top in seen:
                failures.append(f"the rows of {top} are not one run")
            seen.append(top)
    if seen != [n for n in order if n in seen]:
        failures.append(f"namespaces {seen} are not in the order of the D rows {order}")
    return failures


def names_at_run_time(rows: list[list[str]], namespace: str) -> list[str]:
    names = set()
    for fields in rows:
        if fields[1].partition(".")[0] != namespace or any(p.startswith("_") for p in fields[1].split(".")):
            continue
        if fields[1] in OTHER_PLATFORM:
            continue
        if fields[0] in ("C", "V") or (fields[0] == "F" and fields[2] == "f"):
            names.add(fields[1])
    return sorted(names)


def check_release(source: list[str], rows: list[list[str]]) -> list[str]:
    _, namespace, distribution, version_range, _ = source
    with tempfile.TemporaryDirectory() as tmp:
        venv = Path(tmp) / "venv"
        subprocess.run(["uv", "venv", "-q", "--python", sys.executable, str(venv)], check=True)
        python = venv / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        subprocess.run(
            ["uv", "pip", "install", "-q", "--python", str(python), f"{distribution}{version_range}"],
            check=True,
        )
        names = names_at_run_time(rows, namespace)
        done = subprocess.run(
            [str(python), "-I", "-c", CHILD],
            input=json.dumps(names),
            capture_output=True,
            text=True,
            check=True,
        )
    return [f"{distribution}{version_range}: {m}" for m in json.loads(done.stdout)]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--layout-only", action="store_true", help="check the layout alone")
    parser.add_argument("--only", help="check the release of this namespace alone")
    args = parser.parse_args()
    sources, rows = read_table()
    if args.only and not any(s[1] == args.only for s in sources):
        known = ", ".join(sorted({s[1] for s in sources}))
        parser.error(f"--only {args.only!r} matches no namespace (known: {known})")
    failures = check_layout(sources, rows)
    if not args.layout_only:
        if args.only:
            released = [s for s in sources if s[1] == args.only]
        else:
            released = [s for s in sources if s[1] not in LARGE]
        for source in released:
            failures.extend(check_release(source, rows))
    for failure in failures:
        print(failure, file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
