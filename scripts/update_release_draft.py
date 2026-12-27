"""Plan the draft release, labels, and comments for the analyzed pull requests; write nothing to GitHub.

The draft accumulates: its ``## Breaking Changes`` section keeps the items of every analyzed pull
request under their headings, ``## Experimental`` the items about changes to experimental
features, and ``## Changes`` lists every merged pull request as ``* <title> (#<number>)``, except
those labeled `maintenance` or `dependencies`. The items and the line of a pull request analyzed
again replace the earlier ones. Other text in the draft is kept.

The next version follows 0.x semantics from the newest published release: a breaking change bumps
the minor version (0.1.x -> 0.2.0) and anything else the patch. When the manifests already name a
later version, the draft takes it. A draft whose version is already later than its changes need
keeps it: a later push may have read it from newer manifests than the checkout of a run that is
rerun has. The draft's tag is ``v<version>``, and the tag is the release's
version: the release workflow writes it into the manifests before it builds
(`scripts/set_release_versions.py`).

A pull request analyzed again keeps one analysis comment: the workflow's earlier comment, found
by its first line, is updated instead of a new one being posted. A pull request labeled
`breaking-change` that the analysis finds not breaking loses the label.

A pull request without an analysis file, because its analysis failed or was refused, stays out of
the plan and is named in ``missing_prs``. When the failed jobs of the run are run again, this
script gets the analyses of all its pull requests once more: ``--skip-analyzed`` leaves out those
labeled `breaking-change-analyzed`, the last thing the workflow writes, whose items the draft (or
the release published from it) already holds.

The plan directory gets ``release.json`` (the body of the create or update request),
``comment-<number>.json`` and ``comment-<number>.id`` (the earlier comment to update, empty for a
new one) for each pull request, and the step outputs (``release_id``, empty for a new draft;
``tag``; ``breaking_prs``; ``stale_breaking_prs``, the pull requests that lose the label;
``pr_numbers``, the pull requests of the plan; ``missing_prs``). The workflow's write steps send
them. Without a pull request to plan for, there are only the last two outputs and no files.
"""

from __future__ import annotations

import argparse
import json
import re
import unicodedata
from collections.abc import Iterable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from release_draft_common import (
    ANALYZED_LABEL,
    BREAKING_CHANGE_HEADINGS,
    BREAKING_LABEL,
    UNLISTED_LABELS,
    Version,
    fail,
    format_version,
    json_lines,
    parse_version,
    published_versions,
)
from set_release_versions import manifest_versions
from validate_release_draft_analysis import (
    EM_DASH,
    Analysis,
    validate_content_format,
    validate_reasoning,
    validate_structured_output,
)

ROOT = Path(__file__).resolve().parent.parent
BREAKING_SECTION = "## Breaking Changes"
EXPERIMENTAL_SECTION = "## Experimental"
CHANGES_SECTION = "## Changes"
COMMENT_MARKER = "<!-- heki-release-draft: breaking-change-analysis -->"
WORKFLOW_AUTHOR = "github-actions[bot]"
"""The author of what the workflow writes with `GITHUB_TOKEN`; no one else can post as it."""
BUMP_NOTICE_PREFIX = "Before publishing this draft, bump the version to "
"""The start of the line a draft began with while the manifests had to be bumped by hand; parsing
a draft drops it."""
MARKDOWN_PUNCTUATION = re.compile(r"([\\`*_\[\]<>|~@])")
INVISIBLE_CATEGORIES = frozenset({"Cc", "Cf", "Cs", "Zl", "Zp"})


@dataclass(frozen=True)
class MergedPullRequest:
    """An analyzed pull request with the title and labels the draft lists it by."""

    number: int
    title: str
    labels: frozenset[str]
    analysis: Analysis
    comment_id: int | None = None
    """The workflow's earlier analysis comment on the pull request, if it has one."""


