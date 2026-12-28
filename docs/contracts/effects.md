# Effect boundaries

`effect-boundaries` lists the I/O, writes, reads, and calls the code its `scopes` name must not
reach. [Contracts](index.md) lists every kind and the keys they share.

## `effect-boundaries`

```toml
[[tool.heki.effect-boundaries]]
name = "pure-render"
scopes = ["*.render", "*.render_module_code", "pkg.domain.*"]
forbid = ["blocking"]
forbid-writes = ["DataModel.*", "DataType.*"]
allow-calls = ["pkg.logging.*"]
message = "render entry points must not mutate model state"

[[tool.heki.effect-boundaries]]
name = "decisions-read-final-facts"
scopes = ["pkg.model._decisions.*"]
forbid-reads = ["DataType.is_optional", "DataModel._additional_imports"]
forbid-calls = ["GenerationStore.*"]

[[tool.heki.effect-boundaries]]
name = "pass-sort-base-classes"
scopes = ["pkg.parser.passes.sort_base_classes"]
allow-writes = ["DataModel.base_classes"]
forbid-writes = ["DataModel.*", "DataModelFieldBase.*", "DataType.*"]

[[tool.heki.effect-boundaries]]
name = "portable-generation"
scopes = ["pkg.generate.*"]
forbid = ["reads-environment", "import-probes"]
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | its first scope | The boundary's name in reports ([Naming a contract](index.md#naming-a-contract)). |
| `scopes` | `[]` | Modules, classes, or functions whose functions must stay inside the boundary. Nested functions are included, and so are the body of a class a pattern names and the body of a module a pattern names (`pkg.gen`, `pkg.*`, below). A [function table](advanced.md#function-tables) selects code by its keys and leaves out what its `exclude` names (`{ modules = ["shop.*"], exclude = ["shop.settings"] }`, [Leaving part of a scope out](#leaving-part-of-a-scope-out)). A passed-to table names the functions and lambdas the calls of a callable pass to one of its parameters (`{ passed-to = "pkg.passes.PassSpec", parameter = "when" }`, [Functions and lambdas a call passes](#functions-and-lambdas-a-call-passes)). |
| `exclude` | `[]` | Patterns or [function tables](advanced.md#function-tables) whose code every entry of `scopes` leaves out, with the code nested in it, as the `exclude` of a table does (`exclude = ["shop.settings"]`, [Leaving part of a scope out](#leaving-part-of-a-scope-out)). |
| `forbid` | `[]` | What the scope functions must not reach (tokens below). |
| `forbid-writes` | `[]` | `Class.attr` entries (and `Class[*]` items) whose writes the scope functions must not reach: a reached write of one that `allow-writes` does not name is reported, once per written `Class.attr`. `Class.attr["key"]` names one entry, `Class[*]` / `Class["key"]` the items of a container class, `pkg.api.HANDLERS` a name of a module's namespace, and an [attribute table](advanced.md#attribute-tables) the members of the classes it selects, as in `write-owners`. An attribute pattern (`Class.*`) does not name the items. |
| `forbid-reads` | `[]` | `Class.attr` entries whose reads the scope functions must not reach: a reached read of one that `allow-reads` does not name is reported, once per read `Class.attr` or name. Reads as `read-owners` sees them, also inside property getters. A container entry or items target is a configuration error. An [attribute table](advanced.md#attribute-tables) names the members of the classes it selects, as in `read-owners` (`{ classes = { modules = ["pkg.state"], exclude = ["pkg.state.ArgsView"] }, attributes = "*" }`). An entry can also name an attribute of a module outside the project by its full name (`sys.platform`, `os.environ`, below), or a name of a project module ([below](#names-of-a-project-module-in-read-entries)). |
| `forbid-calls` | `[]` | Functions, methods, or classes the scope functions must not call, matched as the `targets` of `call-owners`. Building a dataclass runs the `__post_init__` its generated `__init__` calls, and `User.model_validate_json(text)` an `__init__` the model defines. A pydantic validator runs where a call validates the input of its model (`User(...)`, `User.model_validate(...)`), also a call that a library makes of what it is handed (`pool.submit(User, row)`): the effects, writes and calls in it count there, for the first 64 validators of a model. An entry naming the validator itself matches only the code that names it. An entry can also name a function or class outside the project by its full name (`os.getenv`, `platform.*`, below). |
| `allow-writes` | `[]` | `Class.attr` writes (and `Class[*]` items) or attribute tables the boundary allows of those `forbid-writes` names. Needs `forbid-writes`. |
| `allow-reads` | `[]` | `Class.attr` reads, attribute tables, names of a project module, or attributes of a module outside the project, the boundary allows of those `forbid-reads` names. Needs `forbid-reads`. |
| `allow-calls` | `[]` | Functions, classes, modules, or ecosystem symbols whose effects are allowed: paths through them are not followed, calls of them are no `forbid-calls` violation, and what a function of the standard library changes of its argument (`random.shuffle(order.tags)`) is no violation where the entry names it. A [function table](advanced.md#function-tables) names a method and its overrides in the project subclasses of a class (`{ subclasses-of = ["pkg.Base"], methods = "run" }`). A method of a protocol or of a base class allows the calls through a value typed with it ([Calls through a protocol or a base class](#calls-through-a-protocol-or-a-base-class)). |
| `fresh-objects` | `"allow"` | `"allow"` or `"report"`: whether a write that constructs the object it writes (as in `write-owners`) counts as a write of the boundary, and for `mutates-params` whether an initializer filling its own `self` changes a parameter. |
| `references` | `"ignore"` | `"ignore"`, `"calls"`, `"calls-and-bases"`, or `"all"`, as for `call-owners`: whether a reference handing a `forbid-calls` entry on (and a class statement naming one among its bases, and any other use of its value) counts as a call of it. |
| `unresolved` | `"ignore"`, with `pure` in `forbid` `"report"` | `"ignore"` or `"report"`: whether the boundary also reports, under `EFF201`, what it cannot judge in its scopes' reach: a call heki resolves to no function (also a function a worker or a builtin is handed to run), a function it does not model (`eval`, a body too large) or whose body only a stub declares, a call of an abstract method no project class implements, a write of an attribute `forbid-writes` names on an object of unknown class or under a name computed at run time, and a read of one `forbid-reads` names on an object of unknown class, or under a name computed at run time (`getattr(x, name)`, a `__dict__` key heki cannot read, the `__dict__` used whole) on an object that may be of one of their classes. On an object of unknown class an entry ending in a glob (`Live._*`) matches only the names its classes have from project code, as an ownership target does ([Globs on objects of unknown class](ownership.md#globs-on-objects-of-unknown-class)). An access that `allow-writes` or `allow-reads` names for every class it may be of is allowed (`*.updated_at`), and a name computed at run time written in a project module's namespace (`vars(api).clear()`, `setattr(api, name, v)`) when an `allow-writes` entry names every name of that module (`pkg.api.*`). A call that may run more functions than heki follows (eight) is judged when `allow-calls` names every one of them. Each kind is one report per scope function, at the first one with its chain. The JSON output lists every site of a call or write report ([Output Formats](../output-formats.md#what-an-effect-boundary-cannot-judge)). |
| `message` | none | The help of every report of the boundary. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allow-calls`, `allow-writes`, and `allow-reads` that allowed no effect the boundary forbids. See [Unused allowances](governance.md#unused-allowances). |

| `forbid` token | Forbids |
| -------------- | ------- |
| `net`, `db`, `fs`, `subprocess` | a call that uses the network, a database, the file system, or a child process, on whichever thread and awaited or not: `requests.get`, `httpx.AsyncClient.get` and `asyncio.open_connection` are `net` |
| `io` | the four, and waiting (`asyncio.sleep`, an `asyncio.Lock`), writing output (`print`, a log record, a warning), `blocking-sync`, and `sleep` |
| `spawns` | starting code that runs on beside the function: a thread, a process, or a background task (`asyncio.create_task`, `TaskGroup.start_soon`, `BackgroundTasks.add_task`) |
| `global-state` | changing state that was there before the call and is no parameter ([below](#state-from-before-the-call)) |
| `unknown` | calling a library function the ecosystem catalog says nothing of ([below](#libraries-the-catalog-does-not-know)) |
| `pure` | everything a pure function does not do ([below](#a-pure-core)): `io`, `spawns`, `global-state`, `unknown`, `mutates-params`, `reads-environment`, `import-probes`, `writes-environment-variables`, `nondeterminism`, and making a client (`httpx.AsyncClient()`). `unresolved` is then `"report"` unless the boundary sets it |
| `blocking-net`, `blocking-db`, `blocking-fs`, `blocking-subprocess`, `blocking-sync`, `sleep` | that blocking effect, as the ecosystem catalog tags the calls: `requests.get` is `blocking-net`, `sqlite3.Connection.execute` `blocking-db`, `open` `blocking-fs`, `subprocess.run` `blocking-subprocess`, `threading.Lock.acquire` `blocking-sync`, `time.sleep` `sleep` |
| `blocking` | all six blocking effects |
| `mutates-params` | changing a parameter in place (for a method, `self` is a parameter). An `__init__` filling its own `self` counts only with `fresh-objects = "report"` |
| `reads-environment` | reading the environment the program runs in: calling or reading what the ecosystem catalog tags `environment` (below), such as the environment variables, the platform, the interpreter, and the installed packages. It does not include import probes (`import-probes`) |
| `reads-environment-variables` | reading the environment variables of the process, a part of `reads-environment`. That is a call of `os.getenv`, `os.getenvb`, `os.path.expandvars`, `os.path.expanduser`, `pathlib.Path.home`, `pathlib.Path.expanduser`, or `shutil.which`, and a read of `os.environ` or `os.environb` (an item, `get`, a loop over it, `in`, `copy`, `items`). Listed with `reads-environment`, these reads are reported once, under `reads-environment` |
| `import-probes` | an import probe: an `import` inside a `try` with an `except` clause naming `ImportError` or `ModuleNotFoundError`, which finds out what is installed. A function's probes are one report under `import-probes`, apart from its other reads of the environment |
| `writes-environment-variables` | changing the environment variables of the process: calling `os.putenv` or `os.unsetenv`, and changing an entry of `os.environ` or `os.environb` (below) |
| `nondeterminism` | calling what gives a value that changes from run to run: the time of the call (`time.time`, `datetime.datetime.now`) or a random value (`random.random`, `uuid.uuid4`), as the ecosystem catalog tags them (below) |

The tokens answer two questions. `net` asks whether a function does I/O at all, and
`blocking-net` whether it holds the calling thread meanwhile. An awaited
`httpx.AsyncClient.get` is `net` and not `blocking-net`. Code that must not do I/O forbids
`io`, and code that runs on an event loop forbids `blocking`. A call both tokens name is one
report, under `net`.

A scope that must not use environment variables forbids `reads-environment-variables` and
`writes-environment-variables`. `reads-environment` also forbids reading the platform, the
interpreter, and the installed packages.

### What `effect-boundaries` reports

A boundary judges each function of its scopes, private ones included, and the bodies of the
modules and classes its scopes name. A function is reported when it reaches what the boundary
forbids, in its own body or through any number of calls of project code outside the scopes, once
for each kind. The report is at the forbidden call, read, or write in the function's body, or at
its call that starts the shortest chain to one, with the chain
(`` `retry` reaches sleep (`time.sleep` via `shop.util.pause`) ``). What it reaches through a
call of another scope function is reported in that function only. Boundaries take no `attribution`
([Where an access is judged](ownership.md#where-an-access-is-judged)). What a function reaches is:

- a call of what a `forbid` token names, as the ecosystem catalog tags the functions outside the
  project (`time.sleep`, `os.getenv`, `random.random`, a library's network call).
- a write of what `forbid-writes` names, a read of what `forbid-reads` names, and a call of what
  `forbid-calls` names, as `write-owners`, `read-owners` and `call-owners` see them.
- an import probe, only when `forbid` holds `import-probes`.

A run without a report of the boundary says that no function of its scopes reaches what it
forbids through the calls heki resolves, in the code heki reads. With `unresolved = "report"`,
a call heki resolves to no function is reported too. Code run from a string (`exec`) is outside
it, with these:

These are not seen by default:

- what runs inside a function `allow-calls` names, as heki does not follow the calls into it.
- a function handed on to be called later (`run_later(sleep_a_while)`). A scope function handed
  on so is judged by itself.
- a write to an object the same call chain has just constructed. `fresh-objects = "report"`
  counts it.
- a call heki resolves to no function (`fn()` of a parameter, `client.fetch()` on an object of
  unknown class) and a function it does not model (`eval`). `unresolved = "report"` reports them.
- an access of an attribute that runs code no call shows: a property with a setter or a deleter
  (`order.status = "paid"`), a class with `__getattr__` or `__setattr__`, a descriptor.
  `unresolved = "report"` reports it, and so does `pure`, but for a property whose functions only
  read and store an attribute of the object: where the access reads the property, none that
  `forbid-reads` names, nor one that `forbid-writes` names in the getter.
- a call of a function outside the project that the ecosystem catalog says nothing of, as in a
  library heki does not know. The token `unknown` reports it, alone or as a part of `pure`.
  `io` and `net` do not: under them, such a call passes without a word.

These are not seen under any key:

- what an access of an attribute runs on an object of unknown class, or under a name computed at
  run time (`setattr(order, name, value)`). Annotate the parameter with its class.
- a special method of the project that an operator (`a + b`), the right operand of a comparison, a
  conversion to text or a number (`f"{order}"`, `int(order)`), a hash (`{order: 1}`) or an
  unpacking (`first, last = rows`) runs, and one that a builtin runs on its arguments or their
  items (`list(rows)`, `sorted(rows)`, `print(order)`). `heki inspect` does not see it either. What
  `for`, a comprehension, `yield from`, `await`, `with` and `async with` run of the class of their
  value is seen, and so is what [the other operations heki
  follows](ownership.md#how-contracts-report) run.
- a function of which heki knows nothing, handed over where the library takes text or a function:
  in `re.sub(pattern, new, text)` an untyped `new` counts as text. Annotated as a `Callable`, it is
  a call that cannot be resolved.
- a function handed to the standard library in a container (the `converters` of `ConfigParser`),
  by `**` of a mapping that differs by branch, to `shutil.rmtree`, to a call that returns what the
  function returns (`Context.run(f)`, `operator.call(f)`), to a logging filter, or to run in
  another interpreter, and the commands of `tkinter` widgets.
- a change such a function makes to the arguments that `ThreadPoolExecutor(initargs=)`,
  `ThreadPool` or `_thread.start_new_thread` hands it.

### A pure core

`pure` keeps a package to functions that compute: what they give depends on their arguments
alone, and a caller sees nothing else change. I/O comes in through ports, which `allow-calls`
names:

```toml
[[tool.heki.effect-boundaries]]
name = "core-is-pure"
scopes = ["app.core.*"]
exclude = ["app.core.ports"]
forbid = ["pure"]
allow-calls = ["app.core.ports.*"]
```

```python
# app/core/ports.py
class Orders(Protocol):
    async def load(self, order_id: int) -> float: ...

# app/rates.py
RATES: dict[str, float] = {}

async def rate(currency: str) -> float:
    async with httpx.AsyncClient() as client:
        response = await client.get(f"https://rates.example/{currency}")
    RATES[currency] = float(response.text)
    return RATES[currency]

# app/core/service.py
async def total(orders: Orders, order_id: int) -> float:
    return await orders.load(order_id)

async def total_in(orders: Orders, order_id: int, currency: str) -> float:
    return await orders.load(order_id) * await rate(currency)
```

`total` is pure but for its port. `total_in` has one report for each thing it does:

```text
app/core/service.py:10:48: EFF201 [error, heuristic] `total_in` changes global state (`RATES` via `app.rates.rate`), which effect boundary `core-is-pure` forbids
app/core/service.py:10:48: EFF201 [error, heuristic] `total_in` reaches net (`httpx.AsyncClient.get` via `app.rates.rate`), which effect boundary `core-is-pure` forbids
app/core/service.py:10:48: EFF201 [error, heuristic] `total_in` makes a client (`httpx.AsyncClient` via `app.rates.rate`), which effect boundary `core-is-pure` forbids
```

- A port needs no implementation in the project: a call through it is allowed by the name the
  protocol or the base class declares. A plain parameter that is called (`clock()`) has no name
  to allow. Type it with a protocol, or set `unresolved = "ignore"`.
- Allowing a function does not allow the methods of what it returns.
  `allow-calls = ["builtins.open"]` still reports the `read` of the file.
- `heki inspect` (experimental) judges one function the same way, without a contract
  ([Coding agents](../coding-agents.md#what-a-function-does-heki-inspect-experimental)).
- In code that exists, most reports are of `unknown` and of calls heki cannot resolve. Start
  with one package, allow the libraries it computes with, and keep the rest in a
  [baseline](../adoption.md#ratchet-baselines).

### State from before the call

`global-state` forbids changing what a function neither makes nor is passed. A function that
does so gives its caller a result it does not return:

- a name of a module bound again under `global`, or through the module (`settings.debug = True`).
- the object a module's name holds, changed in place (`REGISTRY[key] = value`,
  `sys.path.append(d)`), also by a function it is handed to (`add_to(REGISTRY)`).
- an attribute of a class (`Config.level = 2`, or a write through `cls` in a classmethod).
- what an attribute of a class holds, also through an instance (`self.entries[key] = 1`), where the
  class body binds the name (`entries = {}`) and no method gives the instance its own.
- an object another function keeps and returns (`find(key).done = True` where `find` returns an
  item of a table), also one that a coroutine gives, a generator yields, or a new list holds
  (`for user in active_users(): user.seen = True`). The report says `an object it neither makes
  nor is passed`.
- an object heki cannot place, where a function changes the parameter that gets it. The report
  says the same. An argument that lands in `*args` or `**kwargs`, or is unpacked with a star, is
  not followed. Neither is an item (`map(add, rows)`), a default that is no literal
  (`def add(row, into=[])`), what a helper calling its argument passes on, or what a generator or
  a coroutine that runs past the call making it gets from a variable (`list(steps(ROWS))`).
- the state of the process (`os.chdir`, `os.umask`, `locale.setlocale`), also by an API the
  function is handed to (`pool.submit(os.chdir, d)` on a thread).

No change of global state is a change of an object the call made, or of a parameter, which
`mutates-params` forbids. A nested function that binds a variable of the enclosing one again
(`nonlocal`) changes none either. One that changes the object such a variable holds changes what
the enclosing function gave it: where `add` is nested in `fill(rows)` and runs `rows.append(r)`,
`fill` changes its parameter `rows` once it calls `add`. Called by another function, `add` changes
an object that function neither makes nor is passed. A module body fills the names of its own
module, which counts for no change. A change of `os.environ` is reported under
`writes-environment-variables` when the boundary forbids that too.

heki does not see a change a library makes behind a call of its own (`random.seed`,
`logging.getLogger().setLevel`), one of an object a library returns, or one made through a new
object that keeps it (`Cart(items).add(1)`, where `add` appends to `items`).

### Libraries the catalog does not know

`unknown` reports a call of a library function heki has no entry for, once per scope function and
library:

```text
`show` reaches a call of `jinja2` whose effects the ecosystem catalog does not give (`jinja2.Template` via `app.views.page`), which effect boundary `core` forbids
```

There are two ways to answer it. Say what one function does in
[`[[tool.heki.ecosystem]]`](../configuration.md#ecosystem-knowledge-toolhekiecosystem), with
`effects = []` for nothing, or allow the whole library with `allow-calls = ["jinja2.*"]`. The
second also allows the I/O of a library that does some, so the help offers it only for a
library the catalog lists no I/O of.

Of the standard library, only modules that do I/O (`asyncio`, `socket`, `urllib.request`,
`sqlite3`, `gzip`) can be unknown, for a function without an entry. heki takes the functions of
the others it has no entry for to do nothing.

### What runs later

A coroutine, a generator, a lazy iterator and an unstarted worker do nothing where they are
made. An effect boundary counts what they do in the function that makes them, unless nothing in
it reads the object again:

- `def load(): return fetch()` of a coroutine function `fetch` does what `fetch` does, as
  `await fetch()` and `asyncio.gather(fetch())` do. So does a function that returns a generator,
  `map(f, xs)`, `Path.glob`, `asyncio.to_thread(work)` or `threading.Thread(target=work)`.
- `rows()` as a statement of its own, or `t = threading.Thread(target=work)` with no use of `t`,
  does nothing.
- a call of a client library the ecosystem catalog lists that hands out a lazy result
  (`client.list_blobs("b")`, `httpx2.stream("GET", url)`) counts where it is called, whether or
  not the result is read.
- in another process, what a function reads and its I/O count. Its changes are those of a copy.
- a function handed to a call of the standard library that runs it counts where that call is
  written: one the call runs at once (`re.sub(pattern, work, text)`, `json.dumps(x, default=work)`,
  `heapq.nlargest(3, rows, key=work)`) and one it keeps to run later (`loop.call_soon(work)`,
  `atexit.register(work)`, `ExitStack.callback(work)`, `defaultdict(work)`).

### Calls through a protocol or a base class

A call through a value typed with a protocol (`repo: OrderRepo`) runs one of the project classes
that implement it, so a boundary follows the call into each of them. A core that may do I/O
only through its ports allows the port's methods by name. A call through a value typed with the
port is then allowed, whatever adapter runs, and nothing past it is followed:

```toml
[[tool.heki.effect-boundaries]]
name = "core-is-pure"
scopes = ["app.core.*"]
forbid = ["blocking", "nondeterminism"]
allow-calls = ["app.core.ports.OrderRepo.load", "app.core.ports.Clock.now"]
```

```python
# app/core/service.py
def pay(repo: OrderRepo, clock: Clock, order_id: int) -> float:
    total = repo.load(order_id)          # allowed: OrderRepo.load
    repo.save(order_id, total)           # EFF201: save is not allowed
    return clock.now()                   # allowed: Clock.now
```

The same holds for a method of a base class that subclasses override (an `abc.ABC` port), called
through a parameter or an attribute of `self` typed with the base class, or an item of a loop
over a list of them. A call of an adapter itself (`SqlOrderRepo(conn).load(1)`) is judged by
the adapter's method, and a direct `sqlite3` or `time.time` call in the core is reported.

### Names of a project module in read entries

A `forbid-reads` or `allow-reads` entry can name a name a project module binds,
such as a registry or a `ContextVar` that holds run state, as a `read-owners` target does
([Names of a module's namespace](ownership.md#names-of-a-modules-namespace)): `pkg.tables.REGISTRY`
when `pkg.tables` is a project module, and `pkg.tables.*` for every name of `pkg.tables` and of
the modules below it. A [table of module names](advanced.md#tables-of-module-names) names one
name in each module of a glob, `{ modules = ["pkg.*"], names = ["REGISTRY"] }`. Otherwise the
entry is a `Class.attr` entry, and one naming no class is an
[entry that matches nothing](governance.md#entries-that-match-nothing) as before.

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.tables.has_entries", "pkg.tables.over_limit"]
forbid-reads = ["pkg.tables.*"]
allow-reads = ["pkg.tables.LIMIT"]
```

```python
# pkg/tables.py
REGISTRY: dict[str, int] = {}
LIMIT = 3


def has_entries() -> bool:
    return bool(REGISTRY)  # EFF201


def over_limit() -> bool:
    return LIMIT > 1
```

- A read is one `read-owners` counts: `pkg.tables.REGISTRY` or `getattr(tables, "REGISTRY")`
  through the module object, and an import of the name with each load of what it binds. A load
  of the name in a function or lambda of the module binding it reads it too, which
  `read-owners` does not count: the boundary keeps its scope from the module's state wherever
  the scope is. So does a class body's load of a name the body binds later, or after its `del`:
  Python looks it up in the module's globals, never in an enclosing function's variable of the
  same name. A name loaded only to be called there (`run_pass(name)`) is a call, and a local
  of the same name is no read.
- A report names the entry as configured, or for a glob the name read
  (`gate:reads:pkg.tables.REGISTRY` for `pkg.tables.*`).

Outside the project, `forbid-calls`, `forbid-reads`, and `allow-reads` entries name symbols by
their full dotted name, starting with the top-level module: `os.getenv` matches a call of `os.getenv` (also
`from os import getenv`, `import os as o`), `platform.*` every function of `platform`, and
`sys.platform` a read of `sys.platform` (also `from sys import platform`, or `import sys as s`
and `s.platform`). A dotted suffix (`getenv`) or a leading glob (`*.getenv`) never
names a symbol outside the project, so an entry for project functions keeps its meaning.
An entry of `forbid-calls` or `allow-calls` that starts with a module outside the project names
its members only (`resource.*` is no method `Planner.resource`, and `time.*` is not the class
`datetime.time`, [as in the owner contracts](ownership.md#symbols-outside-the-project)).
`forbid-reads = ["sys.*"]` with `allow-reads = ["sys.platform"]` reports every read of an
attribute of `sys` but `sys.platform`, each under the name read (`b:reads:sys.maxsize`). The
module itself (`import sys`, `sys` in `sys.maxsize`) is no attribute of it.
`<external>._*` names the private members of every module and class outside the project, as for
the [owner contracts](ownership.md#symbols-outside-the-project), whose rules for calls and reads these
entries follow. Only a call or a read
heki resolves counts: an attribute read by name (`getattr(sys, name)`) or on an object of unknown
origin is not reported.

`reads-environment` needs no targets. The ecosystem catalog tags these calls: `os.getenv`,
`os.getenvb`, the functions of `platform` that describe the machine or the interpreter
(`platform.system`, `platform.machine`, `platform.python_version`, ...),
`importlib.util.find_spec`, `importlib.import_module`, `importlib.metadata.version`,
`importlib.metadata.distribution`, `shutil.which`, and `sysconfig.get_config_var`. It tags these
reads: `os.environ`, `os.environb`, `os.name`, `sys.platform`, `sys.version`,
`sys.version_info`, `sys.hexversion`, `sys.implementation`, and `sys.flags`. An entry set
`excluded = true` (`[[tool.heki.ecosystem]]`, below) is never reported. A call on
`os.environ` (`os.environ.get("X")`) is a read of `os.environ`. `reads-environment-variables`
forbids the four of them that read the environment variables, `os.getenv`, `os.getenvb`,
`os.environ`, and `os.environb`. One report per scope function and token names the first read
it reaches and counts every one, and its baseline target is the token (`reads-environment`).

`importlib.import_module(name, package)` and `importlib.util.find_spec(name, package)` read the
environment unless the module they import is established to be the project's own:

- every text `name` may hold names a module of the project (`"pkg.config"`, a module constant,
  either of two such texts) that the import finds in the project, or starts with a package of
  the project and a dot (`f"pkg.parser.{name}"`, `"pkg.parser." + name`, `"pkg.%s" % name`)
  under which it finds only modules of the project (below).
- a relative name (`".config"`, `f"..parser.{name}"`) is anchored at `package`: a text the code
  fixes, or the module's own `__package__` or `__name__`.
- the call is not inside a `try` with an `except` clause naming `ImportError` or
  `ModuleNotFoundError`: the code expects the import to fail.

Python finds the modules under a package on its `__path__`, the package's own directory unless
code changes it. heki follows what the modules of the project do to the `__path__` of a package,
its own in its `__init__.py` or another's through an import (`plugins.__path__`, `from plugins
import __path__`):

- adding directories after the package's own (`__path__.append(d)`, `__path__.extend(ds)`,
  `__path__ += ds`, `__path__ = __path__ + ds`, `__path__ = pkgutil.extend_path(__path__,
  __name__)`, also on `__import__("pkgutil")`, and `pkg_resources.declare_namespace`) leaves the
  package's own modules found first, but any other name under the package may be an installed
  module.
- any other change (`__path__ = [d]`, `__path__.insert(0, d)`, a slice store, `del __path__`), or
  a use heki does not follow (the list handed to a function other than a builtin that only reads
  it and `pkgutil.iter_modules`, `walk_packages`, or `extend_path`, returned, or stored
  elsewhere), may take any name under the package elsewhere, its own modules included. So may a
  package whose `__init__.py` heki cannot read.

Reading the path (iterating it, `__path__[0]`, `len(__path__)`, `pkgutil.iter_modules(__path__)`)
changes nothing. A module is found in the project when each package along its name leads the
import there first: heki takes the project's top-level packages to be found in the project, a
regular package of the project is found before the directories added after its parent's own,
and a directory without `__init__.py` is a namespace package with a portion in each directory of
its parent's path, in that order. A name under a package holds only modules of the project when
the packages along it lead to the project's directories alone and no package under it changes
its path: `f"pkg.{name}"` reads the environment once a package anywhere under `pkg` changes its
`__path__`, while a change in another package does not affect it.

A name heki cannot tell (a parameter, `"pkg" + name`, a namespace package without
`__init__.py`) stays a read of the environment, and so does an import of a module the project
does not have. A `forbid-calls` entry naming `importlib.import_module` matches every call of it.

`writes-environment-variables` needs no targets either. A variable the process sets for itself is
inherited by every child process it starts later, and a change through `os.environ` is also
what every later `os.getenv` reads (`os.putenv` changes the process environment only, not
`os.environ`), so a library function that sets one changes what code far from it does,
depending on the order the calls ran in. Binding another mapping to the name
(`os.environ = {}`) changes no variable and is not reported. The
ecosystem catalog tags the calls `os.putenv` and `os.unsetenv`, and the mappings `os.environ`
and `os.environb`, whose entries a function changes by an item store or `del`, by an in-place
method (`update`, `pop`, `setdefault`, `clear`, `popitem`, `|=`), or by a patch call of a test
(`monkeypatch.setenv`, `monkeypatch.delenv`, `monkeypatch.setitem(os.environ, ...)`,
`mock.patch.dict(os.environ, ...)`). A copy (`os.environ.copy()`, `{**os.environ, "K": v}`)
passed to a child process as `env=` writes nothing. `allow-calls` names the callees that
may set the environment (a project function outside the scopes, or `os.putenv` itself). A
function the scopes select is checked itself, whatever `allow-calls` says. One report per
scope function names the first write it reaches and counts every one.

```toml
[[tool.heki.effect-boundaries]]
name = "library-sets-no-env"
scopes = ["app.core.*"]
forbid = ["writes-environment-variables"]
allow-calls = ["app.proc.run_child"]
```

- Each scope function is checked through any number of calls.
- A module body, what runs when the module is imported, is checked where a scope names the
  module: `pkg.gen` (the functions, the classes, and the body of `pkg.gen`, not its submodules),
  `pkg.*` (of `pkg` and every module under it), or the body alone, `pkg.gen.<module>`. The body
  is checked as a scope function is (its module-level reads, calls, import probes, and writes).
  Reports name it `<module>`.
- The code of a `class` statement the module body runs (its bases, keywords, and body, not its
  decorators) is the class's, not the module body's. It is checked as a scope function is
  where a scope names the class or its module, and reports name the class (`Legacy`, or
  `Legacy.Inner` for a class nested in it), also for a body too large for heki to model. An
  `exclude` entry naming the class takes it out with its methods. A class a function makes is
  the code of that function. A class and a function of one name (one in each branch of an `if`)
  are both checked where a scope names that name.
- A violation inside another scope function is reported there only, once.
- One report per scope function and forbidden kind (or target) stands for every distinct site of
  it that the function reaches.

### Values that change from run to run

`nondeterminism` needs no targets either. It forbids calling a function whose value differs
from call to call or from run to run on the same machine, so that the code under the scopes
gives the same output for the same input. The ecosystem catalog tags these calls of the
standard library:

- the clock: `time.time`, `time.monotonic`, `time.perf_counter`, `time.process_time`,
  `time.thread_time`, `time.clock_gettime` (each with its `_ns` form),
  `datetime.datetime.now`, `datetime.datetime.utcnow`, `datetime.datetime.today`,
  `datetime.date.today`, and `uuid.uuid1`, `uuid.uuid6`, `uuid.uuid7`, which are built from it.
- random values: the functions of `random` that draw from its hidden generator
  (`random.random`, `randint`, `randrange`, `choice`, `choices`, `shuffle`, `sample`,
  `uniform`, `getrandbits`, `randbytes`, `gauss`, and the other distributions), the
  construction of `random.SystemRandom`, the functions of `secrets` that draw
  (`secrets.token_bytes`, `token_hex`, `token_urlsafe`, `choice`, `randbelow`, `randbits`,
  `secrets.SystemRandom`), `os.urandom`, `os.getrandom`, and `uuid.uuid4`.

These are not tagged:

- a generator the code seeds (`random.Random(seed)` and its methods), and `random.seed`,
  `getstate`, and `setstate`, which make a sequence repeatable.
- the functions deterministic in their arguments: `uuid.uuid3`, `uuid.uuid5`, `uuid.uuid8`,
  and `secrets.compare_digest`.
- the forms that read the clock or draw a value only when an argument is left out:
  `time.localtime()`, `time.gmtime()`, `time.ctime()`, `time.asctime()`, `time.strftime(fmt)`,
  `random.Random()` without a seed, and Firestore's `collection.document()` without an id.
- what is the same on every call of one run and describes where the program runs:
  `time.timezone`, `time.tzname`, `uuid.getnode`, `os.getpid`, and `threading.get_ident`.
- `time.sleep`, which gives no value (`sleep` forbids it).

A function handed on without a call (`clock=time.time` as a default argument, the way a clock is
injected) is not reported. One report per scope function names the first call it reaches and
counts every one, with the verb of that call:

```text
pkg/core.py:8:12: EFF201 (effect-boundary-violation) [error, heuristic] `total` reads the clock (calls `time.perf_counter` via `pkg.core.elapsed`), which effect boundary `pure-core` forbids
pkg/core.py:16:15: EFF201 (effect-boundary-violation) [error, heuristic] `label` draws a random value (calls `uuid.uuid4`), which effect boundary `pure-core` forbids
```

The baseline target of the report is the token, `nondeterminism`, so an entry does not move when
the first call changes. `allow-calls` names a source a boundary accepts
(`allow-calls = ["uuid.uuid4"]`), or the project function that wraps it. `reads-environment`
is the other half of reproducible output: it forbids what the program finds where it runs, the
same on every call of one run on one machine, and no call carries both tags. A boundary for
output that is the same on every machine and every run forbids both, and a scope function
reaching both gets one report for each:

```toml
[[tool.heki.effect-boundaries]]
name = "pure-core"
scopes = ["app.core.*"]
forbid = ["reads-environment", "nondeterminism"]
allow-calls = ["app.ids.new_id"]
```

A library outside the standard library adds its calls with the `nondeterminism` key of
[`[[tool.heki.ecosystem]]`](../configuration.md#ecosystem-knowledge-toolhekiecosystem),
`"clock"` or `"random"`, and `nondeterminism = false` takes a call off for the whole project:

```toml
[[tool.heki.ecosystem]]
symbol = "pendulum.now"
nondeterminism = "clock"

[[tool.heki.ecosystem]]
symbol = "numpy.random.rand"
nondeterminism = "random"
```

A row names a library function only. A project function needs none: heki follows its body and
reports the call inside it. `excluded = true` also takes a call off, but drops its other effects
too.

For the order of a set of strings, which changes from run to run through hash randomization, enable
[`EFF112`](../rules/set-order-output.md).

### Leaving part of a scope out

`exclude` beside `scopes` takes code out of the boundary:

```toml
[[tool.heki.effect-boundaries]]
name = "environment-only-in-settings"
scopes = ["shop.*"]
exclude = ["shop.settings"]
forbid = ["reads-environment"]
```

```python
# shop/settings.py
import os

DEBUG = os.environ.get("DEBUG") == "1"

def load_rate() -> float:
    return float(os.environ["RATE"])

# shop/core/tax.py
from shop.settings import load_rate

def tax(amount: float) -> float:
    return amount * load_rate()
```

No code in `shop` or in a module below it reads the environment, except the code of
`shop.settings`: its module body, `load_rate`, and any function added to it later. The `exclude`
of the boundary takes its entries out of every entry of `scopes`, patterns and tables, with the
code nested in what they name. A [function table](advanced.md#function-tables) in `scopes` has an
`exclude` of its own, which takes code out of that table only:
`scopes = [{ modules = ["shop.*"], exclude = ["shop.settings"] }, "shop.settings.load_rate"]`
leaves the module body of `shop.settings` out and keeps `load_rate` in.

Taking code out of the scope does not allow what it does. `tax` is in the scope and calls
`load_rate()`, which reads `os.environ["RATE"]`. Reported: the call `load_rate()` in `tax`, with
the chain to the read. Not reported: the `DEBUG = ...` line and the body of `load_rate`. To allow
the call as well, add `allow-calls = ["shop.settings.load_rate"]`.

`exclude = ["shop.settings.<module>"]` takes out only the module body of `shop.settings`
(`<module>` is the name heki gives a module's body, as `heki inspect` prints it), so `load_rate`
stays in the scope and its read is reported. The call in `tax` is then a call of another
function of the scope, which reports its own read, so it is not reported again. The old `"shop.settings:[!<]*"`
(every function of the module but its body) is a configuration error whose help shows
`{ modules = ["shop.settings"], exclude = ["shop.settings.<module>"] }`.

### Functions and lambdas a call passes

A passed-to table in `scopes`, `{ passed-to = "pkg.passes.PassSpec", parameter = "when" }`, names
every function and lambda the calls of the class, function, or method `passed-to` pass to its
parameter `parameter`, by keyword or at the position the callable's signature gives it, in every
module of the project and wherever in the module the call is (in a display, a module constant, a
loop, a function). `passed-to` names the callable where it is defined, by its full dotted name, and
a name a module re-exports (`pkg.PassSpec` when `pkg/__init__.py` imports it) names the same
callable. The calls may name it as their module imports it (`PassSpec`, `specs.PassSpec`). A method
is named through its class (`pkg.events.Registry.register`): its calls are the calls of a method of
that name on the class, a project subclass, or an instance of one, as heki types the receiver
(`registry.register("done", on=save)`, `self.register(...)` in a subclass). An argument counts
for the parameter every method the call may run on such a receiver binds it to, past the
receiver, when the method `passed-to` names has that parameter. A receiver typed as a base of the
class may be another class's instance, so its calls are not selected, and a call heki does not
resolve (more overrides of the method than it follows) passes nothing. The parameters of a lambda
passed to a method take their classes from a `lambda-parameters` table naming the method and the
parameter, not from the method's annotation ([below](#types-of-the-lambdas-parameters)). A
lambda bound to a local first counts when the call passes that local. The boundary
judges the selected functions and lambdas as it judges a scope function, and the other arguments
of the call (`run` below) are not in the scope:

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = [{ passed-to = "pkg.passes.PassSpec", parameter = "when" }]
forbid-reads = ["Parser.*", "State.*"]
allow-reads = ["Parser.config", "State.with_import"]
```

```python
# pkg/passes.py
@dataclass(frozen=True)
class PassSpec:
    name: str
    run: Callable[[Parser, State], object]
    when: Callable[[Parser, State], bool] | None = None


PASSES = (
    PassSpec("option", lambda self, s: run_pass(self, s), when=lambda self, _: self.config.flag),
    PassSpec("fact", lambda self, s: run_pass(self, s), when=lambda self, _: bool(self.results)),  # EFF201
    PassSpec("state_fact", lambda self, s: run_pass(self, s), when=lambda _, state: bool(state.models)),  # EFF201
)
```

What a call passes to the parameter is selected as follows:

- a lambda, and, when its body is one call of project functions (`lambda self, s: run_pass(self,
  s.models)`), those functions: the callee reports its effects where it is defined and the lambda
  what its own body runs (the reads of its parameters, the calls inside the arguments). A lambda
  whose result is anything else (a conditional expression, `and` / `or`, a call of a value heki
  cannot tie, a class constructed, another lambda) stays as written and reports what it calls;
- a project function or method named directly (`run_pass`, `steps.run_pass`, `Steps.build`);
- a bound method (`steps.build`): every implementation the class heki gives the receiver may run;
- a `functools.partial` object of one of these;
- the argument of a call of a project function whose signature returns its parameter's type,
  written with a type variable of its module (`def late(function: Callable[Q, R]) ->
  Callable[Q, R]`, `def keep(value: T) -> T`): `late(run_pass)` and, called through its module,
  `model.late(run_pass)` select `run_pass`. heki reads the signature, not the wrapper's body, so
  a wrapper typed this way that runs other code is read as passing its argument on, and the
  effects of its own code stay outside the scope.

A selected function is a scope function as an entry naming it would make it: its reports carry
its own file and qualified name, wherever it is defined, and a class passed there (which the call
constructs) is not selected. The functions and lambdas defined in it belong to its scope, as for
a named scope, so a passed factory covers the callback it returns. The lambdas of one function
are one function to the reports, so a read repeated in several of them is one report with more
sites, and what the lambdas no scope selects do (their calls, reads, writes, and changes of their
parameters) counts for none.

```toml
[[tool.heki.effect-boundaries]]
name = "run"
scopes = [{ passed-to = "pkg.passes.PassSpec", parameter = "run" }]
forbid-reads = ["Parser.*"]
allow-reads = ["Parser.config"]
```

```python
# pkg/passes.py
PASSES = (
    PassSpec("fact", run=steps.collect),  # EFF201 in pkg/steps.py, where `collect` reads `Parser.results`
    PassSpec("late", late(steps.collect)),  # the same function, through an identity-typed wrapper
)
```

The table selects every call of the callable: it has no filter on the other arguments. To hold one
row of a table of calls to its own rule, check its argument values in a test that reads the calls
with `ast`. A passed-to table takes `passed-to` and `parameter` only, each a string. One whose
`passed-to` names no class, function, or method of the project, or whose `parameter` the callable
does not have (the warning names the parameters it has), matches nothing ([Entries that match
nothing](governance.md#entries-that-match-nothing)). So does one whose calls pass no function or
lambda heki can tie there: the warning says how many values passed there it cannot tie. A method
named through a module-level instance (`pkg.events.registry.register`) matches nothing either: the
warning names it through its class. A scope string naming lambdas
(`"pkg.gates:<lambda>"`, `"pkg.gates:GATES:<lambda>"`) or what a call passes
(`"pkg.passes:PassSpec(when)"`, with `<lambda>` or an argument filter) is a configuration error:
lambdas are named through the call they are passed to.

#### Types of the lambdas' parameters

Every parameter of a lambda passed to a parameter of a project callable annotated `Callable[[A, B],
R]` takes its class from the annotation by position, scope or not: a module function's parameter,
a dataclass or `NamedTuple` field (as the generated constructor binds it, a subclass's annotation
of a field winning), and an `__init__` parameter. `X | None` and `Optional[X]` count as `X`, and
`Callable[..., R]` types nothing. A lambda that its function also calls, returns, or passes on
elsewhere keeps a class only where every use gives it the same one. A `lambda-parameters` table
naming the callable and the parameter types the parameters instead.

A `[[tool.heki.lambda-parameters]]` table gives the classes of the parameters of the lambdas the
calls of a callable, in any module, pass to one of its parameters, by position, for an annotation
that gives them none, such as the type variables of a generic class (`Callable[[P, S], bool]` in a
`PassSpec(Generic[P, S])`), and for the lambdas passed to a method, which only a table types.
`passed-to` and `parameter` name the callable and its parameter as a passed-to table of `scopes`
names them (a method through its class, `pkg.events.Registry.register`), and `classes` lists the
classes. Each entry of `classes`
is a class or protocol, as the lambdas' module names it or by its full dotted name, or
`MODULE.GLOB`, every class the module `MODULE` declares whose name the glob matches
(`pkg.state.*`, `pkg.state.*State`). `_` or `""` leaves its position as it is. A parameter is
typed as an annotation of that class, or of the union of the classes a pattern matches, would type
it, so the read, call, and write rules see through it. A pattern of more than eight classes types
nothing, as such a union does. The entries win over the annotation, and when two tables select one
lambda, the first wins.

The table belongs to no contract. The types are facts about the lambdas, so `read-owners`,
`call-owners`, `write-owners`, and every effect boundary see the lambdas with these types, whether
or not a boundary selects them. A `read-owners` contract with `unresolved = "report"` reports a
read through the lambda's parameter as `MUT206` (class unknown) until a table types it, then as
`MUT203` on `Parser`. Running `heki check --update-baseline` once after adding a table is expected.
An entry of `classes` naming no class of the lambdas' module is a configuration error. A table
whose `passed-to` names no class, function, or method of the project, or whose `parameter` the
callable does not have, types nothing: `unmatched-contract-entries` names it at its line, as it
names such a passed-to table of `scopes` ([Entries that match
nothing](governance.md#entries-that-match-nothing)). So does one whose calls pass no lambda
there, a function passed by its name included. The tables may be written in the main configuration file and in the files `include` lists. The
`lambda-parameters` key of an effect boundary and of its defaults table, and the `self-type` key
before it, are removed: the error shows the tables to write, one for each passed-to table of the
boundary's `scopes`.

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = [{ passed-to = "pkg.passes.PassSpec", parameter = "when" }]
forbid-reads = ["Parser.*", "pkg.state.State.*"]
allow-reads = ["Parser.config", "pkg.state.State.with_import"]

[[tool.heki.lambda-parameters]]
passed-to = "pkg.passes.PassSpec"
parameter = "when"
classes = ["Parser", "pkg.state.*"]
```

```python
# pkg/tables.py
PASSES: tuple[PassSpec[Parser, State], ...] = (
    PassSpec("option", run_pass, when=lambda self, _: self.config.flag),
    PassSpec("fact", run_pass, when=lambda self, _: bool(self.results)),  # EFF201
)
EXPLICIT = (PassSpec[Parser, State]("explicit", run_pass, when=lambda self, _: bool(self.results)),)  # EFF201
```

A call through a subscripted project class (`PassSpec[Parser, State](...)`) passes its lambdas to
the class as `PassSpec(...)` does, unless the project defines the subscript (a `__class_getitem__`
of the class, or a metaclass), which may return another class. A subscript of anything else
(`HANDLERS[kind](...)`) calls an item, which names no callable.

## `path-boundaries`

The `path-boundaries` contract and its rule `EFF202` were removed. A configuration with a
`path-boundaries` table is an error (exit code 2). A fixture that is the only code reading the
files below a directory, and a [project test](project-checks.md) over the code of the tests, keep
the tests off them.
