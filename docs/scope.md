# Scope and Limitations

This page says what heki checks, what it leaves to other tools, where its knowledge comes from,
and what it does when it cannot tell. [Call Resolution](resolution.md) and [Assumptions and
Limits](assumptions.md) give every case this page summarizes.

## What heki covers

1. The core is what a program does across functions and modules, meaning effects, changes to
   state, aliasing, purity, and async and resource behavior. One file or one type cannot decide
   these.
2. Walls are contracts you write, or that [`heki recommend`](recommend.md) proposes, on who may
   write, read, call, reach an effect, and import what. Which modules may import which, and import
   cycles, are walls
   ([ADR-022](https://github.com/koxudaxi/heki/blob/main/docs/DESIGN_HISTORY_AND_ADR.md#adr-022)).
   heki's import rules ship as experimental, as the `import-boundaries` contracts and opt-in rules
   for import cycles, circular imports that fail, and imports of test code or of dependencies
   declared only for development or in an extra. Reading tach's and import-linter's contracts is
   planned.
3. Patterns and style that one file decides belong to linters such as Ruff and isort, and type
   correctness to type checkers.
4. An idea from another language's tools is taken when it fits the core or the walls and passes
   the evidence gate of counts on a corpus, real harm, and no false exact claim
   ([How a rule gets into heki](#how-a-rule-gets-into-heki)).
5. Framework knowledge enters as catalog data
   ([`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem)). heki has
   no rules written for one framework.

## Where heki fits

| Tool | Looks at | Example |
| ---- | -------- | ------- |
| A linter such as [Ruff](https://docs.astral.sh/ruff/) | Syntax and style, one file at a time | `time.sleep()` written directly in an `async def`; a discarded `asyncio.create_task(...)` |
| A type checker such as mypy, Pyright, Pyrefly, or ty | Whether values match their declared types | a `str` passed where an `int` is expected |
| An import-graph checker such as [tach](https://github.com/gauge-sh/tach) or [import-linter](https://github.com/seddonym/import-linter) | Which modules may import which | `app.api` importing `app.db` when the declared layers forbid it (planned in heki, these tools' contracts read as heki contracts, and which imports run while a module loads) |
| heki | What code does, not what types it has, meaning effects and aliases through any number of calls | an `async def` that reaches `requests.get` three helpers away; a model field written outside the store that owns it; an attribute `__hash__` reads changing after the object went into a `set` |

heki differs from these tools in what it models, effects and aliases. It leaves syntax and types to
the tools that model them, also as they grow. Where another tool covers part of a case, heki keeps
the rest. Ruff's `RUF006` reports discarded tasks, so `EFF107` reports only the tasks bound to a
variable. An `await` written directly in a `finally` body or an `__aexit__` with no shielded scope
around it is a single-file linter's check (flake8-async's `ASYNC102`), and `EFF118` adds what needs
the call graph, which awaits reach a cancellation checkpoint through helpers and which helpers and
callers shield them. [Design Philosophy](philosophy.md) says why heki is built this way and what
Python leaves open.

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

Each of these passes, because each tool sees one step.

| Command | Sees | Does not see |
| ------- | ---- | ------------ |
| `ruff check --select ASYNC,B,RUF,PERF,PL,SIM,FURB,S` | `requests.get` only when it is written in the `async def` itself | the call three helpers down |
| your type checker (`mypy app`, `pyright`, `pyrefly check`, `ty check`) | a `list[str]` passed where a `list[str]` is expected | that `add_default` changes `Model.fields` |
| `tach check` (with `app.api` → `app.users` → `app.clients` declared) | `app.api` importing `app.users`, which is allowed | what `load_user` does |

heki follows the call into `load_user` and the alias into `add_default`.

```console
$ heki check --output-format concise
app/api.py:5:12: EFF101 `app.users.load_user` always runs the waiting call `requests.get` on the event loop (3 calls down, on every path)
app/models.py:17:5: MUT201 [heuristic] `parse` writes `Model.fields` (through a helper) via `app.models.add_default` outside the write owners of `model-store`
Found 2 diagnostic(s) in 4 file(s).
note: 5 heuristic rule(s) are off; enable them with `--heuristic` or `lint.heuristic = true`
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
| Import order, required imports, import conventions, relative-import style, and the `lazy` policy of one file | a linter such as Ruff (`I`, `ICN`, `TID252`, `TID254`, `TID255`), or isort for the order |
| Dead code and duplicated code | Ruff or [vulture](https://github.com/jendrikseipp/vulture) |
| Constant-factor micro-optimizations, such as hoisting `re.compile` | no heki rule |

heki does not change your code's shape. It adds no decorators, contract types, or runtime checks,
and it does not compile or rewrite code at build time. It never runs or instruments your program,
and reads no profile of it.

## Where heki's knowledge comes from

| Source | What it tells heki | Extend it with |
| ------ | ------------------ | -------------- |
| Its own analysis | an SSA form of every function; aliases (copies, attributes, and the iterators and views derived from an object); what each function mutates and which effects it reaches, propagated over the project's call graph until nothing changes | - |
| A catalog of library behavior | `requests.get` blocks on the network; `asyncio.to_thread(fn)` and `@sync_to_async` run a function on another thread; `logging` calls are never reported; `sqlite3.connect()` returns a `Connection`; `threading.Lock` is a synchronous lock | [`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) |
| Contracts you declare | who may write, read, or call (`write-owners`, `read-owners`, `call-owners`); which returned objects are shared (`readonly-returns`); which changes must be announced (`invalidation`); which functions must not reach I/O or writes (`effect-boundaries`); which modules a module may import (`import-boundaries`) | [contracts](configuration.md#contracts) in the configuration |
| Type annotations, as hints only | which class an object has and which method a call reaches, so `session: Session` makes `session.execute(...)` a database call | annotations in your code |

heki does not analyze the source of the standard library or of installed packages, as the catalog
declares their effects. Contracts need no decorators, no special types, and nothing at run time.
The checking rules (`MUT`, `EFF`, `DATA`, `OPT112`, `OPT113`) use annotations. The rewriting rules
never read them, because a subclass can override any method ([Fixes and
Safety](fixes.md#what-a-fix-must-prove)).

### How a call is resolved

heki looks for the callee in local constructors and imports, then annotations, then the
attributes `__init__` or `__post_init__` assigns and the globals the module body assigns, then
the class hierarchy, up to eight overriding methods. It also follows container item types,
return annotations, `isinstance` narrowing, unions, and project `Protocol`s, and reads the
results of library calls from typeshed's stubs. [Call Resolution](resolution.md#resolution-order)
gives the order in full and every case.

## When heki cannot tell

A rewrite and an exact report make the same choice when information is missing, in opposite
directions, and a heuristic report makes it only for some premises.

| | A rewrite (`OPT` fix) | An exact report | A heuristic report |
| - | --------------------- | --------------- | ------------------ |
| Needs | a proof | every premise of its claim established | evidence, with some premises open |
| What heki cannot see | counts as shared and blocks the fix | stops the report | stops it for an unresolved call; does not stop it for the premises its rule page marks open |
| What you get | the diagnostic names the failed obligation (`[not auto-fixable: ...]`) | no report, a missed finding and never a guess | a report labelled `heuristic`, which can be wrong about the code |

[Rule Precision](precision.md#the-three-outcomes) shows the three outcomes (exact, heuristic, no
report) with a run of each. Each rule page lists the premises of its claim under "What a report
states", and which of them a heuristic report may not have established
([Rule Precision](precision.md)).

A report that crosses functions shows its call chain as related locations. heki does not follow a
call it cannot resolve, and these are the calls it cannot resolve.

- a value of type `Any`, or an unannotated parameter;
- a method name computed at run time;
- a call with more than eight possible overrides;
- a method no project class along a class's MRO defines, when a base of the class is a value heki
  cannot name where its class statement runs (`class Derived(base)` with `base` a parameter, a
  local, or a call's result), which may define it; such a class is no subclass of any project
  class either;
- a function outside the checked files that the catalog does not list.

A file that cannot be read or does not parse is reported (exit code 2), and every other file is
checked as usual. A file that does not parse cannot run either, so heki assumes nothing it would
do. It calls nothing, defines no subclass, and patches no `builtins`. Its module still owns its
name, so `import requests` reaches a project's own `requests.py`, and while that file does not
parse, the names under it resolve to nothing, never to the `requests` of the catalog.

Some cases stay quiet by design, such as a branch the caller's arguments switch off ([Cases that
stay quiet by design](assumptions.md#cases-that-stay-quiet-by-design)), and three budgets bound
the work on one function ([Function size budgets](assumptions.md#function-size-budgets)).

A heuristic report goes the other way for the premises its rule page marks open
([Assumptions and Limits](assumptions.md#open-premises-in-a-heuristic-report)).

Missed findings close as heki learns more.

| heki lacks | Add |
| ---------- | --- |
| the class of a value | an annotation |
| your blocking or offloading APIs | an entry in [`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) |
| the rules of your shared state | a [contract](configuration.md#contracts) |

## Known limitations

Each part below is a summary, and the pages it links give every case.

### Dynamic names

`setattr`, `getattr`, `delattr`, `vars(obj)`, and `obj.__dict__` are followed when the attribute
name is a constant (a literal, a `Final` string, a module-level string bound once, or a class
constant bound once), and not when the name is computed or another module or a subclass may rebind
it ([Call Resolution](resolution.md#dynamic-names)).

### Objects without a known class

Reads, writes, and calls through `Any` or unannotated parameters are not tied to a class, so
contracts on that class do not see them. A contract with `unresolved = "report"` reports them by
name (`MUT205` for writes, `MUT206` for reads, `MUT207` for method calls). A write in an
unannotated helper is still found where a caller passes it an object of a known class. [Call
Resolution](resolution.md#objects-without-a-known-class) says which values heki types, what a
value holding a function resolves to, and how stores join.

### Names the catalog does not list

Catalog lookups are exact. A class reached through another public name, a method the catalog does
not list, and objects reached through subscripts or framework attributes contribute no effect
until you add them with
[`[[tool.heki.ecosystem]]`](configuration.md#ecosystem-knowledge-toolhekiecosystem) ([Call
Resolution](resolution.md#names-the-catalog-does-not-list), with Django's managers).

### Other limits

| Limit | In short |
| ----- | -------- |
| [Properties](assumptions.md#properties) | a getter runs where its property is read; a property with a setter or a deleter is not followed |
| [Read-only types](assumptions.md#read-only-types) | `MUT110`, and the opt-in `MUT108` and `MUT120`, follow read-only annotations and views into helpers |
| [Generators and coroutines](assumptions.md#generators-and-coroutines) | a generator's body runs where it is iterated, and a coroutine where it is awaited |
| [Guards](assumptions.md#guards) | a guard counts only when it tests the function's own input in a form heki decides |
| [Separate scopes](assumptions.md#separate-scopes) | generator expressions and lambdas are functions of their own, and two lambdas in one function share one name |
| [Metaprogramming and frameworks](assumptions.md#metaprogramming-and-frameworks) | `__getattr__` proxies, metaclasses, classes created at run time, and framework machinery are not modeled |
| [Source encodings](assumptions.md#source-encodings) | UTF-8, Latin-1, and ASCII are read; a file declaring another encoding is reported and not checked |
| [Sizes known only at run time](assumptions.md#sizes-known-only-at-run-time) | a collection whose size depends on the input counts as large |
| [Callers outside the checked files](assumptions.md#callers-outside-the-checked-files) | contracts reason only about the callers heki sees |

### The target Python version

Results follow [`target-version`](configuration.md#top-level-settings), which defaults to the
oldest version `requires-python` admits.

- From Python 3.12, list, set, and dict comprehensions run in the enclosing function (PEP 709), so
  a comprehension inside a loop can be reported for `py312` and not for `py311`.
- From Python 3.14, annotations are evaluated lazily in `__annotate__` scopes (PEP 649).
- From Python 3.15, `sentinel` is a builtin (PEP 661). A `MUT118` report recommends it, and has a
  fix that uses it; for an older version it names `typing_extensions.sentinel`.
- The parser reads Python 3.15 syntax for every target version, so `lazy import` (PEP 810) is a
  lazy import also in code for an older version.
- Syntax newer than the target version is analyzed, not reported, as that is Ruff's check.

## Measured and not taken

These shapes were measured on the Stage 0-A corpus (378 packages, 30.75 million lines) and not
built. Each failed the bar for a default rule, which is at least 10 % of the judged sample harmful
and no false exact claim.

| Shape | Sites | Packages | Judged | Why not taken |
| ----- | ----: | -------: | ------ | ------------- |
| Late binding of loop variables | 132 closures beyond the 3,865 names Ruff B023 reports | 38 | every harmful one is already a B023 report | heki found none that B023 misses |
| Resource use after close | 289 | 80 | 8 % harmful, with false exact claims | left to runtime and review |
| Resource leaks across calls | 1,848 | 162 | 4 % harmful | about half are direct constructors that Ruff `SIM115` and Pylint `R1732` flag |
| Command-query separation (a `get_*`, `is_*`, or property that changes state) | 11,558 | 254 | 4 % harmful | most are caches heki does not see as caches |
| Dropped results of pure calls | 59,083 | 327 | no harm in the sample | the real bugs are `str` methods on `str` values, which pyright `reportUnusedCallResult` covers |
| Stale caches | 199 | 54 | 5 % harmful | Ruff B019 and Pylint W1518 flag the cache on a method |
| `asyncio.run` under a running loop | 71 | 12 | 1 of 25 judged right | nearly all are guarded by a test heki does not model |
| Writes lost in a child process | 62 | 27 | 4 % harmful | |
| `Popen` pipes left unread | 22 | 13 | 5 % harmful | |
| `CancelledError` swallowed | 466 | 62 | none harmful as judged | flake8-async `ASYNC103` and `ASYNC104` cover the shape |
| `BytesIO` read without a seek | 69 | 7 | | 57 of them one test suite; too rare |
| Opposite lock orders | 106 ordered pairs of named locks | 31 | no pair in opposite order | |
| An `except` clause that nothing in its `try` body raises, through its calls | 2,730 clauses for project exceptions, 3,597 for library ones | 157, 153 | of 60 judged, one was harmful, and that one is a one-statement shape | which exceptions a function can raise is planned as a `heki inspect` fact instead |

## How a rule gets into heki

heki only takes checks that need what it can prove. A proposed rule goes through four questions,
in order.

1. Can the syntax of one file decide it? Then it belongs in a linter such as Ruff.
2. Is it a type error, or can an annotation express it? Then it belongs in a type checker such as
   mypy, Pyright, Pyrefly, or ty. heki's part is to say where the code already keeps what such an
   annotation would state, so that the annotation can be written and the type checker checks it
   from then on (planned in [`heki recommend`](recommend.md),
   [ADR-023](https://github.com/koxudaxi/heki/blob/main/docs/DESIGN_HISTORY_AND_ADR.md#adr-023)).
3. Can one import statement decide it, by its order, its form, or a banned name? Then it belongs
   in a linter such as Ruff.
4. Does it need at least one of the proofs below? Only then is it a heki rule.

A heki rule is measured on a corpus and reviewed by hand before it is enabled by default. Where
another tool covers part of it, heki keeps only the rest (`EFF107` and Ruff's `RUF006`). An idea
from another language's tools goes through the same questions, and joins with counts on a corpus,
real harm in the reports, and no false exact claim.

The proofs heki can make lie on five axes.

| Axis | What heki establishes | Used by |
| ---- | --------------------- | ------- |
| Control flow | which statements can run after which, meaning CFG paths, loops and their bounds, and exception edges | `MUT106`, `MUT113`, `MUT208`, `EFF102`, `EFF103`, `EFF106`, `EFF109`, `EFF110`, `EFF114`, `DATA101`, `OPT` |
| Calls | which functions a call reaches across modules, and what they do (summaries propagated over the call graph) | `EFF101`, `EFF109`, `EFF110`, `EFF112`, `EFF114`, `EFF115`, `EFF116`, `EFF117`, `EFF118`, `EFF201`, `MUT103`, `MUT108`, `MUT110`, `MUT120`, `MUT112`, `MUT113`, `MUT119`, `MUT201` to `MUT204`, `MUT208` |
| Aliases | which names, iterators, and views refer to one object; whether it is unique to its frame and of an exact builtin type | `MUT202`, `MUT201`, `MUT204`, `MUT108`, `MUT110`, `MUT120`, `MUT112`, `MUT119`, `EFF107`, `EFF109`, `EFF110`, `EFF112`, `OPT101` to `OPT130` |
| Effects | which blocking, network, file, or database work runs, from the catalog of library behavior | `EFF101` to `EFF106`, `EFF201`, `DATA101` |
| State | which attributes and containers a function reads, writes, or mutates, and who may do so | `MUT101`, `MUT107`, `MUT108`, `MUT110`, `MUT120`, `MUT111`, `MUT112`, `MUT113`, `MUT201` to `MUT204`, `MUT208` |
