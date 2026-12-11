# Governance and baselines

Named groups, reasons for allowances, unused allowances, exempt decorators, included files, and
baseline exclusions apply across contracts. [Contracts](index.md) lists every kind and the keys
they share.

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
  entry, as in the item key of `'pkg.model:Model.fields["user@example.com"]'`.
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

[tool.heki.write-owners-defaults]
allowance-reasons = "required"

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-writers = ["@legacy-writers", "pkg.store.*"]   # an error: `pkg.store.*` has no reason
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
- `allowance-reasons = "required"` on a contract, or in its
  [defaults table](advanced.md#defaults-for-the-tables-of-a-kind), makes every entry of its allowing keys
  come from a group with a reason: `allowed-writers`, `allowed-readers`, `allowed-callers`,
  `allowed-imports`, `allowed-protocols`, `allowed-callees`, `exempt-methods`,
  `exempt-importers`, `ignored-imports`, `allow-writes`, `allow-reads`, and `exempt-writers`.
  The other keys (`targets`, `forbidden-*`, `scopes`, ...) allow nothing and are written as
  before. The
  default, `"optional"`, asks for no reason. A table `heki recommend` suggests lists its
  entries in the table, so under `"required"` move them into a group with a reason when you add
  it.
- A reason is metadata: it changes no match, no report, and no baseline key.
- Errors (exit code 2), each at its file and line: an entry of an allowing key that comes from
  no group with a reason, under `"required"`, at the table, defaults table, or group that
  writes it. A reason that is empty or only blanks. A group table with a key other than
  `reason` and `entries`. A group table without `entries` is an empty group.

## Unused allowances

An entry of an allowing key stays after the code it allowed is gone: a function that no longer
writes the target keeps its place in `allowed-writers`, and a later write there is allowed
unseen. `unused-allowances` on a `write-owners`, `read-owners`, `call-owners`,
`import-boundaries`, `invalidation`, or `effect-boundaries` contract, or in its
[defaults table](advanced.md#defaults-for-the-tables-of-a-kind), reports each entry of its allowing keys
(`allowed-writers`, `allowed-readers`, `allowed-callers`, `exempt-methods`, `allowed-protocols`,
`exempt-decorators`, `allowed-imports`, `exempt-importers`, `ignored-imports`, `exempt-writers`,
`allowed-callees`, `allow-writes`, `allow-reads`) that allowed no access the contract would
report without them, and for an `ignored-imports` pair that also stopped no step of a `reach`
walk:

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
  `exempt-methods` entry, the method. An `allowed-protocols` entry, the protocol the access
  goes through. An `exempt-decorators` entry, a function it exempts, as an `allowed-*` entry
  would. A caller of a function that is reported anyway allowed nothing.
- An `import-boundaries` entry allowed an import the contract would report with its allowing
  keys empty: an `allowed-imports` entry, a module it allows that `forbidden-imports` names or
  that the contract would not allow otherwise (an open import only with
  `unresolved = "report"`). An `ignored-imports` pair, an import it accepts, or a step of a
  walk it stops (`reach`), whatever lies past it. Each entry is judged by itself: an import that
  a pair accepts and an `allowed-imports` entry allows (a module or a name) uses both, and a walk
  judges no module it reaches only through a step it stops. An `exempt-importers` entry, a module the
  contract would report an import of, with its allowing keys empty, if the module were not
  exempt. A walk that runs out of its budget counts every `allowed-imports` and
  `ignored-imports` entry of its contract as used. The `exempt-importers` entries are judged by
  their own probe of each exempt importer, with a budget of its own, so a walk that ran out does
  not mark them: an entry is used when its probe finds something to report or runs out of its
  own budget, and an entry that matched nothing is still reported.
- An `exempt-writers` entry allowed a write that a function it names leaves unannounced on some
  path: its own, or that of a function it calls where the call leaves the write unannounced. A
  call followed by an invalidator on every path, or on an object the exempt writer builds,
  needed no entry. A private helper counts whether or not its callers announce the change.
- An `effect-boundaries` entry allowed an effect the boundary would report with its allowing
  keys empty: an `allow-writes` or `allow-reads` entry, a reached write or read `forbid-writes`
  or `forbid-reads` names (also on an object of unknown class, with `unresolved = "report"`).
  An `allowed-callees` entry, a call of a `forbid-calls` entry, an ecosystem symbol with a forbidden
  effect, or a project function the search stops at that reaches anything the boundary forbids
  when searched with its allowing keys empty. An `exempt-decorators` entry, the same for the
  functions it exempts, also a scope function it exempts. A function searched that way is
  judged without the arguments the scope passes it, so an entry can count as used for an
  effect the scope's own calls never cause. A change of a parameter (`mutates-params`) is the
  exception: it counts only where the call hands the function a parameter of the scope
  function, an object one holds, or a copy of one (then only a change below the copy's top
  level), as the report itself counts it. A reference in a lambda no scope selects marks no
  entry, as a call there does not. These searches share one budget per boundary, in proportion
  to the project's call edges: each function, call site, and callee a search checks takes a
  step of it. Once it is spent, a search does not run, or stops where it is, and the entries it
  would judge count as used.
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
  Every other check of that configuration leaves them out too. A contract whose rule does not run (`MUT201`, `MUT203`, `MUT204`,
  `IMP201`, `MUT208`, or `EFF201` left out of the selection) is not judged. `--watch` and the
  language server do not report them.

## Exempting decorators

A decorator the project writes on its functions can exempt them from a contract
(`write-owners`, `read-owners`, `call-owners`, `effect-boundaries`, `import-boundaries`,
`invalidation`) when it states why. heki ships no decorator: the contract names the decorators
that exempt, here a pytest marker:

```toml
[[tool.heki.call-owners]]
name = "no-pytest-fail"
targets = ["pytest.fail"]
forbidden-callers = ["tests.*"]
exempt-decorators = [{ name = "pytest.mark.allow_fail", reasons = "required" }]
```

```python
import pytest

@pytest.mark.allow_fail("the plugin under test calls fail")
def test_ok():
    pytest.fail("x")        # exempt

@pytest.mark.allow_fail
def test_bad():
    pytest.fail("x")        # reported; the decorator is reported too: it states no reason
```

- Each entry is a table: `name`, the decorator as the module that defines it names it, and
  `reasons`, `"required"` (the default) or `"optional"`. Under `"required"` a decorator states a
  reason when it is a call with exactly one argument, a string literal that is not blank, and no
  keyword. One without a reason exempts nothing from that contract and is reported
  (`exemption-without-reason`, an error, at the decorator). Under `"optional"` the bare decorator
  exempts too.
- A function carries the decorator when pytest applies the marker to it: written on the
  function, on a class around it (pytest applies a class's marks to its methods), or through a
  `pytestmark = ...` of its class or module (one value, or a list or tuple of them). Only the
  value the body ends with counts: a `pytestmark` assigned under a condition, in a loop or a
  `try`, or changed after its assignment (`+=`) exempts nothing. A function nested in another
  function's body carries only its own decorators. A mark on one case
  (`pytest.param(..., marks=...)`) exempts nothing.
- The decorator is resolved as any name is: `import pytest`, `from pytest import mark`, or
  `mark = pytest.mark` followed by `@mark.allow_fail("...")` all name `pytest.mark.allow_fail`.
  A decorator heki cannot resolve exempts nothing, and a name no decorator resolves to matches
  nothing.
- The function counts as an allowed function of the contract, with the same path rules as
  `allowed-*`: a nested scope that only runs inside it is judged with it, and a helper that only
  runs inside exempt functions is allowed, in another module too.
- For an `effect-boundaries` contract the function is an allowed callee (`allowed-callees`):
  a scope function carrying the decorator, and the scopes nested in it, are not searched, and
  a search does not go into a callee carrying it. For `import-boundaries`, the imports in the
  function's body and in the scopes nested in it are accepted. For `invalidation`, the function
  is an exempt writer (`exempt-writers`).
- `heki check --report-suppressed` lists each report a decorator hid, with
  `directive.kind = "decorator"` at the decorator: the one on the report's function, or on the
  nearest function whose exemption reaches it (the exempt caller of a helper, the exempt callee
  of an effect boundary's scope function). The reports are found by a second analysis with
  every `exempt-decorators` emptied, made only when a contract lists one.
- With [`lint.report-unused-suppressions`](../configuration.md#unused-suppressions), `heki check` over the whole
  project reports each exempting decorator that hid no report of a contract listing it, and
  fails:

  ```text
  error: `pytest.mark.allow_fail` at tests/test_x.py:13:2 exempted no report of a contract that lists it (`lint.report-unused-suppressions`)
  ```

  A decorator counts as used when a hidden report is in a function carrying it, in a scope
  nested in one, or in a function one runs (for an effect boundary, a function running one).
  `--watch` and the language server do not report it.
- The report of a decorator without a reason is made whatever rules run, wherever a contract
  lists it under `"required"`. Like `suppression-without-code`, a suppression comment cannot hide
  it and a baseline can record it.
- `heki inspect` shows the role `exempt-by-decorator` of a function a contract's decorators
  exempt.
- The key can be set in a [defaults table](advanced.md#defaults-for-the-tables-of-a-kind), and
  `unused-allowances` reports an entry that exempted no access.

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
- An included file holds contract tables, their `<kind>-defaults` tables, and `[groups]`, at its
  top level. Every other setting (`lint`, `src`, `baseline`, `required-version`, ...) stays in
  the main file, and an included file includes nothing.
- The tables of a kind are the main file's, then each included file's, in the order of
  `include`. The configuration reports, and keys a baseline, as one file holding the tables in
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

## Entries that match nothing

A contract entry that names nothing guards nothing: renaming or removing what it named leaves the
contract silent. `heki check` warns about each such entry, once per kind, key, and text, naming
the contracts that hold it and the existing names one part away (the same holder and a like
last part, or the same last part and a like holder), and
[`heki recommend`](../recommend.md) lists them:

```console
$ heki check
warning: `targets` entry `pkg.model.Field._gone_cache` of write-owners `field-caches` (from pyproject.toml:9; contract at pyproject.toml:7) names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files; `pkg.model.Field._type_cache` exists
```

- Judged, in the contracts whose rules run: the targets, `allowed-*`, `forbidden-*`,
  `exempt-methods`, `allowed-protocols`, and `forbid-cached-property-on` of `write-owners`,
  `read-owners`, and `call-owners`. The `scopes`, `forbid-writes`, and `allow-writes` of
  `effect-boundaries`. The `targets`, `invalidators`, and
  `exempt-writers` of `invalidation`.
- A [selector table](advanced.md#selector-tables) is judged as a whole. It warns when the table
  selects no class, naming the first key that leaves none (selects no class: `modules` names
  12 classes, `subclasses-of = typing.Protocol` none of them). For `decorated-with` it says
  whether the decorator marks classes outside the keys before it, decorates nothing, or names
  nothing in its project module. It also warns when an `exclude` entry removes nothing of the
  table's selection, and when `exclude` removes all of it (selects nothing after `exclude`).
- A [function table](advanced.md#function-tables) is judged as a whole in the same way: it warns
  when the table selects no function, naming the first key that leaves none, when an `exclude`
  entry removes nothing of the selection, and when `exclude` removes all of it. A table reading a
  source also names each row whose method, of the class the row names, is no function the table
  selects (`pkg.store.Archive.save`), even when another row names the same method of a class that
  has it.
- An [attribute table](advanced.md#attribute-tables) warns when its `classes` selects no class (a
  class table there is judged as above), when no class it selects has a member its `attributes`
  glob names (selects no attribute: `classes` names 3 classes, `attributes = _cache*` none of
  their members), when an `exclude` entry removes none of those members, and when `exclude`
  removes all of them. Keys count in both: in a table with `key = "a"`, an entry
  `Class.attr["b"]` removes nothing and `Class.attr["a"]` removes all. The members are those the code declares or writes on the classes and
  their bases, and for `read-owners`, also the `__dict__` keys the code reads on them. When one of the classes may be given names computed at run time, which heki
  cannot list, it claims no absence unless `unmatched-contract-entries = "error"`. A table
  naming its member or key through a [string constant](advanced.md#keys-named-through-a-constant)
  heki cannot read warns with the reason and the constants with names like it (selects
  nothing: `pkg.keys.CACHE_KEYS` is no string constant (its module binds no such name);
  `pkg.keys.CACHE_KEY` exists).
- The `forbid-reads`, `allow-reads`, `forbid-calls`, and `allowed-callees` of an effect boundary, the
  `producers` of `readonly-returns`, and the keys of `import-boundaries` (`importers`,
  `exempt-importers`, `allowed-imports`, `forbidden-imports`, `relative-imports`, and both sides
  of an `ignored-imports` pair) may name code outside the project by its full name
  (`os.getenv`, `sys.platform`, `<stdlib>`). Their entries are judged when the first name is a
  module of the project (`pkg` of `pkg.store.run` or `pkg.db.Session`). The keys naming
  functions, methods, or attributes (`forbid-reads`, `allow-reads`, `forbid-calls`, `allowed-callees`, and
  `producers`) judge a short entry too when its first name is a class or a module below the
  top level of the project (`Store.save`, `Outer.Inner.save`, `store.Store.save`), which then
  has to name a method or attribute of a project class. A dotted name is read from its top-level
  module, so one starting at a module below it (`store.Store.save`) names nothing. Other entries are not judged
  (`sys.platform`, `Gone.save` where the project has no `Gone`, `<stdlib>`, `tests.*` where
  `tests` is not analyzed). Neither are entries starting with a standard library module or a
  module the analyzed files import from outside the project. A producer names a function, a
  method, or an attribute of a class. A module pattern names a module of the analyzed files or a package holding one, a namespace package
  without `__init__.py` included. A name of a module (`pkg.db.Session`) needs the module to bind it, in the lists that take names.
- An `entry-packages` entry of `import-boundaries` names project packages, and is judged
  whatever its first name: it needs a package of the analyzed files with a module below it
  ("names no package with modules below it").
- A `call-owners` or `read-owners` target whose first name is no module of the project may name
  code outside it. It is matched when the analyzed files call or read a symbol outside the
  project it names, and it is not judged when it is an `<external>` entry or its first name is a
  module outside the project (one of the standard library, or one a module of the analyzed files
  imports at module level): it is a rule about any use of that code, now or later, and heki
  cannot list what such a module has. A `read-owners` target without a glob that the analyzed
  files only call (`pytest.skip`) can never match, since a call reads a name only where a library
  `__getattr__` serves it: with `unmatched-contract-entries = "error"` it is reported as naming
  "no read outside the project (only calls of it, and no library `__getattr__` heki knows serves
  it)". Any other entry is judged as above, so a misspelled class
  (`Feild.removed`) is still reported, and so is an entry naming project code a run over some
  files leaves out.
- Braces are taken first. A `{...}` group without an empty alternative lists names, each judged
  on its own: `pkg.store.Base.{a,c}` is `pkg.store.Base.a` and `pkg.store.Base.c`, and the
  warning lists those that name nothing (`pkg.store.Base.c` when the class has no `c`), in one
  line for each kind of name they name none of (no class, no attribute of a class). The
  `attributes` glob of a selector table is judged the same way: `attributes = "{default,typo}"`
  warns about `typo` when no class the table selects has a member it names. An entry of a list
  of `attributes` is an entry of its own: `attributes = ["default", "typo"]` warns about the
  table naming `typo`. A group
  with an empty alternative is one name with its extensions, which names something when
  one of them does: `pkg.run.outer{,_v2}` when `outer` or `outer_v2` does.
- Each entry is matched as its rule matches it, against the definitions of the analyzed files:
  a function pattern names a function, method, class, or module body. A call target names a function,
  method, or class (or, with a module part, a name the module imports), and one with an
  argument list one that takes each parameter the list names. An exempt method is a method's
  name. A scope is a module, class, or function. A class pattern is a class.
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
  `*.run_*`) is not judged. The entries of the keys that name classes (`universe`,
  `forbid-cached-property-on`, `allowed-protocols`) are judged by the classes they match, a glob
  one too: `pkg.model.Missing*` names no class when no class of `pkg.model` matches it, whatever
  else the module holds, and `*Host` names no class when no project class matches it.
- The names offered are found by comparing an entry with the names that share its holder or its
  last part. A run makes at most 64 such comparisons per function and class of the project (at
  least 4,096) for all its entries, so of thousands of entries that name nothing in a large
  module only the first get names. Every entry is still reported.
- With `inherited-contract-entries = true`, a `Class.attr` entry that `Class` itself declares
  nothing named `attr` for (no class-body name, no attribute its methods or module set), while a
  project base does, is reported too, with the base: ``names no attribute, method, or `__dict__`
  key declared on `pkg.Child` in the analyzed files (declared on `Base`)``. A table that names the
  declaring class of each attribute can then check it. An entry on the declaring class, a glob,
  and a class that gets attributes named at run time are not reported.
- A target naming a submodule of a package (`pkg.api`) names it: an import binds the submodule
  on its package. A namespace package (no `__init__.py`) has no namespace heki reads, so
  `pkg.api` under one names an attribute of a class `pkg`.
- The warnings do not fail the run. With `unmatched-contract-entries = "error"` they are errors,
  which fail it, and `"ignore"` turns them off. A suppression comment or a baseline does not
  hide them.
- Without the key, only a run over the whole project judges: one whose paths leave out Python
  files below the project root (`heki check pkg/stores`) would find unmatched the entries naming
  code in the others, and a run over some paths that cannot tell (the count of the files below
  the root stops at 10,000 entries, or at one it cannot read) does not judge either. A file
  given is checked in its project, so its run judges. With the key
  set, every run judges the files it analyzes.
- An entry written in a file `include` lists, or in a group, is judged as one written in the
  contract (braces first, a glob holder by its written-out prefix). Each warning names where
  the entry is written, in a table, an included file, or a group, and where its contracts are,
  or the places their [`source` and `entry-sources`](advanced.md#where-a-contract-is-defined) name:
  ``warning: `allowed-writers` entry `pkg.store.gone` of write-owners `fields` (from group `store`
  at contracts/store.toml:3; contract at pyproject.toml:12) names no function or method in the
  analyzed files``. JSON output of `heki recommend` gives them as `entry_at` and
  `contracts_at`, and the places in the files `include` lists and in groups also as
  `written_at`. A group that no contract uses is reported under the same setting:
  ``warning: the group `old` (pyproject.toml:12) is used by no contract``.
- `--watch` and the language server do not report them.
