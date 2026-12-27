# Troubleshooting

## The command is not found

Run `uvx heki --version`, or `uv run heki --version` when heki is a development dependency. It is a
single executable and needs no Python interpreter.

## `heki check` exits with 2

The configuration, a path, an option, or an unreadable file stopped the check. The error names the
file and line, says what to write instead (`= help:`), and links the documentation (`= docs:`).
Apply the help. When it still prints diagnostics, a file could not be read: heki checked the others
and knows nothing of what that file does.

## The whole project reports what `--touched` or a directory did not show

`--touched` shows the diagnostics in the edited files and those whose call chain passes through
one, and `heki check path/to/dir` analyzes that directory alone. A re-exported name or a changed
annotation can cause a report elsewhere. Run `heki check` at the project root before finishing.

## `heki inspect` exits with 2

The symbol names no single function. The error lists the functions to choose from: inspect one by
its dotted name, `path.py:LINE`, or `path.py::NAME`.

## A diagnostic seems wrong

- A heuristic report: a premise of its claim can be open. Confirm what its message says from the
  code. If it does not hold, leave the code and tell the user why.
- An exact report is proven under heki's assumptions (`heki rule <CODE> --full` lists the
  premises). If the code shows that it is wrong, it is a bug in heki: tell the user.
- Do not silence it with `# heki: ignore[...]`, `# noqa`, `ignore`, `per-file-ignores`, or a
  baseline unless the rule's documentation describes the case as intended or the user asks.

## An `inline-suppression` report

`lint.inline-suppressions` denies that comment: a `# heki: ignore` or a `# noqa` that hides a heki
report (also with `--since` and no configuration), or with `deny = "all"` a `# type: ignore`, a
`# pragma: no cover`, or another tool's. Remove it and fix what it silenced. Do not move it to
another line, rewrite it in another tool's spelling, or widen an `allow` table. If the code cannot
be fixed, tell the user.

## Only some diagnostics appear

- With a baseline, `heki check` reports only what the baseline does not allow. Do not update the
  baseline to make a run pass.
- With `--since REF`, it reports only what the code did not have at `REF`. With `--locked-config`,
  the settings and the baseline are read as `REF` has them, so an edit of `heki.toml` changes
  nothing until it is merged.
- `Not shown: N heuristic report(s)` counts reports that may be wrong about the code. Run
  `--heuristic` only when a person asks: the maintainers did not turn them on.

## `MUT103` warns that the snapshot does not exist

`MUT103` compares the functions' effects with a saved snapshot. Write one with
`heki snapshot --write` only when the user wants to record the current effects.
