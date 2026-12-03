#!/usr/bin/env python3
"""The declaration reader against `scripts/build_typeshed_kb.py` on typeshed at its pinned revision.

`heki dump-library-types` reads typeshed's `stdlib/` and the bundled namespaces' `stubs/` with
heki's own parser; its rows must equal the rows of `kb/ecosystem/typeshed_stdlib.tsv` and
`typeshed_thirdparty.tsv`, which `build_typeshed_kb.py --check` holds to the script, and on each
standard-library tree under `tests/library_types/fixtures/` the rows the script's rules give for
it. With `--skeletons` it reads each bundled namespace on its own, without `stdlib/`, the names
the namespace takes from elsewhere resolved through `typeshed_skeletons.tsv`, as heki reads a
library's stubs at run time: its rows must equal the bundled table's too. The tables' comment
lines and `D` rows (the revision and the release range of each bundled distribution) are the
script's bookkeeping, not declarations, and are left out of the comparison.

The typeshed tree is downloaded as the script does and kept under `--cache` by revision.
"""

from __future__ import annotations

import argparse
import difflib
import importlib.util
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


def load_builder():
    # The generator imports the list of generated files from its own directory, which a module
    # loaded by its path does not put on the import path.
    sys.path.insert(0, str(REPO / "scripts"))
    spec = importlib.util.spec_from_file_location("build_typeshed_kb", REPO / "scripts" / "build_typeshed_kb.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def typeshed_tree(builder, cache: Path | None) -> tuple[Path, tempfile.TemporaryDirectory | None]:
    if cache is None:
        tmp = tempfile.TemporaryDirectory()
        return builder.download(Path(tmp.name)), tmp
    tree = cache / builder.TYPESHED_COMMIT
    if not tree.is_dir():
        cache.mkdir(parents=True, exist_ok=True)
        # Downloaded beside the cache and renamed only when complete, so a cut download is
        # never taken for the tree.
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            builder.download(Path(tmp)).rename(tree)
    return tree, None


def table_rows(path: Path) -> list[str]:
    lines = path.read_text(encoding="utf-8").splitlines()
    return [line for line in lines if not line.startswith(("#", "D\t"))]


def dump(heki: str, *args: str) -> list[str]:
    done = subprocess.run([heki, "dump-library-types", *args], capture_output=True, text=True, check=False)
    if done.returncode != 0 or done.stderr:
        sys.exit(f"heki dump-library-types {' '.join(args)}: exit {done.returncode}\n{done.stderr}")
    return done.stdout.splitlines()


def compare(name: str, expected: list[str], got: list[str]) -> bool:
    if expected == got:
        print(f"{name}: {len(got)} rows, equal")
        return True
    diff = list(difflib.unified_diff(expected, got, "build_typeshed_kb.py", "heki", lineterm="", n=0))
    print(f"{name}: {len(diff)} diff lines", file=sys.stderr)
    for line in diff[:60]:
        print(line, file=sys.stderr)
    return False


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--heki", default=str(REPO / "target" / "debug" / "heki"))
    parser.add_argument("--typeshed", type=Path, help="a typeshed checkout at the script's revision")
    parser.add_argument("--cache", type=Path, help="keep the downloaded tree here, by revision")
    args = parser.parse_args()
    builder = load_builder()
    if args.typeshed:
        tree, tmp = args.typeshed, None
    else:
        tree, tmp = typeshed_tree(builder, args.cache)
    try:
        equal = compare("stdlib", table_rows(builder.OUTPUT), dump(args.heki, str(tree / "stdlib"), "--stdlib"))
        bundled = table_rows(builder.THIRD_PARTY_OUTPUT)
        equal &= compare("bundled", bundled, dump(args.heki, str(tree / "stubs")))
        equal &= compare("bundled, each alone", bundled, dump(args.heki, str(tree / "stubs"), "--skeletons"))
        for fixture in sorted((REPO / "tests" / "library_types" / "fixtures").iterdir()):
            expected = builder.Table(builder.Stubs(builder.read_stdlib(fixture))).rows()
            equal &= compare(f"fixture {fixture.name}", expected, dump(args.heki, str(fixture), "--stdlib"))
    finally:
        if tmp is not None:
            tmp.cleanup()
    return 0 if equal else 1


if __name__ == "__main__":
    sys.exit(main())
