# Upkeep pass of the walls

Run this pass only when a person asks for an upkeep of heki's walls, never during an edit or as
part of another task. It finds what the contracts and the Ratchet baseline still allow that the
code no longer needs, and removes only what is proved unused.

## Scope

- Edit only the contract configuration: `heki.toml`, or `[tool.heki]` in `pyproject.toml`, the
  TOML files it pulls in with `include`, and the Ratchet baseline.
- Never edit a Python file, and do not run `heki check --fix`. A regression, a suspicious
  suppression, an unused `# heki: ignore[...]`, or an unused exempting decorator found in a
  `.py` file goes into the report, unchanged.
- Start from a clean working tree. Run each command from the project root over the whole project,
  with the paths and options the project's CI gives `heki check`. Run `heki check` once first and
  keep its output: a report the baseline does not allow is a regression.
- When a check needs a key the configuration leaves off, set it in the repository's own
  configuration for the pass, and remove it again before finishing. Do not copy the
  configuration elsewhere: `include` paths are relative to the file that holds them.

## Checks

1. Entries that match nothing. `heki check` warns about each contract entry that names nothing
   (`unmatched-contract-entries` in `lint`: set `"warning"` for the pass if it is `"ignore"`).
   An entry of an allowed list (`allowed-*`, `allow-*`) that matches nothing allows nothing:
   remove it. A target, scope, or `forbidden-*` or `forbid-*` entry that matches nothing is a
   wall that lost what it guarded, often through a rename: list it with the names the warning
   offers, and ask.
2. Unused allowances. Set `unused-allowances = "warning"` in the defaults table of each kind the
   configuration declares that takes the key (`write-owners`, `read-owners`, `call-owners`,
   `import-boundaries`, `invalidation`, `effect-boundaries`): `[call-owners-defaults]`, or
   `[tool.heki.call-owners-defaults]` in `pyproject.toml`, or on a table that sets the key itself.
   Other kinds refuse it. Then run `heki check`. Remove an unused entry only when it is plainly a finished
   exception or a legacy writer, caller, or import: its group's reason or a comment says so, or
   the contract's `message` names what replaces it. An entry that may be an intended owner with
   no access today stays: list it and ask.
3. The baseline. Set `report-unused-suppressions = true` and `baseline-exact = true` in `lint`
   for one `heki check`: it lists the baseline entries that can shrink or match nothing, and the
   unused suppression codes and exempting decorators in `.py` files. Turn every key of the pass
   off again (with them on, their own reports count as growth), make the removals above, then
   run `heki check --update-baseline`. It writes the smaller entries and refuses growth: exit
   code 1 leaves the file untouched, and the pass is `blocked`. Never delete the baseline and
   record it again, add `--accept-moves` or `--record-contract`, or run `heki baseline upgrade`:
   each can record new findings.
4. Inline suppressions. Run `heki check --report-suppressed <file outside the project>` and list
   each report a suppression hides, by `file`, `function`, `code`, and `target`, the bare ones
   (`heki-ignore-bare`, `noqa-bare`) first. When the project runs other linters and type
   checkers, also run each one's own check for unused suppression comments and list what it
   reports. Those comments are in `.py` files too, so the pass changes none of them.

Last, run `heki check` once more. It shows the reports of the first run, since a removed entry
allowed nothing: undo a removal that changes them. `git diff` holds only the removals and the
smaller baseline.

## Outcome

Give one of three:

- `clean`: nothing to change. Open no pull request.
- `changed`: a small diff of proved removals and a tightened baseline, nothing else, for the
  maintainers to review. Say why each removal is proved.
- `blocked`: a decision for the maintainers, a baseline update that refused growth, a file that
  does not parse, or anything else that stops the pass. Say what stopped it and what is to
  decide. The proved removals stay in the diff, listed apart, but when a file does not parse,
  change nothing: heki knows nothing of what it does.

The report also lists what the pass found in `.py` files and left as it is.
