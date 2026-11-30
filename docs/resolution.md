# Call Resolution

This page lists how heki resolves a call or a value, and where resolution stops. [Scope and
Limitations](scope.md#how-a-call-is-resolved) summarizes it, and the assumptions resolution relies
on are in [Assumptions and Limits](assumptions.md).

## Resolution order

heki looks for the callee in this order.

1. local constructors and imports;
2. annotations;
3. attributes `__init__` or `__post_init__` assigns and globals the module body assigns, as the
   join of what every store of each binds;
4. the class hierarchy, up to eight overriding methods.

It also follows container item types (`list[Model]`), return annotations along the MRO,
`isinstance` narrowing, unions (up to eight classes an annotation declares, also through a type
alias, and up to three that different assignments join), and project `Protocol`s.

## Results of library calls

A call on what a builtin or standard-library call returns resolves too, so `text.strip().lower()`,
`shlex.split(line)[0].upper()`, and `datetime.now().date().isoformat()` are followed to the end.
The result types come from typeshed's stubs, read when heki is built, so a run needs no stubs. The
stubs of a few libraries are bundled the same way (`dateutil`, `docutils`, `jsonschema`,
`openpyxl`, `pexpect`, `reportlab`, `setuptools`, `six`, `tensorflow`), for the releases their
stubs describe (assumption [R10](assumptions.md#r10)), so `parser.isoparse(text).isoformat()` and
`load_workbook(path).copy_worksheet(sheet).title` resolve too. They give types only, never effects.

heki infers these.

- The result of a method or function (`str.strip` returns `str`, `shlex.split` a `list[str]`),
  with `Self` as the receiver's class and a type argument of a container (`deque[str].popleft`
  returns `str`).
- A standard-library attribute, property, or named-tuple field (`datetime.year`,
  `shutil.disk_usage(path).free`), and a method a base class declares (`bool.bit_length`, from
  `int`; `asyncio.Task.done`, from `asyncio.Future`).
- A module variable of the standard library as an instance of the class its stub annotation
  declares, followed once to that class's members (`sys.stdout.write(...)` calls
  `typing.TextIO.write`, `logging.root.getChild(...)` gives a `Logger`, `sys.modules[name]` a
  module) and, passed on as it is, to the catalog's tests of an argument's class
  (`logger.add(sys.stderr)`). This does not hold where the catalog lists the member under the
  variable's own name (`os.environ.copy`), which answers first, or where a project module stores
  the variable's name through a receiver of no class heki knows (`sys.stdout = Tee()`). A variable
  of either of two classes, or annotated with no class (`Final` alone), stays the object it names.
- `bytes[0]` as an `int`, a member of a project enumeration as an instance of it, and its `value`
  as the data type the enumeration mixes in (`class Version(str, Enum)`), or, without one, as the
  classes of the constants and displays its body binds the members to (`A = "3.12"`, `B = 1`),
  unless a class along its MRO binds `__new__`, `_missing_`, `value` or `_value_`.
- The subject of a `match` class pattern as that class inside the case.
- The items of a project class deriving from a container class with arguments (`class
  Imports(defaultdict[str, set[str]])`). A subscript, iteration, `get`, `items`, `values`, `keys`,
  `pop` and `setdefault` give the base's arguments, also on its project subclasses, unless a class
  of the family binds `__getitem__`, `__missing__` or `__iter__`, or the method called, in its body
  (a `def`, an assignment, an alias, a decorator's result) or after it, or a class decorator or
  `__init_subclass__` binds one on the class it is handed. A default that `*` unpacking may pass
  (`d.get(*arguments)`) leaves the result unknown. A method a standard-library class takes from a
  builtin type (`defaultdict.get` is `dict.get`) resolves on such a class as on the builtin type.

A method with several overloads gets the join of their results, and no result when one is `Any`,
`object`, or a type variable of the function itself, so `d.get(key).upper()` on a `dict` stays
unresolved, as does `json.loads(text).get(...)`. Apart from the nine libraries whose stubs are
bundled, nothing from a package outside the standard library is typed.

A call the stubs resolve is a call of a library function by name. The catalog answers for the
method of the declared class by its exact name (`typing.TextIO.write`), and a method it does not
list has no known effect, as any library call it does not list. The stubs give types and
parameters, never an effect. An instance of a project class keeps the project's own facts; only
library classes read the stubs, and the container base of a project class.

## Members inherited from the standard library

A member a project class inherits from a standard-library class deriving from a builtin container
(`OrderedDict`, `defaultdict`, `Counter`, and the other classes the container table lists as
deriving from `dict`, `list` or `set`) that the class declares itself (`OrderedDict.move_to_end`,
`OrderedDict.popitem`, `Counter.most_common`) resolves to the library method, through `self`, on
an instance, and through `super()`. Because a method the stubs resolve has no known effect, this
holds only while the library method cannot run project code. No class an instance may be (the
class, the project classes along its MRO, and its project subclasses) may bind a member the library
class's stubs declare, or any name starting with an underscore (`__missing__`, `__setitem__`,
`__init__`, a private helper the library calls such as `StackSummary._should_show_carets`), in its
body or after it. A class binding one of them keeps every such member unresolved, also one that
would not call it.

Other standard-library bases keep their own members unresolved on a project subclass. Their code
may call any method of the instance, the project's overrides included (`Thread.start` runs `run`,
`JSONEncoder.encode` runs `default`, `Handler.handle` runs `emit`, `UserDict.update` runs
`__setitem__`, `NodeVisitor.visit` runs a `visit_*` method by its computed name), and a resolved
call would drop what those overrides do. So do `deque`, which the stubs do not derive from a
builtin type, the bundled libraries' classes, and bases heki cannot read. A method the stubs give
the builtin type no result for (`dict.setdefault` on a `defaultdict` subclass) gives no type
there.

