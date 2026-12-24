"""Generate the rules reference and the CLI reference from the `heki` binary.

- `docs/rules/index.md`: every rule, grouped by family, in Ruff's rules-page layout.
- `docs/rules/<slug>.md`: one page per rule (metadata + the rule documentation that
  `heki rule <CODE>` prints, kept in `crates/heki_rules/rule-docs/<CODE>.md`).
- `docs/cli-reference.md`: the `--help` output of every command.
- `docs/experimental.md`: the experimental features (`crates/heki_rules/src/experimental.rs`).
- `docs/precision.md`: the tables of the certifications and the measurements
  (`crates/heki_rules/src/precision.rs`), between the markers of its generated parts.
- `docs/recommend.md`: the report of `heki recommend` on the example project the page shows.
- `docs/getting-started.md`: the list of the exact rules, between the markers of its generated
  part.
- `docs/schemas/recommend-4.json`: the JSON Schema of `heki recommend --output-format json`
  (`recommend-1.json` to `recommend-3.json` stay published, unchanged, for the objects of
  versions 1 to 3).
- `docs/schemas/<name>.json`: the JSON Schema of every other JSON format heki writes
  (`heki check --output-format-json-schema <name>`), listed in `docs/output-formats.md`
  (`rule-1.json`, `rule-2.json`, `baseline-summary-1.json` and `summary-snapshot-1.json` stay published, unchanged, for the objects of the older versions).
- `docs/index.md`: the README, with its link line and badges turned into the site's buttons and
  its links to the site and to its images turned into links between the pages.
- `docs/assets/example-check.svg`: `heki check --color always` on the README's example, drawn
  as a terminal shows it (`scripts/ansi_svg.py`).

The hand-written pages are checked against the rules: the guides' lists of opt-in rules, the
experimental features and the heuristic rules (in the README, `ARCHITECTURE.md`, and the site's
pages, a table row that names a rule in a cell of its own says "experimental" exactly when the
rule is, and "heuristic" exactly when it is; the `CHANGELOG.md` section of the release an entry
names as `since` calls its target experimental), the certifications (every exact rule has one
whose census and holdout run found no false claim), and the rule documentation (every rule says
what a report states). The pins of a heki release in the pages (the pre-commit `rev:` and the
`heki==` of a command) must be the workspace version, in the pages `set_release_versions.py`
rewrites at a release.

Usage:
    python scripts/build_docs.py --heki target/release/heki
    python scripts/build_docs.py --heki target/release/heki --check  # CI: fail when stale
"""

from __future__ import annotations

import argparse
import ast
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import tokenize
import tomllib
from pathlib import Path

import ansi_svg
import generated_files
import set_release_versions

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
RULES_DIR = ROOT / generated_files.RULES_DIRECTORY
CLI_PAGE = ROOT / generated_files.CLI_REFERENCE
EXPERIMENTAL_PAGE = ROOT / generated_files.EXPERIMENTAL_PAGE
CHANGELOG = ROOT / "CHANGELOG.md"
PRECISION_PAGE = ROOT / generated_files.PRECISION_PAGE
GETTING_STARTED_PAGE = ROOT / generated_files.GETTING_STARTED_PAGE
RECOMMEND_PAGE = ROOT / generated_files.RECOMMEND_PAGE
RECOMMEND_SCHEMA = ROOT / generated_files.RECOMMEND_SCHEMA
# The command the example of `docs/recommend.md` runs in the project of its Python blocks.
RECOMMEND_EXAMPLE = ("recommend", "app")
README = ROOT / "README.md"
HOME_PAGE = ROOT / generated_files.HOME_PAGE
# The README's line of links to the site and the line of badges after it, which the site's home
# page shows as buttons.
README_LINK_LINES = re.compile(r"^📚 \[Documentation\].*\n\n\[!\[.*\n", re.MULTILINE)
HOME_BUTTONS = (
    '<p><a class="md-button md-button--primary" href="getting-started/">Quickstart</a> '
    '<a class="md-button" href="rules/">Rules</a> '
    '<a class="md-button" href="contracts/">Contracts</a> '
    '<a class="md-button" href="coding-agents/">Coding Agents</a></p>\n'
)
README_ASSETS_URL = "https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/"
SITE_PAGE_LINK = re.compile(
    r"https://heki\.koxudaxi\.dev/(?P<path>[\w-]+(?:/[\w-]+)*)/(?P<anchor>#[\w-]*)?"
)
EXAMPLE_IMAGE = ROOT / generated_files.EXAMPLE_IMAGE
# The example of the README, as `crates/heki/tests/e2e_readme_examples.rs` reads it: from its
# heading to the sentence after its files, which comes before the image of `heki check` on them.
EXAMPLE_START = "\n### A cached result changed in another file\n"
EXAMPLE_END = "\nBoth files pass Ruff"
EXAMPLE_COMMAND = "heki check"
# The blocks of the example that are files of its project.
EXAMPLE_FILE_LANGUAGES = ("python",)
FENCED_BLOCK = re.compile(r"^```(\w+)\n(.*?)^```$", re.MULTILINE | re.DOTALL)
# The width of the terminal the image shows: longer lines wrap at a space.
TERMINAL_COLUMNS = 100
EXAMPLE_IMAGE_TITLE = "heki check on the example of the README"
# What a rule's default severity says, by the consequence of the code it reports.
CONSEQUENCES = {"bug": "a bug", "minor-bug": "a bug that is rarely harmful", "slowdown": "slower code"}
# The section of every rule's documentation that lists the premises of its claim.
CLAIM_SECTION = "## What a report states"

