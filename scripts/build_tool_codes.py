"""Write `crates/heki_diagnostics/src/suppression/tool_codes.tsv` from the releases of pylint and bandit.

A suppression comment names a pylint message by its id or its symbol, an old one included, and a
bandit test by its id or its name. heki reads these names as the tools do (an `enable` that ends a
`disable` range, the tests of a `# nosec`, the codes of an allow table), so it needs the tools' own
tables. The script installs the pinned releases with `uvx`, reads the tables from their registries
(pylint with every extension it ships loaded), and writes them sorted, one row per line, tab
separated:

- `pylint <id> <symbol> <checker> <scope>`: a message, the checker it belongs to, and its scope
  (`MessageDefinition.scope`), which decides how far a `disable` on a line of its own reaches:
  `line` for a message about lines, `node` for one about nodes of the syntax tree.
- `pylint-old <id> <symbol> <new id>`: an old name of a message, once for each message it names
  today (`missing-docstring` is three).
- `bandit <id> <name>`: a test.

Usage (needs uv and PyPI):
    python scripts/build_tool_codes.py
    python scripts/build_tool_codes.py --check  # fail when the table differs
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

import generated_files

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / generated_files.TOOL_CODES
PYLINT = "pylint==4.1.5"
BANDIT = "bandit==1.9.4"

# Run in the installed releases: prints their tables as JSON.
DUMP = """
import json, pkgutil
import pylint.extensions
from bandit.core import extension_loader
from pylint import checkers
from pylint.lint import PyLinter

linter = PyLinter()
checkers.initialize(linter)
extensions = sorted(m.name for m in pkgutil.iter_modules(pylint.extensions.__path__))
linter.load_plugin_modules([f"pylint.extensions.{e}" for e in extensions if not e.startswith("_")])
messages = [
    [m.msgid, m.symbol, m.checker_name, [list(old) for old in m.old_names], m.scope]
    for m in linter.msgs_store.messages
]
manager = extension_loader.MANAGER
tests = [[p.plugin._test_id, name] for name, p in manager.plugins_by_name.items()]
tests += [[b["id"], name] for name, b in manager.blacklist_by_name.items()]
print(json.dumps({"messages": messages, "tests": tests}))
"""


def tables() -> dict:
    """The tables of the pinned releases."""
    command = ["uvx", "--python", "3.12", "--from", PYLINT, "--with", BANDIT, "python", "-I", "-c", DUMP]
    done = subprocess.run(command, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        raise SystemExit(f"reading the tables failed:\n{done.stderr}")
    return json.loads(done.stdout)


# pylint's `WarningScope` values, as the table spells them.
SCOPES = {"line-based-msg": "line", "node-based-msg": "node"}


def render(data: dict) -> str:
    """The rows of the table, sorted."""
    rows = sorted(
        ("pylint", msgid, symbol, checker, SCOPES[scope])
        for msgid, symbol, checker, _, scope in data["messages"]
    )
    rows += sorted(
        ("pylint-old", old_id, old_symbol, msgid)
        for msgid, _, _, old_names, _ in data["messages"]
        for old_id, old_symbol in old_names
    )
    rows += sorted(("bandit", test_id, name) for test_id, name in data["tests"])
    return "".join("\t".join(row) + "\n" for row in rows)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if the table differs")
    args = parser.parse_args()
    generated_files.require_listed(ROOT, [OUTPUT])
    text = render(tables())
    if args.check:
        if OUTPUT.read_text(encoding="utf-8") != text:
            print(f"{generated_files.TOOL_CODES} is out of date: run scripts/build_tool_codes.py", file=sys.stderr)
            return 1
        return 0
    OUTPUT.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
