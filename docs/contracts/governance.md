# Governance and baselines

Named groups, reasons for allowances, unused allowances, included files, and baseline exclusions
apply across contracts, and `heki inspect --contracts` summarizes them. [Contracts](index.md) lists every kind and the keys they share.

## Named groups

A list that several contracts repeat can be named once in `[tool.heki.groups]` (`[groups]` in a
`heki.toml`). An entry `@name` in a list of a contract table, of a defaults table, or of another
group stands for the entries of the group, in order, at its place:

```toml
[tool.heki.groups]
parser = ["pkg.parser.*", "pkg.cli.parse"]
writers = ["@parser", "pkg.store.*"]

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-writers = ["@writers"]

[[tool.heki.call-owners]]
name = "parse"
targets = ["pkg.parser.Parser.parse"]
allowed-callers = ["@parser", "tests.*"]
```

- The entries are written out before the tables are read, as the defaults are, so each key reads
  them in its own grammar (module patterns in `import-boundaries`, dotted patterns elsewhere). The
  configuration reports, and keys a baseline, exactly as the lists written out do:
  `allowed-writers` above is `["pkg.parser.*", "pkg.cli.parse", "pkg.store.*"]`.
- A group is a list of strings, or a table of them with the reason they are listed
  (`{ reason = "...", entries = [...] }`, [below](#reasons-for-allowances)). Its entries are
  neither sorted nor merged: an entry listed twice stays twice.
- Only a whole entry that starts with `@` names a group. An `@` anywhere else is part of the
  entry, as in the item key of `'pkg.model.Model.fields["user@example.com"]'`.
- The groups of one list write at most 10,000 entries into it. A group that names another twice
  doubles it, so a few lines could otherwise write out more entries than memory holds.
- Group names are shared by the main configuration file and the files it
  [includes](#several-configuration-files).
- A group that no contract uses is reported as an
  [entry that matches nothing](#entries-that-match-nothing) is.
- Errors (exit code 2), each at its file and line: an `@name` that names no group, with the
  chain of groups that leads to it (`@a` -> `@b` -> `@missing`). A cycle between groups (`@a` in
  `b` and `@b` in `a`, or a group that names itself), with the chain of names. An empty group,
  which would empty every key that uses it (and an empty `forbidden-*` key means every
  function). Groups that write more than 10,000 entries into one list. A group name defined
  twice.

## Reasons for allowances

A group written as a table holds a `reason` beside its `entries`: why the code it names may do
what the contracts using it would report.

```toml
[tool.heki.groups]
fixtures-as-user-code = { reason = "Modules that stand in for user code inside a fixture.", entries = ["tests.data.plugin", "tests.fixtures.loader"] }

[tool.heki.groups.legacy-writers]
reason = "Writers from before the store; remove with the old loader."
entries = ["pkg.old.load", "@fixtures-as-user-code"]

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-writers = ["@legacy-writers", "pkg.store.*"]
```

- An entry's reason is the reason of the innermost group it comes through that has one: the
  group that lists it, else the group that names that group, and so on. In the example,
  `tests.fixtures.loader` has the reason of `fixtures-as-user-code`, and an entry of a group
  without a reason that `legacy-writers` names would have the reason of `legacy-writers`. An
  entry written in a contract or a defaults table has none.
- Every report of an entry shows its reason after its group:
  [entries that match nothing](#entries-that-match-nothing) (``from group `legacy-writers` at
  pyproject.toml:6, reason "Writers from before the store; remove with the old loader."``), the
  place a contract report points at (``from group `g`, reason "..."``), and the JSON of
  `heki recommend` (`reason` beside `group` in `written_at` and `entry_at`). A reason of several
  lines is shown on one, escaped.
- A project that wants a reason for each allowance can check its configuration in a test over
  the [summary of the contracts](#a-summary-of-the-contracts), which gives the reason of each
  entry of an allowing key:

  ```python
  # tests/test_heki_reasons.py
  import json, subprocess

  def test_every_allowance_has_a_reason():
      out = subprocess.run(["heki", "inspect", "--contracts", "--output-format", "json"], capture_output=True, text=True, check=True).stdout
      missing = [(c["name"], e["key"], e["entry"]) for c in json.loads(out)["contracts"] for e in c["entries"] if "reason" not in e["at"]]
      assert not missing, missing
  ```

- A reason is metadata: it changes no match, no report, and no baseline key.
- Errors (exit code 2), each at its file and line: a reason that is empty or only blanks. A
  group table with a key other than `reason` and `entries`. A group table without `entries` is
  an empty group.

## Unused allowances

An entry of an allowing key stays after the code it allowed is gone: a function that no longer
writes the target keeps its place in `allowed-writers`, and a later write there is allowed
unseen. `unused-allowances` on a `write-owners`, `read-owners`, `call-owners`,
`import-boundaries`, `invalidation`, or `effect-boundaries` contract, or in its
[defaults table](advanced.md#defaults-for-the-tables-of-a-kind), reports each entry of its allowing keys
(`allowed-writers`, `allowed-readers`, `allowed-callers`, `allowed-protocols`, `allow-imports`,
the `exclude` of `import-boundaries`, `allow-calls`, `allow-writes`, `allow-reads`) that allowed
no access the contract would report without them, and for an import pair of `exclude` that also
stopped no step of a `reach` walk:

```toml
[[tool.heki.write-owners]]
name = "config-writes"
targets = ["app.Config.*"]
allowed-writers = ["app.setup.load", "app.old.migrate"]   # app.old.migrate writes nothing now
unused-allowances = "error"
```

```text
error: `allowed-writers` entry `app.old.migrate` of write-owners `config-writes` (from pyproject.toml:4; contract at pyproject.toml:1) allowed no access in the analyzed files
```

- `"warning"` reports each entry, `"error"` also makes the run fail (exit code 1), and
  `"ignore"`, the default, reports nothing.
- An entry allowed an access when the contract stopped at it for an access of a target: the
  entry names the function the access is judged in, a helper the access is handed through,
  or an allowed caller of a function that only runs inside allowed functions. An
  `allowed-protocols` entry, the protocol the access
  goes through. A caller of a function that is reported anyway allowed nothing. In an ownership or
  `invalidation` contract with `<tests>` in its list, that entry and every other that names a
  test (`"tests.*"`) are never reported, since the calls of the tests are not looked at.
- An `import-boundaries` entry allowed an import the contract would report with its allowing
  keys empty: an `allow-imports` entry, a module it allows that `forbid-imports` names or
  that the contract would not allow otherwise (an open import only with
  `unresolved = "report"`). An `allow-imports` entry naming a name that a `from` import takes
  (`yaml.safe_load`, `pkg.util.helper`) stops a walk (`reach`) at that import, and allowed it
  only where the walk would go on past it to an import the contract would report with its
  allowing keys empty, or where these judgments run out of the budget they share. An import
  pair of `exclude`, an import it accepts, or a step of a walk it stops (`reach`), whatever
  lies past it. Each entry is judged by itself: an import that a pair accepts and an
  `allow-imports` entry allows (a module or a name) uses both, and a walk judges no module it
  reaches only through a step it stops. A module pattern of `exclude`, a module the
  contract would report an import of, with its allowing keys empty, if the module were not
  left out. A walk that runs out of its budget counts every `allow-imports` entry and import
  pair of its contract as used. The module patterns of `exclude` are judged by their own probe
  of each importer they leave out, with a budget of its own, so a walk that ran out does not
  mark them: an entry is used when its probe finds something to report or runs out of its own
  budget, and an entry that matched nothing is still reported.
- An `allowed-writers` entry of `invalidation` allowed a write that a function it names leaves
  unannounced on some path: its own, or that of a function it calls where the call leaves the
  write unannounced. A call followed by an invalidator on every path, or on an object the
  allowed writer builds, needed no entry. A private helper counts whether or not its callers
  announce the change.
- An `effect-boundaries` entry allowed an effect the boundary would report with its allowing
  keys empty: an `allow-writes` or `allow-reads` entry, a reached write or read `forbid-writes`
  or `forbid-reads` names (also on an object of unknown class, with `unresolved = "report"`).
  An `allow-calls` entry, a call of a `forbid-calls` entry, an ecosystem symbol with a forbidden
  effect, or a project function the search stops at that reaches anything the boundary forbids
  when searched with its allowing keys empty. A function searched that way is
  judged without the arguments the scope passes it, so an entry can count as used for an
  effect the scope's own calls never cause. A change of a parameter (`mutates-params`) is the
  exception: it counts only where the call hands the function a parameter of the scope
  function, an object one holds, or a copy of one (then only a change below the copy's top
  level), as the report itself counts it. A reference in a lambda no scope selects marks no
  entry, as a call there does not. These searches share one budget per boundary, in proportion
  to the project's call edges: each function, call site, and callee a search checks takes a
  step of it. Once it is spent, a search does not run, or stops where it is, and the entries it
  would judge count as used. The budget is that of the whole run also where the cache keeps the
  analysis of the files that did not change.
- A [function table](advanced.md#function-tables) is an entry as well, judged as a whole: it is
  reported when no function it selects allowed an access.
- Each contract is judged by itself: a group several contracts use is judged in each that
  opts in, and its entry is reported for each contract it allowed nothing in.
- The report names the entry's place, its group and reason, and the contract's table, as for
  [entries that match nothing](#entries-that-match-nothing).
- Only a run over the whole project judges: a file the paths leave out may hold the access an
  entry allows, or change what the analyzed code reaches (a subclass, a protocol
  implementation, a store into a module's global). A run over some paths that cannot tell (the
  count of the files below the root stops at 10,000 entries, or at one it cannot read) does not
  judge. A run that does not judge says so in a note, which names some of the files it leaves
  out when it found them (a run whose count stops early names none). `--touched` analyzes the
  whole project, so an entry used outside the touched files
  counts as used.
- The files `exclude` and `extend-exclude` remove are not part of the project. To judge in a
  run over `src` only, exclude the files no contract is about, such as tests and scripts:
  `extend-exclude = ["tests", "scripts"]` makes `heki check src` a run over the whole project.
  Every other check of that configuration leaves them out too. A contract whose rule `ignore` lists (`MUT201`, `MUT203`, `MUT204`,
  `IMP201`, `MUT208`, or `EFF201`) is not judged. `--watch` and the
  language server do not report them.

## Contracts a run does not check

A run with no reports says that the declared contracts were checked (`Checked 6 file(s) (10
function(s)) with 8 rule(s) and the declared contracts for ...: no reports.`). When one was not,
it says so:

- `select`, `--select`, and `extend-select` turn no contract off. `ignore` and `--ignore` do. The
  run warns at the table of each contract they turn off, and the last line counts the others
  (`and 1 of the 2 declared contracts`), or names no contract when none was checked:
  ``warning: `lint.ignore` turns off `MUT201`, so the write-owners contract `order-status` is not checked: take `MUT2` out of `lint.ignore`, or remove the contract``.
- A contract that reports what heki cannot resolve (`unresolved`, on by default for owner
  contracts) has a second rule for it: `MUT205`, `MUT206`, `MUT207`, or `IMP202`. While `ignore`
  lists one of its two rules, the last line counts the contract as checked in part
  (`(1 in part)`). The warning names the rule that still runs when the main one is off. When the
  second is off, it comes only if the contract sets `unresolved`.
- `per-file-ignores` exempts the files it names, as written in the configuration, so there is no
  warning. The last line adds `(except where lint.per-file-ignores says)`.
- An `import-boundaries` contract whose walks reached their budget before every importer was
  judged gets a warning that counts them ([`reach`](imports.md#import-boundaries)).
- An owner contract that judged no access gets a warning when the code has accesses of the same
  names on objects of unknown type:
  ``warning: write-owners `order-status` (pyproject.toml:2) checked no write: heki ties none to its `targets`, and passes over writes of the same names on objects of unknown type; `heki inspect --contracts` counts them, `unresolved = "report"` reports each``.
  By default a contract passes over a name that another class of the project has too, so without
  annotations it may check nothing. What a class's own `__init__` does to its object does not
  count, nor does an access in a file whose `per-file-ignores` name its rule.
  There is no warning for a contract nobody touches, for one with `unresolved = "report"` or
  `"ignore"`, for targets that are no members of project classes, or in a run over a part of the
  project.
- No contract is checked in a file `exclude` or an ignore file leaves out. A note names those the
  analyzed files import ([Which files are checked](../configuration.md#which-files-are-checked)).

`unchecked-contracts = "error"` in `[tool.heki.lint]` makes each of them fail the run (exit code
`1`), and `"ignore"` hides the warnings and the note. `--watch` says the same of each result as
`heki check` does, but for the contracts that judged no access, and writes a warning once until the
configuration changes. It sees that a file left out was added or removed when an analyzed file
changes. `--diff` and a baseline update print them as warnings and fail on none. `heki inspect` and
`heki recommend` do so for the contracts `ignore` turns off.

## Several configuration files

`include` in the main configuration file (`[tool.heki]` of a `pyproject.toml`, the top level of
a `heki.toml`) lists further TOML files of contracts, read in order:

```toml
[tool.heki]
include = ["contracts/store.toml", "contracts/layers.toml"]
```

```toml
# contracts/store.toml
[groups]
store = ["pkg.store.*"]

[write-owners-defaults]
message = "write it through the store"

[[write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-writers = ["@store"]
```

- A path is relative to the file that holds `include`. It is a plain path, not a glob, so adding
  a file is an edit of the main file, and not a rooted or drive-prefixed one (`/etc/c.toml`,
  `C:\c.toml`), so the configuration reads the same in every checkout.
- An included file holds contract tables, their `<kind>-defaults` tables, `lambda-parameters`
  tables, and `[groups]`, at its top level. Every other setting (`lint`, `src`, `baseline`, `required-version`, ...) stays in
  the main file, and an included file includes nothing.
- The tables of a kind, and the `lambda-parameters` tables, are the main file's, then each
  included file's, in the order of `include`. The configuration reports, and keys a baseline, as one file holding the tables in
  that order. A table takes its own key, else the defaults table of its file, else the main
  file's.
- An included file is part of the configuration: `heki check`, `heki inspect`, `heki recommend`,
  `--watch`, and the language server read it, and a change to it reloads them as a change to the
  main file does. The pre-commit hook passes it when it is staged, and naming it in `--touched`
  shows every report. Protect it in review as you protect the main file, for example with its
  own `CODEOWNERS` line: a contract it drops or an entry it adds changes what heki allows.
- Errors (exit code 2), each at its file and line: a file that cannot be read, a glob, a path
  that is not relative, a file listed twice, the main file listed, `include` in an included file, and any setting but the
  tables above in an included file. An error in the TOML or a value of an included file names
  that file.

## Keeping a contract out of the baseline

`baseline = "never"` in a contract table keeps the reports of that contract out of a
[baseline](../adoption.md#ratchet-baselines), for a contract that lists every allowed site in its
own allowance lists. A contract without the key, or with `baseline = "allow"`, keeps the default:
a baseline records its reports like any other. Every kind of contract has the key.

```toml
[[tool.heki.write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields"]
allowed-writers = ["Store.*"]
baseline = "never"
```

- `heki check --update-baseline` writes no entry for the reports of the contract, and says how
  many it left out. Without an entry, the pooled count of a baseline entry cannot let a removed,
  unrelated site pay for a new report of the contract.
- A baseline entry that holds only reports of the contract is a configuration error: `heki check`
  (and `--update-baseline`) exits with code 2 and names the entry, and the file is not changed.
  An entry that also holds reports of another contract is fine, and counts only those.
- The reports are reported, and fail the run as they do without a baseline, whatever the baseline
  holds. `--watch`, the language server, and `heki check --generate-prompt` read the baseline the
  same way.
- A report that several contracts find stays out of the baseline when one of them has
  `baseline = "never"`.
- `baseline = "never"` in a [`<kind>-defaults` table](advanced.md#defaults-for-the-tables-of-a-kind) applies
  to every table of the kind that does not set `baseline` itself. Any other value is a
  configuration error.

## Contracts that check nothing

A contract that guards nothing, judges no code, or forbids nothing passes whatever the code does,
so it is an error of the configuration (exit code 2), whatever `unmatched-contract-entries` says:

- `targets` or `producers` that lists nothing, `scopes` of an effect boundary that lists nothing,
  and `importers = []`. A key that is left out lists nothing too, except `importers`: an import
  boundary without it judges every module.
- An effect boundary with none of `forbid`, `forbid-writes`, `forbid-reads`, and `forbid-calls`.

The lists of [groups](#named-groups) and the [defaults of a kind](advanced.md#defaults-for-the-tables-of-a-kind)
count, as they are written out first. An allowing list may be empty (`allowed-writers = []` allows
no writer).

Take such a contract out in a change of its own. heki cannot read the contracts of a `<ref>` that
has one, so `heki check --since <ref>` shows every report of a contract and says why, and
`--deny-wall-changes` fails.

## Entries that match nothing

A contract entry that names nothing guards nothing: renaming or removing what it named leaves the
contract silent. `heki check` reports each such entry, once per kind, key, and text, naming
the contracts that hold it and the existing names one part away (the same holder and a like
last part, or the same last part and a like holder), and
[`heki recommend --all`](../recommend.md) lists them. An entry of what a contract guards or confines,
its `targets`, `scopes`, `importers`, `layers`, `independent`, `entry-packages`, or `producers`,
is an error, which fails the run. An entry of the other keys (`allowed-writers`, `forbid-calls`,
`exclude`, and the like) is a warning, which leaves the exit code as the reports make it:

```console
$ heki check
error: `targets` entry `pkg.model.Field._gone_cache` of write-owners `field-caches` (from pyproject.toml:9; contract at pyproject.toml:7) names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files; `pkg.model.Field._type_cache` exists
```

- Judged, in the contracts whose rules run: the targets, `allowed-*`, `forbidden-*`, and
  `allowed-protocols` of `write-owners`, `read-owners`, and `call-owners`. The `scopes`, `forbid-writes`, and `allow-writes` of
  `effect-boundaries`. The `targets`, `invalidators`, and
  `allowed-writers` of `invalidation`.
- A `scopes` entry of an [inline-suppression `allow` table](../configuration.md#denying-inline-suppressions)
  is judged whatever rules run, as an allowed list of code, and is a warning.
- A [`lambda-parameters` table](effects.md#types-of-the-lambdas-parameters) is judged whatever
  rules run, as the passed-to table it names would be in `scopes`, but by the lambdas alone, as
  it types no function (`names no lambda passed there`). The warning is at the table: `` `lambda-parameters` table `{ passed-to = "pkg.passes.PassSpek", parameter = "when" }`
  (at pyproject.toml:12) names no class, function, or method in the analyzed files ``.
- A [selector table](advanced.md#selector-tables) is judged as a whole. It is reported when the table
  selects no class, naming the first key that leaves none (selects no class: `modules` names
  12 classes, `subclasses-of = typing.Protocol` none of them). For `decorated-with` it says
  whether the decorator marks classes outside the keys before it, decorates nothing, or names
  nothing in its project module. It is also reported when an `exclude` entry removes nothing of the
  table's selection, and when `exclude` removes all of it (selects nothing after `exclude`).
- A [function table](advanced.md#function-tables) is judged as a whole in the same way: it is
  reported when the table selects no function, naming the first key that leaves none, when an `exclude`
  entry removes nothing of the selection, and when `exclude` removes all of it.
- An [attribute table](advanced.md#attribute-tables) is reported when its `classes` selects no class (a
  class table there is judged as above), when no class it selects has a member its `attributes`
  glob names (selects no attribute: `classes` names 3 classes, `attributes = _cache*` none of
  their members), when an `exclude` entry removes none of those members, and when `exclude`
  removes all of them. Keys count in both: in a table with `key = "a"`, an entry
  `Class.attr["b"]` removes nothing and `Class.attr["a"]` removes all. The members are those the code declares or writes on the classes and
  their bases, and for `read-owners`, also the `__dict__` keys the code reads on them. When one of the classes may be given names computed at run time, which heki
  cannot list, it claims no absence unless `unmatched-contract-entries = "error"`.
- The `forbid-reads`, `allow-reads`, `forbid-calls`, and `allow-calls` of an effect boundary, the
  `producers` of `readonly-returns`, and the `exclude`, `allow-imports`, and `forbid-imports` of
  `import-boundaries`, both sides of an import pair included, may name code outside the project by its full name
  (`os.getenv`, `sys.platform`, `<stdlib>`). Their entries are judged when the first name is a
  module of the project (`pkg` of `pkg.store.run` or `pkg.db.Session`). The keys naming
  functions, methods, or attributes (`forbid-reads`, `allow-reads`, `forbid-calls`, `allow-calls`, and
  `producers`) judge a short entry too when its first name is a class or a module below the
  top level of the project (`Store.save`, `Outer.Inner.save`, `store.Store.save`), which then
  has to name a method or attribute of a project class. A dotted name is read from its top-level
  module, so one starting at a module below it (`store.Store.save`) names nothing. Other entries are not judged
  (`sys.platform`, `Gone.save` where the project has no `Gone`, `<stdlib>`, `tests.*` where
  `tests` is not analyzed). Neither are entries starting with a standard library module or a
  module the analyzed files import from outside the project. An entry of two names or more whose
  first name is close to a module of the project is judged when the entry with that module in its
  place names something: `forbid-imports = ["shpo.web.*"]` names no module, and `shop.web.*`
  exists. A producer names a function, a
  method, or an attribute of a class. A module pattern names a module of the analyzed files or a package holding one, a namespace package
  without `__init__.py` included. In `importers`, `layers`, and `independent`, whose modules a
  contract judges, it needs a module with a file. A name of a module (`pkg.db.Session`) needs the
  module to bind it, in the lists that take names.
- Only project modules can match the `importers`, `layers`, `independent`, and `relative-imports` of
  `import-boundaries`, so an entry is judged whatever its first name (`shpo.api.*`), unless that
  name is a glob (`*.api`). An entry for files the run does not analyze (`tests.*` with `tests`
  in `exclude`) names nothing.
- An `entry-packages` entry of `import-boundaries` names project packages, and is judged
  whatever its first name: it needs a package of the analyzed files with a module below it
  ("names no package with modules below it").
- A `layers` entry that names a module an earlier layer holds is an error, since a module has one
  layer. Until you fix it, heki judges the module as in both. The same holds for `independent`.
- A `call-owners` or `read-owners` target, or an `invalidators` entry of `invalidation`, whose
  first name is no module of the project may name code outside it (`importlib.invalidate_caches`).
  It is matched when the analyzed files call or read a symbol outside the project it names, and
  it is not judged when it is an `<external>` target or its first name is a module outside the
  project (one of the standard library, or one a module of the analyzed files imports at module
  level): it is a rule about any use of that code, now or later, and heki
  cannot list what such a module has. A `read-owners` target without a glob that the analyzed
  files only call (`pytest.skip`) can never match, since a call reads a name only where a library
  `__getattr__` serves it: with `unmatched-contract-entries = "error"` it is reported as naming
  "no read outside the project (only calls of it, and no library `__getattr__` heki knows serves
  it)". Any other entry is judged as above, so a misspelled class
  (`Feild.removed`) is still reported, and so is an entry naming project code a run over some
  files leaves out.
- Braces are taken first. A `{...}` group without an empty alternative lists names, each judged
  on its own: `pkg.store.Base.{a,c}` is `pkg.store.Base.a` and `pkg.store.Base.c`, and the
  report lists those that name nothing (`pkg.store.Base.c` when the class has no `c`), in one
  line for each kind of name they name none of (no class, no attribute of a class). The
  `attributes` glob of a selector table is judged the same way: `attributes = "{default,typo}"`
  reports `typo` when no class the table selects has a member it names. An entry of a list
  of `attributes` is an entry of its own: `attributes = ["default", "typo"]` reports the
  table naming `typo`. A group
  with an empty alternative is one name with its extensions, which names something when
  one of them does: `pkg.run.outer{,_v2}` when `outer` or `outer_v2` does.
- Each entry is matched as its rule matches it, against the definitions of the analyzed files:
  a function pattern names a function, method, class, or module body. A call target names a function,
  method, or class (or, with a module part, a name the module imports). A scope is a module, class, or function. A class pattern is a class.
- A `Class.attr` entry needs a project class, and an attribute the class family has: a name its
  class body binds (a method, an annotation, an assignment), one its methods or its module set
  on its instances, one of a project base, an attribute or a constant `__dict__` key the code
  writes on an object typed with the class or a subclass (a `__dict__` key only read does not
  exist, except for a `read-owners` target, which guards the reads), or one written on an object heki cannot type. A key a loop takes from a tuple, list, or set of string constants
  (`for key in ("_a", "_b")`), or from a module's tuple of them (`for key in RECORDS`), names
  each of them, a list or set only while no code changes it, and so does the key of each pair a
  generator of them gives `update` (`ns.update((key, v) for key in RECORDS)`). A module
  `__getattr__` caching what it serves (`globals()[name] = value`) leaves its module's string
  constants bound on every path known, since Python calls it only for a name the module lacks,
  unless a decorator wraps it or another module loads it (`keys.__getattr__("KEY")`).
  A class whose module stores attributes heki
  cannot name (`setattr(self, name, v)`), or that the code gives a name computed at run time,
  may have any attribute: an entry naming none of its known ones is not reported, except with
  `unmatched-contract-entries = "error"`, as one that names nothing "unless it is one the code
  names at run time". A key taken from the namespace of an instance of the class or a
  subclass (`for key, value in other.__dict__.items()`, `.keys()`, iterating it or
  `vars(other)`, also through `list`, `tuple`, `sorted`, or a copy, and
  `obj.__dict__.update(other.__dict__)`) names an attribute the instance has already, as a
  `__deepcopy__` copying it does, and a deletion adds none: neither gives the class a name. So
  does a key taken from the fields the class or a subclass declares, where a library keeps them
  (heki's catalog): a pydantic model's `model_fields`, `__pydantic_fields__`, or `__fields__`
  read on the class (`type(obj)`, `obj.__class__`, `cls`) or an instance, with their keys and
  pairs as for a namespace. A dataclass's `__dataclass_fields__` and the `name` of each of
  `dataclasses.fields(obj)`. An attrs class's `__attrs_attrs__`, `attrs.fields(cls)`, and
  `attrs.fields_dict(cls)`.
  An attribute that only a base outside the project defines matches when the code
  uses it on the class. An entry target (`Class.attr["key"]`) is judged by its attribute, and an
  items target (`Class[*]`, `Class["key"]`) names something when a class of its family derives
  from a builtin `dict`, `list`, or `set`.
- An entry whose last part is a glob is a rule about every name it may match, later ones
  included: it needs only what holds that part (`pkg.store` of `pkg.store.*`, the class of
  `Field._*`, the function of `run.*`). A holder that is a glob itself is judged by the parts
  written out before it: `pkg.zz.*` needs a module `pkg.zz` or one below it, and
  `pkg.*.run_*` needs `pkg`. A glob with no part written out before it (`*_helper`, `__*__`,
  `*.run_*`) is not judged. The entries of `allowed-protocols`, which name classes, are judged by
  the classes they match, a glob one too: `pkg.model.Missing*` names no class when no class of `pkg.model` matches it, whatever
  else the module holds, and `*Host` names no class when no project class matches it.
- The names offered are found by comparing an entry with the names that share its holder or its
  last part. A run makes at most 64 such comparisons per function and class of the project (at
  least 4,096) for all its entries, so of thousands of entries that name nothing in a large
  module only the first get names. Every entry is still reported.
- A module name in a list of code (`importers`, `scopes`, an allowed or forbidden list of
  functions) names the module's own code, not the modules below it. An entry naming only a
  package whose `__init__.py` holds no code (it is empty, or holds a docstring or comments:
  it binds, imports, and calls nothing) names nothing: `importers = ["plug.plugins"]` guards
  no import of `plug/plugins/a.py`, and the report says that `plug.plugins.*` names the package
  and the modules below it. The same holds for a package without an `__init__.py`. An empty
  package can be imported, so it can be a layer (`"plug.plugins.__init__"` in `layers`).
- An entry that names a package alone, and leaves out the modules below it, is a warning in the
  keys where that leaves reports out: `forbidden-writers`, `forbidden-readers`,
  `forbidden-callers`, `scopes`, `importers`, `layers`, `independent`, `forbid-imports`, and
  `relative-imports`:
  ``warning: `importers` entry `shop.api` of import-boundaries `api` (from heki.toml:3; contract at heki.toml:1) names only `shop/api/__init__.py`, not the 2 modules below it: write `shop.api.*` for all of them, or `shop.api.__init__` if only the package is meant``.
  In a list of functions or scopes, `{ modules = ["shop.api"] }` says that only the package is
  meant. The modules that another entry of the list names, such as `shop.*.views`, are not
  counted, and there is no warning when none is left. There is none either when an entry of the list
  starts with `shop.api.`, or when another key of the contract names `shop.api.*`.
- A target naming a submodule of a package (`pkg.api`) names it: an import binds the submodule
  on its package. A namespace package (no `__init__.py`) has no namespace heki reads, so
  `pkg.api` under one names an attribute of a class `pkg`.
- An entry of `targets`, `scopes`, `importers`, `layers`, `independent`, `entry-packages`, or
  `producers` is an error when it names nothing wholly or in part (a name of its `{...}` group, an
  `exclude` entry of its table). The warnings do not fail the run. With
  `unmatched-contract-entries = "error"` every entry is an error, with `"warning"` every entry a
  warning, and `"ignore"` turns them off. A suppression comment or a baseline does not hide them.
- Without the key, only a run over the whole project judges: one whose paths leave out Python
  files below the project root (`heki check pkg/stores`) would find unmatched the entries naming
  code in the others, and a run over some paths that cannot tell (the count of the files below
  the root stops at 10,000 entries, or at one it cannot read) does not judge either. A file
  given is checked in its project, so its run judges. With the key
  set, every run judges the files it analyzes.
- An entry written in a file `include` lists, or in a group, is judged as one written in the
  contract (braces first, a glob holder by its written-out prefix). Each warning names where
  the entry is written, in a table, an included file, or a group, and where its contracts are:
  ``warning: `allowed-writers` entry `pkg.store.gone` of write-owners `fields` (from group `store`
  at contracts/store.toml:3; contract at pyproject.toml:12) names no function or method in the
  analyzed files``. JSON output of `heki recommend` gives them as `entry_at` and
  `contracts_at`, and the places in the files `include` lists and in groups also as
  `written_at`. A group that no contract uses is reported under the same setting:
  ``warning: the group `old` (pyproject.toml:12) is used by no contract``. So is a
  [`<kind>-defaults` table](advanced.md#defaults-for-the-tables-of-a-kind) that no table takes a
  key from, as the defaults of an included file apply to the tables of that file alone.
- `--watch` does not report them. The language server logs them when it loads a folder or the
  configuration changes; an edit of the code does not log them again.

## A summary of the contracts

`heki inspect --contracts` (experimental) prints every contract of the configuration with how
many places it checked and the entries of its allowing keys, counted by what they name, lists the
entries that allow nothing, that name nothing, and that another entry of their list covers, and
shows the `<kind>-defaults` tables with how many tables take each key. It takes the options of
`heki check` that choose the files, the configuration, the rules, and the baseline, changes no
file, and exits with 0, or 2 when the configuration has an error or a file could not be read. For
a `write-owners` contract that names each method of `Store` beside `Store.*`, and a `call-owners`
contract that still allows a package the project no longer has:

```console
$ heki inspect --contracts
Contracts of heki.toml: 2 table(s), 10 allowing entry(ies) (1 module(s), 7 named, 2 pattern(s)), judged over the whole project

Contract                      Definitions  Checked  Unresolved  Violations  Baseline sites
write-owners  `order-status`            1        7           0           1               1
call-owners   `commit`                  1        3           0           2               2

Definitions: what the contract guards or judges in the analyzed files.
Checked: the places heki tied to the contract and judged, allowed ones too.
Unresolved: places that may be of the contract, where heki cannot tell the type of the object, the function called, or the module.
Violations: the checked places the contract reports now, those of the baseline too.
Baseline sites: the old violations of the contract that the baseline records.

Contract                      Allowing  Modules  Named  Patterns  Allow nothing  Name nothing  Covered
write-owners  `order-status`         8        0      7         1              1             0        6
call-owners   `commit`               2        1      0         1              1             1        0

Allowing: the entries of the allowing keys, groups, included files, and defaults written out.
Modules: a module or package (`pkg.*`). Named: one function, method, class, or attribute.
Patterns: other globs (`Store.*`) and tables.
Allow nothing: allowed no access in this run, as `unused-allowances` judges.
Name nothing: names nothing in the analyzed files, as `unmatched-contract-entries` judges.
Covered: another entry of the same list of code names everything it names, so heki reports the same without it.
Allow nothing, Name nothing, and Covered overlap (a covered entry may allow nothing too): they do not add up.

write-owners `order-status` (heki.toml:1):
  heki.toml:6   `shop.core.store.Store.pay` (named): covered by `shop.core.store.Store.*`
  heki.toml:7   `shop.core.store.Store.ship` (named): covered by `shop.core.store.Store.*`
  heki.toml:8   `shop.core.store.Store.refund` (named): covered by `shop.core.store.Store.*`
  heki.toml:9   `shop.core.store.Store.hold` (named): covered by `shop.core.store.Store.*`
  heki.toml:10  `shop.core.store.Store.release` (named): covered by `shop.core.store.Store.*`
  heki.toml:11  `shop.core.store.Store.archive` (named): allows nothing, covered by `shop.core.store.Store.*`

call-owners `commit` (heki.toml:16):
  heki.toml:19  `shop.legacy.*` (pattern): names nothing, allows nothing

Modules named one function at a time:
  write-owners `order-status`: 7 of the 7 functions of `shop.core.store`
```

- Checked counts the places heki tied to the contract, whether it allows them or not: the writes,
  reads, and calls of its targets, and the import statements of the modules an import boundary
  judges. They are the places such a contract would report if it allowed nobody. For
  `effect-boundaries` they are the calls in the code the scopes reach, of project functions and of
  functions heki knows an effect of, with the calls, writes, and reads there that the boundary
  names. For `invalidation` they are the writes it would report if no code announced them either.
  For `readonly-returns` they are the calls of its producers, with the changes it reports. An
  assignment of a property whose setter writes a target of `write-owners` counts beside the write
  in the setter. With `guarded-by`, an access that holds the lock counts in Checked alone, and one
  without it in Violations too. A place in a private helper counts there, not at the callers. A
  class's own initialization is not counted, nor is a write to an object being built that
  `fresh-objects` allows: no contract judges them. An import of a module below a package of the
  project that no analyzed file defines is counted when the contract forbids imports, and not when
  it only lists the modules it allows, since it does not judge that one.
- Unresolved counts the places that may be of the contract, where heki cannot tell the type of the
  object, or the module an import loads, and what an effect boundary cannot judge in the code its
  scopes reach, with the calls of the libraries heki knows nothing of where it forbids `unknown` or
  `pure`. They are the places it would report with
  `unresolved = "report"`, whatever its `unresolved` says, so the number is an upper bound: such an
  object may be of another class. Annotations move places from Unresolved to Checked. A place in a
  helper that one caller hands a typed object and another an untyped one is in both. So is, with
  `reach`, an import of a known module that leads to an import heki cannot name. `invalidation`
  and `readonly-returns` have no such report, so they show `-`.
- Violations counts the checked places the contract reports in this run, those of the baseline
  too, and leaves out those a comment suppresses.
- Definitions counts what the targets name in the analyzed files: attributes, module names,
  functions, and classes, with the names outside the project that the files use. An attribute or a
  function counts once, also when the targets name it through subclasses that inherit it or a module
  that imports it. One that a subclass declares again counts for that class too. For an import
  boundary it counts the modules whose imports the contract judges: not those `exclude` names, nor
  the highest layer. `effect-boundaries`, `invalidation`, and `readonly-returns` contracts show `-`.
- When the walks of an import boundary with `reach` reach their budget, a warning says how many
  modules they left. The other columns may then leave out imports of those modules. Counting
  Unresolved takes more steps than `heki check` does, so the warning may come without one there.
- A contract with Checked 0 guards nothing in this run: no checked place uses its targets, with the
  rules and the per-file ignores of the run, or heki does not know the type of the objects. The
  list "Contracts that checked nothing" says which.
- Every entry of an allowing key (`allowed-writers`, `allowed-readers`, `allowed-callers`,
  `allowed-protocols`, `allow-imports`, the `exclude` of `import-boundaries`, `allow-calls`,
  `allow-writes`, `allow-reads`) counts once in each contract that holds it, with groups,
  included files, and defaults tables written out. An entry naming a module or a package
  (`pkg.store`, `pkg.store.*`) is a module, one naming one function, method, class, or attribute
  is named (and so is `f.*` when it names only the function `f` and the code nested in it), and
  the other globs and tables are patterns. An import entry naming a module outside the project
  is a module.
- Allow nothing is judged as [`unused-allowances`](#unused-allowances) judges it, for every
  contract whose rule runs, whether the contract sets `unused-allowances` or not. Name nothing
  is judged as [entries that match nothing](#entries-that-match-nothing) are, and an entry with
  a `{...}` group of names counts only when none of them names anything.
- Covered applies to the lists of the code an access is judged in (`allowed-writers`,
  `allowed-readers`, `allowed-callers`): an entry is covered when another entry of the same list
  names every function, class body, and module body it names. An `allow-calls` entry also names
  functions outside the project, so its contract shows `-`. Of entries naming the same code,
  the first is not covered. The text names the entry that covers each, one that no other
  covers. `<tests>` covers no entry and none covers it, since it also says which calls the
  contract looks at.
- Baseline sites counts the sites that the
  [Ratchet baseline](../adoption.md#ratchet-baselines) records for each contract. Only a
  baseline of version 7 names the contracts of its entries: with an older one the column is
  `-`, and a note says that `heki baseline upgrade` rewrites it.
- Only a run over the whole project counts places and judges Allow nothing and Covered, and Name
  nothing without `unmatched-contract-entries` set, as `heki check` judges them. Another run shows
  `-` and prints the note `heki check` prints, and tells modules from other names only by the
  files it analyzes. A contract whose rules do not run shows `-` too.
- An entry of a list of code that names a package by its dotted name (`shop.core`) names the
  code of the package's `__init__.py`, not the modules below it. When it allows nothing, the
  package has modules, and the entry names no other code, the text says so: ``heki.toml:25  `shop.core` (module): allows nothing, names only the code of
  the package's `__init__.py`: `shop.core.*` names the package and the modules below it``.
- Under "Defaults tables", each [defaults table](advanced.md#defaults-for-the-tables-of-a-kind)
  is listed with each key it sets and, of the tables that would take the key from it, how many
  hold its value and which other values the others set:
  `subclasses = false  2 of 28 take it, 26 set true`. A table takes a key from the defaults table
  of its own file first, then from the main file's. The last line names the keys most of their
  tables set another value for, each with the place of its defaults table: with that value in
  the defaults table, those tables could leave the key out.
- The [`rationale` and the `owner`](index.md#why-whom-to-ask-and-what-tests-do) of the contracts in
  the second table are below it, for those that set one.
- The first table shows 20 contracts, those that checked nothing first, then those with the
  largest share of unresolved places.
- The second table shows the 20 contracts with the most entries, at most 10 entries of each, and the
  lists naming at least 3 functions or methods of one module one at a time. JSON output
  (`--output-format json`, [inspect-contracts-1](../schemas/inspect-contracts-1.json)) gives
  every contract with the `message`, `rationale`, `owner`, and `test_message` it sets, its counts
  (`matched_definitions`, `checked_sites`, `unresolved_sites`, and
  `violations` among them) and `named_by_module`, every entry with its `key`,
  `entry`, `at` (file, line, group, and reason), `granularity`, `used`, `matches`,
  `covered_by`, and `package_glob`, the `names` of a table with a
  [`{name}`](advanced.md#one-contract-for-each-package) and its values as `instances`, the `layers`
  or `independent` entries of an import boundary
  with their number of `modules`, the modules `in_no_layer`, and every defaults table with its
  `kind`, `at`, `tables`, and `keys` (each with its `value`, `tables`, `take`, and `others`).

A line of CI can fail when a contract checks nothing:

```console
$ heki inspect --contracts --output-format json | jq -e 'all(.contracts[]; .checked_sites != 0)'
```

A test over the JSON output can hold the configuration to a rule of the project: each allowance
has a reason (see [Reasons for allowances](#reasons-for-allowances)), or the entries naming one
function at a time do not grow:

```python
assert json.loads(out)["total"]["named"] <= 12885
```
