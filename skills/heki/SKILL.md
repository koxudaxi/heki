---
name: heki
description: >
  Use in a project that uses heki (a `[tool.heki]` table in pyproject.toml, a heki.toml, or heki
  among its development dependencies or pre-commit hooks) before you finish a change to Python
  code or when a heki report is to be fixed, or when the user asks to check Python code for side
  effects, changes to shared state, blocking calls in async code, queries in loops, or quadratic
  patterns. Before finishing, run `heki check` once at the project root and fix what makes it
  exit with 1.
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
when the turn ends is that run, so no call is needed while you work. Exit code 2 means heki could
not check (its error says why). Where CI runs `heki check --since REF`, run that instead.

- A report can sit in a caller you did not edit. Follow its `related` lines to the root cause and
  fix it there as `help` says. Apply rewrites only with `heki check --fix`: they are proved.
- `[error]` and `[warning]` are proved. `[error, heuristic]` and `[warning, heuristic]` on a
  report that names no contract rest on a premise heki could not prove: check it in the code, and
  tell the user when it does not hold. Run `--heuristic` only when a person asks: it adds reports
  the maintainers did not turn on.
- The heki configuration (`heki.toml` or `[tool.heki]`, and the files its `include` lists) and the
  baseline are the maintainers' definition of done. Do not loosen them or add `# heki: ignore` or
  `# noqa`. When the task needs a declared contract to change (a design change, or a wall too
  narrow), do not work around it with unnatural code or a suppression: leave the configuration as
  it is, tell the user which contract stops the change and why, and stop.

## On demand

- `heki check --touched <files>`: only the reports a change reaches, when many findings have no
  baseline entry, or to check part of a change.
- `heki inspect <function>` (experimental), `heki rule <CODE>`, and `--output-format json`:
  [references/output.md](references/output.md).
- [references/contracts.md](references/contracts.md), before you draft or change a contract.
- [references/maintain.md](references/maintain.md), only when a person asks for an upkeep pass.
- [references/troubleshooting.md](references/troubleshooting.md), when a command fails or a
  report seems wrong, and [references/adopt.md](references/adopt.md), to adopt heki.