FAMILIES = {
    "Mut": (
        "Mutation & State (MUT)",
        "Shared state written behind its owner's back: stale caches, write-ownership "
        "contracts, shared return values, and effect regressions against a saved snapshot.",
    ),
    "Eff": (
        "Execution Effects (EFF)",
        "Work that runs where it should not: blocking calls on the event loop, clients and "
        "queries inside loops.",
    ),
    "Data": (
        "Data Pipelines (DATA)",
        "Values of data formats and data libraries: quadratic re-allocation of DataFrames and "
        "arrays across loop iterations, and JSON values whose kinds Python merges.",
    ),
    "Opt": (
        "Complexity Rewrites (OPT)",
        "Quadratic patterns heki can rewrite, each proven safe by the alias analysis before a "
        "fix is offered.",
    ),
    "Imp": (
        "Imports (IMP)",
        "Imports a contract does not allow, modules importing each other, and code or "
        "dependencies the package loads that installing it does not provide, each counted as "
        "Python loads them.",
    ),
}

GENERATED = "<!-- Generated by scripts/build_docs.py. Do not edit by hand. -->\n"
# A part of a hand-written page that the generator writes: between a first line naming what it
# is generated from and a last line naming the part again, each apart from it by a blank line.
GENERATED_PART = re.compile(
    r"^<!-- Generated by scripts/build_docs\.py from [^:\n]+: (?P<name>[\w-]+)\. -->\n"
    r"(?P<body>.*?)"
    r"^<!-- End of the generated (?P=name)\. -->$",
    re.MULTILINE | re.DOTALL,
)

# A hand-written list of the opt-in rules in the guides: "Opt-in rules (`EFF105`, ...)".
OPT_IN_LIST = re.compile(r"[Oo]pt-in rules\s+\(([^)]*)\)")
RULE_CODE = re.compile(r"\b[A-Z]+\d+\b")
TABLE_CELL_SEPARATOR = re.compile(r"(?<!\\)\|")
LINK = re.compile(r"\[([^\]]+)]\([^)]+\)")
CHANGELOG_SECTION = re.compile(r"^## \[([^\]]+)]", re.MULTILINE)
LIST_ITEM = re.compile(r"^\s*[-*] ")

CLI_COMMANDS = [
    ([], "heki"),
    (["check"], "heki check"),
    (["server"], "heki server"),
    (["rule"], "heki rule"),
    (["snapshot"], "heki snapshot"),
    (["assumptions"], "heki assumptions"),
    (["inspect"], "heki inspect"),
    (["recommend"], "heki recommend"),
    (["init"], "heki init"),
    (["baseline", "upgrade"], "heki baseline upgrade"),
    (["baseline", "summary"], "heki baseline summary"),
    (["library-types", "show"], "heki library-types show"),
    (["clean"], "heki clean"),
    (["skill", "install"], "heki skill install"),
    (["version"], "heki version"),
]


def shown(path: Path) -> str:
    """A file of the repository as the messages name it: relative, with `/` on every platform."""
    return path.relative_to(ROOT).as_posix()


def user_environment() -> dict[str, str]:
    """The environment without what changes heki's output: its own variables (`--help` prints
    the value of one that is set) and `GITHUB_ACTIONS`, which chooses an output format."""
    return {
        name: value
        for name, value in os.environ.items()
        if name != "GITHUB_ACTIONS" and not name.startswith("HEKI_")
    }


def run(heki: Path, *args: str) -> str:
    out = subprocess.run(
        [str(heki), *args], capture_output=True, text=True, check=False, env=user_environment()
    )
    if out.returncode != 0:
        sys.exit(f"`heki {' '.join(args)}` failed ({out.returncode}):\n{out.stderr}")
    return out.stdout


def fix_label(rule: dict) -> str:
    if rule["auto_fix_default"]:
        return "Safe fix (`--fix`)"
    if rule["size_dependent_fix"]:
        return "Safe fix (`--fix`), pays off with size"
    if rule["unsafe_fix"]:
        return "Unsafe fix (`--fix --unsafe-fixes`)"
    return "No automatic fix"


def badges(rule: dict) -> str:
    marks = []
    if rule["auto_fix_default"] or rule["size_dependent_fix"]:
        marks.append("🛠️")
    if rule["certainty"] == "heuristic":
        marks.append("≈")
    if rule["activation"] == "opt-in":
        marks.append("🔌")
    elif rule["activation"] == "contract":
        marks.append("📜")
    if rule["experimental"]:
        marks.append("🧪")
    return " ".join(marks)


def activation_label(rule: dict) -> str:
    return {"default": "Default", "opt-in": "Opt-in", "contract": "Contract"}[rule["activation"]]


def rules_index(rules: list[dict], policy: str) -> str:
    lines = [
        GENERATED,
        "# Rules",
        "",
        f"heki has {len(rules)} rules in four families. A rule is exact when it reports only "
        "what it established and was certified on the corpus, and heuristic (≈) when a report "
        "can be wrong about the code: [Rule Precision](../precision.md) says how a rule is "
        "certified and what each one measured. Each rule's page says what a report states.",
        "",
        "- The default rules are exact, and run without a selection.",
        "- The opt-in rules marked 🔌 run when `select` / `extend-select` selects them: by code, "
        "by name, by a prefix such as `EFF`, or by `ALL`. A prefix and `ALL` leave out the "
        "experimental rules.",
        "- A report that did not establish every premise (an `EFF101` report of a blocking call "
        "that only some paths make) is shown with `lint.heuristic = true` (`--heuristic`) or when "
        "`select` / `extend-select` names the rule's code or name.",
        "- The contract rules marked 📜 run when their contract is declared, whatever their "
        "certainty.",
        "",
        "## Legend",
        "",
        "- 🛠️ The fix is applied by `heki check --fix` when heki proves it safe. The fix of a "
        "size-dependent rule (it can be slower for tiny inputs) applies once the rule is selected.",
        "- ≈ Heuristic rule: a report can be wrong about the code. Every output labels its "
        "reports `heuristic`.",
        "- 🔌 Opt-in rule.",
        "- 📜 Contract rule: it reports only what a declared contract asks for.",
        f"- 🧪 Experimental rule. {policy} See [Experimental Features](../experimental.md).",
        "",
    ]
    for family, (title, blurb) in FAMILIES.items():
        members = [r for r in rules if r["family"] == family]
        if not members:
            continue
        lines += [f"## {title}", "", blurb, "", "| Code | Name | Message | |", "| ---- | ---- | ------- | ------: |"]
        for r in members:
            summary = r["summary"].replace("|", "\\|")
            lines.append(f"| {r['code']} | [{r['slug']}]({r['slug']}.md) | {summary} | {badges(r)} |")
        lines.append("")
    return "\n".join(lines)


