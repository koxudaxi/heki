# State Ownership and Mutation

heki finds in-place changes of read-only parameters, cached results, and frozen fields, and enforces your own rules about who may change, read, or call what.

Python has no owner for a value: any code that reaches an object can change it. Type checkers see a change made on a value of a read-only type. heki follows the value through aliases and helper calls, so it also sees the change that a function three calls below makes. This page has three parts: who may change, read, or call what, how to leave a borrowed or shared value alone, and values that may be used only once. A table at the end maps the ideas to the words Rust uses for them. [Contracts](contracts/index.md) has every key, and [Rules](rules/index.md) has one page per rule.

Each entry names its rule and its tier, as `heki rule --all` gives it. An exact rule states a fact about the code. A heuristic rule can be wrong about the code, runs only when you select it or declare its contract, and its reports are warnings. An opt-in rule is off until you name it in `extend-select`, for example `--extend-select MUT115`. A prefix such as `MUT`, or `ALL`, also runs it unless it is experimental, and shows its exact reports only. An experimental rule can change or go away between releases, and [Experimental Features](experimental.md) says why each one is marked.

## 📜 Who may change, read, or call what

Some rules belong to your project, not to Python: only `app.store` may append to `Order.items`, only `app.billing` reads a card token, nothing changes the settings object that `load_settings` returns. Write them down once and `heki check` enforces them across files, aliases, and helpers.

| You want | Contract | Rules | Tier |
| --- | --- | --- | --- |
| Only some functions change an attribute, a container, the items of a container class, or a name of a module | `write-owners` | [`MUT201`](rules/write-owner-violation.md), [`MUT205`](rules/unresolved-guarded-write.md) | heuristic, contract |
| Only some functions read an attribute or a name of a module | `read-owners` | [`MUT203`](rules/read-owner-violation.md), [`MUT206`](rules/unresolved-guarded-read.md) | heuristic, contract |
| Only some functions call a function, method, or class | `call-owners` | [`MUT204`](rules/call-owner-violation.md), [`MUT207`](rules/unresolved-guarded-call.md) | heuristic, contract |
| Nobody changes a shared value that a producer returns | `readonly-returns` | [`MUT202`](rules/readonly-return-mutation.md) | heuristic, contract |
| Every change of an attribute is followed by a call that announces it | `invalidation` | [`MUT208`](rules/write-without-invalidation.md) | heuristic, contract |

