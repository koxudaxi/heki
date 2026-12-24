# Contracts

A contract is a rule about the project's own code that no type can state, such as which functions
may change an attribute or which modules a package may import. On every run, `heki check` reports
the code that breaks a contract. There are eight kinds, each an array of tables with a rule of its
own:

| Contract | Declares | Rule |
| -------- | -------- | ---- |
| [`write-owners`](ownership.md#write-owners) | who may write an attribute | `MUT201` |
| [`read-owners`](ownership.md#read-owners) | who may read an attribute | `MUT203` |
| [`call-owners`](ownership.md#call-owners) | who may call a function or construct a class | `MUT204` |
| [`effect-boundaries`](effects.md#effect-boundaries) | the I/O, writes, reads, and calls a scope must not reach | `EFF201` |
| [`import-boundaries`](imports.md#import-boundaries) | which modules a module may import | `IMP201` |
| [`readonly-returns`](ownership.md#readonly-returns) | results every caller shares | `MUT202` |
| [`invalidation`](ownership.md#invalidation) | writes that must be announced | `MUT208` |
| [`walk-mirrors`](walk-mirrors.md#walk-mirrors) | functions that must read the places of a document another function reads, with the same filters on the way | `MUT209` |

A rule runs as soon as the configuration has a table of its kind, an experimental one too, and
needs no `select`. The rules of the `unresolved` modes (`MUT205`, `MUT206`, `MUT207`, `IMP202`)
run by default too. A `select` or `--select` that leaves them out does not turn them off, so
`heki check --select EFF101` checks every contract. `ignore` turns a rule off, and the run then
warns about each contract it does not check
([Contracts a run does not check](governance.md#contracts-a-run-does-not-check)). The
page of each kind ([Ownership contracts](ownership.md), [Effect boundaries](effects.md),
[Import contracts](imports.md), [Walk mirrors](walk-mirrors.md)) gives all of its keys and says
what the kind reports and what it does not see. [Advanced keys](advanced.md) lists the keys that
change how a contract matches, and [Project checks over heki facts](project-checks.md) shows how
to write a check that no contract kind covers as a test. For a configuration that an earlier heki
reads, [Migrating contracts](migrating.md) says what to write in place of each form and key heki
no longer reads.

## An example project

The examples below run on a small shop. `shop.core` holds the models and the code that changes
them, and `shop.web` the views that use them.

```python
# shop/core/models.py
class Order:
    def __init__(self, total: int) -> None:
        self.total = total
        self.status = "new"
        self._card = "tok"


class Product:
    def __init__(self, price: int) -> None:
        self.price = price


# shop/core/cache.py
class PriceCache:
    def __init__(self) -> None:
        self.prices: dict[int, int] = {}

    def invalidate(self) -> None:
        self.prices.clear()


# shop/core/store.py
import sqlite3

from shop.core.cache import PriceCache
from shop.core.models import Order, Product


class Store:
    def __init__(self, conn: sqlite3.Connection, cache: PriceCache) -> None:
        self.conn = conn
        self.cache = cache

    def pay(self, order: Order) -> None:
        order.status = "paid"

    def charge(self, order: Order) -> str:
        return order._card

    def reprice(self, product: Product, price: int) -> None:
        product.price = price
        self.cache.invalidate()


class UnitOfWork:
    def __init__(self, conn: sqlite3.Connection) -> None:
        self.conn = conn

    def commit(self) -> None:
        self.conn.commit()


# shop/core/pricing.py
import os

from shop.core.models import Order


def price(order: Order) -> int:
    return order.total * 2


def taxed(order: Order) -> int:
    return price(order) * int(os.environ.get("TAX_RATE", "1"))


# shop/core/settings.py
_SETTINGS = {"currency": "EUR"}


def load_settings() -> dict[str, str]:
    return _SETTINGS


# shop/core/report.py
from shop.web.views import cancel


# shop/web/views.py
import sqlite3

from shop.core.models import Order, Product
from shop.core.settings import load_settings


def cancel(order: Order) -> None:
    order.status = "cancelled"


def receipt(order: Order) -> str:
    return order._card[-4:]


def discount(product: Product) -> None:
    product.price = product.price // 2


def save(conn: sqlite3.Connection) -> None:
    conn.commit()


def set_currency(code: str) -> None:
    settings = load_settings()
    settings["currency"] = code


def currency() -> str:
    return load_settings()["currency"]
```

The packages `shop`, `shop.core`, and `shop.web` each have an empty `__init__.py`. The tables
below go in `pyproject.toml`. A `heki.toml` takes the same tables without the `tool.heki.` prefix
(`[[write-owners]]`). With the seven tables below, `heki check` reports seven functions, one for
each table, and exits with 1.

### `write-owners`

```toml
[[tool.heki.write-owners]]
name = "order-status"
targets = ["shop.core.models.Order.status"]
allowed-writers = ["shop.core.store.Store.*"]
message = "Change an order's status through Store (pay, ...)."
```

Only the methods of `Store` may change `Order.status`. heki reports `cancel`, which sets
`order.status` in `shop/web/views.py`, and shows the message as the help of the report.
`Store.pay` is allowed. So is `Order.__init__`, which sets the status of the order it constructs.
A function that calls `Store.pay` is not reported, since the write is made in `pay`. [Where an
access is judged](ownership.md#where-an-access-is-judged) says how a write in a helper function
is judged.

### `read-owners`

```toml
[[tool.heki.read-owners]]
name = "card-token"
targets = ["shop.core.models.Order._card"]
allowed-readers = ["shop.core.store.Store.charge"]
message = "Only Store.charge reads the card token."
```

Only `Store.charge` may read `Order._card`. heki reports `receipt`. A read through
`getattr(order, "_card")` counts too.

### `call-owners`

```toml
[[tool.heki.call-owners]]
name = "commit"
targets = ["sqlite3.Connection.commit"]
allowed-callers = ["shop.core.store.UnitOfWork.commit"]
message = "Commit only through UnitOfWork.commit()."
```

Only `UnitOfWork.commit` may call `commit()` on a `sqlite3.Connection`. heki reports `save`. A
target outside the project is named by the module that defines it, as `sqlite3.Connection.commit`
here. A class as a target stands for constructing it or a subclass.

### `effect-boundaries`

```toml
[[tool.heki.effect-boundaries]]
name = "pure-pricing"
scopes = ["shop.core.pricing"]
forbid = ["blocking", "reads-environment"]
message = "Pricing takes everything from its arguments, with no blocking I/O and no environment."
```

No code of the module `shop.core.pricing` may do blocking I/O or read the environment, in its own
lines or in the functions it calls. heki reports `taxed`, which reads `os.environ`. A boundary can
also forbid writes, reads, and calls of the project's own attributes and functions
(`forbid-writes`, `forbid-reads`, `forbid-calls`). [Effect boundaries](effects.md) lists them
with every token of `forbid`.

### `import-boundaries`

```toml
[[tool.heki.import-boundaries]]
name = "core-below-web"
importers = ["shop.core.*"]
forbid-imports = ["shop.web.*"]
message = "shop.core does not import shop.web."
```

No module of `shop.core` may import `shop.web` or a module below it. heki reports the import in
`shop/core/report.py`. With `allow-imports` instead, the importers may import only the modules
it names, so the list usually holds `<stdlib>` (the standard library) too. For a project of several
layers, [`layers`](imports.md#layers) lists them from top to bottom in one table, and
[`independent`](imports.md#independent-packages) lists packages that may not import each other.

### `readonly-returns`

```toml
[[tool.heki.readonly-returns]]
name = "shared-settings"
producers = ["shop.core.settings.load_settings"]
```

The table declares that `load_settings()` returns one dict that every caller shares, so no caller
may change it. heki reports
`set_currency`, which changes the dict. `currency`, which only reads it, is not reported.

### `invalidation`

```toml
[[tool.heki.invalidation]]
name = "price-cache"
targets = ["shop.core.models.Product.price"]
invalidators = ["shop.core.cache.PriceCache.invalidate"]
message = "After changing a price, call PriceCache.invalidate()."
```

Code that changes `Product.price` must call `PriceCache.invalidate()` before it returns. heki
reports `discount`. `Store.reprice` calls it and is not reported. `allowed-writers` lists the
functions that may change the target without the call.

The eighth kind, `walk-mirrors`, compares two walks of a loaded document: [Walk
mirrors](walk-mirrors.md) shows it on an example of its own.

## How names are read

- A full dotted name names one thing. `shop.core.models.Order.status` is the attribute `status`
  of the class `Order` in the module `shop.core.models`. A name may also start with a class, as
  `Order.status` does, and then names that attribute of every project class called `Order`.
- A module name such as `shop.core.pricing` names that module's own code. That is its module body
  (the lines that run when it is imported), its functions and classes, their methods, and the
  functions and lambdas nested in them. It does not name the modules below it.
- `shop.*` names `shop` itself and every module below it, at any depth, with all their code.
- `Store.*` names every method and attribute of `Store`. In a list of functions such as
  `allowed-writers`, and in `scopes`, the class name alone (`shop.core.store.Store`) names the
  class body, its methods, and the functions nested in them.
- A package's name alone (`shop.core`) names only its `__init__.py`. Write `shop.core.*` for the
  package and every module below it. Where the bare name leaves reports out, `heki check` warns
  about it ([Entries that match nothing](governance.md#entries-that-match-nothing)).
- In `targets`, `Store.save` covers the methods that override it in subclasses too. In a list of
  code such as `allowed-callers`, the same name is that one method.
- The names of `import-boundaries` are module names and module patterns (`shop.web.*`), never a
  class.
- The keys `allowed-*` and `forbidden-*` name who may do something: writers, readers, callers. The
  keys `allow-*` and `forbid-*` name what may be done: imports, calls, reads, writes. A key with the
  other prefix is a configuration error that names the right one.
- A name may be a glob with `*`, `?`, `[...]`, or `{a,b}`. A project name that matches nothing in
  the analyzed files is reported: an error in `targets`, `scopes`, `importers`, `layers`,
  `independent`, `entry-packages`, and `producers`, which fails the run, and a warning in the
  other keys ([Entries that match nothing](governance.md#entries-that-match-nothing)).

- A `{name}` between two dots, as in `shop.{domain}.models.*`, makes the table one contract for each
  package at that place ([One contract for each package](advanced.md#one-contract-for-each-package)).

[How contracts apply](advanced.md#how-contracts-apply) gives every rule of matching, globs and
private names included.

## Keys every kind shares

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its subject | The contract's name in reports and baselines ([below](#naming-a-contract)). |
| `message` | none | The help of every report of the contract, such as the function to call instead. |
| `test-message` | none | The help of the reports in test code, in place of the whole help ([below](#why-whom-to-ask-and-what-tests-do)). |
| `rationale` | none | Why the contract exists and what may change it ([below](#why-whom-to-ask-and-what-tests-do)). |
| `owner` | none | Whom to ask about it, a team or a channel ([below](#why-whom-to-ask-and-what-tests-do)). |
| `fail` | `true` | `false` keeps the contract advisory ([below](#failing-on-a-contract)). |
| `baseline` | `"allow"` | `"never"` keeps the reports of the contract out of a baseline ([Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline)). |

An `*-owners` contract protects its `targets` and lists who may touch them, by an `allowed-*` list
of the functions that may (every other access is reported) or a `forbidden-*` list of those that
may not ([Allowed and forbidden functions](ownership.md#allowed-and-forbidden-functions)). It
also reports an access of a target's name on an object of unknown class (an unannotated parameter,
`Any`). When another project class has a member of that name, or the target is a member of a class
outside the project, it reports such an access only where a caller passes an instance of a
target's class (`unresolved = "unique"`, [Names other classes
have](ownership.md#names-other-classes-have)). A
`*-boundaries` contract is drawn around the code it names (`scopes`, `importers`) and lists what
that code must not reach or import. A list that several contracts share goes into a
[named group](governance.md#named-groups).

## An owner or a boundary

Three tables can keep a layer from changing a field, and each reports different code. Take
`shop.services`, with the owner `OrderService.pay` and a public helper `set_status`, which both
assign `Order.status`, and three functions of the module `shop.web`: `cancel_view` assigns
`order.status` itself, `refund_view` calls `set_status`, and `pay_view` calls
`OrderService().pay`.

| You want | Write | `cancel_view` | `refund_view` | `pay_view` |
| --- | --- | --- | --- | --- |
| only `OrderService` changes the status, whoever calls it | `write-owners`, `allowed-writers = ["shop.services.OrderService"]` | reported | reported, in `set_status` | not reported |
| `shop.web` never assigns the status itself | `write-owners`, `forbidden-writers = ["shop.web"]` | reported | not reported | not reported |
| nothing `shop.web` runs, however deep, changes the status | `effect-boundaries`, `scopes = ["shop.web"]`, `forbid-writes = ["shop.models.Order.status"]` | reported | reported | reported |

[Where an access is judged](ownership.md#where-an-access-is-judged) says why the first table
reports `set_status` and not `refund_view`.

### Why, whom to ask, and what tests do

`message` tells the author of a change where the code goes instead. Three more keys hold what a
person or an agent needs when that is not enough. None of them changes what heki reports.

```toml
[[write-owners]]
name = "payment-status"
targets = ["shop.models.Payment.status"]
allowed-writers = ["shop.store.Store.*"]
message = "status changes only in shop.store, which writes the ledger entry too"
rationale = "A status without its ledger entry breaks the monthly report. A new way to change it is a new method of Store."
owner = "payments team, #payments"
test-message = "build the payment with tests.factories.paid_payment() instead of setting status"
```

- `rationale` says why the contract exists, and when the answer to a report is a new function of
  the owner or a change of the contract.
- `owner` is free text. heki does not check it.
- The text output of `heki check` ends with both, once for each contract it reports:

  ```text
  write-owners `payment-status`  owner: payments team, #payments
    why: A status without its ledger entry breaks the monthly report. A new way to change it is a new method of Store.
  ```

  JSON output has them in `contracts` of each report, and `heki inspect --contracts` shows them too.
- `test-message` replaces the whole help of a report in test code: a fixture that sets
  `payment.status` needs a factory, and the functions of the owner are the wrong hint there. Test
  code is the files pytest collects tests or reads fixtures from: files below `tests/`, `test_*.py`,
  `*_test.py`, `tests.py`, `conftest.py`, and what `python_files` of the pytest settings names. When
  a report is of several contracts, the first that sets the key gives the help.

A [defaults table](advanced.md#defaults-for-the-tables-of-a-kind) can set each of them for a kind,
and an empty text (`owner = ""`) in a table takes the default back.

## Naming a contract

A contract without `name` is named by the first entry of its subject, with ` +N` after it for the
N other entries. The subject is `targets`, the `scopes` of an effect boundary, the `importers` of
an import boundary (without them its `layers`, then its `independent`, then its `entry-packages`),
and the `producers` of `readonly-returns`. A group counts as one entry, written `@name`. So a
`write-owners` table with three targets, the first `pkg.models.Order.status`, is named
`pkg.models.Order.status +2`, and a contract with an empty subject is named by its kind. Two
contracts of one kind with the same name, one of them named this way, are a configuration error
that asks for a `name`.

The name changes with the first entry and with the number of entries. A baseline keys a report
by what its code reaches, not by the name of its contract, so the change moves no entry
([Ratchet baselines](../adoption.md#ratchet-baselines)). A file before version 8 keys an
`EFF201` report by the name of its effect boundary: `heki baseline upgrade` rewrites it.

## Failing on a contract

Every report of a contract fails `heki check` (and `--watch`): exit code 1, whatever the
report's tier and severity. `fail = false` keeps a contract advisory: its reports are warnings,
and fail the run only as the lint settings say (`fail-on`, and `fail` naming the rule). Every
kind of contract has the key.

```toml
[[tool.heki.write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields"]
allowed-writers = ["Store.*"]
fail = false
```

- Other warnings stay advisory: a failing contract does not change `fail-on` or the tier of a
  report. It makes the severity of the contract's reports `error` in every output, so a
  heuristic report of the contract shows `[error, heuristic]`, and its GitHub annotation is an
  `error` (see [Continuous integration](../adoption.md#continuous-integration)).
- A report that several contracts find stands for each of them, and fails the run when one of
  them fails. A `MUT202` report is of the `readonly-returns` tables naming a producer
  the changed value may come from: all of them when the change reaches the producer's result
  itself, and only those with `deep = true` when it changes a value below it.
- A report that a [baseline](../adoption.md#ratchet-baselines) records, or that an inline
  [suppression](../configuration.md#inline-suppressions) hides, does not fail the run. With `--touched`, the reports
  the run shows decide. The note about the ones it does not show says how many would fail it.
- The closing note of a text run, which counts the reports that do not fail the run, leaves these
  reports out.
- `fail = false` in a [`<kind>-defaults` table](advanced.md#defaults-for-the-tables-of-a-kind) applies to
  every table of the kind that does not set `fail` itself.
- `fail-on = "warning"` is still there for a project that wants every warning and heuristic
  report to fail the run. To fail the run on the reports of single rules that belong to no
  contract (`IMP101`), list them in [`lint.fail`](../configuration.md#rule-selection-toolhekilint).