def when_measured(measurement: dict) -> str:
    return f"round {measurement['round']}, {measurement['date']}"


def measured(measurement: dict | None) -> str:
    """What the latest measurement of a rule found, as its page says it."""
    if measurement is None:
        return "It has not been measured yet."
    return (
        f"Of {measurement['sample']} sampled reports ({when_measured(measurement)}), "
        f"{measurement['right_percent']}% were right about the code."
    )


def rule_page(rule: dict, policy: str) -> str:
    title, _ = FAMILIES[rule["family"]]
    state = [rule["certainty"].capitalize(), activation_label(rule)]
    note = []
    if rule["heuristic_note"]:
        note += [
            '!!! note "Heuristic"',
            "",
            f"    {rule['heuristic_note']} {measured(rule['measurement'])} See "
            "[Rule Precision](../precision.md).",
            "",
        ]
    if rule["experimental"]:
        state.append("Experimental")
        note += [
            '!!! warning "Experimental"',
            "",
            f"    {rule['experimental']['reason']} {policy} See "
            "[Experimental Features](../experimental.md).",
            "",
        ]
    return "\n".join(
        [
            GENERATED,
            f"# {rule['slug']} ({rule['code']})",
            "",
            f"Family: {title} · {' · '.join(state)} · Severity `{rule['default_severity']}` "
            f"({CONSEQUENCES[rule['consequence']]}) · {fix_label(rule)}",
            "",
            rule["summary"],
            "",
            *note,
            rule["doc"].rstrip(),
            "",
        ]
    )


def experimental_target(feature: dict, slugs: dict[str, str]) -> str:
    """The target as a code span, linked to the rule's page for a rule."""
    if feature["kind"] == "rule":
        return f"[`{feature['target']}`](rules/{slugs[feature['target']]}.md)"
    return f"`{feature['target']}`"


def experimental_page(registry: dict, rules: list[dict]) -> str:
    slugs = {r["code"]: r["slug"] for r in rules}
    features = sorted(registry["features"], key=lambda f: f["id"])
    lines = [
        GENERATED,
        "# Experimental Features",
        "",
        f"{registry['policy']} A feature leaves this page when it becomes stable.",
        "",
        "An experimental rule is never enabled by default: it runs only when `select` or "
        "`extend-select` names its code or name, and `heki check` then reports it like any "
        "other rule. `heki rule <CODE>` and the rule's page say that it is experimental.",
        "",
        "heki is pre-1.0, and any release can change what it reports, its options, and its "
        "formats. The release notes list each change, and the changes that need an action from "
        "you under \"Breaking changes\", with the steps. After raising the pinned version, run "
        "`heki baseline upgrade` once "
        "([After upgrading heki](adoption.md#after-upgrading-heki)).",
        "",
        "| ID | Kind | Target | Since | Tracking |",
        "| -- | ---- | ------ | ----- | -------- |",
    ]
    for f in features:
        tracking = f"<{f['tracking']}>" if f["tracking"] else "-"
        lines.append(
            f"| `{f['id']}` | {f['kind']} | {experimental_target(f, slugs)} | {f['since']} "
            f"| {tracking} |"
        )
    for f in features:
        lines += [
            "",
            f"## `{f['id']}`",
            "",
            f"- **Kind:** {f['kind']}",
            f"- **Target:** {experimental_target(f, slugs)}",
            f"- **Since:** {f['since']}",
        ]
        if f["tracking"]:
            lines.append(f"- **Tracking:** <{f['tracking']}>")
        lines += ["", f["reason"]]
    return "\n".join(lines) + "\n"


