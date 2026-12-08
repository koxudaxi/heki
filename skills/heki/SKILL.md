---
name: heki
description: >
  Use after editing Python code in a project that uses heki (a `[tool.heki]` table in
  pyproject.toml, a heki.toml, or heki among its development dependencies or pre-commit hooks),
  or when the user asks to check Python code for side effects, changes to shared state, blocking
  calls in async code, queries in loops, or quadratic patterns. After the edit, run
  `heki check --touched <edited files>` and act on the reports the edit caused. Before
  finishing, run `heki check` on the whole project.
license: MIT
metadata:
  status: experimental
---

# heki

heki is a static checker for Python that follows calls across files. This is the routine of
[Coding Agents](https://heki.koxudaxi.dev/coding-agents/).

Run `heki`, `uv run heki` (a development dependency), or `uvx heki`, and in GitHub Actions add
`--output-format full` to `heki check`. Do not add or upgrade heki without the user's approval.

## After an edit

1. Run `heki check --touched <edited files>` in the project, and act on the reports in an
   edited file or with a `related` line in one (often a caller).
2. With old findings, first record them with
   `heki check --baseline <file outside the project> --update-baseline`, and add
   `--baseline <file>` to each check.
3. Follow the `related` lines to the root cause, and fix it there as `help` says.
4. A `heuristic` report (`[warning, heuristic]`, `[error, heuristic]`) can be wrong: confirm its
   message from the code before changing anything, and tell the user when it does not hold. A
   wrong exact one (`[error]`, `[warning]`) is a bug in heki.
5. Never suppress a report (`# heki: ignore[...]`, `# noqa`, `ignore`, a baseline) or weaken a
   contract unless the rule's documentation describes the case as intended or the user asks.
6. Apply rewrites only with `heki check --fix` (`--diff` previews them).
7. Before you finish, run `heki check` without `--touched` (with step 2's `--baseline`), act on
   it, and tell the user its exit code: an edit can add a report that touches no edited file.

## On demand

- `--output-format json`, `heki rule <CODE>`, and `heki inspect <function>` (experimental), for
  structured fields (`sites`, `unresolved_sites`, `evidence`, `blocker`, a `fix`'s byte spans)
  or a program: [references/output.md](references/output.md).
- `heki check --generate-prompt "<question>"` (experimental), when a report or its fix is
  unclear.
- [references/contracts.md](references/contracts.md), before you draft or change a contract: thin
  walls, old violations in a baseline, never in `allowed-*`.
- [references/maintain.md](references/maintain.md), only when a person asks for an upkeep pass
  of the walls.
- [references/troubleshooting.md](references/troubleshooting.md), when a command fails or a
  report seems wrong, and [references/adopt.md](references/adopt.md), to adopt heki.
