# Rule Precision

## At a glance

heki reports a claim only when it can back it. What it can back decides the tier of a report, and
what it cannot decide gets no report.

```mermaid
flowchart TD
    P["Python project"] --> S["heki static analysis<br/>(control flow, call graph, aliases, imports)"]
    S --> Q{"All premises of<br/>the claim established?"}
    Q -- "Yes" --> E["exact report<br/>on by default for certified rules;<br/>an error fails heki check"]
    Q -- "Some premise open" --> H["heuristic report<br/>shown with --heuristic or an explicit select;<br/>does not fail a default run"]
    Q -- "Cannot establish" --> N["no report<br/>heki stays quiet;<br/>heki recommend --all lists it under<br/>what heki cannot see"]
```

The same function-and-rule pair in three shapes. Each output below is from `heki check`.

**A, exact.** `handler` always reaches `requests.get` through `fetch`:

```python
async def handler(url):
    return fetch(url)  # fetch always calls requests.get(url)
```

```console
$ heki check .
app.py:9:12: EFF101 (async-blocking-call) [error] `app.fetch` always runs the waiting call `requests.get` on the event loop (1 call down, on every path)
...
Found 1 error(s) in 1 file(s).
...
$ echo $?
1
```

**B, heuristic.** `fetch` calls `requests.get` only `if refresh:`, so the premise "Every return"
(the function has made the next call on every path on which it returns) is open:

```python
def fetch(url, refresh):
    if refresh:
        return requests.get(url)
    return None
```

```console
$ heki check .
Checked 1 file(s) (3 function(s)) with 12 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no reports.
Not shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).
...
$ heki check --heuristic .
app.py:11:12: EFF101 (async-blocking-call) [warning, heuristic] `handler` reaches the blocking call `requests.get` on the event loop
...
Checked 1 file(s) (3 function(s)) with 12 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no errors, 1 warning(s) (1 heuristic).

heki check does not fail on 1 report(s) shown now: warnings. `fail-on = "warning"` in the lint settings makes them fail it.
...
$ echo $?
0
```

**C, no report.** `callback` is a parameter without an annotation, so heki does not follow the call:

```python
async def handler(url, callback):
    return callback(url)
```

```console
$ heki check --heuristic .
Checked 1 file(s) (2 function(s)) with 12 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no reports.
...
$ heki recommend --all .
...
  calls heki does not resolve: 1 call(s) in 1 function(s)
    function     calls  async  loops  blocking  why
    app.handler      1      1      0  -         parameter `callback` has no annotation (callback)
...
```

| Stage | Example | Default `heki check` | With `--heuristic` |
| ----- | ------- | -------------------- | ------------------ |
| exact | A | reported, exit code 1 | reported, exit code 1 |
| heuristic | B | not shown, exit code 0 | reported as `heuristic`, exit code 0 |
| no report | C | silent, exit code 0 | silent, exit code 0 |

The rest of this page defines the two tiers and says how a rule becomes exact.

Every heki report is **exact** or **heuristic**:

- An exact report is built only from facts heki established. Its claim, what its message states
  about the code, is a set of premises (its rule page lists them under "What a report states"),
  and each premise was established: where heki cannot tell, it does not report. A false exact
  report is a bug.
- A heuristic report states the same kind of claim, but some premise may be open: heki reported
  without ruling it out. It can be wrong about the code, and every output labels it `heuristic`.

