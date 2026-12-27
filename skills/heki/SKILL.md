---
name: heki
description: >
  Use in a project that uses heki (a `[tool.heki]` table in pyproject.toml, a heki.toml, or heki
  among its development dependencies or pre-commit hooks) before you finish a change to Python
  code or when a heki report is to be fixed, or when the user asks to turn the architecture rules
  of an AGENTS.md or CLAUDE.md into contracts, or to check Python code for side effects, changes
  to shared state, blocking calls in async code, queries in loops, or quadratic patterns. Before
  finishing, run `heki check` once at the project root and fix what makes it exit with 1.
license: MIT
metadata:
  status: experimental
---

# heki

heki is a static checker that follows calls across Python files
([Coding Agents](https://heki.koxudaxi.dev/coding-agents/)). Run `heki`, `uv run heki`, or
`uvx heki`. Adding or upgrading heki is the user's decision.

## Before you finish

Run `heki check` once at the project root and fix what makes it exit with 1. It covers the whole
project because a change can cause a report in a file it did not touch. A Stop hook that runs it
when the turn ends is that run, so no call is needed while you work. Where CI runs
`heki check --since REF`, run that command instead. Exit code 2 means heki could not check, and
its error says why.

- A report can sit in a caller you did not edit. Follow its `related` lines to the root cause and
  fix it there as `help` says. `heki check --fix` applies the rewrites heki proved, and
  `heki rule <CODE>` explains a rule with an example.
- `[error]` and `[warning]` are proved. `[error, heuristic]` and `[warning, heuristic]` on a
  report that names no contract rest on a premise heki could not prove: check it in the code, and
  tell the user when it does not hold.
- The functions a contract report lists are examples, not a replacement to paste. Call one only
  when it means what your change means ([otherwise](references/output.md)).
- An `inline-suppression` report is on a comment that silences heki or another tool and that the
  configuration denies: remove the comment and fix what it silenced.
- The heki configuration (`heki.toml` or `[tool.heki]`, and the files its `include` lists), the
  baseline and the suppression comments are the maintainers' definition of done. Do not loosen
  them. When the task needs a declared contract to change, leave it as it is, tell the user which
  contract stops the change and why, and stop.

## On demand

- [references/output.md](references/output.md): `heki inspect <function>` and the JSON output.
- [references/contracts.md](references/contracts.md), before you draft or change a contract, also
  from a rule in `AGENTS.md`.
- [references/maintain.md](references/maintain.md), only when a person asks for an upkeep pass.
- [references/troubleshooting.md](references/troubleshooting.md), when a command fails or a
  report seems wrong.
- [references/adopt.md](references/adopt.md), to adopt heki in a repository.
