# Imports and Module Boundaries

heki finds import cycles, import-order crashes, and test or development code loaded by a package, enforces `import-boundaries` contracts, and shows what a module loads with `heki inspect --imports`.

The import rules know when each import runs: while its module loads, when a function runs, or only under `TYPE_CHECKING`. `IMP102`, which finds imports that crash in some import order, runs by default. The contract rule `IMP201` is stable too. The other rules on this page and `heki inspect` are experimental and can change between releases, and none of these rules runs without configuration. [Rules](rules/index.md) has one page per rule, and [Imports](configuration.md#imports-toolhekiimports) has the settings that say which imports count.

## 🔁 Cycles and import-order crashes

Two modules that import each other while they load are an import cycle. The cycle itself can work, until one import order makes a `from M import name` run before `M` has bound the name. Then Python raises `ImportError`, often only in a test run or an entry point that imports the modules in another order.

An import inside a `try` whose handler takes the `ImportError` and goes on is not reported ([`IMP102`](rules/circular-import-failure.md) lists the handlers that count). An `except*` clause takes it as an `except` clause does. An import failure no `except*` clause takes goes on to the handlers around the `try`, since Python raises again what the clauses of a group left, and so does what a clause raises. An [import probe](contracts/effects.md) is found the same way: an import inside an inner `try` whose `except*` clauses do not take the failure probes when a `try` around it has an `except ImportError:` clause.

`heki check` reports such an import without configuration (`IMP102`) when it can establish every premise of the claim. Finished code rarely has one, since somebody has met the failure and mended it. It shows mostly while code is being changed: in the editor, in a hook, or in the check of a pull request. To see the reports with an open premise and the cycles themselves (`IMP101`) too:

```toml
# heki.toml
[lint]
extend-select = ["IMP101", "IMP102"]
fail = ["IMP101", "IMP102"]
```

`fail` makes the reports of those rules fail the run, whatever their tier. Without it, a heuristic report is a warning. `ignore = ["IMP102"]` turns the default rule off.

```python
# pkg/a.py
from pkg.b import make_b


def make_a() -> str:
    return "a" + make_b()
```

```python
# pkg/b.py
from pkg.a import make_a


def make_b() -> str:
    return "b"


def both() -> str:
    return make_a()
```

```console
$ heki check --output-format concise
pkg/a.py:1:19: IMP102 [error] `<module>` imports `make_b` from `pkg.b` while `pkg.b` is still loading, at its import of `pkg.a`, and has not bound it: importing `pkg.b` while no module of the import cycle has loaded raises `ImportError` here
pkg/b.py:1:19: IMP101 [error, heuristic] `<module>` imports `pkg.a` while `pkg.b` loads, which closes the import cycle `pkg.a` -> `pkg.b` -> `pkg.a`
pkg/b.py:1:19: IMP102 [error] `<module>` imports `make_a` from `pkg.a` while `pkg.a` is still loading, at its import of `pkg.b`, and has not bound it: importing `pkg.a` while no module of the import cycle has loaded raises `ImportError` here

Found 3 error(s) in 3 file(s) (1 heuristic).
```

The full format adds the source line and a `help`. When one import is on every cycle of the modules, the help names it, as here, where each of the two imports is:

```text
  = help: every import cycle of these modules goes through this import: move it into the functions that use it, or make it `lazy`
```

heki names an import only after one search of the import graph without it finds the cycle gone, and only a change that takes it out of what the rule counts: `lazy` from Python 3.15 on, where Python allows the keyword, and neither change for a class of imports `cycle-edges` counts. It names no import whose name code running while its module loads may read: the module body with its class bodies, decorators, defaults, bases, and the annotations the target version evaluates in place or a decorator or base class reads as it defines the class or function (`@dataclass`, `NamedTuple` as a base the class names itself, `TypedDict`, the `register` of a `singledispatch` function: one its `def` makes, not one an assignment binds, such as `show = singledispatch(f)`; a decorator called on a module global that holds an instance of a library class, as `@web.get("/")` after `web = FastAPI()`, is that class's method unless a function around the decorator binds the name itself, and one the catalog says reads the annotations only when the registered function is used, as Typer's `@app.command()`, reads them, and only may, where such code calls the object the decorator was called on, also through a module global bound to it, or hands it to a call, as `typer.main.get_command(app)` or `app.add_typer(users)`), the annotations of a function of the module such code hands first to a library function the catalog says reads the annotations of what it is passed, as `typer.run(main)`, `typing.get_type_hints(main)` or `inspect.signature(main)`, which may read them, the module's functions these call or apply as decorators, and its `__all__`. Moved into a function, such an import leaves that read unbound, and made `lazy`, it loads at the read, still while the module loads. Nor is the move offered for an import whose name an annotation outside the module's functions names (a parameter or return of a function or method, a class field, a module variable, also in a string or under `from __future__ import annotations`): something may evaluate such an annotation from the module's globals at any time, after the module has loaded too, as `typing.get_type_hints` does or a Typer application running a command, so moved into the function, the import leaves it unbound, while made `lazy`, it loads there. The annotations of a function nested in another one see that function's names and hold nothing back. Nor does it name one whose name another project module takes while that module loads: by `from m import name`, a star import of the module (for a public name), an attribute read off the module object (`import m`, then `m.name`), or the module object passed anywhere else (for any name, private ones too), also through a package that re-exports the name. A later statement of the module rebinding the name takes the import out of this only when no code runs between them (no other import, no call), so that no other module can see the import's binding. Moved, the import leaves the module without the name, so the move is offered only while no other module reads it at all. A read in a function leaves `lazy`, which loads at that read. Otherwise the help names the general ways out: import the name inside the function that uses it, import the module and read the name where it is used, or bind the name before the import of the cycle. `IMP302` names the one import every chain from the package to the reported module goes through, and `IMP201` with `reach = "import-time"` the one every chain to the forbidden module goes through, each checked the same way.

A report claims the failure only from premises heki can establish, and `heki dump-open-premises --select IMP102` lists the ones a report leaves open ([`IMP102`](rules/circular-import-failure.md) lists them all). What the report rests on depends on the project. In a distribution (a `pyproject.toml` with a `[build-system]` or `[project]` table, a `setup.py`, or a `setup.cfg` that configures setuptools), every module the report names is package code, and so is every module on the way to the failure, also from an entry whose chain the report does not show: there heki's module names are the ones an installation gives, and the check for dynamic loading starts from the package's modules. A module outside the package, or one the build leaves out, leaves "Installed names" open (`not-package-code`). A project without packaging metadata is an application, and its own imports give the names. An absolute import of a module of a top-level package somewhere in the project's files (`from app.models import User`, also in a script, a test, or a function) works only when the directory heki derives the name from is on `sys.path`, so the modules of that package have heki's names. A module no such import fixes, or one another import of the project reaches under a second name (`import utils` in a script inside `app/`, beside `app/utils.py`), leaves "Spelled names" open (`not-spelled`), and so does a test module (`test-module`), which a test runner may import under a name of its own. The check for dynamic loading then starts from the modules those imports fix, since a script nothing imports runs only when it is run itself. In both kinds of project, a report is exact only when every module that runs before the failing import does nothing at its imports but load the module each names. A star import, an import by name, a `__getattr__` or a compiled module on the way leaves "Plain run" open (`run-not-plain`), whether or not it touches the cycle. A module on the way whose name files of several source roots have leaves it open too (`shared-module-name`): Python takes the file its import path finds first. A name taken from a package (`from app import db`, which `app/__init__.py` binds) leaves "Not a submodule" open (`may-be-directory`), since Python takes a directory `app/db` as a module too and heki does not look for one. In both, a report without an open premise is exact and fails the run, and one with an open premise is heuristic, which `--heuristic` shows.

## 📦 What package code loads while it loads

A package that works in the repository can fail after `pip install`: it imports a test helper, a development dependency, or a module that only an extra provides. `IMP104` and `IMP302` compare the imports that run while a module loads with the files of the project and the dependencies in `pyproject.toml`. ty's `missing-direct-dependency` rule reports the development dependency: package code that imports a distribution the project declares only in a dependency group.

```toml
# heki.toml
[lint]
extend-select = ["IMP104", "IMP302"]
```

```python
# pkg/core.py
from tests.helpers import fake
```

```python
# pkg/__init__.py
from pkg import fixtures
```

```python
# pkg/fixtures.py
from faker import Faker
```

With `faker` declared only in the `fixtures` extra:

```console
$ heki check --output-format concise
pkg/core.py:1:27: IMP104 [warning, heuristic] `<module>` imports `tests.helpers` while `pkg.core` loads, test code outside the package (`tests/helpers.py`) that the installed package does not include
pkg/fixtures.py:1:19: IMP302 [warning, heuristic] `<module>` imports `faker` while `pkg.fixtures` loads, which importing `pkg` loads, and the project declares `faker`, which provides it, only in the extra `fixtures`: `import pkg` needs it

Checked 5 file(s) (6 function(s)) with 14 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no errors, 2 warning(s) (2 heuristic).
```

`IMP104` leaves out an import under `if __name__ == "__main__":`, which runs only when the module runs as a script, and gives no report in a project with a `setup.py` at its root, which may ship any file and which heki does not read. With `[tool.setuptools.packages.find]`, the packages it finds are the package code (`where`, `include`, `exclude` and `namespaces` as setuptools reads them), so `tests/` is package code when setuptools ships it, and every other module is development code. `[tool.setuptools] py-modules` adds its modules, each with the `__init__.py` of the package that holds it. Only the settings of the backend that `[build-system]` names count. Without `packages.find`, a module that the build leaves out is not package code, also below `src/`: one in no package or module the settings name, or in Hatch, uv and Flit without such a setting one outside the package named like the project. An import that importing the package module runs on every load (in the module body, on every path, not lazy) leaves no premise of its claim open when heki reads the build: setuptools, Hatch, uv or Flit, without a setting that adds files to the wheel, renames them or takes them out, and no code the package may run loads modules dynamically or switches imports to lazy ones (`sys.set_lazy_imports`, `sys.set_lazy_imports_filter`), as for `IMP102`. The claims of these rules and of `IMP102` assume that the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`. A project without packaging metadata (no `[build-system]` or `[project]` table, `setup.py` or `setup.cfg` for setuptools) leaves "Package code" open, and another backend or such a setting leaves "Development code" open. One in a function, a lazy import (also one `__lazy_modules__` lists in code for a version before 3.15, which may run lazily or not), or one on a branch stays heuristic for that reason. The message of one on a branch (or in a class body) says it "may run" while the module loads. A function import says when it runs and a lazy one at its first use.

heki matches a module to its distribution by name (`PyYAML` provides `yaml`, `Pillow` provides `PIL`). For any other module, `module-distributions` in `[tool.heki.imports]` says which distribution provides it.

A distribution that a runtime dependency installs with it, as the catalog lists it (`pymatgen-core` installs `numpy`), is installed too: a module it provides gives no report. With a `uv.lock` beside `pyproject.toml`, heki follows the project's dependencies through it and knows everything an installation without extras has. A module any of it provides gives no report, and the message of the others ends with "an installation without extras has no such distribution, as `uv.lock` resolves". `heki dump-open-premises` shows what a report still leaves open: "Not installed otherwise" in a project that has dependencies and no current `uv.lock` (`no-lock`), or when an installed distribution is named after the extra's, as `tensorflow-cpu` is after `tensorflow` (`other-build`), "Base module" when only a command of the project runs the import (`command-module`), since the command may belong to the extra, and "Not refused before" when the load may first run code that may refuse what the project lacks (`earlier-refusal`), as an `except ImportError:` clause that exits or a `raise` after `find_spec`, where the project may stop with a message of its own. An import after a check of its extra that always raises gives no report. `poetry.lock`, `pdm.lock` and `pylock.toml` are not read.

A runtime dependency whose `python_version` or `python_full_version` marker is false on every Python `requires-python` admits installs nothing there, so it does not count as declared. Other markers, and markers heki cannot decide, still count. With `requires-python = ">=3.12"`, `dependencies = ["typing-extensions; python_version < '3.12'"]` and `typing-extensions` in the `compat` extra, `import typing_extensions` in `pkg/__init__.py` is reported:

```console
$ heki check --output-format concise
pkg/__init__.py:1:8: IMP302 [warning, heuristic] `<module>` imports `typing_extensions` while `pkg` loads, and the project declares `typing-extensions`, which provides it, only in the extra `compat`: `import pkg` needs it

Checked 1 file(s) (1 function(s)) with 14 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no errors, 1 warning(s) (1 heuristic).
```

`from tests import helpers` also resolves the module `tests/helpers.py` when `tests/` has no `__init__.py` (a namespace package), so such an import counts as test code too.

`IMP104` takes the same files for test code as the async rules (see [Effects](effects.md)): pytest's default names, an app's `tests.py`, and the files `python_files` names in the pytest settings file in use, below its `testpaths` when one of them finds something. A package module that imports one of them is reported (heuristic, experimental, opt-in), and `tests.py` or a configured name is no longer treated as production code.

## 🧱 Architecture import boundaries

`import-boundaries` says which modules may import which. It counts every import that runs, including one inside a function.

```toml
# heki.toml
[[import-boundaries]]
name = "domain-leaf"
importers = ["app.domain.*"]
forbid-imports = ["app.web.*"]
message = "the domain must not know the web layer"
```

`forbid-imports = ["<private>"]` keeps each package's private modules (`pkg.model._impl`) to
the package, in one block for the whole project ([Private modules](contracts/imports.md#private-modules)).
`entry-packages = ["app.billing", "app.shipping"]` makes each listed package entered from outside
only through its `__init__.py`
([Packages entered through their `__init__`](contracts/imports.md#packages-entered-through-their-__init__)).
A glob names the package too: `"app.domain.*"` is `app.domain` and every package below it, as in
every module list of a contract.

A `import-boundaries` contract that lists every allowed site itself can keep its reports out of a Ratchet baseline with [`baseline = "never"`](contracts/governance.md#keeping-a-contract-out-of-the-baseline).

`app/domain/orders.py` imports the web layer inside a function:

```console
$ heki check
app/domain/orders.py:2:31: IMP201 (import-boundary-violation) [error] `total` imports `app.web.views.render` when it runs, a forbidden import of `domain-leaf`
  |
2 |     from app.web.views import render
  |                               ^
  = help: the domain must not know the web layer

Found 1 error(s) in 5 file(s).
```

The run exits with code 1. A report is exact when an `import` or `from` statement at the top level of a module or function body loads one file of the project. A report of a call that imports by name, of a module outside the project, of a submodule whose package may give the name another value, or of an import inside an `if`, `try`, loop, or `with` statement is labeled `heuristic`; it fails the run too ([the rule's page](rules/import-boundary-violation.md#what-a-report-states) has the conditions). A table can also list `allow-imports` (with `<stdlib>` for the standard library) so that everything else is forbidden. With `unresolved = "report"` (`heki check` warns when `IMP202` does not run), an import whose module heki cannot name is reported as `IMP202`. A by-name import of an item of a module's table of module names (`importlib.import_module(_LOADERS[kind])`), or of a parameter annotated with a `Literal` of them, names those modules.

With `module-reads = "report"`, a contract also counts a module that the importer reaches by value without importing it: a submodule read through its package (`pkg._impl.helper()`, `register(pkg._impl)`), `getattr(pkg, "_impl")`, `sys.modules["pkg._impl"]`, or a call returning the module. A name read of a module it imported (`m._f()`, `getattr(m, "_f")`) counts as `from m import _f` does, where an entry of `forbid-imports` names it (`"pkg.*._[!_]*"`). Each is reported under `IMP201` as a read (`` `f` reads `pkg._impl` by value ``), with the module or the name as its target, so an import and a read of it in one function share one baseline entry. A read keeps the timing an import in its place has: under `if TYPE_CHECKING:` it counts only with `type-checking = "report"`, and `reach = "import-time"` counts only the reads of the module body. Tier: heuristic, contract ([Modules reached by value](contracts/imports.md#modules-reached-by-value)).

An `allow-imports` or `exclude` entry can say why it is there: list it in a [group with a `reason`](contracts/governance.md#reasons-for-allowances). With [`unused-allowances = "warning"` or `"error"`](contracts/governance.md#unused-allowances) (opt-in, default `"ignore"`), `heki check` over the whole project reports each of these entries that allowed no import the contract would report without them and, for an import pair of `exclude`, stopped no step of a `reach` walk. A named `allow-imports` entry that stops a `reach` walk counts as used only when following past it would break the contract; see [Unused allowances](contracts/governance.md#unused-allowances).

## 🔬 Inspecting the module load graph

`heki inspect --imports` takes a module name or a glob. For each project module it lists every import with the time it runs and what it loads, and what loading the module loads while it loads:

```console
$ heki inspect --imports app.domain.orders
app.domain.orders (app/domain/orders.py, open code)
  imports:
    2:31  from-import of `render`: app.web.views (project)  [function, in `total`, unconditional]
  loads while it loads, at least:
    project modules: none
    other modules: none
```

The import is in `total`, so it runs when `total` runs, and loading `app.domain.orders` loads no other module. Use it to see why an import cycle exists, or what an entry point pulls in at start-up. The command is experimental, like the rest of `heki inspect`.

`heki inspect` on a function lists under `imports` the modules it may import when it runs, itself or in the functions its calls run, with the `sys.modules` key each import sets. A module a parameter names (`importlib.import_module(name)`) is named at each call that passes a string constant. A test that imports a module through a helper shows which entry it leaves behind:

```console
$ heki inspect tests.test_leaks.test_import
...
imports  toy_pets
  sys.modules["toy_pets"] by importlib.import_module at pkg/run.py:13, through tests/test_leaks.py:30 run.load
```

An import is not an effect: a function that only imports stays `pure`. The [field table](coding-agents.md#what-a-function-does-heki-inspect-experimental) says which imports are listed.

## 📋 The rules and the contract

| Rule | Reports | Tier |
| --- | --- | --- |
| [`IMP101`](rules/import-cycle.md) | project modules that import each other while they load, once per group | heuristic, experimental, opt-in |
| [`IMP102`](rules/circular-import-failure.md) | a `from M import name` that raises `ImportError` when a module of its cycle is imported first | exact, default |
| [`IMP104`](rules/development-code-import.md) | a module of the distributed package that imports test code, or a module outside the source roots of a `src` layout | heuristic, experimental, opt-in |
| [`IMP107`](rules/public-api-removed.md) | a public module, an exported name, a public member, or a call of a public function that the summary snapshot records and the package no longer gives or takes | exact, experimental, opt-in (once a snapshot is written) |
| [`IMP302`](rules/optional-dependency-at-import-time.md) | an import of a top-level package or a script's module that loads a module provided only by an extra | heuristic, experimental, opt-in |
| [`IMP201`](rules/import-boundary-violation.md) | an import that an `import-boundaries` contract forbids or does not allow | exact, contract |
| [`IMP202`](rules/unresolved-guarded-import.md) | strict mode of `import-boundaries`: an import whose module heki cannot name | heuristic, experimental, contract |

[Experimental Features](experimental.md) says why each one is marked. Which imports count for `IMP101` is the `cycle-edges` setting of `[tool.heki.imports]`: `"body"` by default, and `"lazy"`, `"function"`, and `"type-checking"` on request. What an import loads is decided as Python decides it: `from pkg import name` reads the package `pkg` while it may still be loading, unless `name` is a submodule. A name the package binds only through star imports of modules that import the submodule of that name is the submodule, whether or not their `__all__` lists it, since importing the submodule binds it on the package. A name the package's module `__getattr__` returns is that value, and no submodule, when the hook only tests the name and returns a value for it ([`IMP101`](rules/import-cycle.md) has the details). This is how heki reads the binding, and it does not follow the order of the statements. When the package binds the name itself, or a star-imported module sets it and lists it in `__all__`, heki reads the name as that binding. Python's final binding can differ in two cases. A star import that runs after the submodule was imported can replace the submodule with a value. A `pkg/__init__.py` that sets the name only after the submodule was already loaded through an import that ran earlier leaves the submodule bound at the time of the import, which heki does not see. The rule stays heuristic, experimental, and opt-in.

`IMP107` compares the names of a module only while heki can tell which names it offers. Code that may change the `__all__` of the module, or the table its `__getattr__` reads, leaves them undecided, and the rule reports none of them. An item `"__all__"` of other data, such as the errors of a form, changes nothing. [`IMP107`](rules/public-api-removed.md) lists what leaves a name undecided. A report of a name is exact when `from module import name` fails now. So is one of a name the module binds and deletes again (`del fetch`) on every path; with a `del` on some paths only it is heuristic. A name that only left the `__all__`, while the module still binds it, star-imports it, serves it from its `__getattr__`, or has a submodule of that name, is a heuristic report. So is a gone module whose import other code may still lead somewhere, as `sys.modules["pkg.old"] = new` does. A key made of the module's own name and a literal text, such as `sys.modules[f"{__name__}.old"]`, counts for that one module, and one whose rest heki cannot read (`f"{__name__}.{name}"`) for every module below the package. A gone module whose directory still holds a file that no ignore file leaves out, such as a template, still imports as a namespace package, and a module whose own file `exclude` leaves out still imports as before. So does one that an extension module or its source replaces (`old.abi3.so`, `old.pyx`). All three are heuristic reports, and no report when the snapshot records no public name for the module. A module without any file is a heuristic report too when the `pyproject.toml` or the `setup.py` above it builds extension modules (`ext_modules`, Cython, maturin), since heki does not read which modules the build makes. A snapshot an older version of heki wrote may record names the module does not list: they are heuristic reports until `heki snapshot --write` records the interface again.

## 👉 Next steps

- [Configuration: import-boundaries](contracts/imports.md#import-boundaries) lists every key of the contract.
- [Configuration: imports](configuration.md#imports-toolhekiimports) lists `cycle-edges` and `module-distributions`.
- [Adopting heki in a code base](adoption.md) shows how to start with a baseline, and has a [domain boundary with a read-only settings contract](adoption.md#a-layered-application) to copy.
- [State Ownership and Mutation](ownership.md) and [Async and Execution Effects](effects.md) cover the other contracts.
