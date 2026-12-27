# Advanced keys

These keys change how a contract matches code and what it reports, beyond the keys of the
[Contracts](index.md) overview. Most configurations need none of them. The page of each kind
gives every key with its default and the cases it covers.

## Keys of each kind

| Key | Kinds | Default | What it changes |
| --- | ----- | ------- | --------------- |
| `unresolved` | owners: `"unique"`, boundaries: `"ignore"` | `"report"` also reports the accesses heki cannot tie to a class or a module ([below](#how-contracts-apply)). The owners also take `"unique"`, their default, which leaves out the names other project classes have too ([Names other classes have](ownership.md#names-other-classes-have)). The reports come from `MUT205`, `MUT206`, `MUT207`, and `IMP202`. These rules run by default. An owner or `import-boundaries` contract that sets `"report"` (or `"unique"`) while a `select` leaves its rule out, or an `ignore` names it, makes `heki check` warn, naming the code to select. An `effect-boundaries` contract reports through `EFF201` itself. |
| `attribution` | owners | `"call-graph"` | Which function an access is judged in ([Where an access is judged](ownership.md#where-an-access-is-judged)). |
| `own-receiver` | owners | `"report"` | `"allow"` allows an access through the method's own `self`, `cls`, or `super()` ([How contracts report](ownership.md#how-contracts-report)). |
| `allowed-protocols` | owners | `[]` | Project protocols. An access through a value annotated with one of them is allowed ([How contracts report](ownership.md#how-contracts-report)). |
| `guarded-by` | `write-owners`, `read-owners` | none | The thread lock every access of the targets holds, named as the attribute or module global that holds it (`"pkg.cache.Cache._lock"`). An access that holds it is allowed ([Locks](ownership.md#locks)). |
| `fresh-objects` | `write-owners`, `effect-boundaries` | `"allow"` | `"report"` also counts a write that constructs the object it writes, one the same call chain created and nothing holds yet. A class's own initialization (`__init__` through `self`) stays allowed ([`write-owners`](ownership.md#write-owners)). |
| `references` | `call-owners`, `effect-boundaries` | `"ignore"` | `"calls"` counts a reference that hands a target on to be called later (`[decide]`, `return decide`, `partial(decide)`) as a call of it. `"calls-and-bases"` also counts a class statement naming a class target as a base, and `"all"` every other use of a target's value ([`call-owners`](ownership.md#call-owners)). |
| `subclasses` | `call-owners` | `true` | `false` makes a class target mean the class itself, not its subclasses ([`call-owners`](ownership.md#call-owners)). |
| `targets-call-each-other` | `call-owners` | `"allow"` | `"report"` judges each target as the only target of its own contract, so the targets may not call each other ([`call-owners`](ownership.md#call-owners)). |
| `allow-calls` | `effect-boundaries` | `[]` | Functions whose effects the boundary allows. heki does not follow the calls into them ([`effect-boundaries`](effects.md#effect-boundaries)). |
| `deep` | `readonly-returns` | `false` | `true` also protects the values below the result: its attributes, items, and elements ([`readonly-returns`](ownership.md#readonly-returns)). |
| `exclude` | `import-boundaries` | `[]` | Modules of `importers` that are not judged, and pairs of an importing and an imported module whose imports the contract accepts (`{ importer = "pkg.cli", imported = "pkg.db" }`) ([`import-boundaries`](imports.md#import-boundaries)). |
| `entry-packages` | `import-boundaries` | `[]` | Packages the rest of the project enters only through their `__init__.py` ([Packages entered through their `__init__`](imports.md#packages-entered-through-their-__init__)). |
| `relative-imports` | `import-boundaries` | `[]` | Modules the importers may import only through a relative import ([Relative imports only](imports.md#relative-imports-only)). |
| `reach` | `import-boundaries` | `"statement"` | `"import-time"` judges every module that loading an importer loads, and `"all"` every module a chain of imports leads to, also through imports inside functions ([`import-boundaries`](imports.md#import-boundaries)). |
| `type-checking` | `import-boundaries` | `"ignore"` | `"report"` also counts the imports under `if TYPE_CHECKING:` ([`import-boundaries`](imports.md#import-boundaries)). |
| `module-reads` | `import-boundaries` | `"ignore"` | `"report"` also counts a module an importer reaches by value without importing it, and a name it reads of a module (`m._f()`) as an import of the name ([Modules reached by value](imports.md#modules-reached-by-value)). |
| `unused-allowances` | all but `readonly-returns` | `"ignore"` | `"warning"` or `"error"` reports each entry of the contract's allowances (its lists of allowed functions, protocols, callees, writes, reads, or imports) that allowed nothing, in a run over the whole project ([Unused allowances](governance.md#unused-allowances)). |

"Owners" are `write-owners`, `read-owners`, and `call-owners`. Lists of code (`allowed-writers`,
`scopes`, and the others) also take [function tables](#function-tables), class keys take
[selector tables](#selector-tables), and the `targets` of `write-owners` and `read-owners` and
the read and write lists of `effect-boundaries` take [attribute tables](#attribute-tables) and
[tables of module names](#tables-of-module-names). A
[defaults table](#defaults-for-the-tables-of-a-kind) sets keys once for every table of a kind.

## Settings to check first

These three settings change what a contract reports more than their names suggest.

| Setting | Default | What it changes |
| ------- | ------- | --------------- |
| [`attribution = "lexical"`](ownership.md#where-an-access-is-judged) | `"call-graph"` | An access is judged in the function whose code holds it, whoever calls that function, so each helper needs an entry of its own. |
| [`passed-to = "pkg.passes.PassSpec"`](effects.md#functions-and-lambdas-a-call-passes) | none | A passed-to table in `scopes` names the callable where it is defined, and selects what its calls pass to the parameter in every module of the project, functions and lambdas alike, with no filter on the other arguments. |
| [`unresolved = "report"`](#how-contracts-apply) | owners: `"unique"`, boundaries: `"ignore"` | The contract also reports what it cannot tie to a class or a module, such as an access on an object of unknown class, under the rule the table above names. A boundary does not report these accesses by default. An ownership contract does, with `"unique"`, its default, which leaves out an access of a name another project class has too unless a caller binds the object to an instance of a target's class. `"ignore"` leaves out all of them. |

## How contracts apply

- An `*-owners` contract protects its `targets` and lists who may touch them. A
  `*-boundaries` contract is drawn around the code it names (`scopes`, `importers`) and lists
  what that code must not reach or import.
- These rules report nothing until a contract exists. The results of `functools.lru_cache` /
  `functools.cache` functions, and of functions that keep their results in a memo they fill
  themselves, are checked without one by `MUT114` (`cached-result-mutation`).
- Declaring a contract selects its rule, whatever its certainty and whatever `select` lists.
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
  its body, its methods, and the scopes nested in them, as in `scopes`.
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
- A name with a module part (`module:qualname`) is a configuration error, as `{,.*}` (now `.*`)
  is, in every key and inside the tables. The error names each entry with what selects the same
  code now: a plain module and name are the dotted name (`pkg.mod:run` is `pkg.mod.run`).
  [Migrating contracts](migrating.md) lists every old form with its new one.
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
  invalid glob in `allowed-protocols`, an unknown group, a
  group in `relative-imports` or on the importing side of `import-boundaries`, a group or a
  `module:name` in `entry-packages`, an import pair with an empty side in the `exclude` of
  `import-boundaries`, or
  an unknown value of `forbid`,
  `fresh-objects`, `unresolved`, `references`, `attribution`, `own-receiver`, `type-checking`,
  or `reach`.
- With `unresolved = "report"` (and `"unique"`, the default of the owner contracts), a contract
  also reports the accesses it cannot tie to a class, each under its own rule (`MUT205` writes, `MUT206` reads, `MUT207` calls): an attribute or
  method named like a target, accessed on an object of unknown class (an unannotated parameter,
  a loop variable, an untyped call result, `Any`, a protocol whose implementations heki cannot
  list). A baseline counts them apart from the violations the typed rules prove. An owner
  contract with it also judges a function some code hands on as a value (a display, a class
  attribute, an argument, a return: `HANDLERS = [helper]`, `REQUIRE = staticmethod(helper)`)
  in that function, as if it had no callers: such a function has callers heki does not see, so
  its allowed callers do not allow what it does.
- With `unresolved = "unique"`, the default of a `write-owners`, `read-owners`, or
  `call-owners` contract, it reports such an access only when the name is one of the targets'
  project classes and no project class outside them has it, or where a caller binds the object
  to an instance of a target's class: see [Names other classes
  have](ownership.md#names-other-classes-have). `unresolved = "ignore"` reports none of them.
- An attribute named through a string (`setattr`, `getattr`, `__dict__`, `vars`) is followed
  when the string is a constant: see [Dynamic names](../scope.md#dynamic-names).

## Selector tables

`allowed-protocols`, the key that lists classes, takes an inline table beside a class pattern:

```toml
[[tool.heki.write-owners]]
name = "parser-state"
targets = ["pkg.parser.base.Parser._items"]
allowed-protocols = [
  { modules = ["pkg.parser", "pkg.parser._*"], names = ["*Host"], exclude = ["pkg.parser.LegacyHost"] },
  { subclasses-of = ["pkg.model.StoreHost"] },
]
```

- `modules`: module globs, the classes defined in one of these modules (`*` spans dots).
- `names`: globs of the qualified name inside the module (`Outer.Inner`, `*Host`,
  `*.<locals>.*`).
- `subclasses-of`: classes by their full name (`typing.Protocol`, `pkg.model.Base`), the project
  classes with one of them in their MRO, the named class included, as `issubclass` tells.
  `typing.Protocol` and `typing_extensions.Protocol` select the same classes, the protocols
  based on either.
- `decorated-with`: decorators by the object they are bound to (`@r` after
  `from pkg.store import register as r` is `pkg.store.register`, and `@registered("x")` is
  `pkg.store.registered`).
- `exclude`: patterns or tables whose classes the table leaves out.

The keys of one table must all hold, the entries of a list add up, and `exclude` removes from
its own table only, so the order of entries does not matter. A group may hold tables
(`[groups] hosts = [{ names = ["*Host"] }]`), and `@name` stands for a group's entries inside
`modules` and `exclude`. A report and a baseline
name a table by its inline form. An unknown key, a key a class table does not take, an empty
table, and a table with `exclude` alone are configuration errors at the line of the table, and
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no class.

A key means the same for both forms: the class patterns of `allowed-protocols` take in
subclasses, so the classes a table selects take in theirs too, and `exclude` applies after, so
excluding a class excludes its subclasses there.

| table key | Ruff | mypy |
|---|---|---|
| `modules` | | `[[tool.mypy.overrides]] module = ["pkg.*"]` |
| `names` | `lint.pep8-naming.ignore-names` | |
| `subclasses-of` | `lint.flake8-type-checking.runtime-evaluated-base-classes` | |
| `decorated-with` | `lint.flake8-type-checking.runtime-evaluated-decorators` | |
| `exclude` | `exclude` | `exclude` |

## Function tables

The lists of functions, `allowed-writers`, `allowed-readers`, `allowed-callers`, the
`forbidden-*` lists, the `invalidators` and `allowed-writers` of `invalidation`, and the `scopes`,
`exclude`, and `allow-calls` of `effect-boundaries`, take an inline table beside a function
pattern:

```toml
allowed-writers = [
  { subclasses-of = ["pkg.store.Store"], methods = "bump" },
  { modules = ["pkg.users"], names = ["reset_*"], exclude = ["pkg.users.poke"] },
  { decorated-with = ["pkg.registry.register"], methods = "run" },
]
```

- `modules`: module globs, the code of these modules: their functions, class bodies, and module
  bodies (`*` spans dots).
- `names`: globs of the qualified name inside the module (`reset_*`, `Store.*`).
- `subclasses-of`: classes by their full name, the methods of the project classes with one of
  them in their MRO, the named class included. `typing.Protocol` and
  `typing_extensions.Protocol` select the methods of the same protocols.
- `decorated-with`: decorators by the object they are bound to, as in a
  [class table](#selector-tables). It selects the functions and methods carrying one, and the
  methods of the project classes carrying one. A subclass of such a class is not selected, as
  the decorator ran on the class it decorates only. `subclasses-of` names the subclasses. On a
  function, `staticmethod`, `classmethod`, `abc.abstractmethod`, `typing.override`,
  `typing.final`, and `functools.wraps` select nothing, as they return it unchanged. In
  `allowed-callers`, the table takes in the calls the decorators of its functions make.
  A name can have several definitions, one in each branch of an `if` or a `try`, and heki judges
  them together. `forbidden-*`, `scopes`, and `targets` select the name when one definition carries
  a listed decorator. `allowed-*`, `allow-calls`, `invalidators`, and the `exclude` of
  `effect-boundaries` select it when every definition carries one, so a definition without it has
  the writes of all of them reported. A table inside the `exclude` of a table is read the opposite
  way to the table it is in. `ends-at` and the tables in its `exclude` select the name when one
  definition carries a listed decorator and none is undecorated, as heki does not follow the walk
  into what `ends-at` selects. The targets of `call-owners` may call each other, and a target with
  a definition that carries none may not. `typing.overload` signatures and the accessors of a
  property belong to the definition they come with.
- `methods`: a glob of the member name, so `bump` selects every method called `bump`.
- `exclude`: function patterns or tables whose functions the table leaves out.

`<tests>` in any of these lists stands for a table selecting the code of the test modules
([Tests and walls](ownership.md#tests-and-walls)).

The keys of one table must all hold (AND), the entries of a list add up (OR), and `exclude`
removes from its own table only. In `scopes`, `exclude`, and the lists of code a table also
selects the code nested in what it selects, and its `exclude` entries name code as a scope does:
`exclude = ["pkg.settings"]` takes out the body and the functions of `pkg.settings`, also those
added later ([Leaving part of a scope out](effects.md#leaving-part-of-a-scope-out)), and
`exclude = ["pkg.store.Store"]` the class body and its methods. In `invalidators` and the
`targets` of `call-owners` a table selects the functions it matches and no others. A group may hold function tables, and `@name` stands for a
group's entries inside `modules` and `exclude`. A function table takes no `classes`, as
`subclasses-of` and `decorated-with` name the classes whose methods it selects. An unknown key, a key a function table does not take, an empty
table, `exclude` alone, and a bad `methods` value are configuration errors at the line of the
table.
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no function, and `unused-allowances` judges one like an entry.

## Attribute tables

The `targets` of `write-owners` and `read-owners`, and the read and write lists of
`effect-boundaries` (`forbid-writes`, `forbid-reads`, `allow-writes`, `allow-reads`), take an
inline table beside a `Class.attr` target. It names the members of the classes it selects:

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
- `attributes`: a glob of the member names (`_cache`, `_[!_]*`), or a list of them
  (`attributes = ["data_type", "default"]`). A list stands for the same table written once for
  each entry: each entry names members by itself and is
  [judged by itself](governance.md#entries-that-match-nothing), so a misspelt name is reported
  alone.
- `key`: the key of the entry the attribute holds, as `Class.attr["key"]` names it
  (`write-owners`, `read-owners`, and the write lists of an effect boundary).
- `exclude`: targets or attribute tables whose members the table leaves out. An entry with a key
  (`Class.attr["key"]`) leaves out the accesses of that entry only: the attribute's other entries,
  a store of the attribute itself, and a read that may read any key stay targets. The same holds
  at every level: an attribute table in `exclude` leaves out what it selects, so what its own
  `exclude` names, an entry with a key too, stays a target of the outer table. The items of a
  class (`Class[*]`) anywhere in the `exclude` of a `read-owners` table are a configuration error,
  as they are as a read target, and so is either form in a table in a read list of an effect
  boundary. A read through a protocol is left out only
  when the exclusions remove the member of every class implementing the protocol.

A table needs both `classes` and `attributes`. `@name` stands for a group's entries inside the
`modules` and `exclude` of the `classes` table too. `decorated-with` is a configuration error in
an attribute table: the declarations do not record the decorators of every member. With
`unresolved = "report"`, an access on an object of unknown class is matched by the `attributes`
glob when a class the table selects has a member of that name from project code that `exclude`
leaves to it, as for a [glob target](ownership.md#globs-on-objects-of-unknown-class). heki does
not know which class such an object is of, but `exclude` says which members the table names: a
name it takes from every selected class having it is not matched there, nor is a written-out
name of `attributes`. A class whose member `exclude` takes counts as a class outside the table
for `unresolved = "unique"` ([Names other classes have](ownership.md#names-other-classes-have))
and for a caller passing one of its instances. An `exclude` entry with a key leaves the
attribute matched, as such a write may be of any entry. A read there that looks up only that key
is left out. A report and a baseline name the table by its inline form.
An unknown key, a key an attribute table does not take, a table without `classes` or
`attributes`, and a bad value are configuration errors at the line of the table.
[`unmatched-contract-entries`](governance.md#entries-that-match-nothing) names a table that
selects no attribute. An effect boundary reports a write or read once per member, and names the
member written or read (`pass:reads:pkg.state.Run.models`), as the table names no one member.
The targets of `invalidation` take no table yet, and those of `call-owners` take
[a function table](ownership.md#call-owners) or an attribute table, as the next section says.

### Attribute tables in call-owners

In `call-owners`, an attribute table names the methods the classes define whose names match
`attributes`, so one group can be the targets of the three owner kinds:

```toml
[tool.heki.groups]
host-private = [{ classes = { modules = ["pkg.core.*"] }, attributes = "_[!_]*" }]

[[tool.heki.read-owners]]
name = "host-private-reads"
targets = ["@host-private"]
forbidden-readers = [{ modules = ["pkg.app"] }]

[[tool.heki.call-owners]]
name = "host-private-calls"
targets = ["@host-private"]
forbidden-callers = [{ modules = ["pkg.app"] }]
```

```console
$ heki check
pkg/app.py:5:5: MUT203 [error, heuristic] `poke` reads `pkg.core.store.Store._count` (by attribute) via `pkg.core.store.Store._bump` inside the forbidden readers of `host-private-reads`
pkg/app.py:5:5: MUT204 [error, heuristic] `poke` calls `pkg.core.store.Store._bump` inside the forbidden callers of `host-private-calls`
pkg/app.py:6:12: MUT203 [error, heuristic] `poke` reads `pkg.core.store.Store._count` (by attribute) inside the forbidden readers of `host-private-reads`
```

In `call-owners`, the attributes the table matches that are not methods (`_items`, `_count`)
are no targets, and a table that names no method is an unmatched entry. `exclude` takes methods
out, and `key` is a configuration error, as a call target names a method and no key. The
function table `{ modules = ["pkg.core.*"], methods = "_[!_]*" }` names the same methods, and a
baseline records the same keys for both.

## Tables of module names

A table of `modules` and `names` names one name in the namespace of each module a glob names.
The `targets` of `write-owners` and `read-owners` take it, and so do the read and write lists of
`effect-boundaries` (`forbid-writes`, `forbid-reads`, `allow-writes`, `allow-reads`):

```toml
[[tool.heki.effect-boundaries]]
name = "plugins"
scopes = ["pkg.plugins.*"]
forbid-reads = [{ modules = ["pkg.*"], names = ["REGISTRY"] }]
```

- `modules`: one module glob, read as in a [function table](#function-tables). `pkg.*` names
  `pkg` and every module below it.
- `names`: one glob of a name in the namespace of those modules (`REGISTRY`, `_*`), without a
  dot.

The table above names `REGISTRY` in `pkg`, in `pkg.api`, and in every other module below `pkg`
that binds it, as `pkg.api.REGISTRY` names it in one module
([Names of a module's namespace](ownership.md#names-of-a-modules-namespace)). A report of an
owner contract and a baseline name the table by its inline form, and a report of a boundary names
the name read (`plugins:reads:pkg.api.REGISTRY`). A key other than `modules` and `names`, more
than one glob in either, and a name with a dot are configuration errors at the line of the table.
For every name of a package and of the modules below it, `pkg.*` needs no table.

## One contract for each package

A project with many packages of one shape needs the same contract for each of them. Write the
package as a name in braces:

```toml
[[tool.heki.write-owners]]
name = "domain-state"
targets = ["org.{domain}.model.State.*"]
allowed-writers = ["org.{domain}.store.*", "org.migrations.*"]
```

The table stands for one contract for each value of `{domain}`, with the value written in: only
`org.orders.store` and `org.migrations` may write `org.orders.model.State`, and only
`org.billing.store` and `org.migrations` may write `org.billing.model.State`. A report names the
contract with its value:

```text
`cross` writes `org.billing.model.State.value` (by attribute) outside the write owners of `domain-state[billing]`
```

- **Values.** A name takes its values from the entries of the key that says what the contract
  guards (`targets`, `scopes`, `producers`, `importers`, `layers`, `independent`, or
  `entry-packages`). Its values are the modules and packages of the analyzed files at its place,
  whatever follows the name in the entry. `org.utils` is a value of
  `org.{domain}.model.State.*` too, and its contract guards nothing. A directory whose name is no
  Python identifier (`org/two-words`) is no value. A new package has its contract from its first
  file on, and a table without any value is no contract: the entries that hold its names are told
  as entries that match nothing.
- **Which values.** `heki inspect --contracts` says how many contracts each table stands for, with
  the first three values, and "no value in the analyzed files" for a table without any:
  ``write-owners `domain-state`, for each `domain` (31): billing, orders, search, ... and 28 more``.
  With `--output-format json` each contract with names has them as `names`, and every value in
  `instances` (`{ "values": { "domain": "billing" } }`).
- **Every key.** A name has the same value in the whole table, also in selector tables and in
  `message`. Text in braces that is no name of the table stays as it is in `message`. `rationale`,
  `owner`, and `test-message` are shown as they are written, with the name in braces.
- **Several names.** `org.{domain}.{part}.*` is a contract for each pair that the modules have. A
  report writes it as `` `parts[orders, model]` ``.
- **`layers`.** `layers = ["org.{domain}.api.*", "org.{domain}.store.*"]` orders the layers of each
  package. An import of another package is no report of it.
- **`unresolved = "unique"`.** On an object of unknown class, an attribute that the classes of
  several packages have is judged by the entries of all of them, as with `*` in place of the name:
  each `store` may write `state.value`, and `org.shared` may not. The report names the contract
  without a value, and `message` keeps `{domain}`. An attribute that one package alone has is judged
  by the entries of that package.
- **`--since`.** The reports of a new package are new, and those of the others stay old. A report on
  an object of unknown class is of the table, not of a package, and so is one of an `independent`
  entry without the name: a package that comes or goes makes none of them new.
- **`independent`.** The packages must know each other here, so a name makes one entry for each
  package in the one table: `independent = ["org.{domain}.*"]` keeps every package from importing
  another ([Independent packages](imports.md#independent-packages)).
- **One table.** In a baseline, in `--record-contract`, in the number of declared contracts, and in
  `heki inspect --contracts` the table is one contract under its own name, and a place that two of
  its values share counts once. An entry that matches nothing, or that allows nothing
  (`unused-allowances`), is told once, when it does so for every value, with the reason of one of
  them. A package without a `store` gives no warning.
- **Groups, `include`, and defaults.** They are written out first, so an entry with a name may come
  from any of them.

A name is a whole part between two dots. These are configuration errors:

- A name in another key that the guarded entries do not have, since it has no value.
- A guarded entry without a name that another one has. Every contract of the table would guard it
  for another package. Give it a table of its own. In `independent` an entry without any name is one
  more entry.
- In any key, text beside a name (`org.{domain}_api.*`), or a glob before it (`*.{domain}.model`).
- A name in a `walk-mirrors` contract.
- A table whose names have more than 256 values. `invalidation` takes 64 contracts in all, and each
  value counts as one.

`{a,b}` stays a [glob](#how-contracts-apply) with two alternatives.

## Defaults for the tables of a kind

A configuration with many tables of one kind repeats the same values in each. A defaults table
per kind, named `<kind>-defaults` (`[tool.heki.call-owners-defaults]`,
`[tool.heki.effect-boundaries-defaults]`, and one for each of `write-owners`, `read-owners`,
`call-owners`, `effect-boundaries`, `readonly-returns`, `invalidation`, and `import-boundaries`),
sets the keys that every table of its kind takes when it does not set them:

```toml
[tool.heki.call-owners-defaults]
attribution = "lexical"
references = "all"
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
- `name` and `targets` name one contract, so they are errors in a defaults table. Any other key
  of the kind may be defaulted, `fail` among them: `fail = false` in `[tool.heki.call-owners-defaults]`
  keeps the reports of every `call-owners` table advisory, and a table with `fail = true`
  makes its reports fail the run.
- A defaults table is one table, not an array of tables. With no table of its kind it changes
  nothing. In a file that is not a `pyproject.toml` it is written without the `tool.heki`
  prefix (`[call-owners-defaults]`).
- A table you add to the file from `heki recommend` takes the defaults like any other, and the
  recommender tries it with them.
- `heki inspect --contracts` lists each defaults table with how many of its tables take each key
  and which other values they set, and names the keys most of them set another value for
  ([A summary of the contracts](governance.md#a-summary-of-the-contracts)).
- An error about a value of a defaults table is reported at the defaults table. A word a key does
  not take and an entry in a removed form are errors there also when every table of its kind sets
  the key itself.