def cli_page(heki: Path) -> str:
    lines = [
        GENERATED,
        "# CLI Reference",
        "",
        "Exit codes: `0` no diagnostic that fails the run (warnings are reported without failing "
        "it, and a heuristic report, and in test code a report of a default rule, is a warning "
        "unless the configuration makes it fail), `1` an "
        "`error` diagnostic, or any diagnostic with "
        "`--fail-on warning` (`lint.fail-on`), among the Ratchet regressions when a baseline is "
        "used (or a refused `--update-baseline`, or pending `--diff` changes), `2` configuration "
        "/ I/O errors.",
        "",
        "A file that cannot be read or does not parse does not stop the run: `heki check` checks "
        "and reports the other files. A file that does not parse or decode is a report of its "
        "own, `invalid-syntax` (exact, an `error`). A file that cannot be read is an error of the "
        "run, which exits with `2`, also when it reports diagnostics. A run over given files "
        "(file PATHS, or `--touched`) reports and fails on only the errors of those files, as it "
        "does with diagnostics, and names the other files it could not analyze in a note. A file "
        "that does not parse cannot run either, so nothing it would do is assumed; a name in "
        "its module resolves to nothing, while a module below it that parses (`pkg.users` below "
        "a `pkg/__init__.py` that does not) is still known. GitHub output writes a file that "
        "cannot be read as an `error` annotation, and SARIF output lists it as an `error` "
        "notification of a run that did not execute successfully "
        "(`invocations[0].toolExecutionNotifications`, `executionSuccessful: false`). `heki "
        "recommend`, `heki inspect`, `heki dump-open-premises`, `heki snapshot`, `heki "
        "assumptions`, and `heki dump-recommend-facts` name a file that does not parse by its "
        "report on stderr and go on as without it. `heki snapshot --write` writes nothing while "
        "such a file would leave its records out.",
        "",
        "The configuration and baseline entries a setting judges (`unmatched-contract-entries`, "
        "`unchecked-contracts`, `unused-allowances`, `report-unused-suppressions`, "
        "`baseline-exact`, `baseline-reasons`) "
        "are written to stderr in every format, as annotations at the entry in GitHub output, and "
        "as notifications in SARIF output (`invocations[0].toolConfigurationNotifications`, with "
        "the setting as `descriptor.id`). An `error` among them fails the run (exit code `1`), "
        "which then did not execute successfully. An `import-boundaries` contract whose walks "
        "stop at their budget before every importer is judged "
        "([`reach`](contracts/imports.md#import-boundaries)) is a warning of the run, written to "
        "stderr in every format, as an annotation at the contract in GitHub output, and as a "
        "`warning` notification in SARIF output (`invocations[0].toolExecutionNotifications`). "
        "`unchecked-contracts = \"error\"` makes it an error. JSON output holds the diagnostics, "
        "then one record for each of these conditions that fails the run.",
        "",
    ]
    for args, title in CLI_COMMANDS:
        help_text = run(heki, *args, "--help").rstrip()
        lines += [f"## `{title}`", "", "```text", help_text, "```", ""]
    return "\n".join(lines)


def example_files(
    text: str, page: Path, languages: tuple[str, ...] = ("python",)
) -> dict[str, str]:
    """The files of the blocks in `languages` of `text`, a part of `page`, each named on its first
    line (`# app/users.py`)."""
    files: dict[str, str] = {}
    for language, block in FENCED_BLOCK.findall(text):
        if language in languages:
            path = block.splitlines()[0].removeprefix("# ")
            if path in files:
                sys.exit(f"{shown(page)}: two examples write `{path}`")
            files[path] = block
    return files


def run_in_project(heki: Path, files: dict[str, str], args: list[str]) -> subprocess.CompletedProcess:
    """`heki <args>` in a new project holding `files` (and a `pyproject.toml`), as from a terminal
    ([`user_environment`])."""
    with tempfile.TemporaryDirectory() as directory:
        project = Path(directory)
        files = {"pyproject.toml": '[project]\nname = "t"\n', **files}
        for path, text in files.items():
            (project / path).parent.mkdir(parents=True, exist_ok=True)
            (project / path).write_text(text, encoding="utf-8", newline="\n")
        return subprocess.run(
            [str(heki), *args],
            capture_output=True,
            cwd=project,
            encoding="utf-8",
            check=False,
            env=user_environment(),
        )


def recommend_example(heki: Path) -> str:
    """The report `heki recommend` prints on the example project of `docs/recommend.md`."""
    files = example_files(RECOMMEND_PAGE.read_text(encoding="utf-8"), RECOMMEND_PAGE)
    out = run_in_project(heki, files, list(RECOMMEND_EXAMPLE))
    if out.returncode != 0:
        sys.exit(f"`heki recommend` on the example of {shown(RECOMMEND_PAGE)} failed:\n{out.stderr}")
    return f"```console\n$ heki {' '.join(RECOMMEND_EXAMPLE)}\n{out.stdout}```\n"


def readme_example(readme: str) -> dict[str, str]:
    """The files of the README's example: each Python block names its file on its first line
    (`# app/config.py`)."""
    start = readme.index(EXAMPLE_START)
    example = readme[start : readme.index(EXAMPLE_END, start)]
    return example_files(example, README, EXAMPLE_FILE_LANGUAGES)


def example_image(heki: Path) -> str:
    """`heki check` on the README's example, run with `--color always` in a project holding its
    files, drawn as a terminal shows what it prints."""
    files = readme_example(README.read_text(encoding="utf-8"))
    command = EXAMPLE_COMMAND
    out = run_in_project(heki, files, [*command.split()[1:], "--color", "always"])
    # The example's error fails the run (exit code 1); exit code 2 says the example could not be
    # checked.
    if out.returncode not in (0, 1):
        sys.exit(f"`{command}` on the README's example failed ({out.returncode}):\n{out.stderr}")
    prompt = f"\x1b[36m$\x1b[0m {command}\n"
    return ansi_svg.render(prompt + out.stdout + out.stderr, TERMINAL_COLUMNS, EXAMPLE_IMAGE_TITLE)


def certifications_table(precision: dict, rules: list[dict]) -> str:
    """The certifications, where the row of a certified rule that is still experimental says
    so."""
    experimental = {r["code"] for r in rules if r["experimental"]}
    lines = [
        "| Rule | Certified | Census: reports / false | Holdout: reports / false | Real bugs |",
        "| ---- | --------- | ----------------------: | -----------------------: | --------: |",
    ]
    for c in precision["certifications"]:
        census, holdout = c["census"], c["holdout"]
        release = c["release"] + (" (experimental)" if c["rule"] in experimental else "")
        lines.append(
            f"| `{c['rule']}` | {release} | {census['reports']} / {census['false_claims']} "
            f"| {holdout['reports']} / {holdout['false_claims']} "
            f"| {c.get('real_bugs', '-')} |"
        )
    return "\n".join(lines) + "\n"