@dataclass
class DraftBody:
    """The parts of a draft release body the merge reads and writes."""

    preamble: list[str] = field(default_factory=list)
    breaking: dict[str, list[str]] = field(default_factory=dict)
    experimental: list[str] = field(default_factory=list)
    changes: list[str] = field(default_factory=list)
    other_sections: list[list[str]] = field(default_factory=list)

    def has_breaking_changes(self) -> bool:
        return any(self.breaking.values())


@dataclass(frozen=True)
class Plan:
    """What the write steps send: the draft release, one comment per pull request, and the labels."""

    release_id: int | None
    release: dict[str, Any]
    comments: dict[int, str]
    comment_ids: dict[int, int | None]
    breaking_prs: list[int]
    stale_breaking_prs: list[int]


def _parse_args(argv: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--pr-numbers", required=True, nargs="+", type=int, help="in merge order")
    parser.add_argument("--analyses-dir", required=True, type=Path)
    parser.add_argument("--prs-path", required=True, type=Path)
    parser.add_argument(
        "--comments-dir",
        required=True,
        type=Path,
        help="comments-<number>.jsonl: each pull request's comments as {id, author, body}",
    )
    parser.add_argument("--releases-path", required=True, type=Path)
    parser.add_argument("--plan-dir", required=True, type=Path)
    parser.add_argument(
        "--skip-analyzed",
        action="store_true",
        help=f"leave out the pull requests labeled {ANALYZED_LABEL}",
    )
    parser.add_argument("--github-output-path", required=True, type=Path)
    parser.add_argument(
        "--root", default=ROOT, type=Path, help="the checkout whose manifests are read"
    )
    return parser.parse_args(argv)


def plain_title(title: str) -> str:
    """Return a pull request title as one line of inert Markdown that renders as the title's text."""
    text = "".join(
        " " if unicodedata.category(character) in INVISIBLE_CATEGORIES else character
        for character in title
    )
    text = " ".join(text.replace(EM_DASH, "-").split())
    return MARKDOWN_PUNCTUATION.sub(r"\\\1", text)


def _ends_with_pr(line: str, number: int) -> bool:
    return line.rstrip().endswith(f"(#{number})")


def parse_body(body: str) -> DraftBody:
    """Split a draft body into its sections, without a line asking for a version bump."""
    draft = DraftBody()
    section: list[str] | None = draft.preamble
    breaking_heading: str | None = None
    for line in body.replace("\r\n", "\n").split("\n"):
        if line.startswith("## "):
            breaking_heading = None
            if line.rstrip() == BREAKING_SECTION:
                section = None
            elif line.rstrip() == EXPERIMENTAL_SECTION:
                section = draft.experimental
            elif line.rstrip() == CHANGES_SECTION:
                section = draft.changes
            else:
                draft.other_sections.append([line])
                section = draft.other_sections[-1]
            continue
        if section is None:
            if line.startswith("### "):
                breaking_heading = line.removeprefix("### ").strip()
                draft.breaking.setdefault(breaking_heading, [])
            elif line.strip():
                draft.breaking.setdefault(breaking_heading or "", []).append(line)
        elif section is draft.preamble:
            if not line.startswith(BUMP_NOTICE_PREFIX):
                section.append(line)
        elif section is draft.changes or section is draft.experimental:
            if line.strip():
                section.append(line)
        else:
            section.append(line)
    return draft


def breaking_items(content: str) -> dict[str, list[str]]:
    """Return the validated items of one analysis by heading."""
    items: dict[str, list[str]] = {}
    heading = ""
    for line in content.splitlines():
        if line.startswith("### "):
            heading = line.removeprefix("### ")
        elif line.strip():
            items.setdefault(heading, []).append(line)
    return items


def merge_pull_requests(draft: DraftBody, pulls: list[MergedPullRequest]) -> DraftBody:
    """Add each pull request's items and change line, replacing those of an earlier analysis."""
    for pull in pulls:
        for heading, lines in draft.breaking.items():
            draft.breaking[heading] = [
                line for line in lines if not _ends_with_pr(line, pull.number)
            ]
        draft.experimental = [
            line for line in draft.experimental if not _ends_with_pr(line, pull.number)
        ]
        draft.changes = [line for line in draft.changes if not _ends_with_pr(line, pull.number)]
        if pull.analysis.has_breaking_changes:
            for heading, items in breaking_items(pull.analysis.breaking_changes_content).items():
                draft.breaking.setdefault(heading, []).extend(items)
        draft.experimental += [
            line for line in pull.analysis.experimental_changes_content.splitlines() if line.strip()
        ]
        if not pull.labels & UNLISTED_LABELS:
            draft.changes.append(f"* {plain_title(pull.title)} (#{pull.number})")
    return draft


def _heading_order(heading: str, position: int) -> tuple[int, int]:
    """Known headings in their fixed order, then any other heading where the draft had it."""
    if heading in BREAKING_CHANGE_HEADINGS:
        return 0, BREAKING_CHANGE_HEADINGS.index(heading)
    return 1, position


def render_body(draft: DraftBody) -> str:
    """Return the draft body: the leading text, the three sections, then any other section."""
    parts: list[str] = []
    if preamble := "\n".join(draft.preamble).strip():
        parts.append(preamble)
    if draft.has_breaking_changes():
        parts.append(BREAKING_SECTION)
        ordered = sorted(
            enumerate(draft.breaking.items()), key=lambda item: _heading_order(item[1][0], item[0])
        )
        for _, (heading, lines) in ordered:
            if lines:
                parts.append("\n".join(([f"### {heading}"] if heading else []) + lines))
    if draft.experimental:
        parts += [EXPERIMENTAL_SECTION, "\n".join(draft.experimental)]
    if draft.changes:
        parts += [CHANGES_SECTION, "\n".join(draft.changes)]
    parts += [text for section in draft.other_sections if (text := "\n".join(section).strip())]
    return "\n\n".join(parts) + "\n" if parts else ""


def next_version(latest: Version, *, breaking: bool, manifest: Version | None) -> Version:
    """Return the version after the newest published release, or the manifests' version when later."""
    major, minor, patch = latest
    if breaking:
        computed = (major, minor + 1, 0) if major == 0 else (major + 1, 0, 0)
    else:
        computed = (major, minor, patch + 1)
    return max(computed, manifest) if manifest else computed


def version_to_keep(tag: str, latest: Version, *, breaking: bool) -> Version | None:
    """Return the version of an existing draft when it is later than the changes in it need.

    ``breaking`` says whether the draft had breaking changes before this plan. A version that only
    follows from them is not kept, so that it goes down when an analysis takes the last one back.
    """
    drafted = parse_version(tag)
    needed = next_version(latest, breaking=breaking, manifest=None)
    return drafted if drafted and drafted > needed else None


def manifest_version(declared: dict[str, str]) -> Version | None:
    """Return the version the manifests agree on, or None when they differ or name a pre-release."""
    values = set(declared.values())
    return parse_version(values.pop()) if len(values) == 1 else None


def _validated_release(record: Any) -> dict[str, Any]:
    if (
        isinstance(record, dict)
        and type(record.get("id")) is int
        and isinstance(record.get("tag_name"), str)
        and isinstance(record.get("draft"), bool)
        and isinstance(record.get("prerelease"), bool)
        and (record.get("body") is None or isinstance(record["body"], str))
    ):
        return record
    fail("Unexpected release record.")


def draft_release(releases: list[dict[str, Any]]) -> dict[str, Any] | None:
    """Return the one draft release named by a version tag, None when there is none."""
    drafts = [
        release for release in releases if release["draft"] and parse_version(release["tag_name"])
    ]
    if len(drafts) > 1:
        fail("More than one draft release is named by a version; delete all but one.")
    return drafts[0] if drafts else None


def comment_body(pull: MergedPullRequest, tag: str) -> str:
    """Return the comment that reports the analysis on the pull request."""
    analysis = pull.analysis
    lines = [COMMENT_MARKER, "## Breaking change analysis", ""]
    if analysis.has_breaking_changes:
        lines += [
            f"Result: breaking changes found. The pull request is labeled `{BREAKING_LABEL}`.",
            "",
        ]
    else:
        lines += ["Result: no breaking changes found.", ""]
    lines += [f"Reasoning: {analysis.reasoning}", ""]
    if analysis.has_breaking_changes:
        lines += [
            f"These items are in the Breaking Changes section of the draft release {tag}:",
            "",
            analysis.breaking_changes_content.strip(),
            "",
        ]
    if analysis.experimental_changes_content:
        lines += [
            f"These changes to experimental features are in the Experimental section of the draft release {tag}:",
            "",
            analysis.experimental_changes_content.strip(),
            "",
        ]
    lines += ["---", "Written by the Release Draft workflow."]
    return "\n".join(lines) + "\n"


def plan(
    pulls: list[MergedPullRequest], releases: list[dict[str, Any]], declared: dict[str, str]
) -> tuple[Plan, Version]:
    """Return the requests that update the draft, comment on each pull request, and set the labels.

    An update leaves the draft state alone: the plan updates only a release it read as a draft,
    and an update that lands after the owner published the release must not unpublish it.
    """
    if not (published := published_versions(releases)):
        fail("No release is published, so the draft has no version to follow.")
    existing = draft_release(releases)
    latest, _ = published[0]
    draft = parse_body((existing or {}).get("body") or "")
    kept = (
        version_to_keep(existing["tag_name"], latest, breaking=draft.has_breaking_changes())
        if existing
        else None
    )
    draft = merge_pull_requests(draft, pulls)
    version = next_version(
        latest, breaking=draft.has_breaking_changes(), manifest=manifest_version(declared)
    )
    if kept:
        version = max(version, kept)
    tag = f"v{format_version(version)}"
    release: dict[str, Any] = {
        "tag_name": tag,
        "name": tag,
        "body": render_body(draft),
    }
    if existing is None:
        release |= {"draft": True, "target_commitish": "main"}
    return (
        Plan(
            release_id=existing["id"] if existing else None,
            release=release,
            comments={pull.number: comment_body(pull, tag) for pull in pulls},
            comment_ids={pull.number: pull.comment_id for pull in pulls},
            breaking_prs=[pull.number for pull in pulls if pull.analysis.has_breaking_changes],
            stale_breaking_prs=[
                pull.number
                for pull in pulls
                if not pull.analysis.has_breaking_changes and BREAKING_LABEL in pull.labels
            ],
        ),
        version,
    )


def load_analysis(path: Path, number: int) -> Analysis:
    """Load an analysis the analyze job validated, and check its structure again."""
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        fail(f"The analysis of pull request #{number} is unavailable.")
    if not isinstance(raw, dict):
        fail(f"The analysis of pull request #{number} is invalid.")
    analysis = validate_structured_output(raw)
    validate_reasoning(analysis.reasoning)
    # The analyze job checked the removal claims against the exact diff, which this job does not have.
    validate_content_format(analysis, number)
    return analysis


def analysis_comment_id(records: list[Any]) -> int | None:
    """Return the id of the workflow's oldest analysis comment among a pull request's comments."""
    found = []
    for record in records:
        match record:
            case {
                "id": int(comment_id),
                "author": str() | None as author,
                "body": str() as body,
            } if type(comment_id) is int and comment_id > 0:
                if author == WORKFLOW_AUTHOR and body.split("\n", 1)[0] == COMMENT_MARKER:
                    found.append(comment_id)
            case _:
                fail("Unexpected comment record.")
    return min(found, default=None)


def load_pull_requests(
    numbers: list[int],
    prs_path: Path,
    analyses_dir: Path,
    comments_dir: Path,
    *,
    skip_analyzed: bool,
) -> tuple[list[MergedPullRequest], list[int]]:
    """Pair each pull request's title, labels, and earlier comment with its analysis, in merge order.

    The second list has the pull requests whose analysis is missing.
    """
    records = json_lines(prs_path.read_text(encoding="utf-8"))
    if [
        record.get("number") if isinstance(record, dict) else None for record in records
    ] != numbers:
        fail("The pull request records do not match the resolved pull requests.")
    pulls = []
    missing = []
    for record in records:
        match record:
            case {"number": int(number), "title": str(title), "labels": list(labels)} if all(
                isinstance(label, str) for label in labels
            ):
                if skip_analyzed and ANALYZED_LABEL in labels:
                    print(f"Pull request #{number} is labeled {ANALYZED_LABEL}; skipping it.")
                    continue
                analysis_path = analyses_dir / f"analysis-{number}.json"
                if not analysis_path.exists():
                    missing.append(number)
                    continue
                analysis = load_analysis(analysis_path, number)
                comments = json_lines(
                    (comments_dir / f"comments-{number}.jsonl").read_text(encoding="utf-8")
                )
                pulls.append(
                    MergedPullRequest(
                        number, title, frozenset(labels), analysis, analysis_comment_id(comments)
                    )
                )
            case _:
                fail("Unexpected pull request record.")
    return pulls, missing


def write_plan(plan_dir: Path, result: Plan) -> None:
    """Write the request bodies the write steps send."""
    plan_dir.mkdir(parents=True, exist_ok=True)
    (plan_dir / "release.json").write_text(
        json.dumps(result.release, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    for number, body in result.comments.items():
        (plan_dir / f"comment-{number}.json").write_text(
            json.dumps({"body": body}, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        comment_id = result.comment_ids[number]
        (plan_dir / f"comment-{number}.id").write_text(
            f"{'' if comment_id is None else comment_id}\n", encoding="utf-8"
        )


def _numbers_output(numbers: Iterable[int]) -> str:
    return " ".join(map(str, numbers))


def plan_draft(
    pulls: list[MergedPullRequest], releases_path: Path, root: Path, plan_dir: Path
) -> dict[str, str]:
    """Plan the draft update, print it, write the request bodies, and return the outputs that name them."""
    releases = [
        _validated_release(record)
        for record in json_lines(releases_path.read_text(encoding="utf-8"))
    ]
    result, version = plan(pulls, releases, manifest_versions(root))
    write_plan(plan_dir, result)
    action = "create" if result.release_id is None else f"update release {result.release_id} as"
    print(
        f"Draft release: {action} {result.release['tag_name']} (version {format_version(version)})."
    )
    print(
        f"Breaking changes in: {', '.join(f'#{n}' for n in result.breaking_prs) or 'none of these'}."
    )
    if result.stale_breaking_prs:
        print(
            f"The {BREAKING_LABEL} label is removed from: "
            f"{', '.join(f'#{n}' for n in result.stale_breaking_prs)}."
        )
    print("----- draft body -----", result.release["body"], sep="\n")
    for number, body in result.comments.items():
        comment_id = result.comment_ids[number]
        action = "new comment" if comment_id is None else f"update of comment {comment_id}"
        print(f"----- comment on #{number} ({action}) -----", body, sep="\n")
    return {
        "release_id": "" if result.release_id is None else str(result.release_id),
        "tag": result.release["tag_name"],
        "breaking_prs": _numbers_output(result.breaking_prs),
        "stale_breaking_prs": _numbers_output(result.stale_breaking_prs),
    }


def main(argv: list[str] | None = None) -> None:
    """Plan the draft for the pull requests with an analysis and write the step outputs."""
    args = _parse_args(argv)
    if len(set(args.pr_numbers)) != len(args.pr_numbers) or min(args.pr_numbers) < 1:
        fail("Expected distinct positive pull request numbers.")
    pulls, missing = load_pull_requests(
        args.pr_numbers,
        args.prs_path,
        args.analyses_dir,
        args.comments_dir,
        skip_analyzed=args.skip_analyzed,
    )
    step_outputs = {
        "pr_numbers": _numbers_output(pull.number for pull in pulls),
        "missing_prs": _numbers_output(missing),
    }
    if pulls:
        step_outputs |= plan_draft(pulls, args.releases_path, args.root, args.plan_dir)
    else:
        print("No analysis to add to the draft release.")
    with args.github_output_path.open("a", encoding="utf-8") as output:
        output.writelines(f"{name}={value}\n" for name, value in step_outputs.items())


if __name__ == "__main__":
    main()
