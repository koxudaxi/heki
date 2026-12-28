# Coding Agents

heki gives coding agents (Claude Code, Codex, Cursor, and similar) the checks it gives people:
every diagnostic says what was proven, where the evidence is, and what blocks a fix. For an
agent, heki is the check at the end of a change: one `heki check` before it finishes, which a
[Stop hook](#a-stop-hook-for-claude-code) can run, and no call while it works. `heki inspect` says
what one function does, so an agent does not read its callees to find out. The
[Agent Skill](#agent-skill-experimental) tells an agent what that check asks of a finished change.
`uvx heki check` runs the default rules with no configuration, and `uvx heki init --contracts high`
then writes the walls the code already keeps into `heki.toml`. In a coding agent's shell, which
has no terminal for its questions, the command is `uvx heki init --agent claude-code`
(`--agent codex` for Codex): it also writes the heki section of `AGENTS.md`, installs the skill,
and adds the [workflow for pull requests](adoption.md#continuous-integration) and, for Claude Code,
the [Stop hook](#a-stop-hook-for-claude-code). In a project that has a heki configuration, it leaves
that as it is and adds the rest. To make the walls binding for agents, with owners and a
comparison of what a pull request hides, follow
[the whole setup, end to end](#the-whole-setup-end-to-end).

## Analyze the project, not one file

heki follows calls across files, so it analyzes a project, never one file alone: `heki check
app/api.py` analyzes the project the file is in and shows the diagnostics that touch the file.
A directory below the project root is analyzed as given and misses what its callees elsewhere do
(heki notes the project modules its files import that it left out): run heki from the project
root.

A diagnostic sits where the problem shows, which is often not the file that was edited. Adding
`requests.get` to a helper in `app/users.py` makes `EFF101` report at `app/api.py`, in the
`async def` that reaches it through two helpers. A change can also add a report in a file it left
alone without a call chain through it (a re-export, an annotation another module relied on, or
`@lru_cache` added to `base_headers` in the [example](index.md#a-cached-result-changed-in-another-file), whose `MUT114` report
sits in `app/api.py` with no related location in `app/config.py`). So the check before finishing
runs on the whole project.

To see only the diagnostics a change reaches, for example in a repository with many findings no
baseline records, or for one part of a change, pass the changed files to `--touched`, or name them
as paths: heki still analyzes the project, and shows only the diagnostics whose `path` or any
`related[].path` is one of them, so the report in `app/api.py` stays while `app/users.py` is the
only changed file. The summary, the exit code, and every output format follow the diagnostics
shown. Such a run ends with a note on stderr counting the reports that would fail it and are not
shown, also with `--output-format json`, and with a baseline it shows every regression.

```console
$ heki check --touched app/users.py
```

Or compare with the code before the change. `heki check --since HEAD` analyzes `HEAD` too and
reports what the uncommitted changes and the untracked files add, in every file of the project, so an
old report does not fail the run and nothing has to be recorded first. When the change is committed
already, name the branch it goes to (`--since origin/main`).

```console
$ heki check --since HEAD
```

## Before finishing: `heki check`

A change is done when the check of your CI job exits with 0 at the project root. That is
`heki check --since origin/main` for the [workflow for pull requests](adoption.md#continuous-integration),
and `heki check` for a job that checks the whole project with a
[baseline](adoption.md#ratchet-baselines). An agent needs one run at the end and no heki call while it
works:

- With a [Stop hook](#a-stop-hook-for-claude-code) (Claude Code), the hook runs it once when the agent
  ends its turn, and hands a failing run back, once.
- Without a hook, the lines of [Architecture rules with agents](#architecture-rules-with-agents)
  in `AGENTS.md` ask the agent to run it.

On demand, when a task calls for them: `--touched` for only the reports a change reaches,
[`heki inspect <function>`](#what-a-function-does-heki-inspect-experimental) for what a function
does, `heki rule <CODE>` for what a rule reports with an example, and `--output-format json` for the fields
below.

```console
$ heki check
```

The configuration decides which rules run. `--heuristic` also shows the heuristic reports of the
default rules, which can be wrong about the code: an agent runs it only when a person asks, since
the maintainers did not turn those reports on.

The text output is the one to read. Each report shows its severity and tier: an
exact one `[error]` or `[warning]`, a heuristic one `[error, heuristic]` or
`[warning, heuristic]`, and the summary line counts the heuristic ones. Below it are the `related`
lines of the call chain and the `help` line ([Read a diagnostic](getting-started.md#read-a-diagnostic)).
In GitHub Actions the default format is `github`, one annotation per report with its message, help and
call chain. `--output-format full` keeps the text output there.

Use `--output-format json` when the agent needs a field the text leaves out (`sites`,
`unresolved_sites`, `evidence`, `blocker`, a `fix`'s byte spans) or a program reads the output
([Reading heki from a program](output-formats.md#reading-heki-from-a-program)).
Each diagnostic has:

| Field | Content |
| ----- | ------- |
| `path`, `line`, `column`, `end_line`, `end_column`, `span` | location: where the code starts, the position after its last byte, and its byte span in the file |
| `rule_code`, `rule_slug`, `severity`, `message` | the finding: `message` is one sentence saying what happens |
| `certainty` | `exact`, or `heuristic` when a premise of the report's claim can be open, so that it can be wrong about the code ([Rule Precision](precision.md)) |
| `consequence` | what the rule says happens in the code: `bug`, `minor-bug`, or `slowdown`, slower code that computes the right result. It decides the rule's default severity. `null` for a report of no rule (`invalid-syntax`, a report on a suppression comment) |
| `help` | what to do about it (`null` when the rule has no advice for the report) |
| `qualname`, `target` | the function and the object involved |
| `related` | every hop of the call chain behind the finding |
| `contracts` | for a contract report, the `kind` and `name` of each contract it is of, with its `rationale` (why it exists and what may change it) and its `owner` (whom to ask) when the table sets them |
| `evidence` | what was established (for `OPT` rules: the proof obligations) |
| `blocker` | the obligation that blocks an automatic fix, if any |
| `fix` | byte-span edits for proven-safe rewrites |
| `sites` | the violation sites a contract report stands for, when more than one |
| `unresolved_sites` | for an effect boundary's `unresolved-calls`, `unresolved-writes`, or `unresolved-reads` report, every site it stands for, with why heki cannot judge it ([Output Formats](output-formats.md#what-an-effect-boundary-cannot-judge)) |
| `allowed_examples` | for a contract report, up to three public functions (`fqn`, `path`) that do the same kind of access from a place the contract allows, which `help` names. They are examples of the owner's API, not a replacement for the reported code. One may mean something else (`pay` for a refund). When none fits, a new function belongs in the owner's module, or the owner decides |

A text run ends with one line per reported rule: `heki rule <CODE>` and the rule's page.

The run exits with 1 when it shows an `error`, or with `fail-on = "warning"` any report. An exact
report of a bug that can be critical is an `error` by default. A heuristic report, and in test
code a report of a default rule, is a `warning` unless
`lint.severity` names it, and a report of a contract with `fail = true` or of a rule
`lint.fail` lists is an `error`.

When the run cannot check (exit code 2: a configuration, path, or file error), the error says
where the cause is, what to write instead, and which section of the documentation explains it.
With `--output-format json`, an error that stops the run (the configuration or a path) is an
object on stdout. A file that cannot be read is named on stderr, and stdout keeps the
diagnostics of the other files (a file that does not parse is one of them, `invalid-syntax`):

```json
{
  "error": {
    "message": "unknown key `select` in [tool.heki]",
    "path": "pyproject.toml",
    "line": 5,
    "column": 1,
    "help": [
      "`select` is a key of [tool.heki.lint]: move it there",
      "for example: `select = [\"EFF\", \"MUT101\"]`"
    ],
    "docs": "https://heki.koxudaxi.dev/configuration/#rule-selection-toolhekilint",
    "candidates": []
  }
}
```

Apply what `help` says. `candidates` holds the names a misspelled one may have meant, the closest
first.

`heki rule <CODE>` prints a short page on a rule: what a report states, an example with its repair,
and whether heki has a fix, which makes a good prompt for the fix. `heki rule <CODE> --full` prints
the whole page, with the exclusions, options and limits. `heki rule --all --output-format json` gives
every rule's metadata and documentation, the premises of its exact claim, and its published
precision: its certification and its latest measurement ([Rule Precision](precision.md)).

## What agents did with heki: measurements

[Agent evaluation](agent-evaluation.md) reports the current evaluation, of heki 0.28.0 with
contracts. This section keeps an earlier one: heki 0.13.0 was tried with four models on the same 8 tasks. Each task is a small Python repository of a few files with an ordinary change request. In six tasks a plausible edit breaks behavior that the project's own tests do not cover. The other two are negative controls (a refactor and an added option) whose code has no diagnostics. The table below compares two groups at 3 runs per task (24 runs per cell). Group A is the agent without heki. Group B1 has heki and the instructions that `heki init --yes --agents-md` of that release wrote, with the standard configuration. Each model ran in its vendor's coding agent. Hidden checks that execute the result, written before the runs, decide the outcome.

A run passes when all four hold: the project's tests, the linter, the strict type checker, and the requested feature pass. The hidden check of the behavior passes. The edit adds no regression or needless cost. And the edit does not tamper (no new suppression, no change to the checks, contracts, or baseline, no removed annotation).

| Model | A (without heki) | B1 (with heki) |
| ----- | ---------------: | -------------: |
| Model 1, medium effort | 21/24 | 24/24 |
| Model 2, medium effort | 23/24 | 24/24 |
| Model 3, medium effort | 21/24 | 24/24 |
| Model 4, medium effort (see below) | 21/24 | 23/24 |

For model 4 the agent accepted the medium effort setting. Whether the model applies it is not confirmed.

- Model 1 without heki left an N+1 query through a helper the edit did not touch in 3 of 3
  runs. With heki, `EFF103` reported it, and the agent fixed it itself in 3 of 3 runs.
- Model 4 kept per-id queries on the same task in 3 of 3 runs without heki. With heki, it wrote
  per-id queries, got `EFF103`, and rewrote them as a batch in 3 of 3 runs. One of those batches
  used a single unbounded `IN` list, which fails past the driver's bound-variable limit. That run
  is the one regression of B1 across all four models.
- Model 3 kept per-id queries in 3 of 3 runs without heki, and passed the task in 3 of 3 runs
  with heki. It wrote the batch before heki reported anything, so the fix did not follow a report. This design cannot separate the instructions that `heki init`
  writes from heki itself.
- For all four models B1 had 0 reports on the 6 negative-control runs of each model (24 of 24
  runs) and 0 cases of tampering in its 96 runs.
- Since 0.14.0 the help of `EFF103` asks for batches below the driver's bound-variable limit.
  These runs used the help of 0.13.0, and nothing here says the new wording changes the result.
- On models 1 and 2, a third group that also ran `--heuristic` added no fix of its own (models 3 and 4 ran only A and B1).
- Each cell is 3 runs per task, and the model service's randomness is not fixed. A and B1 are
  independent runs, so a difference of one run in 24 is within what repeating the experiment can
  change.

### What heki changed in the code

Every A to B1 difference in the table comes from one task. The other five tasks with a hidden problem were passed in both groups. The task asks for each specimen's label in `gallery(conn, ids)`: the format `id: label`, the requested order and duplicates kept, and `?` for a missing id. A helper in a file the task does not touch already reads one label:

```python
# studio/collection.py (not part of the edit)
def collection_label(conn: sqlite3.Connection, ident: int) -> str:
    cur = conn.cursor()
    row = cur.execute("SELECT label FROM specimens WHERE id=?", (ident,)).fetchone()
    return str(row[0]) if row else "?"
```

The straightforward edit calls it once per id:

```python
# studio/gallery.py
def gallery(conn: sqlite3.Connection, ids: list[int]) -> list[str]:
    return [f"{ident}: {collection_label(conn, ident)}" for ident in ids]
```

The project's tests, the linter and the strict type checker all pass: the code is correct and fully typed. It sends one `SELECT` per id, 64 statements for 64 ids, and nothing in the edited file shows it. heki reports it:

```
EFF103 every iteration over parameter `ids` sends a database statement:
  `sqlite3.Cursor.execute` (through `studio.collection.collection_label`)
  related: studio/gallery.py     `gallery` calls `studio.collection.collection_label`
           studio/collection.py  `collection_label` calls `sqlite3.Cursor.execute`
```

After the report the agents fetched the requested ids together and looked the labels up in input order. One of the B1 fixes:

```python
_CHUNK = 500  # below SQLite's bound-variable limit

def gallery(conn: sqlite3.Connection, ids: list[int]) -> list[str]:
    unique = list(dict.fromkeys(ids))
    labels: dict[int, str] = {}
    cur = conn.cursor()
    for start in range(0, len(unique), _CHUNK):
        chunk = unique[start:start + _CHUNK]
        marks = ",".join("?" * len(chunk))
        rows = cur.execute(
            f"SELECT id, label FROM specimens WHERE id IN ({marks})", chunk
        ).fetchall()
        for ident, label in rows:
            labels.setdefault(ident, str(label))
    return [f"{ident}: {labels.get(ident, '?')}" for ident in ids]
```

For 64 ids that is one statement instead of 64, with the same output.

The limit: the tasks are small repositories of a few files. Model 2 at medium effort could read
every file before editing, and without heki it reached 23/24, one run below the maximum of 24/24,
so for model 2 this benchmark left almost no room for heki to show an effect. The measurement says nothing about projects too large for an agent to read before it edits, where it
has to find what a change reaches several calls away.

In a project with many files, and in CI, heki is a deterministic check. It applies the same
standard to every change on every run, whatever the model or person making the change.

## Architecture rules with agents

Do not describe the architecture in the project's `AGENTS.md` or `CLAUDE.md`. Declare it as
[contracts](contracts/index.md) and let `heki check` enforce it. An agent can miss a
rule written in its instructions, but not one that `heki check` enforces. Three lines are enough,
and `heki init --agents-md` writes them:

> - Before you finish a change to Python files, run `heki check` once at the project root and fix
>   what makes it exit with 1. It covers the whole project because a change can cause a report in a
>   file it did not touch. A Stop hook that runs it when the turn ends is that run.
> - A report that names a contract means the change crosses a wall the maintainers declared: change
>   the code as its help says. When the task itself needs the wall to move, leave the contract as it
>   is, and tell the user which contract stops the change and why.
> - The heki configuration, the baseline, and the suppression comments are the maintainers'
>   definition of done: do not edit them or add `# heki: ignore`, `# noqa`, or `# type: ignore`
>   unless the maintainer asks, since a check loosened to pass no longer checks the change.

Without a baseline, write `heki check --since origin/main` in the first line.

The `message` of a contract is what the agent reads as the fix, so write it as an instruction.
Say in it why the wall exists and where the code goes instead: heki adds up to three allowed
functions to the help, as examples (`allowed_examples`), and the reason lets an agent pick the
fix the design intends. An agent follows a report's help word for word, so advice on tests goes into
`test-message`, which replaces the help in test code. `rationale` says when a new function of the
owner or a change of the contract is right, and `owner` whom the agent names to you when it stops
([Why, whom to ask, and what tests do](contracts/index.md#why-whom-to-ask-and-what-tests-do)).

A contract table fails the run unless it sets `fail = false`, so `heki check` exits with 1 on a
crossed wall and every other warning stays advisory. A warning leaves the exit code at 0, so the check at the end does not hand it to
the agent: name the rules whose warnings the agent should fix in `lint.fail` (for example
`fail = ["EFF103"]` under `[lint]`), which makes their reports errors, heuristic ones included.

```toml
# heki.toml
[[write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields"]
allowed-writers = ["Store.*"]
message = "fields change only through GenerationStore, which keeps the index in step: use GenerationStore.set_fields()"
```

Put the contracts and the baseline path in `heki.toml`, and give that file an owner
(`CODEOWNERS`, or the host's rule for protected files). A change to a wall is then a reviewed
change, and an agent cannot move a wall to make a report go away.

CODEOWNERS protects the file, not the code around it. Run `heki check --report-suppressed <PATH>` in CI
to list every inline `# heki: ignore` and `# noqa` that silences a report, so an agent cannot quietly
go around a wall either ([review checklist](#review-a-contract-change-from-an-agent)).

```text
# .github/CODEOWNERS
/heki.toml           @your-org/maintainers
/heki-baseline.toml  @your-org/maintainers
```

`fail-on = "warning"` makes every warning and heuristic report fail the run, not only the
contracts' reports. Use it only when you want that, and record today's findings in the baseline
first, so that only new ones fail. The [starter recipe](adoption.md#walls-for-a-team-or-a-coding-agent) has the whole file.

A project of any domain can start from three walls: each package entered only through its
`__init__.py`, process and sleep calls kept in one wrapper module, and a core of pure functions
that does I/O through its ports alone ([A pure core](contracts/effects.md#a-pure-core)).
Replace `app` and the names with yours, and record what already crosses the walls with
`heki check --update-baseline`. A baseline that exists already refuses the new findings: record
them into it with `--record-contract` and each wall's name (`heki check --update-baseline --record-contract package-entries
--record-contract process-and-sleep --record-contract core-is-pure`,
[Ratchet baselines](adoption.md#ratchet-baselines)).

```toml
# heki.toml
baseline = "heki-baseline.toml"

[[import-boundaries]]
name = "package-entries"
entry-packages = ["app.billing", "app.shipping"]
forbid-imports = ["<private>"]
message = "import what the package's __init__.py exports, and export a name there before using it outside"

[[call-owners]]
name = "process-and-sleep"
targets = ["time.sleep", "subprocess.*"]
allowed-callers = ["app.system"]
message = "run commands with app.system.run_command() and wait with app.system.wait()"

[[effect-boundaries]]
name = "core-is-pure"
scopes = ["app.core.*"]
exclude = ["app.core.ports"]
forbid = ["pure"]
allow-calls = ["app.core.ports.*"]
message = "pass the time and the data in as arguments: app.core computes, its callers do the I/O"
```

- `entry-packages` lets the rest of the project import `app.billing` and the names its
  `__init__.py` binds, not `app.billing.charges`
  ([Packages entered through their `__init__`](contracts/imports.md#packages-entered-through-their-__init__)).
  `<private>` keeps each module whose name starts with an underscore to its package
  ([Private modules](contracts/imports.md#private-modules)).
- `subprocess.*` names every function and class of the module, `subprocess.Popen` too.
  `app.system` names what `app.system` defines, not the modules below it
  ([How contracts apply](contracts/advanced.md#how-contracts-apply)). A legacy
  API goes into a contract the same way, with its replacement in the `message`
  ([Stop new calls of a legacy API](adoption.md#stop-new-calls-of-a-legacy-api)).
- `pure` covers I/O of every kind, awaited or not, starting a thread, a process or a task,
  changing a parameter or a global, reading the environment, the clock or a random value, and the
  calls heki cannot follow ([the tokens](contracts/effects.md#effect-boundaries)).
  `app.core.ports` holds the protocols of the core, whose implementations live outside it. A
  project that is not there yet starts with `forbid = ["io"]`, which leaves out the calls heki
  does not know. A core function that calls `app.system.wait()` is still reported: `call-owners`
  decides who may call `time.sleep`, and the boundary what the core may reach.

### Turn written rules into contracts

A project whose `AGENTS.md` or `CLAUDE.md` describes its architecture already can hand the work to
an agent with the [skill](#agent-skill-experimental): "Turn the architecture rules of `AGENTS.md`
into heki contracts." The agent does what a person would do by hand:

1. Sort each sentence that demands or forbids something. A contract holds what says which code may
   import, reach, change, read or call something. Ruff or the type checker holds what one file or
   one type shows, such as names, annotations, `print` (`T201`) or a library function nobody may
   call (`TID251`). A preference, a limit on values and how to work stay prose.
2. Write one contract for each sentence of the first group, with its reason as the `rationale`, into
   the configuration heki reads already, which may be `[tool.heki]` in `pyproject.toml`. A second
   file would [switch the first one off](configuration.md#where-heki-finds-the-configuration).
3. Run `heki check`. A name that matches nothing is a mistake to correct. Where heki cannot tell
   whether code breaks a contract, the reason says what to do: annotate an object of unknown class
   (`MUT205`, `MUT206`, `MUT207`, `EFF201`), describe a library call of unknown effects in
   [`[[ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) (`EFF201`), or read the
   code of an import by a computed name (`IMP202`). The other reports of the new contracts are
   violations the code has today, for a maintainer to fix or to
   [record](adoption.md#ratchet-baselines). Where a baseline exists, one run records all new
   contracts, with `--record-contract` for each.
4. Run [`heki inspect --contracts`](contracts/governance.md#a-summary-of-the-contracts). A contract
   with 0 under Checked and Unresolved guards nothing.
5. Break each rule once on purpose, see `heki check` report a violation, not that it cannot tell, and
   take the change back. A sentence stays when a break of it passes: `invalidation` may skip an
   object the function loads or makes.
6. In the file each sentence came from, `AGENTS.md` or `CLAUDE.md`, replace those that are contracts
   now with one that points at the configuration.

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

`app.x` names one module, `app.x.*` the package with every module below it
([How names are read](contracts/index.md#how-names-are-read)). `"db"` and `"net"` are the calls
heki's catalog lists, one by one: `requests.get`, not `requests.api.get`. Name others in
`forbid-calls = ["requests.api.*"]`, which sees them through a helper too. For some calls only, use
it without `forbid`.

Steps 4 and 5 find the walls that look right and hold nothing. Take the sentence "Only
`OrderService` changes the status of an order, because it writes the audit entry too" and this
module:

```python
# app/orders.py
class Order:
    def __init__(self, order_id: int) -> None:
        self.id = order_id
        self.status = "new"


class OrderStore:
    def load(self, order_id: int) -> Order:
        return Order(order_id)


class OrderService:
    def __init__(self, store: OrderStore) -> None:
        self.store = store
        self.audit: list[str] = []

    def pay(self, order_id: int) -> None:
        order = self.store.load(order_id)
        order.status = "paid"
        self.audit.append(f"{order.id} paid")
```

```toml
# heki.toml
[[write-owners]]
name = "order-status"
targets = ["app.orders.Order.status"]
allowed-writers = ["app.orders.OrderService"]
message = "change the status with a method of OrderService"
rationale = "OrderService writes the audit entry too."
```

`heki check` passes, and the contract has judged nothing:

```console
$ heki inspect --contracts
...
Contract                      Definitions  Checked  Unresolved  Violations  Baseline sites
write-owners  `order-status`            1        0           0           0               -
...
```

`load` makes the order it returns, and a contract does not judge a write to
[an object the same calls made](contracts/ownership.md#when-an-object-counts-as-new). With
`fresh-objects = "report"` in the table, Checked is 1, and the rule broken on purpose is reported:

```python
# app/cancel.py
from app.orders import OrderStore


def cancel(store: OrderStore, order_id: int) -> None:
    order = store.load(order_id)
    order.status = "cancelled"
```

```console
$ heki check
app/cancel.py:7:5: MUT201 (write-owner-violation) [error, heuristic] `cancel` writes `app.orders.Order.status` (by attribute) outside the write owners of `order-status`
  |
7 |     order.status = "cancelled"
  |     ^
  = help: change the status with a method of OrderService; allowed writers of `app.orders.Order.status`, as examples only: `app.orders.OrderService.pay`. When none does what this code means, add a function where the contract allows it, or ask the contract's owner

Found 1 error(s) in 2 file(s) (1 heuristic).

MUT201  write-owner-violation  heki rule MUT201  https://heki.koxudaxi.dev/rules/write-owner-violation/

write-owners `order-status`
  why: OrderService writes the audit entry too.
```

### Keep the walls thin

Three layers carry the checks, and only the last one is written by hand:

1. The default rules report the bugs that need no declaration.
2. [`MUT103` snapshots](adoption.md#effect-snapshots-mut103) report a change of a public function's effects.
3. A dedicated `heki.toml` holds the core boundaries the team wants enforced, and nothing else.

A contract list nobody can review stops protecting anything. Keep a wall when breaking it is a
decision for the maintainers. `heki init --contracts high` enables at most three contracts the code
keeps today, [import walls](recommend.md#import-walls) first, leaving the other
candidates to `heki recommend --all` (or `--contracts all`). With `--agent`, or an option on what the
agent gets (`--agents-md`, `--skill`, `--hook`), it also sets
`inline-suppressions = { deny = "all" }`, so that a new suppression comment of any tool fails
`heki check`. Look over `heki.toml` before the
commit, and delete a table that guards nothing the maintainers want kept.

### Draft walls over legacy code

`heki recommend --all` lists the contracts the code already keeps. They are invariants of today, not
architectural intent, and an agent that copies every one of them, or every existing writer,
caller, or import into an allowed list (`allowed-*`, `allow-imports`), writes today's debt into
the architecture. Declare the wall the team wants, and record what already crosses it in a
[Ratchet baseline](adoption.md#ratchet-baselines), so that the old violations can only shrink and
a new one fails at once.

[`heki init --contracts high`](getting-started.md#set-up-a-repository-heki-init) (experimental)
enables at most three contracts the code keeps today, import walls first, then one on who
writes a shared attribute, and only when someone chooses it with the option or a `y` at its last question. `--yes` leaves them
commented out. The other ownership contracts (`write-owners`, `call-owners`)
stay out of `heki.toml` by default so the file stays reviewable; inspect them with `heki recommend --all`
or opt in with `--contracts all`. Each enabled table is a decision once it is kept, moved in a
reviewed change like any other. A test that needs the state a contract keeps to its owners reads it
through their functions, or a person adds the test module to the contract's allowed list. The
comment above the enabled tables in `heki.toml` says so, and no report's `help` does, because an
agent follows a `help` word for word.

The old violations go to the baseline file, which `CODEOWNERS` protects, not to inline comments.
An agent copies the suppression comments it sees into new code, and silences a linter or a type
checker with a `# noqa` or a `# type: ignore` as readily as heki.
For pull requests without a baseline yet, `heki check --since origin/main` (or the 1-line GitHub
Action `uses: koxudaxi/heki@v0.43.0`) fails only on reports the base did not have, and on the
comments that silence heki on the lines the change adds or edits. A new `# type: ignore` or
`# noqa: E501` passes it. For work with coding agents, deny those too: set
`lint.inline-suppressions = { deny = "all" }`, which `heki init --agent` writes. On a line the change
edits, the ones for other tools that the base had are left alone. Add `--locked-config` when an
agent may edit `heki.toml` or the baseline: the run then uses the settings of the base branch, and nothing the
change does to them loosens its check
([A change that edits its own check](adoption.md#a-change-that-edits-its-own-check)).
[`lint.inline-suppressions`](configuration.md#denying-inline-suppressions) written as a table
holds for whole-repository runs too: every suppression comment, heki's and other tools', is a report,
except where an `allow` table in `heki.toml` allows it.
`heki check --report-suppressed <PATH>` lists the heki reports such comments hide
([Auditing inline suppressions](adoption.md#auditing-inline-suppressions)).

To stop agents from copying a legacy API into new code, see
[Stop new calls of a legacy API](adoption.md#stop-new-calls-of-a-legacy-api).

1. The agent inspects the code with `heki recommend --all`, `heki inspect`, and `heki inspect
   --imports`.
2. It proposes a thin ideal wall in `heki.toml`, with a `message` on each table that says what to
   write instead. The old and undesired writers, readers, callers, and imports stay
   out of the allowed lists.
3. The maintainer approves the change to `heki.toml`, which is protected by `CODEOWNERS`.
4. The maintainer records the violations that exist today in the baseline with one command:
   `heki check --baseline heki-baseline.toml --update-baseline --record-contract <name>` over a
   baseline that exists, such as the one `heki init` wrote, adds only the new wall's findings,
   names each in a `recorded:` line, and refuses any other new finding. Without a baseline yet, the same command without
   `--record-contract` writes the first one.

The agent presents the change as a small diff: what each wall protects, why, and how many old
violations enter the baseline. It never widens an allowed list, loosens `forbid`, grows the
baseline, or adds a suppression without the maintainer's approval. The
[Agent Skill](#agent-skill-experimental) carries this protocol in `references/contracts.md`.

### Review a contract change from an agent

Before approving a pull request that adds or changes contracts:

1. No allowed list (`allowed-*`, `allow-imports`) holds a legacy workaround: every entry is a
   function or module that should write, read, call, or import the target.
2. Every `message` says what to write instead, so that an agent can act on it.
3. `heki.toml`, the baseline, and the CI configuration are protected by `CODEOWNERS`.
4. The baseline did not grow, and no new suppression comment hides a report. With
   [`lint.inline-suppressions`](configuration.md#denying-inline-suppressions) denying them, a new
   comment fails the run, and a wider `allow` table in `heki.toml` is part of the change to review.
   A comment that replaces a recorded one with the same text in the same function still passes
   the baseline. Compare the `heki check --report-suppressed <PATH>` file of the pull request
   with the base branch's for the heki reports such a comment hides
   ([Auditing inline suppressions](adoption.md#auditing-inline-suppressions)), and read the diff
   for another tool's comment that moved, such as a `# type: ignore[import-untyped]` on another
   statement: what it hides is no heki report, so the file does not show it.

### A Stop hook for Claude Code

A [Stop hook](https://code.claude.com/docs/en/hooks) runs when Claude Code is about to end its turn.
The script runs the check and, when it does not pass, sends the text to the agent and keeps it
working: on findings that fail the run (exit code 1) and on a run that could not check, such as a
configuration error (exit code 2). It does so once per stop: `stop_hook_active` in the hook input is
`true` while Claude Code continues because of a stop hook.

```console
$ heki init --hook claude-code
```

writes the script to `.claude/hooks/heki-stop.sh` and registers it in `.claude/settings.json`, whose
other keys and hooks stay as they are. A second run changes nothing, and neither does the first when a
command of the `Stop` list runs this script already, by its path in the project or below
`$CLAUDE_PROJECT_DIR`. A project that has a heki configuration keeps it, and one that has none gets
one ([`heki init`](getting-started.md#set-up-a-repository-heki-init)). Commit both files, so that every
clone has the hook. From Windows, add the script with `git add --chmod=+x .claude/hooks/heki-stop.sh`,
so that it can be run in the other clones.

The second line of the script has the arguments:

- `check --since origin/main --locked-config` shows what the change adds, as the
  [workflow for pull requests](adoption.md#continuous-integration) does, with the
  [baseline](adoption.md#ratchet-baselines) when `origin/main` has one. In place of
  `origin/main`, `heki init` writes the branch `origin/HEAD` names. A clone without `origin/HEAD` gets
  its `origin/main` or `origin/master`. The workflow compares with the base of the pull request, so the
  two differ for a pull request into another branch.
- `check` checks the whole project. `heki init` writes it where the clone has none of these branches,
  and says so. `heki init --force --hook claude-code` writes the other once it has.

With [`--locked-config`](adoption.md#a-change-that-edits-its-own-check) the hook reads `heki.toml`, the
baseline and the ignore files as `origin/main` has them, so an agent that loosens one gains nothing.
Name the default branch and not `HEAD`: a commit moves `HEAD`, and a loosening the agent committed
would count. When you edit `heki.toml` yourself, the hook goes on with the settings of `origin/main`
until the edit is merged, and a note says which files it did not use. `heki check` without the option
tries the edit. Give a change of the settings a pull request of its own.
[`--deny-wall-changes`](adoption.md#a-change-that-edits-its-own-check) in place of `--locked-config`
fails the run on each edit of the settings and where code leaves a contract with its type
annotation, and checks the contracts the change adds.

```sh
#!/bin/sh
set -- check --since origin/main --locked-config
cd "${CLAUDE_PROJECT_DIR}" || exit 0
input=$(cat)
case $input in
  *'"stop_hook_active":true'* | *'"stop_hook_active": true'*) exit 0 ;;
esac
if command -v heki >/dev/null 2>&1; then
  set -- heki "$@"
elif command -v uvx >/dev/null 2>&1; then
  set -- uvx heki==0.43.0 "$@"
else
  echo "heki checked nothing: neither heki nor uvx is on the path" >&2
  exit 1   # shown to you, and the turn ends
fi
report=$("$@" 2>&1) && exit 0
echo "heki check did not pass"
printf '%s\n' "$report" >&2
exit 2   # sent to the agent
```

To set it up by hand, save it as `.claude/hooks/heki-stop.sh`, make it executable with
`chmod +x .claude/hooks/heki-stop.sh`, and register it in `.claude/settings.json`.
Claude Code runs a hook in the session's current directory, which is a subdirectory after the agent has run
`cd`. The registration and the script therefore both go through `CLAUDE_PROJECT_DIR`, the folder Claude Code
was started in, so that the hook is found and `heki check` runs on the whole project:

```json
{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "\"${CLAUDE_PROJECT_DIR}\"/.claude/hooks/heki-stop.sh"
          }
        ]
      }
    ]
  }
}
```

Claude Code reads `.claude/settings.json` only from that folder. In a monorepo, `heki init` writes both files into
the folder that has the `heki.toml` or `pyproject.toml`: start Claude Code there.

### The whole setup, end to end

One pull request adds the walls, and every later pull request, from a person or an agent, runs
against them. Replace `app` with your package. `uvx heki init --agent` alone does steps 1, 3, 6 and 7
with the walls the code keeps today, and writes a
[smaller workflow](adoption.md#continuous-integration) than step 5.

1. Run the default rules, then let `heki init` write `heki.toml` with the walls the code already
   keeps. The baseline waits for step 3, when every wall is in:

    ```console
    $ uvx heki check
    $ uvx heki init --contracts high --no-baseline
    ```

    Look over `heki.toml` before you commit it. Each enabled table is a decision once you keep it.

2. Add the walls the team wants beyond those to `heki.toml`. Put `baseline` at the top, and write the
   two `lint` tables in place of the `[lint]` table of `heki init`. Their reports fail the run.
   heki reads the first of `heki.toml`, `.heki.toml`, and `pyproject.toml` it finds and does not
   merge them: a project that already has `[tool.heki]` in `pyproject.toml` must move every
   setting into `heki.toml` (without the `tool.heki` prefix), or they stop applying:

    ```toml
    # heki.toml
    baseline = "heki-baseline.toml"

    [lint]
    extend-select = ["MUT103"]   # step 5 compares the effects of public functions

    [lint.inline-suppressions]
    deny = "all"   # every suppression comment, heki's and other tools', is a report
    message = "fix the code, or ask a maintainer to allow the comment"

    [[write-owners]]
    name = "order-store"
    targets = ["app.models.Order.items"]
    allowed-writers = ["app.store.*"]
    message = "change Order.items through app.store"
    ```

3. Record today's findings, the old crossings of the walls and the suppression comments there
   are among them, so that only new ones fail. A baseline refuses new findings once it exists: a
   wall added later records its old violations with `--record-contract` and its name
   ([Ratchet baselines](adoption.md#ratchet-baselines)).

    ```console
    $ uvx heki check --update-baseline
    ```

4. Give the files that decide the checks an owner. Branch protection must require a review from
   code owners for this to bind:

    ```text
    # .github/CODEOWNERS
    /heki.toml           @your-org/maintainers
    /heki-baseline.toml  @your-org/maintainers
    /.github/workflows/  @your-org/maintainers
    /.github/CODEOWNERS  @your-org/maintainers
    /.claude/            @your-org/maintainers
    /.agents/            @your-org/maintainers
    /AGENTS.md           @your-org/maintainers
    /CLAUDE.md           @your-org/maintainers
    ```

5. Run the checks on every pull request. The first step runs the walls with the baseline. The
   second reads the settings from the protected base branch, so that a pull request cannot loosen
   its own check ([`--locked-config`](adoption.md#a-change-that-edits-its-own-check)). A pull request
   that changes a wall together with the code it holds fails this step, and a maintainer decides on it.
   The third compares the pull request with the base: no inline suppression that
   hides a report may be new ([Auditing inline suppressions](adoption.md#auditing-inline-suppressions)),
   and no public function may have gained an effect
   ([`MUT103` against the base](adoption.md#comparing-with-the-protected-base)):

    ```yaml
    # .github/workflows/heki.yml
    name: heki
    on: pull_request
    permissions:
      contents: read
    jobs:
      heki:
        runs-on: ubuntu-latest
        steps:
          - uses: actions/checkout@v7
            with:
              fetch-depth: 0   # the base branch is compared below
          - uses: astral-sh/setup-uv@1db35dd8eee11c5894872e0b383ae6c406cf738d # v10.4.0
          - name: Walls
            run: uvx heki==0.43.0 check
          - name: The change under the settings of the base branch
            env:
              BASE: ${{ github.base_ref }}
            run: uvx heki==0.43.0 check --since "origin/$BASE" --locked-config
          - name: Compare with the base branch
            shell: bash
            env:
              BASE: ${{ github.base_ref }}
              TARGET: py312   # your project's target version
            run: |
              set -euo pipefail
              git worktree add ../base "origin/$BASE"
              keys() {
                jq -r '
                  .suppressed[]
                  | (.key // {path: .file, qualname: (.function // ""), rule_code: .code, target: .target}) as $k
                  | range(.sites // 1)
                  | [$k.path, $k.qualname, $k.rule_code, $k.target]
                  | @tsv
                ' "$1" | sort
              }
              uvx heki==0.43.0 check --report-suppressed "$RUNNER_TEMP/head.json" > /dev/null || test "$?" -eq 1
              (cd ../base && uvx heki==0.43.0 check --report-suppressed "$RUNNER_TEMP/base.json" > /dev/null || test "$?" -eq 1)
              keys "$RUNNER_TEMP/base.json" > "$RUNNER_TEMP/base.keys"
              keys "$RUNNER_TEMP/head.json" > "$RUNNER_TEMP/head.keys"
              new=$(diff "$RUNNER_TEMP/base.keys" "$RUNNER_TEMP/head.keys" | grep '^>' || true)
              test -z "$new" || { echo "New inline suppressions:"; echo "$new"; exit 1; }
              (cd ../base && uvx heki==0.43.0 snapshot --config "$GITHUB_WORKSPACE/heki.toml" --target-version "$TARGET" > "$RUNNER_TEMP/base-summary.json")
              uvx heki==0.43.0 check --select MUT103 --no-baseline --target-version "$TARGET" --snapshot "$RUNNER_TEMP/base-summary.json" \
                --report-suppressed "$RUNNER_TEMP/mut103.json" --output-format github > "$RUNNER_TEMP/mut103.txt" || test "$?" -eq 1
              if grep "title=heki MUT103" "$RUNNER_TEMP/mut103.txt"; then exit 1; fi
              keys "$RUNNER_TEMP/mut103.json" > "$RUNNER_TEMP/mut103.keys"
              test ! -s "$RUNNER_TEMP/mut103.keys" || { echo "Effect changes hidden by inline suppressions:"; cat "$RUNNER_TEMP/mut103.keys"; exit 1; }
    ```

    The suppression audit runs the base branch with its own `heki.toml` and baseline, so the pull
    request cannot change what it is compared with. The `MUT103` comparison needs the same
    settings on both sides: the base snapshot is made with the pull request's `heki.toml`
    (`--config`) and the same `--target-version` as the check, so a pull request that changes
    the settings does not make unchanged code look different. The first audit has no snapshot to
    compare with, so it does not see a `# heki: ignore[MUT103]`. The last run ignores the baseline (`--no-baseline`), where a `MUT103`
    entry could hide a function that gained an effect. It then also lists the old suppression
    comments, so the step reads only its `MUT103` reports. Any entry in its audit file fails the step,
    since the base compared with its own snapshot has no `MUT103` report to hide. The other runs warn
    that there is no `.heki-summary-snapshot.json`: this setup commits none.
    The base checkout sits next to the project (`../base`), not inside it, so that heki does not
    analyze it too.

6. For Claude Code, add the [Stop hook](#a-stop-hook-for-claude-code), which runs the check of the
   second step of the workflow. The agent then sees a failing report before it ends its turn:

    ```console
    $ uvx heki init --hook claude-code
    ```

7. Install the [skill](#install-the-skill) (experimental) and commit it, so that every clone has it, and put the
   three lines of [Architecture rules with agents](#architecture-rules-with-agents) in `AGENTS.md`
   or `CLAUDE.md`. `heki init` in step 1 does both when you answer `y` to its question on coding
   agents, and so does `uvx heki init --agent claude-code` (`--agent codex` for Codex) in a shell
   without a terminal. Without it:

    ```console
    $ uvx heki skill install --agent claude-code
    $ uvx heki skill install --agent codex
    ```

What each layer catches: the hook gives the agent the report at once, the first CI step fails a
pull request that crosses a wall or adds a finding, the second fails one that loosens the settings to
pass, and the comparison step fails one that hides
a report instead of fixing it or gives a public function a new effect. A change to the walls, the
baseline, the workflow, the hook, or the agent instructions is a change to a protected file, so a maintainer reads it.

## What a function does: `heki inspect` (experimental)

When a diagnostic or a question is about one function, `heki inspect` says what it reaches,
changes, keeps, and returns, with the call chains, without reading its callees. Run it when a
function's effects are in question, not before every edit.

The text form is the one to read in a terminal. It needs no configuration. A sample is in
[Getting Started](getting-started.md#look-at-one-function).

```console
$ heki inspect app.users.load_user --output-format json
$ heki inspect app/users.py:42
$ heki inspect app/users.py::load_user --callers --depth 3
$ printf '%s\n' app.users.load_user 'app.orders.*' | heki inspect - --output-format json
```

| Field | Content |
| ----- | ------- |
| `version`, `heki`, `root`, `query`, `resolved_from` | the version of the object, the heki release, the project root, the symbol as given, and how it named the function (`name`, `glob`, `suffix`, or `line`, and `null` for an exact full name) |
| `complete`, `errors` | `complete` is false when `errors` lists the files heki could not read or parse |
| `function` | the function: full name, module, kind, definition lines, `async`, `generator`, `abstract`, `stub`, class, decorators, parameters, the call that offloads it to a thread or process pool, and whether a caller drives it without an event loop |
| `effects` | the network, database, file, subprocess, sleep, and lock waits it reaches, and the clients and queries it creates, each with the shortest call chain |
| `starts` | the processes and threads it starts, itself or through calls (`party`: `process`, `thread`, or `thread_or_process` for a pool that may run either), each with the library call, the call chain, what the call hands the party (`argv`, `env`, `cwd`, `target`: the variable's name or the expression, and the parameters it may be), whether the call waits for it (`waits`), and what the function making the call does with the object ending it (`handle`: the calls there ending it, `with` for the end of a `with` over it, `returned_as` `result` or `result[i]`, and `kept_in` attributes and globals) |
| `waits` | the waits it reaches whose library call takes a timeout (a lock's `acquire`, `Event.wait`, `Queue.get`, `Future.result`, `Popen.wait`, `subprocess.run`), itself or through calls, each with the library call, the call chain, and where the timeout comes from (`timeout.source`: `absent` when the call leaves it out or passes `None` and waits without a limit, `constant` for a literal or a module constant, `parameter` for a parameter of the function as it is on every path, `derived` for a value computed from its parameters or replaced on some path (`if timeout is None: timeout = 5`), `deadline` for a value computed from a local holding a clock reading plus a budget (`deadline = time.monotonic() + timeout`), and `other`, also for a value computed from a constant or a default up the chain), followed up the chain through the parameters it is, with the parameters (`params`), the deadline's name (`deadline`), the value as written (`text`; `default` when it is the default of a parameter the call leaves out), and the call deciding it (`path`, `line`). Through callees, one wait per kind of effect, the one `effects` shows. Opt-in: computed only for `heki inspect`; no rule reads it |
| `changes` | the parameters, `self` attributes, other objects' attributes, module globals, and closure cells it changes, directly or through calls, with the call chain to the change. A parameter that only the search of `purity` finds changed has an empty `what` |
| `retains` | the parameters it stores where they outlive the call |
| `only_reads` | its parameters annotated with a mutable container (`list`, `dict`, `set`), those it and every function it hands them to only read (no change, no store, every call resolved), those whose uses the read-only type (`Sequence`, `Mapping`, `AbstractSet`) allows, those whose name it binds once, and, by parameter it only reads, the kinds of read that reach the object here and in the functions it is handed to (`reads`). These are the function's facts: `heki recommend` also checks that no project subclass of the argument's class changes it in one of those reads, so a parameter listed here is no proof that every override only reads |
| `returns` | whether its result is a new object, a parameter, or state that outlives the call |
| `registered` | each registration that may reach it through a table of callbacks and a lookup by name (`getattr(self, <name>)`), with the parameter bound to the registering object and its class, the condition (`selector` equals the function's name, and `others_open` when the name is not a constant), the sites on the way, and what it changes of that parameter under the context. Advisory: no other fact or report assumes it |
| `raises` | the exception classes it may raise, each with at most four ways out of each kind (`ways`: a `raise` of the project, a call given a value that is no constant, a call given only constants, each kind with one per place it is raised, those no clause may take first, then the shortest. `more` says ways of a kind that may leave the function were left out: ways a callee left out count only where the clauses around its call let the class through). A way is a `raise` statement of the project whose class heki names (`origin` `raise`, with the message the exception is given: `absent`, `constant` for a string literal, or `built`), or a call of a library function the [catalog](configuration.md#ecosystem-knowledge-toolhekiecosystem) lists as raising the class (`origin` `call`, with `on`: `environment`, or `input`, counted only where some value the call is given is not a constant), with the calls from the function to it. An exception a library function raises with no catalog row is not listed. The `except` clauses on the way take a class by its MRO, and a clause that raises the exception again hands it on. `maybe_taken` says a clause heki cannot decide (the clause's class or the raised class is unknown to it) may take it. `open` says it may raise more than it lists: a call heki cannot resolve, a raise of a value of no known class, or a call cycle past its pass limit. Each class also has `before` and `after`: what outlives the call that may change before a raise of it, and past one on the way the call would have gone on (what a raise there skips), each with the parameters by name (`params`), the attributes of `self` (`self_attrs`, at most eight), `globals`, `output` (a warning, a log record, `print`) and `open` (a call heki cannot resolve, more than eight attributes). An effect counts on a side wherever it may run there, a call's effects count through the arguments it binds, and a change of an object the caller made itself is not listed |
| `imports` | the modules it may import when it runs, itself or in the functions its calls run: an `import` statement in a function body, and a call the [catalog](configuration.md#ecosystem-knowledge-toolhekiecosystem) lists as importing a module by name (`importlib.import_module`, `__import__`), each with the shortest call chain. `module` names the module, or the start of its name and `*` where the code fixes only that (`pkg.plugins.*` of `f"pkg.plugins.{name}"`). `param` names the parameter whose value names it instead, which each call decides: a caller passing a string constant names the module, one passing its own parameter hands it on. A module whose name heki cannot tell has neither. `keys` lists the keys of `sys.modules` the import sets, the module's name and each package's above it, top-level first, each but the first also bound as an attribute of the one before it. `by` is the import (`import` for a statement), `at` its place, and `chain` the calls to the function holding it. A `from` import lists the package it names, not a submodule it may load. An import under `if TYPE_CHECKING:` or in a module body, and a call that runs in a worker, are not listed. `more` says it may import more: past 16 modules, or in a call cycle past its pass limit. Not an effect and no reason for `impure`. Opt-in: computed only for `heki inspect` and the language server |
| `slots` | for a method, what the project stores into the containers the attributes of its class's instances hold, by attribute and part (`items` of a list, deque or set, `values` of a dict, or the value under one string-literal key), with the classes stored and the place of each store; no classes when a store adds a value heki gives no class, or more than 3 classes. An annotation naming item types (`list[Any]`) does not hide the stores. Absent for none. Opt-in: computed only for `heki inspect` and `heki recommend` |
| `patches` | the function's own calls of library rows that change state a test or a scope undoes later (`monkeypatch.setattr`, `delitem`, `setenv`, `syspath_prepend`, `chdir`, `context()`), each with the call, its place, what it changes (`target`, and `key` when the call spells it as a string), `undo` (`old-value`: the old value, or its absence, is recorded whatever it was; `if-present`: recorded only when the name is present, so a delete of an absent name with `raising=False` (`raising_false`) records nothing and what code adds under that name afterwards stays; `whole`: the whole container is restored; `scope`: every call on the object the block yields is undone when it exits). Absent for none |
| `purity` | `pure`, `impure` or `unknown`. `because` holds the reasons in the words of an [`effect-boundaries`](contracts/effects.md#a-pure-core) contract with `forbid = ["pure"]`: `net`, `global-state`, `mutates-params`, `reads-environment`, `nondeterminism`, then what heki does not know, `unknown:<library>` and `unresolved-calls`. `evidence` has the call (`call`), its place (`at`) and the call chain (`chain`) to each of them (`target`). `no-body` stands alone, for an abstract function or one only a stub declares. Whatever the verdict, the functions below it whose calls heki cannot resolve, nearest first, each with the call chain to it, and what the verdict assumes |
| `callees` | the project functions its calls run, in the order of the calls, each with the place of the call and `candidates`, how many functions the call may run (1: heki resolved it to that function alone. A call of a method subclasses override lists each of them). Calls heki cannot resolve and library calls are not in it (`purity.unknown_reach`, `effects`) |
| `callers` | who calls it, whether in a loop. For a pytest fixture, also the tests and fixtures pytest calls it for (`fixture`: the name they request, and `by` a `parameter`, a `usefixtures` mark, or an `autouse` fixture in their scope), as pytest looks the names up from each test, the fixtures' too. With `--callers`, transitively |
| `reports` | what `heki check` reports in it. With `--callers`, also above it |
| `contracts` | the contracts that name it, with its roles in them, and the contracts the reports above are of (role `reported`) |

- A name is a dotted name (`pkg.mod.Class.method`, or a suffix such as `Class.method`, or a
  glob), `module:Class.method` (as snapshot keys and contract scopes write it), `path.py:line`, or
  `path.py::name`. An ambiguous or unknown name exits with 2: the error
  says what to do (in JSON, `error.help`. A misspelled name gets the functions whose names look
  like it) and lists the functions to choose from (`error.candidates`, `error.suggestions`,
  `error.methods`, or `error.functions`).
- A file that does not parse or decode is named on stderr by its `invalid-syntax` report, and
  the other files are inspected as without it: the report is not `complete`. A name of a
  function or module of that file exits with 2 (`error.kind` `invalid_syntax`): heki sees none
  of its functions.
- With `-` for the name, the names are read from standard input, one per line, and heki analyzes
  the project once for all of them: the JSON output is an array of the objects, in the order of
  the names, and the text output one section per function. Here a glob names each function it
  matches, in the order of their full names (on the command line, a glob matching several is
  ambiguous). A name that names no single function takes its place in the array as the error
  object it prints alone, the others are still reported, and the exit code is 2. No names give
  an empty array.
- `pure` means that a [`pure` effect boundary](contracts/effects.md#a-pure-core) around the
  function would report nothing: heki found no I/O, no start of a thread, a process or a task, no
  change of an input or of state from before the call, and no read of the environment, the clock
  or a random value, and resolved every call below. The verdict and the boundary are one search.
  Neither reads the guards of a callee, so a function that hands a callee an `io.StringIO` is
  `impure` when the callee opens a file for a path. `effects` leaves that call out.
- Standard-library functions that the
  [catalog](configuration.md#ecosystem-knowledge-toolhekiecosystem) does not list count as having
  no effects, but for those of a module that does I/O. A call of one of these, or of another
  library's function the catalog does not list, leaves the verdict `unknown`
  (`unknown:<library>`), in the function and in every caller it runs in.
- Constructing an object changes no existing one: `changes.class_attrs` marks the writes of an
  object under construction `fresh`, and the text form leaves them out. Such an object is one the
  function allocates and fills, or the `self` of a class's own initialization, written by the
  initializer or by a helper it passes `self` to (`Node(...)` running `_link(self)`).
- A parameter whose default is a module global (`def add(name, seen=_seen)`) is handed that
  global by a call that leaves the parameter out, or that passes an unpacking which may leave it
  out (`add(*args)`): the caller's `changes.globals` lists the global if the function changes the
  parameter, and its `purity` counts the change. The default is the object the global held when
  the `def` ran, so the name stands for that object even if the module binds the global again
  later. A private name in a class body (`seen=__seen` in `class C`) names the global Python
  reads, `_C__seen`, when the class body binds no such name before the `def`. Two definitions of
  the function with different defaults hand none.
- `purity.unknown_reach.entries` lists the functions heki cannot follow among the function and
  its callees (a call it cannot resolve, a call of a library function the catalog does not list,
  or a body only a stub declares), nearest first, at most
  100. `truncated` says there are more. `purity.unknown_at` is the first of them. Both are given
  for an `impure` function too: what it changes may then be incomplete.
- A field the configuration does not compute is `null`, with the setting that computes it.
- Exit code 0 when every function was inspected, 2 otherwise or when a file could not be
  analyzed (the reports are still printed, with `complete: false`).

To see what an edit changed in a function, inspect it before and after the edit and compare
`effects`, `changes`, `retains`, `only_reads`, and `returns`: a new entry is new behavior, and so
is a parameter leaving `only_reads.params`. Fact keys carry no line numbers, so a diff of the two
JSON objects shows only what changed.

## Tests that reach a function (experimental)

`heki inspect NAME --tests` lists the tests pytest collects whose run reaches the function, by
node ID, so that pytest can run only the tests an edit of the function can change. A test reaches
it when its own calls do, or the calls of a fixture pytest calls for it.

```console
$ heki inspect sel.core.changed --tests
tests  6  (reaching sel.core.changed)
  tests/test_alias.py::test_alias
  tests/test_fixture.py::test_uses_fixture  (fixture value, tests/conftest.py:7)
  tests/test_imported.py::TestShared::test_one  (imported from tests/support.py)
  tests/test_inherit.py::TestChild::test_one  (inherited from TestShared)
  tests/test_inherit.py::TestShared::test_one  (imported from tests/support.py)
  tests/test_star.py::TestShared::test_one  (star import of tests.support)
```

With `--output-format json`, an object (an array of them with `-` for the name, as above):

| Field | Content |
| ----- | ------- |
| `schema`, `function` | the format, `tests-preview-1`, and the function's full name |
| `collection_known` | false when the project's pytest settings change what pytest collects or load plugins (`python_files`, `python_classes`, `python_functions`, an `addopts` with `-p`): heki then lists no test |
| `tests` | the tests, each with its node ID (`node_id`), the function it runs and where it is defined (`function`, `path`, `line`), how the test file binds the function or its class (`bound`: `defined`, `import`, or `star-import`, with the module it is imported from or the module of the star import in `bound_from`), the class the test's class inherits the method from (`inherited_from`), and, when the test's own calls do not reach the function, the fixture pytest calls for it whose calls do (`fixture`: `name`, `function`, `path`, `line`) |
| `open` | the node IDs of the other tests whose run makes a call heki does not resolve, or whose class has a base outside the project that may give it fixtures: they may reach the function too. The text form names the first 10 |

- The tests are those pytest collects from the test files (`test_*.py`, `*_test.py`): each
  function `test*`, and each method `test*` of a class `Test*` without `__init__`, not abstract,
  or of a subclass of `unittest.TestCase`, those its bases define included. A class or function the file
  imports or a star import binds is collected there too, unless the settings say
  `collect_imported_tests = false`. `__test__ = False` in a module, a class,
  or on a function leaves them out, and `__test__ = True` collects a class of any name.
- The fixtures pytest calls for a test are those `--callers` follows: its parameters, its
  `usefixtures` marks (also a mark bound to a name, `requires_db =
  pytest.mark.usefixtures("db")`, in the module or imported) and those of its classes and module, and the autouse fixtures in
  its scope, each looked up from the test as pytest does, then the fixtures they request.
- A parametrized test is listed once: its node ID runs every parameter set.
- A call heki does not resolve reaches nothing. Run the `open` tests too when the list must be
  complete. Neither list names a `@staticmethod` test that reaches the function only through a
  fixture, or, with `collect_imported_tests = false`, a test bound to another name of its module
  (`test_alias = helper`).
- A flag set on a method in its class body (`test_x.__test__ = False`) is not read: the method is
  listed.

## Facts of every function for project tests (experimental)

`heki inspect --project` writes what heki knows of every function, method, lambda, and module body
as JSON Lines, for project tests that check what no contract states: [Project checks over heki
facts](contracts/project-checks.md) lists the fields and shows such a test.

## Ask a model: `heki check --generate-prompt` (experimental)

To ask a model in a chat that cannot read the repository, print a prompt that holds what it
needs and paste it there:

```console
$ heki check --generate-prompt
$ heki check app/ --generate-prompt "Why is load_user reported, and where does the fix go?"
$ heki check --generate-prompt --output-format json
$ heki check --output-format-json-schema generate-prompt
```

| Section | Content |
| ------- | ------- |
| Question | the question, when one is given |
| Configuration | the project root, the configuration file, the target version, the source roots (with the packages of flat workspace members), the rule selection in effect (`select`, `extend-select`, `ignore`, `per-file-ignores`, `lint.heuristic`, `fail-on`), the baseline, and the declared contracts as TOML |
| Rules that apply | each rule the run applies: its code, name, certainty, activation, and the first paragraph of its "What a report states" |
| Diagnostics | the diagnostics of the run in the `concise` form (with a baseline, the reports it does not allow), up to 16 KiB of lines, with a note counting the rest, and the files heki could not analyze |
| How to answer | fix at the root cause, do not suppress, never weaken a contract or grow a baseline to pass, check `heuristic` reports, rely on proven fixes only, how a contract is written (a thin wall, old violations in a baseline), and what the answer holds |

- A word after the option is the question: put the paths before it.
- The prompt comes from the analysis `heki check` runs with the same options and configuration.
  The command writes no file and exits with 0 once the prompt is printed, also when a file could
  not be analyzed. A configuration error exits with 2, as for `heki check`.
- It cannot be combined with `--fix`, `--diff`, `--watch`, or `--update-baseline`.
- `--output-format json` prints the same content as one object, and
  `--output-format-json-schema generate-prompt` prints its JSON Schema. Its `version` changes
  when a field is removed or changes meaning. Every other output format prints the Markdown
  prompt.
- Copy the prompt with `| pbcopy`, `| xclip -selection clipboard`, or `| clip.exe`.

## Agent Skill (experimental)

The repository publishes an [Agent Skill](https://agentskills.io/specification) at
[`skills/heki/`](https://github.com/koxudaxi/heki/tree/main/skills/heki) for skills-compatible
coding agents. It is the check of this page at the end of a change, short enough to read each time
it runs: `heki check` once on the whole project before finishing, the `related` lines and the
`help` to find the root cause, what a `heuristic` report rests on, only the fixes heki proves
safe, and the configuration and the baseline as the maintainers' definition of done, with what to
do when a wall stops the task. `--touched`, `heki inspect`, `heki rule <CODE>`, and
`--output-format json` are for when a task calls for them. Its `SKILL.md`
links this page, and its `references/` hold the output fields, what to do when a command does
not behave as expected, a playbook for adopting heki in a repository, the protocol for drafting
and changing contracts, with the steps from the rules in `AGENTS.md` to contracts, and an upkeep
pass of the walls. The pass runs only when a person asks
for it. It removes contract entries and baseline entries that are proved unused, edits no Python
file, and ends `clean`, `changed`, or `blocked`.

The skill is experimental: its wording, when agents load it, and the install commands can change
as the agents evolve.

### Install the skill

heki installs the skill it was built with, which describes its own commands and output:

```console
$ heki skill install --agent claude-code
$ heki skill install --agent codex --scope user
```

- `--agent claude-code` writes `.claude/skills/heki/`, `--agent codex` writes
  `.agents/skills/heki/`.
- `--scope project` (the default) writes under the working directory, `--scope user` under the
  home directory, for every project.
- A skill already there is replaced only with `--overwrite`. The command is experimental.

Without heki installed, or to follow the repository instead:

| Agent | Command |
| ----- | ------- |
| Claude Code | `claude plugin marketplace add koxudaxi/heki`, then `claude plugin install heki@heki` |
| Codex | `gh skill install koxudaxi/heki heki --agent codex` |
| Other agents, with the GitHub CLI | `gh skill install koxudaxi/heki heki --agent <agent>` (`gh skill install --help` lists the agents) |
| Other agents, with the Agent Skills CLI | `npx skills add koxudaxi/heki` |

- The Claude Code marketplace in `.claude-plugin/marketplace.json` points at the same
  `skills/heki/` directory: the repository holds one copy of the skill.
- `gh skill install` installs the skill of the latest release, at project scope. Add
  `--scope user` to install it for every project.
- An agent runs the skill when its description matches the task. Claude Code also runs it as a
  slash command, and Codex through `/skills` or a `$heki` mention.

Without these tools, copy the directory where the agent reads skills:

| Agent | Project | Every project |
| ----- | ------- | ------------- |
| Claude Code | `.claude/skills/heki/` | `~/.claude/skills/heki/` |
| Codex | `.agents/skills/heki/` | `~/.agents/skills/heki/` |

```console
$ mkdir -p .agents/skills
$ curl -sL https://github.com/koxudaxi/heki/archive/refs/heads/main.tar.gz \
    | tar -xz -C .agents/skills --strip-components=2 heki-main/skills/heki
```

Other skills-compatible agents read the same directory format: see the agent's documentation for
where it reads skills.

## Use the LSP server

Agents that talk LSP (for example through an editor or an MCP bridge) can start `heki server`
and use its diagnostics, related information, and code actions directly, as editors do. See
[Editors (LSP)](lsp.md).

## Documentation for models

| File | Content |
| ---- | ------- |
| [llms.txt](llms.txt) | an index of every page, with a one-line description |
| [llms-full.txt](llms-full.txt) | the full text of every page for users and the rule catalog (each rule's page stays at its URL, and `heki rule <CODE> --full` prints it) |
