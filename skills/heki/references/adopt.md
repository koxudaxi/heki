# Adopting heki in a repository

Read this when the user asks you to adopt heki. Do the steps in order, tell the user what each one
found, and stop where a step says to ask. Do not add heki as a dependency without the user's
approval.

## 1. Look before changing anything

Read `pyproject.toml` for an existing `[tool.heki]` table or `heki.toml`, then run `heki check`
from the project root and read the reports.

## 2. Ask which way to start

- Only new problems, with no file but a workflow: a job that runs
  `heki check --since origin/main` on pull requests
  ([Continuous integration](https://heki.koxudaxi.dev/adoption/#continuous-integration)). Stop
  here when the user wants no more.
- The whole repository: step 3.

## 3. Set heki up with `heki init`

Show the user what it would write:

```console
$ heki init --yes --contracts high --agents-md --skill claude-code --dry-run
```

It writes `heki.toml`, which denies every suppression comment and enables at most three contracts
the code keeps today (import walls, then one on who writes a shared attribute), a baseline of today's reports and comments so that only new ones
fail, the heki section of `AGENTS.md`, and this skill (`--skill codex` for Codex). Say that each
contract is a decision once it is kept. `--contracts commented` keeps them commented out. Wait for
the user's answer, then run the approved command without `--dry-run`.

When the repository has contracts of import-linter, `heki init` converts them: the summary says how
many hold, which imports cross the others, and which contracts it could not convert. Report these
three to the user, and leave `lint-imports` in CI.

When the repository configures heki already, `heki init` stops, and `--force` would replace the
whole configuration: leave it, and go on with step 4.

## 4. Add the walls the team wants

When `AGENTS.md` or `CLAUDE.md` says which code may import, reach, change, read or call what, the
team has agreed on those walls already: turn them into contracts as section 3 of
[contracts.md](contracts.md) says.

Then run `heki recommend` (experimental). It writes no file. Propose the read-only types first
(`heki recommend --focus types --diff` prints them as a patch), then one or two more walls the
user wants. Do not propose the whole list of `heki recommend --all`: a contract the team has not
agreed on becomes a report nobody reads. Wait for the user's answer before writing either, and
read [contracts.md](contracts.md) first.

## 5. Write the rest

1. Give `heki.toml`, the baseline and the workflow an owner in `CODEOWNERS`.
2. Add the [pre-commit hook](https://heki.koxudaxi.dev/adoption/#pre-commit) and the CI job, which
   `heki init --ci github` writes.
3. For Claude Code, offer the
   [Stop hook](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code), and add it
   with `heki init --hook claude-code` when the user agrees.

Last, run `heki check` at the project root and the project's own tests and linters, and report
what fails.
