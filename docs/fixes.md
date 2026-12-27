# Fixes and Safety

`heki check --fix` rewrites an `OPT` finding only when heki proves that the rewrite keeps what
the program does. This page shows the fix commands, what each finding offers, and what a fix
must prove.

## Fix commands

```console
$ heki check --diff                              # preview (exit code 1 when something would change)
$ heki check --fix                               # apply the safe fixes of the rules that run
$ heki check --fix --extend-select OPT110        # the proven-safe OPT110 rewrites too
$ heki check --fix --unsafe-fixes                # also the unsafe fixes
```

- A fix comes with a report: `--fix` applies only the fixes of the reports shown. A report whose
  rewrite heki proves safe has a safe fix, and it is [exact](precision.md#certifications) only
  when its other premises hold too: an `OPT120` report in a `while` loop is heuristic even when
  its rewrite is proven safe, because the loop's trip count is open.
- `OPT101` and `OPT102` run by default, and `--fix` applies their rewrites, which are faster for
  every input. On mature code it often finds none to apply.
- The size-dependent rules (`OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130`) are
  exact too, but opt-in: the loops they report were rarely large enough to matter
  ([Rule precision](precision.md#certifications)). `select` or `extend-select` runs them.
- `--fix` applies the safe fixes of every rule that runs. Selecting a size-dependent rule with a
  rewrite (`OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130`, but not `OPT103`, which has no
  rewrite) is the call that its rewrites pay off: with `--fix` its proven rewrites apply in every
  function outside test code, which `relax-slowdown-in-tests = false` includes (with `--diff`,
  they are shown). A prefix (`OPT`) or `ALL` shows only the exact reports, and so rewrites only
  the loops whose trip count the data decides. With the rule's code or name, or `--heuristic`, the
  proven rewrites of the other loops apply too. A report whose
  rewrite is not proven has no fix and stays as it is. After the fixes, the run lists their
  reports it could not rewrite, each with the obligation that blocks it.
- [`lint.unfixable`](configuration.md#rule-selection-toolhekilint) names rules whose fixes
  `--fix`, `--diff`, and `--unsafe-fixes` leave out, as Ruff's `unfixable` does: their reports are
  still shown, and the language server still offers the fixes. Select a size-dependent rule and
  list it there to read its reports without rewriting the code.
- An unsafe fix may change what the program does, and applies only with `--unsafe-fixes`. One
  rule has one: a [`MUT118`](rules/sentinel-lost-in-deepcopy.md) report for a Python 3.15
  target replaces the `object()` sentinel with `sentinel("NAME")`, whose type, repr, and
  pickling differ ([Fix safety](rules/sentinel-lost-in-deepcopy.md#fix-safety)). Where the sentinel's
  module binds the name `sentinel` itself, the help names `builtins.sentinel` and there is no fix,
  and an import of `sentinel` that only `TYPE_CHECKING` sees does not give one either.
- `--diff` takes the same flags as `--fix` and writes nothing. As in Ruff, its exit code says
  whether something would change. A file that does not parse has no fix: `--diff` shows its
  `invalid-syntax` report on stderr, as `heki check` shows it, and it does not fail the preview.
- With a [Ratchet baseline](adoption.md#ratchet-baselines), `--fix` and `--diff` work from the
  reports `heki check` shows: a report the baseline holds is left as it is, and a regression has
  its fix applied. A baseline that cannot be read stops the run (exit code 2) before any file is
  written.
- With `--touched`, or files given as paths, `--fix` and `--diff` rewrite only those files. A
  shown report in another file (one whose call chain reaches a touched file) keeps its fix, and
  the run says how many it left: a pre-commit hook never rewrites a file the commit left alone.

## What each finding offers

Every `OPT` rule finds a quadratic or linear-per-iteration pattern that has a faster equivalent.
Two independent questions decide whether heki offers the rewrite:

| Question | Possible answers |
| -------- | ---------------- |
| **Safety:** does the rewrite keep the program's behavior? | every proof obligation is `Established`, `Blocked` (cannot be proven here), or `Disproved` (a concrete counterexample shape exists) |
| **Profitability:** is the rewrite faster for every input? | unconditional, or size-dependent (it can be slower for tiny inputs or for loops that run zero times) |

### Safety

A rewrite keeps the program's behavior when the function returns an equal result or raises the
same exception type, makes the same calls into other code in the same order (also the
`__eq__` and finalizers that builtin operations run), changes shared
objects the same way, and ends the same way. Run time, memory, `id()` values, traceback line
numbers, and the messages of builtin exceptions are not kept
(observational equivalence):
after an `OPT120` fix, `q[0]` of an empty queue still raises `IndexError`, with the message of a
`deque`. Nor is the order in which one lookup in a dict or a set compares the value it looks for
with the stored keys of the same hash. CPython does not define that order, and two equal
containers can differ in it.

| Obligations | What you get |
| ----------- | ------------ |
| All established | A diagnostic with a fix. A statement whose shape heki does not rewrite (a parenthesized `x = (x + [i])`, an annotated `x: list = x + [i]`) gets a diagnostic saying the rewrite is proven safe, to be made by hand. |
| One blocked | A diagnostic naming the first blocking obligation, and no fix. |
| One disproved | Nothing: the pattern only looks quadratic, and rewriting it would be a bug. |

### Profitability

| Profitability | Rules | Certainty | Applied by |
| ------------- | ----- | --------- | ---------- |
| Unconditional (faster from the first iteration) | `OPT101`, `OPT102` | exact (the proven reports) | `heki check --fix` |
| Size-dependent | `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130` | exact (the proven reports over a loop the data sizes) | `heki check --fix` with the rule selected |
| Size-dependent, no rewrite | `OPT103`, `OPT112`, `OPT113` | `OPT103` exact (the proven reports over a loop the data sizes), `OPT113` exact (its exact tier; a join on `==` or on `in` against the inner item, where no project subclass of a container the join reads defines the method it calls), `OPT112` heuristic | none: suggestion only |

### When the size is fixed

A size-dependent rule reports nothing when the code fixes the size:

- the container holds at most 16 items and nothing grows it past that or lets it escape. It
  is a display without `*` / `**` unpacking, a string constant, a builtin constructor of an
  iterable the code fixes (`list(range(7))`, `tuple(".;:")`, `sorted(NAMES)`, `list()`), a
  slice with constant bounds (`cases[:3]`, `paths[-2:]`), or a comprehension over fixed
  iterables (`[c for c in LABELS if c in wanted]`). Shrinking it (`expected.pop(0)` on
  `expected = [b"a", b""]`) and read-only builtins are fine, and so is filling a new list a
  fixed number of times (`ids.append(card["id"])` in a loop over at most 6 cards). A tuple or
  a string stays fixed whatever other code does with it, unless other code rebinds its name
  (`cfg.STATEMENTS = tuple(rows)`). This holds also through local names,
  module constants, and other modules' module-level displays and class attributes, read in a
  function or in a module body.
- the loop runs a fixed number of times: over such a container, a `range` of constants with at
  most 16 steps, or an iterable a test on every path to the loop caps (`if not 1 <= len(cards)
  <= 6: raise ValueError(...)`, `assert len(xs) <= 3`, also after a loop that shrinks it, when
  nothing on the way to the loop grows it or hands it to other code).
- the list is rebuilt in every iteration.
- the loop's own test caps the accumulator: `while len(buf) < 10`.

These facts decide profitability only, never safety. A size known only at run time does not
count: a list whose size depends on the input is reported even when it always holds three items.

## What a fix must prove

The analysis behind the `OPT` rules is separate from the one behind the other rules, and
deliberately conservative:

| Obligation | Why | Example |
| ---------- | --- | ------- |
| No type annotation is trusted | a subclass can override `__contains__` or `__add__` | `x: list[int] = WeirdList(...)` is not a list for heki |
| The object is created in the function and never escapes | heki counts anything it cannot see as shared: parameters, globals, attributes, values passed to unknown functions, names captured by closures, the subject of a `match` class pattern (the metaclass's `__instancecheck__` receives it) | `sink(rows)` inside the loop blocks `rows.append(...)` |
| Access is exclusive: no other variable, iterator, or view still refers to the old object after the statement | an in-place update would change what they see | `for v in x: x = x + [v]` ends, but `x.append(v)` would loop forever, so heki reports nothing |
| Evaluation order and exceptions are kept | a rewrite must not call anything earlier or later | `{**d, f(): g()}` becomes `d.update({f(): g()})`, not `d[f()] = g()`, which would call `g` first |
| Builtin names are the builtins | the module can rebind them | trusted only while nothing rebinds them: an assignment, a `global` store, `from m import *`, any use of `globals` or `sys.modules[__name__]`, or a module that patches `builtins` (a `.pyi` stub never runs, so its `import builtins` does not count). A file heki cannot open, or whose encoding it does not read, may do so |
| Locals change only through the code | `eval`, `exec`, `locals()`, `sys._getframe`, and frame attributes can change them behind any analysis | candidates in such functions are always blocked. `heki assumptions` lists these places in a project |

The scope analysis is checked against CPython's `symtable`, and adversarial programs that break a
naive rewrite are run on CPython: see [Development](development.md#checks-against-cpython).

## How `--fix` applies fixes

1. It applies the fixes that do not overlap.
2. It analyzes the result again and repeats until nothing changes, at most ten passes: a fix that
   becomes provable after another one is applied too.
3. It reports what is left.

| Case | What happens |
| ---- | ------------ |
| A suppressed diagnostic (`# heki: ignore[...]`) | It is never fixed. |
| A file that changed on disk meanwhile (an editor saved it) | It is not written: the run keeps that save, reports an error, and exits with code 2. Run `--fix` again. |
| Fixes of a pass that would leave a file that does not parse | None of them is applied to that file, and the run exits with code 2 (a heki bug to report). |
| `\n`, `\r\n`, or lone `\r` line breaks | Fixes work the same, and the lines they insert use the file's own line break. |

`--diff` prints the paths every other output format prints (relative to the working directory),
so `patch -p1` applies it where heki ran. It writes the lines in the file's own encoding (a
PEP 263 Latin-1 declaration included), as `--fix` writes the file, so the patch matches its bytes.

## Fixes keep type checkers and isort satisfied

A `collections.deque` rewrite (`OPT120`, `OPT121`) also rewrites the variable's annotation and
adds the import:

```console
$ heki check --diff --extend-select OPT120,OPT121 jobs.py
--- a/jobs.py
+++ b/jobs.py
@@ -1,13 +1,14 @@
 """Job queue."""
 
 import os
+from collections import deque as _deque
 
 
 def drain(count: int) -> int:
-    queue: list[int] = []
+    queue: _deque[int] = _deque([])
     for _ in range(count):
         queue.append(1)
     total = 0
     while queue:
-        total += queue.pop(0)
+        total += queue.popleft()
     return total
Would fix 1 issue(s) in 1 file(s).
```

- Every item the list holds must be of a kind heki knows: an `int`, `str`, `bytes`, `bool`, or
  `float` from a literal or a builtin operator on such values. A list and a deque release the
  items they still hold in opposite orders, and an item of another kind may run a finalizer. A
  queue filled from a parameter (`queue = list(jobs)`, or `queue.append(job)` for a parameter's
  item) keeps its report and gets no fix: annotations such as `list[int]` are not trusted.
- An annotation the fix cannot rewrite (`Sequence[int]`, a union), or another annotated
  declaration of the variable, blocks the fix.
- So does a variable the list reaches that is also bound to another object (`s = [...]` before
  `s = queue`, or a parameter `s`): a type checker gives the variable one type, which would
  not accept the deque.
- `from collections import deque as _deque` goes into the module's block of standard-library
  imports, in the order that block follows: straight imports first, or sorted by module as with
  `force-sort-within-sections`.
- Without such a block, it starts one before the other imports. In a module without imports, it
  follows the docstring and `__future__` imports, with the blank lines isort expects.
- It never goes above a shebang, an encoding declaration, or a `from __future__` import, and only
  imports run before it, so the rewritten function cannot run before `_deque` is bound.
- The name starts with an underscore, so `from module import *` does not copy it into an
  importer, and a module without `__all__` keeps the names its importers see. It is the first of
  `_deque`, `_deque_1`, `_deque_2`, ... that no scope of the module uses, so the import never
  replaces a name the module has. A function that declares the name itself (`_deque: object`)
  keeps its report, which says to rewrite by hand.
- A module whose body calls `dir()` without arguments (`__all__ = [n for n in dir() if ...]`)
  gets no new import, since `_deque` would be among the names it lists. The fix then needs an
  import the module already has.
- An existing `from collections import deque` (under any name) or `import collections` is reused
  only when it runs unconditionally (not under `if TYPE_CHECKING:`), nothing else binds or deletes
  the name (no other store, no `del` in a function declaring it `global`, no star import that may
  rebind it), and it names the standard library's module (not `from .collections import deque`).
