# Adopting heki in a repository

Read this when the user asks you to adopt heki in a repository. Do the steps in order, tell the
user what each one found, and stop where a step says to ask.

## 1. Look before changing anything

1. Read `pyproject.toml`: the Python version, the development dependencies, and an existing
   `[tool.heki]` table or `heki.toml`.
2. Run `heki check` from the project root and read the reports and the closing note. An error
   fails the run, and warnings do not. Heuristic reports, and in test code the reports of the
   default rules and of files that do not parse, are warnings by default, unless the configuration
   sets their severity or makes them fail.

## 2. Set heki up with `heki init`

When the repository has no heki configuration yet, `heki init --contracts high` writes `heki.toml`
with `[lint]` setting `inline-suppressions = "report"` and at most three import walls the package
structure already keeps, plus a Ratchet baseline of today's findings, so that only new ones fail.
Fine-grained ownership candidates (`write-owners`, `read-owners`, `call-owners`) stay in
`heki recommend` (or `--contracts all`). It asks its questions on a terminal. In a shell
without one, pass `--yes`, which takes the default answers, with the options that change them.
The default answers set up no coding agent: `--agents-md` writes the heki section of `AGENTS.md`,
and `--skill claude-code` (`--skill codex` for Codex) installs this skill in the project. First
show the user what it would write, without writing anything:

```console
$ heki init --yes --contracts high --agents-md --skill claude-code --dry-run
```

`--contracts high` enables at most three import walls that no import crosses today, each with a
`message`, and enables `src` with them when one needs the source roots `heki recommend` proposes.
The other keys stay commented out, among them a wall a few imports cross, with those imports above
it. Show the user the enabled tables and say that each is a decision once it is kept: a change that breaks
one fails `heki check`, and moving it is a reviewed change. Wait for the user's answer. When the
user wants no wall enabled, show the preview of the command that keeps the walls
commented out, and `src` with them, and wait for the user's answer again:

```console
$ heki init --yes --contracts commented --agents-md --skill claude-code --dry-run
```

Leave out `--skill` when the project has the skill of the agent it names already
(`.claude/skills/heki/` for Claude Code, `.agents/skills/heki/` for Codex), and `--agents-md` when
the user wants no heki section, in the preview as well. Then run the command the user approved,
without `--dry-run`.

A test that needs the state a contract keeps reads it through the functions the contract allows.
Adding a test module to a contract's allowed list is the user's decision, not yours.

When the repository configures heki already, `heki init` stops, and `--force` would replace the
whole configuration. Leave it, and take the contracts from `heki recommend` in step 3.

## 3. Propose the types, then one or two more contracts

Run `heki recommend` (experimental). It writes no file. It says which parameter types and
contracts the code already keeps, which rules would report on the project, and what heki could
not see, with the evidence of each and the keys to add. When it lists no contract candidates (for
example because the `[tool.heki]` block sets `src` and heki sees nothing under it), write that
block first, then run `heki recommend` again.

First propose the exact types under "Types the code already keeps": each is an annotation edit
(`Sequence`, `Mapping`, `AbstractSet`) for a parameter the code never changes, which the type
checker and `MUT110` then guard. The edits of a group go together (`--output-format json` has
them, and `heki recommend --focus types --diff` prints every exact group as a patch for
`git apply`). Leave the heuristic groups unless the user asks for them. Then pick the first one or
two contracts that `heki recommend` lists as kept by the code today and `heki.toml` does not
enable, for what no annotation can say, and show the user the lines you would add, with the
reason. Do not propose the whole list: a contract the team has not agreed on becomes a report
nobody reads. Wait for the user's answer before writing either.

## 4. Write the rest

1. Put each contract you add in `heki.toml`, not in code the agent edits as part of its task. A
   crossed wall fails the run. heki reads only the first of `heki.toml`, `.heki.toml` and `[tool.heki]` in
   `pyproject.toml` that exists, without merging them. If the repository already configures heki in
   `.heki.toml` or `pyproject.toml`, add to that file, or move all of its settings into the new
   `heki.toml` in the same change.
2. Add a `CODEOWNERS` line for `heki.toml` and for the baseline file (a hand edit to a count hides a
   new finding), or the host's rule for protected files, so that a
   change to a contract is a reviewed change and a report cannot be removed by moving the wall.
3. When `heki check` reports old findings that no baseline records, record them once:
   `heki check --baseline heki-baseline.toml --update-baseline`. Commit the file and set
   `baseline = "heki-baseline.toml"` in `heki.toml`. The job then fails only on new findings. When `heki-baseline.toml`
   already exists and a finding has no entry, `--update-baseline` refuses: fix the finding, or
   decide with the user before recording it.
4. Add the pre-commit hook and the CI job from
   [Adopting heki](https://heki.koxudaxi.dev/adoption/#pre-commit). The hook passes the staged
   files to `--touched`; the job compares a pull request with its base.
5. For Claude Code, offer the
   [Stop hook](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code): it runs
   `heki check` once when the agent ends its turn and hands a failing run back to it. Add it when
   the user agrees.

Do not add or upgrade heki as a dependency without the user's approval.

## 5. Before you finish

Before you say the work is done, run `heki check` at the project root, which reads the baseline
the configuration names, and report its exit code. Then run the project's own tests and linters,
and say if any of them fails.
