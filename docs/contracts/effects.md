# Effect and path boundaries

`effect-boundaries` lists the I/O, writes, reads, and calls the code its `scopes` name must not
reach, and `path-boundaries` the files below a directory that code must not read, copy, or list.
[Contracts](index.md) lists every kind and the keys they share.

## `effect-boundaries`

```toml
[[tool.heki.effect-boundaries]]
name = "pure-render"
scopes = ["*.render", "*.render_module_code", "pkg.domain.*"]
forbid = ["writes-targets", "blocking"]
write-targets = ["DataModel.*", "DataType.*"]
allowed-callees = ["pkg.logging.*"]
message = "render entry points must not mutate model state"

[[tool.heki.effect-boundaries]]
name = "decisions-read-final-facts"
scopes = ["pkg.model._decisions.*"]
forbid = ["reads-targets", "calls"]
read-targets = ["DataType.is_optional", "DataModel._additional_imports"]
call-targets = ["GenerationStore.*"]

[[tool.heki.effect-boundaries]]
name = "pass-sort-base-classes"
scopes = ["pkg.parser.passes.sort_base_classes"]
allow-writes = ["DataModel.base_classes"]
write-universe = ["DataModel.*", "DataModelFieldBase.*", "DataType.*"]

[[tool.heki.effect-boundaries]]
name = "portable-generation"
scopes = ["pkg.generate.*"]
forbid = ["reads-environment"]
import-probes = "report"
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | `""` | The boundary's name in reports. |
| `scopes` | `[]` | Modules, classes, or functions whose functions must stay inside the boundary. Nested functions are included, and so is the body of a module a pattern names (`pkg.gen`, `pkg.*`, below). A [function table](index.md#function-tables) selects code by its keys and leaves out what its `exclude` names (`{ modules = ["shop.*"], exclude = ["shop.settings"] }`, [Leaving part of a scope out](#leaving-part-of-a-scope-out)). Lambdas are named with `<lambda>` ([Lambda scopes](#lambda-scopes)), and the functions the calls of a module pass to a parameter with `MODULE:CALLABLE(PARAM)` ([Scopes a call passes](#scopes-a-call-passes)). |
| `forbid` | `[]` | What the scope functions must not reach (tokens below). |
| `lambda-parameters` | `[]` | The classes of the parameters of the lambdas the lambda scopes select, by position: a class or protocol as their module names it or by its full dotted name, or a pattern of the classes of a module (`pkg.state.*`). `_` or `""` leaves a position as it is. The types belong to the lambdas, not to the boundary: every contract kind reads them ([below](#lambda-scopes)). A defaults table gives it only to the boundaries with a lambda or call-argument scope ([Lambda scopes](#lambda-scopes)). |
| `write-targets` | `[]` | `Class.attr` targets of `writes-targets`, required with it. `Class.attr["key"]` names one entry, `Class[*]` / `Class["key"]` the items of a container class, and `pkg.api.HANDLERS` a name of a module's namespace, as in `write-owners`. |
| `read-targets` | `[]` | `Class.attr` targets of `reads-targets`, required with it: reads as `read-owners` sees them, also inside property getters. A container entry or items target is a configuration error. An entry can also name an attribute of a module outside the project by its full name (`sys.platform`, `os.environ`, below), or a name of a project module ([below](#names-of-a-project-module-in-read-entries)). |
| `call-targets` | `[]` | Functions, methods, or classes of `calls`, required with it, matched as the `targets` of `call-owners` (also with an argument list). An entry can also name a function or class outside the project by its full name (`os.getenv`, `platform.*`, below). |
| `write-universe` | `[]` | `Class.attr` entries (and `Class[*]` items): a reached write of one that `allow-writes` does not name is reported, once per written `Class.attr`. An attribute pattern (`Class.*`) does not name the items. |
| `allow-writes` | `[]` | `Class.attr` writes (and `Class[*]` items) the boundary allows, exempt from `write-targets` too. Needs `write-universe`. |
| `read-universe` | `[]` | `Class.attr` entries, or names of a project module ([below](#names-of-a-project-module-in-read-entries)): a reached read of one that `allow-reads` does not name is reported, once per read `Class.attr` or name, in every form `reads-targets` follows. |
| `allow-reads` | `[]` | `Class.attr` reads, or names of a project module, the boundary allows, exempt from `read-targets` too. Needs `read-universe`. |
| `allowed-callees` | `[]` | Functions, classes, modules, or ecosystem symbols whose effects are allowed: paths through them are not followed, and calls of them are no `calls` violation. |
| `exempt-decorators` | `[]` | Decorators (`{ name = "pytest.mark.allow_fail", reasons = "required" }`) that exempt the functions they mark when they state a reason: they are allowed callees, and a scope function carrying one is not searched. See [Exempting decorators](governance.md#exempting-decorators). |
| `fresh-objects` | `"allow"` | `"allow"` or `"report"`: whether a write that constructs the object it writes (as in `write-owners`) counts as a write of the boundary. |
| `references` | `"ignore"` | `"ignore"`, `"calls"`, `"calls-and-bases"`, or `"reads"`, as for `call-owners`: whether a reference handing a `call-targets` entry on (and a class statement naming one among its bases, and any other use of its value) counts for `calls`. |
| `import-probes` | `"allow"` | `"allow"` or `"report"`: whether `reads-environment` also forbids an import probe, an `import` inside a `try` with an `except` clause naming `ImportError` or `ModuleNotFoundError`. `"report"` without `reads-environment` is a configuration error. |
| `include-overrides` | `false` | `true`: a `scopes` or `allowed-callees` entry naming a method (`Class.method`, `module.Class.method`) also names the methods of that name in the project subclasses of `Class`, with the scopes nested in them. See [Allowed and forbidden functions](ownership.md#allowed-and-forbidden-functions). |
| `unresolved` | `"ignore"` | `"ignore"` or `"report"`: whether the boundary also reports, under `EFF201`, what it cannot judge in its scopes' reach: a call heki resolves to no function (also a function a worker or a builtin is handed to run), a function it does not model (`eval`, a body too large) or whose body only a stub declares, a write of an attribute `write-targets` or `write-universe` names on an object of unknown class or under a name computed at run time, and a read of one `read-targets` or `read-universe` names on an object of unknown class, or under a name computed at run time (`getattr(x, name)`, a `__dict__` key heki cannot read, the `__dict__` used whole) on an object that may be of one of their classes. On an object of unknown class an entry ending in a glob (`Live._*`) matches only the names its classes have from project code, as an ownership target does ([Globs on objects of unknown class](ownership.md#globs-on-objects-of-unknown-class)). An access that `allow-writes` or `allow-reads` names for every class it may be of is allowed (`*.updated_at`), and a name computed at run time written in a project module's namespace (`vars(api).clear()`, `setattr(api, name, v)`) when an `allow-writes` entry names every name of that module (`pkg.api.*`). A call that may run more functions than heki follows (eight) is judged when `allowed-callees` names every one of them. Each kind is one report per scope function, at the first one with its chain. The JSON output lists every site of a call or write report ([Output Formats](../output-formats.md#what-an-effect-boundary-cannot-judge)). |
| `message` | none | The help of every report of the boundary. |
| `fail` | `true` | `true`: the reports of this contract make `heki check` (and `--watch`) exit with code 1, whatever their tier and severity. `false` keeps the contract advisory. See [Failing on a contract](index.md#failing-on-a-contract). |
| `baseline` | `"allow"` | `"never"`: a [baseline](../adoption.md#ratchet-baselines) holds none of the reports of this contract. See [Keeping a contract out of the baseline](governance.md#keeping-a-contract-out-of-the-baseline). |
| `unused-allowances` | `"ignore"` | `"warning"` or `"error"`: `heki check` over the whole project reports each entry of `allowed-callees`, `allow-writes`, `allow-reads`, and `exempt-decorators` that allowed no effect the boundary forbids. See [Unused allowances](governance.md#unused-allowances). |
| `allowance-reasons` | `"optional"` | `"required"`: every entry of `allow-writes` and `allowed-callees` comes from a group with a reason. See [Reasons for allowances](governance.md#reasons-for-allowances). |

| `forbid` token | Forbids |
| -------------- | ------- |
| `blocking-net`, `blocking-db`, `blocking-fs`, `blocking-subprocess`, `blocking-sync`, `sleep` | that blocking effect |
| `blocking` | all six blocking effects |
| `mutates-params` | changing a parameter in place (for a method, `self` is a parameter) |
| `writes-targets` | writing a `write-targets` attribute |
| `reads-targets` | reading a `read-targets` attribute |
| `calls` | calling a `call-targets` function or class |
| `reads-environment` | reading the environment the program runs in: calling or reading what the ecosystem catalog tags `environment` (below), and import probes with `import-probes = "report"` |
| `writes-environment` | changing the environment variables of the process: calling `os.putenv` or `os.unsetenv`, and changing an entry of `os.environ` or `os.environb` (below) |
| `nondeterminism` | calling what gives a value that changes from run to run: the time of the call (`time.time`, `datetime.datetime.now`) or a random value (`random.random`, `uuid.uuid4`), as the ecosystem catalog tags them (below) |

### Names of a project module in read entries

A `read-targets`, `read-universe`, or `allow-reads` entry can name a name a project module binds,
such as a registry or a `ContextVar` that holds run state, as a `read-owners` target does
([Names of a module's namespace](ownership.md#names-of-a-modules-namespace)): `pkg.tables.REGISTRY`
when `pkg.tables` is a project module, and `pkg.tables.*` for every name of `pkg.tables` and of
the modules below it. Otherwise the entry is a `Class.attr` entry, and one naming no class is an
[entry that matches nothing](governance.md#entries-that-match-nothing) as before.

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.tables:GATES:<lambda>"]
read-universe = ["pkg.tables.*"]
allow-reads = ["pkg.tables.LIMIT"]
```

