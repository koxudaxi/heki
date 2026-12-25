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
candidates are what the code keeps today, not architectural intent. The intent is in the rules
the project wrote down.

## 3. Turn the rules of `AGENTS.md` into contracts

1. Take each sentence of `AGENTS.md` and `CLAUDE.md` that demands or forbids something, and sort it:
   - Contract: it says which code may import, reach, change, read or call something (the table
     below).
   - Ruff or the type checker: one file or one type shows it, such as names, annotations,
     docstrings, `print` (`T201`) or a library function nobody may call (`TID251`).
   - Prose: a preference, a limit on values, how to work. It stays where it is.
2. Write one table for each contract sentence in `heki.toml`, as section 4 says. `rationale` is the
   reason the sentence gives, left out where it gives none. Where the code has a case the sentence
   does not mention, ask.
3. Run `heki check`. Where it says that an entry names nothing, correct the name. The reports of
   the new contracts are old violations (section 4).
4. Run `heki inspect --contracts`: a contract with 0 under Checked guards nothing. If Unresolved is
   above 0, annotate the objects. If the functions that write the field load or make the object
   themselves, set `fresh-objects = "report"`.
5. Break each rule once, as a hurried change would: on an object loaded from the store, through a
   helper, with the library the project uses. `heki check` must report each break. Take the
   change back. If a break passes and no key helps, keep the sentence too, and tell the user what
   the contract does not see. Delete a table that reports no break.
6. In `AGENTS.md`, replace the sentences that are contracts now with one: "The architecture rules
   are the contracts in `heki.toml`, and `heki check` reports a break." Show the user the sorted
   list and both diffs.

| The sentence | Kind | Keys |
| --- | --- | --- |
| The layers are api, services and domain, each imports only from those below | `import-boundaries` | `layers = ["app.api.*", "app.services.*", "app.domain.*"]` |
| The stages know nothing of each other | `import-boundaries` | `independent = ["app.extract.*", "app.load.*"]` |
| The domain imports only the standard library | `import-boundaries` | `importers = ["app.domain.*"]`, `allow-imports = ["<stdlib>", "app.domain.*"]` |
| `import app` does not load pandas | `import-boundaries` | `importers = ["app.__init__"]`, `forbid-imports = ["pandas"]`, `reach = "import-time"` |
| Modules with an underscore are private to their package | `import-boundaries` | `forbid-imports = ["<private>"]` |
| The domain is pure (`"io"`: does no I/O, `"nondeterminism"`: no clock, no random values) | `effect-boundaries` | `scopes = ["app.domain.*"]`, `forbid = ["pure"]` |
| A handler never runs a query, it calls a service | `effect-boundaries` | `scopes = ["app.api.*"]`, `forbid = ["db"]`, `allow-calls = ["app.services.*"]` |
| HTTP goes through `app.gateways` (also `"db"`, `"subprocess"`, `"reads-environment-variables"`) | `effect-boundaries` | `scopes = ["app.*"]`, `exclude = ["app.gateways.*"]`, `forbid = ["net"]`, `allow-calls = ["app.gateways.*"]` |
| Only `OrderService` changes the status | `write-owners` | `targets = ["app.domain.orders.Order.status"]`, `allowed-writers = ["app.services.orders.OrderService"]`, `fresh-objects = "report"` |
| Only the payments read the card token | `read-owners` | `targets = ["app.domain.orders.Order.card"]`, `allowed-readers = ["app.services.payments"]` |
| Only `UnitOfWork` commits | `call-owners` | `targets = ["sqlite3.Connection.commit"]`, `allowed-callers = ["app.db.UnitOfWork"]` |
| Nobody changes what `load_settings()` returns | `readonly-returns` | `producers = ["app.settings.load_settings"]`, `deep = true` |
| After a price changes, clear the cache | `invalidation` | `targets = ["app.domain.products.Product.price"]`, `invalidators = ["app.cache.clear"]` |

`app.x` names one module, `app.x.*` the package with every module below it. The effects heki sees
are those of the libraries it knows: for another one, forbid its import.

## 4. Declare the ideal wall, and put the old violations in a baseline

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

## 5. Never weaken a wall silently

Do not widen an allowed list (`allowed-*`, `allow-*`), loosen `forbid`, grow a baseline, or add a
suppression comment to make a check pass, unless the maintainer has approved that exact change.
Present a change to `heki.toml` as a small diff: what each wall protects, why, and how many old
violations go into the baseline.
