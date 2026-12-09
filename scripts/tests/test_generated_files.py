"""Tests of `generated_files.py`: the one list of the files that scripts write from sources in the repository."""

from __future__ import annotations

from pathlib import Path

import build_docs
import build_llms_txt
import build_tool_codes
import build_typeshed_kb
import generated_files
import pytest
from helpers import ROOT


def test_every_listed_file_and_directory_exists() -> None:
    listed = (
        *generated_files.GENERATED_DIRECTORIES,
        *sorted(generated_files.GENERATED_FILES),
        *sorted(generated_files.PAGES_WITH_GENERATED_PARTS),
    )
    assert [path for path in listed if not (ROOT / path).exists()] == []


def test_the_writers_outputs_are_listed() -> None:
    outputs = [
        build_docs.RULES_DIR / "index.md",
        build_docs.CLI_PAGE,
        build_docs.EXPERIMENTAL_PAGE,
        build_docs.RECOMMEND_SCHEMA,
        build_docs.EXAMPLE_IMAGE,
        build_docs.PRECISION_PAGE,
        build_docs.RECOMMEND_PAGE,
        build_docs.GETTING_STARTED_PAGE,
        build_llms_txt.LLMS,
        build_llms_txt.LLMS_FULL,
        build_typeshed_kb.OUTPUT,
        build_typeshed_kb.THIRD_PARTY_OUTPUT,
        build_typeshed_kb.SKELETONS_OUTPUT,
        build_tool_codes.OUTPUT,
    ]
    generated_files.require_listed(ROOT, outputs)


@pytest.mark.parametrize("page", sorted(generated_files.PAGES_WITH_GENERATED_PARTS))
def test_a_page_with_generated_parts_is_not_a_generated_file(page: str) -> None:
    assert not generated_files.is_generated(page)


def test_a_writer_with_an_unlisted_output_is_refused(tmp_path: Path) -> None:
    outputs = [tmp_path / "kb" / "ecosystem" / "typeshed_stdlib.tsv", tmp_path / "kb" / "new_table.tsv"]
    with pytest.raises(SystemExit, match=r"Not listed in scripts/generated_files\.py: kb/new_table\.tsv$"):
        generated_files.require_listed(tmp_path, outputs)
