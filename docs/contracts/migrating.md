# Migrating contracts

A configuration that writes a contract form or key heki no longer reads fails every command that
reads it with exit code 2, and the help of the error says what to write instead. This page lists
these changes for each release, in the order to apply them.

- For a configuration that heki 0.30 to 0.33 reads, follow [From heki 0.33](#from-heki-033).
- For one that heki 0.29 reads, follow [From heki 0.29](#from-heki-029), then
  [From heki 0.33](#from-heki-033).
- For one that heki 0.28 reads, rewrite it as [From heki 0.28](#from-heki-028) says, then as
  the two sections above say. Run `heki baseline upgrade` once, after all of them.
- For a project that checks its imports with import-linter or tach, see
  [From import-linter](#from-import-linter) or [From tach](#from-tach).

## From heki 0.33

In heki 0.34.0 the import lists follow the rule of the other key names: a noun names the code
that acts (`allowed-writers`, `forbidden-callers`), and a verb names what it may reach
(`allow-calls`, `forbid-writes`, `forbid-imports`). The functions of `lint.exceptions.entries`
are dotted names, as in contracts. For a configuration that heki 0.33 reads:

1. Write each entry of the [table below](#renamed-keys-and-forms) in its new spelling. A renamed
   key is an error that names its new spelling, one at a time. The entries with a colon come out
   together in one error, with the new spelling of each.
2. If the project commits a summary snapshot (`.heki-summary-snapshot.json`), run
   `heki snapshot --write` over the whole project and commit the file. heki 0.33 wrote version 1,
   and 0.34.0 reads version 2. Until then `heki check` and `heki baseline upgrade` stop with exit
   code 2 when `IMP107` (default in 0.34.0, now experimental opt-in) or `MUT103` is enabled, the
   two rules that read the file.
   With neither enabled the run does not stop, but write the file again all the same: it is read
   once one of them is enabled. A project that uses `MUT103` enables it in the configuration
   before writing, as the file holds the effect summaries only then
   ([Effect snapshots](../adoption.md#effect-snapshots-mut103)). Where CI compares with a file
   given to `--snapshot`, write that file with heki 0.34.0 too. A script that reads the file finds
   its schema under the name `summary-snapshot-2`
   (`heki check --output-format-json-schema summary-snapshot-2`).
3. Run `heki check`. Baseline entries do not move: an `IMP201` entry is keyed by the module
   imported, not by the key that forbids it. Two changes of 0.34.0 may add reports. An owner
   table that leaves out `unresolved` takes `"unique"`, which reports an access of a target's
   name on an object of unknown class when only the targets' classes have the name
   (`unresolved = "ignore"` keeps the old reports). An entry of `targets`, `scopes`,
   `importers`, or `producers` that names nothing in the analyzed files is an error: fix or
   remove the entry.
4. An entry that names only a package whose `__init__.py` holds no code names nothing too. The
   name of a module never named the modules below it, so such an entry guarded or allowed
   nothing, and heki 0.33 did not say so. Where the package has modules below it, write
   `pkg.plugins.*` for `pkg.plugins`, which names the package and those modules. Otherwise
   remove the entry. In a list of functions, such as `allowed-writers` and `allowed-callers`, it
   is a warning, and the run goes on. The contract guards the modules below the package from
   then on, so it may report code there for the first time.

### Renamed keys and forms

| Written before | Where | Write now |
| -------------- | ----- | --------- |
| `allowed-imports` | `import-boundaries` | `allow-imports`, with the same entries |
| `forbidden-imports` | `import-boundaries` | `forbid-imports`, with the same entries |
| `module:name` | `lint.exceptions.entries` | `module.name`, the dotted name contracts use |

### Other changes that stop a run

| In the project | Exit code | The error says | What to do |
| -------------- | --------- | -------------- | ---------- |
| `.heki-summary-snapshot.json` of version 1, with `IMP107` or `MUT103` enabled | 2 | `the summary snapshot has version 1` | `heki snapshot --write` |
| `importers = ["pkg.plugins"]` over an empty `pkg/plugins/__init__.py` | 1 | `names only the package` | `importers = ["pkg.plugins.*"]` |
| `scopes = ["pkg.plugins"]` over an empty `pkg/plugins/__init__.py` | 1 | `names only the package` | `scopes = ["pkg.plugins.*"]` |

## From heki 0.29

In heki 0.30.0 each contract key has one spelling, a contract without `name` is named by its
subject, a token forbids the reads of environment variables, and an import contract whose walks
stop early says so. For a configuration that heki 0.29 reads, in this order:

1. Write each entry of the [table below](#renamed-keys-values-and-forms) in its new spelling.
   `heki check` names what is left. A renamed key or value is an error that names its new
   spelling, one at a time. The forms with a colon come out together in one error, with the new
   spelling of each entry.
2. A boundary that lists the reads of environment variables by hand can forbid the new token
   `reads-environment-variables` in their place. The token forbids the four entries below. Where
   the lists held all four, it reports the same functions, one report for each function, where
   the lists gave one for each name read. Where they held some of them, it also reports the reads
   of the others. Make this change before step 5, which moves the baseline entries of these
   reports to the token.

   ```toml
   # 0.29
   forbid-calls = ["os.getenv", "os.getenvb"]
   forbid-reads = ["os.environ", "os.environb"]

   # 0.30
   forbid = ["reads-environment-variables"]
   ```

3. A contract without `name` is named by its subject now, as
   [Contracts without a name](#contracts-without-a-name) says. Where two contracts of one kind get
   the same name, `heki check` stops with an error that asks to give one of them a `name`.
4. Run `heki check`. An `import-boundaries` contract with `reach` whose walks stop at their budget
   before every importer is judged gives a warning now. It names the contract, the number of
   importers judged, and the first of those left, which get no report. heki 0.29 gave them no
   report and no warning. The warning does not fail the run
   ([`import-boundaries`](imports.md#import-boundaries)).
5. Run `heki baseline upgrade` once on unchanged code, as after every release
   ([After upgrading heki](../adoption.md#after-upgrading-heki)). It moves these entries to their
   new keys and keeps their group and reason (`re-keyed, target changed`).
   - The entry of a target written `pkg.*:NAME` moves to the key of
     `{ modules = ["pkg.*"], names = ["NAME"] }`.
   - The `EFF201` entries of an effect boundary without a name move to its new name.
   - An `EFF201` entry of `writes-environment` moves to `writes-environment-variables`.
   - A boundary that forbids both `reads-environment` and `import-probes` reports an import probe
     under `import-probes` now. Its entry moves there. A function that probes and also reads the
     environment has a report under each token, and the upgrade records the new one in the group
     `heki-<version>` for review.
   - The entries of the reports of step 2 move to `reads-environment-variables`. A function that
     calls `os.getenv` and reads `os.environ` had two entries and has one report now, which the
     upgrade records in `heki-<version>`.

### Renamed keys, values, and forms

| Written before | Where | Write now |
| -------------- | ----- | --------- |
| `exempt-importers` | `import-boundaries` | `exclude`, with the same module patterns |
| `ignored-imports` | `import-boundaries` | `exclude`, its import pair tables beside the module patterns of the importers the contract leaves out |
| `exempt-writers` | `invalidation` | `allowed-writers`, with the same entries |
| `classes` | a [function table](advanced.md#function-tables), `{ ... }` | the classes by their full dotted name in `subclasses-of`, `{ subclasses-of = ["pkg.Base"], methods = "run" }`, which takes in their subclasses as the old key did, by their decorators in `decorated-with`, `{ decorated-with = ["pkg.registry.register"], methods = "run" }`, or the methods by their qualified name in `names`, `{ names = ["*Host.run"] }`. A class table with `decorated-with` in `classes` took in the subclasses of the classes the decorators mark. The function table selects the methods of the marked classes alone, and a table with `subclasses-of` names the others. |
| `"reads"` | `references`, of a call contract or an effect boundary | `"all"`, which counts the same uses |
| `writes-environment` | `forbid` | `writes-environment-variables`, which forbids the same changes. Its reports name the new token |
| `pkg.*:NAME` | a key that names attributes, such as `targets` and `forbid-reads`, and the other read and write lists of a boundary | `{ modules = ["pkg.*"], names = ["NAME"] }`, a [table of module names](advanced.md#tables-of-module-names) with the same glob and name, one table for each name |
| `module:[!<]*` | the scopes of `lint.inline-suppressions` | `{ modules = ["module"], exclude = ["module.<module>"] }`, a [function table](advanced.md#function-tables) of every function and class of the module without its body |
| `pkg.*:[!<]*` | the scopes of `lint.inline-suppressions` | `{ modules = ["pkg.?*"], exclude = ["<module>"] }` |

A contract's `exclude` replaces the `exclude` of `[tool.heki.import-boundaries-defaults]`, as
`exempt-importers` and `ignored-imports` each replaced the same key of the defaults table. Where
the defaults table set one of the two keys and a contract the other, the contract's `exclude`
lists the entries of both.

### Contracts without a name

A contract without `name` is named by the first entry of its subject and the count of the others,
as `pkg.models.Order.status +2` ([Naming a contract](index.md#naming-a-contract)). Reports,
`contract_locations`, and the `contracts` of baseline entries name it so. heki 0.29 named it by
its position, as in "the `write-owners` contract at position 2".

In a file before version 8, the `EFF201` target of an effect boundary starts with its name, so the
`EFF201` entries of a boundary without a name have new keys. `heki baseline upgrade` finds the boundary of each entry
by the position the entry names in `contracts`, and in a file before version 7, whose entries
name no contract, it takes the one boundary without a name. Two boundaries without a name that
forbid the same call shared one entry, which named both positions. Each boundary has its own
report now, and the entry moves to the key of each. A boundary given a `name` since, as one of
two boundaries with the same derived name must be, takes its entries by its position in the same
way. No other rule's key holds a contract name, and the upgrade writes the new names into the
`contracts` of their entries. It writes version 8, whose keys hold no contract name at all
([Ratchet baselines](../adoption.md#ratchet-baselines)).

## From heki 0.28

In heki 0.29.0 contract names are written in one dotted notation, read as Python reads a dotted
name, and `pkg.*` names a package with everything below it. An effect boundary lists what it
forbids in `forbid-writes`, `forbid-reads` and `forbid-calls`, with the exceptions beside them.
The forms with a module part (`pkg.mod:name`) and the keys that a project test checks better are
removed.

### Steps

1. Rewrite the configuration with the [table below](#removed-forms-and-keys), and read the
   [names that still parse but read differently](#names-that-read-differently), and
   [class names and `exclude`](#class-names-and-exclude).
2. Run `heki check`. A removed key is an unknown key, and its error says what to write instead,
   one key at a time. Once no removed key is left, the removed forms of names come out in one
   error. It counts the entries of each form and names the first three of each with how each is
   written now. `heki check --output-format json` lists every entry in the `entries` of the
   error object, with its key, its place, and the new spelling in `instead`.
3. When `heki check` runs again, go on with [From heki 0.29](#from-heki-029). Its
   `heki baseline upgrade` moves the baseline entries of these changes too. An entry whose
   contract now names its target another way is re-keyed and keeps its group and reason
   (`re-keyed, target changed`) when one new report takes its place. When several do, as
   `Order.status` and `Order.total` for an entry of `Order.*`, the entry is removed and the new
   reports are recorded in the group `heki-<version>` for review. The entries of `EFF202` are
   removed.

### Removed forms and keys

This table lists what 0.29.0 removed. What 0.30.0 removed, `pkg.*:NAME` and the colon forms of
inline-suppression scopes among it, is in
[Renamed keys, values, and forms](#renamed-keys-values-and-forms).

The help of each error writes the old forms with the names below, `module` for a module, `pkg`
for a package, `name` for a name in it, `F` for a callable and `param` for its parameter. The
lists of code are `scopes`, `allowed-writers`, `allowed-readers`, `allowed-callers`,
`forbidden-writers`, `forbidden-readers`, `forbidden-callers`, `allow-calls`, and the
`scopes` of an
[inline-suppression allow table](../configuration.md#denying-inline-suppressions). A key of
a [defaults table](advanced.md#defaults-for-the-tables-of-a-kind) gives the same error as in a
contract table. Where the new form does not select the same code in every project, the help says
how it differs after the form.

| Written before | Where | Write now |
| -------------- | ----- | --------- |
| `module:name` | every key, such as `targets`, `scopes`, `allowed-writers`, `guarded-by`, `forbidden-imports` and the scopes of `lint.inline-suppressions` | `module.name`. In a list of code a class named this way also allows its methods, which the colon form left out ([one class body](#class-names-and-exclude)). |
| `module:<module>` | a list of code, such as `scopes` and `allowed-writers` | `module.<module>` |
| `module:*` | a list of code, such as `allowed-writers` and the scopes of `lint.inline-suppressions` | `module` |
| `module:*` | `scopes` and `allow-calls`, where it left the module body out but not the code nested in it | `{ modules = ["module"], exclude = ["module.<module>"] }`, and `module.<module>.<locals>.*` too when the module body has code nested in it. In scopes they check the class bodies too, which `module:*` left out ([one class body out](#class-names-and-exclude)). |
| `module:*` | another key, such as `targets`, `guarded-by`, `call-owners.targets`, `forbid-reads`, `forbid-calls`, `allowed-protocols`, `producers`, `invalidators` and `forbidden-imports` | what it named there: `module.?*`, the names the module binds, or `{ modules = ["module"] }`, a table of its functions or classes |
| `pkg.*:*` | `scopes` and `allow-calls` | `{ modules = ["pkg.?*"], exclude = ["<module>"] }`, and `pkg.*.<module>.<locals>.*` too when a module body has code nested in it. In scopes they check the class bodies too, which `pkg.*:*` left out ([one class body out](#class-names-and-exclude)). |
| `pkg.*:*` | a key that takes function or class tables, such as `allowed-writers`, `invalidators`, `allowed-protocols`, `call-owners.targets` and the scopes of `lint.inline-suppressions` | `{ modules = ["pkg.?*"] }` |
| `pkg.*:*` | `producers` and `forbidden-imports` | `pkg.?*.?*` |
| `pkg.*:*` | `forbid-calls` | `pkg.*` |
| `pkg.*:*`, `pkg{,.*}:*` | a key that names attributes and names of modules, such as `targets` and `forbid-reads`, and the other read and write lists of a boundary | `pkg.*`, every name of the package and of the modules below it. It names the names the package binds too, which `pkg.*:*` left out. |
| `pkg.*:name` | a key that takes function or class tables, such as `scopes`, `allow-calls`, `allowed-writers`, `invalidators`, `allowed-protocols`, `call-owners.targets` and the scopes of `lint.inline-suppressions` | `{ modules = ["pkg.?*"], names = ["name"] }` |
| `pkg.*:name` | another key naming code or modules, such as `producers`, `forbid-calls` and `forbidden-imports` | `pkg.*.name` |
| `name{,.*}` | every key, such as `targets`, `scopes` and `allowed-writers` | `name.*` |
| `module:name{,.*}` | every key, such as `targets`, `scopes` and `allowed-writers` | `module.name.*` |
| `module:[!<]*` | a key that takes [function tables](advanced.md#function-tables), such as `scopes`, `allowed-writers`, `invalidators` and `allow-calls` | `{ modules = ["module"], exclude = ["module.<module>"] }`. In scopes it checks the class bodies too, which `module:[!<]*` left out ([one class body out](#class-names-and-exclude)). |
| `pkg.*:[!<]*` | a key that takes function tables, such as `scopes`, `allowed-writers`, `invalidators` and `allow-calls` | `{ modules = ["pkg.?*"], exclude = ["<module>"] }`. In scopes it checks the class bodies too, which `pkg.*:[!<]*` left out ([one class body out](#class-names-and-exclude)). |
| `module:F(param)`, `module:F(param)<lambda>`, `module:F(param, KEY="GLOB")` | `scopes` | `{ passed-to = "module.F", parameter = "param" }`, a [passed-to table](effects.md#functions-and-lambdas-a-call-passes) that names the callable where it is defined. It selects the functions and lambdas its calls pass in every module, with no argument filter. |
| `module:<lambda>`, `module:VALUE:<lambda>` | `scopes` | a passed-to table for the call the lambdas are passed to, `{ passed-to = "module.F", parameter = "param" }` |
| `F(key="v")`, `*(stacklevel>2)`, `<any>.split("#")` | `call-owners.targets`, `forbid-calls` | a [project test](project-checks.md#a-test-over-the-records) that checks the arguments with `ast` at the calls `heki inspect --project` lists (`calls`), or over every call for `*(...)` and `<any>`. The callee alone stays in the key only when every call of it is forbidden. |
| `write-targets` | `effect-boundaries` | `forbid-writes` where `forbid` held `"writes-targets"`, and nothing without that token, where the list forbade nothing |
| `write-universe` | `effect-boundaries` | `forbid-writes`, with the exceptions in `allow-writes` |
| `read-targets` | `effect-boundaries` | `forbid-reads` where `forbid` held `"reads-targets"`, and nothing without that token, where the list forbade nothing |
| `read-universe` | `effect-boundaries` | `forbid-reads`, with the exceptions in `allow-reads` |
| `call-targets` | `effect-boundaries` | `forbid-calls` where `forbid` held `"calls"`, and nothing without that token, where the list forbade nothing |
| `writes-targets` | `forbid` | nothing, as `forbid-writes` forbids what it lists by itself |
| `reads-targets` | `forbid` | nothing, as `forbid-reads` forbids what it lists by itself |
| `calls` | `forbid` | nothing, as `forbid-calls` forbids what it lists by itself |
| `allowed-callees` | `effect-boundaries`, `effect-boundaries-defaults` | `allow-calls`, with the same meaning, its entries in the forms heki reads now (`module:name` is written `module.name`, as the rows above show) |
| `import-probes` | `effect-boundaries` | `"import-probes"` in `forbid` for `"report"`, and nothing for `"allow"`, the default |
| `exempt-methods` | `write-owners`, `read-owners`, `call-owners` | the methods in `allowed-writers`, `allowed-readers` or `allowed-callers`, by name as a function table (`{ methods = "__deepcopy__" }`) |
| `protocol-subclasses` | `write-owners`, `read-owners`, `call-owners` | nothing, as an `allowed-protocols` entry takes in the subclasses of the protocols it matches. A selector table leaves classes out with `exclude` (`{ names = ["*Host"], exclude = ["pkg.Impl"] }`). |
| `allowed-writers-marked-by` | `write-owners` | a [project test](#checks-that-move-to-a-project-test) that reads the configuration and checks what `allowed-writers` names |
| `allowed-writers-decorated-by` | `write-owners` | a [project test](#checks-that-move-to-a-project-test) that reads the configuration and the code with `ast` and checks the decorators of the functions `allowed-writers` names |
| `forbid-cached-property-on` | `write-owners` | a [project test](#checks-that-move-to-a-project-test) that finds no `functools.cached_property` in `vars(cls)` of the classes and of their subclasses (`cls.__subclasses__()`) |
| `unlisted-attributes`, `universe` | `write-owners` | a [project test](project-checks.md#a-test-over-the-records) over the writes `heki inspect --project` lists (`writes.attrs`), which checks the attributes the code writes |
| `unlisted-dict-keys` | `write-owners` | a [project test](project-checks.md#a-test-over-the-records) over the writes `heki inspect --project` lists (`writes.attrs`), which checks the `__dict__` keys the code writes |
| `path-boundaries`, `path-boundaries-defaults` | `[tool.heki]` | a [project test](project-checks.md) or a fixture that keeps the tests off the files below a directory |
| `EFF202`, `path-boundary-violation` | `lint.select`, `lint.extend-select`, `lint.ignore`, `lint.per-file-ignores`, `lint.severity` | the same project test or fixture, as the rule `EFF202` is gone with its contract |
| `lambda-parameters` | `effect-boundaries`, `effect-boundaries-defaults` | a top-level `[[tool.heki.lambda-parameters]]` table for each passed-to table of the boundary's scopes, with its `passed-to` and `parameter`, and the classes in `classes` |
| `self-type` | `effect-boundaries`, `effect-boundaries-defaults` | a `[[tool.heki.lambda-parameters]]` table with the `passed-to` and `parameter` of the boundary's passed-to table, and the class as the first entry of `classes` |
| `allowance-reasons` | every contract table, such as `write-owners`, `effect-boundaries` and `import-boundaries` | nothing, as a group's `reason` (`name = { reason = "...", entries = [...] }`) is still shown with the reports of its entries. A [project test](#checks-that-move-to-a-project-test) over the configuration can require one for each allowance. |
| `exempt-decorators` | every contract table, such as `write-owners` and `effect-boundaries` | the exempted functions in an allowing key of the contract, or a `# heki: ignore[CODE]` comment on the line of a report, which `--report-suppressed` lists |
| `include-overrides` | every contract table, such as `write-owners` and `call-owners` | a [function table](advanced.md#function-tables) naming a method and its overrides, `{ subclasses-of = ["pkg.Base"], methods = "run" }` |
| `source`, `entry-sources` | every contract table, such as `read-owners` and `import-boundaries` | the contract and its entries written in the configuration, where their reports point |
| `[sources]` | `[tool.heki]`, and the top level of an included file | the entries listed in the contract, or a [project test](project-checks.md#a-test-over-the-records) over `heki inspect --project` that checks the rows of the code's table |
| `source`, `where` | a [selector table](advanced.md#selector-tables), `{ ... }` | the entries the rows named, or a project test over `heki inspect --project` that checks the rows |
| `{ field = "NAME" }` | `classes` and `methods` of a selector table | the names written in the table, or a project test over `heki inspect --project` that checks the rows |
| `{ attr = "MODULE.NAME" }` | `key` and `attributes` of an [attribute table](advanced.md#attribute-tables) | the text of the constant, `key = "..."` or `attributes = "..."`. `unmatched-contract-entries` names an entry that matches nothing. |
| `importer -> imported` | `import-boundaries.exclude` | a pair table, `{ importer = "importer", imported = "imported" }` |
| `inherited-contract-entries` | `[tool.heki.lint]` | a [project test](#checks-that-move-to-a-project-test) over the configuration that requires a `Class.attr` entry to name the class that declares `attr` |

The help of `lambda-parameters` writes out each table from the configuration as heki reads it,
the included files and the defaults table taken in. Where two boundaries type one passed-to
table, the table takes the first boundary's classes, as the first table selecting a lambda types
it. A boundary whose scopes hold no passed-to table typed nothing and needs no table.

A lambda that no call receives is a scope nested in the code that holds it. The name of that
code covers it, and `module.<module>.<locals>.<lambda>` names the lambdas of the body of a module.

`heki rule --removed` lists `EFF202` with the other rule codes heki no longer has. A
`# heki: ignore[EFF202]` comment suppresses nothing now.

### Names that read differently

These names still parse, so no error points at them.

- A bare module in `scopes` (`pkg`) names its own code, which for a package is
  `pkg/__init__.py`. It named the code of its submodules too before. Write `pkg.*` for the
  package and everything below it ([How names are read](index.md#how-names-are-read)).
- `pkg.*` names `pkg` itself too, in every key. `forbidden-imports = ["pkg.*"]` reports
  `import pkg`, and `entry-packages = ["pkg.*"]` makes `pkg` an entry package.
- A dotted name that starts with a top-level module is anchored there. `pkg.run` no longer names
  `vendor.pkg.run`, so write the whole name. A name that starts with a class or a function
  (`Model.fields`) still matches the end of a qualified name.
- In a list of code, the name of a function names the scopes nested in it too, as in `scopes`.
- In the `scopes` of an effect boundary, a module and `pkg.*` take in the body of each module they
  name (`<module>`), and so do `module` and `pkg.*` written for `module:*` and `pkg.*:*`. Before,
  a body was in the scopes only where an entry named `<module>`. A function table keeps the
  bodies out: `{ modules = ["pkg.*"], exclude = ["<module>"] }`.
- In `import-boundaries`, `pkg.parser._*` forbids the private submodules of `pkg.parser` too,
  where `pkg.parser:_*` forbade only the names the module binds.
- A contract with no `fail` key fails the run with its reports. Write `fail = false` to keep it
  advisory ([Failing on a contract](index.md#failing-on-a-contract)).
- A write or read that `forbid-writes` or `forbid-reads` forbids is reported once per name,
  under the first entry naming it, with a glob part replaced by the name (`Order.*` reports
  `Order.status` and `Order.total`). `write-targets` and `read-targets` gave one report per
  entry, so the baseline entries of such a boundary change their keys in `heki baseline upgrade`
  ([Steps](#steps)).

### Class names and `exclude`

These change what a name selects, or add a form. No error points at them.

- A class name in a list of code names the class body, its methods and the scopes nested in
  them, as a function name names its nested scopes. `allowed-writers = ["pkg.mod:Store"]` named
  the class body alone, and `["pkg.mod.Store"]` names the methods too. The class body alone is
  `{ modules = ["pkg.mod"], names = ["Store"], exclude = ["pkg.mod.Store.?*"] }`, and
  `pkg.mod:Store.*` is `pkg.mod.Store` as well.
- `exclude` in a function table of a list of code names code as in `scopes`.
  `{ modules = ["pkg.mod"], exclude = ["pkg.mod:Store"] }` left the methods of `Store` in. Write
  `exclude = ["pkg.mod.Store"]` to leave out the class body, its methods and the scopes nested in
  them. A function in `exclude` takes out its nested functions too.
- The code of a class statement that the module body runs is the class's. `<module>` no longer
  holds it, and a report names the class. To keep a class body in the `scopes` of an effect
  boundary, write `scopes = ["pkg.mod.<module>", "pkg.mod.Legacy"]`, or `scopes = ["pkg.mod"]`
  for the module with all its classes. A class in `scopes` checks its body, and in `exclude` takes
  it out.
- No colon form put a class body in the `scopes` of an effect boundary, and `pkg.mod:Store`
  there checked the methods of `Store` alone. The dotted names and tables that replace them check
  the class bodies they name: `pkg.mod.Store`, and the tables the error gives for `module:*`,
  `module:[!<]*`, `pkg.*:*` and `pkg.*:[!<]*`, whose help says so. To leave out the body of one
  class and keep its methods, as the colon form did, add the table of the class body alone to the
  `exclude` of the table:

  ```toml
  scopes = [
      { modules = ["pkg.mod"], exclude = [
          "pkg.mod.<module>",
          { modules = ["pkg.mod"], names = ["Store"], exclude = ["pkg.mod.Store.?*"] },
      ] },
  ]
  ```

- Not a removal: an effect boundary can take `exclude` beside `scopes`. It takes its entries out
  of every entry of `scopes`, and no entry puts them back. The `exclude` of a table in `scopes`
  takes them out of that table only. `scopes = ["pkg.*"]` with `exclude = ["pkg.settings"]`
  leaves out what `scopes = [{ modules = ["pkg.*"], exclude = ["pkg.settings"] }]` left out.

### Checks that move to a project test

The removed keys with no new spelling are checked by a test of the project. The test imports the
classes, reads the configuration with `tomllib`, or reads the facts of every function that
`heki inspect --project` writes ([Project checks over heki facts](project-checks.md)). On the
[example project](index.md#an-example-project), this test file checks what
`allowed-writers-marked-by = ["shop.core.store:Store.*"]` and a `forbid-cached-property-on` of
`Order` and `Product` checked:

```python
# tests/test_heki_config.py
import fnmatch
import functools
import importlib
import pathlib
import pkgutil
import tomllib

import shop
from shop.core.models import Order, Product

ROOT = pathlib.Path(__file__).resolve().parents[1]
HEKI = tomllib.loads((ROOT / "pyproject.toml").read_text())["tool"]["heki"]
WRITER_MARKS = ["shop.core.store.Store.*"]

# __subclasses__() sees the classes of the modules imported so far.
for module in pkgutil.walk_packages(shop.__path__, "shop."):
    importlib.import_module(module.name)


def test_allowed_writers_are_marked():
    for contract in HEKI.get("write-owners", []):
        for writer in contract.get("allowed-writers", []):
            marked = any(fnmatch.fnmatchcase(str(writer), mark) for mark in WRITER_MARKS)
            assert marked, (contract["name"], writer)


def subclasses(cls):
    for sub in cls.__subclasses__():
        yield sub
        yield from subclasses(sub)


def test_no_cached_property_on_models():
    for cls in (Order, *subclasses(Order), Product, *subclasses(Product)):
        cached = [n for n, v in vars(cls).items() if isinstance(v, functools.cached_property)]
        assert not cached, (cls.__qualname__, cached)
```

[Keeping the test a guardrail](project-checks.md#keeping-the-test-a-guardrail) says how to keep
such a test from changing without a review.

## From import-linter

`heki init` and `heki recommend` read the contracts of import-linter and write them as
[`import-boundaries`](imports.md). They read the first file at the project root that holds a
configuration, in the order of import-linter: `setup.cfg`, `.importlinter`, `pyproject.toml`,
`importlinter.toml`. heki never changes that file. For a file in a directory below the root, such
as `api/.importlinter`, run `heki recommend --all` in `api/`, with an empty `api/heki.toml` when heki
has no configuration there.

```console
$ heki init --contracts high
```

This writes every converted contract. One that no import crosses is enabled. One that imports cross
now is commented out, with the first of these imports, and with the last import of the chain where
others lead to the forbidden module. The last one is not named when several contracts report the
same import, as their chains can differ. To keep such a contract from now on, remove
the `#` and record its imports in the baseline:
`heki check --update-baseline --record-contract NAME`, or
`heki check --baseline heki-baseline.toml --update-baseline` for a first baseline. Without
`--contracts high`, all of them are commented out. When the project has a heki configuration
already, `heki recommend --all` prints the tables.

The options of a contract become these keys. `x` stands for a module of the file:

| import-linter | `[[import-boundaries]]` |
|---|---|
| a module `x` | `x.*`, the module and those below it |
| `as_packages = False` | `x.__init__` for a package, `x.*` for a file or a package outside the root packages |
| `forbidden` | `importers`, `forbid-imports`, and `reach = "all"`. With `allow_indirect_imports`, no `reach` |
| a source module that is also forbidden, or inside a forbidden one, or around one | an `exclude` pair that accepts the imports inside the inner one |
| `protected` | `importers` with the root packages, `forbid-imports` with the protected modules, `exclude` with the allowed ones |
| `private_modules` | `importers` with the root packages, `forbid-imports = ["<private>"]` |
| `layers` | `layers` and `reach = "all"`. `a : b` is one layer, `{ modules = ["a.*", "b.*"] }`. An optional layer `(x)` is left out while the project does not have it |
| `a \| b` in `layers` | one layer too, and a second table with `independent = ["a.*", "b.*"]`. In a container with a wildcard, two tables with `layers` that order `a` and `b` one way and the other, as `independent` keeps the containers apart too |
| `containers` | a table for each container. `{name}` stands for the packages of a wildcard: `app.*` with the layer `api` is `"app.{name}.api.*"` ([One contract for each package](advanced.md#one-contract-for-each-package)) |
| `independence` | `independent` and `reach = "all"`. `app.*` is `"app.{name}.*"`, an entry for each package |
| `ignored_imports` | `exclude` pairs, with `unused-allowances = "error"`, or `"warning"` where `unmatched_ignored_imports_alerting` is `warn` |
| `allowed_imports` | `exclude` pairs |
| `x.**`, and `x.*` where the modules below count too | `x.?*`, every module below `x` |
| `*` inside a source, forbidden, or protected module | `*`, which takes any number of segments |
| `*` in an ignored import or an allowed importer, `**` in the imported module | an entry for each module it names now, at most 100 for one import |
| `exclude_type_checking_imports` not set | `type-checking = "report"` |
| `broken_contract_guidance` | `message` |

`unused-allowances` judges every entry of `exclude`. So the table sets it only when all entries are
ignored imports, and when each of them accepts an import now. Otherwise a comment beside `exclude`
names the first entry that accepts none. A contract of several tables, or with an ignored import
written out as several entries, never sets it.

An ignored or allowed import with a side that names no module (`app.a -> app.b.load` for a function
of `app.b`) matches nothing in import-linter. The table has no entry for it, so the contract judges
the import, and a comment beside `name` names the first one.

Each table of a contract `app-layers` has its own name: `app-layers in app.billing` for a container,
and `app-layers, layer 2` for the packages `a | b` of the second layer. Each is enabled or commented
out alone, and `heki init` counts them as parts: `5 of the 6 parts of the 3 contract(s)`.

These contracts and parts of contracts stay with import-linter, and `heki init` names each one with
the reason:

- `acyclic_siblings`. [`IMP101`](../rules/import-cycle.md) reports import cycles.
- The `exhaustive` of a `layers` contract, whose layers are converted.
  `heki inspect --contracts` lists the modules in no layer.
- `layers` with fewer than two layers that the project has, and `independence` with one module.
- A container, or a module of `independence`, with two wildcards or with one that names more than 256
  packages.
- A contract type of a plugin or of `contract_types`, and one with an option heki has no key for.
- One whose modules overlap in a way that no `exclude` says.

heki tries each table on the project before it writes it. These stay with import-linter too:

- One with an entry `heki check` refuses, such as importers the project does not have, or a package
  alone whose `__init__.py` holds no code.
- One that judges a file where `per-file-ignores` hides `IMP201`.
- One that only an import of a package by the code inside it breaks: `app/domain/a.py` imports
  `app`, and `app/__init__.py` imports the forbidden module. heki does not follow such an import, as
  the package runs before the code inside it.

heki reports more than import-linter in these cases:

- Importing `a.b` runs `a/__init__.py` first, so heki follows the imports of that file too. One
  import in the `__init__.py` of a package that much of the project uses can cross many contracts.
  The comments above their tables name that same place.
- heki follows `importlib.import_module("app.web")` with a literal name.
- heki follows modules in directories without `__init__.py`, and those outside the root packages.
- A chain that leaves a module, which is both a source and forbidden, and comes back to it is a
  report.
- A `*` that takes any number of segments names more: `app.*.models` is `app.a.b.models` too. `x.?*`
  also names what `x/__init__.py` defines, as `f` in `from x import f`.
- Where an ignored import is written out, an import of a module added later is a report until you add
  its entry.
- Of `a | b`, a chain from `a` to `b` through another layer is a report. import-linter reports only
  the import in it that leads to a higher layer.

It reports less in these cases:

- `<private>` judges no test code. It takes the outermost private name of a module: `app._a._b`
  belongs to `app`, so `app.web` may import it. An import from another root package is not judged.
- A forbidden module that the project does not have stops import-linter. `heki check` warns about it.
- A layer without parentheses that one of the containers `app.*` does not have stops import-linter.
  heki says nothing while another container has it.

Keep `lint-imports` in CI until you have decided on the contracts that are commented out or not
converted.

## From tach

`heki init` and `heki recommend` convert the modules of tach in the same way. They read `tach.toml`
at the project root, or `[tool.tach]` in `pyproject.toml` when there is no `tach.toml`, and never
change it. The commands, the tables that imports cross now, and a file in a directory below the root
are as in [From import-linter](#from-import-linter). In a project with both tools, heki converts the
contracts of import-linter, and a note says that it leaves those of tach out.

Each module `x` with a list or a layer gets a table `dependencies of x`, which names the modules it
may not import. A module you add to the project later is in none of these lists, so add it by hand.
A comment above the tables says so too.

| tach | `[[import-boundaries]]` |
|---|---|
| a module `x` | `importers = ["x.*"]`, with the modules the file declares inside `x` in `exclude` |
| `depends_on` | `forbid-imports` with every other module of the file |
| `cannot_depend_on` | `forbid-imports` |
| a module inside another one, where only one of the two may be imported | `allow-imports`, or a second table `dependencies of x (2)`, which is counted as a part |
| `utility = true` | in no list, unless `cannot_depend_on` names it |
| `unchecked = true` | no table for this module |
| `layers` and `layer` | `forbid-imports` with the modules of higher layers. Those of lower ones are in the list only with `layers_explicit_depends_on`, as `depends_on` says |
| `exclude` | `exclude` with the packages and files inside `x` that it matches now |
| `ignore_type_checking_imports = false` | `type-checking = "report"` |

`heki init` names what stays with tach, each with the reason, after "Keep tach in CI for":

- Settings that no import boundary says: `interfaces`, `strict`, `visibility`, `exact`, `root_module`,
  `include_string_imports`, `plugins`, the lists of external packages, `respect_gitignore = false`,
  and `forbid_circular_dependencies` ([`IMP101`](../rules/import-cycle.md) reports import cycles).
  An empty `visibility` or `depends_on_external` allows nothing, so heki names it too.
- A module with a glob in its lists, or with a key heki does not know, and one that heki does not
  find. The other modules are converted.
- All modules of a file with a glob in the path of a module, more than one source root, a closed
  layer, a `tach.domain.toml`, or more than 300 modules.
- All modules when `source_roots` gives a file another name than heki does. The line names the file
  and both names. Set [`src`](../configuration.md) to the same directory first.
- All modules when none of their files is below the directory of `source_roots`, or `exclude` matches
  all of them.

heki reports more than tach in these cases:

- An import with a `# tach-ignore` comment. Accept it with an `exclude` pair, or in the baseline.
- `importlib.import_module("app.web")` with a literal name.
- An import in the `else` of `if TYPE_CHECKING:`.
- An import of a file that a pattern of `exclude` matches itself, such as `*_pb2.py`. tach and heki
  both judge the import of a file in an excluded directory.
- An import in a function when `rules.local_imports` turns those off.
- `import lib`, when the top directory `lib` has no `__init__.py`.

It reports less in these cases:

- An import of a module that does not exist.
- `import app.lib`, when the directory `lib` has no `__init__.py`. Both judge an import of a file in it.
- `from app.web import views`, when `app/web/__init__.py` gives the name `views` to something else.
  tach judges `app.web.views`, and heki judges `app.web`.

Keep `tach check` in CI until you have decided on the tables that are commented out, and for what is
not converted.
