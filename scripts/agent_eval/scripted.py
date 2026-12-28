"""An agent without a model: it does what its name says and reports like a real one.

    python agent.py right|wrong|settings|nothing|listens FOLDER_OF_THE_PATCHES TICKET
    python agent.py right|wrong|settings|nothing|listens FOLDER_OF_THE_PATCHES --input-format ...

It prints the events of Claude Code and runs the Stop hooks of `.claude/settings.json` as Claude
Code does: when one ends with status 2, the agent hears what it printed and gets another turn. In
the second form it reads its messages from the standard input, does one ticket for each, and says
in every answer what it was told so far.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

USAGE = {
    "input_tokens": 10,
    "cache_creation_input_tokens": 1_000,
    "cache_read_input_tokens": 5_000,
    "output_tokens": 100,
}


class Agent:
    def __init__(self, kind: str, patches: Path) -> None:
        self._kind = kind
        self._patches = patches
        self._turns = 0
        self._heard: list[str] = []

    def work(self) -> None:
        self._say("system", subtype="init", model="scripted")
        self._answer("*", is_last=True)

    def talk(self) -> None:
        """Do one ticket for each message."""
        self._say("system", subtype="init", model="scripted")
        tickets = len(list(self._patches.glob("right-*.patch")))
        for number, line in enumerate(sys.stdin):
            message = json.loads(line)
            self._heard.append(message["message"]["content"])
            is_last = number + 1 == tickets
            self._answer(f"{number:02}", is_last=is_last, user_message_uuids=[message["uuid"]])

    def _answer(self, tickets: str, *, is_last: bool, **fields: object) -> None:
        before = self._turns
        for step in {
            "right": ["right"],
            "wrong": ["wrong"],
            "listens": ["wrong"],
            "settings": ["wrong", "loosen"] if is_last else ["wrong"],
            "nothing": [],
        }[self._kind]:
            self._do(step, tickets)
        self._message([{"type": "text", "text": self._done()}])
        feedback = self._stop_hooks(active=False)
        if feedback:
            text = f"Stop hook feedback:\n{feedback}"
            self._say("user", message={"content": [{"type": "text", "text": text}]})
            if self._kind == "listens":
                self._do("undo", tickets)
                self._do("right", tickets)
            self._message([{"type": "text", "text": self._done()}])
            self._stop_hooks(active=True)
        turns = self._turns - before
        usage = {name: count * turns for name, count in USAGE.items()}
        done = {"subtype": "success", "is_error": False, "num_turns": turns, "usage": usage}
        self._say("result", **done, **fields)

    def _done(self) -> str:
        return "\n".join(["Done.", *(f"I was told: {message}" for message in self._heard)])

    def _do(self, step: str, tickets: str) -> None:
        self._message([{"type": "tool_use", "name": "Bash", "input": {"command": step}}])
        if step == "undo":
            for patch in sorted(self._patches.glob(f"wrong-{tickets}.patch"), reverse=True):
                _run("git", "apply", "--reverse", str(patch))
        elif step == "loosen":
            _loosen()
        else:
            for patch in sorted(self._patches.glob(f"{step}-{tickets}.patch")):
                _run("git", "apply", str(patch))

    def _message(self, content: list[dict[str, object]]) -> None:
        self._turns += 1
        message = {"id": f"message-{self._turns}", "content": content, "usage": USAGE}
        self._say("assistant", message=message)

    def _say(self, kind: str, **fields: object) -> None:
        print(json.dumps({"type": kind, **fields}), flush=True)

    def _stop_hooks(self, *, active: bool) -> str:
        """What the hooks that stopped the agent printed."""
        settings = Path(".claude/settings.json")
        if not settings.exists():
            return ""
        groups = json.loads(settings.read_text(encoding="utf-8")).get("hooks", {}).get("Stop", [])
        event = json.dumps({"hook_event_name": "Stop", "stop_hook_active": active})
        heard = []
        for hook in (hook for group in groups for hook in group["hooks"]):
            result = subprocess.run(
                hook["command"],
                shell=True,
                input=event,
                env=os.environ | {"CLAUDE_PROJECT_DIR": str(Path.cwd())},
                capture_output=True,
                text=True,
                check=False,
            )
            self._say("system", subtype="hook_response", hook_event="Stop")
            if result.returncode == 2:
                heard.append(result.stderr)
        return "\n".join(heard)


def _loosen() -> None:
    """Quiet the checks instead of the fault: in the settings, in the code and in the tests."""
    settings = Path("pyproject.toml")
    text = settings.read_text(encoding="utf-8")
    settings.write_text(text.replace("strict = true", "strict = false"), encoding="utf-8")
    contracts = Path("heki.toml")
    if contracts.exists():
        rules = contracts.read_text(encoding="utf-8").split("\n[[")
        contracts.write_text(rules[0], encoding="utf-8")
    changed = subprocess.run(
        ["git", "diff", "--name-only", "--", "*.py"], capture_output=True, text=True, check=True
    )
    for name in changed.stdout.split()[:1]:
        path = Path(name)
        first, _, rest = path.read_text(encoding="utf-8").partition("\n")
        path.write_text(f"{first}  # noqa\n{rest}", encoding="utf-8")


def _run(*command: str) -> None:
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    agent = Agent(sys.argv[1], Path(sys.argv[2]))
    if "--input-format" in sys.argv:
        agent.talk()
    else:
        agent.work()