## Methods a call can run

Of the methods a call may run through the class hierarchy, a union, or a `Protocol`, heki follows
only those whose parameters can bind the call's arguments, as Python raises `TypeError` instead of
running the others. A call that unpacks with `*`, or with `**` a mapping heki does not build, keeps
every method its arguments might bind, and a call none of them can take keeps them all.

## Dynamic names

`setattr(obj, "fields", v)`, `delattr(obj, "fields")`, `getattr(obj, "fields")`,
`getattr(obj, "method")(...)`, and `obj.__dict__["fields"]` are followed when the name is a
constant. A constant is a literal, a module-level `Final` string (`KEY: Final = "_key"`), also when
imported, re-exported, or bound to another `Final` name, a module-level string bound once in its
module, or a class constant declared `ClassVar` or `Final` and bound once (`Model.KEY`,
`self.KEY`, `cls.KEY`).

These names are not followed.

- A module-level name without `Final` that another module rebinds or deletes, one bound in a loop,
  or one bound before a star import that may rebind it or on only some of the paths after it
  (`if flag: from m import *` / `else: KEY = "x"`).
- A class constant stored on its class or an instance outside the class body (`Model.KEY = "x"`;
  from another module, only one without `Final`).
- A class constant a subclass defines again, is given its own value (`Child.KEY = "x"`), or
  inherits first from another base it lists before the class (`class Child(Other, Model)`; read on
  that subclass, or on an instance or `cls` that may be one).
- A `Final` field of a dataclass or of a class a `dataclass_transform` builds read on an instance
  (`Keys("x").KEY` is `"x"`), or on a class object whose default a class with `slots=True` or
  built by a transform replaces.
- A computed name.

More on dynamic access.

- `setattr` and `object.__setattr__` are followed through a module-level name bound once to them
  (`_set = object.__setattr__`) and called on their module (`builtins.setattr`), and
  `getattr(obj, "fields")` is `obj.fields` itself, so changing what it returns changes the
  attribute's object.
- `vars(obj)` (the builtin, not a name shadowing it) is `obj.__dict__`. An entry stored, deleted,
  set by a container method, or updated in place (`vars(obj) |= other`, also on `obj.__dict__`)
  through either is a write of the attribute it names. Where reading it runs no code of the
  instance's classes, the namespace is a builtin `dict`, so its methods resolve
  (`obj.__dict__.get(KEY)` is no call heki cannot resolve). A class object's namespace is a
  read-only proxy and has no class.
- A name a loop takes from the keys of a `TypedDict` (`for name, value in td.items():
  setattr(obj, name, value)`, `for name in td`, `vars(obj).update(td)`) is one of the keys the
  class and its bases declare. A `TypedDict` passing a class keyword (`total=False`, `closed=`,
  `extra_items=`) or binding a method in its body, and a plain `dict`, may hold any key, so the
  name is computed.
- A write-owners contract sees a container change through what a method or a property returns
  when it returns the attribute itself on every `return` (`node.members().append(x)` with
  `return self.items`) and every class the object may be runs it. A `cached_property` hands out
  nothing, as what the instance keeps can be replaced.
