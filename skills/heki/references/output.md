# Output fields

Every JSON format has a JSON Schema: `heki check --output-format-json-schema NAME` prints it
(`check-1`, `inspect-1`, `baseline-3`, and the others of
[Output Formats](https://heki.koxudaxi.dev/output-formats/)).

In GitHub Actions the default format of `heki check` is `github`, which leaves out the help: pass
`--output-format full` there.

## `heki check --output-format json`

A list of diagnostics. Each one has:

| Field | Content |
| ----- | ------- |
| `path`, `line`, `column`, `end_line`, `end_column`, `span` | location: where the code starts, the position after its last byte, and its byte span in the file |
| `rule_code`, `rule_slug`, `severity`, `message` | the finding: `message` is one sentence saying what happens |
| `certainty` | `exact`, or `heuristic` when a premise of the report's claim can be open, so that it can be wrong about the code ([Rule Precision](https://heki.koxudaxi.dev/precision/)) |
| `consequence` | what the rule says happens in the code: `bug`, `minor-bug`, or `slowdown`, slower code that computes the right result. It decides the rule's default severity. `null` for a report of no rule (`invalid-syntax`, a report on a suppression comment) |
| `help` | what to do about it (`null` when the rule has no advice for the report) |
| `qualname`, `target` | the function and the object involved |
| `related` | every hop of the call chain behind the finding |
| `contracts` | for a contract report, the `kind` and `name` of each contract it is of |
| `evidence` | what was established (for `OPT` rules: the proof obligations) |
| `blocker` | the obligation that blocks an automatic fix, if any |
| `fix` | byte-span edits for proven-safe rewrites |
| `sites` | the violation sites a contract report stands for, when more than one |
| `unresolved_sites` | for an effect boundary's `unresolved-calls`, `unresolved-writes`, or `unresolved-reads` report, every site it stands for, with why heki cannot judge it ([Output Formats](https://heki.koxudaxi.dev/output-formats/#what-an-effect-boundary-cannot-judge)) |
| `allowed_examples` | for a contract report, up to three public functions (`fqn`, `path`) that do the same from a place the contract allows, which `help` names |

`severity` is `error` for a bug that can be critical (a wrong result, an exception, a lost
update, a deadlock, an event loop held up for every other task, a broken contract) and `warning`
for slower code or a bug that is rarely harmful. A heuristic report, and in test code a report of a
default rule or of a file that does not parse (`invalid-syntax`), is a `warning` unless
`lint.severity` names it, and a report of a contract with `fail = true` or of a rule
`lint.fail` lists is an `error`. An `error` fails the run.

## `heki inspect --output-format json` (experimental)

One versioned object about one function (with `-` and the names on standard input, one per
line, an array of them from one analysis, in the order of the names):

| Field | Content |
| ----- | ------- |
| `version`, `heki`, `root`, `query`, `resolved_from` | the version of the object, the heki release, the project root, the symbol as given, and how it named the function (`name`, `glob`, `suffix`, or `line`, and `null` for an exact full name) |
| `complete`, `errors` | `complete` is false when `errors` lists the files heki could not read or parse |
| `function` | the function: full name, module, kind, definition lines, `async`, `generator`, `abstract`, `stub`, class, decorators, parameters, the call that offloads it to a thread or process pool, and whether a caller drives it without an event loop |
| `effects` | the network, database, file, subprocess, sleep, and lock waits it reaches, and the clients and queries it creates, each with the shortest call chain |
| `starts` | the processes and threads it starts, itself or through calls (`party`: `process`, `thread`, or `thread_or_process` for a pool that may run either), each with the library call, the call chain, what the call hands the party (`argv`, `env`, `cwd`, `target`: the variable's name or the expression, and the parameters it may be), whether the call waits for it (`waits`), and what the function making the call does with the object ending it (`handle`: the calls there ending it, `with` for the end of a `with` over it, `returned_as` `result` or `result[i]`, and `kept_in` attributes and globals) |
| `waits` | the waits it reaches whose library call takes a timeout (a lock's `acquire`, `Event.wait`, `Queue.get`, `Future.result`, `Popen.wait`, `subprocess.run`), itself or through calls, each with the library call, the call chain, and where the timeout comes from (`timeout.source`: `absent` when the call leaves it out or passes `None` and waits without a limit, `constant` for a literal or a module constant, `parameter` for a parameter of the function as it is on every path, `derived` for a value computed from its parameters or replaced on some path (`if timeout is None: timeout = 5`), `deadline` for a value computed from a local holding a clock reading plus a budget (`deadline = time.monotonic() + timeout`), and `other`, also for a value computed from a constant or a default up the chain), followed up the chain through the parameters it is, with the parameters (`params`), the deadline's name (`deadline`), the value as written (`text`; `default` when it is the default of a parameter the call leaves out), and the call deciding it (`path`, `line`). Through callees, one wait per kind of effect, the one `effects` shows. Opt-in: computed only for `heki inspect`; no rule reads it |
| `changes` | the parameters, `self` attributes, other objects' attributes, module globals, and closure cells it changes, directly or through calls, with the call chain to the change |
| `retains` | the parameters it stores where they outlive the call |
| `only_reads` | its parameters annotated with a mutable container (`list`, `dict`, `set`), those it and every function it hands them to only read (no change, no store, every call resolved), those whose uses the read-only type (`Sequence`, `Mapping`, `AbstractSet`) allows, those whose name it binds once, and, by parameter it only reads, the kinds of read that reach the object here and in the functions it is handed to (`reads`). These are the function's facts: `heki recommend` also checks that no project subclass of the argument's class changes it in one of those reads, so a parameter listed here is no proof that every override only reads |
| `returns` | whether its result is a new object, a parameter, or state that outlives the call |
| `registered` | each registration that may reach it through a table of callbacks and a lookup by name (`getattr(self, <name>)`), with the parameter bound to the registering object and its class, the condition (`selector` equals the function's name, and `others_open` when the name is not a constant), the sites on the way, and what it changes of that parameter under the context. Advisory: no other fact or report assumes it |
| `raises` | the exception classes it may raise, each with at most four ways out of each kind (`ways`: a `raise` of the project, a call given a value that is no constant, a call given only constants, each kind with one per place it is raised, those no clause may take first, then the shortest. `more` says ways of a kind that may leave the function were left out: ways a callee left out count only where the clauses around its call let the class through). A way is a `raise` statement of the project whose class heki names (`origin` `raise`, with the message the exception is given: `absent`, `constant` for a string literal, or `built`), or a call of a library function the [catalog](https://heki.koxudaxi.dev/configuration/#ecosystem-knowledge-toolhekiecosystem) lists as raising the class (`origin` `call`, with `on`: `environment`, or `input`, counted only where some value the call is given is not a constant), with the calls from the function to it. An exception a library function raises with no catalog row is not listed. The `except` clauses on the way take a class by its MRO, and a clause that raises the exception again hands it on. `maybe_taken` says a clause heki cannot decide (the clause's class or the raised class is unknown to it) may take it. `open` says it may raise more than it lists: a call heki cannot resolve, a raise of a value of no known class, or a call cycle past its pass limit. Each class also has `before` and `after`: what outlives the call that may change before a raise of it, and past one on the way the call would have gone on (what a raise there skips), each with the parameters by name (`params`), the attributes of `self` (`self_attrs`, at most eight), `globals`, `output` (a warning, a log record, `print`) and `open` (a call heki cannot resolve, more than eight attributes). An effect counts on a side wherever it may run there, a call's effects count through the arguments it binds, and a change of an object the caller made itself is not listed |
| `imports` | the modules it may import when it runs, itself or in the functions its calls run: an `import` statement in a function body, and a call the [catalog](https://heki.koxudaxi.dev/configuration/#ecosystem-knowledge-toolhekiecosystem) lists as importing a module by name (`importlib.import_module`, `__import__`), each with the shortest call chain. `module` names the module, or the start of its name and `*` where the code fixes only that (`pkg.plugins.*` of `f"pkg.plugins.{name}"`). `param` names the parameter whose value names it instead, which each call decides: a caller passing a string constant names the module, one passing its own parameter hands it on. A module whose name heki cannot tell has neither. `keys` lists the keys of `sys.modules` the import sets, the module's name and each package's above it, top-level first, each but the first also bound as an attribute of the one before it. `by` is the import (`import` for a statement), `at` its place, and `chain` the calls to the function holding it. A `from` import lists the package it names, not a submodule it may load. An import under `if TYPE_CHECKING:` or in a module body, and a call that runs in a worker, are not listed. `more` says it may import more: past 16 modules, or in a call cycle past its pass limit. Not an effect and no reason for `impure`. Opt-in: computed only for `heki inspect` and the language server |
| `slots` | for a method, what the project stores into the containers the attributes of its class's instances hold, by attribute and part (`items` of a list, deque or set, `values` of a dict, or the value under one string-literal key), with the classes stored and the place of each store; no classes when a store adds a value heki gives no class, or more than 3 classes. An annotation naming item types (`list[Any]`) does not hide the stores. Absent for none. Opt-in: computed only for `heki inspect` and `heki recommend` |
| `patches` | the function's own calls of library rows that change state a test or a scope undoes later (`monkeypatch.setattr`, `delitem`, `setenv`, `syspath_prepend`, `chdir`, `context()`), each with the call, its place, what it changes (`target`, and `key` when the call spells it as a string), `undo` (`old-value`: the old value, or its absence, is recorded whatever it was; `if-present`: recorded only when the name is present, so a delete of an absent name with `raising=False` (`raising_false`) records nothing and what code adds under that name afterwards stays; `whole`: the whole container is restored; `scope`: every call on the object the block yields is undone when it exits). Absent for none |
| `purity` | `pure`, `impure` with the reasons (`starts_processes` and `starts_threads` among them), or `unknown` with the reasons. Whatever the verdict, the functions below it whose calls heki cannot resolve, nearest first, each with the call chain to it, and what the verdict assumes |
| `callees` | the project functions its calls run, in the order of the calls, each with the place of the call and `candidates`, how many functions the call may run (1: heki resolved it to that function alone. A call of a method subclasses override lists each of them). Calls heki cannot resolve and library calls are not in it (`purity.unknown_reach`, `effects`) |
| `callers` | who calls it, whether in a loop. For a pytest fixture, also the tests and fixtures pytest calls it for (`fixture`: the name they request, and `by` a `parameter`, a `usefixtures` mark, or an `autouse` fixture in their scope), as pytest looks the names up from each test, the fixtures' too. With `--callers`, transitively |
| `reports` | what `heki check` reports in it. With `--callers`, also above it |
| `contracts` | the contracts that name it, with its roles in them, and the contracts the reports above are of (role `reported`) |

- `pure` means heki found no effect and no change of an input or of shared state, and resolved
  every call below. Libraries heki's catalog does not list count as having no effects.
- Constructing an object changes no existing one: `changes.class_attrs` marks the writes of an
  object under construction `fresh` (one the function allocates and fills, or the `self` of a
  class's own initialization, written by the initializer or by a helper it passes `self` to).
- `purity.unknown_reach.entries` lists the functions heki cannot follow among the function and
  its callees (a call it cannot resolve, or a body only a stub declares), nearest first, at most
  100; `truncated` says there are more. `purity.unknown_at` is the first of them. Both are given
  for an `impure` function too: what it changes may then be incomplete.
- A field the configuration does not compute is `null`, with the setting that computes it.
- Fact keys carry no line numbers, so a diff of the objects before and after an edit shows only
  what changed: a new entry in `effects`, `changes`, `retains`, `only_reads`, or `returns` is new
  behavior, and so is a parameter leaving `only_reads.params`. Tell the user about it unless they
  asked for it.
