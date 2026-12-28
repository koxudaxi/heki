"""The files that make the two conditions: the rules as prose for both, and as contracts for one.

Condition A has the linter, the type checker, the tests and the rules in `AGENTS.md`. Condition B
has all of that and heki as a project gets it: everything `heki init --agent claude-code` writes,
and a contract for each rule that can be one. Each rule is written once, in `conditions/rules.toml`.
Without hints both conditions lack the rules that hold in any code, so that an agent has to think
of them itself.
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


def rules(*, hints: bool = True) -> list[dict[str, Any]]:
    found: list[dict[str, Any]] = tomllib.loads((DATA / "rules.toml").read_text("utf-8"))["rule"]
    return [rule for rule in found if hints or "hint" not in rule]


def silent_without_hints() -> set[str]:
    """The rules of heki whose contract goes with the hints."""
    return {code for rule in rules() for code in rule.get("hint", ())}


def guide(*, hints: bool = True) -> dict[str, str]:
    """The files both conditions have, by their path: the rules as prose."""
    prose = "\n".join(f"- {rule['text']}" for rule in rules(hints=hints))
    template = Template((DATA / "AGENTS.md").read_text(encoding="utf-8"))
    return {"AGENTS.md": template.substitute(rules=_wrapped(prose)), "CLAUDE.md": "@AGENTS.md\n"}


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


def _wrapped(prose: str, width: int = 110) -> str:
    """The list with its lines broken between words."""
    lines = []
    for item in prose.splitlines():
        line = ""
        for word in item.split(" "):
            if line and len(line) + 1 + len(word) > width:
                lines.append(line)
                line = f"  {word}"
            else:
                line = f"{line} {word}" if line else word
        lines.append(line)
    return "\n".join(lines)
