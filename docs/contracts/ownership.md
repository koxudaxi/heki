# Ownership contracts

An owner contract protects its `targets` and lists who may write, read, or call them.
`readonly-returns` protects the results every caller shares, and `invalidation` names the writes
that must be announced. [Contracts](index.md) lists every kind and the keys they share.

## `write-owners`

```toml
[[tool.heki.write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields", "DataType.data_types", 'DataModelFieldBase.extras["init"]']
allowed-writers = ["pkg.parser.generation.*", "Store.*"]
exempt-methods = ["__deepcopy__", "copy_deep"]
forbid-cached-property-on = ["DataModel"]
message = "use GenerationStore.set_fields() instead"
fresh-objects = "allow"
unresolved = "report"
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The contract's name in reports. |
| `targets` | `[]` | `Class.attr` attributes, `Class.attr["key"]` for one entry of the container an attribute holds, or `Class[*]` / `Class["key"]` for the items of the instances of a class deriving from a builtin `dict`, `list`, or `set` ([below](#items-of-a-container-class)). An entry can also name the names of a module's namespace (`pkg.api.run`, [below](#names-of-a-modules-namespace)) and attributes of modules and classes outside the project (`sys.stdin`, `sys.modules["pkg.*"]`, `pathlib.Path.*`, [below](#symbols-outside-the-project)). [Attribute tables](advanced.md#attribute-tables) name members of the classes a class pattern or table selects (`{ classes = { modules = ["pkg.*"] }, attributes = "_[!_]*" }`). A table can also take its classes, members and keys from the rows of a table in the code that a `[sources.NAME]` table names (`{ source = "facts", classes = { field = "owner" }, attributes = { field = "name" } }`, [Members named by the rows of a table](advanced.md#members-named-by-the-rows-of-a-table)). |
| `allowed-writers` | `[]` | Functions allowed to write the targets. A [function table](advanced.md#function-tables) can take the methods from the rows of a table in the code that a `[sources.NAME]` table names (`{ source = "writers", classes = { field = "owner" }, methods = { field = "name" } }`, [Members named by the rows of a table](advanced.md#members-named-by-the-rows-of-a-table)). |
| `allowed-writers-marked-by` | `[]` | Function patterns and tables, as `allowed-writers` takes them, so the methods the rows of a table in the code name can mark the writers (`{ source = "effects", classes = "pkg.store.Store", methods = { field = "key" } }`). With this or `allowed-writers-decorated-by`, `heki check` over the whole project reports an `allowed-writers` entry that names no function one of them marks, with the entries that match nothing: only store operations can be allowed writers. See [Restricting the allowed writers](#restricting-the-allowed-writers). |
| `allowed-writers-decorated-by` | `[]` | Decorators that mark the functions `allowed-writers` may name, written as `exempt-decorators` entries are (the object the decorator is bound to, `pkg.store.store_operation`). See [Restricting the allowed writers](#restricting-the-allowed-writers). |
| `guarded-by` | none | The thread lock every write of the targets holds: `Class.attr` for the lock an attribute holds on the object the write goes through, or `module.NAME` for a module's lock. A write holding it is allowed, and `allowed-writers` names the functions that may write without it. See [Locks](#locks). |
| `forbidden-writers` | `[]` | When set, only writes by these functions are reported: see [Allowed and forbidden functions](#allowed-and-forbidden-functions). |
| `exempt-methods` | `[]` | Construction and copy methods allowed to write the targets. A plain name (`__deepcopy__`) matches any method of that name. A name with a dot or a glob (`DataModel.copy_deep`, `create_*`) is a pattern, as in `allowed-writers`. |
| `forbid-cached-property-on` | `[]` | [Selector tables](advanced.md#selector-tables) or class patterns (subclasses included): classes on which defining a `@cached_property` is itself reported. |
| `message` | none | The help of every report of the contract: where to write instead. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `allowance-reasons` | `"optional"` | `"required"`: every entry of `allowed-writers`, `exempt-methods`, and `allowed-protocols` comes from a group with a reason. See [Reasons for allowances](governance.md#reasons-for-allowances). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-writers`, `exempt-methods`, `allowed-protocols`, and `exempt-decorators` that allowed no write. See [Unused allowances](governance.md#unused-allowances). |
| `exempt-decorators` | `[]` | Decorators (`{ name = "pytest.mark.allow_fail", reasons = "required" }`) that exempt the functions they mark when they state a reason. See [Exempting decorators](governance.md#exempting-decorators). |
| `fresh-objects` | `"allow"` | `"allow"` or `"report"`: whether a write that constructs the object it writes is reported. |
| `unresolved` | `"ignore"` | `"ignore"`, `"report"`, or `"unique"`: whether the writes the contract cannot tie to a class are reported under [`MUT205`](../rules/unresolved-guarded-write.md). `"unique"` reports a write of an attribute name on an object of unknown class only when no project class outside the targets' classes has the name, and a name no target names only when a class it would be new to has it ([below](#names-other-classes-have)). A target ending in a glob (`Context._*`) matches on an object of unknown class only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`: which function a write is judged in. See [How contracts report](#how-contracts-report). |
| `own-receiver` | `"report"` | `"report"` or `"allow"`: whether a write through the receiver of the method it is judged in (`self`, `cls`, `super()`) is allowed. See [How contracts report](#how-contracts-report). |
| `allowed-protocols` | `[]` | Project protocols, as [selector tables](advanced.md#selector-tables) (`{ subclasses-of = ["typing.Protocol"], names = ["*Host"] }`) or class patterns (their subclasses included): a write through a value typed with one that declares the attribute, itself or through its protocol bases, is allowed. See [How contracts report](#how-contracts-report). |
| `protocol-subclasses` | `true` | `false`: an `allowed-protocols` pattern names the protocols it matches, not their subprotocols (a protocol deriving from an allowed one stays judged). |
| `include-overrides` | `false` | `true`: an entry naming a method (`Class.method`, `module.Class.method`) in `allowed-writers`, `forbidden-writers`, and the `exempt-methods` patterns also names the methods of that name in the project subclasses of `Class`. See [Allowed and forbidden functions](#allowed-and-forbidden-functions). |
| `unlisted-dict-keys` | `"ignore"` | `"ignore"` or `"report"`: whether a `__dict__` key of a target's class that no `write-owners` target names is reported when it is written, and with `unresolved = "report"`, also on an object of unknown class (`MUT205`). |
| `unlisted-attributes` | `"ignore"` | `"ignore"`, `"report"`, or `"inventory"`: whether an attribute of a target's class that no `write-owners` target names is reported when it is written (any write but a `__dict__` key, which is `unlisted-dict-keys`'s), and with `unresolved = "report"`, also on an object of unknown class (`MUT205`). `"inventory"` also reports the attributes the class body declares and the class's own initializers set. A class variable (a name annotated `ClassVar`, on the class or a base), a name a base outside the project declares, and a special name (`__dict__`) are never unlisted attributes. |
| `universe` | `[]` | [Selector tables](advanced.md#selector-tables) (`{ modules = ["pkg.parser.*"], exclude = ["pkg.parser.Host"] }`) or class patterns (subclasses included, so no `+` suffix): with `unlisted-attributes = "report"` or `"inventory"`, each attribute one of these classes declares itself that no `write-owners` target names is reported (`MUT201`), and unlisted attributes are judged on these classes only, whoever writes them. See [Unlisted attributes of a universe](#unlisted-attributes-of-a-universe). |

A container entry (`Class.attr["key"]`):

- matches the writes of that constant key (a literal or a string constant), also by a store
  operation a call passes the key to (`set_extra(field, "init", v)` writing `field.extras[key]`
  or changing it in place, reported at the call), not a write of the whole container or with a
  computed key.
- is reported once, under the entry, when its container is a target too.
- in an effect boundary, makes a write of the container under a key heki cannot tell a report of
  its own ("under a key heki cannot tell"), unless the boundary allows the whole container.

## Locks

`guarded-by` names the lock that guards the targets. A write holding it is allowed, a write
holding none of it is reported (`MUT201`), whatever thread runs it: the contract declares the
state shared, so no thread start needs to be found.

```toml
[[tool.heki.write-owners]]
name = "cache-entries"
targets = ["pkg.cache.Cache._entries", "pkg.cache.Cache._hits"]
guarded-by = "pkg.cache.Cache._lock"
allowed-writers = ["Cache.close"]        # may write without the lock (after the threads stop)
fail = true

[[tool.heki.write-owners]]
targets = ["pkg.state._REGISTRY"]
guarded-by = "pkg.state._LOCK"
```

- A `Class.attr` lock is the lock of the object the write goes through: `self._entries` needs
  `self._lock`. A lock of another object does not count, and neither does another lock of the
  same object.
- A write holds the lock when it is made inside `with self._lock:`, after `self._lock.acquire()`
  until the `release()`, under a helper that returns holding it, or under a
  `threading.Condition` made on it (`self._cond = threading.Condition(self._lock)`). Nested locks
  hold each. A `guarded-by` naming such a condition names the lock it is made on: `with
  self._lock:` holds it too.
- A lock that is a global of a project module (`pkg.state._LOCK`) is held by a write through any object, a typed parameter too
  (`def reset(cache: Cache)` writing `cache._entries` inside `with _LOCK:`).
- A private helper's write holds the lock when the call reaching it holds it, up the helpers the
  write comes through, or when every project call of the helper holds it (two calls up). A
  public function, and a function handed on as a value, have callers heki does not see: they
  hold the lock themselves.
- A generator's write runs where the generator is iterated, and holds the locks held there: a
  generator a helper call iterates (`consume(self._count())` inside `with self._lock:`) holds
  the locks held at that call, and a generator a plain function returns
  (`return self._count()`) holds the locks held where the function's result is iterated
  (`drain(self._made())` or `for _ in self._made():` inside the `with`). A lock of `self` covers it
  only when the generator is made on the caller's `self`: through a plain function, when the
  returned call passes the function's own `self` and the function is called on the caller's.
  Of several generators one call iterates (`drain(self._count(), peer._count())`), the write
  of the one made on the caller's `self` holds the lock of `self`; the write of the one made
  on `peer` holds no lock of `peer` and is reported.
- With `guarded-by`, `allowed-writers` names the functions that may write without the lock. An
  empty list allows every function holding it, so such a table does not report every writer as a
  plain `write-owners` table does. The class's own initialization (`__init__` through `self`)
  and `fresh-objects` allow writes as in any contract.
- `MUT201` reports a write holding no lock of the contract as
  ``Cache.reset` writes `pkg.cache.Cache._entries` (by attribute) holding no
  `pkg.cache.Cache._lock`, the lock of `cache-entries``, with the help "hold
  `pkg.cache.Cache._lock`" or the contract's `message`.
- [`EFF117`](../rules/unlocked-write-of-guarded-state.md) leaves the writes a `guarded-by`
  contract covers to the contract. A target of one entry (`Cache._entries["a"]`) covers the
  writes of that entry only: `EFF117` still judges the writes of other entries and of the whole
  container.
- Open, reported as not holding the lock: a lock taken in a project context manager's
  `__enter__`, a lock taken through a helper whose call heki sees only as a call, a receiver heki
  cannot tie to the lock's object (two names bound to the same object), a chain of more than two
  private helpers, a generator returned through two plain functions or relayed by another
  generator (`return relay(self._count())`) before the call holding the lock. A timed `acquire()` that may fail counts as holding the lock.
- A `guarded-by` entry that names no attribute of its class and no name of its module is an
  entry that matches nothing, reported with the others (`lint.unmatched-contract-entries`). heki
  does not check that the attribute holds a lock: a write never holds a name that is no lock, so
  each write is reported.

### Reads under a lock

`guarded-by` on a `read-owners` table names the lock every read of its targets holds, with the
same forms and the same meaning of holding as on `write-owners`. A read holding it is allowed, a
read holding none of it is reported (`MUT203`).

```toml
[[tool.heki.read-owners]]
name = "cache-entries-reads"
targets = ["pkg.cache.Cache._entries"]
guarded-by = "pkg.cache.Cache._lock"
allowed-readers = ["Cache.snapshot"]     # one builtin copy, `dict(self._entries)`
```

- Every read counts: an attribute load, a `for` loop over the target, a method call that reads
  it, a copy. A single builtin copy (`list(d)`, `tuple(xs)`, `dict(d)`) runs as one step that
  takes the object's own lock on free-threaded builds; list such readers in `allowed-readers`
  when that is what they rely on. A Python `for` loop over a set or dict another thread changes
  can fail with "changed size during iteration" or miss an item.
- A private helper's read is reported at the calls of the first non-private functions above it,
  as without a lock; it holds the lock when one of the calls between that function and the
  helper holds it.
- A read in a generator holds the locks held where it is iterated, as a write does.
- A read in a lambda, nested function, comprehension, or generator expression runs when that
  scope is called, not where it is written: a lambda made inside `with self._lock:` holds no lock
  of its own, and its read is reported. List such a function in `allowed-readers` when every
  call of it holds the lock.
- A module's name (`pkg.state._REGISTRY`) is read from the modules importing it, and holds the
  lock read the same way (`with state._LOCK: list(state._REGISTRY)`). So does a symbol outside
  the project (`targets = ["<external>._*"]` with a `module.NAME` lock).
- `MUT203` reports a read holding no lock of the contract as
  ``Cache.keys` reads `pkg.cache.Cache._entries` (by attribute) holding no
  `pkg.cache.Cache._lock`, the lock of `cache-entries-reads``, with the help "hold
  `pkg.cache.Cache._lock`" or the contract's `message`.
- What counts as not holding the lock (Open) is as for writes.

## Items of a container class

A target `Class[*]` names the items of the instances of a project class deriving from a builtin
`dict`, `list`, or `set` (or from a standard-library class deriving from one, such as
`collections.defaultdict`), and `Class["key"]` the entry of one constant key. `Class["key"]` is an
items target when `Class` has no dot or names a project class. Otherwise it is `Class.attr["key"]`.

```toml
[[tool.heki.write-owners]]
name = "imports"
targets = ["pkg.imports.Imports[*]"]
allowed-writers = ["pkg.imports.Imports.*"]
```

They match an item store or deletion (`imports["typing"] = s`, `del imports["sys"]`), a mutating
method the class inherits (`imports.setdefault("os", set())`, `pop`, `update`, `clear`, `add`,
`append`, ...), and a change in place of an item (`imports["typing"].add("Any")`, also of the
entry `setdefault` returns), as for the entries of an attribute's container. An instance an
attribute holds counts too: `model.imports["k"] = v` writes `Model.imports` and the items of
`Imports`. A helper handed the instance writes them at the call, also when it is handed the
attribute (`fill(model.imports)` writes `Model.imports` and the items). The class's own methods
are writers like any other. When a project `__setitem__` or `__delitem__` along the class's MRO
replaces the store or the deletion, the caller's `imports["k"] = v` runs that method, whose own
writes (`super().__setitem__(key, value)`) are judged in it. Reading an item is no write, also
when the read of a missing key inserts one (the default of a `defaultdict`): a `__missing__` the
class defines is a method like the others, so the stores in its body are judged in it. A change
An in-place operator the class inherits from its builtin base changes the items too
(`imports |= other`, `names += more`, `-=`, `&=`, `^=` on a set), also when the instance is
stored back to an attribute (`model.imports |= other`). A class defining the in-place method runs
it, as for `__setitem__`. An item stored or deleted with the subscript syntax on a value heki
cannot type (`box["k"] = v`, `del box["k"]`, `box["k"] += v`, also `holder.imports["k"] = v`) may
be one of the items: with `unresolved = "report"` it is `MUT205` and a boundary's
`unresolved-writes`, unless every caller hands the value as an instance of a known class, where
`MUT201` reports the call. A method named like a container's on such a value (`box.update(x)`,
`box["k"].add(v)`, `session.add(obj)`) is not tied to the items. A change of an item a loop over
the instance itself steps to (`for row in rows: row.append(x)`) is not followed.

A write into the entries of a target's container (`model.meta["kw"][name] = v`) is a write of
the target. So is a write through a local alias of the container (`kw = model.meta["kw"]`), also
after an augmented assignment that changes the container in place and so keeps it
(`kw |= other`, `items += more`, `-=`, `&=`, `^=` on a set). One on any other value
(`count += 1`) binds a new object. An attribute write on an entry of a project class
(`model.fields[0].name = v` with `fields: list[Field]`) is a write of that class's attribute
(`Field.name`), judged by its own contracts, also in a helper handed the container
(`rename_all(model.fields)`). On an entry heki ties to no project class, a helper handed the
container writes the target.

With `fresh-objects = "allow"`, a write is no violation when it constructs the object it writes:

- the object was allocated in the same call chain: by calling its class, by `object.__new__`
  (`object.__new__(Node)`), by a copy, or by a project function returning a new object.
  calling the class runs its `__init__`, which may keep the object (below).
- nothing can hold it yet: no store, `yield`, closure, or call that may keep it ran before the
  write, except a store into another new object that links the two (below).

New objects stored in one another stay new: an attribute store of a new object into another
object the function made, of a class whose attribute write runs no code (no `__setattr__`,
property, or other descriptor of the name, no metaclass other than `type` or `abc.ABCMeta`, and
no mapping of class keywords heki cannot read, which may pass one. For a pydantic model, no
`model_config`, `Config`, or class keyword on any class the object may be, since
`validate_assignment` runs the model's validators), links the holder to the object it stores
(`copied, part = Node(), Node(); part.parent = copied; copied.flag = True` constructs `copied`).
Links are directed: keeping an object keeps what it holds, through any number of links, but not
the objects that hold it. With only `part.parent = copied`, storing `part` anywhere else,
yielding it, capturing it, or handing it to a call that may keep it ends the freshness of both,
while storing `copied` ends only `copied`'s. Keeping a value read out of an object keeps what
that object holds, as the value may be one of them: an attribute, an item, an iteration step,
what a call over it returns, what a lookup with it as the key returns unless the lookup is a
builtin type's own (a project `__getitem__` may return its key), and what an operator over it
returns unless the result holds nothing: a `bool`, number, or string that `object`'s or a
builtin type's own special methods give (`-part.count`, `part.count < 3`, `not part.flag`,
`f"{part.parent!r}"`). `-part` may run a `Node.__neg__` returning `self.parent`, and
`(part,) + ()` is a tuple holding `part`, so `old.append(part.parent)`, `old.append(-part)`,
and `old.append((part,) + ())` end `copied`'s freshness, as does a helper handed `part`, which
may store what it reads out of it. A project function's result that holds itself through the
objects it links (`made.part = part; part.parent = made`) is new at a call until a value read
out of it is stored. A store into an object the function did not make, or into one of its own
that was kept before, still ends the freshness of what it stores.

Calling a project class keeps of the new object what the `__init__` the call runs keeps of
`self`: that of the first class along the MRO defining one, and each one it reaches through
`super().__init__()`, in any module. One storing `self` anywhere but in an attribute of `self`
(`REGISTRY.append(self)`), or handing it to a helper that keeps it, makes an object another part
of the program holds, as the same store in the function would. One handing it to a helper that
only stores attributes on it keeps nothing. An `__init__` of a class outside the project (a
pydantic model's, a dataclass's) keeps nothing of the object itself. Two things it runs are not
followed yet: a property setter run by an attribute store, and a project `__post_init__` or
`model_post_init` a generated initializer calls (#601). No construction gives a new object when the
class may return an existing instance (an `Enum`, a `__new__`), has a metaclass other than
`type` or `abc.ABCMeta` or a base heki names no class for, or runs an `__init__` a decorator
replaces or the project rebinds outside the class body (`Base.__init__ = other` in any module).

A container a class's constructor makes for each instance is held by that instance, so storing a new
object into it links the two the same way: `copied = Node(); copied.children.append(part)` leaves
`part` new while `copied` is (`append`, `appendleft`, `insert`, `add`, `setdefault`, and item
stores other than slice stores, which iterate what they store, on a list, set, or dict, when they
run no project code on what they store). The constructor
is the project `__init__` the class runs, its own or a base's (no class decorator,
`__init_subclass__`, `dataclass_transform`, or metaclass other than `type` or `abc.ABCMeta` along
the MRO, and no code that reading the attribute runs), and it binds the attribute once, on every
path to its return, to a list, dict, or set display or `list()`, `dict()`, `set()`, or
`bytearray()` (no star import of its module may bind the name, nor `super`). It uses `self` only to store attributes (none of `__dict__` and `__class__`) and to
call `super().__init__(...)`, whose `__init__` along the MRO does the same or is `object`'s, and
no store in them runs code (a property's setter, a descriptor, `__setattr__`): a call handed
`self` or a member of it, such as `self.setup()`, may hand the container anywhere. The object must
be one the function made by calling the class on every path.
Rebinding the attribute before an object is stored into the list (`copied.children = node.children`
on some path, `setattr(copied, name, v)`, a write through `copied.__dict__`, `vars(copied)`,
`getattr(copied, "__dict__")`, or `object.__getattribute__(copied, "__dict__")`, or a helper handed
`copied`), or keeping the list, ends the freshness of what is stored into it. A project function
returning such an object does not carry the fact to its callers.

A shallow copy's containers are the original's: only rebinding its attributes constructs it.

A project function returns a new object at a call when every value it returns is one, or, on
some paths, an element of an optional parameter (an item, `get`, `pop`, `setdefault`, or an
iteration step of it) that the call leaves at a default without elements or passes such a
constant: `None`, a bool, a number, or an empty string or tuple. `copy_tree(node)` of
`def copy_tree(node, replacements=None)` returning `replacements[id(node)]` or a copy gives a new
object. `copy_tree(node, table)` does not, nor does a call where the default is a dict display
shared by every call (`memo={}`). A call of a function every `return` of which returns one of its
parameters (`def with_origin(field, kind): ...; return field`) gives the object it hands that
parameter: a new one stays new, and the input stays the input.

A store a function makes only where tests of its parameters pass (`if register:`,
`if registry is not None:`, also inside `and`, `or`, and `not`) keeps nothing at a call whose
arguments fail them: a constant, the literal default of a parameter the call leaves out, or a test
the caller has already made of the same input. `copy_tree(node, register=False)` of
`def copy_tree(node, *, register=True)` that calls `copied.register()` under `if register:` gives
a new object, and `attach(copied, keep=False)` of a helper storing its parameter under `if keep:`
leaves `copied` new. `copy_tree(node)` does not. A test of the caller's own parameter is decided at
the calls of the caller. A function records at most four sets of at most four tests for each such
store. Past them it keeps the object whatever it is passed. A write a helper makes to its own
parameter after such a store still counts the store.

In an effect boundary, a write a reached function makes to the object one of its parameters
holds constructs that object when every call reaching the function hands it a new object that
nothing kept yet, as the same write in the caller would: `set_flag(copy.copy(node))` with
`def set_flag(node): node.flag = True`. A call handing it the scope function's input, or any
other object, is reported, at that call.

With `unlisted-dict-keys = "report"`, `MUT201` also reports a constant key written through the
namespace of an object of a class a target covers (`field.__dict__[KEY] = v`,
`field.__dict__.setdefault("_cache", v)`, `del vars(field)["k"]`) when no target covering that
class names the key, in this contract or in any other `write-owners` contract, so a new cache key
needs a target first. A target names the keys its attribute pattern matches (`Field._*` names
`_cache`), and an entry target names its container. A key another contract names is that
contract's to guard: its writes are judged by that contract's allowance alone. A contract with only
`forbidden-writers` allows no writer, so it names no key. The contract's
allowance applies to an unlisted key as to a target write. A key a loop takes from a tuple,
list, or set of string constants, or from a module's tuple of them, writes each of them, and so
does the key of each pair a generator of them gives `update`. A key computed at run time has no
name to check (`MUT205`, with `unresolved = "report"`), nor has a copy of the keys of an instance's
namespace or of the fields its class declares, whose keys exist already, and neither has a
write on an object heki cannot type, a helper's parameter that no annotation types included:
with `unresolved = "report"` too, `MUT205` reports such a key (below). A key every function may
write is listed by a contract that allows every writer:

```toml
[[tool.heki.write-owners]]
name = "bookkeeping"
targets = ["pkg.model.Field._derived_from", "pkg.model.Field._seen_*"]
allowed-writers = ["*"]
```

With `unlisted-attributes = "report"`, `MUT201` likewise reports an attribute of an object of a
class a target covers that no target covering the class names, in any `write-owners` contract:
rebinding or deleting it (`field.alias = v`, `del field.alias`), `setattr` with a constant name,
and changing its container in place (`field.tags.append(v)`). The contract's allowance, the
class's own initialization, and `fresh-objects` apply as to a target write. A `__dict__` key is
`unlisted-dict-keys`'s, and the items of an instance are no attribute.

With `unlisted-attributes = "inventory"`, a project that keeps one table of every attribute of
its contract classes can check the table is complete: `MUT201` also reports

- an attribute the body of a class a target covers declares, with a value or without
  (`seed: int = 0`, `seed = 0`, `seed: int`), at the declaration, as a write of the class body
  judged by the contract's allowance (a class body belongs to the function running the class
  statement, so the module's functions are not allowed writers by being in the module).
- an attribute the class's own initializers (`__init__`, `__post_init__`, `__new__`, ...) set on
  `self`, also through a helper they hand `self` to, which `"report"` and a target write leave
  out as the class's own initialization.

A class covered by the targets includes its subclasses, whose own declarations count. A base
class the targets do not cover is not inventoried. Methods and nested classes, dunder names
(`__slots__`), class variables, an attribute some target of any contract names, and writes by
allowed writers are not reported. Writes of an object the writer just built (`fresh-objects`)
stay allowed.

A class variable is a name the class body, or the body of a base, annotates `ClassVar`
(`typing.ClassVar`, an alias of it, or a bare `ClassVar`), also when a subclass binds the name
again without the annotation. No instance sets it, so it is no attribute a table of instance
attributes lists, and `unlisted-attributes` never reports it: not its declaration, and not a
store of it (`Node.LIMIT = 4`). A target that names it is judged as any other target.

A property is no attribute either. A change in place of what a property returns is a write of
the attribute its getter returns (`self.kids.append(n)` where `kids` returns `self.children`
writes `children`, and the report names `children`), also when a helper that never sees the
class makes it. The getters are those the writing code may run: a subclass in a test module
that overrides the property changes nothing for production code. When heki cannot
tell what the getter returns (`return self.data["options"]`, an abstract getter, a generator
property whose objects a helper changes in a loop), the change is a write it cannot tie to an
attribute, which no table reports as a write of the property. Assigning a property with a
setter runs the setter, whose own writes are judged where it runs, so a target naming such a
property keeps judging its assignments. Other rules that judge properties, such as `MUT120`,
still see the change as one of the property. A write on `self` in a method of a class is a
write of that class's attribute, also where a caller reaches the method through a parameter
typed with a union of project classes or a constrained type variable and hands it an instance
of a base class.

A name a base outside the project declares is the base's, so `unlisted-attributes` never reports
it on a project subclass either, `ClassVar` or not: a member the base's stubs declare (the
standard library's, a bundled library's, or with `--discover-python` the environment's), or one
the catalog lists (`pydantic.BaseModel.model_config`). A special name (`__dict__`,
`__pydantic_fields_set__`) is never an unlisted attribute: the interpreter or the library fixes
it, and the keys of `__dict__` stay with `unlisted-dict-keys`. A base heki knows nothing of
declares no name it can see, so the attributes written on its subclasses are still reported.

### Unlisted attributes of a universe

A project that keeps one table of the attributes of a set of classes can ask for every attribute
those classes declare that the table lacks. `universe` lists the classes. With
`unlisted-attributes = "report"` or `"inventory"`, `MUT201` reports, at its declaration, each
attribute a universe class declares itself (a class body name, or an attribute the class's own
initializer sets on `self`, or by a constant `setattr`) that no target of any `write-owners`
contract names:

```toml
[tool.heki.write-owners-defaults]
universe = ["pkg.model.Field"]
unlisted-attributes = "report"

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Field.listed"]
allowed-writers = ["pkg.model.Field.__init__"]
```

An attribute a base class outside the universe declares is not reported, and a declaration in
a subclass of a universe class counts as the subclass's own. An attribute declared in the class
body and again in `__init__` is reported at each declaration. A declaration is reported once, by
the first contract whose universe holds the class. A write of an unlisted attribute outside the
initializer is reported only on a class of the universe: the universe is the set of classes
`unlisted-attributes` judges. On such a class the attribute is new whoever writes it: the
contract's allowed writers, exempt methods and decorators, allowed protocols, `own-receiver`,
and `fresh-objects` allow writes of the targets only, so an allowed writer `Node.store_op` that
sets `self.added_later = 1` on a universe class `pkg.graph.Node` is reported
(`` `Node.store_op` writes `pkg.graph.Node.added_later` (by attribute), an attribute no target names, of a class in the universe of `facts` ``). In the defaults table
both keys apply to every contract, so a contract whose targets cover other classes reports no
unlisted attribute there (`MUT201`, nor `MUT205` for a write on an object of unknown class).
`unlisted-dict-keys` is not scoped by the universe, and a `targets` entry is an
[entry that matches nothing](governance.md#entries-that-match-nothing) just as in a contract
without one.

With `unresolved = "report"`, `MUT205` reports:

- an attribute named like a target, written on an object of unknown class (for a glob target, a
  name its classes have, [below](#globs-on-objects-of-unknown-class)).
- a computed attribute name (`setattr(obj, name, v)`, `obj.__dict__[name] = v`,
  `obj.__dict__.update(other)`, `vars(obj) |= other`, `obj.__dict__.clear()`) written on a
  target class, or on an object of unknown class, where it may be any target naming an
  attribute of some class (writing an attribute stores no item, so no `Class[*]` target, and a
  target whose classes match no class is no object's). `update` with keywords or a constant
  mapping, and `|=` with a constant mapping, write the names they give instead (`MUT201`).
- a name computed at run time written in a project module's namespace (`vars(api).clear()`,
  `api.__dict__.update(other)`, `setattr(api, name, v)`), where it may be any target naming a
  name of that module.
- with `unlisted-dict-keys = "report"`, a constant `__dict__` key that no target names for some
  class the contract's targets cover, written on an object of unknown class, where it may be a
  new key of that class. A helper whose callers hand it only objects of classes no target covers
  is not reported, and neither is a class's own initialization through a helper it passes `self`
  to.
- with `unlisted-attributes = "report"`, likewise an attribute written on an object of unknown
  class that no target names for some class the contract's targets cover and that is no class
  variable of that class.

## `read-owners`

```toml
[[tool.heki.read-owners]]
name = "reference-children"
targets = ["pkg.reference.Reference.children"]
allowed-readers = ["*GenerationIndex*", "*GenerationStore*"]
exempt-methods = ["__deepcopy__"]
message = "read children through GenerationIndex instead"
unresolved = "report"
```

The read side of `write-owners`. A read is `ref.children`, a read through a local alias,
`getattr(ref, "children")`, `hasattr(ref, "children")`, or `ref.__dict__["children"]`, also
through a class object, which reads the class attribute (`Reference.children`, `cls.children`, a value typed
`type[Reference]`).

A read, or a call (`call-owners`, and an effect boundary's `forbid-reads`, `forbid-calls`, and
`allowed-callees`), through a value typed with a project protocol that declares the member is
judged by the protocol, the type the code uses it through: `def f(h: Host): h._m` reads
`Host._m`, and a private method of an implementation called through the protocol keeps what it
reads and calls. It is also an access of a target `C.m` when heki lists the project classes
implementing the protocol, there is at least one, and every one of them is `C` or a subclass of
`C`: with `Impl` the one class implementing `Host`, `h._m` reads `Impl._m`. A call through the
protocol also needs every method it may run to be a target, as a call through a base class
does. A protocol that a class outside the target's family implements too gives no report, as a
value typed with a base class of the family gives none, and neither does a protocol no project
class implements. A protocol whose implementations heki cannot list (more than eight) leaves the
access to `unresolved = "report"` (`MUT206`, `MUT207`). An access matching `Impl._m` and a
`Host._m` target of the same contract is one report, named by the target configured first, and
`allowed-callees` naming every method a call through the protocol may run allows it, as naming
the declaration does. A static or class method the protocol declares, called through such a
value (`h.build()`), is judged the same way as an instance method: the receiver tells the
protocol. A write through such a value still writes the implementations'
attribute. `allowed-protocols` allows the reads, calls, and writes through the protocols it
names, also through a class object typed `type[P]` of such a protocol, `type(h)` of a value
typed with it included (see [How contracts report](#how-contracts-report)).

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The contract's name in reports. |
| `targets` | `[]` | `Class.attr` attributes. A container entry (`Class.attr["key"]`) and the items of a class (`Class[*]`) are write targets only, and a configuration error here. An entry can also name the names of a module's namespace (`pkg.api.LIMIT`, [below](#names-of-a-modules-namespace)) and attributes of modules outside the project ([below](#symbols-outside-the-project)). [Attribute tables](advanced.md#attribute-tables) are taken as for `write-owners`, without `key`. A table can take its classes and members from the rows of a table in the code, as a `write-owners` target does (`{ source = "facts", classes = { field = "owner" }, attributes = { field = "name" } }`, [Members named by the rows of a table](advanced.md#members-named-by-the-rows-of-a-table)), without a `key`. |
| `allowed-readers` | `[]` | Functions allowed to read the targets. |
| `guarded-by` | none | The thread lock every read of the targets holds, named as in `write-owners`. A read holding it is allowed, and `allowed-readers` names the functions that may read without it. See [Reads under a lock](#reads-under-a-lock). |
| `forbidden-readers` | `[]` | When set, only reads by these functions are reported. |
| `exempt-methods` | `[]` | Methods allowed to read the targets, matched as in `write-owners`. |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `allowance-reasons` | `"optional"` | `"required"`: every entry of `allowed-readers`, `exempt-methods`, and `allowed-protocols` comes from a group with a reason. See [Reasons for allowances](governance.md#reasons-for-allowances). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-readers`, `exempt-methods`, `allowed-protocols`, and `exempt-decorators` that allowed no read. See [Unused allowances](governance.md#unused-allowances). |
| `exempt-decorators` | `[]` | Decorators (`{ name = "pytest.mark.allow_fail", reasons = "required" }`) that exempt the functions they mark when they state a reason. See [Exempting decorators](governance.md#exempting-decorators). |
| `unresolved` | `"ignore"` | `"ignore"`, `"report"`, or `"unique"`: whether the reads of a target's attribute name on an object of unknown class are reported under [`MUT206`](../rules/unresolved-guarded-read.md). `"unique"` reports a read of a name another project class has too only where a caller binds the object to an instance of a target's class ([below](#names-other-classes-have)). A target ending in a glob (`Context._*`) matches only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`, as in `write-owners`. |
| `own-receiver` | `"report"` | `"report"` or `"allow"`, as in `write-owners`. |
| `allowed-protocols` | `[]` | As in `write-owners`, for a read or a call through the protocol. |
| `protocol-subclasses` | `true` | As in `write-owners`. |
| `include-overrides` | `false` | As in `write-owners`, for `allowed-readers`, `forbidden-readers`, and the `exempt-methods` patterns. |

`MUT203` does not see a read through a parameter without a project-class annotation. With
`unresolved = "report"`, `MUT206` reports it unless every caller binds the parameter to an
instance of a project class outside the targets' classes.

## `call-owners`

```toml
[[tool.heki.call-owners]]
name = "reference-mutators"
targets = ["DataType.replace_reference", "pkg.util.reset_cache", "FinalFacts"]
allowed-callers = ["pkg.parser.generation.*"]
exempt-methods = ["__deepcopy__"]
message = "use a GenerationStore operation instead"
unresolved = "report"
```

The call side of `write-owners`.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The contract's name in reports. |
| `targets` | `[]` | Functions, methods, or classes. A `Class.method` target covers the method's overrides in subclasses. A class target means constructing the class or a subclass, also by raising it (`raise Error`, and the cause of `raise ... from Error`, which Python calls with no arguments), through a `functools.partial` object holding it, and through a library method building an instance of its receiver's class (a pydantic model's `model_construct`, `model_validate` of a dict, `model_copy`). A target may end in an argument list (`DataType(is_dict=True)`, `builtins.str.split("#")`, below), and `*` with an argument list names every call passing its constants, whatever it calls (`*(module="pkg.backend.*")`, `*(0="#")`). `<any>.split("#")` names the calls written as calls of the attribute `split` on any receiver ([below](#calls-of-an-attribute-on-any-receiver)). A target read as a module and a name (`pkg.Kind`, `pkg.*`) also names the names the module imports, read or called through the module object (`pkg.Kind.A`, below). An entry can also name functions and classes outside the project ([below](#symbols-outside-the-project)). A selector table, as `allowed-callers` takes it, makes each function and class it selects a target (below). |
| `subclasses` | `true` | `false`: a class target means constructing exactly the class, not a subclass (an exception class whose subclasses anyone may raise). `Class.method` targets keep covering overrides. |
| `allowed-callers` | `[]` | Functions allowed to call the targets. |
| `forbidden-callers` | `[]` | When set, only calls by these functions are reported. |
| `exempt-methods` | `[]` | Methods allowed to call the targets, matched as in `write-owners`. |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `allowance-reasons` | `"optional"` | `"required"`: every entry of `allowed-callers`, `exempt-methods`, and `allowed-protocols` comes from a group with a reason. See [Reasons for allowances](governance.md#reasons-for-allowances). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-callers`, `exempt-methods`, `allowed-protocols`, and `exempt-decorators` that allowed no call. See [Unused allowances](governance.md#unused-allowances). |
| `exempt-decorators` | `[]` | Decorators (`{ name = "pytest.mark.allow_fail", reasons = "required" }`) that exempt the functions they mark when they state a reason. See [Exempting decorators](governance.md#exempting-decorators). |
| `unresolved` | `"ignore"` | `"ignore"`, `"report"`, or `"unique"`: whether the calls of a method named like a target (its last name) on an object of unknown class are reported under [`MUT207`](../rules/unresolved-guarded-call.md). `"unique"` reports a call of a name another project class has too only where a caller binds the receiver to an instance of a target's class ([below](#names-other-classes-have)). A target ending in a glob matches only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |
| `references` | `"ignore"` | `"ignore"`, `"calls"`, `"calls-and-bases"`, or `"reads"`: whether a reference handing a target on to be called later counts as a call of it (`[decide]`, `return decide`, `partial(decide)`, `field(default_factory=Rule)`, `obj.callback = self.decide`), with `"calls-and-bases"` a class statement naming a class target among its bases too (`class Derived(Base)`), and with `"reads"` every other use of a target's value as well (`Keys.of(...)`, `Code.OK`, `isinstance(x, Keys)`, `case Keys():`, `tuple[Keys, int]`). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`, as in `write-owners`. |
| `own-receiver` | `"report"` | `"report"` or `"allow"`, as in `write-owners`. |
| `targets-call-each-other` | `"allow"` | `"allow"` or `"report"`: whether a target may call the other targets of the contract. `"report"` judges each target like the one target of a contract with the same keys, so one contract listing independent targets reports what one contract per target reports for every call whose candidates all belong to one target. A call that may reach several targets (`obj.reset()` on `obj: Base` with `A.reset` and `B.reset` listed) is judged once for each target it may reach, with only that target guarded, and is reported when any of those judgements reports it. No contract of one target judges that call whole. |
| `allowed-protocols` | `[]` | As in `write-owners`, for a read or a call through the protocol. |
| `protocol-subclasses` | `true` | As in `write-owners`. |
| `include-overrides` | `false` | As in `write-owners`, for `allowed-callers`, `forbidden-callers`, and the `exempt-methods` patterns (the `targets` cover the overrides of a `Class.method` target always). |

A `targets` entry may also be a selector table, as `allowed-callers` takes it. Each function and
class the table selects is a target by itself (a class means constructing it, as a class target
does), named by its dotted name in reports and baselines. A method does not bring the overrides
the table leaves out (by `exclude` or `modules`), and a call through a base class is a call of the
targets only when each method it may run is selected. A table reading a `[sources]` table names
the methods its rows name:

```toml
[[tool.heki.call-owners]]
name = "store-effects"
targets = [{ source = "effects", classes = "pkg.store.Store", methods = { field = "key" } }]
allowed-callers = ["pkg.store"]
```

A row naming no method of the class leaves the entry unmatched (`unmatched-contract-entries`). With
`unresolved = "report"`, a call on an object of unknown class is reported when its name is one of
the methods the table selects.

- A call is reported only when every function it may call (each candidate in the class
  hierarchy) is a target: `text.replace(...)` on a `str` is never a call of
  `DataType.replace_reference`.
- Bound-method aliases (`replace = dt.replace_reference`) and `getattr(dt, "replace_reference")`
  with a constant name are followed.
- The targets of a contract may call each other: a call of the guarded operation is checked where
  it is made, so what the operation does inside is part of it. That suits a contract whose targets
  make up one operation. For a contract listing independent targets, set `targets-call-each-other =
  "report"`: a target is then allowed to call itself only, and every call of another target of the
  contract is judged like a call of the one-target contract (a call of `pkg.core.a` by the target
  `pkg.core.c` is reported unless `allowed-callers` names `c`).
- With `references = "calls"`, a target handed on is reported where it is named ("`f` hands on
  `pkg.core.decide`", a name an import or the module body binds, read in the scope binding it, at
  the statement handing it on, and a name a class body, a function, a lambda, or a comprehension
  nested in a function reads from it, a local import included, at the name): passed to a call, stored in an attribute, an item, or a global, returned,
  yielded, raised, or held by a display that is. Raising a class, or naming it as the cause of
  `raise ... from`, constructs it: a call, not a reference. A use that only names it is no reference: an
  argument of `isinstance`, `issubclass`, another builtin that only inspects its arguments
  (`print`, `getattr`, `type`), `super`, `typing.cast`, `typing.TypeVar`, `typing.NewType`, or
  `contextlib.suppress`, an `except` clause, a class's bases and keywords, a default or an
  annotation of a function, a subscript (`Optional[Rule]`), a comparison, a receiver
  (`Rule.of(...)`), and a module binding another name to it (an import, `run = core.decide`). A
  callable a builtin calls once per item (`sorted(xs, key=decide)`) is a call already.
- A target ending in an argument list, `name(parameter=value, ...)`, names the calls of `name`
  that pass each value: `"DataType(is_dict=True)"`, `'container_flags(kind="dict")'`. An entry
  can name a position instead of a parameter, `position=value` (`0="#"`, the receiver of a method
  not counted), or be a bare value, which names the next position (`'builtins.str.split("#")'`
  is `'builtins.str.split(0="#")'`). Bare values come first, as in a call. A position is the
  parameter the callee's signature has there where heki knows it (a project function, or a
  library function whose typeshed stubs declare its positional parameters), so a constant passed
  by position and one passed by keyword to that parameter match the same target:
  `'builtins.str.split("#")'` and `'builtins.str.split(sep="#")'` both match `text.split("#")`,
  `text.split(sep="#")`, and `str.split(text, "#")` with `text: str`. Where heki knows no
  signature, a position is the one written. Positions past the named parameters count on into
  `*args` (`print("#")` passes `"#"` at position 0). A value is
  `True`, `False`, `None`, an integer, or a string in single or double quotes (no escapes). A
  string holding `*`, `?`, `[`, or `{` is a glob matched against the whole string constant
  passed, dots included: `'make(module="pkg.backend.*")'` matches `"pkg.backend.dataclass"`. Write
  one of these characters in brackets to match it literally (`[*]`, `[?]`, `[[]`, `[{]`):
  `'make(module="pkg[*]")'` matches `"pkg*"` only. A call
  passes it when heki establishes that the argument bound to the parameter is that constant (a
  literal, a string constant bound once, such as a module's `Final` name, or a module's number or
  boolean bound once, as `EFF101` evaluates them: `LIMIT = 0`, also imported (by the module or by
  a function) or read as an attribute of its module (`settings.LIMIT`), unless a module rebinds
  it. An imported name the importing module binds again in a function declaring it
  `global`, in another module-level store, or with `del`, or that a star import may rebind, is no
  constant there): passed by keyword (also to a class without a project `__init__`, a dataclass or a
  pydantic model), by position where every function the call may run binds that position to the
  parameter, or left out where every such function's default is the value and only `True`,
  `False`, `None`, `0`, or `""` (heki keeps defaults by class and truthiness). A keyword binds as
  Python binds it: never a positional-only parameter (with `def f(kind=False, /, **kwargs)`,
  `f(kind=True)` leaves `kind` false), and a keyword naming no parameter passes its value under its
  name into `**kwargs`. The receiver of a method call is its first position. A `**` operand that is
  a mapping the function builds, which nothing changes (a name holding it is only unpacked with
  `**`, merged into another mapping, bound to another name, tested, or returned), passes its
  entries as keywords: a dict display with string constant keys (literals, or string constants as
  above), `DataType(**{"is_dict": True})`, `flags = {"is_dict": True}; DataType(**flags)`. A merge
  of mappings (`{**a, **b}`, `dict(a, is_dict=True)`, `a | b` of two mappings the function builds),
  which passes the last entry of each key, a mapping heki does not build (a parameter) replacing
  every key before it. A mapping built on several paths (`flags = a if c else b`), which passes
  a key where every path passes the same constant for it. Calling a `functools.partial` object the
  function makes (through copies) calls what it holds, with the positions it holds first and its
  keywords, which a keyword the call writes replaces: after `make = partial(DataType,
  is_dict=True)`, `make()` constructs `DataType(is_dict=True)`, reported at `make()`, where the
  class is constructed (a call unpacking a mapping with `**` over keywords the object holds is not
  followed). A `functools.partial` object read from a table, a module global, or a class
  attribute passes the constants it holds the same way. A pydantic model's `model_construct` passes its keywords to the fields,
  `model_validate` the entries of the dict it is passed, and `model_copy` those of `update`. A
  call that raises `TypeError` instead of running the function passes nothing: two keywords of one
  name (written and in such a display, or in two displays), a keyword binding a parameter a
  position or the receiver binds too, a keyword naming no parameter of a function without
  `**kwargs`, a position (the receiver included) past the parameters of a function without
  `*args`, or a parameter without a default left unbound where no `*` unpacking or `**` unpacking
  of another mapping may bind it. Any other argument (a variable, a call, `*` unpacking, `**`
  unpacking of another mapping) is not established, and the call is not reported. A reference passes no arguments, so it never matches.
  An entry can also name values beyond one constant: `key=<dynamic>` matches a value heki
  cannot bound (a variable, a call such as `max(depth, 3)`, `depth + 2`, or constants that
  differ between the paths building a `**` mapping or between the functions the call may run),
  `key>n`, `key>=n`, `key<n`, and `key<=n` an integer constant on that side of `n`, and
  `key!=a,b` every constant but these (constants or string globs, up to the next keyed entry):
  `targets = ["*(stacklevel>2)", "*(stacklevel=<dynamic>)"]` reports `warnings.warn("x",
  stacklevel=3)`, `stacklevel=max(depth, 3)`, and `stacklevel=depth + 2`. An integer expression
  the code fixes (`LEVEL + 1` of literals and the module's integer constants, with `+`, `-`, `*`)
  is its value for every entry. A comparison or an exclusion judges constants only, and none of
  these matches a call passing nothing for the key, a default heki cannot decide, or a constant
  of another kind (a float). A target with an argument list
  naming a function outside the project binds its arguments as the stubs declare the function's
  positional parameters (a keyword naming a positional-only one binds nothing, and a method
  called through its class takes its receiver first). Without such a declaration, by keyword and
  by the position written. `unresolved = "report"` matches its last name before the list,
  whatever the arguments of a call on an object of unknown class.
- `*` followed by an argument list names every call passing its constants, whatever it calls:
  `targets = ['*(module="pkg.backend.*")']` reports `factory(module=BACKEND)` for a parameter
  `factory`, `loader.build(module=BACKEND)` on an object of unknown class, and
  `dict(module=BACKEND)`, with `BACKEND = "pkg.backend.dataclass"`, whatever `unresolved` says,
  and `MUT207` leaves the target out. A call of project code passes its constants as above. A
  call heki binds to no project function or class (a function or class outside the project, or
  a value of unknown class) passes the constants it writes as keywords, or as entries of a
  `**` mapping the function builds (`factory(**{"module": BACKEND})`), and at the positions it
  writes them. A library function whose stubs declare its positional parameters binds them as
  above (`*(sep="#")` and `*(0="#")` match `text.split("#")`). heki cannot tell which parameter
  a default binds there. No function is part of the operation such a
  target guards, so the functions making the calls may not make them unless `allowed-callers`
  names them.
- <a id="calls-of-an-attribute-on-any-receiver"></a>`<any>.` followed by one attribute name, with
  or without an argument list, names the calls written as calls of that attribute
  (`obj.split(...)`), whatever the receiver is: `targets = ['<any>.split("#")']` reports
  `reference.split("#")` for a `reference` typed `str`, untyped, typed `Any`, an attribute of an
  `Any` value, an instance of a project class with or without a `split` method, and a module
  object (`tools.split("#")` after `from pkg import tools`), whatever `unresolved` says, and
  `MUT207` leaves the target out. The match is made at the call, with no resolution of the
  receiver. The constants are bound as for `*` above (by the project function or the stubs where
  heki binds the call, else as written: `sep` of `str.partition` is positional-only, so
  `<any>.partition(sep="#")` matches only a keyword on a receiver heki cannot type). A call not
  written as a call of the attribute is no match: a function called by its name
  (`split("#")`), `getattr(obj, "split")("#")`, or a name bound to the method (`cut =
  obj.split; cut("#")`). `<any>.split` without a list names every call of `split`. As for `*`,
  no function is part of the operation such a target guards. `<any>` names calls only: in the
  targets of `read-owners` or `write-owners`, or in any other form (`<any>.a.b`, a glob after
  it), it is a configuration error.
- An argument list naming a parameter that no function or class the target names takes (no
  parameter of the name and no `**kwargs`. A class may take a name it declares, and one whose
  initializer is not project code any keyword) matches no call, since the call raises
  `TypeError`: `lint.unmatched-contract-entries` warns about it ("names no function, method, or
  class taking `kind`").
- A target read as a module and a name (`pkg.Kind`, the module `pkg` and its name `Kind`) also
  names what that module binds the name to from other modules (`from pkg.enums import Kind` in
  `pkg`), read or called through the module object, judged at the access, not at the definition
  the name resolves to: `targets = ["pkg.Kind"]` with `references = "reads"` reports
  `pkg.Kind.A` after `import pkg.fmt` (which binds `pkg`) and `root.Kind(1)` after `import pkg
  as root`, and `pkg.*` every such name of `pkg`. An import of the name (`from pkg import Kind`,
  `from pkg.enums import Kind`) and its uses are judged at the definition, which `pkg.Kind`
  names only if it is defined in `pkg`, and so is a submodule read through its package
  (`pkg.fmt.X`). A suffix (`Kind`) names only definitions.
- With `references = "calls-and-bases"`, a class statement passing a class target as a base is
  reported too ("`Child` subclasses `pkg.core.Base`"), at the base, or at the class statement
  for a name an import or the module body binds: the class it makes holds the base, and
  constructing it runs the base's initialization unless it overrides it. A base is the value the
  statement passes, typed where the statement runs as any value is (a parameter, a local, or a
  class-body name of the imported class's name is another value), and matched as a construction
  is (with `subclasses = false`, the class itself only). A keyword (`metaclass=Base`) is no base.
  A class target outside the project counts as a base too: a class statement naming it
  (`class T(unittest.TestCase)`), or, unless `subclasses = false`, a project class deriving from
  it in any module (`class T(Base)` with `class Base(unittest.TestCase)`). A base heki cannot
  name (a parameter) stays open.
- With `references = "reads"`, everything `"calls-and-bases"` counts is reported as before, and
  every other use of a target's value is reported too ("`f` reads `pkg.core.Keys`"), where it is
  named as a hand-on is: the object of an attribute read, store, or deletion and a method's
  receiver (`Keys.of(names)`, `Keys.__annotations__`, `Code.OK`), an argument of a call that only
  names it (`isinstance(value, Keys)`, `cast(Keys, x)`, `TypeVar("T", bound=Keys)`), a subscript
  or its index (`tuple[Keys, int]`, `Optional[Keys]`), an operand (`f is decide`, `Keys | None`),
  a tested condition (`if decide:`), an iterated, awaited, formatted, or `with` value, a dict
  display's key, the class of a class pattern (`case Keys():`), the types of an `except` clause
  an exception may reach, a decorator, a default of a function or lambda, a keyword of a class
  statement, and the cause of `raise ... from` that heki does not tie to a class, also through
  copies and the displays holding it (`isinstance(value, (Keys, Code))`, a test of a module-level display holding it). No read: a
  call (a call of its own), an annotation, evaluated or not (`list[Keys]`, `Keys | None`), the
  values Python evaluates only when asked (a `type` statement's value, the bounds and defaults of
  type parameters), an import, a name bound to the target by itself in a function (a local, a
  `nonlocal` cell), whose own uses count, and a value nothing uses (`Keys` as an expression
  statement). A class body or a module binding a name to the target is a read of it
  (`model_type = Keys`, `Alias = Keys`), because the uses of a class attribute or a global are not
  all followed back to the target. A load handing a target on is reported as a hand-on only. A read is matched as a
  construction is, so a subclass counts unless `subclasses = false`. An instance of the class is
  no read of it.

## Names of a module's namespace

A `read-owners` or `write-owners` target whose part before the last dot is a project module
(`pkg.api.LIMIT`, read as Python reads it: the longest prefix that is a module, then one name)
names a name the module's namespace binds: a global, a function, a class, an imported name, or
a submodule bound on its package. `pkg.api.*` names every name of `pkg.api` and of the modules
below it.

```toml
[[tool.heki.read-owners]]
name = "limit"
targets = ["pkg.api.LIMIT"]
forbidden-readers = ["tests.*"]

[[tool.heki.write-owners]]
name = "no-patching"
targets = ["pkg.api.run"]
forbidden-writers = ["tests.*"]
```

- A read is `pkg.api.LIMIT`, `getattr(module, "LIMIT")`, `hasattr`, `vars(module)["LIMIT"]`,
  or `module.__dict__["LIMIT"]`, through any value heki knows holds the module (`import pkg.api`,
  `import pkg.api as api`, `from pkg import api`), judged at that module. An import of the name
  (`from pkg.api import LIMIT`, at the import, in the function or the module body running it)
  and each load of the name the import binds in the importing module are reads too, judged at
  the module defining the name, which the import's re-exports lead to, as `call-owners` judges
  an imported name. A name loaded only to be called there (`run()`, `pkg.api.run()`) is a call,
  not a read, and the module's own code using its names reads none.
- A write is an assignment, `del`, `setattr`, `delattr`, or a store or deletion through the
  module's namespace (`vars(module)["run"] = f`) through such a value, a change in place of the
  container the name holds through it (`pkg.api.HANDLERS.append(f)`, `api.TABLE["k"] = v`,
  `api.TABLE["k"].append(v)`, also through an alias), as a `Class.attr` target counts the
  changes of the container the attribute holds, and a store or `del` in a function that declares
  the name `global`. The module body binding its own names defines them and writes none, as a
  class's own initialization does.
- A change of the module's namespace as a whole writes the names it names: `update` with
  keywords or a constant mapping (`vars(module).update(LIMIT=1)`,
  `module.__dict__.update({"LIMIT": 1})`) and `|=` with a constant mapping. `clear()`,
  `popitem()`, `update` or `|=` with a mapping whose keys heki cannot read, and `setattr`,
  `delattr` or a namespace store with a computed name may write any name of the module:
  `MUT205` with `unresolved = "report"` for each target naming a name of it, and for an
  effect boundary's `unresolved-writes`.
- A store through an object heki cannot type (`def patch(m): m.run = g`) is `MUT205` with
  `unresolved = "report"`, and a read `MUT206`, as for attributes: a written-out name (`run`)
  counts there, and a glob (`pkg.api.*`) names no member of an object of unknown class.
- A write through a value that may be any module (`sys.modules[name]`, a value typed
  `types.ModuleType`), a store or a change in place of the container a name holds
  (`sys.modules[name].HANDLERS.append(f)`), may write that name of any module: `MUT205` with
  `unresolved = "report"` for each namespace target naming the name, never a `Class.attr` target.
- A report names the target as configured (`pkg.api.run`), or for a glob the name accessed
  (`pkg.api.run` for `pkg.api.*`). The rest of the contract applies as for attributes: the allowed and
  forbidden functions, the exempt methods, `attribution`, and the reports of private helpers at
  their callers. `own-receiver` and `fresh-objects` allow none of these accesses.
- A target naming no name the analyzed modules bind is an unmatched entry
  ([Entries that match nothing](governance.md#entries-that-match-nothing)).

## Patch calls

A call that replaces an attribute or an item for a test writes what it replaces, as the
assignment it stands for does, for `write-owners` and an effect boundary's `forbid-writes`:

```python
def test_run(monkeypatch, mocker):
    monkeypatch.setattr(api, "run", fake)           # writes pkg.api:run
    monkeypatch.setattr("pkg.api.run", fake)        # the same
    mocker.patch.object(api.Client, "send")         # writes pkg.api.Client.send
    monkeypatch.setitem(sys.modules, "pkg.api", m)  # writes sys.modules["pkg.api"]
    monkeypatch.setenv("DEBUG", "1")                # writes os.environ["DEBUG"]


@mock.patch("pkg.api.run")                          # writes pkg.api:run in test_other
def test_other(run): ...
```

- The calls are pytest's `monkeypatch.setattr`, `delattr`, `setitem`, `delitem`, `setenv`, and
  `delenv`, `unittest.mock.patch`, `patch.object`, `patch.dict`, and `patch.multiple`, and
  pytest-mock's `mocker.patch`, `mocker.patch.object`, `mocker.patch.dict`,
  `mocker.patch.multiple`, and `mocker.spy`. `delattr`, `delitem`, and `delenv` are deletions,
  `patch.dict` changes the container's items in place, and `setenv` and `delenv` write the
  entry of `os.environ` they name, as `setitem(os.environ, ...)` and `delitem(os.environ, ...)`
  do.
- An argument passed by keyword counts as the one in its position
  (`mock.patch(target="pkg.api.run")`, `monkeypatch.setattr(pkg.api, name="run", value=f)`,
  `monkeypatch.setenv(name="DEBUG", value="1")`).
- `patch.dict(d, values)` stores items into `d` as a subscript store does: into a namespace
  (`vars(obj)`, `obj.__dict__`, `vars(module)`), the names the keys of `values` and the
  keywords give. Into a container of unknown class, items heki cannot tie (an unresolved
  write).
- A dotted string names its object by the longest prefix that is a module of the project, then
  attributes, as pytest and `mock` resolve it: `"pkg.api.run"` is the `run` of `pkg.api`, and
  `"pkg.api.Client.send"` the class attribute `send` of `pkg.api.Client`. A string whose
  prefixes are no project module names an object outside the project as written
  (`"requests.sessions.Session.request"`).
- `mocker` is typed where the project declares the `pytest-mock` distribution (or annotates the
  parameter `pytest_mock.MockerFixture`). Without either, `mocker.patch.object(obj, "name")`
  has no known receiver and writes nothing.
- A patcher of `unittest.mock` used in a `with` writes where the `with` runs. One used as a
  decorator writes in the function it decorates. `mocker.patch*` writes where it is called.
- A patch heki cannot tie to a target (an object of unknown class, a computed name, a string
  with a part heki cannot read) is an unresolved write: `MUT205` with `unresolved = "report"`.
- The allowed and forbidden writers, `fresh-objects`, and the exemptions apply as for every
  write. The inferred types read a patch call as the assignment it stands for: a test's patch
  or assignment of a name counts for calls in test files, and production code keeps its reports.
  A test's assignment of a special method on a class (`Rows.__iter__ = f`) is the exception:
  production code reads it too, while `monkeypatch.setattr(Rows, "__iter__", f)` counts for
  test files alone.

## Symbols outside the project

The `targets` of `call-owners` and `read-owners` can also name functions, classes, and module
attributes outside the project, as an effect boundary's `forbid-calls` and `forbid-reads` do, so
one contract guards the private members of both. The `targets` of `write-owners` name the
attributes of modules and classes outside the project by full name too:

```toml
[[tool.heki.call-owners]]
name = "no-private-calls"
targets = ["pkg.*._*", "<external>._*"]
forbidden-callers = ["pkg.parser.*"]

[[tool.heki.read-owners]]
name = "no-private-reads"
targets = ["sys._getframe"]
forbidden-readers = ["pkg.parser.*"]
```

- A dotted name starting with the top-level module names that symbol: `sys._getframe` matches a
  call of `sys._getframe`, also through `from sys import _getframe`, an alias, or a project
  module re-exporting it (an access is judged at the symbol heki resolves it to). A glob in the
  last name names the members it matches (`sys._*`), and an argument list the calls passing its
  constants (`'os.getenv("HOME")'`). A dotted suffix (`_getframe`), a leading glob
  (`*._getframe`), or a module part names project code only. A leading glob names project
  definitions by their qualified names (`*.split` names `pkg.refs.split` and
  `pkg.refs.Cutter.split`), and `<any>.split` the attribute `split` called on any receiver
  ([call targets](#calls-of-an-attribute-on-any-receiver)).
- `<external>.<name>` names the members of every module and class outside the project whose last
  name `<name>` matches: `<external>._*` the private ones. A glob there leaves out the names that
  are public API although they start with an underscore: dunder (`__name__`) and sunder
  (`_missing_`) names, and `_asdict`, `_field_defaults`, `_fields`, `_make`, and `_replace` of
  `collections.namedtuple`, the names ruff's `flake8-self` does not report either. A name written
  out (`<external>._replace`) matches as written. `<external>` takes one name after it. Any other
  spelling is a configuration error.
- A `write-owners` target counts an assignment, `del`, `setattr`, and `delattr` of the
  attribute through the module or class object (`sys.stdin = f`, `pathlib.Path.home = g`.
  `pathlib.Path.*` names every attribute of the class), not through an instance of the class.
  An entry target (`sys.modules["pkg.*"]`, `os.environ["DEBUG"]`) counts a change of an entry
  under a constant key its key glob matches: a store or deletion (`sys.modules["pkg.api"] = m`,
  `del sys.modules[KEY]`), and `pop`, `setdefault`, and the patch calls naming the key
  (`monkeypatch.setenv("DEBUG", "1")`). A target without a key (`sys.modules`, `os.environ`)
  counts every change of the container in place, as a `Class.attr` target counts the changes of
  the container the attribute holds: these, a store under a computed key, and the container's
  in-place methods (`os.environ.update(...)`, `pop`, `setdefault`, `clear`, `popitem`, `|=`,
  `sys.path.append(d)`), through the module attribute, an alias of it, or a name imported from
  it (`from os import environ`). A copy (`os.environ.copy()`) is another container.
- A `call-owners` target counts the calls of the symbol, a `read-owners` target every other load
  of it: `return sys._getframe`, `getframe = sys._getframe`, and an import binding it (`from sys
  import _getframe`, at the import, in the function or the module body running it). A name
  loaded only to be called there (`_getframe(1)`) is a call, not a read, as `sys._getframe(1)` is.
  A name a library object serves through `__getattr__` (heki's catalog, `[[getattr_objects]]`:
  `pytest.mark`, whose `MarkGenerator` makes a mark for any name not starting with an underscore)
  is read wherever it is loaded, also where it is called: `@pytest.mark.skip(reason="x")` and
  `@mark.skipif(...)` (`from pytest import mark`) read `pytest.mark.skip` and
  `pytest.mark.skipif`, which the hook makes, and the decorator call is a call of them too.
  A reference handing an outside symbol on is no call of it, whatever `references` says. With
  `"calls-and-bases"` or `"reads"`, a class statement naming a class outside the project among
  its bases, directly or through a project class, subclasses it, as for project targets.
- A library name the catalog knows as another name of a class is that class:
  `pytest.fail.Exception` is `_pytest.outcomes.Failed` (also `pytest.skip.Exception`,
  `pytest.xfail.Exception`, `pytest.exit.Exception`), so a target names the class, and
  `raise pytest.fail.Exception("x")` calls `_pytest.outcomes.Failed`.
- Only a call or a read heki resolves counts: a name of unknown origin, or an attribute read by
  name (`getattr(sys, name)`), is not reported. With `unresolved = "report"`, an `<external>`
  entry matches nothing on an object of unknown class. A written last name (`sys._getframe`)
  matches its name there, as any target's last name does.
- The rest of the contract applies as for project targets: the allowed and forbidden functions,
  the exempt methods, `attribution`, and the reports of private helpers at their callers. A
  class's own initialization and `own-receiver` allow none of these accesses: an outside symbol
  is no member of the class making them.

## Globs on objects of unknown class

With `unresolved = "report"`, a `write-owners`, `read-owners`, or `call-owners` target names the
writes, reads, or calls of its last name on objects of unknown class (`MUT205`, `MUT206`,
`MUT207`), and an effect boundary's entry its writes and reads (`EFF201`). A last name that is a
glob (`Context._*`) matches there only the names a class the target names, or a project subclass
of one, has from project code: the names the class or a project base declares (in its body, set
on its instances by its methods or its module, or stored on the class object), and the names the
code writes on objects typed with one of them. A name written on an object of unknown class gives
no class a member, as that object may be a mock, a fake, or another library's object: with
`targets = ["Live._*"]`, `obj._zzz = 1` in one function leaves an untyped read of `obj._zzz`
elsewhere unreported while `Live` never has `_zzz`. A name only a base outside the project gives the class
is that base's API, which any object may have: with `targets = ["Context._*"]` and
`class Context(NamedTuple)`, an untyped `ctx._replace(...)` is not reported, and an untyped
`ctx._secret()` is when `Context` defines `_secret`.

- A class whose module stores attributes heki cannot name (`setattr(self, name, v)`), or on
  whose instances the code writes names computed at run time, also has there only the names it
  has from project code. Another name of the glob's form, one only data gives an instance, is
  matched for a read or a call (`MUT206`, `MUT207`) only where a path of project callers binds
  the object to an instance of the class: with `targets = ["Options._[!_]*"]`, `peek(make())`
  with `make() -> Options` makes the untyped `obj._debug` in `peek` a read of the target. A write
  of such a name is `MUT201`'s at that caller, and a write of a name computed at run time on an
  `Options` (`setattr(options, name, v)`) is reported where it is written.
- `_*` matches the dunder names a class has too (`__iter__`, `__len__`), which any object may
  have. `_[!_]*` names only the private ones, an `_` and a character other than `_` first: a name
  written `__name` in a class body is held as `_Class__name`, which it matches.
- A glob naming no holder (`_*` among the `call-owners` targets) matches the names of every
  project class. One naming only modules (`pkg.util.*`) or symbols outside the project matches
  none: no object of unknown class has them as members.
- A written-out last name (`Context._replace`) matches by name.
- A write of a name the classes do not have adds a new attribute: with `unlisted-attributes =
  "report"` (`unlisted-dict-keys` for a `__dict__` key), `MUT205` reports it on an object of
  unknown class as a member no target names, as it does for written-out targets.

### Names other classes have

A name a target matches on an object of unknown class may also be the name of another project
class's member: `_entries` of a `Cache` target and of an `Index`, or `reset` of many classes. With
`unresolved = "report"`, such an access is reported whichever class the object is of. With
`unresolved = "unique"`, it is reported only when no project class outside the classes of the
targets it matches has the name, counting the names the classes have as globs count them above:

```toml
[[tool.heki.read-owners]]
targets = ["app.cache.Cache._entries"]
allowed-readers = ["app.cache.Cache.*"]
unresolved = "unique"
```

```python
class Index:
    def __init__(self) -> None:
        self._entries: dict[str, int] = {}


def size(obj) -> int:
    return len(obj._entries)  # not reported: `Index` has `_entries` too


def cache_size(cache: Cache) -> int:
    return size(cache)  # makes the read in `size` one of the target: MUT206 there
```

- A read or a call of such a name (`MUT206`, `MUT207`) is still reported where a path of
  project callers binds the object to an instance of a target's class, as for a name only data
  gives a class. A write is reported by `MUT201` at the caller handing it such an instance.
- The classes of every target the name matches count together: with `targets =
  ["Parser._[!_]*", "Lexer._[!_]*"]`, a name both classes have and no other class has is
  reported.
- A target naming no class (`reset` among the `call-owners` targets) names the method of every
  class, so no class is outside it, and its calls are reported as with `"report"`.
- An attribute or a `__dict__` key no target names (with `unlisted-attributes` or
  `unlisted-dict-keys`) is judged against the classes it would be new to: its write is reported
  only when one of them has the name and no other project class does. A name no project class
  has may be an attribute of an object of no project class (a mock, another library's object),
  so `child.parent = node` in a helper no caller types is not reported when no class has
  `parent`, or when a class outside the targets' classes has it. `MUT201` reports a caller
  handing the helper an instance of a target's class.
- Protocols and `TypedDict` classes have no members here: a name they declare is the API of the
  classes that implement them.

## Allowed and forbidden functions

`allowed-writers`, `allowed-readers`, and `allowed-callers` name the functions a contract
allows. `forbidden-writers`, `forbidden-readers`, and `forbidden-callers` name where it applies
instead, so a layer rule ("the parser must not read `Reference.children`") needs no list of every
other layer:

```toml
[[tool.heki.read-owners]]
name = "parser-reads"
targets = ["Reference.children"]
forbidden-readers = ["pkg.parser.*"]
allowed-readers = ["pkg.parser.index.*"]
```

| `allowed-*` | `forbidden-*` | Reported |
| ----------- | ------------- | -------- |
| unset | unset | every access |
| set | unset | accesses outside the allowed functions |
| unset | set | accesses by the forbidden functions |
| set | set | accesses by the forbidden functions, except the allowed ones |

- Which keys need a function's nested scopes named:
  - `scopes` and `allowed-callees` of an effect boundary name a function, class, or module and
    everything nested in it: `pkg.run.outer` covers `outer.<locals>.inner`, and `pkg.run.outer.*`
    adds nothing.
  - `allowed-writers`, `allowed-readers`, `allowed-callers`, `forbidden-*`, `exempt-methods`, and
    the `invalidation` functions name the functions they match and no others. With `attribution =
    "call-graph"` (the default) a lambda, a comprehension, a generator expression, and a nested
    `def` that only runs inside the function are judged where the function is, so `allowed-*`
    naming `outer` covers them. A nested `def` that is handed on (returned, stored, passed) is a
    function of its own and needs its own entry, and `forbidden-*` names only the functions it
    matches. With `attribution = "lexical"` a lambda, comprehension, or generator expression
    still belongs to its function, and every nested `def` is judged by itself.
  - `targets` name the function, method, or class they match. A nested function is a target only
    where an entry names it.

  So `outer.*` is needed in `allowed-*` and `forbidden-*` only for nested `def`s that
  `attribution` does not attribute to `outer`, and in `targets` for nested definitions.
- With `include-overrides = true` on a contract (or in its [defaults table](advanced.md#defaults-for-the-tables-of-a-kind)),
  an entry naming a method, `Class.method` or `module.Class.method`, in the keys that name places
  or callees (`allowed-*`, `forbidden-*`, the `exempt-methods` patterns, an effect boundary's
  `scopes` and `allowed-callees`, and the `invalidators` and `exempt-writers` of `invalidation`)
  also names the methods of that name in the project subclasses of `Class`, in any module: the
  family a `call-owners` target `Class.method` covers. Where the key covers nested scopes
  (`scopes`, `allowed-callees`, or an entry ending in `.*`), the overrides' nested scopes count too. A private
  name (`Base.__run`) names the method of `Base` only: a subclass's `__run` is its own. The
  reports are those of the same contract listing every override by hand, so the key is off by
  default: it widens what a contract allows, and a new subclass's override is allowed without a
  change of the configuration, which a project using the configuration as a review wall should
  know. An entry still has to name a method of `Class` itself, and is judged as before ([Entries that
  match nothing](governance.md#entries-that-match-nothing)): an `allowed-callees` entry only when its first name
  is a module of the project, as that section says.

  ```toml
  [[tool.heki.call-owners]]
  name = "hook"
  targets = ["pkg.store.Store.op"]
  allowed-callers = ["pkg.hooks.Base.hook"]  # and every override of `hook`, nested scopes included
  include-overrides = true
  ```
- An access counts as one by a forbidden function when the function that is reported, a private
  helper it hands the access through, or the function making the access is forbidden (with
  `attribution = "lexical"`, the function holding the access).
- `allowed-*` and `exempt-methods` win wherever they apply on that path, as does the rule for
  functions that [only run inside allowed functions](#how-contracts-report).
- A whole module is allowed with its name: in `allowed-writers`, `allowed-readers`, and
  `allowed-callers`, `module` names every function of the module and its body (`<module>`). An
  `import-boundaries` contract takes modules in `exempt-importers`, and
  [`per-file-ignores`](../configuration.md#rule-selection-toolhekilint) turns a rule off for files across every
  contract.

## `readonly-returns`

```toml
[[tool.heki.readonly-returns]]
name = "schema-graph"
producers = ["pkg.parser.SchemaGraphBuilder.schema"]
deep = true
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The contract's name. |
| `producers` | `[]` | Functions, methods, external symbols, or attributes (`Class.attr`) whose result every caller shares. |
| `deep` | `false` | Protect the values below the result too: its attributes, items, and elements. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |

- Functions decorated with `@lru_cache` / `@cache` are protected without configuration, also
  through an import alias, but not a `cache` decorator the module defines itself.
- Every function that returns a protected value, or a part of it, on some path is protected too:
  wrappers and property getters need no entry of their own.

## `invalidation`

```toml
[[tool.heki.invalidation]]
name = "graph-index"
targets = ["DataType.data_types", "DataModel.fields"]
invalidators = ["GenerationStore.note_changed_models", "GenerationStore.refresh_now"]
exempt-writers = ["pkg.parser.generation.*"]
message = "tell the store which models changed"
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The contract's name in reports. |
| `targets` | `[]` | `Class.attr` attributes whose writes must be announced. |
| `invalidators` | `[]` | Functions or methods whose call announces the change. |
| `exempt-writers` | `[]` | Functions whose writes need no announcement of their own: the owner's operations, which announce or batch the change themselves, and construction methods. |
| `include-overrides` | `false` | `true`: an `invalidators` or `exempt-writers` entry naming a method (`Class.method`, `module.Class.method`) also names the methods of that name in the project subclasses of `Class`. See [Allowed and forbidden functions](#allowed-and-forbidden-functions). |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `exempt-writers` and `exempt-decorators` that let no write go unannounced. See [Unused allowances](governance.md#unused-allowances). |
| `exempt-decorators` | `[]` | Decorators (`{ name = "pytest.mark.allow_fail", reasons = "required" }`) that exempt the functions they mark when they state a reason: they are exempt writers. See [Exempting decorators](governance.md#exempting-decorators). |
| `allowance-reasons` | `"optional"` | `"required"`: every entry of `exempt-writers` comes from a group with a reason. See [Reasons for allowances](governance.md#reasons-for-allowances). |

An invalidator call counts when it runs on every path from the write to the function's normal
return:

- directly, or in each branch.
- behind a boolean flag the path sets after the write.
- through a helper that calls one on every path of its own.

What needs no announcement:

- a path that ends by raising: only normal returns count.
- writes to objects that did not exist before the call: an initializer's own `self` (not the
  objects reached through its attributes), and objects the function constructs or copies.
- writes to objects the function gets from a call.
- a function whose every caller announces the change after calling it.

A write is followed through local aliases (also in the scopes nested in the function),
container methods, `setattr` / `__dict__`, and helpers. A helper changing an argument it does
not type writes the field or instance its caller binds to it. At most 64 `invalidation`
contracts can be declared.

## How contracts report

These hold for `write-owners`, `read-owners`, and `call-owners`, and the reporting at callers
holds for `invalidation` too:

- **A class's own initialization is allowed.** An initializer (`__init__`, `__post_init__`,
  `__new__`, `model_post_init`, `__setstate__`) of a target class or a subclass may access its own
  `self`: directly, through `super().__init__()`, or through helpers it passes `self` to.
- **A nested scope uses the parameters of the functions enclosing it.** A comprehension,
  generator expression, lambda, or nested `def` reading a parameter of an enclosing function
  (`[self._fmt(x) for x in xs]`) reaches that parameter's object, as a helper the function hands
  it does: a call of the scope by that function, or by another scope nested in it, hands the
  object over. So a comprehension in `__init__` writing `self.imports` is part of the class's own
  initialization. The variable is another object when the function or a nested scope rebinds it
  (`self = other`, `nonlocal self`). A closure called away from the function (stored, then
  called later elsewhere) still reads the same object, but heki does not tie it to the
  parameter: no call of the function hands it over.
- **An operation calls the special method it runs.** On an instance of a project class, an
  operation that looks one method up on the operand's class calls it: a truth test (`if x:`,
  `not x`, `bool(x)`) calls `__bool__`, or `__len__` when the class has no `__bool__`. `len(x)`
  calls `__len__`. `in` calls the container's `__contains__` when its class defines one. A
  comparison calls the left operand's method (`a < b`: `a.__lt__`, and `!=` calls `__eq__` when the
  class has no `__ne__`). A subscript calls `__getitem__`, `__setitem__`, or `__delitem__`.
  `with` calls `__enter__` and `__exit__`. A value that may be one of several classes makes one
  call of the methods they run. A value stored on the instance calls nothing, and neither does
  an operation on a class object (its metaclass's method) or on a value of unknown class.
  Every rule that follows calls sees them, whichever rules are selected, and so do the effect
  boundaries. Not followed: iteration (`for`, comprehensions,
  unpacking, `list(x)`, and `in` on a class without `__contains__`), the reflected method of a
  comparison's right operand, operators, f-strings, and `async with`.
- **A function that only runs inside allowed functions is allowed.** Every path of project
  callers above it starts in an allowed function, an exempt method, or such an initialization.
- **A private helper reports at its callers.** An access in a private helper (`_name`) with
  project callers is reported at the call sites of its first non-private callers. A private
  function called only by its own recursion reports its accesses itself.
- **`attribution = "lexical"` judges the code where it is written.** The two rules above do not
  apply: an access is judged in the function whose code holds it, whoever calls that function.
  A lambda, comprehension, or generator expression is part of the function it is written in, a
  class body's code (a class attribute's value, a decorator, a default argument) part of the
  function running the class statement, and a nested
  `def` a function of its own. The code of a class statement the module body runs (its bases,
  keywords, and body outside its methods) is the class's, a nested class's included (`Outer.Inner`),
  so `allowed-callers = ["pkg.m.Cls"]` allows it. Its decorators stay with the module body, and a
  class made in a function stays that function's. The parameters of the function a lambda, comprehension, or generator
  expression reads are the function's, wherever it runs. For `write-owners`, a call handing a
  typed object to a helper that changes it without knowing its class is the caller's write.
  With `unresolved = "report"`, the callers binding a parameter only tell its object's class,
  allowed callers included. A class's own initialization stays allowed, a helper it passes
  `self` to included when every path of project callers above the helper starts in such an
  initialization. So do `exempt-methods`, `fresh-objects`, and the targets of a call contract
  calling each other. Effect boundaries have no such key: they judge what their scope functions
  reach through any number of calls.
- **`own-receiver = "allow"` allows the accesses through a method's own receiver.** An access is
  allowed when the function it is judged in (the function reported, or with `attribution =
  "lexical"` the function holding the access) is a method that is no static method, and the
  object the member is looked up on may be its first parameter: `self._cache[k] = v`,
  `self._seen`, `cls._kind()`, `super()._label()`, `self._norm(x)` of a static method,
  `Resolver._label(self)`. A member the class inherits counts like its own. Another parameter, an
  attribute of the receiver, a static method called through its class, and the parameter of a
  static method or of a function stay reported. By the call graph, a private helper the method
  hands its `self` (`_count(self)`) is judged at the method, and is allowed with it, and so are
  a comprehension, generator expression, lambda, or private nested `def` the method runs that
  uses its `self`. A public nested `def` reports itself, as a public helper does. With
  `attribution = "lexical"`, a lambda, comprehension, or generator expression using the method's
  `self` is allowed wherever it runs, and a nested `def` is judged by itself, as any helper is.
- **`allowed-protocols` allows the accesses through the protocols it names.** A read, call, or
  write through a value typed with a project protocol a pattern names (or a subprotocol of one)
  that declares the member, itself or through its protocol bases, is allowed wherever it is
  judged, and so is a reference that `references` counts (`return h._helper`). So is one through
  a class object typed `type[P]` of such a protocol (a parameter, a local, or an attribute
  annotated so: `cls._items_constraints(obj)` with `cls: type[KeywordsHost]`, or `type(h)` of a
  value `h` typed with the protocol, whichever class implementing it heki takes it for), and one
  through a protocol whose implementations heki cannot list, also where heki cannot tie the
  object to a class (`MUT205`, `MUT206`, `MUT207`): `allowed-protocols = ["*Host"]` allows `parser._flag` with `parser: RenderHost` and
  `class RenderHost(RuntimeFlags, Protocol)` when `RuntimeFlags` declares `_flag`, while the same
  read through `flags: RuntimeFlags` stays reported. With `protocol-subclasses = false`, a
  pattern names the protocols it matches only, not their subprotocols: with
  `class RuntimeExpressionFlags(GraphBuilderHost, Protocol)`, `allowed-protocols = ["*Host"]`
  allows the accesses through `GraphBuilderHost`, and those through `RuntimeExpressionFlags`
  stay judged, also of the members it inherits from `GraphBuilderHost`. A write through the
  protocol is allowed for the protocol's member and for each implementation's attribute alike.
  Accesses through a
  protocol that does not declare the member, through an implementation's class, through a value
  of unknown class that no annotation types with such a protocol (`unresolved = "report"`), and a
  protocol-typed value handed to a helper that changes it without typing its parameter stay
  reported. By the call graph, a private method of an implementation that a call
  through the protocol runs still hands its writes of its own `self` to the caller.
- **The help names the allowed code that does it today.** After the contract's `message`, the
  help of a report names up to three public functions and methods whose own body does what the
  report shows from a place the contract allows (an `allowed-*` pattern names them, or the
  `forbidden-*` patterns leave them out. For `invalidation`, the functions announcing every
  write of the target on every path and the `exempt-writers`), by fully qualified name:
  ``add entries through `Store`; allowed writers of `Registry.entries`: `pkg.store.Store.add` ``.
  Private functions (`_name`), special methods (`__init__`), and the exempt methods are not named.
  JSON output gives them with their files as `allowed_examples` (`fqn`, `path`).

## Restricting the allowed writers

An `allowed-writers` entry that names a function or method that exists passes whatever the
function is. A project whose writers must be its store operations says so with
`allowed-writers-marked-by` (function patterns) and `allowed-writers-decorated-by` (decorators):

```toml
[[tool.heki.write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields"]
allowed-writers = ["pkg.store.GenerationStore.set_fields", "pkg.store.GenerationStore.model_key"]
allowed-writers-marked-by = ["pkg.store.GenerationStore.set_*"]
allowed-writers-decorated-by = ["pkg.store.store_operation"]
```

`heki check` over the whole project then reports each entry that names no marked function
(`names no function or method marked by ...`), with the entries that match nothing, at the severity of
`unmatched-contract-entries`. When tables of `allowed-writers-marked-by` read sources, the
report names those sources too. An entry naming several functions passes when one of them is marked, and
an entry that names a class or a glob is judged by the functions it matches. A decorator is
resolved as in `exempt-decorators`: the object it is bound to, which a project function
imported where it is used gives (`pkg.store.store_operation`). A decorator defined in the
module of the functions it marks marks nothing there, as for `exempt-decorators`: put it in a
module of its own. The keys judge the entries only. The writes are judged by `allowed-writers`
as before.
