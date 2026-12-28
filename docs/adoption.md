# Adopting heki in a Code Base

An existing code base usually has findings you cannot fix at once. Start with the workflow of
[Continuous integration](#continuous-integration): it fails a pull request only on what it adds. Two
commands, run in the project root, then show today's findings, record them and add walls
([Set up a repository](getting-started.md#set-up-a-repository-heki-init)):

1. `uvx heki check` runs the default rules, with no configuration.
2. `uvx heki init --contracts high` writes `heki.toml` with at most three contracts the code
   keeps today, [import walls](recommend.md#import-walls) first, plus a
   [Ratchet baseline](#ratchet-baselines) of today's findings, so that heki fails only on new ones.
   Run `heki recommend --all` to inspect the other candidates (or pass `--contracts all` to
   enable the ready ones too).

Look over `heki.toml` before you commit it. Each contract is a decision once you keep it, and a change
that breaks one fails the run. The [starter recipes](#starter-recipes) below are the common setups
as blocks to copy. The rest of this page goes further:

1. Run heki in [pre-commit](#pre-commit).
2. [Roll out more rules](#rolling-out-rules): contracts for your shared state, and the opt-in
   rules where they matter.
3. For a library, save [effect snapshots](#effect-snapshots-mut103) of its public functions.

To have a coding agent do this, ask it to adopt heki: the [Agent Skill](coding-agents.md#agent-skill-experimental)
carries a playbook that runs the two commands, shows you the walls `heki init` would enable before
it writes them, adds a `CODEOWNERS` line, the hook and the CI job, and runs the whole project
before it finishes.

## Starter recipes

Each recipe is one change to copy, with the version pinned: an upgrade is then a change of the
pins, reviewed like any other (`pre-commit autoupdate` moves `rev`). Replace `app` with your
package.

### Add heki to an existing project in one pull request

Commit the workflow of [Continuous integration](#continuous-integration). It needs no configuration,
and old findings do not fail it.

To keep the walls the code has today too, run `heki init`, which writes the workflow with them
(`--ci github`). Its baseline of today's findings lets the pre-commit hook pass on them:

```console
$ uvx heki==0.43.1 init --contracts high --ci github
```

Look over `heki.toml`, then commit the files `heki init` wrote with the hook:

```yaml
# .pre-commit-config.yaml
repos:
  - repo: https://github.com/koxudaxi/heki-pre-commit
    rev: v0.43.1
    hooks:
      - id: heki   # heki check --touched on the staged files
```

The hook fails on new exact errors and on a change that breaks a wall. The workflow looks at the
changed code, so it passes a wall crossing that a change causes in an import it leaves alone. The
action with `since: none` checks the whole project and catches it: with a baseline, the workflow
`heki init` writes has that step too.

### An async web or database service

`EFF101` (a blocking call that holds up the event loop), `EFF102` (a new HTTP or database
client on every iteration of a loop), `EFF103` (a query on every iteration of a loop), and
`EFF109` (a lock taken again while it is held) are exact and run by default.
Add the checks that fit the service:

```toml
# pyproject.toml
[tool.heki.lint]
extend-select = [
  "EFF105",  # blocking file I/O reached from an async def
  "EFF106",  # an await or network I/O while a threading lock or a transaction is held
  "EFF107",  # an asyncio task bound to a name and then lost
]
```

| Rule | Certainty | Add it when the service |
| ---- | --------- | ----------------------- |
| [`EFF105`](rules/async-blocking-fs.md) | exact | reads or writes files, templates, or static assets in `async def` handlers |
| [`EFF106`](rules/lock-or-tx-held-across-io.md) | heuristic | holds a `threading` lock or a database transaction around network I/O or an `await` |
| [`EFF107`](rules/unretained-async-task.md) | heuristic | starts background work with `asyncio.create_task` |
| [`EFF110`](rules/exclusive-object-fanout.md) | heuristic, experimental | shares a connection, a stream, or a WebSocket between tasks started with `asyncio.gather` or a task group |
| [`EFF115`](rules/async-def-as-sync-callback.md) | heuristic, experimental | hands `async def` functions to threads, executors, or signal handlers |
| [`EFF117`](rules/unlocked-write-of-guarded-state.md) | heuristic | changes state its threads share without the lock its other writers hold |

Their reports can be wrong about the code: they are printed, and fail the run only with
`fail-on = "warning"`. A [contract](contracts/index.md)'s own reports fail it unless the table
sets `fail = false`, and `fail = ["IMP101"]` in `[tool.heki.lint]` makes the reports of the rules it lists fail it. Before adding a rule, [`heki recommend`](recommend.md) counts the reports
it would add on your code ("Rules to turn on"). `relax-async-in-tests`, on by default,
leaves `EFF101`, `EFF105`, and `EFF106` out of test code.

Two contracts keep the rest of the service in line: handlers that never block, and database
writes that only the repository layer makes. Their reports fail the run, as every contract's do.

```toml
# heki.toml
[[effect-boundaries]]
name = "handlers-do-not-block"
scopes = ["app.web.*"]
forbid = ["blocking"]
message = "await an async client, or move the call to app.repo and run it in a thread"

[[call-owners]]
name = "db-writes-in-repo"
targets = ["app.db.Session.add", "app.db.Session.commit"]
allowed-callers = ["app.repo.*"]
message = "write through a function of app.repo"
```

The first reports a `time.sleep` two calls below an `async def` in `app.web` (`EFF201`). The
second reports a handler that calls `session.add` or `session.commit` itself (`MUT204`). Use
`write-owners` instead when the rule is about a field, not a call:
[State Ownership](ownership.md#which-contract-do-i-need).

### A layered application

Keep the domain free of the web and infrastructure layers, and keep a shared settings object
from being changed in place:

```toml
# heki.toml
[[import-boundaries]]
name = "domain-is-a-leaf"
importers = ["app.domain.*"]
forbid-imports = ["app.web.*", "app.infra.*"]
message = "pass what the domain needs in as an argument"

[[readonly-returns]]
name = "shared-settings"
producers = ["app.settings.get_settings"]
deep = true
```

A module of `app.domain` that imports `app.infra` is reported as `IMP201`, and a view that
assigns to `get_settings().debug` or appends to `get_settings().hosts` as `MUT202`. See
[Imports](imports.md#architecture-import-boundaries) and
[State Ownership](ownership.md#which-contract-do-i-need).

When every package has its place in one order, one table with `layers` lists them from top to
bottom in place of a wall for each ([Layers](contracts/imports.md#layers)).

When the project crosses a new wall today, record those imports in the baseline, so that only a new
one fails: `heki check --update-baseline --record-contract domain-is-a-leaf` with a baseline in the
configuration, `heki check --baseline heki-baseline.toml --update-baseline` for a first one
([Ratchet baselines](#ratchet-baselines)). To let test modules inside the package import what a wall
keeps apart, name them in its `exclude` (`"app.tests.*"`).

### Walls for a team or a coding agent

`heki init --contracts high` enables the import walls the package structure already keeps, at most
three ([Import walls](recommend.md#import-walls)): a package only the top of the program imports, a
layer the rest builds on, private modules that stay inside their packages, or test code the program
never imports. In a project that checks its imports with import-linter or tach, it converts those
contracts too ([From import-linter](contracts/migrating.md#from-import-linter),
[From tach](contracts/migrating.md#from-tach)). With fewer than three walls and converted contracts
that hold, it adds one contract that keeps the writes of a shared public attribute in the module that
writes it today. Declare the rest of the architecture as contracts, whose reports fail the run, and
give the file an owner, so that a wall moves only in a reviewed change. To fail on a new suppression
comment of any tool, as `heki init` sets it up for a coding agent, replace the `inline-suppressions`
line that it wrote under `[lint]` with `[lint.inline-suppressions]` (keeping both is a duplicate TOML
key), where the reports can have a message of your own:

```toml
# heki.toml
baseline = "heki-baseline.toml"

[lint.inline-suppressions]
deny = "all"   # every suppression comment, heki's and other tools', is a report
message = "fix the code, or ask a maintainer to allow the comment"

[[write-owners]]
name = "order-store"
targets = ["app.models.Order.items"]
allowed-writers = ["app.store.*"]
message = "change Order.items through app.store"

[[effect-boundaries]]
name = "pure-domain"
scopes = ["app.domain.*"]
forbid = ["blocking"]

[[import-boundaries]]
name = "domain-without-web"
importers = ["app.domain.*"]
forbid-imports = ["app.web.*"]
```

```text
# .github/CODEOWNERS
/heki.toml           @your-org/maintainers
/heki-baseline.toml  @your-org/maintainers
/.github/CODEOWNERS  @your-org/maintainers
```

- heki reads the first of `heki.toml`, `.heki.toml`, and `pyproject.toml` it finds at the
  project root, without merging them: move every `[tool.heki]` setting into `heki.toml`.
- A contract's reports fail the run unless it sets `fail = false`, and leave every other warning
  and heuristic report advisory. `fail-on = "warning"` would fail on all of them, which a project
  that wants that can still set. Record today's findings in the baseline once the walls are in
  (`uvx heki==0.43.1 check --update-baseline`, after `heki init --no-baseline`), so that only new
  ones fail. A baseline refuses new findings once it exists: a wall added later records its old
  violations with `--record-contract` and its name, as [Ratchet baselines](#ratchet-baselines)
  shows.
- The `message` is the help of every report of the contract: write it as an instruction.
- A baseline does not stop a new `# heki: ignore[...]`, `# noqa`, or `# type: ignore` from hiding
  a report. The `lint.inline-suppressions` table above makes a new suppression comment fail the run, a
  linter's, a type checker's, or coverage's as well as heki's, except where its `allow` tables
  allow it ([Denying inline suppressions](configuration.md#denying-inline-suppressions)). The
  baseline records the comments the code has today, by their text and scope, so a comment that
  takes the place of a recorded one with the same text in the same function passes. The
  `--report-suppressed` files of the pull request and its base show the heki reports such a
  comment hides ([Auditing inline suppressions](#auditing-inline-suppressions)). What a linter's
  or a type checker's comment hides is no heki report, so review such a comment that moved in the
  diff. `CODEOWNERS` covers the
  contract and baseline files, and so the comments the walls allow.
- For Claude Code, add the [Stop hook](coding-agents.md#a-stop-hook-for-claude-code) with
  `heki init --hook claude-code`: it runs `heki check`, with the baseline `heki.toml` names, when
  the agent is about to end its turn, and sends a failing report back to it.

[Contracts](contracts/index.md) has every key, and
[Coding Agents](coding-agents.md#architecture-rules-with-agents) the instructions for the agent.
[The whole setup, end to end](coding-agents.md#the-whole-setup-end-to-end) adds the GitHub Actions
workflow that compares a pull request with its base branch, the Stop hook, and the skill.

### Stop new calls of a legacy API

A coding agent copies the calls it sees in the code around it. To retire an API, let no function call
it, name the replacement in the message, and record the calls that exist today in the baseline:

```toml
# heki.toml
baseline = "heki-baseline.toml"

[[call-owners]]
targets = ["app.legacy.fetch_user", "datetime.datetime.utcnow"]
targets-call-each-other = "report"
message = "call app.users.get_user instead, and datetime.now(timezone.utc) for the time"
```

```console
$ uvx heki==0.43.1 check --update-baseline   # record the calls that exist today
```

- Without `allowed-callers`, no function may call the targets. A target can be a function of the
  project or of a library.
- `targets-call-each-other = "report"` treats the targets as separate APIs, so a new call of one from
  inside another is reported too. By default the targets of one contract may call each other.
- The `message` is the help of every report. Name the replacement, so that the agent writes it
  instead.
- A new call fails the run. `fail = false` would keep the contract advisory.
- The baseline records each function that calls a target today. A baseline refuses new findings
  once it exists: when `heki init` wrote one, record the calls into it with
  `--update-baseline --record-contract` and the contract's name, which `heki inspect --contracts`
  shows for a contract without `name`. A new call fails `heki check`, also one more call in a
  function the baseline holds. Removing an old
  call passes, and the next `--update-baseline` shrinks the entry. Set
  [`baseline-exact`](#exact-baselines) to make that update required.
- A call in a module body counts. A function handed on without a call (`{"user": fetch_user}`)
  counts only with `references = "calls"`.

## Ratchet baselines

A Ratchet baseline records the findings you have today and fails only on new ones:

```console
$ heki check --baseline heki-baseline.toml --update-baseline   # record today's findings
$ heki check --baseline heki-baseline.toml                     # fail on regressions only
```

Set `baseline = "heki-baseline.toml"` in the [configuration](configuration.md#top-level-settings)
to use it without the flag, also in `--watch` and the language server. A run without regressions
counts the reports the baseline holds back: its first line, which says what the run checked,
ends with `no reports besides the 3 recorded in heki-baseline.toml.` `heki check --no-baseline`
leaves every baseline out and shows those reports too.

Entries are keyed by file, function, rule, and target, not by line number, so unrelated edits and
reformatting do not break the baseline ([import cycle groups](#import-cycle-groups) are keyed by
their modules):

```toml
# heki Ratchet baseline: counts may only shrink (`heki check --update-baseline`).
version = 8
entries = [
  { rule_code = "EFF101", path = "app/api.py", qualname = "get_user", target = "requests.get" },
  { rule_code = "EFF101", path = "app/jobs.py", qualname = "refresh", target = "time.sleep", count = 2, heuristic = 1 },
  { rule_code = "MUT204", path = "app/views.py", qualname = "checkout", target = "app.db.Session.commit", contracts = ["commits"] },
]
```

One entry takes one line, and `count = 1` and `heuristic = 0` are left out. Version 3 and 4 files
write each entry as a `[[entries]]` table with every key, and are read the same way.

A `MUT101` or `MUT111` entry names the cached property (`Settings.config`) where other entries
name the function, so the functions of one file that change what a property cached, or read it
after such a change, share the entries of the property.

An entry of a contract rule names, in `contracts`, the contracts its reports are of, each by its
`name` ([a contract without one is named by its subject](contracts/index.md#naming-a-contract)).
A file an older heki wrote names a contract without `name` by its position among the contracts
of its kind (from 1). The kind is the rule's: `call-owners` for `MUT204` (`heki rule --all
--output-format json` gives each rule's `contract_kind`). The names are no part of the key.

The target of a contract rule's entry is what the code reaches, as heki names it, not the
contract's spelling: the member a write or read reaches (`app.models.Order._items`), the
function a call runs, the effect an effect boundary forbids (`reads-environment`), or the module
an import loads. So splitting a contract in two, merging two, reordering their targets, spelling
a target another way (a glob, a table, or the short name of a class), or renaming a contract
never makes an entry fail while the contracts find the same sites, and the next
`--update-baseline` writes the new names. A report that stands for several members, such as a
call of a helper that writes two attributes, has an entry for each. A site that may reach either
of several, such as a write through a parameter typed `Local | Remote`, has one entry naming them
all, joined by `|`, also where each is the target of another contract. A site making several
accesses, such as the call of a helper that stores two entries of the object it is handed, or
`vars(obj).update(a=1, b=2)`, has an entry for each name it writes or reads. Contracts of one kind
that report the same site give one report, which names each of them in `contracts`, and the site
counts once. Sites that different contracts find behind one call of a helper each count.

A file before version 8 keys a contract report by the target its contract spells, and an
`EFF201` target there starts with the name of the effect boundary. It keeps matching in its own
terms, and [`heki baseline upgrade`](#after-upgrading-heki) rewrites it as version 8. Files before
version 7 name no contracts.
An entry whose target is `*` (a name computed at run time, or a module heki cannot name) may be
of any contract of its kind and names none, so adding or renaming a contract never rewrites it.
Such an entry that an older release wrote with `contracts` still matches, and the next write
leaves the list out.

The recorded set can only shrink:

| Situation | `heki check` | `heki check --update-baseline` |
| --------- | ------------ | ------------------------------ |
| No baseline file yet | an error (exit code 2) | records today's findings |
| A finding was fixed | a note that the entry can shrink. With [`report-unused-suppressions`](configuration.md#unused-suppressions), an entry that matches nothing is an error (exit code 1). With [`baseline-exact`](#exact-baselines), every entry that can shrink is | records the smaller entry |
| An entry grew, a recorded heuristic report is exact now, or a new finding appeared | reports it, with a note on the allowed and found counts (exit code 1 for an error, and for a warning with [`fail-on = "warning"`](configuration.md#rule-selection-toolhekilint)) | reports it the same way and leaves the file as it is (exit code 1), unless `--accept-moves` or `--record-contract` records it as the paragraphs below show |
| A recorded exact report is heuristic now | a note that the entry can shrink. An error with [`baseline-exact`](#exact-baselines) | records it as heuristic |
| A file does not parse or decode | reports it (`invalid-syntax`, exit code 1 unless an entry holds it) and the other files' findings | records its report in a new baseline. In an existing one, a report no entry holds is a new finding, reported the same way, and the baseline is left as it is (exit code 1). With an entry that holds the report, keeps the file's other entries and the groups of its module, which a run that reads the file decides again |
| A file cannot be read | reports the error and the other files' findings (exit code 2). A run over given files fails only on an error in one of them | writes nothing, so the entries of that file are not lost (exit code 2) |

A change that only moves recorded sites, such as a renamed function or a module moved to another
package, fails like a new finding in the new place. A maintainer who has reviewed the change
records it with `heki check --update-baseline --accept-moves`. An entry that now matches fewer
sites gives them to new findings of the same rule and target, one site for one. The entry's group
and reason go with the sites, and a `moved:` line names each pair. A finding takes sites from the
entries of one group only: that of the entry that already holds its function, if one does. A new
finding that no entry can give a site to still refuses the update. A pair does not prove that a site is the same code:
it keeps the count of each rule and target from growing, and the `moved:` lines are what to
review.

A new contract finds the old violations of the code it walls off. Record them with
`heki check --update-baseline --record-contract <name>`, with the option once for each new
contract. The update records the findings of the named contracts, refuses every other new finding,
and prints a line for each entry it adds:

```text
recorded: shop/web/admin.py::reopen MUT201 `shop.models.Order.status` (1 site(s)) of `order-status`
```

A contract the baseline has an entry of is not a new one, so the option adds nothing for it: a new
violation refuses the update as before. An entry that does not name its contract (one with the target
`*`, or one of an older baseline version) may be of any contract of its kind, so the option adds
nothing for those either. When you edit such a contract and it finds more in the old code, add
`--since`:

```console
$ heki check --since origin/main --update-baseline --record-contract order-status
```

This records what the code of `origin/main` has under the contract as you edited it, and refuses
what your change adds. A contract that had no violation until now has no entry, and heki cannot
tell it from a new one: read the `recorded:` lines before you commit the baseline.

Fix any other new finding. Deleting the baseline to record it again would record every finding
the tree has at that moment, the regression among them, and drop the reasons of its groups.

When heki resolves a call, read, write, or import it could not resolve before, the site moves from
the strict-mode code of its contract to the code of a resolved violation (`MUT207` to `MUT204`,
`MUT206` to `MUT203`, `MUT205` to `MUT201`, `IMP202` to `IMP201`), and back when it no longer can.
An entry of either code holds the reports of the other in the same function when the unresolved
report names the resolved target or its last name (`save` for `pkg.store.Store.save`), as far as
the entry allows more than its own reports, so a release that resolves more keeps the baseline
green. A report past what the entries of the pair allow, of another target, or in another
function is still a regression, and `--update-baseline` records each report under its own code.

A contract with [`baseline = "never"`](contracts/governance.md#keeping-a-contract-out-of-the-baseline)
keeps its reports out of the baseline: `--update-baseline` writes no entry for them, and an entry
that holds only them is a configuration error.

A run over part of the project (`heki check pkg_a --baseline heki-baseline.toml`) compares and
updates only the entries of the files below its paths: the entries of the other files stay as
they are, since the run did not analyze them. A baseline written before version 3 is updated
whole first, and so is a file of version 5, 6, or 7 when the run keeps entries of `MUT101`,
`MUT111`, or a contract rule other than `MUT202` (or it is upgraded with `heki baseline
upgrade`): those kept entries could not take the keys of the version it is written as.
`--update-baseline` takes directories: a file given to `heki check` selects what is
shown, and a baseline records every report of what a run covers.

A run that leaves a rule off (not selected, `per-file-ignores`) updates only the entries of the rules it ran:
`heki check --select OPT101 --update-baseline` keeps the `EFF101` entries as they are, and updates
those of the declared contracts, which `--select` does not turn off. It also keeps the entries of
bare `# noqa` comments that count only where they hide a report
([`inline-suppressions`](configuration.md#denying-inline-suppressions)): such an entry does not name
the rule, so only a run with every rule of the configuration updates it. Of an entry
of the other code of a family, it keeps what the reports of the run did not take.
[`--fix` and `--diff`](fixes.md#fix-commands) rewrite only what a check shows: a report the
baseline holds is not fixed.

### After upgrading heki

A release can key a report another way than the one before: a class statement's code is owned by
the class, not by `<module>`, or a rule finds sites it did not find. The baseline then fails on
code nobody touched. Right after raising the pinned heki version, on unchanged code, run once
(after a minor release, for example):

```console
$ heki baseline upgrade
Upgraded Ratchet baseline heki-baseline.toml to 0.14.2 (1516 entries).

  re-keyed, function changed:  MUT204   6
  recorded, new report:        MUT204  38
  count changed:               MUT204   1
  removed, matched no report:  MUT203   1  MUT204  10

The recorded reports are in group `heki-0.14.2`: review them, and fix or keep them as other entries.
```

The command reads the baseline named by `baseline` (or `--baseline`), takes the analysis options
of `heki check`, and the paths of `heki check` (the whole project by default). A project that
checks part of its tree, such as `heki check src`, upgrades with the same paths
(`heki baseline upgrade src`). Paths that leave out the file of an entry, or a module of a group
entry, are an error, because the upgrade would stamp the new release on entries it never saw.
So is a rule selection that leaves out the rule of an entry: `--select`, `--ignore` or
`--no-heuristic` that runs fewer rules than the configuration does is an error that names the
entries, because the upgrade would remove them as matching no report. A `--select` that keeps
every rule the entries name, or `--extend-select`, upgrades. An entry of a bare `# noqa` that counts
only where it hides a report names no rule and needs them all. An entry of a rule the
configuration itself turns off (`select`, `per-file-ignores`, `lint.heuristic`), and one of a
rule heki no longer has, are removed as before.
For the same reason, an entry that holds reports of a file that does not parse or decode is an error: an entry
of that file other than the one of its `invalid-syntax` report, or a group with its module.
Repair the file, then run the upgrade. It does three things:

- An entry that matched no report and one new report in the same file that differ in only one
  part of the key (the function, or the target) are the same site: the entry is written under the
  new key and keeps its group and reason. A pair that is not one entry for one report is not
  paired. An entry whose target the configuration writes another way now moves to the new
  target in the same way, even beside other such entries of the function. These are an
  `EFF201` entry an older heki wrote for an effect boundary without a name
  ([Contracts without a name](contracts/migrating.md#contracts-without-a-name)), and the entry
  of a target written `pkg.*:NAME`. A contract entry naming members joined by `|` (a site that
  may reach either) moves to every new report of its function and code that names one of its
  members, and a new report that joins the members of several entries takes them all: a release
  that joins the members of a site another way turns one entry into several, or several into
  one, each with its group and reason. This holds when entries name every member of the new
  reports, and for each member allow the sites of the new reports naming it beyond the sites
  they still match.
- The other new reports (a report with no entry, more sites than an entry allows, or an exact
  report where the entry recorded a heuristic one) are recorded in the group `heki-<version>`,
  with the reason `recorded by the upgrade from heki <old> to <new>` (`to heki <new>` when the
  baseline names no writer). They are visible in review,
  and they satisfy `baseline-reasons = "required"`.
- An entry that matches no report is removed, and an entry that holds more than is found shrinks,
  as `--update-baseline` does.

`--output-format json` prints each change with its cause on stdout (schema
[baseline-upgrade-1](schemas/baseline-upgrade-1.json)). The baseline is written as version 8, with
`written-by` and the contracts of each entry. An entry of a file before version 8 moves to the
keys version 8 gives the reports it held (`re-keyed`), with its group and reason. When the baseline was written by this heki or a newer one, the command refuses
(exit code 2, `there is nothing to upgrade`): run it once per release, before the baseline is
written again. New findings after that are recorded as [above](#ratchet-baselines): moves with
`--accept-moves`, a new contract with `--record-contract`.

### Counting the entries

`heki baseline summary` counts what a baseline allows, per rule and per contract, with the exact
and the heuristic sites apart. It reads the file named on the command line, or the `baseline` of
the configuration, and analyzes no code:

```console
$ heki baseline summary
Ratchet baseline heki-baseline.toml (version 8): 3 entry(ies), 4 site(s), 3 exact, 1 heuristic

Rule                          Entries  Sites  Exact  Heuristic
EFF101  async-blocking-call         2      3      2          1
MUT204  call-owner-violation        1      1      1          0

Contract                      Entries  Sites  Exact  Heuristic
call-owners  `commits`              1      1      1          0
```

A ratchet per rule or per contract, such as a CI step that fails when a count grows, reads
`--output-format json` (schema [baseline-summary-2](schemas/baseline-summary-2.json)):

```json
{
  "version": 2,
  "baseline": "heki-baseline.toml",
  "baseline_version": 7,
  "total": {"entries": 3, "sites": 4, "exact": 3, "heuristic": 1},
  "rules": [
    {"rule_code": "EFF101", "contract_kind": null, "entries": 2, "sites": 3, "exact": 2, "heuristic": 1},
    {"rule_code": "MUT204", "contract_kind": "call-owners", "entries": 1, "sites": 1, "exact": 1, "heuristic": 0}
  ],
  "contracts": [
    {"kind": "call-owners", "name": "commits", "entries": 1, "sites": 1, "exact": 1, "heuristic": 0,
     "rules": [{"rule_code": "MUT204", "contract_kind": "call-owners", "entries": 1, "sites": 1, "exact": 1, "heuristic": 0}]}
  ]
}
```

- `total`, and each row of `rules` and `contracts`, count `entries` and the `sites` they allow:
  `exact` plus `heuristic` is `sites`. `written_by` is the release that wrote the file, left out
  when it does not say.
- `rules` has a row per rule code, with the `contract_kind` of a contract rule (`null` for the
  others).
- `contracts` has a row per contract the entries name, by `kind` and `name`, or `position` for a
  contract an older heki named by its position, with its rows per rule. An entry of two contracts counts in each.
  A row with `"any_contract": true` counts the entries of the kind whose target is `*`, which
  may be of any of its contracts (`any contract` in the text). A row with neither `name` nor
  `position` nor `any_contract` counts the entries of the kind that name no contract, those of a
  file before version 7, and the command notes it on stderr.
- A file before version 3 is refused (exit code 2): it does not record which sites are
  heuristic.

### Exact baselines

By default an entry that allows more than the run found only gets a note, so a fixed finding
stays allowed until someone runs `--update-baseline`. To make the baseline hold exactly today's
findings, set `baseline-exact`:

```toml
[tool.heki.lint]
baseline-exact = true
```

```console
$ heki check
error: baseline entry app/x.py::f MUT204 `app.db.Session.commit` can shrink 2 -> 1 (`--update-baseline`)
```

- Every entry that can shrink is an error (exit code 1): a smaller count, a recorded exact
  report that is heuristic now, an [import cycle group](#import-cycle-groups) that lost modules,
  and an entry that matched no report, as with
  [`report-unused-suppressions`](configuration.md#unused-suppressions).
- An entry is judged as an unused one is: when the run checked its files and its rule ran on
  each. An entry of a rule the run left off (not selected, `per-file-ignores`) keeps its
  note. A run over part of the project judges the
  entries of the files below its paths, and `--touched` the entries in view.
- A heuristic report that the run withholds (without `--heuristic`, one of a default rule or of a
  rule that `ALL` or a prefix selects) counts for its entry, so an entry it fills cannot shrink,
  and `--update-baseline` keeps it. The update records no withheld report that has no entry.

### Reasons for entries

A baseline that shrinks over time can say why each part of it is still there. Give it
`version = 4` (or 5), declare `[[groups]]` with a `name` and a `reason`, and put an entry in one with
`group`:

```toml
version = 4

[[groups]]
name = "legacy-sleeps"
reason = "Predates the async rule; shrink only."

[[entries]]
path = "app/jobs.py"
qualname = "refresh"
rule_code = "EFF101"
target = "time.sleep"
count = 2
heuristic = 1
group = "legacy-sleeps"
```

- Groups are no part of a key or a count: an entry in a group allows what it allows without one.
- `--update-baseline` keeps the group of every entry it keeps, also of an entry that shrinks,
  and of the [import cycle groups](#import-cycle-groups) an entry shrinks or splits to (when all
  the entries holding one name the same group). It never puts a new entry in a group, and drops
  a group left without entries. A version 4 file stays version 4 only while it has a group, and
  becomes version 3 otherwise. A version 5, 6, 7, or 8 file is written as version 8.
- With `baseline-reasons = "required"`, every entry in no group is an error (exit code 1):

  ```toml
  [tool.heki.lint]
  baseline-reasons = "required"
  ```

  ```console
  $ heki check
  error: baseline entry app/api.py::get_user EFF101 `requests.get` is in no group (`lint.baseline-reasons = "required"`)
  ```

  Every run that compares with the baseline judges every entry, whatever its paths:
  `--update-baseline` writes the entries it records in no group, for you to give them one.
- A reason may not be blank, a group name is declared once, an entry names a declared group,
  and a file of an earlier version has no groups: each is an error (exit code 2). heki 0.12.0
  and earlier cannot read version 4.

### What an entry allows

Each entry counts violation sites, not reports (`sites` in JSON output):

- a contract report at the caller of a private helper stands for every write, read, or call
  inside the helper.
- an effect boundary report stands for every forbidden call or write its scope function reaches.

So a second violation behind a recorded report is a regression too.

`heuristic` says how many of the sites were [heuristic](precision.md) reports, and is left out
when none were. A heuristic report states the weaker claim of the same premises as an exact one,
so an entry allows the claims it recorded and no stronger one: a run regresses when it finds more
sites than `count`, or more exact sites than `count` less `heuristic`. In the example, `refresh`
may have two reports of `EFF101` at `time.sleep`, and one of them may be exact. A recorded
heuristic report that heki proves after a change of the code, or after an upgrade in which heki
proves more, is a regression once: fix it, or record the baseline anew. An exact report that turns
heuristic passes, and `--update-baseline` records it as heuristic. A rule with two tiers keys both
in the same entry: `EFF101` and `EFF103` key a report by the last call of the shortest call chain
to the blocking call or the query, also where the exact report names the call every
implementation runs (a file of version 2 keys it by the call the exact report names).

Older files keep their meaning until `--update-baseline` rewrites them with `version = 3`, which
heki 0.5.0 and earlier cannot read:

- A baseline with `version = 2` does not record which sites were heuristic: any of them may be
  exact, as before. `heki check` says so in a note.
- A baseline without a `version` (or with `version = 1`) was written before heki counted sites,
  and counts reports. `heki check` says so in a note, and a second site behind a recorded report
  is no regression.
- `--update-baseline` compares in the file's own terms first, so nothing that grew is taken in,
  then rewrites the file.

A version 4 file is a version 3 file with [groups](#reasons-for-entries). A version 5 file has the
same contents as a version 4 file, written with one inline table per entry and group, and leaves
out a `count` of 1 and a `heuristic` of 0, so a change of one site is one line in a diff. A version 6 file
is a version 5 file with `written-by = "MAJOR.MINOR.PATCH"`, the heki release that wrote it. A
version 7 file is a version 6 file whose entries of contract rules name their `contracts`. A
version 8 file is a version 7 file whose entries of contract rules name what the code reaches in
`target`, and whose `MUT101` and `MUT111` entries name the cached property in `qualname`. A new
baseline has version 8, and so has a version 5, 6, or 7 file that `--update-baseline` rewrites.
`--update-baseline` keeps the layout of a file of version 3 or 4. heki 0.14.1 and earlier cannot
read version 5, heki 0.14.2 and earlier cannot read version 6, heki 0.15.0 and earlier cannot
read version 7 (`the baseline has version 7; this heki reads versions 1 to 6`), and heki 0.30.0
and earlier cannot read version 8.

A version this heki does not know is an error, and so is a file listing one entry twice (a hand
merge of two baselines).

### Import names

An [`IMP201`](rules/import-boundary-violation.md) report of `from m import n`, where `n` is a name
of `m`, has the target `m.n`, and its entry holds the name, so another name of the same module is a
new report. An entry of the module, as heki 0.5.0 and earlier wrote it, keeps covering the names of
its module that have no entry of their own, with the same count, and `--update-baseline` rewrites
it per name. Only a heki that keys these reports by name reads the rewritten entries: the file
has `version = 3`, which heki 0.5.0 and earlier cannot read, so every heki that reads the
baseline must be newer before a rewritten baseline is committed.

### Import cycle groups

An [`IMP101`](rules/import-cycle.md) entry records a group of modules that import each other, and
names no file or function:

```toml
[[entries]]
rule_code = "IMP101"
target = "pkg.a, pkg.b, pkg.c"
count = 1
```

A group is covered when one entry holds all of its modules, whichever import closes the cycle
its report shows and whichever function holds that import:

- A group that lost modules, or split into several groups, is covered: a note says the entry
  can shrink to the groups there are now (an error with [`baseline-exact`](#exact-baselines)),
  and `--update-baseline` records them.
- A group with a module no entry of it holds is a regression, and so is a group joining two
  recorded groups: the note names the groups it joins and the modules none of them holds. A
  renamed module is such a module.
- An entry matches no report only when none of its modules is in a group.

A group spans files, so a run decides its entry only when it covers every file of the group: then
the entry is dropped when no group is left within it, or replaced by the groups there are. A run
over part of the project keeps the entries of the other groups, and records every group it
reports. An entry is reported as unused only when the run checked every file of its group and
`IMP101` runs on every one of them (`per-file-ignores` turning it off on one file leaves it
unjudged). An entry written by heki 0.4.0 or earlier names the file and function of the import its
group was reported at. heki reads it as the entry of its group, and `--update-baseline` rewrites
it. heki 0.4.0 and earlier cannot read a group entry written without them, so every heki that reads
the baseline must be newer than 0.4.0 before a rewritten baseline is committed.

## pre-commit

The hook passes the staged Python, stub (`.pyi`), TOML, and ignore files (`.hekiignore`, `.gitignore`, `.ignore`) to `heki check --touched`, which passes over a
TOML file that is not part of the configuration. heki follows calls across files, so it still
analyzes the whole project, but it shows and fails on only the reports in those files and the
reports whose call chain reaches one of them: after a change to `app/users.py`, the `EFF101` in
`app/api.py` that reaches the change through two helpers is shown, and old findings in files the
commit left alone are not. A project can run the hook from its first commit, without a baseline.

That is all a run over touched files can promise. A change can also make a report appear in a
file the commit left alone without a call chain through the change: a module that re-exports
another function, or a return annotation another module relied on. Whether a change added such a
report cannot be told from the code after it, so:

- Without a baseline, the run ends with a note counting the reports that would fail it and are
  not shown, and when it passes, its last line says what it looked at (`No reports in or through
  2 touched file(s) (40 file(s) analyzed).`), not that all checks passed.
- With a baseline, every regression is shown and fails the run, wherever it is (see below).
- A configuration file can change any report, so naming one (`pyproject.toml`, `heki.toml`,
  `.heki.toml`, or `hatch.toml` at the root, a file the configuration
  [includes](contracts/governance.md#several-configuration-files), the `pyproject.toml` of a workspace member, the summary snapshot, the baseline, and,
  when `IMP302` runs, the `uv.lock` it reads)
  shows every report, as a run without `--touched` does: a contract added to `heki.toml` is checked in the
  whole project.
- An ignore file (`.hekiignore`, `.gitignore`, `.ignore`, at any directory level) decides which files
  are analyzed, so naming one shows every report too: removing an exclusion from `.hekiignore` shows
  the reports of the file it includes.

pre-commit passes only the files a commit leaves in place, so a commit that deletes a configuration
file, a stub, or a module does not run the hook for it. A run on the whole project in continuous
integration covers it. The workflow for pull requests looks at the changed code only.

Use `--touched` in the hook, and run the whole project, with the baseline, before finishing a
change and in continuous integration. A local hook may also pass the files as paths
(`entry: heki check`): a file given to `heki check` is checked in its project, as with `--touched`.
With `--fix`, the hook rewrites only the staged Python files: the fix of a shown report in another
file is left, and the run says how many were.

```yaml
# .pre-commit-config.yaml
repos:
  - repo: https://github.com/koxudaxi/heki-pre-commit
    rev: v0.43.1
    hooks:
      - id: heki
```

[heki-pre-commit](https://github.com/koxudaxi/heki-pre-commit) installs heki from its prebuilt PyPI
wheel (the [platforms](installation.md) heki publishes wheels for), so it compiles nothing and needs
no Rust toolchain. Its tags follow heki releases, so `pre-commit autoupdate` moves `rev` to the
latest release.

A local hook can run any version of the PyPI wheel, also without a compile or a Rust toolchain:

=== "uv"

    ```yaml
    # .pre-commit-config.yaml
    repos:
      - repo: local
        hooks:
          - id: heki
            name: heki
            entry: uvx heki==0.43.1 check --touched
            language: system   # needs uv on PATH
            types_or: [python, pyi, toml]
            files: '\.(py|pyi|toml)$'
            pass_filenames: true
            require_serial: true
            verbose: true      # show warnings: they do not fail the hook
    ```

=== "Without uv"

    ```yaml
    # .pre-commit-config.yaml
    repos:
      - repo: local
        hooks:
          - id: heki
            name: heki
            entry: heki check --touched
            language: python
            additional_dependencies: [heki==0.43.1]
            types_or: [python, pyi, toml]
            files: '\.(py|pyi|toml)$'
            pass_filenames: true
            require_serial: true
            verbose: true      # show warnings: they do not fail the hook
    ```

pre-commit appends the files after the hook's `args`, so `--touched` comes last: options for the
`heki` hook go before it (`args: [--fail-on, warning, --touched]`). To check the whole project on
every commit instead, set `args: []` and `pass_filenames: false` on the hook, or drop `--touched`
from a local hook's `entry` and set `pass_filenames: false`.

The hook fails on errors and passes with warnings, which it prints. To
make them fail it too, set `fail-on = "warning"` in `[tool.heki.lint]`, or add `--fail-on warning`
before `--touched`.
With a baseline configured, the hook fails only on new findings. A baseline entry counts every
report of its key, so a run with `--touched` compares all of them and shows every regression: a
grown entry fails the commit wherever its reports are, also in a file the commit left alone, since
the commit added the report. It judges the stale entries of the touched files and of the reports
that touch them only: a stale entry elsewhere is left to a run over the whole project.

??? note "Building the hook from source"

    Only a platform without a wheel, or a development version of heki, needs this. Point `repo` at
    `https://github.com/koxudaxi/heki` with a release `rev`. pre-commit then installs the repository
    as a Python package, which maturin compiles with cargo (Rust 1.99 or newer. When cargo is not on
    `PATH`, the build installs Rust into a cache directory first). That takes a few minutes, and
    pre-commit keeps the installed hook for later runs.

## Continuous integration

Start with this workflow. It fails a pull request only on what it adds, so it needs no baseline.
`heki init --ci github` writes it, and leaves a configuration that is there as it is:

=== "GitHub Action"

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
          - uses: koxudaxi/heki@v0.43.1
    ```

    The action fetches the base commit and runs the heki release its tag names (`with: version:` sets
    another). On `push`, and with `since: none`, it checks the whole project, so a project without a
    baseline runs it on `pull_request` only.

=== "With a baseline"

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
          - uses: koxudaxi/heki@v0.43.1   # what the pull request adds
          - uses: koxudaxi/heki@v0.43.1   # the whole project, with its baseline
            with:
              since: none
    ```

    `heki init --ci github` writes this one when the configuration names a
    [baseline](#ratchet-baselines). The second step finds what the first leaves out: a report of
    today that is not in the baseline, wherever it is.

=== "Without the action"

    ```yaml
        # In place of the two steps
        steps:
          - uses: actions/checkout@v7
            with:
              fetch-depth: 0   # for the base branch
          - uses: astral-sh/setup-uv@36300bab3f61b84e19f32b6bd26b7897f3c7e951 # v10.4.2
          - run: uvx heki==0.43.1 check --since "origin/${BASE}"
            env:
              BASE: ${{ github.base_ref }}
    ```

GitHub reads workflows only at the top of a repository. In a folder of a monorepo with a
`pyproject.toml` or `heki.toml` of its own, `heki init --ci github` writes the file there and gives
each step the folder (`working-directory: "services/api"`). The path in the diff of `--dry-run` is
then an absolute one, which `git apply` does not take. For a second folder, add steps of the
same form to that file: `heki init` writes over a workflow that differs only with `--force`.

The other setups:

- `uvx heki==0.43.1 check`, the whole project, with a [Ratchet baseline](#ratchet-baselines): take it
  when the old reports should be on record, with reasons, and go down over time.
- [`--touched`](#a-list-of-changed-files): take it when another tool gives you the changed files, as
  pre-commit does.
- [The comparison with the base branch](coding-agents.md#the-whole-setup-end-to-end): take it when a
  pull request must not hide a report behind an old comment or give a public function a new effect.

A run fails (exit code 1) on an exact report of an `error` rule: a bug that can be critical, such
as a call that blocks the event loop (`EFF101`). It also fails on a file that does not parse or
decode (`invalid-syntax`). Warnings (slower code, or a bug that is rarely
harmful) and heuristic reports, which can be wrong about the code, are reported without failing
it by default, unless `lint.severity` or a failing configuration makes them an `error`. In test
code, the reports of the default rules are warnings too. To fail on them, name the rules in
[`lint.fail`](configuration.md#rule-selection-toolhekilint) (`fail = ["EFF109"]`).
A contract table makes the reports of its contract fail the run unless it sets `fail = false`, and
`fail-on = "warning"` in `[tool.heki.lint]` (or `--fail-on warning`) makes every one of them fail it.
[`heki recommend --all`](recommend.md) says how many reports fail the run now.

In GitHub Actions (`GITHUB_ACTIONS=true`), `heki check` writes annotations. To keep the text output
there, pass `--output-format full`, or set `HEKI_OUTPUT_FORMAT` (any format) in the job's `env`.

Each annotation is one workflow command at the reported location: its title names the rule
(`heki EFF101`, `heki EFF101 (heuristic)` for a heuristic report), and its body is the message, a
`help: <text>` line (the `message` of a contract, or what to do about the report), and one
`related: <path>:<line>:<col>: <message>` line per related location (the hops of a call chain, in order).
GitHub cuts a message at 4,096 characters and shows ten annotations of a level per step. The log of
the step has every report, and `--output-format full` is easier to read there.
A configuration or baseline entry a setting judges is an annotation at the entry, titled by the
setting (`heki unmatched-contract-entries`), and a file heki could not read or parse is an `error`
annotation titled `heki`.
A `warning` titled `heki` at no file says that heki did not follow the imports of files below a
directory that is no source root ([Module names follow the source roots](configuration.md#module-names-follow-the-source-roots)).

The level of an annotation is its report's severity, as in the JSON, SARIF, and text formats.
A heuristic report, and in test code a report of a default rule, is a `warning` unless `lint.severity` sets its severity or the
configuration makes it fail (`lint.fail`, or a contract with `fail = true`), which makes it an
`error`. With `fail-on = "warning"`, a heuristic report stays a warning that fails the run. The reports of a contract with
[`fail = true`](contracts/index.md#failing-on-a-contract) and of a rule
[`lint.fail`](configuration.md#rule-selection-toolhekilint) names are `error` annotations.

For code scanning, write SARIF:

```yaml
# The job needs `permissions: security-events: write`.
- run: uvx heki==0.43.1 check --output-format sarif > heki.sarif
- uses: github/codeql-action/upload-sarif@v4
  if: always()
  with:
    sarif_file: heki.sarif
```

- findings become code-scanning alerts, warnings included. One that fails the run (exit code
  `1`) fails the step, and the upload still runs.
- a configuration or read error (exit code `2`) still fails the step. A file heki could not read
  is an `error` notification of the run (`invocations[0].toolExecutionNotifications`, with
  `executionSuccessful: false`), and the results of the other files are kept. A file that does
  not parse or decode is a result of its own (`invalid-syntax`).
- a configuration or baseline entry a setting judges (an unmatched contract entry under
  `unmatched-contract-entries`, an unused allowance, a baseline entry that matched no report) is a
  notification of the run at the entry (`invocations[0].toolConfigurationNotifications`, the
  setting as `descriptor.id`). An `error` one fails the step (exit code `1`), and the run reads
  `executionSuccessful: false`. In JSON output such an error is a record of the array
  ([Reading heki from a program](output-formats.md#reading-heki-from-a-program)).
- results carry the message, the location, the call chain (`relatedLocations`), and the help
  (`properties.help`). SARIF's `rules[].help` is one text per rule, and a report's help can name
  the object it is about.

For custom tooling, `--output-format json` gives every field: see
[Coding Agents](coding-agents.md#before-finishing-heki-check).

`--since <ref>` reports what the project has now and did not have at `<ref>`. It compares the whole
project on both sides, so a change is reported wherever it breaks something, also in a file it does
not edit: a `@lru_cache` on a function whose callers change the result in place (`MUT114`), a deleted
early return that makes a caller in an `async def` always wait (`EFF101`), a `yield` that turns a
function into a generator nobody iterates (`EFF116`), or a file that `git mv` puts in a layer whose
contract it breaks. What the project had already does not fail the run, and a note on stderr counts
it in every output format:

```text
note: 2 report(s) were there at `origin/main` and do not fail this run
```

A new exact report outside test code fails the run also when its rule is a warning by default, such
as a query in a loop (`EFF103`). To let one pass, set its severity
(`severity = { EFF103 = "warning" }` under `[tool.heki.lint]`).

To know them, heki also analyzes the project as it was at the merge base of `<ref>` and `HEAD`, in
memory: the files Git has in that commit, with the text they had. The contracts are those the
commit has in its configuration. The other settings, the ignore files, the Python environment and
the files Git ignores are those of the run. It does so only when
the project has a finding to compare, or a heuristic report to count that lies in or through a
changed file. When it has only comments for other tools to compare, heki
analyzes just the changed files of the base, which takes little time.

The first run against a base takes about one and a half times as long as a check without `--since`,
and twice as long when the changes reach more than a quarter of the files. Its result for the base is
kept in [the cache](configuration.md#the-cache), so the next runs against the same base, as after each
edit on a branch, cost about what a check without `--since` does. With `--no-cache`, `--fix` or
`--diff`, heki analyzes the base in every run. In a project without contracts, heki analyzes nothing
when no file was deleted or moved and no Python file, ignore file or settings file changed.

The two sides are matched as a [Ratchet baseline](#ratchet-baselines) matches its entries: by rule,
path, function, target, the number of sites, and exact against heuristic. So a
second blocking call of the same kind in a function is new and shows both, a finding that turns from
heuristic to exact is new, and renaming a function brings its findings back. A file that Git shows
as renamed keeps its findings, unless it moves out of the
[test code](configuration.md#rule-selection-toolhekilint): what was a warning there may be an error
in its new place, so its findings are new.

A finding of a contract is an old one only when `<ref>` had it under the same contract: one of the
same kind and `name`. Contracts of a kind that share a name are compared in their order, so give
each a name of its own. A table that stands for
[one contract for each package](contracts/advanced.md#one-contract-for-each-package) is compared
package by package, and a package that `<ref>` has under another name keeps its old findings. A
contract the change adds, or edits so that it forbids more, shows what it finds in the old code too,
and a file that moves behind another wall shows what it breaks there. A note names each contract
`<ref>` does not have:

```text
note: `origin/main` has no contract `order-status`, so its reports in code this change does not touch are shown too
```

Fix them, or [record them in a baseline](#ratchet-baselines). A contract that moves to an included
file or takes another entry keeps its old findings. One without a `name` is known by the name heki
derives from its first entry, so give a `name` to a contract whose first entry may change. When heki
cannot read the configuration of `<ref>`, every finding of a contract is shown, and a note says why.

With a baseline configured, a finding fails the run only when neither the
baseline nor `<ref>` has it. When heki cannot tell what the base was, it reports every finding of
the project, and the note says why: Git cannot read a file the analysis needs (a partial clone
without its remote), a symbolic link to a Python file changed, a submodule is gone, or one that is
checked out moved to another commit and has analyzed files.

A submodule that is not checked out, which is what `actions/checkout` does by default, is an empty
directory for heki, or none in a sparse checkout. A change that moves it to another commit changes
no file of the project, so the findings `<ref>` had stay old ones. heki checks the code in a
submodule only when it is checked out, with and without `--since`.

`--since` also denies the comments that silence heki on added and modified lines, as
[`lint.inline-suppressions = "report"`](configuration.md#denying-inline-suppressions) does: a
`# heki: ignore`, a `# noqa` that names a heki rule, and a bare `# noqa` that hides a report heki
would show there. Each is reported also when the code had it at `<ref>`, as it can hide a new report.
A comment on a line the change leaves alone is not reported. A new `# type: ignore` or `# noqa: E501`
hides no heki report, so it passes.

To fail on the new suppression comments of every tool, for example where coding agents write code,
set `lint.inline-suppressions = { deny = "all" }`, which `heki init --agent` writes. A comment for
other tools that the code had at `<ref>` is not reported again when its line moves within the
function or is reformatted, or when the code beside it changes. heki compares the text of these comments and
counts them in each function, and for the code outside functions in each class body and file. So one
more comment of the same text in a function is new, and so is one with another code in its list, one
that went to another function, or a comment that now holds for the whole file or the lines below it.
Of `# noqa: BLE001  # nosec B110`, only `# nosec B110` is new when the line had the first. A comment
for other tools that takes the place of a removed one with the same text in the same function is not
reported, whatever it silences. With `lint.inline-suppressions = "allow"` no comment is reported.

The line `Not shown: N heuristic report(s)` counts the heuristic reports that `<ref>` did not have
and a baseline does not allow. `--heuristic` lists them. With `--since` the line is printed on
stderr in every output format. A run that did not analyze the base, or could not, prints no line,
as it does not know which reports are new. Setting `lint.heuristic`, also to `false`, or giving
`--no-heuristic` ends the line.

#### A change that edits its own check

A pull request may edit `heki.toml` or the baseline together with the code: an `ignore`, an
`inline-suppressions = "allow"`, a baseline entry for its own report, a line in `.hekiignore`. The run
uses the edited files and says so in a note. With `--locked-config` it reads the settings as `<ref>`
has them, at the merge base of `<ref>` and `HEAD`: one that `<ref>` got since then counts once the
branch has it.

```console
$ heki check --since origin/main --locked-config
```

They are the configuration (`heki.toml`, `.heki.toml`, `[tool.heki]` and the other tables heki reads
in `pyproject.toml`) with the files its `include` lists, pytest's settings files, the baseline, the
summary snapshot, and the ignore files. `setup.cfg` is that of `<ref>` too, and so are the manifests
of workspace members. A `pyproject.toml` that `<ref>` does not have counts only in a directory that is
new as well. Of files `--config`, `--baseline` and `--snapshot` name in
the repository, heki also reads the version of `<ref>`. A file that Git ignores, or one outside the
repository, is read as it is. What the change does to them counts once it is merged, and a note names
the ones it edits. A run that cannot read one of them from Git (a partial clone without its remote)
ends with exit code 2. So:

- A pull request that adds heki to a project is checked with the default settings, since `<ref>` has
  none.
- A contract the pull request adds is first checked after the merge. A note names it. Run
  `heki check` without the option as well to see its reports.
- A pull request that renames what a contract names, and updates the contract, fails: the contract
  of `<ref>` names nothing now. A person looks at such a change and runs the check without the option.

Take it for a coding agent's work and for pull requests nobody reviews line by line. With the GitHub
Action, pass `args: --locked-config`.

`--deny-wall-changes` answers another question: does the change edit what checks the project? It
compares the settings as the files write them, at `<ref>` and now. The run uses the edited files, so it
checks new contracts too, and it fails with one line for each edit:

```console
$ heki check --since origin/main --deny-wall-changes
error: this change edits the write-owners contract `order-status` (`allowed-writers`), which `origin/main` checks
error: this change adds the baseline entry shop/web/admin.py::reopen MUT201 `shop.models.Order.status`
```

| The change touches | Fails the run | Passes |
| --- | --- | --- |
| A contract | One of `<ref>` is removed or has another value in a key, once defaults and groups are written out | One it adds. A new package below a table with a `{name}`. One that moves to another file, or whose list has the same entries in another order, where the order means nothing (it does in `layers`) |
| Another setting | Any key of the configuration with another value, or with its entries in another order where the order means something, as in `[[ecosystem]]` and `src`. The excludes of Ruff that heki takes over, the test files of pytest's settings, and `project.requires-python` where it selects another Python version. The metadata that decides how modules are named and which files a build ships: `project.name`, the members of a workspace, and the packages and modules in the build settings | Other metadata in `pyproject.toml`, such as the version or the dependencies |
| The baseline | An entry it adds, also one of another rule for the same code, or one that allows more sites. A file written in an older version | An entry it removes, one that allows fewer sites, one that goes with a file Git shows as renamed, and those of the contracts it adds, for the violations the run finds of these contracts alone |
| The code a contract checks | The contract checks fewer places than at `<ref>`, and more places cannot be tied to it | Code that goes, moves, or comes without a type |
| An ignore file | A pattern it adds, edits or moves, or a `!` pattern it removes, whatever files it matches | Any other pattern it removes, comments and blank lines |
| The summary snapshot | It differs, in a run that compares it (`MUT103`) | One it adds |

Where several contracts of `<ref>` find violations at one place, heki adds up the sites each finds, also
those that two of them find. An entry there may fail the run although only an added contract finds its
site.

Code also leaves a contract where a type annotation goes: heki no longer knows whose `status` a
function writes, and no setting changes. In a run over the whole project, heki counts what each
contract checks at `<ref>` and now, as
[`heki inspect --contracts`](contracts/governance.md#a-summary-of-the-contracts) does. Allowed code
counts in both numbers here:

```console
$ heki check --since origin/main --deny-wall-changes
error: this change takes code out of the write-owners contract `order-status`: it checked 214 place(s) at `origin/main` and checks 3 now, and heki cannot tie 213 to it, 2 at `origin/main`; annotate the objects, or merge without `--deny-wall-changes` after a look
```

The run fails too when it cannot read the code of `<ref>`. The kinds without a count of unresolved
places (`readonly-returns` and `invalidation`) are not compared. The count is made when a Python
file changed and the project has contracts. It analyzes both sides again: a run over 2,900 files with
68 contracts took 21 s in place of 10 s, and 1.2 GB of memory either way.

A file read through a symbolic link counts with the text the link leads to. A settings file that Git
ignores, or one outside the repository, is no part of a change. Which files Git ignores is what the
ignore files of `<ref>` say, so a new `.gitignore` does not hide itself. heki does not judge whether an
edit loosens or tightens a wall: `exclude`, the allowing keys and the reach of a contract act on each
other. A person reviews the edit, and then the check runs without the option. The option needs
`--since` and does not go with `--locked-config`, which reads none of these edits.

### A list of changed files

`--touched` filters by explicit paths. After a checkout with `fetch-depth: 0`:

```yaml
- run: git diff -z --name-only --diff-filter=d "origin/$BASE...HEAD" -- '*.py' '*.pyi' '*.toml' ':(glob)**/.hekiignore' ':(glob)**/.gitignore' ':(glob)**/.ignore' | xargs -0 -r uvx heki==0.43.1 check --touched
  env:
    BASE: ${{ github.base_ref }}
```

The ignore-file pathspecs take in an ignore file at any level. `'*.toml'` takes in every configuration file, also one listed in
[`include`](contracts/governance.md#several-configuration-files) under another name. heki passes over a
TOML file that is not part of its configuration. `--diff-filter=d` leaves out deleted files, and
`xargs -r` skips the run when no Python, stub, or TOML file changed. A path that names no
analyzed file (a typo, a file outside the analyzed directories, an excluded one) is named in a
warning, and the run goes on with the others. With `--unmatched-paths error` (or
[`unmatched-paths = "error"`](configuration.md#rule-selection-toolhekilint) in `[tool.heki.lint]`),
it stops the run with exit code 2 instead, so a wrong path fails the job rather than passing it on
nothing. A directory given as a path that holds no analyzed file (every Python file in it is
excluded, or it has none) is named and stopped the same way.

A deleted path has nothing to touch: `--touched` names it in a warning and shows nothing for it,
though deleting a configuration file, a stub, or a module can change reports elsewhere. A pull
request that deletes one should run the whole project (`uvx heki==0.43.1 check`). With
`--no-renames`, a renamed file counts as the deletion of its old path, and the list is kept in a
variable before it is tested, so the test holds under `set -o pipefail` too:

```yaml
- run: |
    deleted=$(git diff --name-only --no-renames --diff-filter=D "origin/$BASE...HEAD" -- '*.py' '*.pyi' '*.toml' ':(glob)**/.hekiignore' ':(glob)**/.gitignore' ':(glob)**/.ignore')
    if [ -n "$deleted" ]; then
      uvx heki==0.43.1 check
    else
      git diff -z --name-only --diff-filter=d "origin/$BASE...HEAD" -- '*.py' '*.pyi' '*.toml' ':(glob)**/.hekiignore' ':(glob)**/.gitignore' ':(glob)**/.ignore' | xargs -0 -r uvx heki==0.43.1 check --touched
    fi
  env:
    BASE: ${{ github.base_ref }}
```

### Auditing inline suppressions

A baseline, `report-unused-suppressions`, and `require-suppression-codes` do not stop a new
`# heki: ignore[EFF101]`, `# noqa: EFF101`, or bare `# noqa` from hiding a report, and the run
still exits 0. [`inline-suppressions = "report"`](configuration.md#denying-inline-suppressions)
makes each such comment a report of its own (a bare `# noqa` where it hides a report), for a project
that keeps every exception in the baseline. Its table form, with `deny`, makes a new suppression comment fail the run, other tools'
comments included, where no `allow` table allows it. A baseline that records the comments keeps
one entry per text and scope, so a comment that replaces a recorded one with the same text in the
same function, on another call, does not fail: the heki reports the comments hide tell it. What
another tool's comment hides is that tool's report, which no heki file lists, so such a comment
that moved shows only in the diff.
`--report-suppressed <PATH>` writes the reports that inline suppressions hid to a JSON file, next
to any `--output-format`:

```json
{
  "schema_version": 1,
  "suppressed": [
    {
      "key": {
        "path": "app/handlers.py",
        "qualname": "fetch",
        "rule_code": "EFF101",
        "target": "time.sleep"
      },
      "sites": 1,
      "code": "EFF101",
      "file": "app/handlers.py",
      "function": "fetch",
      "target": "time.sleep",
      "line": 12,
      "column": 5,
      "directive": {"kind": "heki-ignore", "file": "app/handlers.py", "line": 12, "column": 20}
    }
  ]
}
```

- `key` (`path`, `qualname`, `rule_code`, and `target`) is the shared
  [Ratchet baseline](#ratchet-baselines) key of the report, and `sites` is how many violation sites
  the hidden report counts under that key, so a change of line numbers does not change what a CI job
  compares. For a group rule such as `IMP101`, `key.path` and `key.qualname` are empty while `file`,
  `line`, and `column` still give the display position of the hidden report. Compare the entries as
  a multiset of `key` weighted by `sites`: one removed entry does not offset an added one, and a
  hidden report whose site count grows shows up as an addition. A contract report that reaches
  several members has an entry for each member it counts sites under, as the baseline counts it.
- `directive.kind` is `heki-ignore`, `heki-ignore-bare`, `noqa-code`, or `noqa-bare`. When
  several suppressions on a line hide the same report, the first one in
  the source is named.
- Only reports that a suppression hid are listed. A `# noqa: F401` that Ruff reads hides no heki
  report, and a suppression that hid nothing is not listed (`report-unused-suppressions`
  reports it).
- The file covers what the run shows: with `--touched` or a file in PATHS, the reports of those
  files, and a baseline changes nothing in it. It is the same bytes on every run of the same
  code, and the command exits with 2 when the file cannot be written.

A CI job can run the check on the base branch and on the change, and fail on an entry the change
adds. Check the base out from its protected ref (`fetch-depth: 0`), so that the change cannot alter
the comparison:

```yaml
- run: |
    set -euo pipefail
    keys() {
      jq -r '
        .suppressed[]
        | (.key // {path: .file, qualname: (.function // ""), rule_code: .code, target: .target}) as $k
        | range(.sites // 1)
        | [$k.path, $k.qualname, $k.rule_code, $k.target]
        | @tsv
      ' "$1" | sort
    }
    uvx heki check --report-suppressed head.json || test "$?" -eq 1
    git worktree add ../base "origin/$BASE"
    (cd ../base && uvx heki check --report-suppressed "$GITHUB_WORKSPACE/base.json" || test "$?" -eq 1)
    # Write sorted keys to files before diff so a jq failure fails the step, and keep repeated keys
    # apart so one removed entry offsets no added one.
    keys base.json > base.keys
    keys head.json > head.keys
    new=$(diff base.keys head.keys | grep '^>' || true)
    test -z "$new" || { echo "New inline suppressions:"; echo "$new"; exit 1; }
  shell: bash
  env:
    BASE: ${{ github.base_ref }}
```

The configuration, the baseline, and the CI files that decide this (`pyproject.toml` or
`heki.toml`, the baseline file, and `.github/workflows/`) belong in `CODEOWNERS`:
the audit file shows what suppressions hide, and a weakened configuration or baseline is the
code owners' to review.

## Badge

A project that checks with heki can say so in its README. Shields.io draws the badge from
[a JSON file in the heki repository](https://github.com/koxudaxi/heki/blob/main/docs/assets/badge/v1.json),
and the badge links to the heki repository.

=== "Markdown"

    ```markdown
    [![heki](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json)](https://github.com/koxudaxi/heki)
    ```

=== "reStructuredText"

    ```rst
    .. image:: https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json
        :target: https://github.com/koxudaxi/heki
        :alt: heki
    ```

=== "HTML"

    ```html
    <a href="https://github.com/koxudaxi/heki"><img src="https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json" alt="heki"></a>
    ```

## Before 1.0

heki is pre-1.0, and any release can change what it reports, its options, and its formats. The release notes list each change, and the changes that need an action from you under "Breaking changes", with the steps. After raising the pinned version, run `heki baseline upgrade` once ([After upgrading heki](adoption.md#after-upgrading-heki)).

## Rolling out rules

1. Run [`heki recommend`](recommend.md) (experimental): it says which rules would report on
   the project, which import walls the code keeps, and which keys to add. With `--all` it also says
   what heki could not see, and lists the other contracts the code already keeps. It writes no file.
2. Start with the default rules and a baseline, or `--select` one family at a time. Only the
   default rules, which are exact, run by default. `--select ALL` shows the exact reports of every
   rule that is not experimental. Name the heuristic rules you want in `extend-select`.
   Their reports can be wrong about the code, and every output labels them `heuristic`
   ([Rule Precision](precision.md)).
3. Declare [contracts](contracts/index.md) for the shared state and the operations you
   care about, and effect boundaries for the code that must stay pure. `MUT201`, `MUT203`,
   `MUT204`, `MUT208`, and `EFF201` report nothing until a contract exists.
4. Enable the opt-in rules where they matter:

    | Rule | Certainty | Turn it on for |
    | ---- | --------- | -------------- |
    | [`EFF105`](rules/async-blocking-fs.md) | exact | async services |
    | [`EFF107`](rules/unretained-async-task.md) | heuristic | async services |
    | [`EFF106`](rules/lock-or-tx-held-across-io.md) | heuristic | threaded code, and code that holds database transactions |
    | [`MUT103`](rules/summary-effect-regression.md) | heuristic | library APIs (with [effect snapshots](#effect-snapshots-mut103)) |
    | [`MUT106`](rules/iterator-double-consumption.md) | heuristic | code that passes iterators and generators around |
    | [`MUT108`](rules/readonly-type-mutation.md) | heuristic | code that relies on frozen dataclasses and `ReadOnly` fields |
    | `OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130` | exact | loops over large inputs. Once selected, `--fix` applies the rewrites of all of them except `OPT103` (which has no rewrite) |

5. Use `per-file-ignores` rather than broad `ignore` lists, so new code stays covered.

### From heki 0.1

heki 0.1 ran every rule that is not opt-in by default. Since rules have a certainty, only the
exact ones that are not opt-in do ([Getting Started](getting-started.md#run-it) lists them).

- The heuristic rules of 0.1 are opt-in, labelled `heuristic` in every output: name them in
  `extend-select` or `--select`, the size-dependent `OPT` rules (`OPT103`, `OPT110`, `OPT111`,
  `OPT120`, `OPT121`, `OPT130`) too.
- A baseline keeps its entries: their keys (file, function, rule, target) do not change, with one
  exception. `MUT109` is now `MUT208` and the old code is no alias, so an entry with rule `MUT109`
  no longer matches: its report counts as a regression. Change `rule_code = "MUT109"` to
  `"MUT208"` in those entries, or record the baseline anew.

### From heki 0.2 and 0.3

`EFF111` and `EFF113` are no longer codes of their own: their reports are the heuristic reports
of `EFF101` and `EFF103`, labelled `heuristic` and shown, as before, with `lint.heuristic = true`
or where the code is named. The old codes and names are not kept.

- Write `EFF101` for `EFF111` (`async-possibly-blocking-call`) and `EFF103` for `EFF113`
  (`loop-possible-db-query`) in `select`, `extend-select`, `ignore`, `per-file-ignores`,
  `severity`, and suppression comments. In the configuration the old codes are unknown rules
  (exit code 2), and the error names the code to write. A comment naming one suppresses nothing.
- A baseline entry with `rule_code = "EFF111"` or `"EFF113"` no longer matches: its reports count
  as regressions. Change the code to `"EFF101"` or `"EFF103"` (adding up the counts of two entries
  that then have the same file, function, and target), or record the baseline anew.

### From heki 0.5 and earlier

- `--update-baseline` keeps `version = 3` in a version 3 file, which heki 0.5.0 and earlier refuse: update heki
  everywhere the baseline is read (the pre-commit `rev`, CI) before committing a rewritten
  baseline. A file of version 2 is read as before, with a note ([What an entry
  allows](#what-an-entry-allows)).
- Once rewritten, an entry recorded for a heuristic report no longer allows an exact one: a
  report that heki proves is a regression once.
- An exact `EFF101` or `EFF103` report is keyed by the last call of the shortest call chain, as a
  heuristic one is, in a file of version 3. A file of version 2 keeps the call the report names,
  so its entries still match, and `--update-baseline` rewrites them with the new key.

### From heki 0.26 and earlier

`IMP301` (`development-dependency-at-import-time`) was removed. ty's `missing-direct-dependency`
rule reports package code that imports a distribution the project declares only in a dependency
group, and imports of any other distribution the project does not declare as a direct
dependency. It is a preview rule, off by default, that reads the project's dependencies from uv:
set `project-manager.project = "uv"` in ty's configuration and turn the rule on.

```toml
# pyproject.toml
[tool.ty.project-manager]
project = "uv"

[tool.ty.rules]
missing-direct-dependency = "error"
```

- Remove `IMP301` and its name from `select`, `extend-select`, `ignore`, `per-file-ignores`, and
  `severity`: in the configuration they are unknown rules (exit code 2), and the error names the ty
  rule. A suppression comment naming `IMP301` suppresses nothing.
- A baseline entry with `rule_code = "IMP301"` matches no report, and each run notes that it can
  shrink. `heki baseline upgrade` removes it ([After upgrading heki](#after-upgrading-heki)).
- `IMP302` still reports a distribution declared only in extras, which ty accepts.

### From heki 0.33 and earlier

Two contract defaults changed, so a configuration can report more than before:

- A `write-owners`, `read-owners`, or `call-owners` table without `unresolved` takes `"unique"`:
  an access on an object of unknown class of a name only the targets' project classes have is
  reported (`MUT205`, `MUT206`, `MUT207`), and a function some code hands on as a value is
  judged as if it had no callers ([Names other classes
  have](contracts/ownership.md#names-other-classes-have)). `"unique"` no longer matches a target
  that no project class has (a member of a class outside the project, a name of a module) by its
  name: only `"report"` does. `heki baseline upgrade` records the new reports. To keep the old
  behaviour, write `unresolved = "ignore"` in the table, or in its `<kind>-defaults` table
  ([Defaults for the tables of a kind](contracts/advanced.md#defaults-for-the-tables-of-a-kind)).
- In a run over the whole project, an entry of `targets`, `scopes`, `importers`, or `producers`
  that names nothing is an error, which fails the run: rename it after the code it guards, or
  remove it. `lint.unmatched-contract-entries = "warning"` keeps every such entry a warning
  ([Entries that match nothing](contracts/governance.md#entries-that-match-nothing)).
- An entry naming only a package whose `__init__.py` holds no code (`importers = ["pkg.plugins"]`
  over an empty `pkg/plugins/__init__.py`) names nothing: it never named the modules below the
  package. `pkg.plugins.*` names the package and those modules.

### From heki 0.35 and earlier

`OPT113` ran by default up to 0.35 and is opt-in now. `OPT101`, `OPT102`, and `DATA101`, which 0.36
and 0.37 left out of the default rules too, run by default again.

- To keep `OPT113`, name it: `extend-select = ["OPT113"]` under `[tool.heki.lint]`, or
  `--extend-select OPT113` ([Rule selection](configuration.md#rule-selection-toolhekilint)).
- A baseline's entries of a rule match no report while the rule does not run: `heki check` notes
  that each can shrink, and `heki baseline upgrade` removes them. To keep the entries, select the
  rule before you run the upgrade.

### From heki 0.37 and earlier

- `ALL` and a prefix in `select` and `extend-select` select every rule they match that is not
  experimental, where they selected the default rules only. `select = ["EFF"]` now also runs
  `EFF105`, whose new reports fail `heki check --since`: add `ignore = ["EFF105"]` to keep the old
  output. The heuristic reports of the rules they add show with `heuristic = true`.
- `OPT101`, `OPT102`, and `DATA101` run by default, as warnings. A baseline has no entry for their
  reports: run `heki baseline upgrade` once ([After upgrading heki](#after-upgrading-heki)). `heki
  check --fix` applies the rewrites of `OPT101` and `OPT102` without a selection. To keep them off,
  add `ignore = ["OPT101", "OPT102", "DATA101"]`.
- A file in test code that does not parse or decode is an `error` and fails the run. For files
  broken on purpose, leave them out with `extend-exclude`, set
  `severity = { invalid-syntax = "warning" }`, or record them in a
  [baseline](#ratchet-baselines).

### From heki 0.37 and earlier

`heki check` judges more entries of `import-boundaries` contracts:

- An entry of `importers` or `entry-packages` that names no module of the analyzed files is an
  error, also when its first name exists nowhere in the project (`shpo.api.*`, or `tests.*` when
  `exclude` leaves `tests` out). Before, `heki check` said nothing about it. Correct or remove the entry, or
  set `unmatched-contract-entries = "warning"` under `[tool.heki.lint]`.
- An entry that names a package alone, such as `importers = ["shop.api"]`, is a warning when the
  package has modules below it that no other entry of the list names. Write `shop.api.*` for all of them, or `shop.api.__init__` when only
  the package is meant. With `unmatched-contract-entries = "error"` the warning fails the run.

### From heki 0.40 and earlier

- `IMP102` runs by default, as an error: a `from` import that raises `ImportError` when a module of
  its import cycle is imported first. A report whose claim heki cannot establish in full is heuristic
  and stays out of a default run. Finished code rarely has an exact one. A baseline has no entry for it: run `heki
  baseline upgrade` once ([After upgrading heki](#after-upgrading-heki)).
- To turn it off, add `ignore = ["IMP102"]` under `[tool.heki.lint]`.
- Its name no longer needs `extend-select`, and `select = ["ALL"]` and `select = ["IMP"]` select it.

## Effect snapshots (`MUT103`)

For a library, a change of its public interface is worth reviewing: a name, a method, or a
parameter its users call that goes away breaks them on upgrade. So is a change in what a public
function *does*, even when no rule fires: it starts mutating an argument, or doing network I/O.
`heki snapshot --write` saves the public interface of the package, and, with `MUT103` enabled in
the configuration, the effect summaries of its public functions. `heki check` compares with
them:

```toml
[tool.heki.lint]
extend-select = ["MUT103"]   # also record and compare the effects
```

```console
$ heki snapshot --write                        # writes .heki-summary-snapshot.json
$ heki check --select IMP107                   # IMP107: what code outside the project can no longer use
$ heki check --select MUT103 --fail-on warning # fails the build on functions that gained effects
```

[`IMP107`](rules/public-api-removed.md) is an experimental, opt-in rule, which runs when selected
and once the project has a snapshot: it reports a public module that is gone, a name a module no
longer exports, a public member a class no longer has, and a public function whose parameters no
longer take every call they took. A name that left `__all__` while the module still binds it is a
heuristic report, since `from pkg import name` still works: selecting `IMP107` shows it alongside
exact reports, and `heki check --heuristic --extend-select IMP107` includes it with the default
rules. The snapshot records the modules of the packages the project distributes (see
[`IMP104`](rules/development-code-import.md) for how heki tells them from tests and scripts),
each class and function under the public paths that reach it, and the parameters as Python
writes them, so its diff reads like the code.

A function is public as the typing specification reads a library's interface. A public module
is one whose dotted name has no part starting with an underscore and that is no test module. It
exports the names its `__all__` lists, or, without one, its own functions, classes, and other
names, the imports written `import X as X`, `from m import X as X`, or `from . import X`, and
what its star imports bind; a plain import is not exported. heki reads an `__all__` bound to a
list or tuple of string literals and changed only by `+=`, `.extend`, `.append`, and `.remove`
with literals, on every path through the module body; any other `__all__` counts as none. A
function a public module exports is public, also when a private module defines it (`from
pkg._impl import run as run`). So is each method of an exported class whose name has no leading
underscore or that is a special method (`__init__`, `__call__`), a method the class inherits
from a private base included. A name with a leading underscore is never exported, and the code
of test modules is never public.

1. Commit `.heki-summary-snapshot.json`.
2. When a new effect or an interface change is intended, refresh the snapshot in the same pull
   request: the diff of the JSON file shows reviewers what changed.

A run that cannot analyze every file (a syntax error, an unreadable file) does not write the
snapshot: it reports the errors and exits with code 2, so the entries of those files are not
lost. `heki snapshot` without `--write` prints the records of the files that parse and names a
file that does not parse by its `invalid-syntax` report, as `heki check` does.

`heki snapshot --write` with directories below the project root (`heki snapshot orders --write`)
updates part of the snapshot. Each effect record is keyed by `module:qualname`, and each entry
of the interface by its public module: the run rewrites the records of the modules it analyzes,
so a function removed from one of them loses its record, and keeps every other record as it is. A module deleted from those directories keeps its records
until a write over the whole project (`heki snapshot --write` from the root, or with a file
argument, which names its project), which rebuilds the file from the code alone. When the
analyzed files import project modules the directories leave out (with an import statement, or
with `importlib.import_module` or `__import__` and a constant name), the run exits with code 2 and
writes nothing: without their code the records would miss the effects reached through them. Name
those directories too, or write from the root.

### Comparing with the protected base

Instead of committing the snapshot, a pull request can be compared with a snapshot of
its protected base branch. Generate `base.json` on the base with the same heki version, the same
knowledge bases, the same `--target-version`, and the same configuration as the check on the
pull request, then check the whole project against it:

```console
$ git switch --detach origin/main
$ heki snapshot > ../base.json
$ git switch --detach "$PR_HEAD"
$ heki check --select MUT103,IMP107 --fail-on warning --no-baseline --snapshot ../base.json
```

`--no-baseline` keeps the comparison out of the Ratchet baseline: an entry it already holds for a
`MUT103` or `IMP107` report would hide the change, and the step would pass.

`--snapshot PATH` replaces `.heki-summary-snapshot.json` at the project root. A path that does
not exist, a file that is not a snapshot, a snapshot of an unsupported version, and a run in
which neither `MUT103` nor `IMP107` is enabled all exit with code 2: the check never passes
without having compared. A snapshot at the root is ignored while `--snapshot` is given. Run the whole project,
not `--touched` on the files of the pull request: a public function gains an effect through a
private helper in another module, and the report is on the public function.