def harm_table(precision: dict) -> str:
    """The harm of the exact reports of the certifications whose census and holdout run classed
    it."""
    lines = [
        "| Rule | Census: C / P / B / not classified | Holdout: C / P / B / not classified |",
        "| ---- | ---------------------------------- | ----------------------------------- |",
    ]

    def classes(harm: dict) -> str:
        return " / ".join(
            str(harm[k]) for k in ("confirmed", "plausible", "benign", "unclassified")
        )

    for c in precision["certifications"]:
        census, holdout = c["census"].get("harm"), c["holdout"].get("harm")
        if census is not None and holdout is not None:
            lines.append(f"| `{c['rule']}` | {classes(census)} | {classes(holdout)} |")
    return "\n".join(lines) + "\n"


def measurements_table(precision: dict, rules: list[dict]) -> str:
    """The measurements, each with the rule's certainty now."""
    certainty = {
        r["code"]: r["certainty"] + (", experimental" if r["experimental"] else "") for r in rules
    }
    lines = [
        "| Rule | Rule's tier | Measured | Sample | C / P / B / F | Right about the code "
        "| 95% interval | Real harm |",
        "| ---- | ----------- | -------- | -----: | ------------- | -------------------: "
        "| ------------ | --------: |",
    ]
    for m in precision["measurements"]:
        low, high = m["interval_percent"]
        classes = f"{m['confirmed']} / {m['plausible']} / {m['benign']} / {m['false_claims']}"
        lines.append(
            f"| `{m['rule']}` | {certainty[m['rule']]} | {when_measured(m)} | {m['sample']} "
            f"| {classes} | {m['right_percent']}% | {low}-{high}% | {m['real_harm_percent']}% |"
        )
    return "\n".join(lines) + "\n"


def default_rules_list(rules: list[dict]) -> str:
    """The rules a run without configuration runs: the exact rules that are not opt-in."""
    return "".join(
        f"- [`{r['code']}` ({r['slug']})](rules/{r['slug']}.md)\n"
        for r in rules
        if r["certainty"] == "exact" and r["activation"] == "default"
    )


def with_generated_parts(page: Path, parts: dict[str, str]) -> str:
    """The text of the hand-written `page` with the body of each generated part in `parts`
    replaced."""
    text = page.read_text(encoding="utf-8")
    found = {m["name"] for m in GENERATED_PART.finditer(text)}
    if missing := sorted(set(parts) - found):
        sys.exit(f"{shown(page)}: no generated part named {', '.join(missing)}")

    def replace(m: re.Match[str]) -> str:
        whole, start = m.group(0), m.start()
        body = f"\n{parts[m['name']]}\n" if m["name"] in parts else m["body"]
        return whole[: m.start("body") - start] + body + whole[m.end("body") - start :]

    return GENERATED_PART.sub(replace, text)


def home_page(readme: str, docs: Path = DOCS) -> str:
    """The text of `docs/index.md`: the README with the site's buttons for its link line and
    badges, its images as the pages' own, and its links to the site's pages as links between the
    files of `docs`."""
    text, count = README_LINK_LINES.subn(lambda _: HOME_BUTTONS, readme)
    if count != 1:
        sys.exit("README.md: expected one line of links to the site followed by a line of badges")

    def page_link(m: re.Match[str]) -> str:
        path = m["path"]
        for file in (f"{path}.md", f"{path}/index.md"):
            if (docs / file).is_file():
                return file + (m["anchor"] or "")
        return m[0]

    return GENERATED + SITE_PAGE_LINK.sub(page_link, text.replace(README_ASSETS_URL, "assets/"))


def outputs(heki: Path, rules: list[dict], registry: dict, precision: dict) -> dict[Path, str]:
    files = {
        RULES_DIR / "index.md": rules_index(rules, registry["policy"]),
        HOME_PAGE: home_page(README.read_text(encoding="utf-8")),
        CLI_PAGE: cli_page(heki),
        EXPERIMENTAL_PAGE: experimental_page(registry, rules),
        PRECISION_PAGE: with_generated_parts(
            PRECISION_PAGE,
            {
                "certifications": certifications_table(precision, rules),
                "harm": harm_table(precision),
                "measurements": measurements_table(precision, rules),
            },
        ),
        RECOMMEND_PAGE: with_generated_parts(RECOMMEND_PAGE, {"report": recommend_example(heki)}),
        GETTING_STARTED_PAGE: with_generated_parts(
            GETTING_STARTED_PAGE, {"default-rules": default_rules_list(rules)}
        ),
        RECOMMEND_SCHEMA: run(heki, "recommend", "--output-format-json-schema"),
        EXAMPLE_IMAGE: example_image(heki),
    }
    for name in generated_files.JSON_SCHEMAS:
        files[ROOT / generated_files.schema_file(name)] = run(
            heki, "check", "--output-format-json-schema", name
        )
    for r in rules:
        files[RULES_DIR / f"{r['slug']}.md"] = rule_page(r, registry["policy"])
    return files


def uncertified_exact_rules(rules: list[dict]) -> list[str]:
    """The exact rules without a certification whose census and holdout run found no false
    claim."""
    stale = []
    for r in rules:
        certification = r.get("certification")
        if r["certainty"] != "exact":
            continue
        if certification is None:
            stale.append(f"{r['code']}: no certification")
        else:
            census, holdout = certification["census"], certification["holdout"]
            if census["false_claims"] > 0 or holdout["false_claims"] > 0:
                stale.append(
                    f"{r['code']}: {census['false_claims']} false claim(s) in the census and "
                    f"{holdout['false_claims']} in the holdout run (exact needs none)"
                )
    return stale


