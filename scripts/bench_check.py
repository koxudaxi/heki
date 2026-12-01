#!/usr/bin/env python3
"""Measure cold, unchanged and one-file-edited check latency on the generated memory fixture."""

import argparse
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from check_memory import generate


def run(
    binary: Path, project: Path, cache: Path
) -> tuple[float, tuple[int, bytes, bytes]]:
    env = {**os.environ, "HEKI_CACHE_DIR": str(cache), "NO_COLOR": "1"}
    env.pop("HEKI_NO_CACHE", None)
    start = time.perf_counter()
    result = subprocess.run(
        [binary, "check", "."], cwd=project, env=env, capture_output=True
    )
    elapsed = (time.perf_counter() - start) * 1000
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr.decode(errors="replace"))
    return elapsed, (result.returncode, result.stdout, result.stderr)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--heki", type=Path, default=Path("target/release/heki"))
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    binary = args.heki.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        project = root / "project"
        generate(project)
        source = project / "pkg/models.py"
        original = source.read_bytes()
        edited = (
            original + b"\n\nasync def example():\n    import time\n    time.sleep(1)\n"
        )
        timings = {name: [] for name in ("cold", "unchanged", "edited")}
        for i in range(args.runs):
            cache = root / f"cache-{i}"
            source.write_bytes(original)
            cold, first = run(binary, project, cache)
            warm, second = run(binary, project, cache)
            source.write_bytes(edited)
            changed, third = run(binary, project, cache)
            if first != second or second == third:
                raise RuntimeError(
                    "Expected identical unchanged reports and a new report after the edit"
                )
            for name, ms in (("cold", cold), ("unchanged", warm), ("edited", changed)):
                timings[name].append(ms)
    for name, samples in timings.items():
        print(
            f"{name:10} {statistics.median(samples):8.2f} ms (median of {len(samples)})"
        )


if __name__ == "__main__":
    main()
