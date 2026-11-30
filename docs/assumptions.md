# Assumptions and Limits

This page gives in full the premises and assumptions every exact report rests on, and the shapes
heki does not follow. [Rule Precision](precision.md#assumptions) and [Scope and
Limitations](scope.md#known-limitations) summarize them.

## Premises of exact claims

The rules use these premises. A rule page lists those of its claim under "What a report states".

| Premise | What it states |
| ------- | -------------- |
| Resolves | A call is to the function shown, through the calls heki resolves ([How a call is resolved](scope.md#how-a-call-is-resolved)). Through a method call, every implementation the call can reach counts. A receiver typed by a `Protocol` is not resolved for an exact report, as its implementers are never a complete set. |
| Reaches on every path | Whenever the reported call returns, the effect has run, as each function on the chain reaches the next call on every path on which it returns. The claim is anchored at the reported call, so a branch around that call in its own function does not matter. |
| On every iteration | The statement runs on every iteration of the loop that completes. It does not when every way on from it leaves the loop, or when a first-iteration flag, a flag set once, or a lazy initialization the loop tests guards it. |
| Steps through an input | The loop iterates a named input, such as a parameter, an attribute of one, the rows of a query, or the lines of a file. |
| Data-sized (heuristic reports only) | The code does not fix the size or the number of iterations at 16 or fewer. heki counts a size it cannot bound as data-sized, so this premise is open whenever no bound is found. An exact report never claims a size. A bound of 16 or fewer only removes reports, and a larger fixed bound is no evidence either way. |

Each exact rule's premises are rows of one table, `crates/heki_rules/src/premises.rs`, which says
what each states and where heki decides it, the one place every rule reading it goes through. A
rule page lists its claim's premises under "What a report states" by those names (the
documentation build checks it), `heki rule --output-format json` prints them, and a report is
exact only when every premise of its rule's row is established.

A heuristic report of an exact claim can also say which premises of its row it left open, each
with a cause from a closed list kept next to the premise in the same table, which says what the
cause states and what closes it (an annotation, a change of the code, heki's catalog, or nothing
today). The causes come from the steps of the decision that made the report heuristic, each
premise evaluated on its own along the reported chain and loop, so they cannot disagree with its
tier. [`heki recommend`](recommend.md) counts the heuristic reports by these causes; no output
format of `heki check` and nothing in the language server shows them. The heuristic reports of
`EFF101`, `EFF103`, the eight `OPT` rewrite rules, `OPT113`, `DATA101`, `MUT110`, and `MUT114`
record them.

A proven size-dependent `OPT` rewrite, or an `OPT113` join whose premises all hold, over a loop
the data does not size is heuristic for "Trip count open", a condition of the exact tier that is
no premise. The claim holds, but the change pays off only over a loop the data sizes. The code
fixes the loop at more than 16 trips or caps it, or, for a rewrite, the loop's items are not the
data's as `EFF103`'s Origin establishes them (a loop over an attribute of `self`, a project
function's result, `range` of a configured number, or a `while` loop runs as many times as the
program has parts). The report records that condition, with its cause, in the same list as the
premises it left open, if any.

An exact report's message states its claim and the witnesses of its premises, nothing else. It
has no cost estimate such as "(N+1)", and no advice, which goes into the help.

### Open premises in a heuristic report

Where an exact report stops, a heuristic report goes the other way for the premises its rule
page marks open. A branch heki
cannot decide counts as taken, a loop in which heki cannot show that a call runs once counts as
running it on every iteration, and a size heki cannot bound counts as data-sized (the code does
not fix it at 16 items or fewer). A loop over a list that is small by its nature (the columns of a
table, a handful of options) is reported, as the report states a loop whose size the code does not
bound, and whether the loop is slow is the harm, which the rule cannot see. When an open premise is
false (a bound the code states that heki does not read, a call that cannot run on every
iteration), the report is wrong about the code, which is why it is heuristic. An exact report
never claims a size, as it names the input a loop steps through.

## Assumptions of exact claims

Exact claims hold in every run consistent with these ten assumptions ([ARCHITECTURE.md, section
3.4](https://github.com/koxudaxi/heki/blob/main/ARCHITECTURE.md)). A report that needs more is
heuristic.

### R1

The functions and classes on a call chain are not replaced at run time. A special method bound on
a class after its body (`__setattr__`, `__delattr__`, `__getattribute__`, `__getattr__`, a copy
hook) is bound under its own name. A store under a constant name (a string literal, or a module or
class name bound once to one), or under a name the storing function builds with constant text that
can still spell it, may bind it, and a store under a name of unknown value (a parameter, a loop
variable over `dir()`, `vars()`, or a mapping's keys, a value read from data, a module name bound
to a built string) is taken to bind none. This gives up `setattr(cls, name, hook)` binding
`__setattr__` through such a `name`. Code heki does not read is taken to bind none either, so a
class decorator outside the project, and a call or a closure the class is handed to, bind on it
only what the stores heki reads bind.

### R2

A value annotated `C` is an instance of `C` or of a project subclass. A premise that goes through
a method call holds only when every implementation in such a subclass has it. A value annotated
with a nominal container ABC (`Sequence`, `Mapping`, `Set`, and their mutable ABCs) is one of its
family's builtins or another library class implementing it, taken to run what the builtin runs,
or a project class implementing it (deriving from it or from a class of its family, or registered
with it). A `register` heki cannot resolve or a `__subclasshook__` leaves such values open, as are
those of a structural ABC (`Iterable`) or a protocol. Rewrites never rely on annotations.

### R3

The ecosystem catalog describes the library, an effect with its condition.

### R4

Imports resolve as configured.

### R5

The checked files are the project.

### R6

A library call's argument is a value it waits on (a nonzero sleep, a host name to look up) unless
heki establishes otherwise, and so are the arguments that opened the connection it runs on (a
SQLAlchemy engine or another DB-API connection opened from a URL heki does not know waits).
`sqlite3.connect` is an exception, as its in-memory form is common, and a SQLite connection waits
only when heki establishes that it was opened on a file. So is loguru's `logger.add`. A sink opens
a file on every call only when heki establishes a path (a string or a path object), as a function,
a lambda, or a stream of a class heki does not know opens none. In the same way, an argument
selects none of the cases of its call's catalog entry unless heki establishes otherwise, so the
call has the entry's own effects. `open(name)` opens a path, not a file descriptor, and
`openai.OpenAI(http_client=client)` makes a client of its own.

### R7

No asynchronous or resource-exhaustion exception (`MemoryError`, `KeyboardInterrupt`, a signal) is
raised. Under it, loading a local, a module name bound once, a builtin, or a member of an imported
module, and building a `list` or `tuple` display, do not raise. Other attribute loads, subscripts,
`set` and `dict` displays, calls, awaits, and operators may.

### R8

The constructor a `dataclass_transform` (PEP 681) of the project generates binds each field to its
argument unchanged, as the stdlib dataclass constructor does, also where a metaclass carrying the
transform builds the class, and reads a call of a field specifier the transform lists as PEP 681
describes. A class with a field specifier passed another keyword (`converter`), not listed,
overloaded, or defaulting `init` to `False`, a construction hook, a metaclass defining `__call__`
or not carrying the transform, or a decorator argument or class keyword turning `init` off has no
such fields. A field holds its value only while no code of the project stores it (of a private
class, what its constructions and the other stores heki reads bind), and the transform is not
taken to guard it, frozen or not.

### R9

pytest runs with the configuration in the project's files (options from the command line and the
environment are not read), and plugins outside the catalog do not replace pytest's own fixtures. A
parameter of a test pytest collects by default, or of a fixture, with no annotation and no default
reads as annotated with the type of the fixture pytest binds to its name. That type is the
fixture's return annotation or what its body gives, and for a generator fixture what it yields.

pytest's lookup decides the fixture, in this order.

1. The test's class and each class enclosing it, with their bases.
2. Its module.
3. The nearest `conftest.py` up to the project root, by the file's directory. In a `src` layout
   `src/conftest.py`, the module `src.conftest`, covers only the tests below `src/`, and the
   project root's `conftest.py` the others.
4. The plugins any `pytest_plugins` of the project loads, also those a plugin loads. pytest
   registers a plugin for the whole session, so one only another module loads may also come after
   the test, and its fixture is joined with what follows. Of two plugins of one list that no other
   list names, the later wins, else either may.
5. pytest's own fixtures and those of the plugins the catalog lists where the project declares the
   plugin's distribution (pytest-mock's `mocker`).

A `pytest_plugins` heki cannot list (a comprehension, a list grown by `.append` or `+=`, a call, a
store in a function, an import) or an entry naming a module outside the project (other than
pytest's own plugins, such as `pytester`) leaves every name not found before it open. A module
registers a fixture it imports or aliases by that name (`from fixtures import other as db` is
`db`, also through a module-level alias such as `exported = db` in another module), or by the
fixture's `name=` when one is given. A fixture's parameter may be another fixture of the name for
another test, so it is the join of them and of what the lookup finds from each module registering
the fixture by importing it.

These stay open.

- settings that change discovery or load plugins (`python_files`, `python_classes`,
  `python_functions`, `addopts` with `-p`);
- `pytest_generate_tests` in the module, a conftest above it, or any other module (pytest may load
  it as a plugin, whose hook sees every test);
- a name a parametrize mark names, whether the mark decorates the test, its class, a class
  enclosing it, or a class one of those derives from, and any other mark of the module or of one
  of its classes (a `pytestmark`, a mark bound to a name first, a name another module binds to
  `parametrize`, imported under any name);
- async tests and fixtures;
- a test with a decorator other than pytest's marks;
- a fixture whose declaration gives no class;
- a name heki does not find.

### R10

A library stub heki bundles (typeshed's stubs of `dateutil`, `docutils`, `jsonschema`, `openpyxl`,
`pexpect`, `reportlab`, `setuptools`, `six` and `tensorflow`) describes the release the project
runs, within the version range its `D` row declares. The stubs type the results of calls into the
library and the reads of its attributes, as the standard library's stubs do. They give no effect,
a catalog row answers before them, and a project module of the same name is the project's.

## Read-only types

- `MUT110` follows `Sequence` / `Mapping` / `AbstractSet` / `ReadOnly` parameters into the helpers
  they are handed to, any number of calls deep. A helper parameter annotated with a mutable type is
  left to the type checker, and a container inside the argument does not count.
- `MUT108` (opt-in) follows frozen dataclasses, `NamedTuple`s, classes that a
  `dataclass_transform(frozen_default=True)` in the checked files builds, `Final` / `ReadOnly`
  attributes, and `ReadOnly` `TypedDict` keys. It does not see the transforms of installed
  packages (attrs, Pydantic), and an instance the function constructs itself counts as under
  construction.
- `MUT120` (opt-in) follows read-only views, classes and protocols of properties without a
  setter. It sees a helper that does not see the view's type and rebinds one of its properties,
  and the container a property returns changed in place. A write through the view itself is left
  to the type checker.

## Generators and coroutines

A generator's body runs where it is iterated.

| Followed | Not followed |
| -------- | ------------ |
| a `for` loop or a comprehension | a generator handed to anything else, such as `StreamingResponse(rows())` or a container |
| unpacking, `yield from` | a generator only stepped with `next()` |
| a consuming call such as `list(...)`, `"".join(...)`, `items.extend(...)` | a generator unpacked into a call, `f(*rows())` |
| a lazy wrapper iterated there, such as `enumerate(...)` | |
| a project function iterating it | |

- A generator a function returns runs where its caller iterates it.
- A generator nothing iterates (a call as a statement, a value only tested for truth) never runs
  its body; `EFF116` reports such calls.
- A generator expression counts where it is written.
- A coroutine runs where it is awaited; one only scheduled (`asyncio.create_task`) is checked on
  its own.
- Iterating an object runs its class's `__iter__` only for classes the catalog lists (a
  SQLAlchemy `Query`). The `__iter__` methods of project classes are not followed.

## Guards

- heki follows a test of the function's own input (truthiness, `is None`, `isinstance` with
  builtin classes, the `io` classes, or `os.PathLike`, or `hasattr` with a string literal), also
  after the function rebinds the input on some paths (`if buf is None: buf = StringIO()`).
- Such a test is decided by constants, displays and comprehensions, `io.StringIO` / `io.BytesIO`
  objects the caller constructs, and the literal defaults of omitted parameters (`hasattr` only
  for the methods of the file protocol, `read`, `write`, `close`, ...). An f-string, the result of
  another call, or an instance of a subclass does not decide it.
- heki does not follow `a or b` (no guard on either value), or `isinstance` with project classes
  or annotated types.
- A lazy initialization needs a direct test and the store in the function itself. A test in a
  caller of the method that stores, a test combined with `or` / `and`, and memos keyed by an
  argument (`@lru_cache`, a dict) are not followed.
- A future is known to be done only through `f.done()` and `await asyncio.wrap_future(f)`, not
  through an event or another future its done callback sets.
- A queue is known to be bounded through local variables, the attributes its class family's own
  bodies and methods store, module globals, and parameters whose project callers decide (a
  helper's at each call, an `async def`'s by the join of every caller). heki does not follow
  stores into an attribute from outside the class family, a `maxsize` checked to be positive but
  not known, an integer constant imported from another module or passed on through a parameter
  other than a literal default, or a queue whose function has no project caller.
- `EFF201` does not use guards.
- An object a factory function returns counts as obtained once, like a pooled connection.

## Separate scopes

- Generator expressions and lambdas are analyzed as functions of their own, so
  `next(b for b in bs if b.id == a.id)` inside a loop is not reported as a nested-loop join.
- Two lambdas in one function share the qualified name `f.<locals>.<lambda>`, so heki may
  attribute one lambda's effects to a call of the other.

```python
import requests


async def handler(url: str) -> int:
    fetch = lambda: requests.get(url, timeout=5)
    size = lambda: len(url)
    return size()  # reported as reaching `requests.get` (EFF101)
```

## Cases that stay quiet by design

- A branch the caller's arguments switch off is not followed, so `load(name, cache=False)` does
  not reach the request under `if cache:`.
- A client or query created only while an attribute is unset counts once per object, not once per
  loop iteration, and so does a `functools.cached_property` getter. One created only while a
  module global or a local variable the loop carries is unset (or a first-iteration flag holds),
  or right before the loop ends (`break`, `return`, `raise`), counts once per loop.
- A blocking wait on a `concurrent.futures.Future` known to be done (`if f.done():`, after
  `await asyncio.wrap_future(f)`) returns at once.
- `queue.Queue.put` waits only on a queue known to be bounded, by a positive `maxsize` on some path
  with every path known. A `put` on a queue heki cannot follow to where it is built is not
  reported.

## Function size budgets

Three budgets bound the work on one function.

| Budget | Limit | Past the limit |
| ------ | ----- | -------------- |
| its model | 4 units per byte of its source, at most 50,000 (real code stays below one unit per byte) | the function is left unmodeled; heki rewrites nothing in it, treats its body as one call it cannot resolve, and `heki assumptions` lists it with the hazard `unmodeled` |
| its proof state, a fact per variable per block | 8 cells per byte of its source, at most 250,000 | no `OPT` finding, as heki does not try to prove a rewrite in it |
| its lazy initializations, the blocks each covers and the walks that find them | 8 cells per byte of its source, at most 250,000 | none of them is recognized; in a heuristic report its clients and queries count as made on every iteration, and an exact report stops there |

## Properties

Reading a `@property` or `functools.cached_property` of a project class runs its getter. Its
effects, writes, and the attributes it reads count for the reader, also through base classes,
overriding subclasses, and `super()`, and the getter's return annotation types the value read.
heki does not follow a property that also defines a setter or deleter (`@x.setter`), or
`x = property(get_x)`.

## Metaprogramming and frameworks

`__getattr__` proxies, metaclasses, classes created at run time, and framework machinery
(validators, ORM lazy loading, dependency injection) are not modeled. heki has no
framework-specific rules.

## Source encodings

heki reads the encoding a PEP 263 declaration names, which is UTF-8 (with or without a BOM),
Latin-1, or ASCII. A file declaring any other encoding is reported as an error and not checked.
Unlike a file that does not parse, such a file runs, and what it defines and does stays unknown to
the analysis of the other files.

## Sizes known only at run time

Whether a collection is small is decided from the code. A list whose size depends on the input
counts as large, even when it always holds three items. The rules this affects are marked
size-dependent, and [Fixes and Safety](fixes.md#when-the-size-is-fixed) lists what counts as a
fixed size.

## Callers outside the checked files

Contracts reason about the callers heki sees. A private helper hands its reports to its callers,
and a function called only from allowed writers is not reported. Code outside the run, such as
tests left out of it, is not known.
