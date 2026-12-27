# Import contracts

`import-boundaries` declares which modules a module may import. [Contracts](index.md) lists every
kind and the keys they share.

## `import-boundaries`

```toml
[[tool.heki.import-boundaries]]
name = "facts-leaf"
importers = ["pkg.facts"]
allow-imports = ["<stdlib>", "pkg._records"]

[[tool.heki.import-boundaries]]
name = "shared-model-backends"
importers = ["pkg.model.shared"]
forbid-imports = ["pkg.model.backend.*"]

[[tool.heki.import-boundaries]]
name = "no-root-import"
importers = ["pkg.*"]
forbid-imports = ["pkg"]
```

Which modules the modules of `importers` may import, checked by
[`IMP201`](../rules/import-boundary-violation.md). Its names are module patterns: a whole module name
or a glob whose `*` spans dots, never a suffix (`pkg.*` names `pkg`, `pkg.facts` and
`pkg.model.shared`), or one of the groups `<stdlib>` (the standard library),
`<project>` (the project's modules), `<third-party>` (every other module), and, in
`forbid-imports` only, `<private>` (a private module imported from outside its package,
[Private modules](#private-modules)). Groups name imported modules only: a group in `importers`,
a module pattern of `exclude`, or the importer of an import pair is a configuration error.
`entry-packages` names packages instead
([Packages entered through their `__init__`](#packages-entered-through-their-__init__)).
A package's name alone (`pkg.model`) names its `__init__.py` only, without the modules below it.
`pkg.model.*` names all of them. Where only the package is meant, `pkg.model.__init__` says so and
keeps `heki check` from
[warning about the modules it leaves out](governance.md#entries-that-match-nothing).

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first importer | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `importers` | every module | The modules judged. |
| `layers` | none | The layers of the project from top to bottom, in place of `importers` and `forbid-imports`: a module of a layer may not import a module of a higher one ([Layers](#layers)). |
| `independent` | none | Packages of the project that may not import each other, in place of `importers` and `forbid-imports` ([Independent packages](#independent-packages)). |
| `exclude` | `[]` | What the contract leaves out. A module pattern names modules of `importers` that are not judged. An import pair, a table of the importing and the imported modules (`{ importer = "pkg.cli", imported = "pkg.db" }`), names imports the contract accepts. `imported = "pkg.db.Session"` accepts one name of the module, as in `allow-imports`. With `reach`, an import accepted or allowed by a name is not followed. |
| `allow-imports` | `[]` | The modules the importers may import: every other import is reported, but those of `relative-imports`. `"pkg.db.Session"` allows one name the module `pkg.db` binds: only `from pkg.db import Session` imports it, and another name of `pkg.db` is still reported. A glob, and a dotted name of a module outside the project (`"yaml.safe_load"`), name the modules they match and the names a `from` import takes alike. |
| `forbid-imports` | `[]` | When set, only imports of these modules are reported, less the allowed ones, as in [Allowed and forbidden functions](ownership.md#allowed-and-forbidden-functions). `"pkg.parser._*"` forbids the names and the submodules of `pkg.parser` that match, as Python reads `pkg.parser._x` either way: `from pkg.parser.base import _helper` is reported through `"pkg.parser.*._*"`, and `from pkg.parser import jsonschema` and `from pkg.parser.base import Parser` are not. A contract setting none of `allow-imports`, `forbid-imports`, `entry-packages`, and `relative-imports` allows no imports. |
| `entry-packages` | `[]` | Packages entered from outside only through their own module, the `__init__.py`: an import of a module below one, by an importer outside it, is a forbidden import ([Packages entered through their `__init__`](#packages-entered-through-their-__init__)). |
| `relative-imports` | `[]` | The modules the importers may import only through a relative import ([Relative imports only](#relative-imports-only)). |
| `type-checking` | `"ignore"` | `"ignore"` or `"report"`: whether the imports under `if TYPE_CHECKING:`, which never run, count. |
| `reach` | `"statement"` | `"statement"`: each import of an importer is judged. `"import-time"`: every module loading an importer loads while it loads. `"all"`: every module a chain of imports that run leads to. |
| `unresolved` | `"ignore"` | `"ignore"` or `"report"`: whether the imports whose module heki cannot name are reported under [`IMP202`](../rules/unresolved-guarded-import.md): a name the code does not fix, a call that may be `importlib.import_module` or `__import__` (a method of that name on an object of unknown class, a name bound to one on some path), and a relative import that climbs past the top-level package. |
| `module-reads` | `"ignore"` | `"ignore"` or `"report"`: whether a module an importer reaches by value, without importing it, counts as an import of it, and a name it reads of a module (`m._f()`) as an import of the name ([Modules reached by value](#modules-reached-by-value)). |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `exclude` and `allow-imports` that allowed no import. See [Unused allowances](governance.md#unused-allowances). |

`heki recommend` proposes such tables from the packages and file names of the project
([Import walls](../recommend.md#import-walls)), and `heki init --contracts high` enables those no
import crosses, one around the [private modules](#private-modules) among them.

### What `import-boundaries` reports

An import the contract does not allow is reported under `IMP201` in the function, class body, or
module body of the importer that runs it.

- An import counts wherever it runs: in the module body, a class body, a function, or lazily,
  with or without an `ImportError` handler around it. `importlib.import_module` and
  `__import__` with a constant name count as imports of that module.
- `import a.b.c` imports `a.b.c`, not `a` or `a.b`, which it loads first. `from a.b import c`
  imports the submodule `a.b.c` when the package has one and binds no `c` before importing it, and
  `a.b` otherwise. A module below a package of the project that no analyzed file defines is left out
  of the run or missing. Its import breaks a contract that forbids that module, or a name the import
  takes of it, by `forbid-imports`, `layers`, `independent`, `entry-packages`, or
  `relative-imports`, and none that only lists the modules it allows. `from a.b import c` of a name
  `a.b` binds nowhere imports `a.b.c` when the directory of the package has a file of that module
  the run leaves out, as `import a.b.c` does: a `.py` file, a package with an `__init__.py`, or a
  built extension module, not the source of one. The run must analyze the package `a.b` itself: heki
  does not know what a package left out binds. Where a `__getattr__` of the package returns a value
  for `c`, the import takes that value and does not load `a.b.c`. Without such a file the import
  still imports `a.b`, and may import a module that heki does not find. A contract that forbids
  `a.b.c` by its name reports the import either way. When the package binds `c` to an object of its
  submodule after importing it (`from .c import c`), `from a.b import c` imports `a.b`, and also
  `a.b.c` while the package has not run that binding yet.
- One report per import and module. A report's target, which a
  [baseline](../adoption.md#ratchet-baselines) counts it by, is the module imported.
- With `reach = "import-time"` or `"all"`, each module reached is reported once per importer, at the
  import of the importer that starts a shortest chain to it, with the other steps as related
  locations. A step through a parent package counts: loading `pkg.models.base` runs
  `pkg/models/__init__.py` first, also when no analyzed file defines `pkg.models.base`. When the run
  leaves out `pkg/models/__init__.py` and analyzes `pkg`, `pkg.models` is judged as such a step too,
  and what it imports is not known. Where a contract forbids a module left out, a walk reports it
  once per importer and does not report the names taken of it, since heki does not know them. The
  packages holding the importer load before it and are never reached. The importers of one contract
  share their walks, and the chains of their reports share a budget proportional to the import
  graph, spent in the order of the modules. A long chain of imports whose every module is an
  importer can use it up, as each report holds the rest of the chain. Past it, the importers left
  get no report, and `heki check` gives a warning at the contract with the number of importers
  judged, the number left, and the first of those left. The language server logs the warning when it
  loads the project.
- Definitions are not import targets: who may use a class or a function is a
  [`call-owners`](ownership.md#call-owners) or [`read-owners`](ownership.md#read-owners) contract.

These are not seen by default:

- the imports under `if TYPE_CHECKING:`. `type-checking = "report"` counts them.
- a module the importer reaches by value without importing it (`pkg._impl.helper()`), and a name it
  reads of a module it imported (`m._f()` after `import pkg.m as m`, where `from pkg.m import _f`
  is an import of the name). `module-reads = "report"` counts both
  ([Modules reached by value](#modules-reached-by-value)).
- the modules an allowed import loads in turn. `reach = "import-time"` or `"all"` follows them.
- an import whose module heki cannot name (`importlib.import_module(name)`).
  `unresolved = "report"` reports it under `IMP202`.

A start-up contract: loading `pkg.cli` must not load `torch`, however many modules lie between
them.

```toml
[[tool.heki.import-boundaries]]
name = "startup"
importers = ["pkg.cli"]
forbid-imports = ["torch.*"]
reach = "import-time"
```

### Layers

`layers` lists the layers of a project, the top one first. A module may import the modules of its
own layer and of every layer below it. An import of a module of a higher layer is reported:

```toml
[[tool.heki.import-boundaries]]
name = "app-layers"
layers = [
    "app.api.*",
    "app.service.*",
    { modules = ["app.domain.*", "app.events.*"] },
    "app.infra.*",
]
```

```text
app/domain/order.py:1:8: IMP201 (import-boundary-violation) [error] `<module>` imports `app.api.views` while `app.domain.order` loads, in the layer `app.api.*` above `app.domain.*`, a forbidden import of `app-layers`
  |
1 | import app.api.views
  |        ^
  = help: `app.domain.order` is in the layer `app.domain.*`: move what it needs there or below, or move this code up
```

- An entry is a module pattern, a table `{ modules = [...] }`, or a group (`"@api"`). Each is one
  layer, also when the table or the group lists several modules, and these may import each other.
- The table stands for one contract for each layer below the top one: its modules as `importers`,
  the modules of all layers above it as `forbid-imports`.
- `allow-imports` lists modules every layer may import, such as `app.api.types`. `exclude` takes
  modules out of the contract, or accepts one import, as in every contract.
- With `reach = "all"` or `"import-time"`, a chain of imports from a layer to a higher one is
  reported when it leads through modules in no layer. A chain that enters another layer is judged
  at the module where it enters, so each import that breaks the order is reported once. The default
  `"statement"` judges each module's own imports.
- A layer holds modules of the project only. A glob such as `"*.path"` does not name `os.path`,
  and a package without an `__init__.py` is no module of its own. The import of a module that no
  analyzed file defines is judged by its name where the statement names it whole
  (`import app.api.views`), and in `from app.api import views` when the run leaves out a file of
  the package `app.api` that defines it.
- With `unresolved = "report"`, an import of which heki knows only the start of the name
  (`import_module("app." + name)`) is reported when a module of a higher layer that
  `allow-imports` does not list has a name that starts so.
- A module in no layer is not judged. `heki inspect --contracts` prints the number of modules of
  each layer and of those in none, with three of their names.
- A module that two layers name is an error
  ([Entries that match nothing](governance.md#entries-that-match-nothing)), and so is a layer that
  names no module.
- `importers`, `forbid-imports`, `entry-packages`, or `relative-imports` in the same table is a
  configuration error, and so are fewer than two layers. Write these keys in a table of their own.
  The defaults table takes no `layers`.
- A [baseline](../adoption.md#ratchet-baselines) records the module imported, not the layers, so
  its entries stay when you add a layer.

The `layers` contract of import-linter differs in three points: it counts chains of imports always
(here with `reach = "all"`), it takes a package with the modules below it (here `app.api.*`), and
it lists exceptions under `ignore_imports` (here `allow-imports` and `exclude`).

### Independent packages

`independent` lists packages of a project that may not import each other, such as its domains. A
module may import the modules of its own entry and those in no entry. An import of a module of
another entry is reported:

```toml
[[tool.heki.import-boundaries]]
name = "domains"
independent = ["shop.billing.*", "shop.sales.*", "shop.stock.*"]
allow-imports = ["shop.*.api"]
```

```text
shop/sales/order.py:1:8: IMP201 (import-boundary-violation) [error] `<module>` imports `shop.billing.model` while `shop.sales.order` loads, in `shop.billing.*`, which is independent of `shop.sales.*`, a forbidden import of `domains`
  |
1 | import shop.billing.model
  |        ^
  = help: import what `allow-imports` lists, or move what both need to a module outside them
```

- An entry is written as one of `layers` is, and a table or a group that lists several modules is
  one entry. The table stands for one contract for each entry: its modules as `importers`, the
  modules of all other entries as `forbid-imports`.
- `independent = ["shop.{domain}.*"]` lists every package below `shop`, a new one too. While there is
  one package, no import breaks the contract. An entry with
  a name between two dots stands for one entry for each package at its place, in `allow-imports` and
  `exclude` as well, and entries without a name may stand beside it. All of them are independent of
  each other: `["shop.{domain}.api.*", "shop.{domain}.jobs.*"]` also keeps the `api` of one package
  from the `api` of another. To make several parts of a package one entry, write
  `{ modules = ["shop.{domain}.*", "jobs.{domain}.*"] }`
  ([One contract for each package](advanced.md#one-contract-for-each-package) has the rules of a
  name).
- `allow-imports` lists the modules every entry offers to the others. `exclude` accepts one import
  with a pair, or takes modules out of the contract.
- `reach`, `unresolved`, and `heki inspect --contracts` work as for `layers`: a chain of imports
  is followed through modules in no entry, and ends at the entry it enters. With `reach = "all"`
  or `"import-time"`, `import shop.billing.api` also loads the package `shop.billing`, whose
  `__init__.py` runs first, so the table allows both:
  `allow-imports = ["shop.billing", "shop.billing.api"]`.
- A module that two entries name is an error, and so are an entry that names no module, a single
  entry without a name, and the keys `importers`, `layers`, `forbid-imports`, `entry-packages`, and
  `relative-imports` in the same table. The defaults table takes no `independent`.

### Modules reached by value

With `module-reads = "report"`, a module that an importer reaches by value, without an import
statement, counts as an import of that module, and is reported under `IMP201` as a read (`` `f`
reads `pkg._impl` by value ``):

- an attribute that is a project module: a submodule read through its package
  (`pkg._impl.helper()`), also handed on (`register(pkg._impl)`), or a name of another module
  holding the module (`pkg.helpers.impl`, also `from pkg.helpers import impl`).
- `getattr(pkg, "_impl")` with a constant name, and a call returning a project module.
- `sys.modules["pkg._impl"]` with a constant key, for any module.

An import by a constant name (`importlib.import_module("pkg._impl").helper()`) is an import, with
or without the key. What it gives is not counted again.

A read names no module by its spelling, so a module of `relative-imports` is allowed. A read
loads nothing: with `reach`, it is judged in its importer only. The report's target is the
module, so an import and a read of the same module in one function share one baseline entry,
which counts both. A read keeps the timing an import in its place has: under `if TYPE_CHECKING:`
it counts only with `type-checking = "report"` (`` reads `pkg._impl` by value under
`TYPE_CHECKING` ``), and `reach = "import-time"` counts only the reads of the module body. A load
of a name bound to the module (`impl.helper()` after `impl = pkg._impl`) is no further read. `sys.modules["m"]` is taken to hold the module `m`: a module
that puts another object there is not modelled.

A name read of a project module through the module object counts as `from module import name` does,
and an entry of `forbid-imports` that names it forbids it. `forbid-imports = ["pkg.*._[!_]*"]`
reports `m._helper()` after `import pkg.mod as m` (`` `f` reads `pkg.mod._helper` by value ``), and
also `getattr(m, "_helper")`, `vars(m)["_helper"]` and `vars(m).get("_helper")`:

- The module is the one the value is, whatever name it has in the importer. The name is the one read:
  a name that `pkg.api` imports from `pkg.mod` is `pkg.api.name` when read there.
- An entry that names the module too (`app.billing.*`, `app.billing`) is reported at the import of the
  module, and the names read of it give no further reports. A contract that only lists
  `allow-imports` allows an allowed module with all its names.
- `allow-imports = ["pkg.mod._helper"]` allows the name to every importer, and an import pair of
  `exclude` to one.
- Setting or deleting a name (`m._limit = 1`) reads nothing. `m._items.append(1)` reads `_items`.
- What is read of a module that is itself imported under `if TYPE_CHECKING:` is not counted, also with
  `type-checking = "report"`: that import never binds the name. The import counts.
- A name of a module outside the project (`yaml.load(text)`) is not counted. Name the function in a
  [`call-owners`](ownership.md#call-owners) contract or in the `forbid-calls` of an
  [effect boundary](effects.md#effect-boundaries).

### Packages entered through their `__init__`

`entry-packages` lists packages that the rest of the project enters only through their own
module, the `__init__.py`. Each package keeps its modules to itself, and its own modules import
each other freely. One block serves many packages:

```toml
[[tool.heki.import-boundaries]]
name = "entry-packages"
entry-packages = ["app.billing", "app.billing.invoice", "app.shipping"]
```

An import of a project module strictly below a listed package, by an importer outside that
package, is a forbidden import (`` `<module>` imports `app.billing.charges` while
`app.shipping.orders` loads, inside `app.billing`, which is entered through `app.billing` only, a
forbidden import of `entry-packages` ``). Without `message`, the help says to import it from the
package, or add it there.

- The package itself is the entry: `import app.billing` and `from app.billing import Invoice`
  (a name the package binds, a re-export) are fine. `from app.billing import charges` (a
  submodule), `import app.billing.charges`, and `from app.billing.charges import refund` are
  not.
- Inside, imports are free, but a nested entry package is entered through itself: with
  `app.billing.invoice` listed too, `app.billing.api` imports `app.billing.invoice.lines` only
  through `app.billing.invoice`. A report names the outermost package the importer is outside
  of.
- Every importer outside the package counts, one of another top-level package too (`scripts`,
  `tools`), but no test module, as for `<private>`. Under `if TYPE_CHECKING:` an import counts
  only with `type-checking = "report"`, and with `module-reads = "report"` a read by value
  (`app.billing.charges.refund(1)`) counts too. With `reach`, only the importer's own imports
  are judged.
- An entry is a package or a glob whose `*` spans dots: `"app.domain.*"` makes `app.domain`
  and every package below it an entry package, at every depth, so list the packages by name to
  keep it to some of them. A module below a name makes it a package: an entry with none below it matches nothing
  and is an [entry that matches nothing](governance.md#entries-that-match-nothing) ("names no package with modules
  below it"). A group or a name with a colon in `entry-packages` is a configuration error.
- The key is a list of forbidden imports: `allow-imports` carves a module out for every
  importer, an import pair in `exclude` is a friend, and a module pattern in `exclude` takes an
  importer out.
  `forbid-imports` beside it forbids its own modules, and an import both forbid is one
  report, by `forbid-imports`.

A layer and every package in it, with one public submodule and one friend:

```toml
[[tool.heki.import-boundaries]]
name = "domain-packages"
entry-packages = ["app.domain.*"]
allow-imports = ["app.domain.*.events"]
exclude = [{ importer = "app.admin", imported = "app.domain.orders.repository" }]
module-reads = "report"
message = "import from the package, not from its modules"
```

`app.domain` is an entry package too, so `app.web.views` imports the layer through `app.domain`
only: `from app.domain.orders import Order` and `from app.domain.orders.models import Order`
are reported, and `from app.domain.orders.events import Placed` is not.
`app.domain.orders.models.Order()` after `import app.domain.orders` is reported as a read by
value. To keep `app.domain` open, list its packages by name (`"app.domain.orders"`).

Only the names a package lists: forbid the names of the package and its modules, and allow the
listed ones by name.

```toml
[[tool.heki.import-boundaries]]
name = "billing-exports"
exclude = ["app.billing.*", "tests.*"]
forbid-imports = ["app.billing.*"]
allow-imports = ["app.billing.Invoice", "app.billing.charge"]
```

`from app.billing import refund` is reported, and `from app.billing import Invoice` is not.
`app.billing.*` names the package too, so `import app.billing` is reported as well: the contract
stops a name taken through the module (`billing.refund()` after `import app.billing as billing`) at
the import.

### Private modules

`forbid-imports = ["<private>"]` keeps every package's private modules to the package. One
block serves the whole project:

```toml
[[tool.heki.import-boundaries]]
name = "private-modules"
forbid-imports = ["<private>"]
exclude = [{ importer = "pkg.parser", imported = "pkg.model._*" }]
```

A module with a segment that starts with an underscore belongs to the package above its first
such segment, its owner: `pkg.model._impl` and `pkg.model._base._x` belong to `pkg.model`. A
dunder segment (`__main__`) is not private. The import is reported (`` `f` imports
`pkg.model._impl` while `pkg.cli` loads, private to `pkg.model`, a forbidden import of
`private-modules` ``) when:

- the importer is outside the owner (`pkg.model` and the modules below it import their own
  private modules freely) and in the same top-level package. A private module of the top
  package (`pkg._shared`) and a top-level one (`_tools`) are the whole package's, and another
  top-level package's private names are a single-file check (Ruff's `PLC2701`).
- the importer is no test module (as `IMP104` decides it: `test_*.py`, `tests/`, `conftest.py`,
  the files the pytest settings name). Tests reach into the packages they test.
- the import counts for the contract: under `if TYPE_CHECKING:` only with `type-checking =
  "report"`, and with `module-reads = "report"` a read by value (`pkg.model._impl.Thing`) counts
  too.

The import is judged where it is written: `from pkg.model import Thing` imports the public
package, which may re-export `Thing` from `pkg.model._impl`. With `reach`, the group judges the
importer's own imports only: a private module reached through its package's public module, or
through another module's import, is that module's import. A friend package is an import pair
in `exclude`, and an `allow-imports` entry carves one private module out for every
importer. `<private>` in `allow-imports` or `relative-imports` is a configuration error. An
import whose module heki cannot name is open, as for any forbidden module (`IMP202` with
`unresolved = "report"`).

The group names modules, not names, and it leaves dunder modules out by itself (`pkg.__main__`,
while `pkg.__private` is private). A private name of a module (`from pkg.mod import _helper`)
is a name pattern. A glob keeps its text, so `_*` also matches `__version__`: `[!_]` leaves the
dunder names out, and `__*[!_]` adds the names that start with two underscores and do not end
with one.

```toml
[[tool.heki.import-boundaries]]
name = "private-names"
importers = ["pkg.*"]
forbid-imports = ["pkg._[!_]*", "pkg.*._[!_]*", "pkg.__*[!_]", "pkg.*.__*[!_]"]
module-reads = "report"
```

With `module-reads = "report"` the contract also reports `mod._helper()` after `from pkg import mod`.

### Relative imports only

A package copied into other packages under another name works only while its modules import
each other relatively: `from pkg._runtime import b` names a package the copy does not have.

```toml
[[tool.heki.import-boundaries]]
name = "runtime-leaf"
importers = ["pkg._runtime.*"]
allow-imports = ["<stdlib>"]
relative-imports = ["pkg._runtime.*"]
```

```python
# pkg/_runtime/a.py
from . import b  # allowed
from pkg._runtime import c  # IMP201: allowed only through a relative import
```

- An import names a module relatively when it gives the module's place from the importer:
  `from . import b`, `from .b import f`, `from .. import c`, and
  `importlib.import_module(".b", __package__)` (or `__name__`). By its full name are
  `import pkg._runtime.b`, `from pkg._runtime import b`,
  `importlib.import_module("pkg._runtime.b")`, `__import__("pkg._runtime.b")`, and a relative
  name anchored at a package the code spells, `importlib.import_module(".b", "pkg._runtime")`.
  `__import__` with a `level` other than `0` names a module heki cannot tell, which
  [`IMP202`](../rules/unresolved-guarded-import.md) reports with `unresolved = "report"`.
  `heki inspect --imports` shows how each import names its modules (`spelling`).
- A module the key matches needs no other entry. Imported relatively, it is allowed, also when
  `forbid-imports` names it. Imported by its full name, it is reported, also when
  `allow-imports` names it. An import pair in `exclude` accepts the import either way. A by-name
  import given several names judges each module by the names that give it: one a relative name
  and a full name both give counts as named by its full name.
- The key takes module names and globs, not groups: a relative import reaches only the modules of
  the importer's own top-level package. An importer outside the package of a module the key
  matches cannot name it relatively, so each of its imports of that module is reported.
- The imports judged are the ones the contract counts, as for the other keys: wherever they run,
  and under `TYPE_CHECKING` only with `type-checking = "report"`. With `reach`, how an import
  names its module is judged only at the importer's own imports (with `"import-time"`, those that
  run while it loads): how the modules on a chain import each other is theirs, and a module of the
  key that a chain reaches is allowed.
- A report's target is the module imported, as for the other reports of the contract.