def page_premises(doc: str) -> list[str]:
    """The premise names a rule page lists under "Its premises:" in its claim section."""
    lines = doc.splitlines()
    try:
        start = next(i for i, line in enumerate(lines) if line.strip() == CLAIM_SECTION)
    except StopIteration:
        return []
    names = []
    listing = False
    for line in lines[start + 1 :]:
        if line.startswith("## "):
            break
        if line.strip() == "Its premises:":
            listing = True
            continue
        match = re.match(r"- \*\*([^*]+)\*\*", line) if listing else None
        if match:
            names.append(match.group(1))
    return names


def premises_disagreeing(rules: list[dict]) -> list[str]:
    """The exact rules whose page lists other premises than the premise table
    (`crates/heki_rules/src/premises.rs`), in another order, or under other names."""
    out = []
    for r in rules:
        table = [p["name"] for p in r.get("premises", [])]
        page = page_premises(r["doc"])
        if (table or r["certainty"] == "exact") and table != page:
            out.append(f"{r['code']}: the page lists {page}, the premise table {table}")
    return out


def rules_without_claims(rules: list[dict]) -> list[str]:
    """The rules whose documentation does not say what a report states."""
    return [
        f"{r['code']}: no `{CLAIM_SECTION}` section"
        for r in rules
        if not any(line.strip() == CLAIM_SECTION for line in r["doc"].splitlines())
    ]


def stale_opt_in_lists(rules: list[dict]) -> list[str]:
    """The guides' opt-in rule lists that do not name exactly the opt-in rules."""
    opt_in = {r["code"] for r in rules if r["activation"] == "opt-in"}
    stale = []
    for page in sorted(DOCS.glob("*.md")):
        text = page.read_text(encoding="utf-8")
        for m in OPT_IN_LIST.finditer(text):
            listed = set(RULE_CODE.findall(m.group(1)))
            if listed != opt_in:
                line = text.count("\n", 0, m.start()) + 1
                missing = ", ".join(sorted(opt_in - listed)) or "-"
                extra = ", ".join(sorted(listed - opt_in)) or "-"
                stale.append(f"{shown(page)}:{line}: missing {missing}; not opt-in {extra}")
    return stale


def hand_written_pages() -> list[Path]:
    """The README, `ARCHITECTURE.md`, and the site's pages."""
    pages = [ROOT / "README.md", ROOT / "ARCHITECTURE.md", *sorted(DOCS.glob("*.md"))]
    return [p for p in pages if not p.read_text(encoding="utf-8").startswith(GENERATED)]


def stale_release_pins() -> list[str]:
    """The pins of a heki release in the pages that are not the workspace version: the pre-commit
    examples' `rev:`, the commands' `heki==`, and the refs of the GitHub Action, which
    `set_release_versions.py` rewrites at a release, and every `heki==` or use of the action of a
    hand-written page it does not rewrite."""
    version = set_release_versions.manifest_versions(ROOT)[set_release_versions.WORKSPACE_VERSION]
    stale = []
    for name, revs in set_release_versions.precommit_revs(ROOT).items():
        if not revs:
            stale.append(f"{name}: no pre-commit `rev:` line")
        stale += [f"{name}: rev: v{rev}, not v{version}" for rev in revs if rev != version]
    for name, pins in set_release_versions.package_pins(ROOT).items():
        if not pins:
            stale.append(f"{name}: no `heki==` pin")
        stale += [f"{name}: heki=={pin}, not heki=={version}" for pin in pins if pin != version]
    action = "koxudaxi/heki@"
    for name, refs in set_release_versions.action_refs(ROOT).items():
        if not refs:
            stale.append(f"{name}: no use of `{action}`")
        stale += [
            f"{name}: {action}{ref}, not {action}v{version}" for ref in refs if ref != f"v{version}"
        ]
    rewritten = {ROOT / name for name in set_release_versions.PACKAGE_PIN_DOCS}
    action_pages = {ROOT / name for name in set_release_versions.ACTION_REF_DOCS}
    for page in hand_written_pages():
        text = page.read_text(encoding="utf-8")
        if page not in rewritten and set_release_versions.PACKAGE_PIN.search(text):
            stale.append(
                f"{shown(page)}: pins `heki==`, which a release does not rewrite "
                "(add the page to PACKAGE_PIN_DOCS in scripts/set_release_versions.py)"
            )
        if page not in action_pages and set_release_versions.ACTION_REF.search(text):
            stale.append(
                f"{shown(page)}: uses `{action}`, whose ref a release does not rewrite "
                "(add the page to ACTION_REF_DOCS in scripts/set_release_versions.py)"
            )
    return stale


def rule_cell_codes(row: str, codes: set[str]) -> set[str]:
    """The rules a table row names in cells of their own (`` `EFF103`, `EFF102` ``, a link)."""
    named = set()
    for cell in TABLE_CELL_SEPARATOR.split(row.strip().strip("|")):
        tokens = [
            t.strip() for t in LINK.sub(r"\1", cell).replace("`", "").replace("*", "").split(",")
        ]
        if all(t in codes for t in tokens):
            named.update(tokens)
    return named


def list_items(text: str):
    """The items of the Markdown lists in `text`, each with its continuation lines."""
    item: list[str] = []
    for line in text.splitlines():
        if LIST_ITEM.match(line) or not line.strip():
            if item:
                yield " ".join(item)
            item = [line.strip()] if line.strip() else []
        elif item:
            item.append(line.strip())
    if item:
        yield " ".join(item)


def stale_row_marks(rules: list[dict], word: str, marked_codes: set[str]) -> list[str]:
    """The hand-written pages' table rows that name rules in cells of their own and say `word`
    other than exactly when one of them is in `marked_codes`."""
    codes = {r["code"] for r in rules}
    stale = []
    for page in hand_written_pages():
        for number, row in enumerate(page.read_text(encoding="utf-8").splitlines(), 1):
            named = rule_cell_codes(row, codes) if row.lstrip().startswith("|") else set()
            marked = word in row.lower()
            if named and marked != bool(named & marked_codes):
                listed = ", ".join(sorted(named))
                wrong = f"says {word}" if marked else f"does not say {word}"
                stale.append(f"{shown(page)}:{number}: the row of {listed} {wrong}")
    return stale


