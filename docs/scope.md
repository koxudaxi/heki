# Scope and Limitations

This page says what heki checks, what it leaves to other tools, where its knowledge comes from,
and what it does when it cannot tell.

## What heki covers

1. The core is what a program does across functions and modules: effects, changes to state,
   aliasing, purity, and async and resource behavior. One file or one type cannot decide these.
2. Walls are contracts you write, or that [`heki recommend`](recommend.md) proposes, on who may
   write, read, call, reach an effect, and import what. Which modules may import which, and
   import cycles, are walls.
   The `import-boundaries` contracts are one of them. The rule for circular imports that fail runs
   by default. The opt-in rules for import cycles, and for imports of test code or of dependencies
   declared only for development or in an extra, ship as experimental.
3. Patterns and style that one file decides belong to linters such as Ruff and isort, and type
   correctness to type checkers.
4. An idea from another language's tools is taken when it fits the core or the walls and passes
   the evidence gate: counts on a corpus, real harm, and no false exact claim
   ([How a rule gets into heki](#how-a-rule-gets-into-heki)).
5. Framework knowledge enters as catalog data
   ([`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem)). heki has
   no rules written for one framework.

## Where heki fits

| Tool | Looks at | Example |
| ---- | -------- | ------- |
| A linter such as [Ruff](https://docs.astral.sh/ruff/) | Syntax and style, one file at a time | `time.sleep()` written directly in an `async def`; a discarded `asyncio.create_task(...)` |
| A type checker such as mypy, Pyright, Pyrefly, or ty | Whether values match their declared types | a `str` passed where an `int` is expected |
| An import-graph checker such as [tach](https://github.com/gauge-sh/tach) or [import-linter](https://github.com/seddonym/import-linter) | Which modules may import which | `app.api` importing `app.db` when the declared layers forbid it |
| heki | What code does, not what types it has: effects and aliases, through any number of calls | an `async def` that reaches `requests.get` three helpers away; a model field written outside the store that owns it; an attribute `__hash__` reads changing after the object went into a `set` |

heki differs from these tools in what it models: effects and aliases. It leaves syntax and types
to the tools that model them, also as they grow. Where another tool covers part of a case, heki
keeps the rest: Ruff's `RUF006` reports discarded tasks, so `EFF107` reports only the tasks bound
to a variable. An `await` written directly in a `finally` body or an `__aexit__` with no shielded
scope around it is a single-file linter's check (flake8-async's `ASYNC102`); `EFF118` adds what
needs the call graph: which awaits reach a cancellation checkpoint through helpers, and which
helpers and callers shield them.

[Design Philosophy](philosophy.md) says why heki is built this way and what Python leaves open.

### Clean for Ruff, mypy, Pyright, Pyrefly, ty, and tach; broken all the same

```python
# app/clients.py
import requests


def fetch_json(url: str) -> dict:
    return requests.get(url, timeout=5).json()


# app/users.py
from app.clients import fetch_json


def load_profile(user_id: int) -> dict:
    return fetch_json(f"https://api.example.com/users/{user_id}")


def load_user(user_id: int) -> dict:
    return {"id": user_id, **load_profile(user_id)}


# app/api.py
from app.users import load_user


async def handler(user_id: int) -> dict:
    return load_user(user_id)  # blocks the event loop three calls down
```

```python
# app/models.py: only `Store.*` may write `Model.fields` (a write-owners contract)
class Model:
    def __init__(self) -> None:
        self.fields: list[str] = []


class Store:
    def add_field(self, model: Model, name: str) -> None:
        model.fields.append(name)


def add_default(fields: list[str]) -> None:
    fields.append("id")


def parse(model: Model) -> None:
    fields = model.fields
    add_default(fields)  # changes `Model.fields` behind the store's back
```

```toml
[[tool.heki.write-owners]]
name = "model-store"
targets = ["Model.fields"]
allowed-writers = ["Store.*"]
```

Each of these passes, because each tool sees one step:

| Command | Sees | Does not see |
| ------- | ---- | ------------ |
| `ruff check --select ASYNC,B,RUF,PERF,PL,SIM,FURB,S` | `requests.get` only when it is written in the `async def` itself | the call three helpers down |
| your type checker (`mypy app`, `pyright`, `pyrefly check`, `ty check`) | a `list[str]` passed where a `list[str]` is expected | that `add_default` changes `Model.fields` |
| `tach check` (with `app.api` → `app.users` → `app.clients` declared) | `app.api` importing `app.users`, which is allowed | what `load_user` does |

heki follows the call into `load_user` and the alias into `add_default`:

```console
$ heki check --output-format concise
app/api.py:6:12: EFF101 [error] `app.users.load_user` always runs the waiting call `requests.get` on the event loop (3 calls down, on every path)
app/models.py:18:5: MUT201 [error, heuristic] `parse` writes `Model.fields` (through a helper) via `app.models.add_default` outside the write owners of `model-store`

Found 2 error(s) in 4 file(s) (1 heuristic).
```

## Where heki pays off

| Code | What heki finds |
| ---- | --------------- |
| Async services, and web or database code written in layers of helpers | blocking calls that reach the event loop, clients and queries created inside loops (N+1), I/O while a lock or a transaction is held |
| Large code bases that protect shared state by convention, review, or their own checkers | contract violations, followed through aliases, helpers, and subclasses |
| Loops over growing collections | proven-safe rewrites and suggestions for quadratic patterns |

In small scripts, or code that is mostly synchronous and self-contained, a linter and a type
checker cover most of what matters, and heki reports little.

## What heki does not do

| Check | Use instead |
| ----- | ----------- |
| Style, formatting, and syntax | a linter such as Ruff |
| Type errors | a type checker such as mypy, Pyright, Pyrefly, or ty |
| Package code importing a distribution the project does not declare as a direct dependency, such as one declared only in a dependency group | ty (`missing-direct-dependency`) |
| Import order, required imports, import conventions, relative-import style, and the `lazy` policy of one file | a linter such as Ruff (`I`, `ICN`, `TID252`, `TID254`, `TID255`), or isort for the order |
| Dead code and duplicated code | Ruff or [vulture](https://github.com/jendrikseipp/vulture) |
| Constant-factor micro-optimizations, such as hoisting `re.compile` | no heki rule |

- heki does not change your code's shape: it adds no decorators, contract types, or runtime
  checks, and it does not compile or rewrite code at build time.
- heki never runs or instruments your program, and reads no profile of it.

## Where heki's knowledge comes from

| Source | What it tells heki | Extend it with |
| ------ | ------------------ | -------------- |
| Its own analysis | an SSA form of every function; aliases (copies, attributes, and the iterators and views derived from an object); what each function mutates and which effects it reaches, propagated over the project's call graph until nothing changes | - |
| A catalog of library behavior | `requests.get` blocks on the network; `asyncio.to_thread(fn)` and `@sync_to_async` run a function on another thread; `logging` calls are never reported; `sqlite3.connect()` returns a `Connection`; `threading.Lock` is a synchronous lock | [`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) |
| Contracts you declare | who may write, read, or call (`write-owners`, `read-owners`, `call-owners`); which returned objects are shared (`readonly-returns`); which changes must be announced (`invalidation`); which functions must not reach I/O or writes (`effect-boundaries`); which modules a module may import (`import-boundaries`) | [contracts](contracts/index.md) in the configuration |
| Type annotations, as hints only | which class an object has and which method a call reaches: `session: Session` makes `session.execute(...)` a database call | annotations in your code |

- heki does not analyze the source of the standard library or of installed packages: the
  catalog declares their effects.
- Contracts need no decorators, no special types, and nothing at run time.
- The checking rules (`MUT`, `EFF`, `DATA`, `OPT112`, `OPT113`) use annotations. The rewriting
  rules never read them, because a subclass can override any method (see
  [Fixes and Safety](fixes.md#what-a-fix-must-prove)).

### How a call is resolved

heki looks for the callee in this order:

1. local constructors and imports;
2. annotations;
3. attributes `__init__` or `__post_init__` assigns and globals the module body assigns: the
   join of what every store of each binds. A call through an attribute that only other methods
   assign (`setUp`, `connect()`) resolves to the methods of that join too, where reading the
   attribute before those methods run would raise. It stays unresolved when a class of the
   instance has a class-level value of the name, a lookup hook (`__getattr__` or
   `__getattribute__`, also one installed after the class body), a base outside the project
   other than `object`, `ABC`, `Generic`, or `Protocol` (a library base such as
   `unittest.TestCase` or `argparse.Namespace` may bind any name), or a metaclass other than
   `type` and `ABCMeta`, when some store of the same name goes through a class object
   (`cls.client = ...`), and when only other modules assign the attribute;
4. the class hierarchy, up to eight overriding methods.

It also follows container item types (`list[Model]`), return annotations along the MRO,
`isinstance` narrowing, unions (up to eight classes an annotation declares, also through a type
alias, and up to three that different assignments join), and project `Protocol`s.

A call on what a builtin or standard-library call returns resolves too, so `text.strip().lower()`,
`shlex.split(line)[0].upper()`, and `datetime.now().date().isoformat()` are followed to the end.
The result types come from typeshed's stubs, read when heki is built, so a run needs no stubs.
The stubs of a few libraries are bundled the same way (`dateutil`, `docutils`, `jsonschema`,
`openpyxl`, `pexpect`, `reportlab`, `setuptools`, `six`, `tensorflow`), for the releases their
stubs describe (assumption R10), so `parser.isoparse(text).isoformat()` and
`load_workbook(path).copy_worksheet(sheet).title` resolve too; they give types only, never effects.
heki infers:

- the result of a method or function (`str.strip` returns `str`, `shlex.split` a `list[str]`),
  with `Self` as the receiver's class and a type argument of a container (`deque[str].popleft`
  returns `str`);
- a standard-library attribute, property, or named-tuple field (`datetime.year`,
  `shutil.disk_usage(path).free`), and a method a base class declares (`bool.bit_length`, from
  `int`; `asyncio.Task.done`, from `asyncio.Future`);
- a module variable of the standard library as an instance of the class its stub annotation
  declares, followed once to that class's members (`sys.stdout.write(...)` calls
  `typing.TextIO.write`, `logging.root.getChild(...)` gives a `Logger`, `sys.modules[name]` a
  module) and, passed on as it is, to the catalog's tests of an argument's class
  (`logger.add(sys.stderr)`), unless the catalog lists the member under the variable's own name
  (`os.environ.copy`), which answers first, or a project module stores the variable's name
  through a receiver of no class heki knows (`sys.stdout = Tee()`); a variable of either of two
  classes, or annotated with no class (`Final` alone), stays the object it names;
- `bytes[0]` as an `int`, a member of a project enumeration as an instance of it, and its `value`
  as the data type the enumeration mixes in (`class Version(str, Enum)`), or, without one, as the
  classes of the constants and displays its body binds the members to (`A = "3.12"`, `B = 1`),
  unless a class along its MRO binds `__new__`, `_missing_`, `value` or `_value_`;
- the subject of a `match` class pattern as that class inside the case;
- the items of a project class deriving from a container class with arguments (`class
  Imports(defaultdict[str, set[str]])`): a subscript, iteration, `get`, `items`, `values`,
  `keys`, `pop` and `setdefault` give the base's arguments, also on its project subclasses,
  unless a class of the family binds `__getitem__`, `__missing__` or `__iter__`, or the method
  called, in its body (a `def`, an assignment, an alias, a decorator's result) or after it, or a
  class decorator or `__init_subclass__` binds one on the class it is handed; a default that `*`
  unpacking may pass (`d.get(*arguments)`) leaves the result unknown. A method a standard-library class takes from a builtin type (`defaultdict.get` is
  `dict.get`) resolves on such a class as on the builtin type.

Its limits: a method with several overloads gets the join of their results, and no result when
one is `Any`, `object`, or a type variable of the function itself, so `d.get(key).upper()` on a
`dict` stays unresolved, as does `json.loads(text).get(...)`. Apart from the nine libraries
whose stubs are bundled, nothing from a package outside the standard library is typed.

A call the stubs resolve is a call of a library function by name: the catalog answers for the
method of the declared class by its exact name (`typing.TextIO.write`), and a method it does not
list has no known effect, as any library call it does not list. The stubs give types and
parameters, never an effect. An instance of a project class keeps the project's own facts; only library classes read
the stubs, and the container base of a project class.

A member a project class inherits from a standard-library class deriving from a builtin
container (`OrderedDict`, `defaultdict`, `Counter`, and the other classes the container table
lists as deriving from `dict`, `list` or `set`) that the class declares itself
(`OrderedDict.move_to_end`, `OrderedDict.popitem`, `Counter.most_common`) resolves to the library
method, through `self`, on an instance, and through `super()`. Because a method the stubs resolve
has no known effect, this holds only while the library method cannot run project code: no class
an instance may be (the class, the project classes along its MRO, and its project subclasses)
binds a member the library class's stubs declare, or any name starting with an underscore
(`__missing__`, `__setitem__`, `__init__`, a private helper the library calls such as
`StackSummary._should_show_carets`), in its body or after it. A class binding one of them keeps
every such member unresolved, also one that would not call it. Other standard-library bases keep their own members
unresolved on a project subclass: their code may call any method of the instance, the project's
overrides included (`Thread.start` runs `run`, `JSONEncoder.encode` runs `default`,
`Handler.handle` runs `emit`, `UserDict.update` runs `__setitem__`, `NodeVisitor.visit` runs a
`visit_*` method by its computed name), and a resolved call would drop what those overrides do.
So do `deque`, which the stubs do not derive from a builtin type, the bundled libraries' classes,
and bases heki cannot read.
A method the stubs give the builtin type no result for (`dict.setdefault` on a `defaultdict`
subclass) gives no type there.

Of the methods a call may run through the class hierarchy, a union, or a `Protocol`, heki
follows only those whose parameters can bind the call's arguments: Python raises `TypeError`
instead of running the others. A call that unpacks with `*`, or with `**` a mapping heki does
not build, keeps every method its arguments might bind, and a call none of them can take keeps
them all. Where the call is awaited (`await obj.get()`), heki also drops a plain `def` declared to return only instances that cannot be
awaited (a builtin type such as `str`, or a project class without `__await__`, where no
project subclass of either defines `__await__`): its body runs, but the `await` raises
`TypeError`.

## When heki cannot tell

A rewrite and an exact report make the same choice when information is missing, in opposite
directions; a heuristic report makes it only for some premises:

| | A rewrite (`OPT` fix) | An exact report | A heuristic report |
| - | --------------------- | --------------- | ------------------ |
| Needs | a proof | every premise of its claim established | evidence, with some premises open |
| What heki cannot see | counts as shared and blocks the fix | stops the report | stops it for an unresolved call; does not stop it for the premises its rule page marks open |
| What you get | the diagnostic names the failed obligation: `[not auto-fixable: ...]` | no report: a missed finding, never a guess | a report labelled `heuristic`, which can be wrong about the code |

[Rule Precision](precision.md#at-a-glance) shows the three outcomes (exact, heuristic, no report) with a run of each.

Each rule page lists the premises of its claim under "What a report states", and which of them
a heuristic report may not have established ([Rule Precision](precision.md)).

A report that crosses functions shows its call chain as related locations. A call heki cannot
resolve is not followed:

- a value of type `Any`, or an unannotated parameter;
- a method name computed at run time;
- a call with more than eight possible overrides;
- a method no project class along a class's MRO defines, when a base of the class is a value
  heki cannot name where its class statement runs (`class Derived(base)` with `base` a
  parameter, a local, or a call's result), which may define it;
- a function outside the checked files that the catalog does not list.

A class that a call makes (`type("Fake", (Quiet, Client), {})`, `types.new_class`, a metaclass
called by its name) is a subclass of its bases, as one of a `class` statement is. A class made or
stated in a function with a base that is a value (`class Fake(Quiet, base)`) may be a subclass of
any project class: a method it finds before that base leaves the calls of that name on other
project classes one candidate, with no exact claim. A private name (`_start`) counts there only
where heki reads that a project class binds it, not for a library base or for a namespace heki
cannot read (`{**methods}`).

A method name a class along the MRO binds in its body, before any class defining it, to an
object heki does not name (`flush = build()`, a lambda, an import, a binding on some paths only)
leaves the definition after it one candidate of the call, with no exact claim. A name bound to a
method of a class of the module (`flush = close`, `fetch = Client.fetch`) runs that method. A
`classmethod` or a `staticmethod` read from another class (`make = Factory.make`) is the object
that read gives, as for a class of another module, also where `Factory` inherits it from a base
(the first class along its MRO defining it): a method bound to `Factory`, which a call
through the class or an instance runs, or a plain function, which a call through the class runs.
An instance binds such a function to its first parameter, and heki leaves that call unresolved.
A binding under `if TYPE_CHECKING:` binds nothing.
A `def` the class body runs on some paths only (under `if sys.platform == "win32":`, in a `try`
whose handler finishes the body) leaves the definition after it a candidate too: the call is
exact only when every candidate gives the same fact. The `__init__` a `@dataclass` with init on
generates, where the class body runs none, is the class's own: it does not run the base's
`__init__`, and constructing the class through it makes no exact claim. `super().get()` in a class
looks the name up past the class along the MRO of each class the instance may be: a project subclass
with more bases may put another class there (`class Store(Wrapper, Offline)` runs `Offline.get` from
`super().get()` in `Wrapper`), whose method is a candidate too. A base outside the project that such
a subclass puts before the method, a mixin whose own MRO finds no method, more candidates than a
call names, and more than 32 different such MROs (whose classes are then not looked at) leave the
call with no exact claim. Where the class's own MRO reaches a library method
(`requests.Session.get`) that a subclass's MRO replaces, the library method stays the target, with
no exact claim. Each MRO a subclass may have counts, also one another `class` statement of it gives
(`Store(Wrapper, Offline)` on one platform only).

A call also keeps its method as a candidate only, with no exact claim, where the lookup meets a step
heki does not follow. A base outside the project before the class defining the method may define
it first: `dict.get` runs on a `class Store(dict, Base)`, while a name the standard library's stubs
do not declare on a builtin base (`Store().load()`), or a public one on another standard-library
base, finds `Base.load`. A function or a class stored
under the name through a receiver of no class (`obj.save = fake` in a helper) may be bound on any
class or instance. Through a function's parameter (`cls.get = quiet` in a class decorator) it is
bound on the classes the project's class decorators and calls hand that parameter by name. It may
be bound on any class where a call hands the parameter anything else, also a class by a name
that may hold another object (bound again after `global` in a function, by a star import after
it, or from another module), leaves it its default or fills it from an unpacking, a function
hands it a parameter of its own, or code uses the function otherwise than as a callee or a class
decorator (an alias, `partial`, `map`, a return). A name a module binds past a class body (`Local.value = 1`) holds
that object on every MRO through the class, also one another `class` statement gives. Calling a class runs its `__init__` only where no class along its MROs
names a metaclass that binds `__call__` (a singleton that hands back its cached instance) other
than a `def` calling `super().__call__(...)` on every path, one heki cannot read, or one on another
`class` statement.

Two more cases stay quiet by design:

- A branch the caller's arguments switch off is not followed: `load(name, cache=False)` does not
  reach the request under `if cache:`.
- A client or query created only while an attribute is unset counts once per object, not once
  per loop iteration, and so does a `functools.cached_property` getter. One a `functools` cache
  that never evicts (`cache`, `lru_cache(maxsize=None)`, and `lru_cache` of any size above 0 on a
  function without parameters, which has one key) or a dict keyed by the call's arguments keeps
  counts once per key while the entry stays, unless the function or the loop clears that cache or
  empties that dict. A bounded `lru_cache` on a function with parameters may evict the entry and is
  not followed. One created only while a module global or a local variable the loop carries is unset
  (or a first-iteration flag holds), or right before the loop ends (`break`, `return`, `raise`),
  counts once per loop.
- A blocking wait on a `concurrent.futures.Future` known to be done (`if f.done():`, after
  `await asyncio.wrap_future(f)`) returns at once, and so does `Popen.wait()` on a child known to
  have exited (`if p.poll() is not None:`, `if p.returncode is not None:`).
- `queue.Queue.put` waits only on a queue known to be bounded: a positive `maxsize` on some
  path, every path known. A `put` on a queue heki cannot follow to where it is built is not
  reported.

A file that does not parse or decode is reported (`invalid-syntax`, an exact report of no rule, as
in Ruff, and an `error`), a file that cannot be read is an error of the run (exit code 2), and every other file is
checked as usual. A file that does not parse cannot run either, so heki assumes nothing it would
do: it calls nothing, defines no subclass, and patches no `builtins`. Its module still owns its
name: `import requests` reaches a project's own `requests.py`, and while that file does not
parse, the names under it resolve to nothing, never to the `requests` of the catalog.

A function whose model would pass its size budget (4 units per byte of its source, at most
50,000; real code stays below one unit per byte) is left unmodeled: heki rewrites nothing in it
and treats its body as one call it cannot resolve. `heki assumptions` lists it with the hazard
`unmodeled`. A function whose proof state (a fact per variable per block) would pass 8 cells per
byte of its source, at most 250,000, gets no `OPT` finding: heki does not try to prove a rewrite
in it. A function whose lazy initializations (the blocks each covers, and the walks that find
them) would take more than 8 cells per byte of its source, at most 250,000, has none of them
recognized: in a heuristic report its clients and queries count as made on every iteration,
and an exact report stops there.

A heuristic report goes the other way for the premises its rule page marks open: a branch heki
cannot decide counts as taken, a loop in which heki cannot show that a call runs once counts as
running it on every iteration, and a size heki cannot bound counts as data-sized (the code does
not fix it at 16 items or fewer). A loop over a list that is small by its nature (the columns of
a table, a handful of options) is reported: the report states a loop whose size the code does
not bound, and whether the loop is slow is the harm, which the rule cannot see. When an open
premise is false (a bound the code states that heki does not read, a call that cannot run on
every iteration), the report is wrong about the code, which is why it is heuristic. An exact
report never claims a size: it names the input a loop steps through.

Missed findings close as heki learns more:

| heki lacks | Add |
| ---------- | --- |
| the class of a value | an annotation |
| your blocking or offloading APIs | an entry in [`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) |
| the rules of your shared state | a [contract](contracts/index.md) |

## Known limitations

### Dynamic names

`setattr(obj, "fields", v)`, `delattr(obj, "fields")`, `getattr(obj, "fields")`,
`getattr(obj, "method")(...)`, and `obj.__dict__["fields"]`:

- **Followed** when the name is a constant: a literal, a module-level `Final` string
  (`KEY: Final = "_key"`), also when imported, re-exported, or bound to another `Final` name, a
  module-level string bound once in its module, or a class constant declared `ClassVar` or
  `Final` and bound once (`Model.KEY`, `self.KEY`, `cls.KEY`).
- **Not followed** for a module-level name without `Final` that another module rebinds or deletes
  (in test code, also one with `Final` that a test rebinds),
  one bound in a loop, or before a star import that may rebind it or on only some of the paths
  after it (`if flag: from m import *` / `else: KEY = "x"`), a class constant stored on its
  class or an instance outside the class body (`Model.KEY = "x"`; from another module, only one
  without `Final`), a class constant a subclass defines again, is given its own value
  (`Child.KEY = "x"`), or inherits first from another base it lists before the class
  (`class Child(Other, Model)`; read on that subclass, or on an instance or `cls` that may be one),
  a `Final` field of a dataclass or of a class a `dataclass_transform` builds read on an instance
  (`Keys("x").KEY` is `"x"`), or on a class object whose default a class with `slots=True` or built
  by a transform replaces, or a computed name.
- `setattr` and `object.__setattr__` are followed through a module-level name bound once to them
  (`_set = object.__setattr__`) and called on their module (`builtins.setattr`), and `getattr(obj, "fields")` is `obj.fields` itself: changing
  what it returns changes the attribute's object, and it runs the property getter `obj.fields` runs.
- `vars(obj)` (the builtin, not a name shadowing it) is `obj.__dict__`: an entry stored, deleted,
  set by a container method, or updated in place (`vars(obj) |= other`, also on
  `obj.__dict__`) through either is a write of the attribute it names. Where reading it runs no
  code of the instance's classes, the namespace is a builtin `dict`, so its methods resolve
  (`obj.__dict__.get(KEY)` is no call heki cannot resolve); a class object's namespace is a
  read-only proxy and has no class.
- A name a loop takes from the keys of a `TypedDict` (`for name, value in td.items():
  setattr(obj, name, value)`, `for name in td`, `vars(obj).update(td)`) is one of the keys the
  class and its bases declare, when the `TypedDict` is closed (`closed=True` or
  `extra_items=Never`, PEP 728, on it or on the first base that sets `closed=`). An open
  `TypedDict`, one passing another class keyword (`extra_items=` of another type) or binding a
  method in its body, and a plain `dict`, may hold any key: the name is computed.
- A write-owners contract sees a container change through what a method or a property returns
  when it returns the attribute itself on every `return` (`node.members().append(x)` with
  `return self.items`), or the entry under one constant key of its container
  (`return self.data["options"]`), and every class the object may be runs it. A
  `cached_property` hands out
  nothing: what the instance keeps can be replaced.
- A `write-owners` contract reports the writes heki cannot tie to a class
  ([`MUT205`](rules/unresolved-guarded-write.md)). With `unresolved = "unique"`, the default, it
  leaves out a write of a name a project class outside the targets' classes has too, of a target
  no project class has, and of a name no target names that no class it would be new to has
  ([Names other classes have](contracts/ownership.md#names-other-classes-have)).
  `"report"` reports them too, and `"ignore"` none.
- A private helper hands its accesses to the callers heki sees. A helper some code also hands on
  as a value (a table, a class attribute, an argument) has callers heki does not see: an owner
  contract judges it as if it had no callers, and one with `unresolved = "ignore"` lets its
  callers decide.
- An effect boundary is silent where heki cannot see: a call it cannot resolve, or a write on an
  object of unknown class, in a scope's reach. With `unresolved = "report"` it reports them
  (`EFF201`).

### Objects without a known class

- Reads and writes through `Any` or unannotated parameters are not tied to a class, so the typed
  rules of a contract on that class do not see them. An owner contract reports them by name:
  writes under [`MUT205`](rules/unresolved-guarded-write.md), reads under
  [`MUT206`](rules/unresolved-guarded-read.md), and method calls under
  [`MUT207`](rules/unresolved-guarded-call.md). With `unresolved = "unique"`, the default, a read
  or call of a name a project class outside the targets' classes has too, or of a target no
  project class has, is reported only where a caller passes an instance of a target's class, and
  a write of one by `MUT201` at that caller. `"report"` reports each by name, and `"ignore"`
  none.
- A write in an unannotated helper is still found where a caller passes it an object of a known
  class. A read is not.
- Typed: builtin classes, the builtin exception and warning classes among them
  (`error: ValueError`; not `IOError` or `EnvironmentError`, and not a name the module or the
  function binds itself), what a standard library call the catalog types gives, by its declared
  return type (`importlib.util.module_from_spec(spec)` and `importlib.import_module(name)` are a
  `types.ModuleType`, though a custom loader's `create_module` may return another object and a
  module may put another object in `sys.modules`), or by the kind of path or URL it is passed
  (`os.path.abspath(path)`, `urllib.parse.urlparse(url)`), a module reached by a constant name
  (`importlib.import_module("m")`, also relative to a constant package or the module's own
  `__package__`; `__import__("a.b")`, the package `a`, or `a.b` with a non-empty `fromlist`;
  `sys.modules["m"]`; `getattr(m, "name")` on a module, what `m.name` gives), taken to be the
  module of that name for the same reason (a custom loader, or a module putting another object
  in `sys.modules`, is not modelled), an annotation of a local that names an
  import of its own function (not a name the function binds more than once or otherwise), a
  call of a value declared `type[C]` wherever the value is held (a parameter, a local, or an
  attribute annotated in `__init__` or the class body, read in a subclass too), and, in a
  `finally` body, what the annotations say before the `try`.
- A call that names its result by an argument gives one candidate (heuristic) of that class: an
  instance of the class passed as `type[T]`, or an item of the `list[T]` or `tuple[T, ...]`
  passed, of a function returning `T`, `T | None`, or a container of `T`; and what the catalog
  says so of a library's call (`session.get(Order, 1)`, `contextlib.closing(x)`). The contracts
  read its class, and no exact report rests on it.
- Not typed: values declared `Any` or `types.ModuleType`, generics substituted otherwise through
  unbounded `TypeVar`s and type parameters, also of a class (`class Repo(Generic[T])`; a bounded
  or constrained one, `def f[T: C]` too, gives its bound or constraints), names a module binds to
  a type expression more than once or with type parameters (a type alias bound once names its value), calls of a subscripted class
  other than a builtin or `collections` container (`Box[int]()`), and calls of a `type[A | B]`.
- A module-level table of functions (`HANDLERS = {"create": create}`) gives the value of a key
  a string constant gives, and one of its values for any other key, only while no code changes
  it in place. Once code hands the table on (to a call, `register(HANDLERS)`, an attribute, a
  container, or a return) or changes it through a second name, an item read from it is one
  candidate (heuristic). Code that only reads it (`len`, `in`, iteration) or copies it keeps the
  exact report, and so does an item whose class an annotation of the table names.
  A table built as `{**OTHER, "k": v}` from another table of the module, or as
  `MappingProxyType(<dict display or table>)`, keeps the rows of what it spreads or wraps; a
  `Mapping` annotation on the global keeps the items the stored dict holds. A local bound to one of
  several callables (`step = f if deep else obj.method`, `a or b`, an assignment expression of
  them) is each of them, when heki resolves every one: library classes and unbound methods
  (`frozenset if a else set`, `frozenset.union if a else frozenset.intersection`) and bound methods
  count. The parameter of an unannotated lambda has the item class of the iterable a builtin
  hands it (`sorted`, `min`, `max`, `list.sort` by `key`, `map`, `filter`), the first parameter
  type of a `Callable` annotation of a function of the module, and the class of its default value
  where no use of the lambda passes another value for the parameter (a lambda that is stored,
  returned, passed on, or called with the argument keeps it unresolved).
  Changing a dict, set, or list a global or an attribute holds in place joins what the change
  adds to its items when heki types it (`append(x)` with `x: Field`, `extend` or `+=` of a list
  of known items, `d[k] = v` with `v` of a known class), and leaves its items untyped otherwise.
  A change of an item it holds (`d[k].append(x)`) is not seen.
- A function a value holds is known where the code that makes the value shows it: a field of a
  `NamedTuple`, a dataclass, or a class a `dataclass_transform` of the project builds through a
  decorator function, a base class, or a metaclass (R8) whose generated constructor the code calls (also
  through a table of such instances bound once), the function a factory returns when every
  `return` gives one, and the tuple of functions when every `return` gives the same tuple
  (unpacked or indexed by a constant), a class attribute bound to `functools.partial` of a
  function, read through the class or wrapped in `staticmethod`, and a module global bound to
  one, read by name, through an import, or on its module. A field of a named tuple or a frozen
  stdlib dataclass holds that value while the instance lives; a field of any other such class (a
  transform's frozen class among them, which nothing is known to guard) holds it while no code of
  the project stores the field through a receiver of the class or of unknown class. Where the
  construction is not in view (a parameter, `self`), an instance of a private class (R5: its
  name, or a module along its dotted name, starts with an underscore, and so does every
  subclass's, and no public name of a public module binds it by an import, a star import, or an
  assignment; and the project's code uses the class object, or a class object that may be one of
  the family (`cls` of a class method, the class `__init_subclass__` is called for, `type(obj)`),
  only to call it, read its attributes, compare or test it (`isinstance`, `issubclass`, `super`,
  the type of `typing.cast`), subclass it, annotate with it, or decorate it with a decorator that
  builds it (`dataclass`, `total_ordering`, a `dataclass_transform` of the project): a class
  object passed to a function, stored, returned, held in a display or a parameter default, or
  given to another decorator may be constructed where heki does not see it) holds in such a
  field, or in an attribute its `__init__` stores a parameter in on every path, what every
  construction of the project passes there joined with what every other store of the attribute
  binds through a receiver of the class or of a base (`self` in a method or a closure, a
  parameter typed with the class in any module, a global, `setattr` or
  `object.__setattr__` with a constant name; `None`, also as one input of a choice, adds
  nothing), up to the candidate limit. A
  value that is a parameter of the storing or constructing function (`def use(self, fn):
  self.run = fn`) holds what every call of that function passes there, also through private
  functions handing their own parameter on, by name (also through a module alias, or a name
  bound to different functions on different paths), on a module, on a class object (its own
  method), or on a receiver of a known class (every project implementation; through `super()`,
  what the MRO of the class and of each subclass finds after the class it is written in, unknown
  for a subclass whose MRO heki reads without that class), where heki sees every call (R5: a
  private function or a method of a private class with no public subclass, no dunder method, no
  decorator replacing it, no static or class method, every definition of the name taking the
  same parameters, and no public name of a public module bound to it or to a class whose MRO
  holds it, by an import, a star import, or an assignment). A call passing a value of no named object, `*` or `**` unpacking, a default other
  than `None` left, the function named other than as a call's callee (`keep = store.use`, a list
  of handlers), a call or a load of a method of the name (a private method by its mangled name)
  through a receiver of unknown class, `getattr` with a computed name or an unpacked object or
  name, or a public function passing its own parameter leaves the attribute unknown. A
  construction passing a value of no named object, `**` unpacking, a copy replacing the field
  with such a value, `__init__` called again on an instance, a class along the MRO with a
  `__new__`, a metaclass, or a `__setattr__`, a subclass with its own `__init__` that does not
  store the parameter, a subclass binding the name to a method or a property, a base's
  `__init__` storing its own parameter there through `super().__init__(...)`, or a store heki
  does not read leaves it unknown: one binding a value of no named object, through a receiver
  of unknown class or of a `Protocol`, under a name heki cannot read, through the instance's namespace
  (`vars(obj)`, `obj.__dict__`). A deletion in any module (`del obj.attr`, `delattr` or
  `object.__delattr__`, also under a computed name or through a receiver of unknown class)
  leaves a read to find the class-level binding of the name along the MRO, or raise: it joins
  that binding (a class, or a `staticmethod` of a function), adds nothing where no class binds
  the name, and leaves the attribute unknown for any other binding (a function, which an
  instance reads as a bound method), past a base outside the project, and where a key of the
  namespace is removed. A call through a field of a
  dataclass with a `__post_init__`, of a class a metaclass builds, of a transform's class with a
  field bound to a call (a field specifier heki does not read), through a value of a public class
  handed in as a parameter (a view or a callback a caller passes), through a plain `partial`
  attribute read on an instance (Python 3.14 binds the instance to it, older versions do not),
  through a `partial` holding a positional argument, through a `partial` of a library function
  holding a keyword value that is no constant (the value may choose a catalog case, or be a
  callable the library calls), and through a global another module or a `global` statement binds
  to a value heki does not know is a call heki cannot resolve. A `partial` passes the keywords it
  holds, as the call written out does.
- The type of a module global or an instance attribute joins every store of it through a
  receiver whose type heki knows: `self`, an instance of the class (a parameter `obj: Helper`,
  `cls()` in a class method, one the storing module keeps in its own attribute or global, as
  in `self.base.client = ...`), the module (also imported in a function, or through `setattr` or
  `vars`). A store through a receiver without a known type (`def configure(obj): obj.client =
  ...`, a parameter whose default is the module) is not joined, nor is one through a `Protocol`
  value, so the join of the other stores may be wrong for values it stores. The same holds
  for a receiver read from an attribute or a global of another module (`def swap(app: App):
  app.state.client = ...`, where `App`'s module types `state`), and a receiver kept in an
  attribute or a global of the storing module has the type that module's stores give it: when
  yet another module stores an instance of another class there (`owner.base = Other()`), a store
  through it is not joined into that class. A store copying the attribute from another instance
  of the class (`second.client = first.client`, in any module) adds nothing to the join when the
  class has no project subclass. Through a class with subclasses, or read through `super()`, the
  copy binds what the read gives, which for an attribute of another module's class is of unknown
  type.
- The items of a container an attribute or a global holds are those of the values its stores
  bind (`self.clients = [httpx.Client()]`): what another function adds to the container
  (`self.clients.append(client)`, `self.clients += [client]`) is not joined, so a loop over it
  takes every item to be of the classes the stores give.
- `__setstate__` restoring an instance's namespace from its state keeps the attributes' types when
  the class's `__getstate__` builds the state from the instance's own attributes. One putting an
  attribute's value under another attribute's name (`return {"client": self.other}`) is not seen.
- A store into an instance's namespace through a method called with a `*` argument
  (`self.__dict__.setdefault(*pair)`) is not seen.
- Two shapes of module-level names that no linted code writes are taken wrongly. After a
  `global` statement at the module level (where it does nothing), a store of the name in a `try`
  body counts as run even when a call before it in the body raises, and a list bound to
  `__all__` counts as unchanged when the module body appends to it. A `TYPE_CHECKING` that a
  branch binds to the flag after the module bound it to something else (`TYPE_CHECKING = True`,
  then `if cond: from typing import TYPE_CHECKING`) counts as the flag on every path, so imports
  under a later `if TYPE_CHECKING:` count as not running.

### Names the catalog does not list

Catalog lookups are exact. These contribute no effect until you add them with
[`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem):

- a class reached through another public name: `from sqlalchemy import Engine` for
  `sqlalchemy.engine.Engine`, `redis.StrictRedis` for `redis.Redis`;
- a method the catalog does not list;
- objects reached through subscripts, which have no known class: `client["app"]["users"]`.

An effect boundary that forbids `unknown` or `pure` reports the calls of library functions the
catalog says nothing of ([Libraries the catalog does not
know](contracts/effects.md#libraries-the-catalog-does-not-know)).

An attribute that a class body binds to `relationship(...)`, SQLModel's `Relationship(...)`,
`models.ForeignKey(...)`, `OneToOneField(...)` or `ManyToManyField(...)` (a `[[relations]]` row
of the catalog) gives, read on an instance, the related object or a collection of them, and so
does the attribute it adds to the related class (`backref`, `related_name`,
`question.choice_set`). Django's fields give one only in a class that derives from
`models.Model`. An annotation (`Mapped[list["Book"]]`) wins over the call. Without one, the
foreign keys say which class of a SQLAlchemy relationship reads one object: the one whose column
points to the table of the other. A string names a model (`"Order"`, `"shop.Order"`), never what
the module imports under that name. A report through a relation is heuristic: the library
decides at run time what the attribute gives. A related manager of Django has the class of the
default manager of the related model, whatever its name, and no type where a class declares
several. A relationship of a mixin (`declared_attr`), one whose target is a `lambda`, one with a
`collection_class`, `lazy="dynamic"` or `lazy="write_only"`, one whose annotation heki does not
know (`WriteOnlyMapped`, `DynamicMapped`), and one declared through the dotted name of a module
(`sqlalchemy.orm.relationship(...)`) have no type.

Django's `Model.objects` is a `Manager` (a `[[class_attributes]]` row of the catalog): reading
it on a model class, or on `cls` or `type(self)`, gives the manager Django adds to a model that
declares none, and a name the model's body binds to a manager it declares (`objects =
StreamManager()`, a project subclass of `models.Manager`) gives that manager's class. Its query
methods (`get`, `count`, `get_or_create`, ...) send a statement on every call, and its lazy ones
(`filter`, `exclude`, `all`) give a `QuerySet`. A manager that binds a name those methods use
(`get_queryset`, `_queryset_class`, `__init__`: the catalog's `delegates_to` of `Manager`) runs
its own code under them, which the rows do not describe: a query through it is heuristic, and so
is one through a `Manager` while the project defines such a manager (R2). The same holds for a
project `QuerySet` subclass binding a name a query method of `QuerySet` looks up (each row's
`delegates_to`: `get` looks up `filter` and `_fetch_all`) and for a project model binding `save`
behind `create` without calling `super().save(...)` on every path (`effect_through`); which
model a manager or queryset is for is not tracked, so one such model opens every `create`. A model whose body may
bind another manager (a call of a project function, `QuerySet.as_manager()`) has no `objects` to
heki, nor does one whose `objects` a module stores outside the class body, or is a manager of a
class outside the project or of one `Manager.from_queryset()` builds. A manager of a library
class bound under another name (`tree = TreeManager()`) is not seen: heki takes the model to
have the default `objects`, which Django does not add. An abstract model has no `objects`
either, which heki does not tell from its `Meta`.

### Properties

- **Followed:** reading a `@property` or `functools.cached_property` of a project class runs its
  getter. Its effects, writes, and the attributes it reads count for the reader, also through
  base classes, overriding subclasses, and `super()`. The getter's return annotation types the
  value read.
- **Not followed:** a property that also defines a setter or deleter (`@x.setter`), and
  `x = property(get_x)`.

### Read-only types

- `MUT110` follows `Sequence` / `Mapping` / `AbstractSet` / `ReadOnly` parameters into the
  helpers they are handed to, any number of calls deep. A helper parameter annotated with a mutable type is left
  to the type checker, and so is one annotated read-only, except for a change under a type test
  (`isinstance`), which the type checker narrows. A container inside the argument does not count.
- `MUT108` (opt-in) follows frozen dataclasses, `NamedTuple`s, classes that a
  `dataclass_transform(frozen_default=True)` in the checked files builds, `Final` / `ReadOnly`
  attributes, and `ReadOnly` `TypedDict` keys. A subclass that declares a `ReadOnly` key or
  attribute again without `ReadOnly` (PEP 705 allows it) makes it mutable on its values, and
  `extra_items=ReadOnly[...]` protects no key. It does not see the transforms of installed
  packages (attrs, Pydantic), and an instance the function constructs itself counts as under
  construction.
- `MUT120` (opt-in) follows read-only views, classes and protocols of properties without a
  setter: a helper that does not see the view's type and rebinds one of its properties, or
  changes in place the container a property annotated `Sequence` / `Mapping` / `AbstractSet`
  returns. A write through the view itself is left to the type checker, and a property annotated
  with a mutable container type hands out a container meant to be changed.

### Generators and coroutines

A generator's body runs where it is iterated:

| Followed | Not followed |
| -------- | ------------ |
| a `for` loop or a comprehension | a generator handed to anything else: `StreamingResponse(rows())`, a container |
| unpacking, `yield from` | a generator only stepped with `next()` |
| a consuming call: `list(...)`, `"".join(...)`, `items.extend(...)` | a generator unpacked into a call: `f(*rows())` |
| a lazy wrapper iterated there: `enumerate(...)` | |
| a project function iterating it | |

- A generator a function returns runs where its caller iterates it.
- A generator nothing iterates (a call as a statement, a value only tested for truth) never runs
  its body; `EFF116` reports such calls.
- A generator expression counts where it is written.
- A coroutine runs where it is awaited; one only scheduled (`asyncio.create_task`) is checked on
  its own.
- Iterating an object runs its class's `__iter__` only for classes the catalog lists (a
  SQLAlchemy `Query`). Only effect boundaries follow the `__iter__` of a project class, and only
  in a loop, a comprehension or a `yield from`.

### Guards

- **Followed:** a test of the function's own input: truthiness, `is None`, `isinstance` with
  builtin classes, the `io` classes, or `os.PathLike`, or `hasattr` with a string literal, also
  after the function rebinds the input on some paths (`if buf is None: buf = StringIO()`).
- **Decided by:** constants, displays and comprehensions, `io.StringIO` / `io.BytesIO` objects
  the caller constructs, and the literal defaults of omitted parameters (`hasattr` only for the
  methods of the file protocol: `read`, `write`, `close`, ...); not by an f-string, the result of
  another call, or an instance of a subclass. An empty list, dict or set display decides no
  truthiness test of a function that changes it in place, also through a helper
  (`validate(row, errors)` appending to `errors`).
- **Not followed:** `a or b` (no guard on either value), and `isinstance` with project classes or
  annotated types.
- A lazy initialization needs a direct test and the store in the function itself: a test in a
  caller of the method that stores and a test combined with `or` / `and` are not followed. A
  loop that drops what is kept (`cache_clear()` on the cached function, the container emptied,
  deleted from or rebound, the attribute set to `None` or deleted) keeps the call reported,
  also when heki cannot tell the dropped container or object apart from the kept one.
- A future is known to be done only through `f.done()` and `await asyncio.wrap_future(f)`, not
  through an event or another future its done callback sets. A child process is known to have
  exited only through `p.poll()` and `p.returncode`, not through a name a loop binds to a new
  `p.poll()` in each iteration (`while code is None:`). Neither is known to be done after a
  `while True:` loop left by `break` under such a test. A test of an attribute (`self._process`)
  counts until the function itself assigns the attribute: an assignment in a method it calls is
  not seen.
- A queue is known to be bounded through local variables, the attributes its class family's own
  bodies and methods store, module globals, and parameters whose project callers decide (a
  helper's at each call, an `async def`'s by the join of every caller). Not followed: stores into
  an attribute from outside the class family, a `maxsize` checked to be positive but not known,
  an integer constant imported from another module or passed on through a parameter other than
  a literal default, and a queue whose function has no project caller.
- `EFF201` does not use guards.
- An object a factory function returns counts as obtained once, like a pooled connection.

### Separate scopes

- Generator expressions and lambdas are analyzed as functions of their own:
  `next(b for b in bs if b.id == a.id)` inside a loop is not reported as a nested-loop join.
- Two lambdas in one function share the qualified name `f.<locals>.<lambda>`, so heki may
  attribute one lambda's effects to a call of the other:

```python
import requests


async def handler(url: str) -> int:
    fetch = lambda: requests.get(url, timeout=5)
    size = lambda: len(url)
    return size()  # reported as reaching `requests.get` (EFF101)
```

### Metaprogramming and frameworks

`__getattr__` proxies, metaclasses, classes created at run time, and framework machinery
(ORM lazy loading, dependency injection) are not modeled. Of pydantic, heki knows that building a
model may run its validators, and reports what they do as heuristic. heki has no
framework-specific rules.

### The target Python version

Results follow [`target-version`](configuration.md#top-level-settings), which defaults to the
oldest version `requires-python` admits.

- From Python 3.12, list, set, and dict comprehensions run in the enclosing function (PEP 709): a
  comprehension inside a loop can be reported for `py312` and not for `py311`.
- From Python 3.14, annotations are evaluated lazily in `__annotate__` scopes (PEP 649).
- From Python 3.15, `sentinel` is a builtin (PEP 661): a `MUT118` report recommends it, and
  has a fix that uses it; for an older version it names `typing_extensions.sentinel`.
- The parser reads Python 3.15 syntax for every target version: `lazy import` (PEP 810) is a lazy
  import also in code for an older version.
- Python before 3.15 ignores `__lazy_modules__` (PEP 810), but code for an older version may also
  run on 3.15, where the imports it lists are lazy. For an older version, whether such an import
  is lazy stays open.
- Syntax newer than the target version is analyzed, not reported: that is Ruff's check.

### Source encodings

heki reads the encoding a PEP 263 declaration names: UTF-8 (with or without a BOM), Latin-1, and
ASCII. A file declaring any other encoding is reported as an error and not checked. Unlike a file
that does not parse, such a file runs: what it defines and does stays unknown to the analysis of
the other files, and it may patch `builtins`, as may a file heki cannot open. Until heki reads it, no
fix in the project trusts a builtin name ([What a fix must prove](fixes.md#what-a-fix-must-prove)).

### Sizes known only at run time

Whether a collection is small is decided from the code: a list whose size depends on the
input counts as large, even when it always holds three items. The rules this affects are marked size-dependent;
[Fixes and Safety](fixes.md#when-the-size-is-fixed) lists what counts as a fixed size.

### Callers outside the checked files

Contracts reason about the callers heki sees: a private helper hands its reports to its callers,
and a function called only from allowed writers is not reported. Code outside the run, such as
tests left out of it, is not known.

### Exact reports known to be wrong

An exact report should never be wrong about the code. In these shapes one still can be, in 0.43.0.
Each is rare, and has an issue with an example or shows one here. An
[ignore comment](configuration.md#inline-suppressions) or a baseline entry takes such a report away.

| Rule | The code the report can be wrong about |
| ---- | -------------------------------------- |
| `EFF101` | A dataclass field declared again without its default, with `field(kw_only=False)`, or as a `ClassVar` over an inherited field ([#2774](https://github.com/koxudaxi/heki/issues/2774)); a default or an `__init__` that comes from a second base ([#2767](https://github.com/koxudaxi/heki/issues/2767), [#2776](https://github.com/koxudaxi/heki/issues/2776)) |
| `EFF101` | A property defined only under `if TYPE_CHECKING:` ([#2541](https://github.com/koxudaxi/heki/issues/2541)), a getter that raises `AttributeError` in a class with `__getattr__` ([#2540](https://github.com/koxudaxi/heki/issues/2540)), a bound method kept in a variable (`create = builder.build`) when another class has a property with the method's name (`build`) ([#2539](https://github.com/koxudaxi/heki/issues/2539)) |
| `EFF101` | An attribute replaced by a `setattr` that was handed on as a value, or by the `__setstate__` of another object ([#2782](https://github.com/koxudaxi/heki/issues/2782), [#2781](https://github.com/koxudaxi/heki/issues/2781)) |
| `EFF101` | A decorator that reads a flag another module switches, and a constant of a module handed over as an argument ([#2787](https://github.com/koxudaxi/heki/issues/2787)) |
| `EFF101` | An attribute `__init__` stores on some paths only, when the class body binds it to a container (`client = {}`); or to an object of another class (`client = Offline()`) and the value of `self.client` goes through something before the call: a conditional expression, a nested function, `await`, `with`, `functools.partial`, `type(self.client)()`, or a loop over `self.clients` ([#1828](https://github.com/koxudaxi/heki/issues/1828)) |
| `EFF101` | Two rare tests with `isinstance` ([#2701](https://github.com/koxudaxi/heki/issues/2701)), and a script beside a file with the name of a module in a source root ([#2665](https://github.com/koxudaxi/heki/issues/2665)) |
| `EFF101`, `MUT114` | A class body that binds the name of a decorator's module again ([#2773](https://github.com/koxudaxi/heki/issues/2773), [#2731](https://github.com/koxudaxi/heki/issues/2731)) |
| `EFF109` | A lock attribute `__init__` stores on some paths only, when the class body binds it to an object that is no lock ([#1828](https://github.com/koxudaxi/heki/issues/1828)) |
| `EFF109` | A lock that another module's thread, a bound `release`, or a list of locks gives back ([#2546](https://github.com/koxudaxi/heki/issues/2546)), and a lock variable bound again after an inner function captured it ([#2583](https://github.com/koxudaxi/heki/issues/2583)) |
| `EFF116` | A function a library compiles from its source, when a call hands it over: `fast = kernels.jit(step)`, or the same call inside a decorator of the project whose wrapper also calls the function itself. The library may inline the statement `stage()` in `step` and run the body of the generator function `stage` |
| `MUT101`, `MUT111` | Both rules are opt-in, and `MUT111` is experimental. A write in the handler of the cached property's own failed read ([#1960](https://github.com/koxudaxi/heki/issues/1960)), and a getter or a loop that leaves the cache empty ([#1873](https://github.com/koxudaxi/heki/issues/1873)) |
| `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130` | All five are opt-in. Their rewrites are proven safe for Python, not for a function whose decorator compiles its source. Under `@numba.njit` or `@torch.jit.script`, `queue.pop(0)` becomes `queue.popleft()` on a `deque`, which neither library compiles. Under `@torch.jit.script`, `x in seen` becomes a test of a `set`, which TorchScript cannot build from a list |

### Contract violations known to be missed

A contract does not report a change it cannot see. Besides the shapes above, these have an example in
a closed issue: a write through a `cached_property` that returns an attribute ([#2556](https://github.com/koxudaxi/heki/issues/2556)); a property
assigned on an object of unknown class ([#2619](https://github.com/koxudaxi/heki/issues/2619)); a write of an entry a contract names, through a helper
without annotations ([#2057](https://github.com/koxudaxi/heki/issues/2057)); a container also held elsewhere, in three shapes ([#2545](https://github.com/koxudaxi/heki/issues/2545)); a
call through a union when the contract names the method of one member ([#2111](https://github.com/koxudaxi/heki/issues/2111)); a `partial` handed
to `run_in_executor` ([#2658](https://github.com/koxudaxi/heki/issues/2658)).

Closed issues with the label
[`frozen-scope`](https://github.com/koxudaxi/heki/issues?q=is%3Aissue%20is%3Aclosed%20label%3Afrozen-scope) are
known and not planned for now. If one of them affects your project, open an issue that shows how.

## Measured and not taken

These shapes were measured on the measurement corpus (378 packages, 30.75 million lines) and not built.
Each failed the bar for a default rule: at least 10 % of the judged sample harmful, and no false exact
claim.

- Late binding of loop variables: 132 closures in 38 packages beyond the 3,865 names Ruff B023
  reports; every harmful one is already a B023 report, and heki found none that B023 misses.
- Resource use after close: 289 sites in 80 packages, 8 % harmful, with false exact claims. Left to
  runtime and review.
- Resource leaks across calls: 1,848 sites in 162 packages, 4 % harmful; about half are direct
  constructors that Ruff `SIM115` and Pylint `R1732` flag.
- Command-query separation (a `get_*`, `is_*`, or property that changes state): 11,558 sites in 254
  packages, 4 % harmful; most are caches heki does not see as caches.
- Dropped results of pure calls: 59,083 sites in 327 packages, no harm in the sample; the real bugs
  are `str` methods on `str` values, which pyright `reportUnusedCallResult` covers.
- Stale caches: 199 sites in 54 packages, 5 % harmful; Ruff B019 and Pylint W1518 flag the cache on
  a method.
- `asyncio.run` under a running loop: 71 sites in 12 packages, 1 of 25 judged right; nearly all are
  guarded by a test heki does not model.
- Writes lost in a child process: 62 sites in 27 packages, 4 % harmful.
- `Popen` pipes left unread: 22 sites in 13 packages, 5 % harmful.
- `CancelledError` swallowed: 466 sites in 62 packages, none harmful as judged; flake8-async
  `ASYNC103` and `ASYNC104` cover the shape.
- `BytesIO` read without a seek: 69 sites in 7 packages, 57 of them one test suite; too rare.
- A write of locked state holding only another lock (`EFF117` comparing locks): 24 sites in 9
  packages after its thread checks, none harmful; 19 were nested locks or a condition made on the
  lock, which heki now reads, and the other 5 are benign. A declared lock is a
  [`guarded-by` contract](contracts/ownership.md#locks).
- Captured variables of a closure handed to a thread: 67 sites in 27 packages, almost all
  distinct result slots or appends read after `join()`; 2 of them hold a lock on one write and
  not on another, 1 plausibly harmful, and no fixed bug was found.
- Opposite lock orders: 106 ordered pairs of named locks in 31 packages, no pair in opposite order.
- Entering a lock with `with lock:` on the event loop (`EFF101`): 1,139 heuristic reports, none of 40 judged
  harmful, since the blocks guard a few steps in memory. Where another holder of the same lock waits while it
  holds it, at most 17 places are left that heki does not report already, and none of 15 judged is clearly harmful.
  An explicit `acquire()` gets a heuristic report ([`EFF101`](rules/async-blocking-call.md#what-it-does)).
- An `except` clause that nothing in its `try` body raises, through its calls: 2,730 clauses in 157 packages
  for project exceptions and 3,597 in 153 for library ones; of 60 judged, one was harmful, and that one is a
  one-statement shape. Which exceptions a function can raise is planned as a `heki inspect` fact instead.
- A change of a container below a cached tuple, `frozendict`, or mapping proxy: 9 such cached functions in
  1,617, and no caller changes what they hold. The reports of the shape are memos that share state on
  purpose, so `MUT114` keeps them heuristic.
- A change of a container after a mapping proxy or `frozendict` of it left the function: 25 proxies of a
  fresh container, none changed after it left. Filling a dict through its view before returning is a
  common idiom.
- Set members and dict keys of a class that cannot be hashed: 115,952 annotated sites in 378 packages,
  none harmful. Whether a class can be hashed is a type question, so a type checker decides it.
- A JSON boolean merged with a number under hashing or equality, with no declaration: a value typed with a
  union of `bool` and a number gives 11 reports in 24 functions of 12 packages, 1 plausibly harmful (9 %), and
  the values of a JSON, YAML, or TOML loader 617 functions in 126 packages, none harmful in 26 judged. Every
  fixed bug of the shape held the value as `Any`, which only a declaration can mark. The declared form is the
  opt-in [`DATA102`](rules/merged-json-kinds.md).
- A truthiness test of a loader's value read as absent: 1,924 functions in 199 packages, none of 25 judged
  harmful; JSON booleans are read as flags on purpose. The declared form is the opt-in
  [`DATA103`](rules/json-falsy-as-absent.md).
- A shared container a getter returns, changed by its caller: 374 sites in 57 packages, 1.6 % harmful; most
  are setters, caches, and registries handed out to be changed. The declared form is a `readonly-returns`
  contract ([`MUT202`](rules/readonly-return-mutation.md)).

## How a rule gets into heki

heki only takes checks that need what it can prove. A proposed rule goes through four questions,
in order:

1. **Can the syntax of one file decide it?** Then it belongs in a linter such as Ruff.
2. **Is it a type error, or can an annotation express it?** Then it belongs in a type checker
   such as mypy, Pyright, Pyrefly, or ty. heki's part is to say where the code already keeps
   what such an annotation would state, so that the annotation can be written and the type
   checker checks it from then on (planned in [`heki recommend`](recommend.md)).
3. **Can one import statement decide it?** Its order, its form, or a banned name: then it
   belongs in a linter such as Ruff.
4. **Does it need at least one of the proofs below?** Only then is it a heki rule.

A heki rule is measured on a corpus and reviewed by hand before it is enabled by default. It then
has to be worth failing a pull request for: it is exact, and its reports do real harm often enough
or have a safe fix that is faster for every input ([Rule Precision](precision.md)). Where
another tool covers part of it, heki keeps only the rest (`EFF107` and Ruff's `RUF006`). An idea
from another language's tools goes through the same questions, and joins with counts on a corpus,
real harm in the reports, and no false exact claim.

The proofs heki can make, on five axes:

| Axis | What heki establishes | Used by |
| ---- | --------------------- | ------- |
| Control flow | which statements can run after which: CFG paths, loops and their bounds, exception edges | `MUT106`, `MUT113`, `MUT208`, `EFF102`, `EFF103`, `EFF106`, `EFF109`, `EFF110`, `EFF114`, `DATA101`, `OPT` |
| Calls | which functions a call reaches across modules, and what they do (summaries propagated over the call graph) | `EFF101`, `EFF109`, `EFF110`, `EFF112`, `EFF114`, `EFF115`, `EFF116`, `EFF117`, `EFF118`, `EFF201`, `MUT103`, `MUT108`, `MUT110`, `MUT120`, `MUT112`, `MUT113`, `MUT119`, `MUT201`–`MUT204`, `MUT208` |
| Aliases | which names, iterators, and views refer to one object; whether it is unique to its frame and of an exact builtin type | `MUT202`, `MUT201`, `MUT204`, `MUT108`, `MUT110`, `MUT120`, `MUT112`, `MUT119`, `EFF107`, `EFF109`, `EFF110`, `EFF112`, `OPT101`–`OPT130` |
| Effects | which blocking, network, file, or database work runs, from the catalog of library behavior | `EFF101`–`EFF106`, `EFF201`, `DATA101` |
| State | which attributes and containers a function reads, writes, or mutates, and who may do so | `MUT101`, `MUT107`, `MUT108`, `MUT110`, `MUT120`, `MUT111`, `MUT112`, `MUT113`, `MUT201`–`MUT204`, `MUT208` |