A rule is exact once it is certified (below), and heuristic until then. An exact rule's report
is exact when it established every premise of the rule's exact claim, and heuristic when one is
open: an `OPT` rewrite heki could not prove safe, a size-dependent `OPT` rewrite over a loop whose
trip count the data does not decide (the code fixes or caps it, or the loop's items are not a
parameter, the rows of a query, the lines of a file, or the entries of a directory), an `OPT113`
join whose rule page premises do not all hold, or
an `EFF101`, `EFF102`, `EFF103`, `EFF105`, `EFF109`, `EFF116`, `DATA101`, `IMP102`, `IMP201`, `MUT110`,
`MUT114`, or `MUT119` report whose rule page premises are not all established. A call heki resolved through a
declaration of the project's Python environment
([Library types](configuration.md#library-types-toolhekilibrary-types)) does not establish its
targets: nothing pins the declaration, so a report resting on the call is heuristic. The same
holds for every report, of any rule, made in a function whose analysis reads such a declaration,
or that calls a project function that does: `heki check --fix` leaves an `OPT101` or `OPT102`
rewrite there to the author. By default heki shows the exact reports of the default rules, which are all exact,
and every violation of a declared contract, the heuristic ones included.

- A heuristic rule is opt-in or a contract rule. An opt-in rule runs when `select` or
  `extend-select` selects it: by its code or name, or by a prefix or `ALL` unless it is
  experimental.
- The heuristic reports of a rule are shown with `lint.heuristic = true` (`--heuristic`), or when
  its code or name is selected.
- A contract rule runs when its contract is declared, whatever its certainty.
- On a project with no heki configuration, run without a baseline, a run of `full` or `concise`
  output that leaves heuristic reports out ends with a note saying how many. Once heki is set up,
  what a run shows is the maintainers' choice, and the note comes only with `--select` or
  `--extend-select`. [`heki recommend --all`](recommend.md) counts the reports withheld on any project.
- Only an exact report fails a run by default, and in test code no report of a default rule does:
  it is a `warning` there, exact or heuristic. A heuristic report is a `warning`, whatever its
  rule's default severity, and fails the run only with
  [`fail-on`](configuration.md#rule-selection-toolhekilint) `= "warning"`, or when the
  configuration asks for it. A report of a contract table with `fail = true`, or of a rule that
  `lint.fail` names, is an `error` and shows `[error, heuristic]` when it is heuristic. So is a
  heuristic report of a rule that `lint.severity` sets to `"error"`. A false heuristic report
  never stops a CI or a hook that keeps the default. The severity a report shows is the one
  text, JSON, SARIF, GitHub annotations and editors show, and an `error` fails the run.

See [Rule selection](configuration.md#rule-selection-toolhekilint). `EFF101`, `EFF102`,
`EFF103`, `EFF105`, `EFF109`, `EFF116`, `DATA101`, `IMP102`, `IMP107`, `MUT101`, `MUT110`, `MUT111`, `MUT114`, `MUT119`, the proven tier of the eight `OPT`
rewrite rules, and the exact tier of `OPT113` are exact (certified below); the other rules are
heuristic. `MUT101`, `MUT111`, `OPT113`, and the six size-dependent `OPT` rules (`OPT103`, `OPT110`,
`OPT111`, `OPT120`, `OPT121`, `OPT130`) are exact and opt-in, for their share of real harm
(below); `EFF105` is exact and opt-in, as local file I/O is usually fast; `IMP107` is exact,
experimental, and opt-in.

## What a report states

A report states what its message says about the code, in the terms its rule page defines. It is
wrong when that statement is false. Whether the code does harm is a separate question, and so is
whether a rewrite of it would be valid:

- A query in a loop over three items has the shape the rule reports; the harm is small.
- A write the author meant, or a memo heki does not recognize, still changes the object.
- A rewrite that a fact heki cannot prove blocks is a question of [fix safety](fixes.md).

The premises the rules use:

- **Resolves**: a call is to the function shown, through the calls heki resolves ([How a call is
  resolved](scope.md#how-a-call-is-resolved)). Through a method call, every implementation the
  call can reach counts. A receiver typed by a `Protocol` is not resolved for an exact report:
  its implementers are never a complete set.
- **Reaches on every path**: whenever the reported call returns, the effect has run: each
  function on the chain reaches the next call on every path on which it returns. The claim is
  anchored at the reported call, so a branch around that call in its own function does not
  matter.
- **On every iteration**: the statement runs on every iteration of the loop that completes.
  It does not when every way on from it leaves the loop, or when a first-iteration flag, a flag
  set once, or a lazy initialization the loop tests guards it.
- **Steps through an input**: the loop iterates a named input, such as a parameter, an
  attribute of one, the rows of a query, or the lines of a file.
- **Data-sized** (heuristic reports only): the code does not fix the size or the number of
  iterations at 16 or fewer. heki counts a size it cannot bound as data-sized, so this premise
  is open whenever no bound is found. An exact report never claims a size: a bound of 16 or
  fewer only removes reports, and a larger fixed bound is no evidence either way. A length that constructing an
  instance checks (a pydantic `Field(max_length=3)`, also in `Annotated[...]`, or `conlist(str, max_length=3)`, a `__post_init__` raising above three items)
  removes the exact tier only: the list may grow afterwards, so the report stays, as heuristic.
  A cap heki does not read as a number (a name bound more than once or imported, or a call in the `Annotated[...]` metadata of a type alias such as `Tags = Annotated[list[str], Field(max_length=3)]`) may be that small
  too and does the same, also for an immutable field; a module constant counts by its value.
  A slice that ends at `min(n, 3)` with a cap of 16 or fewer does the same when the code does not show `n` to be 0 or more (a negative end counts from the end of the list).
  An immutable field (`tuple[str, ...]`) of a frozen class, or one no code stores after
  construction, keeps that length for good: no report.

Each exact rule's premises are rows of one table, `crates/heki_rules/src/premises.rs`: what each
states and where heki decides it, the one place every rule reading it goes through. A rule page
lists its claim's premises under "What a report states" by those names (the documentation build
checks it), `heki rule --output-format json` prints them, and a report is exact only when every
premise of its rule's row is established.

A heuristic report of an exact claim can also say which premises of its row it left open, each
with a cause from a closed list kept next to the premise in the same table (what the cause states,
and what closes it: an annotation, a change of the code, heki's catalog, or nothing today). The
causes come from the steps of the decision that made the report heuristic, each premise evaluated
on its own along the reported chain and loop, so they cannot disagree with its tier.
[`heki recommend --all`](recommend.md) counts the heuristic reports by these causes; no output format of
`heki check` and nothing in the language server shows them. The heuristic reports of `EFF101`,
`EFF103`, the eight `OPT` rewrite rules, `OPT113`, `DATA101`, `MUT106`, `MUT110`, and `MUT114` record them. A proven size-dependent `OPT` rewrite, or an `OPT113` join whose premises all hold, over
a loop the data does not size is heuristic for a condition of the exact tier that is no premise,
"Trip count open" (the claim holds, but the change pays off only over a loop the data sizes): the
code fixes the loop at more than 16 trips or caps it, or, for a rewrite, the loop's items are not
the data's as `EFF102`'s Origin establishes them (a loop over an attribute of `self`, a project
function's result, `range` of a configured number, or a `while` loop runs as many times as the
program has parts). An `EFF103` report has a condition of its own, "Round trip per item": its claim says
nothing of what the loop steps through, and a report over items heki does not follow is heuristic when
the loop is a `while` loop, a loop over batches (also those a project function gives), or one whose
count the code fixes, or when the
statement goes to `sqlite3` or `duckdb`. The report records the condition, with its cause, in the
same list as the premises it left open, if any.

An exact report's message states its claim and the witnesses of its premises, nothing else: no
cost estimate such as "(N+1)", and no advice (that goes into the help).

Exact claims hold in every run consistent with ten assumptions:

- **R1 (Static binding model)**: module bindings, imports, class definitions, MROs, methods,
  module-level lookup tables, and library internals are assumed to be static as declared in source,
  matching the static assumptions of Python type checkers (mypy, Pyright, and ty). Runtime
  monkeypatching and dynamic metaprogramming are outside the static model: replacing functions,
  methods, attributes, or module names via `setattr`, `delattr`, or `__dict__`; mutating
  `sys.modules`, `__bases__`, `__class__`, or `__code__`; creating overriding subclasses dynamically
  with `type()`; mutating module-level tables through aliases or escaping references; replacing
  internal methods or adapters on library clients (`requests.Session.send`, `httpx` transports);
  or borrowing unbound methods onto unrelated classes. Where code intentionally relies on such
  runtime patching, suppress the diagnostic with `# heki: ignore[...]`.
  Within the static model, heki models ordinary source-level shapes: conditional definitions in
  the same module, declared subclass overrides along the MRO, and `isinstance` narrowing.
  R1 governs predicting runtime replacement for Advisory resolution; contracts (`MUT201`–`MUT208`,
  `EFF201`) still report prohibited writes made through `setattr`, `delattr`, or `__dict__` on
  guarded targets. Rewrites (`heki check --fix`) use the separate local soundness analysis, which
  does not trust type annotations and states its own assumptions in
  [Fixes and Safety](fixes.md#what-a-fix-must-prove).
- **R2**: a value annotated `C` is an instance of `C` or of a project subclass, and `self` of a
  method on `C` is an instance of `C` or of a project subclass. For code outside test modules the
  subclass is one in a module that is no test module, as production code runs without the tests,
  and for test code it is any subclass. A premise that goes through a method call holds only when
  every implementation in such a subclass has it.
  A value annotated with a nominal container ABC (`Sequence`, `Mapping`, `Set`, and their mutable
  ABCs) is one of its family's builtins or another library class implementing it, taken to run
  what the builtin runs, or a project class implementing it (deriving from it or from a class of
  its family, or registered with it); a `register` heki cannot resolve or a `__subclasshook__`
  leaves such values open, as are those of a structural ABC (`Iterable`) or a protocol.
  A function declared `-> TypeIs[C]` or `-> TypeGuard[C]` is an annotation of its first
  positional argument where a call of it is true (`C`), and for `TypeIs` where it is false (no
  `C`, read only when `C` names whole classes): heki does not check its body.
  A parameter annotated with a `Literal` of strings holds one of them: the names a write under
  a computed name (`setattr(obj, name, v)`) may take, and those a by-name import
  (`importlib.import_module(name)`) may take, there also through a type alias the module binds
  once (`Kind = Literal["a", "b"]`).
  Rewrites never rely on annotations.
- **R3**: the ecosystem catalog describes the library, an effect with its condition.
- **R4**: imports resolve as configured. Of files of several source roots that have one module
  name, heki takes the package, else the one whose path sorts last, for every import of it, and
  `heki check` warns that it does
  ([One module name in several source roots](configuration.md#one-module-name-in-several-source-roots)).
- **R5**: the checked files are the project.
- **R6**: a library call's argument is a value it waits on (a nonzero sleep, a host name to look
  up) unless heki establishes otherwise, and so are the arguments that opened the connection it
  runs on (a SQLAlchemy engine or another DB-API connection opened from a URL heki does not
  know waits). `sqlite3.connect` is an exception, as its in-memory form is common: a SQLite
  connection waits only when heki establishes that it was opened on a file. So is loguru's
  `logger.add`: a sink opens a file on every call only when heki establishes a path (a string or
  a path object), as a function, a lambda, or a stream of a class heki does not know opens none.
  So are the calls that take a path or a file object (`zipfile.ZipFile`, `torch.load`,
  `torch.save`, `pandas.read_sas`): they touch the file system on every call only when heki
  establishes a path, as a file object of a class heki does not know may be a buffer in memory;
  `pandas.read_sas` also reads URLs, so of strings only a file name establishes a path.
  The member calls an archive answers from its file (`read`, `open`, `writestr`, `testzip`) do
  only on an archive opened on a path; extracting members and `write(filename)` touch it on any
  archive.
  In the same way, an
  argument selects none of the cases of its call's catalog entry unless heki establishes
  otherwise, so the call has the entry's own effects: `open(name)` opens a path, not a file
  descriptor, and `openai.OpenAI(http_client=client)` makes a client of its own.
- **R7**: no asynchronous or resource-exhaustion exception (`MemoryError`, `KeyboardInterrupt`, a
  signal) is raised. Under it, loading a local, a module name bound once, a builtin, or a member
  of an imported module, and building a `list` or `tuple` display, do not raise; other attribute
  loads, subscripts, `set` and `dict` displays, calls, awaits, and operators may.
- **R8**: the constructor a `dataclass_transform` (PEP 681) of the project generates binds each
  field to its argument unchanged, as the stdlib dataclass constructor does, also where a
  metaclass carrying the transform builds the class, and reads a call of a field specifier the
  transform lists as PEP 681 describes. A class with a field specifier passed another keyword
  (`converter`), not listed, overloaded, or defaulting `init` to `False`, a construction hook, a
  metaclass defining `__call__` or not carrying the transform, or a decorator argument or class
  keyword turning `init` off has no such fields, and a field holds its value only while no code of the project stores it (of a
  private class, what its constructions and the other stores heki reads bind): the transform
  is not taken to guard it, frozen or not.
- **R9**: pytest runs with the configuration in the project's files (options from the command
  line and the environment are not read), and plugins outside the catalog do not replace
  pytest's own fixtures. A parameter of a test pytest collects by default, or of a fixture, with
  no annotation and no default reads as annotated with the type of the fixture pytest binds to
  its name: its return annotation or what its body gives, for a generator fixture what it
  yields. pytest reads no annotation: a parameter annotated `Any` or `object` reads as annotated
  with the type of pytest's own fixture, or of a catalog plugin's, where the lookup finds that
  one. A test left out by `__test__ = False` is not collected. pytest's lookup decides the
  fixture: the test's class and each class enclosing it (with their bases), its module, the nearest
  `conftest.py` up to the project root (by the file's directory: in a `src` layout
  `src/conftest.py`, the module `src.conftest`, covers only the tests below `src/`, and the
  project root's `conftest.py` the others), the plugins any `pytest_plugins` of
  the project loads, also those a plugin loads (pytest registers a plugin for the whole
  session, so one only another module loads may also come after the test: its fixture is
  joined with what follows; of two plugins of one list that no other list names, the later
  wins, else either may), then pytest's own fixtures and
  those of the plugins the catalog lists where the project declares the plugin's distribution
  (pytest-mock's `mocker`). A `pytest_plugins` heki cannot list (a comprehension, a list grown
  by `.append` or `+=`, a call, a store in a function, an import) or an entry naming a module
  outside the project (other than pytest's own plugins, such as `pytester`) leaves every name
  not found before it open. A module registers a fixture it imports
  or aliases by that name (`from fixtures import other as db` is `db`, also through a
  module-level alias such as `exported = db` in another module), or by the fixture's `name=`
  when one is given. A fixture's parameter may be another fixture of the name for another
  test, so it is the join of them and of what the lookup finds from each module registering
  the fixture by importing it. Left open: settings that change discovery or load plugins (`python_files`,
  `python_classes`, `python_functions`, `addopts` with `-p`), `pytest_generate_tests` in the
  module, a conftest above it, or any other module (pytest may load it as a plugin, whose hook
  sees every test), a name a parametrize mark names: a mark decorating the test, its class, a
  class enclosing it, or a class one of those derives from, and any other mark of the module or of one of its classes (a
  `pytestmark`, a mark bound to a name first, a name another module binds to `parametrize`,
  imported under any name), async tests and fixtures, a
  test with a decorator other than pytest's marks, a fixture whose declaration gives no class,
  and a name heki does not find.
- **R10**: a library stub heki bundles (typeshed's stubs of `dateutil`, `docutils`, `jsonschema`,
  `openpyxl`, `pexpect`, `reportlab`, `setuptools`, `six` and `tensorflow`) describes the release
  the project runs, within the version range its `D` row declares. The stubs type the results of
  calls into the library and the reads of its attributes, as the standard library's stubs do;
  they give no effect, a catalog row answers before them, and a project module of the same name
  is the project's.
  The declarations of the project's Python environment (`[tool.heki.library-types]`) are no
  assumption: nothing pins them, so a report that rests on one is heuristic.

"A branch heki cannot decide can go both ways" is not an assumption: a report that needs it is
heuristic. Neither is a context manager heki does not resolve, nor a library one that may be an
instance of a project subclass with an exit of its own: it may suppress exceptions, so an
exact report claims nothing that runs in its body after a statement that may raise.

Each checked report gets one class:

| Class | Meaning |
| ----- | ------- |
| C (confirmed) | The problem is real and observable from the code. |
| P (plausible) | The report is right, and the code does harm at realistic sizes. |
| B (benign) | The report is right, but the code is deliberate or harmless at realistic sizes. |
| F (false) | The report is wrong about the code. |

"Right about the code" is C, P, and B together; "real harm" is C and P. Real harm is published
for each rule. It decides only whether an exact rule runs by default. A new exact report of a
default rule fails `heki check --since`, so the rule has to be worth failing a pull request for:
at least 10% of its judged reports did real harm, or it has a safe fix that is faster for every
input, so that `heki check --fix` clears the report.

- `OPT101` and `OPT102` run by default for their fix. None of the 9 reports their certification
  classed did harm, and none was false.
- `DATA101` runs by default on narrower evidence. None of its 6 certified exact reports was false,
  but their harm was not classed. The 40% of real harm in
  [its measurement](#measurements-of-heuristic-reports) (20 of 50 reports) is of the same loop with
  a premise open. Each iteration copies the whole frame.
- `OPT113` is opt-in. Its measurement also gives 40%, but only 2 of its 14 certified exact reports did
  harm, and it has no fix.
- The six size-dependent `OPT` rules are opt-in
  ([Harm of the exact reports](#harm-of-the-exact-reports)): of their exact reports, only 2 of the
  203 the census classified, and 1 of the 233 of the holdout run, were of real harm.
- `EFF105` is opt-in although 36% of its exact reports did harm. It reports every local file call
  in a coroutine, and would be most of what a default run prints.
- A rule with fewer than 10 exact reports in its certification runs by default on the real bugs
  it found instead: [Rare failures](#rare-failures).

## How a rule becomes exact

A rule is certified exact when all four hold:

1. **Premise stripping**: for each premise of its claim, the tests hold a counterexample that
   the rule reports once that premise is taken as established, and does not report otherwise.
2. **Census**: every report the rule has on the development corpus (the 378 packages of Stage
   0-A, 30.75 million lines, and the packages added for the rules with few reports) is checked
   by hand by two reviewers. A false claim needs a minimal reproduction, and is fixed as a
   defect of a premise's fact, never by a list of exclusions.
3. **Holdout**: one run on a frozen holdout corpus of 100 packages, never looked at while the
   rule was designed or fixed, finds no false claim outside a violation of R1-R10.
4. **Run-time oracle**: the claimed events (the call that runs, the statement executed on each
   iteration) happen where the code ran, checked with `sys.monitoring` on the differential test
   suite and on datamodel-code-generator and, for a rule whose sites those do not have, on
   programs its premise table generates: each base program fails as claimed, and no program with
   a premise stripped does.

Every release then runs the corpus with the release candidate and checks every report it adds
or changes in an exact rule. A false claim found later is a bug: it is fixed before the next
release, or the rule becomes heuristic in that release and needs a new certification.

## Rare failures

Some rules report a failure that mature code has already fixed: an import that raises, a lock
that waits for itself, a function body that never runs. heki reports them where the code is
written, in the editor and in hooks, so the corpus has few of them, and a share of real harm
cannot be read from a handful of reports. Such a rule is certified as any other, and runs by
default when all of these hold:

1. Its consequence is `Bug`, and its claim is a failure a run shows: an exception, a wait that
   never ends, a body that does not run, or a test that gives the opposite answer.
2. Its census and its holdout run have fewer than 10 exact reports together, and no false claim.
   A census or a holdout run without a report counts; packages added for the rule are not
   required.
3. The run-time oracle shows both sides on programs its premise table generates: every base
   program reports and fails as claimed where it runs, and no program with one premise stripped
   reports or fails.
4. It found at least two real bugs, in two projects: exact reports that two reviewers class as
   confirmed, at the parent commit of a merged pull request that fixes the failure (the report
   is gone at the fix), or in the young repositories of the development corpus.

A false claim found later demotes the rule as for any exact rule. A rule that reaches 10 exact
reports is judged on its share of real harm. Below 10, one report moves the share by more than 10
points, so the 10 % bar decides nothing.

The certifications table records the real bugs of such a rule, and `build_docs.py` fails when a
rule in the default set with fewer than 10 exact reports has none recorded. It exempts the rules
of consequence `MinorBug` and the rules certified before this section existed (`OPT101`,
`OPT102`, `OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130`, `OPT113`, `EFF101`,
`EFF103`, `DATA101`, `MUT110`, `MUT114`, `MUT101`, `MUT111`, `MUT119`); a rule certified after it
is not exempt.

## Certifications

A certified rule has a row here: the release that certified it, and the reports of its census
and of its holdout run with the false claims among them. The census of the proven `OPT` tier
checked by hand every exact report on the measurement corpus with the build of 2026-11-21 (one
report, whose rewrite needed the set-order obligation, left the tier); the holdout run checked
every exact report of one run on the 100 packages of the frozen holdout corpus. `OPT113`'s
census reports are those of its exact tier with the plain-key premise, all among the reports
the census of the earlier tier checked by hand. The census of `EFF101` counts its boundaries
before reports reaching one waiting call are folded together. `IMP107` compares two releases
of a package, and the corpus holds one release of each: its census ran on seven pairs of
releases of five libraries of the corpus, from a major release to patch releases, and its
holdout run on three pairs of three other libraries, each report checked by reading both
releases.

`IMP201` reports only under a contract a project declares, so a script wrote the contracts of its
census and holdout run, up to 113 for one project. Each forbids imports the project has, from one of
its packages to another one or to a package outside the project. The census ran on 37
repositories. The holdout run was on 60 other projects, which are not the frozen holdout corpus of
the other rules. An earlier run of both found a false claim, a chain through an
`if __name__ == "__main__":` block, and the rule was changed, so the holdout projects had been
looked at before the run counted here. The counts are all the exact reports of that run. Most are
chains of a `reach` contract, which has one report for each module an import leads to. They were
not all read by a person. A script that shares no code with heki checked every one: it read each
import statement of the report with Python's `ast` module and looked up the module among the
project's files. One reader read 60 reports of each run, drawn at random with at most five of one
project.

`IMP102` is certified by [Rare failures](#rare-failures). Its holdout run was not on the frozen corpus but
on projects nobody had looked at before: a draw of 600 and one of 4,208, of which heki could not analyze
one within 10 GB of memory. They have one exact report, so finished code rarely has one: about one in 4,800
projects. The real bugs come from pull requests that fix such an import, each checked out before and
after the fix. All 42 reports of the draws and of those pull requests, exact and heuristic, were run in
CPython: each module a report names was imported first in a fresh interpreter, and every one raised the
`ImportError` at the reported line. The 42 reports are 18 defects. 25 of them, of 5 defects, are exact.
Somebody had met the failure in 7 of the 18 defects, and 4 of these have exact reports. In the other 11
every known entry of the project loads another module of the cycle first, so the report is true but the
failure stays hidden until someone imports the modules in another order.

The row of `EFF103` counts reports over items the data decides. A run on 97 repositories
(2026-12-22) measured the reports over any other items: 186, in 14 repositories. All were
read, and in each the call named runs on every iteration that completes. 56 of them were also
judged by the classes above: 0 C / 18 P / 38 B / 0 F.

<!-- Generated by scripts/build_docs.py from crates/heki_rules/src/precision.rs: certifications. -->

| Rule | Certified | Census: reports / false | Holdout: reports / false | Real bugs |
| ---- | --------- | ----------------------: | -----------------------: | --------: |
| `OPT101` | 0.2.0 | 7 / 0 | 2 / 0 | - |
| `OPT102` | 0.2.0 | 1 / 0 | 0 / 0 | - |
| `OPT103` | 0.2.0 | 128 / 0 | 188 / 0 | - |
| `OPT110` | 0.2.0 | 8 / 0 | 0 / 0 | - |
| `OPT111` | 0.2.0 | 7 / 0 | 7 / 0 | - |
| `OPT120` | 0.2.0 | 70 / 0 | 33 / 0 | - |
| `OPT121` | 0.2.0 | 12 / 0 | 5 / 0 | - |
| `OPT130` | 0.2.0 | 1 / 0 | 0 / 0 | - |
| `OPT113` | 0.2.0 | 8 / 0 | 6 / 0 | - |
| `EFF101` | 0.2.0 | 287 / 0 | 152 / 0 | - |
| `EFF103` | 0.2.0 | 103 / 0 | 122 / 0 | - |
| `DATA101` | 0.2.0 | 6 / 0 | 0 / 0 | - |
| `MUT110` | 0.2.0 | 5 / 0 | 2 / 0 | - |
| `MUT114` | 0.2.0 | 5 / 0 | 5 / 0 | - |
| `MUT101` | 0.2.4 | 26 / 0 | 1 / 0 | - |
| `MUT111` | 0.2.4 (experimental) | 60 / 0 | 2 / 0 | - |
| `MUT119` | 0.2.5 | 23 / 0 | 2 / 0 | - |
| `EFF109` | 0.10.0 | 6 / 0 | 1 / 0 | 7 |
| `EFF116` | 0.10.0 | 10 / 0 | 0 / 0 | - |
| `EFF105` | 0.12.0 | 1289 / 0 | 1514 / 0 | - |
| `EFF102` | 0.12.0 | 54 / 0 | 30 / 0 | - |
| `IMP107` | 0.34.0 (experimental) | 61 / 0 | 14 / 0 | - |
| `IMP201` | 0.36.0 | 962640 / 0 | 1103801 / 0 | - |
| `IMP102` | 0.41.0 | 0 / 0 | 1 / 0 | 4 |

<!-- End of the generated certifications. -->

The exact tier of the size-dependent rewrites has since asked that the data decide the loop's trip
count, which keeps a subset of the reports their census and holdout run checked.

## Harm of the exact reports

The table below is why the size-dependent `OPT` rewrites are opt-in: almost none of their exact
reports were of real harm. The bug rules (`EFF`, `MUT`) are a different kind. A report of one names
a defect, and [Measurements of heuristic reports](#measurements-of-heuristic-reports) gives the real-harm share of each in its own row.

The `OPT` rows describe the exact tier as certified in 0.2.0, which held more loops than
today's tier. Classing today's exact `OPT` reports again is tracked in
[#1574](https://github.com/koxudaxi/heki/issues/1574).

The certification runs of the `OPT` rules classed the harm of their exact reports. The census
reused the classes of an earlier pre-check, which classed a sample, so some census reports have
none. The census of `EFF105` classed each site once, so the reports that share a site with
another have none.

<!-- Generated by scripts/build_docs.py from crates/heki_rules/src/precision.rs: harm. -->

| Rule | Census: C / P / B / not classified | Holdout: C / P / B / not classified |
| ---- | ---------------------------------- | ----------------------------------- |
| `OPT101` | 0 / 0 / 6 / 1 | 0 / 0 / 2 / 0 |
| `OPT102` | 0 / 0 / 1 / 0 | 0 / 0 / 0 / 0 |
| `OPT103` | 0 / 0 / 124 / 4 | 0 / 0 / 188 / 0 |
| `OPT110` | 0 / 0 / 7 / 1 | 0 / 0 / 0 / 0 |
| `OPT111` | 0 / 0 / 7 / 0 | 0 / 0 / 7 / 0 |
| `OPT120` | 0 / 2 / 52 / 16 | 0 / 1 / 32 / 0 |
| `OPT121` | 0 / 0 / 10 / 2 | 0 / 0 / 5 / 0 |
| `OPT130` | 0 / 0 / 1 / 0 | 0 / 0 / 0 / 0 |
| `OPT113` | 0 / 2 / 6 / 0 | 0 / 0 / 6 / 0 |
| `EFF109` | 3 / 3 / 0 / 0 | 1 / 0 / 0 / 0 |
| `EFF116` | 1 / 4 / 5 / 0 | 0 / 0 / 0 / 0 |
| `EFF105` | 43 / 419 / 809 / 18 | 48 / 493 / 973 / 0 |
| `EFF102` | 1 / 14 / 39 / 0 | 5 / 16 / 9 / 0 |

<!-- End of the generated harm. -->

A run of the 0.3.0 build on the frozen holdout corpus (2026-11-24), with the eight rewrite rules
and `OPT113` selected by code, has 134 exact reports. Each is a report the certification's holdout
run checked by hand, and each is benign: the tier that asks the data to decide the trip count
left out the one plausible report. 108 of the 122 `OPT103` reports are one function body, copied
across one vendored library.

| Rule | Exact reports | C / P / B |
| ---- | ------------: | --------- |
| `OPT101` | 2 | 0 / 0 / 2 |
| `OPT102` | 0 | - |
| `OPT103` | 122 | 0 / 0 / 122 |
| `OPT110` | 0 | - |
| `OPT111` | 4 | 0 / 0 / 4 |
| `OPT120` | 0 | - |
| `OPT121` | 0 | - |
| `OPT130` | 0 | - |
| `OPT113` | 6 | 0 / 0 / 6 |

## Measurements of heuristic reports

Round 4 sampled up to 50 heuristic reports per rule, for 31 rules, on the measurement corpus, on
the build of 0.16.0 (main of 2026-12-03). Round 5 is the same sample on the build of main
`0c1ec806` (the 0.18.0 content, 2026-12-04). It sampled no new report, except for two rules below.
Only heuristic reports were sampled, so the figures below say nothing about exact reports, which
the Certifications above cover. The Rule's tier column gives the tier of the rule itself and
whether it is experimental: a rule whose tier is exact also gives heuristic reports, where a
premise of its claim stays open, and those are what was measured.

The method is the same for every rule. A first reviewer judged every sample. A second reviewer,
who did not see the first reviewer's verdicts, judged every sample the first called false and a
10% sample of the rest. The second reviewer found no false report in that 10% sample. Where the
two disagreed, 157 samples in all, a third reviewer decided from the code. The classes are
those above.

Round 5 keeps each rule's round-4 samples whose report the new build still gives. A sample whose
report is gone leaves the sample. 39 samples left, and 35 of them were false. The other four are
`EFF117` samples of class B, two writes of one constant, which the rule now leaves alone by design.
That leaves 47 samples for `EFF114` and `MUT112`, 49 for `EFF102`, 36 for `EFF117` and 32 for
`MUT115`. The 24 rules whose samples are all still reported keep their numbers, and only the
measurement says round 5.

A rule's population also changes between builds, and the new reports are not in the round-4
sample. `EFF101` has 265 new reports among its 1165 and `EFF103` has 109 of 1870. For these two, 10 of
the new reports of each rule were drawn at random and judged by the rubric of round 4, and the
sample is the kept samples plus those 10. The C / P / B / F column counts all of them. The share
right about the code is weighted by the reports each part stands for: the share right among the
kept samples times the reports that remain from before over all reports, plus the share right
among the 10 new reports times the new reports over all reports. For `EFF101`, 900 of 1165
reports are old and 265 are new. For `EFF103`, 1761 of 1870 are old and 109 are new. The real
harm column is weighted in the same way. The 95% interval is the interval of each part, a Wilson
interval as for any other rule, weighted in the same way: its lower bound is the weighted sum of
the two lower bounds, and its upper bound the weighted sum of the two upper bounds. The sum of two
standard errors is never less than the root of the sum of their squares, which is the standard
error of the weighted share, so this interval is at least as wide as the 95% interval of the weighted
share, and it keeps the promise of 95%. `EFF101` and `EFF103` are the only rules whose
numbers are weighted. The other rules add under 4% new reports, except `EFF117`, which adds 5
of 99. Those five reports could move its share by less than 3 points in either direction, so
they were not judged.

Round 6 measured the contract rules `MUT201`, `MUT203` to `MUT207`, `EFF201`, `IMP201`, and `IMP202`
on the build of `a416c4a2` (2026-12-17). A contract rule reports only what a project declares, so
its population is the reports of a project with contracts of its own: one project of 451 files that
declares 84 contracts, checked without its baseline. Its owner contracts use
`attribution = "lexical"`, and most of its contracts `unresolved = "report"`. Up to 50 reports per
rule were drawn at random, and a rule with fewer reports was judged whole. A report is right about
the code when the function makes the write, read, call, effect, or import the report states, the
contract forbids it, and nothing the contract allows covers it. A report of `MUT205`, `MUT206`,
`MUT207`, or `IMP202`, which says heki cannot tell the class, the attribute, or the module, is right
when some path of the code makes it one the contract forbids, and false when none can. For a
contract report the harm the classes ask about is the crossing the contract exists to stop, so the
real harm of a contract rule counts crossings of a project's own rules, not bugs. C is such a
crossing that changes what the program does, P a crossing with no defect shown, and B a crossing
that changes nothing, such as a write into an object just built or the removal of a cache that is
built again. The reviewers worked as in rounds 4 and 5: the second reviewer judged every sample the
first called false and a 10% sample of the rest, found no false report in that sample, and agreed on
every report called false. A third reviewer decided the three samples whose class alone differed.
The figures say how often the analysis is right about the code under the contracts one project
wrote. They say nothing about whether a contract states the right rule.

<!-- Generated by scripts/build_docs.py from crates/heki_rules/src/precision.rs: measurements. -->

| Rule | Rule's tier | Measured | Sample | C / P / B / F | Right about the code | 95% interval | Real harm |
| ---- | ----------- | -------- | -----: | ------------- | -------------------: | ------------ | --------: |
| `DATA101` | exact | round 5, 2026-12-04 | 50 | 14 / 6 / 22 / 8 | 84% | 71-92% | 40% |
| `EFF101` | exact | round 5, 2026-12-04 | 60 | 15 / 15 / 22 / 8 | 88% | 72-94% | 54% |
| `EFF102` | exact | round 5, 2026-12-04 | 49 | 8 / 11 / 17 / 13 | 73% | 60-84% | 39% |
| `EFF103` | exact | round 5, 2026-12-04 | 60 | 8 / 12 / 29 / 11 | 81% | 67-89% | 35% |
| `EFF105` | exact | round 5, 2026-12-04 | 50 | 12 / 8 / 24 / 6 | 88% | 76-94% | 40% |
| `EFF106` | heuristic | round 5, 2026-12-04 | 50 | 4 / 7 / 27 / 12 | 76% | 63-86% | 22% |
| `EFF107` | heuristic | round 5, 2026-12-04 | 13 | 5 / 1 / 4 / 3 | 77% | 50-92% | 46% |
| `EFF112` | heuristic, experimental | round 5, 2026-12-04 | 44 | 15 / 2 / 13 / 14 | 68% | 53-80% | 39% |
| `EFF114` | heuristic, experimental | round 5, 2026-12-04 | 47 | 3 / 1 / 15 / 28 | 40% | 28-55% | 9% |
| `EFF117` | heuristic | round 5, 2026-12-04 | 36 | 9 / 9 / 3 / 15 | 58% | 42-73% | 50% |
| `EFF118` | heuristic | round 5, 2026-12-04 | 11 | 3 / 5 / 2 / 1 | 91% | 62-98% | 73% |
| `EFF201` | heuristic | round 6, 2026-12-17 | 43 | 1 / 4 / 37 / 1 | 98% | 88-100% | 12% |
| `IMP101` | heuristic, experimental | round 5, 2026-12-04 | 50 | 14 / 4 / 31 / 1 | 98% | 90-100% | 36% |
| `IMP201` | exact | round 6, 2026-12-17 | 9 | 0 / 6 / 3 / 0 | 100% | 70-100% | 67% |
| `IMP202` | heuristic, experimental | round 6, 2026-12-17 | 13 | 0 / 0 / 2 / 11 | 15% | 4-42% | 0% |
| `MUT101` | exact | round 5, 2026-12-04 | 50 | 7 / 3 / 35 / 5 | 90% | 79-96% | 20% |
| `MUT106` | heuristic | round 5, 2026-12-04 | 15 | 4 / 0 / 9 / 2 | 87% | 62-96% | 27% |
| `MUT107` | heuristic | round 5, 2026-12-04 | 50 | 10 / 8 / 31 / 1 | 98% | 90-100% | 36% |
| `MUT108` | heuristic | round 5, 2026-12-04 | 50 | 1 / 0 / 48 / 1 | 98% | 90-100% | 2% |
| `MUT110` | exact | round 5, 2026-12-04 | 5 | 0 / 0 / 5 / 0 | 100% | 57-100% | 0% |
| `MUT111` | exact, experimental | round 5, 2026-12-04 | 50 | 4 / 1 / 22 / 23 | 54% | 40-67% | 10% |
| `MUT112` | heuristic, experimental | round 5, 2026-12-04 | 47 | 9 / 3 / 17 / 18 | 62% | 47-74% | 26% |
| `MUT114` | exact | round 5, 2026-12-04 | 50 | 4 / 0 / 38 / 8 | 84% | 71-92% | 8% |
| `MUT115` | heuristic | round 5, 2026-12-04 | 32 | 5 / 1 / 19 / 7 | 78% | 61-89% | 19% |
| `MUT201` | heuristic | round 6, 2026-12-17 | 50 | 0 / 20 / 26 / 4 | 92% | 81-97% | 40% |
| `MUT203` | heuristic | round 6, 2026-12-17 | 50 | 0 / 43 / 7 / 0 | 100% | 93-100% | 86% |
| `MUT204` | heuristic | round 6, 2026-12-17 | 50 | 0 / 50 / 0 / 0 | 100% | 93-100% | 100% |
| `MUT205` | heuristic | round 6, 2026-12-17 | 10 | 0 / 1 / 3 / 6 | 40% | 17-69% | 10% |
| `MUT206` | heuristic | round 6, 2026-12-17 | 11 | 0 / 4 / 2 / 5 | 55% | 28-79% | 36% |
| `MUT207` | heuristic | round 6, 2026-12-17 | 9 | 0 / 1 / 0 / 8 | 11% | 2-44% | 11% |
| `OPT101` | exact | round 5, 2026-12-04 | 1 | 0 / 0 / 1 / 0 | 100% | 21-100% | 0% |
| `OPT102` | exact | round 5, 2026-12-04 | 4 | 2 / 1 / 1 / 0 | 100% | 51-100% | 75% |
| `OPT103` | exact | round 5, 2026-12-04 | 50 | 4 / 14 / 32 / 0 | 100% | 93-100% | 36% |
| `OPT110` | exact | round 5, 2026-12-04 | 50 | 1 / 15 / 34 / 0 | 100% | 93-100% | 32% |
| `OPT111` | exact | round 5, 2026-12-04 | 50 | 2 / 17 / 31 / 0 | 100% | 93-100% | 38% |
| `OPT112` | heuristic | round 5, 2026-12-04 | 50 | 9 / 13 / 20 / 8 | 84% | 71-92% | 44% |
| `OPT113` | exact | round 5, 2026-12-04 | 50 | 7 / 13 / 21 / 9 | 82% | 69-90% | 40% |
| `OPT120` | exact | round 5, 2026-12-04 | 50 | 1 / 19 / 26 / 4 | 92% | 81-97% | 40% |
| `OPT121` | exact | round 5, 2026-12-04 | 50 | 2 / 6 / 42 / 0 | 100% | 93-100% | 16% |
| `OPT130` | exact | round 5, 2026-12-04 | 28 | 3 / 10 / 15 / 0 | 100% | 88-100% | 46% |

<!-- End of the generated measurements. -->

The other rules (the contract rules `MUT202` and `MUT208`, which had no report in that project,
and the other opt-in rules) have not been measured on this protocol yet.