def stale_experimental_marks(rules: list[dict], registry: dict) -> list[str]:
    """The hand-written pages' marks of experimental features that disagree with the registry."""
    experimental = {r["code"] for r in rules if r["experimental"]}
    stale = stale_row_marks(rules, "experimental", experimental)
    text = CHANGELOG.read_text(encoding="utf-8")
    starts = list(CHANGELOG_SECTION.finditer(text)) + [None]
    sections = {
        m.group(1): text[m.end() : n.start() if n else len(text)]
        for m, n in zip(starts, starts[1:])
    }
    for feature in sorted(registry["features"], key=lambda f: f["id"]):
        target = re.compile(rf"(?<![\w-]){re.escape(feature['target'])}(?![\w-])")
        section = sections.get(feature["since"])
        if section is not None and not any(
            target.search(item) and "experimental" in item.lower() for item in list_items(section)
        ):
            stale.append(
                f"{shown(CHANGELOG)}: [{feature['since']}] does not call "
                f"{feature['target']} experimental"
            )
    return stale


# The rules certified before the rare-failure path existed (docs/precision.md, "Rare failures"):
# they need no recorded real bugs. A rule certified later is not listed here.
CERTIFIED_BEFORE_RARE_FAILURES = frozenset(
    {
        "OPT101", "OPT102", "OPT103", "OPT110", "OPT111", "OPT120", "OPT121", "OPT130", "OPT113",
        "EFF101", "EFF103", "DATA101", "MUT110", "MUT114", "MUT101", "MUT111", "MUT119",
    }
)
RARE_REPORTS = 10
REAL_BUGS_NEEDED = 2


def rare_failures_without_real_bugs(rules: list[dict]) -> list[str]:
    """The exact rules in the default set whose census and holdout run have fewer than 10 exact
    reports and that record fewer than two real bugs, except the rules of consequence
    `minor-bug` and those certified before the rare-failure path."""
    missing = []
    for r in rules:
        certification = r.get("certification")
        if r["certainty"] != "exact" or r["activation"] != "default" or certification is None:
            continue
        if r["consequence"] == "minor-bug" or r["code"] in CERTIFIED_BEFORE_RARE_FAILURES:
            continue
        reports = certification["census"]["reports"] + certification["holdout"]["reports"]
        bugs = certification.get("real_bugs") or 0
        if reports < RARE_REPORTS and bugs < REAL_BUGS_NEEDED:
            missing.append(
                f"{r['code']}: {reports} exact report(s) in the census and the holdout run "
                f"(under {RARE_REPORTS}) and {bugs} real bug(s) recorded (needs "
                f"{REAL_BUGS_NEEDED}, as `real_bugs` in crates/heki_rules/src/precision.rs)"
            )
    return missing


def pages_outside_the_nav() -> list[str]:
    """The pages under `docs/` that the `zensical.toml` navigation does not list. A rule's page
    is reached from the rule catalog instead, and the site leaves `exclude_docs` out."""
    project = tomllib.loads((ROOT / "zensical.toml").read_text(encoding="utf-8"))["project"]
    listed: set[str] = set()

    def collect(entries: list) -> None:
        for entry in entries:
            for value in entry.values() if isinstance(entry, dict) else [entry]:
                if isinstance(value, str):
                    listed.add(value)
                else:
                    collect(value)

    collect(project["nav"])
    rule_pages = RULES_DIR.relative_to(DOCS).as_posix() + "/"
    excluded = (project.get("exclude_docs", "overrides/"), rule_pages)
    return sorted(
        shown(page)
        for page in DOCS.rglob("*.md")
        if (rel := page.relative_to(DOCS).as_posix()) not in listed and not rel.startswith(excluded)
    )


def repository_files(suffixes: tuple[str, ...]) -> list[Path]:
    """The files with one of `suffixes` outside `docs/`, build outputs, and hidden directories
    other than `.github`."""
    skipped = {"docs", "target", "dist", "sdist-tree", "site", "node_modules", "__pycache__"}
    found = []
    for directory, subdirectories, files in os.walk(ROOT):
        subdirectories[:] = sorted(
            d
            for d in subdirectories
            if d not in skipped and (not d.startswith(".") or d == ".github")
        )
        found += [Path(directory, f) for f in sorted(files) if f.endswith(suffixes)]
    return found


# Text in a script other than Latin: Cyrillic, kana, CJK ideographs, and Hangul.
NOT_ENGLISH = re.compile("[\u0400-\u04ff\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]")
# The text each file may hold in another script: the name's kanji, and the wide characters of a
# test of the terminal image.
NOT_ENGLISH_ALLOWED = {
    "README.md": "\u58c1",
    "crates/heki/src/main.rs": "\u58c1",
    "scripts/tests/test_ansi_svg.py": "\u6f22\u5b57",
}
TEXT_SUFFIXES = (".rs", ".py", ".pyi", ".toml", ".md", ".txt", ".json", ".yml", ".yaml", ".tsv", ".sh")


def text_not_in_english() -> list[str]:
    """`file:line` of text in another script outside `docs/` (AGENTS.md, invariant 7)."""
    found = []
    for path in repository_files(TEXT_SUFFIXES):
        allowed = NOT_ENGLISH_ALLOWED.get(shown(path))
        text = path.read_text(encoding="utf-8", errors="replace")
        for number, line in enumerate(text.splitlines(), 1):
            if NOT_ENGLISH.search(line.replace(allowed, "") if allowed else line):
                found.append(f"{shown(path)}:{number}")
    return found


