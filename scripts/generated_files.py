"""The files that scripts write from sources that are in the repository.

`build_docs.py`, `build_llms_txt.py`, `build_typeshed_kb.py` and `build_tool_codes.py` take their
output paths from here, and `prepare_release_draft_artifacts.py` replaces the diff of each of these
files by one summary line when a diff is too long to read. A writer refuses to run with an output
that is not listed, so a new generated file reaches the draft preparation as soon as its writer has
it.

A page that holds generated parts between hand-written text is listed apart, under
`PAGES_WITH_GENERATED_PARTS`: a writer may write it, but it is not a generated file, so its whole
diff is read.

All paths are relative to the repository root and use ``/``.
"""

from __future__ import annotations

from collections.abc import Iterable
from pathlib import Path

RULES_DIRECTORY = "docs/rules/"
HOME_PAGE = "docs/index.md"
CLI_REFERENCE = "docs/cli-reference.md"
EXPERIMENTAL_PAGE = "docs/experimental.md"
EXAMPLE_IMAGE = "docs/assets/example-check.svg"
SCHEMA_DIRECTORY = "docs/schemas/"
RECOMMEND_SCHEMA = f"{SCHEMA_DIRECTORY}recommend-3.json"
# The other JSON formats, by the name `heki check --output-format-json-schema` takes and the file
# of `docs/schemas/` it publishes (`generate-prompt` keeps its schema in the binary).
JSON_SCHEMAS = (
    "check-1",
    "report-suppressed-1",
    "summary-snapshot-2",
    "baseline-1",
    "baseline-2",
    "baseline-3",
    "baseline-4",
    "baseline-5",
    "baseline-6",
    "baseline-7",
    "baseline-8",
    "baseline-upgrade-1",
    "baseline-summary-2",
    "inspect-1",
    "inspect-imports-1",
    "inspect-contracts-1",
    "rule-3",
    "assumptions-1",
    "error-1",
    "config-1",
)
PRECISION_PAGE = "docs/precision.md"
RECOMMEND_PAGE = "docs/recommend.md"
GETTING_STARTED_PAGE = "docs/getting-started.md"
LLMS = "docs/llms.txt"
LLMS_FULL = "docs/llms-full.txt"
TYPESHED_STDLIB = "kb/ecosystem/typeshed_stdlib.tsv"
TYPESHED_THIRD_PARTY = "kb/ecosystem/typeshed_thirdparty.tsv"
TYPESHED_SKELETONS = "kb/ecosystem/typeshed_skeletons.tsv"
TOOL_CODES = "crates/heki_diagnostics/src/suppression/tool_codes.tsv"


def schema_file(name: str) -> str:
    """Return the file of `docs/schemas/` that publishes the JSON format ``name``."""
    return f"{SCHEMA_DIRECTORY}{name}.json"


GENERATED_DIRECTORIES = (RULES_DIRECTORY,)
GENERATED_FILES = frozenset(
    {
        HOME_PAGE,
        CLI_REFERENCE,
        EXPERIMENTAL_PAGE,
        EXAMPLE_IMAGE,
        RECOMMEND_SCHEMA,
        *map(schema_file, JSON_SCHEMAS),
        LLMS,
        LLMS_FULL,
        TYPESHED_STDLIB,
        TYPESHED_THIRD_PARTY,
        TYPESHED_SKELETONS,
        TOOL_CODES,
    }
)
PAGES_WITH_GENERATED_PARTS = frozenset({PRECISION_PAGE, RECOMMEND_PAGE, GETTING_STARTED_PAGE})


def is_generated(path: str) -> bool:
    """Return whether a script writes the whole file at this repository-relative path."""
    return path.startswith(GENERATED_DIRECTORIES) or path in GENERATED_FILES


def require_listed(root: Path, outputs: Iterable[Path]) -> None:
    """Stop a writer that has an output this module lists neither as generated nor as a page with generated parts."""
    unlisted = sorted(
        relative
        for output in outputs
        if not is_generated(relative := output.resolve().relative_to(root.resolve()).as_posix())
        and relative not in PAGES_WITH_GENERATED_PARTS
    )
    if unlisted:
        msg = "Not listed in scripts/generated_files.py: " + ", ".join(unlisted)
        raise SystemExit(msg)
