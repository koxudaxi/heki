# Configuration Advice

!!! warning "Experimental"

    `heki recommend` is experimental: what it prints, its policies, and its JSON object can
    still change in any release. See [Experimental Features](experimental.md).

`heki recommend` analyzes a project as `heki check` does and prints advice on its
configuration, with counts from the project: which rules to turn on, which walls between packages the
code keeps, which parameters can be typed read-only, and the keys to add to `[tool.heki]`. The default
text fits on one screen, and `--all` prints every section with the evidence. It changes no
file of the project and runs none of the project's code. A run over unchanged files prints the
report it keeps in the [cache](configuration.md#the-cache).

```console
$ heki recommend
$ heki recommend --all
$ heki recommend app --output-format json
```

It takes the options of `heki check` that decide what is analyzed: `--select`,
`--extend-select`, `--ignore`, `--heuristic` / `--no-heuristic`, `--config`,
`--target-version`, and `--baseline`. The advice is relative to that configuration. `--all`
prints every section. The JSON object holds every field without it too, and `--all` lengthens its lists: every
block of contracts, where it holds the first 3 of each kind, up to 50 of the sites that keep blocks at
`unresolved = "ignore"`, where it holds 5, and the heuristic suggestion groups. `--focus types`
prints the [suggestions](#suggestions) alone, with every exact group, and `--focus types --diff`
prints them as a patch ([below](#applying-the-suggestions)).

## What it prints

The default text holds five parts, each a repetition of fields of the JSON object
([the example](#example) shows one):

- **The header**: the root, the files and functions analyzed, and the reports `heki check` shows
  now. With a baseline, also how many more it allows.
- **Rules to turn on**: at most 5 rules, bugs first, then bugs that are rarely harmful, then slower
  code. A rule is listed when the block enables it ([below](#which-rules-the-block-enables)) or when one of its reports is
  exact, and never when it is experimental. Each row gives the reports it would add and how many of
  them are exact, and with a baseline the regressions among them. A line under the rows gives the `heki check --extend-select`
  command that shows them, and another counts the other rules with reports here. When the keys add
  `src`, the rules among the keys are counted with it, and `heki check` shows their reports once
  the keys are added.
- **Walls between packages**: the [contracts of import-linter](#contracts-of-import-linter) in one
  line, when the project has some, and at most 3 [import walls](#import-walls). For a wall that imports
  cross, the number of these imports and the first of them.
- **Read-only parameters**: the number of [suggestion](#suggestions) groups heki is sure of, the
  command that applies them, and the first 3. With `--only-path` or `--only-private`, also how
  many groups they leave out. The part is left out when there are none.
- **The keys to add or change**: `src`, the rules, and the walls nothing crosses. The part is left
  out when there are none.

The last line says what `--all` adds, with the number of contracts on who may write or call
what that the code keeps. It gives no number when `--all` has more of them, since those are not
checked in this run.

Each command on the screen carries the paths and options of the run. With paths that leave out
Python files of the project, a note under the header names them: the walls and the parameters hold
for the analyzed files only.

## With `--all`

`--all` prints these sections:

- **The project**: the root, and the files and functions analyzed.
- **Reports now**: what `heki check` prints with the configuration, as exact and heuristic
  reports (reports sharing a root cause count once, as `heki check` folds them), and the
  heuristic reports that `lint.heuristic = false` withholds (those of the rules that run and that
  no selection names). With a baseline, the reports it allows and the regressions.
- **Read-only parameters**: the [suggestions](#suggestions), counted exact and
  heuristic, and whether heki found a type checker's configuration (without one, half of each
  guard is missing). Every group is listed by rank, each on one line with its
  place, function and parameter, the annotation now and as proposed, and its labels, the heuristic ones last with
  the premises they leave open. The lines under them say what each group states, what reports a
  later change of the type it writes, what each label shown means, and the command that applies
  the groups heki is sure of. The edits are in the JSON object; none of it enters the block.
- **Rules to turn on**: every rule the configuration leaves off, and every exact rule
  whose heuristic reports it withholds, with the reports naming it in `extend-select` would add
  (exact and heuristic, and with a baseline the regressions among them), its consequence, and
  the published measurement of how often its reports are right about the code
  ([Rule Precision](precision.md)), or "not measured". A rule that runs now and withholds its
  heuristic reports says so. A line under the rows gives the `heki check --extend-select` command
  that shows the reports they count (with the paths given; a rule the configuration ignores is
  left out of it, since `ignore` wins). The rules without reports here are on one line: how
  many, the exact ones, the experimental exact ones apart, and the heuristic
  ones. A rule whose published measurement is right about the code in
  under 70% of its reports is not suggested: it has no row, the command does not name it, its
  reports are not counted, and a line of its own names it. The last lines show how to run `IMP107` and `MUT103`, also when a
  summary snapshot is saved or given with `--snapshot PATH` (`heki recommend --all --select IMP107 --snapshot base.json`).
- **Rules the code already follows (contract candidates)**: the `write-owners`, `call-owners`,
  and `effect-boundaries` contracts the code already keeps, as blocks: the
  candidates whose entries differ only in their targets or scopes are one entry. Each block has its confidence, evidence, and the trial run of
  its rules that verified it, and the class patterns tried for it ([below](#blocks-and-class-patterns)).
  Then the
  sites heki cannot tie to a class that keep blocks at `unresolved = "ignore"`, each once with
  the candidates and blocks it holds back, and the candidates a trial rejected, with the report
  it made. The last line counts the private attributes and methods left out, which Ruff's
  `SLF001` covers.
- **Import walls**: the boundaries the packages and file roles of the project show, at most three
  ([below](#import-walls)), or what heki looked for when there is none.
- **Contract entries that match nothing**: the entries of the contracts configured now that name
  no definition, attribute, method, or `__dict__` key in the analyzed files, and the
  `lambda-parameters` tables that select no lambda, with the existing names like each, as
  `heki check` warns about them
  ([Entries that match nothing](contracts/governance.md#entries-that-match-nothing)). They are listed
  whatever `lint.unmatched-contract-entries` says, and the section is left out when there is
  none.
- **Why some reports are heuristic**: the heuristic reports of exact claims (the heuristic reports
  of the exact rules `heki recommend` suggests), counted by the premise of the claim each leaves
  open and why ([Rule Precision](precision.md)), or by the condition of the exact tier that is no premise
  ("Trip count open": the claim holds, and the change pays off only over a loop the data
  sizes). Each row says what the cause states, how many reports leave it open, how many leave
  nothing else open, and what closes it: an annotation, which must be true; a change of the
  code; heki's catalog, which no configuration sets (the row says where to report the case);
  or nothing you can apply. None of it enters the block. A report whose rule records no cause is counted
  as "not recorded", never given a guessed one.
- **Code heki cannot see into**: where heki is silent, so no count of reports applies (see
  [below](#code-heki-cannot-see-into)). It comes after what heki found in the code. The
  source-root candidates, the one part that enters the block, come first.
- **Notes**: what to know to weigh the advice. How many of the reports shown now (with a
  baseline, the regressions) make `heki check` fail, with the Ratchet baseline that records them
  so that only new ones fail. At the default `fail-on`, how many do not (warnings), which
  `fail-on = "warning"` would make fail it.
  When contract candidates are listed, a note says that they are invariants the code keeps today,
  not architectural intent: adopt only the boundaries you intend to keep. It says that each table
  sets a `message` and that its reports fail `heki check`, and asks to consider a
  `CODEOWNERS`-protected `heki.toml`, with the legacy violations of a stricter wall in a Ratchet
  baseline, not in an allowed list.
  When the paths given leave out Python files below the project root, the note names them: heki
  takes the files it analyzed as the whole project, so what it says about callers, readers, and
  writers holds for those files only. It counts up to 50 such files, among the first 10,000
  entries below the root.
- **The keys to add or change**, for the file the project reads its configuration from:
  `[tool.heki...]` tables in a `pyproject.toml`, tables at the top level in `heki.toml`,
  `.heki.toml`, or a `--config` file. Without a configuration file, the keys go into a new
  `pyproject.toml`. The block only adds: an array the file already sets is written whole, with
  the additions named in a comment, since TOML cannot append to an array. A contract table that
  sets `unresolved = "ignore"` or `own-receiver = "allow"` says why in a comment after the key:
  the first access heki cannot tie to a class (`# 1 write on an object of unknown class (MUT205):
  app/admin.py:14`), what heki may not see, that the configuration ignores the rule of such
  accesses, or the methods using the targets through `self`.

## Code heki cannot see into

heki reports nothing through a call it cannot follow, so these parts list calls, not reports.
For each call it says how many are awaited, how many may hold up an event loop (not awaited, in
an `async def` or in a function one runs on its thread), and how many run in a loop or below
one.

Calls in test code (as `relax-async-in-tests` finds it), in examples and documentation code (below
an `examples/`, `example/`, `samples/`, `sample/`, `demos/`, `demo/`, `docs/`, or `doc/`
directory, or a `docs_src/`, `tutorials/`, or `tutorial/` one), and in vendored code (below a `_vendor/`, `vendor/`, `_vendored/`, `vendored/`,
`third_party/`, `_third_party/`, or `thirdparty/` directory) are listed apart, after the
project's own code. The counts (the JSON's `totals`) keep every call, name, and group. The JSON
lists the first 50 entries of each list (and of each package's names), and sets `truncated`
when a list holds fewer than there are. Each name and group it lists carries its `code` (`own`,
`test`, `sample`, `vendored`). The text counts the code listed apart on a line with the first
few. Each list is ranked by keys that are counts or facts, each only breaking the ties of the
one before, never by a weight: the keys of each list are given with it below.

- **Calls of packages heki's catalog does not cover**, by the name an entry of
  `[[tool.heki.ecosystem]]` needs (entries are looked up by that exact name, without
  inheritance or aliases). heki takes such a call to have no effect. For the 64 names with the
  most reach, a trial run gives each a catalog entry that waits on the network and sends a
  database query (`effects = ["blocking_net", "db_query"]`) and says what `heki check` would
  then print through it, exact and heuristic: "if it waits" (`EFF101`) and "if it sends a query"
  (`EFF103`). heki cannot know what a library call does, so no entry enters the block, and the
  trial's counts are kept out of every count of reports, and of the ranking: what heki would
  report if the call waited says nothing of whether it does. Add an entry if you know what the
  call does. The names the project's own code calls are tried first. The text lists the names
  whose trial changes a report, one row per receiver (a class with the methods of it called, a
  name another listed name extends being a class, or a module with the functions of it called;
  a row of several names says how many, and the JSON lists them), those called on an event loop
  first, then the most calls. A loop is no key for library names: a library call in a loop is
  as often in-memory work as a query. The names only code listed apart calls are counted on a
  line. It counts the others on a line each: the names whose trial changes no report, with the
  first few by reach, and the names not tried.
- **Names heki's catalog lacks in packages it covers**: the same, for the names the trial shows
  heki would report through. If such a call waits or sends a query, report it at heki's issue
  tracker: the catalog should list it.
- **Calls heki does not resolve**, by function and reason: a parameter without annotation, a
  parameter of a lambda (`lambda-parameter`: no annotation can type it, so the advice is to type the
  parameter of the callable the lambda is passed to or to give its classes in a `lambda-parameters`
  table, and the annotation line above does not count it; `unpassed-lambda-parameter` for a lambda that is
  no argument of a call, where the advice is a named function with an annotated parameter), an annotation that names no class heki knows, a value annotated `Any`, `object`, or `Callable`, a
  name nothing heki sees binds, a protocol whose implementations heki cannot list, a call's
  result or an attribute heki gives no class, a method named at run time, more implementations
  than heki follows, or a member heki does not find. An annotation would resolve most of them;
  an annotation is an edit of the program, so none enters the block. The list (the JSON's
  `unresolved`, the first 50 of the project's own code, then the first 50 of the code listed
  apart) holds the project's own code first, then by function: a function with calls on an
  event loop first, then the one with the most calls in loops (heki resolves no function there,
  so the loop rules cannot see what the call repeats per item), then the one with the most
  groups (values heki gives no class, one per reason and parameter), then the most calls; a
  function's groups stay together. A function is its file and its name: a function `c` of the
  module `a.b` and a method `c` of the class `b` of the module `a` print the same name, and are
  two functions.
  `reaches_blocking` says whether the function reaches a blocking effect heki sees. The text
  prints one row per function, its reasons joined, and one row for the functions of one file
  whose groups say the same (the same receiver, as far as heki can tell: `f and 2 more`), with a
  `blocking` column for `reaches_blocking`; the rows of code listed apart are counted on a line,
  and the groups past the list on another.
- **Source roots**: a directory below the project root, neither a source root nor a regular
  package (a directory with `__init__.py` is imported by its own name, so heki never takes one
  for a source root), below which the dotted path of an import that names no project module is a
  file (`backend/config/env.py` for `import config.env`) is a candidate for `src`. So is, without
  such an import, a directory that holds the project's own package, by the name its files are
  installed under. The build settings give it (`packages`, `package-dir` and `packages.find` of
  setuptools, and the package names of Hatch, uv and Flit). Where they name no package, the
  project's name does (`lib/acme/__init__.py` in the project `acme`). An import of
  the standard library or of a package heki's catalog covers is no candidate's, unless the package
  is the project's own (`import sqlalchemy` in the repository of SQLAlchemy), and neither is
  one whose path is below several directories none of which holds the importing file. A project
  that sets `src` gets no directory for its package alone. The first
  8 candidates, those holding the project's package first, then by imports, are tried, each added to `src` with those already taken (the source
  roots heki detects are written out with them, since setting `src` turns detection off). A
  trial computes the module names with the directory added for every Python file below the
  project root, those the paths given leave out included (heki reads them for this; when they
  are more than the 50 it reads, no directory is tried), resolves each import as heki's index
  does, and takes the directory into the block only when the imports it was tried for name its
  own files, no two files of one kind then define one module unless just those files did before,
  every import that names a module of the project now, and every import a directory already
  taken was taken for, still names the same module of the same file, no text an import by name
  may take names a module whose name would change (below), no baseline entry spells a
  module whose name would change, and no entry of a contract can name code of a file whose module
  name would change, by the old name or by the new one. The text of an entry before its first
  wildcard decides that: `app.db.*` can name code of `app.db`, and `*.db`, or a selector table
  without `modules`, code of every module. To add such a directory all the same, set `src` by hand
  and compare `heki inspect --contracts` before and after: an entry may match nothing then, and a
  contract that lost its code reports nothing. A text keeps a directory out when it is or starts
  with the dotted name such a module has now, or is that of the directory or of a package below it
  (`import_module("api.svc.db")`, `import_module(".db", "api.svc")`, `f"api.svc.{name}"`). In a file
  that uses `import_module` or `__import__`, every text counts, also one that starts with a dot,
  when it names another module from where its file moves to, and one without a dot, when it is the
  whole name. In the others, the texts of module and class bodies count, which another module may
  read as constants. heki does not follow each text to an import, so one that is no module's name
  for the program can keep a directory out too. It does not see an import in a function by an
  importer that got another name in another file (`from loader import fetch`), nor one that gives a
  package of one name and its module apart (`import_module(".svc.db", "api")`). A directory also
  stays out when a file of it would be named like a module built into Python, frozen in it, or
  loaded at every start (`backend/time.py`), whether or not the project imports it: Python finds its
  own module first. Which modules those are depends on the build of Python, and heki takes each that
  some build has. A file named like another module of the standard library (`backend/logging.py`) is
  no reason: Python finds that file first. The block is then checked whole: when it would
  make some other import resolve into a file below a source root that does not hold the
  importing file (`import utils` in `tool.py`, below `svc_a/` and `svc_b/`, would name
  `svc_a/utils.py`), the directory that file is below stays out and the others are tried again.
  heki cannot tell such a file is the one meant, and the block holds only what the trial
  checked. A directory whose path has a character of a glob (`app[0]`) stays out, as `src` takes
  none. `heki check` runs the same search without `src` and says in one line what it found
  ([Module names follow the source roots](configuration.md#module-names-follow-the-source-roots)). The calls of names of those files are left out of the library names.
- **Imports by the path from the project root**: how many imports name files below a detected source
  root so (`import src.store.db` for `src/store/db.py`, which heki names `store.db`), with one of the
  names, and what `src = ["."]` changes. heki follows none of these imports, and the block never
  holds this key: it gives every module below the source roots another name.
- **Functions with an A1 hazard** (frame introspection, `exec`, a body too large to model):
  the Soundness lane proves nothing in them. `heki assumptions` lists them.

## Which rules the block enables

A rule enters the block when it reports here, is not experimental, reports bugs that heki rates
worth failing a run for (its severity is `error`), and no published measurement shows real harm
below 10%. A rule with no published measurement can enter, and its row says "not measured". The
other rules are listed with the reason they stay out:

- slower code, and bugs that are rarely harmful, are worth reading but not worth failing a run
  for;
- a bug rule whose harm is not assessed yet is listed "for review" and never enabled;
- an exact rule that is opt-in for its share of real harm (`MUT101`) is listed "for review" too:
  few of its exact reports, which fail a run once it is selected, were of real harm, and its
  published measurement covers only its heuristic reports;
- experimental rules are listed apart, under "Optional", and never enabled;
- a rule measured right about the code in under 70% of its reports has no row: a line of `--all` names
  it, and the JSON output keeps its entry with that reason;
- a rule the configuration ignores stays ignored;
- `IMP107` (experimental, opt-in) and `MUT103` compare with a summary snapshot you save with
  `heki snapshot --write` (for `MUT103`, while the configuration enables `MUT103`), and run in
  `heki recommend` only when the current selection enables them;
- contract rules run when their contract is declared, so they are not listed here.

## Which contracts the block declares

Candidates are drawn from what the code does, never from names:

- `write-owners`: an attribute of a project class written after its object is constructed only
  by functions of one module, and read in at least two other modules. The entry allows the
  smallest of `module.Class.*` and `module` that covers the writers. An attribute written
  only while its objects are constructed (by an initializer, or by a function filling the object
  it constructs) gets an entry that allows no writer.
- No contract is proposed on a private name (`_name`) that the module of its class owns: an
  attribute only that module writes, or only it reads, and a method only it calls. Ruff's
  [`SLF001`](https://docs.astral.sh/ruff/rules/private-member-access/) reports a use of a
  private name outside its class, so such a table would repeat it name by name. The section
  counts the names left out (`private_left_out`). A private attribute that one other module
  writes gets its `write-owners` candidate, since `SLF001` does not say which module that is. No
  `read-owners` contract is proposed. Declare one for a reader you want to name.
- An ownership candidate is judged by the accesses of its class's family, the class and its
  project subclasses, since its target covers them: their writers and readers, and the modules
  reading the attribute on objects of any of them. A method accessing the attribute only
  through its own receiver (`self.items.append(x)` in a subclass) may be in any module: when one
  is outside the owner's module, the entry sets `own-receiver = "allow"`.
- A write is counted where the contract judges it. A private helper (`_name`) hands its writes
  to the functions calling it, on the objects they hand it: `resolver._register(x)` in another
  module is a write of that module's function, not one through the helper's own receiver. A
  private helper that only its own recursion calls keeps its writes. The contract allows such a
  write when the caller or a helper on the way is an allowed writer, so the writers' module is
  one holding a function on the way of every write, the class's own module first: when every
  caller in other modules writes through `Resolver._register`, the entry allows
  `app.models.Resolver.*`.
- Test code, samples, vendored code, and scripts beside the program never define an owner, and
  their reads and uses of a class do not count. An attribute such code writes other than through
  its own receiver or a helper of the program gets no candidate, since that access would be a
  report of the contract.
- `call-owners`: a method that changes its object, called only by functions of its class's module,
  whose class is used in at least two modules. Such a method writes an attribute of its class
  through its own receiver (`self.items.append(x)`), itself or through a private helper it calls
  on it, after the object is constructed. Special
  methods, properties and other methods a decorator replaces, class methods, and static methods
  are left out. A method no call heki resolves reaches (one only `getattr` or a table of handlers
  runs) is not proposed. The candidates of one class allow the same callers: the smallest of
  `module.Class.*` and `module` that covers every function calling one of them. A method calling
  one through its own receiver (`self.add(x)` in a subclass) may be in any module: when one is
  outside the class's module, the entry sets `own-receiver = "allow"`. A private method is not
  such a method: the rule judges its calls where it is called, on whatever object, so its call
  counts as one from its own module.
- `effect-boundaries`: a module whose functions reach no blocking call, with
  `forbid = ["blocking"]`; a package whose every module qualifies is one scope, which names the
  package's own module and the modules below it (`pkg.*`), also when it has no
  `__init__.py` yet. A scope has at least three functions. A package holding test code names its
  other modules one by one, not by a wildcard. A module each function of which reaches code heki
  does not see (a facade over a native extension, for one) does not qualify: nothing heki saw
  would back the wall. A boundary is proposed only around code an event loop runs: a scope none of
  whose functions is an `async def`, or runs on the thread of one, gets no candidate, and the
  output says how many modules were left out for that reason.
- `effect-boundaries` with `forbid = ["reads-environment"]`: a module none of whose functions
  reaches what the ecosystem catalog tags as a read of the environment (`os.environ`, `os.getenv`,
  `sys.platform`, `importlib.import_module` of a module that is not the project's, see
  [`reads-environment`](contracts/effects.md#effect-boundaries)), grouped into scopes as above, sync
  code included. A scope names a module with its body, so a member whose body reads the
  environment is kept in a function table whose `exclude` takes its body out
  (`{ modules = ["app.core.*"], exclude = ["app.core.rules.<module>"] }`): its functions,
  also those added later, stay inside the wall, and its body outside.
  These boundaries are proposed only when
  some module of the program's code does read the environment, so that the wall keeps something
  apart, and the output counts the functions that do: a wall over them would need a baseline, and
  none is proposed.

Each table the block writes sets `message`, the help of every report of the contract: what it
keeps and how to make the change without crossing it, or to ask a maintainer to change it (an
ownership table names the functions it allows: "only the functions of `app.store` change these
attributes after their object is constructed: change them there, or ask a maintainer to change
this contract"). It leaves `fail` at its default, `true`, so that a report of the contract fails
`heki check` whatever the rule's tier and the `fail-on` setting. Where a `<kind>-defaults` table
of the configuration sets `fail = false`, the table writes `fail = true`. A table of high
confidence (below) is ready to enable as it is (`ready` in the JSON object), except a `write-owners` table that allows no writer
after construction: it gathers every attribute no code changes today, public names other code may
set by design among them, so review its targets first.

No candidate is drawn from a module holding test code, as `relax-async-in-tests` finds it: a
test file (Django's `tests.py` and the files the project's pytest `python_files` setting names
included, below `testpaths` when it is set), nor from examples and documentation code, vendored code (as "What heki
cannot see" finds them), or a top-level folder of scripts (`scripts/`, `tools/`, `benchmarks/`)
that the distribution does not ship: none of them is the program's code. Its classes get no ownership
contract and its functions no boundary. Nor
is one drawn from a module whose name, taken from its path, has a character a pattern cannot
spell literally: a `:`, or glob syntax (`routes/[id].py`). Nor is a candidate proposed when any
entry of its contract (including entries inherited from a `*-defaults` table) would be rejected
as ambiguous because the project reads its dotted name both as a module and as a name bound by
its package; it is left out before ranking rather than listed as rejected or untried. A boundary
with an entry that names nothing `heki check` accepts, such as one inherited from a `*-defaults`
table with `lint.unmatched-contract-entries = "error"`, is left out after the trial, and a note
says which entry.

What the configuration already declares is not proposed: an attribute a `write-owners` target
names, a method a `call-owners` target names, and a module an effect boundary
forbidding every blocking effect, or forbidding `reads-environment`, covers. A kind whose rule the
configuration ignores is not proposed either. When the block sets `src`, a new source root renames modules and resolves imports heki does
not resolve now: the candidates come from the discovery run again with it, and the contract trial,
the pattern trial, and the verification run analyze the files with it too, so that the block names
each candidate as `heki check` names it once `src` is set. Each target is written with its whole
module path (`app.models.Order.items`).

The contract trial declares every candidate and every import wall at once, the ownership contracts with
`unresolved = "unique"`, and runs their rules (`MUT201` and `MUT205`, `MUT204` and
`MUT207`, `EFF201`) as `heki check` would: inline suppressions and
`per-file-ignores` apply, and the reports inline suppressions drop are counted apart (a rule
`per-file-ignores` turns off for a file reports nothing there). A candidate the rule of its
contract (`MUT201`, `MUT204`, `EFF201`) reports is rejected and listed with the first
report. Reports of `MUT205` or `MUT207`, accesses
on objects of unknown class (for `MUT207`, calls of a method named like a target on such an
object), reject no candidate: they make it medium (below). Of each kind, the trial declares the
first 32 candidates: `write-owners` with the attributes changed in place first, then by the
modules reading them; `call-owners` by the methods
of the class times the functions calling them, the methods of one class taking one place
together; boundaries by their functions times the functions calling into them from outside. Each
family of boundaries (blocking calls, environment reads) has 32 places of its own, so that one
takes none from the other. The configuration's own `write-owners` contracts take places of the
32.

| Confidence | When |
| ---------- | ---- |
| high | the trial reports nothing for the contract, and no inline suppression drops a report of it, every Python file below the project root was read, parsed, and analyzed (when the paths given leave part of the root out, the count of the files there got to its end and found none), no function of a boundary's scopes, a module body it holds included, reaches code heki does not see (a call it does not resolve, a library name without a catalog entry, a function it does not model), and no name of the block's targets that a project class they do not cover has too is public |
| medium | the trial reports no violation, but `MUT205` or `MUT207` reports accesses on objects of unknown class (they are listed), an inline suppression drops a report of it (each may be a crossing of the contract), files were left out (or the count of them stopped before the end) or could not be parsed, a scope function reaches code heki does not see (it is listed), or a project class the targets do not cover has a name they name that is public (no leading `_`; they are listed): such a name is often one of a protocol or of an API other code uses, so the table wants a review |

With `unresolved = "unique"`, an access on an object of unknown class of a name a class the
targets do not cover has too is reported only where a caller binds the object to an instance of
a target's class ([Names other classes have](contracts/ownership.md#names-other-classes-have)),
so such a name does not keep a block from being enabled. A private one (`_buffer` of a stream and
of a transport) is the state each class keeps under its own name, and its block stays high. The
block lists the names (`shared_names`).

A class has a name when it declares it (in its body, set on its instances by its methods or its
module, or stored on the class object) or the code writes it on objects typed with the class. A
name a project base declares is the base's: a target on a subclass naming it names a name the
base and its other subclasses have too. A protocol has no objects of its own and a `TypedDict`'s
keys are items, so neither has a name here. The names are those of the contract trial's
analysis, which has the facts of the contracts it declares.

Medium candidates are in the block too, an ownership one with `unresolved = "ignore"`: heki may
not see every access on objects of unknown class (in the files left out or not parsed, for one)
that the rule of such accesses would report. A high one leaves `unresolved` out, so it takes the
default, `"unique"` (written out when a `<kind>-defaults` table of the configuration sets another
value), unless the configuration ignores that rule (`MUT205`, `MUT207`): it stays
ignored, so the entry sets `unresolved = "ignore"`. A candidate on a subclass is
left out when the one on its base class is kept: a target covers the subclasses of its class.
Every candidate carries the caveat that accesses inside code heki cannot follow are not seen.

### Import walls

An import wall is an [`import-boundaries`](contracts/imports.md) table drawn from the packages, the
file names, and the imports between the project's modules. Test code, samples, vendored code, and
top-level folders of scripts (`scripts/`, `tools/`, `benchmarks/`) are left out, and so are imports
under `if TYPE_CHECKING:`. heki proposes at most one wall of each form and three in all, those nothing crosses first, in the
order of this table. A key of a wall has few patterns, so that a person can review it:

| Form | What it says | What the code shows |
|---|---|---|
| `entry` | in `app`, only itself and `app.main` may import `app.api.*`. Modules outside `app` are not judged | only modules directly below the project's package, or in a package of at most three modules, import the package, and it makes at least 20 imports that reach half of the other packages, or at least 100. With four such packages or more, the project is a set of features beside each other, and none is proposed |
| `role` | `app.*.repository` never imports `app.*.service` | the modules named `service` make at least 20 imports of those named `repository` and none goes back, with at least 10 modules on each side |
| `foundation` | `app.core.*` imports only itself from `app`. What it imports from outside `app` is not judged | at least 20 modules, or a third of the others, import the package, and it imports at most two other places |
| `private` | a private module (`_name`) is imported only inside its own package ([Private modules](contracts/imports.md#private-modules)) | packages make at least 5 imports of their own private modules, and nothing imports one from outside its package. A private module of the top package belongs to all of it and does not count |
| `tests` | `app` never imports `tests.*`. The test code inside `app` is left out | the package `tests` or `test` beside the project's package has at least 3 test modules, the project's package at least 5 modules, and none of them imports it. At most three names cover the test code inside the package |

The contract trial below declares the walls too. A wall it reports nothing for goes into the block,
and `heki init --contracts high` enables it.

A wall is enabled only when its patterns are the names the code writes. When a pattern starts with a
directory without an `__init__.py` (`backend.app.*`) and no import of the project writes that name,
the code may run from inside the directory and import `app.x`, which heki then cannot follow, and a
new import of this kind would cross the wall unseen. `heki init` writes such a wall commented out with
the `src` that would name the modules as the code does, and the default text leaves it out of the keys
(`unconfirmed` in the JSON object names the directory). The test package of a `tests` wall needs no
such import. A wall that imports in at most three files cross is
nearly kept (a `private` or `tests` wall that anything crosses is not shown at all): it stays out of the block, and the section of `--all` shows each crossing by file and line, how to
remove them, and the table. An import that an inline suppression hides is a crossing too. Once
nothing crosses the wall, `heki recommend` proposes its table in the block, with the `src` it
needs. A wall crossed in more files, with a module name the project reads two
ways, with an entry `heki check` refuses, or judging a file where `per-file-ignores` hides `IMP201`,
is listed as rejected. A wall is a description of today: enable it when the team means it.

A configuration that hides what crosses any wall, or changes what each judges, gets none, and a note
says why: it ignores `IMP201`, or it has an `import-boundaries-defaults` table.

With fewer than three walls to enable, [the contracts of import-linter](#contracts-of-import-linter)
that hold counted among them, `heki init --contracts high` also enables one `write-owners` table: the
public state that one module changes and most of the others read. It is the table of high
confidence, ready to enable, of attributes that each are public, written after construction by one
module, the class's own or another with at least two functions writing them, and read in at least two
other modules. Other attributes with the same writers get a table of their own, and the two tables
name their attributes one by one. Only code of the program counts, no method of a test class. Of
several tables, the one read in the most modules is taken, then the first by name. The other
ownership tables are counted, and so is an `effect-boundaries` table of more than three scopes.

The `exclude` of an entry wall names the modules that import the package now, and no test modules.
When tests inside the package import it, add them (`"app.tests.*"`).

### Contracts of import-linter

When the project root holds a configuration of import-linter, its contracts are import walls of the
form `converted`, listed before the others. The team decided on them already, so the limit of three
does not count them, and none is rejected, however many imports cross it. The trial decides on them
as on the other walls, and one it would reject for another reason is not converted. The walls of the
structure take the places that remain: three, less the converted contracts that hold. A wall that one
of these says already is left out. The screen counts the contracts in one line, with those the
configuration declares already, and `--all` prints each with its table and the first three imports
crossing it. A contract that needs several tables, such as `layers` with two containers, is counted
as so many parts.
[From import-linter](contracts/migrating.md#from-import-linter) says what each contract becomes, and
which ones stay with import-linter. The modules of a `tach.toml` are converted in the same way
([From tach](contracts/migrating.md#from-tach)).

When only directories below the root hold such a configuration, a note names the first three of them:
run `heki recommend --all` there, with an empty `heki.toml` when heki has no configuration there. A file
import-linter could not read either is a warning that says where, and heki converts nothing.

### Blocks and class patterns

The kept candidates of one kind whose entries set the same keys but `name` and `targets` (or
`scopes`) are one block, whatever their confidence (the block takes `unresolved = "unique"` only
when every candidate in it does, and sets `"ignore"` otherwise): its targets are theirs, and its trial their reports, each once. A
contract reports every access of one of its targets that it does not allow, whichever target it
is, so the block reports what its candidates do. A block's confidence is the lowest of its
candidates', and it is named after its one target or scope, or else after what accesses its
targets (`attributes written by app.store.Store.*`, `methods called by app.ledger`) or where its
scopes are.

Where the census sees no function writing an attribute of a class or its subclasses that the block
does not allow, the block may name them all by one pattern, `module.Class.*`, which also names the
attributes the code adds later. On an object of unknown class, the pattern
names only the names the family has from project code, and with `unresolved = "unique"` only
those no class outside the family has. The pattern also names the attributes of the subclasses
and those added later, which their own methods use through `self`: a block naming a pattern sets
`own-receiver = "allow"`. The pattern trial declares each such pattern alone, with the
block's other keys, `own-receiver = "allow"`, and `unresolved = "unique"`, and runs the rules of its kind: the block names
the pattern in place of the class's targets only when the trial reports nothing for it that they
did not, under the contract's rule, under the rule of accesses on objects of unknown class when
the block reports them (on an object of unknown class a pattern names the names the class or a
project subclass has, [Globs on objects of unknown class](contracts/ownership.md#globs-on-objects-of-unknown-class)), and by
hiding a report of the configuration's own contracts. A refused pattern is listed with its first
report. A block ready to enable is left out when another ready block of its kind, allowing the
same functions, names its targets too, by its targets or by a pattern it names: a `Class.*`
block allowing the methods through their own receiver stands for a block listing other
attributes of the class.

Blocks are ranked within each kind: `write-owners` with an attribute changed in place first,
then by the modules reading their targets times their candidates; `call-owners` by the functions
calling their methods times their methods. The first 3 of each kind are shown and declared;
`--all` shows and declares every one. The sites of `MUT205` and `MUT207` reports
that keep blocks at `unresolved = "ignore"` are listed after the blocks, each once, with the
candidates whose trial reported it and the blocks they are in (shown or not), the first 5 by
the candidates they hold back (`--all`: up to 50). An annotation naming the object's class lets
heki judge such an access by that class.

The verification run then applies the whole block, the rules it enables and the contracts it
declares, as `heki check` would. The counts of the block's rules come from it. It also judges
each block as one table: with `unresolved = "unique"`, a name the classes of a block share may
be one no class outside its targets has, and then the block reports an access of it on an object
of unknown class that the trial of each class left to the callers. Such a block is medium, with
`unresolved = "ignore"` and a caveat naming the first site.

## How the advice is kept honest

- Every count comes from the project, through the analysis `heki check` runs: inline
  suppressions, `per-file-ignores`, and the baseline apply as they do there. With the block
  applied, `heki check` prints the reports it promises.
- A contract enters the block only when the trial of its rules reports no violation of it on the
  code as it is, and hides no report the configuration's own contracts make; accesses on objects
  of unknown class make it medium, with `unresolved = "ignore"`, and a public name of its targets
  that a class they do not cover has too makes it medium. The verification run then
  applies the whole block as `heki check` would, and a block whose targets report together there
  is medium.
- How often a rule's reports are right is quoted only from published measurements, with their
  sample, interval, and date; a rule without one is "not measured". No score is computed.
- What keeps a report heuristic comes from the report itself, as the analysis decided its
  tier; a cause the analysis does not record is shown as not recorded, never guessed.
- No library catalog entry enters the block: heki cannot verify what a library call does. What
  a trial entry would make `heki check` print is said as a condition ("if it waits") and kept
  out of every count of reports. `src` enters only after its trial.
- The same input, configuration, and heki version give the same report, on any machine and
  with any number of threads.
- It writes nothing and keeps every value the configuration sets.

## Example

A project with three modules and a test file:

```python
# app/users.py
import requests

def fetch_name(user_id: int) -> str:
    return requests.get(f"https://api.example.com/users/{user_id}", timeout=5).text

def load_user(user_id: int) -> dict[str, str]:
    return {"id": str(user_id), "name": fetch_name(user_id)}

def known_names(names: list[str], source: list[str]) -> list[str]:
    known = list(source)
    found = []
    for name in names:
        if name in known:
            found.append(name)
    return found
```

```python
# app/report.py
def total_and_count(rows: list[int]) -> tuple[int, int]:
    items = (r for r in rows)
    total = sum(items)
    count = len(list(items))
    return total, count


def average(rows: list[int]) -> float:
    return sum(rows) / len(rows) if rows else 0.0


def spread(rows: list[int]) -> int:
    return max(rows) - min(rows) if rows else 0
```

```python
# app/api.py
from app.users import load_user

async def get_user(user_id: int) -> dict[str, str]:
    return load_user(user_id)
```

```python
# app/billing.py
import stripe

async def charge(amount: int) -> None:
    stripe.Charge.create(amount=amount)
```

```python
# tests/test_users.py
def test_load_user() -> None:
    pass
```

<!-- Generated by scripts/build_docs.py from heki recommend on the example above: report. -->

```console
$ heki recommend app
heki recommend (experimental) on .: 4 file(s), 13 function(s); the rules of heki check make 1 report(s) now
  Note: 1 Python file(s) below the project root were not analyzed (tests/test_users.py), so the walls and the parameters hold for the analyzed files only

Rules to turn on
  MUT106     1 report(s),   0 exact  bug        iterator-double-consumption
  heki check app --extend-select MUT106 shows them
  1 more rule(s) have reports here: heki recommend app --all

Walls between packages
  None: the imports of t show no package that only the top of the project uses, none that the rest builds on, no private modules that stay inside their packages, and no test package the program leaves alone

Read-only parameters
  2 group(s) of parameters the code never changes: heki recommend app --focus types --diff | git apply
    app/report.py:2  total_and_count(rows)  list[int] -> Sequence[int]
    app/report.py:9  average(rows)          list[int] -> Sequence[int]

pyproject.toml: keys to add or change
  [tool.heki.lint]
  extend-select = ["MUT106"]  # adds MUT106

heki recommend app --all shows the evidence, and the code heki cannot see into.
```

<!-- End of the generated report. -->

## Suggestions

A suggestion is a claim about the code and the annotation edit that writes it in standard
typing. It is no report: it has no rule code, severity, suppression, baseline entry,
or exit code, and `heki check` never prints one. Edits valid only together are one group: a
parameter and the parameters it is handed to, and the same parameter of every definition of an
override family. The text lists them under "Read-only parameters", and the JSON object
under `suggestions`, with the edits.

The kind `readonly-parameter` suggests `Sequence`, `Mapping`, or `AbstractSet` for a parameter
annotated `list`, `dict`, or `set` that the function, and every function it hands it to, only
reads. What a suggestion states:

- **Only read here**, **Does not leave**, **Every call resolves and only reads**: the claim, from
  the facts `MUT110` reads, so the suggestion and its guard cannot disagree. When one is open,
  nothing is listed. A method called on a parameter annotated `Sequence`, `Mapping`, or
  `AbstractSet` reads as the same method of the builtin. An operator or a comparison can hand the
  object to the other operand's special method (`other == p` may run `other.__eq__(p)`, and which
  side Python tries first depends on the classes): only a builtin's keeps nothing, so the other operand is a value built in the function or of a
  builtin class no project class derives from. An item read of a `defaultdict` changes it.
- **The builtin's own reads**: the claim's last part (R2, read for the type the suggestion writes).
  A `Mapping` may be an instance of a project class deriving from `dict`, from a standard-library
  class of its family (`OrderedDict`, `defaultdict`, `Counter`, `UserDict`, `ChainMap`, ...), or
  from `Mapping` itself, or of a project class registered with one; a `Sequence` or an
  `AbstractSet` likewise. A `register` call heki cannot resolve, or a `__subclasshook__` in such
  a class, admits any class and leaves every parameter of the family out. The function's reads of the object, and those of the
  functions it hands it to, run that class's code if the class binds the method they run: item
  access (with `__missing__`), iteration (with the length hint `[*v]`, `f(*v)`, and `xs += v` take;
  `a, b = v` iterates too), size and truth, membership, comparison, conversion to text, operators,
  `keys()` and the items for `**v`, the length `case []` and `case {"k": v}` test and the `get` of
  the latter, the methods called by name (and `__getattribute__` for those), and what the catalog's
  `[[invokes]]` entry of a library call reading it names. A read with no such list (a library call
  without an entry, such as `bytes(v)`, or a method the builtin lacks) may run any member of the
  class. Such a class, or one a metaclass heki does not know creates, leaves the parameter out,
  counted by cause: `class Cache(dict)` with its own `__contains__` leaves out `k in m` on a `dict`
  parameter, not `m.get(k)`. So does a class deriving from `defaultdict` for an item read: the
  `__missing__` it inherits inserts the key. A class outside the project is taken to run what the
  builtin runs.
- **Literal container annotation**: a builtin `list`, `dict`, or `set`, or its `typing` form,
  after `Optional`, `| None`, and quotes; not `Annotated[...]`, a `Mutable*` ABC, or an alias.
  Its names are the module's: a name a function or class body around the `def` binds (`class
  list` in the enclosing function, a method `set` above it in the class) names that binding.
- **Abstract use**: every use exists on the read-only type; a set gives no iteration order.
- **Name bound once**, **Callees take it**, **Whole family** (no `Protocol` member, no
  `@overload`, a body that does something, the whole override family in the group), **Not
  replaced**, **Annotations stay unread** (every decorator in heki's table, of a `cached_property`
  the `functools` one only, no class machinery or base the catalog does not know, no use of the
  function as a value, no `dataclass` without a docstring for a constructor: it writes one from
  the constructor's signature; a decorator the catalog says reads the annotations later, when the application runs, as Typer's `@app.command()`, counts as a reader), **A name for the type** (an import of the module is reused when
  it runs before the annotation is evaluated: above the `def`, or anywhere under `from __future__
  import annotations`; on a Python 3.14 target, whose annotations are deferred without it, an
  import below the `def` still leaves the premise open).
- **No fact lost**: the annotation trial. Each file of the groups is analyzed again with their
  edits applied in memory, as the JSON prints them; a group whose edits change the facts of a
  function they edit or the file's reports, every rule selected, is withheld, and `withheld` says
  what changed (`trial-limit`: heki stopped trying the file, after four analyses with other edits
  or two checks of its reports). With an `import-boundaries` contract that walks imports, the
  reports of the modules it judges are checked too: an import an edit adds may be reached from
  them. A heuristic group is tried by its facts only, so this premise is never established for
  one.
- **A file to edit**: no generated file (a leading comment with `generated` or `DO NOT EDIT`),
  no function a stub declares; these, and test code, are counted under `left_out`.

When the claim holds and only a premise of the edit is open, the group is heuristic, listed with
`--all` with the open premise and its place. A `list[str]` parameter is heuristic too: a
`Sequence[str]` also admits a plain `str`. heki looks for a type checker's configuration
(`[tool.ty]`, `ty.toml`, `[tool.mypy]`, `mypy.ini`, `[tool.pyright]`, `pyrightconfig.json`,
`[tool.pyrefly]`): half of each guard is the type checker's, the other half `MUT110`.

### Applying the suggestions

`heki recommend --focus types` prints the header and "Read-only parameters" alone, with
every exact group; `--all` adds the heuristic ones. The analysis is the same as without it, so
the groups are too, and with `--output-format json` the object keeps every field, its
`suggestions.groups` holding every exact group past the cap of 50.

```console
$ heki recommend --focus types --diff | git apply
```

`--diff` prints the exact groups as one unified diff with the paths `heki check --diff`
prints, so `git apply` or `patch -p1` applies it from the same directory. It changes
annotations and adds the imports they name, nothing else: the edits of the JSON object, applied
as the annotation trial applied them. Each file keeps its line breaks and its declared encoding.
A heuristic group is never in it, and the diff is empty when no group is exact. The command
still writes nothing and exits with `0` (`2` when a file cannot be read or parsed); the count of
the groups goes to standard error. Run the project's formatter and type checker afterwards, as
after any `heki check --fix`.

`--only-path <glob>` (repeatable) and `--only-private` narrow what the section, the text, the
JSON `suggestions.groups` and `--diff` show, while the analysis stays whole-project. A group
stays when every file it edits matches a glob (the path as the report writes it, or any
directory above it) and, with `--only-private`, when none of its labels is `public`. A
special method of a public class, `__init__` for one, counts as public. The groups left out
are counted in the text and in `suggestions.narrowed_out` (`exact`, `heuristic`).

## JSON output

`--output-format json` prints one object, described by the JSON Schema at
[schemas/recommend-4.json](schemas/recommend-4.json), the URL its `$schema` field names, which
`heki recommend --output-format-json-schema` prints. Version 3 lists contracts as blocks, with
`targets` in place of one `target`. In version 4, the `form` of an import wall can be `private`,
`tests` or `converted` too, and `reports_now.withheld_heuristic` counts the withheld reports of every
rule that runs, not of the exact rules alone.

The `version` changes when a field is removed, renamed, or changes meaning, and when a field whose
values the schema lists can have a new one, such as the `form` of an import wall, the `kind` of a
contract, or the name of a run. A new field does not change the `version`: ignore a field you do
not know.

| Field | Content |
| ----- | ------- |
| `kind`, `version`, `heki` | `heki-recommend`, the version of the object, and the version of heki |
| `root`, `config_file`, `table_prefix` | the project root, the configuration file (`null` without one), and the table its keys are under (`tool.heki`, or empty) |
| `analyzed` | the files and functions analyzed, the files that could not be read or parsed, the paths given, and the Python files below the root they leave out |
| `runs` | the analyses the report was computed from: `discovery`, then `annotation-trial` (the files of the suggestions analyzed again with their edits) when there was a suggestion to try, `source-roots` (the source-root trial) and `hypothetical-catalog` (the trial of library names) when they ran, `slot-trial` (the project analyzed again with the annotations offered for `Any` slots) when there was an offer to try, `source-root-discovery` (the discovery run again with the source roots the block sets, which the later runs keep) when the block sets `src`, `contract-trial` when it tried a contract candidate (none when every candidate is past the places of its kind), `pattern-trial` when a block shown has a class pattern to try, and `verification` when the block adds rules or contracts |
| `reports_now` | the counts of "Reports now", and `failing`: the reports shown (with a baseline, the regressions) that make `heki check` fail at the configuration's `fail-on` |
| `open_premises` | the counts of "Why some reports are heuristic": by code; by premise or condition and cause, with what the cause states, what closes it, the reports, the reports it is the only open cause of, and the first 50 reports; the sets of causes that reports leave open together |
| `blind_spots` | the counts of "Code heki cannot see into": the calls of library names without a catalog entry, by package and name, with what the trial run found; the names heki's catalog lacks in packages it covers; the calls heki does not resolve, by function and reason, an `any-value` group on the items of an attribute (iterated or subscripted) with its `slot`: the holder class, attribute, part (`items`, `values`, or `["key"]`), its annotation, the annotation `offer` naming the classes the project stores there in any instance of the class that writes the annotation, added in place or held by a container bound to the attribute or by the class's default (none when heki cannot type what such a container holds, or when a constructor heki does not see may bind the attribute, as for a dataclass field or a model a library base builds) (at most 3, each nameable in the module of the annotation, the whole union in quotes when the annotation is in the class body, evaluated when the class statement runs, and the module binds a class only below it; offered only when, in the trial run with it, the function makes fewer calls on `Any` items of the slot, so calls may still be left unresolved, a member no named class has, for example) or, for a literal key of a dict whose every key is literal, the `typed_dict` candidate, and the `stores` of those classes; each name and group with its `code` (`own`, `test`, `sample`, `vendored`), and each group with `reaches_blocking`; the source-root candidates, each with the project's own package below it (`holds`), and their trials; in `imports_by_path`, when there are any, the imports that name files below a detected source root by their path from the project root, with an example, its module name now, and the directories; the functions with an A1 hazard; the totals |
| `rules` | each rule of "Rules to turn on": its metadata, the reports it would add, its published measurement, whether the block enables it, and why |
| `contracts` | each block the configuration block declares, the first 3 of each kind (`--all`: every one): its kind, its targets (or the packages and modules of its scopes), the candidates it stands for, its entry, confidence, whether its table is ready to enable as it is (`ready`), the names its targets name that classes they do not cover have too (`shared_names`), evidence, what the trial reported for its candidates, the class patterns tried with what the pattern trial reported and whether the block names them, and caveats |
| `contracts_not_shown` | per kind, the blocks past the first 3 and the candidates they stand for |
| `private_left_out` | the private attributes and methods left out because only the module of their class writes, reads, or calls them |
| `import_walls` | the [import walls](#import-walls): the project, how many modules heki looked at, each wall with its form, what it keeps, its entry, its table as TOML, the modules it judges, its evidence (the imports going the way it allows, for a foundation the modules using it, for the tests their modules), the imports crossing it (of a contract of another tool the first 3, and `more_crossings` for the others; `through` is the last import of a chain that crosses it), and the directory whose name no import writes (`unconfirmed`); how many the configuration declares already; and the rejected ones with the reason. `null` when the configuration gets none, as a note says |
| `other_tool` | the tool whose import contracts the project declares (`import-linter` or `tach`), the file, how many contracts it holds, and those not converted, or the part of one, each with the reason. `null` without one, and when `import_walls` is |
| `contract_blockers` | the sites of accesses heki cannot tie to a class that keep blocks at `unresolved = "ignore"`: how many, the first 5 (`--all`: 50) with the rule, path, line, function, the report as `heki check` writes it, and the candidates and blocks each holds back, and whether the list is cut |
| `suggestions` | the standard types the code already keeps: per kind, the exact and heuristic groups; the type checker the project configures (`found`, `config`, or `null`); the groups, the exact ones by rank, the first 50 (`--focus types`: every exact one; `--all`: every one, the heuristic ones after them), each with its `id` (kind, module, qualified name, parameter; no line), `certainty`, `message`, `items` (path, line, column, the byte span of the annotation's head, qualified name, parameter, the annotation now and as proposed), byte-span `edits` with a path each (applied together; spans are offsets in the file's text as UTF-8, the file's own bytes unless a PEP 263 declaration names Latin-1), `premises` and whether each is established, the `open` ones with their cause and place, `related` places, `guards`, `leverage` (the calls binding it, and those passing an attribute), and `labels` (`public`, `list[str]`, `family`); `truncated`; `narrowed_out` (the exact and heuristic groups `--only-path` and `--only-private` left out); the groups the annotation trial withheld, by `reason` (`fact-would-change`, `report-would-change`, `trial-limit`), with what changed for the first 50; the parameters left out as test code, in generated files, or declared by a stub; per premise, the parameters it leaves out, the first 10 causes of those, and those it keeps heuristic; and where the project reads annotations at run time (`reader_sites`) |
| `rejected_contracts` | the candidates a run reported for, each alone, with the run and its reports |
| `contracts_not_tried` | per kind, the candidates past the trial's places (32 of each kind, the configuration's own `write-owners` contracts taking `write-owners` places, for `call-owners` the methods of the first 32 classes), which no trial declared, for `effect-boundaries` per family with the family's `forbid` |
| `unmatched_entries` | each entry of "Contract entries that match nothing": the contracts' kind, the key, the entry, the names of the contracts holding it (none for a `lambda-parameters` table, whose kind is `lambda-parameters`, key `passed-to`, and entry the passed-to table it names), what it names none of, the existing names like it, the names a `{...}` group of it lists that name nothing (`alternatives`, when it lists several), and `named_at_run_time` when its class family gets attributes named at run time (only with `unmatched-contract-entries = "error"`), and `modules_below`, the number of modules below the package an entry names alone |
| `notes` | the notes |
| `config`, `config_toml` | the keys to add or change, as keys and values and as TOML |
| `content` | the report as the text output prints it |

Exit codes: `0` the report was printed; `2` configuration or I/O errors (the report of the
other files is still printed, as `heki check` does). It never exits with `1`: it checks nothing.
A file that does not parse or decode is named on stderr by its `invalid-syntax` report, as
`heki check` prints it, and the advice is on the other files.