```python
# pkg/tables.py
REGISTRY: dict[str, int] = {}
LIMIT = 3

GATES = (
    ("registry", lambda self, _: bool(REGISTRY)),  # EFF201
    ("limit", lambda self, _: LIMIT > 1),
)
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

Outside the project, `call-targets` and `read-targets` entries name symbols by their full dotted
name, starting with the top-level module: `os.getenv` matches a call of `os.getenv` (also
`from os import getenv`, `import os as o`), `platform.*` every function of `platform`, and
`sys.platform` a read of `sys.platform` (also `from sys import platform`, or `import sys as s`
and `s.platform`). A dotted suffix (`getenv`) or a leading glob (`*.getenv`) never
names a symbol outside the project, so an entry for project functions keeps its meaning.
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
`os.environ` (`os.environ.get("X")`) is a read of `os.environ`. One report per scope function
names the first read it reaches and counts every one.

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
does not have. A `call-targets` entry naming `importlib.import_module` matches every call of it.

`writes-environment` needs no targets either. A variable the process sets for itself is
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
passed to a child process as `env=` writes nothing. `allowed-callees` names the callees that
may set the environment (a project function outside the scopes, or `os.putenv` itself). A
function the scopes select is checked itself, whatever `allowed-callees` says. One report per
scope function names the first write it reaches and counts every one.

```toml
[[tool.heki.effect-boundaries]]
name = "library-sets-no-env"
scopes = ["app.core.*"]
forbid = ["writes-environment"]
allowed-callees = ["app.proc.run_child"]
```

- Each scope function is checked through any number of calls.
- A module body, what runs when the module is imported, is checked where a scope names the
  module: `pkg.gen` (the functions and the body of `pkg.gen`, not its submodules), `pkg.*` (of
  `pkg` and every module under it), or the body alone, `pkg.gen.<module>`. The body is checked as a scope function is (its
  module-level reads, calls, import probes, and writes), and the bodies of its classes, which
  run with it, count for what they take from outside the project (environment reads and
  writes, import probes, and the external `call-targets` and `read-targets`) and for their reads
  of the project's globals that `read-universe` names, not for their other effects.
  Reports name it `<module>`.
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
- the forms that read the clock only when an argument is left out: `time.localtime()`,
  `time.gmtime()`, `time.ctime()`, `time.asctime()`, `time.strftime(fmt)`, and `random.Random()`
  without a seed.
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

The baseline target of the report is the token, `pure-core:nondeterminism`, so an entry does not
move when the first call changes. `allowed-callees` names a source a boundary accepts
(`allowed-callees = ["uuid.uuid4"]`), or the project function that wraps it. `reads-environment`
is the other half of reproducible output: it forbids what the program finds where it runs, the
same on every call of one run on one machine, and no call carries both tags. A boundary for
output that is the same on every machine and every run forbids both, and a scope function
reaching both gets one report for each:

```toml
[[tool.heki.effect-boundaries]]
name = "pure-core"
scopes = ["app.core.*"]
forbid = ["reads-environment", "nondeterminism"]
allowed-callees = ["app.ids.new_id"]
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

