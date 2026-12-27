# Ownership contracts

An owner contract protects its `targets` and lists who may write, read, or call them.
`readonly-returns` protects the results every caller shares, and `invalidation` names the writes
that must be announced. [Contracts](index.md) lists every kind and the keys they share.

## `write-owners`

```toml
[[tool.heki.write-owners]]
name = "order-status"
targets = ["shop.core.models.Order.status"]
allowed-writers = ["shop.core.store.Store.*"]
message = "Change an order's status through Store (pay, ...)."
```

Only the methods of `Store` may change `Order.status` (the
[example project](index.md#an-example-project)). Every other write of it is reported, with the
`message` as the help.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first target | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `targets` | `[]` | `Class.attr` attributes, `Class.attr["key"]` for one entry of the container an attribute holds, or `Class[*]` / `Class["key"]` for the items of the instances of a class deriving from a builtin `dict`, `list`, or `set` ([below](#items-of-a-container-class)). An entry can also name the names of a module's namespace (`pkg.api.run`, [below](#names-of-a-modules-namespace)) and attributes of modules and classes outside the project (`sys.stdin`, `sys.modules["pkg.*"]`, `pathlib.Path.*`, [below](#symbols-outside-the-project)). [Attribute tables](advanced.md#attribute-tables) name members of the classes a class pattern or table selects (`{ classes = { modules = ["pkg.*"] }, attributes = "_[!_]*" }`). |
| `allowed-writers` | `[]` | Functions allowed to write the targets, as patterns or [function tables](advanced.md#function-tables). With `guarded-by`, the functions that may write without the lock: an empty list then allows every write that holds it. |
| `guarded-by` | none | The thread lock every write of the targets holds: `Class.attr` for the lock an attribute holds on the object the write goes through, or `module.NAME` for a module's lock. A write holding it is allowed, and `allowed-writers` names the functions that may write without it. See [Locks](#locks). |
| `forbidden-writers` | `[]` | When set, only writes by these functions are reported: see [Allowed and forbidden functions](#allowed-and-forbidden-functions). |
| `message` | none | The help of every report of the contract: where to write instead. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unresolved` | `"unique"` | `"unique"`, `"ignore"`, or `"report"`: whether the writes the contract cannot tie to a class are reported under [`MUT205`](../rules/unresolved-guarded-write.md). `"unique"` reports a write of an attribute name on an object of unknown class only when the name is one of the targets' project classes and no project class outside them has it, and a name no target names only when a class it would be new to has it ([below](#names-other-classes-have)). `"ignore"` reports none of them. A target ending in a glob (`Context._*`) matches on an object of unknown class only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |

Keys most tables leave at their defaults ([Advanced keys](advanced.md#keys-of-each-kind)):

| Key | Default | Meaning |
| --- | ------- | ------- |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-writers`, and `allowed-protocols` that allowed no write. See [Unused allowances](governance.md#unused-allowances). |
| `fresh-objects` | `"allow"` | `"allow"` or `"report"`: whether a write that constructs the object it writes is reported ([When an object counts as new](#when-an-object-counts-as-new)). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`: which function a write is judged in. See [Where an access is judged](#where-an-access-is-judged). |
| `own-receiver` | `"report"` | `"report"` or `"allow"`: whether a write through the receiver of the method it is judged in (`self`, `cls`, `super()`) is allowed. See [How contracts report](#how-contracts-report). |
| `allowed-protocols` | `[]` | Project protocols, as [selector tables](advanced.md#selector-tables) (`{ subclasses-of = ["typing.Protocol"], names = ["*Host"] }`) or class patterns (their subclasses included): a write through a value typed with one that declares the attribute, itself or through its protocol bases, is allowed. See [How contracts report](#how-contracts-report). |

### More target forms

```toml
[[tool.heki.write-owners]]
name = "generation-store"
targets = ["pkg.model.DataModel.fields", "DataType.data_types", 'DataModelFieldBase.extras["init"]']
allowed-writers = ["pkg.parser.generation.*", "Store.*", "DataModel.copy_deep", { methods = "__deepcopy__" }]
message = "use GenerationStore.set_fields() instead"
```

- `pkg.model.DataModel.fields` is one attribute of one class, and `DataType.data_types` the
  attribute of every project class named `DataType`.
- `DataModelFieldBase.extras["init"]` is one entry of the container the attribute holds (below).
- In `allowed-writers`, `pkg.parser.generation.*` is the code of a package and its modules,
  `Store.*` the methods of every class named `Store`, `DataModel.copy_deep` one method, and
  `{ methods = "__deepcopy__" }` every method of that name.

A container entry (`Class.attr["key"]`):

- matches the writes of that constant key (a literal or a string constant), also by a store
  operation a call passes the key to (`set_extra(field, "init", v)` writing `field.extras[key]`
  or changing it in place, reported at the call), not a write of the whole container or with a
  computed key.
- is reported once, under the entry, when its container is a target too.
- in an effect boundary, makes a write of the container under a key heki cannot tell a report of
  its own ("under a key heki cannot tell"), unless the boundary allows the whole container.

### What `write-owners` reports

A write of a target is reported when the function it is judged in
([Where an access is judged](#where-an-access-is-judged)) is outside the allowed code. These
count as writes:

- an assignment, an augmented assignment, or a `del` of the attribute, and `setattr` or `delattr`
  with a constant name.
- a change in place of what the attribute holds (`order.tags.append(t)`,
  `order.meta["k"] = v`, `order.meta |= other`), also through a local alias, or by a function of
  the standard library that changes its argument (`random.shuffle(order.tags)`,
  `heapq.heappush(order.queue, t)`).
- a change that a helper with an unannotated parameter makes to the typed object its caller
  hands it, reported at the call (`set_status(order)` with `def set_status(x): x.status = "paid"`).
- a test's patch of the attribute (`monkeypatch.setattr(order, "status", v)`,
  `mock.patch.object(Order, "status")`, [Patch calls](#patch-calls)).
- an assignment or a `del` of a property, which writes what its setter or deleter stores
  (`account.balance = 5`, [Properties with a setter](#properties-with-a-setter)).
- a write through a value typed with a project protocol, which writes the attribute of the
  classes implementing it, and a write of a module's name (`pkg.api.run = f`,
  [below](#names-of-a-modules-namespace)).
- a write through a class object, which writes the class attribute (`Order.status = v`,
  `cls.status = v` in a class method, a value typed `type[Order]`, `type(order).status = v`).
- a change in place of a container that another attribute holds too. A class whose `__init__`
  binds an attribute to a parameter as passed (`self.abbrs = abbrs`) holds the container a
  construction hands it from a typed attribute (`AbbrProcessor(self.abbrs)`), so
  `self.abbrs[k] = v` in the processor writes `AbbrExtension.abbrs`, and the report names the
  attribute written through. Instances of one class share the container when a construction
  that may run more than once for one holder hands it (outside the holder's own `__init__`, or
  in a loop), or when the class hands its own attribute to its constructor. The class's own
  initialization, `own-receiver = "allow"`, and `fresh-objects` allow none of these changes. A
  change in the initialization of the object handing the container on, through its own `self`,
  comes before it hands it on and writes its own attribute alone.
- the value a `cached_property` keeps, for a target that names attributes by a wildcard
  ([below](#every-attribute-of-a-class)).

These are allowed without an entry:

- the class's own initialization through `self` (`__init__`, `__post_init__`, `__new__`,
  [How contracts report](#how-contracts-report)).
- a write to an object the same call chain has just constructed
  (`order = Order(1); order.status = "paid"`). `fresh-objects = "report"` reports it.
  [When an object counts as new](#when-an-object-counts-as-new) has the details.
- a write in a helper that only allowed code calls, private or not
  ([Where an access is judged](#where-an-access-is-judged)).

These are reported under `MUT205` by default (`unresolved = "unique"`):

- a write on an object of unknown class, such as an unannotated parameter no caller types, of a
  name no project class outside the targets' classes has, and a write of a name computed at run
  time (`setattr(order, name, v)`). `unresolved = "ignore"` leaves them out, and `"report"` also
  reports a write of a name other classes have ([below](#names-other-classes-have)).

An object that a call finds by its class has that class, also as an item of a list or a query
result: `session.get(Order, 1)`, `session.scalars(select(Order)).first()` and
`session.query(Order)` of SQLAlchemy and SQLModel, `Order.objects.get(id=1)` of Django, and a
function of the project that takes the class, `def load(cls: type[T], id: int) -> T`. A session
needs a class heki knows (`session: Session`). A statement of columns or of several classes gives
an object of unknown class. `with contextlib.closing(order) as o` gives `order`. For the calls of
another library, or of a function without such a signature, `return-type` in
[`[[tool.heki.ecosystem]]`](../configuration.md#ecosystem-knowledge-toolhekiecosystem) names the
argument.

A run without a report of the contract says that no function outside the allowed code assigns,
deletes, or changes in place a target, in the code heki reads, on an object whose class heki
knows, or on an object of unknown class when only the targets' classes have the name. With
`unresolved = "report"` it says the same for an object of any class. It says nothing about code
run from a string (`exec`), writes made by `operator` functions, `ctypes`, or an extension
module, and these:

These are not seen by default:

- a change in place of an item of a target that a property returns (`order.opts.append(1)` with
  `opts` returning `self.data["options"]`), which no setting reports. A property returning the
  target itself (`return self.data`) is followed.
- a container shared through the constructor a `@dataclass` generates, through an attribute bound
  to an entry of a parameter (`self.data = data[key]`), or handed on by a second construction
  (a processor handing its attribute on to a third class), which no setting reports.
- what a [setter or deleter](#properties-with-a-setter) writes when the property is assigned or
  deleted on an object of unknown class (`account.balance = 5` with `account` untyped, for the
  target `Account._balance`), which no setting reports. `account._balance = 5` there is `MUT205`.
- a store or deletion the class refuses, which raises and writes nothing: a field of a
  `NamedTuple`, of a class deriving from `namedtuple("Point", "x y")` with the names written
  out, or of a frozen dataclass (also through `setattr` and `delattr`), a field of a pydantic
  model given `Field(frozen=True)` (in the value or in `Annotated[...]`), and an annotated public
  field of a frozen pydantic model. A subclass that unfreezes the model, annotates the field
  again without `frozen=True` or defines `__setattr__` makes it a write again, and so does an
  annotation the class body runs on some paths only (`if flag:`), another statement of the body
  that binds the field (`number = Field(0)` after it), a second `class` statement of the same name
  (`if TYPE_CHECKING:`), a `model_config` replaced after the class body or changed in place
  (`Settings.model_config["frozen"] = False`), also by a function given the configuration, or a
  subclass of the `NamedTuple` whose body binds the field to a value (`value = 0`). A
  configuration kept in a container or an attribute counts as changed, as heki does not follow it
  there. `object.__setattr__`, a `cached_property` and a change in place of what the field holds
  (also by `+=`) are writes.

### Removed keys

A configuration that sets one of these keys is an error (exit code 2), and the error says what
to write instead. [Migrating contracts](migrating.md) lists them with every other
removed form and key.

- In place of `exempt-methods` (also of `read-owners` and `call-owners`), list the methods in
  `allowed-writers` (`allowed-readers`, `allowed-callers`). A function table
  `{ methods = "__deepcopy__" }` names every method of that name, and a module-level function is
  listed by its qualified name.
- `protocol-subclasses` is gone because an `allowed-protocols` entry always takes in the
  subclasses of the protocols it matches. A [selector table](advanced.md#selector-tables) leaves
  classes out with `exclude`.
- `allowed-writers-marked-by`, `allowed-writers-decorated-by`, `forbid-cached-property-on`,
  `unlisted-dict-keys`, `unlisted-attributes`, and `universe` become checks in a
  [project test](project-checks.md). The attributes and `__dict__` keys a function writes are in
  the `writes.attrs` of its record from `heki inspect --project`. A test that imports the classes
  reads what each class and its subclasses declare (`__annotations__`, `vars(cls)`), a
  `functools.cached_property` or the cached property decorator the project uses among them.
  A target over [every attribute of a class](#every-attribute-of-a-class) reports the writes of
  the cached properties and `__dict__` keys no contract lists without a test.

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

[[tool.heki.write-owners]]
targets = ["pkg.state._REGISTRY"]
guarded-by = "pkg.state._LOCK"
```

- A `Class.attr` lock is the lock of the object the write goes through: `self._entries` needs
  `self._lock`, and `cache._entries` needs `cache._lock`. A lock of another object does not
  count, and neither does another lock of the same object. Where the entry names `App.lock`, the
  `lock` of a `Cache` does not count either, unless one of the two classes derives from the other.
- heki tells the object by where the function read it: a parameter, a local, a loop variable, a
  module global, an attribute of one of these (`self.cache`), or a second name for it. After
  `with cache._lock: cache = other`, the name holds another object, and an attribute the
  function stores in may do so too. A property holds one object when its getter returns an
  attribute of `self`, or when it is a `cached_property`. Any other property may give another
  object at each read, so bind it to a local once (`cache = app.cache`).
- An attribute the contract names is taken for a lock where heki does not know its type
  (`self._lock = lock or threading.Lock()`).
- A write holds the lock when it is made inside `with self._lock:`, after `self._lock.acquire()`
  until the `release()`, under a helper that returns holding it, or under a
  `threading.Condition` made on it (`self._cond = threading.Condition(self._lock)`). Nested locks
  hold each. A `guarded-by` naming such a condition names the lock it is made on: `with
  self._lock:` holds it too.
- An `acquire()` that may return without the lock (`blocking=False`, or a timeout) holds it only
  where a test found its result true: inside `if self._lock.acquire(timeout=1):`, or after
  `if not self._lock.acquire(timeout=1): return`. `is True`, `== True`, `is False` and
  `== False` test it as well. A write after `self._lock.acquire(timeout=1)` whose result nothing
  tests is reported.
- A lock that is a global of a project module (`pkg.state._LOCK`) is held by a write through any object, a typed parameter too
  (`def reset(cache: Cache)` writing `cache._entries` inside `with _LOCK:`).
- A private helper's write holds the lock when the call reaching it holds it, up the helpers the
  write comes through (`with cache._lock: _fill(cache)`, and `self._evict(self._entries)`
  inside `with self._lock:`), or when every project call of the helper holds it (two calls up). A
  public function, and a function handed on as a value, have callers heki does not see: they
  hold the lock themselves. After the helper releases a lock it does not take itself, no lock
  its callers hold on the object counts.
- With `<tests>` in the allowed list, a lock a test holds is not held for the code it calls: a
  private helper is judged by its other calls, or as a function without callers.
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
  `__enter__`, a lock taken through a helper whose call heki sees only as a call, a lock a method
  returns (`with cache.write_lock():`), a receiver heki cannot tie to the lock's object (one of
  two objects, `cache = a if first else b`), a chain of more than two
  private helpers, a generator returned through two plain functions or relayed by another
  generator (`return relay(self._count())`) before the call holding the lock.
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
- The targets name whole attributes. One entry (`Cache._entries["key"]`), also in `exclude` or as
  the `key` of an attribute table, is a configuration error.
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

## Every attribute of a class

A wildcard names the attributes a class has and those code adds to it later:

```toml
[[tool.heki.write-owners]]
name = "graph"
targets = [{ classes = { subclasses-of = ["pkg.graph.Node"] }, attributes = "*", exclude = ["pkg.graph.Node.label"] }]
allowed-writers = ["pkg.graph.Store.*"]
unresolved = "report"
```

- A `cached_property` stores the value its getter returns in the instance's `__dict__`, so its
  getter writes the attribute of that name. The report is at the definition of the property. To
  allow it, name the property in the target's `exclude`, or its getter in `allowed-writers`
  (`pkg.graph.Node.*` allows those of the class, as its other methods). The getters of
  `functools`, Django, Werkzeug and every other decorator named `cached_property` count, also
  under another name in the module (`from functools import cached_property as kept`). The getter
  is judged by itself, private or not, and is allowed when only allowed code reads the property.
  A target that writes the name out (`pkg.graph.Node.order`) does not count it: such a contract is
  about who replaces or drops the value. Neither does one with `guarded-by`, for which
  `heki inspect --contracts` still counts the property as a place it checks. heki does not see a
  read through `hasattr` or `object.__getattribute__`, an `abstractmethod` imported under another
  name, or that a class has no place for the value (`__slots__ = ()`), and of two definitions in
  the branches of a condition it reports the first.
- With `unresolved = "report"`, a constant key written in the `__dict__` of an object of unknown
  class (`node.__dict__["cache"] = v`, `vars(node)["cache"] = v`, `node.__dict__.update(cache=v)`,
  `del node.__dict__["cache"]`) is `MUT205` when the wildcard matches the key, also when no class
  has an attribute of that name. To allow it, name the function in `allowed-writers`, or the key in
  the target's `exclude` as an attribute of a class the target selects (`pkg.graph.Node.cache`):
  that says which class has it. An assignment of such a name (`node.cache = v`) is not reported:
  it is what any object gets ([below](#globs-on-objects-of-unknown-class)).
- What a class statement binds is a definition, no write: a subclass that defines a method, a
  property or a class attribute of the same name is not reported.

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
class defines is a method like the others, so the stores in its body are judged in it.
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

A property is no attribute. A change in place of what a property returns is a write of
the attribute its getter returns (`self.kids.append(n)` where `kids` returns `self.children`
writes `children`, and the report names `children`), also when a helper that never sees the
class makes it. A getter returning an entry under a constant key of the container an
attribute holds (`return self.data["options"]`) hands out that entry: `order.options.append(1)`
writes `data` inside an item, as `order.data["options"].append(1)` does, and matches a
`Class.data["options"]` target. The getters are those the writing code may run: a subclass in a
test module that overrides the property changes nothing for production code. When heki cannot
tell what the getter returns (an abstract getter, a generator property whose objects a helper
changes in a loop), the change is a write it cannot tie to an
attribute, which no table reports as a write of the property. Other rules that judge properties, such as `MUT120`,
still see the change as one of the property. A write on `self` in a method of a class is a
write of that class's attribute, also where a caller reaches the method through a parameter
typed with a union of project classes or a constrained type variable and hands it an instance
of a base class.

With `unresolved = "report"`, `MUT205` reports:

- an attribute named like a target, written on an object of unknown class (for a glob target, a
  name its classes have, [below](#globs-on-objects-of-unknown-class), or any constant key of the
  object's `__dict__`, [above](#every-attribute-of-a-class)).
- a computed attribute name (`setattr(obj, name, v)`, `obj.__dict__[name] = v`,
  `obj.__dict__.update(other)`, `vars(obj) |= other`, `obj.__dict__.clear()`) written on an
  instance of a target class, on the class itself with `setattr` or `delattr`
  (`setattr(Order, name, v)`), or on an object of unknown class, where it may be any target
  naming an attribute of some class (writing an attribute stores no item, so no `Class[*]`
  target, and a target whose classes match no class is no object's). A name built with constant
  text at its start or end (`f"visit_{op}"`) is one only of the targets whose name may start and
  end that way, and a name taken from `inspect.getmembers(obj, inspect.isfunction)` (or
  `ismethod`, `isbuiltin`) and written back on `obj` only of the targets that may hold a
  function; an annotation on the attribute (`self.results: list[str] = []`) is what removes the
  report.
  `update` with keywords or a constant mapping, and `|=` with a constant mapping, write the names
  they give instead (`MUT201`).
- a name computed at run time written in a project module's namespace (`vars(api).clear()`,
  `api.__dict__.update(other)`, `setattr(api, name, v)`), where it may be any target naming a
  name of that module.

### Properties with a setter

An assignment of a property runs its setter. A contract that allows the setter therefore judges
the code that assigns: with `targets = ["Account._balance"]`, it writes what the setter's body
stores, deletes, or changes in place on `self`.

```python
class Account:
    @property
    def balance(self) -> int:
        return self._balance

    @balance.setter
    def balance(self, value: int) -> None:
        self._balance = value


def refund(account: Account) -> None:
    account.balance = 0  # MUT201 when `refund` is no allowed writer of `Account._balance`
```

`account.balance += 1`, `setattr(account, "balance", 0)`, and an assignment on an instance of a
subclass count the same way, and `del account.balance` writes what the deleter stores. The report
names the attribute and the setter: ``(by attribute, through the setter of `Account.balance`)``.
Where the setter is the project's public way to write the attribute, name the modules that assign
it in `allowed-writers`, or offer a method (`account.refund()`), whose write stays its own.

- A setter that is no allowed writer is reported in its own body, once, and the assignments are
  not. The body writes the attribute of the class that defines the setter, so for a target on a
  subclass that inherits it (`Savings._balance`) the assignments are reported.
- A target that names the property (`Account.balance`) judges its assignments by that name, with
  one report each.
- A contract with `guarded-by` asks the setter's body whether the lock is held, not the code that
  assigns.
- An entry the setter writes keeps its key (`self._data["limit"] = value`). For a key the setter
  computes, a boundary with an entry target reports that it cannot tell the key.
- A setter that changes a container in place changes the one the object holds: an assignment on
  `copy.copy(account)` changes the list the original shares, and counts.
- Only what the setter's body does itself counts. A store in a method or a helper function the
  setter calls, in another property it assigns, or in a property made with `property(get, set)`
  is judged where it is made. A setter that is an `async def` or has a `yield` writes nothing: an
  assignment does not run its body. An assignment in a helper that does not see the class
  (`def reset(x): x.balance = 0`) is a write of the property alone, and the setter is the one of
  the class heki knows the object by, not of a subclass overriding it.

## `read-owners`

```toml
[[tool.heki.read-owners]]
name = "reference-children"
targets = ["pkg.reference.Reference.children"]
allowed-readers = ["*GenerationIndex*", "*GenerationStore*", { methods = "__deepcopy__" }]
message = "read children through GenerationIndex instead"
unresolved = "report"
```

The read side of `write-owners`. [What `read-owners` reports](#what-read-owners-reports) lists
the reads it counts.

A read, or a call (`call-owners`, and an effect boundary's `forbid-reads`, `forbid-calls`, and
`allow-calls`), through a value typed with a project protocol that declares the member is
judged by the protocol, the type the code uses it through: `def f(h: Host): h._m` reads
`Host._m`, and a private method of an implementation called through the protocol keeps what it
reads and calls. It is also an access of a target `C.m` when heki lists the project classes
implementing the protocol, there is at least one, and every one of them is `C` or a subclass of
`C`: with `Impl` the one class implementing `Host`, `h._m` reads `Impl._m`. For code outside
test modules, the classes of test modules do not count: a `FakeHost` in `tests/` changes nothing
for production code. Code in a test module may hold any of them, so there both count. A call through the
protocol also needs every method it may run to be a target, as a call through a base class
does. A protocol that a class outside the target's family implements too gives no report, as a
value typed with a base class of the family gives none, and neither does a protocol no project
class implements. A call is still one of the declaration then: with no class implementing
`Host`, `h._helper()` calls `Host._helper`, so a target or a `forbid-calls` entry naming it
reports the call. What the call does is unknown, so no effect follows from it, and a boundary
with `unresolved = "report"` also reports it as a call heki cannot resolve. A protocol whose
implementations heki cannot list (more than eight) leaves the
access to `unresolved = "report"` (`MUT206`, `MUT207`). An access matching `Impl._m` and a
`Host._m` target of the same contract is one report, named by the target configured first, and
`allow-calls` naming every method a call through the protocol may run allows it, as naming
the declaration does. A static or class method the protocol declares, called through such a
value (`h.build()`), is judged the same way as an instance method: the receiver tells the
protocol. A write through such a value still writes the implementations'
attribute. `allowed-protocols` allows the reads, calls, and writes through the protocols it
names, also through a class object typed `type[P]` of such a protocol, `type(h)` of a value
typed with it included (see [How contracts report](#how-contracts-report)).

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first target | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `targets` | `[]` | `Class.attr` attributes, or `Class.attr["key"]` for the reads of one entry of the mapping an attribute holds ([below](#reads-of-one-entry)). The items of a class (`Class[*]`) are a write target only, and a configuration error here. An entry can also name the names of a module's namespace (`pkg.api.LIMIT`, [below](#names-of-a-modules-namespace)) and attributes of modules outside the project ([below](#symbols-outside-the-project)). [Attribute tables](advanced.md#attribute-tables) are taken as for `write-owners`. |
| `allowed-readers` | `[]` | Functions allowed to read the targets. With `guarded-by`, the functions that may read without the lock: an empty list then allows every read that holds it. |
| `guarded-by` | none | The thread lock every read of the targets holds, named as in `write-owners`. A read holding it is allowed, and `allowed-readers` names the functions that may read without it. See [Reads under a lock](#reads-under-a-lock). |
| `forbidden-readers` | `[]` | When set, only reads by these functions are reported. |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unresolved` | `"unique"` | `"unique"`, `"ignore"`, or `"report"`: whether the reads of a target's attribute name on an object of unknown class are reported under [`MUT206`](../rules/unresolved-guarded-read.md). `"unique"` reports a read of a name another project class has too, or one no class of the targets has, only where a caller binds the object to an instance of a target's class ([below](#names-other-classes-have)). `"ignore"` reports none of them. A target ending in a glob (`Context._*`) matches only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |

Keys most tables leave at their defaults ([Advanced keys](advanced.md#keys-of-each-kind)):

| Key | Default | Meaning |
| --- | ------- | ------- |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-readers`, and `allowed-protocols` that allowed no read. See [Unused allowances](governance.md#unused-allowances). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`, as in `write-owners`. |
| `own-receiver` | `"report"` | `"report"` or `"allow"`, as in `write-owners`. |
| `allowed-protocols` | `[]` | As in `write-owners`, for a read or a call through the protocol. |

### What `read-owners` reports

A read of a target is reported when the function it is judged in
([Where an access is judged](#where-an-access-is-judged)) is outside the allowed code. These
count as reads:

- an attribute load (`ref.children`), a read through a local alias, `getattr` or `hasattr` with a
  constant name, `ref.__dict__["children"]`, and a call of an `operator.attrgetter` object made
  with constant names (`attrgetter("children")(ref)`, a module constant holding one,
  `sorted(refs, key=attrgetter("children"))`).
- a read through a class object, which reads the class attribute (`Reference.children`,
  `cls.children`, a value typed `type[Reference]`), and a read through a value typed with a
  project protocol (above).
- for a name of a module's namespace, `pkg.api.LIMIT`, `from pkg.api import LIMIT`, and each
  later load of the name the import binds ([below](#names-of-a-modules-namespace)).

These are allowed without an entry:

- the class's own initialization through `self`, as for `write-owners`.
- a read in a helper that only allowed code calls, private or not.

A read through a parameter without a project-class annotation is reported under `MUT206` by
default (`unresolved = "unique"`, [below](#names-other-classes-have)), unless every caller binds
the parameter to an instance of a project class outside the targets' classes.
`unresolved = "ignore"` leaves it out.

A run without a report of the contract says the same of the reads, by the same rules of the
class: no function outside the allowed code reads a target where heki knows the object's class
or only the targets' classes have the name, or on any object with `unresolved = "report"`. A read
by a name computed at run time (`getattr(obj, name)`) is outside it, with these:

These are not seen by default:

- a name loaded only to be called (`api.run()`). That is a call, which `call-owners` judges.
- for an entry target, the key a caller hands to a helper that looks it up
  (`def look(order, key): return order.meta[key]`): the read in the helper may read any key,
  whatever constants its callers pass.

### Reads of one entry

```toml
[[tool.heki.read-owners]]
name = "discount"
targets = ['shop.model.Order.meta["discount"]']
allowed-readers = ["shop.pricing.*"]
```

`Class.attr["key"]` names the reads of one constant key of the mapping the attribute holds:

```python
order.meta["discount"]          # reported
order.meta.get("discount", 0)   # reported
"discount" in order.meta        # reported
order.meta["currency"]          # another key: not reported
order.meta["discount"] = 5      # a write: not reported
if order.meta: ...              # whether there is any entry: not reported
order.meta[name]                # reported: it may read any key
dict(order.meta)                # reported: it may read any key
```

A read that may read any key says so in its message. Each load of the attribute is judged by
itself, by what the function does with the value it gives ([`MUT203`](../rules/read-owner-violation.md)
lists the uses). In an [attribute table](advanced.md#attribute-tables), `key` names the entry of
every member the table selects, and an `exclude` entry with a key leaves out the reads of that
key alone. A contract with [`guarded-by`](#reads-under-a-lock) takes no key.

## `call-owners`

```toml
[[tool.heki.call-owners]]
name = "reference-mutators"
targets = ["DataType.replace_reference", "pkg.util.reset_cache", "FinalFacts"]
allowed-callers = ["pkg.parser.generation.*", { methods = "__deepcopy__" }]
message = "use a GenerationStore operation instead"
unresolved = "report"
```

The call side of `write-owners`.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first target | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `targets` | `[]` | Functions, methods, or classes. A `Class.method` target covers the method's overrides in subclasses. A `Class.*` target names the class too, so it covers constructing the class, where the selector table `{ classes = "pkg.Class" }` names its methods only. A class target means constructing the class or a subclass, also by raising it (`raise Error`, and the cause of `raise ... from Error`, which Python calls with no arguments), through a `functools.partial` object holding it, and through a library method building an instance of its receiver's class (a pydantic model's `model_construct`, `model_validate` and `parse_obj` of a dict, `model_validate_json`, `model_validate_strings`, `model_copy`, `parse_raw` and `parse_file`). Building a pydantic model is a call of its class and not of its validators: a validator named as a target is called by the code that names it (`User._check(value)`). A target read as a module and a name (`pkg.Kind`, `pkg.*`) also names the names the module imports, read or called through the module object (`pkg.Kind.A`, below). An entry can also name functions and classes outside the project ([below](#symbols-outside-the-project)). A selector table, as `allowed-callers` takes it, makes each function and class it selects a target (below). |
| `allowed-callers` | `[]` | Functions allowed to call the targets. |
| `forbidden-callers` | `[]` | When set, only calls by these functions are reported. |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unresolved` | `"unique"` | `"unique"`, `"ignore"`, or `"report"`: whether the calls of a method named like a target (its last name) on an object of unknown class are reported under [`MUT207`](../rules/unresolved-guarded-call.md). `"unique"` reports a call of a name another project class has too, or of a target that is no method of a project class (a function, a method outside the project), only where a caller binds the receiver to an instance of a target's class ([below](#names-other-classes-have)). `"ignore"` reports none of them. A target ending in a glob matches only the names a class it names, or a project subclass, has from project code ([below](#globs-on-objects-of-unknown-class)). |

Keys most tables leave at their defaults ([Advanced keys](advanced.md#keys-of-each-kind)):

| Key | Default | Meaning |
| --- | ------- | ------- |
| `subclasses` | `true` | `false`: a class target means constructing exactly the class, not a subclass (an exception class whose subclasses anyone may raise). `Class.method` targets keep covering overrides. |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-callers`, and `allowed-protocols` that allowed no call. See [Unused allowances](governance.md#unused-allowances). |
| `references` | `"ignore"` | `"ignore"`, `"calls"`, `"calls-and-bases"`, or `"all"`: whether a reference handing a target on to be called later counts as a call of it (`[decide]`, `return decide`, `partial(decide)`, `field(default_factory=Rule)`, `obj.callback = self.decide`), with `"calls-and-bases"` a class statement naming a class target among its bases too (`class Derived(Base)`), and with `"all"` every other use of a target's value as well (`Keys.of(...)`, `Code.OK`, `isinstance(x, Keys)`, `case Keys():`, `tuple[Keys, int]`). |
| `attribution` | `"call-graph"` | `"call-graph"` or `"lexical"`, as in `write-owners`. |
| `own-receiver` | `"report"` | `"report"` or `"allow"`, as in `write-owners`. |
| `targets-call-each-other` | `"allow"` | `"allow"` or `"report"`: whether a target may call the other targets of the contract. `"report"` judges each target like the one target of a contract with the same keys, so one contract listing independent targets reports what one contract per target reports for every call whose candidates all belong to one target. A call that may reach several targets (`obj.reset()` on `obj: Base` with `A.reset` and `B.reset` listed) is judged once for each target it may reach, with only that target guarded, and is reported when any of those judgements reports it. No contract of one target judges that call whole. |
| `allowed-protocols` | `[]` | As in `write-owners`, for a read or a call through the protocol. |

### What `call-owners` reports

A call of a target is reported when the function it is judged in
([Where an access is judged](#where-an-access-is-judged)) is outside the allowed code. These
count as calls:

- a call of the function or method, and of an override in a subclass when the target is
  `Class.method`.
- constructing a class target or a subclass, also by raising it (`raise Error`), through a
  `functools.partial` object holding it, and through a class method of a pydantic model that
  builds one (`model_validate`, `model_validate_json`).
- a call through a bound-method alias (`replace = dt.replace_reference`) or `getattr` with a
  constant name.
- a call of a function outside the project, named by its full name
  (`sqlite3.Connection.commit`, [below](#symbols-outside-the-project)), whatever the object was
  opened on (`sqlite3.connect(":memory:").commit()`).

A call is reported only when every function it may run (each candidate in the class hierarchy)
is a target, so `text.replace(...)` on a `str` is never a call of `DataType.replace_reference`. A
call in a helper that only allowed code calls, private or not, is allowed.

A run without a report of the contract says that no function outside the allowed code calls a
target where heki knows what the call runs, or on an object of unknown class when only the
targets' classes have the method, or on any object with `unresolved = "report"`. A call by a
name computed at run time (`getattr(obj, name)()`) is outside it, with these:

These are not seen by default:

- a target handed on to be called later (`[decide]`, `callback=decide`,
  `field(default_factory=Rule)`). `references = "calls"` counts them.
- a class statement naming a class target among its bases (`references = "calls-and-bases"`), and
  any other use of a target's value, such as `isinstance(x, Keys)` (`references = "all"`).
- a call on an object of unknown class of a name another project class has too, unless a caller
  binds the receiver to an instance of a target's class. `unresolved = "report"` reports it under
  `MUT207`, which reports the other calls on an object of unknown class by default
  (`unresolved = "unique"`, [below](#names-other-classes-have)).
- the values a call passes. A [project test](project-checks.md) checks them.

### Selector tables as targets

A `targets` entry may also be a selector table, as `allowed-callers` takes it. Each function and
class the table selects is a target by itself (a class means constructing it, as a class target
does), named by its dotted name in reports and baselines. A method does not bring the overrides
the table leaves out (by `exclude` or `modules`), and a call through a base class is a call of the
targets only when each method it may run is selected. With
`unresolved = "report"`, a call on an object of unknown class is reported when its name is one of
the methods the table selects.

### Targets and references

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
- A target names a callee, with no argument list. A target with one (`DataType(is_dict=True)`,
  `*(stacklevel>2)`) or on any receiver (`<any>.split("#")`) is a configuration error, which
  lists each such entry. Check the values a call passes in a [project test](project-checks.md).
  The `calls` of the records `heki inspect --project` writes give the place of each call to read
  with `ast`, and a test over every call of the code (`ast.walk`) finds the calls of any callee.
- A target read as a module and a name (`pkg.Kind`, the module `pkg` and its name `Kind`) also
  names what that module binds the name to from other modules (`from pkg.enums import Kind` in
  `pkg`), read or called through the module object, judged at the access, not at the definition
  the name resolves to: `targets = ["pkg.Kind"]` with `references = "all"` reports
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
- With `references = "all"`, everything `"calls-and-bases"` counts is reported as before, and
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
below it, and a [table of module names](advanced.md#tables-of-module-names),
`{ modules = ["pkg.*"], names = ["REGISTRY"] }`, names one name in each module of a glob.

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
  forbidden functions, `attribution`, and the reports of private helpers at their callers.
  `own-receiver` and `fresh-objects` allow none of these accesses.
- A target naming no name the analyzed modules bind is an unmatched entry
  ([Entries that match nothing](governance.md#entries-that-match-nothing)).

## Patch calls

A call that replaces an attribute or an item for a test writes what it replaces, as the
assignment it stands for does, for `write-owners` and an effect boundary's `forbid-writes`:

```python
def test_run(monkeypatch, mocker):
    monkeypatch.setattr(api, "run", fake)           # writes pkg.api.run
    monkeypatch.setattr("pkg.api.run", fake)        # the same
    mocker.patch.object(api.Client, "send")         # writes pkg.api.Client.send
    monkeypatch.setitem(sys.modules, "pkg.api", m)  # writes sys.modules["pkg.api"]
    monkeypatch.setenv("DEBUG", "1")                # writes os.environ["DEBUG"]


@mock.patch("pkg.api.run")                          # writes pkg.api.run in test_other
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
  has no known receiver and writes nothing. A parameter annotated `Any` or `object`
  (`mocker: Any`, `monkeypatch: Any`) is typed as an unannotated one, where pytest's lookup gives
  it this fixture and none of the project.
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
  last name names the members it matches (`sys._*`). A dotted suffix (`_getframe`), a leading glob
  (`*._getframe`), or a module part names project code only. A leading glob names project
  definitions by their qualified names (`*.split` names `pkg.refs.split` and
  `pkg.refs.Cutter.split`).
- A `call-owners` target that starts with a module outside the project (`resource.*`, a module of
  the standard library or one an analyzed `.py` file imports) names the members of that module
  only. A method `Planner.resource` is none, nor is a function `resource` or what is nested in it:
  name them as `Planner.resource` or `resource`. When the project has a class or a top-level
  module of the name, the target names its code too. The `producers` of `readonly-returns` and the
  `invalidators` of `invalidation` are read the same way: `json.*` is no method `Response.json`.
- A library class an import gives more than one name is one class under each of them: the name
  its package exports and that of the module defining it. `json.decoder.JSONDecoder.decode` also
  names the calls through `json.JSONDecoder`, `openpyxl.Workbook.s*` those on a parameter annotated
  `openpyxl.workbook.workbook.Workbook`, and the other way round. This holds for the targets of the
  owner contracts and for `forbid-calls`, `allow-calls`, `forbid-reads`, and `allow-reads`. A report
  names a target without a glob as written. A glob in the class name (`openpyxl.Work*.save`) matches
  the names as written only. Names of different objects stay apart: `typing.Mapping` is not
  `collections.abc.Mapping`. heki knows the names from the stubs it bundles, those of the standard
  library and of some packages. A class of a package with types of its own has the name heki's
  reports give it: a contract on the fixture `monkeypatch` names `pytest.MonkeyPatch`.
- The methods of pytest-mock's `mocker` are `pytest_mock.MockerFixture.patch`, `spy`, and `stub`.
  `mocker.patch.object`, `mocker.patch.dict`, and `mocker.patch.multiple` are methods of the
  object `patch` holds, `pytest_mock.MockerFixture._Patcher.object` and so on, so a contract on
  every patch call lists `"pytest_mock.MockerFixture.patch"`,
  `"pytest_mock.MockerFixture._Patcher.*"`, and `"pytest_mock.MockerFixture.spy"`, and for
  `unittest.mock`, `"unittest.mock.patch"` and `"unittest.mock.patch.*"`. The fixtures
  `class_mocker`, `module_mocker`, `package_mocker`, and `session_mocker` have the same class. As in
  [Patch calls](#patch-calls), a `mocker` that is unannotated or annotated `Any` has it where the project
  declares the `pytest-mock` distribution.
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
  `"calls-and-bases"` or `"all"`, a class statement naming a class outside the project among
  its bases, directly or through a project class, subclasses it, as for project targets.
- A library name the catalog knows as another name of a class is that class:
  `pytest.fail.Exception` is `_pytest.outcomes.Failed` (also `pytest.skip.Exception`,
  `pytest.xfail.Exception`, `pytest.exit.Exception`), so a target names the class, and
  `raise pytest.fail.Exception("x")` calls `_pytest.outcomes.Failed`.
- Only a call or a read heki resolves counts: a name of unknown origin, or an attribute read by
  name (`getattr(sys, name)`), is not reported. With `unresolved = "report"`, an `<external>`
  entry matches nothing on an object of unknown class. A written last name (`sys._getframe`)
  matches its name there, as any target's last name does. With `"unique"`, the default, a target
  outside the project matches nothing there: that no project class has the name says nothing of
  the classes of other libraries.
- The rest of the contract applies as for project targets: the allowed and forbidden functions,
  `attribution`, and the reports of private helpers at their callers. A
  class's own initialization and `own-receiver` allow none of these accesses: an outside symbol
  is no member of the class making them.

## Globs on objects of unknown class

With `unresolved = "report"`, a `write-owners`, `read-owners`, or `call-owners` target names the
writes, reads, or calls of its last name on objects of unknown class (`MUT205`, `MUT206`,
`MUT207`), and an effect boundary's entry its writes and reads (`EFF201`). A last name that is a
glob (`Context._*`) matches there only the names a class the target names, or a project subclass
of one, has from project code: the names the class or a project base declares (in its body or
its `__slots__`, set on its instances by its methods or its module, or stored on the class
object), and the names the code writes on objects typed with one of them. A class defined in
several `class` statements (under `if` and again under `else`) has the names of each. A name written on an object of unknown class gives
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
- A constant key written in the object's `__dict__` (`obj.__dict__["_zzz"] = 1`) is one of a
  `write-owners` glob that matches it, whatever names the classes have, unless `exclude` names it.
- A glob naming no holder (`_*` among the `call-owners` targets) matches the names of every
  project class. One naming only modules (`pkg.util.*`) or symbols outside the project matches
  none: no object of unknown class has them as members.
- A written-out last name (`Context._replace`) matches by name.

### Names other classes have

A name a target matches on an object of unknown class may also be the name of another project
class's member: `_entries` of a `Cache` target and of an `Index`, or `reset` of many classes. With
`unresolved = "report"`, such an access is reported whichever class the object is of. With
`unresolved = "unique"`, the default, it is reported only when no project class outside the
classes of the targets it matches has the name, counting the names the classes have as globs
count them above. The column Unresolved of
[`heki inspect --contracts`](governance.md#a-summary-of-the-contracts) also counts the accesses
that `"unique"` and `"ignore"` pass over, and `heki check` warns about a contract with
`"unique"` that passes accesses over and judges none
([Contracts a run does not check](governance.md#contracts-a-run-does-not-check)). In a table with a
[`{name}`](advanced.md#one-contract-for-each-package), the classes of the other packages are not
outside. An example of an access passed over:

```toml
[[tool.heki.read-owners]]
targets = ["app.cache.Cache._entries"]
allowed-readers = ["app.cache.Cache.*"]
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
- A target that no project class has, a member of a class outside the project
  (`sqlite3.Connection.commit`), a name of a module (`pkg.api.run`), or a function, matches only
  where a path of callers binds the object to an instance of a target's class: that no project
  class has the name says nothing of the classes of other libraries, so an untyped
  `session.commit()` is no call of `sqlite3.Connection.commit`. `"report"` matches it by name.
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
  - `scopes`, `exclude`, and `allow-calls` of an effect boundary, and the lists of code
    (`allowed-writers`, `allowed-readers`, `allowed-callers`, `forbidden-*`, and the
    `allowed-writers` of `invalidation`), name a function, class, or module and everything nested
    in it: `pkg.run.outer` covers `outer.<locals>.inner`, `pkg.run.Store` covers the class body,
    `Store.save`, and the functions nested in it, and `pkg.run.outer.*` adds nothing.
  - The `invalidators` of `invalidation` name the functions they match and no others.
  - `targets` name the function, method, or class they match. A nested function is a target only
    where an entry names it.

  So `outer.*` is needed only in `targets` and `invalidators`, for nested definitions.
- An entry naming a method, `Class.method` or `module.Class.method`, names that method only. A
  [function table](advanced.md#function-tables) names a method and its overrides in the project
  subclasses of a class, in any module: `{ subclasses-of = ["pkg.hooks.Base"], methods = "hook" }`
  names `hook` of `Base` and of every project subclass, also one written later, which a project
  using the configuration as a review wall should know. `{ decorated-with =
  ["pkg.registry.register"], methods = "run" }` names `run` of the classes a registry decorator
  marks, and of no subclass of theirs. In `scopes`, `exclude`, and the lists of code the table
  also selects the code nested in them.

  ```toml
  [[tool.heki.call-owners]]
  name = "hook"
  targets = ["pkg.store.Store.op"]
  allowed-callers = [{ subclasses-of = ["pkg.hooks.Base"], methods = "hook" }]
  ```
- An access counts as one by a forbidden function when the function that is reported, a private
  helper it hands the access through, or the function making the access is forbidden (with
  `attribution = "lexical"`, the function holding the access).
- `allowed-*` win wherever they apply on that path, as does the rule for
  functions that [only run inside allowed functions](#where-an-access-is-judged).
- A whole module is allowed with its name: in `allowed-writers`, `allowed-readers`, and
  `allowed-callers`, `module` names every function of the module and its body (`<module>`). An
  `import-boundaries` contract takes modules out in `exclude`, and
  [`per-file-ignores`](../configuration.md#rule-selection-toolhekilint) turns a rule off for files across every
  contract.

### Tests and walls

Test code is project code: a wall reports a test that writes, reads, or calls a target outside
the allowed functions, as it reports any other function. Choose one of two:

- Exempt the tests with `<tests>` in the allowed list. It names the code of the test modules:
  `test_*.py` and `*_test.py` files, `conftest.py` files, files under a `test/` or `tests/`
  directory, an app's `tests.py`, and the files the project's pytest settings name, wherever
  they are in the project.
- Leave them inside the wall, so a test must go through the owners' functions too.

```toml
[[tool.heki.write-owners]]
name = "schedule-writes"
targets = ["clinic.domain.models.Appointment.status"]
allowed-writers = ["clinic.domain.schedule.Schedule", "<tests>"]
```

```python
# tests/test_schedule.py, clinic/domain/test_rules.py, conftest.py: allowed
def test_cancel(appointment: Appointment) -> None:
    appointment.status = "cancelled"

# clinic/api/handlers.py: MUT201
def cancel(appointment: Appointment) -> None:
    appointment.status = "cancelled"
```

The entry allows what the tests and the helpers of the test modules do themselves, and nothing to
the rest of the project: the contract looks at the calls made outside the test modules only. A
function there that only tests call is judged as a function without callers, and one that a
handler calls too by the handler. With `unresolved = "unique"` or `"report"`, a function that is
handed on as a value, by a test too (`inspect.getsource(_store)`), is judged itself. Code written
for the tests outside the test modules, such as a helper in `clinic/testing.py` that sets a
status, is an entry of its own:
`allowed-writers = ["clinic.domain.schedule.Schedule", "clinic.testing", "<tests>"]`.

Only `<tests>` does this. An entry that names tests in another way (`"tests.*"`,
`"tests.test_schedule.test_cancel"`) makes them owners like any other, and a function outside the
test modules that only they call counts as one of theirs, so its access is not reported. Allow
the tests with `<tests>`.

A module pattern such as `"tests.*"` names a top-level `tests` package only, not
`clinic/tests/`, a `test_*.py` beside the code, or a `conftest.py` at the root. `<tests>` is an
entry of any list of functions, `forbidden-*` and the `exclude` of a
[function table](advanced.md#function-tables) included.

## `readonly-returns`

```toml
[[tool.heki.readonly-returns]]
name = "schema-graph"
producers = ["pkg.parser.SchemaGraphBuilder.schema"]
deep = true
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first producer | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `producers` | `[]` | Functions, methods, external symbols, or attributes (`Class.attr`) whose result every caller shares. One that starts with a module outside the project (`json.*`) names [the members of that module only](#symbols-outside-the-project). |
| `deep` | `false` | Protect the values below the result too: its attributes, items, and elements. |
| `message` | none | The help of every report of the contract, before the advice to change a copy. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |

### What `readonly-returns` reports

It reports a caller's change in place of the shared result, by an attribute store, an item store,
a mutating method, or an in-place operator (`|=`). It follows the result through aliases, through
every function that returns it or a part of it on some path, and through property getters, so
wrappers need no entry of their own.

These are not seen by default:

- a change of a value below the result, such as `load_box().items.append(x)`. `deep = true`
  protects them.

A change of the result of a `functools.lru_cache` or `functools.cache` function, also through an
import alias, is reported by [`MUT114`](../rules/cached-result-mutation.md) without a table. Some
of its reports are heuristic, which heki hides by default, and without a table it leaves out a
function that hands out a registry for its callers to fill. The rule page has the details. A table
that names the function adds the report of the contract. A cache decorator the project defines
itself needs a table that names the function.

## `invalidation`

```toml
[[tool.heki.invalidation]]
name = "graph-index"
targets = ["DataType.data_types", "DataModel.fields"]
invalidators = ["GenerationStore.note_changed_models", "GenerationStore.refresh_now"]
allowed-writers = ["pkg.parser.generation.*"]
message = "tell the store which models changed"
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first target | The contract's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `targets` | `[]` | `Class.attr` attributes whose writes must be announced. |
| `invalidators` | `[]` | Functions or methods whose call announces the change, also outside the project by full name (`importlib.invalidate_caches`). One that starts with a module outside the project names [the members of that module only](#symbols-outside-the-project). |
| `allowed-writers` | `[]` | Functions that may write the targets without the announcement: the owner's operations, which announce or batch the change themselves, and construction methods. |
| `message` | none | The help of every report of the contract. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |

Keys most tables leave at their defaults ([Advanced keys](advanced.md#keys-of-each-kind)):

| Key | Default | Meaning |
| --- | ------- | ------- |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-writers` that let no write go unannounced. See [Unused allowances](governance.md#unused-allowances). |

### What `invalidation` reports

It reports a function that changes a target and returns normally on a path that calls no
invalidator after the write. An invalidator call counts when it runs on every path from the write
to the function's normal return, in one of these ways:

- directly, or in each branch.
- behind a boolean flag the path sets after the write.
- through a helper that calls one on every path of its own.

An invalidator that is a method of the written object's class and changes only its own object
announces the change of the object it is called on. After `a.price = 1`, `b.refresh()` and
`Item.refresh(b)` announce nothing for `a`. Any other invalidator announces the change of every
object: a function, a class method, a method of another class, a method that changes a class
attribute, a variable of the module or an attribute of another object, a method that assigns a
property with a setter, and a method that calls anything but what changes a container (`clear`,
`pop`) or a plain builtin such as `id`.

These need no announcement:

- a path that ends by raising. Only normal returns count. A path through `except Exception`, a
  bare `except`, or `with contextlib.suppress(Exception)` that returns is one: a call between the
  write and the invalidator may raise into it, and the report names its line. A handler of other
  classes (`except ValueError`) is not followed.
- writes to objects that did not exist before the call, which are an initializer's own `self`
  (not the objects reached through its attributes) and objects the function constructs or
  copies.
- writes to objects the function gets from a call.
- a function whose every caller announces the change after calling it. With `<tests>` in
  `allowed-writers`, a test is no such caller: a function that only tests call must announce the
  change itself.

These are not seen:

- a write on an object of unknown class that no caller types, such as an unannotated parameter,
  and a write of a name computed at run time (`setattr(product, name, v)`).

A write is followed through local aliases (also in the scopes nested in the function),
container methods, `setattr` / `__dict__`, and helpers. A helper changing an argument it does
not type writes the field or instance its caller binds to it. At most 64 `invalidation`
contracts can be declared.

## Members only their owners use

Each owner kind judges one access: `write-owners` the writes and changes in place, `read-owners`
the reads, and `call-owners` the calls. Keeping a class's private members to the code that owns
it takes the three, and a [group](governance.md#named-groups) gives them the same lists:

```toml
[tool.heki.groups]
order-private = ["shop.domain.order.Order._[!_]*"]
domain = ["shop.domain.*"]

[[tool.heki.write-owners]]
targets = ["@order-private"]
allowed-writers = ["@domain"]

[[tool.heki.read-owners]]
targets = ["@order-private"]
allowed-readers = ["@domain"]

[[tool.heki.call-owners]]
targets = ["@order-private"]
allowed-callers = ["@domain"]
```

A function of `shop.web` that assigns `order._total`, calls `order._recalc()`, and reads
`order._total` gets one report from each table (`MUT201`, `MUT204`, `MUT203`). In `call-owners`
the glob names the methods it matches (`_recalc`), and the attributes it matches are no call
targets ([Attribute tables in call-owners](advanced.md#attribute-tables-in-call-owners)).
`<private>` in an `import-boundaries` table is about private modules, not members
([Private modules](imports.md#private-modules)).

## Where an access is judged

`write-owners`, `read-owners`, `call-owners`, and `invalidation` judge each access in one
function, and the report names that function. By default (`attribution = "call-graph"`), heki
takes the function from the project calls that lead to the access. `invalidation` always does.

- An access in a private helper (`_name`) that project code calls is judged at each call of the
  helper, up through private callers to the first function that is not private. The report is at
  that call and names the helper ("via `shop.core.store._set`"). A private function that no
  project code calls, or only its own recursion, is judged itself.
- A function is allowed when every path of project calls into it starts in an allowed function or
  in a class's own initialization. It needs no entry of its own.
- With `<tests>` in the list, the calls of the tests are not looked at: a function outside the
  test modules, a private helper too, is judged by its other callers, or itself without any
  ([Tests and walls](#tests-and-walls)).
- Any other function outside the allowed code is reported, at the access in its body or at its
  call of the private helper.
- A function an allowed list names is allowed whoever calls it, a private one too. With
  `allowed-writers = ["shop.domain.*"]`, an outside function that calls the private helper
  `shop.domain.order._touch` gets its writes done there, and is not reported. A `call-owners`
  table whose targets are the private helpers keeps outside code from calling them
  ([Members only their owners use](#members-only-their-owners-use)).

So `allowed-*` names the owners, and the helpers they call need no entry. With
`allowed-writers = ["shop.core.store.Store.*"]`:

```python
# shop/core/store.py
class Store:
    def pay(self, order: Order) -> None:
        _set(order, "paid")

    def refund(self, order: Order) -> None:
        set_status(order, "refunded")


def _set(order: Order, status: str) -> None:
    order.status = status  # judged at the call in Store.pay, which is allowed


def set_status(order: Order, status: str) -> None:
    order.status = status  # allowed while only Store.refund calls it


# shop/web/views.py
def cancel(order: Order) -> None:
    set_status(order, "cancelled")
```

Before `cancel` is written, nothing is reported. With `cancel`, code outside the owners calls
`set_status`, so the write in `set_status` is reported, in `shop/core/store.py`, a file the change
did not touch. The report names the caller ("called from `shop.web.views.cancel` (line 6), which
is not an owner", or the first two such callers and how many more) and lists the calls from where
each path of calls starts down to `set_status` as related locations, so
`heki check --touched shop/web/views.py` shows it. A call of `_set` in `cancel` would be reported
at that call. A `forbidden-*` list
judges the same function, so `forbidden-writers = ["shop.web.*"]` does not report `cancel`, whose
write is judged in `set_status`. An effect boundary takes no `attribution` and reports each
scope function that reaches what it forbids through calls of code outside its scopes
([What `effect-boundaries` reports](effects.md#what-effect-boundaries-reports)), so a boundary
with `scopes = ["shop.web.*"]` and `forbid-writes = ["shop.core.models.Order.status"]` reports
`cancel` ("via `shop.core.store.set_status`").

`attribution = "lexical"` judges each access in the function whose code holds it, whoever calls
that function. Each helper is then reported by itself, and an entry that allows a helper allows
every call of it. With `_set` and `set_status` in `allowed-writers`, `cancel` is not reported.

Under `"lexical"`, a lambda, comprehension, or generator expression is part of the function it is
written in, a class body's code (a class attribute's value, a decorator, a default argument) part
of the function running the class statement, and a nested `def` a function of its own. The code
of a class statement the module body runs (its bases, keywords, and body outside its methods) is
the class's, a nested class's included (`Outer.Inner`), so `allowed-callers = ["pkg.m.Cls"]`
allows it. Its decorators stay with the module body, as a function's do, and a class made in a
function stays that function's. One entry takes a function's decorators in: an `allowed-callers`
table with `decorated-with` allows the calls in the decorators of the functions it selects
(`@patch("shop.api.run")` beside the mark), not those in the decorators of a class. The
parameters of the function a lambda, comprehension, or generator expression reads are the
function's, wherever it runs. For `write-owners`, a call handing a typed object to a
helper that changes it without knowing its class is the caller's write. With
`unresolved = "report"`, the callers binding a parameter only tell its object's class, allowed
callers included. A class's own initialization stays allowed, a helper it passes `self` to
included when every path of project callers above the helper starts in such an initialization.
So do `fresh-objects` and the targets of a call contract calling each other.

## How contracts report

These hold for `write-owners`, `read-owners`, and `call-owners`:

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
  boundaries. Only the effect boundaries follow a loop, a comprehension, `yield from`, `await`
  and `async with`. Not followed: unpacking, `list(x)`, `in` on a class without `__contains__`,
  the reflected method of a comparison's right operand, operators, and f-strings.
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
  read through `flags: RuntimeFlags` stays reported. A write through the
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
  write of the target on every path and the `allowed-writers`), by fully qualified name:
  ``add entries through `Store`; allowed writers of `Registry.entries`, as examples only: `pkg.store.Store.add`. When none does what this code means, add a function where the contract allows it, or ask the contract's owner``.
  They show the API of the owner. One may mean something else than the reported code, such as `pay`
  for a refund. Private functions (`_name`) and special methods (`__init__`) are not named.
  JSON output gives them with their files as `allowed_examples` (`fqn`, `path`).

## When an object counts as new

`fresh-objects = "allow"`, the default of `write-owners` and `effect-boundaries`, allows a write
that constructs the object it writes. A write constructs the object when:

- the object was allocated in the same call chain: by calling its class, by `object.__new__`
  (`object.__new__(Node)`), by a copy, or by a project function returning a new object.
  Calling the class runs its `__init__`, which may keep the object (below).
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

An instance a class's constructor makes for each instance by calling a project class by name
without arguments (`self.reg = Registry()`, bound once on every path as for containers) is new
while the object holding it is, when its own construction runs only plain initializers (no
dataclass-generated initializer, which may call `__post_init__`, and no class decorator):
`h = Holder(); h.reg.entries.append(1)` constructs it. A change in place of what one of its
attributes holds constructs it only when its own constructor made that container (a class
attribute is every instance's). Keeping the holder, the instance, or a value read out of either,
or rebinding the attribute first, ends it.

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
parameter after such a store is decided at each call the same way:
`add_child(parent, child, register=False)` hands over a `child` nothing kept. An empty list,
dict, or set the call passes decides no truthiness test of a parameter the helper fills itself, or
hands before the write to a call that fills it or keeps it (`validate(child, errors)` before
`if errors:`). A call filling it only after the write leaves the test decided.

In an effect boundary, a write a reached function makes to the object one of its parameters
holds constructs that object when every call reaching the function hands it a new object that
nothing kept yet, as the same write in the caller would: `set_flag(copy.copy(node))` with
`def set_flag(node): node.flag = True`. A call handing it the scope function's input, or any
other object, is reported, at that call. A `write-owners` contract judges the same way the
writes it charges to the call: those of a private helper, and those of an entry the call names
(`reset(order, "options")` writing `order.data[key]`), whether or not the helper makes objects.

Storing the value of an attribute of a new object or of a parameter (in an attribute, a global,
an item, a builtin container by `append` and the like, also inside a display) outside the
function's own objects ends what a change in place of that attribute's value constructs, until the
attribute is rebound: `QUEUE.append(order.data)` before `order.data["k"] = 1` makes the write
reported, `QUEUE.append(order.name)` or `rows.append(order.data)` into a list the function made
does not. A helper handed the object rebinds it as well when it may rebind the attribute
(`reset(order)` doing `order.data = {}`).