# Development history in a comment (AGENTS.md, "Names, structure, and comments"): issue and pull
# request numbers, lanes, review items, a file and line of another project, and the projects heki
# was measured on. The ids of the counterexample suites (`S22`) name tests, not history.
HISTORY = re.compile(
    r"(?<![\w&#\[])#\d{2,5}\b|\bPR ?#?\d+\b|\bpull request #?\d+\b|\blane [A-Z]?\d+\b"
    r"|\breview item\b|\bdcg\b|\b\d+(?:\.\d+)?[kM] LOC\b|\b[\w/.-]+\.py:\d+\b"
)
# A Rust comment: from `//` to the end of the line, after an even number of quotes.
RUST_COMMENT = re.compile(r'^(?:[^"/]|"(?:\\.|[^"\\])*"|/(?!/))*//(.*)$')


# The tokens after which a string starts a statement, as a docstring does.
STATEMENT_STARTS = (tokenize.NEWLINE, tokenize.INDENT, tokenize.DEDENT)


def python_comments(text: str) -> list[tuple[int, str]]:
    """`(line, text)` of each comment and of each line of a string that is a statement of its own.

    Read with the tokenizer, not the parser: the fixtures use syntax newer than the Python that runs
    this check, which the tokenizer reads and the parser refuses.
    """
    found = []
    after = tokenize.NEWLINE
    for token in tokenize.generate_tokens(io.StringIO(text).readline):
        if token.type == tokenize.COMMENT:
            found.append((token.start[0], token.string))
        elif token.type == tokenize.STRING and after in STATEMENT_STARTS:
            try:
                doc = ast.literal_eval(token.string)
            except (ValueError, SyntaxError):
                doc = token.string
            if isinstance(doc, str):
                found += [(token.start[0] + i, line) for i, line in enumerate(doc.splitlines())]
        if token.type not in (tokenize.COMMENT, tokenize.NL):
            after = token.type
    return found


def history_in_comments() -> list[str]:
    """`file:line` of development history in the comments of the Rust and Python files."""
    found = []
    for path in repository_files((".rs", ".py")):
        if path.suffix == ".py":
            # In the encoding the file declares: a fixture may be in another one.
            with tokenize.open(path) as source:
                comments = python_comments(source.read())
        else:
            text = path.read_text(encoding="utf-8")
            comments = [
                (number, m.group(1))
                for number, line in enumerate(text.splitlines(), 1)
                if (m := RUST_COMMENT.match(line))
            ]
        found += [f"{shown(path)}:{n}" for n, comment in comments if HISTORY.search(comment)]
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    # Resolved: `subprocess` looks a bare `heki` (what `Path("./heki")` prints) up on `PATH`.
    parser.add_argument(
        "--heki",
        type=lambda p: Path(p).resolve(),
        default=ROOT / "target" / "release" / "heki",
    )
    parser.add_argument("--check", action="store_true", help="fail if a generated page is stale")
    args = parser.parse_args()
    rules = json.loads(run(args.heki, "rule", "--all", "--output-format", "json"))
    registry = json.loads(run(args.heki, "dump-experimental"))
    precision = json.loads(run(args.heki, "dump-precision"))
    heuristic = {r["code"] for r in rules if r["certainty"] == "heuristic"}
    disagreements = {
        "Opt-in rule lists in the guides disagree with the rules": stale_opt_in_lists(rules),
        "Experimental features are marked differently from the registry": (
            stale_experimental_marks(rules, registry)
        ),
        "Heuristic rules are marked differently from the rules": (
            stale_row_marks(rules, "heuristic", heuristic)
        ),
        "Exact rules lack their certification in crates/heki_rules/src/precision.rs": (
            uncertified_exact_rules(rules)
        ),
        "Rare-failure rules lack their real bugs in crates/heki_rules/src/precision.rs": (
            rare_failures_without_real_bugs(rules)
        ),
        "Rules do not say what a report states": rules_without_claims(rules),
        "Rule pages and the premise table list different premises": premises_disagreeing(rules),
        "Pages pin another release than the workspace version": stale_release_pins(),
        "Pages are missing from the zensical.toml navigation": pages_outside_the_nav(),
        "Text outside docs/ is not in English": text_not_in_english(),
        "Comments hold development history (say why, or delete them)": history_in_comments(),
    }
    if any(disagreements.values()):
        for heading, entries in disagreements.items():
            if entries:
                print(f"{heading} (edit them by hand):")
                for entry in entries:
                    print(f"  {entry}")
        return 1
    files = outputs(args.heki, rules, registry, precision)
    generated_files.require_listed(ROOT, files)
    stale = sorted(
        shown(p)
        for p, text in files.items()
        if not p.exists() or p.read_text(encoding="utf-8") != text
    )
    expected = {p.name for p in files if p.parent == RULES_DIR}
    extra = sorted(
        shown(p)
        for p in RULES_DIR.glob("*.md")
        if p.name not in expected
    ) if RULES_DIR.exists() else []
    if args.check:
        if stale or extra:
            print("Generated docs are out of date; run `python scripts/build_docs.py`:")
            for p in stale + extra:
                print(f"  {p}")
            return 1
        print(f"Generated docs are up to date ({len(files)} files).")
        return 0
    for p in extra:
        (ROOT / p).unlink()
    for p, text in files.items():
        p.parent.mkdir(parents=True, exist_ok=True)
        # LF on every platform, as the checkout keeps them (`.gitattributes`): Python would
        # write CRLF on Windows.
        p.write_text(text, encoding="utf-8", newline="\n")
    print(f"Wrote {len(files)} files ({len(stale)} changed, {len(extra)} removed).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
