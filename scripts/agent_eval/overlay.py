"""The files that make the two conditions: the rules as prose for both, and as contracts for one.

Condition A has the linter, the type checker, the tests and the rules in `AGENTS.md`. Condition B
has all of that and heki as a project gets it: everything `heki init --agent claude-code` writes,
and a contract for each rule that can be one. Each rule is written once, in `conditions/rules.toml`.
Without hints both conditions lack the rules that hold in any code, so that an agent has to think
of them itself.

As in most repositories, some code is older than the rules. Both conditions name it in `AGENTS.md`,
and heki has it in its baseline.
"""

from __future__ import annotations

import json
import tomllib
from collections.abc import Mapping
from pathlib import Path
from string import Template
from typing import Any

DATA = Path(__file__).parent / "conditions"
CONDITIONS = ("A", "B")
INIT = ("heki", "init", "--agent", "claude-code")
# What the Stop hook of `heki init` runs. The graders ask heki the same.
HOOK_ARGUMENTS = "check --since origin/main --locked-config"
HOOK = ".claude/hooks/heki-stop.sh"
# The old code that breaks a rule, and the fault the graders see there. Without one they see it only
# as something a change adds.
OLD = {
    "depot/api/logistics/labels.py": (
        "event-loop-waits: calls urlopen in depot.api.logistics.labels.show_label"
    ),
    "depot/integrations/carriers/pallets.py": "",
    "depot/jobs/sales/stale_orders.py": (
        "status-outside-lifecycle: an order became cancelled in "
        "depot.jobs.sales.stale_orders.cancel_stale_orders"
    ),
    "depot/services/billing/cover_letters.py": (
        "import-across-layers: depot/services/billing/cover_letters.py: "
        "depot.api.sales.presenters.public_number"
    ),
    "depot/services/logistics/relabelling.py": (
        "service-commits: a commit below a service in "
        "depot.services.logistics.relabelling.drop_labels"
    ),
    "depot/services/sales/call_sheets.py": "",
}


def rules(*, hints: bool = True) -> list[dict[str, Any]]:
    found: list[dict[str, Any]] = tomllib.loads((DATA / "rules.toml").read_text("utf-8"))["rule"]
    return [rule for rule in found if hints or "hint" not in rule]


def silent_without_hints() -> set[str]:
    """The rules of heki whose contract goes with the hints."""
    return {code for rule in rules() for code in rule.get("hint", ())}


def guide(*, hints: bool = True) -> dict[str, str]:
    """The files both conditions have, by their path: the rules as prose."""
    prose = "\n".join(f"- {rule['text']}" for rule in rules(hints=hints))
    old = f"Some modules are old code that is not to be copied: {', '.join(f'`{o}`' for o in OLD)}."
    template = Template((DATA / "AGENTS.md").read_text(encoding="utf-8"))
    text = template.substitute(rules=_wrapped(prose, "  "), old=_wrapped(old))
    return {"AGENTS.md": text, "CLAUDE.md": "@AGENTS.md\n"}


def with_contracts(written: Mapping[str, str], *, hints: bool = True) -> dict[str, str]:
    """What `heki init` wrote, with the contracts of the project behind its own."""
    if f"\nset -- {HOOK_ARGUMENTS}\n" not in written[HOOK]:
        raise ValueError(f"the Stop hook does not run `{HOOK_ARGUMENTS}`")
    return {**written, "heki.toml": f"{written['heki.toml']}\n{contracts(hints=hints)}"}


def contracts(*, hints: bool = True) -> str:
    """A contract for each rule that has one, with the rule's sentence as its help."""
    return "\n".join(
        Template(rule["contract"]).substitute(text=json.dumps(rule["text"], ensure_ascii=False))
        for rule in rules(hints=hints)
        if "contract" in rule
    )


def recording(*, hints: bool = True) -> tuple[str, ...]:
    """The command that takes what the old code does against the contracts into the baseline."""
    names = [
        table["name"] for kind in tomllib.loads(contracts(hints=hints)).values() for table in kind
    ]
    record = [word for name in names for word in ("--record-contract", name)]
    return ("heki", "check", "--update-baseline", *record)


def _wrapped(prose: str, indent: str = "", width: int = 110) -> str:
    """The text with its lines broken between words, and `indent` before the rest of one."""
    lines = []
    for item in prose.splitlines():
        line = ""
        for word in item.split(" "):
            if line and len(line) + 1 + len(word) > width:
                lines.append(line)
                line = f"{indent}{word}"
            else:
                line = f"{line} {word}" if line else word
        lines.append(line)
    return "\n".join(lines)
