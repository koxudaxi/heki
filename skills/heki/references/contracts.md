# Drafting and changing contracts

Read this before you add or change a
[contract](https://heki.koxudaxi.dev/configuration/#contracts). A contract is a wall the maintainers
want kept.

## 1. Keep contracts thin

Use the lower layers first: the default rules report bugs with no configuration, `MUT103` snapshots
report a change of a public function's effects, and `heki.toml` holds the few core boundaries a team
wants enforced. A list nobody can review protects nothing.

## 2. Start from evidence

Run `heki recommend --all`, `heki inspect <function>`, and `heki inspect --imports <module>`. Their
candidates are what the code keeps today, not architectural intent. The intent is in the rules
the project wrote down.

## 3. Turn the rules of `AGENTS.md` into contracts

1. Sort each sentence of `AGENTS.md` and `CLAUDE.md` that demands or forbids something:
   - Contract: it says which code may import, reach, change, read or call something (table below).
   - Ruff or the type checker: one file or one type shows it, such as names, annotations,
     docstrings, `print` (`T201`) or a library function nobody may call (`TID251`).
   - Prose: a preference, a limit on values, how to work. It stays.
2. Write one table for each contract sentence (section 4) into the configuration heki reads already:
   `heki.toml`, `.heki.toml`, or `pyproject.toml` with `[[tool.heki.write-owners]]`. A second file
   would switch the first one off. `rationale` is the reason the sentence gives, if any. Where the
   code has a case the sentence does not mention, ask.
3. Run `heki check`. Correct an entry that names nothing. Where heki cannot tell, the reason says
   what to do: annotate an object of unknown class (`MUT205`, `MUT206`, `MUT207`, `EFF201`),
   describe a library call of unknown effects in `[[ecosystem]]` (`[[tool.heki.ecosystem]]` in
   `pyproject.toml`; `EFF201`), read the code of an import by a computed name (`IMP202`). The other
   new reports are old violations (section 4).
4. Run `heki inspect --contracts`: a contract with 0 under Checked and Unresolved guards nothing. A
   write to an object made in the same calls, such as one a query builds, counts only with
   `fresh-objects = "report"` (`write-owners`, `effect-boundaries`). Set it only where the sentence
   covers new objects: under `pure` it reports each `__init__` that sets an attribute.
5. Break each rule once on a loaded object, through a helper, and with the library the project
   uses. `heki check` must report a violation, not that it cannot tell. Take the change back. If a
   break passes and no key helps (`invalidation` may skip an object the function loads or makes),
   or step 3 leaves a doubt, keep the sentence too, and tell the user why. Delete a table that
   reports no break.
6. In the file each sentence came from, replace those that are contracts now with "The architecture
   rules are the contracts in `heki.toml`, and `heki check` reports a break", naming the file of
   step 2. Show the user the sorted list and all diffs.

| The sentence | Kind | Keys |
| --- | --- | --- |
| The layers are api, services and domain from top to bottom, and none imports one above it at run time | `import-boundaries` | `layers = ["app.api.*", "app.services.*", "app.domain.*"]` |
| The stages know nothing of each other | `import-boundaries` | `independent = ["app.extract.*", "app.load.*"]`, `reach = "all"`, `module-reads = "report"`, `type-checking = "report"` |
| The domain imports only the standard library | `import-boundaries` | `importers = ["app.domain.*"]`, `allow-imports = ["<stdlib>", "app.domain.*"]`, `type-checking = "report"` |
| `import app` does not load pandas | `import-boundaries` | `importers = ["app.__init__"]`, `forbid-imports = ["pandas"]`, `reach = "import-time"` |
| Inside `app`, only its own package and tests import a module with an underscore | `import-boundaries` | `importers = ["app.*"]`, `forbid-imports = ["<private>"]`, `type-checking = "report"` |
| The domain is pure (`"io"`: no I/O, output or waiting, `"nondeterminism"`: no clock, no random values) | `effect-boundaries` | `scopes = ["app.domain.*"]`, `forbid = ["pure"]` |
| A handler uses the database only through a service | `effect-boundaries` | `scopes = ["app.api.*"]`, `forbid = ["db"]`, `allow-calls = ["app.services.*"]` |
| Only `app.gateways` uses the network (also `"db"`, `"subprocess"`, `"reads-environment-variables"`) | `effect-boundaries` | `scopes = ["*"]`, `exclude = ["app.gateways.*"]`, `forbid = ["net"]`, `allow-calls = ["app.gateways.*"]` |
| Only `OrderService` changes the status | `write-owners` | `targets = ["app.domain.orders.Order.status"]`, `allowed-writers = ["app.services.orders.OrderService"]`, `fresh-objects = "report"` |
| Only the payments read the card token | `read-owners` | `targets = ["app.domain.orders.Order.card"]`, `allowed-readers = ["app.services.payments"]` |
| Only `UnitOfWork` calls `commit()` | `call-owners` | `targets = ["sqlite3.Connection.commit"]`, `allowed-callers = ["app.db.UnitOfWork"]` |
| Nobody changes what `load_settings()` returns | `readonly-returns` | `producers = ["app.settings.load_settings"]`, `deep = true` |
| After a price changes, clear the cache | `invalidation` | `targets = ["app.domain.products.Product.price"]`, `invalidators = ["app.cache.clear"]` |

`app.x` names one module, `app.x.*` the package with every module below it. `"db"` and `"net"` are
the calls heki's catalog lists, one by one: `requests.get`, not `requests.api.get`. Name others in
`forbid-calls = ["requests.api.*"]`, which sees them through a helper too. For some calls only, use
it without `forbid`.

## 4. Declare the ideal wall, and put the old violations in a baseline

Write the wall as the team wants it to hold. Its `message` is the help of every report: say where
the code goes instead. `test-message` takes its place in tests. `rationale` says why the wall
exists and when a new function or a change of the wall is right, and `owner` whom to ask. Write
them only from what the maintainers said. A contract's reports fail `heki check` unless the table
sets `fail = false`.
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
Recording them is their decision: `heki check --baseline heki-baseline.toml --update-baseline` for a
first baseline, else one `heki check --update-baseline` with `--record-contract <name>` for each new
contract. For an edited contract that has entries, add `--since origin/main`: it records what
`origin/main` has. Then set `baseline = "heki-baseline.toml"` in the configuration, or `heki check`
does not read the file. Never delete a baseline to record it again.

Never add an old or undesired writer, reader, caller, or import to an allowed list (`allowed-*`,
`allow-*`) to turn `heki check` green: that writes today's debt into the architecture, and nothing
reports it again.

## 5. Never weaken a wall silently

Do not widen an allowed list, loosen `forbid`, grow a baseline, or add a
suppression comment to make a check pass, unless the maintainer has approved that exact change.
Present a change to a contract as a small diff: what each wall protects, why, and how many old
violations go into the baseline.
