# Drafting and changing contracts

Read this before you add or change a
[contract](https://heki.koxudaxi.dev/configuration/#contracts). A contract is a wall the maintainers
want kept. It is not a list of what the code does today.

## 1. Keep contracts thin

Use the lower layers first: the default rules report bugs with no configuration, `MUT103` snapshots
report a change of a public function's effects, and `heki.toml` holds the few core boundaries a team
wants enforced. A list nobody can review protects nothing.

## 2. Start from evidence

Run `heki recommend --all`, `heki inspect <function>`, and `heki inspect --imports <module>`. Their
candidates are what the code keeps today, not architectural intent. Read the architecture rules the
project's `AGENTS.md` or `CLAUDE.md` states: once `heki.toml` enforces one, propose deleting its
sentence there.

## 3. Declare the ideal wall, and put the old violations in a baseline

Write the wall as the team wants it to hold. Its `message` is the help of every report: say why the
wall exists and where the code goes instead. Put advice on tests in `test-message`, the help of the
reports in test code. `rationale` says why the wall exists and when a new function of the owner or a
change of the wall is right, and `owner` whom to ask. Write them only from what the maintainers
said. A contract's reports fail `heki check` unless the table sets `fail = false`.
`fail-on = "warning"` would make every other warning fail too.

```toml
# heki.toml
[[write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields"]
allowed-writers = ["Store.*"]
message = "fields change only through GenerationStore, which keeps the index in step: use GenerationStore.set_fields()"
```

When code crosses the wall already, tell the maintainer how many old violations there are.
Recording them is their decision: `heki check --update-baseline --record-contract <name>`, or
`heki check --baseline heki-baseline.toml --update-baseline` for a first baseline. The option is for
a new contract: one the baseline has entries of takes no more, and after an edit of it
`--since origin/main` beside the option records what `origin/main` has. Then set
`baseline = "heki-baseline.toml"` in `heki.toml`: `heki check` reads the file only when the
configuration names it. Never delete a baseline to record it again.

Never add an old or undesired writer, reader, caller, or import to `allowed-writers`,
`allowed-readers`, `allowed-callers`, `allow-imports`, or another allowed list to turn
`heki check` green: that writes today's debt into the architecture, and nothing reports it again.

## 4. Never weaken a wall silently

Do not widen an allowed list (`allowed-*`, `allow-*`), loosen `forbid`, grow a baseline, or add a
suppression comment to make a check pass, unless the maintainer has approved that exact change.
Present a change to `heki.toml` as a small diff: what each wall protects, why, and how many old
violations go into the baseline.