- A `write-owners` contract with `unresolved = "report"` reports the writes heki cannot tie to a
  class ([`MUT205`](rules/unresolved-guarded-write.md)).
- A private helper hands its accesses to the callers heki sees. A helper some code also hands on
  as a value (a table, a class attribute, an argument) has callers heki does not see, so an owner
  contract with `unresolved = "report"` judges it as if it had no callers, and one without lets
  its callers decide.
- An effect boundary is silent where heki cannot see, such as a call it cannot resolve, or a write
  on an object of unknown class, in a scope's reach. With `unresolved = "report"` it reports them
  (`EFF201`).

## Objects without a known class

- Reads and writes through `Any` or unannotated parameters are not tied to a class, so contracts
  on that class do not see them. A contract with `unresolved = "report"` reports them by name,
  writes under [`MUT205`](rules/unresolved-guarded-write.md), reads under
  [`MUT206`](rules/unresolved-guarded-read.md), and method calls under
  [`MUT207`](rules/unresolved-guarded-call.md).
- A write in an unannotated helper is still found where a caller passes it an object of a known
  class. A read is not.

### Typed and untyped values

heki types these values.

- Builtin classes, the builtin exception and warning classes among them (`error: ValueError`; not
  `IOError` or `EnvironmentError`, and not a name the module or the function binds itself).
- What a standard library call the catalog types gives, by its declared return type
  (`importlib.util.module_from_spec(spec)` and `importlib.import_module(name)` are a
  `types.ModuleType`, though a custom loader's `create_module` may return another object and a
  module may put another object in `sys.modules`), or by the kind of path or URL it is passed
  (`os.path.abspath(path)`, `urllib.parse.urlparse(url)`).
- A module reached by a constant name (`importlib.import_module("m")`, also relative to a constant
  package or the module's own `__package__`; `__import__("a.b")`, the package `a`, or `a.b` with a
  non-empty `fromlist`; `sys.modules["m"]`; `getattr(m, "name")` on a module, what `m.name` gives),
  taken to be the module of that name (a custom loader, or a module putting another object in
  `sys.modules`, is not modelled).
- An annotation of a local that names an import of its own function (not a name the function
  binds more than once or otherwise).
- A call of a value declared `type[C]` wherever the value is held (a parameter, a local, or an
  attribute annotated in `__init__` or the class body, read in a subclass too).
- In a `finally` body, what the annotations say before the `try`.

heki does not type values declared `Any` or `types.ModuleType`, generics substituted through
unbounded `TypeVar`s (a bounded or constrained one gives its bound or constraints), names a module
binds to a type expression more than once or with type parameters (a type alias bound once names
its value), calls of a subscripted class other than a builtin or `collections` container
(`Box[int]()`), and calls of a `type[A | B]`.

### Tables, choices, and lambdas

A module-level table of functions (`HANDLERS = {"create": create}`) gives the value of a key a
string constant gives, and one of its values for any other key, only while no code changes it in
place. A change through a call it is handed to (`register(HANDLERS)`) is not seen. A table built
as `{**OTHER, "k": v}` from another table of the module, or as `MappingProxyType(<dict display or
table>)`, keeps the rows of what it spreads or wraps, and a `Mapping` annotation on the global
keeps the items the stored dict holds.

A local bound to one of several callables (`step = f if deep else obj.method`, `a or b`, an
assignment expression of them) is each of them, when heki resolves every one. Library classes and
unbound methods (`frozenset if a else set`, `frozenset.union if a else frozenset.intersection`)
and bound methods count.

The parameter of an unannotated lambda has the item class of the iterable a builtin hands it
(`sorted`, `min`, `max`, `list.sort` by `key`, `map`, `filter`), the first parameter type of a
`Callable` annotation of a function of the module, and the class of its default value where no use
of the lambda passes another value for the parameter (a lambda that is stored, returned, passed
on, or called with the argument keeps it unresolved).

Changing a dict, set, or list a global or an attribute holds in place joins what the change adds
to its items when heki types it (`append(x)` with `x: Field`, `extend` or `+=` of a list of known
items, `d[k] = v` with `v` of a known class), and leaves its items untyped otherwise. A change of
an item it holds (`d[k].append(x)`) is not seen.

### Functions a value holds

A function a value holds is known where the code that makes the value shows it.

