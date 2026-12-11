# Advanced keys

These keys change how a contract matches code and what it reports, beyond the keys of the
[Contracts](index.md) overview. Most configurations need none of them. The page of each kind
gives every key with its default and the cases it covers.

## Keys of each kind

| Key | Kinds | Default | What it changes |
| --- | ----- | ------- | --------------- |
| `unresolved` | owners, `effect-boundaries`, `import-boundaries` | `"ignore"` | `"report"` also reports the accesses heki cannot tie to a class or a module ([below](#how-contracts-apply)). The owners also take `"unique"` ([Names other classes have](ownership.md#names-other-classes-have)). |
| `attribution` | owners | `"call-graph"` | `"lexical"` judges an access in the function whose code holds it, whoever calls that function. With the default, a private helper's access is judged at its callers, and a helper that only allowed functions call is allowed through them ([How contracts report](ownership.md#how-contracts-report)). |
| `own-receiver` | owners | `"report"` | `"allow"` allows an access through the method's own `self`, `cls`, or `super()` ([How contracts report](ownership.md#how-contracts-report)). |
| `allowed-protocols` | owners | `[]` | Project protocols. An access through a value annotated with one of them is allowed ([How contracts report](ownership.md#how-contracts-report)). |
| `guarded-by` | `write-owners`, `read-owners` | none | The thread lock every access of the targets holds, named as the attribute or module global that holds it (`"pkg.cache.Cache._lock"`). An access that holds it is allowed ([Locks](ownership.md#locks)). |
| `fresh-objects` | `write-owners`, `effect-boundaries` | `"allow"` | `"report"` also counts a write to an object under construction, such as `self` in `__init__` or an object the same call chain created and nothing holds yet ([`write-owners`](ownership.md#write-owners)). |
| `references` | `call-owners`, `effect-boundaries` | `"ignore"` | `"calls"` counts a reference that hands a target on to be called later (`[decide]`, `return decide`, `partial(decide)`) as a call of it. `"calls-and-bases"` also counts a class statement naming a class target as a base, and `"reads"` every other use of a target's value ([`call-owners`](ownership.md#call-owners)). |
| `subclasses` | `call-owners` | `true` | `false` makes a class target mean the class itself, not its subclasses ([`call-owners`](ownership.md#call-owners)). |
| `targets-call-each-other` | `call-owners` | `"allow"` | `"report"` judges each target as the only target of its own contract, so the targets may not call each other ([`call-owners`](ownership.md#call-owners)). |
| `allowed-callees` | `effect-boundaries` | `[]` | Functions whose effects the boundary allows. heki does not follow the calls into them ([`effect-boundaries`](effects.md#effect-boundaries)). |
| `lambda-parameters` | `effect-boundaries` | `[]` | The classes of the parameters of the lambdas that a `scopes` entry `{ passed-to = "pkg.Spec", parameter = "when" }` selects, by position (`["pkg.state.Order"]`) ([Types of the lambdas' parameters](effects.md#types-of-the-lambdas-parameters)). |
| `deep` | `readonly-returns` | `false` | `true` also protects the values below the result: its attributes, items, and elements ([`readonly-returns`](ownership.md#readonly-returns)). |
| `exempt-importers` | `import-boundaries` | `[]` | Modules of `importers` that are not judged ([`import-boundaries`](imports.md#import-boundaries)). |
| `ignored-imports` | `import-boundaries` | `[]` | Pairs of an importing and an imported module whose imports the contract accepts (`{ importer = "pkg.cli", imported = "pkg.db" }`) ([`import-boundaries`](imports.md#import-boundaries)). |
| `entry-packages` | `import-boundaries` | `[]` | Packages the rest of the project enters only through their `__init__.py` ([Packages entered through their `__init__`](imports.md#packages-entered-through-their-__init__)). |
| `relative-imports` | `import-boundaries` | `[]` | Modules the importers may import only through a relative import ([Relative imports only](imports.md#relative-imports-only)). |
| `reach` | `import-boundaries` | `"statement"` | `"import-time"` judges every module that loading an importer loads, and `"all"` every module a chain of imports leads to, also through imports inside functions ([`import-boundaries`](imports.md#import-boundaries)). |
| `type-checking` | `import-boundaries` | `"ignore"` | `"report"` also counts the imports under `if TYPE_CHECKING:` ([`import-boundaries`](imports.md#import-boundaries)). |
| `module-reads` | `import-boundaries` | `"ignore"` | `"report"` also counts a module an importer reaches by value without importing it ([Modules reached by value](imports.md#modules-reached-by-value)). |
| `unused-allowances` | all but `readonly-returns` | `"ignore"` | `"warning"` or `"error"` reports each entry of the contract's allowances (its lists of allowed functions, protocols, callees, writes, reads, or imports) that allowed nothing, in a run over the whole project ([Unused allowances](governance.md#unused-allowances)). |

"Owners" are `write-owners`, `read-owners`, and `call-owners`. Lists of code (`allowed-writers`,
`scopes`, and the others) also take [function tables](#function-tables), class keys take
[selector tables](#selector-tables), and the `targets` of `write-owners` and `read-owners` take
[attribute tables](#attribute-tables). A [defaults table](#defaults-for-the-tables-of-a-kind)
sets keys once for every table of a kind.

## Settings to check first

These three settings change what a contract reports more than their names suggest.

| Setting | Default | What it changes |
| ------- | ------- | --------------- |
| [`attribution = "lexical"`](ownership.md#how-contracts-report) | `"call-graph"` | An access is judged in the function whose code holds it, whoever calls that function. A helper that only allowed functions call is no longer allowed through them, and a private helper reports its own accesses, not at its callers. |
| [`passed-to = "pkg.passes.PassSpec"`](effects.md#functions-and-lambdas-a-call-passes) | none | A passed-to table in `scopes` names the callable where it is defined, and selects what its calls pass to the parameter in every module of the project, functions and lambdas alike, with no filter on the other arguments. |
| [`unresolved = "report"`](#how-contracts-apply) | `"ignore"` | The contract also reports what it cannot tie to a class or a module, such as an access on an object of unknown class, under the rule the table above names. With the default these accesses are not reported. An ownership contract also takes `"unique"`, which leaves out an access of a name another project class has too unless a caller binds the object to an instance of a target's class. |

## How contracts apply

- An `*-owners` contract protects its `targets` and lists who may touch them. A
  `*-boundaries` contract is drawn around the code it names (`scopes`, `importers`) and lists
  what that code must not reach or import.
- These rules report nothing until a contract exists. The results of `functools.lru_cache` /
  `functools.cache` functions, and of functions that keep their results in a memo they fill
  themselves, are checked without one by `MUT114` (`cached-result-mutation`).
- Declaring a contract selects its rule, whatever its certainty.
- A broken contract fails `heki check`, the pre-commit hook, and CI, whatever the tier of its
  reports. `fail = false` in its table keeps it advisory: its reports are then warnings for
  [`fail-on`](../configuration.md#rule-selection-toolhekilint) ([below](index.md#failing-on-a-contract)).
- Every name in a contract but `import-boundaries`, whose names are
  [module patterns](imports.md#import-boundaries), is a dotted pattern, read as Python reads a
  dotted name. A name starting with a top-level module is anchored there: the longest prefix that
  is a project module (or package) is the module, and the rest is the path inside it
  (`pkg.api.LIMIT` is the global `LIMIT` of the module `pkg.api`, `pkg.run` the name `run` of
  `pkg`, an imported one too). `pkg.run` never names `vendor.pkg.run`. A name that starts with a
  class or function matches the end of a qualified name (`DataModel.fields` matches
  `pkg.model.DataModel.fields`, not `pkg.BigModel.fields`), never a part of a module's name
  (`config.env.load` does not name `backend.config.env.load`). A pattern
  may be a glob (`*`, `?`, `[...]`, `{a,b}`).
- `pkg.*` names `pkg` itself, every module below it, every definition, every nested scope, and
  every module body, in every key: scopes, lists of code, module lists,
  and targets. A bare module, `pkg.mod`, names its own code (its definitions, their nested
  scopes, and its body), not its submodules. In a list of code (`allowed-writers`,
  `forbidden-callers`, ...) the name of a function names the scopes nested in it too
  (`outer.<locals>.inner`, a class defined in it, their methods), and the name of a class names
  its body, not its methods. In `scopes`, a class covers its methods too.
- An alternative may be empty, as in a shell's brace expansion: `{a,}` is `a` or nothing. It
  works wherever a configured text is a glob, module patterns, `exclude`, and `per-file-ignores`
  included.
- A `{...}` group may hold dotted alternatives, in the holder of a `Class.attr` target too:
  `pkg.{a.Base,a.Sub}.only_sub` is `pkg.a.Base.only_sub` and `pkg.a.Sub.only_sub`, and
  `heki check` judges each of them ([Entries that match nothing](governance.md#entries-that-match-nothing)).
- A glob's `*` spans dots (`pkg.parser.*` covers the functions of every module under
  `pkg.parser`), except in a last segment that is more than `*` in a target, which names the attribute, function,
  method, or class: `pkg.*._*` names the private members of everything in `pkg`, and no function
  of a private module whose own name is public. `pkg.api_*` names `pkg.api_commit`, not
  `pkg.api_helpers.api_reset`.
- A name with a module part, `module:qualname`, is a configuration error, as `{,.*}` (now `.*`)
  is, in every key and inside the tables. The error names each entry with what selects the same
  code now, reading the module part and the name apart as the colon form did, `pkg.*` as the
  modules below `pkg` without it. A plain module and name are the dotted name (`pkg.mod:run` is
  `pkg.mod.run`, `pkg.api:LIMIT` is `pkg.api.LIMIT`, `app.billing:Invoice` is
  `app.billing.Invoice`). `pkg.mod:*` is `pkg.mod` in a list of code. In `scopes` it named
  the code nested in the module body (a lambda the body passes), not the body itself: it is
  `{ modules = ["pkg.mod"], exclude = ["pkg.mod.<module>"] }` and
  `pkg.mod.<module>.<locals>.*`. In the other keys it is what it named there: `pkg.mod.?*` (the
  names `pkg.mod` binds) in targets and import lists, with `{ modules = ["pkg.mod"] }` (its
  functions and classes) beside it in call targets, and a table in the lists of classes.
  `pkg.mod:[!<]*` (every function of a module but its body) is
  `{ modules = ["pkg.mod"], exclude = ["pkg.mod.<module>"] }`. A glob in the module part or the
  name (`pkg.*:run`, `pkg.mod:_*`) is a table where the key takes one
  (`{ modules = ["pkg.?*"], names = ["run"] }`), and the dotted name elsewhere. A name ending in
  `.*` named what is below the name, not the name itself, which is `.?*` now (`pkg.mod:Cfg.*` is
  `{ modules = ["pkg.mod"], names = ["Cfg.?*"] }`). Where nothing the
  key takes selects the same (an import list reads a glob as modules and names alike), the error
  says how the new entry differs, and `--output-format json` lists each entry with `instead`, and
  `differs` where it differs. The scopes naming lambdas or what a call passes (`m:f(param)`,
  `m:f(param)<lambda>`, `m:<lambda>`) are removed too: a
  [passed-to table](effects.md#functions-and-lambdas-a-call-passes) selects what the calls of
  every module pass, functions and lambdas alike, with no argument filter, and `m:<lambda>` has
  no new form.
- A name the project reads two ways is a configuration error that shows both readings: the
  package `pkg` binds `api` to an object (a class it defines, an assignment, an import of
  another name) and `pkg.api` is also a module, so `pkg.api` names both. Name the definition by
  the module that defines it, or rename one of them.
- A report of a glob target names the member it matched (`reads
  `pkg.types.DataType._flag``, and through a protocol the member the protocol declares). One
  report standing for several members lists the others.
- An access matching several targets of one contract (a target on a class and one on its
  subclass, a protocol's member and its implementation's attribute) is one report of the
  contract: it names the target configured first among them, and lists the others (`(also
  `A.items`)`).
- A `Class.attr` target covers the subclasses of the class too, and a read or call through a
  value typed with a project protocol that only the class and its subclasses implement
  ([below](ownership.md#read-owners)).
- A private name of a class (`__cache`, `__run`: two leading underscores and not two trailing)
  is the member Python's name mangling makes of it (`_Parser__cache` in class `Parser`), and a
  name may spell it either way: `pkg.Parser.__run` and `pkg.Parser._Parser__run` (or
  `pkg.Parser._Parser__*`) name the same method. An access is matched as Python runs it: inside
  `Parser`, `self.__run` reaches `_Parser__run`. Outside, a receiver typed `Parser`, a
  subclass's `self`, or `type[Parser]` reaches it as `_Parser__run`. A subclass's own private
  name (`self.__run` in `JsonParser`, the member `_JsonParser__run`) is another member, and
  overrides nothing of its base. With `unresolved = "report"`, the last name of such a target
  counts in both spellings (`__run`, and `_Parser__run` for a class the target names). A
  target without a class (`__run`) names the member of any class (`other.__run()` in class
  `Driver` calls `_Driver__run`).
- A contract heki cannot use is a configuration error: a target that is not `Class.attr` (or
  a name of a module's namespace in `write-owners` and `read-owners`), an
  invalid glob, a name with more than one colon or an empty module or qualified name, call
  targets whose globs are too many to match together (tens of thousands of complex ones), an
  argument list heki cannot read, an invalid glob in `allowed-protocols`, an unknown group, a
  group in `relative-imports` or on the importing side of `import-boundaries`, a group or a
  `module:name` in `entry-packages`, an `ignored-imports` entry that is not an import pair or has an
  empty side in `import-boundaries`, or
  an unknown value of `forbid`,
  `fresh-objects`, `unresolved`, `references`, `attribution`, `own-receiver`,
  `unlisted-dict-keys`, `unlisted-attributes`, `type-checking`, or `reach`.
- With `unresolved = "report"`, a contract also reports the accesses it cannot tie to a class,
  each under its own rule (`MUT205` writes, `MUT206` reads, `MUT207` calls): an attribute or
  method named like a target, accessed on an object of unknown class (an unannotated parameter,
  a loop variable, an untyped call result, `Any`, a protocol whose implementations heki cannot
  list). A baseline counts them apart from the violations the typed rules prove. An owner
  contract with it also judges a function some code hands on as a value (a display, a class
  attribute, an argument, a return: `HANDLERS = [helper]`, `REQUIRE = staticmethod(helper)`)
  in that function, as if it had no callers: such a function has callers heki does not see, so
  its allowed callers do not allow what it does.
- With `unresolved = "unique"`, a `write-owners`, `read-owners`, or `call-owners` contract
  reports such an access only when no project class outside the targets' classes has the name,
  or where a caller binds the object to an instance of a target's class: see [Names other
  classes have](ownership.md#names-other-classes-have).
- An attribute named through a string (`setattr`, `getattr`, `__dict__`, `vars`) is followed
  when the string is a constant: see [Dynamic names](../scope.md#dynamic-names).

## Selector tables

The keys that list classes, `universe`, `allowed-protocols` and `forbid-cached-property-on`,
take an inline table beside a class pattern:

```toml
[[tool.heki.write-owners]]
name = "parser-state"
targets = ["pkg.parser.base.Parser._items"]
unlisted-attributes = "report"
universe = [
  { modules = ["pkg.parser", "pkg.parser._*"], exclude = [{ names = ["*Host"] }] },
  { subclasses-of = ["pkg.model.Base"], decorated-with = ["pkg.store.register"] },
]
```

- `modules`: module globs, the classes defined in one of these modules (`*` spans dots).
- `names`: globs of the qualified name inside the module (`Outer.Inner`, `*Host`,
  `*.<locals>.*`).
- `subclasses-of`: classes by their full name (`typing.Protocol`, `pkg.model.Base`), the project
  classes with one of them in their MRO, the named class included, as `issubclass` tells.
- `decorated-with`: decorators by the object they are bound to, as `exempt-decorators` names
  them (`@r` after `from pkg.store import register as r` is `pkg.store.register`).
- `exclude`: patterns or tables whose classes the table leaves out.

The keys of one table must all hold, the entries of a list add up, and `exclude` removes from
its own table only, so the order of entries does not matter. A group may hold tables
(`[groups] hosts = [{ names = ["*Host"] }]`), and `@name` stands for a group's entries inside
`modules` and `exclude`. A report and a baseline
name a table by its inline form. An unknown key, a key a class table does not take, an empty
table, and a table with `exclude` alone are configuration errors at the line of the table, and
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no class.

A key means the same for both forms: where its class patterns take in subclasses (`universe`,
`forbid-cached-property-on`, and `allowed-protocols` unless `protocol-subclasses = false`), the
classes a table selects take in theirs too, and `exclude` applies after, so excluding a class
excludes its subclasses there.

| table key | Ruff | mypy |
|---|---|---|
| `modules` | | `[[tool.mypy.overrides]] module = ["pkg.*"]` |
| `names` | `lint.pep8-naming.ignore-names` | |
| `subclasses-of` | `lint.flake8-type-checking.runtime-evaluated-base-classes` | |
| `decorated-with` | `lint.flake8-type-checking.runtime-evaluated-decorators` | |
| `exclude` | `exclude` | `exclude` |

## Function tables

The lists of functions, `allowed-writers`, `allowed-readers`, `allowed-callers`, the
`forbidden-*` lists, `exempt-methods`, `allowed-writers-marked-by`, the `invalidators` and
`exempt-writers` of `invalidation`, and the `scopes` of `effect-boundaries`, take an inline table
beside a function pattern:

```toml
allowed-writers = [
  { classes = "pkg.store.Store", methods = "bump" },
  { modules = ["pkg.users"], names = ["reset_*"], exclude = ["pkg.users.poke"] },
]
```

- `modules`: module globs, the code of these modules: their functions, class bodies, and module
  bodies (`*` spans dots).
- `names`: globs of the qualified name inside the module (`reset_*`, `Store.*`).
- `subclasses-of`: classes by their full name, the methods of the project classes with one of
  them in their MRO, the named class included.
- `classes`: the methods of these classes, their subclasses included.
- `methods`: a glob of the member name, so `bump` selects every method called `bump`.
- `exclude`: function patterns or tables whose functions the table leaves out.

The keys of one table must all hold (AND), the entries of a list add up (OR), and `exclude`
removes from its own table only. In `scopes` a table also selects the code nested in what it
selects, and its `exclude` entries name code as a scope does: `exclude = ["pkg.settings"]` takes
out the body and the functions of `pkg.settings`, also those added later
([Leaving part of a scope out](effects.md#leaving-part-of-a-scope-out)). A group may hold function tables, and `@name` stands for a
group's entries inside `modules` and `exclude`. `decorated-with` is a configuration error in a
function table for now: use `exempt-decorators` for the plain case. An unknown key, a key a
function table does not take, an empty table, `exclude` alone, and a bad `classes` or `methods`
value are configuration errors at the line of the table.
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no function, and `unused-allowances` judges one like an entry.

## Attribute tables

The `targets` of `write-owners` and `read-owners` take an inline table beside a `Class.attr`
target. It names the members of the classes it selects:

```toml
[tool.heki.groups]
concerns = ["pkg.parser", "pkg.parser._*"]
private = [
  { classes = { modules = ["pkg.*"], exclude = [{ modules = ["@concerns"] }] },
    attributes = "_[!_]*" },
  { classes = { modules = ["@concerns"], subclasses-of = ["typing.Protocol"],
                exclude = [{ names = ["*Host"] }] }, attributes = "_[!_]*" },
]

[[tool.heki.read-owners]]
name = "private-reads"
targets = ["@private"]
forbidden-readers = [{ modules = ["@concerns"] }]
```

- `classes`: a class pattern or a [class table](#selector-tables), the classes holding the
  members. Their subclasses are included, as for a `Class.attr` target, and the class table's
  `exclude` applies after.
- `attributes`: a glob of the member names (`_cache`, `_[!_]*`), or a
  [string constant of the code](#keys-named-through-a-constant), or a list of both
  (`attributes = ["data_type", "default", { attr = "pkg.keys.CACHE" }]`). A list stands for the
  same table written once for each entry: each entry names members by itself and is
  [judged by itself](governance.md#entries-that-match-nothing), so a misspelt name is reported
  alone. `{ field = "NAME" }` names the member of each row and is not taken in a list.
- `key`: the key of the entry the attribute holds, as `Class.attr["key"]` names it
  (`write-owners` only), or a [string constant of the code](#keys-named-through-a-constant).
- `exclude`: targets or attribute tables whose members the table leaves out. An entry with a key
  (`Class.attr["key"]`) leaves out the writes of that entry only: the attribute's other entries
  and a store of the attribute itself stay targets. The same holds at every level: an attribute
  table in `exclude` leaves out what it selects, so what its own `exclude` names, an entry with a
  key too, stays a target of the outer table. An entry with a key, or the items of a class
  (`Class[*]`), anywhere in the `exclude` of a `read-owners` table is a configuration error, as
  it is as a read target. A read through a protocol is left out only
  when the exclusions remove the member of every class implementing the protocol.

A table needs both `classes` and `attributes`. `@name` stands for a group's entries inside the
`modules` and `exclude` of the `classes` table too. `decorated-with` is a configuration error in
an attribute table: the declarations do not record the decorators of every member. With
`unresolved = "report"`, an access on an object of unknown class is matched by the `attributes`
glob when a class the table selects has a member of that name from project code, as for a
[glob target](ownership.md#globs-on-objects-of-unknown-class). heki does not know which classes
such an object may be of, so `exclude` cannot apply to it. A report and a baseline name the table by its inline form.
An unknown key, a key an attribute table does not take, a table without `classes` or
`attributes`, and a bad value are configuration errors at the line of the table.
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no attribute. The targets of `invalidation` take no table yet, and those of `call-owners` take
[a function table](ownership.md#call-owners).

### Keys named through a constant

When the code names a member or a key through a string constant, `attributes` and `key` can
name that constant instead of repeating its text, as setuptools' `attr` reads a literal from a
module without running it:

```toml
[[tool.heki.write-owners]]
name = "field-cache"
targets = [
  { classes = "pkg.model.Field", attributes = { attr = "pkg.keys.CACHE_KEY" } },          # obj.__dict__[CACHE_KEY]
  { classes = "pkg.model.Field", attributes = "extras", key = { attr = "pkg.keys.INIT" } }, # field.extras[INIT]
]
allowed-writers = ["pkg.model.Field.*"]
```

`{ attr = "MODULE.NAME" }` stands for the text of the constant, matched literally, not as a
glob: `obj.__dict__[CACHE_KEY]`, `setattr(obj, CACHE_KEY, v)` and `obj._cache` all match when
`CACHE_KEY = "_cache"`. heki reads the constant as it reads the code's own uses of it: a
module-level name bound once to a string literal (or declared `Final`), a class-level name
declared `ClassVar` or `Final` (`pkg.keys.Keys.SLOT`), or a re-export of one, which no other
module binds again. A name heki cannot read that way (bound more than once, bound to an
f-string or a call, or missing) makes the entry select nothing, and
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names it with the
reason and the constants of its module with names like it. It is not a configuration error.
With `unresolved = "report"`, an access on an object of unknown class is matched by the
constant's text. An edit that changes the constant's value changes what the entry names, in
`heki check` and in the language server alike.

### Members named by the rows of a table

When the code already lists its members in a table, a `[sources.NAME]` table names it and a
`targets` table reads its rows with `source`, as setuptools' `dynamic = { attr }` reads a value
from a module without running it:

```toml
[tool.heki.sources.facts]
table = "pkg.facts.FACTS"   # a module-level name bound once to a tuple, list, set, or dict display
rows = "pkg.facts.Fact"     # the rows are calls of this class (omit for tuples or dict items)
fields = ["owner", "name", "kind"]  # the parameters, by keyword or position, entries may read

[[tool.heki.write-owners]]
name = "facts"
targets = [
  { source = "facts", where = { kind = ["FACT", "PRESENTATION"] },
    classes = { field = "owner" }, attributes = { field = "name" } },
]
allowed-writers = ["pkg.model"]
```

`{ field = "NAME" }` stands for the value of that field in each row: `classes` takes a class
(the class itself or its dotted name as a string) and `attributes` and `key` take a string or a
string constant. `where` keeps the rows whose field equals one of the listed values, an enum
member by its name. With `rows`, a field is the parameter a call binds, named as a keyword names
it (by its alias when the class's field has one), whether the row passes it by keyword or by
position. Without `rows`, the fields name the items of a tuple display in order, the key then
the value of a dict item, or the member of a set display: a dict's keys and a set's members are
both the first field (`fields = ["key"]` reads the keys of a dict). heki reads the table as it
reads a constant: bound once at module level to a display, or to `frozenset({...})` of a set
display or `types.MappingProxyType({...})` of a dict display (the builtin and the import as
Python resolves them, the proxy also read from the module `types`), and a list, set or dict
display, or the dict a mapping proxy shows, that no code changes through any name bound to it,
in its own
module or in another (no item added, removed or replaced, the order kept), and that no other
module binds again or deletes. Code of a test module counts only for tests, so a test that
changes the table leaves it read. Code in any module that hands the table on counts as a
change, whatever the code it reaches does: a call that passes it by position, keyword or star
argument (`register(ROWS)`, also a function heki cannot resolve or one that only reads it), a
store into another name, container or attribute, a return, a bound method (`ROWS.append`). A
builtin that only reads its argument (`len(ROWS)`) and a loop over the table leave it read. In
another module this holds for the imported name (`from pkg.facts import ROWS`, also once the
module binds the name again, as `ROWS += [...]` does) and for the module's attribute
(`facts.ROWS`), also when a function, a method or a class body imports it
(`def install(row): from pkg.facts import ROWS`, a relative import, `import pkg.facts` or one in
a `try` statement): an import in a class body binds an attribute of the class, which code may
change, so the table counts as handed on there. An import under `if TYPE_CHECKING:` binds
nothing at run time and leaves the table read. A row heki cannot read (a
value that is no literal or name, an unpacked argument `*args` or `**kwargs`, a splat `*MORE` in
the table, a dict item a later item of the same key replaces or one before a `**more` in the
dict, a row of another shape) is never guessed: the entry selects the members of the other
rows, and [`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names the rows
it left out. An edit of the table's module, or of a module that starts or stops changing the
table, reloads the contracts.

A [function table](#function-tables) of a list of functions (`allowed-writers`,
`allowed-readers`, `allowed-callers`, the `forbidden-*` lists, `exempt-methods`,
`allowed-writers-marked-by`, and the `invalidators` and `exempt-writers` of `invalidation`)
reads a source the same way. `methods = { field = "NAME" }` names a method in each row, of the classes `classes`
names: a row's field (`classes = { field = "owner" }`, read as a class pattern is, its
subclasses included) or a class entry (`classes = "pkg.store.Store"`):

```toml
[tool.heki.sources.effects]
table = "pkg.store.EFFECTS"   # EFFECTS = MappingProxyType({"append": "copied", ...})
fields = ["key", "effect"]

[[tool.heki.write-owners]]
name = "store"
targets = ["pkg.store.Store.nodes"]
allowed-writers = ["pkg.store.Store.append"]
allowed-writers-marked-by = [
  { source = "effects", classes = "pkg.store.Store", methods = { field = "key" } },
]
```

A table reading a source names its methods with `methods = { field = "NAME" }`, and its
`exclude` entries take no `source`. A row naming a method that no class of its row has is named
by [`unmatched-contract-entries`](governance.md#entries-that-match-nothing), as a table
selecting no function is. In the language server, a save that changes which methods the rows
name moves the reports at once; when the table is in `invalidators`, `exempt-writers`, or a
list of `write-owners`, the folder is [indexed again](../lsp.md), as for a change of the
configuration.

## Defaults for the tables of a kind

A configuration with many tables of one kind repeats the same values in each. A defaults table
per kind, named `<kind>-defaults` (`[tool.heki.call-owners-defaults]`,
`[tool.heki.effect-boundaries-defaults]`, and one for each of `write-owners`, `read-owners`,
`call-owners`, `effect-boundaries`, `readonly-returns`, `invalidation`, `import-boundaries`, and
`path-boundaries`),
sets the keys that every table of its kind takes when it does not set them:

```toml
[tool.heki.call-owners-defaults]
attribution = "lexical"
references = "reads"
subclasses = false

[[tool.heki.call-owners]]
name = "commit"
targets = ["pkg.db.Session.commit"]
allowed-callers = ["pkg.db.*"]

[[tool.heki.call-owners]]
name = "rollback"
targets = ["pkg.db.Session.rollback"]
allowed-callers = ["pkg.db.*"]
references = "ignore"
```

- The result is the configuration with every table written out: both tables above have
  `attribution = "lexical"` and `subclasses = false`, and `rollback` keeps its own
  `references`. `heki check`, `heki inspect`, and `heki recommend` read the effective values.
- A table's own key overrides the default, an empty list too (`allowed-callers = []` is a list
  of no callers). A list is replaced whole, never merged with the default's.
- `name` and `targets` name one contract, and `source` and `entry-sources` say where one is
  [defined](#where-a-contract-is-defined), so they are errors in a defaults table. Any other key
  of the kind may be defaulted, `fail` among them: `fail = false` in `[tool.heki.call-owners-defaults]`
  keeps the reports of every `call-owners` table advisory, and a table with `fail = true`
  makes its reports fail the run.
- A defaults table is one table, not an array of tables. With no table of its kind it changes
  nothing. In a file that is not a `pyproject.toml` it is written without the `tool.heki`
  prefix (`[call-owners-defaults]`).
- `lambda-parameters` of `[tool.heki.effect-boundaries-defaults]` goes only to the effect
  boundaries whose `scopes` hold a passed-to table: the others have no lambda to type
  ([Types of the lambdas' parameters](effects.md#types-of-the-lambdas-parameters)).
  The types the key gives are facts about those lambdas: every contract kind reads them, not
  only the boundary that sets the key.
- A table you add to the file from `heki recommend` takes the defaults like any other, and the
  recommender tries it with them.
- An error about a value of a defaults table is reported at the defaults table.

## Where a contract is defined

Every contract report points at the contract it is of and at the entry its access matched (JSON
`contract_locations`, SARIF related locations, and the language server's related information:
[Output formats](../output-formats.md#where-a-contract-report-points)), and every
[entry that matches nothing](governance.md#entries-that-match-nothing) is warned about with its place and its
contract's. The place is where the file writes it: the table's header, the entry in its list,
in an included file, a defaults table, or a group. A table generated from another file can name
the place of the rule there instead:

```toml
[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields", "pkg.model.Model.extra"]
allowed-writers = ["pkg.store.*"]
source = "scripts/tables.py:120"
entry-sources = { "pkg.model.Model.extra" = "scripts/tables.py:131" }
```

- `source = "path:line"` is shown for the table, and `entry-sources` maps an entry, as the lists
  write it out, to the place shown for it, for a table whose entries come from several places.
  The path is relative to the project root, and the line counts from 1. The file need not
  exist.
- They are metadata: they change no match, no baseline key, and no judgment of an entry that
  matches nothing. Without them, the places in the configuration files are given.
- Errors (exit code 2), each at its file and line: a value that is not `path:line` (no line, a
  line of 0, a rooted path), and an `entry-sources` entry that no list of the table holds.
