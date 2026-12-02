#!/usr/bin/env python3
"""Shapes where taking an unused suppression's comment line away could change the program.
`suppression_fix_shapes.json` holds each `source`, the `fixed` text `heki check --fix` with
`report-unused-suppressions` gives for it, and, where it differs from the original, the `old`
text the fix gave by taking the line away with its break. `main()` runs each on CPython: the
fixed text runs as the source does (Preserved), or is the source itself (Blocked), and each old
text runs differently or does not parse. `crates/heki/tests/e2e_suppressions.rs` asserts that
heki gives each `fixed` text.

Usage: python3.15 tests/difftest/suppression_fix_counterexamples.py   (exit status 0 = all hold)
"""

from __future__ import annotations

import json
import pathlib
import subprocess
import sys
import tempfile

SHAPES = pathlib.Path(__file__).with_name("suppression_fix_shapes.json")


def run(source: str, directory: pathlib.Path) -> tuple[int, str]:
    """The exit status and output of `source` run as a file, its bytes as written (line breaks
    and encoding declaration included)."""
    path = directory / "shape.py"
    path.write_bytes(source.encode("utf-8"))
    done = subprocess.run(
        [sys.executable, str(path)], capture_output=True, text=True, check=False
    )
    return done.returncode, done.stdout


def main() -> int:
    shapes = json.loads(SHAPES.read_text(encoding="utf-8"))
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        directory = pathlib.Path(tmp)
        for shape in shapes:
            name = shape["name"]
            original = run(shape["source"], directory)
            if original[0] != 0:
                failures.append(f"{name}: the source does not run")
            if shape["fixed"] == shape["source"]:
                verdict = "Blocked"
            elif run(shape["fixed"], directory) == original:
                verdict = "Preserved"
            else:
                verdict = "CHANGED"
                failures.append(f"{name}: the fixed text runs differently")
            if "old" in shape and run(shape["old"], directory) == original:
                failures.append(f"{name}: the old text runs as the source does")
            print(f"{verdict:9} {name}")
    for failure in failures:
        print(f"FAIL {failure}")
    print(f"{len(shapes)} shapes, {len(failures)} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