The second rule of each owner contract (`MUT205`, `MUT206`, `MUT207`) is its strict mode. It reports what heki cannot place: an attribute named like a target that is written on an object of unknown class. By default (`unresolved = "unique"`) it leaves out the names other project classes have too, the names of targets no project class has (a member of a class outside the project), and a new attribute name no project class has ([Names other classes have](contracts/ownership.md#names-other-classes-have)). `unresolved = "report"` reports those too, and `"ignore"` none. The rule runs by default. A contract that sets `"unique"` or `"report"` while `ignore` names its rule makes `heki check` warn. An assignment of a property on such an object (`x.balance = 5`) hides what the property's setter writes: no mode reports it for a target the setter stores.

A write under a name computed at run time (`setattr(obj, name, value)`) may be a write of any attribute a contract guards, and `MUT205` reports it. Constant text at the start or end of the name (`f"visit_{op}"`) leaves the targets whose names fit it. A name taken from the functions an object has and written back on that object (`for name, f in inspect.getmembers(cls, inspect.isfunction): setattr(cls, name, wrap(f))`) leaves the targets that may hold a function: an annotation on the attribute (`self.results: list[str] = []`) removes the report.

A contract rule is on as soon as a contract table exists. Its reports fail the run unless the table sets `fail = false`. Record today's findings in a [Ratchet baseline](adoption.md#ratchet-baselines) first, so only new breaks fail.
A contract that lists every allowed site itself can keep its reports out of the baseline with [`baseline = "never"`](contracts/governance.md#keeping-a-contract-out-of-the-baseline).

Each exception an `allowed-*` list grants can say why: list it in a [group with a `reason`](contracts/governance.md#reasons-for-allowances). With [`baseline-exact = true`](adoption.md#exact-baselines), a baseline entry that can shrink fails the run, so a fixed break cannot come back unnoticed.

An exception outlives the code it allowed: a function that no longer writes the target keeps its place in `allowed-writers`, and a later write there passes unseen. Set [`unused-allowances = "warning"` or `"error"`](contracts/governance.md#unused-allowances) (opt-in, default `"ignore"`) on a `write-owners`, `read-owners`, or `call-owners` contract or its defaults table, and `heki check` over the whole project reports each `allowed-*` and `allowed-protocols` entry that allowed no access of the targets.

### Only the store changes the order

```toml
# heki.toml
[[write-owners]]
name = "order-store"
targets = ["app.models.Order.items"]
allowed-writers = ["app.store.*"]
message = "change Order.items through app.store"
```

```python
# app/models.py
class Order:
    def __init__(self) -> None:
        self.items: list[str] = []
```

```python
# app/store.py
from app.models import Order


def add_item(order: Order, item: str) -> None:
    order.items.append(item)
```

`app/checkout.py` changes the list through a helper in another file. Every import here is allowed
by the import layers, and heki follows the write through the helper.

```python
# app/util.py
def append_to(items: list[str], item: str) -> None:
    items.append(item)
```

```python
# app/checkout.py
from app.models import Order
from app.util import append_to


def add_gift_wrap(order: Order) -> None:
    append_to(order.items, "gift-wrap")
```

```console
$ heki check
app/checkout.py:7:5: MUT201 (write-owner-violation) [error, heuristic] `add_gift_wrap` writes `app.models.Order.items` (through a helper) via `app.util.append_to` outside the write owners of `order-store`
  |
7 |     append_to(order.items, "gift-wrap")
  |     ^
  = related: app/checkout.py:7:5: `add_gift_wrap` calls `app.util.append_to`
  = help: change Order.items through app.store; allowed writers of `app.models.Order.items`, as examples only: `app.store.add_item`. When none does what this code means, add a function where the contract allows it, or ask the contract's owner

Found 1 error(s) in 4 file(s) (1 heuristic).
```

The files pass Ruff, and mypy, Pyright, Pyrefly, and ty in strict mode. The run exits with code 1. `read-owners` and `call-owners` take the same shape with `allowed-readers` and `allowed-callers`. A target covers the subclasses of its class too, and a read or call through a value typed with a project `Protocol` that only the class and its subclasses implement: with `Order` the one class implementing `HasItems`, `cart.items` with `cart: HasItems` reads `Order.items` ([`read-owners`](contracts/ownership.md#read-owners)). A class target of `call-owners` also covers the copies `dataclasses.replace(order, ...)` and `copy.replace(order, ...)` make of an instance of a stdlib dataclass (or a `NamedTuple`, for `copy.replace`), which call the class with the changed fields. Where a class along the MRO defines its own `__replace__`, that method decides what the copy is, and the call is not reported (`MUT204`, heuristic, contract).

With the default `attribution = "call-graph"`, a function the owners call needs no entry of its own while every path of calls into it starts in an owner. Once a function outside the owners calls it too, its access is reported in its own file, and the report names that caller ("called from `app.views.cancel` (line 6), which is not an owner", or the first two such callers and how many more) and lists the calls as related locations, so `heki check --touched` on the caller's file shows it ([Where an access is judged](contracts/ownership.md#where-an-access-is-judged)).

A value typed with a project `Protocol` is an instance of the protocol or of a project class that implements it, and which classes count depends on the code that uses the value. Code outside test modules counts the implementers in production modules only, because it runs without the tests, and test code counts every implementer. A write, a read, or a call through the value, and the value handed to a helper that does not type it, follow the classes the code counts. A contract target is matched once for both kinds of code and counts every implementer: it covers an access through the protocol only when each implementing class, those of test modules included, is of the target's class family, so a fake in `tests/` outside the family stops the match in production code too. A call through the value is also a call of the method the protocol declares, where no class the code counts implements the protocol as well: `h._helper()` with `h: Host` is reported by `MUT204` under the target `Host._helper`, and a later implementation changes nothing about it. Tier: unchanged. `MUT201`, `MUT203`, and `MUT204` stay heuristic, contract.

The same holds for a project class and its subclasses. Code outside test modules sees the subclasses in production modules only, so a call or a read through the base class there does not run a method or a property a subclass in a test module overrides, and the same access in a test module may. Facts that need every class of a family to agree still count the subclasses of test modules, as one more class can only turn such a fact off. Tier: unchanged. The writes `MUT101` and `MUT107` report follow the same split: a method of a production module is reported only for what the cached properties and the `__hash__` of production classes read, and the tier of its `MUT101` report counts only those classes, while a read in test code after it (`MUT111`) still counts the cached property of a subclass in a test module. Tier: a production method's `MUT101` that only a subclass in a test module kept heuristic is exact.

A `call-owners` target may also name a class outside the project. With `references = "calls-and-bases"` or `"all"`, a class statement naming it among its bases (`class T(unittest.TestCase)`) subclasses it, and, unless `subclasses = false`, so does one naming a project class deriving from it in any module (`class T(Base)` with `class Base(unittest.TestCase)`). A base heki cannot name, such as a parameter, is not reported (`MUT204`, heuristic, contract, opt-in through `references`, [`call-owners`](contracts/ownership.md#call-owners)).

A `write-owners` target can also name the items of a project class that derives from a builtin `dict`, `list`, or `set`: `Imports[*]` names every item of its instances and `Imports["typing"]` one entry. An item store or deletion, a mutating method or in-place operator the class inherits (`imports |= other`), and a change in place of an item are writes of them, also through an attribute that holds the instance and through a helper it is handed to ([Items of a container class](contracts/ownership.md#items-of-a-container-class), `MUT201`, heuristic, contract).

A container that two attributes hold is written through either of them. A class whose `__init__` binds an attribute to a parameter as passed (`self.abbrs = abbrs`) holds the container a construction hands it from a typed attribute (`AbbrProcessor(self.abbrs)`), so `self.abbrs[k] = v` in the processor writes a target on `AbbrExtension.abbrs`, also for the `forbid-writes` of an effect boundary, and the report names the attribute written through. An attribute `__init__` binds to an attribute of an object of known class (`self.symbols = facts.symbols`) has the type of that attribute, so a read or a write through an item of it (`self.symbols[name].kind`) names the class of the item. Instances of one class that share a container change it for each other, and their own initialization, `own-receiver = "allow"`, and `fresh-objects = "allow"` do not allow that change ([`MUT201`](rules/write-owner-violation.md), heuristic, contract).

A `write-owners` or `read-owners` target can also name a name of a module's namespace: `app.api.run` is the `run` that `app.api` binds, and `app.api.*` every name it binds and the modules below it. An assignment, `del`, `setattr`, or `delattr` through the module object, a change in place of the container it holds through the module object (`api.HANDLERS.append(f)`), and a store in a function that declares the name `global`, write it. `app.api.LIMIT`, `getattr(api, "LIMIT")`, and an import of the name with each use of what it binds read it ([Names of a module's namespace](contracts/ownership.md#names-of-a-modules-namespace), `MUT201`, `MUT203`, heuristic, contract). A `write-owners` target also names an attribute of a module or class outside the project by its full name, such as `sys.stdin`, `pathlib.Path.*`, or the entries `sys.modules["app.*"]`, so one contract keeps tests from patching them ([Symbols outside the project](contracts/ownership.md#symbols-outside-the-project)). A target without a key, such as `os.environ`, counts every change of the mapping in place: item stores and `del`, `os.environ.update(...)`, `pop`, `setdefault`, `clear`, and `popitem`, so `targets = ["os.environ"]` with `allowed-writers = ["app.cli.main"]` names the one function that sets environment variables. A patch call writes what it replaces, as the assignment it stands for: `monkeypatch.setattr(api, "run", f)`, `monkeypatch.setattr("pkg.api.run", f)`, `mock.patch("pkg.api.run")` in a `with` or as a decorator, `mocker.patch.object(api.Client, "send")`, `monkeypatch.setitem(sys.modules, "pkg.api", m)`, `monkeypatch.setenv("DEBUG", "1")` (writes `os.environ["DEBUG"]`) ([Patch calls](contracts/ownership.md#patch-calls), `MUT201`, heuristic, contract). A store or deletion through a project class object writes the class attribute the same way: `Client.send = f`, `setattr(Client, "send", f)`, `del Client.send`, and `delattr(Client, "send")`, through an import or a local, and also through a class object that is the class or a subclass, such as `cls.send = f` in a class method, a parameter typed `type[Client]`, `type(client).send = f`, or `client.__class__.send = f` (`MUT201`, heuristic, contract).

A `read-owners` target names an attribute outside the project the same way (`sys._getframe`): every load of it heki resolves reads it, and a name loaded only to be called there is a call (`MUT204`). Where a library object serves its attributes through `__getattr__` (heki's catalog lists them: `pytest.mark`, whose `MarkGenerator` makes a mark for any name not starting with an underscore), a name is read wherever it is loaded, also where it is called: `@pytest.mark.skip(reason="x")`, and `@mark.skipif(...)` after `from pytest import mark`, read `pytest.mark.skip` and `pytest.mark.skipif`, and the decorator call is a call of them too. A target without a glob that the analyzed files only call (`pytest.skip`) can never match a read: with `unmatched-contract-entries = "error"` it is reported, and the message says it names no read outside the project, only calls of it, and no library `__getattr__` heki knows serves it. Tier: heuristic, contract ([Symbols outside the project](contracts/ownership.md#symbols-outside-the-project), [`MUT203`](rules/read-owner-violation.md)).

A read through an `operator.attrgetter` object made with constant names is a read of what it names, wherever the object is made and held: `NAME = attrgetter("name")` in one module and `NAME(order)` in another, a local, an attribute, a class attribute its class body binds once and no code stores again (`self.NAME(order)`, `Order.NAME(order)`), an inline call, and the `key` of `sorted`, `min` or `max`, which reads each item. With several arguments, `max(a, b, key=NAME)` reads `a.name` and `b.name`. A key can read a class attribute on each item in a list of class objects. A getter can also read a name from a namespace. For example, `itemgetter("name")(vars(order))` reads the same field as `order.__dict__["name"]`. A dotted name reads each attribute on the way (`attrgetter("customer.email")`) ([`read-owners`](contracts/ownership.md#read-owners), `MUT203`, heuristic, contract).

### Every change must be announced

```toml
# heki.toml
[[invalidation]]
name = "order-total"
targets = ["app.models.Order.items"]
invalidators = ["app.cache.order_changed"]
message = "call order_changed() after changing Order.items"
```

`add` appends and then calls `order_changed()`. `remove` does not:

```console
$ heki check
app/cart.py:11:5: MUT208 (write-without-invalidation) [error, heuristic] `remove` writes `app.models.Order.items` (in place) and returns on some path without calling an invalidator of `order-total`
   |
11 |     order.items.remove(name)
   |     ^
  = help: call order_changed() after changing Order.items; announcing writers of `app.models.Order.items`: `app.cart.add`
...
```

The table sets no `fail`, so the report fails the run (`fail = true` is the default). With
`fail = false` it is a warning and the run exits with code 0.

A write that may leave a `@cached_property` stale is reported by `MUT101` (opt-in) too, once per
cached property. The `full` output shows these reports and the `MUT208` report of the same write as
one entry ([Output Formats](output-formats.md#reports-at-one-place)). Tier: heuristic, contract
([`MUT208`](rules/write-without-invalidation.md)).

### Which contract do I need?

| If the rule you have in mind says | Use |
| --- | --- |
| "only X may change this field" | `write-owners` |
| "only X may read this field" | `read-owners` |
| "only X may call this function" or "only X may construct this class" | `call-owners` |
| "nobody may change what this function returns" | `readonly-returns`, with `producers = [...]` and `deep = true` for what is below the result |
| "after changing this field, always call that function" | `invalidation` |
| "this code must not write, read, or call anything of that kind, however deep" | `effect-boundaries`, see [Async and Execution Effects](effects.md#contracts-for-execution-effects) |

A contract names a method as `Class.method`, and a subclass that overrides the method is another function. A [function table](contracts/advanced.md#function-tables) in `allowed-*`, `forbidden-*`, or `invalidators` names a method and its overrides in the project subclasses of a class (`{ subclasses-of = ["pkg.Base"], methods = "run" }`), so a subclass written later may do what its base class may, with no change of the configuration. See [Allowed and forbidden functions](contracts/ownership.md#allowed-and-forbidden-functions).

A value that an annotation declares as a union (`Model | Node`, `Optional[...]`, a `TypeAlias`, a `TypeVar` or type parameter bound, as in `def f[T: Model]`) is each of its classes when it has at most eight, and a method call on it runs the method of each. A value that different assignments join keeps at most three classes. Past the limit the value has no class, and a write on it stays an unresolved write. A loop that writes the keys of a `TypedDict` (`for name, value in td.items(): setattr(obj, name, value)`) writes the keys the class declares only when the `TypedDict` is closed (`closed=True` or `extra_items=Never`, PEP 728, or a base that is closed). A `TypedDict` without it is open: a subclass value may be passed where it is declared, so the write names an attribute at run time, as for a plain `dict`.

`lru_cache` and `cache` results are protected without a contract. A `readonly-returns` entry adds the producers that are not cached, such as a function that returns a module-level dict.

## 🤝 Not breaking a value you borrowed or share

A function that receives a list did not make it, and a function that gets a cached result did not make that either. Changing such a value changes it for everyone who holds it. These rules report the change.

```toml
# heki.toml
[lint]
extend-select = ["MUT113", "MUT115"]
```

### A read-only parameter changed by a helper

A parameter annotated `Sequence`, `Mapping`, or `AbstractSet` promises that the function only reads it. `MUT110` reports a call that hands such a parameter, as itself, to a function that changes it in place. A change the helper makes only under a type test such as `isinstance` is reported too, since the type checker narrows the name tested there and accepts a change through it, though not through a copy bound before the test. The parameter may hold a project subclass of the container, so the report is heuristic when one overrides the changing method or derives from a library's class that may define it. Tier: exact, default ([`MUT110`](rules/readonly-param-mutation.md)).

```python
# app/stock.py
from collections.abc import Sequence


def sort_names(names) -> None:
    if isinstance(names, list):
        names.sort()


def prepare(names: Sequence[str]) -> list[str]:
    sort_names(names)
    return list(names)
```

```console
$ heki check
app/stock.py:10:5: MUT110 (readonly-param-mutation) [warning] `prepare` passes its read-only parameter `names` to `app.stock.sort_names`, and line 6 of `sort_names` changes it in place through its parameter `names`
   |
10 |     sort_names(names)
   |     ^
  = related: app/stock.py:10:5: `prepare` calls `app.stock.sort_names`
  = related: app/stock.py:6:9: `sort_names` changes the object in place here through its parameter `names`
  = help: pass a copy (`list(names)` / `dict(names)` / `set(names)`), or annotate the helper's parameter with a mutable type
...
```

`MUT110` is a warning, because the bug it reports is rarely harmful, so it does not fail the run. Copy the parameter to a local list, sort the copy, and return it, so the caller's object stays as it was:

```python
def prepare(names: Sequence[str]) -> list[str]:
    ordered = list(names)
    sort_names(ordered)
    return ordered
```

Or annotate the helper's parameter with a mutable type, so the type checker shows the mismatch at the call.

What a helper changes is the object the call hands it: a container method called on the class (`list.append(items, x)`, `dict.update(table, other)`) changes its first argument, as `items.append(x)` does, and `setattr(obj, name, value)` with a name computed at run time changes `obj`. The dict `**kwargs` binds is new at each call, so `kwargs.pop("key")` or `kwargs["key"] = value` changes nothing of the caller's. A change of a value it holds (`kwargs["items"].append(x)`) changes the caller's value. A call of a container method's name changes its receiver as a container only with arguments the builtin's method takes, so `resolver.reverse(name)` is no `list.reverse()`. Where every implementation the call can run is a project method of that name (`Resolver.reverse`), the call changes what that method changes, as any helper does.

### A cached result changed in place

A function under `lru_cache` or `cache`, or one that keeps its results in a memo dict it fills itself, hands the same list, dict, or set to every caller with the same arguments. `MUT114` reports a change of that object. A `functools` cache that returns a new empty container on every path, made from none of its arguments (`return []`), is a registry its callers fill, and a change of what it returns is reported only where a `readonly-returns` contract names the function. The cache is known by what the decorator's name is bound to, on every path the module may take: an `lru_cache` the module rebinds under an `if` is none. When only the return annotation names the container, the result may be a project subclass of it, and the report is heuristic when one overrides the change or derives from a library's class that may define it. The call that returns the object runs every implementation of the receiver the checks before it leave, where the code at the call establishes the receiver's class (`self` of a method that no code takes for a class outside its own class and subclasses or for any object, a name, an instance the function constructs, a parameter annotated with a class that only it and its subclasses pass to `isinstance`), so a call past a failed `isinstance` test gives an exact report. A receiver read from a container, an attribute, or another call's result gives a heuristic one. Tier: exact, default ([`MUT114`](rules/cached-result-mutation.md)).

If a thread runs `pool.submit(holder.get, row)` with `holder.get = itemgetter("id")`,
the lookup runs on `row`. A change of a cached row by its `__getitem__` method gives
a heuristic `MUT114` report.

```python
# app/stock.py
from functools import lru_cache


@lru_cache(maxsize=None)
def default_tags(shop: str) -> list[str]:
    return ["new", shop]


def tag(shop: str, item: str) -> list[str]:
    tags = default_tags(shop)
    tags.append(item)
    return tags
```

```console
$ heki check
app/stock.py:11:5: MUT114 (cached-result-mutation) [error] `tag` changes in place the list that `default_tags` returned; `default_tags` is cached by `functools.lru_cache`
   |
11 |     tags.append(item)
   |     ^
  = help: change a copy (`list(...)`) instead
...
```


A function that keeps its results in a memo it fills itself is a cache too: it stores what it computes from its arguments in a dict that outlives the call and is named as a cache or memo (`self._cache`, `_CACHE`), and a later call with the same arguments returns what the dict keeps. `MUT114` reports a change of that object as well.

```python
# app/settings.py
_CACHE = {}


def load(name: str) -> dict:
    if name not in _CACHE:
        _CACHE[name] = {"name": name, "debug": False}
    return _CACHE[name]


def debug_settings(name: str) -> dict:
    settings = load(name)
    settings["debug"] = True
    return settings
```

```console
$ heki check
app/settings.py:12:5: MUT114 (cached-result-mutation) [error] `debug_settings` changes in place the dict that `load` returned; `load` keeps it in `_CACHE`
   |
12 |     settings["debug"] = True
   |     ^
  = help: change a copy (`dict(...)`) instead
...
```

Such a report is exact when every return of the memo function hands out what a builtin `dict` holds under one key when it returns, and its return annotation names `list`, `dict`, or `set`. It is heuristic when some return hands out a value the memo may not hold (a new object returned without storing it, a default of `.get`), removes or changes the entry before it returns, or keeps the memo in a class attribute. A memo that clears or drops the key before every read keeps nothing and gives no report. The name decides because the code does not: a get-or-create registry of the same shape whose dict is named otherwise (`_sessions`, `_BY_NAME`) is not taken for a cache.

A subscript `rows[key]` of an object whose class defines `__getitem__` reads what that method returns, as `rows.__getitem__(key)` does, with the tier of that call. An item a sequence pattern with `*_` takes (`case [first, *_]:`) reads it the same way, and so does a value a mapping pattern takes (`case {"key": value}:`) when the class takes `get` from `Mapping`, whose `get` subscripts the object. Python unpacks the subject of a sequence pattern without `*_` by iterating it, as `first, _ = rows`, `first, *rest = rows`, a `for` loop, and a comprehension do, and reads a mapping pattern's value by the class's own `get`, or `dict.get`, which reads the stored value. Iterating a class that takes `__iter__` from `Sequence` subscripts the object, so each of them reads the item as `rows.__getitem__(i)` does, with the tier of that call, heuristic where a subclass's own `__iter__` may run instead. A class with its own `__iter__` and a subclass of a builtin container run no `__getitem__` there. Such an item is of the class the iteration yields: a stored item of a builtin container, also of a subclass that defines `__getitem__`, what `__getitem__` gives only where the class takes `__iter__` from `Sequence`, and a heuristic guess where heki does not follow the iteration or a subclass's own `__iter__` may run. A value `dict.get` reads is of the class the `dict` subclass's base declares (`class Headers(dict[str, Header])`), and a value the class's own `get` reads is of the class its call gives. An own `get` without a return annotation that hands back what `super().get(key, default)` or `dict.get(self, key, default)` reads gives the class its `dict` base declares (also an `OrderedDict`, `defaultdict` or `Counter` base), joined with the class of the default the call passes: none or `None` adds nothing, a default of another class makes the report heuristic, and one of no known class leaves the value unknown. A default annotated `Any`, `object` or a type variable, which names no class, counts as an unannotated one. A value of a `get` or `pop` given an `object()` sentinel as its default (`rows.get(key, MISSING)`) is the stored value once an identity test with the sentinel fails, as after `if value is MISSING: return`.

A call of an `operator.attrgetter` or `itemgetter` object reads what its names or keys read, with
the tier of the plain read: `attrgetter("values")(row)` is `row.values`, `itemgetter("a")(rows)` is
`rows["a"]`, and `itemgetter("hosts")(load_config())` changes what the cached dict holds, as
`load_config()["hosts"]` does. With several names or keys the getter returns a new tuple, whose
items are followed only as values below the getter's argument. An `itemgetter` a class attribute
holds (`BOOKS = itemgetter("books")` in the class body, called as `self.BOOKS(catalog)`) runs the
same subscript, with its tier.

In a method that changes what `self.rows(key)` returned, the report is exact while `self` is an
instance of the method's class or a subclass. Code that hands the method another object makes it
heuristic: `Store.export(live)`, `functools.partial(Store.export, live)` or
`Store.export.__get__(live)` for a `live` of another class, and `export = Store.export` in the body
of a class that does not derive from `Store`, also where `type("T", (Live,), {"export":
Store.export})` makes that class. So does such a class binding `Sub.export`, where that method
calls `Store.export(self)`, or binding a second name a class body gives the method (`export_data =
export`). The [rule page](rules/cached-result-mutation.md) lists what counts.

An exact `MUT114` report is an error, so it fails the run (in test code it is a warning). A heuristic one fails it only under `fail-on = "warning"` or with `MUT114` in the lint settings' `fail` list. A producer that is not cached, such as a function that returns a module-level dict it never fills itself, is covered by a `readonly-returns` contract. A contract may name a cached function too: a change of what it returns then has a `MUT202` report and a `MUT114` report, which the `full` output shows as one entry ([Output Formats](output-formats.md#reports-at-one-place)), and a change below the result that a contract without `deep = true` leaves out has the `MUT114` report only. A function that returns a producer's value on some paths and a cached value on others hands out both, and a change of it is reported under each rule. A copy chosen by a test of a condition and changed under a test of the same condition (`data = settings(lang).copy() if preview else settings(lang)`, then `if preview: data["title"] = ...`) is not reported under either rule, for a condition not set again between the tests that is a `bool`, a number, a string, or a tuple, or a union of them, whose truth no change can turn, or a value of no class heki knows that the function only tests. A condition a loop sets before the choice keeps one value for the round. Tier: unchanged. A function returning a tuple hands out at each position what it holds there, and an item of a slice with constant bounds (`pair()[1:][0]`) is the element at a position the slice holds for the tuple's length. A call whose constant arguments decide the tests of the function's parameters that a return is behind (`bundle(key, return_down=True)` past `if return_down: return up, dict(down)`) gets nothing from the returns they rule out, also through a function that hands its own parameter on. A default argument, or one heki cannot evaluate, keeps every return.

### A shared return value changed

For a value that is shared without a cache, name its producers in a `readonly-returns` contract, with `deep = true` to cover what is below the result. `MUT202` reports a change of what a producer returned, directly or through the functions that return it. A call that changes several shared arguments (`localize(defaults(lang), settings(lang))`) gives a report for each, `MUT114` for a cached one and `MUT202` for one of a producer. An argument counts as the parameter it binds, also in a call of a `functools.partial` object; heki cannot tell which parameter an unpacked argument (`*rows`) or a positional one after it binds, and reports nothing for it. Tier: heuristic, contract ([`MUT202`](rules/readonly-return-mutation.md)).

Suppose `root.child` is a property that returns a shared object. With `deep = true`,
`root.child.items.append(1)` changes the list stored on that object, and so does
`attrgetter("child.items")(root).append(1)`: a dotted getter reads what the attribute chain reads.
A subscript `row["a"]` reads what the `__getitem__` of `row`'s class returns, as its call does, and keeps the origin of each position of a tuple it returns. `itemgetter("a")(row)` reads the same.

```toml
# heki.toml
[[readonly-returns]]
name = "schemas"
producers = ["registry.schema"]
deep = true
```

```python
# app/m.py
from registry import schema


def schema_of(name: str) -> dict[str, list[str]]:
    return schema(name)


def extend(name: str) -> None:
    s = schema_of(name)
    s["fields"].append("extra")
```

heki reports: `extend` mutates the shared object returned by read-only producer `registry.schema` through `app.m.schema_of`, which `readonly-returns` contract `schemas` forbids. Change a `copy.deepcopy` of the value instead.

### A shallow copy shares its items

`dict(x)`, `frozendict(x)`, `x.copy()`, `copy.copy(x)`, a comprehension that stores every element of one value and nothing else, a dict one each under the key the value holds it at (`{k: v for k, v in x.items()}`, not a filtered `[i for i in x if i.ok]` or a re-keyed `{i.key: i for i in x}`), and the merge `x | {}` copy one level. The inner lists are the same objects, so a change below the copy changes the original too. `MUT115` reports it when the original is state that outlives the call, also for a copy `__init__` stores on `self` that another method of the class changes below. Only the copy of a builtin list, dict, set, or `frozendict` (Python 3.15) counts. A walk over `range(...)` that reads items of `list(x)` or `tuple(x)` of a value heki does not know to be a list or tuple (no annotation, an `Iterable`, a union) is an iteration and is not reported; the same walk over a known list or tuple, `.copy()`, a slice, or `copy.copy` still is. A loop over the copy, or a helper handed the copy that changes the elements as it iterates them (`mark(leaves[at:])`), changes them on purpose and is not reported. A helper that changes the items of the inner lists it iterates (`for group in groups: group.remove(x)`) is reported, unless it sets a field of a record under a constant key (`row["done"] = True`). A change reached through an attribute of the copy (`copied.data.append(v)`) is not reported, because a builtin container holds nothing at an attribute, and the class of such an object may copy deeper. Tier: heuristic, opt-in ([`MUT115`](rules/shallow-copy-nested-mutation.md)).

```python
def with_base(options: dict[str, list[str]], base: str) -> dict[str, list[str]]:
    result = options.copy()
    result["bases"].append(base)  # changes the list `options["bases"]` holds
    return result
```

heki reports: `with_base` changes in place an object that its shallow copy of `options` (`.copy()`, line 2) shares with `options`. Rebuild the inner value instead: `result["bases"] = [*result["bases"], base]`.

### A container changed while it is iterated

A dict, set, or deque that a loop is iterating raises `RuntimeError` at the next step once something changes it. `MUT113` reports a method that suspends at a `yield` inside such a loop while another method changes the container. Tier: heuristic, experimental, opt-in ([`MUT113`](rules/iterated-container-mutation.md)).

```python
class Subscriptions:
    def __init__(self) -> None:
        self.by_node: dict[str, object] = {}
        self._cursor = self._cycle()

    def _cycle(self):
        while self.by_node:
            yield from self.by_node.values()  # MUT113

    def next_subscriber(self) -> object | None:
        subscriber = next(self._cursor, None)
        if subscriber is None:
            self._cursor = self._cycle()  # no subscribers: return None, start over next time
        return subscriber

    def drop(self, node: str) -> None:
        self.by_node.pop(node, None)
```

heki reports: `Subscriptions._cycle` suspends at a `yield` while iterating `self.by_node`, which `Subscriptions.drop` changes in place, so resuming it after that change raises `RuntimeError`. Iterate over a snapshot: `yield from list(self.by_node.values())`.

### Other rules about values that change under you

| Rule | Reports | Tier |
| --- | --- | --- |
| [`MUT119`](rules/change-lost-on-new-object.md) | an in-place change of a new container that nothing keeps, such as `list(xs).sort()`: the change is lost | exact, default |
| [`MUT118`](rules/sentinel-lost-in-deepcopy.md) | `copy.deepcopy` of an instance whose `object()` sentinel a function tests by identity | heuristic, opt-in |
| [`MUT108`](rules/readonly-type-mutation.md) | an in-place change of a field that a standard type declares read-only: a frozen dataclass, a `NamedTuple`, `Final` and `ReadOnly` attributes, `ReadOnly` `TypedDict` keys | heuristic, opt-in |
| [`MUT107`](rules/hash-attr-mutation.md) | a method other than an initializer that changes an attribute the class's `__hash__` reads | heuristic, opt-in |
| [`MUT120`](rules/readonly-view-mutation.md) | a change of a value held through a read-only view (a protocol of properties without setters) that a type checker does not see | heuristic, experimental, opt-in |
| [`MUT112`](rules/conditional-ownership-mutation.md) | an in-place change of a value that is new on one path and borrowed state on another, and `raise X from Y` where `X` is a new object on one path and the exception an `except ... as e` clause caught on another: there the raise replaces the cause of the caught exception | heuristic, experimental, opt-in |
| [`MUT101`](rules/cached-property-stale-mutation.md) | an attribute that a `@cached_property` reads, changed without invalidating the cache | exact, opt-in |
| [`MUT111`](rules/cached-property-stale-read.md) | a read of a `@cached_property` that such a change leaves stale | exact, experimental, opt-in |

`MUT112` takes a parameter the caller hands on as itself to be of the class its annotation names, unless the annotation allows `None` (also through a nullable type alias or a renamed `Optional`), and an `isinstance` test of a container ABC to hold for a container of its family (`isinstance(x, Mapping)` for a `dict`): a callee that copies a `Mapping` and returns anything else as it is returns a new object for a `dict` parameter. A return under more than four tests of parameters keeps the tests of the outermost branches around it, at most four, so a call that decides only the inner tests of such a return (the last `elif` of a long chain) still gets its value. A subscript `rows[key]` of an object whose class defines `__getitem__` is what that method returns, as `rows.__getitem__(key)` and `itemgetter(key)(rows)` are. An attribute of a parameter that a function returns (`return x.data`) is part of the caller's argument: borrowed state where the caller passes such state, and the caller's own object where it passes one it made (`unwrap(Wrapper([1, 2]))`); an attribute of a method's own receiver, of a parameter whose default is an object, or of a parameter the function also stores in an object it did not make (`SAVED.append(x)`) stays borrowed. It does not report a value whose only borrowed state is a parameter the function has already changed in place itself on every path to the change, as the function changes the caller's object on purpose, nor a call's result whose callee keeps it in an item of a module global at a constant key (`_cache["hosts"]`) when the caller removes that item (`_cache.pop("hosts", None)`, `del _cache["hosts"]`) after the call, before the change, and before any store of the result on every path, with no call of a project function between the call and the removal (it may keep the result or rebind the global), and where no function of the module may leave the item's object held elsewhere as well (storing in the item an object it did not make, copying the global's items, filling it with `update`, returning the global's dict to callers that may fill it) and no other module may add items to the global. `MUT120` reports a change of the container a property returns only when the property is annotated with a read-only container type (`Sequence`, `Mapping`, `AbstractSet`) and a helper that does not see the view's type makes the change: a property annotated with a mutable container type hands out a container meant to be changed. Tier: heuristic, experimental, opt-in.

A store of a key that a `not in` test found missing (or `setdefault`) adds a key that no successful item read of a plain dict found. This also holds for each key of a fresh list filled only with such keys (`wanted = [p for p in paths if p not in self._blobs]`, then `for p in wanted: self._blobs[p] = v`). `MUT101` and `MUT107` skip the store only when the `@cached_property` or `__hash__` reads the attribute by item alone (`self._blobs[path]`, in its own body or in the `self` helpers it calls, outside a `try` or `with` block), and the lookup requires the key to be present. For example, `itemgetter("id")(self.counts)` on a `Counter` returns zero for a missing key, so adding it can change the result.

The store is also reported when the reader tests presence (`key in self._blobs`), takes the length (including `len(getattr(self, "_blobs"))`), iterates, copies the items, calls `get`, or catches the `KeyError`. A handler matters only on the path to the lookup. With the built-in dictionary methods, a store under `"name"` leaves `self._blobs.get("id")` and `"id" in self._blobs` unchanged.

A subclass can override `get` or `__contains__` and read `"name"` even when the caller asks for `"id"`, and so can a library's mixin that a project subclass of `dict` derives from (`class Options(Mixin, dict)`). `get` and `in` on a value of unknown class, such as an untyped attribute, count the same way, as it may be a case-insensitive mapping. A `**kwargs` dict is a plain dictionary whatever its annotation says. If such an override can run, `MUT101` can report a store under `"name"` as a possible cause of a stale value. The report is heuristic because the override could also ignore the dictionary entirely.

For an inherited `__hash__` that calls `self.key()`, `MUT107` uses the helper each writer's class runs. Adding a missing key can change the hash in a subclass that takes the length while leaving it unchanged in a sibling that reads only an existing item. When a call handed the object (`self.refresh()`, `helper(self)`) or another write of the same dict may run between that filter and the store, a `None` or falsy test of `get(key)` at the store decides instead. The key may then hold a falsy item, which the store replaces. Tier: unchanged.

A write is a plain store, one premise of an exact `MUT101` or `MUT111` report, only when every base of the class is a project class, a plain one, or a library base the ecosystem catalog lists as keeping what its subclasses' code stores in the instance. Django's `models.Model` is one: neither it nor its metaclass defines attribute hooks, so a write of an attribute a model's code sets (in `__init__` or a method) is a plain store, and a stale `@cached_property` over it is an exact report once the rules are switched on. A class-body field (`expires = models.DateTimeField()`, which Django replaces with a descriptor) and `pk` (a property of `Model`) keep the report heuristic.

A `__setattr__` or `__delattr__` bound on a class after its body drops the writes of that class and its subclasses only, in `MUT101` and `MUT111`: a store through the class object (`Parser.__setattr__ = hook`, `setattr(Parser, name, hook)`, `cls` in a class method or an `__init_subclass__`), or through a parameter of a function that a class decorator of the class names or that a call of the project hands the class (`install(Parser)`). Every such store keeps the reports of the other classes, heuristic, as code outside the project may hand the parameter any class. A store in a test module, or through a parameter only test modules hand a class, counts only for the writes of test modules. `heki check` prints a note for each store that drops reports, naming the classes and the place, one for the classes whose writes every module sees hooked and one for those only test modules see hooked, and `heki assumptions` lists every such store. Tier: exact and opt-in, and `MUT111` is experimental. The reports such a store keeps are heuristic.

A loop over a display of string constants that removes the entry of its item from the instance `__dict__` on every iteration (`for name in ("is_running", "is_stopping"): self.__dict__.pop(name, None)`) invalidates each of those cached properties when it runs out of items, in `MUT101` and `MUT111`, as a removal under each constant name does. A loop with a `break`, or with a read of the property or a `self` call in its body, still leaves them on a path. `self.__dict__.update(stamp=1)` keeps the entry cleared. Evaluating `stamp=getattr(self, name)` can fill it again. An update takes the keys of a mapping or unpacks each item of an iterable as a pair, so a keys view and a list of pairs changed after construction can store the removed name. A store of the name after the removal, in the loop or after a removal under the constant name (`self.__dict__[name] = v`, `update(is_running=False)`, `setattr`), or an update with keys heki cannot list (`self.__dict__.update(other)`), may put back a value no getter computed: the write after it is reported, heuristic. So is a write after such a store in a method that removes no entry, and a write after a `self` call of a method that stores a value under the name, itself or through a method it calls (`self.seed(value)` with `self.__dict__["config"] = value`, or `self.config = value` in a base class), clears the namespace and updates it with keys heki cannot list, stores attributes under names heki cannot list (`setattr(self, name, value)`, `self.__dict__ = state`), or pops names in a loop and stores some back. A method that removes the entry and then reads the property (`self.__dict__.pop("config", None)`, then `return self.config`) runs the getter at the read, so `MUT111` does not report that read, nor a later read that gets the value it computed. A write of a `self` attribute or a project call between the two reads may change what the getter reads, and the later read is reported, heuristic. A `self` call of a method that reads the property counts as such a call too: it may compute the value and then change what the getter reads. A removal in a `try` whose handler takes the error it raises (`try: del self.config` with `except AttributeError:`, or `contextlib.suppress(AttributeError)`) leaves no value on the handler's path either, as the removal raises only when the instance holds none. A `self` call removes the entry for both rules only when its method does on every path on which it returns normally (`self.__dict__.pop("config", None)` in a `reset()`): one that removes it on some paths only (`if force:`), one bound to several definitions of which one removes nothing (a `def` under `if` in the class body), and one that raises before its removal into a handler of the caller leave a write before it reported and a read after it may find the value from before. A stub under `if TYPE_CHECKING:` is no such definition, as no call runs it. One whose method raises only after its removal (reading a file after the pop) brings no value to the handler, unless the call unpacks its arguments (`self.apply(**options)`), which may raise before the method runs, or the method has another definition that only raises. Where heki cannot tell (a decorator may raise before the method runs), the write in the handler is heuristic. A function the method hands its instance to as its first parameter (`invalidate(self)` with `obj.__dict__.pop("config", None)` or `del obj.config`) that removes the entry on every path on which it returns removes it at the call, as an inline removal does, also under the name its parameter takes (`obj.__dict__.pop(name, None)`) where the call passes it as a string or leaves its literal default, and with the side of `if obj is None:` the instance never takes left out. One that removes another entry keeps the value, and one that reads the attribute again under the name it removed it by (`getattr(obj, name)` after `pop(name, None)`) computes it, as a read in the method does. Where it removes the entry under its parameter's name and under the literal name too, or under the names of two parameters, heki follows each name apart: a read or a write after the call is heuristic unless each leaves no value. A default only one of several definitions of the function gives (under `if` and `else`) counts as a name heki cannot read. A function that hands the instance on to such a function as its first parameter (`def apply(obj): invalidate(obj)`) removes what that function removes. One that removes it on some paths only (`if force:` may turn on what the call passes) or raises before its removal, a name heki cannot read, and a function that takes the instance in another parameter leave heki unable to tell whether a value is there after the call or where it raises: a read after it, and a write after it or in a handler it raises into, are heuristic, and a write before it stays reported, heuristic, also before a `self` call of a method that makes such a call. A `self` call of a method whose code heki cannot see (a decorator may replace it), also through a method it calls, or of one whose paths heki runs out of steps to walk, keeps a read after it reported, heuristic: heki cannot tell whether the call returns holding the value. `getattr(self, "config")` and `hasattr(self, "config")` run the getter as `self.config` does. A `self` call of a method that removes the entry and then reads the property returns holding the value it computed: a write after the call leaves it stale for both rules, and a private helper called while its caller holds such a value is not covered by that caller. `delattr(self, "config")` and `object.__delattr__(self, "config")` remove the entry as `del self.config` does, and a removal under `if "config" in self.__dict__:` (or `in vars(self)`) leaves no value on the other path, where the instance holds none, when the branch takes the test with no code between them that may run the getter (a test saved before `self.config` counts as any condition). Tier: a read after a `self` call heki cannot follow is heuristic, and so are reads and writes after a call of a function handed the instance that may remove the entry where heki cannot tell on which paths it does. The rest is unchanged.

A cached value that holds the attribute's object itself sees the changes made to it in place, so `MUT101` and `MUT111` do not report them: the getter returns the object, puts it into a display or container it returns, or hands it to the construction of a project class whose `__init__`, its own or one inherited from a project base, only stores it and does not read it back (`AdjView(self._adj)`), also when the class derives from a collection ABC such as `Mapping`, `abc.ABC`, or `Generic`. More than ten `MUT111` readers of one property after the same writes are shown as one report with a count.

`MUT111` counts a method only on the instances that run it. A method that a subclass replaces runs on the subclass's instances when the replacing method calls it through `super()`, which follows the MRO of the instance (a mixin's `super()` reaches the class after the mixin there), or through `super(Cls, obj)` naming its own class. `EFF117` compares two writers of an attribute on the same terms. Tier: unchanged.

A class can bind `reset = None` and later define `def reset(self)` in the same body. If the unconditional method definition replaces the earlier binding, `MUT111` can use the method as a definite writer. A conditional definition or a decorator that can replace the method leaves its availability uncertain. When the class body defines the writer more than once, `MUT111` is exact only if every definition the body may leave bound makes the write: `typing.overload` signatures and a property getter are replaced by the definition after them, and each arm of a version check may be the one bound. A subclass that defines the method more than once leaves the writers after it along its MRO uncertain. Tier: exact again for a writer with `typing.overload` signatures, a property setter, or a definition in each arm of a version check.

A decorator of the writer may run code around its body, such as a wrapper that clears the cached value after the method returns. An exact `MUT101` or `MUT111` report needs every decorator of the writer to keep the call (`typing.final`, `abc.abstractmethod`, `staticmethod`), to be the builtin `property` or `functools.cached_property`, or to be the setter or deleter of the builtin `property` of its name. Tier: a writer behind any other decorator, the project's own or an imported one, gives heuristic reports.

A mixin's `is_searchable = True` replaces a `@cached_property` of the same name in a later base. If the mixin binds the name on just one side of an `if`, or under `if TYPE_CHECKING:`, an instance can still run the getter. The binding replaces later definitions only when the class body assigns a constant, a display, or a dataclass field with a literal default on every path that finishes normally. A dataclass can remove a field with no default. An earlier `def` can still call a later definition through `super()`.

A mixin can replace a cached property in one branch and a getter it reads in the other. When both lookups go through the mixin, the two getters cannot run together, so writes reached only through that chain trigger neither `MUT101` nor `MUT111`. A subclass can reinstall the getter before the mixin, and a `super()` lookup can skip it. A conditional assignment can hide a writer even in the class that defines it. That writer cannot establish an exact `MUT111` report unless the assignment is known never to run.

`MUT101` skips a cached property for methods that run only on instances where a class attribute replaces it. A method or property replaced this way adds nothing to what a cached property (`MUT101`) or a `__hash__` (`MUT107`) reads through `self`. `MUT111` reports a reader only if the property reads the written attribute on an instance that runs the reader. A sibling subclass or a subclass that replaces the reader cannot establish that link. `EFF117` uses the same method lookup. Tier: unchanged.

## 🔂 Single-use values used twice or not at all

An iterator or a generator gives each item once. Reading it a second time sees nothing, and a generator that nobody iterates never runs its body.

### An iterator consumed twice

`rows` below is a generator expression. `sum` uses it up, and the list comprehension after it sees no items. `MUT106` reports the second pass. Tier: heuristic, opt-in ([`MUT106`](rules/iterator-double-consumption.md)).

```python
def summarize(lines: list[str]) -> tuple[int, list[str]]:
    rows = (line.strip() for line in lines)
    count = sum(1 for _ in rows)
    kept = [r for r in rows if r]  # MUT106: `rows` was consumed by `sum`
    return count, kept
```

heki reports: `rows` is a single-pass iterator already consumed at line 3, so this pass sees no items. Build a list when the value is read more than once.

Each report records the premises it leaves open. The report above leaves none: a generator expression gives nothing after its end, and `sum` always takes all of it first. A first pass under an `if`, a pass that may stop early, and an iterator over an object that may give its items again, such as a file, are open. `heki dump-open-premises --select MUT106` lists them. A second pass that takes other items too, such as `chain(rows, more)`, is reported as getting "no items from it".

### A generator that is never iterated

Calling a generator function only creates the generator. Its body runs when something iterates it. `EFF116` reports a call whose generator is dropped: a statement, a value only tested for truth, a function handed to a thread, an `atexit` handler, or a `filter` predicate. Tier: exact, default, a warning. Its heuristic reports, where a call may run another implementation or a decorator may compile the calling code, appear with `--heuristic` ([`EFF116`](rules/generator-never-iterated.md)).

```python
def parse_extra(text: str):
    for line in text.splitlines():
        yield line.strip()


def check(text: str) -> None:
    if not parse_extra(text):  # EFF116
        print("nothing to parse")
```

heki reports: only a truth test reads what `parse_extra` returns, and `parse_extra` is a generator function: a generator is always true, and the body does not run. Iterate it, as in `if not list(parse_extra(text))`.

## 👉 Next steps

- [Configuration: contracts](contracts/index.md) lists every key of the five contracts.
- [Adopting heki in a code base](adoption.md) shows how to start with a baseline.
- [Adoption recipes](adoption.md#starter-recipes) have contracts to copy for a web service and a layered application.
- [Coding agents](coding-agents.md) shows how the same contracts keep an agent out of the files it must not change.
- `heki inspect app.cart.remove` (experimental) shows what one function changes, keeps, and returns.

## 🦀 If you know Rust

Nothing here is enforced when Python compiles the code. heki reports the places where the code breaks the expectation that a Rust compiler would hold it to. [What Python leaves open](philosophy.md#what-python-leaves-open) puts these next to the effect and immutability checks.

| Rust | Closest in heki | How Python differs |
| --- | --- | --- |
| Ownership: one owner decides who may change a value | `write-owners`, `read-owners`, `call-owners` (`MUT201`, `MUT203`, `MUT204`) | Any code can reach any object. A contract names the owners, and heki reports the code outside them. |
| Shared borrow `&T` | `Sequence`, `Mapping`, `AbstractSet`, and `ReadOnly` parameters (`MUT110`). Shared return values (`MUT114`, `MUT202`) | The annotation promises nothing at run time. heki reports the helper that changes the value anyway. |
| Exclusive borrow `&mut T`, no change while borrowed | a container changed while it is iterated (`MUT113`). A shallow copy that shares its items (`MUT115`) | Nothing stops the change, and it shows up later as a `RuntimeError` or a surprising value. |
| Move: a moved value cannot be used again | a single-use iterator or generator (`MUT106`, `EFF116`) | The name stays usable after the value is used up, and the second use sees nothing. |
| Lifetime: a reference does not outlive what it points to | cleanup that cancellation cuts short ([`EFF118`](effects.md#resource-and-cancellation-lifetimes)) | A Python object stays alive while a name refers to it, so nothing dangles. What can end early is the work around a resource. |