A [function table](index.md#function-tables) in `scopes` takes code out of the boundary with
`exclude`:

```toml
[[tool.heki.effect-boundaries]]
name = "environment-only-in-settings"
scopes = [{ modules = ["shop.*"], exclude = ["shop.settings"] }]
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
`shop.settings`: its module body, `load_rate`, and any function added to it later. `exclude` takes
code out of the table it is in. Another entry of `scopes` that names `shop.settings` puts it back.

Taking code out of the scope does not allow what it does. `tax` is in the scope and calls
`load_rate()`, which reads `os.environ["RATE"]`. Reported: the call `load_rate()` in `tax`, with
the chain to the read. Not reported: the `DEBUG = ...` line and the body of `load_rate`. To allow
the call as well, add `allowed-callees = ["shop.settings.load_rate"]`.

`exclude = ["shop.settings.<module>"]` takes out only the module body of `shop.settings`
(`<module>` is the name heki gives a module's body, as `heki inspect` prints it), so `load_rate`
stays in the scope and its read is reported. The call in `tax` is then a call of another
function of the scope, which reports its own read, so it is not reported again. The old `"shop.settings:[!<]*"`
(every function of the module but its body) is a configuration error whose help shows
`{ modules = ["shop.settings"], exclude = ["shop.settings.<module>"] }`. `exclude` is a key of a
table of `scopes`, not of the boundary: `exclude = [...]` beside `scopes` is an unknown key whose
help shows the table, and a table of `scopes` reads no `source`.

### Lambda scopes

A `scopes` entry ending in `:<lambda>` names lambdas: `pkg.gates:<lambda>` every lambda of the
module `pkg.gates` (in its functions and class bodies too), and `pkg.gates:GATES:<lambda>` the
lambdas the module-level value `GATES` holds in its tuple, list, set, or dict display, nested
displays included. The boundary judges their bodies as it judges a function's. A lambda's first
parameter is typed by the boundary's `lambda-parameters`, or else by the annotation of the value
holding it, which gives the lambda's place a `Callable[[Parser, ...], R]`:

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.gates:GATES:<lambda>"]
lambda-parameters = ["Parser"]
read-universe = ["Parser.*"]
allow-reads = ["Parser.config"]
```

```python
GATES = (
    ("option", lambda self, _: self.config.flag),
    ("fact", lambda self, _: bool(self.results)),  # EFF201: reads `Parser.results`
)
```

Without `lambda-parameters`, `GATES: tuple[tuple[str, Callable[[Parser, object], bool]], ...]` types `self`
the same way: a tuple by position (or `tuple[X, ...]` by its item), a list, set, or sequence by its
item, and a dict or mapping by its key or value, also inside `Final`. Only the lambdas a lambda
scope selects are typed, and when two boundaries type one lambda, the first in the configuration
wins. The lambdas of one function are one function to the reports, so a read repeated in several of
them is one report with more sites, and what the lambdas no scope selects do (their calls, reads,
writes, and changes of their parameters) counts for none. An entry whose module has no lambda, or
whose value holds none, matches nothing ([Entries that match
nothing](governance.md#entries-that-match-nothing)).

`pkg.passes:PassSpec(when)<lambda>` names the lambdas written in the module `pkg.passes`, the
module whose code holds the lambdas and the calls, passed to the parameter `when` of the callable
`PassSpec`, by keyword or at the position the callable's signature gives `when`, wherever in that
module the call is (in a display, a module constant, a function). `PassSpec` itself may be
defined in another module.
`PassSpec` is named as the module names it (`PassSpec`, `specs.PassSpec`) or by its full dotted
name, and the call names it directly. A lambda bound to a local first counts when the call passes
that local. The parentheses tell this form from `MODULE:VALUE:<lambda>`, so no entry of that
form changes meaning. `<lambda>` keeps the lambdas among the functions the calls pass there
([Scopes a call passes](#scopes-a-call-passes)). Other lambdas of the call (`run` below) are not
in the scope:

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.passes:PassSpec(when)<lambda>"]
read-universe = ["Parser.*", "State.*"]
allow-reads = ["Parser.config", "State.with_import"]
```

```python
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

Every parameter of a lambda passed to a parameter of a project callable annotated `Callable[[A, B],
R]` takes its class from the annotation by position, scope or not: a module function's parameter,
a dataclass or `NamedTuple` field (as the generated constructor binds it, a subclass's annotation
of a field winning), and an `__init__` parameter. `X | None` and `Optional[X]` count as `X`, and
`Callable[..., R]` types nothing. A lambda that its function also calls, returns, or passes on
elsewhere keeps a class only where every use gives it the same one. `lambda-parameters`, when
set, types the parameters instead.

`lambda-parameters` gives the classes of the selected lambdas' parameters by position, for an
annotation that gives them none, such as the type variables of a generic class
(`Callable[[P, S], bool]` in a `PassSpec(Generic[P, S])`). Each entry is a class or protocol, as
the lambdas' module names it or by its full dotted name, or `MODULE.GLOB`, every class the module
`MODULE` declares whose name the glob matches (`pkg.state.*`, `pkg.state.*State`). `_` or `""`
leaves its position as it is. A parameter is typed as an annotation of that class, or of the union
of the classes a pattern matches, would type it, so the read, call, and write rules see through it.
A pattern of more than eight classes types nothing, as such a union does. The entries win over the
annotation. The types are facts about the selected lambdas, so they are not limited to the table
that sets them: `read-owners`, `call-owners`, `write-owners`, and every other effect boundary or
contract kind see the lambdas with these types. A `read-owners` contract with `unresolved = "report"` reports a read through the lambda's
parameter as `MUT206` (class unknown) until any boundary types it, then as `MUT203` on `Parser`.
Running `heki check --update-baseline` once after adding the key is expected. The key on a boundary without a lambda or call-argument scope is a configuration
error, as is an entry naming no class of the lambdas' module. Set in
`[tool.heki.effect-boundaries-defaults]`, it goes only to the boundaries with such a scope, so one
defaults table can type the lambdas of many boundaries next to boundaries over named functions.
The `self-type` key of earlier releases is removed: `self-type = "Parser"` is now written
`lambda-parameters = ["Parser"]`.

```toml
[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["pkg.tables:PassSpec(when)<lambda>"]
lambda-parameters = ["Parser", "pkg.state.*"]
read-universe = ["Parser.*", "pkg.state.State.*"]
allow-reads = ["Parser.config", "pkg.state.State.with_import"]
```

```python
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

### Scopes a call passes

Without `<lambda>`, `pkg.passes:PassSpec(run)` names every function the calls of `PassSpec` in
the module `pkg.passes` pass to its parameter `run`, found as for the lambda form (by keyword or
by position, in a display, through `PassSpec[...]`):

- a lambda, as `PassSpec(run)<lambda>` selects it, and, when its body is one call of project
  functions (`lambda self, s: run_pass(self, s.models)`), those functions: the callee reports its
  effects where it is defined and the lambda what its own body runs (the reads of its parameters,
  the calls inside the arguments). A lambda whose result is anything else (a conditional
  expression, `and` / `or`, a call of a value heki cannot tie, a class constructed, another
  lambda) stays as written and reports what it calls;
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
a named scope, so a passed factory covers the callback it returns. `lambda-parameters` types the
lambdas among them:

```toml
[[tool.heki.effect-boundaries]]
name = "run"
scopes = ["pkg.passes:PassSpec(run)"]
read-universe = ["Parser.*"]
allow-reads = ["Parser.config"]
```

```python
# pkg/passes.py
PASSES = (
    PassSpec("fact", run=steps.collect),  # EFF201 in pkg/steps.py, where `collect` reads `Parser.results`
    PassSpec("late", late(steps.collect)),  # the same function, through an identity-typed wrapper
)
```

#### Rows a filter keeps

`pkg.passes:PassSpec(run, name="collect")` keeps the calls whose argument for `name` is a string
constant the glob `collect` matches, and selects what those calls pass to `run`; the other calls
of the module are not in the scope. The key is a parameter of the callable, passed by keyword or
at the position its signature gives it, and the constant is a literal or a module-level name bound
once to one (`NAME = "collect"`, also imported from another module). A call passing the key a
value of any other kind (a call's result, a name bound twice) is not kept. The entry holds `"`, so
TOML writes it in single quotes. With one boundary per row and the filter as its key, each row's
reports name its boundary, and `<lambda>` still keeps the lambdas among the selected values:

```toml
[[tool.heki.effect-boundaries]]
name = "pass:collect"
scopes = ['pkg.passes:PassSpec(run, name="collect")']
read-universe = ["Parser.*"]
allow-reads = ["Parser.config"]
```

```python
# pkg/passes.py
PASSES = (
    PassSpec("collect", run=steps.collect),  # EFF201 in pkg/steps.py
    PassSpec("render", run=steps.render),  # another row: not in the scope
)
```

An entry that selects no function matches nothing ([Entries that match
nothing](governance.md#entries-that-match-nothing)): the module makes no such call, no call passes
anything to the parameter, the filter keeps no call, or what the kept calls pass there is no
function heki can tie (an item of a table, a call's result), which the warning counts. Each
alternative of a brace group in the glob is judged by itself: `name="{collect,colect}"` keeps the
`collect` row and warns that the entry with `colect` matches nothing.

## `path-boundaries`

```toml
[[tool.heki.path-boundaries]]
name = "expected-outputs"
roots = ["tests/data/expected"]
scopes = ["tests.*"]
exempt-scopes = ["tests.conftest.*"]
forbid = ["read", "copy", "list"]
sanitizers = ["tests.conftest.stored_expected"]
```

Which files and directories below `roots` the functions of `scopes` must not read, copy, or list,
checked by [`EFF202`](../rules/path-boundary-violation.md) (experimental: the table's keys and what
it counts can still change). A call is reported when heki builds its path from a constant path at
or below a root: `__file__`, module constants (also imported ones), locals, `/`, `joinpath`,
`os.path.join`, `.parent`, a loop over a tuple or list display.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `roots` | `[]` | directories relative to the project root, with `/` between their names |
| `scopes` | `[]` | the functions checked (dotted patterns, as for `effect-boundaries`) |
| `exempt-scopes` | `[]` | the functions of `scopes` that are not checked |
| `forbid` | `[]` | the operations reported: `read`, `copy`, `list` |
| `sanitizers` | `[]` | project functions whose result may be read or copied, though it names a file below a root. Listing it is reported |
| `unresolved` | `"ignore"` | `"report"`: also report a call on a path heki cannot place (a parameter, another call's result, a path relative to the working directory) |
| `message` | none | the help of every report |
| `fail` | `true` | as for the other contracts ([below](index.md#failing-on-a-contract)) |
| `baseline` | `"allow"` | as for the other contracts ([below](governance.md#keeping-a-contract-out-of-the-baseline)) |