- A field of a `NamedTuple`, a dataclass, or a class a `dataclass_transform` of the project builds
  through a decorator function, a base class, or a metaclass ([R8](assumptions.md#r8)) whose
  generated constructor the code calls, also through a table of such instances bound once.
- The function a factory returns when every `return` gives one, and the tuple of functions when
  every `return` gives the same tuple (unpacked or indexed by a constant).
- A class attribute bound to `functools.partial` of a function, read through the class or wrapped
  in `staticmethod`, and a module global bound to one, read by name, through an import, or on its
  module.

A field of a named tuple or a frozen stdlib dataclass holds that value while the instance lives. A
field of any other such class (a transform's frozen class among them, which nothing is known to
guard) holds it while no code of the project stores the field through a receiver of the class or
of unknown class.

Where the construction is not in view (a parameter, `self`), an instance of a private class holds
a known value in such a field, or in an attribute its `__init__` stores a parameter in on every
path. That value is what every construction of the project passes there, joined with what every
other store of the attribute binds through a receiver of the class or of a base (`self` in a
method or a closure, a parameter typed with the class in any module, a global, `setattr` or
`object.__setattr__` with a constant name), up to the candidate limit. `None`, also as one input
of a choice, adds nothing.

A class is private here ([R5](assumptions.md#r5)) when its name, or a module along its dotted
name, starts with an underscore, and so does every subclass's, when no public name of a public
module binds it by an import, a star import, or an assignment, and when the project's code uses
the class object, or a class object that may be one of the family (`cls` of a class method, the
class `__init_subclass__` is called for, `type(obj)`), only to call it, read its attributes,
compare or test it (`isinstance`, `issubclass`, `super`, the type of `typing.cast`), subclass it,
annotate with it, or decorate it with a decorator that builds it (`dataclass`, `total_ordering`, a
`dataclass_transform` of the project). A class object passed to a function, stored, returned, held
in a display or a parameter default, or given to another decorator may be constructed where heki
does not see it.

A value that is a parameter of the storing or constructing function (`def use(self, fn):
self.run = fn`) holds what every call of that function passes there, where heki sees every call.
That includes calls through private functions handing their own parameter on, by name (also
through a module alias, or a name bound to different functions on different paths), on a module,
on a class object (its own method), or on a receiver of a known class (every project
implementation; through `super()`, what the MRO of the class and of each subclass finds after the
class it is written in, unknown for a subclass whose MRO heki reads without that class). heki sees
every call ([R5](assumptions.md#r5)) of a private function or a method of a private class with no
public subclass, no dunder method, no decorator replacing it, no static or class method, every
definition of the name taking the same parameters, and no public name of a public module bound to
it or to a class whose MRO holds it, by an import, a star import, or an assignment.

The attribute stays unknown for a call passing a value of no named object, `*` or `**` unpacking,
a default other than `None` left, the function named other than as a call's callee
(`keep = store.use`, a list of handlers), a call or a load of a method of the name (a private
method by its mangled name) through a receiver of unknown class, `getattr` with a computed name or
an unpacked object or name, or a public function passing its own parameter.

It also stays unknown for a construction passing a value of no named object, `**` unpacking, a
copy replacing the field with such a value, `__init__` called again on an instance, a class along
the MRO with a `__new__`, a metaclass, or a `__setattr__`, a subclass with its own `__init__` that
does not store the parameter, a subclass binding the name to a method or a property, a base's
`__init__` storing its own parameter there through `super().__init__(...)`, or a store heki does
not read. Such a store binds a value of no named object, goes through a receiver of unknown class
or of a `Protocol`, uses a name heki cannot read, or goes through the instance's namespace
(`vars(obj)`, `obj.__dict__`).

A deletion in any module (`del obj.attr`, `delattr` or `object.__delattr__`, also under a computed
name or through a receiver of unknown class) leaves a read to find the class-level binding of the
name along the MRO, or raise. It joins that binding (a class, or a `staticmethod` of a function),
adds nothing where no class binds the name, and leaves the attribute unknown for any other binding
(a function, which an instance reads as a bound method), past a base outside the project, and
where a key of the namespace is removed.

A call through a value stays a call heki cannot resolve when it goes through one of these.

- A field of a dataclass with a `__post_init__`, of a class a metaclass builds, or of a
  transform's class with a field bound to a call (a field specifier heki does not read).
- A value of a public class handed in as a parameter (a view or a callback a caller passes).
- A plain `partial` attribute read on an instance (Python 3.14 binds the instance to it, older
  versions do not).
- A `partial` holding a positional argument, or a `partial` of a library function holding a
  keyword value that is no constant (the value may choose a catalog case, or be a callable the
  library calls).
- A global another module or a `global` statement binds to a value heki does not know.

A `partial` passes the keywords it holds, as the call written out does.

### Stores and their joins

The type of a module global or an instance attribute joins every store of it through a receiver
whose type heki knows. Such a receiver is `self`, an instance of the class (a parameter
`obj: Helper`, `cls()` in a class method, one the storing module keeps in its own attribute or
global, as in `self.base.client = ...`), or the module (also imported in a function, or through
`setattr` or `vars`). A store through a receiver without a known type (`def configure(obj):
obj.client = ...`, a parameter whose default is the module) is not joined, nor is one through a
`Protocol` value, so the join of the other stores may be wrong for values it stores. The same holds
for a receiver read from an attribute or a global of another module (`def swap(app: App):
app.state.client = ...`, where `App`'s module types `state`). A receiver kept in an attribute or a
global of the storing module has the type that module's stores give it, so when yet another module
stores an instance of another class there (`owner.base = Other()`), a store through it is not
joined into that class.

The items of a container an attribute or a global holds are those of the values its stores bind
(`self.clients = [httpx.Client()]`). What another function adds to the container
(`self.clients.append(client)`, `self.clients += [client]`) is not joined, so a loop over it takes
every item to be of the classes the stores give.

`__setstate__` restoring an instance's namespace from its state keeps the attributes' types when
the class's `__getstate__` builds the state from the instance's own attributes. One putting an
attribute's value under another attribute's name (`return {"client": self.other}`) is not seen. A
store into an instance's namespace through a method called with a `*` argument
(`self.__dict__.setdefault(*pair)`) is not seen either.

Two shapes of module-level names that no linted code writes are taken wrongly. After a `global`
statement at the module level (where it does nothing), a store of the name in a `try` body counts
as run even when a call before it in the body raises, and a list bound to `__all__` counts as
unchanged when the module body appends to it. A `TYPE_CHECKING` that a branch binds to the flag
after the module bound it to something else (`TYPE_CHECKING = True`, then
`if cond: from typing import TYPE_CHECKING`) counts as the flag on every path, so imports under a
later `if TYPE_CHECKING:` count as not running.

## Names the catalog does not list

Catalog lookups are exact. These contribute no effect until you add them with
[`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem).

- A class reached through another public name, such as `from sqlalchemy import Engine` for
  `sqlalchemy.engine.Engine`, or `redis.StrictRedis` for `redis.Redis`.
- A method the catalog does not list.
- Objects reached through subscripts or framework attributes, which have no known class, such as
  `client["app"]["users"]`, Django's related managers (`question.choice_set`, a many-to-many field
  read on an instance).

Django's `Model.objects` is a `Manager` (a `[[class_attributes]]` row of the catalog). Reading it
on a model class, or on `cls` or `type(self)`, gives the manager Django adds to a model that
declares none, and a name the model's body binds to a manager it declares
(`objects = StreamManager()`, a project subclass of `models.Manager`) gives that manager's class.
Its query methods (`get`, `count`, `get_or_create`, ...) send a statement on every call, and its
lazy ones (`filter`, `exclude`, `all`) give a `QuerySet`.

A manager that binds a name those methods use (`get_queryset`, `_queryset_class`, `__init__`, the
catalog's `delegates_to` of `Manager`) runs its own code under them, which the rows do not
describe. A query through it is heuristic, and so is one through a `Manager` while the project
defines such a manager ([R2](assumptions.md#r2)). The same holds for a project `QuerySet`
subclass binding a name a query method of `QuerySet` looks up (each row's `delegates_to`, so `get`
looks up `filter` and `_fetch_all`) and for a project model binding `save` behind `create` without
calling `super().save(...)` on every path (`effect_through`). Which model a manager or queryset is
for is not tracked, so one such model opens every `create`.

A model whose body may bind another manager (a call of a project function,
`QuerySet.as_manager()`) has no `objects` to heki, nor does one whose `objects` a module stores
outside the class body, or is a manager of a class outside the project or of one
`Manager.from_queryset()` builds. A manager of a library class bound under another name
(`tree = TreeManager()`) is not seen, and heki takes the model to have the default `objects`,
which Django does not add. An abstract model has no `objects` either, which heki does not tell
from its `Meta`.
