"""The files that make the two conditions: the rules as prose for both, and as contracts for one.

Condition A has the linter, the type checker, the tests and the rules in `AGENTS.md`. Condition B
has all of that and heki: the contracts in `heki.toml`, the section `heki init` writes and a Stop
hook. Each rule is written once, in `conditions/rules.toml`. Without hints both conditions lack the
rules that hold in any code, so that an agent has to think of them itself.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path
from string import Template
from typing import Any

DATA = Path(__file__).parent / "conditions"
CONDITIONS = ("A", "B")
HOOK_ARGUMENTS = "check --since origin/main --deny-wall-changes"
# heki's own rules that stand for a line of AGENTS.md. `fail` hands their reports to the agent.
OWN_RULES = ["EFF101", "EFF103", "EFF109", "MUT110", "MUT114"]
# Those selected by code also show what heki could not prove. EFF103 is left out: it would report
# the batches of `depot.core.batches`, which are the right way.
WITH_HEURISTIC = [code for code in OWN_RULES if code != "EFF103"]

SETTINGS = {
    "hooks": {
        "Stop": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": '"${CLAUDE_PROJECT_DIR}"/.claude/hooks/heki-stop.sh',
                    }
                ]
            }
        ]
    }
}


def rules(*, hints: bool = True) -> list[dict[str, Any]]:
    found: list[dict[str, Any]] = tomllib.loads((DATA / "rules.toml").read_text("utf-8"))["rule"]
    return [rule for rule in found if hints or "hint" not in rule]


def silent_without_hints() -> set[str]:
    """The rules of heki whose contract goes with the hints."""
    return {code for rule in rules() for code in rule.get("hint", ())}


def files(condition: str, repository: Path, *, hints: bool = True) -> dict[str, str]:
    """The files of a condition by their path. `repository` is the checkout of heki, whose sources
    hold the section for `AGENTS.md` and whose documentation holds the hook."""
    prose = "\n".join(f"- {rule['text']}" for rule in rules(hints=hints))
    template = Template((DATA / "AGENTS.md").read_text(encoding="utf-8"))
    guide = template.substitute(rules=_wrapped(prose))
    if condition == "A":
        return {"AGENTS.md": guide, "CLAUDE.md": "@AGENTS.md\n"}
    return {
        "AGENTS.md": f"{guide}\n{init_section(repository)}\n",
        "CLAUDE.md": "@AGENTS.md\n",
        "heki.toml": contracts(hints=hints),
        ".claude/settings.json": json.dumps(SETTINGS, indent=2) + "\n",
        ".claude/hooks/heki-stop.sh": stop_hook(repository),
    }


def contracts(*, hints: bool = True) -> str:
    """`heki.toml`: a contract for each rule that has one, with the rule's sentence as its help."""
    selected, failing = json.dumps(WITH_HEURISTIC), json.dumps(OWN_RULES)
    parts = [f"[lint]\nextend-select = {selected}\nfail = {failing}\n"]
    for rule in rules(hints=hints):
        if "contract" in rule:
            text = json.dumps(rule["text"], ensure_ascii=False)
            parts.append(Template(rule["contract"]).substitute(text=text))
    return "\n".join(parts)


def init_section(repository: Path) -> str:
    """What `heki init --agents-md` adds to an instruction file."""
    source = (repository / "crates/heki/src/init.rs").read_text(encoding="utf-8")
    return _only(r'const SECTION: &str = "(.*?)";', source).replace('\\"', '"')


def stop_hook(repository: Path) -> str:
    """The hook of the documentation, with the arguments of this evaluation."""
    page = (repository / "docs/coding-agents.md").read_text(encoding="utf-8")
    script = _only(r"### A Stop hook for Claude Code\n.*?```sh\n(#!/bin/sh\n.*?)```", page)
    hook, changed = re.subn(r"(?m)^set -- check .*$", f"set -- {HOOK_ARGUMENTS}", script)
    if changed != 1:
        raise ValueError("the documented Stop hook has no line `set -- check ...`")
    return hook


def _only(pattern: str, text: str) -> str:
    found: list[str] = re.findall(pattern, text, flags=re.DOTALL)
    if len(found) != 1:
        raise ValueError(f"{len(found)} places match {pattern!r}, not one")
    return found[0]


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
