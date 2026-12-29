# Changelog

All notable changes to heki are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). heki is pre-1.0, and any release can change
what it reports, its options, and its formats. The release notes list each change, and the changes
that need an action from you under "Breaking changes", with the steps. After raising the pinned
version, run `heki baseline upgrade` once
([After upgrading heki](docs/adoption.md#after-upgrading-heki)).

## [0.43.3] - Unreleased

### Added

- The crate `heki_ir` tells a tool that builds closures from the IR which cells each function, class body, lambda and generator expression takes (`ModuleIr::object_cells`, `ModuleIr::free_vars_of`): every free variable it uses, with the variable of the making scope it comes from and its entry among the captures. That includes a variable bound only later and one the making scope only hands on, for which `MakeClosure` and `MakeGenExpr` have no capture.
- `heki_ir::IrFunction::except_tests` names, for the test of each `except` clause, the value the exception is compared with. Before, only the names in the clause told the class, and no instruction told which value a local name such as a class imported in the function holds.

## [0.43.2] - 2026-12-28

### Changed

- `heki check` also says how many heuristic reports it leaves out in a project with a heki configuration or a baseline: `Not shown: 3 heuristic report(s), which may be wrong about the code (...)`. Before, the line went away with the first `heki.toml`. The exit code does not change. With a baseline the line counts what the baseline does not allow. `--watch` and `--generate-prompt` print it too. Setting `lint.heuristic`, also to `false`, or giving `--no-heuristic` ends the line, also in a run with `--select`.
- The page of `EFF101` says why entering a `threading` lock with `with lock:` is not reported, and how to count it.

### Fixed

- With `--since`, the line `Not shown: N heuristic report(s)` counts only the reports the change adds. When the change had no other finding, it also counted old ones in and through the changed files. heki now analyzes the base in this case too, and prints no line when git cannot give the files of the base.
- After an edit, a run with the cache and `--watch` count the heuristic reports they leave out as `--no-cache` does. When lines moved in a file such reports go through, reports that share a cause could be counted one by one instead of once.
- `heki check --since` analyzes the base once per run. With `--fix` and only new suppression comments, or with `--diff`, a new comment and a file that does not parse, it did so twice.

## [0.43.1] - 2026-12-28

### Added

- The catalog of library calls knows nine more libraries: `httpx2`, `gitpython`, `transformers`, `sentence-transformers`, `faster-whisper`, `datasets`, `elasticsearch`, `clickhouse-connect`, and `chromadb`, and the functions of `huggingface-hub` that ask the hub, such as `whoami()` and `model_info()`. `EFF101` reports their blocking calls in an `async def`, `EFF102` a client of `httpx2` or `elasticsearch` made on every iteration, and `EFF103` a statement sent on every iteration. All these reports are heuristic, so a default run does not show them: a client may be given a transport of its own, and a call may find its answer on the disk or in a cache, which the call does not show. `EFF201` reports the calls where an effect boundary forbids `net`, `db`, `fs`, or `subprocess`, as it reports any effect it is not certain of.

### Changed

- With `library-types` on, heki no longer reads type declarations of the nine newly listed libraries from the environment, as for every library of its catalog.

### Fixed

- `EFF102` no longer reports `openai.OpenAI(...)`, `anthropic.Anthropic(...)` and their asynchronous clients made on every iteration when they are given one shared `httpx2` client as `http_client`, as it does not with an `httpx` client. They send over its pool.
- `EFF116` no longer says for certain that a body does not run when the call is made under a decorator that may compile the source of the function, or of a definition around it. Such a library may give `yield` a meaning of its own and inline the call. The report is heuristic now. It stays exact under the decorators of the standard library (but not `@functools.partial(jit)`, which is handed another callable), pytest's marks, those heki's catalog describes as decorators (FastAPI, Typer, attrs), and project decorators that return the function or a function calling it.

## [0.43.0] - 2026-12-28

### Breaking changes

- An entry of `producers` of `readonly-returns` or of `invalidators` of `invalidation` that starts with a module outside the project names the members of that module only, as an entry of `forbid-calls`, `allow-calls` and `call-owners` does: `producers = ["json.*"]` no longer protects the result of a method `Response.json` of the project, and `invalidators = ["signal.*"]` no longer takes a call of a method `Store.signal` for the announcement of a change. `time.*` names no member of the class `datetime.time` either. The module is one of the standard library or one an analyzed `.py` file imports, and a top-level module or a class of the project with the name keeps its code in the entry. A contract that named project code this way loses the reports of `MUT202` for it, and gives reports of `MUT208` that were hidden before: name the method instead (`producers = ["Response.json"]`, `invalidators = ["Store.signal"]`), or every one of the name (`"*.json"`). Short names of project code (`json`, `Response.json`, `*.json`) mean what they did. (#2727)

### Fixed

- `EFF101`, `EFF102`, `EFF103`, `EFF109` and `DATA101` no longer make an exact claim that holds only while a module constant keeps its value when other code of the project binds the constant again (`work.OFFLINE = True`). Such reports are heuristic now.
- The rule pages of `MUT201`, `MUT203` and `MUT204` give the default of `unresolved`, which is `"unique"`.
- `heki dump-open-premises` and the text output name the premise "Not refused before" of an `IMP302` report again when the module that may refuse first can bind `ImportError` or `ModuleNotFoundError` itself (`if ...: ImportError = OSError`, or a star import). An `except` clause with such a name may still catch the failed import. (#2747)
- The editor no longer offers to add `# heki: ignore[...]` at the end of a line inside an f-string or t-string, where the comment became part of the text (`f"""{x}`) or, in a replacement field, does not parse on Python 3.11. `ParsedModule::takes_comment_at` of `heki_ast` answers the same.

## [0.42.0] - 2026-12-27

### Breaking changes

- An import contract with `module-reads = "report"` also counts a name read of a project module through the module object, as the import of the name: with `forbid-imports = ["pkg.*._[!_]*"]`, `m._helper()` after `import pkg.mod as m` is reported as `from pkg.mod import _helper` is, and so are `getattr(m, "_helper")`, `vars(m)["_helper"]`, and `vars(m).get("_helper")`. Setting or deleting a name is no read. Only a contract whose `forbid-imports` has an entry naming names (a glob, or `pkg.mod.name`) gets new reports, all heuristic. An entry that names the module too is reported at the import of the module, as before. To accept a name, list it in `allow-imports` (`"pkg.mod._helper"`), or for one importer in `exclude` (`{ importer = "tests.test_mod", imported = "pkg.mod._helper" }`). Tests often read private names: over ten open source packages, a contract forbidding `"*._[!_]*"` went from 5001 to 7467 reports, and 2350 of the 2466 new ones are in tests. Without `module-reads` nothing changes.
- `write-owners`, `effect-boundaries` with `forbid-writes`, `MUT108`, `MUT113`, `MUT114`, and `MUT202` now see a change that a function of the standard library makes of its argument: `random.shuffle(order.tags)`, `heapq.heappush(order.queue, t)`, `bisect.insort`, `operator.setitem`, `struct.pack_into`, `file.readinto`, and the others the documentation says change what they are handed. Before, such a line was silent, also with `unresolved = "report"`. A contract may report lines it did not report before; where the function is meant to change the attribute, add it to `allowed-writers` (or the attribute to `allow-writes`, or the library's function to the `allow-calls` of the boundary).
- `write-owners`: a target that names attributes by a wildcard (`Model.*`, `attributes = "_*"`) counts the value a `cached_property` keeps as a write by its getter, so `MUT201` reports a property no allowed writer covers, at its definition. To allow it, name the property in the target's `exclude`, or its getter in `allowed-writers` (`Model.*` allows those of the class). A target that writes the name out, and a contract with `guarded-by`, report nothing new.
- `write-owners` with `unresolved = "report"`: `MUT205` reports a constant key written in the `__dict__` of an object of unknown class (`obj.__dict__["note"] = v`, `vars(obj)["note"] = v`) when a wildcard target matches the key, also when no class has an attribute of that name. To allow it, name the function in `allowed-writers` or the key in the target's `exclude`, which may now name such a key. The default `"unique"` reports none of them, and counts them among the writes a contract passes over, so a contract that checks no other write now says so (`unchecked-contracts`).

### Added

- `read-owners` takes the reads of one entry of the mapping an attribute holds: `targets = ['Order.meta["discount"]']`, `key` in an attribute table, and an `exclude` entry with a key. A lookup of that constant key is reported (`order.meta["discount"]`, `get`, `in`), a lookup of another key, a store and a test whether there is a value (`if order.meta:`) are not, and a use that may read any key (a computed key, a loop, a copy, the value handed on) is reported with "which may read any key". `MUT206` tells the same reads apart on an object of unknown class. A key in a read target was a configuration error before, and still is in a contract with `guarded-by`. The read lists of an effect boundary still name attributes only.
- `heki inspect --project`: each read of an attribute has `keys`, the constant keys it looks up in the value: a list, empty when it reads no entry, or `null` when it may read any.
- `heki check` warns when files of several source roots have one module name, for example `a/work.py` and `b/work.py` with `src = ["a", "b"]`. heki takes one of the files for every import of the name, so reports on these files and on code that imports them can be wrong or missing. The warning names the files and the one heki takes, and [One module name in several source roots](docs/configuration.md#one-module-name-in-several-source-roots) says how to check one source root at a time. It is on stderr in every format, in the `github` and `sarif` output too, and in the log of the language server. The exit code does not change.
- `native_extensions_for` of `heki_env::environment` lists the extension modules one CPython imports: it takes the version, and whether the build is free-threaded when that is known, and leaves out files whose tag is another Python's (`x.cpython-312-darwin.so` for Python 3.14). `NativeExtension` and `ModuleInit` can be saved with serde.
- `heki_semantic` (the crates, for tools that use them): `SemanticModel::module_loads` lists every place of a module that may load others, each with the absolute name it loads: import statements and star imports, `import_module` and `__import__` with a literal, an f-string or a sum, the entries of `pytest_plugins`, and strings and f-strings that spell a dotted name. A load by a name the source does not say is listed as open. `SemanticModel::import_statements` goes over imports and star imports together, and `absolute_module_name` makes a name passed to `importlib.import_module` absolute.
- `heki_ast::fstring_known` and `heki_ast::is_dotted_name`, `heki_env::pytest_plugins::plugin_names`.
- `heki_semantic` (the crates, for tools that use them): `SemanticModel::load_hints` lists the files a module names from its own (`Path(__file__).parent / "data" / "case.json"`, `os.path.join(HERE, "data")`) as `LoadKind::PathFromFile`, relative to the folder of the module and without a text where the path is not known, and the dotted names that `unittest.mock.patch`, `monkeypatch.setattr` and `mocker.patch` replace as `LoadKind::PatchTarget`.
- The crate `heki_ast` answers for a parsed tree what it answered for source text alone, with expressions borrowed from the tree: every call of a module (`calls_in`), what a call passes for each parameter (`passed_arguments`), the string it passes by keyword (`keyword_string`), and what a decorator decorates with on each path (`decorator_branches`). `literal_value` gives the value of a literal without loss (`LiteralValue`, which can be saved): negative and large integers, floats, bytes, strings, tuples and lists.
- Library: `heki_semantic::SemanticModel::module_hazards` tells what the code of a module may do to the process (change the working directory, environment variables, `sys`; load modules or reach attributes by a computed name; read source or docstrings; use clocks, random numbers or other processes; run code at import) and to state that other code sees (objects of its own module and of imported modules, `unittest.mock.patch`), for the module, its import and each function, with what heki cannot tell beside it.
- Library: `heki_semantic::SemanticModel::type_checking_bindings` tells which imports under `if TYPE_CHECKING:` a module needs for nothing but annotations of plain functions.
- Library: `heki_semantic::Binding::in_comprehension` marks a name that only the comprehensions of a scope bind.
- The crate `heki_semantic` tells another tool, when it asks, two more things of a module. `module_fingerprints` gives a hash of what the import of the module runs and one for each function and class, with the names that lead from one to another, so that a tool can keep a result while other functions of the file change (`ModuleFingerprints::same_for`). It says which decorator, base class, metaclass or value of a class body gets a symbol at import, and where the code may use any name (`globals()`, `getattr` with a computed name, `sys.modules`, `import_module`). It also gives the hash and the lines of each function and method (`ModuleFingerprints::functions`), for a tool that has recorded what a run entered. `SemanticModel::exports` gives the names of `__all__` and those the module takes from other modules, and says where there may be others (a `__getattr__` of the module, `from other import *`, `__all__.append(...)`).
- Tools that use heki's crates can ask which statements and branches of a module CPython compiles to code (`SemanticModel::executable_code`), which tests, fixtures and marks pytest finds in it (`SemanticModel::pytest_module`), and where the modules of a project are (`heki_env::project_layout`).

### Changed

- `heki check --since REF` without `lint.inline-suppressions`, or with `"report"`, denies only the comments that silence heki on the lines a change adds or modifies: `# heki: ignore`, a `# noqa` that names a heki rule, and a bare `# noqa` that hides a report of heki. It denied the suppression comments of every tool, so a new `# type: ignore` or `# noqa: E501` failed the run. In 1,640 real changes that was the only reason for 250 failed runs. To keep the old behaviour, set `inline-suppressions = { deny = "all" }` under `[tool.heki.lint]`. A configuration with a table, or with `"allow"`, works as before.
- `heki init` writes `inline-suppressions = { deny = "all" }` only when it sets up a coding agent (`--agent`, `--skill`, `--agents-md`, `--hook`, or yes to those questions). `--contracts high` or `all`, or yes to the question on contracts, now leaves it at `"report"`, and the new baseline no longer records the project's comments for linters and type checkers. For the old result, run `heki init --contracts high --no-baseline`, put `baseline = "heki-baseline.toml"` and `inline-suppressions = { deny = "all" }` into `heki.toml`, and record the baseline with `heki check --update-baseline`.
- `inline-suppressions = "report"` and `deny = ["heki"]` report a bare `# noqa` only where it hides a report the run would show. Linters read the comment too, and `heki init` used to record every one of a project in the baseline. A list that names `noqa` or `linters`, and `deny = "all"`, report every bare `# noqa` as before. Entries an older baseline has for the other ones match nothing: `heki check` passes with a note that they can shrink, and `heki check --update-baseline` or `heki baseline upgrade` removes them. With `report-unused-suppressions` or `baseline-exact` such an entry is an error until then. A run whose `--select`, `--ignore` or `--no-heuristic` leaves out rules of the configuration keeps the entries of bare `# noqa` comments, and `heki baseline upgrade` refuses such a run when the baseline has one.
- `IMP102` reports are heuristic when the import runs through a module whose name files of several source roots have (`a/work.py` and `b/work.py` with `src = ["a", "b"]`). Python takes the file its import path finds first, so the import may work. Before, such a report could be exact and fail `heki check`. `heki dump-open-premises` gives the cause `shared-module-name`.
- An attribute `__init__` binds to an attribute of an object of another module (`self.symbols = facts.symbols`) has the type of that attribute, also where that one is bound to a third module's attribute in the same way. Before, heki knew it only within one module or with an annotation on `self.symbols`. Rules and contracts see what is read from and called on such an attribute: a `read-owners` or `write-owners` contract may report an access it did not see, and `EFF101` a blocking call. The type is as certain as reading the attribute itself, and other code that stores something else in the attribute leaves it unknown.
- A test or fixture parameter annotated `Any` or `object` gets the fixture pytest passes by its name when that is pytest's own or one of a plugin the project declares: `mocker: Any` is the `MockerFixture` of pytest-mock, and `monkeypatch: Any` is `pytest.MonkeyPatch`. Where the project has a fixture of that name in reach of the test, or the annotation cannot be resolved, the parameter stays as it is written. A `write-owners` or `call-owners` contract now sees the patches such a test makes, and can have new reports there.
- A test pytest leaves out because of `__test__ = False`, on the function, its class or a base of it, gets no fixture types, with or without annotations. The tests of a base class keep them when a subclass sets `__test__` to another value.
- A call of a function that takes `Sequence[T]` and returns `tuple[T, ...]`, or takes `tuple[T, ...]`, gives items of the class it was passed, as one with `list[T]` does. Rules that judge what the code does to such an item now see its class. A report on an item of a more specific class than the bound of `T` is heuristic, as for `list[T]`; it was exact through the bound.
- heki reads the fields of a dataclass that derives from a plain class of the project. A lambda or a function passed to such a field is typed by the annotation of the field. A base with a `__post_init__`, a `__new__` or another hook of construction, a decorator, or a name one of the fields has leaves the fields unknown, as before.
- `EFF126` leaves out database migrations, as `EFF103` does: `upgrade` and `downgrade` functions, and files under `migrations/` or `alembic/`. Both leave out a generator expression in such a function too.
- heki needs less memory where many functions reach the same attribute writes through their calls, with `MUT108`, `MUT112` or `MUT120` (so also with `--select ALL`), an ownership contract, `heki inspect` or `heki recommend`. The functions share those facts instead of each holding a copy, in memory and in the cache. In one project of 2.6 million lines `heki check --select MUT108` needs 3.2 GB instead of 4.3 GB. The reports are the same. The first run after the upgrade analyzes the whole project again.
- The opt-in rules `MUT101`, `MUT111` and `EFF117` no longer slow down as much where many methods leave cached properties of a class with many subclasses stale. For 400 such methods and 400 subclasses `heki check --select MUT101` takes 4 s of CPU time instead of 67 s.
- The crate `heki_semantic` writes and reads its whole model with serde: the statements at the top level of the module body (`TopLevel`), which a stored `SemanticModel` lost before, and `RootPackage`, `LoadHint`, `LoadKind` and `HintText`. A model written by an earlier version is read with an empty `top_level`. What is empty is not written, so the format has to name the fields (JSON, MessagePack with names).
- `semantic_fingerprint` of `heki_semantic` no longer parses and analyzes a source with carriage returns a second time. The hashes are the same as before, except for some files with carriage returns and a `__lazy_modules__` list, which now have the hash of the same file without them.
- `native_extensions` of `heki_env::environment` no longer lists a `.dylib`, which CPython never imports.
- `heki_semantic::LoadKind` is `#[non_exhaustive]`: a `match` on it needs a `_` arm.

### Fixed

- An item of a list, set or dict that a tuple holds (`self.pair = ([Client()],)`) is no longer reported as exact once other code changes that container or gets hold of it (`holder.pair[0][0] = Quiet()`): the report is heuristic, as it already was for a container in a list or a dict.
- An effect boundary with `unresolved = "report"` reports a call it cannot judge behind a module or a tuple of functions a helper hands on. A method that calls `core.takes(1)` and hands `core` to `self.node.change(core)`, which calls `core.writes(1)`, no longer hides that call: heki does not follow the module there, and the boundary took it as judged. The same holds for `steps[1]` of a tuple whose `steps[0]` the helper calls.
- An effect boundary with `unresolved = "report"` reports the read of a property that also has a setter when the getter may write an attribute `forbid-writes` names, or the property reads one `forbid-reads` names. heki does not follow such a getter, and the boundary took the read as harmless because the getter only used an attribute of its own object.
- An entry of `forbid-calls`, `allow-calls` or the `targets` of `call-owners` that starts with a module outside the project names the members of that module only: `forbid-calls = ["resource.*"]` no longer reports a method `Planner.resource` of the project and the functions nested in it. The module is one of the standard library or one an analyzed `.py` file imports, and a top-level module or a class of the project with the name keeps its code in the entry. An `allow-calls` entry `time.*` no longer allows a project method `time` or the class `datetime.time` either, and a project method `copy` is no target of `targets = ["copy.*"]`, so its own call of `copy.copy` is reported when it is no owner. Both can give reports that were hidden before: name the method to allow it (`allow-calls = ["Planner.time", "datetime.time"]`, `allowed-callers = ["F.copy"]`). (#2720)
- `--fix` and `--diff` trust no builtin name (`out = list()`) in a module that reaches its own globals through `sys.modules[__name__]` or through `globals` under another name (`namespace = globals`), as in one that calls `globals()`. With the default rules, a fix there could change what the program does.
- `--fix` adds no name (`from collections import deque as _deque`, a hoisted value) to a scope whose names `dir()` may list when heki cannot establish what `dir` refers to: another module imports `builtins`, or `dir` is called as `builtins.dir()` or under another name. The rewrite of `OPT111`, `OPT120` or `OPT121` changed the listed names there.
- `--fix` and `--diff` no longer rewrite code that relies on a builtin name while the project has a file heki cannot open, or one in an encoding it does not read: such a file runs and may patch `builtins`. The language server follows the same rule for open documents.
- `OPT110` and `OPT111` say why they do not trust `set`. They named a rebinding in the module where there was none.
- A command whose reader leaves early (`heki rule --all | head`) ends without a message and with the exit code it has with a reader. It ended with a panic and exit code 101. `--watch` ends at the next report it cannot print, and `heki init` when it cannot show a question.
- Output that cannot be written, on a full disk or at a file size limit, is an error with exit code 2. It was a panic.
- `heki check --since` no longer shows every old report, and fails on the exact ones, when a change moves a Git submodule that is not checked out, as `actions/checkout` leaves it by default. A change that only moves such a submodule needs no analysis at all.

## [0.41.0] - 2026-12-27

### Breaking changes

- `IMP102` (circular-import-failure) runs by default and is no longer experimental. It reports a `from M import name` that raises `ImportError` when a module of its import cycle is imported first. A report whose premises are all established is exact and an error, so it fails `heki check`. A report with an open premise stays heuristic and is shown with `--heuristic`. A name taken from a package (`from app import db` while `app/__init__.py` loads) always leaves one open, since a directory `app/db` would be a module too. So does anything but a plain import on the way to the failure: a star import, an import by name, a lazy import, a module-level `__getattr__`, a name taken from a package that binds it itself, or a `try` whose handler raises another exception. An exact report is rare in finished code (one in about 4,800 projects) and shows mostly while code is being changed. `ignore = ["IMP102"]` under `[tool.heki.lint]` turns the rule off. A project with a baseline runs `heki baseline upgrade` once.
- `select = ["ALL"]` and `select = ["IMP"]` select `IMP102`. Its name no longer has to be given on its own.
- Import contracts (`IMP201`) judge `from pkg import sub` the same way when an ignore file, `exclude` or the paths on the command line leave `pkg/sub.py` out. Before, each part of a contract answered for itself: an `exclude` pair for `pkg.sub` did not count, `layers` gave no report, and a walk (`reach`) that allows `pkg.sub` did not see what `pkg/__init__.py` loads. The import now counts as an import of `pkg.sub` for `forbid-imports`, `layers`, `independent`, `entry-packages`, `relative-imports`, `exclude` and every walk, and the steps and the help of a report name `pkg.sub`. heki looks for the file only in the directories of analyzed packages: a `.py` file, a package with an `__init__.py`, or a built extension module. A report about a module left out stays heuristic. `heki recommend` and `heki init` see these imports too, so they no longer propose a contract that the import of a module left out breaks.
- A walk of an import contract also judges a package that is left out itself: `import pkg.sub.deep` loads `pkg.sub` first, so a contract with `reach` that forbids `pkg.sub` reports it, also when only `pkg/sub/__init__.py` is left out. A walk does not report the names taken of a module left out, since heki does not know them. A project that leaves files out may get new reports from its import contracts.
- Building a stdlib or pydantic dataclass runs its `__post_init__` for an effect boundary and `heki inspect`, also through an `__init__` that calls `super().__init__(...)` and for a class handed to an API (`pool.submit(Point, 1)`). A `__post_init__` that no generated `__init__` calls counts nowhere, and that of a class with a decorator heki does not know or a metaclass of its own is not followed. (#2638) An effect boundary can have new reports for this: allow the call with `allow-calls`, or record them with `heki check --update-baseline`.
- An effect boundary and `heki inspect` follow the `__init__` and the `__new__` a pydantic model without a metaclass of its own defines through `User.model_validate_json(text)`, `User.model_validate_strings(row)`, `User.parse_raw(text)`, `User.parse_file(path)`, and through `User.model_validate(row)` and `User.parse_obj(row)` of a dict. (#2656)
- `call-owners` and `forbid-calls` with a model of `pydantic.v1` as the target count `User.parse_raw(text)` and `User.parse_file(path)` as constructing it, and an effect boundary follows the `__init__` they run. (#2632)

### Changed

- The message of `MUT202` names its `readonly-returns` contracts, as the other contract rules do: "returned by read-only producer `shop.load_settings`, which `readonly-returns` contract `shared-settings` forbids". Baselines are not affected (#2641).
- heki needs less memory where many functions reach the same locks, module globals and closure variables through their calls (what `EFF109` follows). The functions share those facts instead of each holding a copy. In one project with 57,000 such functions `heki check` needs 4.2 GB instead of 5.0 GB. On django, sympy and Home Assistant the memory stays as it was. The reports are the same.
- `heki check` no longer slows down so much where many functions reach hundreds of locks through one function. With 1,000 callers of a function that takes 1,000 locks it takes 0.4 s and 90 MB instead of 13 s and 940 MB.
- A cached run after an edit no longer checks every file again when `IMP102` runs. After one edit in a project of 2,900 files, it checks 38.
- The help of `IMP101` and `IMP102` names the import to move in more large projects. heki stopped looking at what a module reads off its imports when the module used many libraries, and then gave the general advice.
- `heki dump-open-premises` gives `run-not-plain`, with the module it is in, for an `IMP102` report whose modules do more than plain imports before the failure. It takes the place of `unseen-module`.
- `IMP302` gives no report after an import of the same extra whose handler always raises: the project ends the load there with a message of its own. Other code before the reported import that may refuse what is missing, such as an `except ImportError` clause that exits or a call of `importlib.util.find_spec`, leaves the new premise "Not refused before" open (`earlier-refusal`), so that report is not exact (#2705).

### Fixed

- `heki check` and `heki recommend` no longer stop with a panic at a file with `from m import *` inside a function or a class body, which Python 3 refuses: the other files get their reports.
- `sys.modules["pkg.tool.run"]` names the module `pkg.tool.run` for an import contract also when `pkg/tool/__init__.py` binds a function `run` of that module.
- A value annotated with `django.db.models.QuerySet`, the name Django's documentation gives, has the effects of the class. Before, only the name of the module defining it (`django.db.models.query.QuerySet`) had them. `EFF101`, `EFF102` and `EFF103` can have new reports there (#2602).
- `duckdb.sql`, `query`, `from_query` and `executemany`, of the module and of a connection, count as database calls, as `execute` does. `EFF103` reports `sql` in a loop as heuristic, because a `SELECT` runs only when its result is read, and not at all for a statement that creates or drops a table, given by position or as `query` (#2643).
- `None` in the place of a callback calls nothing: `sorted(rows, key=None)`, `min`, `max`, `list.sort`, `itertools.groupby(rows, None)`, `threading.Thread(target=None)`. An effect boundary no longer reports such a call as one heki cannot resolve (#2639).
- `heki check` with its cache reports the same unused `allow-calls` entries of an effect boundary (`unused-allowances`) as a run without it, also after an edit in a project where the searches that decide this spend the budget they share. Before, an edit that changes how many calls the project has, or adds files with such searches, could leave an unused entry unreported, or report one that a run without the cache does not. The same holds for a module pattern in the `exclude` of an import contract with `reach`, which leaves importers out (#2680).
- An entry of a contract that names a module of a package (`pkg.sub.deep`) is no longer refused when the `__init__.py` of the package does not parse. The run goes on and reports the syntax error (#2686).
- A call target of `call-owners` or `forbid-calls` that names a function of the project by the module that takes it with a star import (`pkg.ship` with `from pkg.impl import *` in `pkg`) is no longer an entry that names nothing, and `heki inspect --contracts` counts the function (#2603).
- An `import-boundaries` entry for a library heki knows (`requests.*`) no longer warns as a misspelled module of the project when no file imports the library and a module has a similar name (`tests`) (#2644).

## [0.40.0] - 2026-12-26

### Added

- The crate `heki_env` tells another tool, when it asks: how pytest reads its settings (`resolve_pytest_settings` of `pytest_settings`, with `-c` and `-o`); the uv workspace a directory belongs to, with its members (`uv_workspace::discover`); what is installed in an environment, as its entry points, a fingerprint of its distributions, and its extension modules with how each is initialized (`entry_points`, `dist_info_fingerprint` and `native_extensions` of `environment`); and the installed plugins a run of pytest loads (`pytest_entry_points` and `loaded_pytest_plugins` of `pytest_plugins`). An extension module with multi-phase initialization is not proven to load in a sub-interpreter.
- `heki_env` has the feature `contracts`, on by default. Without it (`default-features = false`) the crate reads a project's environment, `pyproject.toml`, `uv.lock` and pytest settings, and leaves out heki's own configuration with its JSON Schemas.
- The crates `heki_ast` and `heki_semantic` tell another tool, when it asks: the first and last line of the header of a statement or clause (`ParsedModule::clause_header_lines` of `heki_ast`), and of `heki_semantic` the clauses under `if TYPE_CHECKING:` and `if __name__ == "__main__":` with their headers (`SemanticModel::dead_clauses`), the module names and relative paths a module passes to `import_module`, `open`, `Path` and `importlib.resources` (`SemanticModel::load_hints`, which lists a call too often rather than missing it), and a hash of a module that comments, layout, docstrings and the `if TYPE_CHECKING:` blocks of the module body do not change (`semantic_fingerprint`, which differs when in doubt).

### Fixed

- `EFF101` and `EFF105` are exact in a decorated `async def` only where heki knows that the decorators leave its body on the event loop: one that runs the coroutine on another thread (`threading.Thread(target=lambda: asyncio.run(fn()))`) made the report wrong. Below any other decorator the report is heuristic, and `heki dump-open-premises` names what is open: `may-run-elsewhere`, of the new premise "On the event loop". Known are a decorator that only awaits the coroutine or hands the function back, `staticmethod`, `contextlib.asynccontextmanager`, retries and some others by their module, and the methods registering a function with an application of FastAPI, Quart, discord.py and others (#2578).
- `EFF101` no longer reports a call as exact after an `isinstance` test or a class pattern that lets another class through. In `x: deque | Slow` tested with `Client`, a project class deriving from both `deque` and `Client` may be the value. A test of a class the project calls `register` on (`Svc.register(Quiet)`, `@Svc.register`), or of one with a `__subclasshook__` or a metaclass that checks instances or subclasses, also an inherited one, may pass a class that derives from neither. The reports are heuristic there, also when the class with the `register` method is no ABC, and so are those of `MUT114`. `x: str | Slow` tested with `Client` stays exact when no project class derives from both.
- When no entry of pytest's `testpaths` finds a file or a directory, and `addopts` names no path, pytest searches the whole project. heki now counts the files `python_files` names as test code there too. Before, it counted none of them, and reported `EFF101` and the other rules that leave test code alone in them. `heki check --watch` and the language server follow a directory of `testpaths` that comes or goes.
- heki reads the patterns of pytest's `testpaths` as pytest does: `?` stands for one character, `é` as well as `e`, and braces are part of a name.
- `heki recommend` keeps a directory out of `src` when one of its files would be named like a module that Python has built in, frozen, or loaded at every start (`backend/time.py`), and the line of `heki check` names no key for it. With the key, heki took `time` for that file and the reports on the real module went (#2703).

## [0.39.0] - 2026-12-25

### Breaking changes

- `<tests>` in an allowed list allows what the tests do, and no longer the code they call: the contract is judged on the calls made outside the test modules. `MUT201` and `MUT203` to `MUT207` report a function there as they do in the project without its tests, whichever way the tests reach it (a helper, a generator they iterate, a protocol, a class body). A helper whose only callers are tests was taken for one of the tests' own, so a change adding a method and its test together hid the write of the method. A lock that only a test holds (`guarded-by`) no longer counts for the code it calls either. A project that has `<tests>` in a list can see reports that were hidden: allow the function by its name where the tests alone may use it, or keep the report in a baseline. A list that names tests in another way (`"tests.*"`) is judged as before; use `<tests>`.
- `invalidation` (`MUT208`): with `<tests>` in `allowed-writers`, a test that announces the change, or builds the object, no longer counts as the caller announcing it for a function outside the test modules.
- `unused-allowances`: in an ownership or `invalidation` contract with `<tests>` in its list, that entry and every other that names a test (`"tests.*"`) are no longer reported, since the calls of the tests are not looked at there.
- Effect boundaries and `heki inspect` count what a function does where it is handed to a standard library call that runs it, now or later: `re.sub`, `json.dumps(default=)`, `json.loads(object_hook=)`, `collections.defaultdict`, `itertools.accumulate`, `heapq.nlargest(key=)`, `functools.cmp_to_key`, `add_done_callback`, and about 175 others. A function that calls one of them can turn from `pure` to `impure`, or to `unknown` when heki does not know the function handed over. One that another thread runs (`ThreadPoolExecutor(initializer=)`) does not block the caller. An effect boundary can have new reports for this: allow the call with `allow-calls`, or record them with `heki check --update-baseline`.

### Added

- `EFF126` (`relation-query-per-row`), an opt-in rule: a loop over the rows of an ORM query reads a relation of each row which the query did not load, so each round runs a query of its own. It knows the relations of SQLAlchemy, Flask-SQLAlchemy, SQLModel and Django. The query, the loop and the read may be in different functions. It reports a loop that reads a collection, or two or more relations, and names each with the function that reads it. Enable it with `extend-select = ["EFF126"]`.
- `heki init --ci github` writes the workflow that checks pull requests, `.github/workflows/heki.yml` at the top of the repository. With a baseline it checks the whole project too, and in a folder of a monorepo each step names the folder.
- `heki init --hook claude-code` writes the Stop hook of [Coding agents](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code), `.claude/hooks/heki-stop.sh`, and registers it in `.claude/settings.json`. The settings keep every other key and hook and their layout. A settings file heki cannot add the entry to stays as it is, and the error prints what to add.
- `heki init --agent` sets up everything for Claude Code at once: the contracts, a baseline, the section in `AGENTS.md`, the skill, the Stop hook and the workflow. `--agent codex` does the same for Codex, without the hook.
- `--ci`, `--hook` and `--agent` add their files to a project that has a heki configuration, and leave that as it is.
- The Agent Skill says how to turn the architecture rules of an `AGENTS.md` or `CLAUDE.md` into contracts: which sentences a contract can hold, the contract for 13 common ones, how to see that each checks something and reports a break, and what to leave in the file. [Coding Agents](https://heki.koxudaxi.dev/coding-agents/#turn-written-rules-into-contracts) has the same table and an example. Run `heki skill install` with `--overwrite` to update an installed skill.
- The line on imports that name files by their path from the project root (`src.store`) says how many other imports heki stops following with `src = ["."]`, and `heki recommend --output-format json` has the number as `no_longer_followed` (#2579).

### Changed

- `heki check` needs less memory. On a generated project of 23,000 lines its peak heap falls from 88 to 58 MiB, and with an ownership contract from 107 to 74 MiB. On django, without a cache, the resident memory falls from 996 to 880 MiB. The reports are the same.
- `heki check --generate-prompt` with rules selected on the command line names the fix command with that selection, such as `heki check --fix --extend-select OPT101`. `--fix` rewrites only the rules the run selects (#2516).
- The first check after an edit follows the imports of the project once when an `import-boundaries` contract is declared, not once for each file it checks again. That is a run with the cache, and `--watch` and the language server too. With 4,000 files and one contract with `reach = "import-time"` it takes 0.2 s instead of 2.7 s. The reports are the same (#2600).
- `heki check --since REF` keeps what it found in the base in the cache. The next runs against the same base, as after each edit on a branch, take about as long as a check without `--since`. Before, every run analyzed the whole base again, and it still does with `--no-cache`, `--fix` and `--diff`. The reports are the same.
- The first `heki check --since REF` run against a base, and a cached check after several files changed, analyze the changed files together. Before, each of them rebuilt what heki knows of all modules. The language server and `--watch` do the same after a `git checkout`. The reports are the same.
- The first check after a run from nothing checks only the files the edit reaches. Before, a new function in one file made it check every file again. In django that is 4 files instead of 2,940.
- With `MUT101`, `MUT107`, `MUT111`, `MUT112`, `MUT113`, `EFF119` or `EFF121` selected, or with `select = ["ALL"]`, a cached check after an edit no longer takes time that grows with the square of the project. In django with every rule it takes 3 s of CPU time instead of 400 s.
- With every rule selected, a cached check after an edit goes through fewer files: only those whose last check read something the edit changed. In django, 24 edits in one function each made it check 90 files in all instead of 634. The reports are the same.
- A cached run on a module with long call chains takes less time and memory. The cache held each call of a chain again in every chain that goes through it, and now holds it once. For a module of 2,000 helpers that each call the next, with every rule selected, the first run takes 0.5 s instead of 2.5 s, and a run after an edit in another file 0.27 s and 363 MiB instead of 3.25 s and 3,935 MiB. The cache takes 3 MiB instead of 141 MiB. The reports are the same.
- heki knows what reading a relation of an ORM model gives: `ForeignKey`, `OneToOneField`, `ManyToManyField` and `GenericRelation` of Django, `relationship` of SQLAlchemy (also as `db.relationship` of Flask-SQLAlchemy) and `Relationship` of SQLModel, with the attributes that `related_name` and `backref` add on the other model. A call such as `order.customer.save()` is now followed into the method of the project's model. A report through a relation is heuristic.
- `IMP302` reads the project's `uv.lock` to tell what an installation without extras installs. A module that a dependency brings in, directly or through other packages, gives no report any more. The other reports name the lock in their message. When the lock is missing or does not match `pyproject.toml`, the reports stay as they were. `--watch` and the language server check again when the lock changes, and the pre-commit hook passes `uv.lock` to heki.
- `IMP302` tells reports that only a command of the project runs into from the ones that `import` of the package runs into. When both do, the report shows the chain of imports from the package.
- `heki dump-open-premises` shows what an `IMP302` report leaves open: `no-lock`, `other-build` when an installed package is named after the one of the extra, such as `tensorflow-cpu` and `tensorflow`, `command-module`, `not-package-module` when the build may leave out a module on the way, and `changed-imports` when the project's code changes what an import finds. The rule is still experimental, and all its reports are still heuristic.
- `MUT106` decides for each report which premises of its claim hold: that the iterator gives nothing after its end, that the first pass takes all of it and always runs before the second, and that the second takes nothing else. `heki dump-open-premises --select MUT106` prints what a report leaves open. The rule stays opt-in, and all its reports are still heuristic.
- An effect boundary counts what the validators of a pydantic model do also where a library builds the model from what it is handed: `pool.submit(User, row)`, `asyncio.to_thread(User, row)`, `loop.run_in_executor(None, User, row)`, `threading.Thread(target=User, ...)`, and a class method such as `asyncio.to_thread(User.model_validate_json, text)`. Before, only `pool.map` and direct calls counted. A `__new__` and the `__call__` of a metaclass count there too. A class method that builds a model constructs its class there: `forbid-calls` with `User` covers `pool.submit(User.parse_raw, text)`. What a function on a worker builds from a class it is handed (`asyncio.to_thread(run, User, row)`) counts as run on that worker, and nowhere when nothing awaits the coroutine.
- `User.parse_obj(...)` of a dict, `User.parse_raw(...)` and `User.parse_file(...)` count as constructing `User` for the `targets` of `call-owners` and the `forbid-calls` of an effect boundary, and `parse_file` runs its validators. Of `pydantic.v1` only `parse_obj` counts. A class that defines one of these methods, or the `model_validate` they call, may return what it likes, and such a call does not count.
- A dict passed to `User.model_validate(...)` is no longer taken as unchanged when `User`, or a subclass the value may be, has a validator of the project, which may change it.
- `concurrent.futures.Executor.submit` hands its keywords on to the function it runs, and the `result()` of its future is what that function returns, as with the two pool classes.
- `heki init --skill` no longer stops at a skill that is the one it would install. The summary says that it is up to date.
- In a folder of a monorepo, `heki init` looks for `CODEOWNERS` at the top of the repository and names the files by their path from there.
- The summary of `heki init` names the files that should have an owner in `CODEOWNERS`, without those whose path or folder a line there gives one. It no longer says that a file has an owner.
- On a terminal, `heki init` asks for the Stop hook after a yes to the skill for Claude Code, and for the workflow when the repository has a `.github` folder.

### Fixed

- When a file becomes a symbolic link to another file, the module it was is gone for a run with the cache too. Before, such a run kept its classes, and with them the reports of contracts on those classes in the files that import it.
- When two files define one module, as `foo.py` beside `foo/__init__.py`, an edit that only moved lines in one of them could take a contract report of the two files away, in a run with the cache and in the language server. The next check without the cache showed it.
- In a large project with an `import-boundaries` contract that has `reach`, the first run after an edit added 1.3 GB to the cache for 6,500 files. That is more than the cache may hold, so the next run analyzed the whole project again. It adds 41 MB now.
- When two files define one module, as `main.py` in two folders or `foo.py` beside `foo/__init__.py`, and one of them is deleted or renamed, the language server no longer keeps results of the old state, and `heki check` with its cache no longer loses a report of the other file.
- A cached check reports `EFF121` in the functions a `__main__` block calls after the condition of that block was edited, and `EFF119` again after an edit of another file made heki sure of what hands on a generator. Before, it repeated the result of the run before the edit.
- When two files define one module and a function in one of them drives a private coroutine by hand (`_drive().send(None)`), a cached check no longer reports `EFF101` in the coroutine after an edit of the other file.
- After an edit in another file, a cached check and the language server no longer miss a report or keep an old one when the file with the report does not call the edited function itself. This happened with `EFF201` below an entry of `allow-calls`, with `MUT101` and `MUT111` when a private method got another caller, and with `EFF121` when an `except` on the way to the entry point changed (#2680).
- After an edit in another file, a cached check and the language server update the certainty of `MUT111`, report `MUT118` when one of two files that define the same module was deleted, and no longer name a function as an example in the help of a contract report once it has stopped announcing its writes.
- `IMP302` knows that `nvidia-ml-py` provides the module `pynvml`.
- A module that the build settings leave out of the distribution is no longer taken for package code, for example `src/helper.py` when `py-modules` lists only `entry`. `IMP104` and `IMP302` give no report in such a module, and `IMP102` says that it cannot tell whether an installation has it. The same goes for a package beside the one that Hatch, uv and Flit ship, and for a subpackage missing from the `packages` list of setuptools.
- heki reads the build settings of the tool that builds the project only, so a leftover `[tool.setuptools]` table of a project built by `uv_build` changes nothing. A package named in the settings counts as it is spelled, and a dotted entry of `py-modules` also ships the `__init__.py` of its package.
- `heki check --since --deny-wall-changes` reports a change of `[tool.setuptools] package-dir`.
- `MUT106` no longer reports a pass in a loop that never repeats it, or a pass in code that never runs.
- The message of `MUT106` says that a pass "gets no items from it" where the pass may take items of something else too, such as `chain(it, rows)`. Before, it said that the pass sees no items.
- `iter(f, sentinel)` calls `f`. `MUT101` makes no exact claim any more where a loop over `iter(f, sentinel)` may drop the cached value through `f`: the report is heuristic there.
- `re.sub(pattern, new, text)` with a `new` heki knows nothing of counts as a replacement with text, and `heki inspect` lists this among what it assumes. With `new` annotated as a `Callable`, the call cannot be resolved.
- A class handed to a worker (`pool.submit(Parser, "a")`, `asyncio.to_thread(Parser, "a")`, `loop.run_in_executor(None, Parser, "a")`) makes a new object there. Its `__init__` no longer counts as a change of the class, which effect boundaries reported as `global-state`.

### Known problems

- `forbid = ["pure"]` and the `pure` verdict of `heki inspect` can miss what a function does through code no call shows: a special method that an operator, a conversion to text, a hash or `sorted` runs (#2628), and the `default_factory` of a dataclass or pydantic field (#2629). Forbid the effect in a contract on the function that runs there.
- `EFF101` can report a coroutine that a decorator of the project runs in a thread with an event loop of its own: the call blocks only that loop. Such a report can be exact. Suppress it at the call with `# heki: ignore[EFF101]` (#2578).
- `EFF101` can be exact where it should be heuristic, when an `isinstance` test with a tuple of four or more classes stands before the call (#2570).
- When two files define one module, `heki check` reports `MUT107` and `MUT113` for a method both define in only one of them (#2662).
- The `src` key that `heki recommend` and `heki check` propose can take a correct report away when a file below the directory is also imported by its full path in a string or with `*`, or is named like a built-in module. Compare the reports before and after you add the key (#2589).

## [0.38.0] - 2026-12-24

### Breaking changes

- `heki check --since REF` reports every finding the project did not have at `REF`, in any file. Before, it showed only findings on added or changed lines, in functions the change touches, or with a hop of their call chain on such a line. It passed when a change broke a file it does not edit: a `@lru_cache` added to a function whose caller changes the result in place (`MUT114`), a deleted early return that makes a caller in an `async def` always wait (`EFF101`), a `yield` that turns a function into a generator (`EFF116`), and a file moved without an edit from a directory under no contract into one where a contract applies (part of #2588). The note on stderr reads "note: N report(s) were there at `REF` and do not fail this run" and counts the old findings of the whole project. When heki cannot analyze the project at `REF`, it shows every finding of the project ([Continuous integration](docs/adoption.md#continuous-integration)).
- `heki check --since REF` compares the reports of a contract by contract, a kind and a `name`. A contract the change adds, or edits so that it forbids more, shows its reports in code the change does not touch, and they fail the run. A note names each contract `REF` does not have. Before, `REF` was analyzed with the contracts of the run, so a new wall passed over everything that crossed it already. Fix these reports, or record them with `heki check --update-baseline --record-contract <name>`. Renaming a contract makes it another one ([Continuous integration](docs/adoption.md#continuous-integration)).
- With `--since`, a new exact finding outside test code fails the run also when its rule is a warning by default (`EFF102`, `EFF103`, `EFF116`, `MUT110`, and the opt-in rules on slower code). Its severity in the output is `error`. To let the findings of a rule pass, set its severity: `severity = { EFF102 = "warning" }` under `[tool.heki.lint]`. Heuristic findings, the default rules' findings in test code, and contracts with `fail = false` do not fail the run, as before.
- `ALL` and a prefix (`OPT`, `EFF`) in `select` and `extend-select` select every matching rule that is not experimental. Before, they selected the default rules only. They show the exact reports of these rules, and `--heuristic` adds the others. `select = ["EFF"]` now also runs `EFF105`: add `ignore = ["EFF105"]` under `[tool.heki.lint]` to keep the old output ([Rule selection](docs/configuration.md#rule-selection-toolhekilint)).
- A file in test code that does not parse or decode is an `error` and fails the run. Before, its `invalid-syntax` report was a warning. For files broken on purpose, leave them out with `extend-exclude`, set `severity = { invalid-syntax = "warning" }` under `[tool.heki.lint]`, or record them in a baseline.
- `heki recommend --output-format json` is version 4, with the schema `recommend-4.json`: the `form` of an import wall can be `private` or `tests`, and `reports_now.withheld_heuristic` counts the withheld reports of every rule that runs, not of the exact rules alone.
- The object of `heki check --generate-prompt --output-format json` is version 4: `heuristic_reports_withheld` counts the withheld reports of every rule that runs, and leaves out those the baseline allows.
- An `importers` or `entry-packages` entry of an `import-boundaries` contract that names no module of the project is an error, also when its first name exists nowhere (`shpo.api.*`, or `tests.*` when `exclude` leaves `tests` out). Before, `importers` said nothing about such an entry, and `entry-packages` gave a warning. A `relative-imports` entry of this kind is a warning. Correct the entry, or set `unmatched-contract-entries = "warning"` under `[tool.heki.lint]`.
- `heki check` warns about a contract entry that names only the `__init__.py` of a package with modules below it (`importers = ["shop.api"]`), in the keys where that leaves reports out: `forbidden-writers`, `forbidden-readers`, `forbidden-callers`, `scopes`, `importers`, `forbid-imports` and `relative-imports`. With `unmatched-contract-entries = "error"` this fails the run. Write `shop.api.*` for the package and its modules. When only the package is meant, write `shop.api.__init__` in the keys of `import-boundaries`, and `{ modules = ["shop.api"] }` in the others.
- `heki rule CODE` prints a short page: what the rule claims, an example and its fix. Pass `--full` for the whole page.
- `heki init` with `--agents-md`, `--skill`, or `--contracts high` or `all` writes `inline-suppressions = { deny = "all" }`, so a new suppression comment of any tool fails `heki check`. The baseline records the comments that are there. Before, it wrote `"report"`. To keep that, set `inline-suppressions = "report"` under `[lint]` ([Denying inline suppressions](docs/configuration.md#denying-inline-suppressions)).
- `heki recommend` prints one screen: the rules to turn on, the walls between packages, the read-only parameters, and their keys. `heki recommend --all` prints the other parts. The numbered takeaways are gone. The JSON object keeps its fields, and its `content` holds the text of the run ([Configuration Advice](docs/recommend.md#what-it-prints)).
- Declared contracts are checked whatever `select` and `--select` name. Before, `select = ["EFF101"]` turned every contract of the project off, and the run passed without a word about them. A rule of a contract is turned off with `ignore`, `--ignore` or `per-file-ignores` alone. `heki recommend` no longer proposes the rules of contracts for `extend-select` ([Contracts a run does not check](docs/contracts/governance.md#contracts-a-run-does-not-check)).
- A contract that lists nothing to check is a configuration error (exit code 2): `targets`, `producers` or `scopes` with no entry, `importers = []`, and an effect boundary with none of `forbid`, `forbid-writes`, `forbid-reads` and `forbid-calls`. Before, it checked nothing and the run passed. Remove the contract, or write what it is about, in a change of its own: `--since` a `REF` with such a contract shows every report of a contract ([Contracts that check nothing](docs/contracts/governance.md#contracts-that-check-nothing)).
- An `import-boundaries` contract reports the import of a module below a package of the project that no analyzed file defines, when it forbids that module, or a name the import takes of it, by `forbid-imports`, `layers`, `independent`, `entry-packages` or `relative-imports`. With `reach`, the chain goes on through the packages above such a module, which load first. Before, a wall said nothing about an import of a file that an ignore file leaves out, or of one that is missing. A contract that only lists the modules it allows stays silent about such an import ([Import boundaries](docs/contracts/imports.md#import-boundaries)).
- An assignment of a property is a write of what its setter stores, for `write-owners` and for `forbid-writes` of an effect boundary. With `targets = ["Account._balance"]` and the setter among the `allowed-writers`, `account.balance = 5` in any other function is a `MUT201` report. Before, it passed. `del account.balance` counts for the deleter. Where the setter is the public way to write the attribute, name the modules that assign it in `allowed-writers` ([Properties with a setter](docs/contracts/ownership.md#properties-with-a-setter)).
- `read-owners`, `call-owners`, `forbid-reads` and `forbid-calls` match an access through a protocol in production code against the classes of production code. Before, a fake in a test module that implements the protocol removed the reports `MUT203`, `MUT204` and `EFF201` of a target on the production class.
- An `acquire()` that may fail (`lock.acquire(blocking=False)`, `lock.acquire(timeout=1)`) holds the lock only where its result says so: `if lock.acquire(timeout=1):`, `ok = lock.acquire(False)` and a test of `ok` (`if ok is True:` too), or `if not lock.acquire(timeout=1): return`. Before, the lock counted as held after any `acquire()`. `MUT201` and `MUT203` with `guarded-by`, and `EFF117`, now report an access after an `acquire(timeout=1)` nobody tests. Test the result, or use `with lock:`.
- An invalidator of an `invalidation` contract that is a method of the written object's class, and changes only its own object, announces the change of the object it is called on. `MUT208` now reports `a.price = 1` followed by `b.refresh()` or `Item.refresh(b)`. A method that assigns a property with a setter, or calls anything but what changes a container (`clear`, `pop`) or a plain builtin such as `id`, still announces the change of every object. Call the invalidator on the changed object. If the method also refreshes the others, name the function or class method that does so in `invalidators` ([What `invalidation` reports](docs/contracts/ownership.md#what-invalidation-reports)).
- `MUT208` reports a write when an exception after it, before the invalidator, goes to a bare `except`, an `except Exception` or a `with contextlib.suppress(Exception)` from which the function returns. The message names the line of the handler. A call of a project function, an `await`, a subscript read, a `raise`, and a call known to fail on some runs (`int(text)`, `open(path)`) count as raising. Call the invalidator there too, in a `finally`, or right after the write.
- An `effect-boundaries` contract that forbids `mutates-params` no longer reports an `__init__` for filling its own `self`, itself or through a helper it passes `self` to. Constructing an object changes nothing that was there before. A change of an argument the object keeps (`self.cache = cache`, then `self.cache[key] = value`) is reported as one of that argument. To get these reports back, set `fresh-objects = "report"` on the boundary. A baseline that recorded them has entries that match nothing now: run `heki check --update-baseline`.
- `unresolved = "report"` on an `effect-boundaries` contract also reports a call of an abstract method that no project class implements. Before, the call passed without a word. Allow the port with `allow-calls = ["app.ports.Clock.now"]`. The same entry now also allows a call through a protocol the project holds no implementation of. A callable heki does not know, handed to a call that starts a background task (`group.start_soon(job)`), is reported too.
- An `effect-boundaries` contract reads the `[[tool.heki.ecosystem]]` entry of a function of the project, as the default rules and `heki inspect` do. The `effects` of the entry count at a call of the function. Those an entry with `excluded = true` hides no longer count for its callers.
- An `effect-boundaries` contract that forbids `mutates-params` also reports a change of what a library call hands out of a parameter (`for i, item in enumerate(items): item.done = True`), of a parameter the function put in a container first (`rows = [item]`, then `rows[0].done = True`), and one made by a method handed to an API (`map(items.append, xs)`).
- An `effect-boundaries` contract counts what a coroutine, a generator or `map(f, xs)` does in the function that makes it, for every token. `def load(): return fetch()` of a coroutine function `fetch` is reported as `fetch` is. Before, only the function that awaits or iterates it was. One that nothing in the function reads again still counts for nothing ([What runs later](docs/contracts/effects.md#what-runs-later)).
- An `effect-boundaries` contract counts what the `__new__` of a class and the `__call__` of its metaclass do in the function that calls the class, and what the class does that a function hands to `map` or to a pool, for every token. Before, only the `__init__` of a class called by name was followed.
- An `effect-boundaries` contract counts what a loop, a comprehension, `yield from`, `await` and `async with` run of the project class of their value, for every token: `__iter__` for `for row in rows:`, with the `__next__` of the iterator it returns, `__await__`, `__aenter__`. Before, it followed only the item access, the truth test, the `in`, the `with`, and the method of a comparison's left operand.
- An `effect-boundaries` contract counts the `close` that `with contextlib.closing(thing):` runs, and a change of what `closing` or `nullcontext` hands out as one of `thing`.
- `unresolved = "report"` on an `effect-boundaries` contract also reports an access of an attribute that runs code no call shows: a property with a setter or a deleter, a class with `__getattr__` or `__setattr__`, a descriptor. Before, the access passed without a word. A property whose functions only read and store an attribute of the object is not reported. Allow another one with `allow-calls = ["app.orders.Order.status"]`.
- `purity.because` of `heki inspect --output-format json` (experimental) uses the words of an `effect-boundaries` contract that forbids `pure`: `net`, `global-state`, `mutates-params`, `output`, `thread_start`, `reads-environment`, `unknown:<library>`, `unresolved-calls`, `no-body`. Before, it had words of its own (`effects`, `changes_params`, `changes_self`, `writes_objects`, `changes_globals`, `writes_output`, `starts_threads`, `starts_processes`, `uncatalogued_calls`, `unresolved_calls`, `untracked_writes`, `no_body`).
- `heki inspect` (experimental) calls more functions `impure`: a function that awaits a network or database call, reads the environment, the clock or a random value, or starts a background task, and one whose callee does I/O on a path a guard excludes. It calls an `__init__` that only fills its own object `pure`. `effects` in its JSON output also lists `net`, `db`, `fs`, `subprocess` and `wait`, and the text output prints a blocking call as `net (blocking)`.

### Added

- `layers` in an `import-boundaries` contract lists the layers of a project from top to bottom: `layers = ["app.api.*", "app.service.*", { modules = ["app.domain.*", "app.events.*"] }, "app.infra.*"]`. An import of a module of a higher layer is an `IMP201` report, and `reach = "all"` also follows the imports through modules in no layer. `heki inspect --contracts` counts the modules of each layer and those in none ([Layers](docs/contracts/imports.md#layers)).
- A `{name}` between two dots in the patterns of a contract makes the table one contract for each package at that place: `targets = ["org.{domain}.model.State.*"]` with `allowed-writers = ["org.{domain}.store.*"]` lets each domain write its own state only. Reports name the contract with its value (`domain-state[billing]`), and the baseline and `heki inspect --contracts` keep it as one table. `heki inspect --contracts` lists the values each table stands for. An access on an object of unknown class is judged over all of them, so `unresolved = "unique"` reports an attribute that several packages have. A name may have at most 256 values, and `invalidation` takes 64 contracts in all, one for each value ([One contract for each package](docs/contracts/advanced.md#one-contract-for-each-package)).
- `independent` in an `import-boundaries` contract lists packages that may not import each other: `independent = ["shop.billing.*", "shop.sales.*"]`, or all of them with `independent = ["shop.{domain}.*"]`. An import of a module of another entry is an `IMP201` report, unless `allow-imports` lists it. `reach`, `exclude` and `unresolved` work as with `layers` ([Independent packages](docs/contracts/imports.md#independent-packages)).
- `heki inspect --contracts` shows what each contract checked: the definitions it guards, the places heki tied to it, those it could not tie because it does not know the type, and those the contract reports. The contracts that checked nothing come first, with the reason. `effect-boundaries`, `invalidation` and `readonly-returns` have no number of definitions, and the last two none of places heki could not tie. The JSON output has them as `matched_definitions`, `checked_sites`, `unresolved_sites` and `violations` ([A summary of the contracts](docs/contracts/governance.md#a-summary-of-the-contracts)).
- `pkg.sub.__init__` in the keys of `import-boundaries` names the package `pkg.sub` without the modules below it.
- `heki check --since REF --locked-config` (also `--config-from-base`) reads the settings as `REF` has them: the configuration with its `include` files, the baseline, the summary snapshot and the ignore files. A pull request that adds an `ignore`, sets `inline-suppressions = "allow"`, records its own finding in the baseline or adds a line to `.hekiignore` is checked as if it had not. A `REF` without a heki configuration is checked with the default settings. Without the option, a note says when the change edits these files ([A change that edits its own check](docs/adoption.md#a-change-that-edits-its-own-check)).
- `heki check --since REF --deny-wall-changes` fails when the change edits what checks the project: a contract of `REF` it edits or removes, any other setting, a baseline entry it adds or lets allow more, a pattern of an ignore file, or the summary snapshot. It also fails when a contract checks fewer places than at `REF` and more places cannot be tied to it, as when a type annotation goes. A contract the change adds passes, and so do baseline entries for what this contract alone finds. An entry for a violation that a contract of `REF` finds too fails the run. heki names each edit and does not judge whether it loosens a wall ([A change that edits its own check](docs/adoption.md#a-change-that-edits-its-own-check)).
- `heki check --since REF --update-baseline --record-contract <name>` records what the code of `REF` has under a contract the change edits, and refuses what the change adds.
- `heki recommend` and `heki init` propose two more import walls. One keeps private modules (`_name`) inside the package that owns them, and one keeps the program from importing its test package. Each is proposed only when no import crosses it. `heki init --contracts high` enables them, and at most three walls in all ([Import walls](docs/recommend.md#import-walls)).
- `unchecked-contracts` under `[tool.heki.lint]` (`"warning"`, `"error"` or `"ignore"`) says what a run does when `ignore` turns off a rule of a declared contract, and when `exclude` or an ignore file leaves out a file the analyzed files import. A run over the whole project also warns about an owner contract that judged no access, while the code has accesses of the same names on objects of unknown type. Without the key, these are warnings, and the files left out are a note. `"error"` fails the run, and `--watch` ends with the same exit code. `--diff` and `--update-baseline` print warnings and fail on none ([Contracts a run does not check](docs/contracts/governance.md#contracts-a-run-does-not-check)).
- `heki init` and `heki recommend` convert the contracts of import-linter to `import-boundaries`. They read `setup.cfg`, `.importlinter`, `pyproject.toml` or `importlinter.toml` at the project root, and convert `forbidden`, `protected`, `layers`, `independence` and `private_modules` contracts with their wildcards, and their ignored and allowed imports. `heki init --contracts high` enables those no import crosses, and writes the others commented out. The summary names the contracts that are not converted, such as `acyclic_siblings`, contract types of a plugin, and those with an entry `heki check` refuses. In the JSON of `heki recommend`, these walls have the `form` `converted`, and `other_tool` holds the file and what is not converted ([From import-linter](docs/contracts/migrating.md#from-import-linter)).
- `heki init` and `heki recommend` convert the modules of tach to `import-boundaries`. They read `tach.toml` or `[tool.tach]` in `pyproject.toml` at the project root, and write one table for each module with `depends_on`, `cannot_depend_on` or a layer, which names the modules it may not import. A module added later goes into the lists by hand. The summary names what stays with tach, such as `interfaces`, globs, several source roots, closed layers, and files with more than 300 modules ([From tach](docs/contracts/migrating.md#from-tach)).
- `rationale`, `owner` and `test-message` on every contract. `heki check` shows the first two once for each contract it reports, below the rules of the text output and in `contracts` of the JSON output, and `heki inspect --contracts` lists them. `test-message` is the help of the reports in test code, in place of the whole help ([Why, whom to ask, and what tests do](docs/contracts/index.md#why-whom-to-ask-and-what-tests-do)).
- `heki inspect --contracts --output-format json` has the `message` of each contract that sets one.
- Contracts know the class of an object that a call finds by its class: `session.get(Order, 1)`, `session.scalars(select(Order)).first()` and `session.query(Order)` of SQLAlchemy and SQLModel, `Order.objects.get(id=1)` of Django, and a function of the project declared `def load(cls: type[T], id: int) -> T`, also `-> T | None`, `-> list[T]`, and `def first(rows: list[T]) -> T`. A write to such an object outside the allowed code is `MUT201`. Before, it was `MUT205`, or no report when other classes have the name too.
- `return-type` in `[[tool.heki.ecosystem]]` can name an argument of the call: `return-type = "$model()"` gives an object of the class passed as `model`, and `return-type = "typing.Awaitable[$model()]"` gives it once the call is awaited ([Results named by an argument](docs/configuration.md#results-named-by-an-argument)).
- `with contextlib.closing(x) as y` gives `x`: contracts judge calls such as `y.commit()`, and with `--heuristic` heki reports a query in a loop and a blocking call on the event loop through it.
- Nine tokens in `forbid` of an `effect-boundaries` contract. `net`, `db`, `fs` and `subprocess` forbid what a call does, awaited or not and on whichever thread, where `blocking-net` only forbids holding the calling thread. `io` is the four with the waits and the output. `spawns` forbids starting a thread, a process or a background task, `global-state` changing state from before the call, and `unknown` calling a library function heki's catalog says nothing of. `pure` forbids all of this, the changes of parameters, and the reads of the environment, the clock and random values ([A pure core](docs/contracts/effects.md#a-pure-core)). What a coroutine, a generator or an unstarted thread does counts in the function that makes it ([What runs later](docs/contracts/effects.md#what-runs-later)).
- `effects` of a `[[tool.heki.ecosystem]]` entry takes `net`, `db`, `fs`, `subprocess` and `wait`. A blocking effect implies the one it is named after.
- The catalog says what more than 300 asynchronous library calls do (`httpx.AsyncClient.get`, `asyncpg.connect`, `asyncio.sleep`), and has rows for `socket`, `ssl`, `http.client`, `smtplib`, `asyncio` connections and streams, `aiofiles`, `aiosqlite`, and the `open` of `gzip`, `bz2` and `lzma`. It also has rows for the functions of the standard library that read or write files, print, start processes or wait (`configparser.ConfigParser.read`, `sys.stdout.write`, `os.popen`, `asyncio.Queue.get`). The default rules report what they did before.
- `heki recommend` (experimental) counts a library function handed to a worker (`asyncio.to_thread(jinja2.compile, x)`) among the calls the catalog says nothing of.
- `purity.evidence` of `heki inspect --output-format json` (experimental) has the call and the call chain to each reason of the verdict, and the text output prints them under the verdict. `starts` lists background tasks, with `party` `task`.

### Changed

- `{name}` as a whole segment of a contract's pattern was read as the text `name`. It stands for the packages at its place now, and `{name}` beside other text in a segment is a configuration error.
- The README shows a crossed boundary and a silenced type checker stopped by `heki check --since origin/main`, and starts with two ways to run heki: on what a pull request adds, or on the whole repository.
- Every annotation of `--output-format github` has the help after the message. Before, only that of a denied suppression comment had it.
- The summary `heki init` prints of a new baseline lists the reports of the rules first, and counts the suppression comments in a line of their own.
- The Agent Skill is less than half as long. The Stop hook of [Coding Agents](docs/coding-agents.md#a-stop-hook-for-claude-code) runs `heki check --since` with `--locked-config`, so settings an agent loosens in its own change do not count.
- `EFF101`, `EFF105`, `EFF102`, and `EFF103` follow a function through a project decorator that returns one wrapper calling it on every path to a return, and through `tenacity.retry`, `backoff.on_exception`, `backoff.on_predicate`, `stamina.retry` and `transaction.atomic`. An option such a library uses before it calls the function (`max_time=`, `before=`), and `retry=` of tenacity, is a literal or comes from the library itself. Such reports were heuristic and are now exact, so `heki check` can fail on them.
- Constructing a pydantic model, and `model_validate`, `model_validate_json`, `model_validate_strings`, `parse_obj`, and `parse_raw`, may run the validators of the model. Rules report what a validator does as heuristic, and contracts see it. For `call-owners` and `forbid-calls`, building the model is a call of its class and not of a validator. A snapshot (`MUT103`) may show new effects once.
- A class target of `call-owners` and `forbid-calls` matches a pydantic model built by `model_validate_json` or `model_validate_strings`, as it does one built by `model_construct`, `model_validate` of a dict, or `model_copy`.
- `EFF103` no longer reports by default a loop over the slices a project function cuts (`for batch in chunked(ids, 500)`), or over the lists it takes with `islice` until one is empty. It reports a loop over `itertools.batched(ids, 1)`, whose batches hold one item each.
- A bare `@computed_field` of pydantic makes a property of the function. Reading the attribute runs it, which rules report as heuristic.
- `OPT101`, `OPT102` and `DATA101` run by default, as warnings, and `heki check --fix` applies the rewrites of `OPT101` and `OPT102` without a selection. With `--since`, a new report of them fails the run. A baseline has no entry for their reports: run `heki baseline upgrade` once.
- The help of an `invalid-syntax` report says how to fix the file, and no longer suggests to exclude it. More than five such files are one line in text output, wherever they are.
- A run that reports nothing, in a project without heki settings, ends with a line that names `heki check --select ALL` beside `heki recommend`. When `--select` or `--extend-select` chooses the rules, the run also says how many heuristic reports it left out, in a project with heki settings and with a baseline too.
- `ALL` and a prefix do not warn about a missing summary snapshot for `MUT103`. The warning comes when the selection names the rule.
- `heki check` warns when the project root holds a second heki configuration that it does not read, such as a `[tool.heki]` table beside a `heki.toml`. The language server logs the same line. The exit code does not change, and `--config` turns the warning off.
- `heki check` says that it did not follow imports below a directory that is no source root when they are 1% of the project's own imports. Before, it said so only from 10 imports on.
- `heki check`, `heki recommend` and `heki init` say how many imports name the files below a source root by their path from the project root (`from src.store import load` for `src/store.py`), which heki does not follow. The line names the setting that makes heki follow them, `src = ["."]`, and what it does to the module names. None of the commands sets it.
- The help of a report of `allow-imports` says when the list names the package of the imported module alone, and what to write for the modules below it.
- `heki check --output-format json` holds a record for every notice that fails the run, such as an entry that names nothing with `unmatched-contract-entries = "error"`, or a stale entry with `baseline-exact`. Its `rule_code` is the name of the setting. Before, the array was empty and only stderr said why the run failed ([Output Formats](docs/output-formats.md)).
- The line at the end of a run without reports counts the contracts the run checked, and says how many declared ones it did not, or only in part: an owner contract with one of its two rules ignored.
- In a project that declares contracts, `heki check` names the project files that the analyzed files import and that `exclude` or an ignore file leaves out, since no contract is checked in them. It is a note, and says what brings a file back ([Which files are checked](docs/configuration.md#which-files-are-checked)).
- `heki check` warns about a defaults table (`[tool.heki.write-owners-defaults]`) that no contract takes a key from, and about an entry of an import or effect boundary whose first name is a misspelled module of the project (`forbid-imports = ["shpo.web.*"]` where `shop.web.*` names something). In `producers` such an entry is an error. Before, heki took the entry for a library ([Entries that match nothing](docs/contracts/governance.md#entries-that-match-nothing)).
- `heki check --update-baseline --record-contract <name>` records only the violations of a contract the baseline has no entry of. An entry that names no contract may be of any of its kind. Before, running it again recorded new violations of the contract too. It prints a `recorded:` line for each entry it adds.
- The note of `heki check --since REF --locked-config` names the contracts the change adds, which that run does not check.
- `heki recommend` proposes no contract on private names their own module owns, and counts the attributes and methods it leaves out (`private_left_out` in the JSON object). It learns no owner from docs, examples, benchmarks or scripts. A `read-owners` contract is no longer proposed: write one by hand ([Which contracts the block declares](docs/recommend.md#which-contracts-the-block-declares)).
- `heki init --contracts high` enables, with fewer than three import walls and converted contracts of import-linter that hold, one `write-owners` contract on the public attribute that one module writes and most modules read. It leaves a wall commented out when no import writes the names of its modules, with the `src` it may need, and writes only `effect-boundaries` tables of at most three scopes. The JSON object of `heki recommend` names the directory of such a wall (`unconfirmed`).
- `heki check` follows the imports of `import-boundaries` contracts that differ only in `importers`, `name` and `message` once for all of them, so a project with hundreds of contracts with `reach` is checked faster.
- The help of an ownership report calls the functions it lists examples (``allowed writers of `C.a`, as examples only: ...``), and says what to do when none of them means what the code means.

### Fixed

- A decorator is resolved like the callee of any other call, in the scope that holds the `def`. One whose name a second statement or the class body binds, or that stands beside a star import, or that comes from a project module named like the library, is no longer taken for the library's: no exact report goes through it. `@functools.wraps` without a call is not followed either. A name bound once to the call of a decorator (`audited = retry(times=1)`, then `@audited`) is read as that call, so an effect boundary names the class of the object a function under it reads.
- The commands `heki recommend` prints carry `--only-path`, `--only-private`, `--python`, `--discover-python` and `--no-discover-python` when the run has them. Before, `heki recommend --focus types --only-private` named a `--diff` command that also changed public functions.
- A wrong effect boundary (an unknown `forbid` token, an `allow-*` key without the `forbid` it is about) is a configuration error of every command that analyzes the project. Before, `heki inspect --contracts` showed it as a contract like any other.
- Many contracts that write the same or many globs in one key no longer stop heki with "are too many to match together": 160 layers with 160 `allow-imports` globs each, or 9,000 different globs in one list. Each distinct glob is compiled once.
- The help of a question `heki init` cannot ask without a terminal names a command with the options of the run. Before, following it lost them.
- `heki check --since REF` no longer stops at "No changed Python files" when the change only deletes or moves Python files, or edits only the configuration, an included file, the baseline or an ignore file.
- `heki check --since REF` reports a file that moves behind another contract of the same kind also when both contracts forbid the same. Before, the report of the first contract hid that of the second (#2588).
- `heki check --update-baseline` keeps an entry that a heuristic report matches when the run does not show the report. Before, the update removed the entry, and the next run with `--heuristic` reported the code as a regression. A run without `--update-baseline` no longer notes that such an entry can shrink.
- With a summary snapshot that holds no effect summaries, `heki check --fix` no longer removes a `# heki: ignore[MUT103]` comment as unused, and the baseline entries of `MUT103` stay as they are.
- `heki check`, `heki recommend` and `heki init` proposed a `src` key that heki does not accept for a directory whose path has a character of a glob (`app[0]/`). They now say why they propose none.
- With `unused-allowances`, a contract with `reach` counted an import pair of `exclude` as used when the imported module is a package of the importer, which no walk from the importer enters. Such a pair is now reported unless it hides a name the import may not take.
- `heki recommend` and `heki init` proposed a `src` that took modules out of the `importers`, `forbid-imports`, `exclude` or table entries of a contract. They now propose none that renames a module an entry can name. Set such a `src` by hand and compare `heki inspect --contracts` before and after ([Code heki cannot see into](docs/recommend.md#code-heki-cannot-see-into)).
- In a class table, `decorated-with` took the decorators of every file with the module's name, so one in a stub (`job.pyi`), or in a `job.py` beside `job/__init__.py`, marked the class that runs. Only the declarations of the module Python imports count now.
- The library a repository is named after got no `src` when it is in `lib/` and heki's catalog covers it. A directory that holds the project's own package is now a candidate without an import that names it.
- `heki check` and `heki recommend` left `from m import *` out of the imports that a missing source root hides. They now count it like any other import.
- A contract that names a library method (`targets = ["sqlite3.Connection.commit"]`) also covers an object opened on a known database: `sqlite3.connect(":memory:").commit()` and `sqlite3.connect("shop.db").commit()`. The same holds for `forbid-calls`, `invalidators` and `producers`, and for the other library classes the catalog knows by their state, such as an `httpx.Client` with a mock transport.
- `MUT201` and `MUT203` with `guarded-by` count the lock of the object that is written or read, also when it is not `self`: `with cache.lock: cache.entries.clear()`, through an alias, and in a private helper whose callers hold the lock of the object they hand it, until the helper releases it. A lock of another object does not count, nor does one read through a property that may give another object at each read, nor one of the same name in a class that `guarded-by` does not name.
- A setter that stores under its lock no longer loses the lock to the getter of the same property.
- An attribute `guarded-by` names counts as a lock when heki does not know its type (`self._lock = lock or threading.Lock()`, or a lock made in the class body).
- `heki inspect` (experimental) said `pure` for a function that awaits a call of an asynchronous client, opens a connection with `asyncio`, reads an environment variable or the clock, changes the working directory, or calls an abstract method no project class implements.

### Known problems

- `forbid = ["pure"]` and the `pure` verdict of `heki inspect` can miss what a function does through code no call shows: a special method that an operator, a conversion to text, a hash or `sorted` runs (#2628), and a function handed to a library call such as `re.sub` or `json.dumps(default=...)`, or to `default_factory` of a dataclass (#2629). Forbid the effect in a contract on the function that runs there.
- `EFF101` can report a coroutine that a decorator of the project runs in a thread with an event loop of its own: the call blocks only that loop. Such a report can be exact. Suppress it at the call with `# heki: ignore[EFF101]`. Where `inline-suppressions` denies new comments, as `heki init` sets it up for coding agents, also add `{ tools = ["heki"], codes = ["EFF101"], scopes = ["app.worker"] }` to its `allow` list, with the module of the call (#2578).
- heki does not follow an import that names a file below a detected source root by its path from the project root (`from src.store import load` for `src/store.py`). `heki check` says so when they are 1% of the project's own imports, and `heki recommend` for any number. Set `src = ["."]` if every import is written that way: heki then names the modules by that path, also in contracts and the baseline, and does not follow `import store` (#2579).
- The `src` key that `heki recommend` and `heki check` propose can take a correct report away when a file below the directory is also imported by its full path in a string or with `*`, or is named like a built-in module. Compare the reports before and after you add the key (#2589).

## [0.37.0] - 2026-12-23

### Breaking changes

- A contract rule and a default rule that report the same call or write each give their own report again. Since 0.31.0 the contract's report took the place of the default rule's: `EFF201` of `EFF101` and `EFF105` for a call the `async def` makes itself, and of their heuristic reports through helpers, `MUT202` of `MUT114`, and `MUT208` of the heuristic `MUT101` reports. Now `time.sleep(1)` in an `async def` under a boundary that forbids `sleep` has an exact `EFF101` report and a heuristic `EFF201` report in the JSON, SARIF, GitHub and `concise` output, the counts, the baseline and the language server. The `full` output prints reports at one place with the same call chain as one entry when one of them is of a contract: the first line of each with its own help under it, then the source line and the chain once. An `EFF201`, `MUT202` or `MUT208` report no longer becomes exact, or an error under `fail = false`, through a default rule's report. This ends exact `EFF201` reports of a call that the boundary allows, a failing `heki check --since` after removing `# heki: ignore[EFF201]` from an old finding under `fail = false`, and counts of `heki recommend` that differed from `heki check`. In a baseline written by 0.31.0 to 0.36.0, the default rule's report of such a call has no entry and fails the run as a new report, and the contract's entry can shrink. In test code the contract report keeps its own severity. Run `heki baseline upgrade` once after updating: it records the new reports in the group `heki-<version>` and keeps the group and the reason of the contract's entry (#1996).

### Changed

- On the corpus of 378 projects, the default output of 0.37.0 holds the same 578 reports as that of 0.36.0, and with every rule and `--heuristic` the same 16,983. None is added, removed or changed. The corpus has no contracts, so the entry under "Breaking changes" does not show there.
- `heki check --output-format github` says in a `warning` annotation titled `heki` that heki did not follow imports below a directory that is no source root, as the text output does. The exit code does not change (#2585).
- The line on imports heki did not follow says where the `src` key goes in a project without heki settings: in `heki.toml`, or under `[tool.heki]` in `pyproject.toml` (#2585).
- The `github` annotation of a suppression comment `lint.inline-suppressions` denies has the help after the message (#2585, #2586).

### Fixed

- `heki check` ended with a panic (exit code 101), and reported nothing for the whole project, on a function that calls a method of a variable, or enters it with `with`, when a nested function only declares that variable `nonlocal`, neither reading nor storing it. The same happened when a generator expression in a nested function binds that function's own variable of the same name with `:=`. Such a project is now checked (#2582).
- An `isinstance` test of many classes no longer makes an uncertain call look certain. With `x: Slow | Fast` and `if isinstance(x, (Slow, F1, F2, F3)): x.fetch()`, where `F1` to `F3` derive from `Fast`, heki kept `Slow` alone, because the classes that pass are more than it follows for one value, and `EFF101` said that `Slow.fetch` always runs. The value now keeps the classes it had before the test, so the report is heuristic, as it is with fewer tested classes. The same goes for `TypeGuard` and `TypeIs` functions (#2570).
- `heki check --since REF` no longer reports a suppression comment for other tools (`# type: ignore`, `# noqa: E501`) that the code had at `REF` when its line was indented, moved within the function, or edited beside the comment. A comment that silences heki (`# heki: ignore`, a bare `# noqa`, a `# noqa` that names a heki rule) is reported on every added and changed line as before, since an old one can hide a new heki report. The others are compared with the base as the findings are, by their text and with a count for each function (outside functions, for each class body and file), and the note on stderr counts the ones left out. Of `# noqa: BLE001  # nosec B110`, only `# nosec B110` is reported when the line had the first. One more comment of the same text in a function, a longer code list, a comment in another function, and one that now holds for the whole file or the lines below it are still new. A comment that replaces a removed one with the same text in the same function is no longer reported. The message of an `inline-suppression` report on a comment that holds for the lines below it (`# pylint: disable=...` on a line of its own, `# ruff: disable[...]`) says `on the lines below it` in place of `inline`, also without `--since`. A run that has only comments for other tools to compare now reads the base too, but analyzes only its changed files, which took 0.1 to 0.3 seconds on projects of 160,000 to 340,000 lines ([Continuous integration](docs/adoption.md#continuous-integration)) (#2581).
- The language server analyzes messages and edits in the order they arrive. While a longer analysis ran, an edit could be analyzed before a file that was opened earlier, and files edited at once, as by a rename across files, were analyzed in any order. An open file could then miss a report on a call into another file, or keep an old one, until the next save. An edit made during a longer analysis is now analyzed when no other edit of the file follows within 250 ms, where only the last edit was analyzed before, and a code action waits for the messages sent before it (#2524).
- The Stop hook of [Coding Agents](docs/coding-agents.md#a-stop-hook-for-claude-code) runs the pinned release with `uvx` when `heki` is not on the path, and says so when it finds neither. Before, it let every turn end without a check and without a message. It now runs `heki check --since origin/main`, as the workflow for pull requests does. With a baseline and a job that checks the whole project, its second line is `set -- check`. A run that cannot read the baseline now goes back to the agent. Copy the script again to get this (#2586).
- The workflow of [the whole setup](docs/coding-agents.md#the-whole-setup-end-to-end) passes on a pull request that adds nothing. Its last command reported every old suppression comment of the project, and the `heki.toml` of the page did not enable `MUT103`, so no effects were compared. Copy the workflow again, and add `extend-select = ["MUT103"]` under `[lint]` (#2586).

### Known problems

- `EFF101` can report a coroutine that a decorator of the project runs in a thread with an event loop of its own: the call blocks only that loop. Such a report can be exact. Suppress it at the call with `# heki: ignore[EFF101]` (#2578).
- heki does not follow an import that names a file below a detected source root by its path from the project root (`from src.store import load` for `src/store.py`), and does not say so. Set `src = ["."]` in such a project (#2579).
- `heki check --since REF` passes when a file moves, without a change, to a directory where another contract applies. A run on the whole project reports the crossing (#2588).
- The `src` key that `heki recommend` and `heki check` propose can take a correct report away when a file below the directory is also imported by its full path in a string or with `*`, or is named like a built-in module. Compare the reports before and after you add the key (#2589).

## [0.36.0] - 2026-12-23

### Breaking changes

- `DATA101`, `OPT101`, `OPT102`, and `OPT113` are opt-in rules rather than default rules. A run without a selection reports with eight rules (`EFF101`, `EFF102`, `EFF103`, `EFF109`, `EFF116`, `MUT110`, `MUT114`, `MUT119`), and `heki check --fix` without a selection applies no rewrite (the help of an `OPT101` or `OPT102` report heki can rewrite names `heki check --fix` with the rule selected). To keep the four, add `extend-select = ["OPT101", "OPT102", "OPT113", "DATA101"]` under `[tool.heki.lint]` (or pass `--extend-select OPT101,OPT102,OPT113,DATA101`). A prefix (`OPT`, `DATA`) or `ALL` does not select them, and a selected opt-in rule shows its heuristic reports too. In `heki rule --output-format json`, `auto_fix_default` of `OPT101` and `OPT102` stays `true`: it says that the safe rewrite pays off for every input, and `--fix` applies it once the rule is selected. A baseline's entries of these rules match no report while the rules do not run: `heki check` notes that each can shrink, and `heki baseline upgrade` removes them, so select the rules before the upgrade to keep the entries ([From heki 0.35 and earlier](docs/adoption.md#from-heki-035-and-earlier)) (#2510).
- `IMP107` (`public-api-removed`) is now an experimental, opt-in rule rather than a default rule. A committed `.heki-summary-snapshot.json` no longer runs `IMP107` during a plain `heki check`, and `--snapshot PATH` requires selecting `IMP107` or `MUT103` (or it exits with code 2). To keep checking public-interface removals, add `extend-select = ["IMP107"]` under `[tool.heki.lint]` (or pass `--select IMP107` / `--extend-select IMP107`); because `IMP107` is opt-in, selecting it shows both exact errors and heuristic warnings (only exact reports fail the run by default).
- When the heki configuration does not set `exclude`, heki adds the `exclude` and `extend-exclude` patterns of `[tool.ruff]` in `pyproject.toml` to the paths it leaves out, also in a project without heki configuration, so the files Ruff leaves out are no longer analyzed and their reports are gone. A Ruff pattern ending in `/` (`generated/`) leaves out the directory at the project root only, and `**/generated/` leaves it out at every depth. To analyze those files again, set `exclude` in the heki configuration: Ruff's patterns are then not read (#2502).
- In test code (`test_*.py`, `*_test.py`, `conftest.py` and `tests.py` files, files under `test/` or `tests/`, and the files the project's pytest settings name), every report of a default rule and of a file that does not parse or decode (`invalid-syntax`) is a `warning`, so `heki check` shows it and exits with 0 where it exited with 1. This changes `invalid-syntax`, `EFF109`, `MUT114` and `MUT119`, and `EFF101` where `relax-async-in-tests = false` shows it; the other default rules reported warnings already. To fail on them again, name them in `lint.fail` (`fail = ["invalid-syntax", "EFF101", "EFF109", "MUT114", "MUT119"]` under `[tool.heki.lint]`) or give them a severity (`severity = { invalid-syntax = "error" }`): both keys now take the name `invalid-syntax`. `fail-on = "warning"` fails on every warning ([Rule selection](docs/configuration.md#rule-selection-toolhekilint)). The reports of contracts, of opt-in rules and of suppression comments keep their severity, except that a report of a contract with `fail = false` that takes the place of a default rule's report in test code (`EFF201` for `EFF101`, `MUT202` for `MUT114`) is a `warning`, as that report is (#2527).
- `EFF101` no longer takes a store of a function's `__code__`, a class's `__bases__` or an instance's `__class__` (`recoded.__code__ = fast.__code__`, `Rebased.__bases__ = (Other,)`, `self.__class__ = Other` in a method) as a change of what a call runs, so a call through them that was a heuristic report is an exact one. A method that calls `setattr(self, "__class__", cls)` no longer hides the types of the instance's attributes either, so a blocking call through them, such as `self.client.get(...)` on an `httpx.Client`, is newly reported. Replacing code at run time is outside the model a report holds in (R1 in [What a report states](docs/precision.md#what-a-report-states)). Fix the call, or record the report with `heki baseline upgrade` once after updating; where the code relies on such a replacement, `# heki: ignore[EFF101]` on the line keeps the report out (#2500).
- `EFF101` reports a blocking call in an `async def` decorated with a `command` decorator (`@bot.command()`, `@app.command("/deploy")`), which it left out by the decorator's name. The opt-in `EFF105` reports the blocking filesystem calls of such a function too. Fix the call, or record the report with `heki baseline upgrade` once after updating (#2505, #1144).
- `EFF101` reports the blocking calls of more libraries: exact reports for calls such as `litellm.completion`, `huggingface_hub.HfApi.model_info`, `huggingface_hub.InferenceClient.chat_completion` and, on a value annotated `telegram.ext.Application`, `run_polling`, and heuristic ones for `huggingface_hub.hf_hub_download`, `invoke` of a langchain_core chat model or runnable and of a compiled langgraph graph, and `start` of an apscheduler `BlockingScheduler`. Their async counterparts (`litellm.acompletion`, `ainvoke`, `AsyncInferenceClient`, `telegram.Bot.send_message`) are not reported. Fix the call, or record the report with `heki baseline upgrade` once after updating (#2505).
- `EFF102` reports `opener.open(url)` in a loop over data where the opener comes from `urllib.request.build_opener()`, as it reports `urllib.request.urlopen(url)`. The help of both says to reuse one `http.client.HTTPSConnection` per host or the pooled client of an HTTP library the project uses, since `urllib` sends `Connection: close` and opens a connection per request even with one opener. Fix the loop, or record the report with `heki baseline upgrade` once after updating (#2505, #2229).
- `heki init` writes a `[lint]` table (`[tool.heki.lint]` in `pyproject.toml`) with `inline-suppressions = "report"`, also with `--no-recommend`, so `heki check` in a project it sets up reports each comment that silences heki (`# heki: ignore`, a bare `# noqa`, a `# noqa` that names a heki rule) as an `inline-suppression` error. When `heki init` writes a baseline, the comments already in the code go into it, and one more of them in a function fails the run. A comment above the line shows `inline-suppressions = { deny = "all" }`, which reports the comments of other tools (`# noqa: E501`, `# type: ignore`) too. Remove the line to leave the comments unreported in a run without `--since`, or write `inline-suppressions = "allow"` to leave them unreported in every run (#2496).
- `IMP201` (`import-boundary-violation`), the rule of `import-boundaries` contracts, has an exact tier and is no longer experimental ([Rule Precision](docs/precision.md)). A report is exact when the `import` or `from` statement stands at the top level of a module or function body, outside any `if` or `try` and before any `return`, and loads one file of the project ([IMP201](docs/rules/import-boundary-violation.md) lists the conditions). It shows `[error]` where it showed `[error, heuristic]`, and `"certainty": "exact"` in the JSON output. Every other report stays heuristic. The reports, their severities and the exit codes are the same as before. A baseline entry that recorded such a report as heuristic does not allow the exact one, so `heki check` with that baseline shows it again, and fails unless the contract sets `fail = false` and warnings pass: run `heki baseline upgrade` once after updating (#2534, #447).

### Added

- `heki check --since REF` analyzes the project as before and reports only what changed since the git ref `REF`: a finding on an added or changed line, in a function the change touches, or with a hop of its call chain on such a line (so a caller the change leaves alone is reported when a call below it changed), the `invalid-syntax` reports of changed files, and the findings of untracked Python files. Of those it leaves out the ones the code had already at the merge base of `REF` and `HEAD`, so a new line in a function with an old finding does not fail the run, and a note on stderr counts them in every output format. When the change has a finding to compare, heki analyzes the base too, in memory, which takes up to as long again, and matches the findings as a Ratchet baseline matches its entries. A file git shows as renamed keeps its findings, unless it moves out of test code: what was a warning there may be an error in its new place, so each finding on a line or in a function the change edits is new. A rename without an edit is not looked at. With a baseline configured, a finding is new only when neither has it. When git cannot read a file the analysis of the base needs, or a submodule with analyzed files or a symbolic link to a Python file changed, every finding of the change is reported and the note says why. A report of what an effect boundary cannot judge is kept when one of its sites is on such a line. It also reports the suppression comments on added and changed lines, whatever tool they are for (`# heki: ignore`, `# noqa`, `# type: ignore`) and also when only the code beside the comment changed, unless the configuration sets `lint.inline-suppressions` to `"allow"` or to a table of its own, such as `{ deny = ["heki"] }` for the comments that silence heki only. The line counting the heuristic reports not shown (`Not shown: N heuristic report(s)`) counts those of the change, says that `--heuristic` lists the ones `REF` did not have, and goes to stderr in every output format. With no changed Python file and no contract declared, it skips the analysis and exits with code 0, with a line that says so in the text outputs. Outside a git repository, with a ref git does not know, or with a Python file among the paths, it exits with code 2 (#2502, #2523).
- A text run of `heki check` without a `src` setting says in one line on stderr when at least 10 absolute imports, and at least 1% of the project's own, name files below a directory that is no source root, since heki does not follow them: "4800 import(s) name files below `backend`, which is no source root, so heki did not follow them: set `src = ["backend"]`". When `heki recommend` keeps such a directory out of `src`, the line gives its reason in place of the key. On a first run it takes the place of the line that points to `heki recommend`. The JSON, SARIF and GitHub outputs, the reports and the exit code stay the same (#2525, #2508).
- The repository is a GitHub Action: `uses: koxudaxi/heki@v0.36.0` installs heki with `uv` and runs `heki check`, with `--since` set to the base commit on a pull request. It runs the heki release its tag names unless `version` gives another, and takes `since`, `args`, `paths` (directories where `--since` runs, as it does on a pull request unless `since` is `none`) and `working-directory` (#2502, #2515, #2509).
- Each entry of the `--report-suppressed` file has `key`, the baseline key it stands for (`path`, `qualname`, `rule_code` and `target`), and `sites`, the number of sites the hidden report counts under that key, so a suppressed report whose sites grow shows it. `file`, `line` and the other fields stay (#2493, #1098).
- With `--heuristic`, the full text output says why a report is heuristic where heki keeps the reason: a line `= why heuristic: ...` names the premises of the rule's claim that heki could not establish (`= why heuristic: Waits (conditional wait)`). A heuristic report without such a record, an exact report, the `concise` output and the JSON output have no such line (#2505).
- `heki recommend` (experimental) proposes import walls, `import-boundaries` contracts drawn from the packages, the file names, and the imports of the project, at most one of each form: a package only the modules at the top import (in `app`, only `app.main` may import `app.api.*`), a file role that never imports the roles importing it (`app.*.repository` never imports `app.*.service`), and a package the rest builds on that imports at most two other places. It shows a wall that imports in at most three files cross with those imports and how to remove them, and says what it looked for when there is none. The JSON object holds them in `import_walls` (#2535, #2507).
- `EFF101` knows calls of `watchfiles` and `model2vec`. With `--heuristic`, it reports a loop over `watchfiles.watch(...)` and a call of `watchfiles.run_process(...)` in an `async def`, which wait for file changes on the thread of the event loop, and a call of `model2vec.StaticModel.from_pretrained(...)`, which downloads the model unless a folder has the name. `watchfiles.awatch` and `watchfiles.arun_process` wait on a worker thread and are not reported (#2548).
- The JSON output of `heki check` has `end_line` and `end_column` beside `line` and `column`, in a report and in each entry of `related`: the position after the last byte of `span`. A contract report has `contracts`, the `kind` and `name` of each contract it is of, which only the messages of `contract_locations` named. SARIF regions of reports and their call chains have `endLine` and `endColumn`. `heki check --watch --output-format json` prints the array of each check, or the error that keeps it from starting, on one line, where it printed them indented. [Reading heki from a program](docs/output-formats.md#reading-heki-from-a-program) says how an editor or a bot reads the output (#2552).

### Changed

- On the corpus of 378 projects, the default output of 0.36.0 holds 578 reports where 0.35.0 held 522, all exact: 77 added, 21 removed and 96 changed. The added ones are 75 `EFF103`, which are warnings, and 2 `EFF101` (#2536, #2505). Each was read by hand, and what the message says holds. In 20 of the `EFF103` ones the loop runs a small number of times that does not grow with the data, so a fix saves little. The removed ones are 11 `OPT113`, 6 `DATA101` and 4 `OPT101`, which are opt-in now (#2510). The 96 changed ones are in test code and are warnings now (#2527). With every rule, the exact reports go from 2,569 to 2,680 and the heuristic reports from 15,685 to 14,303: 230 added, 1,501 removed and 252 changed, of which 93 became exact and none became heuristic. For 1,447 of the removed ones, `EFF102` and `EFF103` reports, another report now stands with their number (#2536).
- `heki init --contracts high` (experimental) enables the import walls `heki recommend` proposes that no import crosses, at most three, where it enabled the ownership contracts and up to three `effect-boundaries` contracts that `heki recommend` marked ready. `--contracts all` enables them beside the ready ownership contracts. `heki init` writes `effect-boundaries` candidates commented out, whatever `--contracts` says (#2535, #2507).
- `EFF103` reports a loop as exact whatever it steps through, when every iteration that completes sends a database statement: an attribute of `self`, a value heki does not follow, or the result of a call it does not know, where such a report was heuristic and hidden. The message then says "every iteration" and names the call every iteration makes. The reports are warnings, so the exit code stays the same unless the configuration lets warnings or `EFF103` fail the run. Without `--heuristic`, `while` loops, loops over batches (`range` with a step, `itertools.batched`), loops the code runs a fixed number of times (now also over an enumeration), and statements of `sqlite3` and `duckdb` over such items stay hidden. Fix the loop, or record the reports with `heki baseline upgrade` once after updating (#2536, #2518).
- When more than ten `EFF102` or `EFF103` reports of one certainty and severity reach one API in the same helper, output shows the first with the number of the others, as it does for `EFF101`: ``(+11 more calls in loops that reach `sqlite3.connect` in the same function)``. Each loop is still suppressed on its own and counts as a site of its baseline entry, `--since` and `--touched` show a loop they select whichever report the whole run shows, and the language server groups the loops of one file. Loops that each make their own client or send their own query are not grouped, and neither are exact reports whose helper calls one of several APIs. The counts of the summary line and of `heki recommend` take such a group once, and the JSON, SARIF and GitHub outputs hold its first report only (#2536, #2518).
- `heki recommend` no longer suggests a rule whose published measurement is right about the code in under 70% of its reports (`EFF112`, `EFF114`, `EFF117`, `MUT111`, `MUT112`): the rule has no row under "Rules to turn on", the `--extend-select` command and the takeaways do not name it or count its reports, and `--all` names it on a line of its own. The JSON output keeps the rule's entry, with the reason. "Why some reports are heuristic" and `open_premises` of the JSON output leave out the reports of such a rule too (#2510, #2513).
- In the `full` and `concise` output, more than five files of one severity that cannot be parsed or decoded give one line on stderr, with their number and the first three of them, in place of an `invalid-syntax` report each. The line says so when they fail the run, and in the `full` output the list of rule pages after it names `invalid-syntax`. `--show-parse-errors` lists each one, the JSON, SARIF and GitHub outputs keep every report, and the exit code stays the same (#2502, #2523).
- `heki check` with paths or `--touched` counts, in the warning that the walks of an `import-boundaries` contract reached their budget, only the importers among the checked files, and gives no warning when none of them is left unjudged. A run over the whole project, or with a baseline, keeps the count of the whole project. The GitHub output carries the same text (#2499, #1970).
- The language server logs that warning after an edit that makes a contract reach its budget, and again when its text changes, where it logged it only when a folder loaded (#2499, #1970).
- The help of `EFF103` fits the statement the loop sends: where the loop itself runs an `INSERT`, `UPDATE` or `DELETE` per item, it names one `executemany` or one bulk statement; for a call whose arguments do not depend on the item, it says to run the query once before the loop; otherwise it keeps the advice to fetch only the keys the loop asks for in batches (#2505, #2228).
- For a `write-owners` contract, `MUT201` takes an object made by calling its class by name (`r = Rack()`) as new also where only a subclass of the class defines `__getattr__`, `__getattribute__` or a property, so writes to it are no longer reported unless the contract sets `fresh-objects = "report"`. An object made through a name a star import may rebind, through `cls()`, or passed as a parameter is still not new (#2492).
- `MUT201` follows a method call on an instance of a class whose `__bases__` the code assigns, so a `write-owners` contract reports a write through it (`holder.get().total = 1`) that 0.35.0 did not report (#2500).
- `MUT201` reports a write in `__init__` through a chain of private helpers that may write many different combinations of the objects passed to it, where `__init__` passes another instance of the class beside `self`. It took such a write for one of `self` and did not report it (#2501).
- A class whose attribute 1,200 subclasses each set to a `queue.Queue` sized by a parameter, with 1,200 async methods putting into it, takes 0.9 s of user time on one thread instead of 41 s (#2492, #2313). Under a `write-owners` contract, a chain of private helpers that each pass on a choice of two objects takes 0.01 s of user time at 12 levels and 0.02 s at 15, where 0.35.0 took 0.09 s and 4.7 s (#2501, #288).
- `heki init` and `heki recommend` analyze the project fewer times and print the same as before. `heki init` takes the baseline from the analysis the advice starts from, and the runs that judge the contract candidates share the summaries of the functions. On Django without a cache, `heki init --contracts high` runs about half as many instructions as before, and `heki recommend` about 16 % fewer. With `HEKI_TIMING=1`, both commands print the time of each phase, as `heki check` does (#2532).
- A `heki check` without a cache runs 29 to 36 % fewer instructions than before this change, measured with one thread on four projects of 1,610 to 6,208 files, and its peak memory stays within 1 %. Types are inferred again only for the functions whose types a check reads, and a pass over a loop types again only the values whose operands changed. The reports are the same (#2537).
- The cache format version is 19, so the first run after the upgrade analyzes again (#2492, #2499, #2500, #2501, #2505, #2525, #2533).
- `IMP107` (experimental) no longer leaves out a removed name because a function that is handed the module stores a name on it (`export(sys.modules[__name__], "fetch")`, where `export` calls `setattr(module, name, value)`), nor a removed member because a method, or a function given a list of classes, does so on the class. Such stores are outside the model of R1 ([What a report states](docs/precision.md#what-a-report-states)). A store that names the module or class itself (`pkg.fetch = f`, `setattr(pkg, name, f)`) still leaves it out. After moving a public name to such a function, run `heki snapshot --write` (#2564).
- `EFF101`, `EFF103` and `EFF105` no longer keep a report heuristic because code replaces a part of a library client that the reported call uses (`client.send = cached` before `client.get(url)`), which is outside the model of R1. A replacement of the called method itself counts as before. A transport or an adapter given to the constructor or to `mount` counts as before (#2565).
- `EFF101`, `EFF102`, `EFF103` and `EFF105` no longer keep a report heuristic because a mock patch of another name is in force at the call (`with patch("pkg.notify"):` around `fetch()`). A patch of the project function that is called (`with patch("pkg.fetch"):` around `fetch()`) counts as before. A patch of a library name does not: `time.sleep(1)` inside `with patch("time.sleep"):` is an exact report now. Almost all such code is test code, where `EFF101` runs only with `lint.relax-async-in-tests = false`, `EFF102` and `EFF103` only with `lint.relax-slowdown-in-tests = false`, and `EFF105` only with both (#2566).

### Fixed

- `EFF102` and `EFF103` no longer report a loop that calls a function without parameters under a bounded `functools.lru_cache` (`@lru_cache`, `@lru_cache()` or `@lru_cache(maxsize=1)` on `def client(): return httpx.Client()`). Such a function has one key, which the cache never evicts, so it runs once, as it does under `functools.cache`. The report stays for `maxsize=0`, for a size heki cannot read, for a function with a parameter, and where the loop itself calls `cache_clear()` (#2551, #1247).
- `MUT205` reports a `setattr` or `delattr` under a name computed at run time on the class object of a target class (`setattr(Parser, name, value)`, `setattr(cls, name, value)` in a class method, a parameter annotated `type[Parser]`, `type(parser)`), as it reports one on an instance. An `effect-boundaries` contract with `unresolved = "report"` reports it under `EFF201`, and any boundary that forbids `Parser.mode` reports a call that passes `"mode"` to a helper outside the boundary that writes on the class, where the helper names the class (`setattr(Parser, name, value)`) or its parameter is annotated `type[Parser]`. The `EFF201` message of a write under a computed name says ``on `pkg.parser.Parser` `` for the class and for its instances, where it said `on an instance of` it (#2562, #2317).
- The `effect-boundaries` candidate `heki recommend` and `heki init` write for a package that holds tests no longer names a package whose `__init__.py` holds no code, or a folder without one, which `heki check` reported as entries that match nothing (#2535, #2507).
- On a save, on the close of a file with unsaved changes and on a change of watched files, the language server applies the edits of open files that still wait for their debounce delay. A caller saved while the edit of its callee waits no longer keeps a stale `EFF101` until it is saved again (#2491, #2309).
- `heki recommend` (experimental) and `heki init` no longer stop with exit code 2 when a contract they would propose has an entry the project reads two ways, as a module and as a name its package binds. They leave such a candidate out (#2494, #2226).
- `heki check --update-baseline --accept-moves` searches for a pairing in which each finding takes its sites from entries of one group that lost them, so it accepts an update such as an entry of two sites moving to one function and an entry of one site moving to another. It paired them in key order and could refuse such an update (#2493, #2242).
- The help of an `inline-suppression` report of a comment that silences heki says to fix what heki reports or to ask a maintainer to allow the comment in `lint.inline-suppressions`, where it said to remove the comment and run `heki check --update-baseline` (#2493, #2241).
- A configuration file outside the project given to `--config` by an absolute path is shown with one leading slash in the warnings about its entries, where it was `//home/...` (#2495, #2224).
- An error inside a selector table or a target table (`{ modules = [...], exclude = [...] }`) points at the entry: an invalid glob and an invalid target in an `exclude` give its file, line and column, and an entry written in a removed form inside `exclude` gives its file and line. Such errors had the line of the table or no location (#2495, #1993, #1988).
- The help for an `effect-boundaries` `scopes` entry written in the removed form `*:Store` says that the new form also checks the class body when `Store` is a class, and which `exclude` leaves the body out (#2495, #1986).
- `EFF103` no longer reports a DDL statement (`CREATE`, `ALTER`, `DROP`) that a loop passes to a project function that runs it, while a query passed the same way is still reported (#2505, #2227).
- An unknown `forbid` token of an effect boundary, also in `effect-boundaries-defaults`, is a configuration error (exit code 2) whatever rules run, where a run without the effect rules (`--select OPT101`) passed (#2505, #1992).
- An effect boundary follows a function without a return annotation that returns an attribute of a module-level object (`return _DB.conn`, where `__init__` binds `self.conn = sqlite3.connect(url)`), so `EFF201` reports the database call through it (#2505, #2221).
- A `call-owners` target that names a `classmethod` or `staticmethod` a class inherits (`m.Child.build`) matches the calls of it for `MUT204`, where it named nothing and failed the run (#2505, #2246).
- `reads-environment-variables` covers `os.path.expandvars`, `os.path.expanduser`, `pathlib.Path.home`, `Path.expanduser` and `shutil.which`, so an effect boundary forbidding it reports them under `EFF201` (#2505, #1972).
- `MUT114` no longer reports a change of what a `functools.cache` or `functools.lru_cache` function returns when that function is a registry: on every path it returns a new empty container, made from none of its arguments, and it only returns it (`@cache def handlers(event) -> list: return []`, then `handlers("saved").append(notify)`). Such a change was reported, as an error where it is exact. An empty container is `[]`, `{}`, a call without arguments of `list`, `dict`, `set`, `collections.deque`, `collections.OrderedDict` or `collections.Counter`, or a `defaultdict` given at most its factory. A container the function computes, fills or writes with items (`name.split(",")`, `return [1, 2]`) is still reported, and so is one a `readonly-returns` contract protects (#2533, #1991).
- `EFF101` no longer reports `Popen.wait()` on a child process known to have exited: under `if p.poll() is not None:` or `if p.returncode is not None:`, after `if p.poll() is None: return` or a `while p.poll() is None:` loop, and through a name (`code = p.poll()`). The call returns the stored exit code at once. A `wait()` that a path without such a test reaches, and `communicate()`, are still reported (#2503).
- The value of `parser.parse_args()` has the type `argparse.Namespace`, so a write or a read on it is no longer reported as `MUT205` or `MUT206` where an owner contract names an attribute of the same name (`args.debug = True` beside a target `Config.debug`). The same holds for a call of another library method that leaves out a required keyword of an overload, such as `config.getint("db", "port")` without `fallback`. The report stays for `parse_args(namespace=...)`, and in a function that takes the parsed arguments without an annotation where the target's class derives from `argparse.Namespace` (#2531, #2245).
- `decorated-with` in a function table reads each definition of a name defined more than once, such as a function with one definition in each branch of an `if` or a `try`. An allowed list (`allowed-*`, `allow-calls`), `invalidators` and the `exclude` of an effect boundary select the name when every definition carries a listed decorator, where one was enough beside a definition with another decorator, so a write of that definition is newly reported. `forbidden-*`, `scopes` and `targets` select it when one definition carries a listed decorator, where a definition without any decorator beside it kept the name out. A table inside the `exclude` of a table is read the opposite way to the table it is in, except in `ends-at`. An effect boundary that newly selects such a name reports it at the name, where it reported a caller in the boundary before: `heki baseline upgrade` records the report at its new place (#2549, #2020).
- `EFF101` no longer reports a blocking call in a function that an offloading decorator such as `asgiref.sync.sync_to_async` runs on another thread when the function has `typing.overload` signatures (#2549, #2020).
- A call that changes several shared arguments is reported once for each function they come from. An argument stored in a `functools.partial` object before the call has no report. In `localize(defaults(lang), settings(lang))`, where `localize` changes both parameters, heki reported the first one only: `MUT114` for the cached `defaults`, and no `MUT202` for `settings`, a producer of a `readonly-returns` contract. With the arguments swapped, the `MUT114` report was missing. An argument is also judged by the parameter it binds where the call goes through a `functools.partial` object or unpacks arguments: `partial(localize, {})(settings(lang))` changes the second parameter, and in `localize(defaults(lang), *settings(lang))` heki cannot tell which parameters the unpacked items bind, so it reports nothing for them. `MUT202`, `MUT114`, `MUT115`, `MUT112` and `DATA101` judged such an argument by its place in the call, which gave false reports (#2550, #2056).
- `EFF109` no longer reports a lock as still held after the code hands it to a function, a context manager or a task that releases its parameter (`with unlocked(_LOCK):`, `give(self._lock)`), also when the parameter has no annotation. These reports were exact and failed the run. After a call that releases a lock heki cannot name, `EFF109` reports none of the locks held before the call. A module that starts a task, or a thread running one of its own functions, that releases a lock it is handed gets no `EFF109` report (#2553, #2542).

### Documentation

- Rule Precision states the model exact claims hold in as R1 ([What a report states](docs/precision.md#what-a-report-states)): module bindings, imports, classes and methods are as the source declares them, which is what the type checkers assume. Code that replaces them at run time (`setattr` on a class or module, `sys.modules`, `__bases__`, `__class__`, `__code__`, a subclass made with `type()`) is outside it. The contract rules still report writes through `setattr`, `delattr` and `__dict__` on what a contract guards (#2490).

## [0.35.0] - 2026-12-21

### Changed

- On the corpus of 378 projects, the default output of 0.35.0 holds the same 522 reports as 0.34.0, all exact. With every rule, the exact reports go from 2,580 to 2,569 and the heuristic reports from 15,720 to 15,685: 1 added, 47 removed and 11 changed. No report became exact. The 11 changed reports, 7 `EFF105`, 3 `MUT101` and 1 `MUT111`, turn heuristic in projects where a subclass made by a call, or one stated in a function, may override the method the call runs (#2444). For the same reason 42 heuristic `EFF114` reports of a recursion through such a method are gone, and 1 heuristic `MUT115` report is added, which is false: the copy it names replaces the dict it was made from (#2468). 3 heuristic `MUT112` reports and 1 `EFF114` report are gone where code stores methods on a class under names it computes or loops over (#2318), and 1 false `OPT110` report of a list that only `set(...).difference(...)` reads is gone (#2425).
- A `heki check` without a cache runs 9 to 26 % fewer instructions than with 0.34.0, measured with one thread on five projects and on one of them with its contracts, and takes up to 3 % more memory. A function that makes 8,000 comprehensions takes 16 billion instructions instead of 134: the work for each comprehension or generator expression no longer grows with the size of the function making it (#2418).
- `MUT204` and the `forbid-calls` of `EFF201` judge a call through a value typed with a project `Protocol`, or a union of them, by the protocol's declaration also when no class implements the protocol, or a class implements only a part of it: a method, a static or class method, a property, a special method an operation runs (`len(c)`), a method a library function is handed to call, and, with `references`, a method handed on. Such a call gave no report, so a contract can report calls that 0.34.0 did not report. `type(c)._m()` of such a protocol is reported by `MUT204` instead of `MUT207` where the target names the declaration. What the call does stays unknown, so an effect boundary with `unresolved = "report"` also reports it as a call heki cannot resolve (#2411).

### Fixed

- `EFF101` no longer makes an exact claim for a request of a library client (`requests.Session`, `httpx.Client`) where project code replaces what the client runs in a way heki did not follow, and reports it as heuristic: a store through an object of another module (`shared.session.request = f`, `shared.session.mount("https://", OfflineAdapter())`), through a helper that gets the client or its class (`cls.__init__ = f`, `type(client).__init__ = f`), or through a parameter annotated with another class, an object stored with `__get__` but no `__call__`, and a value that is no callable stored under a name the client reads (`session.adapters = {...}`, also `|=`, `transport._pool = ReplayPool()`) through a receiver without a project class, a loop variable or `object.__setattr__`. The same holds for a call of what a `with` statement binds where code replaces `__enter__` of the class. Such a store in a helper that no call hands the client or its class, a store on another class, data stored on the client (`session.verify = False`) and a store in a test module keep the reports of production code exact (#2316, #2318).
- The same holds after code changes the container a client keeps its adapters or transports in (`session.adapters["https://"] = OfflineAdapter()`, `client._mounts.clear()`, `clear = session.adapters.clear`) or hands it to other code (`fill(session.adapters)`), and after code replaces a method the constructor of `httpx.Client` calls to make a transport (`httpx.Client._init_transport = local`). The container counts for the class it is changed on, and a change a mixin makes on its `self` (`self.adapters["https://"] = Offline()`) counts for each project class deriving from the mixin and the session class, in either base order. A plain library adapter mounted on a session and reads of the container leave the report exact. For an inherited library method on an instance of a project subclass, it holds after code stores an attribute on such an instance under a name heki cannot read (`setattr(client, name, value)`, `vars(client)[name] = value`, `client.__dict__.update(values)`), also over the methods the instance has (`for name, method in inspect.getmembers(client, inspect.ismethod): setattr(client, name, wrap(method))`), and the calls on a plain library object are heuristic then too. A class that stores under computed names on its own `self` (`setattr(self, name, value)` in its `__init__`) keeps its reports. A store under a name whose constant text (`f"meta_{name}"`), or a test before the store (`if name.startswith("on_"):`), fits no method the client runs leaves the report exact, also on a plain library object, where 0.34.0 gave a heuristic one (#2318).
- `EFF101` is exact again, as in 0.33.0, where a store cannot reach the object of the call: a store through an instance of a library class that heki knows is no base of the object's class (`ns.client = Local()` on a `SimpleNamespace`, `args.send = hook` on an `argparse.Namespace`), one that only a subclass's `__init__` makes where the function constructs the object by its class name and hands it to no other code, a store of `__init__` or another special method on an instance, and `self.__dict__.update(a if test else b)` with two dict displays that do not name the attribute. An effect contract also sees again the method a helper calls on its parameter, which such a store hid (#2404).
- `EFF101` makes no exact claim for `Worker().run()` where calling `Worker` may give an object of another class through its metaclass: a method of the metaclass stores `__new__` on the class (`cls.__new__ = make` in its `__init__`), or `__call__` is bound on the metaclass, or on one above it that the call may reach through `super().__call__(...)`, after the class body. The same holds where an instance of a class whose `__new__` is bound after its body is stored over a property. A metaclass that registers its classes, passes the call on or keeps one instance of each class leaves the report exact (#2402).
- `EFF101` and the other rules that follow a call no longer report as certain what is read out of a table that other code may change, also code that has the table by a star import: a module table handed to code that may change it (`put(HANDLERS)`, `return HANDLERS`, `self.handlers = HANDLERS`, `ALL = [HANDLERS]`) (#2434), a table changed through a second name of it (`HANDLERS = _d = {...}`, then `reg._d["run"] = fast` in another module, or `h = HANDLERS` in a function) or through a name that may hold it or another object (`h = HANDLERS or {}`) (#2423, #2438), a table an attribute holds that another module changes or hands on (`reg.hub.handlers["run"] = f`, `put(reg.hub.handlers)`), or that the module of the class hands out (`return self.handlers`, `View(hub.handlers)`) (#2435, #2438), and a table inside a table, also two or more levels down (`TABLE["a"]["run"] = f`) (#2436). Saving a method that changes a table (`put = HANDLERS.update`) hands the table on, and saving one that gives its items (`lookup = reg.groups.get`), or a `MappingProxyType` of the table, hands on the containers inside it. Uses that only read the table (`len`, `in`, iteration), a copy (`dict(_d)`), a tuple, a `MappingProxyType` handed out in place of the table, and items whose class an annotation names (`dict[str, Job]`) keep the report exact.
- `MUT119`, `OPT112` and `EFF106` reported nothing where heki has one candidate for an object, such as a property of a class with a `__getattribute__`. They now give a heuristic report, and `OPT111` says when such a candidate's instances cannot go into a `set` (#2434).
- `EFF101` makes no exact claim for a call that finds its method past a base class, or on an annotated value, where the code reads the class through an import name that may hold another object by then: one the module binds again on one path (`if fast: backend = import_module("pkg.fast")`, then `class Client(backend.Backend)`, also under `super()`), one a function the module runs before the class statement binds again (`global backend`), or one a helper stores through its parameter (#2312).
- The same holds for a class read off a submodule that other code replaces on its package (`pkg.model = remote`), as `pkg.model.Backend` or, after `from pkg import model`, as `model.Backend`: a base, and a parameter, a local, a result, an attribute, an item, a module variable or a class object annotated with it (`def make() -> pkg.model.Backend`), also through a type alias (`Transport: TypeAlias = Backend`), a stored instance (`self.client = pkg.model.Backend()`) and a module alias (`Kind = pkg.model.Backend`). A base read that way is one candidate also in a module that has `from pkg.model import Backend`. A class read by the name `from pkg.model import Backend` binds keeps its exact report, also for a nested class and for a base imported in the function that states the class, and so do a method the class defines itself and a name that every path binds to the same module (#2312, #2445).
- `EFF101` and `MUT114` no longer make an exact claim where a subclass made by a call (`type("Fake", (Quiet, Client), {})`, `types.new_class`, a metaclass called by its name), or one stated in a function with a parameter as its base, overrides the method. The report is heuristic where the receiver may be an instance of that subclass. A call on an object the class itself constructs (`Client().fetch()`) and a subclass only a test module makes keep the exact report (#2444).
- `MUT114` and `EFF101` make no exact claim in a method that code takes off its class for another object in a way heki did not follow: through a local name (`export = Store.export; export(self)`), a receiver of another class (`Store.export(live)`), `functools.partial`, `types.MethodType` or the method's own `__get__` (`Store.export.__get__(live)`), a conditional or unpacked binding in a class body, a second name a class body gives it (`export_data = export`, or `dump = Store.export` in a subclass, also in another module), a private name (`Store._Store__export`), a computed one (`setattr(Live, name, getattr(Store, name))`, `vars(Store)[name]`), or the namespace of a class a call makes (`type("T", (Live,), {"export": Store.export})`, `types.new_class`). The same holds where another class reaches the method through a borrowed override (`export = Sub.export` in `class Live:`, where `Sub.export` calls `Store.export(self)`, through any number of such methods), and where it borrows an inherited method off a subclass that overrides it on some paths only (`if sys.platform == "win32":`, `if TYPE_CHECKING:`). A receiver heki knows to be an instance of the class, and a class `type()` makes deriving from the method's class, keep the report exact (#2321, #2437, #2439, #2440, #2443).
- `EFF109` no longer reports a lock taken again as waiting forever where another thread gives it back through a method that releases it without taking it, also when another class binds that method (`poll = Poller.poll`) (#2321).
- `EFF102`, `EFF103`, `OPT112` and `OPT113` over a slice that ends at `min(n, C)` with `C` from 0 to 16 (`dates[:min(cards, 3)]`, `rows[0:min(n, LIMIT)]`) report as heuristic where the code does not show `n` to be 0 or more, instead of exact: a negative end counts from the end of the list, so the loop is not bounded by `C`. A test of `n`, `max(0, n)` or `len(...)` as the other operand still leaves the loop unreported, and `min(n, 17)`, `rows[:n]`, `rows[min(n, 3):]` and `rows[::min(n, 3)]` keep their exact report (#2463).
- A store on a field of a class that takes it again is reported by `write-owners`, `effect-boundaries` and the other rules reading writes, as before 0.34.0: a `NamedTuple` field that a subclass, or a class named before the tuple, binds to a value in its body (`value = 0`), and a field of a frozen pydantic model whose `model_config` the code changes in a way that may undo `frozen` (`Settings.model_config["frozen"] = False`, `update`, `pop`, through an alias or a project function), keeps in a container or an attribute, or replaces in a loop over models. A tuple field of such a model also loses the length `Field(max_length=...)` checks, so a loop over it gives a heuristic size report (#2403).
- A store the class refuses is no write for two more shapes: a pydantic field declared `Field(frozen=True)` (as the value or in `Annotated[..., Field(frozen=True)]`) in a model that is not frozen, where every path through the class body runs the annotation and no other statement of the body binds or deletes the field (an inherited field is read from the first base that has it, as pydantic does), and a field of a class deriving from `namedtuple("Point", "x y")` with the names written out. A `frozen` heki cannot read (a variable, a `**` mapping, an alias of the annotation, a field made by a helper) and a class with its own `__setattr__` stay writes (#446).
- `MUT201` reports a store through a class whose base is read through an import name the module may bind again (`class Row(base.Base)` after `if fast: base = import_module("other")`) also where the known base refuses it, as a frozen dataclass or the two shapes above do, since the class may derive from another base. A value typed as the refusing class itself still refuses it (#2457).
- `MUT204` and the other rules that resolve a method through its class no longer report a method that the module replaces after the class body when the name is stored more than once, when a library call with constant arguments (`print("dry run")`) comes before the store, or when the stored value is `staticmethod(f)`, or a `classmethod` or lambda whose call runs no code. A name the module stores on a class through a loop variable, `type(obj)` or `setattr` over several names (`for cls in (A, B): cls.commit = cls.flush`) counts as a later store that may bind the method again: `MUT204` reports a call of `commit` as one of `flush`, and `EFF101` makes no exact claim from the store before it (#2319).
- A write under a name built at run time (`setattr(obj, f"visit_{op}", v)`, `delattr(obj, "visit_" + op)`, `obj.__dict__[f"visit_{op}"] = v`, `patch.object(Parser, f"visit_{op}", v)`) is one heki cannot judge only for the targets whose name may start and end with the constant text of the name. `MUT205`, and `EFF201` with `unresolved = "report"`, no longer report it for a target such as `Parser.results`, and still do for a name that fits (`f"res{kind}"`) or has no constant text at its ends (#2433).
- A name a loop takes from the functions an object has and writes back on that object (`for name, f in inspect.getmembers(cls, inspect.isfunction): setattr(cls, name, wrap(f))`, also with `ismethod` or `isbuiltin`) is a write heki cannot judge only for the targets that may hold a function. `MUT205`, and `EFF201` with `unresolved = "report"`, no longer report it for an attribute declared `list[str]`, and still do for one without an annotation, one typed `Any`, `object`, `Callable`, a protocol, an abstract class or a class read through an import name the module may bind again, one a class of the family defines as a method or property, and a glob target (#2301).
- `walk-mirrors` (`MUT209`) no longer reports a mirror that tests the result of the same call as the home through functions that only return it or its negation (`def skip(key): return is_extension(key)`). As for a direct call on the walks' own `self`, two objects of one class count as the same receiver, also where they hold other values (#2408).
- `EFF125` reports a directory renamed, replaced or deleted inside a loop over the listing of `with os.scandir(path) as entries` while it is open, and after such a loop whose `else` returns or raises, so that only `break` leaves it. It took the listing as closed from the start of the loop (#2407).
- `IMP107` reported as an error a name that only left the `__all__` of a module, while `from module import name` still works. A report of a name is now exact only when that import fails. Where the module still binds the name, star-imports it, serves it from its `__getattr__`, or has a submodule of that name, the report is a heuristic warning that says what changed (#2412).
- `IMP107` reported as an error a gone module whose import may still work. These reports are heuristic now: a module another module stands in for (`sys.modules["pkg.old"] = new`), one a changed `__path__` or an import hook may lead to, and one below a `pyproject.toml` or `setup.py` that builds extension modules, since heki does not read which ones. A module whose file is still there but that `exclude` or an ignore file leaves out, one an extension module (`fast.so`, `fast.abi3.so`, `fast.pyd`), its source (`fast.pyx`, `fast.c`, `fast.cpp`) or a `.pyc` replaces, and one whose `__init__.py` was removed while its directory still holds files of the project, such as modules, templates or a `py.typed`, so that it imports as a namespace package, get a heuristic report where the snapshot recorded public names of them, and none where it recorded none. Files an ignore file leaves out and `__pycache__` do not count. A module gone from such a directory is reported by itself, and a name a package drops is a heuristic report where a directory of data files or an extension module in the package has that name (#2412, #2421, #2459).
- `IMP107` no longer reports a member of a class whose body stores into its namespace (`locals()[name] = f`, `vars()[name] = f`, `exec`) or whose `__slots__` heki does not read (`__slots__ = _FIELDS`), and no longer compares the parameters of a function the module binds again after its `def` (`fetch = cached(fetch)`) (#2412).
- `IMP107` reported as gone a name that the module may still offer: a member of an enumeration the module publishes (a class given to `enum.global_enum`, as a decorator or a call, or the members `enum.IntEnum._convert_(name, __name__, ...)` makes) (#2442), a name a module `__getattr__` serves when code adds it to the table of the hook, under another name of the table (`_names = _LAZY`, then `_names[name] = path`), from another module (`pkg._LAZY["fetch"] = path`), or to the dict behind a `MappingProxyType` the hook reads (`_table = MappingProxyType(_names)`, then `pkg._names["fetch"] = path`) (#2412, #2425, #2431), and a name that the module's list takes from elsewhere: `__all__.extend(_core.__all__)` where `_core` fills its own at run time, a helper handed `f.__module__` that stores on that module, a decorator that changes `f.__globals__[KEY]` with `KEY = "__all__"` or hands `f.__globals__` to a function that changes its `"__all__"`, code that keeps or hands on a list it reads by name (`names = getattr(pkg, "__all__")`) and changes it there, and a hook table that copies a set the module grew before (#2425).
- `IMP107` reported no removed name of any module of a project once some code changed the item `"__all__"` of a mapping, such as `errors["__all__"].append(text)` on the errors of a form. Such an item now counts as the `__all__` of a module only where the mapping may be the namespace of one (#2406). `IMP107` also compares the names of a module whose `__all__` another module copies (`names.extend(pkg.__all__)`, `NAMES += pkg.__all__`), whose own `__dir__` returns it, or where a test module stores on an object typed as a library class. It left them undecided. A snapshot an older version wrote may record names such a module does not list, and they are heuristic reports until `heki snapshot --write` records the interface again (#2425).
- `IMP101` no longer reports a cycle through `from package import name` when the package's module `__getattr__` returns a value for that name: Python asks the hook first and does not load the submodule `package.name`. `IMP102` no longer reports that import as failing, and `IMP201` and `heki inspect --imports` take it as an import of the package, not of the submodule. It is dropped only for a hook that decides by tests of the name alone, runs no other code, is defined before the package imports another module of the project, and whose table no other module changes (#2405).
- `IMP105`, `IMP106` and `IMP107` read the table of a module `__getattr__` written as `frozenset((...))`, or as a `set`, `tuple` or `list` call on a display of strings (#2324), and a set, tuple or list table bound in the side of `if TYPE_CHECKING:` that runs (#2412). `IMP105` reads a `__dir__` that sorts or copies a list comprehension or a generator expression (`sorted([n for n in [*globals(), *_LAZY] if not n.startswith("_")])`), for every target version (#2323).
- `OPT110` no longer counts a short list as one that may grow when the code only passes it to a method of a builtin container that reads it (`set(kwargs).difference(allowed)`), and no longer reports the scan of it (#2425).

### Documentation

- Migrating contracts says that a summary snapshot of version 1 stops only a run that enables `IMP107` or `MUT103`, as the notes of 0.34.0 say (#2409).

## [0.34.0] - 2026-12-19

### Breaking changes

- A `write-owners`, `read-owners` or `call-owners` table that leaves out `unresolved` now takes `"unique"`, where it took `"ignore"`. An access on an object of unknown class (an unannotated parameter, a loop variable, an untyped call result) to a name that only the targets' project classes have is reported under `MUT205`, `MUT206` or `MUT207`, and so is a write of a name computed at run time (`setattr(o, name, value)`). A function some code hands on as a value is judged as if it had no callers, so an untyped `def cancel(order): order.status = "cancelled"` no longer passes a `write-owners` table on `Order.status` (#2214).
- After updating, run `heki check` and route each new `unique` report through an owner. In a project with a baseline, `heki baseline upgrade`, run once on unchanged code, records them in the group `heki-<version>`. To keep the old behaviour, write `unresolved = "ignore"` in the table or in its `<kind>-defaults` table. Effect and import boundaries keep `"ignore"`. `heki init` and `heki recommend` write `unresolved = "unique"` only where a `<kind>-defaults` table sets another value (#2214).
- An entry of `targets`, `scopes`, `importers` or `producers` that names nothing in the analyzed files is now an error that fails the run (exit code 1), where it was a warning. An entry of `importers` or `producers` whose first name is no module of the project may name code outside it and is not judged, as before. Write the new name in the entry, or remove it. Entries of the other keys stay warnings, and a contract whose rules are off is not judged. A run on single files or with `--touched` judges the entries too. A run on a directory that leaves Python files of the project out judges them only when `lint.unmatched-contract-entries` is set, as before. `lint.unmatched-contract-entries = "warning"` keeps every such entry a warning (#2337).
- An entry of `scopes`, `importers` or a list of functions (`allowed-writers`, `allowed-callers` and the like) that names only a package whose `__init__.py` holds no code, such as `importers = ["pkg.plugins"]`, now counts as naming nothing, as a module name never names the modules below it. It is an error in `scopes` and `importers` and a warning in a list of functions. Where the package has modules below it, write `pkg.plugins.*`, which names the package and those modules. Otherwise remove the entry (#2337).
- `allowed-imports` and `forbidden-imports` of `import-boundaries` and `import-boundaries-defaults` are now `allow-imports` and `forbid-imports`. The old keys are a configuration error (exit code 2) that names the new one. Rename the keys and keep the entries. Baseline entries do not move. [Migrating contracts](https://heki.koxudaxi.dev/contracts/migrating/#from-heki-033) lists the renamed keys and forms (#2357).
- `lint.exceptions.entries` takes dotted names, as contracts do: `"pkg.api.generate"`, `"pkg.cli.App.run"`. An entry with a colon (`"pkg.api:generate"`) is a configuration error, and one error lists the dotted spelling of each such entry (#2357).
- The summary snapshot has version 2 and names the heki version that wrote it. A project that commits a snapshot of version 1 gets an error (exit code 2) from every `heki check` that enables `IMP107`, which is on by default, or `MUT103`. Run `heki snapshot --write` once after updating. `heki check` warns when another heki version wrote the snapshot, and `--snapshot PATH` needs `MUT103` or `IMP107` enabled (#430).
- The snapshot records the public interface of the packages the project distributes, and the effect summaries only when the configuration enables `MUT103`, so enable `MUT103` before writing when you use it. The schema is `summary-snapshot-2` (`heki check --output-format-json-schema summary-snapshot-2`), and `summary-snapshot-1` is gone. A reader of the file must accept one without `functions` (#430).
- `heki snapshot` and `MUT103` record a function only when it is public as the typing specification reads a library's interface: a module whose dotted name has no part starting with an underscore exports it, also when a private module defines it, or it is a method of an exported class that has no leading underscore or is a special method, inherited from a private base included. Functions of private modules and classes that nothing exports, and of test modules, are no longer recorded. Constructors and other special methods now are (#430).

### Added

- `IMP107` (`public-api-removed`, exact, default) reports a public module, a name a public module exports, a public member of an exported class, or a call of a public function that the summary snapshot records and the package no longer gives or takes, also where an argument would now bind another parameter. It reports nothing until `heki snapshot --write` has saved the interface, and `heki init` says so for a project that distributes a package. After an intended change, write the snapshot again (#430).
- `IMP107` does not report what it cannot establish as gone. A name or member that code may bind under a name heki cannot read is not reported: `setattr(cls, name, f)` in a helper that is handed the class, or a store through `sys.modules[f.__module__]`. A name that code adds to a module's `__all__` through a module object (`sys.modules[f.__module__].__all__.append(name)`) is kept as well. A list handed to a function that adds to it is not followed (#2320).
- The `walk-mirrors` contract (`MUT209`, `walk-mirror-misses-place`) compares two walks of one loaded document, the dicts and lists `json.load` or `yaml.safe_load` return. A table names the function that walks it, `home`, and the functions that must reach the same places, `mirrors`. `heki check` reports each place the home reaches that a mirror does not read, at the first of its keys the mirror misses (`` `schemas` does not read `headers` of `paths/*/*/responses/*`, which `generate` reads (pkg/generate.py:12) ``), and a filter the home applies to the keys or items it iterates where the mirror iterates the same ones without it (#2243).
- `walk-mirrors` takes `ends-at`, which limits the comparison to the places the home hands to the functions it lists, with each `$ref` it reads on the way, a walk table (`{ function, document, at, arguments }`) that starts a walk at a parameter and a place of the document, and `ignore`, which leaves places out. `heki inspect --walk NAME` lists the places and filters a contract compares and what each mirror misses. A document held in an attribute and models validated from a place are not followed yet (#2243).
- `EFF125` (`path-changed-while-open`, opt-in, heuristic) reports a path renamed, replaced or deleted (`os.replace`, `Path.unlink`, `shutil.rmtree` and the like), directly or through project functions that always make the change, while a `with` of the same function holds a handle open on it, or, for the source of a rename and a deleted path, on a path below it (`open`, `os.scandir`, `zipfile.ZipFile`, `sqlite3.connect`, `mmap.mmap` and others). Windows refuses such a change with `PermissionError` (#2188).
- `EFF125` does not report a change that a test of the platform keeps off Windows, also in a project function, or one that a loop retries after catching `PermissionError` (#2192, #2208, #2235, #2236).
- `DATA105` (`quoted-git-pathnames`, opt-in, heuristic) reports a line of git's output listing pathnames without `-z` (`git diff --name-only`, `git ls-files`, `git status --porcelain` and others) used as the name of a file. Without `-z`, git writes a name holding a byte above 0x7f, a `"`, a `\` or a control character in quotes and with escapes (`"caf\303\251.py"`), so the line does not name the file. heki reads the command line of `subprocess.run(...).stdout` and `subprocess.check_output(...)`, also through the project's wrappers. A command run with `-z`, `--null` or `-c core.quotepath=off`, and a flow the code tests for git's quotes, are not reported (#2365).
- `heki check --update-baseline --accept-moves` records sites that only moved, such as those of a renamed function, a moved module, or a site taken out into a helper. An entry that now matches fewer sites gives them to the new findings of the same rule and target, one site for one, with its group and reason, and a `moved:` line shows each pair. A new finding that no entry can give a site to, or whose sites would come from entries of two groups, still refuses the update (#2216).
- `heki check --update-baseline --record-contract <name>`, which may be repeated, records the reports of a contract added to a project that has a baseline, and refuses every other new finding. Use it on unchanged code, as it does not tell old violations of the contract from new ones. The help of a refused `--update-baseline` names the two options, where it said to delete the baseline (#2216).
- `<tests>` in a list of functions (`allowed-writers`, `allowed-readers`, `allowed-callers`, the `forbidden-*` lists and the other lists that take function tables) names the code of the project's test modules: `test_*.py`, `*_test.py` and `conftest.py` files, files under a `test/` or `tests/` directory, an app's `tests.py`, and the files the project's pytest settings name. A pattern such as `"tests.*"` names a top-level `tests` package only (#2355).
- `heki inspect` lists the tests and fixtures pytest calls a fixture for among its callers, transitively with `--callers`: those that request it by a parameter, tests under a `usefixtures` mark, also one bound to a name, and tests in the scope of an autouse fixture. The names are looked up from each test as pytest does, through its class, module, `conftest.py` files and `pytest_plugins`. The JSON output gives such a caller a `fixture` field. `heki check` output does not change (#2354).
- `heki inspect --tests` (experimental) lists by node ID the tests pytest collects whose run reaches the function named, through their own calls or those of the fixtures pytest calls for them. Other tests whose run makes a call heki does not resolve, or whose fixtures heki cannot tell, are listed apart as `open`, the first 10 in the text form. Where pytest settings change what is collected or load plugins, it lists no test and `collection_known` is false in the JSON output. `--output-format json` prints an object with the schema `tests-preview-1` (#2373).
- `heki inspect` lists under `waits` the waits a function reaches whose library call takes a timeout (a lock's `acquire`, `Event.wait`, `Queue.get`, `Future.result`, `subprocess.run` and others), with the call chain and where the timeout comes from: none, a constant, a parameter, a value computed from the parameters or from a deadline, or another value. Through the functions it calls, it lists one wait for each kind of effect. `heki check` output does not change (#2358).
- `heki inspect --contracts` lists each `<kind>-defaults` table with its keys and how many tables take each value (`subclasses = false  1 of 2 take it, 1 set true`), as `defaults` in the JSON output. For an entry that allows nothing and names only the code of a package's `__init__.py`, it says that `pkg.*` names the package and the modules below it, as `package_glob` in the JSON output (#2371).

### Changed

- On the corpus of 378 projects, the default output of 0.34.0 holds 522 reports where 0.33.0 held 528, all exact: none added, 6 removed and none changed. With every rule, the exact reports go from 2,632 to 2,580 and the heuristic reports from 15,679 to 15,715: 57 added, 73 removed and 67 changed. No exact report stands at a line where 0.33.0 had none: the 3 added exact reports are `EFF105` reports that name another blocking call at the same line. The 6 reports gone from the default output are 5 `EFF103` and 1 `EFF116`. They were true, and each is a heuristic report now, shown with every rule. In all, 55 exact reports are gone or became heuristic, 33 `EFF105`, 9 `MUT101`, 7 `MUT111`, 5 `EFF103` and 1 `EFF116`, where heki can no longer prove which function a call runs. 30 of them are calls through an attribute that a store on an object heki cannot type may replace. 15 are in projects that define or store a `__new__` that may return another object (#2200, #2207), 5 follow a class decorator that stores a method on the class it gets (#2142), and 5 are calls or reads through an import name that the module may bind again, as a star import does (#2294, #2308, #2312). 44 of the 47 lines that lost their exact report still have a heuristic one. Of the 54 added heuristic reports, 17 are `EFF105`, most of them at or beside lines that lost an exact report, 12 are `EFF114` and 12 `MUT112`; the 8 `MUT112` reports that were read are false. Of the 58 removed heuristic reports, 38 are `EFF114`.
- `MUT114` makes an exact claim only where the code at the call establishes the class of the object whose cached method it calls: `self` or `cls`, a module, class or function the code names, an instance the function constructs, `super()`, a parameter annotated with ordinary classes, a value that a true `isinstance` test of such classes, a class pattern or a `TypeIs` function decides, or a copy of these. A receiver read from a container, an attribute, another call's result, a closure cell or a global, an ABC or protocol parameter, and a value a true test of an ABC narrows give a heuristic report with the open cause `receiver-class-not-established`, as an ABC takes any class registered with it (#2193).
- A `write-owners`, `read-owners` or `call-owners` report that exists because a function outside the allowed ones calls the reported helper names that caller: the message ends with "called from `shop.web.views.cancel` (line 6), which is not an owner", or with the first two callers and how many more there are. The related locations list the calls from where the path starts down to the helper, so `heki check --touched` on the caller's file shows the report. Baseline keys and counts do not change. A contract judged with `attribution = "lexical"` or by a `forbidden-*` list names no caller (#2215).
- An `allow-calls` entry of an effect boundary that names a method of a protocol or of a base class (`app.core.ports.OrderRepo.load`) allows a call through a value typed with that class, whatever project class implements or overrides it, and the boundary no longer follows the call into the implementations. Before, such an entry could allow only the call itself under `forbid-calls`, and the boundary still reported the effects of the implementations. A call of an implementation itself is still judged by the implementation's method (#2355).
- A target of an owner contract, and a `forbid-calls`, `allow-calls`, `forbid-reads` or `allow-reads` entry of an effect boundary, that names a library class by one of its import names names it by the others too: `json.decoder.JSONDecoder.decode` also matches a call through `json.JSONDecoder`. Before, a target matched only the calls resolved under the name it was written with (#2394).
- An `allowed-callers` table with `decorated-with` also allows the calls in the decorators of the functions it selects, so `@patch("pkg.api.run")` beside `@pytest.mark.slow` is allowed by `{ decorated-with = ["pytest.mark.slow"] }` (#2394).
- An entry of `scopes` in an `allow` table of `lint.inline-suppressions` that names no code in the analyzed files is now reported as `lint.unmatched-contract-entries` sets: a warning by default, an error with `"error"`. Such an entry allowed the comments nowhere, and nothing said so (#2357).
- An `EFF201` report of a blocking call spells the effect as `forbid` does, `blocking-db` in place of `blocking_db`. The target and the baseline key keep `blocking_db`, so baselines do not change (#2357).
- `heki init` and `heki recommend` write a comment after `unresolved = "ignore"` and `own-receiver = "allow"` in the tables they propose that says why (`own-receiver = "allow"  # app.rush.Rush.speed reads them through self`), and leave out `fail = true`, the default, unless a `<kind>-defaults` table sets `fail = false` (#2371, #2357).
- A module `__getattr__` that tests the name against a module global bound once, on every path, to a set, tuple or list of string literals that nothing changes, or to a `frozenset` of a set (`_LAZY = frozenset({"Engine", "Loader"})`), is read as serving those names, as it was for the keys of a dict, so `IMP105` and `IMP106` report on such modules too (#430).
- An `__all__` built with `+=`, `.extend`, `.append` and `.remove` of string literals, or with `+=` or `.extend` of another project module's `__all__`, on every path of the module body, is read as the names it lists (#430).
- `DATA102` and `DATA103` take an attribute a `data-value` row declares as a JSON value on instances of the class's subclasses too, up to a subclass that declares or stores the attribute itself. The results of pydantic's `model_validate_json`, `model_validate_strings`, `parse_obj`, `parse_raw` and `parse_file` are typed as instances of the class they are called on, as that of `model_validate` was (#2231).
- `EFF117` counts `contextlib.chdir()` as a change of the working directory, as it does `os.chdir()` (#2208).
- A default `heki check` without a cache takes about 10 to 20 % longer than with 0.33.0 on three measured projects, and about 4 % more memory.
- With a warm cache, `heki check` analyzes fewer files again after an edit. A file's kept analysis records only the class hierarchy facts it read: in a project of 1,449 files, appending a function to a module most files import analyzes 181 files again instead of 1,082 and takes 2.2 s instead of 4.2 s (#2240).
- An edit that only moves code, such as an added comment, keeps the analysis of the callers and readers of the module, also for `heki check --watch` and the language server: 1.26 s instead of 6.77 s in a project of 1,543 files (#2380). The reports are the same.
- An edit to a module the contracts name checks again the files that read the change instead of every file, except in a module inside the `scopes` of an effect boundary, or where the contracts name other code after the edit, as with a new subclass of a guarded class (#2353). `--watch` and the language server summarize again only the files whose summaries read what the edit changed (#2362).
- The rule pages, `heki rule --output-format json` and [Rule Precision](https://heki.koxudaxi.dev/precision/) give the measured share of right reports of the contract rules `MUT201`, `MUT203` to `MUT207`, `EFF201`, `IMP201` and `IMP202`. `MUT202` and `MUT208` had no report to sample (#2356).
- The Stop hook script in the coding agents docs hands a run that could not check (exit code 2) back to the agent once, as it does a failing run. A missing `heki` lets the turn end (#2220).

### Fixed

- In a project root that is itself a package (a `heki.toml` or `pyproject.toml` beside an `__init__.py`), an import by the package's own name is an edge of the import graph: `from scripts.b import g` in `scripts/a.py` imports the module `b` of `heki check scripts`, as `from .b import g` did, so `IMP101`, `IMP201` and the other import rules see it. `from . import b` gives the edge too. Calls through such an import are not followed, as before: check the directory above, or import relatively. Module names, baselines and contracts do not change (#2325).
- In such a root, a store by the package's own name (`import scripts.b`, then `scripts.b.g = h`, or `setattr(scripts.b.C, "m", h)`) was taken for one into a library, so `EFF101` made an exact claim for a call the store may replace. Such a call is now reported as heuristic, or not at all where the store replaces the whole class, as when the directory above is checked (#2398).
- `EFF101` no longer makes an exact claim for a method call where the lookup meets a step heki does not follow, and reports it as heuristic: a base outside the project that may define the method, before the project class defining it (`class Store(dict, Base)` runs `dict.get`, also through `super()`) (#2143), a function stored under the name through a receiver of no class (`obj.save = fake` in a helper) (#2142, #1947), a metaclass that binds `__call__` and may skip `__init__` (#2132), a name bound past a class body on another `class` statement's MRO (#2134), and a `super()` call where another `class` statement puts another class after the owner.
- A store through a receiver of no project class (an unannotated parameter of a helper) leaves a method of that name no exact `EFF101` claim unless the stored value is certainly no callable: a constant, a display, an instance of a class without `__call__`, or a JSON value a loader builds without a hook. A parameter with a default (`def install(obj, callback=quiet): obj.save = callback`) (#2198), an item or attribute of a parameter (#2206), and what a helper, a builtin, a bound method or `getattr` returns (#2234) may be a function the call then runs. What such a call returns keeps its class.
- A construction and a method call on an instance no longer get an exact `EFF101` claim where a project `__new__` along the class's MRO may return an object of another class (#2199, #2207), or where a project function decorating the class or a base may return another class, such as a subclass overriding the method (#2200). This holds however the instance was typed. An enumeration, a decorator returning its parameter, and a `__new__` defined only under `if TYPE_CHECKING:` keep the reports exact. Contract reports through such an object do not change.
- An attribute an instance may hold no value of its own for leaves a call through it no exact claim (`EFF101` and the other rules that need every target of a call). An instance reads what its class binds when `__init__` stores the attribute on some paths only or reads it first, when a subclass's `__init__` does not call the one that stores it, after a `del`, or when `__new__` made the instance without `__init__` (#1814, #1828, #1829, #1830).
- Where a class body binds that name to a call or a function (`client = Quiet()`), a store binds it on the class object (`Owner.client = Quiet()`), the class defines `__getattr__`, or any module stores the name through a receiver heki cannot type, the report is heuristic. A class-level `None` or other constant keeps the claim (#1814, #1828, #1829, #1830).
- `EFF101` no longer makes an exact claim for a request of a library client whose call may run what project code put in place of the library's code: a class decorator that may return another class (#2200), a function stored on a mounted adapter or on the adapter class (#2201), and a mount of an adapter whose class heki knows only from an annotation, a return or an attribute, or on a session heki cannot type (#2195). Stores of data (`verify`, `headers`, `max_retries`), stores in a test module, and mounts of the library's own `HTTPAdapter` keep the reports exact.
- The same holds for a function or class stored under a name the client, its adapter or its transport looks up (`session.request = f`, `requests.Session.send = f`, `handle_request` of an `httpx.HTTPTransport`), through an unannotated parameter (#2234), through a receiver typed by a protocol or `Any` (`client: Client`, `str | Any`), or through an instance of a library class (`response.request = request`). Such a report is heuristic (#2316).
- A call through a name an import binds (`import pkg.models as backend`) gives a heuristic `EFF101` instead of an exact one once project code may bind the name to another object: another module stores into it (`app.backend = pkg.remote`), the module binds it again itself (an assignment on some path, `global` in a function, `globals()`, a star import), or a store replaces a package's attribute naming its submodule (`pkg.model = remote`). The same holds for aliases and instances made through the name, and for other modules importing the name. Contracts still report the calls and reads through such a name, as heuristic. Where the module may bind the name of an imported class again, they do not report a write of the class's attributes through it, a construction of it, or a read on an instance made through it (#2294, #2308, #2312).
- A class body, a base or an `isinstance` test of another module that reads such a name is judged the same way. `from pkg.model import Backend`, a store of the imported module back, two imports binding one object, and a store in a test module keep the exact report. A store through a function's parameter that a call hands the module (`install(app)`) counts for the calls through the name only (#2294, #2308, #2312).
- A helper that stores a function on the class it is handed (`install(Backend)`) counts for every class where the call names the class by a name the project binds again, such as after `global` in a function or from another module, so `EFF101` no longer claims the class's own method runs (#2239).
- A method another class takes (`flush = Defines.flush` or `export = pkg.store.Store.export` in a class body, `Live.export = Store.export`, `Store.export(self)` in a method of `Live`), or that is stored on any other object or wrapped in `staticmethod`, may run with a `self` of another class. `EFF101` no longer claims for certain what a call through `self` in it runs (#2237, #2289), and `MUT114` reports resting on such a call are heuristic (#2204). A subclass that passes its own `self` or binds the method keeps the claim.
- A parameter that an `isinstance` test or a class pattern narrows to a class outside the annotated class's family is no longer treated as an instance of the annotated class when it is passed to a union parameter. A class registered with an ABC may be the tested class, so `EFF101` reports such a call as heuristic again (#2209).
- A method one class of a union runs is no longer left to an instance of that class alone where an instance of another class of the union may run it too, such as a subclass of both or a sibling binding the same method, so the heuristic `EFF101` that 0.32.0 reported there comes back (#2180). A call on a value of one of several classes or named functions drops the alternatives that cannot run there, as long as one is left, such as an awaited plain method whose result cannot be awaited and a method whose parameters cannot bind the arguments (#2181).
- A `classmethod` or `staticmethod` a class body binds from another class of its module (`flush = Backend.flush`) (#2165), or from a class of another module that inherits it (#2203), is what reading it on that class gives, so a call through it is followed where it was left unresolved. A `classmethod` named through its class (`handler = Backend.make; handler(x)`) takes the arguments past `cls`, and a `staticmethod` bound this way and called on an instance gets the instance as its first argument.
- `EFF101` no longer follows the arguments of a call through an instance to a function its class body holds (`choose = pick`, then `Reader().choose(quiet, loud).run()`): the instance is the first argument, so the call returns another argument than heki took, and the report was wrong. Under `staticmethod`, and on the class object, the arguments are followed as before (#2400).
- A binding that hides a property's getter is read as hiding it. Where a class body earlier on the MRO binds the name (`client = Local()` in a subclass or a mixin), or the module body stores it on the class object on every path, outside a `try` body and before it runs other code (`Offline.client = Local()`), a read on an instance no longer takes what the getter gives. Any other store of it on the class object outside test modules, and a `__getattribute__` along the MRO, make the getter's value one candidate, so `EFF101` through it is heuristic instead of exact (#2245, #2310).
- A method the module binds again on the class object after the class body, on every path of the module body, outside a `try` body and before it runs other code, to a function it defines or imports (`Transaction.commit = noop`) runs that function. `MUT204` no longer reports such a call as a call of what the class body bound, and `EFF101` no longer reports what that binding waits for. A store of what a call returns, and one in a function or on some paths, keep the body's binding a target (#2310).
- `fresh-objects = "allow"` of `write-owners` takes as construction a change of a new object through a helper that makes no object of a class (`def reset(order, key): order.data[key] = []`), so the call is no longer reported (`MUT201`). An object the function is handed or kept before the call is still reported (#2138).
- A helper that stores its parameter only where a flag is true (`if register: KEPT.append(child)`) and then writes it constructs the new object a call passing `False` hands it, also through a relay, for effect boundaries (`EFF201`) and `write-owners` (`MUT201`). A call that leaves the flag true is still reported (#488).
- An instance a constructor makes by calling a project class without arguments (`self.reg = Registry()`) is new with the object holding it when its own construction cannot keep it, so `h.reg.entries.append(1)` after `h = Holder()` constructs it (`MUT201`, `EFF201`). A container that its class holds is still reported. An object linked into a holder a helper returns counts as kept only where the link ran (#2178, #571).
- Storing the value of an attribute of a new object or of a parameter elsewhere (`QUEUE.append(order.data)`) ends what a later change in place of that value constructs, until the attribute is rebound, so `MUT201` and `EFF201` report the change (#2178).
- `MUT114` and `MUT202` take a change under a test of the condition that chose a copy as a change of the copy also for a condition a loop sets in each round before the choice, one typed with a union of classes such as `bool | str`, and one of no class heki knows that the function only tests (#2058).
- `MUT118` reads a `**` mapping unpacked into `@dataclass(...)` or a `dataclass_transform` decorator as the keys of the dict displays the module binds it to, when the name is bound once and nothing changes it (`OPTIONS = {"slots": True} if sys.version_info >= (3, 10) else {}`), so it reports the deep copies of such classes (#2177).
- A store or deletion that the class refuses is no write for `write-owners`, `effect-boundaries` and the other rules reading writes: a field of a `NamedTuple` or a frozen dataclass, and an annotated public field of a frozen pydantic model that no subclass unfreezes. `object.__setattr__` and a change in place of a container a frozen field holds stay writes (#446).
- `appendleft`, `extendleft`, `popleft` and `rotate` of a `collections.deque`, and `move_to_end` of an `OrderedDict`, count as writes of the attribute that holds it, as `append` and `pop` do (#2297).
- A store through a class object of a project class (`cls.mode = v` in a class method, a parameter typed `type[Parser]`, `type(parser).mode = v`) is a write of the class attribute for `MUT201` and the `forbid-writes` of effect boundaries, as a store through the class by name was, also when it changes the container the attribute holds. `own-receiver = "allow"` allows it through the `cls` of a class method. `MUT205` says that a name computed at run time is written on a class object where that is the case (#2301).
- `MUT201` and the `forbid-writes` of effect boundaries report a change in place of a container that an attribute of another object holds too. Where `__init__` binds an attribute to a parameter as passed (`self.abbrs = abbrs`) and a construction hands it a typed attribute (`Processor(self.abbrs)`), `self.abbrs[k] = v` in `Processor` writes the attribute handed, and the report names the one written through. Where instances of one class share one container, the class's own initialization, `own-receiver` and `fresh-objects` do not allow a change of it (#2298).
- `MUT201` and effect boundaries no longer charge a function with a write that a callee makes to a parameter it types with the class holding the attribute or a subclass, when the function reaches that callee through a helper that does not type the parameter. The callee's own write is judged there, as when the function calls it directly (#2300).
- `unresolved = "unique"` no longer matches by name a target that no project class has: a member of a class outside the project (`sqlite3.Connection.commit`), a name of a module, or a function. An untyped `session.commit()` is reported only where a caller passes an instance of the target's class. `unresolved = "report"` still matches it by name (#2214).
- `unresolved = "unique"` no longer reports an access on an object heki can tie to a class outside the targets. A `property` without a return annotation gives what its getter returns, an object of a library class that a caller passes (`finish(sqlite3.connect(...))`) is followed like an instance of a project class, a name a project class takes from a base outside the project (`update` of `class Cache(dict)`) counts as a name another class has, and `self.__class__` gives what `type(self)` gives (#2245).
- A `call-owners` or `forbid-calls` target `Class.method` names the method an instance of the class finds under the name: one a base defines (`Transaction.commit` for `Base.commit`) or one the class body binds under another name (`commit = flush`). Such a target no longer counts as naming nothing, and a call of it on the class or a subclass is judged (`MUT204`, `EFF201`). A `classmethod` or `staticmethod` a base defines is not yet named through the subclass (#2246).
- A class implements a project protocol also with the members a base outside the project gives its instances (`flush` and `close` of `class Buffer(io.StringIO)`), so a call through the protocol is no longer taken for another class's method alone by the contracts (#2302).
- `allowed-protocols`, `forbid-calls` and `allow-calls` judge a call through a value typed with a protocol by the method the call names, also where an implementation binds another method under that name (`refresh = read`) (#2355).
- A contract target on a class counts the slots its `__slots__` lists as members of the class (#2150), and a class defined under `if` and again under `else` has the members of both definitions (#2151).
- `lint.unmatched-contract-entries` reports an `exclude` entry of an owner table with an `attributes` list only when it excludes nothing for every attribute of the list (#2149).
- `IMP202` and `EFF201` (`reads-environment`) no longer treat a by-name import as one of a module heki cannot name when its name is an item of a module's table of strings that nothing changes (`importlib.import_module(_LOADERS[kind])`, `_LOADERS.get(kind)`, a loop over `_LOADERS.values()`), or a parameter annotated with a `Literal` of strings, also through a type alias. `IMP201` judges the modules it names (#2299).
- `DATA102` and `DATA103` follow a JSON value into a comprehension or a generator expression that iterates it, also in a project targeting Python before 3.12, through what a generator yields and `next()` gives, and into a dict display that unpacks it (`{**row, "name": name}`) (#2231, #2305).
- `DATA102` and `DATA103` keep the first four positions of a tuple apart, so the index of `enumerate()`, the key of `.items()`, and the other item of a pair such as `("chunk", v)` are no longer reported as JSON values (#2305). `DATA102` no longer follows a value whose type holds no boolean and no number, such as one narrowed to `str`, past a return or a project call (#2306). `DATA103` no longer reports a slice tested for truthiness (`if data[1:]`), which checks for emptiness (#2305).
- The language server logs a contract entry that names nothing (`lint.unmatched-contract-entries`) when a folder loads, in the text `heki check` prints (#2303).

## [0.33.0] - 2026-12-18

### Breaking changes

- A version 8 baseline keys and counts the reports of `MUT201`, `MUT203` and `MUT204` by access, the same whether one contract or several find them. An access is a site and the name it writes, reads or calls: a write or read through a receiver typed `Local | Remote` is one access, keyed `pkg.store.Local._items|pkg.store.Remote._items` also when two contracts name the two members apart, so splitting or merging such contracts no longer makes entries fail. A site making several accesses, such as the call of a helper in another module that stores two entries of the object it is handed, or `vars(f).update(_raw=None, _cache=None)`, now has an entry for each name instead of one entry joining them, as the docs say. Accesses that two contracts each find behind one call of a helper count apart: a call standing for a write in `_h1` that one contract forbids and a write in `_h2` that another forbids records 2 sites, not 1. This holds while the contracts find the same sites: a `call-owners` contract that names only some of the methods a call may run does not report the call. Contracts that each report one access through a union receiver now give one report of it, standing for each of them, as for an access of one class. A baseline that 0.32.1 or an earlier version wrote has other keys for such sites, from split contracts or from one contract: run `heki baseline upgrade` once after updating. It moves each old entry to the new keys that name its members, keeping its group and reason, and records only sites that no old entry held, in the group `heki-<version>`. Where old entries of several members become one entry, the entry keeps the group of one of them, so keep the old baseline to compare when those entries were in different groups (#2145, #2219).

### Added

- The read and write lists of an effect boundary (`forbid-reads`, `allow-reads`, `forbid-writes`, `allow-writes`) take the attribute tables of the `write-owners` and `read-owners` targets, `{ classes = { modules = ["pkg.state"], exclude = ["pkg.state.ArgsView"] }, attributes = "*" }`, with `exclude`, a group of them (`@name`), and `key` in the write lists. A table names the members of the classes it selects, so one group can be the targets of an owner contract and an entry of a boundary, and a boundary can leave a few classes of a module out, which `pkg.state.*` (the names the module binds) and `pkg.state.*.*` (every class of it) cannot. A report of a table entry names the member written or read (`gates:reads:pkg.state.Run.models`). On an object of unknown class (`unresolved = "report"`), a table matches the names of the classes it selects, and a name its `attributes` writes out that no class of the family has, so a name that only a class its `classes` table leaves out has is no read of it, and its `exclude` entries apply as they do under `write-owners`: an attribute that they take from every class of the entry's family matches no read or write there (`EFF201`) (#2148, #2185).
- `heki server` takes a `config` initialization option, a path relative to each workspace folder or absolute, and loads that file as `heki check --config` does, so a configuration kept outside the folder's `pyproject.toml`, `heki.toml` or `.heki.toml` (for example `scripts/heki.toml`) applies in the editor too (#2182).
- `heki inspect` lists under `imports` the modules a function may import when it runs: its own `import` statements and calls importing a module by name (`importlib.import_module`, `__import__`), and those of the functions its calls run, each with the `sys.modules` keys the import sets and the call chain. A module a parameter names is named at each call that passes a string constant. The fact is not an effect: the purity verdict and every rule's output stay as they were (#2266).
- `heki inspect` lists under `starts` the processes and threads a function starts, itself or through the functions it calls: `subprocess.Popen` and the calls that run a process and wait for it, `os.system`, `os.fork`, `os.exec*`, `os.spawn*`, `os.posix_spawn`, `asyncio.create_subprocess_exec`, `multiprocessing.Process.start`, `multiprocessing.Pool`, `threading.Thread.start`, `threading.Timer.start`, and the executors' `submit` and `map`. Each start names what the call hands the party (`argv`, `env`, `cwd`, or the `target` it runs) and what the function making the call does with the object ending it (`wait`, `communicate`, `join`, the end of a `with`, a return, an attribute). Such a function is now `impure` with the reason `starts_processes` or `starts_threads` where it was `pure` before. `heki check`, `heki recommend` and `heki snapshot` do not compute the starts, so no report changes (#2267).
- `heki inspect` lists the pytest `MonkeyPatch` calls of a function in a new `patches` field, each with what pytest undoes at the end of the test: the old value, the old value only when the name was present (`raising=False`), the whole container, or the scope. `syspath_prepend`, `chdir`, `context()`, pytester's `SysModulesSnapshot` and pytest's warnings restore are cataloged too (#2187).

### Changed

- On the corpus of 378 projects, the default output of 0.33.0 holds the same 528 reports as 0.32.1. With every rule, the exact reports stay at 2,632 and the heuristic reports go from 15,698 to 15,684: 23 added, 37 removed and 33 changed. An `EFF105` report names another blocking call at the same line, and an `EFF101` report that stands for many async call sites reaching `time.sleep` is now shown at another of them, with one site fewer (#2261); each of the two counts once as added and once as removed. The other 21 added reports are new heuristic findings: 9 `EFF101`, 2 `EFF102`, 1 `EFF105`, 1 `EFF114`, 3 `MUT101` and 5 `MUT112`, and 9 of them are true. Eight `EFF101` reports reach the thread that creating a DNS resolver starts and waits for on Windows, in a class defined in two class statements (#2250), and the `EFF105` report reads files through a mixin's `super()` call (#2249). The 12 false ones are 5 reports through `super()` calls that heki now follows along the MRO of each subclass (#2249): 3 `MUT101` reports of an attribute the method sets before the cached properties are first read, an `EFF101` report of a subprocess call that a cache filled just before skips, and a `MUT112` report of a change under an `isinstance` test the borrowed object does not pass; 2 `EFF102` reports reaching a result the object keeps after its first computation and an `EFF114` report naming a recursion bounded by the depth of a path (#2261); and 4 `MUT112` reports that take as borrowed what a callee returns of a parameter left to its `None` default, of a container the caller built and returns in a tuple, or of another lambda of the same function (#2270, #2291). The other 35 removed reports were false. A method that one class of a union defines now runs only where the caller may pass an instance of that class (#2261), which removes 17 `EFF101` and `EFF105` reports on a parameter declared with a union where every caller passes one class, 4 `EFF105` reports on a value bound to constructions of two classes, and 2 `EFF102` reports of a connection that the loop opens only when it has none. Eleven `MUT112` reports of an attribute of a parameter that a callee returns, where the caller passes an object it made, are gone (#2260), and so is a `MUT112` report that a slice argument now decides (#2258). Of the 33 changed reports, all heuristic, 19 `MUT112` reports name the caller's parameter or attribute that the callee returns a part of, where they named the callee (#2260), 10 `EFF114` reports and 1 `MUT112` report name another recursion or callee that heki now reaches first, and 3 reports count more async call sites reaching their blocking call (13,190 where 13,168, 138 where 137, 43 where 41).
- With `unresolved = "report"` or `"unique"`, the `exclude` entries of an attribute table now apply to writes and reads on objects of unknown class (`MUT205`, `MUT206`). A name `exclude` takes from every class the table selects that has it is no longer reported there, also when `attributes` writes it out, as the same members written as globs were not. A class whose member `exclude` takes counts as a class outside the table for `unresolved = "unique"` and for a caller passing one of its instances. An `exclude` entry with a key leaves the attribute reported (#2141).
- With `unused-allowances = "warning"` or `"error"` on an effect boundary, a read or write on an object of unknown class that the allowances cover finds the allowances it uses once per entry and name, not once per access, and an allowance naming another member is not asked about each class. In a project of 8,000 classes where each class has a read of its own name on an object of unknown class, a run took 9.9 s with `"warning"` and takes 2.5 s, where `"ignore"` takes 2.3 s. The warnings are unchanged (#2168).

### Fixed

- A method call on a class that a module defines in more than one `class` statement (both branches of an `if` on the platform or the version) is looked up along every MRO the class may have at run time, one for each combination of the statements of the classes along it, not along the last statement's MRO alone. With `class Parser(Fresh)` on one branch and `class Parser(Cached)` on the other, a change of what `parts` returns no longer gets an exact `MUT114` report naming `Cached.parts`, and a blocking method that only one branch's base has no longer gets an exact `EFF101` report. The methods the MROs find join into one call of several targets, as for a value of one of several classes. A call on the class, on an instance of exactly the class, on a module global holding one, on the class object, or through `super()` follows them. A base of one branch that binds the method's name to another value gives a target heki does not follow, and past 16 MROs an unknown base stands for the rest (#2051).
- A class a module defines in more than one `class` statement it runs is read through every statement, also where two statements name the same bases: a method call, a property read, a property's value, a call of the class, and what a method returns on such a class give no exact claim that rests on the last statement's body, so `box.get()` on a class whose other statement binds `get` to a quiet function gives a heuristic `EFF101` instead of an exact one. A `def` in the body of a statement that is not the last no longer counts on every branch (#2075). A class only an earlier statement derives from a base is one of the base's subclasses, so a call on the base follows its override. A `class` statement under `if TYPE_CHECKING:` no longer replaces the bases of the one the module runs; the class gives heuristic reports there, since heki reads both bodies by name (#2073). A class defined once that defines the method or property itself keeps exact reports whatever statement made its base.
- `super().method()` resolves along the MRO of each class the instance may be, not only along the class's own MRO. A project subclass with more bases may put another class between the class and its base (`class Store(Wrapper, Offline)` runs `Offline.get` from `super().get()` in `Wrapper`), so `EFF101` no longer claims the base's method always runs there and reports the call as heuristic; when every candidate waits the claim stays exact. A library base such a subclass puts before the method, a method the module binds again after the class body, a mixin whose own MRO has no such method, more candidates than a call names, more than 32 different such MROs, and a class whose own MRO reaches a library method (`requests.Session.get`) that a subclass's MRO replaces leave no exact claim (#2074).
- `MUT114` no longer makes an exact claim through a value made from one a true `isinstance` test of an ABC let through, where the value is unpacked from a tuple display or from what `zip` yields (`p, k = x.provider(), key`), read back from a display, handed by position to a builtin or library function (`next(iter(x.stores))`, `enumerate`, `getattr`, `itertools.chain`, `list(zip(...))`), collected by a comprehension or appended to a list built in the function, or read by a lambda or nested function from a closure cell (#2102, #2103). Class patterns of several classes (`case Fast() | Live():`, also bound with `as`, or two tests joined by `or`) on such a value now decide only that it is one of those classes, so the report is heuristic there too (#2101). A value of an ordinary class keeps its exact report through the same flows, also the item beside an open one in an unpacking. A few shapes turn heuristic as well: a list read before an open value is appended to it later in the same function, a lambda reading a name that held an open value before it was rebound, and the ordinary column of `enumerate(zip(open, ordinary))` or `dict(zip(...))`.
- `MUT114` no longer makes an exact claim through a value made from one a true `isinstance` test of an ABC let through, where a builtin or library function or method is handed it by position or by keyword and gives it back (`found.get(key, default)`, `kept.intersection(...)`, `dict(main=...)`, also a method a project `dict` subclass inherits such as `registry.pop(key, default)`), where a generator expression iterates it (#2120), where a function returns what its own test left open, for callers in any module (#2121), and where a list is handed beside it to a function of the project that stores the value or hands it on (`found.append(store)`), also when that function then raises and the caller catches the exception, to a callable heki does not resolve, or to a method of the open value itself (#2122). A list item set to such a value was already heuristic (#2147). A value of an ordinary class, a builtin scalar read from the open value (a key, a label), a list handed to a function that only reads what it is handed, and a true test of an ordinary class inside the generator expression keep the report exact.
- `MUT112`'s removal from the cache (#2118) leaves the object free only when the removal runs before every store of the result, also through a conditional expression or another name (`_history["previous"] = items if archive else []`), and no call of a project function runs between the call and the removal, since it may rebind the global and keep the old dict (`reload()` before `_state.pop("rows", None)`). A callee filling the cache under a key it does not spell (`_cache[key] = value`) with objects it did not make keeps the report too (#2166).
- `MUT112`'s removal from the cache (#2118) leaves the object free only when no function of the module may leave the item's object held elsewhere as well: a store in the item of an object the storing function did not make (`put(rows)` with `_cache["rows"] = rows`), one it also keeps elsewhere or stores on each turn of a loop under keys it does not spell, a read of the item it stores, a copy of the cache's items (`_history.append(dict(_cache))`, `other.update(_cache)`), a fill from another mapping (`_cache.update(overrides)`, `_cache |= overrides`), a project function handed the cache, or a cache made as a copy of another dict (`_cache = dict(DEFAULTS)`). A store of the result through a cast before the removal (`_saved["last"] = cast(list, items)`) keeps the report too (#2176).
- `MUT112`'s removal from the cache (#2118) no longer frees the item of a global that another module may fill (`from pkg.cache import CACHE`, then `CACHE["rows"] = rows`, also `cache.CACHE.update(m)` or handing it on) or that a function of the module returns to its callers (`def cache(): return _cache`, then `cache()["rows"] = rows`): the change of the call's result is reported again, as in 0.31.0 (#2205).
- `MUT112` takes an attribute of a parameter that a function returns (`return x.data`, `getattr(x, "data", None)`) as part of the caller's argument, as an element of it: a caller passing an object it made (`from_array(values.copy())`, `unwrap(Wrapper([1, 2]))`) changes its own object on that path, so no heuristic report there. A caller passing a parameter, an attribute, a global, or its own `self` or `cls` still gets the borrowed path, and so does a caller passing a part of an argument it did not build: `type(self)`, `super()`, a library call's result, or a parameter no argument binds (`**kwargs`). A literal, a copy or a constructor call stays the caller's own object. An attribute of a method's own receiver, of a parameter whose default is an object, or of a parameter the function also stores elsewhere stays borrowed whatever the caller passes (#2170, #2186).
- `MUT112` and the other rules that read the tests a callee's way to an effect is behind: a call of the builtin class `slice(...)` passed as an argument now decides the callee's `isinstance(index, slice)` test, so the path that returns a held element is no longer taken for it and `SortedList.__getitem__`-style methods are not reported (#2171).
- A call on a parameter typed with a union of classes runs the method of one class only where the caller may pass an instance of it. The async class of a library that passes its own `self` to shared code typed with the sync class or the async one, or passes an instance it constructs or a value it types with the async class, no longer reaches the sync class's blocking method: no heuristic `EFF101` or `EFF105` there. A caller passing the sync class, the union, or a value heki gives no class still reaches it, and so does a call whose callers heki does not see. A method two classes share, one binding the other's function, runs on either (#2172).
- A value bound on several paths keeps the exact class of each construction, also as a member of a union (`stream = io.StringIO()` on one path, `stream = Truncating()` on the other): a method it runs calls no subclass's override, so no heuristic `EFF105` through an override only a subclass the code never constructs defines (#2173). A call of what an attribute holds (`self.handler(x)`, the `__call__` of an implementation of a protocol) is no override of the receiver's class, so whether a caller's receiver can be an instance of that implementation no longer decides it.
- `EFF101` no longer makes an exact claim for a library client the project changes in ways heki does not read: an adapter mounted on a plain `requests.Session` (any session value may be the one mounted, so each one's requests turn heuristic, #2105), a mount through a mixin's `super()`, through `super(Owner, self)` or through the library class with the instance passed first, a name such as `request` a class decorator stores through its parameter, a class a decorator hands on to a helper that stores `__exit__`, and a client subclass a factory imports in its body and constructs with unpacked options (#2106). Mounts of the library's own `HTTPAdapter`, a decorator storing another name or method, and a factory passing another keyword keep the reports exact. A mount in a test module counts for test code only.
- `EFF101` reports a blocking call in the body of a `contextmanager` generator again where a `with` enters a manager made by a call of one of several callables (`with (slow if flag else quiet.manager)():`, a fallback defined where an import fails), where the name has a second, plain definition that runs its body at the call, and where the entered manager's body iterates a generator handed to it (`with cm(rows()):`). A generator made by a call of one of several callables now runs its body where the caller iterates it, as for a call of one function. The `EFF101` and effects pages say that heki does not follow a manager the caller only returns, stores, or hands to another call to where it is entered (#2174).
- A `dataclass` decorator's flags are read from the parsed call of each branch of a conditional decorator (`@(dataclass(frozen = True) if FLAG else dataclass(frozen=True))` makes a frozen class, and a keyword inside a string passes nothing). A class whose branches differ on `slots=True` is no longer read as one without slots: a field's default read through the class stays unknown (#2169).
- `EFF114` no longer reports a handler that returns its exit status through a closure calling a function nested beside it (`return finish(1)` with `def finish(result): return settle(result)` and a `def settle` returning its argument in the same function), as it did not for module-level helpers or a `functools.partial` object. A function returning a call of a function an undecorated nested `def` or a `lambda` makes, in it or in a function around it that binds the name once and no other scope rebinds, and defined there only once, returns what that function returns of its argument, so every analysis reading what a call hands back follows it as it follows a call of a module-level function (#2131).
- `MUT201` no longer reports a change through a function returning an attribute of its parameter when the function made the object (`entries_of(r).append(1)` after `r = Registry()`, or `entries_of(Registry())`), as for the direct change `r.entries.append(1)` (#2115).
- The write, move and delete calls of files and paths (`Path.write_text`, `Path.write_bytes`, `os.replace`, `os.rename`, `Path.replace`, `Path.rename`, `Path.unlink`, `os.unlink`, `os.remove`, `os.rmdir`, `Path.rmdir`, `shutil.rmtree`, `shutil.move`) now carry the may-raise facts the read calls have (`FileNotFoundError`, `PermissionError`, `OSError`, and `IsADirectoryError` for the two writes), so `heki inspect` lists them under `raises` and a handler of `PermissionError` around them is matched. A flag that is the constant `True` rules out the exception it disables: `shutil.rmtree(path, ignore_errors=True)` raises nothing and `Path.unlink(missing_ok=True)` raises no `FileNotFoundError`, for `EFF121` and `heki inspect` alike, while a call with `*args` or `**kwargs` keeps the row (#2183, #2210).
- `heki inspect` lists one row per call site in `callers`. A caller that also unpacks or iterates the result no longer appears twice (plain and `(iterate)`); the row names both uses (`(call, iterate)`), `callers` counts call sites, and the JSON entry gains `roles` (#2184).

## [0.32.1] - 2026-12-17

### Changed

- On the corpus of 378 projects, the default output of 0.32.1 holds the same 528 reports as 0.32.0. With every rule, the exact reports stay at 2,632 and the heuristic reports go from 15,699 to 15,698: one `EFF103` report is removed, which was false. It was a call in a loop under a `backend == "disk"` test, through an attribute that holds a Redis client only when the constructor took the other branch.
- On a large project with many contracts, run with its own configuration and baseline, `heki check` gives the same reports as 0.31.0 again. 0.32.0 gave four heuristic `EFF105` reports there that 0.31.0 did not. The comparison behind the 0.32.0 entry below ran on an older commit of that project, which did not have the code these reports came from.

### Fixed

- A method call on an attribute that holds an instance of one of several classes runs the method of a class that every store binds there only under a test of another attribute of the same object, one only the constructor binds once, only where the call's own block establishes that test, as 0.31.0 read such a call. `self._file` holding the caller's file, or a file opened only under `isinstance(self._input, PathLike)` with `_input` bound in `__init__` alone, no longer gives a heuristic `EFF105` for `self.open()` on the branch of `await to_thread(self.open) if isinstance(self._input, PathLike) else self.open()` that runs on the loop, nor for reading or closing the file elsewhere. A store under no such test, through another receiver or from another module, a namespace write, and a declared type that may hold the class keep the report (#2212).

## [0.32.0] - 2026-12-16

### Changed

- On the corpus of 378 projects, the default output of 0.32.0 holds 528 reports, where 0.31.0 held 526. The 2 added reports are exact `EFF116` reports, both true, of a test that reads only the truth of what a generator method returns, a method heki now reaches through the name a class body binds to it (#2055). With every rule, the exact reports go from 2,630 to 2,632 and the heuristic reports from 15,500 to 15,699: 211 added, 10 removed and 36 changed. Four reports name another call or recursion at the same line, one of them an exact `EFF105` report that now names the blocking call of each object a name bound on several paths may hold (#2039). They are added and removed once each, and `heki baseline upgrade` moves their entries. Two added, two removed and three changed `EFF102` reports of one project are the same reports, paired with other lines by the comparison. The other 203 added reports are new heuristic findings: 56 `MUT112`, 45 `EFF101`, 35 `EFF105`, 25 `EFF102`, 21 `EFF114`, 8 `EFF103`, 6 `EFF112`, 6 `MUT115` and 1 `EFF118`, and 111 of them are true. Most come from calls on a value of one of several classes and from names bound on several paths (#2039). Nine `EFF101` reports of one project come from where heki runs a `contextmanager` body (#2067), which also removes three reports of other blocking calls of the same functions, and two `MUT115` reports come from helpers that change the inner lists of a copy (#2119). The false ones are the 56 `MUT112` reports, which take an attribute of a parameter that a callee returns as borrowed although the caller passes an object it made (#2170), or do not let a slice argument decide an `isinstance(index, slice)` test in the callee (#2171), 12 `EFF101` and `EFF105` reports on a parameter declared with a union, where every caller passes one class (#2172), 2 `EFF105` reports on a value bound to constructions of two classes (#2173), and 22 other reports of several rules. The other removed report is a `MUT112` report of a cache item the caller removes before the change, which was false (#2118). In the other 33 changed reports, all heuristic, the message names another call, function or recursion that heki now reaches first, or counts 24 async call sites where it counted 21.
- On a large project with many contracts, `heki check` gives the same reports as 0.31.0.

### Fixed

- `MUT108` reports a change of a field of a dataclass whose decorator is a conditional expression (`@(dataclass(frozen=True, slots=True) if SLOTS else dataclass(frozen=True))`) when every branch freezes the class, as 0.30.0 did. Such a class is a dataclass when every branch is one, and each fact read from the decorator's arguments (`frozen`, `slots`, `init`, `kw_only`, `eq`) takes only what every branch passes alike: a keyword that a branch passes with another value, or does not pass, counts as a value heki cannot read, so such a `frozen` leaves the class unfrozen and such an `init` leaves its constructor fields unread. A `**` mapping passed to a `dataclass` decorator may pass `init=False`, so the fields of the class no longer count as stored on each instance unless `init=True` is passed beside it, and `MUT118` no longer reports a copy of an instance of such a class (#2068, #2152).
- `MUT114` no longer makes an exact claim through a value that a true `isinstance` test of an ABC let through and that then flows on: joined with another value after the branches (`store = x` on one branch, `store = Store()` on the other), or read from it through its class (`x.provider().items("k").append("v")`, an attribute, an item, iteration, `await`, `with`), whatever the declarations say. A class registered with the ABC need not define those members as they are declared, so such a report is heuristic. A true test of ordinary classes that leaves only their instances (`if isinstance(p, Provider):`, `if not isinstance(p, Provider): p = Provider()`) keeps the claim exact. A project class deriving from a standard library class whose bundled stubs name `abc.ABCMeta` as its metaclass or define it as a protocol (`io.RawIOBase`, `contextlib.ExitStack`, `importlib.abc.MetaPathFinder`) leaves the test open as an ABC does (#2050, #2155).
- `MUT112` no longer reports a change of what a function returns from a cache in an item of a module global (`return _cache["hosts"]`, or an object the function makes and stores there, also with `setdefault`) when the caller, in the same module, removes that item (`_cache.pop("hosts", None)` keeping nothing of what it removes, or `del _cache["hosts"]`) after the call and before the change on every path, and stores the result nowhere before the removal: nothing else holds the object then. A function that stores in the item an object it did not make, or keeps its new object in other state as well, hands out an object another holder keeps, and a removal from a global the caller rebinds or from an instance of a project class (whose `pop` may keep the item) removes nothing, so these are still reported (#2118, #2161).
- `MUT115` again reports a shallow copy handed to a helper that changes the items of the inner lists it iterates (`for group in groups: group.remove(x)`, `group[0] = v`), which the copy shares with the caller's argument. 0.31.0 left such a helper out with the helpers that change the elements as they iterate them. A helper setting an attribute of each element, or a field of a record under a constant key (`row["done"] = True`), stays unreported (#2119, #2161).
- `MUT201`: a change through a getter of an object the function makes, in a form the function's code reads as a change of the getter's result (`same_list(options_of(o)).append(1)` through a call handing its argument back, `list.append(options_of(o), 1)`, or `options += [1]` past `isinstance(options, list)`), constructs the object under `fresh-objects = "allow"` as the direct write does, and is no longer reported. So is a patch of an attribute of an instance the function has just made (`mock.patch.multiple(client, send=f)` after `client = Client()`), as `client.send = f` already was, and a new object handed to a public helper that writes it, whether or not the function read the object first. A change of an object the function is handed, or of one it kept before the change, is still reported. A call of a class by its name, also through its module (`Node()`, `node.Node()`), makes an instance of exactly that class, so whether the stores of its constructor keep their values is judged on the classes along its MRO, not on its subclasses (#2123, #2163).
- Calling a `contextmanager` generator only makes the context manager, and its body runs where the caller enters it. A call whose manager the caller only returns, stores or hands to another call no longer carries the body's effects, so `return transaction(db)` in an `async def` no longer gives an `EFF101` report for the `execute` inside `transaction`. Every rule that follows calls reads the same decision, such as `EFF103`, `EFF109`, `MUT110` and effect boundaries. Any other use of the manager counts as entering it and is reported at the call as before: `with transaction(db):`, a `with` over a name bound to it, `ExitStack.enter_context(...)`, `__enter__()`, a manager put in a list, tuple or dict the function made, or the manager used as a decorator. An `asynccontextmanager` function is reported in its own body as before (#2067, #2153).
- `EFF101`: a project subclass of a library class whose catalog tells states apart (an `httpx.Client` by its transport) no longer gets the library method's exact claim when it binds `__init__` or `__new__`, which may build the client with a `MockTransport`, or overrides the method and calls the library's through `super()`. Such a client's requests give heuristic reports, also through a helper, on a new instance and on a union of such classes, and so does a value annotated with the library class that may be an instance of such a subclass. A subclass that only adds other methods keeps the exact reports (#2064, #2156).
- A `with` on a library class whose catalog says its exit never suppresses an exception no longer counts as letting the exception through when the value may be an instance of a project subclass with an exit of its own (`__exit__` for a `with`, `__aexit__` for an `async with`, defined in the class or stored on it after its body), which may return true and swallow it. A subclass in a test module counts only for test code. A function that raises in such a `with` body before a waiting call gives a heuristic `EFF101`, not an exact one "on every path" (#2065, #2156).
- `EFF101`: a library client the project changes in ways heki does not read no longer gets the library method's exact claim. This covers a project subclass of `httpx.Client` overriding `get` and calling `httpx.Client.get(self, ...)` (read as `super().get(...)` is), one built with a `transport`, `mounts` or `proxy` argument (or unpacked options) through the constructor it inherits, one overriding a method the request runs through (`request`, `send`, the transport lookup), a `requests.Session` subclass overriding `request` or `send`, and a session subclass that gets an adapter mounted (in its `__init__` or elsewhere) that heki does not establish as a `requests.adapters.HTTPAdapter`. Such requests give heuristic reports. A subclass that only adds methods, one built with other arguments, one mounting a plain `HTTPAdapter`, and code in test modules passing a mock transport leave the exact reports of production code (#2070, #2158).
- A class decorator that stores `__exit__` (or another special method) on the class it is handed binds it on that class, as a store in the body or after it does. A `with` over a library session that may be an instance of such a decorated subclass no longer counts as letting an exception through, so a function raising in its body before a waiting call gives a heuristic `EFF101`, not an exact one "on every path" (#2069, #2158).
- A method lookup along the MRO sees what a class body binds the name to, not only its `def`s. A name bound on every path to another method of the body (`flush = close`) runs that method, so `MemoryBackend().flush()` no longer gives the `EFF101` report of the base's waiting `flush`, and `fetch = Disk.fetch` runs what the lookup on `Disk` finds. A `classmethod` or `staticmethod` read from another class (`make = Factory.make`), and a binding heki does not name (a call's result, a lambda, an import, a binding on some paths only), leave the method after it one candidate with no exact claim. A binding under `if TYPE_CHECKING:` hides nothing. `super()` past a class binding `put = None` no longer passes `super().put(fn)` on to the method after it in the private-class join (#2055, #783, #2159).
- A `def` a class body runs on some paths only (under `if sys.platform == "win32":`, in a `try` whose handler finishes the body) no longer counts as the class's method on every path. The bases' method of the name stays a candidate for the other paths, and the call is exact only when every candidate gives the same fact, so `EFF101` no longer claims that `PlatformBackend().flush()` always runs the waiting call when only the Windows branch waits. A `def` only under `if TYPE_CHECKING:` never runs: the call runs the bases' method, and the `def` still gives the call its type. Constructing a class whose `__init__` is defined on some paths, or bound to an object heki does not name, makes no exact claim either. The `__init__` that a standard library or pydantic `@dataclass` with init on, or a `dataclass_transform` decorator, generates is the class's own in the lookup, so constructing such a dataclass no longer claims that the `__init__` of its base runs, with or without a `def __init__` under `if TYPE_CHECKING:` (#2108, #2162).
- A module-level name bound on more than one path is one of its objects, not the import alone: an import and a `def` under an `if`, an import and its `ImportError` fallback, a version switch between an import and another class, and a class-body name bound to an imported class or to a nested class. An exact claim that rested on the import alone is no longer made, so an `lru_cache` decorator the module rebinds under an `if` gives no `MUT114` report. A call of such a name calls one of its objects: a heuristic report takes any of them and an exact one needs every one, so `requests.post` imported with an `ImportError` fallback that only returns gives a heuristic `EFF101`, and one whose fallback waits too an exact one. A method call on a value of one of several classes runs the method of one of them by the same rule, when the targets of each class are every implementation: a client that is `httpx.Client` or `httpx.AsyncClient` gives a heuristic `EFF101` where it gave none, and a `Session` imported with an `ImportError` fallback an exact one when both sessions wait. A local `functools.partial` object of such a name calls one of its objects, and an effect boundary with `unresolved = "report"` judges a call of one of a few such objects by each of them, where it reported a call heki cannot resolve. An `except` clause naming such a name takes an exception when every one of its classes does: `JSONDecodeError` imported from `json` with an `ImportError` fallback to `ValueError` is either, so `except JSONDecodeError` may let a plain `ValueError` through. A class defined in both branches of an `if` keeps the bases of each `class` statement, and an `except` clause naming a class on the MRO of one of them only may take it. A binding or a `class` statement under `if TYPE_CHECKING:` is none of them (#2039, #2043, #2160).
- `EFF121` and `heki inspect`: the project's own `raise` statements of an exception class no longer push a library call that raises the same class out of the ways a function keeps. A function kept four ways per class, so `raise RuntimeError` statements in a helper could hide a `Path.expanduser` call that raises `RuntimeError`, and `EFF121` gave no report at that call. A function now keeps four ways of each kind of origin per class: a `raise` of the project, a call given a value that is no constant, and a call given only constants, which fail on the environment alone. `more` says ways of a kind were left out (#2066, #2040, #2154).
- `heki inspect` no longer says `more` of a raised class when every way a callee left out is taken by an `except` clause around the call. A callee that kept four ways of a class and left others out passed its `more` to every caller, so a function that catches the class and raises it once itself listed that one way with `"more": true`. `more` now says that a way of the class that may leave the function was left out: a callee's `more` is carried over where a clause around the call lets the class through (a clause that raises it again, a clause of another class, a clause heki cannot decide) (#2077, #2157).

## [0.31.0] - 2026-12-16

### Breaking changes

- Ratchet baselines are written as version 8. An entry of a contract rule is keyed by what the code reaches, as heki names it: the member a write or read reaches, the function a call runs, the effect an effect boundary forbids (`reads-environment`, without the name of the boundary), or the module an import loads. Splitting a contract in two, merging two, reordering their targets, spelling a target another way (a glob or a table), or renaming a contract no longer makes entries fail. A report that stands for several members, such as a call of a helper that writes two attributes, has an entry for each, and a site that may reach either of several (a receiver of a union type) has one entry naming them all, joined by `|`. A report that a private helper makes at the calls of its callers is keyed as the same access made in the caller. `MUT101` and `MUT111` entries name the cached property (`Class.prop`) in `qualname`, so the functions of one file that change or read one property share its entries. A version 7 file keeps matching its own keys. After raising the pinned version, run `heki baseline upgrade` once on unchanged code: it rewrites the file as version 8 and moves each entry to the keys of the reports it held, with its group and reason. A `--update-baseline` over the whole project rewrites it too, and one that keeps entries of those rules it does not judge (over part of the project, or with fewer rules) leaves a version 5 to 7 file as it is with an error, as for a file before version 3. heki 0.30.0 and earlier cannot read version 8, so every place that reads the baseline needs 0.31.0. [Ratchet baselines](https://heki.koxudaxi.dev/adoption/#ratchet-baselines) describes the keys (#2038, #2082, #2083).

### Added

- `heki inspect --contracts` (experimental) prints every contract of the configuration with the entries of its allowing keys, counted as modules, named functions, methods, classes or attributes, and patterns. Under each contract it lists the entries that allowed nothing in the run (as `unused-allowances` judges), that name nothing (as `unmatched-contract-entries` judges), and that another entry of the same `allowed-writers`, `allowed-readers` or `allowed-callers` list covers, with the entry that covers it, each at its file and line. It counts the sites the baseline records for each contract (version 7 and later) and names the modules whose functions a list names one at a time. Run it over the whole project to see which allowances can go: another run leaves these judgments out. It changes no file. `--output-format json` writes every contract and entry under the new schema [inspect-contracts-1](https://heki.koxudaxi.dev/schemas/inspect-contracts-1.json), for a project test such as one that every allowance has a reason (#2089).
- `call-owners` `targets` take an attribute table, `{ classes = ..., attributes = "_[!_]*" }`, the table `read-owners` and `write-owners` take. In `call-owners` it names the methods the selected classes define whose names match `attributes`, so one group of such tables can be the targets of all three owner kinds: write the group once and name it (`targets = ["@host-private"]`) in each contract. `exclude` takes methods out, and `key`, also in an `exclude` entry, is a configuration error, as a call target names a method and no key. The data attributes the glob matches are no call targets, and a table that names no method is an unmatched entry. A baseline records the same keys as for the function table that names the same methods. Function tables are unchanged, and an attribute table in `allowed-callers` or `forbidden-callers` is still an error (#2045, #2094).

### Changed

- A contract rule and the default rule that report the same finding at one place give one report. An effect boundary's `EFF201` report of a blocking call takes the place of the `EFF101` or `EFF105` report of the same call through the same calls when the boundary forbids its effect, with the stronger tier of the two and the severity of the more severe, also under `fail = false`. An exact `EFF101` or `EFF105` report is taken only for a blocking call the scope's own code makes. One through helpers stays beside the boundary's, as another implementation of a method or a helper the boundary allows may make the call. An `invalidation` contract's `MUT208` report of a write takes the place of the heuristic `MUT101` reports of that write, and an exact `MUT101` report stays beside it, as an invalidator need not clear the cached property. `MUT202` takes the place of `MUT114` by the same rule, decided in the same place. A comment suppressing only the contract's report, or a run where the contract's rule does not run on the file, shows the default rule's reports as with no contract. The contract report keeps its baseline key, and an entry of a default report it now takes matches nothing, so `heki baseline upgrade` removes it (#1984, #1996, #2087, #2117).
- Contracts of one kind that report the same site give one report, which names each of them in its contract locations, and the site counts once in the baseline. Two contracts that named the same attribute in different spellings, such as a literal target and a table of attributes, printed two reports for one write. `--report-suppressed` names the target of the version 8 key, one entry for each member a report reaches, and the cached property as the function of a `MUT101` or `MUT111` report (#2038, #2082, #2083).
- A decorator written as a conditional expression is read through its branches. A fact that makes a claim stronger holds only when every branch gives it: a call binds its arguments through the decorator only when both branches hand them on, and `MUT114` makes its exact claim for a cache only when each branch is the same `functools` cache keeping results by its own arguments, so `@(cache if FAST else cache)` gives exact reports. A decorator heki reads with its arguments, such as `dataclass(frozen=True)`, counts as one heki does not know in a conditional expression, so `MUT108` no longer reports a change of a field of a class frozen that way, which #2068 tracks (#2026, #2061).
- `heki check` is faster on projects with many contracts. The namespace patterns of the contracts are indexed by module, where each module-level name was matched against every pattern of every contract. On a project of 436 files with 236 contracts, a cold run takes 3.45 s where it took 4.78 s, with 14.7 s of CPU time where it took 29.0 s, and a run after a comment edit takes 0.57 s where it took 0.82 s (#2091). The functions are matched against the contracts per file in parallel, and the main configuration file is parsed once, which takes about another second off a cold run of the same project on a loaded host (5.28 s where it took 6.43 s) (#2095).
- A `call-owners` table that selects methods by pattern (`methods = "_[!_]*"`) no longer takes time growing with the square of the selected methods when many classes have a nested class of the same name (`class Meta`). A literal dotted name such as `pkg.Model7.Builder` finds its classes by that name, not by its last name alone. 8,000 such models took 5.3 s and take 0.9 s (#2047, #2096).
- A function that tests many values one after another, with `isinstance` or against an `object()` sentinel, no longer takes time and memory growing with the square of its tests, as its blocks share the narrowed types instead of copying them. A file of four functions testing 1,000 values each with `isinstance` took 7.5 s and 1,090 MB, and takes 0.30 s and 70 MB. Reports are unchanged (#2027, #2099).
- `heki check --walk-steps` (hidden, for the analysis cost tests) also writes the entries each table of the project index, the project declarations and the call graph of a propagation hands out, so the cost tests catch a loop that reads such a table once per item, as they catch a walk without a budget. Analysis cost in the development guide says which tables count. Reports are unchanged (#1259, #2088).
- The cache format version is 12, so the first run after the upgrade analyzes again (#2038, #2082).
- On the corpus of 378 projects, 0.31.0 reports by default what 0.30.0 reports, 526 reports in both. With every rule, the exact reports go from 2,629 to 2,630 and the heuristic reports from 15,554 to 15,500: 14 added, 67 removed and 8 changed. The new findings are one `EFF103` query on every loop iteration and five `EFF105` blocking calls (one of them listed as changed), each on a value that a call returning its argument hands back (#2041), and one `MUT112` report, which is false, as the function removes the object from the cache before it changes it (#2118). Seven `EFF105` reports name another blocking call of the same function, which heki now reaches first (#2041). They are added and removed once each, and `heki baseline upgrade` moves their entries. One added and five changed `EFF105` reports are the same reports, paired with other lines by the comparison, and two count fewer other async call sites reaching their blocking call (10 where 11, 32 where 35). The other removed reports are 50 `EFF114` reports of clauses that name `RecursionError` (#2036), 8 `MUT115` reports of a copy handed to a helper (#2034), one of which was true (#2119), and an `EFF102` and an `EFF103` report on a branch that a constant argument through `transaction.atomic` switches off (#1990).
- On a large project with many contracts, `heki check` gives 7 fewer `MUT201` reports. Each was the report of a second contract at a site that now has one report naming both (#2038). No finding is lost, and the check against its baseline gives the same result.

### Fixed

- `MUT202`: a `readonly-returns` contract naming a function cached by `functools.cache` or `functools.lru_cache` (with or without arguments, also under `classmethod`) reports a change of what the function returns under the contract, so a contract with `fail = true` fails the run. The change was reported only as `MUT114`. Where `MUT202` runs on the file, its report takes the place of the `MUT114` one, with the tier, severity and failing of the run that report has, also under `fail = false`. Where `MUT202` does not run (not selected, ignored, ignored for the file), and for a change below the result that a contract without `deep = true` leaves out, `MUT114` reports as with no contract. A memo function a contract names follows the same rule: `--select MUT114` and `--ignore MUT202` no longer drop its reports, and an exact one is no longer weakened to a heuristic `MUT202` report (#1984, #2087).
- `MUT201`: a property, method or function that returns the entry under a constant key of the container an attribute holds (`return self.data["options"]`, or `return order.data["options"]` for its parameter) hands out that entry. `order.options.append(1)` is a write of `Order.data` inside an item, as `order.data["options"].append(1)` is, with the same certainty, and it matches an `Order.data["options"]` target. An object the function made itself is judged under `fresh-objects` as for the direct write. A helper that never sees the class and changes what such a getter returns writes the attribute at the call handing it an instance, as a helper changing `model.data["options"]` directly does. A getter that copies the entry or stores an entry, and a `cached_property`, hand out no entry. A contract target naming the property itself no longer matches such a write, as for a getter returning an attribute (#1985, #1994, #2113, #2087, #2099, #2117).
- The language server shows the `MUT201` report of a write outside the project (`os.environ["APP_MODE"] = ...`) that a private helper of another module makes for the function calling it, as `heki check` does, and updates it when the helper changes. `MUT201` is judged over the whole index, as `MUT203` and `MUT204` are (#2044, #2090).
- A call of a function under Django's `transaction.atomic`, bare or called with its options (`atomic(using="replica")`), or under a project `contextmanager` function applied with a call (`@traced("upsert")`), binds its arguments again, so a constant argument such as `notify=False` switches off the `if notify:` branch behind them, as in 0.29.0. In 0.30.0 a method under `transaction.atomic` gave heuristic `EFF102` and `EFF103` reports on a branch the call never takes. A decorator heki does not know, one that changes the arguments, and a conditional expression whose branches do not both hand them on still leave them unknown (#1990, #2026, #2029, #2061).
- A call of a function decorated with a span of a tracer that a module global holds (`tracer = opentelemetry.trace.get_tracer(__name__)`, then `@tracer.start_as_current_span("upsert")`, also with a tracer imported from another module), or with an instance of a project `contextlib.ContextDecorator` subclass applied with a call (`@timed()`) whose classes before that base define no `__call__`, hands the function the call's arguments. A constant argument switches off the branch it tests (`notify=False` against `if notify:`, `EFF102`), and effect boundaries see the objects the call passes (`EFF201`). A tracer of unknown value, a class with its own `__call__`, and the class applied without a call still bind nothing (#1997, #2063).
- An empty list, dict or set display passed to a function, or taken as its default, no longer decides a truthiness test there when the function changes it in place through a helper (`validate(row, errors)` appending to `errors` before `if errors:`), as it already did not for a change in the function itself. `save(row, errors=[])` in a loop is reported when that branch makes a client (`EFF102`, heuristic). A flag still decides its test, and a list handed only to calls that read it stays decided (#1998, #2063).
- A call in a `finally` body runs on every way out of its `try` (its normal end, a `return`, `break` or `continue`, an exception), and heki joins those ways before it calls the call's targets complete. A name rebound on one way out, past an `is None` test or an `object()` sentinel test that narrows it on the others, no longer makes an `EFF101` report on the call, or on a property read there, exact: the call may run another class's method, or none, and the report is heuristic. A call whose targets on one way out hold those of every other way, such as a rebinding to a subclass whose method also waits, stays exact. Every rule that reads whether a call's targets are complete reads the joined call (#2024, #2062).
- An identity test with an `object()` sentinel narrows the value it tests where it fails. After `value = headers.get("content", MISSING)` and `if value is MISSING: return`, the value is the stored one, so `MUT114` and the other rules see the cached object behind `value.fields(",").append(...)`. The same holds for `is not` with the operands either way, for `pop`, `next`, `getattr` and a helper handing the sentinel on, for `ChainMap.get` and `MutableMapping.pop` given `default=MISSING`, and for a sentinel another module binds. A sentinel is a name a module binds once, outside a loop, to `object()`, and no module binds again. A call that may give another instance of `object` (a helper declared `-> Row | object`, a stored value or attribute declared `object`) keeps it, and so does a parameter declared `object`. A test with `==` narrows nothing. This also brings back the exact `EFF101` on `job.run()` after `job = jobs.get(key, default=MISSING)` and `if job is not MISSING:`, which 0.30.0 lost when it joined the keyword default of `ChainMap.get` into the result (#1980, #2028).
- `MUT114` past a true `isinstance` test, or a class pattern, of a class whose metaclass is `abc.ABCMeta` or derives from it is heuristic, where it was exact, also past later tests of the value on the same path. Such a class passes the classes any code registers with it, so a call through the value may run the method of a registered class. This holds for a class with `abc.ABC`, a `collections.abc` class, a protocol or another standard library ABC on its MRO, one naming such a metaclass, one deriving from a library class the bundled stubs do not hold, and one whose metaclass defines `__instancecheck__` or is one heki cannot read. A test of an ordinary class, a generic class, or a class whose metaclass only makes its instances, a failed test, and a function declared `-> TypeIs[C]` keep the report exact (#2025, #2028, #2061).
- An own `get` that hands on a default annotated `Any`, `object` or a type variable (`def get(self, key, default: Any = None): return super().get(key, default)`) gives its callers the stored value, as one with an unannotated default does (#1981, #2028).
- `MUT114` reads the size of a `functools.lru_cache` from its parsed call, so a size given by position as a name (`@lru_cache(maxsize)`), a `maxsize=0` after a comment in the argument list, or an unpacked `**options` that may pass the size no longer makes an exact claim that the function's results are kept. The report is heuristic, as for `maxsize=0` on one line. The once-per-arguments fact of `lru_cache(maxsize=None)` and the cache keyed by value that `DATA102` reads take the same parsed call (#2048, #2092).
- `MUT114` and `MUT202` no longer report a change of a copy chosen by a test of a condition and changed under a test of the same condition (`data = settings(lang).copy() if preview else settings(lang)`, then `if preview: data["title"] = ...`) as a change of the shared value. The condition is a `bool`, a number, a string or a tuple, a parameter or a value set once per call outside every loop and not set again between the tests. A change under another condition, where the shared value was chosen, or under a list or dict condition that can be filled between the tests is still reported (#1995, #2117).
- `MUT112` no longer counts a value as held on a return that runs before the function stores it: a function that returns a new object early and stores it later returns a new object on that path, so its callers' changes are not reported as conditional. `heki inspect` says the same about what such a function returns (#2037, #2081).
- `MUT115` no longer reports a copy handed to a helper that changes the elements as it iterates them (`mark(leaves[at:])` where `mark` runs `for leaf in leaves: leaf.done = True`), as it did not report the same loop over the copy, also through the helpers it hands the elements or its parameter on to. A helper that also changes an element it indexes, removes or gets from a call (`leaves[0]`, `leaves.pop(0)`, `first(leaves)`), an item of a container or generator it builds or fills, or one of an item or a view (`for leaf in groups[0]`, `leaves.values()`) is still reported, also when a function it calls makes that change. A copy the function only looks items up in (`lists = dict(by_module)`, then `lists[module]` changed) is reported as before (#2034, #2093).
- `EFF101` no longer makes an exact claim for a call made while a patch the function applies is in force: a `unittest.mock` patcher decorating the function (or its class, for a method whose name starts with `test`), the `with mock.patch(...)` statement around the call, or a `monkeypatch.setattr(...)`, `mocker.patch(...)` or `patcher.start()` before it, up to the patcher's `stop()`. While the patch lasts, any name the call rests on may be bound to a double, the waiting call itself included (`@patch("time.sleep")`), so the report is heuristic, in test files and elsewhere. A synchronous function making such a call establishes no wait for the `async def` calling it. A patch of items (`patch.dict(os.environ, ...)`) binds no name and leaves the claim as it is. `EFF105`, `EFF102`, `EFF103` and `DATA101` read the same facts (#2049, #2097).
- A call of a function that returns one of its arguments as itself gives back the argument's class where it is narrower than what the function declares, for every rule that reads the class of a call's result. A raised `self._stamped(DecodeError(...))` with `_stamped(self, error: ErrorT) -> ErrorT` raises a `DecodeError`, not the bound of the type variable (`EFF124`), and a method called on what such a call returns is the method of the argument's class, so the blocking calls and queries it makes are reported (`EFF105`, `EFF103`). An `except` clause returning `cleanup(_error_with_traceback())` returns the status the inner call reports (`EFF114`). This holds through a `functools.partial` object of such a function and through a closure returning a call of one that the enclosing function binds once. A report that now reaches another blocking call first names that call, and `heki baseline upgrade` moves its entry (#2041, #2098).
- `EFF114` no longer reports a clause that names `RecursionError` (`except (ValueError, RecursionError):`, also through `builtins`), which handles the error on purpose, nor the clauses around it. A broad clause before it still takes the error first and is reported. A command line's handler that reports the error is a CLI boundary also when the exit status it returns is a member of an enumeration that mixes `int` in (`Exit.ERROR` of `class Exit(IntEnum)`, an `IntFlag`, `class Exit(int, Enum)`), and when the report or the status comes from a project function the handler calls and runs there (`return fail()`, where `fail` prints the traceback before each of its returns and returns the status, or `print_trace()` before `return 2`), in any module. A plain `Enum` bound to integers is no exit status, and a function reporting only under a flag or in a clause of its own, a coroutine only created, and a function run on a worker report nothing for the clause (#2036, #2084).
- `EFF124` counts only the exception classes a retry clause lets on. In a retry loop or a handler retry, a clause that raises the exception again unless a check names its class runs the call again only for that class, so a class it raises again is no longer reported. A check is `isinstance` (also under `not`, `and` and `or`), a class pattern of `match`, or a call of a `TypeGuard` or `TypeIs` function, and a failed `isinstance` of a project class rules that class out (`if isinstance(error, Fatal): raise` before going round). The check may go through a project function the clause passes the exception to: a helper that returns `None`, or a false value, unless the exception is of a class (`if plan(error) is None: raise`, `if not retryable(error): raise`), and a helper that gives the exception back unless such a test holds (`failure = broken(error)`). Only a check of a project class with no metaclass, ABC or protocol on its MRO (a `Generic` base is fine), whose name holds no other class on some path, stops a class. A builtin or library class decides nothing, as it may be an alias of another on some Python versions (`asyncio.TimeoutError`), and neither does a call of a `functools.partial` object or of a function its module binds again on some path (#2035, #2085, #2086).
- `EFF121` and the other readers of the raise facts (`EFF124`, `heki inspect`) follow an exception out of a `with` statement to the `except` clauses of the `try` around it, where they took it to leave the function at the `with`. A `contextlib.suppress` manager takes its classes as an `except` clause would, also given a tuple (`suppress((KeyError, IndexError))`), and one given a `*` argument may take any class. A clause that stores its exception and raises it after a loop of attempts (`last_error = exc`, then `raise last_error`), or raises `exc.with_traceback(...)`, hands it on, as `raise exc` does, also without a `with`. heki keeps at most four ways up for each class a function raises, and the ways inside such a `with` no longer fill them, so a call outside any `try` that they hid is reported (#2031, #2078).
- `EFF121` no longer reports `LookupError` for `bytes.decode` and `str.encode` called with an encoding and an error handler heki can read (left out, or constants), as only an unknown codec or handler raises it. A catalog `raises` row may name the arguments that cause its exception, and then counts only where one of them is given a value that is no constant, by keyword or by position (an unbound call such as `str.encode(text, name)` counts the receiver as the first argument). `text.encode()` still reports `UnicodeError` (#2032, #2079).
- `DATA102` and `DATA103` read the type a value has at the site. A JSON value narrowed to one kind (`isinstance(v, str)`, `case str() as name`, `case [*_] as items`, `type(v) is not int or v != 1`), declared so (`name: str`, `items: Sequence[Any]`), compared with a module's `frozenset` of strings, or held beside its type (`(type(v), v)`, `(type(v).__name__, v)`, also through a helper) is no longer reported, so the rule page's own "Use instead" example is quiet. A value narrowed to `bool` and compared with `1` is still reported, `isinstance(v, int)` still takes a boolean, and the items of a list or dict still merge. Sequence and mapping patterns of `match` now narrow their subject on the matching branch, as `isinstance` with the container classes does (#2033, #2080).

### Documentation

- The governance page has a section, A summary of the contracts, on `heki inspect --contracts`, with a project test that checks that every allowance has a reason (#2089).
- The Advanced keys page shows one group of attribute tables as the targets of `read-owners` and `call-owners` (#2045, #2094).
- The `EFF121` rule page says how a `with` statement and `contextlib.suppress` count, and that heki cannot prove that a file the run wrote itself, or JSON it rendered itself, is safe input. Such a report stays: catch the exception near the call, or turn the rule off for that code (#2031, #2032).

## [0.30.0] - 2026-12-15

### Breaking changes

- Each contract key, value and form has one spelling. The spellings this release removes, listed below, are configuration errors that fail every command reading them with exit code 2, and the help of each error names the new spelling. A renamed key or value is reported one at a time, and the removed forms of names come out together in one error with the new spelling of each entry. [Migrating contracts](https://heki.koxudaxi.dev/contracts/migrating/#from-heki-029) lists every renamed key, value and form with what to write now, and the steps in the order to apply them. Rewrite the configuration first, as `heki baseline upgrade` runs a check that refuses the old spellings, then run `heki baseline upgrade` once on unchanged code. It moves the baseline entries whose key holds a renamed target, token or contract name to the new key and keeps their group and reason ("re-keyed, target changed") (#2012).
- `import-boundaries` takes one key for what a contract leaves out, `exclude`, in place of `exempt-importers` and `ignored-imports`. A module pattern in `exclude` names importers the contract does not judge, and an import pair table (`{ importer = "pkg.cli", imported = "pkg.db" }`) names an import it accepts, in one list. A contract that sets `exclude` replaces the `exclude` of `[tool.heki.import-boundaries-defaults]`, so where the defaults table set one of the old keys and a contract the other, the contract lists the entries of both. The reports and baseline entries of `unused-allowances` and `unmatched-contract-entries` name these entries as entries of `exclude` (#2012).
- `exempt-writers` of `invalidation` is now `allowed-writers`, with the same entries, as in `write-owners`. `heki inspect` gives such a function the role `allowed-writer`, where it gave `exempt-writer` (#2012).
- The `classes` key of function tables is removed. The classes go into `subclasses-of` by their full dotted name (`{ subclasses-of = ["pkg.Base"], methods = "run" }`), which takes in their subclasses as `classes` did, the methods into `names` by their qualified name (`{ names = ["*Host.run"] }`), and a selection by a class decorator (`classes = { decorated-with = [...] }`) into the new `decorated-with` key of the function table. A function table with `classes` is a configuration error whose message shows these tables (#1974, #2012).
- `references = "reads"` of `call-owners` and `effect-boundaries` is now `references = "all"`, which counts the same uses of a target's value (#2012).
- No colon form is left in contract names, as the two forms 0.29.0 kept are written as tables now. A name of the namespaces of the modules a glob names (`pkg.*:REGISTRY`) is a table of module names, `{ modules = ["pkg.*"], names = ["REGISTRY"] }`, in the `targets` of `write-owners` and `read-owners` and in `forbid-writes`, `forbid-reads`, `allow-writes` and `allow-reads`, and `pkg.su*:*` is `{ modules = ["pkg.su*"], names = ["*"] }`. The reports name the table as written. `module:[!<]*` and `pkg.*:[!<]*` in the `scopes` of a `lint.inline-suppressions` allow table are function tables of `modules`, `names` and `exclude`: `{ modules = ["pkg.core"], exclude = ["pkg.core.<module>"] }` allows the comments in every function and class body of `pkg.core`, and not in its module body. `pkg.*:*` and `pkg{,.*}:*` in a key that names attributes are `pkg.*`, which also names the names `pkg` itself binds. Each old form is a configuration error whose help shows what to write (#1842, #2012).
- A contract without `name` is named by the first entry of its subject (`targets`, `scopes`, `importers`, `entry-packages` without `importers`, or `producers`), with ` +N` for the N other entries, as `pkg.models.Order.status +2`. A group counts as one entry, written `@name`. Reports, the `contracts` of baseline entries and the `contracts` of the unmatched entries in the JSON of `heki recommend` named such a contract by its position before ("the `write-owners` contract at position 2", `#2`). Two contracts of one kind with the same name, one of them named this way, are a configuration error that asks for a `name`. The `EFF201` target of an effect boundary starts with its name, so `heki baseline upgrade` moves the `EFF201` entries of a boundary without a name to the new name. Two boundaries without a name that forbid the same call each report it now, and their shared entry moves to both, also when one of them got a `name` since (#2012).
- The `forbid` token `writes-environment` is now `writes-environment-variables`, as it forbids changing the environment variables only, and its reports name the new token. An effect boundary files each report under the `forbid` token that forbids what it reports: an import probe is reported under `import-probes` also where the boundary forbids `reads-environment` too, which took a function's probes into its own report before. A function that probes an import and reads the environment has one report under each token, so adding either token no longer changes the reports of the other. `heki baseline upgrade` re-keys the entries whose report now has the new target, and records the probe report of a function that also reads the environment, which is new, in the group `heki-<version>` for review (#1959).
- The keys of a contract that take one of a few words (`references`, `unresolved`, `fresh-objects`, `attribution`, `own-receiver`, `targets-call-each-other`, `reach`, `type-checking`, `module-reads`) are checked when the configuration is read, in every contract and every defaults table of the main file and the included files. A wrong value in a contract of a rule that `--select` leaves out, or in a defaults table whose key every contract sets itself, is now a configuration error, and so is a removed value or form there (`references = "reads"`, `pkg.mod:name`, `pkg.*:NAME`). A value a contract takes from its defaults table is still reported at the defaults table, and the language server gives the same error when it loads the folder (#1976).

### Added

- The `forbid` token `reads-environment-variables` forbids reading the environment variables of the process: a call of `os.getenv` or `os.getenvb`, and a read of `os.environ` or `os.environb` (an item, `get`, a loop over it, `in`, `copy`, `items`), in a scope function or in a function it calls. It is a part of `reads-environment`, which also forbids reading the platform, the interpreter and the installed packages, and with both listed each read is reported once, under `reads-environment`. A boundary on the environment variables alone forbids `reads-environment-variables` and `writes-environment-variables`. A boundary that lists these functions and names in `forbid-calls` and `forbid-reads` can forbid the token in their place, with one report for each function where the lists gave one for each name read (#2012).
- Function tables take `decorated-with`: the functions carrying one of the decorators and the methods of the classes carrying one, each decorator named by the object it is bound to, as in class tables (`{ decorated-with = ["pkg.registry.register"], methods = "run" }`). It selects the methods of the marked classes alone, and a table with `subclasses-of` names their subclasses. The scopes of `lint.inline-suppressions` refuse it, as they refuse `subclasses-of` and `methods` (#1974).
- `readonly-returns` takes `message`, the help of every `MUT202` report of the contract, before the advice to change a copy, as the other contract kinds do (#2012).
- An `import-boundaries` contract with `reach` whose walks stop at their budget before every importer is judged gives a warning at the contract, with the number of importers judged and the number left, as these get no report. The warning does not fail the run. It is written to stderr in every format, is an annotation in GitHub output and a notification in SARIF output, and the language server logs it when it loads the project (#2012).
- A contract that sets `unresolved = "report"` (or `"unique"`) while the rule it reports through is not selected (`MUT205` for `write-owners`, `MUT206` for `read-owners`, `MUT207` for `call-owners`, `IMP202` for `import-boundaries`) makes `heki check` warn, naming the code to select. The setting changed nothing and said nothing before. `heki check --watch` prints the same warning on start and on each configuration reload (#1846, #1913, #1905, #1932).

### Changed

- The importers of an `import-boundaries` contract with `reach` share their walks. One walk back from each module the contract reports gives every importer its chains, where each importer walked the modules it reaches on its own. Thousands of importers that lead through each other to a forbidden module are now each reported (of 2,000 such importers, 729 were reported before), with the same reports where the walks finished before (#2012).
- The help of a removed form says more about the code the new form selects. For `module:Class` in a list of code (`allowed-writers`, `allowed-callers`, the scopes of an inline-suppression table) it says that `module.Class` also allows the methods of the class, and writes the table that keeps the class body only. For `module:*` in `scopes` and `allow-calls` it no longer lists `module.<module>.<locals>.*` among the entries to write, as a module body without nested code has no such scope and the entry then failed `unmatched-contract-entries = "error"`, and it names the entry in a note for modules whose body has nested code. For `module:*`, `module:[!<]*`, `pkg.*:*` and `pkg.*:[!<]*` in the `scopes` of an effect boundary it says that the table it gives also checks the class bodies, which the colon form left out, and names the table that leaves the body of one class `C` out again and keeps its methods, `{ modules = ["module"], names = ["C"], exclude = ["module.C.?*"] }` in the table's `exclude` (#1842, #1954, #1955).
- `heki baseline upgrade` pairs the entries that match no report with the new reports in linear time. A baseline of 40,000 entries took 6.3 s and takes 1.1 s now, and the file it writes is the same (#1975).
- A function table is matched against the project once per check and shared by every contract that names it, through a group or written out. A check whose layer groups are function tables used by many contracts runs about as fast as with the same groups written as module lists (#1958).
- `heki recommend` gives the calls on a lambda's parameters the reason `lambda-parameter` instead of `unannotated-parameter`. A lambda's parameter cannot be annotated, so the advice is to type the parameter of the callable the lambda is passed to or to name its classes in a `lambda-parameters` table, and the "annotate the parameters" takeaway no longer counts them. A lambda that is no argument of a call (`return lambda q: q.go()`) gets the reason `unpassed-lambda-parameter`, with the advice to use a named function with an annotated parameter. A lambda that reaches a call through a conditional expression is an argument of that call (#1847, #1913, #1925, #1905, #1932, #1963).
- A helper that calls its parameter directly, and makes no call that can add to its facts, no longer sends the analysis back to its callers, so a function passed through one helper to many callers takes work linear in the callers (#1866).
- The parser crates are pinned to the 0.17.7 tag. Reports are unchanged on the corpus, except one `invalid-syntax` report of an unclosed bracket, which now points at the line where the bracket stays open (#1823).
- The cache format version is 11, so the first run after the upgrade analyzes again (#2012).
- On the corpus of 378 projects, 0.30.0 reports by default what 0.29.0 reports, 526 reports in both, one `invalid-syntax` report at the line of the unclosed bracket (#1823). With every rule, the 2,629 exact reports are the same, and the heuristic reports go from 15,530 to 15,549: 85 added and 66 removed.

### Fixed

- `subclasses-of = ["typing.Protocol"]` in a class, attribute or function table also selects the protocols based on `typing_extensions.Protocol`, and `subclasses-of = ["typing_extensions.Protocol"]` those based on `typing.Protocol` (#1957).
- A configuration error inside a contract table names that table when tables of other kinds sit between the tables of its kind (#1826, #1833).
- A configuration error in an entry that a group writes into a list (a selector table the key does not take) is reported at the group entry in the file that defines it, an included file too, and no longer at a line of the main file that the folded text had (#1956, #2002).
- `unused-allowances` on an `import-boundaries` contract with `reach` reports an `allowed-imports` entry naming a name that a `from` import takes (`json.loads`) when nothing the contract would report lies past the walk step it stops. Such an entry counted as used at every step it stopped. It is now judged past the step with the contract's allowing keys empty, as at a statement, and the judgments of a contract's walks share one budget, past which the entries count as used. The imports page says when such an entry counts as used (#1739, #1915, #1917, #1941).
- `EFF201` follows an object a scope passes to an unannotated helper parameter by the class the call passes, under every `unresolved` setting. A scope passing a `Parser` to `def read_it(x): return x.results` reports a forbidden read of `Parser.results`, a forbidden write through such a helper is reported once, and a method the helper calls on its parameter (`def reset_it(x): x.reset()`) is followed into `Parser.reset`, also where the boundary skips unknown calls. A helper's store of an entry (`x.results["locked"] = 1`) is reported at the same target under either setting, so a baseline keeps its entries when the setting changes, and `unresolved = "report"` only adds the reports of what the boundary cannot judge. A call passing an object of unknown class keeps its own report (#1844, #1845, #1850, #1901, #1853, #1854, #1936).
- `EFF201` judges each key (or `setattr` name) that several calls hand a helper with the object the same calls pass beside it. A forbidden key passed only beside a new object is no longer reported as a write to the scope's own object (typed helper) or as a write under a key heki cannot tell (untyped helper), also when one call fixes the key and its caller passes the object, or the other way round. Where the calls pass only known keys and none of them is forbidden, the write is judged under each of them, and an allowance naming one counts as used (#1924, #1939, #1965).
- `EFF201` judges a helper parameter annotated with a union of classes (`x: Extras | Cache`), under each key or `setattr` name the calls pass, only as the member the object passed beside it is, when heki knows the object's class (a module-level instance, a parameter annotated with one class, an untyped relay passing it on). A key passed only beside a `Cache` is no longer reported as a write of `Extras.values[key]`. An untyped helper behind such a parameter takes the object's class the same way, so a write reported on an object of unknown class names the class's entry or goes away. An object of unknown class, one passed as a base of the member's class and one passed to a protocol keep the report. A scope reaching one forbidden write through several chains of calls is reported with a chain of the fewest calls, with the same target and baseline key (#1928, #1929, #1968).
- A call of a decorated function binds its arguments to the function's parameters only when every decorator hands the function the arguments as the call wrote them: `staticmethod`, `classmethod`, the `functools` caches, `contextmanager`, an offloading decorator the catalog knows, and a project decorator that returns the function, or a wrapper calling it only as `fn(*args, **kwargs)` (after the wrapper's own positional parameters), also from a decorator factory. A decorator that may pass other arguments, such as one calling `fn(Session(), *args, **kwargs)`, no longer ties the caller's arguments to the wrong parameters. `EFF201` reported reads and writes of the caller's object there that never happened, and with `unresolved = "report"` it now reports that it cannot tell the class there (#1900, #1919).
- With `fresh-objects = "allow"`, `EFF201` no longer reports a method writing an object that a function without parameters made and nothing kept yet, as in `Node().set_value(True)`, `Node().put("flag", True)` through `setattr`, `Node().set_flag()`, or `make().set_value(True)`. A function with a parameter already judged these calls so. An object kept before the call is still reported (#914, #1856).
- `EFF201` reports a write to a shallow copy whose state restoration runs a descriptor that hands the copy to other code, such as a `__dict__` descriptor that stores it in a shared list. Such a copy is no longer taken as a fresh object (#1862, #1868).
- A call of an `operator.attrgetter` or `operator.itemgetter` object made with constant arguments is no longer a call heki cannot resolve. It reads the attributes the getter names of the value it is called with, wherever the getter is made and held: a module constant (also of another module), a local, an attribute, a dict, inline, or the `key` of `sorted`, `min`, `max` and the other builtins that call it on each item. A dotted name reads each attribute on the way, a property it names runs its getter, and `EFF102` and `EFF103` account for a cached property it reaches. An `itemgetter` runs the subscript of its argument, also when it is awaited with a single key known only at run time. `EFF201` `forbid-reads` and `MUT203` see these reads, and `EFF201` with `unresolved = "report"` stops reporting the call. A getter made of a name computed at run time stays unresolved, and a parameter declared `attrgetter[...]` is a read under a name heki cannot read (#842, #1863, #1858, #1869).
- A getter object a class body binds once (`KEY = attrgetter("name")`) and no code stores again reads what it names, as a module constant does, called on an instance (`self.KEY(row)`), on the class (`Table.KEY(row)`, `cls.KEY(row)`) or handed on as a key (`min(rows, key=self.KEY)`), for `MUT203`, `MUT114`, `EFF201` and every rule that follows calls and reads. An attribute a method or the module stores again, one stored on an instance of a subclass inheriting it, one a subclass defines as a method, and a dataclass field stay calls heki cannot resolve. A store on an instance of such a subclass now also leaves a class attribute naming a function or holding a `functools.partial` open (#1851, #2007).
- `EFF102` and `EFF103` report a lazily created client or query in a loop that resets it through a project call before the lookup (`for job in jobs: self._drop(); self.conn().send(job)`), as they did for the same reset written in the loop body. This covers `close(pool)`, `del self.conn` for a cached property, a helper that calls the one resetting, a module global reset by a function of another module, the loop's own lazy initialization (`self._drop()` before `if self._conn is None: self._conn = connect()`), a helper that resets and raises only on a failure or stores only on the other arm of an `if`, a reset through a bound method held in a variable (`drop = pool._drop`) or a `functools.partial` object holding the object, and an object constructed through a module (`pools.Pool()`). A reset after the loop, one a flag switches off, one followed by a call, a new connection or a `raise` before the helper returns, a reset of another object, and a reset and a lookup on the two arms of a test of a parameter still leave the client made once across the loop (#1806, #1914, #1921, #1916, #1942, #1964).
- `EFF102` reports a method that sets an attribute to `None` right before its own lazy test (`self._conn = None` then `if self._conn is None:`), which makes the client on every call, as it did for the same shape with a module global (#1827, #1916).
- `EFF102` and `EFF103` no longer report a lazily created client or query in a loop whose only reset is followed by `break`, `return` or `raise` (`except sqlite3.Error: self._conn = None` then `break`), also inside a `with` block or a nested `try` when nothing between them can raise, as no next iteration makes it again. A reset followed by `continue`, one that falls through to the next iteration, and one that leaves only an inner loop of a loop that goes round still count. A `None` stored in a `functools.cached_property`, or in an attribute a `hasattr` test keeps, no longer counts as a reset, as the next read returns `None` without making the client again. Only deleting it does (#1902, #1914, #1922, #1918, #1942, #1964).
- `EFF117` again reports a write made after a thread object is handed to a project function that starts it (`self._begin(t)`, where `_begin` calls `t.start()`), as 0.28.0 did. A thread object the function made and starts nowhere itself starts at the call it is handed to, and the callee runs after that start. An object the function starts itself is started there, not at a call it was handed to before (#1773, #1838).
- `EFF117` no longer reports a write in a lazy initialization (`if getattr(self, "_pending", None) is None: self._pending = {}`, also `if self._pending is None:` and `if not hasattr(self, "_pending"):`) that no built instance can take: the constructor of the class and of every subclass binds the attribute on every path, every method binds it only to an object it makes, and nothing sets it to `None`, deletes it (also through `__dict__` or from another module), or binds it at class level. A truthiness test, a constructor binding it on some paths only, a dataclass subclass whose generated constructor skips the base class's, a class pickle may rebuild without the attribute, and code running while the instance is built stay reported (#1269, #2000).
- `EFF117` no longer reports a lazy initialization of an attribute every built instance holds for a class deriving from `abc.ABC`, `Generic` or `Protocol`, as class-level bindings are now looked up past those bases for every rule that reads them, nor when the constructor binds a parameter annotated with a class that leaves `None` out and has no `None` default, or a value a test finds set (`pending or {}`, `pending if pending is not None else {}`, the fall-through past `if pending is None: pending = {}`). A parameter whose annotation allows `None`, also through a type alias of any module or a `None` default, one annotated `object`, `Any`, `Hashable` or a protocol of the project, and one whose default is a name stay reported. A parameter annotated with a type alias that another module defines as allowing `None` is no longer taken as an instance of the alias's class by the rules that read parameter annotations (#1952, #2003).
- `MUT121` takes a copy made with `Cls.__new__(Cls)`, `self.__class__.__new__(self.__class__)` or `object.__new__(Cls)` in an instance method or a function of the class's module as an instance built without `__init__`, as it took `cls.__new__(cls)` in a class method, and `EFF117` no longer takes the attributes such a copy leaves out as held by every instance (#1953, #2003).
- `EFF112` reads a sort key named by a function of the same module as it reads a lambda. `sorted(cycles, key=rank)` with `def rank(c): return len(c), c` tells every pair apart and ends the set's order, and a function returning an entry's name on every path sorts one directory's listing by name. A name the project binds to another object, a function a decorator replaces, a function of another module, and a function with a path that returns no value still count as keys that may tie. `EFF112` checks each definition of a sort key in the module, so where one branch of a platform check defines a key that allows ties, it reports them whichever definition comes first (#1821, #1848, #1837, #1852).
- A constant argument decides an `isinstance` test of a project class whose bases are project classes without a metaclass or builtin classes: `wait(3)` no longer reaches the `time.sleep` under `if isinstance(x, Job):`, and `None` no longer passes `isinstance(error, Failed)` for `class Failed(Exception)`. A literal default, a display, and a constant a parameter is rebound to decide it too. A test of an ABC, a protocol, or a class with a metaclass stays open (#1802, #1838).
- `MUT101`, `MUT111` and `MUT107` follow a `self` call into a method that a class body installs from another class (`read = Source.read`). The attributes it reads count on the instances of the class installing it and of its subclasses, as those of a method the class defines do, so a write of one is reported (#1813, #1839).
- `MUT101` and `MUT111` take the cached property that the instance's MRO finds first. A class attribute holding a value earlier in the MRO (a mixin's `is_searchable = True`) replaces a `@cached_property` of a later base, so methods running only on instances with it are no longer reported against that property, and a property or method such an attribute replaces adds nothing to what a cached property or a `__hash__` (`MUT107`) reads through `self`. `MUT111` reports a reader only for a write whose attribute the cached property reads on an instance of a class that runs the reader, so a reader is no longer reported when the property reaches the attribute only through a sibling subclass or a subclass that replaces the reader (#1817, #1818, #1840).
- `MUT101` and `MUT111` report stale writes and reads when a mixin binds a cached property's name on one branch only or under `if TYPE_CHECKING:`. A class attribute replaces a later definition only when the class body binds it on every normal exit, and opposite branches that each replace one of two getters stop the report only when both lookups pass through the mixin. An assignment that can hide a writer leaves `MUT111` heuristic unless another writer establishes the claim. `MUT107` and `EFF117` read the same (#1849, #1859).
- `MUT111` takes the definition of a writer that class creation leaves bound, so a binding such as `reset = None` before the method no longer makes the writer uncertain. A conditional binding, or a second definition that may hide the writer, keeps the read heuristic (#1878).
- `MUT101` and `MUT111` are heuristic for a writer behind a decorator that may wrap it in code of its own, such as a wrapper that clears the cached value after the method returns, or an imported decorator heki does not read. `typing.final`, `abc.abstractmethod`, `staticmethod`, the builtin `property` with its setter and deleter, and `functools.cached_property` keep the reports exact (#1891, #1910).
- `MUT101` and `MUT111`: a loop over string constants that removes the entry of each item from the instance `__dict__` keeps clearing it when its body also calls `self.__dict__.update(...)` with keywords or a display whose keys name other entries. A keyword naming one of the removed entries, a `**` mapping, or a mapping whose keys heki cannot list still counts as storing it back (#1785, #1857).
- `MUT107` skips a store of a key that a `not in` test found missing (and `setdefault`) only when `__hash__` reads the dict by item alone, as `MUT101` does for a cached property. A hash over the dict's items, its length, or its keys sees the new key, and the store is reported (#1832, #1857).
- `MUT101` asks which `get` or membership test runs on a dict before a literal key rules out a read or makes one definite, as a `dict` subclass that overrides `get` or `__contains__`, or inherits such an override, may read another key than the one the caller passes (#1861, #1867).
- `MUT101` and `MUT111`: a literal key of `get`, `in` or `setdefault` no longer keeps the reads of a dict apart when a project subclass of `dict` derives from a class outside the project that may define these methods (`class Options(LibraryMixin, dict)`), and such a `setdefault` or item store is no longer a plain write, so the report is heuristic. A builtin type, `typing.Generic`, `abc.ABC`, the standard-library dict classes (`OrderedDict`, `defaultdict`, `Counter`), and a standard-library base whose stubs do not define the method (`enum.Enum` defines no `__iter__`) still count as the builtin itself. The same holds for the rules that ask whether a project subclass replaces a builtin container's method (`MUT110`, `MUT114`, `OPT113`) and for `EFF109` on a lock class the project derives from. A `**kwargs` parameter is a `dict` whatever its annotation says, so a field holding it keeps its keys apart, and rebinding such a field gives an exact `MUT101` report as for a field annotated `dict` (#1894, #1906, #1989).
- `MUT111` no longer reports a read of `self.prop` in a method that removed the entry just before it (`self.__dict__.pop("prop", None)`, then `return self.prop`), as the getter runs again at the read, nor a later read of the value it computed. A read that may find only a value stored back after the removal, or one a write or call since may have made stale, is heuristic. `getattr(self, "prop")` and `hasattr(self, "prop")` after the removal run the getter as `self.prop` does, and a membership test counts only where the branch takes it with no code run in between (#1892, #1909, #1927, #1966).
- `MUT101` and `MUT111`: a store that may put a value back under a cached property's name after its entry was removed, in a removal loop or after a removal (`self.__dict__.update(other)` with keys heki cannot list, `update(prop=v)`, an item store, `setattr`), gives a heuristic report, never an exact one. The store without a loop was taken as leaving the entry cleared and gave no report (#1893, #1909).
- `MUT101` and `MUT111`: a `try` around `del self.prop` whose handler takes the error of an absent entry (`except AttributeError:`, `except (AttributeError, KeyError):`, `contextlib.suppress(AttributeError)`, `except KeyError:` around `del self.__dict__["prop"]` or `self.__dict__.pop("prop")`) counts as a removal on the handler's path too, as the removal raises only when the instance holds no value. A write after it is no longer reported, and a read after it runs the getter. Code before the removal in the same `try` that may raise still brings the old value to the handler (#1897, #1933).
- `MUT101` and `MUT111`: `delattr(self, "data")` and `object.__delattr__(self, "data")` remove the entry as `del self.data` does, and a removal under `if "data" in self.__dict__:` (or `in vars(self)`, or after `if "data" not in self.__dict__: return`) leaves no value on the path where the test fails. A write before them is no longer reported, in the writer or through a helper it calls, and a read after them runs the getter (#1904, #1933).
- `MUT101` and `MUT111`: a `self` call covers a write, or makes a later read fresh, only when its method removes the cached entry on every path on which it returns normally. A read after a call of a method that removes the entry whenever it returns (`self.reset(); return self.data`) runs the getter, as after the removal written in the reader, and is no longer reported (it was an exact report). A helper that removes the entry on some paths only (`if force: self.__dict__.pop("config", None)`, an early `return` before `del self.config`), or whose code heki cannot see, left the write before it unreported: it is now reported, heuristic, and a read after it is kept. The same holds for a private helper whose callers remove the entry and for a subclass method that removes it after calling the writer through `super()` (#1898, #1903, #1933).
- `MUT101` and `MUT111`: a `self` call of a method that removes the entry and reads the property again may change what the getter reads (an `_apply_overrides()` that reads `self.config` and rebinds `self.path`), so a later read stays reported, heuristic, as after any other call. 0.29.0 reported the method's first read, exact. A read after such a call (`refresh()`) followed by a write or call that may change what the getter reads is reported, heuristic, and a write after the call is reported, as the call returns holding the value it computed. A private helper is no longer taken as covered by a caller that calls it holding a value it computed again after its removal (#1912, #1934, #1935).
- `MUT101` and `MUT111`: a write or read after a `self` call that may leave a value no getter computed in the cached property's entry is heuristic: a helper storing `self.__dict__["prop"] = value` or `self.prop = value` (called directly, or after a removal), `setattr(self, name, value)` or `self.__dict__ = state` in a helper, a call that clears the namespace and updates it with keys heki cannot list, and a loop that pops names and stores some back. A store in the namespace earlier in the writer itself counts the same. A read after a `self` call of a decorated method, or of a method whose paths heki runs out of steps to walk, is heuristic too. These were exact reports (#1912, #1940, #1966).
- `MUT101` and `MUT111`: a function a method hands its instance to as the first argument (`invalidate(self)` with `obj.__dict__.pop("config", None)` or `del obj.config`) and that removes the entry on every path counts as removing it at the call, as an inline removal does. This also holds for a removal under the name the function's parameter takes (`obj.__dict__.pop(name, None)`) where the call passes the name as a string or leaves a literal default, and for a function that hands the instance on to such a function. A write before such a call and a read after it are no longer reported, nor the reads after a method that makes such a call. A function that removes the entry on some paths only, raises before its removal, takes a name heki cannot read, or has a default that differs between its definitions makes the reports heuristic, and one that removes another entry keeps them exact. This removes false exact `MUT111` reports (#1951, #2005).
- `MUT114` and `MUT202`: a call of an `operator.attrgetter` or `itemgetter` object made with constant names or keys gives what the reads it makes give, with the tier of the plain read. `attrgetter("child.items")(root)` reads what `root.child.items` reads, `itemgetter("a")(row)` what `row["a"]` reads, and a getter applied to a shared value (`itemgetter("hosts")(load_config())`, `attrgetter("hosts")(settings())`) changes what is below that value, as `load_config()["hosts"]` does. A getter of several names or keys returns a new tuple whose positions are not told apart (#1961).
- `MUT114` and `MUT202`: a subscript `obj[key]` of an object whose class defines `__getitem__` gives what that method returns and runs what `obj.__getitem__(key)` runs, and is judged as that call is. A change of what a `__getitem__` that fills a memo hands out is reported, also when the subscript is bound to a local first or returned by another function, and each position of a tuple the method returns keeps its own origin (`row["a"][0]`). The report is exact where the class's own `__getitem__` is the one that runs (no subclass defines another), and heuristic otherwise. `MUT112` reads such a subscript the same way, so a subscript over a base `__getitem__` handing out its memo and a subclass building a new list is reported like the call (#1944, #1946, #2007).
- An unpacking (`first, second = rows`, `first, *rest = rows`), a `for` loop, and a comprehension over an instance of a project class that takes `__iter__` from `Sequence` count the `__getitem__` call `Sequence.__iter__` makes for each item. `MUT114` reports a change of an item a cached `__getitem__` returned through any of them, and `EFF101` a blocking `__getitem__` reached there. Where a subclass defines its own `__iter__`, the call is one candidate and the report is heuristic. A sequence pattern over a class with its own `__iter__` no longer counts a `__getitem__` call Python does not make, so its false heuristic `MUT114` and `EFF101` reports are gone (#1949, #2006).
- An item an unpacking or a sequence pattern without `*_` takes has the class iterating the subject yields, as a `for` loop's target does, where it had the class `__getitem__` returns. A `list` subclass whose `__getitem__` wraps its items no longer gives an exact `MUT114` on the wrapper's cached method. An `__iter__` that only a project subclass defines, where the class takes it from a library base, gives heuristic reports, also in a `for` loop. A value a mapping pattern takes from a `dict` subclass with its own `__getitem__` has the class its base declares (`class Headers(dict[str, Header])`), the value `dict.get` reads. Over a class with its own `get`, the value is what the call of that `get` gives, as for `clients.get(key)`. Both remove false exact `MUT114` reports (#1979).
- A lambda called with a keyword for a later parameter (`add(src=override)`) keeps the class of its own default for an earlier one, where it took a later parameter's default. This removes a false exact `MUT114` and restores a true one (#1979).
- A `dict` subclass's own `get` without a return annotation that hands back `super().get(key, default)` or `dict.get(self, key, default)` gives its callers the value the base declares (`class Headers(dict[str, Header])`), joined with the class of the default a call passes. `MUT114` and the other rules now see the cached object through `headers.get("content")` and through a mapping pattern (`case {"content": row}`), which Python reads by that `get`. The same holds for an `OrderedDict`, `defaultdict` or `Counter` base, whose `get` is `dict.get`. A default passed by keyword to `ChainMap.get`, to `get`, `pop` or `setdefault` of a `MutableMapping`, or to `OrderedDict.pop` joins the value the call returns, so `chain.get("content", default=fallback).fields(",").append(...)`, which hands back `fallback` of another class when the key is missing, is a heuristic `MUT114` report where it was exact (#1973, #2004).
- `OPT113` decides whether advancing the inner loop runs project code from the classes the iterated container may be, where it asked about every builtin container: a project subclass of `str` with its own `__iter__` elsewhere in the project no longer makes a join over a list heuristic. For each builtin operation on an item, it asks whether a project subclass of the item's classes defines the method the operation calls: unpacking (`for key, name in rows`) `__iter__`, a subscript `__getitem__` or `__missing__`, a membership test `__contains__`, `reversed(...)` `__reversed__`, and a list or dict method handed a value the rule follows that method. Such a subclass makes the report heuristic instead of exact. A subclass defined in a test module does not count for code outside the test modules, and a container the function makes itself (a display, a comprehension, `list(...)`, `list[str]()`, or one of these on each branch) is the builtin, whatever a subclass defines (#1989).
- The annotations of a command count as read while the module loads where the module runs the application then, for a library whose catalog rows say that it reads the annotations of a registered function only when it is used: a call of the application (`app()` at module level, also under `if __name__ == "__main__":`, through a module global bound to it, or in a function the module body calls) or a call it is handed to. A call of a library function the catalog says reads the annotations of what it is passed (`typing.get_type_hints(main)`, `inspect.signature(main)`), made while the module loads, counts the annotations of the module's function it is handed as read then. A lazy import such an annotation names may load there and shows as open instead of lazy, and `IMP101` and the import-cycle help no longer offer to move an import such a read needs into a function or make it lazy (#1801, #1895, #1907, #1908).
- The import-cycle help of `IMP101`, `IMP102`, `IMP201` and `IMP302` no longer offers to move into a function an import whose name an annotation outside the module's functions names: a parameter or return of a function or method, a class field, or a module variable, also in a string or under `from __future__ import annotations`. Code may evaluate that annotation from the module's globals after the module has loaded (`typing.get_type_hints`), and the moved import leaves it unbound. `lazy` is still offered (#703, #1896, #1908).
- `IMP301` and `IMP302` no longer report an import whose failure the project announces when an inner `try` passes the `ImportError` on to an outer handler that raises it again with an install hint. The search for the handler goes on to the `try` around the inner one when no clause of the inner one may take the failure, or when only a `finally` body that can raise it again is there. A `with` exit still ends the search, and an inner handler that takes the failure still decides (#967, #2001).
- A lambda chosen by a conditional expression (`callback = (lambda x: x.trace()) if debug else (lambda x: x.run())`) and passed to a call takes the classes of its parameters from the callable's `Callable[[A], R]` annotation, a `passed-to` table and a `lambda-parameters` table, as a lambda passed directly or through a copy does. A named function joined with a lambda stays a passed value. `heki recommend` builds these facts once per module, so 400 such lambdas take 55 ms where they took 106 ms (#1930, #1931, #1967).
- `heki inspect --project` no longer lists a function a process pool runs (`ProcessPoolExecutor.submit` or `map`) in the `via` of a write. The worker changes copies of the arguments, so a scope's own write gains no indirect record from it (#1792, #1834).
- The language server no longer keeps stale reports for a file that is deleted or replaced while it rechecks other files without an editor event for it. It reads the file again and rechecks the files that import it (#1624, #1887).
- When the last step of a fixpoint spends the analysis budget, the walk's answer is open and its partial facts are dropped. A caller could take them as a complete answer before (#1865).

### Documentation

- The page of each contract kind has a section on what the kind reports and what it does not see by default, with the setting that reports the rest. A new section of the ownership page, Where an access is judged, says how `write-owners`, `read-owners`, `call-owners` and `invalidation` attribute an access in a helper to its callers, with a worked example, and what `attribution = "lexical"` changes (#2012).
- The migration page is now Migrating contracts. Its section From heki 0.29 lists the contract changes of this release in the order to apply them: the renamed keys, values and forms with their new spelling, the `reads-environment-variables` token in place of hand lists, the names of contracts without a name, the warning of an import contract whose walks stop early, and what `heki baseline upgrade` moves. The changes for 0.29.0 follow under From heki 0.28 (#2012).
- The ownership page says that a store of a key a `not in` test found missing changes no item a cached property read only when the property reads the attribute by item alone. A property that tests presence, takes the length, iterates, calls `get`, or catches the `KeyError` can change when the key is added, and `MUT101` reports the store (#1787, #1841).
- The feature pages and the rule reference say how a dictionary subclass that reads another key than the one a caller passes to `get` or `__contains__`, a copy that other code can reach while it restores its state, and an awaited lookup with a single dynamic key affect the reports (#1871, #1872, #1877).
- The language server page names the warning `heki check --watch` prints on load and on each reload, and lists the callers checked again when a class handed to an untyped helper parameter changes (#1926, #1963).

## [0.29.0] - 2026-12-11

### Breaking changes

- Contracts are written in one notation. A dotted name is read as Python reads it, `pkg.*` names a package and everything below it, and an effect boundary lists what it forbids in one key per kind. The forms with a module part (`pkg.mod:name`), the `{,.*}` suffix, and the keys that a project test checks better are removed. A configuration that writes one fails every command that reads it with exit code 2, and the help of each error shows what to write instead. A removed key is an unknown key, reported one at a time. Once none is left, the removed forms of names come out in one error that counts the entries of each form, names the first three of each with the exact new spelling, and says how the new form differs where nothing the key takes selects the same code. `--output-format json` lists every entry in the new `entries` list of the error object, with the new spelling in `instead`. The `scopes` of the `lint.inline-suppressions` allow tables are read the same way. [Moving to the dotted notation](https://heki.koxudaxi.dev/contracts/migrating/) lists every removed form and key with what to write now, and the names that still parse but read differently. Among the common ones, `module:name` is `module.name` in every key, `module:*` is `module` in a list of code such as `allowed-writers`, `module:*` in `scopes`, which left the module body out, is `{ modules = ["module"], exclude = ["module.<module>"] }` and `module.<module>.<locals>.*`, and `name{,.*}` is `name.*`. Rewrite the configuration first, as `heki baseline upgrade` runs a check that refuses the old forms, then run `heki baseline upgrade` once on unchanged code. The reports of a contract name its entries as written, so a baseline entry whose target is now named another way is re-keyed ("re-keyed, target changed") when one new report takes its place, and is otherwise removed, with the new reports recorded in the group `heki-<version>` for review (#1816).
- A contract fails `heki check` with its reports by default, as `fail = true` is now the default of every contract kind. `fail = false` keeps a contract advisory, and in a defaults table every contract of its kind (#1816).
- `pkg.*` names `pkg` itself, every module below it, every definition, every nested scope and every module body, in every key of every contract kind. Scopes cover the module bodies it names, `forbidden-imports = ["pkg.*"]` reports `import pkg`, `entry-packages = ["pkg.*"]` makes `pkg` an entry package too, and a `pkg.*` target names every definition below `pkg` (#1816).
- A bare module (`pkg.mod`) names its own code, its definitions, their nested scopes and its body, and not its submodules. In `scopes` it named the code of its submodules before, so a boundary on `pkg` that meant the whole package now covers only `pkg/__init__.py`. Write `pkg.*` for that (#1816).
- An effect boundary lists what it forbids in `forbid-writes`, `forbid-reads` and `forbid-calls`, and the exceptions in `allow-writes`, `allow-reads` and `allow-calls`. `write-targets` with `"writes-targets"` in `forbid`, and `write-universe`, are now `forbid-writes`, `read-targets` with `"reads-targets"` and `read-universe` are now `forbid-reads`, and `call-targets` with `"calls"` is now `forbid-calls`. Without its token such a list forbade nothing, and the help says to drop it. `allowed-callees` is now `allow-calls`, the same list, in a boundary and in `[tool.heki.effect-boundaries-defaults]`. Each old key is a configuration error whose help names the new key, and the `forbid` tokens `writes-targets`, `reads-targets` and `calls` are errors whose help says that the list forbids what it lists by itself. `allow-writes` and `allow-reads` need `forbid-writes` and `forbid-reads` (#1816).
- In a list of code (`allowed-writers`, `allowed-callers`, `forbidden-readers`, `exempt-writers` and the others), the name of a function names the scopes nested in it too, and the name of a class names its body, its methods and the scopes nested in them, as in `scopes`. A class there named its body alone before, which has no spelling now. A function table there selects the code nested in what it selects, and its `exclude` names code as `scopes` does. `exclude = ["pkg.mod:Store"]` left the methods of `Store` in, and `exclude = ["pkg.mod.Store"]` takes them out with the class body. A function in `exclude` takes out its nested functions too (#1816).
- In an effect boundary, the code of a `class` statement the module body runs (its bases, keywords and body, not its decorators) is the class's, not the module body's. `pkg.mod.<module>` no longer holds it, and a report there names the class (`Legacy`, `Legacy.Inner`). A class in `scopes` (`pkg.mod.Legacy`) checks its class body with its methods, and a class in `exclude` takes out both. To keep a class body in the scopes, write `scopes = ["pkg.mod.<module>", "pkg.mod.Legacy"]`, or `scopes = ["pkg.mod"]` for the module with all its classes. A class a function makes stays the code of that function (#1816).
- A dotted contract name is read as Python reads it. A name starting with a top-level module is anchored there. The longest prefix that is a project module is the module, and the rest is the path inside it. `pkg.run` no longer names `vendor.pkg.run`, and `config.env.load` no longer names `backend.config.env.load`. A name starting with a class or a function (`Model.fields`) still matches the end of a qualified name. A name the project reads two ways (`pkg.api` when `pkg/api.py` exists and `pkg` binds `api` to another object) is a configuration error that shows both readings. A list naming modules only (`importers`, `entry-packages`) reads one way, and an `ignored-imports` pair is read by its imported side (#1816).
- A write or read that a `forbid-writes` or `forbid-reads` entry names is reported once per name written or read, under the first entry naming it, with a glob part replaced by the name (`Order.*` reports `Order.status` and `Order.total`), and the message says that the boundary forbids it. `write-targets` and `read-targets` gave one report per entry (`Order.*`), so the baseline entries of such a boundary change their keys in `heki baseline upgrade`. An entry `sys.*` names the attributes of `sys`, so the module read to reach one (`import sys`, `sys` in `sys.maxsize`) is no longer reported (#1816).
- The colon forms of a name of a module's namespace (`pkg.api:LIMIT` is `pkg.api.LIMIT`, and `pkg.mod:*` is `pkg.mod.?*`, the names `pkg.mod` binds), of a call target (`pkg:run` is `pkg.run`, the name `pkg` binds, an import too), of `guarded-by` (`pkg.state:_LOCK` is `pkg.state._LOCK`) and of `import-boundaries` (`app.billing:Invoice` is `app.billing.Invoice`) are removed the same way. Two colon forms stay. `pkg.*:NAME` in a key that names attributes (`targets`, `forbid-writes`, `forbid-reads`) names `NAME` in the namespace of each module the glob names, and `module:[!<]*` names every function of a module but its body in the `scopes` of an inline-suppression allow table, which takes no function tables (#1816).
- In `import-boundaries`, a dotted entry names a name a module binds (`app.billing.Invoice`), and a module otherwise. A glob, and a dotted name of a module outside the project (`yaml.safe_load`), name the modules and the names they match alike, so `pkg.parser._*` forbids the private submodules of `pkg.parser` too, where `pkg.parser:_*` forbade only its names (#1816).
- The lambda and call-argument scope strings of `effect-boundaries` are removed. `module:F(param)`, `module:F(param)<lambda>` and the row filter `module:F(param, KEY="GLOB")` are configuration errors whose help shows the passed-to table `{ passed-to = "module.F", parameter = "param" }`. The table names `F` where it is defined and selects the functions and lambdas its calls pass in every module, with no argument filter. A call through a receiver (`module:registry.register(on)`) is written with the callable where it is defined, the method in its class for an instance (`{ passed-to = "pkg.Registry.register", parameter = "on" }`) and the function in its module for a module. `module:<lambda>` and `module:VALUE:<lambda>` are configuration errors with no new form of their own, as the lambdas are named by the call they are passed to (#1816).
- `lambda-parameters` is a top-level table of its own, `[[tool.heki.lambda-parameters]]`, keyed by the callable and the parameter the lambdas are passed to. `passed-to` and `parameter` name them as a passed-to table of `scopes` does, and `classes` lists the classes of the lambdas' parameters by position. The types belong to the lambdas, so every contract reads them, also where no boundary selects the lambdas, and when two tables select one lambda, the first wins. The main configuration file and the files `include` lists may hold the tables. `lambda-parameters` in an effect boundary or in `[tool.heki.effect-boundaries-defaults]` is a configuration error whose help shows the tables to write, one for each passed-to table of the boundary's `scopes`, and the help of `self-type`, removed in 0.18.0, now shows them too. An entry of `classes` naming no class of the lambdas' module is a configuration error. A table whose `passed-to` names no class, function or method of the project, whose `parameter` the callable does not have, or whose calls pass no lambda there, types nothing, and `unmatched-contract-entries` reports it at its line (#1816).
- `allowance-reasons`, `exempt-decorators`, `include-overrides`, `source` and `entry-sources` on a contract, `[sources]` with the `source`, `where` and `{ field = ... }` of attribute and function tables, `{ attr = "MODULE.NAME" }` in attribute tables, the `ignored-imports` arrow shorthand (`"pkg.cli -> pkg.db"`), and `lint.inherited-contract-entries` are removed. Each is a configuration error whose help says what to write instead. A group's `reason` is still shown with the reports of its entries. The functions `exempt-decorators` exempted go in an allowing key of the contract, or a report is suppressed on its line with `# heki: ignore[CODE]`. `{ subclasses-of = ["pkg.Base"], methods = "run" }` names a method and its overrides where `include-overrides` did. The entries a source named are written in the contract, the text of the constant replaces `{ attr = ... }`, and a pair is written as a table, `{ importer = "pkg.cli", imported = "pkg.db" }`. With `exempt-decorators` go the `exemption-without-reason` report, the `decorator` directive of `--report-suppressed` and the `exempt-by-decorator` role of `heki inspect`, and with `lint.inherited-contract-entries` goes `declared_on` in the JSON of `heki recommend` (#1816).
- The contract keys with no new spelling are removed, and each is a configuration error whose help says what checks it now. `exempt-methods` on `write-owners`, `read-owners` and `call-owners` is a function table in `allowed-writers`, `allowed-readers` or `allowed-callers` (`{ methods = "__deepcopy__" }`). An `allowed-protocols` entry takes in the subclasses of the protocols it matches, so `protocol-subclasses` goes, and a selector table leaves classes out with `exclude`. `allowed-writers-marked-by`, `allowed-writers-decorated-by`, `forbid-cached-property-on`, `unlisted-dict-keys`, `unlisted-attributes` and `universe` are checked by a project test that reads the configuration, the code, or the writes `heki inspect --project` lists ([Project checks over heki facts](https://heki.koxudaxi.dev/contracts/project-checks/)). Call targets with an argument list (`F(key="v")`, `*(stacklevel>2)`) and call targets on `<any>` receivers (`<any>.split("#")`), in `call-owners.targets` and `forbid-calls`, are entries in a removed form that the configuration error lists, as an entry names a callee and heki matches no argument values. A test that reads the calls with `ast` checks the arguments, and the callee alone stays in the key only when every call of it is forbidden (#1816).
- `"import-probes"` in `forbid` forbids import probes (an `import` inside a `try` whose `except` names `ImportError` or `ModuleNotFoundError`), also without `reads-environment`. With `reads-environment`, a function's probes are among its reads of the environment, as before. `import-probes = "report"` is a configuration error whose help shows the token, and for `"allow"`, the default, the help says to drop the key (#1816).
- The `path-boundaries` contract and its rule `EFF202` are removed. A project test or a fixture keeps tests off the files below a directory. Selecting `EFF202` is an unknown rule (exit code 2) whose error names the removal, and `heki rule --removed` lists it. A baseline entry of `EFF202` matches no report, and `heki baseline upgrade` removes it. The JSON of `heki check --generate-prompt --output-format json` is version 3, as its `configuration` object no longer has `path-boundaries` (#1816).
- `heki baseline summary` counts the baseline entries whose target is `*` (a name computed at run time, or a module heki cannot name) in an `any contract` row of each kind, and no longer under each contract they named, so the per-contract counts of an existing baseline drop by those entries. Its JSON has `version` 2, with `"any_contract": true` on such a row, and is described by the new `baseline-summary-2` schema. `heki rule --output-format json` is described by the new `rule-3` schema, as each record lists in `replaces` the removed codes whose reports its rule has now. Both schemas are closed, so each new property needs a new schema. `baseline-summary-1.json` and `rule-2.json` stay published, unchanged, and `heki check --output-format-json-schema` takes the new names (#1795).

### Added

- The `scopes` of `effect-boundaries` take function tables, as `allowed-writers` does, with `exclude`. `scopes = [{ modules = ["shop.*"], exclude = ["shop.settings"] }]` keeps the code of `shop.settings` (its body, its functions, and those added later) out of the boundary. A table selects the code nested in what it selects, and its `exclude` takes code out of that table only, so another entry of `scopes` can name that code again. Code taken out of the scope is still reported where code in the scope calls it, unless `allow-calls` names it. A misspelled key of a function table (`module`, `excludes`) says which key it means (#1816).
- An effect boundary takes `exclude` beside `scopes` (`scopes = ["shop.*"]`, `exclude = ["shop.settings"]`). Its entries, patterns or function tables, and the code nested in them are out of every entry of `scopes`, what a passed-to table selects included, and no entry puts them back. A defaults table can give it, and `unmatched-contract-entries` names an entry that names no code (#1816).
- The `scopes` of `effect-boundaries` take passed-to tables, `{ passed-to = "pkg.passes.PassSpec", parameter = "when" }`, which select every function and lambda the calls of `PassSpec` pass as `when`, by keyword or at its position, in any module of the project. `passed-to` names the class, function or method where it is defined (a name a module re-exports works too). A method is named through its class (`{ passed-to = "pkg.events.Registry.register", parameter = "on" }`), and the table selects what the calls of the method pass on the class, a project subclass, or an instance heki types as one (`registry.register("done", on=save)`, `self.register(...)` in a subclass). The parameters of a lambda passed to a method take their classes from a `lambda-parameters` table naming the method. `unmatched-contract-entries` reports an entry naming no callable, or a parameter the callable does not have, with the parameters it has, and one whose calls pass no function or lambda heki can tie, with how many values passed there heki cannot tie. A method named through a module-level instance (`pkg.events.registry.register`) selects nothing, and the warning names it through its class (#1816).
- `heki inspect --project` (experimental) writes one JSON Lines record per function, method, lambda and module body, with its reads of class attributes and module names, its writes (its own with their place, and those its calls reach with the calls, constant keys included), its calls of project and library functions, and its accesses on objects of unknown class. Records go to standard output or to `--output FILE`, file by file, and every record names its format in `schema` (`facts-preview-1`). A project test over these records checks what no contract states. The peak memory stays below that of `heki check` on the same project (#1789).
- `allow-calls` of `effect-boundaries` takes function tables, as `scopes` does. `{ subclasses-of = ["pkg.Base"], methods = "run" }` allows `Base.run` and its overrides in the project subclasses of `Base`, a subclass written later included (#1816).
- An `allow-reads` entry naming an attribute of a module outside the project (`sys.platform`) allows the reads that `forbid-reads` forbids of it (`forbid-reads = ["sys.*"]`), and counts for `unused-allowances` (#1816).
- `heki rule --removed` lists the rule codes heki no longer has, with their old names, what became of each, and the rule that has their reports now. With `--output-format json` a script can map old selections and suppression comments (#1795).
- An attribute table takes a list in `attributes` (`attributes = ["data_type", "default"]`), also inside `exclude`. It stands for the same table written once for each entry, and `unmatched-contract-entries` judges each entry by itself, so a misspelt name is reported alone. An empty list is an error, and each entry of a list counts against the limit of 10,000 entries a group may write into one list (#1794).

### Changed

- `heki recommend` and `heki init --contracts` write the dotted forms, with one pattern for a boundary around a package (`pkg.*`) where they wrote four, and dotted targets and allowed lists. A wall around modules whose body breaks it is written as a function table, `{ modules = ["app.core.*"], exclude = ["app.core.rules.<module>"] }`, where they listed the module's functions by name, so a function added to the module later is inside the wall (#1816).
- `heki recommend` no longer runs the rules of the configured contracts a second time when it tries source roots, as no remaining contract key can hide another contract's report (#1816).
- A baseline entry whose target is `*` may be of any contract of its kind and names no `contracts`, so adding or renaming a contract no longer rewrites it. An entry an older release wrote with the list still matches, and the next write leaves the list out. The baseline format keeps version 7 (#1795).
- The cache format version is 10, so the first run after the upgrade analyzes again (#1816).
- Changes through a long chain of copies of a parameter narrowed by `isinstance` walk each copy once instead of walking the chain back at every change. A function changing each of 3,000 such copies takes 0.18 s to check where it took 0.28 s. Reports are unchanged (#1777, #1782).
- On the corpus of 378 projects, 0.29.0 reports by default what 0.28.0 reports, 526 reports in both. With every rule, the 2,629 exact reports are the same, and the heuristic reports go from 15,792 to 15,535: 28 added and 285 removed.

### Fixed

- `EFF117` takes a `threading.Thread` or `threading.Timer` as started at its `start()`, not where it is made. A constructor that makes a thread and starts it in a later method shares nothing with it, so its writes are no longer reported, and a constructor's writes between making the thread and starting it are not reported either. A `start()` counts on the object the call made, or on an attribute or a global where a function making a thread keeps it. A write before such a start in a helper on `self` stays judged by that call (#1747, #1754).
- `MUT111` and `EFF117` follow `super()` along the MRO of the instance again. A base method reached through a mixin's `super()`, or through `super(Cls, obj)` naming the method's own class, runs on the subclass's instances, so its readers keep the subclass's writers (#1748, #1769).
- `MUT101` and `MUT107` report a store under a falsy `get()` test of a key that a `not in` filter found missing when a call handed the object, or another write of the same dict, runs between the filter and the store. That code may put a falsy item under the key after the filter, and the store replaces it (#1743, #1755).
- `MUT101` and `MUT111` take a loop over a display of string constants that removes the entry of each item from the instance `__dict__` (`for name in ("is_running", "is_stopping"): self.__dict__.pop(name, None)`) as invalidating those cached properties, so a write before such a loop is no longer reported. A loop that stores a value back under one of its names (an attribute store, an item store, `setdefault` or `update` through the namespace, `setattr` with the loop's item) leaves the entry cached (#1233, #1764, #1776, #1781).
- `MUT101` and `MUT111` no longer report an in-place change of an attribute that a cached view holds when the view's class inherits from a project base an `__init__` that only stores the object (`SubView(self._adj)` where `class SubView(AdjView)` runs `AdjView.__init__`), or derives from a collection ABC such as `collections.abc.Mapping`, its `typing` name, `abc.ABC` or `Generic`. The cached value sees the change (#1750, #1771, #1788).
- `MUT101` and `MUT111` report a cached value built by a class whose `__init__` stores its argument and then copies it (`self._snapshot = dict(self._d)`), also through a method, a property getter or a setter. Since 0.20.0 such a class was taken as holding the argument itself (#1750, #1788).
- `MUT101` and `MUT111` no longer take a cached property of a mixin or base class to read an attribute through a definition the writer's instances never run. A `self` method call or property read in the getter (`self.model`, `getattr(self, "model", None)`, `self.get_model()`) runs, on each instance that runs the writer (the writer's receiver and its project subclasses), the definition that instance's MRO finds. A class with `model = None`, or one that stores `self.model`, no longer reports a write to what the `model` property of a sibling class reads. A subclass of the writer's class whose own property reads the attribute still reports (#1805, #1810).
- `MUT110` no longer reports the callers of a helper that changes a copy of its read-only parameter bound before a type test of the parameter (`alias = items`, then `if isinstance(items, list): alias.sort()`). A type checker narrows only the name the test tests, so that change is still its error in the helper. A change through the tested name, or through a name bound to it under the test, is still reported at the caller (#1724, #1765).
- `EFF112` reads each item of a tuple at its place. An item read at another place than the one holding the set's order is no longer reported, in a tuple built in the function (`row = (", ".join(names), count)`, then `row[1]`) or returned by a project call (`text, count = parse(source)`, then `count`). Before, every item of such a tuple counted as a pick from the order (#1749, #1770).
- A function that runs the same kind of effect in two branches under different tests of its parameters (`if delay is not None: time.sleep(delay)` and `if backoff is not None: time.sleep(backoff)`) no longer reaches the effect at a call whose arguments switch both branches off, so `EFF101` no longer reports `pause()` in an `async def`. The tests of each branch are kept apart, up to four branches of four tests each, and a call reaches the effect when the tests of one branch can hold (#1639, #1808).
- `EFF102` and `EFF103` report a forced call whose flag resets what a callee keeps through a project helper (`if force: self._reset_inner()`, also two calls deep, by `= None`, `del`, `cache_clear()` or `clear()`). 0.28.0 read only the caller's own statements for such a reset and left the call unreported. A function's summary lists the resets it makes itself and through the project functions it calls, and a call's own guard gives way to the callee's only when the caller's other calls reset nothing the callee keeps. A reset of a global with the same name in another module, or of the attribute of an object a global holds, also in the caller's own body, is no longer taken for a reset of what the callee keeps (#1744, #1812).
- A copy of an attribute between two instances of its class (`second.client = first.client`) no longer makes the attribute's type unknown, so calls through the attribute resolve and the reports below them show, such as an exact `EFF101` report of a blocking call through `self.client` in an `async def`. A copy in another module, such as a test that rebuilds an instance with `__new__` and copies its attributes, hid them before (#1804, #1811).
- `getattr(obj, "name")` with a constant name, also with a default, runs the property getters that `obj.name` runs, so `EFF201` and the other effect rules see what the getter writes or calls. A `getattr` naming a property no longer holds a bound method (#894, #1759).
- Inside `__new__`, what `super().__new__(cls, ...)`, `object.__new__(cls)` and a library type's `__new__(cls, ...)` return is an instance of the class. A write on it is judged as one of that class, as a write on `self` in `__init__` is, and no longer reported as a write on an object of unknown class (`MUT205`) (#1766).
- A decorator called on a module global that holds an instance of a library class (`@app.route("/")` after `app = App()`) resolves to that class's method, so the catalog's rows of such decorators match it. A catalog row of a decorator that reads the annotations only when the registered function is used makes no read while the module loads, for the import rules and for `heki recommend`'s parameter types (#1725, #1798).
- `DATA104` reads the `model_config` of a plain (non-model) base as pydantic does, from the first class along that base's own MRO that binds it, without merging the configurations of the base's bases. A model built on `Combined(StrictMixin, PythonMixin)` now gets the report when `StrictMixin`'s configuration does not set `regex_engine="python-re"`, as building the model raises `SchemaError`. The held-length rules read the `frozen` setting through the same lookup (#1742, #1809).
- `heki inspect` no longer says `pure` for a function that calls, itself or through its callees, a function of a library other than the standard library that the ecosystem catalog has no entry for. The verdict is `unknown` with the reason `uncatalogued_calls`, and `purity.unknown_reach` names the function making the call. Standard-library functions the catalog does not list still count as having no effects (#890, #1757).
- `heki check --watch` judges the Ratchet baseline as `heki check` does. It compares the reports of the whole project with the baseline, so a stale entry fails a report under `lint.baseline-exact` or `lint.report-unused-suppressions`, and an entry that holds only reports of a contract with `baseline = "never"` is refused (#1072, #1760).
- A function table (`{ modules = ["pkg.config"] }`) selects the bodies of the classes of the modules it selects, as the string naming the module does. It left out what a class body does, such as a read of a `call-owners` target that `references = "reads"` counts in `forbidden-callers` (#1816).
- A group table whose own keys a class table takes too (`modules`, `names`, `exclude`) is read as a function table when a table of its `exclude` has a key only function tables take, so `writers = [{ modules = ["pkg.*"], exclude = [{ methods = "bump" }] }]` works in `allowed-writers` as it does written inline. Its own keys still decide first (#1317, #1762).
- `unmatched-contract-entries` judges a glob entry of `allowed-protocols` by the classes it matches. `pkg.model.Missing*` is reported when no class of `pkg.model` matches it, also when the module holds other classes or functions, and `*Host` when no project class matches it (#1045, #1762).
- `unmatched-contract-entries` judges each brace alternative of an `attributes` glob by itself, so `attributes = "{default,typo}"` warns about `typo` (#1766).
- An `invalidators` entry naming a function outside the project (`importlib.invalidate_caches`) no longer warns that it names no function or method. It is judged as a `call-owners` target naming code outside the project is (#1816).
- `unused-allowances` on an `invalidation` contract reports an `exempt-writers` entry whose function calls a public writer and announces the change after the call on every path, or builds the object it writes, also through a caller further up. Such a call needs no exemption, and the entry used to count as used (#823, #1763).
- `effect-boundary-violation` reports a function that a `.pyi` stub declares beside its `.py` in the `.py` alone. It was reported in the stub too, at a line the stub does not have (#1816).
- The error for a heki setting at the top level of a `pyproject.toml` shows the header to write, `[[tool.heki.write-owners]]` for an array of tables where it showed `[tool.heki.write-owners]`, which heki rejects, and no table for a setting that holds a value, such as `src` (#1816).
- After a contract `message` ending with a period, the help of its reports starts a new sentence (`Only Store.charge reads the card token. Allowed readers of ...`), where it showed `token.; allowed readers of ...`. A message ending otherwise is still followed by `; ` (#1816).

### Documentation

- The contracts overview opens with one table of each of the seven kinds on a small shop project, how names are read, and the keys every kind shares. The keys that change how a contract matches, and the sections on selector, function and attribute tables and defaults tables, are on a new Advanced keys page. The new page Project checks over heki facts shows how a project checks what no contract states, with a test over `heki inspect --project`, and the Coding Agents page points to it (#1816).
- A new page, Moving to the dotted notation, lists every removed contract form and key with what to write now, the steps of the move, and the names that still parse but read differently. A test reads its table and checks each row against the help of the error. The navigation names the contract page of `effect-boundaries` Effect Boundaries (#1816).
- The README and the home page open with the rules a project sets for its own code. They show the contracts `heki init` writes from the code, `heki check` failing on a broken contract in CI and at the end of an agent's turn, and suppression comments denied, and finding bugs comes after them. A new page, Agent Evaluation, gives the method and the numbers of an evaluation that gave coding agents the same project rules as prose and as contracts (#1816).
- The contracts page and the effects page agree on what a bare package names in `scopes`, which is everything `pkg/__init__.py` defines, its body included (#1753, #1816).
- The imports page says how heki reads the binding of a submodule import, and the two cases where Python's final binding differs. A star import that runs after the submodule was imported can replace it with a value, and a `pkg/__init__.py` that sets the name only after the submodule was loaded leaves the submodule bound (#1745, #1756).
- The ownership page and the `MUT101` and `MUT107` rule pages say when a `get` test decides a store of a key that a `not in` filter found missing (#1774, #1781).

## [0.28.0] - 2026-12-10

### Breaking changes

- `EFF112` reports name the function that takes the order and the output, without the line where the order is taken (`components->json.dumps`, was `components:19->json.dumps`). A comment or a blank line added above that place no longer turns a baseline entry of the report into a new report and an unused entry. No report's target names a line any more, so no baseline key or SARIF fingerprint changes when an edit moves the lines of a report. An `EFF112` entry in an existing baseline names the line and matches no report. Run `heki baseline upgrade` once after upgrading: it writes an entry under its new key when one new report pairs with it ("re-keyed, target changed"), records the new reports it cannot pair in the upgrade's group, and removes the entries that match no report (#1630, #1717).

### Changed

- A warm `heki check` run (one that restores the analysis kept in the cache) after an edit that only moves where the code of a file is in its text (a comment, blank lines) moves the reports of the rules judged over the whole project (`MUT203`, `MUT204`, `MUT205`, `EFF112`) and the facts the callers of the file hold to the new places, instead of propagating the callers' facts and judging those rules again. The output is unchanged (#1702).
- `heki check` and `heki init` need less memory on projects with many calls to project functions and classes. The facts heki keeps about each argument of such a call take 184 bytes where they took 464, since the facts few arguments have are kept out of line. On a project of 1.5 million lines, the peak resident memory of `heki check` drops from 3.25 GB to 2.91 GB, and that of `heki init` from 4.3 GB to 3.96 GB. Reports are unchanged (#1704).
- `heki recommend` no longer takes time quadratic in the length of a chain of private helpers that hand a write up to a public function. The census asked each helper whether it keeps its writes, and each question walked the callers up the chain again. The walk now keeps its answer for every private function it passes, and later questions stop there. `MUT201` and the read and call owner contracts share the same answers. On a chain of 4,000 helpers a release build takes 0.63 s where it took 5.1 s. Reports are unchanged (#1723, #1733, #1737).
- `EFF101` reports `sqlite3.connect` with `uri=True` (or a `uri` flag heki cannot read) in an `async def` again when the database name is built from parts that each name a file, such as `os.path.join("data", "app.db")`, a `pathlib` path from `__file__`, or a module constant built from them. Such a name is established on disk, so the report is exact and shows by default. A part holding `?` no longer counts as naming a file, since with `uri=True` it starts a URI query that later parts can fill (#1149, #1735).
- `EFF102` and `EFF103` no longer take a branch that stores a constant its test still finds unset (`self._ready = False` under `if not self._ready:`, `None` under `is None`, an empty display under a falsy test) for a lazy initialization that runs once per object. They count the calls in it as running on every call, so such a branch can give new reports (#1707).
- `MUT110` reports a call that hands a read-only parameter to a helper whose parameter is annotated read-only too (`Sequence`, `Mapping`, `AbstractSet`) when the helper changes it in place under a type test (`if isinstance(items, list): items.sort()`, also after `if not isinstance(items, list): return ...`). A type checker narrows the value to the mutable class tested and reports nothing there, so the call is reported, at the line under the test, as for an unannotated helper. A test of several builtin containers (`isinstance(items, (list, deque))`) now proves the change too, so such a report names the line and is exact (#1594, #1719).
- A change in place of the container a class attribute holds, through the class object, is a write of the class attribute, as a store through it is: `Client.ITEMS.append(x)`, `Client.TABLE[k] = v`, `del Client.TABLE[k]`, `Client.TABLE["k"].append(x)`, through the class by name, an import of it, the module (`pkg.api.Client`), a local naming the class, a local alias of the container, and a nested scope reading one. `MUT201` and `EFF201` report it, and a `Class.attr["key"]` target matches the entry changed. Only the store was seen before (#1636, #1720).
- `EFF201` judges the writes of a project module's names its `write-targets`, `write-universe` and `allow-writes` entries name (`pkg.api:HANDLERS`) in every form `MUT201` follows: a store through the module object (`api.HANDLERS = [f]`), one under `global`, and a change in place of the container the name holds through the module, an import of the name, or a function of the module the scope calls (`api.HANDLERS.append(f)`, `HANDLERS[k] = v`). It judged none of them before, only a write in a module heki cannot name (#1637, #1720).
- On the corpus of 378 projects, 0.28.0 reports by default what 0.27.0 reports, 526 reports in both. With every rule, and counting the 669 `EFF112` reports whose target no longer names a line as the same reports (#1717), 2,629 of the 2,630 exact reports are the same and one `MUT111` report becomes heuristic (#1726). The heuristic reports go from 15,818 to 15,792 (this run counts 15,818 for 0.27.0, where the 0.27.0 notes say 15,813): 132 added, 159 removed and the one that was exact.

### Fixed

- After an edit that moves the lines of a file without moving a byte (a comment turned into blank lines of the same length), a warm `heki check` run and the language server kept the old line of a place in that file that a report of another file shows, such as the line where `EFF112`'s set takes its order (#1663, #1702).
- Two `heki check` or `heki recommend` runs that share a cache folder no longer remove what the other one kept. A run that writes no state leaves the analysis entries it wrote to the pruning of the cache, which removes them once no pack names them and they are older than ten minutes, since another run may have found them and named them (#1625). A run that reads a damaged entry leaves it where it is, and the next run that writes that entry replaces it, also when the damage kept the file's length. An entry a run finds already written counts as used from then on, so a prune running at the same time keeps it for the run's pack (#1612). Each of these cost the next run the analysis of the whole project, never a wrong report (#1713).
- `IMP102` left "Nothing else loads the cycle" open (`unseen-module`) when a package imported the cycle first and a module its files lack (a compiled extension) after it. The import of the cycle fails before the package reaches the second import, so that module cannot load the cycle first. A module that a run takes as not loaded yet now counts only the imports it runs before it loads a module of the cycle, and the same of the modules those load (#1667, #1705).
- The language server and a cached `heki check` did not check the files with `IMP104` reports again when another module started or stopped loading modules dynamically or switching imports to lazy ones. Whether such a report can be exact reads every module of the package (#1666, #1705).
- `IMP101` reads `from . import _ext` of a name the package binds only through star imports of modules that import the compiled submodule `pkg._ext` under it as that submodule, also when their `__all__` cannot be read or the binding passes through another star-imported module. Before, the import read the package while it loaded and closed a cycle that does not exist (#1699, #1729).
- A star import binds the names of a list `__all__` of any realistic length. heki read a list `__all__` only up to 16 names, so a star import of a module listing more left every name it binds open, and calls through them lost their callee. A list or tuple `__all__` of up to 4,096 string literals is read now, when no code of the module changes it (#1635, #1721).
- `IMP104` reports `from tests import helpers` in package code when `tests/` has no `__init__.py`. heki resolved the import to a module outside the project. A `from` import of a namespace package of the project now loads the project's submodule, which also fixes import cycles and boundaries through such imports, and a `from` import of a directory without `__init__.py` inside a package is no longer taken for a missing module (#1634, #1721).
- `MUT114`, `MUT202` and `MUT115` no longer report a method that initializes its object lazily for the other attributes it fills there. Where a `None` or falsy test of an attribute found it unset and every way out of that branch sets the attribute (`if self._analyzed: return`, then `self.tags = ...` and `self._analyzed = True`), the branch runs once per object, as `__init__` does, and its changes of the object count as a lazy initialization, like the store of the tested attribute. A branch that leaves the attribute unset on some way out, a change after the branch, and a branch testing another object stay reported (#1687, #1707).
- `MUT115` no longer reports an item read by the target of a loop over `range(...)` from `list(x)` or `tuple(x)` of a value heki does not know to be a list or tuple (no annotation, an `Iterable`, a union): `entities = list(entity)`, then `for i in range(n): self.set_at(i, entities[i])`. The function makes a sequence of the iterable it was handed, maybe a generator, to index it, and the walk reads its elements as an iteration over the copy does, which is not reported. A walk over `list(x)` of a known list, over `tuple(x)` of a known tuple, or over `.copy()`, a slice, or `copy.copy`, an item read by a constant index, and an item read by the target of a loop over another value stay reported (#1688, #1734).
- `MUT101` and `MUT107` report a store under a `None` or falsy test of `d.get(key)`. The key may hold such an item, which a cached property or the hash read and the store replaces. Only a key a `not in` test found missing is a memo fill for them (#1509, #1727).
- `EFF102` and `EFF103` recognize a lazy initialization whose test also takes a flag forcing it (`if _opts is not None and not force: return _opts`, `if self._data is None or refresh:`, the flag first, a truthiness test, a local copy of the global). A call leaving a parameter flag at its default or passing `False` runs it once, and a call passing `True` or a value heki cannot tell runs it on every call. Any other condition the test also takes (`or self._reload`, `or self._sock.closed`) is assumed not to hold. The mutation rules keep counting a store in such a branch as a change when a flag can force it, since it may run again after the attribute is set. Where the other conditions are not flags, `MUT101` and `MUT111` read the store of the tested attribute as a fill, as `EFF102` and `EFF103` do (#1638, #1727).
- `MUT112` no longer reports a change of what a helper returns when the call rules out the helper's new object by an outer test and the new object is returned past a long `elif` chain inside it (`if fresh:` around `if name == "a": ... elif name == "d": return load(name)`, called as `lookup("e")`). A return under more than four tests of parameters now keeps the tests of the outermost branches around it, at most four, where it kept none and counted for every call (#1698, #1706).
- `MUT118`'s help names `builtins.sentinel("NAME")` for a Python 3.15 target where the sentinel's module binds the name `sentinel` itself (an import of `unittest.mock.sentinel`, a function, an assignment). It named `sentinel("NAME")`, which there calls the module's own object. The help and the unsafe fix now follow the same reading of the name (#1377, #1736).
- A dict comprehension in `__getstate__` gives the same restore facts at every target Python. Before 3.12 it runs in a frame of its own, where its reads of `self` were not taken as the instance's values, so the state keys were open and a `__setstate__` storing each name of the state gave the class any member. `MUT206` no longer reports a read of a name the class never has on such targets (#1640, #1712).
- `EFF112` follows an order stored under a constant key of a dict or a list to the item read back under that key (`table["items"] = os.listdir(path)`, then `print(table["items"])` or `table.get("items")`), also from a dict display (`{"items": os.listdir(path)}`). The item read back holds the stored value only on the paths from the store: another key, a key heki cannot read, a store under such a key in between, or a call in between that may change a container the function did not make, leaves the read without the order. A list sorted in place through such a read (`table["items"].sort()`) sorts the stored value, which then holds no order (#1543, #1718).
- `EFF117` takes a function handed to a process (`multiprocessing.Process(target=...)`, the `submit` and `map` of a process pool, `loop.run_in_executor` with a process pool), and the functions only it calls, as code of that process. It runs there on copies of the parent's state, so its writes are no longer compared with the writes of the parent's threads (#1467, #1726).
- `EFF117` reports a write a constructor, an after-fork handler, or a helper only they call makes after it has started a thread, itself, in a nested scope, or through a method of `self` it calls. Such writes were skipped as code no other thread sees yet, though the started thread runs beside the rest of the function (#1252, #1726).
- `MUT111` no longer reads `self` in a base method as an instance of a subclass that replaces that method without calling it through `super()`, and `EFF117` no longer compares a write in such a method with the writes of that subclass. Both take the definitions an instance runs from one place. Two methods that change in place a container the instance does not make, such as one a class body binds, still meet on the container (#1235, #1726, #1737).
- `EFF114` and `EFF118` name an `except*` clause as `except*` in their messages, and `EFF114`'s help suggests `except* RecursionError: raise` for one (#1363, #1731).
- `EFF124` names a shared argument passed by keyword by the value the caller passes (`` `buf` ``, was `argument 2`), and an object both calls pass by the same keyword is a shared target, as it is by position (#1581, #1711).
- `EFF124` finds a retry loop whose clause raises into an enclosing `try` of the same iteration whose clause goes round the loop (#1584, #1711).
- `EFF124` decides a long sequence of redos in time linear in the function. Before, each redo searched the rest of the function, and past the budget no attempt of the function was reported, the handler retries before them included (#1584, #1711).
- `DATA103` keeps how a project function returns a JSON value. A list or tuple the function builds of the value, or what a call heki cannot resolve makes of it, is no longer reported as a truthiness test of the value where the caller tests the result. The same holds for a parameter the function returns, relative to what the caller passes (`def as_list(x): return [x]`). A callee testing the items of such a list, also through another call, tests JSON values and is reported. A `DATA102` site reached through such a call is heuristic, with the `unresolved-call` cause (#1503, #1730, #1737).
- `DATA104` merges a model's configuration over its direct bases in pydantic's order: the class's own setting, then the bases in the order the class statement names them, a later base overriding an earlier one. It no longer reports a model whose later base chooses `python-re`, and reports one whose later base chooses the Rust engine. The same merge decides a pydantic model's `frozen` setting where heki reads it. A standard library base carries no configuration, and another library base listed after the model base leaves the engine open (#1504, #1730).
- `heki recommend` counts a private helper's write where `MUT201` judges it: at the functions calling the helper, on the objects they hand it, with the own receiver judged at those calls. A private method writing through `self` that another module calls on another object no longer gives a `write-owners` candidate the trial rejects (#1641, #1714).
- A `write-owners` candidate of `heki recommend` allows a write through any function on its chain, as `MUT201` does: when every write from other modules goes through the private helpers of one module, the entry allows that module, the class's own module first. `call-owners` candidates include the methods that change their object through a private helper they call on it (#1641, #1714).
- `heki recommend` lists two functions whose names print the same but live in different files (a function `c` of module `a.b` and a method `c` of class `b` of module `a`) as two rows of "calls heki does not resolve", each ranked by its own counts. They were one row with the counts of both. The recommend page now says that the counts keep every call of code listed apart while the JSON lists the first 50 of each list, and gives the order of the library names and of the unresolved functions apart (#900, #1716).
- `unused-allowances` on `effect-boundaries` reports an `allowed-callees` entry whose callee changes a parameter (`mutates-params`) only where the scope hands it a new object (`helper([])`): the change counts only through a parameter of the scope, an object one holds, or a copy of one, as the report counts it. A reference to an allowed callee in a lambda no scope selects no longer marks the entry as used. The searches past allowed callees take every callee they check from their budget as they walk, so many allowed helpers calling one function that calls many scope functions no longer repeat those checks past the budget (#908, #1716).
- The language server logs a rule option error the project's checks already fail on when it starts, in a module no one opened (a `lambda-parameters` pattern that names no class in the module of the lambdas), and shows no diagnostics, as `heki check` fails with the error. It found the error only once the module was opened or an edit reached it (#1632, #1732).
- A `lint.inline-suppressions` table ended a pylint `disable` on a line of its own with the `if` branch, loop body or `try` clause holding it, whatever the message. pylint does that only for messages about nodes, such as `import-error`. A message about lines, such as `line-too-long` or `consider-using-with`, stays off to the end of the statement, so from an `if` branch it also reaches the functions in the `else`, and from a `try` body those in the `except` clauses. An `except` clause and a `case` still end it. Such a comment is now reported when `scopes` does not hold those functions (#1689, #1703).
- A `lint.inline-suppressions` table read a pylint `disable` on a line of its own as reaching further than pylint applies it. Inside a list, a call or another expression spanning lines, the range now ends with that expression. In the `else` of a branch, a loop or a `try` that opens with an `if`, a loop, a `try` or a `with`, a comment below that statement reaches nothing, and one above it reaches only that statement. After the body of a `try` without an `else`, and in a `finally` above the line right before its first statement, a comment reaches nothing, and on that line it reaches only the first statement. A comment written in a `case` now reaches the end of the `case` from inside a nested `if` or `try` too, as pylint looks at no block inside a `case` (#1700, #1728).
- A `# noqa:` list with a malformed code, such as `# noqa: EFF101, F401abc`, suppressed the valid codes before it. Ruff rejects the whole comment, and heki now reads it the same way: it suppresses nothing, and a file-level `# ruff: noqa:` with such a code is no directive (#1631, #1728).

### Documentation

- The README and the home page open with where heki sits beside Ruff and type checkers, with a diagram of heki as the outer frame around type checkers and Ruff, in a light and a dark version. The Quick start says that later runs analyze again only the changed files and the files they reach, "Walls from the code" points to a `lint.inline-suppressions` table with `deny = "all"`, and the coding-agents line names the one `heki check` before finishing (#1710).
- The CI recipes that compare effect snapshots with the base branch (Coding Agents and Adopting heki) run `heki check --select MUT103` with `--no-baseline`. A `MUT103` entry the baseline already held for a function hid its new effect, and the step passed (#632, #1715).
- The configuration reference says that `lambda-parameters` types the lambdas its scope selects for every contract kind, not only for its own boundary. A `read-owners` report through such a lambda moves from `MUT206` to `MUT203` on the typed class, and one `heki check --update-baseline` after adding the key is expected (#990, #1715).
- The imports page says what an `IMP102` report rests on in a distribution and in an application (a project without packaging metadata, whose own imports give the module names), and which premises each leaves open (#1668, #1705). It also says that `from pkg import name` reads the package while it may still be loading unless `name` is a submodule, also one the package binds only through star imports (#1699, #1737).
- The language server page lists when `IMP104` reports are checked again (#1666, #1705).
- The reach table of `lint.inline-suppressions` says how far a pylint message about lines reaches, that a comment below the last statement of a block is not in the block, so its range runs on as pylint's does, and where pylint ends a range in an expression, in an `else` that opens with a compound statement, after a `try` body, and in a `finally` (#1689, #1703, #1700, #1728).

## [0.27.0] - 2026-12-09

### Breaking changes

- `IMP301` was removed. ty's `missing-direct-dependency` reports imports of distributions declared only in a dependency group. The old code is not kept: `IMP301` or `development-dependency-at-import-time` in `select`, `extend-select`, `ignore`, `per-file-ignores`, or `severity` is an unknown rule (exit code 2) whose error names the ty rule, and a `# heki: ignore[IMP301]` or `# noqa: IMP301` comment suppresses nothing. A baseline entry with `rule_code = "IMP301"` matches no report, and `heki baseline upgrade` removes it. `IMP302` still reports a distribution declared only in extras. [Adopting heki](https://heki.koxudaxi.dev/adoption/#from-heki-026-and-earlier) shows how to turn on the ty rule (#1670).
- With `inline-suppressions = "report"`, a comment that holds two heki suppressions (`# heki: ignore[EFF101]  # noqa: OPT121`) is two `inline-suppression` reports where it was one. A baseline that recorded the comment as one entry reports the second directive as new. Run `heki baseline upgrade` once (#1619).
- `heki init` asks one more question, last, whether to enable the contracts that `heki recommend` keeps with high confidence. It asks only when there are some. A run whose standard input is not a terminal stops with exit code 2 unless `--yes` or `--contracts` answers it, as it does for the other questions. Pass `--contracts commented` to keep what `heki init` wrote before (#1659).

### Added

- `lint.inline-suppressions` takes a table that denies the inline suppression comments of other tools as well as heki's own. `deny = "all"` (the table's default) or a list of tools (`heki`, `noqa`, `ruff`, `flake8`, `pylint`, `bandit`, `type-ignore`, `mypy`, `pyright`, `ty`, `pyrefly`, `coverage`) and groups (`linters`, `type-checkers`) picks what is denied. An optional `message` is the help of every report, and `[[tool.heki.lint.inline-suppressions.allow]]` tables allow some of them in `scopes` (modules, classes, functions, written as a contract's `allowed-*` entries), only with the `codes` they list when `codes` is given. Each denied directive is an `inline-suppression` report at its `#`, judged in the scope of the code it silences, and a baseline records it. Each tool's comments are read as the tool reads them (`# noqa : F401` and `F401F841` as Ruff does, every action of a pylint pragma, `# pylint: disable=all` as the whole file, `# nosec B101: reason` as bandit). Comments in strings and docstrings, formatter comments (`# fmt: off`, `# isort: skip`), and comments that turn checking up never count. `"allow"` and `"report"` still read, `"report"` as `deny = ["heki"]`. The language server offers the `# heki: ignore[CODE]` quick fix only where the comment it writes cannot be a report (#1619).
- `heki init --contracts high` (experimental) writes the contracts `heki recommend` keeps with high confidence enabled, each with its `message` and `fail = true`, so that `heki check` fails on a change that breaks one. It writes every ready contract, not only the first three of each kind, and the other keys stay commented out. A comment above the enabled tables says that each is a decision once kept, and what a test that needs a contract's state does. `--contracts commented`, the default answer, writes what `heki init` wrote before. The source roots `heki recommend` proposes are written as `src`, enabled, only when an enabled table names a definition that only those roots give its name. The baseline holds what `heki check` reports with the configuration written (#1659, #1679, #1694).
- `unresolved = "unique"` on `write-owners`, `read-owners` and `call-owners`. With it, an access on an object of unknown class (`MUT205`, `MUT206`, `MUT207`) is reported only when no project class outside the classes of the targets it matches has the name. A read or call of a shared name is still reported where a caller binds the object to an instance of a target's class, and a write of one is reported by `MUT201` at that caller. `"report"` keeps its meaning. A `call-owners` target that names no class covers every class, so its calls are reported as with `"report"`. `heki recommend` and `heki init --contracts` write `"unique"` in the tables they propose, so a name that other classes share (`reset`, `url`) no longer keeps a table from being enabled. A class pattern the recommendation proposes now allows the methods through their own receiver, since it also names the attributes of subclasses. A ready table is left out when another ready table of its kind, allowing the same functions, already names its targets. The verification run judges each table as one contract, and a table whose classes share a name and report together is medium, with `unresolved = "ignore"` and a caveat that names the first site. The language server and the disk cache no longer analyze every file again when the members of a class change in one file (#1684, #1693).
- `heki check --no-baseline` compares with no Ratchet baseline, not the one the configuration names either, so the run shows and judges every report, those the baseline records among them (#1677, #1694).
- `heki recommend` proposes `call-owners` contracts for the methods that change their object: a method writing an attribute of its class through its own receiver after construction, called where heki resolves the call, and called only by functions of its class's module, but for methods calling it through their own receiver. The class must be used in at least two modules. The methods of one class allow the same callers (the smallest of `module:Class.*` and `module:*`), with `own-receiver = "allow"` when a subclass elsewhere calls one through `self`. The trial runs `MUT204` and `MUT207`, and a `MUT207` report makes the candidate medium, with `unresolved = "ignore"`. The trial declares the methods of the first 32 classes. `call-owners` is a new value of the contract kinds within version 3 of the JSON object (#1672).
- `heki recommend` proposes effect boundaries with `forbid = ["reads-environment"]`: a module none of whose functions reaches what the ecosystem catalog tags as a read of the environment (`os.environ`, `os.getenv`, `sys.platform`, `importlib.import_module` of a module that is not the project's) gets a wall, sync code included, grouped into packages as the walls against blocking calls are. The scopes also name the bodies of the modules whose body reads nothing (`<module>`), and the entry sets `message` to say what to do instead. Such a wall is proposed only when some module of the program's code does read the environment, and the notes count the functions that do. The trial declares 32 candidates of each family of boundaries, so that the two families take no places from each other. An entry of `contracts_not_tried` for `effect-boundaries` names its family in a new `forbid` field (#1649).
- `IMP102` names applications' modules as their own imports do. In a project without packaging metadata (no `pyproject.toml` with a `[build-system]` or `[project]` table, no `setup.py`, no `setup.cfg` configuring setuptools), a report used to leave "Installed names" open for every module. It now rests on the new premise "Spelled names": an absolute import somewhere in the project (`from app.modules.x import y`, also in a script or a test) loads a module of the failing package from the directory heki names it from, and no import names one of its files from another directory. A package imported by relative names only, a script importing a neighbour by its short name (`not-spelled`), and a test module (`test-module`) leave the premise open. "No dynamic loading" in an application starts from the modules whose names are fixed, so a script nothing imports changing `sys.path` leaves it closed. The rule stays heuristic until certified (#1646).

### Changed

- `heki check` restores the analysis that an earlier run of the same settings kept in the cache, and analyzes again only the changed, added and removed files and the files their facts reach, as the language server does after an edit. A run that writes its cache keeps an entry per file (its summary with its declarations and its reports) and the state of the run. The output is the one the analysis of the whole project prints. A run whose change reaches more than a quarter of the files (and at least 32), or whose kept analysis is missing or damaged, analyzes the whole project as before. On a project of 439 files, on a Mac mini M6, the median wall time of a run with the cache on was 2.50 s before. With nothing changed it is now 0.09 s, with a comment added at the end of a file that no other file imports 0.39 s, and with one added at the end of a file that many files import 0.52 s. A statement changed in the body of a function takes 0.83 s, and a new function in a leaf file 1.40 s. A new function in a file that many files import analyzes the whole project, 2.59 s. A cold run that keeps its analysis takes about 0.1 s (5 to 6 %) longer than a run with `--no-cache` (#1611, #1620).
- A warm `heki check` run starts analyzing sooner. The run that keeps its analysis also keeps the indexes its declarations derive from the modules, and a warm run takes them instead of deriving them again. The run key no longer copies the configuration. The output is the same (#1674).
- The cache keeps the file of every place a stored fact names and the places of the sites a report lists, with their spans, and reports keep the places their text names (a line, a piece of the source) and render that text from the files of the run when they are printed. The output is unchanged (#1660, #1661).
- The cache format version is 9 (#1608, #1611, #1620, #1660, #1661, #1674). The first run after the upgrade analyzes again.
- The cache of `heki check` and `heki recommend` keeps each result as an entry named by the digest of its bytes, and a pack per run key that names it. Every file starts with a header (magic, format version, kind, length, checksum), and a damaged, truncated or foreign file reads as a miss and is written again. The baseline file is now part of the key, so a changed baseline analyzes the project again. Each version folder keeps the results of its 8 most recently used runs, at most 512 MiB together. Results are no longer synced to the disk one by one, which made a write slow on some systems: writing the state of a project of 439 files took 1.3 s with the sync and 22 ms without it, on a Mac mini M6 (#1608).
- `heki check` judges the unmatched contract entries faster. The qualified name of every project function is built once per check, and every scope entry is tried on those, and function names are built without formatting. The stub tables of the catalog are looked up through a faster hash map. On a project with about 470 contract tables the rules take 0.09 s less. Reports, their order and exit codes are unchanged (#1614).
- `heki check` tries a `scopes` or `allowed-callees` entry of an effect boundary only on the functions that hold its last name, when it looks for contract entries that match nothing. On a project with about 470 contract tables the rules take 0.1 s less. Reports, their order and exit codes are unchanged (#1615).
- `heki check` loads and matches contract patterns faster. A glob made of `*`, `?` and classes of ASCII characters (`pkg.Model._[!_]*`) is matched without compiling a regex. A configured pattern is read once for every place that holds it. The contract indexes try a glob with a literal dotted head only on the names that start with that head, and compile only the other globs into one glob set. On a project with about 1,400 such patterns a check takes 7 % less time, with or without a cache. Reports, their order and exit codes are unchanged (#1658).
- The line counting the heuristic reports a run withholds (`Not shown: N heuristic report(s)`) and the line pointing to `heki recommend` show only on a project with no heki configuration (`heki.toml`, `.heki.toml`, a `--config` file, or a `[tool.heki]` table), run without a baseline. Once heki is set up, what a run shows is the maintainers' choice, and `heki recommend` counts the reports withheld. `heki check`, `heki check --watch` and the Diagnostics section of `heki check --generate-prompt` follow the same condition. The JSON object of `--generate-prompt` still counts them in `heuristic_reports_withheld`. The note ends with "(`--heuristic` lists them)" where it said "Add `--heuristic` to see them" (#1690, #1678, #1694).
- The heki section `heki init --agents-md` writes asks an agent for one `heki check` at the project root before it finishes a change, which a Stop hook can run, instead of `heki check --touched` after each edit. It says what to do when a task needs a contract to move, and names the configuration, the baseline and the suppression comments as the maintainers' definition of done. A section written before is kept, and `heki init --agents-md --force` writes the new one (#1690).
- The Agent Skill reads the default text output after an edit, where `[warning, heuristic]` and `[error, heuristic]` mark the reports that can be wrong, and turns to `--output-format json`, `heki rule` and `heki inspect` only for structured fields. It describes the same single check at the end of a change, runs `--heuristic` only when a person asks, and no longer points to `heki check --generate-prompt`. Its `adopt.md` offers the Stop hook for Claude Code. Its new reference `references/maintain.md` is an upkeep pass of the walls that runs only when a person asks: it removes contract and baseline entries proved unused, edits no Python file, and ends `clean`, `changed` or `blocked`. `heki skill install` installs it (#1616, #1690).
- `heki recommend` proposes contract candidates when its block sets `src`. It analyzes the project again with the source roots the block adds, draws the candidates from that run, and runs the contract trial, the pattern trial and the verification run with them, so each candidate is named as `heki check` names it once `src` is set. Before, the report proposed no contract until a run with `src` set. The new analysis is listed in `runs` as `source-root-discovery`, a new value of the run labels within version 3 of the JSON object (#1648).
- Each contract table `heki recommend` proposes sets `message`, the help of every report of the contract, and `fail = true`, so that a report of the contract fails `heki check` whatever the rule's tier and `fail-on`. The printed block, the JSON object's `config` and `config_toml`, and the tables `heki init` writes commented out all hold both keys. A contract candidate is high only when no inline suppression drops a report of its trial. One that drops a report is medium, with `unresolved = "ignore"` and a caveat that the dropped report may be a crossing of the contract. Each block of the JSON object has `ready`: its table can be enabled as the block writes it. A high block is ready, except a `write-owners` table that allows no writer after construction. The takeaway picks a ready block first (#1650).
- The class pattern `heki recommend` proposes for the private attributes of a class is `module:Class._[!_]*`, not `module:Class._*`, since a dunder name such as `__iter__` is one any object may have. No class pattern is proposed for a class that may have any member, nor for one with a name of the pattern's form that another project class has too, and the block lists the class's attributes instead. A contract candidate naming a public attribute or method that a project class it does not cover has too is medium, as is a `call-owners` candidate that stands beside a public method, and a private name stays high. Each block of the JSON object lists those names in `shared_names` (#1673, #1693).
- `heki init --yes` lists the reports it records in the baseline, those that fail a run first, up to ten and a count of the rest, and names `heki check --no-baseline`, which shows them. Before, the next `heki check` passed without showing what had been recorded (#1677, #1694).
- When a question of `heki init` is left open on a run without a terminal, the error names `heki init --yes --agents-md --skill claude-code` (`--skill codex` for Codex), unless `--skill` or `--agents-md` is given. `--yes` keeps its defaults, which set up no agent (#1694).
- `MUT101` (`cached-property-stale-mutation`) is no longer experimental. It is a stable opt-in rule that runs only when `select` or `extend-select` names its code or name. `heki rule --all` lists it as `opt-in`, and `heki rule MUT101 --output-format json` gives `"experimental": null`. `heki recommend` lists it with the stable rules, with the reason `listed for review`, and its block never enables it (#1652).
- `MUT110` no longer says that the named line changes the caller's object "whenever" it runs. A report now names the line and the parameter of the function there that the calls shown bind to the caller's object (`line 7 of drop changes it in place through its parameter obj`), since a call such as `pop(key)` raises instead of changing anything when the key is missing. The rule page says what a report states the same way. A change in place of the container a module's name holds is a write of the name for `write-owners` namespace targets (`pkg.api:HANDLERS`), as a `Class.attr` target counts the changes of the container the attribute holds: `api.HANDLERS.append(f)`, `api.TABLE["k"] = v`, `del api.TABLE["k"]`, `api.TABLE["k"].append(v)`, also through an alias of the container, through a name an import binds, and in a function of the module itself (`MUT201`). Through a value that may be any module (`sys.modules[name]`), such a change may write that name of any module, as a store does, and `MUT205` and an effect boundary's `unresolved = "report"` (`EFF201`) report it for the namespace targets naming it (#1657, #1442, #1508).
- `IMP302` lists the premises of its claim ("`import pkg` fails on a clean install") in the premise table: Base module, Load chain, Unhandled failure, Distribution, No copy, Known dependencies, and Not installed otherwise. heki reads no lock file, so every report leaves "Not installed otherwise" open (`no-lock`) and stays heuristic. `heki dump-open-premises --select IMP302` names it (#1647).
- An unknown rule that heki had before (`EFF111`, `EFF113`, `MUT109`, `IMP301`, by code or name) gets a help line that says what became of it, such as "`EFF111` (async-possibly-blocking-call) is now the heuristic tier of `EFF101` (async-blocking-call): write `EFF101`", instead of a suggestion of the nearest rule. The exit code is still 2, and in JSON the rule to write is the error's candidate (#1670).
- `heki inspect` shows a guard that compares a value with literals as `"test": "equals"`, with the literals in `values` (#1444, #1671).
- The README and the site's front page open with where heki runs, after Ruff and a type checker, and with two steps of equal weight: `heki check`, which finds bugs across files with no configuration, and `heki init`, which writes the walls the code already keeps into `heki.toml` for you to review and turn on. The Highlights list is gone and its facts are in the steps, "Contracts (optional)" is now "Walls from the code", "Installation and CI" is now "In CI, pre-commit, and coding agents", and "Why heki" comes after them (#1662).
- Getting Started, Adopting heki, Coding Agents, the README, and the Agent Skill's adoption playbook show the same flow: `uvx heki check` with no configuration, then `uvx heki init --contracts high`, which writes `heki.toml` with the walls the code already keeps that are ready to turn on and a Ratchet baseline, then a look over `heki.toml` before the commit, since each wall is a decision once kept. Getting Started sets the repository up right after the first run and shows `heki recommend` after it, as the evidence behind the keys `heki init` writes. The playbook shows the user what `heki init --yes --contracts high --dry-run` would write and waits for an answer before it writes anything (#1675).
- On the corpus of 378 projects, 0.27.0 reports by default what 0.26.0 reports, 526 reports in both. One of them has a new message, as `MUT110` now names the line and the parameter (#1657). With every rule, the 2,630 exact reports are the same, and the heuristic reports go from 15,833 to 15,813: 9 added and 29 removed.

### Fixed

- The effects of iterating or entering (`with`) an object of a library class are found again when the object comes from a value heki keeps open, such as the result of a method a metaclass or a patch binds again: `EFF105` reports `for p in self.root().rglob("*")` and `sorted(self.root().rglob("*"))` in an `async def` again. Such a report is heuristic, since the value may be another object (#1443, #1671).
- A helper's comparison of its parameter with literals (`selection == "python"`, `!=`, `in` or `not in` a tuple, list or set display of literals, a `match` case) now follows a string, number or `None` argument, as `isinstance`, `hasattr` and `None` tests do. `get_engine("python")` no longer reaches a file read that `get_engine` runs only past `if selection == "python": return` (#1444, #1671).
- `EFF102` no longer reports a client made only while a local variable the loop carries is unset when a nested function also sets that variable (`nonlocal conn`) and is only called, by its name, outside the loop. A call of it inside the loop, or a nested function handed on, keeps the report (#1444, #1671).
- A star import no longer takes a name that the imported module imports only under `if TYPE_CHECKING:`. That import never runs, so the module does not bind the name at run time. When a package star-imports such a module before the module that defines the names, the names now resolve to the defining module's classes, so a `write-owners` or `read-owners` table on `Response.headers` checks the writes through them instead of reporting `MUT205` (#1628, #1656).
- A glob target such as `Live._*` matches an access on an object of unknown class only when the name is one that `Live` or a project subclass has from project code: declared by the class or a project base, set on its instances by its methods or module, or written on an object typed with one of them. A name written on an object of unknown class (`obj._zzz = 1` on a mock, a fake, or another library's object) no longer joins the glob, so an untyped read of `obj._zzz` elsewhere is no longer `MUT206`. The same holds for `write-owners` (`MUT205`), `call-owners` (`MUT207`), and the glob entries of an effect boundary (`EFF201`). A class whose instances the code gives names computed at run time (`setattr(self, name, value)` in `__init__`) is judged the same way, where every untyped access of a name of the glob's form was reported before. A write of a name computed at run time on an instance of the class is still `MUT205`. With `unlisted-attributes = "report"`, an untyped write of a name the class does not have is reported as an unlisted attribute, as it is for written-out targets (#1629, #1655, #1691).
- `IMP102` took a module below a project package that the project's files lack to load nothing, and left its claim with no open premise. Such a module may be a compiled extension (`from pkg import _speedups` beside `pkg/_speedups.pyx`) or a module the build generates, and may load a module of the cycle first, so that importing the entry works. A report now rests on it only with the premise "Nothing else loads the cycle" open (`unseen-module`), when code that runs before the failing import may import such a module: in the package, in a module of the run, behind a handler that takes its `ImportError`, by a name built under a package, or from a function called before the cycle's import. `heki inspect --imports` lists the submodule in `may_load` for `from pkg import _speedups` where the package binds the name again after importing it (#1642).
- `IMP104` and `IMP302` read `[tool.setuptools.packages.find]` (`where`, `include`, `exclude`, `namespaces`) and `[tool.setuptools] py-modules` to tell which modules the distribution ships, as setuptools finds them: every directory below a `where` directory is a package unless a directory on the way has a `.` in its name or, with `namespaces = false`, lacks an `__init__.py`, and `include` and `exclude` match its whole dotted name as `fnmatch` does. A `tests/` package that setuptools ships is no longer development code, and a package `include` adds (`scripts*`) is package code whose imports of test code it does not ship are reported. A module setuptools installs under another name than heki gives it and the members of a workspace are left undecided, as before (#966, #1643).
- `IMP104` gave exact reports in a project without packaging metadata (a `src/` or `python/` tree run from the checkout), where nothing says that a distribution leaves the imported module out. Such a report now leaves "Package code" open (`no-distribution`). It also gave exact reports for builds whose shipped files heki does not read. heki reads setuptools, Hatch, uv and Flit. Another backend (Poetry, PDM, maturin and the others), Hatch's `include`, `only-include`, `force-include`, `sources` or `artifacts`, `[tool.setuptools] package-dir`, uv's `purelib` or `platlib` data, and a `setup.cfg` with an `[options]` section beside a setuptools build now leave "Development code" open (`unread-build`). The import rules read `[tool.hatch.build] packages` and `[tool.flit.module] name` as the packages a project ships (#1644).
- `IMP102` and `IMP104` gave exact reports in a package that switches its imports to lazy ones on Python 3.15 (PEP 810), where an import does not run where it is written and the reported import works. A call of `sys.set_lazy_imports` or `sys.set_lazy_imports_filter` in the package, or in a project module it may import, or one of them handed on, now counts as dynamic loading and leaves "No dynamic loading" open (`dynamic-loading`). `IMP104` gains that premise. The claims of `IMP102`, `IMP104` and `IMP302` assume that the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`, which the rule pages now say. For a target before Python 3.15, the `__lazy_modules__` listing leaves the timing of the import open, so `IMP102`, `IMP104` and `IMP302` give no exact claim for it, and `IMP101` counts it for no timing class (#1645).
- `IMP302` reported a module that a runtime dependency installs with it, so an import that works on a plain install was reported. What a dependency installs with it now comes from the catalog's new `requires` rows, and a module one of those distributions provides gives no report. The catalog sentinel checks each row against the metadata of the releases its `verified` range selects (#1647).
- A `# noqa` followed by a note without a colon (`# noqa because the loop is idle here`) silenced nothing. It is now read as Ruff reads it, as a bare `# noqa` that silences every rule on its line, and blanks may come before the colon of a list (`# noqa : EFF101` names `EFF101`). With `inline-suppressions = "report"` such a comment is now reported, and `--report-suppressed` lists what it hides. The `lint.inline-suppressions` table also reads `# ruff : noqa`, `# ruff : disable[...]` and `# ruff: NOQA` as Ruff does (#1618, #1653).
- The language server and `heki check --watch` say why a file shows no reports when an edit makes a rule option name what the project no longer holds (an `effect-boundaries` `lambda-parameters` pattern whose only class was renamed). As `heki check`, which fails with the error and exit code 2, the server logs the error as a warning and its folder shows no diagnostics, and the watch prints the error alone, until an edit makes the checks pass again (#1626, #1654).
- `heki recommend` stopped with a configuration error when the `scopes` of an `effect-boundaries` entry named lambdas or what a call passes (`app.cli:<lambda>`), an entry `heki check` accepts. It now compares its candidates with the entries of the list that name places only (#1676).
- `heki recommend` and `heki inspect` read a `call-owners` target with argument conditions (`app.store:Store.save(kind="a:b")`) as a name with its argument list: `heki recommend` proposed the method again, `heki inspect` did not list the target's role, and a colon in a string of the list made both stop with a configuration error that `heki check` does not give. Both now match the target by its name, as `heki check` does (#1676).
- `EFF102` and `EFF103` no longer report a loop that goes round on the `None` of an awaited call as a loop over data. `if (x := await attempt()) is None: continue` tests the value of the `await`, so the call is found behind it, and the `None` a callee gives only after catching an exception is taken for a coroutine function exactly when the call is awaited (#1681, #1695).
- `EFF102` and `EFF103` no longer count a method call on the item of a loop for each iteration when only some overrides in subclasses of the item's class have the effect and no implementation on the class itself does, since each iteration runs the implementation of its own item (#1680, #1695).
- A callee's `isinstance` test is decided at a call also where the caller passes its own parameter as itself, by the class of `self` or the class its annotation names when the annotation admits no `None`. A class that a call's result, a loop's item or a join is typed with does not decide it (#1682, #1695).
- `MUT114`, `MUT115` and `MUT202` no longer take a method call for a change of a builtin list, dict or set by the method's name alone. The call must also pass arguments that the builtin's method takes, since another shape raises `TypeError` on a builtin and so runs some other method (`resolver.reverse(name)` is not `list.reverse()`). A call whose resolved project methods are every implementation it can run is read through what those methods change (#1685, #1697).
- `DATA101` no longer follows the previous value through `numpy.delete`, so a loop that removes an item and appends one is not read as an accumulation. A value grown from the previous one and then cut is still followed (#1686, #1697).
- `MUT115` takes an attribute that a helper changes as shared with the original only when the attribute was not rebound before the call, as it does for direct changes (#1161, #1697).

### Documentation

- The Coding Agents page has a starting `heki.toml` with `import-boundaries` (`entry-packages` and `<private>`), `call-owners` that keeps `time.sleep` and `subprocess` calls in one wrapper module, and `effect-boundaries` with `forbid = ["blocking", "nondeterminism"]`. It also says to keep old violations in the baseline file that `CODEOWNERS` protects, not in inline comments, since an agent copies the suppression comments it sees (#1617).
- The Coding Agents page and the Agent Skill reference follow the skill: the instruction after an edit reads the text output, and the page says when to use the JSON fields (#1616).
- Coding Agents: "After an edit" is now "Before finishing", with and without a Stop hook. The three lines of "Architecture rules with agents" are the ones `heki init` writes. A contract's `message` says why the wall exists and where the code goes instead, and `lint.fail` names the rules whose warnings an agent should fix (#1690).
- The steps that record a new contract's reports with `heki check --update-baseline` now say to delete the baseline that `heki init` wrote first, which `--update-baseline` refuses, and the Agent Skill leaves that to the maintainer (#1683, #1694).
- The Claude Code Stop hook on the Coding Agents page runs from the project root: its script starts with `cd "${CLAUDE_PROJECT_DIR}"`, so it checks the project when the session's current folder is elsewhere (#1651).

## [0.26.0] - 2026-12-08

### Breaking changes

- A group (`<project>`, `<private>`, `<stdlib>` and the others) in `importers`, in `exempt-importers`, or on the importing side of an `ignored-imports` pair of `import-boundaries` is now a configuration error that names the entry and says that groups are only valid for imported modules. Before, such an entry matched nothing, so the contract judged nothing without a word. Name the importing modules by a module or a glob (`"pkg.views"`, `"pkg.views.*"`) instead. The arrow form of an `ignored-imports` pair (`"pkg.cli -> pkg.db"`) still reads (#1602, #1591).

### Added

- `import-boundaries` takes `entry-packages`, a list of packages that the rest of the project enters only through their `__init__.py`. An import of a module below a listed package by an importer outside the package is reported under `IMP201`, and with `module-reads = "report"` so is a read of such a module by value. A report reads `` `app.billing.charges` while `app.shipping.orders` loads, inside `app.billing`, which is entered through `app.billing` only ``. The package's own modules import each other freely, a nested entry package is entered through itself, and a glob (`"app.domain.*"`) makes every package below a layer an entry package. Test modules are not judged, imports under `TYPE_CHECKING` count only with `type-checking = "report"`, and with `reach` only the importer's own imports are judged, as for `<private>`. `allowed-imports`, `ignored-imports` and `exempt-importers` carve imports out as they do for `forbidden-imports`. An entry that names no package with a module below it is an unmatched contract entry. A group or a `module:name` in the key is a configuration error (#1601).
- `forbid = ["nondeterminism"]` on `effect-boundaries`: the boundary reports, under `EFF201`, a call that gives a value that changes from run to run. The catalog tags the clock of the standard library (`time.time`, `time.monotonic`, `time.perf_counter`, `datetime.datetime.now`, `datetime.date.today`, `uuid.uuid1` and the others of their kind) and its random values (the functions of `random` that draw from its hidden generator, `random.SystemRandom`, the functions of `secrets` that draw, `os.urandom`, `uuid.uuid4`). A seeded `random.Random(seed)` and the calls that are deterministic in their arguments (`uuid.uuid5`) are not tagged. The report names the call and says "reads the clock" or "draws a random value". There is one report per scope function, with `nondeterminism` as its baseline target, as for `reads-environment` (#1600).
- `nondeterminism = "clock" | "random" | false` on `[[tool.heki.ecosystem]]`: a library call (`pendulum.now`) joins the tagged calls, and `false` takes a built-in one off (#1600).
- `ignored-imports` of `import-boundaries` takes a pair as a table, `{ importer = "pkg.cli", imported = "pkg.db" }`, beside the `"pkg.cli -> pkg.db"` form, which stays. A group with a reason may hold such tables, and a report names the table in its inline form. A table with another key, with a missing, empty or non-string side, or an entry that is neither a string nor a table is a configuration error (#1602, #1591).
- `heki inspect` accepts `module:Class.method` and `module:function`, the form that snapshot keys and contract scopes use, as the same function as the dotted name (#1607, #467).

### Changed

- `heki check` spends less time in the rules phase. The soundness analysis shares the parts of its per-block state that a step leaves unchanged instead of copying them. On a project of 612 files the rules phase takes 0.09 s where it took 0.14 s. Reports, their order and exit codes are unchanged (#1598).
- `heki check` judges contracts faster on projects with many of them. The class patterns of every contract are matched against the project's classes once per check, through an index of the classes' last names, and the scopes of the effect boundaries are matched once per function for all boundaries (#1603). The `EFF201` searches of the scope functions, the parsing of the `effect-boundaries` contracts and the call-target lookups of `MUT204` now run on every thread. On a project with many contracts and a baseline, the rules phase takes 0.85 s where it took 1.82 s (#1604). Reports, their order and exit codes are unchanged.
- `heki check --watch` and the language server judge the rules over the whole project (the owner contracts, `MUT205`, `EFF112`) once per round of re-analyses after an edit, not once for each file the edit re-analyzes, and check the re-analyzed files side by side at the end of the round. Adding a function to a module that 68 modules import, in a project with contracts, did not finish in 300 s and now takes 4 s. `heki check` without `--watch` does not change (#1599, #1592).
- On the corpus of 378 projects, 0.26.0 reports what 0.25.0 reports, by default and with every rule. The default output holds 526 reports in both.

### Fixed

- `unused-allowances` counted an `allowed-imports` name entry (`"yaml:safe_load"`) or an `ignored-imports` pair with a name as used where the import broke nothing, such as in a contract that forbids another module. Such an entry now counts as used only where the import breaks the contract without it. An `allowed-imports` entry that clears the same import as an `ignored-imports` pair is no longer reported as allowing nothing (#1602).

## [0.25.0] - 2026-12-08

### Breaking changes

- The measured rules are gone. `MUT107`, `OPT103`, `OPT110`, `OPT111`, `OPT121` and `OPT130`, which 0.24.0 ran by default, are opt-in again: they run only when `select` or `extend-select` names their code or name, not for a prefix or `ALL`. The default `heki check` reports only what the exact rules prove and what declared contracts ask for. `lint.measured-heuristic` is removed, and a configuration that sets it is an error that says what to write instead. `--measured-heuristic` and `--no-measured-heuristic` are removed from `heki check`, `heki inspect`, `heki recommend`, `heki baseline upgrade` and `heki server`. A `heki server` started with one of them fails to start (exit code 2), so update editor settings that pass them. `heki rule --all` lists the six rules as `opt-in`, and `heki rule --output-format json` gives them `default_enabled: false`. Baseline entries of the six rules written by 0.24.0 stay in the baseline and match no report while the rules do not run. `heki check --update-baseline` keeps them, as it decides only the entries of the rules that run: select a rule to judge its entries again, or delete them (#1577, #1575).
- A rule's activation is `default`, `opt-in` or `contract`, and every default rule is exact. `MUT118`, `EFF117`, `EFF118` and `OPT112` are opt-in: they run only when `select` or `extend-select` names their code or name. `lint.heuristic = true` and `--heuristic` no longer run them. They only show the withheld heuristic reports of the rules that run. Baseline entries of these four rules written with `lint.heuristic = true` stay in the baseline and match no report unless the configuration names the rules. `heki check --update-baseline` keeps them, as it decides only the entries of the rules that run (#1587, #1576).
- A code or name in `select` or `extend-select` selects its rule whatever its activation. A prefix or `ALL` selects the default rules and the contract rules, so `select = ["ALL"]` selects what no `select` does. `heki check` warns about `ALL`, and about a prefix that matches opt-in rules and no default rule (`--select IMP`) (#1587, #1576).
- `lint.preview` is removed, and a configuration that sets it is an error that says what to write instead. No rule was a preview rule. `--preview` and `--no-preview` are removed from `heki check`, `heki inspect`, `heki recommend`, `heki baseline upgrade` and `heki server`, and a `heki server` started with one of them fails to start (exit code 2) (#1587, #1576).
- `heki rule --output-format json` has a new schema, `rule-2.json`. Its `stage` field is gone, and `experimental` (an object, or null) says whether a rule is experimental. `activation` no longer takes `preview`. `rule-1.json` stays published. `heki rule --all` prints `default`, `opt-in` or `contract` in its Activation column, with `, experimental` after an experimental rule, where 0.24.0 printed `measured` for the measured rules. `heki check --generate-prompt --output-format json` is version 2: `heuristic_rules_off` and the `preview` field of the selection are gone. The JSON of `heki recommend` keeps `heuristic_rules_off`, always 0, as `heki recommend` no longer counts heuristic rules that are off (#1587, #1576).
- A report's severity is what fails a run. A heuristic report is a `warning` whatever its rule's default severity, in every output: the text label (`[warning, heuristic]`), the JSON `severity`, the SARIF `level`, the language server's severity and the GitHub annotation level. A report of a contract with `fail = true`, or of a rule that `lint.fail` names, is an `error` and fails the run at either `fail-on`. A heuristic one shows `[error, heuristic]`. `lint.severity` is honored as written: `"error"` on a rule makes its heuristic reports errors, so they fail the run (exit code 1). Under `fail-on = "warning"`, a heuristic report of a rule whose default severity is `error` is now a `warning` annotation on GitHub. `certainty` and `consequence` stay in the JSON, and baselines are unchanged (#1588, #1582).
- The text output changed with it. The summary line of a run that shows reports counts errors and warnings, and the heuristic reports among them, for example `Found 1 error(s) and 1 warning(s) in 3 file(s) (1 heuristic).` in place of the 0.24.0 form `Found 1 bug(s), 2 possible bug(s) and 2 improvement(s) in 133 file(s): 1 error(s), 4 warning(s).` A run that shows only warnings reads `...: no errors, 2 warning(s) (1 heuristic).` With a baseline the line reads `Found 2 Ratchet regression(s) in 3 file(s): 1 error(s), 1 warning(s) (1 heuristic).` The line of a run with no report is unchanged. The full format lists the reports in the order of the concise and JSON formats, without the headings "Possible bugs" and "Improvements". The concise format shows the same label as the full format, `[error]`, `[warning]` or `[error, heuristic]`. The note on reports that do not fail the run says "warnings" (#1588, #1582).
- `heki check --include-size-dependent` is removed. A run that passes it stops with exit code 2 and a hint. `--fix` and `--diff` now apply the safe fixes of every rule that runs, so `--fix` with a size-dependent rule selected (`OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130`) rewrites its proven reports. A report whose rewrite is not proven still has no fix. To read the reports of such a rule without rewriting the code, list it in `lint.unfixable` (#1595, #1593).

### Added

- New opt-in heuristic rule `EFF124` (`retry-repeats-effects`): a second attempt of a call over the same input (a call in an `except` clause after the same call in the `try` body, a retry loop whose clause can go round it again, a redo that one outcome of a test of the first result selects, where nothing else reads that result) that may repeat what the first attempt changed (the output, module globals, a receiver or argument both calls share): what it changed before it raised, for a retry, or before it returned, for a redo. In `parse(names)` followed by `parse(names, strict=False)` in an `except Refused:` clause, where `parse` calls `warnings.warn` before it raises `Refused`, it reports the second call. It gives no report where it lacks a fact it needs: an earlier clause whose classes heki cannot tell (`except self.retry_on:`), an attribute read twice that a store may replace between the calls, and a redo whose first result goes to `len` without being known as a builtin container. Enable it with `extend-select = ["EFF124"]` (#1579, #1559, #1590).
- `lint.unfixable` names rules (codes, names or prefixes, as `ignore` takes them) whose fixes `--fix`, `--diff` and `--unsafe-fixes` do not apply. `heki check` still reports them, and the language server still offers the fixes. An unknown selector is a configuration error. It is a configuration key only, with no command-line flag (#1595, #1593).

### Changed

- `heki recommend` and `heki init` propose `MUT107` again where it reports (#1577, #1575).
- On the corpus of 378 projects, the default output of 0.25.0 holds 526 reports in 90 projects, where 0.24.0 held 2,313 in 226 on the same machine. The 1,787 removed reports all come from the six rules that are opt-in again: 584 `OPT110`, 556 `OPT103` (8 exact), 367 `OPT111` (2 exact), 130 `OPT121`, 122 `MUT107` and 28 `OPT130` (#1577). No report is added. With every rule selected, the output holds the same 18,468 reports as 0.24.0's, 2,630 exact and 15,838 heuristic, and 6,647 heuristic reports change from `error` to `warning` (#1588). The downstream project with contracts that each release is checked on keeps its 58 reports with its baseline. Without the baseline, 4 heuristic `IMP101` reports become errors, as its configuration names `IMP101` in `lint.fail` (#1588). Under `ALL`, its `OPT111` report and, with heuristic reports shown, an `OPT112` report are gone, as both rules are opt-in now (#1577, #1587).

### Documentation

- The adoption guide has a starter recipe, "Stop new calls of a legacy API". It uses a `call-owners` contract with `allowed-callers = []` and `fail = true`, and records the calls that exist today in the baseline, so that a new call fails with a message that names the replacement (#1596).
- The precision page counts ten assumptions of the exact tier (R1 to R10), and the JSON Schemas say R1-R10. The table of harm of the exact `OPT` reports says that its rows describe the tier certified in 0.2.0, and the measured section of the page is gone (#1577, #1575).
- The rule summaries no longer start with "Opt-in:". The Activation column and the rule pages say it, with Default, Opt-in or Contract (#1587, #1576).
- The rule index marks the size-dependent rules with 🛠️ and the 🔧 badge is gone. Their fix label reads "Safe fix (`--fix`), pays off with size" (#1595, #1593).
- The `heki recommend` docs say that a bug rule whose harm is not assessed yet is listed for review and never enabled (#1590, #1586).

## [0.24.0] - 2026-12-07

### Breaking changes

- The rules whose heuristic reports are measured at least 95% right about the code, in a sample of at least 25, and whose real harm is not below 10% (the measured rules, read from the published measurements in `docs/precision.md`), now run by default and for their prefixes and `ALL`, and show their heuristic reports: `MUT107`, `OPT103`, `OPT110`, `OPT111`, `OPT121` and `OPT130` as of the round-5 measurement. Each of their reports is heuristic or an `OPT` warning, so none fails a run at the default `fail-on = "error"`. `fail-on = "warning"` makes them fail a run as any warning does, and `lint.fail` as any rule it names. An experimental rule (`IMP101`) and a rule with little real harm (`MUT108`) stay opt-in. `lint.measured-heuristic = false` or `--no-measured-heuristic` makes the measured rules opt-in again, and `--measured-heuristic` turns them on over a configuration. A ratchet baseline recorded before shows their reports as new, and `heki baseline upgrade` records them. `heki rule --all` prints `measured` in the Activation column, and `default_enabled` is `true` for them in `heki rule --output-format json` (#1565, #1560).
- A `heki check` text run that shows no report starts with what it checked, for example `Checked 133 file(s) (1413 function(s)) with 18 rule(s) for changes to objects other code holds, ...: no reports.`, in place of `All checks passed (133 file(s)).` and the separate `Checked ... function(s)` line after it. With a baseline that holds reports back, the line ends with `no reports besides the 3 recorded in heki-baseline.toml.` A run that shows nothing prints at most three lines, without a blank line. The line on withheld heuristic reports, in `heki check`, `heki check --watch` and `heki generate-prompt`, is now ``Not shown: 5 heuristic report(s), which may be wrong about the code. Add `--heuristic` to see them.`` It no longer counts the reports by rule or the heuristic rules that are off. A script that reads these lines sees the new text (#1566, #1561).
- The summary line of a `heki check` text run that shows reports counts bugs, possible bugs and improvements apart, for example `Found 1 bug(s), 2 possible bug(s) and 2 improvement(s) in 133 file(s): 1 error(s), 4 warning(s).` in place of `Found 5 diagnostic(s) in 133 file(s): 1 error(s), 4 warning(s).` A bug is an exact report of a rule whose consequence is a bug or a minor bug, a possible bug is a heuristic report of such a rule (heki has not shown that it holds), and an improvement is a report of a rule whose consequence is a slowdown (`heki recommend` prints the consequence of each rule). A report of no rule, such as `invalid-syntax`, counts as another report (`and 1 other report(s)`). A run whose reports are all improvements starts with what it checked and ends with `no bugs, 2 improvement(s).` With a baseline the line reads `Found 3 Ratchet regression(s) in 3 file(s) (1 bug(s), 1 possible bug(s) and 1 improvement(s)): ...`. The full format lists the bugs first, then the possible bugs and the improvements under the headings `Possible bugs: heki has not shown that they hold` and `Improvements: slower code that computes the right result`. The concise format (one line per report), JSON, SARIF and GitHub output keep the report order, with no headings. Exit codes do not change (#1566, #1561).
- The numbered lines at the top of `heki recommend` list what heki found in the code first (a bug to fix or a rule to turn on, the read-only parameters to mark, a new line with the reports more rules would add here and the `heki check --extend-select` command that shows them, a rule the code follows), and the largest part of the code heki cannot see into last, a source root included. The line on a rule the code follows calls its block a contract, not a `read-owners`, `write-owners` or `effect-boundaries` table. The "Code heki cannot see into" section now comes after "Why some reports are heuristic". "Read-only parameters" says `group(s) heki is sure of` in place of `group(s), exact` and "the exact groups". JSON keys do not change, and the `content` field of `heki recommend --output-format json` holds the new text (#1566, #1561).
- A type alias of `Annotated[T, ...]` whose metadata is a call (`SessionDep = Annotated[Session, Depends(get_session)]`) now names `T`, as the annotation written directly does: by plain assignment, `TypeAlias`, nested `Annotated`, `typing.Annotated` or `Annotated` imported under another name, from another module, and with `Optional` or `| None` around it. Before, such an alias named nothing, so a parameter annotated with it had no class. The rules that read the class of a parameter can now report through such a parameter where they reported nothing before, for example `EFF103` on a database query per item through a helper taking `session: SessionDep` (#1568, #1562).

### Added

- `heki check --output-format json` gives each report a `consequence` field, as its rule declares: `bug`, `minor-bug` or `slowdown`, and `null` for a report of no rule (`invalid-syntax`, a report on a suppression comment). The JSON schema `check-1` and the coding-agent docs list it (#1566, #1561).
- `heki recommend` names the attribute behind a call on an `Any` value when the value is an item of that attribute (iterated, copied with `list(...)` or `sorted(...)`, or subscripted): "the items of `Tree.children`, annotated `list[Any]`". When the project stores at most 3 classes there and the module can name them, it offers the annotation that names them (`list[Leaf | Branch]`) with the store sites. The offer is shown only when a trial run with the annotation applied leaves fewer of these calls unresolved. The value under a literal key of a dict whose every key is literal is listed as a `TypedDict` candidate. The JSON output gains `blind_spots.unresolved[].slot` (absent for other groups) and the run label `slot-trial` (#1563, #1551).
- `heki inspect` shows writes to the program's output (`warnings.warn`, `print`, `pprint`, `traceback.print_*`, the `logging` functions and the members of `logging.Logger` and `logging.LoggerAdapter`) as the effect `output`, and a function whose only evidence is such a write is `impure: writes_output` instead of `pure`. `[[tool.heki.ecosystem]]` entries accept `effects = ["output"]`. `heki check` does not compute the effect and `heki snapshot` leaves it out, so no report changes, `MUT103` included (#1554, #1550).
- `heki inspect` of a method lists the slots of its class: for each container attribute, the classes the project's changes in place add to its items, its values, or the value under a literal key, with the lines of the stores. An annotation that names the items as `Any` does not hide them. Only `heki inspect` and `heki recommend` compute it (#1555, #1551).
- `heki inspect` lists, for each exception class a function may raise, what outlives the call that may change before a raise of it (`before`) and past one, on the way the call would have gone on (`after`): parameters by name, attributes of `self` (at most eight), module globals, the output, and `open` when heki cannot tell. A call's effects count through the arguments it binds. Only `heki inspect` computes it, and no rule reads it, so `heki check` reports do not change (#1564, #1559).

### Changed

- On the corpus of 378 projects, the default output of 0.24.0 holds 2,313 reports in 226 projects, where 0.23.0 held 526 in 90 on the same machine. The 1,787 added reports all come from the measured rules that now run by default: 584 `OPT110`, 556 `OPT103` (8 exact), 367 `OPT111` (2 exact), 130 `OPT121`, 122 `MUT107` and 28 `OPT130`. All of them are heuristic except those 10 exact `OPT` warnings (#1565). With every rule selected, the output is the same as 0.23.0's: 18,468 reports, 2,630 exact and 15,838 heuristic. The downstream project with contracts that each release is checked on gains 2 heuristic `OPT111` reports under `ALL`, as the measured rules now run for `ALL` too. With its committed configuration its reports are the same.

### Fixed

- `MUT121` (opt-in) no longer reports a class whose `__setstate__` calls a class's `__init__` with the object as its first argument (`Base.__init__(self)`). That call runs `__init__` as `self.__init__()` and `super().__init__()` do, so the attributes `__init__` sets are restored (#1552, #1522).
- A list field of a pydantic model annotated with an alias of `Annotated[list[...], ...]` whose metadata holds a call (`Tags = Annotated[list[str], Field(max_length=3)]`, also by a `type` statement or imported) may be capped by that validator: `EFF102`, `EFF103`, `OPT112`, `OPT113` and `DATA101` now report a loop over it as heuristic, as with the annotation written directly. Before, such loops could be reported as exact (#1568, #1562).
- `heki inspect` counts a module global that a call hands through a parameter default (`def note(name, seen=_seen)` called as `note(name)`): the caller changes that global when the callee changes the parameter, as when it passes `_seen` itself. A global of another module is named with its module (`pkg.m._seen`). Before, such a caller could show as `pure`. `heki check` reports do not change, as no rule reads these changes (#1553, #1549).

## [0.23.0] - 2026-12-06

### Breaking changes

- `EFF102`, `EFF103`, `OPT113` and `DATA101` report a loop over a list whose length constructing its instance checks at 16 or fewer as heuristic, not exact, so `heki check` no longer shows it without `--heuristic`. The check is a pydantic `Field(max_length=3)` (or `max_items=3`) on the field, also through `import pydantic` and inside `Annotated[...]`, a `conlist(str, max_length=3)` annotation, also inside `Optional[...]`, or a `__post_init__` that raises when `len(self.nodes) > 3`. It runs at construction only, and the list may grow afterwards. A larger cap changes nothing. A cap named by a module constant counts by its value (`MAX_TAGS = 3`). A cap heki does not read as a number (a name bound more than once or imported) may be 16 or fewer too, and makes the report heuristic (#1532, #1226).
- A loop over such a field that holds an immutable sequence (`tuple[str, ...]`, `frozenset`, `str`, `bytes`) is not reported when nothing rebinds the field after construction: the class is a frozen dataclass or `NamedTuple`, its pydantic configuration is frozen (`model_config = ConfigDict(frozen=True)`, `class Config: frozen = True`, or `class M(BaseModel, frozen=True)`) and no code stores the field through `object.__setattr__`, or no code of the project stores the field at all (#1532, #1226).
- `__getstate__` states are read by key: a copy of the instance namespace with keys deleted or popped, a comprehension that leaves keys out with `!=` or `not in`, and dict displays of the instance's own values. The restored attributes of such classes keep their known types, so `EFF101` and the other rules that read attribute types can report on them where they reported nothing before. Contracts see a restoring class whose `__getstate__` renames or adds keys restore those names, and one whose `__setstate__` calls `super().__setstate__(d)` with a dict built in the method restore any name (#1519, #997).
- A write through a value that may be any module (`types.ModuleType`, `sys.modules[name]`) is a write of a name of a module heki cannot name. A namespace target (`pkg.m:X`) reports it under `unresolved = "report"`: `m.X = 2` and `setattr(m, name, v)` were silent for such a target before. `sys.modules[__name__]` is the module itself, so a computed name written through it writes that module's namespace. A project subclass of `types.ModuleType` is written as that class (#1533, #846).

### Added

- New opt-in rule `MUT121` (`restored-attribute-unset`, heuristic): an instance that pickle or copy rebuilds from a state, or that `cls.__new__(cls)` makes, lacks an attribute `__init__` sets, nothing sets it later, and a method reads it. The read raises `AttributeError` on such an instance. The rule knows where a module makes instances without their `__init__` (`cls.__new__(cls)`, `C.__new__(C)`, `object.__new__(C)` outside `__new__`), the attributes the function stores into each such object before it hands it on, and which attributes code stores outside `__init__`, by receiver class. Enable it with `extend-select = ["MUT121"]` (#1520, #1521, #1465).
- New opt-in rule `EFF121` (`input-error-escapes-entry`, heuristic): a call the catalog says raises on bad input or a missing file (`tomllib.loads`, `json.loads`, `Path.read_text`, `open`, `Path.expanduser`, `str.encode`), given a value that is no constant, whose exception no `except` takes on the way up to an entry point, so bad input ends the program in a traceback. Entry points are the functions `[project.scripts]` and `[project.gui-scripts]` name, the `if __name__ == "__main__":` blocks, and the functions the new `lint.exceptions.entries` key lists. The report is at the failing call, one per call, and says when the entry also exits with 1 for a result. Enable it with `extend-select = ["EFF121"]` (#1529, #1435).
- `heki inspect` shows the exceptions a function may raise (`raises` in the JSON report, a `raises` line in the text): `raise` statements of the project and calls of library functions the catalog says raise by design, less what the `except` clauses on the way take, through the calls between. The catalog lists them for the standard library parsers (`json.loads`, `tomllib.loads`), file reads (`open`, `Path.read_text`), `Path.expanduser`, `Path.resolve`, `str.encode`, `bytes.decode` and `time.sleep`, with what makes each raise (bad input or the environment). Each class lists up to four places it is raised, with the calls leading there. The list says the function may raise more when a call on the way is one heki cannot resolve. `heki check` does not compute it (#1527, #1528, #1435).
- New opt-in rules for modules with a `__getattr__` (PEP 562). `IMP105` (`lazy-name-listed-twice`) reports a `__dir__` or module function that returns `globals()` and the table of lazy names joined as a list or tuple while the hook or a submodule import binds a lazy name, so the name is listed twice once read. `IMP106` (`lazy-name-missing-from-dir`) reports a literal `__all__` naming what only `__getattr__` serves in a module with no `__dir__`. A hook that tests its name against a table whose values are not functions or classes (`_LAZY = {"Engine": "pkg._impl"}`) serves the table's keys, for the hooks a module defines and those a factory makes. Both rules are heuristic. Enable them with `extend-select = ["IMP105", "IMP106"]` (#1524, #1525, #1466).
- `EFF117` (heuristic) treats state of the process as shared state, each piece on its own: the environment variables (`os.environ` items and methods, `os.putenv`, `os.unsetenv`), a file descriptor `os.dup2` replaces under a constant number (`fd 2`), the standard streams, the working directory (`os.chdir`), `sys.path` and `sys.modules`, the warning filters, the umask, and the locale. A write of one of them holding no lock, while another write of the same piece holds a thread lock, is reported as for an attribute or a global. The calls and module attributes come from the ecosystem catalog: the `environment_write` rows that `writes-environment` boundaries read, and new rows for the rest (#1523, #1417).

### Changed

- `heki check` propagates the call graph level by level and solves the functions of a level that are not on a call cycle in parallel. Propagation takes 12 to 28 % less wall time on large projects. Output is unchanged (#1535).
- On the corpus of 378 projects, the default output of 0.23.0 holds 526 reports in 90 projects, the same reports as 0.22.0 held on the same machine. With every rule selected, the output holds 18,468 reports, 2,630 exact and 15,838 heuristic, where 0.22.0 held 18,650, 2,630 and 16,020. No exact report is added, removed or changed. 21 heuristic reports are added: 18 `EFF117` on state of the process (#1523), 2 `EFF112` and 1 `EFF105`. 203 are removed: 169 `MUT115` comprehensions that only find items (#1536), 31 `EFF112` (#1539, #1540), 2 `OPT113` (#1538) and 1 `EFF102` (#1532). 6 `MUT115` reports change only their message, which now names the copied value (#1537). The downstream project with contracts that each release is checked on loses 5 heuristic `MUT205` reports, writes with a computed name through `sys.modules` values that heki now types as modules (#1533). Its other reports are the same.

### Fixed

- `EFF102`, `EFF103`, `OPT112`, `OPT113` and the other rules that read loop sizes count a slice stop that `min()` caps with a constant (`rows[:min(n, 5)]`) as fixing the loop when every other operand is 0 or more where the `min()` runs: a `len()`, a `max()` with a constant of 0 or more, or a value a test on every path to it finds positive (`if n <= 0: return`, a body under `if n > 0:`). The other operand may also be shown 0 or more only on the paths that fill the sliced name, when the other paths leave it an empty `[]`, `()` or `list()` that nothing grows (`dates = []`, then `if cards > 0: dates = load()` before `dates[:min(cards, 2)]`). Such a loop with a cap of 16 or fewer is no longer reported. One with a larger cap is reported as heuristic, as a capped `range` is (#1530, #1531, #1226).
- A pydantic model's nested `class Config` without bases is read for the settings heki reads from `model_config` (`regex_engine` for the pattern checks of `DATA104`, `frozen`), and a boolean literal counts as a value (#1532, #1226).
- A store under a name known only at run time through a module value (the PEP 562 lazy import `setattr(sys.modules[__name__], name, value)`, `setattr(sys.modules[name], child, None)`) no longer makes every object `sys.modules` holds an object of unknown class, and no longer leaves a library module variable (`sys.modules`, `sys.stdout`) untyped. A library module variable loses its type only when a module stores it by name. Effect boundaries and `write-owners` targets naming a class attribute no longer report such writes, and what heki knows of the attributes of the project's classes stays as it was (#1533, #846).
- `OPT113` no longer reports a membership join (`p in s`) when the inner item's class has a `__contains__` of the project, such as a range test (`lo <= x <= hi`) or a set described by a rule. No index of the items an iteration gives finds what that method accepts (#1538, #1514).
- `MUT115` (opt-in) no longer takes a comprehension that only finds or indexes items for a shallow copy. A comprehension is a copy only when it stores every element of the value (no `if` clause, no `continue` before the store) and a dict comprehension stores each one under the key the value holds it at. `[item for item in items if item.key == key]` and `{item.key: item for item in items}`, followed by a change of the found item, are lookups and are not reported (#1536, #1513).
- `MUT115` no longer shows internal names in its message. It names the copied value the way the source writes it, such as the variable or the capture's name in an or-pattern (`case {"a": rows} | {"b": rows}:`), and says "the copied value" when the source has no name for it, as in `list(work_items or [])`. It used to print names such as `.boolop_2`, whose number changed as the file was edited (#1537, #1515).
- `EFF112` (opt-in) takes a sort key as one that tells every pair apart when each value it can return is the element or a tuple holding it, at any place and through a conditional expression: `key=lambda n: (alias[n], n) if n in alias else (n, "")` and `key=lambda n: (n, len(n))` no longer report ties. A key that unpacks the element with `*` (`(*n.lower(), *n)`) is now taken as one that may tie (#1539, #1512).
- `EFF112` no longer reports an item read by key from a container the function fills at keys that are no position (listed entries, a set's elements, text, a text constant), when the container is a parameter or chosen between a dict and another value: `for gl in glob.iglob("*.txt"): pre[gl] = 1` then `print(pre[name])`. The container written whole, listed, iterated or read through `keys()` is still reported (#1540, #1516).

## [0.22.0] - 2026-12-06

### Breaking changes

- `heki check` with a directory and a file (`heki check src tests/conftest.py`) analyzes every path given and shows every report of them. It used to analyze the directories only and show the reports of the files, so the directory's reports were hidden behind "No reports in or through 0 touched file(s)". A file that is no Python source given next to a directory (a configuration file) is not analyzed. A file given alone or with other files is still checked in its project, as `--touched` does (#1480, #1430).
- `MUT111`, `MUT202` and `MUT114` name the function holding a list, set or dict comprehension for a site in the comprehension under `target-version = "py311"`, as they do for Python 3.12 and later (`Check.compare`, not `Check.compare.<locals>.<listcomp>`). `MUT111` gives one report per function and property, so a line that read the property in a comprehension's outer iterable and in its body no longer has two reports, and the report no longer depends on which packages the paths add. Baseline entries key on the function name: on a Python 3.11 project, entries of these reports in comprehensions get a new key. Run `heki baseline upgrade` once after upgrading (it lists them as "re-keyed, function changed"). The baseline format version does not change (#1480, #1431).
- `MUT101` and `MUT111`: a `__setattr__` or `__delattr__` bound after a class body now drops the writes of that class and its subclasses only. A store through a parameter drops the writes of the classes a class decorator naming the function, or a call of it, hands that parameter, and keeps the reports of every other class, heuristic. A store in a test module counts only for writes in test modules. Reports can appear where one such store silenced the whole project. `heki check` prints a note when such a hook drops `MUT101` or `MUT111` reports, with the hook, the classes and the place, and `heki assumptions` lists those stores. The `MUT101` message says "rebinds" for a write that rebinds the attribute, and "mutates" only for a change in place (#1476, #1425).
- `MUT101` and `MUT111` take a store of a key found missing as harmless only for a cached property that reads the dict by item alone (`self._blobs[path]`, also through `self` helpers, outside a `try` or `with` block). A property that tests a key's presence, takes the length, iterates, calls `get`, or catches the `KeyError` now gets a report for a store under `if key not in d:` and for `d.setdefault(key, v)`, which were exempt before whatever the property read (#1475, #1416).
- `write-owners` targets naming a module's name (`pkg.api:LIMIT`) now see bulk changes of the module's namespace. `vars(api).update(LIMIT=1)`, `api.__dict__.update({"LIMIT": 1})` and `ns |= {"LIMIT": 1}` on `ns = vars(api)` are `MUT201`. `clear()`, `popitem()`, `update(other)` or `|= other` with a mapping whose keys heki cannot read, and `setattr`, `delattr` or a namespace store with a computed name, may write any name of the module: `MUT205` with `unresolved = "report"`, and `EFF201` (`unresolved-writes`) for an effect boundary with `unresolved = "report"`. On an instance, `update` with keywords and `|=` with a constant mapping are now `MUT201` of the names they give instead of `MUT205`, and one giving no target's name is no longer reported (#1450, #1386).
- A call through a name bound once to a bound method (`translate = self.parts`, then `translate(v)`, or `getattr(self, "parts")`) is now the call of the method on its receiver for `MUT114`, `MUT119` and `EFF116`: its targets are every implementation when the direct call's are. `MUT114` reports of the shape move from heuristic to exact (2 on the measurement corpus, both a real change of a cached list), and `MUT119` and `EFF116` now report the shape where they reported nothing. A name bound on more than one path, a receiver of unknown class, and `getattr` with a default stay as before (#1453, #505).
- A store giving `self` a new subclass of its own class (`self.__class__ = type(name, (type(self),), {"__doc__": text})`, also with `self.__class__` as the base, a dict display of string keys and constant, string or display values) binds only the names of the dict. Reports through the other members of the class and its subclasses go from heuristic back to exact. Any other store of `__class__`, and a family with `__init_subclass__`, `__setattr__`, `__class__`, a custom metaclass or a base outside the project, keeps every member open as before (#1454, #1189).
- An awaited call (`await obj.get()`) no longer runs a candidate implementation that is a plain `def` declared to return only values that cannot be awaited (a builtin type such as `str`, or a project class without `__await__` in it or a subclass): awaiting its result raises `TypeError`. `EFF101` and the other rules that follow call candidates lose the reports that came only through such a candidate, for example a synchronous provider found through a protocol whose method is `async def` (#1487, #1462).
- `OPT113` reports a nested loop that matches an outer key by membership in the inner item (`for ref in refs: for refs_of in models: if ref in refs_of: break`) as the same join as `a == b`, with the same tiers and size bounds. The exact tier also needs the inner item to be a builtin container, whose `__contains__` runs no project code. New reports can appear in the default output (#1481, #1436).
- `MUT112` reads the annotation of a parameter a function hands on as itself: a callee that copies a `Mapping` or a `list` and returns anything else as it is returns a new object for a `dict` or `list` argument, and an `isinstance` test of a container ABC holds for a container of its family. It no longer reports a value whose only borrowed state is a parameter the function has already changed in place on every path to the change (#1479, #1428).
- `MUT120` no longer reports changes of the container a property annotated with a mutable container type (`dict`, `list`, `set`, their `typing` aliases, a mutable ABC) returns: such a property hands out a container meant to be changed. A `Sequence`, `Mapping` or `AbstractSet` property changed through a helper that does not see the view's type, and rebinds through such helpers, are still reported (#1479, #1429).
- The summary `heki check` writes after its reports has a new layout. A blank line separates the reports, the count line, the notes and the list of rules. The count line names the errors and the warnings (`Found 3 diagnostic(s) in 8 file(s): 1 error(s), 2 warning(s).`), the note on reports that do not fail the run is shorter, and the rules reported are aligned rows: code, name, `heki rule` command, page. The note on withheld heuristic reports counts them by rule ("Not shown: 2 heuristic report(s) (EFF103 1, MUT114 1), which may be wrong about the code. `--heuristic` shows them and runs 4 more heuristic rule(s).") and is left out when no report is withheld, also when heuristic rules are off. `heki check --watch` and the agent prompt print the same note. A run that passes now says what it checked, by the functions of the analyzed files and the rules that ran and what they look for ("Checked 11 function(s) with 12 rule(s) for changes to objects other code holds, blocking calls and other side effects, ..."), and the line pointing to `heki recommend` says what it gives: "Next: `heki recommend` lists the rules worth turning on here and the parameter types the code already keeps." The first line of a passing run, the reports, the exit codes and the JSON, SARIF, GitHub and other machine-readable outputs do not change. A script that reads the summary lines on stderr sees the new layout (#1498, #1499, #374).
- The numbered lines at the top of `heki recommend` start with what to do ("Fix the bug heki is sure of at ...", "Turn on MUT107: ...", "Keep a rule the code follows today: ...", "Mark 1 group(s) of parameters the code never changes as read-only ...", "Annotate the parameters behind ..."). Its sections are renamed "Read-only parameters", "Rules to turn on", "Code heki cannot see into", "Rules the code already follows (contract candidates)" and "Why some reports are heuristic". The last one lists the first 5 causes and counts the others, which `--all` lists. The JSON output does not change (#1498, #374).
- The text output of `heki inspect`, `heki assumptions`, `heki baseline summary`, `heki baseline upgrade` and `heki library-types show` has a new layout. JSON output, the summary snapshot and exit codes do not change. A script that reads the text sees the new layout (#1500):
  - `heki inspect`: a blank line before each section with lines under it (`effects`, `changes`, `callees`, `callers`, `reports`, ...). Sections of one line in a row (`retains`, `returns`, `reports  none`, ...) form one block with their values aligned. The reports are aligned rows: location, code, message.
  - `heki assumptions`: one aligned row per hazard (`path:line:column  kind  in function`), and on stderr a count line (`Found 3 A1 hazard(s) in 2 file(s).`, or `No A1 hazards (N file(s)).`) and a line saying how many files and functions were checked, each after a blank line. The old line `[function] A1 hazard: kind` and the `Checked ... IR function(s)` line are gone.
  - `heki baseline summary`: the code and the name of a rule, and the kind and the name of a contract, are two columns (`EFF101  async-blocking-call`). The note about entries without a contract comes after a blank line.
  - `heki baseline upgrade`: the changes are aligned rows per cause (`removed, matched no report:  EFF102  1  EFF103  1`), after a blank line, and the note on the recorded group after another.
  - `heki library-types show`: the module roots, the declarations and the notes are sections after a blank line with a title of their own. The declarations are aligned rows: name, path, kind. When no environment is found, the steps tried are numbered.
- `heki rule --all` prints a table: a row of column titles (`Code`, `Name`, `Certainty`, `Severity`, `Activation`, `Fix`, `Summary`), then one aligned row per rule, two spaces between columns. The bracketed `[exact     on       fix=false]` fields are gone: the certainty and the activation have their own columns, the new `Severity` column gives the rule's default severity, and `Fix` says `yes` or `no`. A legend under the table says what each word of the `Activation` column means: `on`, `off`, `opt-in`, `contract` and `preview`. A script that read the old text should read `heki rule --all --output-format json`, which does not change (#1501, #1458, #1418).
- The summary of `heki init` puts a blank line between the files it wrote, its notes and the `Next:` line (#1501).

### Added

- `read-owners` takes `guarded-by`, as `write-owners` does: the thread lock the reads of its targets hold. `MUT203` reports a read of a target that holds none of it (an attribute load, a `for` loop over it, a copy), and `allowed-readers` names the functions that may read without it. A read holds the lock inside `with`, after `acquire()`, under a helper returning holding it, under a `threading.Condition` made on it, when a call of the private helpers between the reported function and the read holds it, or in a generator that runs inside the lock. A read in a lambda or nested function runs where it is called and counts as not holding the lock. A lock entry that names nothing is reported with the other unmatched entries (#1455, #1457).
- `import-boundaries` takes the group `<private>` in `forbidden-imports`: an import of a private module (`pkg.model._impl`) from another package of the same top-level package is reported under `IMP201`, naming the package that owns it. Test modules and imports under `TYPE_CHECKING` (unless `type-checking = "report"`) do not count, a friend is an `ignored-imports` pair, and dunder modules are not private. One block covers the whole project (#1456, #734).
- New opt-in rule `DATA102` (`merged-json-kinds`): a JSON value hashed or compared where Python merges `true` with `1` and `false` with `0`. It reports a set member (a display, `set()`, `frozenset()`, `s.add(v)`), a dict key (a display, `dict()`, `dict.fromkeys()`, `d[v]`, `d[v] = x`), `==`, `!=`, `in` and `not in` against another value or `0`, `1`, `True`, `False`, the equality of sequences holding such values, and an argument of a function cached by `functools.cache` or `lru_cache` without `typed=True`. A JSON value is what a `data-value = "json"` row gives, and while the rule runs a value of a declared union of `bool` and a number counts too. An `isinstance(v, bool)` or `type(v)` test on every path, also in the same condition, or a `data-key = true` function keeps the kinds apart. Enable it with `extend-select = ["DATA102"]` (#1491, #1390).
- New opt-in rule `DATA103` (`json-falsy-as-absent`): a truthiness test (`if v`, `not v`, `v or d`, `bool(v)`) of a declared JSON value that is not declared a container, where a `false`, `0` or `""` reads as absent. `is None` tests and `enum: list[Any]` attributes are not reported. Enable it with `extend-select = ["DATA103"]` (#1491, #1391).
- `DATA102` and `DATA103` follow a data value through items, iteration, sequences and the calls of the project to the sets, dict keys, comparisons and truthiness tests it reaches, stopping at `isinstance(v, bool)` and `type(v)` tests and `data-key` functions, and report the call handing it to a function that hashes, compares or tests it. They are heuristic until certified. A value that came out of a call heki cannot resolve is reported with the `unresolved-call` cause open. The `DATA` family now covers values of data formats and data libraries (#1490, #1491, #1390).
- Two new ecosystem keys describe data values: `data-value = "json"` on a function says its result is a value a JSON, YAML or TOML loader builds (on an attribute, what reading it gives), and `data-key = true` on a function says its result keeps such a value's kinds apart (`true` from `1`). The built-in catalog marks `json.load` and `json.loads`, `tomllib.load` and `tomllib.loads`, PyYAML's `safe_load`, `load`, `full_load` and `unsafe_load`, and `orjson.loads`. `[[tool.heki.ecosystem]]` takes both keys for library and project symbols (#1489, #1390).
- New opt-in rule `DATA104` (`invalid-regex-pattern`, heuristic): the `pattern` of a pydantic model's field (`Field`, `StringConstraints`, `constr`) that the Rust `regex` engine refuses, such as look-around or a backreference, so building the model raises `SchemaError`. The engine comes from the model's configuration, read along its bases in other modules too (class keywords and `model_config`). A model choosing `"python-re"` is not checked yet (#1492, #1446).
- `MUT112` (opt-in) reports `raise X from Y` when `X` is a new exception on one path and the exception an `except ... as e` clause caught on another, for example `raise as_sdk_error(error) from None` where `as_sdk_error` returns `error` when it is already an `SDKError`. On that path the raise replaces the cause of the caught exception and hides its context. `raise e from None` of the caught exception itself, a raise after `if (x := wrap(e)) is e: raise`, `from x.__cause__`, and a helper path that an earlier `except` clause of the same `try` rules out are not reported (#1488, #1441).
- `EFF112` (opt-in) counts the message of a raised exception of a project class as an output when the class's bases reach a builtin exception and it defines no `__str__` (`class Error(Exception)`, then `raise Error(...)`), as it counts `ValueError`'s. The new `[tool.heki.lint]` key `set-order-output-warnings = true` makes the text of `warnings.warn` one too (#1485, #1427).
- `[[tool.heki.ecosystem]]` takes a new key, `context-token`. `context-token = true` says that a `with` over the call's result, or over an instance of the class, sets a context variable until it exits. `context-token = { reset = "opentelemetry.context.detach" }` says that the call sets one and returns a token, and the value stays set until the token is handed to `reset` (a function by its dotted path, or a method of the same receiver by its name). The catalog has rows for `contextvars.ContextVar.set`, OpenTelemetry's `attach`, `use_span` and `start_as_current_span`, structlog's `bound_contextvars` and `bind_contextvars`, Sentry's scope managers, and Logfire's spans. No rule reads the key yet. The decorator table knows OpenTelemetry's `_agnosticcontextmanager`, which makes a context manager of a generator function, and `functools.wraps`, which keeps the call (#1451).

### Changed

- `heki recommend` colors its text report on a terminal as `heki check` colors its output, with the same `--color auto|always|never` option and the same `NO_COLOR`, `FORCE_COLOR` and `CLICOLOR` rules: section titles in bold, rule codes in red, paths and lines as in a report, the commands to run next in cyan, and the numbers of its first lines in blue. On a terminal the count line of the `heki check` summary is bold with the counts in the colors of their severity, the note and the command and page of each rule are dimmed, and the codes are red. JSON output and `--diff` are never colored (#1499).
- `heki inspect`, `heki assumptions`, `heki baseline summary`, `heki baseline upgrade`, `heki snapshot` and `heki library-types show` take `--color auto|always|never` and color their text output on a terminal as `heki check` colors its output, with the same `NO_COLOR`, `FORCE_COLOR` and `CLICOLOR` rules: titles and summary lines in bold, rule codes in red, paths and lines as in a report, and what a reader may skip (a module name, a note, a kind) dimmed. JSON output and the summary snapshot are never colored (#1500).
- `heki rule`, `heki init`, `heki clean`, `heki skill install` and `heki version` take `--color auto|always|never` and color their text on a terminal with the styles of `heki check`: the column titles of `heki rule --all` and the headings of a rule's page and of the changelog in bold, rule codes in red, each default severity in its color, the legend dimmed, the verbs and paths of the files `heki init` writes in bold, and the commands in its notes in bright cyan. `NO_COLOR`, `FORCE_COLOR` and `CLICOLOR` decide `auto` as for `heki check`. JSON output is never colored. `heki init --dry-run` follows `--color` for its diffs too (#1501).
- `--help` of heki and of every command is colored on a terminal: section titles in bold, commands, options and examples in bright cyan, placeholders in cyan, and the documentation pages dimmed. `NO_COLOR` turns it off and `CLICOLOR_FORCE` on, and a pipe gets the text alone unless `CLICOLOR_FORCE` is set (#1501).
- `heki check` runs 10 to 20 % faster: the binary uses jemalloc (mimalloc on Windows) instead of the system allocator, and the wheels are built with link-time optimization. Output is unchanged (#1497).
- `heki check` builds the project's declarations once instead of three times, decides protocol implementations once per class, and infers a function's types once where several analyses of one module read them against the same declarations (the store types and field values of a module's declarations, and the rules run per module). The note on project modules that the paths of a run leave out no longer resolves every file of the directories left out. Output is unchanged (#1493, #1496).
- Contract patterns match `*`, exact names, prefixes and suffixes without compiling a regex, and a glob that needs one is compiled once for every place that reads it. On a project with large contract tables this cuts the peak heap by about 150 MB. Contract entries (`allowed-*`, `forbidden-*`, `exempt-methods`) are matched against a function's module and qualname without building its dotted name for every entry, and each contract tries a function only against the entries whose literal module or last name can name it. The allowed examples of `MUT201` and `MUT203` to `MUT207` ask each contract once per function whether it allows it, and only for the contracts a report wants examples of. Output is unchanged (#1494, #1495).
- On the corpus of 378 projects, the default output of 0.22.0 holds 526 reports in 90 projects, where 0.21.0 held 520 in 89 on the same machine. 6 reports are added and none is removed or changed: 2 exact `MUT114`, where a list a cached method returns is changed through a bound-method alias (#1453), and 4 exact `OPT113`, which test membership in the inner item (#1481). With every rule selected, the output holds 18,650 reports, 2,630 exact and 16,020 heuristic, where 0.21.0 held 18,877, 2,624 and 16,253. There are 979 added, 1,206 removed and 716 changed. The added reports are heuristic apart from the 4 exact `OPT113`: 625 `EFF112` (482 of them from directory listings, #1484), 197 `MUT115` (#1477), 68 `MUT112` (#1488), 67 `OPT113`, 11 `MUT111`, 10 `MUT101` and 1 `EFF105`. The removed reports are heuristic: 1,090 `EFF114` whose clause hands the exception on (#1482), 90 `EFF101` and 10 `EFF105` that came only through a synchronous candidate of an awaited call (#1487), 8 `EFF112` and 8 `MUT112`. In the 716 changed reports, 657 `MUT101` (24 exact) say "rebinds" instead of "mutates" (#1476), 44 heuristic `EFF102` and `EFF103` reports name the async method the awaited call runs, 4 `MUT115` name the form of the copy (#1477), 2 `MUT114` go from heuristic to exact (#1453), and 9 heuristic reports move to another line. The downstream project with contracts that each release is checked on gives the same contract reports in both versions. With every heuristic rule it gains 3 heuristic `OPT113` reports.

### Fixed

- `EFF114` no longer reports an `except` clause that binds the exception and hands it on on every path through it: passes it, or text formatted from it, to a call (a list of failures, a result object, `print`, a logger), stores it outside the function's locals, yields it, or returns it. A recursion too deep then shows as a failure. A clause that drops the exception on some path (`continue`, `return None`, a branch without it) is still reported (#1482, #1426).
- `guarded-by` on `write-owners`: a write in a generator is no longer reported as holding no lock when the generator runs inside the lock: a helper iterating it is called inside the `with`, or a plain function returning it is iterated there (#1457, #1392).
- `MUT101` and `MUT111` no longer report a method that only adds keys not yet in a dict through a filtered list (`wanted = [p for p in paths if p not in self._blobs]`, then `for p in wanted: self._blobs[p] = ...`, also a set comprehension) when the cached property reads the dict by item alone. The filter and the store must test and store the same key of the same dict, and the list must be filled only that way and not handed to other code (#1475, #1416).
- `heki inspect --imports` and the `lazy` fix of `IMP101` no longer take a class deriving from a `NamedTuple` class as one whose fields `NamedTuple` reads: only a class that names `NamedTuple` among its own bases has them read. `TypedDict` and pydantic models still read the fields of every class deriving from them. The catalog row says which kind a base is (`direct_bases_only`) (#1474, #1438).
- The `register` of a `singledispatch` function now counts as reading the annotations of the function it registers when another decorator (such as `functools.cache`) is applied over `@singledispatch`. A function bound by an assignment (`show = singledispatch(f)`) is still not followed, and the docs now say so (#1474, #1439).
- The annotations of a decorated function without parameters are now looked up in the block that runs its `def`. A nested function's parameters no longer make heki look in the wrong scope, which made a `lazy import` named in such an annotation look unread while the module loads (#1474, #1440).
- `MUT115` (opt-in) reads three more shallow copies: a comprehension that only stores the elements of one value (`{k: v for k, v in x.items()}`, `[v for v in x]`, `[v for v in x.values()]`, `{k: x[k] for k in x}`), the merge operator (`x | {}`, `{} | x`, `x | other` of two dicts), and a copy `__init__` stores on `self` (`self.rows = list(rows)`) that another method of the class changes below (`self.rows[0].append(v)`). The merge and `__init__` reports are heuristic. A key the merge gives a value of its own (`x | {"k": []}`) is not reported (#1477, #1423).
- `MUT115` messages name each copy by its form: a copy method by its own name (`._replace()` was named `.copy()`), and a slice, `{**...}`, `[*...]`, a comprehension or `|` as syntax ("copies `x` with a slice", not "calls `a slice`"). A change made in a helper now also relates the helper's line that makes it (#1477, #1424).
- `MUT118` (heuristic) follows a container passed straight to `copy.deepcopy`: `copy.deepcopy(holders)` with `holders: list[Holder]`, a `dict`, `tuple` or list display of such instances, is reported when `Holder` holds a tested `object()` sentinel, by the same walk of a type that already followed the items of an attribute's container. The members a check narrows the value away from are left out. The reports say the instance is held in the container (#1478, #1422).
- The help of `OPT110` and `OPT111` reads the types of the values put in the list where the proof does not know them. When the elements are instances of a class that sets `__hash__` to `None` (a `@dataclass` with `eq` on that is not frozen, a class defining `__eq__` without `__hash__`) or a mutable builtin container, the help no longer proposes a `set` and says why. When they hash (a frozen `@dataclass` without container fields, `eq=False`, `unsafe_hash=True`, a class defining `__hash__`, a plain class, hashable builtins), the help says so instead of "element types are unknown". The reports and their tiers do not change (#1481, #1433).
- `EFF112` (opt-in) follows the order of a set of strings kept in an attribute of an object: a value stored in an attribute (also by a constructor it is handed to, or put into the list or dict the attribute holds) is in that order for every function reading the attribute on an instance of the class, a derived class or a base class, in any module, and is reported where such a read is written. It also reports an order written in the function that takes it (`out.write_text(", ".join({...}))`, `json.dumps({k: 1 for k in keys})` without `sort_keys`), and follows a loop, a comprehension or a generator expression over a value already in a set's order (#1483, #1388).
- `EFF112` no longer reports a list sorted in place (`items.sort()`, `self.items.sort()`), one element picked from an ordered value (`items[0]`, `next(iter(items))`, `set.pop()`, the element a loop raises for) in the message of a raised exception, a read of an attribute's container at a computed key that is not a number, the whole container after a store at a constant key, or a store in a sibling class read through the common base's method. What a method, a `format()` call or a display makes of one loop element stays that element's (#1483, #1388).
- `EFF112` treats a directory listing as an order source: the catalog calls listing a directory (`os.listdir`, `os.scandir`, `os.walk`, `pathlib.Path.iterdir`, `glob`, `rglob` and `walk`, `glob.glob`, `glob.iglob`) give their entries in the order the file system keeps them, which differs between file systems and machines. A listing that reaches a file, a stream or a serializer is reported, unless it is sorted, only tested for membership, reduced without order (`any`, `all`, `len`, `sum`), or written one entry per file. Listings of `/proc` (procfs lists process ids in a fixed order) are left out, and so are progress lines: a loop that prints one line per element while it works on the element is not reported for a directory listing or for an order taken in the same function. A loop that only filters and prints stays reported (#1484, #1389).
- `EFF112` no longer takes every `sorted(...)`, `list.sort(...)`, `min(...)` or `max(...)` as the end of a set's or a directory listing's order. A sort by a key that may give two elements the same key keeps the elements of a tie in the order they came in (`sorted(names, key=str.lower)` for `Foo` and `foo`, `sorted(paths, key=attrgetter("name"))` for `a/x.json` and `b/x.json`), so the order flows on and the report names the key: "ties of `str.lower` keep the set's order". No key, `key=None`, a tuple key ending with the element (`key=lambda n: (n.lower(), n)`), the key of a mapping's items, and the name of an entry of one directory still end the order. The help shows the fixed key (#1486, #408).
- The release version sync moves the pre-commit `rev:` shown on the documentation home page too. It kept the previous tag after 0.21.0 (#1472).

## [0.21.0] - 2026-12-05

### Breaking changes

- `MUT110` gives an exact report, naming the changing line, when the helper's change sits under a project `TypeGuard` or `TypeIs` predicate. A call of a project function declared `-> TypeIs[C]` (from `typing` or `typing_extensions`) now narrows its first positional argument as `isinstance(arg, C)` does: to `C` where the call is true and away from `C` where it is false. `-> TypeGuard[C]` narrows where the call is true. This works for functions named directly, imported, read from a module, and for methods called on an instance whose every definition declares the same predicate. heki reads the declaration as an annotation and does not check the body. A heuristic report on a branch a `TypeIs` call rules out goes away (`EFF101`, `MUT201` and the other rules reading call targets and write receivers), and a heuristic report where the call holds can become exact. A `TypeIs` rules nothing out when `C` gives a class type arguments (`Box[int]`) or names a type alias, and a `C` with a member heki cannot resolve narrows nothing (#1384, #412).
- A read of a function's variable that a scope nested in it may rebind (`nonlocal` in a nested function or class body, or an assignment expression in a generator expression, or in a comprehension before Python 3.12) no longer takes the value the function bound last. The nested scope may have run in between: called, through another name, as a callback, on a later pass of a loop. Such a read is of any value, or of the classes the comprehension and generator expression scopes store, so a report built on it is heuristic or gone instead of exact. `EFF101` no longer gives an exact report for `cls().run()` after a nested `swap()` set `cls` to another class (#1382, #1092).
- A bound method read from the result of a method that production code binds again, handed to a function or to `functools.partial` (`invoke(self.reader().touch)`), now gives a heuristic report instead of an exact one, as the direct call does. The same holds for what `object.__new__`, an in-place operator or tuple unpacking makes of such a result (#1360, #1349).
- A `[sources]` table is no longer read when another module hands it on: a call passing it by position, keyword or star argument (also to a function heki cannot resolve or one that only reads it), a store into another name, container or attribute, a return, or a bound method. An augmented assignment in another module's body (`from pkg.facts import ROWS`, then `ROWS += [...]`) and a change before that body binds the name again now count too. `unmatched-contract-entries` names such a table (#1365, #1366, #1348).
- A comprehension in a class body reads the enclosing function's variable, not the class attribute of the same name, as Python 3.12 and later do. `OPT101` no longer offers its safe fix when such a comprehension keeps the list the loop rebuilds, because the rewrite changed what the program did, and reports it as blocked. Every `for` target of a comprehension is the comprehension's own variable from its first clause on. A closure in an earlier `if` that names a later clause's target no longer counts as capturing the function's variable of that name, so `OPT101` reports and fixes the function's concatenation there (#1364).
- `EFF114` and `EFF118` read an `except*` clause as they read an `except` clause: one taking the `RecursionError` or the cancellation is now reported. `EFF114` also follows a `RecursionError` through the `except*` clauses of an inner `try` to an outer clause. For `IMP102` and import probes, an import failure that no `except*` clause takes goes on to the handlers around the `try`. An import under `except* ValueError:` in an import cycle is now reported, and an import probed by an outer `except ImportError:` past inner `except*` clauses is now one (#1368).
- A `lazy import` under `if TYPE_CHECKING:` no longer makes the run-time reads of the name it binds lazy loads. With `import queue` in the `else` branch, `EFF101` now reports a `put` on a bounded queue built from it, as it does without the `TYPE_CHECKING` import (#1379).
- Names read by annotations, PEP 695 type parameters and `type` statements resolve as CPython does: a name a class body binds, read by such a scope of that class, comes from the class namespace or the module, not from a function around the class. From Python 3.14, a name a lambda, comprehension or type parameter binds inside a lazily evaluated annotation is no longer taken as a read of the enclosing function's variable, so `OPT101` can now report such a variable. A function-local private class named only in a nested function's annotations is no longer treated as handed on, so reports that depend on its attributes (such as `EFF101`) are back on 3.14 and later. Before 3.14, an assignment expression in an annotation binds its name in the enclosing scope, and a `yield` in one makes that scope a generator (#1374).
- An unpacking element of a generator expression (`(*r for r in rows)`, Python 3.15) yields the items of what it unpacks. Before, heki read such a generator as yielding nothing, so a loop over it lost the type of its items (no `EFF101` for a blocking call on them). An exact `EFF102` or `EFF103` over `names if flag else (*r for r in rows)` named only the parameter `names`, and now names both sources. The call through a function returning either a parameter or such a generator is heuristic. A loop over a list or set that a comprehension unpacking element (`[*r for r in rows]`), or an `extend` of a list or an `update` of a set in a loop over `rows`, fills steps through a part of `rows`: `EFF102` and `EFF103` report it exact, as they did for `(x for r in rows for x in r)` (#1372).
- heki knows the builtin `frozendict` of Python 3.15. An annotation `frozendict[K, V]` and the constructor (`frozendict(a=x)`, `frozendict(d)`) give the key and value types, so calls on them are resolved, and `EFF101` and the other effect rules can report through a frozendict's values where they reported nothing before. `frozendict(x)` is a shallow copy for `MUT115` and `MUT202`, and `fd |= other` stays a rebinding that changes no object (#1373).
- A `TypedDict` declared with `extra_items=Never` (or `NoReturn`) is closed, as with `closed=True` (PEP 728). A loop that sets the keys of such a value (`for name, value in td.items(): setattr(obj, name, value)`) writes the keys the class and its bases declare. Write-owners and effect-boundaries contracts now report a write of a declared key there (`MUT201`, `EFF201`) instead of a write of an attribute named at run time (`MUT205`, `unresolved-writes`) (#1383).

### Added

- A `write-owners` contract takes `guarded-by`: the thread lock the writes of its targets hold (`"pkg.cache.Cache._lock"` for the lock an attribute holds on the written object, `"pkg.state:_LOCK"` for a module's lock). `MUT201` reports a write of a target that holds none of it, with no thread start needed, and `allowed-writers` names the functions that may write without it. A write holds the lock inside `with`, after `acquire()`, under a helper returning holding it, under a `threading.Condition` made on it, or when the private helpers it comes through are called holding it. `EFF117` leaves the state such a contract covers to the contract. A lock entry that names nothing is reported with the other unmatched entries (#1407).
- A `[sources.NAME]` table can read the keys of a dict display or the members of a set display bound once at module level, also when the display is wrapped in `frozenset({...})` or `types.MappingProxyType({...})`. A dict key and a set member are the first field of their row, so `fields = ["key"]` reads the keys of a dict. A set the code changes (`QUIET.add(name)`) is no table heki reads, as for a list, nor is a mapping proxy of a dict the code changes through another name (#1354, #1345).
- Function tables in the lists of functions (`allowed-writers`, `allowed-writers-marked-by`, `forbidden-writers`, `exempt-methods`, `allowed-readers`, `allowed-callers`, the `invalidation` lists) can read a source: `{ source = "writers", where = { kind = ["CALL"] }, classes = { field = "owner" }, methods = { field = "name" } }` names, for each row `where` keeps, the method a row names of the classes it names, or of a fixed class (`classes = "pkg.store.Store"`). `unmatched-contract-entries` names a row whose method no class of the row has, and a source heki cannot read (#1354, #1345).
- `call-owners` `targets` take function tables too, as `allowed-callers` does. Each function a table selects is a target, as its dotted name would be, so a table reading a source makes each method its rows name a target. A row naming no method leaves the entry unmatched (#1354, #1345).
- New opt-in rule `EFF119` (`yield-in-cancel-scope`): a `yield` of a plain generator while a cancel scope of the running task is open (`asyncio.TaskGroup`, `asyncio.timeout`, AnyIO and Trio task groups, nurseries and cancel scopes, `async_timeout`), also through project context managers that hold one across their own `yield`, across modules, and project classes entering one in `__aenter__`. A cancellation of the scope while the generator is suspended lands in the code iterating it. Context managers, fixtures, `trio.as_safe_channel` and generators handed to `fastapi.Depends` are not reported. The rule is heuristic and runs only when selected (`extend-select = ["EFF119"]`) (#1404, #1408).
- `EFF119` knows library context managers that hold a task group or nursery across their own `yield`: `pydantic_ai.Agent.iter` and `run_stream`, the MCP clients (`stdio_client`, `sse_client`, `streamablehttp_client`, `streamable_http_client`) and `ClientSession`, and `trio_websocket.open_websocket` and `open_websocket_url`. Another library's context manager can be declared with `task-scope = true` (#1410).
- `[[tool.heki.ecosystem]]` takes two new keys. `task-scope = true` says that a `with` over the call's result, or over an instance of the class, holds a cancel scope of the task that enters it (a task group, a nursery, a timeout). `wraps-generator = { arg = 0, param = "dependency" }` says that the call turns the generator function passed there into a context manager. The catalog has rows for the asyncio, AnyIO, Trio and async-timeout scopes, and for `contextlib.contextmanager` called by hand, `fastapi.Depends` and `Security`, and Starlette's and FastAPI's `lifespan` (#1403).

### Changed

- `EFF117` (`unlocked-write-of-guarded-state`) reads a `threading.Condition` made on a lock as that lock (`self._cond = threading.Condition(self._lock)`, `_COND = threading.Condition(_LOCK)`) where every binding of the attribute or global makes it on that lock, so its report names the lock, not the condition. A guarded write keeps every named lock held there, so nested `with` statements are kept whole. The report still names the outermost lock (#1405).
- The message of an exact `OPT113` report states its claim for the inner loop each time it runs ("each time the loop over `customers` runs inside the loop over `orders`, ..."). It began "for each item of `orders`", which read as a claim about outer items the loop skips before the inner loop. The line, the key and the claim are the same, so baselines keep matching (#1369).
- The `MUT206` and `MUT207` messages that count the targets heki cannot tell apart ("A, B, or N more") count two more targets on the downstream project with contracts, because function tables and set or dict-key tables now feed table sources. The baseline key of these reports does not contain the message, so no baseline entry changes (#1354).
- In the language server, a save that changes which methods the rows of a source name, when `invalidators` or `exempt-writers` of an `invalidation` contract or a list of a `write-owners` contract reads that source, loads the folder again, as a change of the configuration does. Before, the `MUT208` reports kept the rows read when the folder was loaded. `heki check --watch` does the same when a contract judged in the summaries reads that source (#1354).
- An `allowed-writers` entry that names no marked function now names the sources the tables of `allowed-writers-marked-by` read: `names no function or method marked by ... (its tables read the rows of `effects` and `quiet`)`. The error for an empty function table lists `source` and `where` among the keys it takes (#1354).
- On the corpus of 378 projects, the default output of 0.21.0 holds 520 reports in 89 projects, where 0.20.0 held 519 in 88 on the same machine. One report is added, an exact `MUT110`, and none is removed. 7 exact `OPT113` reports change their message only. With every rule selected, the output holds 18,872 reports, 2,624 exact and 16,248 heuristic, where 0.20.0 held 18,878, 2,625 and 16,253. There are 2 added, 8 removed and 12 changed. The added reports are heuristic: 1 `EFF102` and 1 `EFF105`. The removed reports are 5 `EFF105` (2 exact), where the iteration of the result of a call that heki now keeps open is no longer resolved (#1360), and 3 heuristic `MUT112`. In the 12 changed reports, 1 `MUT110` goes from heuristic to exact (#1384), 7 `OPT113` change their message (#1369), and 4 heuristic `EFF101`, `EFF102` and `EFF105` reports change their count or the line they are listed under. The downstream project with contracts that each release is checked on gives the same reports in both versions, apart from the 32 `MUT206` and `MUT207` messages above.

### Fixed

- A change in place of what a property returns is no longer reported as a write of the property by `write-owners` contracts (`MUT201`, `unlisted-attributes`) and effect boundaries. When the getter returns an attribute of `self`, the write is that attribute's and the report names it, also when a helper that never sees the class makes it. A subclass in a test module overriding the property does not change this for production code. Otherwise (a computed value, an abstract getter, a generator property whose objects a helper changes in a loop) it is a write heki cannot tie to an attribute, which no table reports. Assigning a property with a setter is still judged as the property, and `MUT120` still judges changes through read-only properties (#1385).
- A write on `self` in a method is no longer also charged to a base class's attribute at a caller that reaches the method through a parameter typed with a union of project classes or a constrained type variable (`MUT201`, `MUT208`) (#1385).
- A call through a partial object held by the result of a method that production code binds again (`self.reader().handlers[0]()`, a partial class attribute read into a list), and a method call on a module variable read from such a result's module (`self.sys().stdout.write(text)`), are resolved again, so their reports are heuristic instead of lost (#1360, #1356).
- The heuristic reports of `EFF102` and `EFF103` no longer count a call in a `finally` body (or a `with` exit) around a loop as running on every iteration when a `return` in the loop runs it, because it runs once. A `break` or `continue` in such a `finally` body now goes to the loop around the `try`, as Python runs it (#1367).
- An `except*` clause that raises goes on to the later clauses, which still run, so their code now sees what the raising clause bound. A rewrite could be proved safe from the binding before the clause and change behaviour (#1368).
- The scope reads of a class body keep a name the body reads both outside and inside a comprehension, and a name read only inside one resolves past the class (to the enclosing function or the module), ignoring the class's own `global` and `nonlocal` declarations (#1364).
- On Python 3.15, a `lazy` import whose name a field annotation of a `@dataclass`, `NamedTuple` or `TypedDict` class reads, or an annotation of a function registered with the `register` of a `singledispatch` function, now runs while the module loads in `heki inspect --imports` and the import rules. These read the annotations as they define the class or function. Under `from __future__ import annotations`, `@dataclass` reads only the leading name of each annotation and `NamedTuple` and `TypedDict` read none. A reader the catalog does not say reads them when it is applied leaves the timing unknown. `IMP101` no longer offers to make such an import lazy, and reports the cycle it still closes (#1401).
- On Python 3.15, `__lazy_modules__` is read as CPython reads it. A relative import (`from .x import y`, `from . import x`) is matched by the absolute name it resolves to, the list may be a `frozenset(...)`, `set(...)`, `tuple(...)` or `list(...)` call on a display, and its strings may be f-strings or `+` of literals, `__spec__.parent`, `__package__` and `__name__`. Imports these entries list are `lazy` in `heki inspect --imports`, and the ones they do not list are known not to be, where they stayed open before. Anything else in the list still leaves the imports open (#1402).
- A lazy import (PEP 810) whose name a function the module body calls reads may load while the module loads, so its timing is now open (`timing unknown` in `heki inspect --imports`), not `lazy`, and `cycle-edges = ["lazy"]` no longer follows it. A class body that reads a lazily imported name before binding the same name in its own namespace loads the import while the module loads: the import's timing is `body`, and `IMP101` follows it. `__lazy_modules__` bound by an annotated assignment (`__lazy_modules__: list[str] = [...]`) makes the imports it lists lazy, as a plain assignment does. `IMP104` counts an import whose timing heki cannot tell between loading the module and the first use of its name (#1379).
- An annotation naming a PEP 695 type parameter (`def run[T: Client](client: T)`, `class Box[T: Client]`) now names its bound, or the union of its constraints, as a bound `TypeVar` does, in the definition and in the definitions inside it. It no longer reads a module-level class of the same name, which hid calls through the parameter. A default (PEP 696) is not read as a bound. The type parameters of a class before a `TypeVarTuple` (`class Pack[K, *Ts]`) keep their positions, so an attribute annotated `K` takes the type argument at that position (#1381).
- `EFF112` (opt-in) follows the order of a set through template strings (PEP 750): a template holds the values of its replacement fields in order, so a template built from a set's order that reaches an output across a call is reported. `string.templatelib.convert` keeps the order of its argument as `repr()` does (#1371).
- The classes of an `except` clause are read from its expression instead of its source text. A comment inside a clause written over several lines, or an argument of a call in the clause, no longer counts as a class it takes, so an import is reported as handled when a later clause takes its failure, and no longer when only a comment names `ImportError`. Unparenthesized `except A, B:` and `except* A, B:` (Python 3.14) read the same way (#1378).
- `MUT108` no longer reports an in-place change of a `TypedDict` key that a subclass declares again without `ReadOnly` (PEP 705 allows it), on a value of that subclass or of its subclasses (#1383).
- The catalog sentinel checks the AnyIO and Trio rows against their releases (AnyIO 4.15 and later, which first define `fail_at` and `move_on_at`), so a row that names a function the library does not define fails the sentinel (#1411, #1387).

## [0.20.0] - 2026-12-05

### Breaking changes

- A call on a method that production code binds again (`Tools._resolve = other`) may return another value than the method declares. A call on what it returns, on an attribute or an item of that result, on what awaiting it gives, on an instance of the class or a member of the module it returns, on a local holding it, or through a method stored from it (`m = result.next; m()`) is now heuristic, as the direct call of the rebound method already was. Before, the report through the result was exact (#1342, #1189).
- A store of a method's name on an instance makes the calls of that method on the class's instances heuristic in `EFF101`, as a store on the class object already did: `api.service.fetch = fake`, `setattr(api.service, "fetch", fake)`, `service.fetch = fake` after `from pkg.api import service`, and `client.fetch = fake` on a local `client = Service()`. These calls were reported as exact. A store made by test code turns the calls heuristic in test code only. A store of a special method (`__init__`) on an instance keeps the report, as Python looks it up on the class, and so does a store under a property's name (#1336, #1327).
- A store through what a call or a local name gives (`get_api().fetch = fake` where `get_api` returns the module `api`) binds the name again as a store by name does. In a test file it counts for test code alone, so an exact `EFF101` on a test's call of `api.fetch()` turns heuristic, while production code keeps its reports. In production code it counts for every caller, also where the name is read rather than called (a module alias, a constant, what a function returns by the global). Such reports leave the default output (#1331, #1178).
- Where an `isinstance` test of a class the value is not declared with holds, the value keeps its declared class and is also of the tested one. A test of a protocol (`storage: Storage`, `if isinstance(storage, StatsProvider):`) keeps the classes implementing the protocol that the declared class or one of its project subclasses derives from, so a call through the value no longer runs an implementation that can never be a `Storage`. A test of another project class keeps the project subclasses of the declared class that derive from it. Reports reached only through such implementations go away, on a local name, an attribute of `self` and a class pattern alike. When the declared class itself implements the protocol, a call through the value runs what it runs on the declared class, so it can now be an exact `EFF101` report where it was heuristic. When no class the value may be implements a tested protocol, the value is of unknown class there. When no project class derives from both the declared class and a tested class that is no protocol, the value narrows to the tested class as before. A test of a subclass of the declared class narrows to it as before, and so does a test on a value declared with `Any`, `object` or a protocol, a test of a class outside the project or with a custom metaclass, and a test of a project class that is no protocol on a value declared with a class outside the project (#1318, #1311).
- A failed `isinstance` test of a subclass of a value's declared class (`b: Base`, `if isinstance(b, Sub): return`) rules out that subclass and every class deriving from it, so a call through the value no longer follows their overrides. `EFF101` reports reached only through such an override go away. A call whose remaining targets all run a waiting call is now an exact `EFF101` report where it was heuristic. A class whose metaclass defines `__instancecheck__` rules nothing out, a path that does not rule the subclass out brings its overrides back where it joins, and a value declared with a union keeps its members' overrides (#1310, #1306).
- An `isinstance` test of a protocol on a value declared with a union, where one member names the protocol and another passes the test only through a subclass implementing it (`v: Named | Local`), now leaves a union of the member and the protocol, so a call through the value is a call through the protocol. Its `EFF101` report is heuristic instead of exact, and shows only with `--heuristic` (#1338, #1326).
- `MUT114` and `MUT202` no longer report a change of a value read from a call whose constant arguments rule out every return that hands out the shared value. `bundle(key, return_down=True)[1][0].pop()` past `if return_down: return (up, (down, None))` reads only the copy `down`, not the cached `up` that `return up` hands out. Constants passed by keyword, by position, or through a function that hands its own parameter on count. A default argument, a constant that takes the shared return, and an argument heki cannot evaluate keep every return it may take (#1315, #870).
- `MUT101` and `MUT107` no longer report a method of a production module for what a subclass in a test module reads: a cached property or a `__hash__` of a test class reading an attribute the inherited method changes. Production code builds no test class. Reads in test code after such a method keep their `MUT111` report and its tier. A production method's `MUT101` report that only a subclass in a test module kept heuristic (for example a test class replacing the cached property with a plain attribute) is exact now (#1325, #1203).
- An async test that calls a blocking method through a global of another module (`api.service.fetch()`, or `service.fetch()` after `from pkg.api import service`) is now reported when `relax-async-in-tests = false`. Any method call on the global counted as a change of its object, and test code then read the global as unknown. Test code now joins what tests store into a global as production code does, so a call on the global keeps its object. A test that binds the global again or patches it still leaves it unknown for test code. A test that changes a table in place (`api.HANDLERS["run"] = fake`) now gets a heuristic `EFF101` on a call of its item, as production code does (#1340, #1328).
- A class body's read of a name the body binds later, or after its `del`, reads the module global, as Python does. An effect boundary's read entry for the module's own global now reports it (`EFF201`), a change of its object in place counts as a change of the global (`heki inspect` lists it under `changes.globals`), and the read and its object reach module state as a `LoadGlobal` read does. An enclosing function's variable of the same name is never read there (#1353, #1351).
- `unlisted-attributes` no longer reports a name a base outside the project declares (in its stubs, the environment's declarations or the catalog, `ClassVar` or not), such as `model_config` of a pydantic model, nor a special name such as `__dict__` or `__pydantic_fields_set__` (#1352, #1343).
- With `universe`, `unlisted-attributes` now judges the writes of an attribute on every universe class, also one no target covers, so a `write-owners` table without `targets` reports writes of unlisted attributes in other methods and functions with its own `unresolved` setting (#1352, #1344).
- In a mixed project (a `src/` without Python, a top-level package named like the project or by the build backend), `IMP104`, `IMP301` and `IMP302` judge the root package as package code: reports that read it as development code go away, and reports about package code may appear (#1329, #897).
- `heki snapshot PATHS --write` now exits with code 2 and writes nothing when the analyzed files import a project module the paths leave out with a constant by-name import (#1329, #1139).

### Added

- `[sources.NAME]` names a table of the code, a module-level name bound once to a tuple, list, or dict display (`table`), the class whose calls are its rows (`rows`, unset for tuples or dict items), and the fields a contract may read (`fields`). A `targets` entry of `write-owners` reads it as `{ source = "NAME", where = { kind = ["FACT"] }, classes = { field = "owner" }, attributes = { field = "name" } }`: for each row `where` keeps (enum members by name), the member the row names on the classes it names. `read-owners` targets read a source the same way. A `key` in such a read target is a configuration error, as for every read target. heki reads the table without running the module, and only when it sees no change of it through a name bound to it, in its own module or in another (an item added, removed or replaced, the order changed, `FACTS.append(row)`, `del facts.FACTS[0]`, `ROWS += [row]` in a function that declares the name `global`). Otherwise the entry selects nothing and `unmatched-contract-entries` names the source. Code of a test module counts only for tests. Not seen yet in another module: handing the table to a function, an augmented assignment in that module's body (#1348), and a change through an import inside a function (#1358). With `rows`, a field is named as a keyword names it, by its alias when the class gives one. A row heki cannot read (a value that is no literal or name, an unpacked argument) is never guessed, and `unmatched-contract-entries` names it, as it names a `where` that keeps no row, and rows naming a class or a member the code does not have. An edit of the table's module, or a change that appears or goes away in another module, reloads the contracts in the language server. `[sources]` is read from the main configuration file only, by the contracts of every file it includes (#1339, #1350, #1341).
- The lists of functions of the owner contracts and invalidation take selector tables too: `allowed-writers`, `allowed-readers`, `allowed-callers`, the `forbidden-*` lists, `exempt-methods`, `allowed-writers-marked-by`, `invalidators` and `exempt-writers` accept `{ modules = [...], names = [...], subclasses-of = [...], classes = [...], methods = [...], exclude = [...] }`. `classes` and `methods` select the methods of those classes, subclasses included. `decorated-with` is a configuration error in a function table for now. `unmatched-contract-entries` names a table that selects no function (#1314).
- The `targets` of `write-owners` and `read-owners` take attribute tables beside `Class.attr` strings: `{ classes = <class pattern or class table>, attributes = "<glob>" }`, with an optional `key` (`write-owners`) and an `exclude` list of targets scoped to the table. A table in `exclude` keeps its own exclusions at any depth, an entry with a key (`Class.attr["key"]`) as well. In `read-owners`, an entry with a key or the items of a class (`Class[*]`) in `exclude` is a configuration error, as it is as a read target. The classes take in their subclasses as a `Class.attr` target does, groups hold attribute tables, and `@name` expands inside the `classes` table. On an object of unknown class (`unresolved = "report"`) only the `attributes` glob applies. `unmatched-contract-entries` names a table that selects no class or no attribute, an `exclude` entry that removes nothing (keys compared), and a table whose whole selection is excluded. `decorated-with` is a configuration error in an attribute table. No report changes without tables (#1319, #1337).
- A target's `attributes` or `key` can name a string constant of the code, `{ attr = "pkg.keys._CACHE_KEY" }`, as setuptools' `attr` does. The constant's text is matched literally, so `obj.__dict__[KEY]`, `setattr(obj, KEY, v)` and `obj._cache` all match it. A constant heki cannot read (bound more than once, bound to an f-string, or missing) makes the entry select nothing, which `unmatched-contract-entries` reports with the reason and the constants with names like it (#1330).

### Changed

- A `heki check` run against a Ratchet baseline that finds no regression now counts the reports the baseline holds back on its last line, as in `All checks passed (12 file(s)); 3 report(s) recorded in heki-baseline.toml are not shown.` It used to print `All checks passed` alone, which read as a clean project (#1333, #1320).
- `heki check --diff` (and `--fix --diff`) shows a file that does not parse by its `invalid-syntax` report, as `heki check` shows it, instead of an `error:` block. The exit code is unchanged: as in Ruff, `--diff` exits 1 only when something would change (#1333, #1322).
- The note under a run with heuristic rules off now says what its count covers: `4 heuristic rule(s) are off, and 1 heuristic report(s) of the rules that ran are not shown`. `--heuristic` also turns on the rules that are off, so it can add more reports than the count (#1334, #1321).
- Another module's change that only removes items from a list or dict global (`del HANDLERS[key]`, `ITEMS.remove(x)`, `ITEMS.clear()`), and a change in a module body of a list or dict it imports from another module (`from lib import ITEMS`, then `ITEMS.append(x)`), now count as changes of that global, as does a change through an imported name that a function of the module binds again while the name may still hold the imported object (`global ITEMS`, then `ITEMS += more`). After the function binds the name to a new object on every path (`ITEMS = []`, then `ITEMS.append(x)`), the change is one of the new object and leaves the imported global as it was. A dict of callables another module changes this way is no longer read as a fixed table (#1350, #1341).
- `MUT101` and `MUT111` (opt-in, experimental) no longer report an in-place change of an attribute that a `@cached_property` hands, by position, to the construction of a project class whose own `__init__` only stores that parameter into an attribute (`AdjView(self._adj)`): the cached value holds the object itself and sees the change. Rebinding the attribute is still reported (#1309, #1234).
- `MUT111` folds the readers of one property after the same writes: more than ten of them of one certainty are shown as one report with a count, as `EFF101` does. Inline suppressions and baselines still see every reader, and the fold key is not part of a baseline entry (#1309, #441).
- `MUT111` in production code counts only the project subclasses of production modules for the object it reads, as other reads of production code do since #1199 (#1325, #1203).
- `heki snapshot PATHS --write` refuses a partial write, and `heki check PATHS` notes the project modules the paths leave out, also when the analyzed files import them by name with a constant: `importlib.import_module("a.b")` (through any alias of `importlib` or of `import_module`, with a relative name anchored at a package the code spells, or with a constant held in a variable) and `__import__("a.b")`. A by-name import whose name the code does not fix (an f-string, a call heki cannot tell imports by name) still counts for neither (#1329, #1139).
- Source root detection without `src`: `src/`, `<project-name>/` and `python/` are source roots only when they hold a `.py` or `.pyi` file. A mixed project whose `src/` holds only its Rust crate, with the Python package at the root, is no longer a src layout, so `code_kind` names that package's modules package code, not development code (`IMP104`, `IMP301`, `IMP302` and `heki inspect --imports`) (#1329, #897).
- On the corpus of 378 projects, the default output of 0.20.0 holds 519 reports in 88 projects, the same as 0.19.0, and no report is added, removed or changed. With every rule selected, the output holds 18,878 reports, 2,625 exact and 16,253 heuristic, where 0.19.0 held 19,109, 2,659 and 16,450 on the same machine. There are 31 added, 262 removed and 38 changed. The added reports are all heuristic: 5 `EFF101`, 4 `EFF102`, 17 `EFF103`, 1 `EFF105`, 2 `EFF112` and 2 `MUT112`. The removed reports are 260 `MUT111` (19 exact), where a read in production code no longer counts a subclass a test defines (#1325), 1 heuristic `EFF103` and 1 heuristic `MUT114`. In the 38 changed reports, 15 `EFF105` reports go from exact to heuristic through the result of a method bound again (#1342). The downstream project with contracts that each release is checked on gives the same reports in both versions.

### Fixed

- `EFF102` and `EFF103` no longer report the calls of a loop that goes round on the `None` of a call whose every project function returns `None` only from one of its own `except` clauses (`if (attempt := next_attempt()) is None: continue`). Such a loop is a retry, as a loop going round from an `except` clause of its own body is since #1194. The heuristic reports on it go, and so do the `OPT` and `DATA101` reports that need a loop over data. A library call's `None` (`fetchone()`) or a `None` returned on a normal path still means "no item", and those loops stay reported. No exact report changes (#1332, #1323).
- A call on a union holding a protocol (`v: StatsProvider | Other`, or a value `isinstance(v, (StatsProvider, Other))` narrows) runs the classes implementing the protocol, as a call on the protocol alone does, without those a failed `isinstance` test ruled out. The effect rules report more heuristic findings through such calls (#1338, #1326).
- An `isinstance` test of a protocol on a value declared with a union (`v: Storage | Pool`) keeps, for each member, the implementations below it, so a call through the value no longer runs an implementation the value can never be (#1338, #1326).
- `MUT205` no longer reports a name computed on an object of unknown class (`setattr(obj, name, v)`) for a target whose classes match no class: no object can hold its attribute (#1330).

## [0.19.0] - 2026-12-04

### Breaking changes

- On the false branch of an `isinstance` test (or a class pattern) of every class a value is
  declared with, the value is of unknown class. A call through it there no longer resolves to a
  method of the declared class, so `EFF101` and the other rules no longer report a callee the call
  cannot reach: `if isinstance(service, AssistantService): return` followed by
  `service.get_conversation(key)`. This covers one class, a tuple of classes, a union with every
  member tested, a base of the declared class, `not isinstance`, and a `raise` in place of the
  `return`. The branch is still checked: every other call there is reported as before. A test that
  leaves a member of a union narrows the value to it, and where the paths join the value has its
  declared class again. A failed test of a class whose metaclass is other than `type` or
  `abc.ABCMeta` rules nothing out, also from a union, since the metaclass's `__instancecheck__` may
  reject an instance of a subclass (#1292, #1286).
- An `isinstance` test of an attribute of `self` in a method now narrows the next read of the
  attribute, as a test of a local name does. Past a failed test of every class the attribute is
  declared with, no exact `EFF101` names a method of those classes as what a call through it runs,
  and a test that leaves one member of a union keeps only that member. The narrowing ends at
  anything that may change the attribute (a store of any attribute, a call other than the test, an
  `await`, a loop going round again), and an attribute a property, a descriptor or a hook may supply
  is not narrowed (#1307, #1305).
- A production file that shares its module name with a test file (both `helpers` when `src = ["src",
  "tests"]`) asks as production code again: a subclass that a test file defines is no candidate of
  its calls, and a test's patch does not change its reports. Before, both files asked as whichever
  file the module's declarations came from (#1287, #1178).
- In test files, what a function returns by a module global it returns (`def make(): return
  Client()`) is unknown once a test replaces that global (`monkeypatch.setattr(api, "Client",
  Quiet)`, `api.Client = Quiet`): a call on the result is no longer reported as exact `EFF101`.
  Production code keeps its reports (#1287, #1178).
- `EFF102`, `EFF103`, `OPT113` and `DATA101` no longer report a loop over a tuple a class body
  binds, read through `self` or `cls` (`for t in self.TABLES`), when no code of the project stores
  the attribute through the class, an instance or a subclass. A list class attribute, an annotated
  tuple, a tuple some code stores, rebinds or may store under a name heki cannot read
  (`setattr(self, name, v)`), and a tuple of a class with a base outside the project or a
  `__getattribute__` bound after its body stay data-sized (#1301, #1226).
- `OPT112` no longer reports a generator over a class-level list the class family only stores small
  displays into (`sum(rows.count(r) for r in self.ROWS)`), as it already did not for a `for` loop
  over it (#1301, #1226).
- `EFF102`, `EFF103`, `OPT113` (and `OPT112` and the `DATA` rules, which read the same loop sizes):
  a loop the code fixes at 16 or fewer items is no longer reported when the bound comes from a
  `range` stop that `min()` caps with a constant (`range(min(n, 5))`), or from an equality test on
  every path to the loop against a tuple, a string, or a display nothing else reads (`if tuple(ops)
  != NAMES: raise`). A `range` stop capped by `min()` past 16 (`range(min(n, 100))`) is now a
  heuristic report. A slice stop that `min()` caps stays data-sized unless every operand is a
  constant of 0 or more, because a negative stop counts from the end (#1294, #1226).
- A lazy initialization in an `except AttributeError:` clause counts only when the clause takes no
  other type and the one attribute read is the only instruction of the `try` body that may raise
  into it. A body that also calls a method or reads a second attribute (`try: self._x.ping(); return
  self._x`) may raise `AttributeError` on every call, also after the attribute is set. A store there
  is no longer taken as a lazy initialization, so `MUT114` (default) and the opt-in `MUT101`,
  `MUT107` and `MUT202` may report it, and heuristic `EFF102` / `EFF103` report a client made there
  inside a loop (#1308, #1297).
- A call-argument scope `MODULE:CALLABLE(PARAM)` now also selects the functions a passed lambda
  calls when the lambda's body is one call heki resolves to project functions (`lambda self, s:
  run_pass(self, s.models)` selects `run_pass`). The callee's reports move from the lambda to the
  callee, under its own name, as for an entry that names it. The lambda keeps the reports of what
  its own body runs (reads of its parameters, the calls inside its arguments).
  `CALLABLE(PARAM)<lambda>` keeps selecting only the lambdas. Run `heki baseline upgrade` or
  `--update-baseline` after upgrading if the baseline holds reports of such lambdas (#1290, #1281,
  #1010).
- `unmatched-contract-entries` judges a short entry of `read-targets`, `call-targets`,
  `allowed-callees` and the `producers` of `readonly-returns` that starts with a class or a module
  of the project, as it judges the full name. A producer written `Store.save`, `Outer.Inner.save` or
  `store.Store.save` that names no method or attribute of a project class is now reported, where
  only `pkg.store:Store.save` was. An entry whose first name exists nowhere in the project, a glob
  first name, and a standard library name stay unjudged, as they may name code outside the project
  (#1303, #1296).
- `heki snapshot`, `heki assumptions` and `heki dump-recommend-facts` name a file that does not
  parse or decode by its `invalid-syntax` report on stderr, as `heki check` prints it, and go on
  with the other files. They exit with 0 instead of 2 (a file that cannot be read still exits with
  2). `heki snapshot --write` still writes nothing while such a file would leave its records out,
  exits with 2, and now names the file by its report (#1284, #1206).
- `heki init --no-recommend --no-baseline` loads the project, so a file that does not parse or
  decode is listed as one to repair, or offered for exclusion with `--exclude-unparseable`, as
  without those options. A file that cannot be read now fails that run with exit 2, as it does with
  the analysis (#1284, #1153).
- The files `heki init` lists as ones to repair or excludes are shown by their paths
  (`data/a[1].py`). Only the `extend-exclude` entry holds the escaped pattern (`./data/a[[]1[]].py`)
  (#1284, #1153).
- `per-file-ignores`: a key starting with `!` now matches every file the rest of the key does not
  match, as in Ruff. Before, such a key matched no file, so the rules it listed stayed on
  everywhere. A configuration that carries one now turns those rules off outside the glob (#1288,
  #414).
- `heki check <file> --update-baseline` and `heki check <file> --watch` exit 2 for a file outside
  any project too, as they do inside a project. They were accepted (#1288, #345).

### Added

- `heki check --output-format-json-schema config-1` prints the JSON Schema of `heki.toml` and
  `[tool.heki]`, published at https://heki.koxudaxi.dev/schemas/config-1.json. It lists every key of
  the top level, `[lint]`, each contract kind, and each `<contract>-defaults` table with its type,
  the words it takes, and its default, for example
  `properties."write-owners-defaults".properties.unresolved.default`. Taplo and Even Better TOML
  complete and check `heki.toml` with it (`#:schema https://heki.koxudaxi.dev/schemas/config-1.json`
  on the first line) (#1278, #1256).
- Contract lists of classes take selector tables beside strings: `universe`, `allowed-protocols` and
  `forbid-cached-property-on` accept `{ modules = [...], names = [...], subclasses-of = [...],
  decorated-with = [...], exclude = [...] }`. Keys in one table must all hold, `exclude` removes
  from that table, and the list adds the tables up. Groups hold tables, and `@name` expands inside
  `modules` and `exclude`. An unknown key, a key a class table does not take, an empty table and
  `exclude` alone are configuration errors at their line, `unmatched-contract-entries` names a table
  that selects no class, and the JSON schema `config-1` shows the tables (#1293).

### Changed

- `EFF102`, `EFF103`, `OPT113` and `DATA101` size a call's result with the function's types, as
  `OPT112` did: a loop over `cursor.fetchmany(3)` or the one row of `SELECT count(*)` loses its
  heuristic report (#1301, #1226).
- `EFF102` and `EFF103` follow two more memo shapes of the cache exception: the `except KeyError:`
  (or `LookupError`) clause of a `try` whose body reads only `d[key]`, and `d.setdefault(key, v)` as
  the store after `key in d` or `key not in d`. A call through them in a loop is no longer a
  heuristic report. A `try` that also reads another item, calls a function or raises, and a
  `setdefault` after a `None` test of `d.get(key)` (it keeps an item `None`) stay reported. Exact
  reports and the default output do not change (#1299, #1247).
- `MUT114` and `MUT202` read an item of a slice with constant bounds and step of a tuple at the
  positions the slice holds: `return (flat(), [])[1:][0]` and `for x in (flat(), [])[1:]: return x`
  no longer hand out the producer's value, and `pair()[:1][0]` of a tuple another function returns
  now does. A slice of a tuple whose length differs between returns reads no position. Bounds that
  are not constants and a slice of a slice read every element as before. These are heuristic
  reports, and the corpus shows no change (#1300, #925).
- `heki baseline upgrade` takes the paths a project checks, such as `heki baseline upgrade src` for
  a project that runs `heki check src`. Paths that leave out the file of an entry, or a module of a
  group entry, are an error that names the entries. Before, any paths that left out a file of the
  project were an error (#1285, #1157).
- A run over some paths (`heki check src`) that leaves allowances unjudged now says so in a note
  that names up to three of the files it leaves out. Only a run over the whole project judges
  `unused-allowances`. To judge in a run over `src`, exclude the files no contract is about in the
  configuration (`extend-exclude = ["tests", "scripts"]`), which makes that run a run over the whole
  project (#1304, #1295).
- The language server reads the kinds a `textDocument/codeAction` request asks for (`context.only`)
  before it builds any action. A request for `refactor` actions on a file with 800 `OPT101` reports
  now returns in about 10 ms instead of 0.6 s, and it no longer returns quick fixes the client did
  not ask for (#1289, #1100).
- `heki check` notes the packages above a project module that an analyzed file imports and the paths
  leave out (`app/__init__.py` for `app.api.helper`), where it noted the module only. A run over
  part of a project can print the note where it was silent, and counts the packages in it (#1288,
  #345).
- On the corpus of 378 projects, the default output of 0.19.0 holds 519 reports in 88 projects,
  where 0.18.0 held 527. The 8 removed reports are exact `EFF101` past a failed `isinstance` test of
  the declared class (#1292). With every rule selected, the output holds 19,114 reports, 2,659 exact
  and 16,455 heuristic, where 0.18.0 held 19,124, 2,667 and 16,457 on the same machine. There are 2
  added and 12 removed, and none change. The added reports are heuristic and follow the narrowing of
  an attribute of `self` (#1307): 1 `MUT115`, and 1 `EFF102` that is false, tracked in #1311. The
  removed reports are the 8 `EFF101` above, 1 heuristic `EFF103` for a loop the code bounds (#1294),
  and 1 `EFF114` and 2 `MUT108` in test files, where an inferred return now asks for the file that
  reads it (#1287). The downstream project with contracts that each release is checked on gives the
  same reports in both versions.

### Fixed

- Matching import cycle groups (`IMP101`) against a baseline takes time linear in the groups: each
  group looks up the entries that list its modules. With thousands of groups, `heki check`,
  `--update-baseline` and `heki baseline upgrade` were quadratic. The output is unchanged (#1285,
  #1118).
- `heki baseline upgrade` is refused, with the entries it would not judge named, when a `--select`,
  `--ignore` or `--no-heuristic` runs fewer rules than the configuration does. Before, it removed
  the baseline entries of the rules the run left out as entries that matched no report. A `--select`
  that keeps every rule the entries name, or `--extend-select`, upgrades as before, and so do the
  entries of a rule the configuration itself turns off (`select`, `per-file-ignores`,
  `lint.heuristic`) and of a rule heki no longer has, which are removed as before (#1291, #1283).
- A run over part of a project covers the files of a directory outside the project of its first path
  (`heki check a/sub b` with the configuration in `a`): `--update-baseline` records and updates
  their entries, and a run over them keeps the entries of the other files (#1288, #341).

## [0.18.0] - 2026-12-03

### Breaking changes

- A callee's test of a parameter's class (`isinstance`, `is None`) is now decided at a call whose
  argument is what a project function returns, when every return of that function is a constant or
  display of one class and no override in a subclass may run instead. Reports that only the other
  branch reaches go away: `EFF106` no longer reports a lock held across I/O when the argument is
  `self.requires()` returning a tuple, and the blocking-call and loop rules that read the same tests
  follow the same branch (#1261, #1237).
- `unlisted-attributes` never reports a class variable any more: a name the class body or the body
  of a base annotates `ClassVar` (also through an alias of it, as `typing.ClassVar`, or bare), also
  when a subclass binds the name again without the annotation. Its declaration in a `universe` class
  or an inventoried class, a store of it (`Node.LIMIT = 4`), and a store of it on an object of
  unknown class (`MUT205`) are no longer reported as an attribute no target names. A target that
  names a class variable is judged as before (#1258, #1254).
- With `universe`, a write of an attribute no target names on an object of a universe class (a
  subclass included) is now reported whoever writes it. The contract's allowed writers, exempt
  methods and decorators, allowed protocols, `own-receiver = "allow"` and `fresh-objects = "allow"`
  allow writes of the targets only, so `self.added_later = 1` in an allowed writer is now a `MUT201`
  report: `` `Node.store_op` writes `pkg.graph.Node.added_later` (by attribute), an attribute no
  target names, of a class in the universe of `facts` ``. Such a report on a universe class now ends
  "of a class in the universe of" the contract instead of "outside the write owners of" it, and with
  `unlisted-attributes = "report"` a helper the class's initializer hands `self` to is judged as
  with `"inventory"`. Writes on objects of unknown class (`MUT205`) are judged as before (#1258,
  #1254).
- The `self-type` key of `effect-boundaries` is removed. It was `lambda-parameters` with one entry:
  write `self-type = "Parser"` as `lambda-parameters = ["Parser"]`. A configuration that still sets
  `self-type`, in a contract table or in `[effect-boundaries-defaults]`, is a configuration error
  whose help says so (#1264, #1010).
- `EFF117` (heuristic) no longer pairs writes that cannot lose each other's update: items of a dict
  under different constant keys (`self.stats["expired"] += 1` and `self.stats["leases"] += 1`), and
  two stores of one constant in one place (`self._stopped = True` on both sides). A key heki cannot
  tell, a method call such as `clear()`, a rebinding of the attribute, other constants, and a value
  computed from the state stay reported (#1266, #1230, #1231).
- `EFF117` (heuristic) sees a lock read with `getattr`, a constant name, and no default or a `None`
  default as the lock the attribute holds (`lock = getattr(self, "_lock", None)`, then `with
  lock:`), and a write holding it guards the state. `getattr(obj, "name", None)` now has the type of
  the attribute where heki knows it, for every rule, so heuristic reports that rest on that type,
  such as `EFF105`, can appear. An attribute heki cannot type gives what it gave before (#1266,
  #1232).

### Added

- An effect-boundary `scopes` entry `MODULE:CALLABLE(PARAM)` names every function the calls of
  `CALLABLE` in `MODULE` pass to its parameter `PARAM`, wherever the function is defined: a lambda,
  a project function or method named directly, a bound method (every implementation it may run), a
  `functools.partial` object of one, and the argument of a call of a function whose signature
  returns its parameter's type with a type variable (`late(f)` with `def late(function: Callable[Q,
  R]) -> Callable[Q, R]` selects `f`). Each selected function reports as a scope function in its own
  file. `MODULE:CALLABLE(PARAM)<lambda>` keeps its meaning: the lambdas among them (#1262, #1010).
- `unmatched-contract-entries` warns about such an entry when the module makes no such call, when no
  call passes anything to the parameter, or when what the calls pass there is no function heki can
  tie, which the warning counts (#1262, #1010).
- A call-argument scope takes a row filter, `'MODULE:CALLABLE(PARAM, KEY="GLOB")'`: only the calls
  whose argument for `KEY` (by keyword or at its position) is a string constant the glob matches, a
  literal or a module-level name bound once to one, are kept, so each row of a table of calls can
  have its own effect boundary. A call passing `KEY` any other value is not kept. `<lambda>` still
  keeps the lambdas among the selected values (#1264, #1010).
- `unmatched-contract-entries` warns about a filtered entry whose filter keeps no call, and judges
  each alternative of a brace group by itself: `name="{a,missing}"` warns for `missing` (#1264,
  #1010).
- `inline-suppressions = "report"` in `[lint]` reports each comment that suppresses heki rules on
  its line (`inline-suppression`, an error): every `# heki: ignore`, a bare `# noqa`, and a `#
  noqa:` list that names a heki rule by its code or its name. `# noqa: E501` and other lists of
  other tools' codes are not reported. The comment still suppresses what it names, and its help says
  to move the exception to the baseline, which records these reports as it records other reports.
  The default, `"allow"`, keeps today's behavior (#1260, #1255).
- The language server does not offer the `# heki: ignore[CODE]` quick fix while
  `inline-suppressions` is `"report"`, as the comment it writes would be a report (#1260, #1255).

### Changed

- `lambda-parameters` in `[effect-boundaries-defaults]` goes only to the boundaries whose `scopes`
  hold a lambda or call-argument entry. It used to go to every boundary and made each one without
  such a scope a configuration error. The key written in such a boundary itself stays an error
  (#1264, #1010).
- The Rule Precision page has round 5 of the measurement, on the build of 0.18.0 (main `0c1ec806`).
  A round-4 sample whose report the new build no longer gives leaves the sample: 39 samples left, 35
  of them false and 4 `EFF117` samples of class B, two writes of one constant, which the rule now
  leaves alone by design. `EFF114`, `MUT112`, `EFF102`, `EFF117` and `MUT115` have smaller samples.
  For `EFF101` and `EFF103`, whose new build adds 23% and 6% new reports, 10 added reports each were
  judged too, and the share right, the real harm and the interval weigh the kept samples and the
  added reports by their part of the reports. The 24 other rules keep their numbers. No rule crosses
  the 10 % line of real harm that `heki recommend` and `heki init` use, so their proposals do not
  change (#1275).
- The Rule Precision page says that its measurements are of heuristic reports, and its table names
  the column "Rule's tier" (#1270).
- A heki badge for READMEs, and PyPI keywords people search for (#1273).
- The docs site's home page has a title that names Python, and the site has `robots.txt` and
  JSON-LD. A CI check of the site is fixed (#1274).
- On the corpus of 378 projects, the default output of 0.18.0 holds 527 reports in 88 projects, the
  same reports as 0.17.0. With every rule selected, the output holds 19,119 reports, 2,667 exact and
  16,452 heuristic, where 0.17.0 held 19,120, 2,667 and 16,453. There are 19 added, 20 removed, and
  7 that change their message or certainty, all heuristic. The added reports are 8 `EFF101`, 7
  `EFF105` for a `getattr` read with a `None` default that now has the attribute's type (#1266), and
  4 `EFF117` (#1266, two of them false, tracked in #1269). The removed reports are 14 of `EFF117`
  (#1266), and 1 of `EFF101`, 2 of `EFF102` and 3 of `EFF103` that follow a decided `None` test
  (#1261). The downstream project with contracts that each release is checked on gives the same
  reports in both versions, so the contract changes above show only on projects that declare them.

### Fixed

- The footer of the text output no longer points a report of no rule to `heki rule`.
  `unused-suppression`, `suppression-without-code`, `inline-suppression`, and
  `exemption-without-reason` point to the section that lists their setting, which is also the
  `helpUri` of their SARIF rule entry. Before, they printed `heki rule unused-suppression`, which is
  not a rule, and the link of a rule page that does not exist (#1260, #1255).

## [0.17.0] - 2026-12-03

### Breaking changes

- A call through a project `Protocol` no longer runs a class whose methods cannot take what the
  protocol's methods are declared to take. A class with every member name of the protocol implements
  it only when each of its methods for one of the protocol's takes as many positions, requires no
  more of them, requires no keyword-only argument the protocol's method does not require, and, where
  both annotate a parameter, takes every class the protocol's annotation names (a `dict` parameter
  takes neither a `Sequence` nor an `object`). Heuristic reports that came only through such a class
  are gone, and a report that named one names a real implementation or goes. A class that names the
  protocol as a base still implements it whatever its methods take (#1219, #1213).
- A call through `self` or `super()` that reaches a method of a base class no longer brings a call
  cycle or a change of an argument that only another subclass's override of a method the base calls
  on `self` makes, when the receiver cannot be that subclass. Heuristic `EFF114` and `MUT112` reports
  that came only through such an override are gone, and so are reports of rules that follow argument
  changes through calls. The base method's own reports, and those through the receiver's own
  override, stay (#1220, #1160).
- `EFF114`: a base method whose call on `self` runs a subclass's override that calls the base method
  back is on a call cycle only for a receiver that can be that subclass. A call through a sibling's
  method, `super()` in a sibling, or a parameter annotated with a sibling no longer reports that
  recursion. A receiver of the subclass or of the base class still does (#1246, #1160).
- `EFF114`: the calls a report lists down to a recursion go through the overrides the receiver can
  run. A report through `super().__getitem__` in one subclass no longer names a recursion only a
  sibling subclass's override reaches when the receiver's own override reaches another one (#1246,
  #1160).
- `MUT115` no longer reports a change reached through an attribute of a copy made the way a builtin
  container is copied (`copied = x.copy()`, then `copied.data.append(v)`, `copied.index.name = v`, or
  a helper changing an object below an attribute of the copy). A builtin list, dict, or set holds
  nothing at an attribute, so `x` is an object of another class, whose `copy()` copies as deeply as
  that class makes it. A `.copy(...)` called with arguments is no builtin container's copy either
  and is no longer followed. Changes reached through an item of such a copy are still reported
  (#1239, #1227).
- With `[tool.heki.library-types]`, a report that rests on a type the project's Python environment
  declares is heuristic: nothing pins those declarations yet. This covers calls on such a value and
  on what is read, called, iterated or awaited from it, also through returns, attributes and module
  variables in other files. `EFF101`, `EFF102`, `EFF103` and `EFF105` record the open cause
  `unlocked-library-type`. The standard library's declarations and the bundled stubs keep their
  reports exact, and nothing changes without the table (#1240, #1165).
- `EFF117` (heuristic) no longer reports an unlocked write made in a function that starts every
  thread running the locked writer, before those starts on every path: none of those threads can run
  yet. A write after a start, a start on one path only, threads also started elsewhere, and the `run`
  of a `threading.Thread` subclass keep the report (#1244, #1229).
- `EFF117` (heuristic) no longer reports two writes of one state that only the threads of one entry
  run, when that entry has at most one live thread at a time: a `threading.Thread` or
  `threading.Timer` started outside every loop, either in a module body, in a constructor for a
  method of the object it builds, or after the starting function found the thread it keeps in an
  attribute or a global not alive (`if self._t is not None and self._t.is_alive(): return`, also
  through a method of `self` returning that test). One thread per object counts for attributes of an
  instance, one per process for any state. A container that a class body binds (`cache: dict = {}`)
  and that no constructor binds through `self` is shared by every instance, so only a start in a
  module body keeps two changes of it apart. The `run` of a `threading.Thread` subclass keeps two
  changes of a container apart only when the thread object makes the container (every binding
  through `self` is a new container or an instance a class call makes), not when it is a list or
  dict handed to the constructor. Pool handoffs, `asyncio.to_thread`, starts in a loop or a
  comprehension, starts without the test, two entries reaching the writes, and writes that also run
  on a main thread keep the report (#1250, #1253, #1229, #1251).
- `EFF117` takes a call on `self` that a constructor makes before its first thread start, or through
  a method only constructors call before it, as running on the constructing thread alone. This
  assumes the constructor has not handed `self` to another thread before that call. A call after
  such a start, there or through a method it calls (`self._t.start()` then `self._load()`), runs
  beside the started thread and keeps the report (#1250, #1253, #1229, #1251).
- `MUT112` no longer takes a callee's return that a test of a parameter keeps from the call: a
  constant argument (also through a local variable), the literal default of a parameter the call
  leaves out, or the class the caller types the argument with rules out the returns behind `if p:`,
  `if not p:`, `p is None`, `isinstance(p, C)` and `and` / `or` chains of them. `pick(items,
  fresh=True)`, where `pick` returns `items` only without `fresh`, is a new object, so changing its
  result is no longer reported. An argument heki cannot tell, and a wrapper handing its own parameter
  on, still leave every return (#1245, #1236).
- `EFF102` and `EFF103` (heuristic) no longer report a client or a query that a cache keeps as made
  on every loop iteration. A call of a function or method decorated with `functools.cache` or
  `functools.lru_cache(maxsize=None)` that the loop repeats the same way (the same arguments, and
  for a method the same receiver) returns the result the cache kept, and a client made only where a
  lookup of a key misses in a dict held by an attribute or a module global (`key in d`, `key not in
  d`, `d.get(key) is None`), then stored under that key, is made once per key, within the loop's own
  thread. A bounded `lru_cache`, which may evict, keeps the report. So does a loop that clears the
  cache, empties or rebinds the dict, or sets a lazily made attribute back to `None`, and a call
  inside a `try` whose handler goes round the loop, since a call that raised stored nothing (#1223,
  #1212).
- `MUT114` takes `@functools.lru_cache()` with empty parentheses as the cache the bare
  `@functools.lru_cache` is, so a change of what such a function returns is reported as for the
  bare form (#1223, #1212).
- A call through an attribute that a method other than `__init__` stores (`setUp`, `setup_method`,
  `connect`) now resolves to the method of the class stored, where nothing in the class bodies or on
  a class object binds the attribute first. Rules may report such calls (for example `EFF101` on
  `self.client.get(...)` after `self.client = httpx.Client()` in `setUp`), and the heuristic `MUT115`
  reports through `self.table.copy()` go where `copy` is a method of the stored class (#1248, #1238).
- `MUT114` is exact on a memo that `__init__` sets to `None` and the first call makes a dict (`if
  self._memo is None: self._memo = {}`). It was heuristic (#1248, #1238).

### Added

- `[tool.heki.library-types]` with `python` and `discover-python`, the options `--python`,
  `--discover-python` and `--no-discover-python`, and the language server's `python` initialization
  option select the Python environment library types are read from. `python` takes a virtual
  environment or prefix directory, or a Python executable inside one, and heki reads it from files
  without running it. `discover-python = true` takes ty's `environment.python`, then `VIRTUAL_ENV`,
  then an active Conda or Pixi environment that is not a base one, then `.venv` in the project root.
  A base Conda environment, `PATH` and `PYTHONPATH` are never taken, heki's own tool environment
  (pre-commit, uvx) is passed over, and a script with inline metadata (PEP 723) does not take the
  project's `.venv`. The path lines of `.pth` files are read without running anything. `heki
  library-types show` prints the environment, the step that chose it, the module roots and the
  `.pyi` declarations they hold. Without the table nothing changes (#1214, #1215, #1165).
- With `[tool.heki.library-types]`, a call into a package of the project's Python environment is
  typed from the `.pyi` declarations the package or its stub package holds, as a call into a bundled
  library is. A package is read on the first lookup of a name under it, once per run.
  Standard-library names and the namespaces heki's catalog registers are never read from the
  environment, and a script with inline metadata (`# /// script`) is typed without the project's
  discovered `.venv`. The cache stores what the run read of the environment, so an upgraded package,
  a new stub package, or a package installed under a name the run looked up analyzes the project
  again (#1217, #1222, #1165).

### Changed

- The cache keys a run of a project that reads library types by its Python environment: another
  environment, or a `.pth` file that adds a module root, analyzes the project again. `heki
  library-types show` marks the declarations heki never reads from an environment (standard-library
  names, and the namespaces its catalog registers, also as `-stubs` packages) and names the bundled
  stubs a declaration replaces (#1215, #1165).
- The Rule Precision page has round 4 of the measurement: up to 50 heuristic reports per rule for 31
  rules, judged by two reviewers and, where they disagreed, a third. `heki recommend` and `heki
  init` read these figures, so they now propose `EFF107`, `MUT106` and `MUT107`, whose measured share
  of real harm is above the 10 % line (#1243).
- On the corpus of 378 projects, the default output of 0.17.0 holds 527 reports in 88 projects,
  where 0.16.0 held 526 in 87. The one added report is an exact `EFF103` in a project that had none
  (#1248). The other 526 reports are the same in both versions. With every rule selected, the output
  holds 19,125 reports, 2,667 exact and 16,458 heuristic, where 0.16.0 held 19,035, 2,660 and 16,375.
  There are 475 added, 385 removed, and 122 that change their message or certainty. The added reports
  are heuristic apart from 7 exact ones (1 `EFF103` and 6 `EFF105`, all #1248). 396 of them come from
  calls through an attribute that a method other than `__init__` stores, which now resolve (#1248,
  261 `EFF101`, 98 `EFF103`, 13 `EFF114`), 59 are loops reported through another callee (#1223), 18
  follow calls through a protocol (#1219), and 2 follow the receiver's overrides (#1246). The removed
  reports are 252 `MUT115` reports through an attribute of a copy (#1239), 37 of `EFF102` and
  `EFF103` for a client a cache keeps (#1223), 30 of `MUT112` through a call whose arguments rule
  out the borrowed return (#1245), 25 through a protocol class that cannot take the calls (#1219),
  16 through a sibling's override (#1220), 10 of `EFF117` for threads that never overlap (#1250), 10
  that follow the newly resolved calls (#1248), 3 of `EFF114` (#1246), and 2 of `EFF117` for a
  write before the threads start (#1244). Of the changes, 63 are `EFF102` and `EFF103` reports that
  name another callee (#1223), 52 are `EFF114` reports with another chain (#1246), and 7 others.
  The corpus has no contracts and no `[tool.heki.library-types]` table, so the changes above that
  concern them show only on projects that declare them.

## [0.16.0] - 2026-12-03

### Breaking changes

- Ratchet baselines have version 7: an entry of a contract rule names, in `contracts`, the contracts
  its reports are of, each by its `name`, or by its position among the contracts of its kind when it
  has none. `heki check --update-baseline` rewrites a version 5 or 6 file as version 7, and `heki
  baseline upgrade` writes version 7. heki 0.15.0 and earlier cannot read version 7 and stop with
  `the baseline has version 7; this heki reads versions 1 to 6`. The names are no part of an entry's
  key: renaming or moving a contract makes no entry fail, and the next write names it again. An
  `EFF201` target still starts with its effect boundary's name, so renaming an effect boundary
  re-keys its `EFF201` entries, as before (#1182, #1009).
- A file that does not parse or is not text in its encoding is a report of its own, `invalid-syntax`
  (an exact error of no rule, the name Ruff and ty give a syntax error), in `heki check`, `heki
  check --watch`, `--generate-prompt`, and the language server. The other files are checked as
  before, and the run exits with 1 instead of 2. A Ratchet baseline records the report by its file,
  so data kept broken on purpose passes after `heki init` or `--update-baseline`, and a module that
  breaks later is a new report. `--update-baseline` keeps the other entries of such a file. Exit
  code 2 stays for configuration, path, and read errors. The last line that counted these files and
  named `heki init --exclude-unparseable` is gone: each report says how to exclude its file (#1197,
  #1169).
- `heki recommend`, `heki inspect`, and `heki dump-open-premises` name a file that does not parse or
  decode by its `invalid-syntax` report on stderr, as `heki check` prints it, analyze the other
  files, and exit as they do without that file (0 when nothing else fails), instead of exiting with
  2. `heki inspect` on a function or module of such a file exits with 2 and says so (error kind
  `invalid_syntax`) (#1207, #1191).
- `heki init` no longer asks whether to run `heki recommend`: it adds the keys it proposes,
  commented out, unless `--no-recommend` is given (#1197, #1175).
- A test's store or patch now reaches every read of test code, not only calls through the name. That
  covers a module or class body alias the test replaces, a `Final` constant it patches, a table it
  changes in place (`api.HANDLERS["run"] = fake`), and what a method or a special method
  (`__iter__`, `__getitem__`) replaced on its class gives. A test module without imports that
  patches by a dotted name (`mocker.patch("pkg.api.run")`) counts too. A call in a test file through
  such a read loses its exact report. Production code keeps its reports (#1190, #1013).
- A call through a `Protocol` in production code no longer runs the classes of test modules that
  implement it. A fake connection in the tests that calls `time.sleep` made `EFF101` report
  production handlers that call through the protocol, with the test file as the cause. Production
  code now sees only the implementations outside test modules, and a protocol only test classes
  implement leaves the call unresolved, as it is without the tests. Test code still sees every
  implementation. The value a protocol types in production code is no longer an instance of a test
  class for the write and read contracts either (`MUT201`, `MUT203`). Reports that production code
  owed to a test class go. A protocol that test classes had pushed past the limit of eight
  implementers a call follows now follows its production implementers, so heuristic reports can
  appear where the call was left unresolved (#1202, #1173).
- A call or a property read through a base class in production code no longer runs the overrides of
  subclasses that test modules define. A fake connection in the tests that derives from a production
  class and calls `time.sleep` made `EFF101` report production handlers that call through the base,
  with the test file as the cause. Production code now sees only the subclasses outside test
  modules, and test code still sees every subclass. An exact report in production code is no longer
  turned heuristic by a test subclass whose override does not wait (#1204, #1199).
- A loop that goes round only after an `except` clause of its body took an exception, and whose
  normal paths leave it (`return`, `break`), is a retry loop, as a loop paced by a sleep is:
  `EFF102`, `EFF103`, `DATA101`, and the `OPT` rules that need a loop over data no longer report its
  calls, also a query in its `while` test (`while conn.execute(...).fetchone() is not None: try: ...
  except Conflict: continue` then `return`). A `while` loop, or a `for` loop whose body never reads
  its target, counts. A `for` loop stepping through items, and a loop over data around the retry,
  are still reported (#1194, #1174).
- A rule named after the first word of a `# noqa:` list that is not a code or a rule name no longer
  suppresses its reports: `# noqa: E501 see EFF101` leaves the `EFF101` report on the line, as Ruff
  reads the comment. Before, every word after `noqa:` counted as a code (#1200, #1181).
- The default `heki check --fix` applies fewer `OPT101` and `OPT102` rewrites. A list, dict, or set
  that is the subject of a `match` class pattern (`case C():`) before the loop counts as handed to
  other code, since the class's `__instancecheck__` receives it, and another name for the old object
  that a `match` sequence pattern reads after the loop (`case []:`) counts as a use. The `OPT102`
  set rewrite `s = s | t` to `s |= t` is left out when `s` is later compared with a set (`==`, `!=`)
  or combined with one (`t | s`, `s & t`, `s - t`) whose elements are not all `int`, `str`, `bytes`,
  `bool` or `float` values. These reports name the blocking obligation instead of offering a fix,
  which makes them heuristic (shown with `--heuristic`). The alias case is not reported at all, as
  the rewrite is disproved (#1188).
- In a module that imports neither `deque` nor `collections` itself, the `OPT120` and `OPT121` fix
  writes `_deque(...)` and `_deque[...]` after `from collections import deque as _deque`, where it
  wrote `collections.deque(...)` after `import collections`. The alias is the first of `_deque`,
  `_deque_1`, ... that the module does not use. A module that binds `collections` to something else
  or twice, and a function with a parameter named `collections`, now get the fix, because the added
  import does not use that name (#1209, #1180).
- The language server checks every workspace folder as a project of its own, with the configuration
  `heki check` finds when run in that folder, and follows folders the client adds or removes. The
  warning that named the folders it did not check is gone, and `heki/stats` adds up the counters of
  every folder (#1185, #1083).

### Added

- `heki baseline summary [BASELINE]` counts what a baseline allows per rule and per contract, exact
  and heuristic sites apart, from the file alone. `--output-format json` writes one object (schema
  `baseline-summary-1`) (#1182, #1009).
- `heki rule --output-format json` gives each rule's `contract_kind`, the configuration table of the
  contracts it reports for (`call-owners` for `MUT204`), and `null` for the other rules (#1182,
  #1009).

### Changed

- A slow analysis of `heki check`, `heki snapshot`, `heki recommend`, and `heki init` shows a
  spinner on stderr with what it does (`⠋ Analyzing 2,867 files`, `⠋ Searching contract
  candidates`), once it has run for a second, when stderr is a terminal, `CI` is unset, and `TERM`
  is not `dumb`. It is erased before anything else is printed, and never reaches stdout (#1197,
  #1175).
- `heki init` says where `target-version` comes from when `requires-python` allows an older Python
  than heki supports (`# the oldest Python heki supports that requires-python allows (it starts at
  3.10)`), or none it supports (#1197, #1170).
- `heki recommend` and `heki init` say that naming a rule that runs already adds its heuristic
  reports (`# adds the heuristic reports of EFF101 (on already)`), not the rule (#1197, #1171).
- The count of heuristic reports not shown, in the note of `heki check`, `heki check --watch`,
  `--generate-prompt`, and `heki recommend`, counts them as `--heuristic` prints them: the call
  sites of one root cause folded into one report count once (#1197, #1172).
- The text `heki init` writes speaks of contracts, not walls (#1197).
- The language server and `heki check --watch` drop each file's parse as soon as its summary is made
  while they load a workspace, so their peak memory is close to that of `heki check` (#1196, #1176).
- The language server and `heki check --watch` no longer re-analyze a file whose text is the one its
  facts already come from: a document opened after the load with its disk text, the save after the
  debounced edit analyzed the same text, and a poll of a file rewritten unchanged only check the
  file (#1184, #993).
- `EFF117` takes "every call holds the lock" per class: a method of a base class that a subclass
  always calls holding its lock is no longer reported against that subclass's locked writes because
  a sibling subclass, which no class derives from together with it, calls the method without a lock.
  A call on a receiver other than `self`, or one call on the subclass's instances without the lock,
  still makes the write a report (#1195, #1177).
- On the corpus of 378 projects, the default output of 0.16.0 holds 526 reports in 87 projects,
  where 0.15.0 held 443 in 78. The 83 added reports are all `invalid-syntax` reports in 14 projects
  that hold a file that does not parse or decode, which made 0.15.0 exit with code 2 (#1197). The
  other 443 reports are the same in both versions. With every rule selected, the output holds 19,035
  reports, 2,660 exact and 16,375 heuristic, where 0.15.0 held 18,919, 2,575 and 16,344. Apart from
  the 83 `invalid-syntax` reports, 65 are added, 4 of them under another target than before, 32
  removed, and 10 change their message or certainty. The 61 new detections are heuristic reports of
  calls through a protocol or a base class that production code now follows, because the test
  classes that had pushed it past the eight implementations a call follows no longer count (#1202,
  #1204), 17 of them in one project. The 4 others are sites reported again under another target
  (#1202, #1204), so `heki baseline upgrade` writes their baseline entries under the new key. The
  removed reports are 12 in loops that only retry (#1194), 6 in test code (#1190), 2 of `EFF117`
  (#1195), 7 of `EFF105` that a test class had caused (#1202), and 1 through a base class (#1204),
  and the 4 sites reported again. Calls that were heuristic turn exact in 1 `EFF105` report (#1204).
  The corpus has no contracts, so the contract changes above show only on projects that declare
  them.

### Fixed

- Deleting the configuration file the language server loaded a workspace folder with now reloads
  that folder with the configuration `heki check` finds there, for example a `pyproject.toml` above
  it. Before, the server kept checking with the deleted file's settings (#1208, #1179).
- The `OPT120` and `OPT121` fix (`--fix --include-size-dependent`) no longer adds a public
  `collections` name to a module. In a module without `__all__`, `from module import *` bound that
  `collections` in the importer and replaced the importer's own. The fix now adds `from collections
  import deque as _deque` and writes `_deque(...)` and `_deque[...]`, and a star import skips a name
  that starts with an underscore. An existing `from collections import deque` or `import
  collections` is reused as before (#1209, #1180).
- With `lint.report-unused-suppressions`, `heki check --fix` no longer turns a note after the codes
  of a `# noqa:` comment into codes. `# noqa: F401, EFF101 kept for side effects` becomes `# noqa:
  F401 kept for side effects`, not `# noqa: F401, kept, for, side, effects`. A `# noqa:` list ends
  at the first word that is not a code, `*`, or a rule name, as in Ruff, and the note goes with the
  comment when its last code is removed (#1200, #1181).
- `heki check --fix` no longer changes what a program does in these cases, which an audit of every
  rewrite reproduced on CPython 3.15: an alias read by `case []:` saw the list grow in place, a
  metaclass `__instancecheck__` kept an object the fix then changed, `s == t` called the `__eq__` of
  the elements of `t` in another order (and raised another exception first when one raised), `case
  list():` failed to match a list the `OPT120` fix had made a `deque`, and `dir()` listed a name an
  `OPT110`, `OPT111` or `OPT130` fix binds, or the `collections` import the `OPT120` / `OPT121` fix
  adds to a module whose body calls `dir()`. The size-dependent fixes in those places keep their
  report, which names `SideEffectFree(name)` or `DequeEquivalentOps`, or says to rewrite by hand
  (#1188).
- Closing a document while its last edit still waited for its analysis left the language server on
  the text analyzed before. The file is now analyzed from the disk again, so its callers show what
  `heki check` reports (#1184, #993).

## [0.15.0] - 2026-12-02

### Breaking changes

- Contracts judge the code of a class statement the module body runs (its bases, keywords, and body
  outside its methods) in the class (`pkg.m:Cls`, a nested class as `pkg.m:Outer.Inner`), no longer
  in `<module>`; its decorators stay with the module body, and a class made in a function stays that
  function's. A contract pattern that named `<module>` for such code (`allowed-callers =
  ["pkg.m:<module>"]`, or `[!<]*` meant as "every function") now needs the class, and a baseline
  entry recorded under `<module>` for it no longer matches: run `heki baseline upgrade` once after
  upgrading (#1039, #1011).
- A patch call binds the name it replaces again, as an assignment of the same target does:
  `monkeypatch.setattr(api, "run", f)`, `monkeypatch.setattr("pkg.api.run", f)`,
  `monkeypatch.delattr(api, "run")`, `mock.patch("pkg.api.run")` and `mock.patch.object(api, "run")`
  in a `with`, started, or as a decorator, `mock.patch.multiple(api, run=f)`, and the same calls of
  `mocker.patch*`. Where the binding runs decides who sees it. A patch or an assignment in a test
  file (under `tests/` or `test/`, `test_*.py`, `*_test.py`, `conftest.py`) runs only under the test
  runner, so only calls in test files lose their single target, and production code keeps its
  reports whatever the tests patch. A patch in production code (a pytest plugin the package ships)
  binds the name again for every caller, as an assignment there does. A call through a rebound name
  has its exact report turned heuristic, with or without the patch's `new`, and a method call on
  what a replaced class builds loses its report. A patch of another name, of an attribute of a local
  object, or of a name outside the project changes nothing (#930, #861).
- An assignment in a test file to a global of a project module (`api.run = f` in a test) no longer
  costs production code its reports. Before, calls through the name lost their single target
  everywhere, and a display or constant the name held stopped counting as fixed (#930, #861).
- Test code is decided by the file, in every rule: `test_*.py`, `*_test.py`, `conftest.py`,
  `tests.py`, a file under `tests/` or `test/`, and a file the pytest settings name in
  `python_files`. A `test_*` function in any other file is production code, so `EFF101` now reports
  the blocking calls of an `async def test_connection()` route handler, and `relax-async-in-tests`
  and `heki recommend` no longer count it as test code. The rules that report slower code (`EFF102`,
  `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules) no longer report in test files, as
  `relax-async-in-tests` already left `EFF101` out there. A test that loops over a few items or
  builds a list the slow way costs nothing in production, and these reports were noise. `heki check
  --fix` no longer applies their rewrites in test files either. Rules that report a bug (`EFF116`,
  `MUT119`) still report in tests. `relax-slowdown-in-tests = false` under `[tool.heki.lint]` brings
  the old reports back; a report of `EFF105` in test code needs `relax-async-in-tests = false` as
  well (#1075).
- A `pyproject.toml` that is not valid TOML is now an error (exit 2) even when `heki.toml` is the
  active configuration, because heki reads its package metadata. Before, the file was skipped
  without a message (#1090, #1078).
- `heki init` no longer writes the files that do not parse or decode into `extend-exclude` by
  default. It lists them as files to repair and keeps checking them, so a module that had a syntax
  error only at init time is not excluded for good. The configuration and the baseline are written
  as before and the exit code stays 0; `heki check` exits with 2 until those files are repaired.
  Pass `--exclude-unparseable` (or answer `y` to the question in an interactive run) to exclude them
  as before, for data that is broken on purpose (#1091, #1080).
- `--output-format github` and `--output-format sarif` print paths relative to the root of the
  checkout (`GITHUB_WORKSPACE` when set, else the top of the Git working tree, else the working
  directory), not to the working directory. Run from a subdirectory, a report of `api.py` now names
  `services/payments/api.py`, so GitHub annotations and Code Scanning find the file. SARIF locations
  also carry `uriBaseId` `%SRCROOT%`. The other formats are unchanged (#1095, #1082).
- The configuration and baseline entries a setting judges (an unmatched contract entry or unused
  group under `unmatched-contract-entries`, an entry `unused-allowances` reports, a baseline entry
  or exempting decorator under `report-unused-suppressions`, a baseline entry under `baseline-exact`
  or `baseline-reasons`) now reach the GitHub and SARIF output, not only stderr. `--output-format
  github` writes each as an annotation at the entry, titled by the setting (`heki
  unmatched-contract-entries`), and a file heki could not read or parse as an `error` annotation
  titled `heki`. `--output-format sarif` lists them in
  `invocations[0].toolConfigurationNotifications` with the setting as `descriptor.id`, and
  `executionSuccessful` is `false` when one of them is an error. Exit codes, the text formats and
  the JSON array are unchanged (#1109, #1097).
- `heki check` now names a directory among PATHS that holds no analyzed file (it has no Python file,
  or every one is excluded) in a warning, and stops the run with exit code 2 under
  `--unmatched-paths error` or `lint.unmatched-paths = "error"`. A mistyped `extend-exclude` no
  longer turns a CI check into a run over nothing, silently (#1105, #1102).
- A new baseline, and a version 5 baseline that `--update-baseline` rewrites, is version 6: version
  5 plus `written-by`, the heki release that wrote it. heki 0.14.2 and earlier cannot read it and
  stop with `the baseline has version 6; this heki reads versions 1 to 5`. Baselines of versions 3
  and 4 keep their layout until `heki baseline upgrade` writes them as version 6 (#1108).
- `EFF101`, `EFF102` and `EFF103` read the name passed to `sqlite3.connect` by SQLite's own rules
  for database names. With `uri=True`, a `file:` URI is percent-decoded, its last `mode` option
  counts, and `vfs=memdb` is in memory, so `sqlite3.connect("file:db0?mode=%6demory", uri=True)` is
  no longer reported as waiting on a file. A file whose name or unknown URI option merely contains
  `mode=memory` (`"mode=memory.sqlite3"`, `"file:app.db?app_mode=memory"` with `uri=True`) is now
  reported. Without `uri=True`, a `file:` name is a file only when its URI reading is one too, since
  some SQLite builds read URIs without the flag: `sqlite3.connect("file::memory:")` is no longer
  taken as in memory, and still gets no exact report (#1134, #1111).
- A catalog call whose argument cases only decide the class of the result (for example
  `httpx.Client(transport=...)`, `shutil.copy(src, dst)`) keeps its effects certain when that
  argument comes from a parameter, so some reports that were heuristic are now exact (#1124, #1110).
- Every rule now follows the special methods an operation runs on an instance of a project class (a
  subscript's `__getitem__`, `__setitem__` or `__delitem__`, a comparison, `in`, a truth test,
  `len()`, and the `__enter__` and `__exit__` of a `with` block), as the contract rules already did.
  A `with` statement in an `async def` whose manager blocks in `__enter__` or `__exit__` is now an
  `EFF101` report (heuristic tier). Heuristic reports of the other rules that follow calls
  (`MUT107`, `MUT112`, `MUT113`, `MUT115`, `EFF102`, `EFF103`, `EFF106`, `EFF114`, `EFF117`) can
  appear or name another call path, and `EFF114` no longer reports an `except` clause that re-raises
  through a context manager whose `__exit__` always raises (#1120, #1162, #1114).
- `IMP301` no longer counts a dependency whose environment marker is false on every Python
  `project.requires-python` admits (`typing-extensions; python_version < '3.12'` with
  `requires-python = ">=3.12"`) as declared, so it now reports imports of a distribution that only a
  development group still installs (#1122, #1116).
- `EFF102`, `EFF103` and `DATA101` follow a loop over what a project function returns of its own
  parameter's items (`for i in sorted_unique(ids)`) to the argument's origin, so reports on such
  loops can turn exact (#1104).

### Added

- `write-owners` takes `universe`, a list of class patterns (subclasses included). With
  `unlisted-attributes = "report"` or `"inventory"`, `MUT201` reports each attribute a class of the
  universe declares itself (in its body, or on `self` in its own initializer, also by a constant
  `setattr`) that no target of any `write-owners` contract names, at the declaration. The universe
  changes no other report. A `universe` entry written with a trailing `+` names no class, and the
  report says subclasses are already covered (#1042, #1007).
- `heki baseline upgrade` runs once, right after a heki release, on unchanged code. It writes an
  entry under the key the release gives its report when the two differ in one part (function or
  target), records the release's other new reports in the group `heki-<version>`, removes entries
  that match no report, and prints the changes by cause (`--output-format json` for each change). It
  covers the whole project and refuses a baseline that this heki or a newer one wrote (#1108).
- `lint.preview` (`--preview`, `--no-preview`) and the `preview` stage of a rule, as Ruff's
  `lint.preview`: a preview rule's behavior is stable and it is a candidate for the default set. It
  runs only with preview on, then as a rule on by default does; without it, selecting it by its code
  or name has no effect and `heki check` warns about it. `heki rule --output-format json` gives each
  rule its `stage` (`stable`, `preview`, or `experimental`). No rule is in preview yet (#1087).
- A `src` entry that names no path under the project root now gets a warning with the file and line
  of the entry. Module resolution takes the entry as a source root, so a misspelled one (`src =
  ["scr"]`) silently dropped the links between files and the run printed `All checks passed` (#1119,
  #1113).
- `heki recommend` keeps the report it prints in the cache of `heki check`: a run over unchanged
  files, configuration, options, baseline, type checker configuration, and saved summary snapshot
  prints the stored report byte for byte without analyzing the project. It takes `-n` / `--no-cache`
  (`HEKI_NO_CACHE`) and `--cache-dir` (`HEKI_CACHE_DIR`, `cache-dir`) as `heki check` does, and
  `heki clean` removes its results too (#1036, #979).
- `heki recommend --only-path <glob>` (repeatable) and `--only-private` narrow the type suggestions,
  the text, the JSON and `--diff` alike while the analysis stays whole-project. The JSON
  `suggestions.narrowed_out` counts what they left out. A special method of a public class is now
  labelled `public` (#1093, #983).

### Changed

- `heki check` looks its stored result up before it parses any Python file or loads its catalogs, so
  a run over unchanged files returns right after reading them. `heki check --fix` and `--diff` also
  take a stored result that holds no fix they would apply (#1040).
- `heki recommend` proposes an `effect-boundaries` contract forbidding blocking calls only around
  code an event loop runs (an `async def` or what it runs on its thread). Modules no `async def`
  runs are left out, and the output says how many (#1093, #980).
- Contract candidates of `heki recommend` with the same allowances are one table with all their
  targets, whatever their confidence. The table keeps `unresolved = "report"` only when every
  candidate in it does (#1093, #982).
- `EFF105` reports of `zipfile.ZipFile`, the members of an archive heki cannot place (`read`,
  `open`, `writestr`, `testzip`), `torch.load`, `torch.save` and `pandas.read_sas` move from exact
  to heuristic unless the argument is established as a path: the argument may be a file object held
  in memory. `pandas.read_sas` also reads URLs, so a string establishes a path only as a file name;
  a URL literal is a network call, not an `EFF105` report (#1073, #911).
- `OPT120` / `OPT121`: the size-dependent `collections.deque` fix is offered only when every item
  the list may hold is an `int`, `str`, `bytes`, `bool` or `float`. A `list` releases the items it
  still holds from the last to the first and a `deque` from the first to the last, so a finalizer
  (`__del__`) or a weak-reference callback of an item would see another order after the fix. Other
  queues keep the report without a fix (#1136, #1112).
- The code-scanning example in the adoption guide fails the step when heki fails the run and uploads
  the SARIF file with `if: always()`. The old example (`|| test "$?" -eq 1`) passed a run that
  failed on a configuration error such as an unmatched contract entry; update a workflow copied from
  it (#1109, #1097).
- `heki check --watch` and the language server work out what `EFF117` reads of the whole project
  (the functions threads run and the writes made holding a lock) once for each state of the project
  instead of once in every file check, and a file check compares the file's reports with the Ratchet
  baseline without going through every other file's entries. Reports are unchanged. On a generated
  project of 201 files with `EFF117` selected, the first report went from about 0.42 s to about 0.13
  s; on one of 200 files with 4,000 baseline entries, it now takes as long as without a baseline
  (#1035, #1028, #1024).
- `heki check --watch` and the language server build the whole-index tables of `MUT201`, `IMP101`,
  `IMP201`, and the read-only returns of `MUT202` once for each state of the project instead of once
  in every file check, and compute each file's example digests for contract reports in one walk.
  Their load runs the declaration and summary passes in parallel and keeps the first pass of each
  module as the module's text gives it, so the first edit of a module after the load no longer
  analyzes it again. An edit re-analyzes the files it affects in waves side by side. Reports are
  unchanged. On a project of 436 source files with contracts, the first report of the engine went
  from about 8.3 s to about 3.0 s with #1050, and a refresh after an edit of a module 107 files
  depend on from about 44 s to about 27 s with #1046, on a 20-thread host. The peak heap of
  `--watch` on the memory gate project grew from 69.7 MiB to 81.3 MiB with #1041, which keeps both
  passes (#1041, #1046, #1049, #1050, #1051, #1052, #979, #993).
- The baseline match of a file in `--watch` and the language server sets up the count of an entry
  only when a report of the file first considers it, so a file with no reports no longer pays for
  the whole baseline: with 800 files without reports and a baseline of 20,000 entries, the first
  report went from about 165 ms to about 106 ms. `report-unused-suppressions` and
  `exemption-without-reason` find the function of a comment from one table per file, so a file with
  4,000 functions went from about 342 ms to about 73 ms. `heki check --watch --output-format full`
  reads and indexes each file once per render, not once per report. Reports are unchanged (#1058,
  #1066, #1054, #1055, #1056).
- `heki check --fix` chooses the fixes to apply in time proportional to their number. Before, 16k,
  32k and 64k fixes in one file took 52, 206 and 997 ms to choose; now 11, 19 and 117 ms. The chosen
  fixes are the same (#1103, #1101).
- On the corpus of 378 projects, the default output of 0.15.0 holds 443 reports in 78 projects,
  where 0.14.2 held 480 in 82. 17 exact `EFF101` reports are added, all in `async def test_*`
  handlers of files that are not test files (#1075). 54 are removed: 43 exact `EFF102`, `EFF103`,
  `OPT101` and `OPT113` reports in test files (#1075), 10 exact `EFF101` reports that fold into one
  report of 14 sites that share a blocking call (#1075), and 1 exact `OPT102` report (#1064). One
  report changes its message. With every rule selected, the output holds 18,919 reports, 2,575 exact
  and 16,344 heuristic, where 0.14.2 held 19,777, 2,582 and 17,195. 242 are added, 46 of them under
  another function or target than before, 1,100 removed, and 273 change their message or certainty.
  Most of the removed reports are in test files (#1075). The added reports are calls through a name
  that a test file patches, which production code gets back (#930), and the special methods
  operations run (#1120). Calls that were heuristic turn exact in 8 `EFF105` reports (#1124). The
  corpus has no contracts, so the contract changes above show only on projects that declare them.

### Fixed

- `unlisted-attributes = "inventory"` now reports a class attribute whose value reads a name of the
  same spelling (`seed = seed` in a class body). It was left out of the inventory, so a table of
  every attribute of the contract classes could look complete without it (#1042, #896).
- The default `heki check --fix` no longer rewrites `OPT102` dict merges (`d = {**d, ...}`, `d = d |
  other`) when copying the dict could run a key's `__eq__` or overwriting could run a finalizer in
  another order. The fix is offered when the keys heki sees entering the dict are `int`, `str`,
  `bytes`, `bool` or `float` values, and, when one update inserts several entries, their values are
  too. Keys taken from a parameter or an unknown iterable, `None` keys, keys of copied dicts and
  non-scalar values lose the fix and keep the report, which names `EvalOrderPreserved(copy)` or
  `EvalOrderPreserved(release)` as the blocker (#1064, #1053).
- The default `heki check --fix` no longer rewrites the `OPT102` set merge `s = s | t` to `s |= t`
  when the two could compare different pairs of elements with a user `__eq__`. The fix is offered
  when the elements heki sees entering `s` or `t` are `int`, `str`, `bytes`, `bool` or `float`
  values; elements taken from a parameter or an unknown iterable, objects, and instances of
  subclasses lose the fix and keep the report, which names `EvalOrderPreserved(copy)` as the blocker
  (#1064, #1067).
- A write that fails partway (a full disk, a file size limit) no longer leaves a truncated file.
  `heki check --fix`, `--update-baseline`, `heki snapshot --write`, `heki init`,
  `--report-suppressed` and `--walk-steps` write the new text next to the file and rename it over
  the file only once it is all written; on failure the file stays as it was. The file's permissions
  are kept and a symbolic link stays a link (#1085, #1068).
- `heki check --fix` and `--diff` work from the reports `heki check` shows: a report the Ratchet
  baseline holds is no longer previewed or fixed, and a baseline that cannot be read stops the run
  (exit code 2) before any file is written (#1086, #1069).
- `heki check --select ... --update-baseline` keeps the entries of the rules the run did not run,
  instead of dropping them so that the next full run failed (#1086, #1071).
- `heki server` answers on a many-core host under a limit on virtual memory (`ulimit -v`). The
  threads that handle the protocol keep the platform's default stack, the analyses and code actions
  run on the analysis threads, and on Linux those threads reserve at most half of the limit, so a
  24-thread host under 8 GiB no longer leaves `initialize` without an answer (the same cap applies
  to `heki check` and the other analyzing commands). A host that cannot create the server's threads
  now gets an error and exit code 2 instead of a server that never answers (#1107, #1070).
- The `heki-pre-commit` mirror passed only Python files to the hook, so a commit that changed only
  `heki.toml` or a `.pyi` stub skipped it. The mirror now copies the hook definition of each heki
  release, and its release run fails if the two differ; update the mirror's `rev` to this release to
  get the fix (#1084, #1077).
- An unknown key in the `[tool.heki]` table of a `pyproject.toml` that is not the active
  configuration no longer drops that file's package metadata, which silenced `IMP301` and the other
  import rules. The table is ignored, as Ruff ignores an inactive `[tool.ruff]`. The file's
  `requires-python` and source roots count again, so the target version and the reports of a project
  that relied on the old fallback can change (#1090, #1078).
- `heki snapshot <dir> --write` no longer drops the records of packages outside the given
  directories, which let a `MUT103` regression there pass. A write over directories below the
  project root now rewrites the records of the modules it analyzes and keeps the rest; a write over
  the whole project still rebuilds the file and drops the records of deleted code. A partial write
  whose files import project modules outside the given directories exits 2 and writes nothing,
  because their records would miss the effects those modules add; name those directories too or
  write over the whole project (#1094, #1079).
- The language server now watches the baseline file it loaded whatever its name, so editing
  `accepted.baseline` reloads the workspace like editing a `.toml` baseline, and it watches the
  files the configuration pulls in with `include` (#1089, #1081, #1131).
- With several workspace folders, the language server checks the first one and now tells the client
  with a warning which folders are not checked (#1089, #1083).
- The language server reads each file once per diagnostics run: the line numbers of related
  locations and their positions in the editor share one read of the file, instead of reading it
  again for every location. The line numbers now also come from an open document's text rather than
  the file on disk (#1145, #1130).
- `heki check --watch` resumes after a reload fails on a missing Ratchet baseline: the baseline path
  joins the watched files, so creating the file reloads and the next report comes without touching
  `heki.toml` (#1066, #1057).
- The fix that removes an unused suppression comment on a line of its own no longer joins two lines
  of a program. When the line before ends with a `\` continuation, the comment is removed and its
  line break kept, so the next line does not become part of the statement (which could change what
  the program computes). Lines 1 and 2 keep their break too, so an encoding declaration on line 3
  does not move into them. `heki check --fix` and the language server's quick fix share the change
  (#1106, #1096).
- `--touched` counts the `pyproject.toml` of a workspace member (`[tool.uv.workspace]`, Hatch, PDM)
  as a change that can move any report, as the root configuration is: adding or editing it shows
  every report of the project, where it showed none (#1105, #1099).
- `--touched` counts an ignore file (`.hekiignore`, `.gitignore`, `.ignore`, at any directory level)
  as a change that can move any report: removing an exclusion shows the reports of the file it
  includes, where it showed none. The pre-commit hook passes these files too, so a commit that
  stages only one runs the hook, and the CI examples in the documentation name them in their `git
  diff` pathspecs (#1105, #1126).
- A Ratchet baseline now holds a site whose report moves between an unresolved code and its resolved
  code in the same function, in both directions. The four pairs are `MUT207` and `MUT204`, `MUT206`
  and `MUT203`, `MUT205` and `MUT201`, and `IMP202` and `IMP201`. A release that resolves a call or
  a read, or one that stops resolving it, no longer turns a baselined site into a new report. The
  entries of such a pair share their count, so a second site of either code still counts as a
  regression (#1047, #975).
- `heki clean` no longer deletes folders by their name. It removed every folder named `.heki_cache`
  below the working directory, user files in it included, and kept a cache folder set with
  `cache-dir`. It now removes only the cache folder `heki check` uses from the same directory
  (`--cache-dir`, `HEKI_CACHE_DIR`, `cache-dir` of the configuration or of `--config`, else
  `.heki_cache` in the project root), and only when heki made it: in it, the results heki wrote,
  then the folder once nothing else is left. Any other file in it stays and is named, and a folder
  heki did not make (one that existed before `cache-dir` named it) is reported and left as it is.
  The `CACHEDIR.TAG` heki writes now names heki; caches made by 0.14.2 are still recognized (#1142,
  #1125).
- `heki init --dry-run` now prints the baseline file as a diff too, next to the configuration.
  Applying the preview with `git apply` gave a project where `heki check` exited 2, because the
  configuration named a baseline the preview left out (#1140, #1132).
- `heki check --diff` (and `heki init --dry-run`, `heki recommend --diff`) writes a file name that
  is not valid UTF-8 in the patch header as `git diff` does, quoted with octal escapes
  (`"a/f\377\376.py"`), instead of with U+FFFD replacement characters. `git apply` edits that file
  and no other (#1143, #1133).
- `heki inspect` lists the `readonly-returns` contract of a `MUT202` report. It listed no contract
  for it, because its table of rules and contracts lacked `MUT202` (#1065, #1059).
- `cls = factory or Base; cls().method()` no longer gives an exact report through `Base.method`
  while the project rebinds the name `Base` elsewhere. The join of a class object with a read of its
  name now takes the read as the class only while the name holds its definition, so the call of
  `cls()` is no longer taken for an instance of the first definition (#1088, #690).
- A store under a name heki cannot read on a project class (`setattr(Stream, name, value)` at module
  level, in a function, or through `cls`) is now kept per class, so `Stream.objects.count()` in a
  loop is no longer an exact `EFF103` claim (#1076, #685).
- A `__new__`, `__iter__` or hook stored on a class from a test module no longer changes what
  `MUT201` and the library-view questions say about production code (#1076, #970).
- `EFF103` finds the subclasses of a catalog class through a project module that re-exports it
  (`from lib.models import Base` in `app/bridge.py`, then a class deriving from `app.bridge.Base`).
  The subclass was indexed under another name than the catalog's, so a method it binds was not seen
  and the catalog's method stayed an exact claim (#1123, #691).
- `EFF109` now treats `Lock.acquire(timeout=-1)`, `acquire(True, -1)` and `acquire(blocking=True,
  timeout=-1)` as the unbounded wait they are, the same as `acquire()`. The arguments are normalized
  against the documented signature `acquire(blocking=True, timeout=-1)` first. `blocking=False`, a
  timeout of zero or more, and an argument that is not a literal stay unreported (#1121, #1115).
- `EFF101` no longer reports a request through an `httpx.Client` built with a `WSGITransport`,
  `ASGITransport` or `MockTransport` as a network wait; one built with another transport or with
  `mounts` gets heuristic reports only. A client built without a transport, or with
  `httpx.HTTPTransport`, is reported as before (#1124, #1110).
- `EFF101` no longer reports `socket.getaddrinfo` with `None` as the host (no resolver is asked) or
  `Popen.communicate` with a zero timeout (it polls the pipes and the child once and returns or
  raises `TimeoutExpired`). Other forms are unchanged (#1138, #1128, #1129).
- `MUT119` no longer reports a change of a `copy.deepcopy` result as exact when an item of the
  copied value may keep the copy (its `__deepcopy__` finds the copy in the memo): such a report is
  heuristic now, and a plain run leaves it out. A copy of a value whose class may be a project
  subclass that keeps the rebuilt object in `__new__` or `__setstate__` is heuristic too (#1141,
  #1127).

## [0.14.2] - 2026-12-01

### Breaking changes

- Contracts follow the special methods an operation runs, with one lookup on the class of an
  instance of a project class. These are truth tests and `bool(x)` (`__bool__`, else `__len__`),
  `len(x)`, `in` (`__contains__` when the class defines it), comparisons (the left operand's
  method, and `__eq__` for `!=` when the class has no `__ne__`), subscripts (`__getitem__`,
  `__setitem__`, `__delitem__`), and `with` (`__enter__`, `__exit__`). `write-owners`,
  `read-owners`, `call-owners`, `invalidation`, and effect boundaries now see what such a method
  reads, writes, and calls as the operation's function does, so `bool(parser.resolver)` in a
  boundary scope reports the read its `__len__` makes. A value stored on the instance, a class
  object, a value of unknown class, iteration, reflected methods, operators, f-strings, and
  `async with` change nothing. Projects that declare none of these contracts are not affected
  (#991, #988).
- A method that such an operation runs only inside the allowed writers of a `write-owners`
  contract is allowed too. A class's own `__setitem__` that only `c[k] = v` in an allowed writer
  runs no longer reports the write it makes (#991, #988).
- A contract read `x.name` through a value of several classes (a union, a protocol, a
  `lambda-parameters` pattern) is now a read of only the classes that may have `name`. A class may
  have it when the class, a base, or a subclass declares it or the code stores it, and a class may
  have any name when heki cannot list its names (`__getattr__`, `__getattribute__`, a store under
  a computed name, `__slots__`, a metaclass, a base outside the project). Reports that named a
  class without the attribute go away, and a read no class can have is judged as one on an object
  of unknown class (#994, #989).
- A `__setstate__` that restores the namespace from its state (`self.__dict__.update(state)`) no
  longer lets its class have any member in contracts, so glob targets of the class stop matching
  every name read on objects of unknown class (#994, #989).
- `IMP301` (development dependency at import time) now judges the same base modules as `IMP302`,
  the top-level packages and the modules script entry points name. A package module that no base
  module loads, such as a helper for users' tests, a type checker or documentation plugin, or an
  integration the user imports, is no longer reported. Its message now ends as the message of
  `IMP302` does, with "`import pkg` needs it". When several distributions may provide the module,
  both rules now say "needs one of them" instead of "needs them" (#964).
- `IMP301` and `IMP302` no longer treat plugin entry points (`[project.entry-points.<group>]`) as
  base modules, since the program that defines the group loads them with what it installs. A
  top-level module that only plugin entry points name is no base module either, unless the project
  is named like it (#964).
- `IMP301` and `IMP302` give no report for an import whose missing module reaches an
  `except ImportError` or `except ModuleNotFoundError` clause that raises it again or raises an
  error of its own (an install hint), around the import or around an import leading to it.
  `IMP104` and the other import rules are unchanged (#964).
- A baseline heki writes anew is version 5, with one inline table per entry and the keys that hold
  their default (`count = 1`, `heuristic = 0`) left out, so a rise or a fall of one site changes
  one line. heki 0.14.1 and earlier cannot read version 5. Baselines of versions 1 to 4 are still
  read, and `--update-baseline` keeps writing the version of the file it updates (#1015, #1005).

### Added

- `heki check` keeps what its analysis found in a cache, as Ruff does. The cache is on by default
  and lives in `.heki_cache` in the project root, and a cache folder heki creates holds its own
  `.gitignore`. A run over unchanged files, configuration, and heki prints the stored result
  without analyzing again, byte for byte what the analysis prints, and the baseline, `--touched`,
  and the output options act on it. `-n` / `--no-cache` or `HEKI_NO_CACHE=true` turns the cache
  off for a run, `cache-dir` in `[tool.heki]`, `--cache-dir`, or `HEKI_CACHE_DIR` moves it, and
  `heki clean` removes the `.heki_cache` folders below the current directory (#1016, #979).

### Changed

- `IMP102` lists the premises of its claim (Chain, Not loaded before, No ImportError handler, Not
  a submodule, Not bound yet, Not bound elsewhere, Nothing else loads the cycle, Installed names,
  No dynamic loading) and decides which reports keep them all, which is a failure whose modules are
  all package code, in a package none of whose code (or code of a project module it may import)
  changes `sys.modules` or a package's `__path__`, calls `importlib`'s loaders, `runpy` or
  `pkgutil`'s importers, or replaces an object's `__class__`. Other reports record "Installed
  names" or "No dynamic loading" as open. The rule stays opt-in and heuristic until a review of its
  reports certifies the claim. The premise "No handler" of the rule page is now named "No
  ImportError handler" (#963, #1000).
- `heki check` without `--touched` ends a run that met files with a syntax error, or with bytes
  that are not text in their encoding, with one line on stderr that counts them and says to run
  `heki init` to exclude them in a project without a configuration, or to add them to
  `extend-exclude`. The reports of the other files and the summary are printed as before, the exit
  code stays 2, and the JSON output on stdout is unchanged (#1014, #981).
- `heki init` also writes the files that cannot be decoded into `extend-exclude`, as it does for
  files that do not parse. A file that cannot be read for another reason stays reported (#1014,
  #981).
- `heki check --fix` analyzes the project once when there is nothing to fix. It used to analyze it
  twice and report the second result. Output and exit code are unchanged, and a run that applies
  fixes still analyzes the fixed files again before it reports (#1027, #1022).
- `heki check` runs the rules over the whole project, among them the contract rules (`MUT201`,
  `MUT203`, `MUT204`, `MUT208`, `IMP201`, `EFF201`), in parallel instead of one after another, and
  `MUT203` looks up the read targets of a read's class instead of trying each. Reports are
  unchanged. Peak memory grows, as the rules hold their state at the same time (#987, #978).
- `heki check` with contracts and `heki recommend` take less time on projects whose contracts list
  many targets. The member names an access of an unknown class is compared with are each kept
  once, the protocol test of a typed read runs before its attribute pattern, and the classes a
  class part of a target names are found once per class. Reports are unchanged (#985, #978).
- `heki recommend` makes the project's declarations once and reuses them for its discovery run and
  its contract, pattern, and verification trials, and the annotation trial keeps each file's
  summary instead of making it again for every analysis. The structural declarations of the
  modules are made in parallel, which `heki check` gains from too. Reports are unchanged (#986,
  #978).
- The annotation trial of `heki recommend` completes the declarations of the files it analyzes
  side by side, without recording what the completion reads (the recording made every thread wait
  on one lock), and starts with its largest files. Reports are unchanged (#998, #978).
- `heki check --watch` and the language server judge the read, write, and call owner contracts
  (`MUT203`, `MUT204`, `MUT205`, `MUT207`) once for each state of the project instead of once in
  every file check, and parse the `write-owners` and `effect-boundaries` contracts once per state
  as well. After an edit they check again the files whose reports from these rules changed, and
  every file only when the parsed contracts differ from the ones before, as when an edit adds a
  subclass of a target class or hands on a function as a value. Reports are unchanged (#995, #996,
  #999, #993).
- `heki check --watch` and the language server resolve the import targets of the project once per
  state for the import graph rules (`IMP101`, `IMP102`, `IMP301`, `IMP302`), so an edit that
  changes the declarations of a module no longer checks every file again. It checks again the
  files whose own analysis resolves a name in that module. Reports are unchanged (#999, #993).
- `heki check --watch` and the language server check the files of the first report side by side
  and take the results in path order. Reports are unchanged (#1003, #993).
- The language server answers a code-action request by converting only the diagnostics that touch
  the requested range, with one line index per request, and reads related files outside the state
  lock. A request for a range with no diagnostic no longer costs time proportional to the number
  of diagnostics in the document (#1029, #1023).
- The times of these changes were measured on one project of 436 source files with about 470
  contract targets, each change against the code before it. `heki check` with contracts went from
  19.5 s to 11.9 s with #985, and from 13 s to 8 s with #987 on a MacBook Pro M2 Pro, where its
  peak memory grew by about 200 MB. `heki check` with the default rules went from 3.8 s to 2.3 s
  with #986 on a Linux host. `heki recommend` with the configuration went from 96 s to 57 s with
  #985, from 98.5 s to 87.9 s with #986 on the Linux host, and from 43.6 s to 29.4 s with #998 on
  the MacBook Pro, where `heki recommend` without a configuration went from 25.5 s to 13.0 s and
  the peak memory of `heki recommend` from 2.1 GB to 1.1 GB. With contracts, a file check of
  `--watch` and the language server took about 4.2 s before #995, about 1.3 s after it, and about
  0.1 s after #996, and their first report went from about 36 s to about 7 s with #1003 on the
  MacBook Pro.
- On the corpus of 378 projects, the default output of 0.14.2 holds the same 480 reports in the
  same 82 projects as 0.14.1. None is added, removed or changed. With every rule selected, the
  output holds the same 19,771 reports, 2,582 exact and 17,189 heuristic, and none is added,
  removed or changed. The corpus has no contracts, so the contract changes above show only on
  projects that declare them, and the import rule changes (#963, #964) leave its output as it was.
  On a project of 436 source files with contracts and a baseline, `heki check` with its
  contracts, and with every rule selected with and without `--heuristic`, prints the same output
  as 0.14.1.

### Fixed

- `heki check --touched` treats a summary snapshot given with `--snapshot` as a file that selects
  every report, as it already did for the default `.heki-summary-snapshot.json`. A gate that
  touched a snapshot under its own name used to drop the regressions that snapshot reports (#1025,
  #1019).
- The language server diagnoses again once a broken Ratchet baseline is repaired. A baseline that
  fails to load (for example a TOML syntax error) stops the analysis, and saving the fixed file now
  reloads the workspace, also when the server started with the broken baseline (#1030, #1020).
- A `coding:` in the body of a file whose lines end with CR alone is no longer read as an encoding
  declaration. heki looks for the declaration only on the first two physical lines, whatever the
  line ends (#1026, #1021).

### Documentation

- The contract tables moved from the configuration page to their own pages under `contracts/`,
  one each for the overview, ownership, effects and paths, imports, and governance. The overview
  starts with the three settings that change reports most and a table of the keys each kind takes.
  Links to the old sections still lead to them (#984).
- The site navigation is grouped into Start, Guides, Reference, and Background (#984).

## [0.14.1] - 2026-12-01

### Breaking changes

- A function a helper hands on to another helper runs on the second helper's paths of its call of the
  parameter, mapped across the hand-on call, as a direct call of the second helper does. `EFF101`
  reports a blocking call reached through `def hand_on(fn): return call(fn)` as exact instead of
  heuristic where the second helper calls the function on every normal return, and reports nothing
  where the call's arguments fail the second helper's test (`maybe_on(fetch, False)`). With
  `--heuristic` the heuristic report goes away there (#950, #851).
- A tuple display handed to a helper that calls an item of its parameter at a constant position
  (`checks[0](node)`, or `first(node)` after `first, second = checks`), or that hands the tuple on as
  itself to a function that does, runs the element at that position there. An effect boundary
  follows it like a function handed by itself. The unresolved-call report of `EFF201` for such a call
  becomes the element's writes and calls, or nothing when the element writes nothing the boundary
  checks (#950, #836).
- `MUT115` no longer reports a change below a copy of a value read from a parameter of a test that
  pytest binds to a function-scoped fixture. Each test gets such a value of its own, so the copy
  shares no state that outlives the test. A fixture with a wider `scope=` (or one heki cannot read,
  unpacked options included), a second fixture of the name with a wider scope, a parameter with no
  project fixture, and a parameter of a fixture (pytest keeps that value for the rest of the test)
  keep the report. What the fixture returns is not read, so a function-scoped fixture that returns a
  global is still taken as a new value. On the corpus of 378 packages this removes 224 heuristic
  `MUT115` reports, all in test functions, none of them true. The default rules are unchanged
  (#948, #879).
- A module named `tests.py` is test code, as Django's test runner and pytest-django projects treat
  it, and so is every file the `python_files` setting of the project's pytest settings names
  (`[tool.pytest.ini_options]` or `[tool.pytest]` in `pyproject.toml`, `pytest.ini`, `.pytest.ini`,
  `tox.ini` `[pytest]`, `setup.cfg` `[tool:pytest]`, and only the file pytest uses), when it is below
  one of the setting's `testpaths` or no `testpaths` are set. The rules that leave test code alone
  (`EFF101`, `EFF105` and `EFF106` under `relax-async-in-tests`, `EFF117`, `EFF118`) no longer report
  in them, `IMP104` counts them as test modules, and `heki recommend` lists them with the test code
  and draws no contract candidates from them. A module whose name only looks similar (`contests.py`,
  `tests_utils.py`) stays production code, and production code calling a helper in `tests.py` keeps
  its reports (#949, #945).
- `IMP104` gives no report for an import under `if __name__ == "__main__":`, which runs only when the
  module runs as a script, never when it is imported (#946, #943).
- A project with a `setup.py` at its root has no development code. heki does not read the script,
  which may ship any file (`packages=find_packages()` ships `tests/`). `IMP104` no longer says the
  installed package lacks such a module, `IMP301` and `IMP302` follow the imports of these modules
  from a package module's load, and `heki inspect --imports` shows them as `open` (#946, #944).
- The import rules say an import of a module body runs "in code that may run while" the module loads
  when it is on a branch or in a class body, instead of "while" it loads (#946, #943).
- `heki init` no longer stops with exit code 2 and no baseline when some files do not parse. It
  writes an `extend-exclude` entry for them in the configuration, writes the baseline of the other
  files, lists the excluded files in its summary, and exits with 0. A run that fails on a file that
  cannot be read or written still exits with 2 (#957, #954).

### Added

- `read-targets`, `read-universe`, and `allow-reads` of an effect boundary can name a name of a
  project module, such as a registry or a `ContextVar` holding run state. `pkg.tables:REGISTRY`
  names one, `pkg.tables:*` names every name of the module, and the dotted `pkg.tables.REGISTRY`
  works when `pkg.tables` is a project module binding it and no class. A scope reading one through
  the module object, an import, or a load in the module's own functions and lambdas is reported
  unless `allow-reads` names it. A dotted entry naming neither a class nor a module's name is still
  an entry that matches nothing (#959, #953).
- `exclude` and `extend-exclude` take `./PATTERN` for a path counted from the project root only, as
  Ruff does, so `./app.py` leaves out the root `app.py` and keeps `pkg/app.py`. A pattern starting
  with `/` is an absolute path and matches no file of the project, as in Ruff. `heki init` writes its
  exclusions in the `./` form (#957, #954).
- `lambda-parameters` on `[[effect-boundaries]]` gives the classes of the parameters of the lambdas
  its lambda scopes select, by position. Each position takes a class or protocol, or a pattern of the
  classes of a module (`pkg.state.*`), and `_` leaves a position as it is. It types the lambdas where
  the callable's annotation gives no class, such as the type variables of a generic class, so their
  reads, calls, and writes are judged instead of reported as unknown (#960, #952).

### Changed

- `IMP104` lists the premises of its claim (Package code, Development code, Module, Runs on load, No
  handler) and decides which reports keep them all, which is an import that importing the package
  module runs on every load. A report in a function, a lazy import, or on a branch records "Runs on
  load" as open. The rule stays opt-in and heuristic until a review of its reports certifies the
  claim (#946).
- A call of a library function that a call target naming the function and a bare `*(...)` target both
  cover is matched by both on every call. Near the limit that bounds the entries of the mappings a
  function unpacks with `**`, the bare target could miss a call the named one matched (#947, #852).
- heki reads the declarations of library stubs (`.pyi` modules) itself and keeps them in a table that
  layers over the embedded one, as the first part of the configured library types. Nothing is read at
  run time yet, so reports are unchanged. The hidden `heki dump-library-types` prints the rows it
  reads (#927).
- The parser is now ruff 0.17.6. Reports are unchanged on the test corpus (#941).
- The coverage job of the CI runs 10 shards instead of 8, with a fresh table of test durations and
  two long editing tests split in two. What is tested is unchanged (#965).
- On the corpus of 378 projects, the default output of 0.14.1 holds the same 480 reports in the same
  82 projects as 0.14.0. None is added, removed or changed, and no exact report became false
  or was lost. With every rule selected, the reports go from 19,996 to 19,771. The 2,582 exact reports
  are unchanged and the heuristic reports go from 17,414 to 17,189. The movement is 224 fewer
  `MUT115` reports (851 to 627, parameters bound to a function-scoped fixture in test code, in 6
  projects), one fewer `IMP104` report (an import of test code outside the package), and the text of
  6 `IMP101` reports, which now says the import is in code that may run while the module loads.
  #950, #957, #959, and #960 change no report on the corpus, so their changes above show only on
  shapes it does not have.

### Fixed

- `allowed-protocols` allows an access through `type(h)` of a value `h` typed with a protocol it names
  that declares the member, as it allows `h.member`. Since 0.14.0 heki took `type(h)` for the class
  implementing the protocol, and judged the access as one of that class (`MUT203`, `MUT204`), or as
  one of unknown class (`MUT206`, `MUT207`) where no project class implements the protocol. A local
  annotated `type[P]` that holds such a class object is allowed too, as the configuration docs say. A
  protocol the key does not name, a member the protocol does not declare, and a value narrowed to the
  class stay reported (#958, #951).
- A lambda scope `MODULE:CALLABLE(PARAM)<lambda>` now selects the lambdas of a call through a
  subscripted class (`PassSpec[Parser, State](...)`) as it does those of `PassSpec(...)`, unless the
  project defines the subscript (a `__class_getitem__` of the class, or a metaclass) (#960, #952).
- The `src` that `heki init` and `heki recommend` propose no longer lists folders of fixture data (a
  folder named `data`, `fixtures`, `testdata`, or `test_data`, or below one) (#957, #954).
- The section that `heki init` writes into `AGENTS.md` and `CLAUDE.md` no longer carries the note
  about one rule's fix after "write a test that keeps the fixed behaviour" (#957, #955).

### Documentation

- Each highlight of the README and the front page starts with a short linked title (#940). The
  comparison table of the README has two parts, what runs with no configuration and what
  `heki.toml` adds (#942), under the heading "Where heki fits", with rows that say more exactly what
  heki adds next to each tool or idea (#971), ordered from Python tools to code review to ideas
  from other languages (#972).
- The example runs on the rule precision and scope pages print what heki prints today, and tests run
  them so they stay current (#968).
- The unused-allowances section says that a spent import walk marks the `allowed-imports` and
  `ignored-imports` entries, and that `exempt-importers` entries are judged by their own probe
  (#947, #876).
- The docs say that `MODULE` of a lambda scope `MODULE:CALLABLE(PARAM)<lambda>` is the module whose
  code holds the lambdas and the calls (#960, #956).

## [0.14.0] - 2026-11-30

### Breaking changes

- The pytest fixture lookup follows more of pytest's own rules, so the parameters of tests and
  fixtures can get a type they did not have, or a different one, and the rules reading them
  (call-owners contracts, `MUT2xx`, `EFF1xx`) report accordingly (#916, #858).
  - A fixture given `name=` registers by that name even when it equals the function's name
    (`from helpers import db as tmp_path` of `@pytest.fixture(name="db") def db()` registers `db`,
    and `tmp_path` stays pytest's own).
  - A parametrize mark applies to the test it decorates, and to the tests of the class it
    decorates and of that class's subclasses. The other tests of the module that request the
    same name get their fixture again. A `pytestmark` or a mark bound to a name first still
    applies to every test of the module.
  - A fixture's parameter is also looked up from each module that registers the fixture by importing
    it, so `client(tmp_path)` defined next to a local `tmp_path` override and imported by a test
    module without the override also gets pytest's builtin `tmp_path`.
  - A `conftest.py` covers the tests below its own directory. In a `src` layout,
    `src/conftest.py` no longer gives its fixtures to the tests below `tests/`. A `conftest.py`
    directly in a source root is the module `src.conftest` (was `conftest`), so the project
    root's `conftest.py` beside it keeps its own fixtures.
  - A plugin loaded only by another module (another test module's `pytest_plugins`, or a plugin
    that another plugin loads) gives its fixture also when pytest has no builtin fixture of that
    name. Before, such a parameter stayed untyped.
  - Of two plugins of one `pytest_plugins` list that define the same fixture, the later one gives
    it, as pytest registers them in list order, when no other list names either. Before, both were
    joined.
  - A fixture bound through a module-level alias in another module (`exported = db`, then
    `from bridge import exported as db`) registers. Before, the name stayed open.
- A `conftest.py` is test code wherever it sits, as it already was under `tests/`. A `conftest.py`
  at the project root or in a package directory not named `tests` used to count as development code,
  so `EFF101`, `EFF105`, `EFF106` (with `relax-async-in-tests`, the default), `EFF117`, `EFF118`,
  and the contract candidates and the lists of `heki recommend` now leave it with the other test
  code. A module whose name only starts with `conftest` (`conftest_utils.py`) is not test code
  (#887, #882).
- Patch calls read their arguments by keyword as by position, so `write-owners` contracts and
  `writes-targets` boundaries report the writes of `mock.patch(target="pkg.api.run")`,
  `mock.patch.object(target=pkg.api, attribute="run", new=f)`,
  `monkeypatch.setattr(pkg.api, name="run", value=f)`, `monkeypatch.setenv(name="K", value="v")`,
  `monkeypatch.delenv(name="K")`, `monkeypatch.setitem(os.environ, name="K", value="v")`, and the
  same keywords of `mocker.patch*` and in decorators (`@mock.patch(target="pkg.api.run")`).
  Before, a call naming its target, name, or key by keyword wrote nothing. A keyword of
  `patch.multiple` that passes a parameter (`target="pkg.api"`) is no longer read as an attribute
  name (#913, #865).
- `patch.dict(d, values)` takes the branches of a subscript store. Given a namespace
  (`client.__dict__`, `vars(client)`, `vars(pkg.api)`, `pkg.api.__dict__`), it writes the names the
  keys of `values` and its keywords give (`MUT201` for a protected `Client.send` or `pkg.api:run`);
  before, it wrote no name. Given a container of unknown class (an unannotated parameter), it is an
  unresolved item write (`MUT205` with `unresolved = "report"`), as `d[k] = v` is. A decorator
  given a namespace (`@mock.patch.dict(vars(pkg.api), {...})`) is an unresolved write (#913, #881).
- A dict display of constant keys gives its keys where a namespace takes names from a mapping, when
  nothing else can add a key to it (it is only iterated, or taken by one call). For example,
  `client.__dict__.update({"send": f})` and `patch.dict(client.__dict__, {"send": f})` write
  `Client.send` (`MUT201` for a protected one), and `for name in {"a": 1}: setattr(obj, name, v)`
  writes `a`. Before, these were writes under names heki cannot read (`MUT205` with
  `unresolved = "report"`). `client.__dict__.update({})` writes no name (an empty display has no
  keys). A copy of a display (`dict({"send": f})`) gives its keys only when nothing changes the
  copy afterwards (`values.clear()`) (#913).
- A `write-owners` target naming a container outside the project without a key (`os.environ`,
  `sys.modules`, `sys.path`) now counts every change of the container in place, as a `Class.attr`
  target counts the changes of the container the attribute holds. This covers a store or deletion
  under a computed key (`os.environ[name] = v`), the container's in-place methods
  (`os.environ.update(...)`, `pop`, `setdefault`, `clear`, `popitem`, `|=`, `sys.path.append(d)`),
  and `mock.patch.dict(os.environ, ...)` given the object itself. Before, only stores and deletions
  under a constant key counted, so these writes now give `MUT201` reports. A keyed target
  (`os.environ["DEBUG"]`) also counts `pop` and `setdefault` with that key (#883).
- `monkeypatch.setenv(name, value)` and `monkeypatch.delenv(name)` are writes of the entry `name` of
  `os.environ`, as `monkeypatch.setitem(os.environ, name, value)` already was, so a `write-owners`
  contract on `os.environ` that does not allow tests reports them (#883).
- `MUT114` and `MUT202` read a returned tuple by position whichever return of the function comes
  first. A function that returns a tuple it builds on one path and an element of it on another
  (`return t` and `return t[i]`) used to lose the tuple's positions when the element's return came
  first, so changes of the cached or protected value at a position were not reported; they are now
  (#907, #868).
- In `MUT114` and `MUT202`, an element of a tuple the function builds, read by an index computed at
  run time (`t[i]`) or by iteration, may be any of its elements, so returning it hands out the
  cached or protected values the tuple holds, and a change of what the function returns is
  reported. What is read below the element (`t[i][0]`) is read of each element, so an item of a
  shallow producer's value is not protected. An item of a slice of the tuple or of a list
  unpacking it (`t[1:][0]`, `[*t][0]`, `_, *rest = t`) is read the same way (#907, #873).
- `MUT114` and `MUT202` read a returned tuple at a negative index (`pair()[-1]`,
  `first, *rest, last = pair()`) from the end of the tuple when the tuples there have one length. A
  negative index used to take an item of the whole value, so a change of a cached or protected
  value at that position was missed, and an index of a tuple display (`(cached(), [])[-1]`) reached
  none of its elements. An index before the start of the tuple, or one counted from the end of
  tuples of different lengths, reads no position (#907, #873).
- The constructor fields of classes a `dataclass_transform` builds are read in three more shapes,
  and left unknown in two. A field specifier called through a module
  (`fields.model_field(default=...)`, `pkg.fields.model_field(...)`) is judged like one called by
  its name, so the transform must list it, its `kw_only=`, `alias=` and `init=` decide the field,
  and a keyword heki does not read leaves the class's constructor unknown. Before, such a class had
  no fields heki could use, so a call of what a field held stayed unresolved. A specifier called
  through a module that is no function of a project module (a method of an object, a class's method)
  is still not read (#910, #874).
- A specifier defined twice (one `def` per branch) whose literal `init` or `kw_only` defaults
  differ leaves the fields it makes unknown where a call omits that keyword; before, one of the
  definitions was read. A `__call__` stored on a class object by any code heki reads
  (`cls.__call__ = hook` in a helper, `setattr(cls, "__call__", hook)`) leaves the classes of every
  metaclass transform unknown, as a `__setattr__` stored there does for attribute writes (#910,
  #874).
- What a function changes follows the object a call hands it, in `heki inspect` (`changes`,
  `purity`) and in the rules built on it (`MUT110`, and the opt-in `MUT108`, `MUT112`, `MUT115`,
  `MUT120`) (#888).
  - a container method called on its class (`list.append(obj, x)`, `dict.update(obj, other)`)
    changes `obj`, not the global `list` or `dict`; a `MUT110` report can now point at such a call;
  - `setattr(obj, name, value)`, `object.__setattr__(obj, name, value)`, `delattr(obj, name)`, and
    `obj.__dict__[name] = value` with a name computed at run time write an attribute of `obj`
    (`obj.*` in `heki inspect`); such a function was called pure before;
  - the dict `**kwargs` binds is new at each call, so `kwargs.pop("key")`, `kwargs["key"] = value`,
    or `kwargs.clear()` no longer count as a change of the caller's argument, while a change of
    a value it holds (`kwargs["items"].append(x)`) still does.
- A receiver a constructor injects runs only the implementations of the class the construction
  passed. When a class's `__init__` stores a parameter as passed (`self.loader = loader`) and no
  other code stores that attribute, a call of one of the class's methods that calls the stored
  object (`self.loader.load(...)`) on an instance whose construction is in view (a module global, a
  local, or an argument built at the call) reaches only what the passed class's implementation
  reaches. `EFF101`, `EFF105` and the other execution-effect rules no longer report an `async def`
  for a subclass's blocking implementation that the construction did not pass
  (`Runner(MemoryLoader(...))` no longer reaches the file I/O of a file-system loader, a
  synchronous client's sleep no longer reaches a service built with the asynchronous client). Where
  the construction is not in view (a parameter), or passes an object of no class heki knows, every
  subclass's implementation may still run, as before. A held attribute typed as a protocol, or one
  a store outside the constructor changes (a dataclass field assigned later), keeps every
  implementation (#902).
- Reading such an attribute on a local or a global holding the construction
  (`env.loader.load(name)` after `env = Runner(FileSystemLoader(...))`) is the class (or the
  function) the construction passed, also when `__init__` does not annotate the parameter, so the
  calls through it are now resolved and reported (`Runner(read_file).run(name)` reaches
  `read_file`) (#902).
- `EFF201` and the other rules that follow calls resolve a local bound to a callable chosen by an
  if-expression, `or`, or an assignment expression (`step = keep if deep else obj.method`,
  `make = frozenset if a else set`). Each value is called, library classes, unbound methods, and
  bound methods included. A call whose values are several library functions
  (`{"a": len, "b": sorted}[key](x)`) is each of them. Reports of such calls as unresolved go away,
  and what the callables do (writes, blocking calls) is reported where it was hidden by the
  unresolved call. A call of one of several callables is never a complete site, so the effects of
  its alternatives are heuristic reports, and a by-name import among them stays a maybe-import
  (#906, #837).
- The parameter of an unannotated lambda takes the class of the items of the iterable `sorted`,
  `min`, `max`, `list.sort` (by `key`), `map`, or `filter` give it and, where no use of
  the lambda passes another value for it (a call without that argument, or a use by `sorted`,
  `min`, `max`, `list.sort`, `filter`, `map`), the class of its default value. A lambda that is
  stored, returned, passed on, or called with the argument keeps its parameter with a default
  unresolved. Reports that read an unannotated lambda parameter now see its class (a write through
  `lambda m: m.fields.clear()` over a typed list is reported) (#906, #843).
- Every parameter of a lambda passed to a parameter of a project callable annotated
  `Callable[[A, B], R]` gets its class from the annotation by position. The callable may be a
  module function of any module, a dataclass or `NamedTuple` field, or an `__init__`, and
  `X | None` and `Optional[X]` count as `X`. Typing more lambda parameters can let the rules that
  read them (`EFF1xx`, `EFF201`, call-owners contracts, `MUT2xx`) see calls and reads through those
  parameters that were open before. A lambda that its function also calls directly, returns, or
  passes where nothing types it, or passes to two parameters annotated with different classes,
  keeps a parameter's class only where every use gives it the same one (#906, #928, #918).
- A module-level table built as `{**OTHER, "k": v}` from a table of the module, or as
  `MappingProxyType(<dict>)`, keeps the rows of what it spreads or wraps, so `TABLE["k"]` gives the
  one row and `TABLE[key]` one of them. A key that a spread table holds used to read the rows
  listed after the spread only. `types.MappingProxyType(mapping)` is typed with the keys and values
  of the mapping, and a `Mapping` annotation on a global keeps the items of the dict stored in it
  (#906, #844).
- In `EFF201`, a write of an object under a name that is a parameter of the function writing
  (`setattr(self, key, v)`, `self.__dict__[key] = v`, `del self.__dict__[key]`,
  `self.__dict__.setdefault(key, v)`) writes the attribute each string constant the calls pass
  names, by position or keyword, also through helpers that hand the name on. On an instance of a
  project class it is a write of that class attribute, judged against `allow-writes` and the write
  targets like any other; on an object of unknown class, a write of that attribute by name. The
  report `writes an attribute named at run time on an object of unknown class` goes away for such
  calls; a call passing a name heki cannot read keeps it (#912, #845).
- A parameter annotated with a `Literal` of strings (`key: Literal["_seen", "_kept"]`, also in a
  union or `Annotated`) names those attributes in every rule that reads write names, as a constant
  would. A module read from `sys.modules` (`sys.modules[name]`, `sys.modules.get(name)`) is a
  `ModuleType`, so a write on it under a constant name or the names of such a parameter writes no
  project class attribute. A store under a name heki cannot read on an object of unknown class may
  rebind any module variable, `sys.modules` included, so where the project has one, modules read
  from `sys.modules` stay of unknown class (#912, #846).
- The `EFF201` report of a write under a name computed at run time on an instance of a project
  class names the class (``on an instance of `pkg.m.Node` ``) instead of saying
  `an object of unknown class`, and writes on different classes are reported apart (#912, #862).
- A store or deletion through a project class object (`Client.send = f`,
  `setattr(Client, "send", f)`, `del Client.send`, `delattr(Client, "send")`, through an import or
  a local) is a write of that class attribute, so `MUT201` reports it outside the write owners of a
  `write-owners` contract naming it, as it reported `mocker.patch.object(Client, "send")`, and
  `EFF201` reports it as a write of the attribute (#912, #845).
- A call through a module variable of the standard library, or on one of the newly typed results
  of the stubs (`sys.stdout.write(...)`, `re.Match.group()`), now resolves, and the bundled stubs
  of nine more libraries do the same for calls into them (see Added). An effect boundary with
  `unresolved = "report"` no longer reports such a call, and a catalog row or a
  `[[tool.heki.ecosystem]]` entry for the declared class's method (`typing.TextIO.write`) now
  applies to it (#891, #899).
- Async functions calling the synchronous curl_cffi or Playwright APIs are now reported by
  `EFF101`, and with `EFF105` selected, zip archives over files, loguru file sinks and rich
  recordings saved to a file are reported. An effect boundary with `unresolved = "report"` no
  longer reports the calls of the new catalog rows (see Added) that the catalog now resolves (#909).
- On the corpus of 378 projects, the default output of 0.14.0 holds 480 reports where 0.13.0
  held 477, in 82 projects, as before. The 3 new ones are exact, one each of `EFF101` (241 -> 242),
  `EFF102` (56 -> 57) and `EFF103` (119 -> 120); none is removed or changes its text, and no exact
  report became false or was lost. With every rule selected, the reports go from 19,805 to
  19,996, with 2,556 -> 2,582 exact (the 3 above, 2 of them heuristic reports of 0.13.0 that
  become exact, and `EFF105` +23) and 17,249 -> 17,414 heuristic. The heuristic movement is
  `EFF101` +66, `EFF102` +62, `EFF103` +16, `OPT112` +12, `EFF114` +4, `EFF105` +2 (20 added, 18
  removed), `EFF106` +1, `MUT112` +1 and `MUT115` +1.

### Added

- Call targets (`call-owners` targets, an effect boundary's `call-targets`) take `<any>.<name>`,
  with or without an argument list. For example, `<any>.split("#")` names every call written as
  `obj.split("#")`, whatever `obj` is (typed, untyped, `Any`, an instance of a project class, a
  module object), matched at the call without resolving the receiver. `*.split` keeps naming project
  definitions whose qualified name ends in `.split`. `<any>` in `read-owners` or `write-owners`
  targets is a configuration error (#924, #917).
- In effect boundaries, a lambda scope `MODULE:CALLABLE(PARAM)<lambda>` names the lambdas of the
  module passed to the parameter `PARAM` of `CALLABLE`, by keyword or position, wherever the call
  is. For example, `scopes = ["pkg.passes:PassSpec(when)<lambda>"]` judges the `when=` gates of a
  table of `PassSpec(...)` calls and not the pass bodies beside them. `CALLABLE` is named as the
  module names it or by its full dotted name (#928, #918).
- A contract key `baseline = "never"` keeps the contract's reports out of a Ratchet baseline, for a
  contract that lists every allowed site in its own allowance lists. `heki check --update-baseline`
  writes no entry for them and says how many it left out; a baseline entry that holds only them is
  a configuration error (exit code 2) naming the entry; their reports are reported whatever the
  baseline holds. The key is also read in the `<kind>-defaults` tables (#922, #919).
- `forbid = ["writes-environment"]` on `[[tool.heki.effect-boundaries]]` (`EFF201`) says the
  scope functions must not change the environment variables of the process, directly or through any
  callee. That covers `os.putenv`, `os.unsetenv`, and a change of an entry of `os.environ` or
  `os.environb` (an item store or `del`, `update`, `pop`, `setdefault`, `clear`, `popitem`, `|=`,
  and the patch calls `monkeypatch.setenv`, `delenv`, `setitem`, `mock.patch.dict`). A copy passed
  to a child process (`env={**os.environ, "K": v}`) and binding another mapping to the name
  (`os.environ = {}`) write nothing. `allowed-callees` allows a callee that may set them (#883).

  ```toml
  [[tool.heki.effect-boundaries]]
  name = "library-sets-no-env"
  scopes = ["app.core.*"]
  forbid = ["writes-environment"]
  ```
- In `write-owners`, `unlisted-attributes = "inventory"` also reports the attributes the body of a
  class a target covers declares (`seed: int = 0`, `seed = 0`, `seed: int`) and the attributes the
  class's own initializers set, which `"report"` leaves out, so a table of every attribute of the
  contract classes can be checked for completeness (`MUT201`, opt-in) (#892, #847).
- `lint.inherited-contract-entries = true` reports a `Class.attr` contract entry where `Class`
  itself declares nothing named `attr` and only a project base class does, with the base
  (`declared on Base`), together with the entries that match nothing (#892, #848).
- In `write-owners`, `allowed-writers-marked-by` (function patterns) and
  `allowed-writers-decorated-by` (decorators) restrict the functions `allowed-writers` may name;
  `heki check` over the whole project reports an entry that names no marked function, with the
  entries that match nothing (#892, #849).
- A module variable of the standard library is an instance of the class its stub declares, so a
  call through it resolves, such as `sys.stdout.write(...)`, `logging.root.getChild(...)`,
  `sys.modules[name].__name__`, and the names `from sys import stderr` binds. A catalog row for
  the variable's own member answers first (`os.environ.copy`), and a project module that stores
  the variable's name (`sys.stdout = Tee()`) keeps it unresolved. The stubs give types only, never
  an effect (#891).
- `X | MaybeNone` in the standard-library stubs is read as `X`, so `re.Match.group()`,
  `subprocess.Popen.returncode` and a few other results are typed (#891).
- The typeshed stubs of `dateutil`, `docutils`, `jsonschema`, `openpyxl`, `pexpect`, `reportlab`,
  `setuptools`, `six` and `tensorflow` are bundled, so calls on what these libraries return resolve
  with no stubs installed, such as `parser.isoparse(text).isoformat()`,
  `six.ensure_str(value).upper()`, `load_workbook(path).copy_worksheet(sheet).title`, and the
  attributes of a value annotated with a library class (`ValidationError.message`). Each library's
  types keep where they come from (distribution, the version range its stubs describe, the typeshed
  revision; new assumption R10). They give types and signatures only, never an effect; a catalog row
  or a `[[tool.heki.ecosystem]]` entry answers first, and a project module of the same name is the
  project's. A project that imports none of these libraries does not decode their rows (#899).
- The class of more builtin values is now known, so calls on them resolve instead of being left as
  calls heki cannot resolve. A method call on a standard-library value takes the overload its
  positional arguments select (`match.group()` and `match.group(1)` give a `str` of a
  `re.Match[str]`, `match.group(1, 2)` a tuple), a library class written with type arguments keeps
  them (`re.Match[str]`, `re.Pattern[bytes]`), an operator on two operands of one builtin class or
  with a `str` on the right gives what the stubs declare (`("A" + s).lower()`,
  `(n + 1).bit_length()`), and an item of a `TypedDict` at a constant key its class declares has
  the key's type (`payload["name"].upper()`). Operands of different classes (`s * 2`, `n + x` with
  a float `x`), an item at an undeclared or computed key, a call unpacking its arguments, and a
  union of library classes (`str | bytes`) stay unknown (#903, #833).
- A method a project class inherits from a standard-library class deriving from a builtin
  container (`OrderedDict`, `defaultdict`, `Counter`) that this class declares itself now resolves
  to the library method (`self.move_to_end(key)` and `cache.popitem()` on
  `class Cache(OrderedDict[str, int])`). Before, it was a call heki could not resolve, which
  `EFF201` reports with `unresolved = "report"`. The change holds only while no class an instance
  may be (the class, the project classes along its MRO, and its project subclasses) overrides a
  member the library class declares or binds a name starting with an underscore (`__missing__`,
  `__setitem__`, `__init__`, a private helper the library calls), because a resolved library method
  has no known effect and must not run project code. Other standard-library bases (`Thread`,
  `JSONEncoder`, `logging.Handler`, `UserDict`, `ast.NodeVisitor`, `deque`), bases from bundled
  third-party stubs, and bases heki cannot read stay unresolved (#920, #835).
- The catalog describes `zipfile.ZipFile`. An archive over a path opens and reads the file
  (`EFF105`), one over an `io.BytesIO` buffer is in memory, and extracting members writes files
  over either; a file object heki cannot type counts as one that may be a file (#909, #911).
- In curl_cffi, `curl_cffi.requests.get(...)` and its siblings and a `Session`'s requests wait on
  the calling thread (`EFF101`); an `AsyncSession`'s requests are coroutines (#909).
- In Playwright, the synchronous API waits for its driver process (`sync_playwright()`,
  `BrowserType.launch`, `Page.goto`, `Locator.click`, ...; `Page.wait_for_timeout` sleeps), and the
  asynchronous API is async-safe. `Page.locator(...)` only builds a locator (#909).
- In anyio, the memory object streams' `send_nowait`, `receive_nowait`, `clone` and `close` do no
  I/O, and `open_process(...)` gives an `anyio.abc.Process`, whose `terminate`, `kill` and
  `send_signal` do not wait (#909).
- loguru and rich are logging, so emitting a record (`logger.info(...)`,
  `logger.bind(...).info(...)`) and printing to a console (`Console.print`, `Console.log`,
  `rich.print`) are excluded as `logging` is. A loguru sink that names a file opens it (`EFF105` for
  `logger.add("out.log")`); a stream (`sys.stderr`), an in-memory buffer, or a `logging` handler
  opens nothing; a sink that is not established as a string or a path object (a parameter, a lambda,
  a function) gives a heuristic report only. `Console.save_html` / `save_text` / `save_svg` write
  their file (#909).
- pydantic's `BaseModel.model_dump(...)` and `model_dump_json(...)` are resolved; they read the
  model into a new value (part of #838; `model_rebuild` stays unresolved) (#909).
- A standard-library module variable passed on as it is has the class its stub annotation declares
  where a catalog row tests an argument's class (`logger.add(sys.stderr)`) (#909).

### Changed

- `type(obj)` of a value a `match` narrows to several classes (`case A() | B():`) or of a value
  typed with a project protocol is now one of the class objects it may be (each class or a project
  subclass of it; for a protocol, the classes implementing it), so `type(obj)(...)` and
  `type(obj).method(...)` resolve instead of being left as calls heki cannot resolve. A class of the
  union without the method adds no target, as in a union of instances. What those calls run (writes,
  effects) is judged by the boundary. A protocol no project class implements still leaves the call
  unresolved. Only the rules that read call targets report differently. These are `EFF201` with
  `unresolved = "report"` (fewer unresolved calls), the call-owner rules, and the async, loop and
  blocking-call rules that follow a call (#893, #839).
- `getattr(obj, "name")` with a constant name on an instance is typed as `obj.name`, and
  `getattr(obj, "name", default)` as either the attribute or the default (the default alone where
  no class the value may be binds the name and no `__getattr__` may supply it), so calls on the
  result (`getattr(model, "_cache", {}).get(key)`) resolve. A name whose read may run code (a
  property, a method, a hook) stays unknown (#893, #841).
- In `heki recommend`, under "What heki cannot see", calls in tests, in examples and documentation
  code (`examples/`, `docs/`, ...), and in vendored code (`_vendor/`, `third_party/`, ...) are
  listed apart, after the project's own code, on one line with the first few; the JSON gives each
  name and group a `code` (`own`, `test`, `sample`, `vendored`). The rows are ranked by calls on an
  event loop first, then the most receivers, then the most calls. Calls in loops and the trial's
  counts no longer rank them, as they pushed in-memory work (building cells, test strategies,
  terminal output) above real gaps. The hypothetical-catalog trial tries the names the project's own
  code calls first (#898).
- The library names table of `heki recommend` has one row per receiver, either a class with the
  methods of it called or a module with the functions of it called (`widgets.Panel (2 names)`); the
  JSON still lists every name (#898).
- The calls heki does not resolve, in `heki recommend`, are one row per function, and functions of
  one file whose calls heki misses for the same reason on the same names are one row
  (`f and 2 more`). A `blocking` column (`reaches_blocking` in the JSON) says whether the function
  reaches a blocking call heki sees (#898).
- Contract candidates, and so the commented keys `heki init` writes, are no longer drawn from
  examples, documentation code, or vendored code, and an `effect-boundaries` candidate no longer
  covers a module each function of which reaches code heki does not see (a facade over a native
  extension, for one) (#898).
- `heki recommend` has a new takeaway, "Types to apply", that names the exact type suggestion
  groups with `heki recommend --focus types --diff | git apply` (#898).
- The `help` of `EFF103` now says to fetch only the keys the code asks for, in batches below the
  driver's bound-variable limit, and to look the rows up in input order, keeping duplicates and
  missing keys, instead of "batch the queries, or load the data once before the loop". The example
  in the rule's page chunks the keys. `heki init` adds two lines to the `AGENTS.md` / `CLAUDE.md`
  section. They say to read a non-empty JSON even at exit code 0, and to write a test that keeps the
  fixed behaviour. Reports, diagnostics, and exit codes are unchanged (#921).
- `heki init` is no longer experimental. Its questions, its options, the files it writes, its exit
  codes, and its refusal to replace a file without `--force` are stable, so a change to one of them
  is listed under "Breaking changes". The keys it proposes follow `heki recommend`, and the Agent
  Skill it installs follows `heki skill`; both stay experimental. The first line it prints is now
  `heki init in .: Enter takes the answer in capitals.` (it said `heki init (experimental)`), and
  the section of the getting started page is `Set up a repository: heki init`, so its link ends in
  `#set-up-a-repository-heki-init`. The error links of the JSON schemas use that anchor (#936).

### Fixed

- A contract target naming a module of a namespace package (`pkg:api` where `pkg` has no
  `__init__.py`) is no longer reported as naming no project module by
  `unmatched-contract-entries`; the package's submodules are the names it holds (#892, #873).

### Documentation

- The coding agents page gains the agent measurements (#929), with Sonnet 5.5 and Haiku 5.5 added
  (#931) and the code change behind each measurement shown (#932). The README and the site's front
  page point at the measurements (#933) and set heki up with `uvx heki init` (#934). The README and
  the site's front page are shorter (393 and 309 lines down to 115 and 85) and lead with a quick
  start (`uvx heki check`, `uvx heki init`) and one example; the parts they dropped moved to the
  guides (the four-file `MUT201` example to the ownership page), and `llms-full.txt` went from
  1.1 MB to 598 KB (#937).

## [0.13.0] - 2026-11-30

### Breaking changes

- A module reached by a constant name is now that module, so calls on it resolve and effect reports
  can appear (#428): `importlib.import_module("m")` (also a relative name with a constant package or
  the module's own `__package__`), `__import__("a.b")` (the package `a`, or `a.b` with a non-empty
  `fromlist` held in a tuple or in a list nothing changes before the call), `sys.modules["m"]`,
  and `getattr(m, "name")` on a module, which gives what `m.name` gives. For example,
  `importlib.import_module("time").sleep(1)` in an `async def` is now `EFF101`, as `time.sleep(1)`
  is. heki takes `sys.modules["m"]` to hold the module `m`, as it
  already took `import_module` to return it.
- `importlib.import_module("m")` or `__import__("m")` under `if TYPE_CHECKING:` never runs, so an
  `import-boundaries` contract counts it only with `type-checking = "report"`, as it counts an
  import statement there, and `reach = "import-time"` no longer counts it (#428).
- With `references = "calls-and-bases"` or `"reads"`, a class statement naming a class outside the
  project among its bases (`class T(unittest.TestCase)`), or, unless `subclasses = false`, a
  project class deriving from one in any module (`class T(Base)` with
  `class Base(unittest.TestCase)`), now subclasses a `call-owners` target (`MUT204`) or an effect
  boundary's `call-targets` entry (`EFF201`) naming that class, as for project class targets. A
  base heki cannot name (a parameter) is not reported, and constructing a project subclass of an
  outside class is unchanged (#727).
- pytest's `pytest.fail.Exception`, `pytest.skip.Exception`, `pytest.xfail.Exception`, and
  `pytest.exit.Exception` are the classes `_pytest.outcomes.Failed`, `Skipped`, `XFailed`, and
  `Exit`: a call or a `raise` of one constructs that class, and a target names it by that name. A
  target spelled `pytest.fail.Exception` no longer matches; name `_pytest.outcomes.Failed` (#739).
- A `raise` of a class constructs it, as Python calls the class with no arguments: `raise Error`,
  `raise errors.Error`, a name bound to the class, a value typed `type[Error]`, and the class a
  `raise ... from Error` names now count as constructions of `Error`, as `raise Error()` does.
  `call-owners` class targets (`MUT204`) and an effect boundary's `call-targets` (`EFF201`) report
  them, for project, builtin, and library classes, and the effects of the class's `__init__` run
  there. With `references = "calls"` such a raise was reported as a hand-on ("hands on"); it is now
  reported as a construction, also without the key; with `references = "reads"`, a class named as
  the cause of `raise ... from` is a construction, not a read. The message of an `assert` is not
  raised, and a raise of an instance or of a value heki ties to no class is unchanged (#739).
- `delattr(obj, "attr")` and `object.__delattr__(obj, "attr")` now delete the attribute, as `del obj.attr` does: an
  existing `write-owners` target reports such a call outside its allowed writers under `MUT201`, a `delattr` on an
  object of unknown class is an unresolved write for `MUT205` and for effect boundaries (`EFF201` with
  `unresolved = "report"`), and `delattr(self, "prop")` invalidates a cached property, so `MUT101` and `MUT111` can
  lose reports after it (#740).
- Patch calls are writes of what they replace (#736): `monkeypatch.setattr` / `delattr` / `setitem` /
  `delitem`, `unittest.mock.patch` / `patch.object` / `patch.dict` / `patch.multiple`, and pytest-mock's
  `mocker.patch*` and `spy`. A `write-owners` contract or an effect boundary's `writes-targets` now
  reports a test that patches a name it guards
  (`monkeypatch.setattr("pkg.api.run", f)`, `@mock.patch("pkg.api.run")` in the function it decorates), and
  `unresolved = "report"` reports a patch heki cannot tie (`MUT205`). Inferred types do not read
  patch calls yet, so production reports that depend on a patched name stay as they were (#861).
- Parameters of pytest tests and fixtures now get the type of the fixture pytest passes them (#735). A
  parameter with no annotation and no default of a test that pytest's default discovery collects, or
  of a `@pytest.fixture` function, reads as if annotated with that fixture's type: its return
  annotation or what its body gives, or what a generator fixture yields. Every rule now sees typed
  receivers in tests: `MUT207` reports on such parameters become typed reports or go away, and new
  reports can appear on calls through them. A baseline with `MUT207` entries in tests re-keys once.
  - The fixture is found as pytest finds it: the test's class, its module, the nearest `conftest.py`
    files up to the project root, the project plugins any `pytest_plugins` of the project loads
    (#854), then pytest's own fixtures (`monkeypatch`, `tmp_path`, `capsys`, `request`, ...) and
    pytest-mock's `mocker` when the project declares pytest-mock. A fixture a module imports
    registers there by the name the module binds it to (`from fixtures import other as db` is `db`),
    or by its own `name=`. A fixture in a `pytest_plugins` module that overrides a built-in fixture
    and requests the original (`def tmp_path(tmp_path) -> Db`) does not type its incoming parameter
    with its own return type: the parameter has the built-in fixture's type, or stays open when
    another plugin may register the name too.
  - Nothing changes where heki cannot tell which fixture pytest passes: a project setting
    `python_files`, `python_classes` or `python_functions` or loading plugins through `addopts`,
    `pytest_generate_tests` (in the test's module, a `conftest.py` above it, or any other module,
    which pytest may load as a plugin), a name a parametrize mark of the module names (also through a
    name another module binds to `parametrize`, imported under any name or read through a class
    body), async tests and fixtures, tests with decorators other than pytest's marks, and every name
    not found before the plugins when a `pytest_plugins` is built at run time (a comprehension,
    `.append`, `+=`, a call, a store in a function, an import) or names a module outside the project
    other than pytest's own plugins such as `pytester` (#854).
- A call through a `functools.partial` object that heki reads from a table, a module global, or a
  class attribute now passes the keywords the object holds, as the call written out does, so reports
  can appear or go (#569):
  - a library function held with constant keywords (`partial(socket.getaddrinfo,
    flags=socket.AI_NUMERICHOST)`, `flags=0`) resolves, and the catalog chooses its case by them; one
    holding a value heki does not know stays unresolved;
  - a project class without an `__init__` of its own (a dataclass) held with keywords is constructed,
    so the object the call returns is new;
  - a project function gets the held values for its parameters instead of their defaults: a
    `fresh-objects = "allow"` judgement, a wait the default selects (`EFF101`), and the constants
    `call-owners` argument lists match follow the held value. This also holds for a module global
    called by its name (`KEEP(node)` with `KEEP = partial(copy_kept, register=False)`), which used to
    pass the defaults.
- A function handed to a project helper that calls it now runs on the helper's paths of that call
  (#754). A call whose arguments fail the helper's test around its call of the function gives no
  report there (`maybe(fetch, False)` with `def maybe(fn, enabled): if enabled: return fn()`), and a
  helper calling the function on every normal return gives the exact report the direct call gives
  (`call(fetch)` with `def call(fn): return fn()` in an `async def` is an exact `EFF101`). This
  holds for the helper's own calls of its parameter that can be no other value; a helper that may
  replace the function first (`if not enabled: fn = noop`) or hands it on to another helper keeps
  the heuristic report.
- A function handed to a helper, and a function returning what a call returns of its parameter,
  read the arguments of the call as Python binds them, as the private-class join does (#777): a
  positional argument past the callee's positional parameters (it goes to `*args`, or the call
  raises) no longer binds a keyword-only parameter, and a call binding one parameter by position
  and by keyword (it raises `TypeError`) binds it to neither. A report through such a call (a write,
  a blocking call) goes away, or an effect boundary reports the call of the parameter unresolved.
- A class a metaclass carrying `dataclass_transform` builds gets constructor fields (#756): a field
  holds what the class's constructions pass, as for a class a decorator or a base carrying the
  transform builds, while no class along the metaclass's MRO defines `__call__` or is outside the
  project and the class statement unpacks no keywords. Calls through such a field that were
  unresolved now resolve: a write or a blocking call they make is reported, and an effect boundary
  no longer reports them unresolved.

  A field of a transform-built class bound to a field specifier the transform's `field_specifiers`
  lists is a field when the call passes only `default`, `default_factory`, `factory`, `init`,
  `kw_only` and `alias` (#756): `alias` is the keyword the constructor takes for it, and
  `kw_only` wins over the class's setting; an `init` or `kw_only` the call omits is the literal
  default of the specifier's parameter of that name. `converter`, any other keyword, `init=False`
  (passed, or the specifier's default), a specifier the transform does not list, an overloaded
  specifier, and one outside the project other than `dataclasses.field` still leave the class
  without fields, as does `init=False` in the class statement. Calls through such fields resolve
  as above.
- `dataclasses.replace(x, ...)` and `copy.replace(x, ...)` count as constructions of the class of
  `x` for a `call-owners` class target (#765), as `copy.copy` and `copy.deepcopy` do: `MUT204`
  reports them outside the call owners, and an argument target reads the changes as keywords.
  `dataclasses.replace` counts for a stdlib dataclass; `copy.replace` for a dataclass or a
  `NamedTuple` whose class defines no `__replace__` of its own.
- A field of a frozen dataclass no longer holds what its construction passed
  once some module stores it through `object.__setattr__` or the instance's namespace
  (`vars(obj)["run"] = f`) on a receiver heki cannot type, or on a receiver of the class in
  another module (#765). Calls through such a field that resolved to the constructed value are
  now unresolved. A plain store or `setattr`, which raise on such an instance, change nothing,
  and no store changes a `NamedTuple`'s field, which refuses every store.
- An attribute of a private class no longer holds what the constructions in view pass once the
  project hands the class object on (#765): passes it to a function (`build(_Store, hook)`,
  `map(_Store, items)`, `functools.partial(_Store)`), stores or returns it, holds it in a display
  or a parameter default, returns `cls` from a class method, registers the class from a base's
  `__init_subclass__`, applies a decorator other than `dataclass`, `total_ordering`, `unique`,
  `final` or a project `dataclass_transform` to it, or does the same with `type(obj)`. Code it is
  handed to may construct it with other arguments, so calls through such an attribute that
  resolved are now unresolved. Calling the class, reading its attributes, `isinstance`,
  `issubclass`, `super`, comparisons, subclassing and annotations change nothing.
- The items of a project class deriving from a container class with arguments
  (`class Entries(dict[str, set[str]])`) are no longer typed by the base's arguments where the code
  can hand out other objects, so a call on such an item can be reported unresolved under
  `unresolved = "report"` where it resolved (#775):
  - `get`, `pop` or `setdefault` with a default that `*` unpacking may pass (`table.get(*arguments)`,
    `table.get(key, *rest)`) may return that default, which heki does not type; this also holds on a
    plain `dict[str, set[str]]`;
  - a store through a receiver that may be any class object binds `__getitem__`, `__missing__`,
    `__iter__` or the method called on the class, as one naming the class does: a class decorator or
    an `__init_subclass__` doing `cls.__missing__ = missing` or `setattr(cls, "__missing__", missing)`,
    anywhere in the project.
- A call through an attribute of a private class, whose value is a parameter of the method or
  function that stores it, reads what more calls pass there (#779):
  - a call through a module alias of a private function (`_create = _make`, also imported into
    another module or called on its module, `defs._create(fn)`) and through a name a module binds
    to different functions on different paths passes its arguments to each of them, so a write or
    a blocking call they hand on is reported where nothing was;
  - `super().put(fn)` passes `fn` to the method the MRO of the instance's class finds after the
    class it is written in, also another base of a diamond (`class _Diamond(_Left, _Right)`), and
    no longer to a subclass's override;
  - a method called on the class object (`_Base.put(base, fn)`) passes `fn` to that class's method
    only, no longer to a subclass's override, so a report from such an override can go away;
  - `None` passed to the constructor or to a storing method, or as one input of a choice
    (`self.run = require if enabled else None`), adds nothing, as a store of `None` does, so a call
    through the attribute is followed where it was reported unresolved.

  A call through such an attribute is reported unresolved where a call heki does not see may pass
  the parameter another value (#779): the function's name has definitions on different paths that
  take other parameters; a public name of a public module binds the function
  (`from ._defs import _make as make`, `make = _make`), which code outside the project may call; a
  private method (`def __wire`) may be called by its mangled name (`obj._Store__wire(...)`) through
  a receiver of unknown class; `getattr` gets the object and the name from a `*` unpacking
  (`getattr(*pair)`), or a callee that may be `getattr` gets a method
  (`get = getattr if flag else _lookup`); or `super().put(fn)` runs on a subclass whose base is
  the class only as a type checker reads it (an `if TYPE_CHECKING:` import a module
  `__getattr__` serves), so its MRO at run time is unknown. Reports it gave there before (a
  write, a blocking call) become unresolved calls.

  Which attribute becomes unknown when the walk over these parameters runs out of budget no longer
  depends on the order the language server loaded the modules in (#779).
- The private-class join reads a class as private only while no public name of a public module
  binds it (#780): a class of a private module that a public module re-exports (`from ._core import
  Store`, `from ._core import *`), and a private class bound to a public name (`from ._defs import
  _Store as Store`, `Store = _Store`), may be constructed by code outside the project, so an
  attribute of such a class no longer holds only what the project's constructions pass. The same
  holds for the methods along its MRO whose parameters the join reads, and for the methods a public
  subclass of a private class inherits. A call through such an attribute that resolved before
  turns unresolved: its report (a write, a blocking call) goes away, or an effect boundary reports
  it unresolved.

  A public function of a private module that a public module re-exports by a star import is called
  with anything, as one re-exported by name already was (#780).
- `EFF201` (effect boundaries) now follows a function handed to a worker: `pool.submit(f, x)`,
  `executor.map(f, xs)`, `asyncio.to_thread(f)`, `loop.run_in_executor(None, f)`, and a function
  `@sync_to_async` decorates are searched like calls of `f`, so what `f` writes, changes, reads,
  and calls is reported where the boundary forbids it. A blocking call in `f` (a sleep, a
  blocking library call) is not a blocking effect of the scope: it makes the worker's thread
  wait, not the scope's, as before. A process pool's function works on copies, so its writes and
  argument changes are not reported; its reads and calls are. `asyncio.to_thread(f)`, the
  `run_sync` APIs, and a function `@sync_to_async` decorates start the worker only once the
  coroutine they return runs: a scope that only builds or returns it does not get what `f`
  does; one that awaits it, gathers it, or makes it a task does (#748).
- With `unresolved = "report"`, a function handed to a worker or a builtin (`map(f, xs)`,
  `xs.sort(key=f)`) that heki resolves to no function is reported as a call the boundary cannot
  judge, and `heki recommend` counts it among the unresolved calls (one run on a worker is not
  counted as holding up an event loop) (#748).
- Targets naming the items of a class deriving from a builtin `dict`, `list`, or `set`
  (`Imports[*]`, `Imports["key"]`, in `write-owners` and effect boundaries) now see the in-place
  operators the class inherits (#745): `imports |= other`, `names += more`, and `-=`, `&=`, `^=`
  on a set are writes of the items, as `imports.update(other)` is, also when the result is
  stored back (`model.imports |= other`) and for a base written as `typing.Dict[...]`. A class
  that defines the in-place method itself runs it, and its body's writes are judged there.
- With `unresolved = "report"`, an item stored or deleted with the subscript syntax on an object
  of unknown class (`box["k"] = v`, `del box["k"]`, `box["k"] += v`, also
  `holder.imports["k"] = v` on an unannotated `holder`) is reported as one that may write an
  items target: `MUT205`, and an effect boundary's `unresolved-writes:[*]`. A caller that hands
  the object as an instance of a known class gets the `MUT201` report at the call instead, as for
  attributes. A method named like a container's on such an object (`box.update(x)`,
  `box["k"].add(v)`, `session.add(obj)`) is not counted (#745).
- `write-owners` contracts and effect boundaries whose targets name a container attribute
  (`Class.attr`, `Class.attr["key"]`) or the items of a project class (`Class[*]`,
  `Class["key"]`) now see more writes, so new reports can appear (`MUT201`, `MUT203`, `EFF201`);
  none goes away:
  - a change of an item a loop takes from a sequence: a `list` or `tuple` attribute, an instance of
    a project class deriving from `list`, a slice or a copy of one (`list(...)`, `tuple(...)`,
    `.copy()`), and `enumerate`, `reversed`, or `sorted` over it, also in a comprehension
    (`for row in table.rows: row["n"] = 0`). A loop over a mapping still takes its keys, which are
    no items (#750);
  - a change of an item read under an `isinstance` test of the value
    (`if isinstance(x, Imports): x["typing"].add(v)`), which was missed when the end of the
    function was not under the test (#762);
  - a helper handed an instance or a container that stores or removes the item of a constant key
    (`target["typing"] = v` in `fill(target)`) writes that entry at the call, so a
    `Class["typing"]` or `Class.attr["typing"]` target reports `fill(imports)` (#762).
- `MUT114` and `MUT202` follow a function's returned tuple by position. A caller that unpacks the
  result (`up, (down, _) = bundle(k)`) or reads a constant index (`bundle(k)[1][0]`) gets the
  value the function puts at that position, so reports can go away or appear:
  - a value copied at one position (`return up, dict(**down)`) is no longer reported because
    another `return` of the function hands out a cached value (`return up`); the report of a
    shared value names the call that returned it at that position;
  - a cached or declared read-only value at a position of a returned tuple is now reported when
    the caller changes it, also when every `return` of the function is a tuple
    (`return up, (down, None)`), which was not followed before.
  Iteration, slices, `*` unpacking and computed indices read the whole value as before (#853).
- `dict(**x)` is a shallow copy of `x` for `MUT202`, `MUT114` and the other rules reading copies,
  as `dict(x)` is: changing the copy's own items is no change of `x`, changing a value it holds
  still is. A `dict` the module defines itself is not the builtin (#853).
- A call target with an argument list now binds a library function's positional arguments to
  the parameters typeshed's stubs declare (#791): `*(sep="#")` now also matches `text.split("#")`,
  and a target naming a function outside the project with an argument list
  (`os.getenv(key="HOME")`), which matched nothing before, matches its calls. A library call
  passing one parameter both by position and by keyword (`text.split("#", sep="#")`, which
  raises `TypeError`) passes no constant.
- An argument list entry with an integer (`*(stacklevel=3)`) now also matches an integer
  expression the code fixes, such as `LEVEL + 1` with a module constant `LEVEL = 2` (#793). A
  module constant another module rebinds (`settings.LEVEL = 1`) fixes no expression.
- A `read-owners` target naming an attribute of `pytest.mark` (or a glob matching one, such as `pytest.mark.*`) now
  also reports a decorator or expression calling it (`@pytest.mark.skip(reason="x")`) outside its allowed readers under
  `MUT203` (#792).
- `MUT114` reads a function that fills a container it keeps, and returns what the container holds
  for the same key, as a cache, as it reads a `functools` cache (#711). The function returns, on
  some path, what a container that outlives the call (an attribute of the receiver or of a module
  global, or a module global) holds under a key derived from its arguments, and stores a value
  computed from them under the same key on another path: `if k in c: return c[k]` then
  `c[k] = v; return v`, `setdefault`, and `.get(k)` then a fill. A change of what such a function
  returns is now reported, as for a `functools` cache. The report is exact only when every return
  hands out the object the memo keeps under one key, the container is named as a cache or a memo,
  and the return annotation names the kind; the others are heuristic. A copy on every such return,
  a key not derived from the arguments, and a store of a new object built from none of the
  arguments (a registry) are no memo. A name written in capitals (`_CACHE`, `HTTPCache`) is a memo
  name.
- A function that returns a `readonly-returns` producer's value on some paths and a cached value
  (an `@lru_cache` function's result, or a memo it fills itself) on others hands out both, so a
  change of what it returns is reported under `MUT202` and under `MUT114`. Two exits that put such
  values at the same place (the returned value, or one position of a returned tuple) do not hide one
  rule's report behind the other's (#868).
- On the corpus of 378 projects, the default output of 0.13.0 holds 477 reports where 0.12.0 held
  475, in 82 projects, as before. The 2 new ones are exact `EFF102` reports (54 -> 56); none is
  removed or changes its text, and no exact report became false or was lost. With every rule
  selected, the reports go from 19,850 to 19,805: 2,554 -> 2,556 exact (the 2 `EFF102` above, both
  heuristic reports of 0.12.0 that become exact) and 17,296 -> 17,249 heuristic. The heuristic
  movement is `MUT114` +65, `MUT115` -111 (6 added, 117 removed), `EFF105` +3, `MUT112` +2,
  `EFF114` -1, and `EFF102` -5 (2 of them now exact). The `MUT115` reports that fixture typing
  removed were false in a hand-read sample; the 6 it adds are false too, from one cause (#879).

### Added

- `module-reads = "report"` on `[[tool.heki.import-boundaries]]` counts a module an importer
  reaches by value as an import of it (#733): a submodule read through its package
  (`pkg._impl.helper()`, `register(pkg._impl)`), `getattr(pkg, "_impl")`,
  and `sys.modules["pkg._impl"]` (`importlib.import_module("pkg._impl")` stays the import it
  was). The report's target is the module, so an import and a read of the same module in one function
  share one baseline entry. A read keeps the timing an import in its place has: under
  `if TYPE_CHECKING:` it counts only with `type-checking = "report"`, and `reach = "import-time"`
  counts only the reads of the module body.
- `exempt-decorators` on a `write-owners`, `read-owners`, `call-owners`, `effect-boundaries`,
  `import-boundaries`, or `invalidation` contract, or its defaults table, names decorators that
  exempt the functions they mark when they state a reason:
  `exempt-decorators = [{ name = "pytest.mark.allow_fail", reasons = "required" }]` lets
  `@pytest.mark.allow_fail("why")` exempt a test (#728). A function carries the decorator when
  pytest applies the marker to it: on the function, on a class around it, or through a class or
  module `pytestmark` the body ends with (one assigned under a condition exempts nothing); a
  helper that only runs inside exempt functions is allowed. For an effect boundary a decorated
  function is an allowed callee (a decorated scope function is not searched), for an import
  boundary the imports in its body are accepted, and for an invalidation contract it is an
  exempt writer. The decorator is resolved through imports and aliases (`mark = pytest.mark`);
  one heki cannot resolve, or a mark on one case (`pytest.param(..., marks=...)`), exempts
  nothing. A listed decorator without a reason exempts nothing and is reported as
  `exemption-without-reason`, which a suppression comment cannot hide and a baseline can record;
  `reasons = "optional"` lets the bare decorator exempt. `unused-allowances` reports an entry
  that exempted no access.
- `heki check --report-suppressed` also lists the reports a decorator hid (#728), with
  `directive.kind = "decorator"` (a new value of the `report-suppressed-1` schema), and with
  `lint.report-unused-suppressions` a run over the whole project reports each exempting
  decorator that hid no report, and fails. Both come from a second analysis with every
  `exempt-decorators` emptied, made only when a contract lists one. `heki inspect` shows the role
  `exempt-by-decorator`.
- `unused-allowances = "warning"` or `"error"` on a `write-owners`, `read-owners`, or `call-owners`
  contract, or its defaults table, makes `heki check` report each entry of `allowed-writers`,
  `allowed-readers`, `allowed-callers`, `exempt-methods`, and `allowed-protocols` that allowed no access
  of the contract's targets, with its place, group, and reason; `"error"` fails the run. Only a run over
  the whole project judges, and `--touched` is one, as it analyzes the whole project; the default, `"ignore"`, reports nothing (#730).
  The key also works on `import-boundaries` and `invalidation` contracts and their defaults tables:
  `heki check` over the whole project reports each entry of `allowed-imports`, `exempt-importers`,
  `ignored-imports`, and `exempt-writers` that allowed no import or write the contract would report
  without it (#730). On `effect-boundaries` contracts and their defaults table it reports each entry
  of `allowed-callees`, `allow-writes`, `allow-reads`, and `exempt-decorators` that allowed no effect
  the boundary would report without it (#730).
- Baseline entries can say why they are there (#732). A baseline with `version = 4` declares
  `[[groups]]` with a `name` and a `reason`, and an entry joins one with `group = "<name>"`.
  Groups change no key or count. `--update-baseline` keeps the group of every entry it keeps
  (also one that shrinks, the import cycle groups an entry shrinks or splits to, and the per-name
  entries an `IMP201` entry of a module is rewritten to), never puts
  a new entry in a group, drops a group left without entries, and writes version 4 only while
  the file has a group: a file without groups stays version 3. `lint.baseline-reasons =
  "required"` makes every entry in no group an error (exit code 1). A blank reason, a group
  declared twice, an entry naming no declared group, and groups in a file of an earlier version
  are errors. The JSON Schema of the new format is `baseline-4`. heki 0.12.0 and earlier cannot
  read a version 4 baseline.
- A group of `[groups]` can be a table with the reason its entries are listed:
  `fixtures = { reason = "Modules that stand in for user code.", entries = ["tests.data.plugin:*"] }`.
  An entry takes the reason of the innermost group it comes through that has one. Every report of the
  entry shows it: an entry that matches nothing (``from group `fixtures` at pyproject.toml:3, reason
  "..."``), the place a contract report points at, and `reason` beside `group` in the `written_at` and
  `entry_at` of `heki recommend --output-format json` (the `recommend-3` schema gains the property). A
  reason changes no match, report, or baseline key; an empty reason is a configuration error (#729).
- `allowance-reasons = "required"` on a contract or its defaults table makes every entry of its allowing
  keys (`allowed-*`, `exempt-methods`, `exempt-importers`, `ignored-imports`, `allow-writes`,
  `exempt-writers`) come from a group with a reason. An entry written in the table, or in a group without
  one, is a configuration error at the place that writes it. The default, `"optional"`, asks for none
  (#729).
- `lint.baseline-exact = true` makes every baseline entry that can shrink fail `heki check`: a smaller
  count, a recorded exact report that is heuristic now, an import cycle group that lost modules, and an
  entry that matched no report. An entry is judged when the run checked its files and its rule ran on
  each, as an unused entry is with `report-unused-suppressions`; a heuristic report the run withholds
  still counts for its entry (#731).
- `read-owners` and `write-owners` targets can name the names of a module's namespace: `pkg.api:LIMIT`, `pkg.api:*` for every name of `pkg.api`, or a glob such as `pkg.api:LIMI[A-Z]`. A read is `pkg.api.LIMIT`, `getattr(module, "LIMIT")`, `hasattr`, or `vars(module)["LIMIT"]` through any value holding the module (`import pkg.api as api` included), and an import of the name (`from pkg.api import LIMIT`) with each load of the name it binds, judged at the module defining the name. A write is an assignment, `del`, `setattr`, `delattr`, or `vars(module)["run"] = f` through the module, and a store or `del` in a function declaring the name `global`. The module body binding its own names defines them and is no write. With `unresolved = "report"`, `def patch(m): m.run = g` is `MUT205` and a read of `m.LIMIT` is `MUT206` (#740).
- `write-owners` targets can name attributes of modules and classes outside the project by full name, as `read-owners` and `call-owners` targets do: `sys.stdin`, `pathlib.Path.*`, and `sys.modules["pkg.*"]` for the entries of `sys.modules` under a constant key the glob matches. An assignment, `del`, `setattr`, and `delattr` through the module or class object are the writes (#737).
- `[[tool.heki.path-boundaries]]` and its rule `EFF202` (`path-boundary-violation`) (experimental) (#738): the
  functions of `scopes` (less `exempt-scopes`) must not read, copy, or list (`forbid`) a file whose
  path is built from a constant path at or below one of `roots`, directories relative to the
  project root. heki builds the path from `__file__`, module constants (also imported ones),
  locals, `/`, `joinpath`, `os.path.join`, `.parent`, `with_suffix`, `resolve`, and loops over a
  tuple or list display. The result of a `sanitizers` function may be read or copied but not
  listed. `unresolved = "report"` also reports a call on a path heki cannot place. The catalog's
  file calls that read, copy, or list now say which argument names the path. A
  `[tool.heki.path-boundaries-defaults]` table sets the keys every path boundary leaves out, as
  for the other contract kinds. The table, its keys, and what it counts can still change.
- Call targets can name a constant by position (#791): `builtins.str.split("#")` (a bare value,
  the next position) or `builtins.str.split(0="#")` matches `text.split("#")`,
  `text.split(sep="#")`, and `str.split(text, "#")`, since a position is the parameter the
  callee's signature has there (a project function's, or a library function's stubs). `*(0="#")`
  names every call passing `"#"` first; where heki knows no signature, a position is the one
  written.

  Call targets can name argument values beyond one constant (#793): a comparison with an
  integer (`*(stacklevel>2)`, also `>=`, `<`, `<=`), an exclusion (`*(stacklevel!=1,2)`), and
  `*(stacklevel=<dynamic>)` for a value heki cannot bound (`max(depth, 3)`, `depth + 2`, a
  parameter). `targets = ["*(stacklevel>2)", "*(stacklevel=<dynamic>)"]` lists every call
  passing `stacklevel` above 2 or a value heki cannot read. Keys are parameters or positions,
  as for constants; a comparison and an exclusion judge constants only.
- An attribute a library object serves through `__getattr__` is read wherever it is loaded, also where it is called:
  `@pytest.mark.skip(reason="x")`, `@mark.skipif(...)` after `from pytest import mark`, and
  `pytestmark = pytest.mark.skip(...)` in a module or class body read `pytest.mark.skip` and `pytest.mark.skipif`, so a
  `read-owners` target naming them matches; the decorator call stays a call for `call-owners`. heki's catalog names
  such objects in a new table `[[getattr_objects]]` (`pytest.mark` first); a name starting with an underscore is not
  served (#792).
- With `unmatched-contract-entries = "error"`, a `read-owners` target without a glob naming code outside the project
  that the analyzed files only call (`pytest.skip`) is reported: it names "no read outside the project (only calls of
  it, and no library `__getattr__` heki knows serves it)". Under `"warning"` such an entry is not reported, as before
  (#792).
- An effect boundary can take lambdas as scopes (#794): `pkg.gates:<lambda>` names every lambda
  of the module, and `pkg.gates:GATES:<lambda>` the lambdas the module-level value `GATES` holds
  in its tuple, list, set, or dict display, nested displays included. The boundary judges their
  bodies as it judges a function's. A lambda's first parameter is typed by the new boundary key
  `self-type = "Parser"`, or by the annotation of the value holding it
  (`GATES: tuple[tuple[str, Callable[[Parser, object], bool]], ...]`), so
  `lambda self, _: bool(self.results)` is an `EFF201` read of `Parser.results` against
  `read-universe`. Only the lambdas a lambda scope selects are typed, and what the other lambdas
  of the same function do counts for none of them. With
  `unmatched-contract-entries`, a lambda scope selecting no lambda is an entry that matches
  nothing.
- `heki inspect` lists the project functions the inspected function calls directly, in `callees`
  of the JSON output (each with `fqn`, `path`, `line`, `column`, and `candidates`, how many
  functions the call may run; a call of a method subclasses override lists each of them) and in
  a `callees` section of the text output, before `callers`. Calls heki cannot resolve and library
  calls are not in it. The `inspect-1` schema gains the property (#753).
- The `unresolved-reads` reports of an effect boundary with `unresolved = "report"` list every
  site in `unresolved_sites` of the JSON output, as the `unresolved-calls` and
  `unresolved-writes` reports do: the function holding the read, `attribute` (`null` for a name
  heki cannot read), `kind` (`direct_attr`, `get_attr`, `has_attr`, or `dict_direct`), and
  `access`, always `read`, which tells a read from a write. The `check-1` and `inspect-1` schemas
  gain the site shape; reports, baseline keys, and counts do not change (#764).

### Changed

- The text output of `heki inspect` prints every place as the file relative to the project root,
  as its header does (`app/store.py:13`), where the chain, change, caller, and registration lines
  printed only the file name (`store.py:13`) (#753).

### Fixed

- A run over some paths whose count of the files below the project root stops early (at 10,000 entries, or at an
  entry it cannot read) no longer warns about contract entries that match nothing: it cannot tell whether the paths
  leave a file out (#730).
- `EFF201` with `unresolved = "report"` no longer reports a write or read on an object of unknown
  class when `allow-writes` or `allow-reads` names it for every class it may be of
  (`allow-writes = ["*.updated_at"]` and `thing.updated_at = now`); a name computed at run time is
  allowed where an allowance names every attribute of the class (`Model.*`) (#742).
- Ignore files in the directories above the project no longer hide its files, so the same project
  gives the same reports wherever it sits (#828). Ignore files now apply from the top of the Git
  working tree that holds the project root down, as Git reads them: `.gitignore`,
  `.git/info/exclude`, and the global excludes file only inside a working tree, a nested working
  tree with its own. Outside a working tree, only the `.ignore` and `.hekiignore` files from the
  project root down apply, and a Git working tree below the root (a vendored repository) still
  has its own `.gitignore`. A `.ignore` or `.hekiignore` in a parent directory (a home or a shared
  work folder) used to leave files out, and so did the `.gitignore` of a parent directory holding
  a `.git` that Git takes for no repository (one without `objects`); those files are now analyzed.
  Such a `.git` no longer ends the search for the configuration file or marks the project root
  either. A pattern in an ignore file above the project that is not a valid glob no longer stops
  the run. When the directory given, or one on the way to it, is itself left out by the ignore
  files or hidden, they apply from that directory down.
- Calls of a method, and reads of an attribute, on a class at the end of a long chain of bases
  look up the method resolution order and the definition it finds once per class and name, not
  once per call site, so a module with many such calls is checked in time linear in its size
  (#779).

### Documentation

- The `MUT114` page and the ownership guide state when a memo report is heuristic (some return
  hands out a value the memo may not hold) and when a heuristic report fails the run; the
  `cache.get(key)` memo form assigns the new value before storing it; the specification states
  which `maxsize` values give an exact report (#872).

## [0.12.0] - 2026-11-29

### Breaking changes

- `EFF102` (`loop-unpooled-client`) is on by default (see Changed), so a default run can show new
  reports: on the corpus of 378 projects, 54 in 17 of them. Its reports are warnings. To turn it
  off, write `ignore = ["EFF102"]` in `[tool.heki.lint]`, or run with `--ignore EFF102` (#704).
- A class attribute bound to a function of its module under the attribute's own name, such as `copy
  = staticmethod(partial(copy, deep=True))` or `helper = staticmethod(helper)`, now holds that
  function: a class body reads a name it has not bound yet from the module, as Python does. Calls
  through the attribute are followed and get the function's return type, where heki reported a call
  it could not resolve before, so other rules can show new reports there. A binding of the name
  earlier in the class body, on every path or on some, still decides what the attribute holds
  (#692).
- `obj.__dict__` and `vars(obj)` are a `dict` on an instance of a class that has a project
  `Protocol` among its bases, as on any other class, unless a class along its MRO defines
  `__getattribute__` or binds `__dict__`. Calls on them are followed where heki reported a call it
  could not resolve before, so other rules can show new reports there. A value typed with the
  protocol itself may be of any class and stays open (#693).
- A class whose `Protocol` base comes from a project module re-exporting it (a compatibility module
  doing `from typing import Protocol`, also in a `try` / `except ImportError` with
  `typing_extensions`) is now a protocol, as with `typing.Protocol` written directly: accesses
  through a value typed with it dispatch to the classes implementing it structurally, and the read
  and call contracts judge the members it declares by the protocol, so `read-owners`, `call-owners`,
  and other rules can show new reports there. Its namespace stays open (#705).
- `--output-format github` (and `--watch` with it) writes a report that does not fail the run as a
  `warning` annotation, whatever its severity. By default a heuristic report of an `error` rule,
  such as a heuristic `EFF101` or the report of a contract without `fail = true`, was an `error`
  annotation in a run that passed. A report that fails the run keeps its severity, and the title
  still names the rule and `(heuristic)`. JSON, SARIF, and the text formats are unchanged (#719).
- `OPT120` and `OPT121` no longer offer their `collections.deque` fix when the queue is extended
  (`q.extend(x)`, `q += x`) by a value that is not a builtin container, a string, or a `range`.
  `list.extend` and `list +=` ask such a value for its length (`__len__`, `__length_hint__`) before
  iterating it and a `deque` does not, so a side effect or an exception of that call was gone after
  the fix. These reports stay, with `[not auto-fixable: DequeEquivalentOps ...]` naming the
  argument, and count as heuristic: a generator expression and the result of a project function
  among them (#714).
- A union an annotation declares keeps up to eight classes, as many as a call through a class
  hierarchy follows, where it kept three: written out (`A | B | C | D`), with `Union[...]` or
  `Optional[...]`, through a `TypeAlias` or a `type` statement, and as a `TypeVar`'s bound or
  constraints. A method call on such a value runs the method of each class (a call that would run
  more than eight methods stays unresolved), so a call heki reported it could not resolve is
  followed now and other rules can show new reports there. A store of one of the union's classes
  keeps the union, and an `isinstance` test keeps the classes it lets through. A union of more than
  eight classes still has no type, and a union that different assignments join still keeps at most
  three classes (#405).
- `setattr(obj, name, value)` in a loop over a closed `TypedDict`'s items or keys (`for name, value
  in td.items()`, `for name in td`, `td.keys()`, also through `sorted`, `list`, `dict`, or a
  generator of its pairs), `obj.__dict__[name] = value` there, and `vars(obj).update(td)` write
  exactly the keys the `TypedDict` and its bases declare, where heki reported a write of an
  attribute named at run time before (`unresolved-writes`, `MUT205`). A `TypedDict` is closed with
  `closed=True` (PEP 728) on it or on the first base that sets `closed=`, and passes no
  `extra_items=`. Contracts and effect boundaries that name one of those keys now report the write,
  and the store is no longer one they cannot tell for the other attributes. An open `TypedDict` (a
  subclass value may be passed where it is declared, with more keys), a `TypedDict` passing
  `extra_items=` or binding a method in its body, and a plain `dict` may hold any key and stay as
  before (#520).
- Every rule sees more call targets and value classes, so reports of other rules can change: calls
  that effect boundaries reported as unresolved now resolve, and rules that follow values (write
  owners, effect boundaries, the effect rules) may report through them. A boundary that reported a
  frame-introspection function (`sys._getframe()`) through an unresolved call now reports the body
  it cannot model (#694).
- Reports can appear in callers that hand a function to a helper calling it: `EFF101` in an `async
  def` passing a blocking function to such a helper, effect boundary writes and calls reached
  through the handed function, and the other rules that follow calls (call ownership, write and read
  owners, `heki inspect`). Reports that a boundary cannot resolve such a call of a parameter go away
  when the reach binds it. (#425).
- Calls through a module global holding a `functools.partial` object and through the tuple of
  functions a factory returns are followed now, where heki reported a call it could not resolve.
  Effect boundaries report the writes and calls those functions make instead of "cannot tell", and
  other rules that follow calls (`EFF101`, `EFF102`, `EFF103`, owners, `MUT2xx`) can show new
  reports there (#519).
- A contract target ending in `[*]` now names the items of a class (`Class[*]`); before, `[*]` was
  read as part of a glob of the attribute name. `X["key"]` names an entry of the items when `X` has
  no dot or names a project class, and keeps naming `Class.attr["key"]` otherwise (#695).
- Contracts naming the items report writes heki did not tie to a class before: item stores,
  inherited mutating methods and in-place changes of the items of a container subclass, under
  `MUT201` and `EFF201`. Attribute targets, including globs such as `Class.*`, never match the
  items, so existing contracts keep their reports (#695).
- `EFF101` and `EFF105` no longer report a call in an `async def` that cannot run. A call in the
  body of a loop or comprehension over an iterable that yields no item whatever the input (`for _ in
  ():`, `""`, `range(0)`, a name bound to an empty tuple, an empty clause of a nested comprehension)
  and a call in the `else` of a loop that leaves on its first item (`for _ in (1,): break`, also by
  `return` or `raise`, over a non-empty tuple display, string constant, module constant of either,
  `range` of constants, or a display only the loop reads) were exact reports that failed the run;
  they are gone. A call behind a branch the code decides against (`if _IS_SYNC:` with `_IS_SYNC =
  False`, `if False:`) was a heuristic report with the open premise `never-reached`; it is gone too,
  and so is the cause `never-reached` in `heki dump-open-premises` and `heki recommend`. The `else`
  of a loop over an empty iterable, a loop that may finish without leaving, a loop over a list that
  code elsewhere may fill, and a loop over input heki cannot size are reported as before (#716).
- The path facts every rule reads take a loop's size into account: the body of a loop over an empty
  iterable and the `else` of a loop that leaves on its first item never run, and the body of the
  second kind runs whenever the function goes on past the loop. Rules that ask whether a call runs
  on every path can report more exactly there: a helper whose loop over `(1,)` sleeps and then
  breaks now always sleeps, so an `async def` calling it gets an exact `EFF101` report where it got
  a heuristic one (#716).
- Calls on the `value` of members of enumerations without a mixed-in data type now resolve, so
  reports of other rules can change: effect boundaries that reported them as unresolved no longer
  do, and rules that follow values may report through them. Enumerations whose classes bind
  `_missing_`, `value` or `_value_` no longer type `value`, so calls on it that resolved are
  unresolved again (#694).
- Rules that follow calls (effect boundaries `EFF201`, the effect rules, and the contract rules
  reading what a call runs) report less where a protocol, a class hierarchy, or a union lists a
  method that cannot take the call: its writes, reads, calls, and the calls heki cannot resolve
  below it no longer count at that call (#696).
- Calls heki reported it could not resolve on `TypedDict` and `NamedTuple` values, on values
  annotated as futures, and on the names in `_fields` are followed now, so effect boundaries,
  contracts and other rules can show new reports through them, and reports of unresolved calls there
  go away. A function that only reads a `TypedDict` value is pure now where it had calls heki could
  not follow. Special methods of a `TypedDict` value (`==`, `in`, subscripts) are taken to be a
  `dict`'s, not code of an unknown library class (#407, #411).
- Reports can appear in callers that hand a module to a helper calling its functions, or that hand a
  function on through a method of their receiver or an import's attribute: `EFF101` in an `async
  def` passing a module whose function blocks, effect boundary writes and calls reached there, and
  the other rules that follow calls (call ownership, write and read owners, `heki inspect`). Reports
  that a boundary cannot resolve such a call go away when the reach binds it. (#759).
- A function or module handed on to a function an offloading decorator runs on a worker
  (`@sync_to_async`, `@database_sync_to_async`, a catalog entry with `offloads-blocking-arg = 0`),
  by name, through an import's attribute, or through a method of the caller's receiver, is not
  called on the caller's thread: `EFF101` and effect boundary reports in the callers through such a
  hand-on go away. This also holds when the decorated function is in another module, or the
  decorator is re-exported through one. (#759).
- Calls through such fields and attributes now run the functions the constructions pass, so
  `EFF101`, `EFF201` and other rules that follow calls can report through them, and an effect
  boundary with `unresolved = "report"` no longer reports them as calls heki cannot resolve (#697).
- `MUT204` reports copies of an instance of a `call-owners` class target made outside its call
  owners (#699).
- Calls through fields of non-frozen dataclasses and of classes a project `dataclass_transform`
  builds now run the functions their constructions pass, so `EFF101`, `EFF201` and other rules that
  follow calls can report through them, and an effect boundary with `unresolved = "report"` no
  longer reports them as calls heki cannot resolve (#697).
- `MUT108` reads the `Final` container fields of non-frozen dataclasses, and the container fields of
  classes a frozen `dataclass_transform` builds, as holding what their constructions pass when no
  code stores them, so it can stop reporting a change in place of such a field that holds a tuple or
  another object that rejects the change (#697).
- A dataclass whose decorator unpacks `**` options, and a transform whose `kw_only_default` is no
  literal, no longer have known constructor fields, so calls through those fields are no longer
  resolved (#697).
- Effect boundaries with `reads-targets` and `unresolved = "report"` now report the reads of their
  `read-targets` names on objects of unknown class and the reads under names heki cannot read, as
  they already did for writes. Add annotations, or a baseline, where these are expected (#701).
- `heki recommend` gives the reason `too-many-implementations` for a call through a value of more
  than eight named objects, where it gave `unknown-member` or another reason for a value without a
  type. Where such a value now has a type, an attribute written or read on it is no longer one on an
  object of unknown class for the strict modes (`MUT205`, `MUT206`, `EFF201` with `unresolved =
  "report"`) (#702).
- `obj.__dict__.pop("attr")`, `obj.__dict__.setdefault("attr", v)` and
  `obj.__dict__.__getitem__("attr")` (also on `vars(obj)`) are now reads of `attr` wherever
  `obj.__dict__.get("attr")` is one, when the function uses the entry they return
  (`obj.__dict__.pop("attr", None)` alone only invalidates): `read-owners` (`MUT203`), stale cached
  properties (`MUT111`) and effect boundaries judging reads report them, and with a key heki cannot
  read, or `popitem()`, they are reads under a name heki cannot read. `setdefault` stays a write as
  well (#701).
- Calls on the items of container subclasses, and calls of builtin methods inherited through
  standard-library classes on project subclasses, now resolve, so reports of other rules can change:
  effect boundaries with `unresolved = "report"` no longer report them, `MUT205` and
  `unresolved-writes` no longer count them as changes of unknown objects, and rules that follow
  calls and values report through them. A change of an item through such a call
  (`imports["typing"].add(name)`) stays a write of the entry (`Imports["typing"]`) or of the items
  (`Imports[*]`) for write-owners and effect boundaries (#694).
- Calls through an attribute of a private class that a method or another module stores a function in
  are now resolved to the join of the constructions' and the stores' functions instead of being left
  unresolved, so `EFF101`, `EFF201` and other rules that follow calls can report through them, and
  an effect boundary with `unresolved = "report"` no longer reports them as calls heki cannot
  resolve (#756).
- A dataclass field whose construction is in view but that other code stores is now read as the join
  of every construction and store of a private class, instead of as unknown (#756).
- Calls through an attribute of a private class that a method stores its parameter in, or that a
  private factory constructs from its parameter, are now resolved to the functions the calls of that
  method or factory pass, so rules that follow calls can report through them and an effect boundary
  with `unresolved = "report"` no longer reports them as calls heki cannot resolve (#756).
- An instance attribute that code deletes anywhere (`del obj.attr`, `delattr(obj, "attr")`, also
  through `self`, under a computed name, or through a receiver of unknown class) is no longer given
  the class its own methods store there where a class an instance may be of binds the name at class
  level (`client = None` in the class body, a method of that name), since a read after the deletion
  finds that binding. A deletion under a name heki cannot read through a class with a base outside
  the project leaves every attribute of the instance untyped, as a store under such a name does.
  Calls through such attributes may now be unresolved (#756).
- On the corpus of 378 projects, the default output of 0.12.0 holds 475 reports where 0.11.0 held
  275. The 200 new ones are exact: 142 `EFF101`, 54 `EFF102` (on by default, see above), and 4
  `EFF103`; 6 `EFF101` reports change their text, and none is removed. With every rule selected, the
  reports go from 17,405 to 19,850: besides the default ones, 1,014 exact `EFF105` reports are added
  and 973 heuristic `EFF105` reports become exact, and the other differences are heuristic reports
  of opt-in rules.

### Added

- The catalog knows the synchronous `xinference_client.RESTfulClient` (its constructor, its calls,
  and the model handles `get_model` returns) and the supabase-py / postgrest sync client
  (`table(...)` queries and their `execute()`) as calls that wait on the network:
  `async-blocking-call` and `loop-db-query` report them. (#666).
- `loop-carried-concat` also reports an array rebuilt through `numpy.r_[...]` and `numpy.c_[...]` on
  every iteration. (#666).
- Reports of `effect-boundaries` (`EFF201`), `invalidation` (`MUT208`), and `import-boundaries`
  (`IMP201`) point at the entry their access matched, in `contract_locations`, SARIF related
  locations, and the language server's related information: a `call-targets`, `read-targets`,
  `write-targets`, or `write-universe` entry or a `forbid` token of a boundary, a `targets` entry of
  an invalidation contract, and a `forbidden-imports` or `relative-imports` pattern, glob or module
  part included, in the main file, an included file, or a group. An access several entries match
  points at the first, the one the report's target names. Baseline keys do not change (#649).
- `heki recommend --focus types` prints the suggestions alone, with every exact group (`--all` adds
  the heuristic ones); with `--output-format json`, `suggestions.groups` holds every exact group
  past the cap of 50, and the object keeps every other field. `heki recommend --focus types --diff`
  prints the exact groups as one unified diff of annotations and the imports they name, which `git
  apply` or `patch -p1` applies from the same directory; it keeps each file's line breaks and
  declared encoding, leaves heuristic groups out, and still writes nothing and exits with 0. The
  default text names both commands under "Types the code already keeps" (#678).
- Django's `Model.objects`, and the managers a model's body declares (`objects = StreamManager()`),
  are `Manager`s: a manager's `get`, `count`, `get_or_create` and the other query methods send a
  statement on every call, so `EFF103` reports them per loop item, and its lazy methods (`filter`,
  `exclude`, `all`) give a `QuerySet` that sends nothing. A new catalog table,
  `[[class_attributes]]`, gives the attributes a library base gives the class objects deriving from
  it (#444).
- `IMP101`, `IMP102`, `IMP201` (with `reach = "import-time"`), `IMP301` and `IMP302` name in their
  help the one import every cycle or every chain of the report goes through, when there is one:
  moved into the functions that use it, or made `lazy` from Python 3.15 on where Python allows the
  keyword, it takes the report away. heki names it only after one search of the import graph without
  it shows the cycle or the chain gone, and only when no code that runs while its module loads (the
  module body, its class bodies, decorators, defaults, bases and evaluated annotations, the
  functions they call, and `__all__`) reads what it binds, and no other project module takes that
  name from the module while it loads (by a `from` import, a star import, an attribute read off the
  module, or the module object passed elsewhere, also through a package re-exporting it, unless the
  module rebinds the name later with no code run in between); a read in another module's function
  leaves only `lazy`. Otherwise the help is as before (#562).
- `EFF105` has an exact tier: a call in `async def` that, whenever it returns, has run blocking
  local file system I/O on the event loop, with the premises Every return, Every implementation, and
  Touches the file system. A heuristic report records the premise it leaves open (`heki recommend`,
  `heki dump-open-premises`). The catalog marks the calls that can do their work without the file
  system (`emits = "may-avoid-the-file-system"`: file object members, `Path.iterdir`, the junction
  tests, psutil, fsspec, and readers whose source may be a URL); their reports stay heuristic.
  `EFF105` stays opt-in (#704).
- `EFF102` has an exact tier: a loop over data whose every iteration makes a new client, session,
  connection, or pool, decided as `EFF103` decides a query on every iteration, with the premises
  Origin, Every iteration, Every return, Every implementation, and Allocates. A heuristic report
  records the premise it leaves open (#704).
- `lint.unmatched-paths` and `--unmatched-paths`: with `"error"`, a `--touched` path or a file among
  PATHS that names no analyzed file (missing, a directory, not Python, outside the directories
  given, or excluded) stops `heki check` with exit code 2 before it reports, prints a diff or a
  prompt, or rewrites a file, so a CI job given a wrong path fails instead of passing. The default
  `"warning"` keeps the warning (#718).
- An effect boundary's `unresolved-calls` and `unresolved-writes` reports list every site they stand
  for in the JSON output, in a new `unresolved_sites` field ordered by path, line, and column, also
  for a report of one site. A call gives the function holding it, the name called, and why heki does
  not follow it: the reasons `heki recommend` uses (`unannotated-parameter` with its `parameter`,
  `callable-value`, `call-result`, `unknown-member`, ...), or `unmodeled-body` and `stub-body` for a
  body heki does not model or only a stub declares. A write gives the attribute and the kind of
  write (`direct_attr`, `set_attr`, ...). The list holds the sites the scope function reaches, not
  the code behind them, and a site several scope functions reach is in each of their reports. The
  field is added to the `check-1` schema and to the reports `heki inspect` embeds (`inspect-1`);
  baseline keys and counts, the text output, SARIF, and the language server stay as they are (#698).
- Calls and attribute reads on builtin and standard-library values have the type the standard
  library's stubs declare: `text.strip().lower()`, `text.split(".")[0].upper()`,
  `d.astimezone().utctimetuple()`, `a.union(b).difference(a)` and `datetime.datetime.now().date()`
  now resolve. The table is generated from typeshed at a pinned revision by
  `scripts/build_typeshed_kb.py` and checked in; heki does not depend on typeshed at run time.
  `Self` and the type arguments of a container (`deque[str].popleft()`) are bound from the receiver,
  a subscript picks the overload for an index or a slice, and other overloads are joined. (#694).
- A member of an enumeration read on its class (`Version.A`) is an instance of it, and its `value`
  has the class of the data type the enumeration mixes in (`class Version(str, Enum)`, `IntEnum`).
  (#694).
- A `match` class pattern (`case dict():`) narrows its subject as `isinstance` does. (#694).
- `heki init` (experimental) sets heki up in a repository from up to four questions: the
  configuration file (`heki.toml`, or a `[tool.heki]` table at the end of `pyproject.toml`), whether
  to add the keys `heki recommend` proposes, whether to record what `heki check` reports now in
  `heki-baseline.toml` (asked only when it reports something), and the coding agents (the Agent
  Skill for Claude Code or Codex, and a short heki section between `<!-- heki:begin -->` and `<!--
  heki:end -->` in `AGENTS.md` and `CLAUDE.md`). The configuration gets `target-version` from
  `requires-python`, and the proposed keys are commented out, so `heki check` reports what it
  reported before until a `#` is removed. Options answer each question (`--config`, `--recommend` /
  `--no-recommend`, `--baseline` / `--no-baseline`, `--skill`, `--agents-md`), `--yes` takes the
  default answers of the others (no agent setup without `--skill` or `--agents-md`), `--dry-run`
  prints the files as diffs and writes nothing, and a heki configuration, baseline, or skill already
  there stops it with exit code 2 unless `--force` is given. It runs no project code and changes no
  Python file, and when the standard input is not a terminal, a question no option answers stops it
  at once with exit code 2 (#755).
- A function handed to a project function that calls it runs there: `retry(fetch)`, `each(xs,
  mark)`, `each(xs, partial(mark, deep=True))`, `each(xs, obj.mark)`, a lambda, or a nested
  function. The callee may call its parameter itself, through a choice of parameters, in a nested
  function it calls (also through `map(one, xs)` or `sorted(key=one)`), or by handing it on to
  another function by name, in any module. An awaited call of the parameter runs an `async def`.
  (#425).
- Effect boundaries with `unresolved = "report"` judge a call of a parameter when every followed
  call binds it to such functions, to `None`, or to a parameter of the caller bound the same way.
  The scope function's own parameters, `*` unpacking, a parameter rebound before the call, and a
  nested function called away from the function that defines it stay "cannot tell". (#425).
- `write-owners` targets and the `write-targets`, `write-universe` and `allow-writes` of effect
  boundaries can name the items of the instances of a project class deriving from a builtin `dict`,
  `list` or `set` (`collections.defaultdict` included): `Class[*]` for all of them, `Class["key"]`
  for one entry. They match item stores and deletions, the mutating methods the class inherits
  (`setdefault`, `pop`, `update`, `clear`, `add`, `append`, ...), changes in place of an item, an
  instance an attribute holds, and a helper handed the instance or the attribute holding it. A class
  with its own `__setitem__` or `__delitem__` has that method as the writer. (#695).
- `unlisted-attributes = "report"` on a `write-owners` contract reports a write of an attribute of a
  target's class that no `write-owners` target names, the attribute-level twin of
  `unlisted-dict-keys`; with `unresolved = "report"` also on an object of unknown class (`MUT205`).
  Off by default. (#700).
- The `value` of a member of an enumeration that mixes in no data type has the class of the
  constants and displays its class body binds the members to: `class Channel(Enum): STABLE =
  "stable"` gives `Channel.STABLE.value` the class `str`, so `Channel.STABLE.value.upper()`
  resolves. Members of several classes give their join. A member bound to anything else (a call,
  `auto()`, a name from another module), a nested class, a function under a decorator other than
  `staticmethod`, `classmethod`, `property`, `functools.cached_property`, `enum.property` or
  `enum.nonmember` (it may return a member, as `member` does), a library class that may be the data
  type, and a class body calling `vars()` or `exec` leave the value untyped. (#694).
- A module handed to a project function that calls a member of it runs the module's function there:
  `apply(core, fields)` calling `c.name(f)` runs `core.name`, directly, in a comprehension or a
  nested function, by handing the module on, and also when the argument is what a call returns when
  every `return` gives that module (`c = load_core()`). The parameter has no annotation or one
  naming `types.ModuleType`. An awaited call of the member runs an `async def`. A class of the
  module, which the call would construct, is not followed. (#759).
- A function handed on through an import's attribute (`helpers.each(xs, fn)`) or through a method of
  the caller's own receiver (`self.each(xs, fn)`, any implementation a subclass gives, a static
  method too) runs where that callee calls it, as for a call by name. (#759).
- Effect boundaries with `unresolved = "report"` judge such a call of a member when every followed
  call binds the parameter to a project module defining that function, to `None`, or to a parameter
  of the caller bound the same way. (#759).
- A call through a field or attribute of a private class (its name, or a module along its dotted
  name, starts with an underscore) resolves where the instance comes from a parameter or `self`: the
  field of a frozen dataclass or `NamedTuple`, or an attribute `__init__` stores a parameter in,
  holds what every construction in the project passes there, when every subclass is private too and
  the store runs on every path (#697).
- `copy.copy(x)` and `copy.deepcopy(x)` (without a `memo`) count as constructions of the class of
  `x` for a `call-owners` class target, where the copy protocol copies the attributes (#699).
- A field of a dataclass that is not frozen, and of a class a `dataclass_transform` of the project
  builds through a decorator function or a base class (PEP 681), holds what the construction passed,
  as a frozen dataclass field does: in the code that constructs it, and for a private class whose
  subclasses are all private wherever the instance comes from (a parameter, `self`), the join of
  what every construction passes, under the same conditions as other attributes a constructor binds
  (no `__new__` or `__setattr__` along the class's bases or in a subclass). Such a field counts only
  while no code of the project stores it, since nothing guards it at run time; a transform's frozen
  class is treated the same way (#697, #415).
- A class a `dataclass_transform` builds binds by position only the fields that are not
  keyword-only: a class's own fields are keyword-only as the transform's `kw_only_default` or the
  `kw_only=` its decorator call or class statement passes says, a base's fields keep the base's
  setting, and fields whose setting heki cannot read (a value that is no literal, a base's class
  keyword other than the transform's default) are left unknown (#697).
- A new assumption R8 in ARCHITECTURE.md: the constructor a `dataclass_transform` of the project
  generates binds each field to its argument unchanged. A class with a field bound to a call (a
  field specifier), a construction hook, a metaclass, or a decorator argument turning `init` off is
  left out (#697).
- `read-universe` and `allow-reads` on `[[tool.heki.effect-boundaries]]`, the read twins of
  `write-universe` and `allow-writes`: a reached read of a `read-universe` entry that `allow-reads`
  does not name is reported (`EFF201`, target `<boundary>:reads:Class.attr`), in every form
  `reads-targets` follows. `allow-reads` also exempts reads of `read-targets`, and needs
  `read-universe` (#701).
- The items of a project class deriving from a builtin or `collections` container class with
  arguments have the base's argument types: with `class Imports(defaultdict[str, set[str]])`,
  `imports["typing"]`, the values `imports.items()` and `imports.values()` give, iteration, and
  `get`, `pop` and `setdefault` (where the method resolves) are `set[str]` or `str`, so a call on
  them resolves. The same holds for `dict[K, V]`, `list[T]`, `set[T]`, `OrderedDict`, `Counter` and
  the other generic containers, and for project subclasses of such a class. A class of the family
  (along its MRO, a subclass, or a subclass's other base) that binds `__getitem__`, `__missing__` or
  `__iter__`, or the method called, by a `def`, an assignment, an alias or a decorator's result, in
  its body or after it, a base without arguments, and `Any` or a type variable as an argument leave
  the items untyped. (#694).
- A method a standard-library class takes from a builtin type, according to its stubs, resolves on a
  project subclass as it does on the builtin type: `get`, `items`, `values`, `keys` and `pop` of a
  `defaultdict` or `OrderedDict` subclass, `str` methods of a `StrEnum`, `int` methods of an
  `IntEnum`. Methods the standard-library class declares itself (`OrderedDict.popitem`) and those
  whose result the stubs leave to an abstract base (`setdefault` on a `defaultdict` subclass) stay
  unresolved. (#694).
- An attribute of a private class that its constructor binds (a field of a generated constructor, or
  an attribute `__init__` stores a parameter in) now also joins what the other stores of the project
  bind through a receiver of the class or of a base: `self` in a method or a closure, a parameter
  typed with the class in any module, a global holding an instance, and `setattr` or
  `object.__setattr__` with a constant name. A store of `None` adds nothing. A store of a value of
  no named object, through a receiver of unknown class or of a `Protocol`, under a name heki cannot
  read, or through the instance's `vars()` or `__dict__` leaves the attribute unknown, as does a
  subclass binding the name to a method or a base's `__init__` storing its own parameter there. A
  deletion in any module (`del obj.attr`, `delattr` or `object.__delattr__`, also under a computed
  name or through a receiver of unknown class) joins what the class binds at class level, which a
  read after it finds: a class or a `staticmethod` of a function joins, no class-level binding adds
  nothing, and any other binding (a function, which an instance reads as a bound method), a base
  outside the project, or a key of the instance's namespace removed leaves the attribute unknown
  (#756).
- A value such a store or construction binds that is a parameter of the function making it (`def
  use(self, fn): self.run = fn`, a private factory `_make(fn)`) now holds what every call of that
  function passes there, also through private functions that hand their own parameter on and under
  another name an import or a re-export gives, where heki sees every call: a private function or a
  method of a private class, not a dunder method, not replaced by a decorator, not a static or class
  method. A call passing a value of no named object, `*` or `**` unpacking, a default other than
  `None` left out, the function used as a value (`keep = store.use`), a call of a method of that
  name through a receiver of unknown class, `getattr` with a computed name (also
  `builtins.getattr`), or a public function passing its own parameter keeps the attribute unknown
  (#756).

### Changed

- The general `IMP302` help no longer reads as if catching `ImportError` at the module's import were
  a fix of its own: it says to import the module inside the functions that use it, where a handler
  can name the extra to install (#562).
- `EFF102` is a default exact rule at warning severity, like `EFF103`: its exact reports show in a
  default run, and its heuristic reports (a loop that can make a client on every iteration) with
  `--heuristic`, as before (#704).
- `--output-format github` lists the related locations of a report in the annotation body, one
  `related: <path>:<line>:<col>: <message>` line each after the message, so a call chain shows how
  the reported line reaches the changed one. Location, title and severity stay as they are (#706).
- The `OPT120` page and the fixes page say what a safe fix keeps: the types of builtin exceptions,
  not their messages. After a deque fix, `q[0]` of an empty queue still raises `IndexError`, with
  `deque index out of range` (#715).
- With `unresolved = "report"`, an effect boundary judging reads (`reads-targets` or
  `read-universe`) also reports the reads it cannot judge: a read of a name its read entries name on
  an object of unknown class (`unresolved-reads:<attr>`), and a read under a name heki cannot read
  (`getattr(x, name)`, `hasattr`, a `__dict__` or `vars()` key heki cannot read, the `__dict__` used
  whole) on an object that may be of one of their classes or of unknown class (`unresolved-reads:*`)
  (#701).
- With `unresolved = "report"`, a call that may run more functions than heki follows (eight: the
  implementations of a method, the getters of a property, the values of a table or of a name) is
  judged when the boundary's `allowed-callees` names every one of them, so a runner over a table of
  many allowed steps no longer reports an unresolved call. A value outside `allowed-callees`, or one
  heki cannot list, keeps the call unresolved (#702).
- A value bound to one of more than eight named objects (a table of many functions, a name bound on
  many branches) keeps every one of them, up to 256 (the most entries a table keeps), instead of
  losing its type. A call through it is still not followed past eight functions (#702).

### Fixed

- `unshielded-cleanup-checkpoint` takes a cancel scope named by the module that defines it
  (`anyio._core._tasks.CancelScope`, `trio._core._run.CancelScope`, and the `move_on_*` and `fail_*`
  functions there) as the shield the public name is. (#666).
- `OPT103` reports `self.text += piece` for more pieces: `"".join(...)`, `"...".format(...)` with
  text beside its field, `"..." % scalar`, and `str`, `repr`, `ascii`, or `format` of a value of a
  builtin type are exact `str` values. `str(x)`, `repr(x)`, `ascii(x)`, `format(x)` of a value of
  unknown type, a lone-field `"{}".format(x)`, an f-string field, and concatenations of such pieces
  are reported at the heuristic tier: another class's `__str__` / `__format__` may return a `str`
  subclass that overrides `__radd__`, which the open premise `exact-type` names. The same exact
  types apply wherever the Soundness lane reads the piece, for example the right operand of `OPT103`
  on a local `bytes` or `tuple`, and `OPT101` / `OPT102` operand checks (#655).
- A static or class method a project protocol declares, called on a value typed with the protocol
  (`h.build()` with `h: Host`), is now matched like an instance method: a `call-owners` target
  `Impl.build` and an effect boundary's `call-targets` cover the call when `Impl` and its subclasses
  alone implement the protocol, and `allowed-protocols` naming the protocol allows the call, and a
  reference handing the method on, also for a generic protocol (`Host[T]`). heki took the protocol
  from the method's first parameter, which a static method does not have and a class method binds to
  the class; it now takes it from the receiver (#635).
- `EFF114` no longer reports a cycle closed by a call heki could not resolve: each call of a cycle
  has as its targets every implementation it can run. A method found only by its name, such as a
  member of a protocol the receiver is typed with, closes no cycle any more, so a property that
  reads the same attribute of another object is not reported as a recursion. The way down from the
  `try` body to a cycle may still go through such a call (#670).
- A function that rebinds a function of another module through an import of its own (`import
  helpers` in the function, then `helpers.identity = list`) is seen rebinding it, as through an
  import of the module body: facts that need the function to stay as written (that it returns its
  argument) are no longer used (#623).
- A `with` block between the read of an attribute and the `return` that gives it counts as code that
  may rebind the attribute (`__enter__` and `__exit__` run there), so the function is no longer
  taken to return the attribute itself (#626).
- A star import after a definition, or on a path where the module leaves the name unbound, binds the
  name again when the imported module may define it (its `__all__`, or its public names; any name
  for a module heki does not read): calls and constructions through the name are no longer exact
  (#653).
- `heki check --diff` wrote the lines of a file declared Latin-1 (PEP 263) in UTF-8, so `git apply`
  and `patch` rejected a hunk holding a character outside ASCII; it now writes them in the file's
  encoding, as `--fix` writes the file (#678).
- `MUT101` reports a write in a Django model exact where nothing else is open: the catalog now says
  `django.db.models.Model` defines no attribute hooks (`plain_attributes_except`; its `pk` property
  stays open), so a store of an attribute the model's code sets is a plain one. A class-body field
  (`models.DateTimeField()`) stays a descriptor to heki (#444).
- `MUT112` follows a value stored at a constant key of a builtin `dict` or `list` and read back, as
  it follows a variable: `kwargs["headers"] = headers or {}`, then `kwargs["headers"]["X"] = "1"`,
  is reported, also through a display (`{"headers": headers or {}}`), `kwargs.get("headers")`, and
  branches. A store with another key, a deletion, a changing method, or a call the container is
  handed to between the store and the read leaves the read the container's item as before, and so
  does any call when others may hold the container (a parameter, or one stored elsewhere). A new
  object stored at a key of the caller's container where the key is missing (`if "s" not in opts:
  opts["s"] = {}`) stays the caller's state on every path and is not reported, like `rows =
  table[key] = []` (#656).
- A call of a class or function whose name may hold another object (a star import after the
  definition, `Base = make()`, `f = deco(f)`, `globals()` or `exec` in the module, a store from
  another module) is no longer typed as the definition's instance or declared return: it gives
  either class's instance when a star import binds the name to another project class, and no known
  value otherwise, so a method called on the result is no longer claimed exactly to run the
  definition's method. The same holds for the fields a frozen dataclass or `NamedTuple` call binds,
  for a member called on the class through its name (`Base.create()`), and for the completeness of
  such member calls. Another module changing the object a name holds in place
  (`lib.Client.register(x)`) no longer counts as binding the name again (#653).
- `EFF101` / `EFF105`: the chain a report shows (`related`) takes a branch the call's arguments
  allow: an `isinstance` dispatch on an argument that is a constant, an instance of exactly a class,
  or a value typed with a class no longer shows the branch the argument rules out (the MRO never
  decides a test of an ABC or a protocol against an argument). A call on the normal path is shown
  before one in an `except` handler or a `finally` body. The reports and their tiers do not change.
  (#642).
- `EFF101` / `EFF105`: output folds reports into one only when they reach the same blocking call;
  different helpers calling the same API are separate root causes; direct calls of the API still
  fold together. (#602).
- heki no longer claims a Django query exactly (`EFF103` and the other rules reading a call's
  catalog effects) when project code runs under it. A project `QuerySet` subclass that binds a name
  a query method looks up on the queryset (`get` reaches `filter`, `_fetch_all`, `__len__`; `acount`
  calls `count`) makes that method heuristic on any `QuerySet`, and a model whose `save` (or a
  method `save` reaches) may return without calling `super().save(...)` makes `create` and `acreate`
  heuristic. A subclass that only adds methods, and a `save` calling `super().save(...)` on every
  path, keep the exact claims. `models.QuerySet` and `django.db.models.manager.Manager` are now the
  catalog's `QuerySet` and `Manager`, so subclasses spelled that way are seen, and calls on their
  instances use the catalog's rows (#683).
- `heki check`, `inspect`, `recommend`, `snapshot`, `--watch` and the language server no longer
  overflow the stack on deep expressions: a chain of thousands of operators (`a + a + ...`, a union
  `C | C | ...` of thousands of classes) or calls and subscripts nested as deep aborted a debug
  build under a 1 MiB stack (a Windows main thread) from about 150 operands, and a release build
  somewhat later. heki now parses and analyzes on threads of its own with a 256 MiB stack, which the
  platforms map only as it is used, so the main thread's stack and `RUST_MIN_STACK` no longer
  matter; a parsed module is taken apart without recursion when dropped (#422).
- The continuous integration example in "Adopting heki" selects `'*.toml'` and `'*.pyi'` as well as
  `'*.py'`, so a pull request that changes only a TOML file listed in `include` or only a stub is
  checked. It now also says to run the whole project when a pull request deletes a configuration
  file, a stub or a module, since a deleted path has nothing to touch (#717).
- The `heki` pre-commit hook and the local hook examples pass stub files (`.pyi`) and every TOML
  file to `heki check --touched`; the local examples passed only `pyproject.toml`, `heki.toml` and
  `.heki.toml`, so a commit that changed only an included file did not run the hook (#717).
- `EFF102` and `EFF103` count a function a `concurrent.futures` pool runs: `executor.submit(fetch,
  url)` in a loop is a call of `fetch` on every iteration, as a direct call is, and
  `executor.map(fetch, urls)` calls it once per item of its iterables, also through a
  `functools.partial`. This holds on a `ThreadPoolExecutor`, a `ProcessPoolExecutor` and a value
  typed with their `Executor` base; an executor whose class heki does not know stays silent. A query
  run through a pool is reported as heuristic, since the pool may run it after the call returns. The
  pool's worker runs the function as `asyncio.to_thread` does, so its blocking calls do not block
  the event loop (`EFF101`), and a thread pool's changes to shared objects count (`MUT114`,
  `MUT202`). A new catalog key, `offloads_per_item`, marks an offloading API that calls its callable
  once per item of the arguments after it (#659).
- A function run in another process no longer counts as changing the caller's objects: a
  `ProcessPoolExecutor`'s `submit` and `map`, `anyio.to_process.run_sync`,
  `anyio.to_interpreter.run_sync`, and `loop.run_in_executor` with a process pool run it on copies
  of the arguments made by pickling, so what it changes of them, of module state, and of written
  fields stays in the child (`MUT114`, `MUT202`, `MUT110`, the shared state `heki inspect` shows),
  while its queries and clients per item still count (`EFF102`, `EFF103`). `run_in_executor(None,
  ...)` runs it on the loop's default executor, a thread pool. Where heki cannot tell a thread pool
  from a process pool (a value typed `concurrent.futures.Executor`, an executor of a class it does
  not know), the changes count but no exact report rests on them. Two new catalog keys say where an
  offloading API's worker runs: `offloads_to` and `offloads_executor_arg`, which replaces the
  `executor_arg` key of `[[calls_unawaited]]` rows (#709).
- A call of a module global bound to a `functools.partial` object (`MARK: Final = partial(mark,
  deep=True)`, then `MARK(field)`) calls the function it holds, read in the module, through an
  import, or on the module (`helpers.MARK(field)`). A partial object of a class constructs it, and
  one of either of two functions calls either. The keywords the object holds count as values the
  call does not show, as for a table of partial objects. A partial object holding a positional
  argument, and a global another module or a `global` statement binds to a value heki does not know,
  leave the call unresolved as before (#519).
- A factory returning a tuple of functions (`return first, second`, nested functions or names of the
  module, with no annotation or one naming no class for the items such as `tuple[Callable[[Field],
  None], ...]`) gives them by position: `first, _ = helpers()` and `helpers()[0](field)` call the
  function at that place. Returns giving different tuples, and a tuple with a `*` item, give nothing
  known (#519).
- A heuristic `EFF101` or `EFF105` report at a `with` statement entering a catalogued context
  manager (`with fsspec.open(path):`) or at a generator expression no longer lists the open premise
  `never-reached`: heki took every such site for one no path reaches (#716).
- The `value` of an enumeration member is no longer typed when a class along its MRO binds
  `_missing_` (a member it makes may hold any value), `value`, or `_value_` (also `self._value_ =
  ...` in `__init__`), which could give it the mixed-in data type when it held something else.
  (#694).
- A class-body name that starts and ends with one underscore but is no `_sunder_` name (`_`, `__`)
  is a member of its enumeration, as Python makes it. (#694).
- A call through a `Protocol`, a class hierarchy, or a union now runs only the methods whose
  parameters can bind its arguments. A structural implementation of a protocol whose method takes
  other parameters (`Client.execute(operation, arguments, body)` for a `step.execute(state)` call)
  no longer brings its effects and its unresolved calls into the caller. A call that unpacks with
  `*`, or with `**` a mapping heki does not build, keeps every method it might bind, a call none of
  them can take keeps them all, and a method a decorator may replace, or one defined on another path
  with other parameters or as a static or class method, is kept too. (#696).
- Method calls on a value of a `TypedDict` class resolve to the `dict` methods it runs: such a value
  is a plain `dict` at run time. `get`, `keys`, `values`, `items` and `copy` read it (`copy()` gives
  another value of the class), and `setdefault`, `update`, `pop`, `popitem`, `clear`, `|=` and `del`
  change it in place; `td |= other` keeps the value's class. This holds for a subclass, for
  `total=False`, for a generic `TypedDict` and for `typing_extensions.TypedDict`. A `TypedDict` made
  by a call (`TypedDict("Name", {...})`) is still no class heki reads (#411).
- A class deriving from `typing_extensions.NamedTuple` gets the methods of a `typing.NamedTuple`
  class (`_replace`, `_make`, `_asdict`, `_fields`, `_field_defaults`), and an instance of any
  `NamedTuple` class has the methods of a `tuple` (`count`, `index`) (#407).
- A value annotated `concurrent.futures.Future[T]`, `asyncio.Future[T]` or `asyncio.Task[T]` holds a
  `T`: `result()` and `await` give it, as for a future made by a call heki sees. A future without a
  type argument still gives no class (#407).
- The items of a `NamedTuple` instance's `_fields` are strings (#407).

### Documentation

- The README and the docs start page say first that heki checks what Python code does and runs next
  to Ruff and a type checker, not in place of them. The first example is now a dict that an
  `lru_cache` function returned, changed in place in another file (`MUT114`), and the comparison
  table is about using heki alongside Ruff, the type checkers, tach, and import-linter (#725).
- The README, the home page, and Coding Agents now say that `heki check --report-suppressed` in CI
  shows every inline `# heki: ignore` and `# noqa` that silences a report, next to the `CODEOWNERS`
  advice for `heki.toml` (#752).
- Getting Started has a section on `heki inspect` (experimental) with a sample of its text output
  (#752).

## [0.11.0] - 2026-11-28

### Breaking changes

- A `read-owners` or `call-owners` target `C.m`, and an effect boundary's `read-targets` or
  `call-targets` entry of that shape, now also matches a read or call through a value typed with
  a project protocol that declares `m` (`h.build()` with `h: Host`), when heki lists the project
  classes implementing the protocol, there is at least one, and every one of them is `C` or a
  subclass of `C`. A call also needs every method it may run to be a target, as through a base
  class. A protocol that another class implements too, or that no project class implements,
  matches nothing, and a protocol whose implementations heki cannot list stays with `MUT206` /
  `MUT207` (`unresolved = "report"`). `allowed-protocols` still allows the accesses through the
  protocols it names, and writes through a protocol are unchanged. New `MUT203`, `MUT204`, and
  `EFF201` reports where code reads or calls a target through such a protocol; a contract that
  lists both `C.m` and `P.m` reports such an access once, named by the target listed first, so a
  baseline may re-key those entries (same counts). An effect boundary's `allowed-callees` naming
  every method a call through a protocol may run now allows that call, as naming the protocol's
  declaration does. (#617)
- `unmatched-contract-entries` judges more entries (see Changed), so a configuration heki
  accepted before can now get warnings, and errors under `"error"`. (#616)
- On the corpus of 378 projects, the default output of 0.11.0 is that of 0.10.0: 275 reports, none
  added, removed, or changed. With every rule selected, no exact report changes, and the heuristic
  reports of opt-in rules go from 17,402 to 17,394 (5 fewer `EFF114` and 3 fewer `MUT112`); the
  other differences are heuristic `EFF103`, `EFF105`, and `EFF114` reports that move or change their
  text. The contract changes above apply only to projects that configure contracts.

### Added

- `include-overrides = true` on a contract, or in its `<kind>-defaults` table, makes an entry
  naming a method (`Class.method`, `module:Class.method`) in the keys that name places or
  callees also name the methods of that name in the project subclasses of `Class`, in any
  module: `allowed-*`, `forbidden-*`, and the `exempt-methods` patterns of the owner contracts,
  an effect boundary's `scopes` and `allowed-callees`, and the `invalidators` and
  `exempt-writers` of `invalidation`. Where the key covers nested scopes (`scopes`, or an entry
  ending in `{,.*}`), the overrides' nested scopes count too; a private name (`Base.__run`)
  names the method of `Base` only. The reports are those of the same contract listing every
  override by hand. Off by default, because it widens what a contract allows: a new subclass's
  override is allowed without a change of the configuration. An entry still has to name a
  method of `Class` itself under `unmatched-contract-entries`. (#615)
- `[groups]` (`[tool.heki.groups]` in a `pyproject.toml`) names a list of entries once: an entry
  `@name` in a list of a contract, of a `<kind>-defaults` table, or of another group stands for
  the group's entries, in order, at its place. The entries are written out before the tables
  are read, so the configuration reports and keys a baseline exactly as the lists written out.
  Only a whole entry that starts with `@` names a group; an `@` anywhere else is part of the
  entry. An unknown group and a cycle between groups (each with the chain of names), an empty
  group, groups that write more than 10,000 entries into one list, and a group name defined
  twice are configuration errors at their file and line. A group no contract uses is reported under
  `lint.unmatched-contract-entries`. (#618)
- `include = ["contracts/store.toml", ...]` in the main configuration file lists further TOML
  files of contract tables, their defaults tables, and groups, relative to the file that holds
  `include`, with no globs. The tables of a kind are the main file's, then each included file's
  in order; a table takes its own key, else its file's defaults table, else the main file's.
  `heki check`, `heki inspect`, `heki recommend`, `--watch`, and the language server read the
  included files and reload when one changes. A missing file, a rooted or drive-prefixed path,
  a file listed twice, the main file listed, `include` in an included file, and any other setting
  in an included file are configuration errors at their file and line. (#619)
- An unmatched-entry warning, and `written_at` of an entry of `heki recommend --output-format
  json`, name where an entry from an included file or a group is written. (#618, #619)
- The pre-commit hook passes every staged TOML file, and `heki check --touched` shows every
  report for a file the configuration includes and passes over a TOML file that is no part of
  the configuration. (#619)
- Every contract report points at where its contract is defined, and at the entry its target names:
  JSON `contract_locations`, SARIF related locations, and the language server's related information.
  The places are those the configuration files write (the main file, an included file, a defaults
  table, or a group). A contract table generated from another file can name the place of its rule
  with `source = "path:line"`, and of single entries with `entry-sources = { "<entry>" = "path:line"
  }`; those places are shown instead. Both are metadata only: matching, baseline keys, and the
  unmatched-entry check are unchanged. (#620)
- A warning about an entry that matches nothing names where the entry is written and where its
  contracts are, and `heki recommend --output-format json` gives them as `entry_at` and
  `contracts_at`. (#620)

### Changed

- `unmatched-contract-entries` judges more entries, so `heki check` may now warn about stale
  contract entries it accepted before (errors under `"error"`). Configuration warnings are not
  findings: baselines and the language server are not affected. (#616)
  - Braces are taken first. A `{...}` group without an empty alternative lists names and each
    is judged: `Base.{a,c}` is `Base.a` and `Base.c`, and the warning lists the ones that name
    nothing. This also applies to a dotted group in the holder of a `Class.attr` target, which
    was an error only when none of its alternatives named a class (#612). A group with an empty
    alternative is one name with its extensions: `m:f{,.*}` names something when `m:f` or a
    scope inside it does, and `pkg.zz{,.*}:*` when `pkg.zz` or a module below it does (a
    namespace package without `__init__.py` is not reported). Such entries were not judged
    before.
  - A glob holder is judged by the parts written out before it: `pkg.zz.*:*` needs a module
    `pkg.zz` or one below it, and `pkg.*.run_*` needs `pkg`. `*_helper` is still not judged.
  - The `read-targets`, `call-targets`, and `allowed-callees` of an effect boundary, the
    `producers` of `readonly-returns`, and the keys of `import-boundaries` are judged when an
    entry's first name is a module of the project. Entries naming code outside the project
    (`os.getenv`, `sys.platform`, `<stdlib>`) are still not judged.
  - An entry a group (`@name`) or an included file writes into a contract is judged by the same
    rules, and the warning names the group and the file and line it comes from.
  - `heki recommend --output-format json`: an entry of `unmatched_entries` has a new
    `alternatives` field, the names of a `{...}` group that name nothing.

### Fixed

- A call on an object the function constructs by calling a project class by name
  (`Notes().preview()`, `n = Notes(); n.run()`, `helper(Notes())`, and the `self` of the `__init__`
  the construction runs) runs only what the class's MRO finds, not the overrides of its subclasses.
  A helper calling a method on its parameter keeps the effects that only a subclass's override
  reaches with that parameter, so a caller passing an exact instance of the base no longer gets
  them, while a caller passing its own parameter, `cls(...)`, a factory's result, or a subclass
  instance still does. EFF101 no longer reports a production coroutine through a test double's
  override when the coroutine constructs the base class itself, and its witness chain prefers a path
  that runs for any argument. A construction by name is exact only when the class has no custom
  metaclass and no `__new__` on its MRO, nothing binds `__new__` on such a class after its body, and
  the module does not rebind the name. `heki inspect` shows the parameter of each subclass chain and
  the other parameters it needs (`via_subclasses[].param`, `also`). (#641)
- A module `__getattr__` bound to the hook a project function returns (`__getattr__, __dir__ =
  make_hooks(__name__, _EXPORTS)`, also `make_hooks(...)[0]` or a single hook) serves what that hook
  returns for a name, as a `def __getattr__` does: the function's parameters take the call's
  arguments, so a closure over the table serves what the table's value for the name gives. A hook
  (or a `def __getattr__`) handing the table's value to a function of its module that calls it past
  `isinstance` tests of strings or tuples (`return _load(name, _EXPORTS[name])`) serves what calling
  the value gives. A hook that stores into the module (`cache=True`), a table changed after the
  binding, and string or pair entries still leave the name unknown. A module-level table the module
  body changes in place after binding it is no longer read as a table. (#636)
- EFF114 no longer reports a process-boundary handler that returns its exit status through a module
  constant (`PYTHON_ERROR = 4`, `return PYTHON_ERROR`); a name bound more than once or to an open
  value is still reported. (#639)
- MUT108 no longer reports an in-place change of a frozen dataclass or `NamedTuple` field when every
  construction and copy of the class in the project stores an object that rejects the change there
  (`types.MappingProxyType`, `tuple`, `frozenset`, `range`, `frozendict`): the write raises and
  changes nothing. A field one construction fills with a dict, with a value of unknown class, or
  with a default is still reported. The container family table lists `range` and
  `types.MappingProxyType`. (#640)
- A `Class.attr` target whose holder is a brace of dotted alternatives
  (`pkg.{a.Base,a.Sub}.only_sub`) is no longer refused by `unmatched-contract-entries = "error"` as
  naming no class while it matches reads; it is judged by its alternatives (each one, since #616).
  (#612)

### Documentation

- The front page gives what heki does and how to try it first, then the details; the type
  checkers are named alike, and the sidebar follows the order a new user reads. A Design
  Philosophy page says where heki comes from and the principles it follows. (#630)

## [0.10.0] - 2026-11-27

### Breaking changes

- `EFF109` (`lock-reacquired-while-held`) and `EFF116` (`generator-never-iterated`) are on by
  default (see Changed), so a default run can show new reports. An exact `EFF109` report is an error
  and fails the run like any exact bug report; `EFF116` reports are warnings. (#605)
- `EFF101` (and the other rules that follow a call on a container item) now reports calls on the
  items of an attribute with a bare container annotation, of a `collections.deque`, and of
  `dict(a=x)` or `dict(**m)`, where it reported nothing. (#561, #575)
- On the corpus of 378 projects, the default output of 0.10.0 holds 275 reports where 0.9.0 held
  259. All 16 new ones are `EFF109` (6) and `EFF116` (10), exact, from the census set; nothing else
  in the default output changes. With every rule selected, the other changes are heuristic reports
  of opt-in rules, and one exact `MUT101` report moves to no report where a computed name may
  install `__setattr__` (#574). To turn the new rules off, write `ignore = ["EFF109", "EFF116"]` in
  `[tool.heki.lint]`, or run with `--ignore EFF109` or `--ignore EFF116`.
- Reports on what a name a module `__getattr__` serves holds or runs change where heki now follows
  the hook: `MUT205`, `MUT206`, and `MUT207` no longer report writes, reads, and calls on instances
  of a class based on it as on an object of unknown class, the contracts of the class (`MUT201`,
  `MUT203`, `MUT204`) judge them, and the rules that follow calls (`EFF101`, `EFF103`, ...) follow
  calls of the served function and the methods of a class based on the served class, exactly where
  the hook serves a named object. Where a module also binds the name under `if TYPE_CHECKING:`, what
  the hook serves now decides what a call runs, and an annotation naming the name still reads the
  `TYPE_CHECKING` import. (#581, #593)
- Writes, reads, and calls on the result of `importlib.util.module_from_spec(...)` and of a call of
  a `type[C]` attribute are judged on its class: `MUT205`, `MUT206`, and `MUT207` no longer report
  them as on an object of unknown class, the contracts of `C` (`MUT201`, `MUT203`, `MUT204`) judge
  them, and the rules that follow method calls (`EFF101`, `EFF103`, ...) now follow calls on such an
  object and into `C.__init__`. (#517, #582, #592)
- A write through a value that may be a class object, under a name built at run time that may be `__setattr__`
  (or another hook: `__delattr__`, `__getattribute__`, `__getattr__`, a copy hook), leaves the claim open, so
  an exact `MUT101` report on such a class is no report. `MUT115` says "may share" for a change below a copy
  of it. (#568, #574)

### Added

- `EFF118` (`unshielded-cleanup-checkpoint`, heuristic, off unless selected or `--heuristic`): a
  `finally` body, an `except` clause taking the cancellation, or an `__aexit__` that awaits a call
  reaching an AnyIO or Trio cancellation checkpoint (`anyio.sleep`, `to_thread.run_sync`, a lock's
  acquisition, `Event.wait`, a memory stream's `send`, their Trio counterparts, ...) with no shield
  on the way. In a cancelled scope the await raises the cancellation and the rest of the cleanup
  does not run. The report names the checkpoint and the calls down to it. `CancelScope(shield=True)`
  and `move_on_after(..., shield=True)` on the way, a project function whose checkpoints are all
  shielded, a branch the call's constant arguments never take, a lock made with `fast_acquire=True`,
  the re-delivery idiom (`await lowlevel.checkpoint()` last), and a function every call of which
  runs it shielded are not reported. The catalog gains a `checkpoint` effect and a `cancel_scope`
  key. (#594)
- A JSON Schema for every JSON format heki writes, in `docs/schemas/` and published at
  `https://heki.koxudaxi.dev/schemas/<name>.json`: the diagnostics of `heki check --output-format
  json` (`check-1`), the file of `--report-suppressed` (`report-suppressed-1`), the summary snapshot
  (`summary-snapshot-1`), the Ratchet baseline in each version heki reads (`baseline-1`,
  `baseline-2`, `baseline-3`), `heki inspect` (`inspect-1`, and `inspect-imports-1` with
  `--imports`), `heki rule` (`rule-1`), `heki assumptions --json` (`assumptions-1`), and the object
  a failed command writes with `--output-format json` (`error-1`). `heki check
  --output-format-json-schema <name>` prints one, and the new [Output
  Formats](https://heki.koxudaxi.dev/output-formats/) page lists them and says how their versions
  change. The schemas are derived from the types that write the output, and tests check the real
  output of every format against them. No output changed. (#591)

### Changed

- `EFF109` is a default exact rule at error severity: a report is exact when the lock is of a
  non-reentrant class no project class changes the acquisition of (`threading.Lock`, `asyncio.Lock`,
  or a class the configuration names), it is held on every path to the call, both sides name it the
  same way, and every implementation of each call on the way attempts the acquisition whenever it
  returns. A report is heuristic where one of these is open (a branch around the acquisition in a
  helper, a method a subclass overrides, a decorator that may replace the helper, a project class
  derived from the lock class). A helper that gives its caller's lock back is followed: the caller
  no longer holds it after the call. `anyio.Lock` stays out of the rule: it raises on a second
  acquisition by the holder instead of waiting. (#605)
- `EFF116` is a default exact rule at warning severity (a generator whose body never runs shows in
  the first test that uses it): a report is exact when every function the call runs is a generator
  function bound once and they are every implementation it can run, and heuristic where the name is
  bound to more than one definition or the receiver is typed by a protocol. (#605)
- Neither rule is experimental any more. (#605)
- `heki recommend` (experimental), text output: after the takeaways (below), a new section, "Types the code
  already keeps", which lists the exact read-only parameter groups (the first 3 by rank, every group
  with `--all`, the heuristic ones last with the premises they leave open), what each group states,
  its guards, and whether a type checker is configured. "Rules worth enabling here" comes next and
  ends with the `heki check --extend-select` command that shows the reports it counts; a rule that
  runs now says that naming it adds its heuristic reports, and the rules without reports are counted
  on one short line (`--all` names the heuristic ones; the `MUT103` line shows with `--all` or a
  saved summary snapshot). In "What heki cannot see", the source-root lines come first, library
  names whose trial would change a report come before the others, which are counted, and unresolved
  calls in test code come after the rest. "What keeps reports heuristic" moves after the contract
  candidates. The hint at the end of a clean `heki check` names the parameter types. The JSON object
  is unchanged but for `content`. (#578)
- `heki recommend` (experimental), text output: the report starts with at most three numbered
  takeaways, before "Reports now", in place of "Start here": the quickest safety win (the rule the
  block enables with the most exact reports of a bug, with its `heki check --extend-select`
  command, or else the exact report of a bug shown now that names the fewest other places), the
  smallest wall for a coding agent (the contract block that, with `fail = true`, guards the most
  code an edit could cross it from), and the biggest blind spot (a source root the block adds, or
  else the part of "What heki cannot see" with the most calls that a catalog entry, a request for
  one, or an annotation removes). Each line names the section that backs it; a source root comes
  first, a kind with nothing behind it has no line, and `--all` starts with the same lines. The
  JSON object is unchanged but for `content`. (#604)
- Calls on what common standard library functions return are resolved by the class of the result:
  `subprocess.run` gives a `subprocess.CompletedProcess`, `os.stat`, `os.lstat`, `Path.stat` and
  `Path.lstat` an `os.stat_result`, `re.compile` a `re.Pattern`, `logging.getLogger` a
  `logging.Logger`, `threading.current_thread` and `main_thread` a `threading.Thread`,
  `importlib.import_module` a `types.ModuleType` (calls on it stay unresolved), and `os.getcwd`,
  `os.getcwdb`, `json.dumps`, `Path.read_text` and `Path.read_bytes` a `str` or `bytes`.
  `os.path.abspath`, `realpath`, `relpath` and `expanduser` give a path of the kind they are passed,
  `shutil.copy` and `copy2` one of the kind of their destination, `shutil.copytree` the destination
  itself, and `urllib.parse.urlparse` a `ParseResult` or a `ParseResultBytes`; an argument heki
  knows nothing of gives no class. `heki recommend` counts fewer unresolved calls. (#614)

### Fixed

- An attribute annotated with a bare container class (`self.handlers: list = []`, also `dict`, `set`
  and `deque`) keeps the class of its items from the stores into it
  (`self.handlers.append(Handler())`), as it does without the annotation, so a call on an item in
  `async def` reports like one on `list[Handler]`, also when other modules and subclasses store into
  it. `deque()` and `deque(items)` now give the items they hold, as `list(...)` does.
  `deque(iterable=items)` and `enumerate(iterable=items)` read the keyword, `dict(a=x)` and
  `dict(**m)` hold the entries they are given, and an iterable that `*` or `**` unpacking may pass
  leaves the items unknown where it read as empty. (#561, #575)
- A name a module binds no other way (or only under `if TYPE_CHECKING:`) but serves from its
  module-level `__getattr__` is what the hook returns for that name, where heki can follow it: a
  branch testing the name against the literal (`if name == "Base":`, `name in ("Base", "Model")`,
  also negated), or a value read from a module-level dict by the name (`_EXPORTS[name]`,
  `_EXPORTS.get(name)` with an `is None` test), also called (`_EXPORTS[name]()`). A call gives what
  the function of the module returns by its declarations: a class it defines in its body, also
  behind `functools.lru_cache`, or the class object its return annotation names. So `from pkg.lazy
  import Base` and `pkg.lazy.Base` are that class, a class based on it has its methods (`obj.copy()`
  returning `Self` is typed), and calling it constructs it. A served class object of a class or a
  subclass (`-> type[Base]`) types calls as a `TYPE_CHECKING` import does, with heuristic targets. A
  hook heki cannot follow (`importlib.import_module`, `getattr`, a `return` of anything else or of
  different objects for one name, a factory another module defines), a module caching what it serves
  in `globals()`, and a module whose hook another module may change (it rebinds the table, the
  factory, or the hook, or stores into the module under a name heki cannot read) leave the name
  unknown, as before. (#581, #593)
- A standard library call returns the class its declared return type names, through the catalog's
  `return_type`: `importlib.util.module_from_spec(spec)` gives a `types.ModuleType`, also when
  `importlib.util` is imported inside the function, under another name, or the function is imported
  by name. A custom loader's `create_module` may return another object; the declaration wins in the
  Advisory lane, as an annotation does. (#517, #582, #592)
- A call of a value declared `type[C]` constructs a `C` whatever holds the value: an attribute
  annotated in `__init__` (`self.field_type: type[Field] = field_type`) or in the class body, read
  on `self` in the class or in a subclass or on another instance, or stored from such a parameter,
  as a parameter `field_type: type[Field]` already did. Keyword unpacking in the call (`**{...}`)
  changes nothing. The call runs the class's constructor (an effect boundary sees what `__init__`
  does), and it constructs the object, so `fresh-objects = "allow"` allows a write on it. A call of
  any other value an attribute declares gives what calling that value gives, as for a parameter.
  (#517, #582, #592)
- A hook bound on a class after its body is no longer missed. A store through a value that may be a
  class object (`Child.__setattr__ = hook`, `setattr(Child, "__setattr__", hook)`, a helper handed
  the class, a class decorator or an `__init_subclass__` storing on `cls`, also in another module)
  now leaves the claim open when the name stored may be `__setattr__`, `__delattr__`,
  `__getattribute__`, `__getattr__`, or a copy hook. A constant name decides; a name built at run
  time (an f-string, `+`, `%`, `.format()`) counts only when the constant text at its ends may be
  the hook's (`f"__attr_{name}"` never is). A name of unknown value (a parameter, a loop variable
  over `dir()`, `vars()`, or a mapping's keys, a value read from data) binds no hook, and neither
  does code heki does not read (a class decorator outside the project, a call or a closure the class
  is handed to): exact claims now assume that a special method is bound under its own name by a
  store heki reads (R1), which gives up `setattr(cls, name, hook)` binding `__setattr__` through
  such a `name`. A store through a value heki establishes as an instance (`self`, what a class call
  makes, a parameter annotated with a class other than `type`) binds no hook, as Python looks
  special methods up on the type. `MUT115` says "may share" for a change below a copy of such a
  class, and `MUT101` no longer takes a write on it for a plain store. (#568, #574)
- `fresh-objects = "allow"`: new objects a function stores in one another stay new (`copied, part =
  Node(), Node(); part.parent = copied; copied.flag = True` is no longer reported) when the
  attribute write runs no code (for a pydantic model: no `model_config`, `Config`, or class keyword
  on a class the object may be), and so do the targets of an unpacked display (`a, b = X(), Y()`).
  Links are directed: keeping an object keeps what it holds, not the objects holding it. Storing
  `part`, or a value read out of it (`part.parent`, `-part` with a project `__neg__`,
  `registry[part]` with a project `__getitem__`), elsewhere, yielding it, capturing it, or handing
  it to a call that may keep it ends `copied`'s freshness, also where `part` came from a project
  function whose result holds itself; storing `copied` leaves `part` new. A store into an object the
  function did not make, or into one of its own that was kept before, still ends the freshness of
  what it stores. (#416, #567)
- `fresh-objects = "allow"`: a new object stored into a list, set, or dict that its holder's
  constructor made for it stays new (`copied = Node(); copied.children.append(part); part.flag =
  True` is no longer reported, and neither is the issue's `pass_factory`), through `append`,
  `appendleft`, `insert`, `add`, `setdefault`, and item stores that run no project code. The
  `__init__` the class runs must bind the attribute once, on every path, to a new display or
  `list()`, `dict()`, `set()`, and use `self` only to store attributes and to call
  `super().__init__(...)` into an `__init__` that does the same, with no store running a property's
  setter or other code. A shallow copy's lists, an attribute rebound or written by name before the
  store, a list kept or handed to a helper that may keep it, a constructor calling a method of
  `self` or a base replacing the namespace, and classes whose attribute access runs code stay
  reported. (#416, #588)
- A class statement unpacking a mapping of keywords heki cannot read (`class C(**options)`) may pass
  a metaclass, so the class's metaclass is unknown; the entries of a dict display with string keys
  count as keywords (`**{"metaclass": Meta}` passes `Meta`). (#416, #567)
- `fresh-objects = "allow"`: a construction keeps what the class's `__init__` keeps of `self`, its
  own or a base's reached through `super().__init__()` in another module: an `__init__` storing
  `self` somewhere older (`REGISTRY.append(self)`) or handing it to a helper that keeps it no longer
  gives a new object, so a later write to it is reported. A class with a metaclass other than `type`
  or `abc.ABCMeta`, a decorated `__init__`, or an `__init__` the project rebinds outside its class
  body gives no new object either. An `__init__` handing `self` to a helper that only stores
  attributes, and one of a class outside the project, keep nothing. (#589, #600)
- `fresh-objects = "allow"`: a container a constructor made for a new instance is no longer taken to
  be held by the instance alone when a base `__init__` reached through `super()` is rebound, when a
  star import of the module may bind `list`, `dict`, `set`, or `super`, after a slice store into it
  (`h.children[:] = part` iterates `part`), or after a write through `getattr(h, "__dict__")` or
  `object.__getattribute__(h, "__dict__")`. (#598, #600)
- The members of `unittest.TestCase` and `unittest.IsolatedAsyncioTestCase` are in the catalog: the
  `assert*` methods, `fail`, `skipTest`, `subTest`, `id`, `shortDescription`, the `setUp` and
  `tearDown` hooks, and the cleanup methods. A call such as `self.assertEqual(...)` in a test class
  is no longer an unresolved call, so these names no longer fill the "What heki cannot see" table of
  `heki recommend`. (#579)
- `open`, `io.open` and `pathlib.Path.open` give their result the file class its mode and buffering
  select, as CPython does: `io.TextIOWrapper` for a text mode, `io.BufferedReader`,
  `io.BufferedWriter` or `io.BufferedRandom` for a binary one, and `io.FileIO` for `buffering=0`. A
  mode or a buffering heki does not know gives a class with the members every file class has. The
  members `read`, `readline`, `readlines`, `write`, `writelines`, `seek`, `tell`, `truncate`,
  `flush`, `close`, `fileno`, `readable`, `writable`, `seekable`, `isatty`, `__iter__`, `__next__`,
  `__enter__` and `__exit__` are in the catalog with what they return (`read` gives `str` or `bytes`
  by mode). A call such as `f.read()` or `f.close()` on a file object, or `with open(...) as f`, is
  no longer an unresolved call in `heki recommend`, and the members that read, write, flush, seek,
  or close the file wait on the file system (`EFF105`) as `open` does. (#599)
- `MUT201`, `EFF201`, `MUT208`: a helper handed a target's container that writes an attribute of an
  entry of a project class (`set_attr_all(model.fields)` doing `for field in fields: field.name = v`
  with `fields: list[Field]`, also by handing each entry to a function typing it, `rename(field,
  v)`, or below one of the entry's attributes, `field.tags.append(v)`) no longer writes the
  container (`Model.fields`, "inside an item, through a helper"). The write is the entry class's
  (`Field.name`), judged by that attribute's contracts, as the same write made directly or through a
  helper handed the owner already was. An in-place change of an entry (`box["k"].add(v)`, `for group
  in groups: group.clear()`) and an attribute write on an entry heki ties to no project class
  (`fields: list`) still write the container. (#580, #590)
- `MUT110`, and every reader of what a call hands back as itself (`MUT108`, `MUT201`, `MUT205`): a
  project function returning what another project function returns of its parameter (`def
  forwarded(x): return identity(x)`) now hands the argument back as itself, through any number of
  such calls and across modules, by name, through an imported module (`ops.same(x)`), or by keyword.
  `change(forwarded(items))` with `items: Sequence[int]` is reported where the change runs. A
  function returning another parameter on some path, a copy (`list(x)`, `copy.copy(x)`), a method's
  result, or the result of a call cycle that never returns (`a(x)` returning `b(x)`, which returns
  `a(x)`) stays open. (#609)

### Documentation

- Feature pages group heki's capabilities by problem: State Ownership and Mutation, Async and
  Execution Effects, and Imports and Module Boundaries. Each lists the rules that run by default and
  the opt-in, heuristic, and experimental ones, the contracts that go with them, and an example.
  (#584)
- State Ownership and Mutation covers who may change, read, or call what, not breaking a value you
  borrowed or share, and single-use values, with a table mapping ownership, borrowing, move, and
  lifetime to the closest rules. Async and Execution Effects adds exclusive use and lock safety, and
  resource and cancellation lifetimes. (#608)
- Adoption recipes: blocking and database-write contracts for a web service, a layered application,
  and the `--report-suppressed` audit for agent walls. Prebuilt wheels need no Rust toolchain, and
  what stays stable on the way to 1.0 is written down. (#586)
- Rule Precision opens with the three outcomes, an exact report, a heuristic report, and no report,
  with one run of each. (#611)
- Rule Precision gains a "Rare failures" path: a rule with fewer than 10 exact reports in the census
  and holdout run can run by default with no false claim, a run-time oracle on generated programs,
  and at least two real bugs. The certifications table gets a "Real bugs" column, and
  `build_docs.py` checks it. (#585)
- Community files: code of conduct, security policy, contributing guide, issue templates, and a pull
  request template. (#610)

## [0.9.0] - 2026-11-26

### Breaking changes

- `forbidden-imports` of `import-boundaries` takes `module:name` with a glob in either part, as
  `allowed-imports` does: `"pkg.parser.*:_*"` reports `from pkg.parser.base import _helper` and
  not `from pkg.parser import jsonschema` (a submodule) or a public name. Where heki cannot tell
  whether the name is a submodule (`"xml:etree"` with `from xml import etree`), the import is
  `IMP202` under `unresolved = "report"` and not an exact `IMP201`. An allowed module or name and
  an `ignored-imports` pair carve it out; with `reach`, it is judged at the import of any module
  the walk reaches; a by-name import takes no name, so it never breaks a forbidden name. Before,
  such a pattern was a configuration error. (#534)
- `hasattr(obj, "NAME")` with a constant name is a read of `NAME` for `read-owners` (`MUT203`, and `MUT206` on an object of unknown class), as `getattr` is: it evaluates the attribute, and probing a capability by name is what such a contract refuses. A report says "with `hasattr`". (#535)
- A relative import that climbs past the top-level package (`from ... import x` in
  `pkg/sub/use.py`) names no module and raises `ImportError` when it runs. An `import-boundaries`
  contract with `unresolved = "report"` now reports it as `IMP202`, which gave no report before.
  (#536)
- A string value holding `*`, `?`, `[`, or `{` in an argument-list target is a glob matched
  against the whole string, as the names of targets are: `module="pkg.backend.*"` matches every
  backend module. A value that held one of these characters as plain text matched only itself
  before; write the character in brackets (`[*]`, `[?]`, `[[]`, `[{]`) to keep that. (#537)
- With `unresolved = "report"`, an `import-boundaries` contract reports under `IMP202` a call that
  may be `importlib.import_module` or `__import__` and that heki cannot tell from them: a method of
  that name on an object of unknown class (`loader.import_module("pkg.backend")`), and a call of a
  name that may be bound to one of them on some path (`load = importlib.import_module if flag
  else print`). Such a forbidden import passed unseen before. A contract that forbids only names of
  modules (`"pkg.parser:_*"`) reports no by-name import for them, as it takes no name; a call is
  still reported for its other restrictions (`relative-imports`). (#538)
- With `references = "reads"`, a class body or a module binding a name to a target (`model_type = backend.Model`, `Alias = Model`) is a read of it. The uses of a class attribute or a global are not all followed back to the target, so such a default escaped the contract. A local keeps its rule: its own uses count, and an expression statement nothing uses binds nothing. (#540)

### Added

- A `call-owners` target or an effect boundary's `call-targets` entry `*(...)` names every call
  passing the argument list's constants, whatever it calls: `'*(module="pkg.backend.*")'`
  reports `factory(module=BACKEND)` for a parameter `factory`, a method of an object of unknown
  class, and a library call, with `BACKEND = "pkg.backend.dataclass"`. A call heki binds to no
  project code passes the constants it writes as keywords (or in a `**` mapping the function
  builds). An argument list naming a parameter no function or class the target
  names takes is reported as an entry that matches nothing. (#537)
- A call target with a module part (`pkg:Kind`, `pkg:*`) also names the names the module imports
  from other modules, read or called through the module object, judged at the access:
  `targets = ["pkg:Kind"]` with `references = "reads"` reports `pkg.Kind.A` after
  `import pkg.fmt` (which binds `pkg`), and no longer warns that the entry names nothing. An
  import of the name and its uses are judged at the definition, as before. (#539)
- `fail = ["IMP101"]` in `[lint]` makes the reports of the rules it lists fail `heki check` and
  `--watch` (exit code 1) whatever their tier and severity, as `fail = true` does for a contract:
  a new import cycle fails the run while other warnings and heuristic reports stay advisory. A rule
  is named as `select` names it (a code, a name, or a prefix), a report a baseline records or an
  inline suppression hides does not fail, and a rule that names none is a configuration error.
  (#559)

### Changed

- A call of a value read from a table of `functools.partial` objects (`self._policy[kind](...)`
  of `{"row": partial(Field)}`, a module table, a list) calls their callables when no object
  holds a position, as a table of plain functions does: its effects are theirs, and its result
  is a new object for `fresh-objects` when every callable returns one. A function and a partial
  object may share a table. A partial object holding a position, and a table that something
  changes in place, binds again, or fills with a value heki does not know, still leave the call
  unresolved. (#425, first step)

### Fixed

- A `finally` body no path of its `try` enters again is no longer read as code that runs with nothing known: when the `try` body cannot raise, or every path in it leaves by `return`, the unreachable copy of the `finally` body is not built, so a parameter's annotation (and `self`) holds in the copy that runs. `MUT205` and `EFF201` no longer report a write or a call on an object of unknown class there. (#541)
- The builtin exception and warning classes (`BaseException`, `ValueError`, `OSError`, ...) are known classes: a parameter or local annotated with one, or a value built by calling one, is typed, so a write through its `__dict__` is no longer `MUT205` on an object of unknown class, and a call of one of its methods (`add_note`) is no longer an unresolved call. (#542)
- The annotation of a local names the imports of its own function: with `import types` inside the function, `module: types.ModuleType = ...` types `module`. A name the function binds more than once (two imports, an import on each branch, an import and an assignment) names no class. `importlib.util.module_from_spec(spec)` stays of unknown class, since a custom loader's `create_module` may return any object. (#543)
- A class method the catalog says returns `Self` gives the class it is called on: pydantic's
  `Model.model_construct(...)` and `Model.model_validate(...)` are an instance of `Model`, as
  `model.model_copy()` already was, so writes and reads through them are judged on that class
  instead of an object of unknown class. (#544)
- An attribute annotated with a type parameter of its class (`obj: T` in
  `class Site(Generic[T])`, `Protocol[T]`, or `class Site[T]:`, also `self.obj: T` in a method)
  holds the argument an instance's annotation gives at that position: with `site: Site[Schema]`,
  also through a type alias (`SchemaSite: TypeAlias = "Site[Schema]"`), `site.obj` is a `Schema`.
  An argument that may be `None`, a missing argument, and a wrapped parameter (`Optional[T]`) give
  no class. (#545)
- A name another module binds only under `if TYPE_CHECKING:` (serving it at run time from a module
  `__getattr__`) is the class that import names, as for a type checker: a class based on it has
  that class's methods, so `obj.model_copy()` of a model whose base is such a lazy re-export of
  `pydantic.BaseModel` has the model's class. A method found only through that base is never
  every target of the call, so a report resting on it is heuristic, and calling such a name
  (`pause(1)` for a `TYPE_CHECKING`-only `from time import sleep as pause`) is no call of the
  function the import names. A module that also binds the name at run time keeps that binding.
  (#546)
- `MUT201` and `EFF201`: a helper handed a target's container that changes an entry of it in
  place (`box["k"].add(v)`, also `names = box["k"]; names.add(v)` or through its own callees)
  writes the target at the call, as an item store on it does (an `indirect_item_mut` write,
  "inside an item, through a helper"). A method of the container changing an entry of its own
  `self`, called on the attribute's value, is an `item_mut` write at the call. A helper that
  leaves only the entry change to an allowed writer stays allowed. (#547)
- `MUT201` and `EFF201`: the entries a loop takes from `values()` or `items()` of a target's
  container (`for names in holder.box.values(): names.clear()`, also `for _key, names in
  holder.box.items()`), and the entry `get` returns, are entries of it: changing one in place is
  an `item_mut` write, as `holder.box["k"].clear()` is. (#548)
- `MUT201`: an alias of an object's `__dict__` that a nested function or lambda captures keeps
  its object (`namespace = node.__dict__`, then `def inner(): namespace["_mark"] = 1`), with or
  without an annotation, as a direct alias does: a key no target names is reported under
  `unlisted-dict-keys = "report"`, and the namespace of an object of unknown class is `MUT205`
  under `unresolved = "report"`. A nested scope rebinding it (`nonlocal`) keeps nothing. (#549)

## [0.8.0] - 2026-11-26

### Breaking changes

- `MUT114` no longer states its exact claim through a call that may run another implementation
  than the cached one: a method called on a value typed by a protocol whose one implementation in
  the project is cached, a class that may take the method from a base heki knows nothing of, or a
  name the project binds to another object. The report is heuristic with "Every implementation"
  open (`incomplete-targets`), as for `EFF101`, and the rule page lists that premise. A cached
  method called through a name bound to the bound method (`parts = self.parts; parts(v)`) is
  heuristic too. An exact report that turns heuristic is not a new finding for a Ratchet baseline,
  but it no longer fails the run by itself: a heuristic report counts as a warning. (#504)
- A method without a return annotation whose every return gives one class gives a call on an
  instance that class, as an unannotated function has since 0.7.0: a construction (`return
  Store()`), or an attribute of `self` (`return self._db`, also awaited of an `async def`) that only
  the class's own methods bind, through `self`, to instances of one class. A store through
  another receiver or from another module, a store of `None` or of another class, an annotation
  allowing `None`, a store of the attribute through a receiver of no known class anywhere in the
  project, and a subclass binding another class keep the call open. Overrides count: the call
  takes the class only when every definition it may run agrees, and otherwise the annotation of
  the definition the class finds, as before. Calls through `super()` and property reads are
  unchanged. Reports that follow from these calls now appear, so a rule that was
  silent on code of this shape (`EFF101`, `EFF103`, a `blocking-fs` boundary, `MUT201`) may report. (#486)
- A call of a value annotated `Callable[..., T]` or `Callable[[...], T]` gives a `T` when `T` is
  one class (or one class object): a parameter, a local, a return annotation of a function or a
  method, an attribute, a property, and a global, also in another module than the call. Receiver
  typing follows the result, so calls and writes on it resolve and contracts judge them
  (`self.resolver = self._resolver_class()()`, then `self.resolver.resolve(...)`). A `T` that may
  be `None` (`T | None`, `Optional[T]`, `Union[T, None]`, an alias or a bound type variable of such
  a type), a union of classes, an unbound type variable, `Any`, `object`, and a bare `Callable`
  give no class. The call of the callable itself stays unresolved. Reports that follow from these calls now
  appear, so a rule that was silent on code of this shape (`EFF101`, `EFF103`, `MUT201`, a
  `blocking-fs` boundary) may report. (#513)
- `isinstance` narrows a value under every name of it: the target of an assignment expression
  the test reads (`isinstance(v := x.source, Model)`) and a copy of the value are of the tested
  class in the code the test guards, whatever class the value had before. A read of a contract
  target through such a name that was `MUT206` (an object of unknown class) is now `MUT203` /
  `MUT204`, and one on a value of an unrelated known class that reported nothing now reports.
  (#522)
- An assignment expression in a comprehension or generator expression binds the enclosing
  function's variable with the class of its value (PEP 572), where the comprehension has a scope
  of its own (a list comprehension before Python 3.12, a generator expression in every version):
  a read of it in the comprehension after the store, the items built from it, and a read in the
  function after the comprehension ran have that class, also as an `isinstance` check in the
  comprehension narrows it. A variable another nested function stores too (`nonlocal`) stays
  unknown. Reads that were `MUT206` become `MUT203` / `MUT204`. A project whose configuration file
  sits outside the project root reads `requires-python` from the root's `pyproject.toml` since
  0.7.0 (#491), so it may target 3.11 where it took the default version before: that is how a list
  comprehension of this shape lost its class between 0.6.0 and 0.7.0. (#523)

### Added

- `heki inspect` (experimental) shows `registered`: for a function that a lookup by name (`getattr(self, <name>)`) may select, each registration that reaches it through a table of callbacks and an adapter that fills arguments by signature, with the parameter bound to the registering object and its class, the condition on the name, the sites on the way, and what the function changes of that parameter under the context. The contexts are advisory: no other fact, report, or fix assumes them. The language server keeps the facts they are joined from current.
- `fail = true` on a contract table (`write-owners`, `read-owners`, `call-owners`, `effect-boundaries`, `readonly-returns`, `invalidation`, `import-boundaries`) makes the reports of that contract fail `heki check` and `--watch` (exit code 1), whatever their tier and severity. Other warnings and heuristic reports stay advisory, so a project can gate CI on its architecture walls without `fail-on = "warning"` and a baseline holding every other report. A report the baseline records or an inline suppression hides does not fail the run. A `MUT202` report is of the `readonly-returns` tables naming a producer the changed value may come from: all of them when the change reaches the producer's result itself, only the ones with `deep = true` for a change below it. Without the key (or with `fail = false`) nothing changes; the outputs, the rules' severities, and their tiers are the same. (#509)
- A defaults table per contract kind: `[tool.heki.call-owners-defaults]` (`[call-owners-defaults]`
  in `heki.toml`), and one for `write-owners`, `read-owners`, `effect-boundaries`,
  `readonly-returns`, `invalidation`, and `import-boundaries`. Its keys apply to every table of
  that kind that does not set them, so a configuration of hundreds of tables writes a repeated
  value once. A table's own key overrides the default, a list replaces it whole, and `name` and
  `targets` cannot be defaulted. The reports are those of the expanded tables, and `heki
  inspect` and `heki recommend` read the effective values. See
  [Defaults for the tables of a kind](https://heki.koxudaxi.dev/configuration/#defaults-for-the-tables-of-a-kind). (#511)
- `heki check --snapshot PATH` makes `MUT103` compare with the summary snapshot at `PATH` instead of `.heki-summary-snapshot.json` at the project root, so CI can compare a pull request with a snapshot generated on its protected base branch without committing snapshot JSON. A path that is missing or unreadable, a file that is not valid JSON or not a snapshot, a snapshot of an unsupported version, and a run in which `MUT103` is not enabled exit with code 2. `--snapshot` cannot be combined with `--watch`. Without the option, the file at the project root is read as before. (#507)
- The Agent Skill has a reference, `references/contracts.md`, for drafting and changing
  contracts: keep walls thin, start from `heki recommend` and `heki inspect`, declare the wall the
  team wants with `fail = true` on the table and an actionable `message`, record the code that already
  crosses it in a Ratchet baseline rather than in `allowed-*`, and never weaken a wall without the
  maintainer's approval. `heki skill install` installs it.
- `heki check --generate-prompt` tells the model never to make a run pass by widening a contract,
  adding a suppression, or growing a baseline, and to draft a thin wall with a baseline for old
  violations. The Coding Agents page has the workflow and a review checklist for contract changes
  from agents.
- `heki recommend` adds a note when it lists contract candidates: they are invariants the code
  keeps today, not architectural intent, to adopt only where the team wants the wall. (#510)
- `heki check --report-suppressed <PATH>` writes the reports that inline suppressions
  (`# heki: ignore[...]`, `# noqa: ...`, a bare `# noqa`) hid to a JSON file, next to any
  `--output-format`. Each entry names the hidden report (rule, file, function, the target of its
  baseline key, position) and the suppression that hid it (kind and position), so CI can diff the
  file against a protected base ref and fail on a newly hidden report. It covers what the run shows
  (`--touched`, files in PATHS), and a baseline changes nothing in it. See
  [Continuous integration](https://heki.koxudaxi.dev/adoption/#auditing-inline-suppressions). (#506)

### Fixed

- A glob alternative may be empty, as in a shell's brace expansion: `pkg.run:outer{,.*}` names
  `outer` and every scope nested in it, where `outer` names `outer` alone. It works wherever a
  configured text is a glob (contract patterns, `exclude`, `per-file-ignores`). The configuration
  page now says which keys need a function's nested scopes named at all: `scopes` and
  `allowed-callees` cover them already, and `allowed-*` covers the ones `attribution` attributes
  to the function. (#512)

### Documentation

- The README and the site's home page have "Try it in 5 minutes": `uvx heki==VERSION check`, then
  `heki recommend` with an excerpt of its report on a sample project where `heki check` finds
  nothing (`tests/sample_service/`, checked by `e2e_readme_examples.rs` so the excerpt cannot go
  stale), then the hook, CI, and a Ratchet baseline. The pre-release note now says how to start
  safely: pin the version, record a baseline, use `--touched` in the hook.
- The contract example says that contract reports are heuristic, so a broken contract does not fail
  the run unless `fail-on = "warning"` is set, and shows the run's last line saying so. A new
  section, "Architecture walls for teams and coding agents", shows a `heki.toml` with `fail-on`, a
  contract with a `message`, a `CODEOWNERS` entry, the Claude Code Stop hook, and `heki inspect`.
  The `OPT` rewrite section is shorter and links Fixes and Safety for the `collections.deque`
  example.
- Adopting heki starts with three starter recipes: adding heki to an existing project in one pull
  request (a pinned version, a Ratchet baseline, the pre-commit hook, a CI step), an async web or
  database service (the default `EFF101` and `EFF103`, and how to choose among `EFF105`, `EFF106`,
  `EFF107`, `EFF109`, `EFF110`, `EFF115`, `EFF102`, and `EFF117`), and walls for a team or a coding
  agent (`write-owners`, `effect-boundaries`, and `import-boundaries` in `heki.toml` with `fail-on =
  "warning"` and `CODEOWNERS`). The CI section pins the version and says why code-scanning alerts
  take a second run.
- The pages' `heki==VERSION` pins (README, home page, Adopting heki) are rewritten at each release
  by `scripts/set_release_versions.py`, as the pre-commit `rev:` lines are, and
  `scripts/build_docs.py --check` fails on a pin that differs from the workspace version or sits in
  a page the release does not rewrite. Every `rev:` of a heki hook repository is rewritten, not only
  a page's single one, and another hook's `rev:` stays. (#508)
- The README and the site's home page are shorter and plainer (README 441 to 359 lines, home page
  368 to 311), and each point is made once: the comparison with Ruff and the type checkers, the
  contracts, the setup for teams and coding agents, and one pre-release note that covers exact,
  heuristic, and experimental features. Installation comes right after the examples. The
  contracts section shows one `heki.toml` with `fail-on` and a `message`, and the report it gives.
  "Why heki?" and "Fast, quiet, and easy to adopt" are folded into the other sections.
- The Coding Agents page has "The whole setup, end to end": a `heki.toml` with `fail-on = "warning"`, today's findings in a Ratchet baseline, `CODEOWNERS` for the files that decide the checks, a GitHub Actions workflow that runs the walls and compares the pull request with its protected base branch (`--report-suppressed` for new inline suppressions, `--snapshot` for `MUT103`), the Claude Code Stop hook, and `heki skill install`. The Adopting heki page links it.
- The README and the home page say where heki sits next to Ruff, ty, mypy, and Pyright and what it adds for coding agents, and their pre-release note names what is ready for pull request checks (the default exact rules with a Ratchet baseline) and what is experimental (`heki recommend`, `heki inspect`, `heki skill`, `heki check --generate-prompt`). The package classifier is `Development Status :: 3 - Alpha`, and the package description no longer calls the whole tool experimental.

## [0.7.0] - 2026-11-26

### Breaking changes

- A Ratchet baseline entry records how many of its sites were heuristic (`heuristic`, left out when none were), and allows the claims it recorded and no stronger one: a run regresses when it finds more sites than `count`, or more exact sites than `count` less `heuristic`. A recorded heuristic report that is exact now (after a change of the code, or after an upgrade in which heki proves it) is a regression once; an exact report that turns heuristic passes, and `--update-baseline` shrinks the entry to it. `--update-baseline` writes `version = 3`, which heki 0.5.0 and earlier refuse instead of ignoring the field: update heki everywhere the baseline is read before committing a rewritten one. A baseline of version 2 is compared as before, with a note, until `--update-baseline` rewrites it: run it once on the whole project, since a run over part of the project refuses to rewrite the file. (#437)
- An exact `EFF101` or `EFF103` report is keyed in a baseline by the last call of the shortest call chain, as its heuristic report is, so that adding or removing a branch on the way keeps its entry. Its message and its JSON `target` still name the call every implementation runs. A baseline of version 2 keeps the call the report names, so its entries still match until `--update-baseline` rewrites them with the new key. (#437)
- A path made from a `pathlib.Path` is a `Path` to heki, so a file system call on it is followed. This covers the methods `joinpath`, `with_name`, `with_stem`, `with_suffix`, `relative_to`, `resolve`, `absolute`, and `expanduser`, the operators `/` and `/=` (`path / "a"`, `"a" / path`), the property `parent`, `Path.cwd()` and `Path.home()`, and the items of `iterdir`, `glob`, `rglob`, and `parents`. Before, `output.joinpath("a.py").open(...)`, `(output / "a.py").open(...)`, and `path.parent.exists()` were not reported by a `blocking-fs` boundary or by `EFF101`. Reports that follow from these calls now appear, so a boundary that was silent on code of this shape may report. (#435)
- A function without a return annotation (or annotated `Any` or `object`) whose every `return` is a call giving an instance of one class, or awaits one, gives its callers an instance of that class, as `-> Class` would: `return Path(name)`, `return Store()` with `Store` of the same module or imported from another, `return models.Store()`, and a local bound to such a call. Before, `make(name).exists()` and `store().save()` on such a factory were calls of unknown type, so a `blocking-fs` boundary, `EFF101`, and the other rules did not follow them. Returns of different classes, `None` on some path, a parameter, an attribute, or a display still give no class, and neither does a class name another module rebinds. Reports that follow from these calls now appear: for example `EFF101` on `make().execute(...)` where `make()` returns `sqlite3.connect("app.db")`, `EFF109` on a lock a factory returns, and `MUT201` / `MUT203` on an instance a factory constructs. Methods (#486) and a function returning what such a function returns (#487) are not covered yet. (#436)
- An `IMP201` report of `from m import n`, where `n` is a name of `m` and not a submodule, names `m.n` as its target (#457), so a Ratchet baseline entry holds the name: swapping an allowed name for another of the same module is a new report. An entry of the module, as earlier baselines wrote it, keeps covering the names of its module that have no entry of their own, until `--update-baseline` rewrites it per name. `allowed-imports` and the imported side of an `ignored-imports` pair take `module:name` for a boundary that allows exactly one name across it (`"app.model.field_name:PydanticFieldNameResolver"`).
- A `heki.toml`, a `.heki.toml`, or a `--config` file that is not a `pyproject.toml` now takes the project metadata (`requires-python`, the project name, the declared dependencies, and the workspace tables) from the `pyproject.toml` at the project root, not from the one in its own directory. The same file gives the same reports wherever it sits. A configuration file kept in a subdirectory such as `scripts/` used to run without that metadata; it now sees it, so its reports can change. (#463)
- `heki check --touched` (and files given as paths) states what it looked at. With a baseline it shows every Ratchet regression and fails on it, wherever it is, since an entry counts every report of its key; it still judges only the stale entries of the touched files and of the reports that touch them. Without one, it ends with a note counting the reports that would fail the run and are not shown (on stderr in every output format, JSON included), and a run that passes ends with `No reports in or through N touched file(s) (M file(s) analyzed).` or, with a baseline, `No Ratchet regressions in M file(s).` instead of `All checks passed`. A change can add a report in a file it left alone without a call chain through it (a re-export, an annotation another module relied on), which no run over touched files can tell. (#442)
- Naming a configuration file in `--touched` or PATHS (`pyproject.toml`, `heki.toml`, `.heki.toml`, or `hatch.toml` at the project root, `--config`, the summary snapshot, or the baseline) shows every report, as a run without `--touched` does; `--fix` still rewrites only the named Python files. The pre-commit hook of this repository also runs on a staged `pyproject.toml`, `heki.toml`, or `.heki.toml` at the root. (#442)
- `unlisted-dict-keys = "report"` no longer treats the keys a forbid-only contract matches as
  named by it (#462). A `write-owners` contract with `forbidden-writers` and no `allowed-writers`
  or `exempt-methods` allows no writer, so a write of `_new` that its glob target (`Field._[!_]*`)
  matches is reported by the contract that lists keys, as it is without the forbid-only contract.
  A contract with allowed writers still names the keys its targets match.
- A `write-owners` or `effect-boundaries` target that is a `__dict__` key of a class is matched
  by a write of the key, not by a read through the namespace (`field.__dict__.get(KEY)`): a key
  nothing writes never exists, so the entry is reported by `unmatched-contract-entries` (#468). A
  `read-owners` target is still matched by such a read.

### Added

- `EFF117` (`unlocked-write-of-guarded-state`, heuristic): shared state that one function
  changes holding a thread lock (`threading.Lock`, `RLock`, `Condition`, `Semaphore`) and
  another changes where heki finds no lock held, when a thread heki resolves runs one of the
  writes (a `threading.Thread` or `Timer` target, `asyncio.to_thread`, `loop.run_in_executor`,
  a thread pool's `submit` or `map`, the `run` of a `threading.Thread` subclass, and the
  functions they reach). The state is an attribute of the method's instance, a module global, or
  an attribute of a class or module, assigned, or a builtin container it holds changed in place.
  A lock taken through a helper that returns holding it, a lock the code gives back later with
  `release()`, and a lock every caller holds (up to two calls above, generator expressions and
  lambdas under it included) count as held; writes while an object is built, in an after-fork
  handler, in test code, and of `threading.local` attributes are left out. It runs with
  `--heuristic` (`lint.heuristic = true`) or when selected by name. (#476)
- `call-owners` takes `targets-call-each-other = "allow" | "report"`. `"allow"` (default, as before)
  lets the targets of a contract call each other, which suits a contract whose targets make up one
  operation. With `"report"`, each target is judged like the one target of a contract with the
  same keys: a call of one target by another is reported unless `allowed-callers` names the
  caller, so one contract listing independent targets reports what one contract per target
  reports. It also applies to calls of a method named like a target on an object of unknown class
  (`MUT207`). (#484)

### Changed

- The ecosystem catalog can say that an operator, a property, or a result holds paths of the receiver's class: a `return-type` of `"Self"` also types the operator methods (`__truediv__`) a binary operator runs, an `attribute-type` of `"Self"` types a property, and `"C[Self]"` (`typing.Iterator[Self]`) types a container whose items are of the receiver's class.
- The Agent Skill has a step of its own to run `heki check` on the whole project before finishing, and `docs/adoption.md` says to use `--touched` while editing and the whole project, with the baseline, before finishing and in CI. (#442)
- `MUT101` and `MUT111` (opt-in) establish what iterating, measuring, testing, indexing, or calling a method of a value annotated `Sequence`, `Mapping`, `Set`, or their mutable ABCs runs: it is one of the family's builtins, or another class outside the project taken to run what they run, or a project class implementing the ABC (deriving, through project classes, from the ABC, from `list`, `dict`, `set`, `tuple`, `UserDict`, `UserList`, `ChainMap`, `deque`, a named tuple, or another standard-library class of the family, or registered with one by `ABC.register(C)` or `@ABC.register`). Reports that rested only on such a value become exact; a `register` call heki cannot resolve or a `__subclasshook__` of such a class leaves the family open, and `Iterable`, `Collection`, and other structural ABCs stay open. A `dict`, `list`, or `set` value may also be an instance of a project subclass of a standard-library class deriving from it (`traceback.StackSummary`, `http.cookies.SimpleCookie`), which can only make a report heuristic. A sentinel checks the family table against CPython 3.11 to 3.15. (#480)
- `heki recommend` (experimental) reads "The builtin's own reads" for the type it suggests: a `Mapping`, `Sequence`, or `AbstractSet` parameter may be an instance of any project class of the family, so a project subclass of `UserDict`, `UserList`, or `ChainMap`, a class deriving from the ABC, or a registered one leaves out the reads it may run, and a `register` heki cannot resolve or a `__subclasshook__` leaves out every parameter of the family. Groups whose functions iterate, measure, or hand on a parameter the trial used to withhold are now listed. (#480)

### Fixed

- `fresh-objects = "allow"`: a store a function makes only where tests of its parameters pass (`if register:`, `if registry is not None:`) keeps nothing at a call whose arguments fail them: a constant, the literal default of a parameter the call leaves out, or a test the caller has already made of the same input. `copy_tree(node, register=False)` of a copy helper registering the copy under `if register:` gives a new object, and a helper storing its parameter under `if keep:` leaves a new object new at `attach(copied, keep=False)`; a test of the caller's own parameter is decided at the caller's calls. `EFF201` and `MUT201` no longer report the writes of such objects. A function records at most four sets of at most four tests per store (as for the chains of tests of `EFF` must-facts); past them it keeps the object whatever it is passed. (#458)

## [0.6.0] - 2026-11-26

### Breaking changes

- The catalog now covers the file system, process, and network calls of the standard library by module (#434, #445, #466, #470), so code that called them without a report now gets one.
  - `blocking-fs` (and `EFF105`) cover the rest of `os` and `os.path` (`open`, `replace`, `rename`, `remove`, `mkdir`, `makedirs`, `chmod`, `symlink`, `lstat`, `getsize`, `getmtime`, `islink` and similar), `pathlib.Path` (`iterdir`, `glob`, `rglob`, `walk`, `mkdir`, `touch`, `unlink`, `rename`, `replace`, `symlink_to`, `readlink`, `is_symlink` and similar), `shutil` (`move`, `copyfile`, `disk_usage`, archives), `tempfile` (`mkdtemp`, `mkstemp`, `NamedTemporaryFile`, `TemporaryDirectory` and similar), and `glob`.
  - `blocking-subprocess` (and `EFF101`) cover the calls that wait for a child: `os.system`, `os.wait`, `os.waitpid`, `os.wait3`, `os.wait4`, `os.waitid` (not with `WNOHANG`), `os.spawn*` with `os.P_WAIT`, `subprocess.getoutput`, and `subprocess.getstatusoutput`. Calls that only start or replace a process (`os.exec*`, `os.spawn*` with another mode, `os.posix_spawn*`, `os.popen`, `subprocess.Popen`) are not blocking. `signal.sigwait`, `sigwaitinfo`, `sigtimedwait`, and `pause` are `blocking-sync`.
  - `ftplib.FTP` and `FTP_TLS` are a client allocation for `EFF102` and their commands are `blocking-net`. `psutil` queries and `fsspec` file system calls are `blocking-fs`.
  - A pool taken from a urllib3 `PoolManager` or `ProxyManager` (`connection_from_host`, `connection_from_url`, `connection_from_context`, `connection_from_pool_key`, `connection_from_pool_kwargs`), and `urllib3.connectionpool.connection_from_url`, make `blocking_net` calls through `request` and `urlopen`.
- `os.getcwd`, `os.getcwdb`, `Path.cwd`, `Path.home`, `Path.absolute`, `Path.expanduser`, `os.path.abspath`, `relpath`, `expanduser`, and `expandvars` read the environment (`reads-environment`), not the disk.

### Added

- `heki inspect` shows `only_reads`: the function's parameters annotated with `list`, `dict`, or
  `set` (or their `typing` and mutable abstract forms), those it and every function it hands them
  to only read (no change in place, no store, capture, yield, or return, and every call it is
  handed to resolved to a project function that only reads it or to a builtin Layer 1 lists as
  reading it, also inside a call cycle), those whose every use the read-only type (`Sequence`,
  `Mapping`, `AbstractSet`) allows, and those whose name it binds once. The text form prints an
  `only reads` line. The language server keeps the fact current across files; `heki check` does
  not compute it.
- Layer 1 knows seven builtins that read an iterable: `sorted`, `any`, `all`, and `frozenset`
  read their argument, `sum` its iterable (it may return its `start`), and `min` and `max`, given
  several arguments, return one of them.
- `heki recommend` (experimental) suggests read-only parameter types the code already keeps: a parameter annotated `list`, `dict`, or `set` that the function and every function it hands it to only read, as `Sequence`, `Mapping`, or `AbstractSet`. Each suggestion is a group of annotation edits with the premises of its claim, never a report; parameters handed to each other and override families are one group. An annotation trial analyzes each file of the groups again with their edits applied, in parallel, and withholds a group whose edits would change the facts of a function they edit or the file's reports. The JSON object (version 3) lists them under `suggestions`; the text output comes later. (#409)
- The catalog's `[[annotation_readers]]` lists library code that reads annotations at run time (pydantic's `validate_call`, FastAPI routes and `Depends`, Typer commands, Typeguard, `functools.singledispatch`, `typing.get_type_hints` and the like) and the classes that read only their fields (`dataclass`, attrs, pydantic models). (#409)

### Changed

- `heki recommend` (experimental) merges its contract candidates into a few blocks (#374): the
  candidates of one kind whose entries differ only in their targets or scopes are one entry.
  Where no function changes an attribute of a class or its subclasses (for `read-owners`, reads
  one whose name starts with `_`) outside what the block allows, the block names them all by one
  pattern, `module:Class.*` (`module:Class._*`), which also covers attributes added later; a
  pattern trial keeps the pattern only when it reports nothing the targets did not. The report
  shows and declares the first 3 blocks of each kind and counts the rest; `--all` shows every
  one. The sites of accesses heki cannot tie to a class that keep blocks at
  `unresolved = "ignore"` are listed once each, with the candidates and blocks they hold back.
  An ownership candidate is judged by its class and its subclasses, a method accessing the
  attribute through its own receiver may be in any module (the entry then sets
  `own-receiver = "allow"`), and test code is never taken for an owner. On a 421-file project
  the default text went from 877 lines and 90 blocks to 179 lines and 7 blocks. The JSON object
  is version 3 (`recommend-3.json`): `contracts` lists blocks, with `targets`, `candidates`, and
  `patterns` in place of `target`, and the new fields `contracts_not_shown` and
  `contract_blockers`. (#398)
- `heki recommend` (experimental) no longer withholds the groups of functions that call `get`, `items`, `keys`, `values`, `index`, or `count` on a parameter typed `Sequence`, `Mapping`, or `Set`: these methods read as the builtin's. A `dict` parameter is left out of a suggestion (premise "The builtin's own reads") when a project class deriving from `dict` binds a method one of its reads runs; `heki inspect` shows the kinds of read under `only_reads.reads`. (#459)
- `heki recommend` and `heki inspect` no longer count as only read a parameter compared with, or operated on with, a value of unknown class or of `object`, an item read of a `defaultdict`, the `start` of `sum`, or an argument of `min` or `max` (Layer 1 marks these `escaped`); a class deriving from `defaultdict` leaves out item reads of a `dict` parameter; a parameter annotation whose name a function or class body around the `def` binds is no builtin container; and only the `functools` `cached_property` is known to leave annotations unread. (#459)
- Layer 1 marks the `start` of `sum` and every argument of `min` and `max` `escaped`: an item's `__radd__`, or the other argument's `__lt__` / `__gt__`, receives them and may keep them. `heki check --fix` no longer rewrites a list or dict accumulator handed to one of them (`OPT101`, `OPT102`), and the sentinel keeps a witness of each. (#459)
- The read-only parameter suggestion of `heki recommend` now says that the parameter itself is never changed ("`x` itself is never changed in `f`"), since an element reached through the parameter may still change. A parameter whose value may be a project subclass of `Counter`, `OrderedDict`, `defaultdict`, `ChainMap`, `UserDict` or `UserList` that defines a member is no longer suggested as read-only exactly, because the library methods of these classes call other methods by name. (#474)

### Fixed

- The documentation a release deploys shows that release's tag in the pre-commit `rev:` lines of the README and the adoption page. The docs job writes the release with `scripts/set_release_versions.py`, as the build jobs do, instead of waiting for the Release Sync pull request. (#456, #475)

## [0.5.0] - 2026-11-25

### Breaking changes

- `MUT110` reads a parameter annotated `typing.AbstractSet` or `collections.abc.Set` as read-only,
  as it reads `Sequence` and `Mapping` (#381): one handed to a helper that changes it in place is
  reported, in every spelling the mapping takes (bare, quoted, through an import alias or the
  module, inside `Optional`, `| None`, and `Annotated`). `typing.Set` stays the mutable builtin. The
  same annotations make a frozen field or a `Final` attribute hold a container for `MUT108`, and a
  view's property read-only for `MUT120`. The help of a `MUT110` report names `set(...)` among the
  copies.
- A function or method decorated with `typing.final` (also `typing_extensions.final`, or through
  `import typing as t`) keeps its facts (#382): `final` only sets `__final__` and returns what it is
  handed, so a call of the method runs its body as written, and a caller that `EFF101` reported as
  heuristic is exact as it is without the decorator. `typing.override` and `typing.final` beside a
  `functools` cache (`@override @functools.cache`) leave the cached result `MUT114` claims, as
  `staticmethod` and `classmethod` did.
- A name a module binds once to a type expression reads as that type wherever an annotation names
  it, in its module or imported, also inside another annotation and as a member of a union (#394):
  `Operation: TypeAlias = Added | Removed` (also the string of one), `type Operation = Added |
  Removed` without type parameters, and an assignment of a subscript or a union without an
  annotation (`Operations = list[Added]`). A call on a parameter annotated `Operation` runs
  `Added`'s and `Removed`'s methods, as one annotated `Added | Removed` does, and a parameter
  annotated with an alias of `Iterator[...]` is a single-pass iterator for `MUT106`. A name bound
  twice, a variable annotated otherwise, an alias with type parameters, and a type variable inside
  an alias's value give no class. A `TypeVar`'s bound may name an alias. Rules that follow receiver
  classes, such as `EFF201`, `MUT201`, and `MUT203`, now report writes, reads, and calls through
  such values that they did not report before.
- `typing.cast` reads a subscripted or union type as the same text in a string (#363):
  `cast(list[Model], x)`, `cast(dict[str, Model], x)`, and `cast(Model | None, x)` type the value as
  `cast("list[Model]", x)` does, so a loop over `cast(list[Windows], hosts)` calls `Windows.run`
  only. Rules that follow receiver classes, such as `EFF201`, `MUT201`, and `MUT203`, now report
  writes, reads, and calls through such casts that they missed before.
- Receivers whose class the language or the standard library fixes resolve (#395). The default
  `EFF201` and the rules that follow calls through receiver classes now report writes and calls
  through these values that they missed before:
  - An instance's own namespace (`obj.__dict__`, `vars(obj)`) is a builtin `dict` wherever reading
    it runs no code of the instance's classes. That includes a pydantic model, whose `__setattr__`
    the catalog says stores on the instance. `obj.__dict__.get(KEY)`, `keys()`, `items()` and the
    other dict methods are no longer calls heki cannot resolve. `pop`, `update`, `clear` and item
    stores stay writes of the attribute they name. A class object's namespace (a read-only proxy)
    has no class.
  - The methods a `NamedTuple` class gets: `_replace` copies the instance, `_make` returns an
    instance of the class it is called on, and `_asdict()` returns a dict. `_fields` is a tuple and
    `_field_defaults` a dict.
  - `ContextVar[T].get()` is a `T`, and `get(default)` may also be the default's class. `set`
    returns a `Token`, whose `var` is the variable.
  - Effect boundaries with `unresolved = "report"` report these calls no longer, and the rules that
    follow calls see what they do.
- A call of a function a value holds is followed when the value is a field of a `NamedTuple` or a
  frozen dataclass, the result of a factory returning a function, or a class attribute bound to
  `functools.partial` (#396). An instance holds in each field what the call constructing it passed
  or the field's default, in the function constructing it, in a closure, a global, an attribute, and
  over a module-level table of instances (one of the values its items hold); a dataclass that is not
  frozen, one with a `__post_init__`, and a field a method stores through `object.__setattr__` keep
  their declared types. A function whose annotation names no class (none, `Any`, `object`,
  `Callable`) and every `return` of which gives a function it defines or names returns that
  function. `partial(f, k=v)` read through the class, and `staticmethod(partial(f, k=v))`, call `f`
  and give what it returns; the keywords it holds leave the call's binding open, and a plain
  `partial` read on an instance stays unresolved, since Python 3.14 binds the instance to it. Rules
  that follow call effects, such as `EFF101` and `EFF201`, now report existing code that reaches an
  effect through such a call, for example a blocking call run through `View(nap).run()`. (#402)
- A value that `typing.cast` or a project function returning its parameter hands back is the object
  it was handed (#427): `fill(cast(list[int], items))`, `fill(same(items))`, and `cast(list[int],
  store.items).append(x)` are reported as the plain value is (`MUT110`, `MUT108`, `MUT201`), `heki
  inspect` no longer calls a function that changes its parameter through a cast pure or says it
  stores no parameter, and `references = "calls"` sees a function handed on through a cast. A value
  a call handed back is typed by that call, so `MUT110` also reports it handed to a helper annotated
  with a mutable type, and changed in the function itself (`cast(list, items).append(1)`). `MUT204`
  with `references = "calls"` now reports a guarded function passed through a cast and handed on.

### Added

- `heki check --unsafe-fixes`: with `--fix` or `--diff`, also apply the unsafe fixes, which change
  what the program does in a way the rule's page states (#404). `--fix` alone never applies them,
  and the language server offers them as quick fixes that are not preferred. The first is
  `MUT118`'s: for a Python 3.15 target, a report in the file that binds the sentinel replaces its
  `object()` with `sentinel("NAME")` (PEP 661), `NAME` being the name it is bound to. The sentinel's
  type and repr change, and so does what `pickle` makes of an object holding it.

### Changed

- Configuration files and baselines are read with `toml` 1.2, which follows TOML 1.1: a
  configuration may now use its additions (newlines and a trailing comma in an inline table, the
  `\e` and `\xHH` escapes, times without seconds). A file that is not valid TOML is still an error
  (exit code 2); its message now names what is unclosed (for example "unclosed table, expected
  `]`"). (#386)
- A builtin or `collections` container class subscripted with types and called is a call of the
  class (#394): `frozenset[str]()`, `set[str]()`, `list[int]()`, `dict[str, int]()`, also through a
  module-level name bound to one (`Names = frozenset[str]`). A subscript of a project generic class
  or of a `typing` alias called stays unresolved.
- The help of a `MUT118` report recommends `sentinel("NAME")` in place of `object()`: the builtin
  for a Python 3.15 target, `typing_extensions.sentinel` (typing_extensions 4.16.0 or later) below
  it (#404). It used to point at `typing_extensions.Sentinel`, which `copy.deepcopy` rejects with
  `TypeError` in typing_extensions 4.14 and 4.15.
- `--include-size-dependent` applies only the fixes of the rules with a size-dependent rewrite
  (#404); it applied the fix of any rule that had one, which were the same rules until now.
- The release script rewrites the `rev:` of the pre-commit examples in `README.md` and
  `docs/adoption.md` to the release tag, and the documentation build fails when it differs from the
  workspace version (#443). (#450)
- A text run of `heki check` that shows reports which do not fail it (warnings, and heuristic
  reports, without `fail-on = "warning"`) ends with the note `heki recommend` prints for them
  (#439). (#450)

### Fixed

- A decorator heki knows keeps a function's facts only when its name is bound to that decorator in
  the function's module (#382): a `final`, `override`, `staticmethod`, or `property` that the
  project defines, or imports from another library, may replace the function, so a caller's `EFF101`
  report that rested on it is heuristic, and a read of such a `property` is no getter call. `from
  typing import final as sealed` still keeps them.
- Catalog: the key `returns_held` says that a method returns the value its receiver holds
  (`ContextVar.get`, a future's `result()`). Standard library rows that type a value are checked on
  CPython 3.11 to 3.15 by `tests/sentinel/verify_stdlib_kb.py`.
- A copy made by a helper that returns an element of an optional argument on some paths is a new
  object at a call leaving that argument at a default without elements (`None`, a bool, a number, an
  empty string or tuple) or passing such a constant (#397): `copy_tree(node)` of `def
  copy_tree(node, replacements=None)`, returning `replacements.get(...)` or a copy, gives a new
  object, so `write-owners` and effect boundaries with `fresh-objects = "allow"` take writes on it
  as constructing it. A passed table, unpacked keywords, a dict default shared by every call, or a
  passed list keep it unknown.
- An effect boundary takes a write a reached function makes to its parameter as constructing the
  object when every call reaching the function hands it a new object nothing kept yet
  (`set_flag(copy.copy(node))`), as the same write in the scope function already was (#397). A call
  handing it the input, or any other object, is reported at that call; writes heki cannot tie to a
  class (`unresolved = "report"`) are judged the same way.
- A call of a helper that returns its parameter (`with_origin(field, kind)` returning `field`) gives
  the object it hands it (#397): a field a pass builds and tags through such a helper stays new for
  the writes after it, and the pass's input stays the input.
- `IMP101` in a Ratchet baseline (#426): an entry records a group of modules that import each other
  and covers every group of its modules, whichever import closes the cycle the report shows and
  whichever function holds it. A group that lost modules or split is no longer a regression: a note
  says the entry can shrink to the groups there are now, and `--update-baseline` records them. A
  group with a module no entry holds, or one joining recorded groups, is a regression whose note
  names the groups it joins and the modules none of them holds; a renamed module is such a module.
  An entry matches no report (`report-unused-suppressions`) only when none of its modules is in a
  group. A run decides a group's entry only when it covers every file of the group;
  `--update-baseline` over part of the project keeps the other entries and records the groups it
  reports. An entry is reported as unused only when the rule runs on every file of its group.
- Baseline file: an `IMP101` entry is now written without `path` and `qualname`. Entries written
  before, which name the file and function of the closing import, are read as the entry of their
  group and rewritten by the next `--update-baseline`. heki 0.4.0 and earlier cannot read the new
  entries: every heki that reads the baseline must be newer than 0.4.0 before a rewritten baseline
  is committed.
- `IMP104`, `IMP301`, and `IMP302` no longer report an import whose `except ModuleNotFoundError:`
  gives a fallback (`try: import fastjson` / `except ModuleNotFoundError: fastjson = None`): a
  module that is not installed raises `ModuleNotFoundError`, which the handler takes. `IMP102` still
  reports such an import, since a name a partly loaded module lacks raises a plain `ImportError`. An
  import site records the failure its handlers take (none, a missing module, or any import error),
  and each rule asks for the failure it claims. A handler whose body raises on every path (`raise`,
  `raise ... from e`) and a `finally` body now take nothing, and an `except` clause that certainly
  matches hides the clauses after it. A handler taking the `ModuleNotFoundError` of a module a
  project package lacks lets `IMP102` follow the module body past that import. `heki inspect
  --imports` marks an import `guarded` when any handler takes a failure of it (`except Exception:`
  and a bare `except` too), and leaves it out of what a module loads at least. `IMP301`'s help names
  the fallback. (#440). (#451)

## [0.4.0] - 2026-11-24

### Breaking changes

- `EFF111` (`async-possibly-blocking-call`) is now the heuristic tier of `EFF101`
  (`async-blocking-call`), and `EFF113` (`loop-possible-db-query`) that of `EFF103`
  (`loop-db-query`): each rule carries both tiers under one code with a certainty per report, as
  `DATA101`, `MUT114`, and the `OPT` rewrite rules do. A report whose premises are all established
  is exact; the others are heuristic and state the weaker claim ("can reach", "can run a query").
  Until now a gain in precision moved a report from one code to the other, so an inline
  suppression stopped matching it and a baseline counted it as new. The old codes are not kept:
  `EFF111` or `EFF113` in `select`, `extend-select`, `ignore`, `per-file-ignores`, or `severity`
  is an unknown rule (exit code 2), a `# heki: ignore[EFF111]` or `# noqa: EFF113` comment no
  longer suppresses the report, and a baseline entry with `rule_code = "EFF111"` or `"EFF113"`
  allows nothing: write `EFF101` for `EFF111` and `EFF103` for `EFF113` in the configuration, the
  comments, and the baseline (or record it again). Naming `EFF101` or `EFF103` now shows its
  heuristic reports too, as naming any exact rule does. JSON, SARIF, and GitHub output carry the
  new code with `certainty = "heuristic"`. `heki recommend --output-format json` is version 2
  (`recommend-2.json`): a rule's heuristic reports are counted under its own code, and the
  `reported_as` field of a cause is gone. The default output is unchanged (heuristic reports are
  not shown by default): on our corpus the default run is identical, and with
  `--select ALL --heuristic` the reports are the same with the old codes read as the new ones.
  (#355)
- `EFF101` (`async-blocking-call`) is now an `error`: a call that blocks the event loop holds up
  every other task while it waits, as the deadlock `EFF106` reports does. The rules that report
  slower code (`EFF102`, `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules) stay warnings. A
  heuristic report no longer fails a run at the default `fail-on`, whatever its rule's severity:
  it counts as a warning, because it can be wrong about the code. It keeps its rule's severity in
  every output and in the SARIF level. `fail-on = "warning"` fails on warnings and heuristic
  reports, as before, and is how a project makes its contracts (heuristic until certified) stop a
  run. A Ratchet baseline keeps passing: only new failing reports are regressions.
  `heki recommend` counts the reports that would make `heki check` fail
  (`reports_now.failing` in `recommend-2.json`), says how to keep the run passing (a baseline or
  `fail-on`), and recommends `EFF101` as a bug. ADR-019 is amended: only a certain bug that can
  be critical fails a run. Exit code with no configuration: an exact `EFF101` report now exits 1,
  and a heuristic report of an error rule (the heuristic tier of `EFF101`, `MUT114`, a contract
  rule) now exits 0. On our corpus (364 packages analyzed) 36 packages exit 1 instead of 7 (29
  newly, none fewer; the median newly failing package has 2 exact `EFF101` reports, the largest
  13), with the same reports. With `--select ALL --heuristic`: 36 instead of 16 (27 more on exact
  `EFF101`, 7 fewer whose only errors were heuristic `MUT114` or `MUT119` reports). (#360)
- `[[tool.heki.import-owners]]` is now `[[tool.heki.import-boundaries]]` (`[[import-boundaries]]`
  in a `heki.toml`), with the same keys: rename the table header, nothing else. A configuration
  that still writes `import-owners` is a configuration error (exit 2) whose help names the new
  table; there is no alias. The import contract is drawn around its `importers`, like
  `effect-boundaries` around its `scopes`, while the `*-owners` contracts protect their `targets`.
  `IMP201`'s rule name is now `import-boundary-violation`, and its page is
  `rules/import-boundary-violation/`. (#376)
- A run over given files (file PATHS, or `--touched`) reports and fails on the read and syntax
  errors of those files only, as it does with diagnostics, and names the other files it could
  not analyze in one note: a pre-commit run on one file no longer exits with 2 because a fixture
  elsewhere in the project does not parse. A given file that does not parse still fails the run,
  and a run over directories reports every file error and exits with 2 as before. A module a
  given file imports does not count as given. A run that reports a file error, or that another
  error fails without a diagnostic (a contract entry that matches nothing with
  `unmatched-contract-entries = "error"`, a baseline entry that matches no report, a refused
  baseline update), no longer prints "All checks passed": the summary counts the files that could
  not be analyzed, or says that the errors above fail the run. A script that read the old summary
  line or relied on exit code 2 for an unrelated file must change. (#378)

### Changed

- `EFF101`: a call of a helper whose library call depends on the helper's parameter is decided at
  each call by the argument passed there, as the same call written inline is. It is exact when
  the argument selects the wait: `nap(5)` over `time.sleep(seconds)`, `fetch("https://...")` over
  `urllib.request.urlopen(url)`, and a connection opened on a file passed to a helper that
  queries its `sqlite3.Connection` parameter, also through more helpers passing the parameter on.
  It gives no heuristic report when the argument selects no wait: `nap(0)`,
  `fetch("data:text/plain,hi")`, a connection to a database in memory, also for an omitted
  parameter's literal default (#353). An argument heki cannot evaluate (an attribute, a constant
  read from the environment) counts as one the call waits on (R6); one computed from the caller's
  own parameter leaves the report heuristic. `EFF103` and `DATA101` read the same facts. The
  default output gains exact `EFF101` reports where such a helper is called from an `async def`
  (on our corpus 4 more of 248, each a real wait on the event loop). (#365, #368)
- `EFF103` follows the rows a project function returns: a loop over what every `return` of a
  function gives (the rows of a query it runs, or what another function of its module returns),
  called directly, from another module, awaited, through `functools.partial`, or through an API
  that hands back what a callable returns (`await asyncio.to_thread(list_authors, conn)`), is an
  exact report when the inline loop is one. The rows a module global holds, a function returning
  rows of a value another module gives it, and a helper calling itself are not followed. (#361)
- A loop over rows whose number the query fixes is no longer an exact `EFF103` report: a `LIMIT`
  with a literal count at the end of the statement, `fetchmany` of a constant, or a `SELECT` of
  aggregates only without `GROUP BY` (#351). The size checks of `DATA101` and the `OPT` rules read
  the same counts. (#361)
- A call of a function annotated with a class gives what every `return` of it gives when that is
  narrower than the annotation: a factory annotated `-> sqlite3.Connection` that opens a file
  gives a connection on a file (exact `EFF101` at the calls on it, also through
  `asyncio.to_thread`, `functools.partial`, and a module global bound to its result), one that
  opens a database in memory gives none, and a factory annotated with a base class that returns
  a subclass gives the subclass. A factory without a return annotation, and the literal a
  function returns, are not followed. (#375)
- A module constant bound to a path that names a file (`DB_PATH = Path(__file__).parent /
  "app.db"`) names it where a function or another module reads it, unless another module rebinds
  it (#352). (#375)
- A key of another table written in a contract table (`targets` in
  `[[tool.heki.import-boundaries]]`) also gets a help line with the keys that table takes (#372).
  (#376)
- `heki inspect`: the contracts section says what it lists, and lists the contracts the reports
  shown with the function are of, with the role `reported` (#372). (#378)
- `heki --help` opens with what heki is, as the README does, and describes `check` by what it
  checks (#372). (#378)

### Fixed

- A comprehension or generator expression whose outermost iterable is `globals()` (`tuple(n for n
  in globals() if ...)`) no longer makes every constant of its module unknown, as a `for` loop
  over `globals()` never did: a module `__getattr__` that iterates its globals and caches what it
  serves keeps its `Final` keys, so `__dict__` writes of them are reported under their names and
  contract targets naming them match. A comprehension only iterates its outermost iterable, so a
  key display, a copy (`MUT115`), or a list filled by appends that one iterates keeps what it
  holds, also before Python 3.12, where these reports differed from 3.12 on. A comprehension whose
  body changes the dict still may bind any name. (#356, #362)
- `typing.cast` (and `typing_extensions.cast`) keeps the class its value is known to have, as an
  annotated local does: `cast(Any, parser).imports.append(...)` and `cast("Any", parser)` are
  read as calls on a `Parser`, so `MUT201`, `MUT203`, and `MUT204` see them; a cast types only a
  value nothing else types (a parameter annotated `Any` stays unresolved). (#357, #364)
- A method called on a `str`, `bytes`, `int`, `float`, or `bool` constant, or on a local or
  module name bound only to constants, is no longer an unresolved call (`", ".join(xs)`,
  `"  hi  ".strip()`, `sep = ", "; sep.join(xs)`, `b",".join(xs)`, `(42).bit_length()`): a
  constant has its builtin class, as a display or an f-string does. `heki inspect` calls such
  functions pure instead of unknown, and `heki recommend` no longer lists these calls among
  what heki cannot see. `EFF112` (opt-in) now also reports a module `frozenset` of strings built
  from a call of string constants (`frozenset(sorted(["a", "b"]))`). The default output is
  unchanged on our corpus, by default and with `--select ALL --heuristic`. (#377)
- `heki recommend`: the `effect-boundaries` scope it proposes for a package names the package's
  own module as well as the modules below it (`scopes = ["ns:*", "ns.*:*"]`), also for a package
  without an `__init__.py`: code added to `ns/__init__.py` later is inside the boundary (#371).
  (#379)
- `heki version --changelog` of a released binary dates its section: the release builds give the
  tag's CHANGELOG section the publish date and the compare link the sync pull request gives it on
  `main` (#373). (#379)

## [0.3.0] - 2026-11-24

### Breaking changes

- A file given to `heki check` is checked in its project. `heki check app/api.py` analyzed that
  file as if it were the whole project: reports that need other files were missing, an exact
  report could be wrong for the project, with `report-unused-suppressions` a valid suppression
  was reported and removed by `--fix`, and `--update-baseline` on a file dropped the entries of
  every other file. It now analyzes the project root heki finds for the file and shows and fails
  on the reports that touch the file: `heki check app/api.py` is
  `heki check <project root> --touched app/api.py`, and the summary says how many files were
  analyzed. Several files make one run over the project of the first; with directories, the
  directories are analyzed and the files select what is shown. A file that `exclude`, an ignore
  file, or its extension leaves out of the project is named in a warning and no longer analyzed.
  A file outside any project (no configuration file and no Git working tree above it) is still
  analyzed alone. `--update-baseline` and `--watch` take directories: a file is an error.
  `heki recommend`, `heki inspect`, and `heki snapshot` take a file as its project. Such a run
  takes as long as a run over the project. Directories keep their meaning. Rule messages and
  baseline keys do not change.
- `--touched`: `--fix` and `--diff` rewrite only the touched files (and the files given as
  paths). 0.2.7 applied the fix of every report shown, so a report in another file whose call
  chain reaches a touched file could have its file rewritten, which a pre-commit hook must never
  do to an unstaged file. Such a fix is now left, and the run says how many it left. No rule of
  this release has a fix on a report with a hop in another file, so no run changes yet.
- `heki check --profile` is removed. It was experimental: it read a recorded sampling profile,
  applied the proven size-dependent rewrites in the functions the profile showed hot, and added
  the sample share to `OPT` reports. `--include-size-dependent` applies those rewrites in every
  function. A command line with `--profile` is now an error (exit code 2). No report, message,
  or baseline key changes.
- `OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`, and `OPT130` are opt-in. A run without
  configuration no longer shows them, and a prefix (`OPT`), `ALL`, and `--heuristic` no longer
  select them: name them in `select` or `extend-select`. Their rewrites are proven, but the loops
  they report were rarely large enough to matter: of their exact reports, 2 of the 203 the census
  classified and 1 of the 233 of the holdout run were of real harm, and a run of this release on
  the holdout has 126, all benign (Rule precision, "Harm of the exact reports").
  `--include-size-dependent` now also runs the five rules whose rewrites it applies (`OPT110`,
  `OPT111`, `OPT120`, `OPT121`, `OPT130`), as if `extend-select` named them: it applies every
  proven rewrite of theirs with `--fix`, also over a loop whose trip count the data does not
  decide, and a run with it lists their other reports. `OPT101`, `OPT102`, and `OPT113` still run
  by default. Messages and baseline keys do not change; a baseline entry of one of the six rules
  is judged only in a run that selects its rule. On the 378 packages heki is measured on, the
  default run loses exactly these rules' reports (259 to 248).
- `MUT109` (`write-without-invalidation`) is now `MUT208`: every contract rule has a 2xx code, so
  `MUT2` selects the contract rules of the family. Its name, messages, help, and targets do not
  change. The old code is not kept: `MUT109` in `select`, `extend-select`, `ignore`,
  `per-file-ignores`, or `severity` is an unknown rule (exit code 2), a `# heki: ignore[MUT109]`
  or `# noqa: MUT109` comment no longer suppresses the report, and a baseline entry with
  `rule_code = "MUT109"` allows nothing: rename the code in the configuration and the comments to
  `MUT208`, and replace `MUT109` with `MUT208` in the baseline (or record it again). JSON, SARIF,
  and GitHub output carry the new code. A project without an `invalidation` contract is not
  affected.
- Owner contracts: a write under a key read from a module-level tuple of string constants, or
  from the pairs a generator expression gives to `__dict__.update(...)`, is a `MUT201` report of
  the target instead of a `MUT205` report, and the constants of a module whose `__getattr__`
  caches what it serves are known again, so writes keyed by them move the same way (see
  Changed and Fixed). Baseline entries of the moved reports change rule.

### Added

- `IMP102` (`circular-import-failure`, opt-in, experimental): a `from M import name` that raises
  `ImportError` when a module of its import cycle is imported first, because `M` is still
  loading and has not bound `name`. heki imports each module of each group of modules importing
  each other first in turn (and each package holding one whose `__init__.py` loads the group),
  runs the module bodies in order through their imports, and reports each failing statement
  once, naming the modules whose import fails there, with the imports of the chain as related
  locations; the baseline target is `M.name`. A report rests on established premises only: each
  import of the chain runs whenever its module loads, no handler may take the `ImportError`,
  the project has no module `M.name`, `M` binds neither `name`, nor `__getattr__`, nor any name
  before the import it is paused at, no other module stores into `M.name`, and nothing else may
  load a module of the cycle out of the order shown. Its reports are heuristic until a review
  certifies the claim. `--select ALL` does not select it; on the measured corpus, `--select
  IMP102` reports 2 statements in 2 of 378 packages, both in test inputs.
- `IMP104` (`development-code-import`, opt-in, experimental): a module of the package the project
  distributes imports development code, by an import that runs (in the module body, lazily, or in
  a function), not under `TYPE_CHECKING` and with no handler that may take its `ImportError`.
  Development code is a test module outside the package's tree (`tests/` beside the package) and,
  in a src layout, a module outside the source roots (`scripts/`, `tools/`); an installed
  package does not have it. One report per function and module imported. Its reports are
  heuristic until a review certifies the claim.
- `IMP301` (`development-dependency-at-import-time`, opt-in, experimental): a package module loads,
  while it loads, a module whose distributions the project declares only in development groups
  (`[dependency-groups]`, `[tool.uv] dev-dependencies`, Poetry's groups and `dev-dependencies`,
  `[tool.pdm.dev-dependencies]`), in none of its dependencies and extras. Every import on the way
  runs whenever its module loads, and no handler may take its `ImportError`. Reported at the
  import, once per module and set of distributions, with the chain of imports from the package
  module whose load runs it; the baseline target is the distributions.
- `IMP302` (`optional-dependency-at-import-time`, opt-in, experimental): importing a top-level
  package or an entry point's module loads, while it loads, a module whose distributions the
  project declares only in extras, so that import needs the extra. Reported as `IMP301` is, with
  the chain from the base module.
- `[tool.heki.imports] module-distributions`: the distributions that may provide a module (and the
  modules below it) for `IMP301` and `IMP302`. Without it, a module's distributions are the
  catalog's `provides` rows (`PyYAML` provides `yaml`) and the declared distributions named like
  the module or a package holding it (PEP 503 names); the project's own name is none, and a module
  the project holds a copy of in a directory without `__init__.py` (a vendored package put on
  `sys.path`) has none. A project whose `pyproject.toml` computes its dependencies or extras
  (`[project] dynamic`) gets no report. `--select ALL` does not select `IMP104`, `IMP301`, or
  `IMP302`.
- `relative-imports` on `[[tool.heki.import-owners]]` (experimental): the modules the importers
  may import only through a relative import, for a package copied into other packages under
  another name. An import naming one relative to the importer (`from . import b`,
  `importlib.import_module(".b", __package__)`) is allowed, also when `forbidden-imports` names
  it; one naming it by its full name (`from pkg._runtime import b`, or a relative name anchored at
  a package the code spells) is an `IMP201` report, also when `allowed-imports` names it. With
  `reach`, only the importer's own imports are judged for it. `heki inspect --imports` shows how
  each import names its modules (`spelling`).

### Changed

- A text run of `heki check` that shows nothing ends with one line pointing to `heki recommend`
  ("hint: `heki recommend` (experimental) lists the rules and contracts that fit this project,
  and what heki could not see"). It is printed only for a run without `--touched` or a file as
  a path, without a baseline, when the configuration declares no contract; never in the json,
  github, or sarif output or in `--watch`.
- `from pkg import name`, where the project package `pkg` binds `name` to an object of its
  submodule `pkg.name` after importing it (`from .name import name`), may import the submodule:
  while the package is still loading, Python takes the submodule. `heki inspect --imports` shows
  the package with the submodule possible, an `import-owners` contract with `unresolved =
  "report"` may report the submodule under `IMP202`, `IMP201` judges the package as before, and
  `IMP101` no longer counts such an import in a module of `pkg` as a step into `pkg`.
- `heki inspect --imports` shows a test module inside the tree of a package the project
  distributes (`src/acme/tests/test_io.py`, `acme/test_io.py`) as `package_test` code, which
  installs with the package, instead of `development` code.
- A loop over a module-level tuple of string constants (`for key in RECORDS`, also imported or
  read as `keys.RECORDS`, also a tuple of another module's constants) names each item, as a loop
  over the tuple display does, and so does the key of each pair a generator expression yields
  to `__dict__.update(...)`, `dict(...)`, or a loop unpacking it, keyed by the item of its first
  `for` clause or by a string constant
  (`copy.__dict__.update((key, src.__dict__[key]) for key in RECORDS)`): contract writes that
  were attributes named at run time (`MUT205`) are now writes of those targets (`MUT201`).
- The certifications publish the harm classes of the `OPT` rules' census and holdout run
  (`heki rule --output-format json`: `certification.census.harm` and
  `certification.holdout.harm`), and docs/precision.md shows them with a holdout run of this
  release.

### Fixed

- `MUT201`, `EFF201` (`writes-targets`), and `MUT208`: a project method that changes its own
  `self` in place (in its body, through its calls on `self`, or through `super()`), called on a
  guarded attribute's value (`holder.bag.add(x)`), is the caller's in-place write of the
  attribute, as a builtin container's changing method is, also when the contract allows the
  method; a helper calling such a method on the value it is handed changes it itself. Such a
  call was a write through the method, and none at all when the method was allowed. A method
  that only reads its receiver, or changes only an object it builds, writes nothing.
- `EFF101` and `EFF103`: a local or a module global annotated with the library class of the
  value assigned keeps what heki knows of the value (`cur: sqlite3.Cursor = conn.execute(...)`
  on a connection opened on a file waits as `conn.execute(...).fetchone()` does; one opened in
  memory gives no report), also through an `isinstance` test of that class; an annotation
  naming another class, or on a value heki cannot type, types the name as before. A call of a
  local bound once to a bound method (`execute = conn.execute`, `getattr(conn, "execute")`) or
  to a `functools.partial` object runs every implementation calling the method or the function
  runs, so it is exact where the call written out is; `getattr` with a default is not.
- A module `__getattr__` that caches what it serves (`globals()[name] = value`, `name` its
  parameter) no longer makes every constant of its module unknown: Python calls it only for a
  name the module lacks, so the names the module body binds on every path keep their values,
  and a `__dict__` key, `getattr` / `setattr` name, or contract argument imported from such a
  module is named again. `globals().setdefault(key, value)` is read the same way. A hook that a
  decorator wraps, or that another module loads (`keys.__getattr__("KEY")`, `from keys import
  __getattr__`), may bind any name, `Final` ones too, so its module's constants stay unknown
  there.
- A name bound to another module's constant (`KEY = keys.OTHER`) is no constant where its module
  does not fix the name: in a loop, before a star import, or where `exec` or another change
  through `globals()` may bind it, as a literal already was not.
- A function of thousands of lists extending each other (`a.extend(b)`, `b.extend(c)`, ...) no
  longer aborts `heki check`, `heki check --watch`, or the language server with a stack overflow
  on macOS: the sizes heki follows through such a chain are decided a bounded depth at a time on
  the native stack, with the same answers as before. The decisions a deeper question makes heki
  run again take their steps from one budget per function, past which the sizes are unknown.
- A run over part of the project (`heki check pkg_a --baseline b.toml`) judged the baseline
  entries of files it did not analyze, and `--update-baseline` removed them. It now compares and
  updates only the entries of the files under its paths; the others stay as they are. A
  baseline that still counts diagnostics (version 1) is updated whole first.
- A run below the project root (a subdirectory given, or `heki check` run in one) prints a note
  naming the project modules its files import that it left out, whose code the run does not
  know.
- `lint.unmatched-contract-entries` no longer takes time growing with the entries times the
  project's functions when it suggests names for entries that match nothing: an entry past a
  budget of comparisons is still reported, without suggested names.

### Documentation

- The `collections.deque` example of the README, the documentation home, and Fixes and Safety
  printed `Would fix 0 issue(s)`; with `--include-size-dependent` selecting its rule it prints
  what the pages show, and a test runs it.
- `heki recommend` is the next step in "What a first run shows", Getting Started, and the first
  step of "Rolling out rules"; Getting Started lists the rules a run without configuration runs;
  the documented local pre-commit hooks set `verbose: true` so warnings are shown; the comparison
  with Ruff, the type checkers, and tach / import-linter follows the examples.

## [0.2.7] - 2026-11-24

### Breaking changes

- The pre-commit hook `heki` passes the staged Python files to `heki check --touched` and shows and
  fails on only the reports in those files or whose call chain reaches one of them; it checked the
  whole project before. Set `args: []` and `pass_filenames: false` on the hook to keep checking
  the whole project on every commit.
- An `EFF101` or `EFF103` chain through a function whose `class` statement runs on some paths
  only (behind a branch, or with a body that may raise into a handler the function goes on from)
  is now the heuristic `EFF111` or `EFF113` (see Fixed).
- A class or function bound under a `global` declaration in a function is named as CPython names
  it (`Config`, not `_define.<locals>.Config`), so reports, baseline entries, and contract targets
  that used the old name change (see Changed).
- Default output can gain reports where heki now types more values: items added to a list or
  dict attribute (a regression in 0.2.6, see Fixed), the result of `asyncio.to_thread` and the
  other offloading calls, and classes bound with `global`. On the 378 packages heki is measured on,
  the default output is unchanged.
- Owner contracts: `allowed-protocols` allows more (accesses through `type[P]`, and instances of
  protocols whose implementations heki cannot list), a glob target matches fewer names on objects
  of unknown class under `unresolved = "report"`, a call-only load of an outside name is no read,
  and a write under a key from a constant tuple or list is a `MUT201` report of the target instead
  of a `MUT205` report (see Changed). Baseline entries of the moved reports change rule.
- With `lint.unmatched-contract-entries = "error"`, a target that names none of the known names
  of a class whose code sets attributes named at run time is now reported (see Changed).

### Added

- `import-owners` contracts (experimental): which modules a module may import.
  `[[tool.heki.import-owners]]` names the judged modules (`importers`, `exempt-importers`) and the
  modules they may or may not import (`allowed-imports`, `forbidden-imports`, `ignored-imports`
  pairs), as module patterns or the groups `<stdlib>`, `<project>`, and `<third-party>`.
  `IMP201` (`import-owner-violation`) reports an import the contract does not allow, wherever it
  runs: in the module body, a class body, a function, lazily (`lazy import`), or by a constant
  name (`importlib.import_module`, `__import__`). What an import loads is decided as Python
  decides it (`from pkg import parse` imports the function when `pkg/__init__.py` re-exports it).
  Imports under `if TYPE_CHECKING:` count only with `type-checking = "report"`. With
  `reach = "import-time"` the contract judges every module that loading an importer loads while it
  loads, and with `reach = "all"` every module a chain of imports leads to, each reported once at
  the import that starts a shortest chain. With `unresolved = "report"`, `IMP202`
  (`unresolved-guarded-import`) reports the imports whose module heki cannot name when that module
  may be one the contract does not allow.
- `IMP101` (`import-cycle`, opt-in, experimental): the project modules that import each other
  while they load. Each group of modules importing each other is reported once, at the import
  that closes a shortest cycle from the group's first module by name, with the other imports of
  that cycle as related locations; the baseline target is the sorted group, so a baseline entry
  survives reordered imports. `[tool.heki.imports] cycle-edges` (default `["body"]`) names the
  timing classes that count: `"body"` (module and class bodies, constant by-name imports, and
  lazy imports the module body reads), `"lazy"`, `"function"`, and `"type-checking"`. An import
  also steps into the parent packages it loads first (`import app.sub.leaf` runs
  `app/sub/__init__.py`), except those holding the importing module, and into its own package
  only when it imports the package or a name the package binds. `--select ALL` does not select
  it; on the measured corpus, `--select IMP101` reports 220 groups in 84 of 378 packages.
- `heki inspect --imports MODULE` shows the imports of the project modules a name or glob
  names: each import with the module it loads, when it runs (while the module loads, lazily,
  inside a function, or never under `TYPE_CHECKING`), whether an `ImportError` handler guards it,
  and what loading the module loads while it loads, at least (an import on one branch is listed
  but not counted there; a lazy import counts where the module body reads its binding). Imports
  by a constant name (`importlib.import_module("pkg.plugins")`, `__import__`) count. The facts
  are checked against CPython 3.11 to 3.15.
- From Python 3.15 on, a module's `__lazy_modules__` makes the later imports of the modules it
  lists lazy, as PEP 810 says. Where heki cannot read the list, whether such an import is lazy is
  left open.
- `heki check --touched FILE...` analyzes the project as before and shows, fixes, and fails on
  only the diagnostics in the given files or whose call chain (`related`) reaches one of them: an
  `EFF101` in `app/api.py` stays when only `app/users.py` changed. The summary, every output
  format, and `--generate-prompt` describe the reports shown. A baseline still counts every
  report of an entry, and only the entries of the touched files and of the shown reports are
  judged. A path that is not an analyzed file gets a warning. It does not combine with `--watch`
  or `--update-baseline`. The Coding Agents page and the Agent Skill use `--touched` instead of
  filtering the JSON by hand.
- `heki inspect -` reads the symbols from standard input, one per line, and reports on every
  function they name from one analysis of the project: `--output-format json` prints an array of
  the objects `heki inspect <SYMBOL>` prints, in the order of the symbols, and the text form one
  section per function. A glob read this way names each function it matches. A symbol that
  names no single function is its error object in the array, and the exit code is 2.
  `heki inspect <SYMBOL>` prints what it printed.
- `MUT120` (`readonly-view-mutation`, opt-in, experimental, heuristic until it is certified): a
  value held through a read-only view, a class or protocol whose members are all properties
  without a setter, changed where a type checker does not see it. A helper that does not see the
  view's type (an unannotated or `Any` parameter) and rebinds or deletes one of its properties is
  reported at the call that hands the view over, with the calls down to the write; an in-place
  change of the container a property returns is reported directly, through an alias, or through
  a helper, as `MUT108` does for frozen fields. A write through the view itself, or through a
  helper whose parameter is the view, is left to the type checker.
- `call-owners` and `read-owners` targets can name symbols outside the project, as an effect
  boundary's `call-targets` and `read-targets` do: a full dotted name (`sys._getframe`), and
  `<external>._*` for the private members of every module and class outside the project, which
  leaves out the names that are public API though they start with an underscore (dunder and
  sunder names, and `_asdict`, `_field_defaults`, `_fields`, `_make`, `_replace`). A call or a
  read is judged at the symbol heki resolves it to, also through a project module re-exporting
  it. Effect boundaries take `<external>` too. The unmatched-entries check does not report such a
  target when the analyzed files use it, nor, when nothing uses it, an `<external>` entry or one
  whose first name is a module outside the project.
- Where pydantic, dataclasses, and attrs keep the fields a class declares is a new catalog table,
  `[[declared_fields]]` (see Fixed).

### Changed

- A class or function that a function (or a class body) binds under a `global` declaration of
  its name is a definition of the module, named as CPython names it (`Config`, `Config.run`; it
  was `_define.<locals>.Config`): contract targets, annotations, imports, subclasses in other
  modules, and `heki inspect` name it so, and a `def` under `global` in a class body is no method
  of the class. Once the module body calls the function on every path, the name holds the
  definition; when the function may not run at import (never called there, called on a branch,
  nested in another function), the name may be unbound, so a call through it is not exact, and a
  later binding on some paths makes it one of the objects. With `attribution = "lexical"`, the
  class body's code is that function's.
- With `unresolved = "report"`, a glob target (`Context._*`) matches on an object of unknown
  class only the names a class it names, or a project subclass or base, has from project code:
  an untyped `ctx._replace(...)` of a `NamedTuple` is no longer `MUT207`, and a glob naming
  module functions matches no method of such an object.
- `allowed-protocols` allows the accesses through a class object typed `type[P]` of a protocol
  it names that declares the member (a parameter, a local, or an attribute annotated so), and
  through an instance of a protocol whose implementations heki cannot list, which `MUT205`,
  `MUT206`, and `MUT207` reported.
- A name of a module outside the project loaded only to be called there (`_getframe(1)` after
  `from sys import _getframe`) is a call, and no longer also a read for `read-targets`, as
  `sys._getframe(1)` was not.
- A key a loop takes from a tuple, list, or set of string constants (`for key in ("_a", "_b"):
  obj.__dict__[key] = v`, also through `setattr`) names each of them, as a constant key does:
  `MUT201` reports the writes of a target (and, with `unlisted-dict-keys = "report"`, of a key
  no target names) that were `MUT205` writes of an attribute named at run time, and the types of
  the class's other attributes stay known. A list the code changes (`keys.append(name)`) still
  names any key.
- With `lint.unmatched-contract-entries = "error"`, an attribute target that names none of the
  known names of a class the code gives attributes named at run time (`setattr(self, name, v)`
  with a computed name) is reported, as naming nothing "unless it is one the code names at run
  time". With `"warning"` (the default) such a target is still not reported. `heki recommend
  --output-format json` marks such an entry with `named_at_run_time`.
- `from pkg import name`, where the project package `pkg` binds no `name` and the project has no
  module `pkg.name`, may import a module outside the project's files (a compiled extension
  module): `heki inspect --imports` shows it as the package with the submodule possible, and an
  `import-owners` contract with `unresolved = "report"` may report the submodule under `IMP202`.
- `heki inspect` no longer repeats project-wide work for each function it reports on: 150
  functions of a project of 14,000 take about as long as one.

### Fixed

- The items of a list, set, or dict a global or an attribute holds are no longer dropped when
  every change in place adds items heki types (regression in 0.2.6): the type joins what
  `append(x)`, `insert`, `extend`, `+=`, `add`, `update`, `setdefault`, and item stores add, in
  the module or in another one (`model.fields.append(field)` with `field: Field` keeps
  `model.fields` a list of `Field`). An addition of unknown type, an unpacked argument, or a
  change of what a change gave (`d.setdefault(k, []).append(x)`) still leaves the items
  unknown. An in-place operator adding items (`self.items += [other]`) left the items as they
  were, and `heki inspect` could call a loop over them pure; the items now join what it adds.
- What awaiting `asyncio.to_thread(f, *args, **kwargs)`, `loop.run_in_executor(executor, f,
  *args)`, `anyio.to_thread.run_sync`, `trio.to_thread.run_sync`, or `run_in_threadpool` gives,
  and the `result()` of `executor.submit(f, ...)`, has the type of what `f` returns, as certain
  as the call written out: `cur = await asyncio.to_thread(conn.execute, sql)` then
  `cur.fetchone()` in the same `async def` is an `EFF101` report, as `conn.execute(sql).fetchone()`
  is. The offloaded call itself is still not reported.
- A call in a class body counts as made whenever the function running the `class` statement
  returns only when the function has run the statement to its end on every path on which it
  returns. A class statement behind a branch, or one whose body may raise into a handler the
  function goes on from, made its calls look made on every return, so an `EFF101` or `EFF103`
  chain through the function could be exact; it is now `EFF111` or `EFF113`. A call in a class
  body behind a branch the code decides against is not reached.
- A copy of the attributes an instance has no longer hides stale contract targets from
  `lint.unmatched-contract-entries`. A store under a key a loop takes from the namespace of an
  instance of the same class (`for key, value in other.__dict__.items(): new.__dict__[key] =
  value`, as a `__deepcopy__` does; also `.keys()`, `vars(other)`, wrappers of them,
  `new.__dict__.update(other.__dict__)`, and `setattr` with such a key) names an attribute the
  instance has already, and a deletion under a key heki cannot read adds none.
- A copy of the fields a class declares (a pydantic model's `model_fields`,
  `__pydantic_fields__`, or `__fields__`, a dataclass's `__dataclass_fields__` or
  `dataclasses.fields(obj)`, an attrs class's `__attrs_attrs__`, `attrs.fields(cls)`, or
  `attrs.fields_dict(cls)`) names attributes the class declares, so stale targets are reported
  plainly with `lint.unmatched-contract-entries = "error"`.
- `__import__`, `__build_class__`, and `__debug__` are builtins: a call of `__import__` was taken
  for a call of an unbound name.

## [0.2.6] - 2026-11-23

### Breaking changes

- `heki check` warns about each contract entry that names nothing in the analyzed files (see
  Added). A project whose `heki.toml` names a renamed or removed definition sees new warnings.
  The exit code is unchanged unless `lint.unmatched-contract-entries = "error"`, and `"ignore"`
  turns the warnings off.
- A call through a name the project binds to another object is no longer an exact target (see
  Fixed). An `EFF101` or `EFF103` report whose chain runs through such a call is now a heuristic
  `EFF111` or `EFF113` report, which a default run does not show.
- A report naming a private attribute names it the way its class stores it
  (`self._GifImageFile__offset` where the code writes `self.__offset`), so a baseline entry for
  such a report no longer matches.
- Default output can change both ways: calls of a `functools.partial` object the function makes,
  calls through dispatch tables, class attributes bound to functions, and names a package
  re-exports with a star import are now followed (new reports possible), and more memo fills and
  lazy initializations are recognized (fewer reports possible). On the 378 packages heki is
  measured on, the default output is unchanged.
- Contract output: `EFF201` reports an item write under a key heki cannot tell where the
  boundary names an entry of the attribute, and `write-owners`, `read-owners`, and `call-owners`
  with `unresolved = "report"` judge a function that some code hands on as a value by its own
  accesses (see Changed).

### Added

- `EFF116` (`generator-never-iterated`, opt-in, experimental, heuristic until it is certified): a
  call of a project generator function whose generator nothing iterates, so its body never runs.
  The call is a statement (`self.load()`), only truth tests read its value (`if gen():`,
  `while gen():`, `assert gen()`, `not gen()`, `bool(gen())`), or the function is handed to a
  library call that drops what it returns or tests it for truth (`threading.Thread(target=gen)`,
  `atexit.register(gen)`, `loop.call_soon(gen)`, `filter(gen, xs)`). Every function the call may
  run must be a generator function without a replacing decorator; generators that are iterated,
  stepped, returned, stored, bound to a name, or passed on, and calls that hand the result back
  (an executor's `submit` and `map`, the offloading APIs, `weakref.finalize`), are not reported.
- `heki check` warns about each contract entry that names no definition, attribute, method, or
  `__dict__` key in the analyzed files (a target, an `allowed-*` or `forbidden-*` pattern, an
  exempt method, a scope, a class pattern), once per kind, key, and text, with the existing names
  one part away (`pkg.model.Field._type_cache` for `pkg.model.Field._gone_cache`). An entry whose
  last part is a glob needs only what holds it, and only contracts whose rules run are judged.
  `lint.unmatched-contract-entries = "error"` makes the entries fail the run and `"ignore"` turns
  them off; unset, only a run over the whole project judges them. `heki recommend` lists them in a
  new section and the `unmatched_entries` field of its JSON object.
- The help of a contract report names the allowed code that already does what the report shows:
  after the contract's `message`, up to three public functions or methods by fully qualified
  name (``allowed writers of `Order.items`: `app.store.Store.add_item` ``). For `write-owners`,
  `read-owners`, and `call-owners` (`MUT201`, `MUT203`, `MUT204`, and the strict `MUT205`,
  `MUT206`, `MUT207`), these are the functions an `allowed-*` pattern names (or every function
  outside `forbidden-*`) that write, read, or call the target themselves; for `invalidation`
  (`MUT109`), the functions that write the target and announce it on every path, and the exempt
  writers writing it. JSON output gives them as `allowed_examples` (`fqn`, `path`), and the
  language server shows the same help.
- `effect-boundaries`: `unresolved = "report"` reports, under `EFF201`, what the boundary cannot
  judge in its scopes' reach: a call heki cannot resolve, a function it does not model or whose
  body only a stub declares, and a write of an attribute the boundary names on an object of
  unknown class or under a name computed at run time, each with its chain.
- An entry target (`Class.attr["key"]`, in `write-owners`, `write-targets`, `write-universe`,
  and `allow-writes`) matches the writes of a store operation called with the key:
  `set_extra(field, "init", v)`, where `set_extra` writes `field.extras[key]`, writes
  `Field.extras["init"]`, through any number of functions passing the key on, also as a `Final`
  constant; `MUT201` and `EFF201` report it at the call. `heki inspect` names the entries a
  function writes (`Field.extras["init"]`, `Field.extras[key]` for the parameter a store
  operation keys by, `Field.extras[?]`; `keys` in the JSON).
- A call target with an argument list (`DataType(is_dict=True)`, in `call-owners` and in the
  `calls` boundaries of `EFF201`) now sees the keyword when it reaches the call through a mapping
  the function builds and unpacks with `**`: a merge (`{**a, **b}`, `dict(a, is_dict=True)`,
  `a | b` of two mappings the function builds), where the last entry of each key counts and a
  mapping heki does not build (a parameter) replaces every key before it, and a mapping built on
  several paths, which passes a key where every path passes the same constant. A call of a
  `functools.partial` object the function makes is a call of what the object holds, with the
  positions it holds first and its keywords, which a keyword of the call replaces; the report
  names the call of the object, where the class is constructed.
- The ecosystem catalog says which library methods build an instance of their receiver's class
  without its `__init__` (`builds_receiver`): pydantic's `BaseModel.model_construct` (from its
  keywords), `model_validate` (from the dict it is passed; given anything else it may return an
  instance as it is), and `model_copy` (from `update`). `MUT204` and the `calls` boundaries of
  `EFF201` count these calls as constructing the receiver's class, for class targets too, and an
  argument list matches the field values they pass. `calls_unawaited` entries say whether the
  call hands what the callable returns back to its caller (`hands_back`).
- `heki version` prints the version, and `heki version --changelog` also prints the section of
  `CHANGELOG.md` for this release, which the binary carries, so what a release changed can be read
  offline. The source distribution ships `CHANGELOG.md`, and the package metadata links the
  changelog (`Project-URL: Changelog`); the wheel does not carry the file, which would install as
  `site-packages/CHANGELOG.md`.
- `required-version` in `[tool.heki]` takes a PEP 440 specifier (`">=0.2.6"`). A heki that does not
  satisfy it stops with an error before it reads any other key, so a configuration that uses keys
  from a newer release fails with a clear message on an older heki.
- `docs/coding-agents.md` has a section on architecture rules with agents: three lines for
  `AGENTS.md` or `CLAUDE.md`, the contract `message` as the fix the agent reads, an owner for
  `heki.toml`, and a Stop hook script for Claude Code. `docs/scope.md` lists the shapes heki
  measured on its corpus and did not build, with the tools that cover each. The agent skill also
  says not to weaken a contract.

### Changed

- Calls through values a project binds by name are followed:
  - a module-level dict of functions bound once and changed by no code
    (`HANDLERS["create"](...)` runs `create`; any other key, and iterating the values, run one
    of them);
  - a class attribute bound last to a function, a `staticmethod` of one, or a class
    (`REQUIRE: ClassVar[...] = staticmethod(require)`, `factory = Scope`), read through the
    class, `cls`, or an instance (a plain function binds the instance), over every class the
    receiver may be; bound so on some paths only (`if flag: fetch = _quiet` after the `def`), a
    call runs either object, and a report through it is not exact;
  - a function every return of which gives a module one import binds (a local import that
    breaks an import cycle, also behind `functools.cache`), also when it is annotated
    `ModuleType`;
  - a value typed by a `TypeVar` with a bound or constraints, which is typed by them.
- A module-level function or class the module binds again to another function or class is
  that object once the module has run (`fetch = _quiet` after `def fetch`), or one of them when
  the rebinding runs on some paths only. A call through the name ran the `def`, and was reported
  exact when only the `def` waited.
- A value typed `types.ModuleType` says nothing of the module's functions: a call of one is
  unresolved (`heki inspect` called such a function pure).
- A dict or list a global or an attribute holds keeps no item types once the module's code
  changes it in place (an item store, `append`, `update`, an in-place operator), or another
  module does; an annotated global keeps the items it declares. A display's items were kept
  however other code changed it (`heki inspect` called a function calling `HANDLERS[kind]` pure
  after `register()` added a handler).
- An annotated global's declaration is refined by the items of the display it is bound to
  (`HANDLERS: dict[str, Callable[..., None]] = {...}` holds those functions), and a slice of a
  builtin sequence of unknown items is still one of its class.
- Calling a `functools.partial` object that the same function makes now runs the callable it
  holds for every rule, as handing it to `map` or `sorted` already did: effects, recursions, and
  call chains through such a call are followed.
- heki recognizes more memo fills and lazy initializations, so the rules that leave them alone
  (`MUT101`, `MUT107`, `MUT111`, `MUT114`, `MUT115`, `MUT202`, and the once-per-object guard of
  `EFF102` / `EFF103`) report fewer: an attribute is found unset by a `None` or falsy test of
  `getattr(obj, "x", None)`, by `hasattr(obj, "x")`, and in the `except AttributeError:` clause of
  a `try` that reads it, and stored by `setattr`, `object.__setattr__`, and `__setattr__`; a store
  is a memo fill under the `else` of `if k in memo:` and under a `None` or falsy `memo.get(k)`,
  also when the key is computed again by the same expression (`id(raw)`, `name.lower()`); and a
  container a parameter has as its default (`def f(x, _memo={})`) is filled as a memo.
- A report naming a private attribute names it as its class holds it, the key of the instance's
  `__dict__` (`self._GifImageFile__offset` where the code writes `self.__offset`).
- `write-owners`, `read-owners`, and `call-owners` with `unresolved = "report"`: a function some
  code hands on as a value (a display, a class attribute, an argument, a return) judges its
  accesses itself, as if it had no callers, instead of being allowed by the callers heki sees.
- `references = "calls"` sees a function a `def` or `lambda` makes used as a value in the same
  scope (`HANDLERS = [run]` after `def run`).
- `EFF201` reports an item write whose key heki cannot tell (computed, a parameter of the scope
  function, or an argument that is neither) where the boundary names an entry of the attribute
  and allows no write of the whole container: "writes an entry of `Field.extras` under a key heki
  cannot tell".
- `heki inspect` (experimental) names the functions heki cannot follow whatever the purity
  verdict. `purity.unknown_at` was set only while the function was otherwise pure, so a function
  that changed anything and reached a call heki cannot resolve, and every caller of it, showed
  none. `unknown_at` now names the nearest such function for every verdict, and the new
  `purity.unknown_reach` lists every one the function reaches (a call heki cannot resolve, or a
  body only a stub declares), nearest first, each with its call chain: at most 100, with
  `truncated` set when there are more. The text form lists them under the verdict, which no
  longer repeats the first one.
- An unknown configuration key that is not close to any key of its table now also says that it may
  come from a newer heki, names the running version, and points to `required-version` and the
  changelog. An older heki cannot name the release that adds a key.
- A default run takes about 6 % longer than with 0.2.5 on the measured packages, most of it from
  following calls through dispatch tables (#289).

### Fixed

- A call through a name the project binds to another object is no longer an exact target
  (assumption R1, as ARCHITECTURE 3.4 states it): another store or a `del` of a function,
  class, or method in its module (also on a branch, after `global`, or by `globals()` or
  `exec`), in its class body, on the class object, or from another module, also through
  `setattr` or `delattr` with a string literal; any name of a module that `setattr` stores into
  under a name heki cannot read; a store of a function's `__code__`, of `__bases__` on a class
  along the MRO, or of `self.__class__`. `EFF101` and `EFF103` no longer claim a chain through
  such a call (`EFF111` and `EFF113` report it), and `MUT114` no longer claims that the changed
  object is what a cached function returned when the function's name is bound again. A
  `mock.patch` target patched outside tests, a store through `sys.modules`, `setattr` on a class
  under a name heki cannot read, and `__class__` stored on another receiver are not read yet
  (the rule pages' known limitations).
- Stores through `setattr` and `delattr` with a string literal (`setattr(cfg, "KEY", v)`) count as
  rebinding the attribute as `cfg.KEY = v` does, for the string constants, displays, and queue
  capacities other modules read.
- A name a package re-exports with a star import (`from ._utils import *` in
  `pkg/utils/__init__.py`) is now the function, class, or constant of the module it comes from,
  read as `from pkg.utils import fetch`, as `utils.fetch`, and inside the package itself. The star
  import binds the names the module's `__all__` lists, when it is a constant list or tuple of
  strings, and without `__all__` its public names, also down a chain of star imports. heki took
  such a name for an external symbol, so `heki inspect` called a function reaching
  `requests.get` through it pure, and the rules following calls did not see the effect. A name
  the star import binds through an `__all__` heki cannot read (built at run time, changed in
  place) or through a module heki could not parse, and one that two star imports bind to
  different objects (`try: from ._speedups import *` with a fallback, or a star import of a
  library module next to one of the project), is now unresolved rather than external.
- A private name of a class (`self.__cache`, `def __run`, `__limit = 3` in class `Parser`) is
  the member Python's name mangling makes of it (`_Parser__run`). A receiver typed `Parser`, a
  subclass's `self`, or `type[Parser]` reaching `_Parser__run` now calls or reads the member, so
  the contracts see those accesses, and a target may name the member either way (`Parser.__run` or
  `Parser._Parser__run`, also as a glob such as `Parser._Parser__*`). A subclass's own private
  name (`self.__run` in `JsonParser`, the member `_JsonParser__run`) is another member: it no
  longer counts as calling or overriding `Parser.__run`.
- The body of a class at module level runs when the module does, and its code is now the module
  body's for every rule, as a class body in a function already was the function's: a class
  attribute's value, a method's decorator, and its default arguments (`held = FinalFacts(())`,
  `@decorate(FinalFacts(()))`, `facts: FinalFacts = FinalFacts(())`) are calls, reads, writes, and
  effects of `<module>`. `call-owners` reports constructing a guarded class there, `read-owners`
  and `write-owners` judge the reads and writes, and an effect boundary naming `<module>` sees what
  the class bodies reach in the project, not only outside it.
- `EFF201`: a class's own initialization covers the helpers its initializer passes `self` to, as
  it already did for the owner contracts: `_link(self)` called from `Node.__init__` is no write
  (or read) of an existing `Node` in a scope that constructs one (`Node(...)`, a factory
  returning one, a subclass through `super().__init__()`). The same helper given another object,
  or called by a method after `__init__` returned, is still reported, with the chain of that
  path.
- `heki inspect`: constructing an object is no change of an existing one. A write of an
  initializer on its own `self`, directly or through a helper it passes `self` to, is marked
  `fresh` in `changes.class_attrs`, so `Node(...)` no longer makes its callers `impure:
  writes_objects`, and an initializer is `impure: changes_self` alone.
- `MUT205`: with `unlisted-dict-keys = "report"` and `unresolved = "report"`, a constant `__dict__`
  key that no `write-owners` target names is now reported when it is written on an object of
  unknown class (an unannotated parameter, a loop variable), as a key a target names already was.
  A helper whose callers hand it an instance of a target's class is reported too; one handed only
  other classes is not, and a class's own initialization through a helper stays allowed.
- `heki server` exits as soon as its client closes stdin or goes away, also while it indexes the
  workspace or runs an analysis. It used to finish every analysis it had accepted first, and a
  document opened or a request sent during an analysis kept it from seeing the end of its input
  until that analysis ended, so a server whose editor had crashed could stay busy for hours. The
  exit code is 1 unless the client sent `shutdown`.

## [0.2.5] - 2026-11-23

### Breaking changes

- In GitHub Actions (`GITHUB_ACTIONS=true`), `heki check` without `--output-format` now writes
  `github` annotations instead of the `full` text output. Scripts that parse the text output in
  a workflow break. `HEKI_OUTPUT_FORMAT=full` in a job's
  `env` keeps the text output, and the variable sets the format whenever the option is not given.
  Exit codes are unchanged.
- Consuming a pymongo or Motor cursor (`Cursor.__iter__`, `to_list`, and their async forms)
  counts as a query only while the cursor still has results to load: an
  exhausted cursor returns without sending a statement. A loop that consumes a cursor is
  therefore a heuristic `EFF113` report instead of an exact `EFF103`, and a sync cursor read in
  `async def` a heuristic `EFF111` instead of an exact `EFF101`.
- `MUT119` is on by default (see Added), so a default run can show new reports, and its exact
  reports fail the run like any exact bug report.
- Errors of every command start with `error:` instead of `heki error:` and are laid out like a
  report (see Changed). A script that matches the old prefix must change.
- The full text output ends with one line per reported rule (see Added), and the help text of
  `EFF102` is longer (see Changed).

### Added

- `MUT119` (`change-lost-on-new-object`, a default exact rule; a report is heuristic where a
  premise is open): an in-place change of a builtin container (`list`, `dict`, `set`,
  `bytearray`, `collections.deque`) applied to a new object that nothing else holds and no name
  keeps: `list(xs).sort()`, `env = os.environ.copy().update(HOME=home)`,
  `options[key] = list(current).extend(new)`, or `task.environment["KEY"] = value` when the getter
  returns a new dict. Nothing can read the object after the statement, so the change is lost. The
  object is built there (a display, a comprehension, `list` / `dict` / `set` / `bytearray` /
  `deque` / `sorted`), a copy the catalog describes or a slice, or what project functions or a
  property return when every return of each is a new container they keep nowhere. A method
  returning `None` is reported when its result is unused, bound, or stored; `pop`, `popitem`,
  `popleft`, and `setdefault` only when the result is unused. A project class's method of the same
  name, an object bound to a name first, and a result the code reads are no report. A test that
  changes a returned copy on purpose to check that it is a copy is reported; suppress it there.
  The default output can show new reports. The run-time oracle in `tests/oracle` checks its
  claims.
- `EFF101` reports the synchronous requests of the LLM SDKs made through their clients'
  attributes: openai's `client.chat.completions.create`, `client.responses.create`, and
  `client.embeddings.create` (also on `AzureOpenAI` and after `with_options()`), anthropic's
  `client.messages.create`, and google-genai's `client.models.generate_content` and
  `embed_content`. The async clients (`AsyncOpenAI`, `AsyncAzureOpenAI`, `AsyncAnthropic`, and
  google-genai's `client.aio`) are never reported. The catalog rows were checked against openai
  1.66 to 3.57, anthropic 0.50 to 2.12, and google-genai 1.0 to 3.6.
- `EFF115` (`async-def-as-sync-callback`, opt-in, heuristic, experimental): an `async def` handed
  to a library call that calls it as a plain function and never awaits what it returns, so the
  call only creates a coroutine and the body does not run: `threading.Thread(target=f)`,
  `threading.Timer`, `multiprocessing.Process`, an executor's `submit` / `map`,
  `loop.run_in_executor`, `asyncio.to_thread` and the other offloading APIs, `loop.call_soon` /
  `call_soon_threadsafe` / `call_later` / `call_at`, `atexit.register`, `signal.signal`, an exit
  stack's `callback`, `weakref.finalize`, and the predicates of `filter`,
  `itertools.filterfalse`, `takewhile`, and `dropwhile` (a coroutine is always true). The
  function is found directly, as a bound method, or through `functools.partial`, also in another
  module; a report is worded as possible when a decorator replaces it or another implementation
  of the method is a plain function. `map`, sort keys, and project functions taking a callable
  are not reported.
- `report-unused-suppressions = true` in `[tool.heki.lint]` reports each code of a
  `# heki: ignore[...]` or `# noqa: ...` comment that suppressed no report in the run
  (`unused-suppression`, an error), as Ruff's `RUF100` and basedpyright's
  `reportUnnecessaryTypeIgnoreComment` do. Only codes of rules that ran on the file are judged (a
  heuristic rule left off, an opt-in rule not selected, or a rule `per-file-ignores` turns off is
  never judged); in `# noqa:` lists only heki's codes are, and a bare `# noqa` is never touched.
  `heki check --fix` removes the unused codes (the comment when none is left), and the language
  server offers the same quick fix. With a baseline, an entry that matched no report of a rule
  that ran on its checked file is an error too.
- `require-suppression-codes = true` in `[tool.heki.lint]` reports a `# heki: ignore` that names
  no rule (`suppression-without-code`, an error), as basedpyright's
  `reportIgnoreCommentWithoutRule` does. The comment still suppresses every rule on its line.
- `HEKI_OUTPUT_FORMAT` chooses `heki check`'s output format when `--output-format` is not given.
- `MUT101` and `MUT111` (opt-in, experimental) make exact reports when every premise of their
  claim holds: the cached property's decorator is one the catalog lists as keeping its value on
  the instance (`functools.cached_property`, Django's, Werkzeug's, propcache's, kombu's), its
  getter reads the written attribute on every path, the write is a plain store or an in-place
  change of a builtin container, and nothing between the write and the method's return can
  remove or replace the cached value. Such a point is a store or deletion of the property's name
  through any reference heki cannot tell apart from the instance (another parameter, a global, a
  closure, `setattr`, `vars()`), and any code of your project that may run there, also
  implicitly: an operator, comparison, conversion, subscript, unpacking, truth test, `with`, or
  attribute access whose special methods heki cannot establish as Python's own on every class
  the value may be. Other reports stay heuristic, and so do writes in setup steps: a `__del__`, a
  method `__init__` calls, and lazy setup through another cached property. If you select either
  rule, a run can now fail where it passed before, because exact reports count like any exact bug
  report. Both rules stay off by default: their exact reports are right, but only a few of them
  show real harm (1 of 26 for `MUT101` and at most 2 of 60 for `MUT111` on our corpus), below the
  10% a default rule needs.
- `heki recommend` (experimental) says what keeps the heuristic reports of exact claims
  heuristic: the reports are counted by the premise of the claim each leaves open and why (or by
  the condition of the exact tier that is no premise, "Trip count open"), with what the cause
  states, how many reports leave nothing else open, and what closes it: an annotation, a change
  of the code, heki's catalog (with where to report the case), or nothing the user can apply.
  Nothing of it enters the block; a report whose rule records no cause is counted as not
  recorded. The JSON object's `open_premises` lists the rows and examples.
- `heki recommend` (experimental) says what heki cannot see, where no count of reports applies:
  the calls of library names the catalog has no entry for, by package and name, with what
  `heki check` would print if each waited on the network or sent a database query (a trial run
  with a hypothetical entry for each of the 64 names with the most reach; never in the block);
  the names heki's catalog lacks in packages it covers, when heki would report through them,
  with where to report them; the calls heki does not resolve, by function and reason; the
  functions with an A1 hazard; and the directories, other than regular packages, that resolve
  imports once they are source roots. Such a directory enters the block's `src` only after a
  trial over every Python file below the project root (those the paths given leave out
  included) shows the imports it was tried for name its own files, no two files of one kind
  share a module name that did not before, every import that resolves, and every import a
  directory taken before was taken for, still names the same module of the same file, every
  contract and baseline entry still names what it names now (by the matchers the rules use), and
  no other import would resolve into one of its files from outside it. The JSON object's
  `blind_spots` lists them.
- `heki recommend` (experimental) lists contract candidates: the `write-owners`, `read-owners`,
  and `effect-boundaries` contracts the code already keeps, drawn from what it does (an attribute
  written after construction by functions of one module and read in at least two others, or
  written only while its objects are constructed; a private attribute read only in its class's
  module, the class used in at least two modules; a module, or a package whose every module
  qualifies, whose functions reach no blocking call). A trial run declares every candidate with
  `unresolved = "report"` and runs its rules as `heki check` would; a candidate they report for
  is listed as rejected, with the report. Each candidate kept has a confidence from measurable
  conditions (high, or medium when accesses on objects of unknown class, files the paths leave
  out, or code heki does not see leave it open; a medium ownership entry sets
  `unresolved = "ignore"`), its evidence, and the trial's counts. The block declares them, and a
  run with the whole block applied confirms them and gives the counts of the block's rules. What
  the configuration already declares is not proposed, nor anything when the block sets `src`.
  The JSON object gains `contracts`, `rejected_contracts`, and `contracts_not_tried`, and `runs`
  lists `contract-trial` and `verification`.
- The ecosystem catalog covers asyncpg's queries (`execute` / `fetch` / `fetchrow` / `fetchval`
  on a connection and on a pool, `EFF103`), its connections and pools in loops (`connect`,
  `create_pool`: `EFF102`), and the rows of `fetch()` as a loop origin; motor's asyncio client,
  databases, collections, and cursors; 50 more redis commands for `redis` and `redis.asyncio`, and
  their connection pools; and DuckDB's `connect` and `execute` (a statement in a loop, `EFF103`).
- The ecosystem catalog covers the client constructors of openai, anthropic, and google-genai
  (an HTTP connection pool each, `EFF102` in a loop), Celery's `send_task` / `Task.delay` /
  `Task.apply_async` (they publish to the broker unless the app is configured otherwise, such as
  `task_always_eager` or an in-memory transport, so only the heuristic `EFF111` follows),
  polars's readers (`EFF105`; an `http(s)://` source is downloaded, `EFF101`), `read_database` /
  `read_database_uri` (a query), and `DataFrame.write_database`, and torch's `load` / `save`
  (`EFF105`) and `cat` and its relatives (`DATA101`).
- The ecosystem catalog can type the attributes of library classes (`[[attributes]]`): reading
  `client.chat` on an instance of a catalogued client class gives the class the row names, so a
  chain of reads reaches a catalogued call. A read is typed only where nothing in the project may
  change it: no project subclass of the class binds the name, defines `__getattribute__`, or has
  a metaclass heki does not know, and no base heki knows nothing of comes before the library
  class. Anywhere else the read stays untyped and neither tier reports the call. Projects add
  rows with `attribute-type` in `[[tool.heki.ecosystem]]`, and `return-type = "Self"` types a
  builder method's result as its receiver (`with_options`).
- Ecosystem catalog: `calls_unawaited = { arg, param, tests_result }`, the callable argument a
  call calls without awaiting what it returns; every `offloads_blocking_arg` API counts as one.
  The catalog describes `os.environ.copy()` and `os.environb.copy()` as shallow copies returning
  a dict.

- `heki skill install --agent {claude-code,codex} --scope {project,user} [--overwrite]`
  (experimental): installs the Agent Skill the binary was built with into `.claude/skills/heki`
  or `.agents/skills/heki`, under the working directory or the home directory. An installed
  skill is replaced only with `--overwrite`.
- `--help` (not `-h`) of `heki` and of every command ends with the documentation links (the
  command's section of the CLI reference, the site, getting started, configuration, rules,
  coding agents, `llms.txt`, the Agent Skill), the exit codes, examples, and the output for
  programs.
- The full text output ends with one line per reported rule: `heki rule <CODE>` and the rule's
  page. SARIF rules carry the page as `helpUri`.

### Changed

- Analysis time no longer grows with the square of a function's size where heki repeated a pass
  over the whole function: once per link of a chain of aliases laid against the order of the
  blocks, once per nested scope (a class statement or `def` inside a large function), once per
  block holding a call (calls each under their own `if`), and once per write of an `invalidation`
  target before a chain of calls. Reports do not change.
- The data flows over a function's blocks (objects under construction, the calls that announce
  an `invalidation` change, and the liveness `OPT` rewrites read) count toward the function's walk
  budget like its other walks. Past it, the function's objects are not known to be new, its
  writes of `invalidation` targets are taken as announced, and it gets no `OPT` rewrite. Reports
  on the corpus do not change.

- Every error of a command says what failed, where (the path relative to the working directory,
  the line and column with the source line), what to do (`= help:`), and the section of the
  documentation that explains it (`= docs:`), in the layout of a report. An unknown
  configuration key gets the nearest key of its table, or the table it belongs in (`select` in
  `[tool.heki]` belongs in `[tool.heki.lint]`); a value of the wrong type names the type with a
  line to copy; an unknown rule selector gets the nearest code, or the code of a misspelled rule
  name; `heki inspect` offers the functions whose names look like the one given. With
  `--output-format json`, an error in the configuration or a path is also `{"error": {"message",
  "path", "line", "column", "help", "docs", "candidates"}}` on stdout; an unknown or invalid
  option stays plain text on stderr. The language server logs the same text for a
  configuration it cannot load. Exit codes are unchanged; the `heki error:` prefix is now
  `error:`.
- The Agent Skill (experimental) is the routine after an edit, about 2 KB instead of 7.7 KB: run
  `heki check --output-format json` on the project, act on the reports the edit caused, follow
  `related` and `heki rule <CODE>`, confirm heuristic reports, never suppress, and rewrite only
  with `--fix`. `heki inspect` is run when a report or a question is about a function, not before
  every edit. The skill and the Coding Agents page no longer tell agents to filter the JSON by
  `path`, which dropped the reports in callers' files: they keep the reports whose `path` or a
  `related[].path` is an edited file, or compare with a baseline recorded before the edit. The
  page's inspect section is now "What a function does" (new anchor, also in the inspect errors'
  `docs` link).
- `EFF102`'s help adds that a reused client keeps state such as cookies from call to call, and
  its rule page says what a `requests.Session` and an `httpx.Client` keep (cookies, auth, default
  headers) and to clear that state or keep one client per party when the loop serves unrelated
  ones.
- `docs/scope.md` states heki's scope in five points, and ADR-022 records that imports are
  walls and no longer a non-goal.

### Fixed

- Module globals and instance attributes are
  typed from every store of them, not from the first one. A global's type joins the module body's
  stores, those of every function declaring it `global`, and those of other modules through any
  receiver heki types as the module (`cfg.client = ...`, `import cfg` in a function,
  `setattr(cfg, "client", v)`, `vars(cfg)["client"] = v`). An attribute's type joins the stores
  into the instances of its class, its subclasses, and their bases, through `self`, a closure,
  `super().__setattr__`, `setattr` and `object.__setattr__` (also through an alias or
  `builtins.setattr`, and with a `Final` name), the instance's namespace, or another receiver of
  the class (`inst = cls()` in a class method, a parameter `obj: Helper`, an instance the storing
  module keeps in an attribute or a global, as in `self.base.client = ...`). A store of another
  class makes a call on the receiver unresolved, so `client.get(...)` is no longer an exact
  `EFF101` for `httpx.Client.get` when `configure()` rebinds `client = httpx.AsyncClient()`, or
  when another method or module stores an `httpx.AsyncClient()` in `self.client`. A store reading
  another such name (`self.active = self.client`) binds what every store of that name gives. A
  store of a value of unknown type, `globals()` / `exec`, a module-body store before a star import
  of a module whose `__all__` heki does not read or on only some of the paths after it
  (`if flag: from m import *` / `else: client = ...`, an `except` clause), and a store of an
  attribute heki cannot name (`setattr(self, name, v)`, `self.__dict__ = state`, also
  `object.__setattr__(self, "__dict__", state)`) leave the name untyped, except what
  `__setstate__` restores from the state pickle or copy took (not when project code calls, reads,
  or names `__setstate__`). A star import under `if TYPE_CHECKING:` rebinds nothing, and a string
  constant bound on one branch of a star import is no constant. Annotations still type every
  store, a store of `None` changes nothing, and `self.items += [x]` keeps a list's type. A store
  through a receiver whose type heki does not know (`def configure(obj): obj.client = ...`), or
  one read from an attribute or a global of another module (`app.state.client = ...`), is still
  not joined (docs/scope.md, "Known limitations").
- Owner contracts (`write-owners`, `read-owners`, `call-owners`) and `invalidation`: a
  comprehension, generator expression, lambda, or nested `def` that uses a parameter of the
  function enclosing it, such as a method's `self`, now reaches that parameter's object, as a
  helper the function hands it does. A comprehension in `__init__` writing `self.imports` is part
  of the class's own initialization, and `own-receiver = "allow"` allows
  `[self._fmt(x) for x in xs]`, with either `attribution`. Another parameter, a `self` that the
  method or a nested scope rebinds, a closure called away from the method (by the call graph),
  and a public nested `def` (like a public helper) stay reported.
- An augmented assignment that changes a built-in container in place (`+=` on a list, `|=` on a
  dict, `|=`, `&=`, `-=`, `^=` on a set) keeps the name an alias of the container: a write
  through it afterwards (`extras |= {}; extras["init"] = 1`) is a write of the guarded attribute
  for `write-owners`, and the name keeps the container's type, with the items `+=` and `|=` add
  to a local list, set, or dict. On any other value heki still takes `x += 1` as binding a new object, also where the
  value's own `__iadd__` changes it in place and returns it.
- `OPT120` / `OPT121`: the `collections.deque` fix is no longer offered when a variable the list
  reaches is also bound to another object (`s = [...]` before `s = q`, a later `q = [...]` the
  loop never sees, a `for` target, a parameter): a type checker gives the variable one type, so
  the fixed file did not type check. The report stays, without the fix; like every report whose
  rewrite is not proven safe, it is heuristic, so a default run counts it among the heuristic
  reports not shown.
- `from pkg import parse` is what `pkg/__init__.py` binds to
  `parse`, not the submodule `pkg.parse`, when the package binds the name through that module
  (`from .parse import parse`, `from pkg.parse import parse`, or `parse = parse.parse` after
  `from . import parse`). Python takes the package's attribute and imports the submodule only
  when there is none, so the name is the function and calls through it are resolved; the same
  holds for `import pkg.parse as p` and `pkg.parse` after `import pkg`. A package that binds the
  name another way (`def parse`, `from .core import parse`) holds that binding only until
  something first imports the submodule, so heki leaves the name unresolved. A module-level name
  bound by imports that one later statement always rebinds is that statement's object
  (`FastCode = FastCode` after `from .main import FastCode`). `MUT101` and `MUT111` count
  `from pkg import name` as running the package's code whatever the package binds `name` to, so
  such an import between the write and the return now keeps a report heuristic.

## [0.2.4] - 2026-11-23

### Added

- `EFF112` (`set-order-output`, opt-in, heuristic, experimental): the iteration order of a set of
  `str` or `bytes` values, which changes between runs as their hashes are randomized per process,
  reaches an output across a call: a value built in that order (iterated, copied into a sequence
  or text, formatted, or an element picked) returned up to the caller that writes it, or handed
  down to a writer. Outputs are the catalog's `writes_in_order` calls with their sorting switch
  off (`json.dumps` without `sort_keys=True`, `yaml.safe_dump(..., sort_keys=False)`, `pprint.pp`,
  `Path.write_text`, `print`), writes to `sys.stdout`, `sys.stderr`, or a file the function opens,
  and the message of a raised builtin exception built from the whole value; `logging` and
  `warnings.warn` are not. A flow inside one function, a sorted value, a set bounded to one
  element, one element written per file or raised per element, a mapping read back by key, a key
  stored again after a read, and a set filled with the elements are not reported. The report
  sits where the ordered value meets the output, with the order-taking line and the calls on the
  way as related locations.
- `EFF114` (`recursion-error-as-value`, opt-in, heuristic, experimental): an `except` clause that
  takes the `RecursionError` a recursion reached from its `try` body can raise (`Exception`,
  `BaseException`, `RuntimeError`, `RecursionError`, a bare `except`, or a tuple with one), when
  no path through the clause raises, so the function goes on with a value that depends on the
  depth of the stack. The recursion is a call cycle through calls whose bodies run on the
  caller's stack, across modules; the report names the function on the cycle and the first calls
  down to it. A clause after one that re-raises `RecursionError` or whose classes heki cannot
  tell (a tuple, a class of a dependency or of the standard library), a clause that raises on a
  path, exits, calls a project function that raises on every path, or reports the error and
  returns an exit status (a CLI boundary) is not reported.
- The ecosystem catalog says what a call writes in the order of its elements (`writes_in_order`):
  the argument a call writes to a file or a stream, or serializes into text, and the keyword
  argument that sorts mapping keys first, with whether the call sorts without it. Entries:
  `print`, `pathlib.Path.write_text` / `write_bytes`, `json.dumps` / `json.dump` (`sort_keys`),
  `pprint.pprint` / `pprint.pformat` (`sort_dicts`, sorting by default), `pprint.pp`, and
  PyYAML's `yaml.dump` / `yaml.safe_dump` (`sort_keys`, sorting by default).
  `[[tool.heki.ecosystem]]` takes `writes-in-order` for library symbols. `EFF112` reads it.
- Without `src`, heki detects the members of uv, Hatch, and PDM workspaces as source roots, so
  calls between the packages of a monorepo resolve without configuration. It reads
  `[tool.uv.workspace]` (`members`, `exclude`), the `workspace.members` and `workspace.exclude`
  of every Hatch environment (in `pyproject.toml` or `hatch.toml`), and
  `[tool.pdm.workspace]` (`members`); a member must hold a `pyproject.toml`. A member's own
  `src` (or `python`, or the directory named after it) is a source root; a member in the flat
  layout has its packages named below it, while its other files (`main.py`, `scripts/`) keep
  their names below the project root. An explicit `src` still replaces the detection. See
  "Workspaces and monorepos" in the configuration docs.

### Changed

- The size-dependent `OPT` rewrites (`OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`, `OPT130`)
  report in the exact tier, the default view, only over a loop whose items the data decides: a
  parameter (`*args` included) or a part of one, the rows of a query, the lines of a file, or the
  entries of a directory, as `EFF103` establishes them. A proven rewrite over any other loop, for
  example one over `self.layers`, `range(config.num_layers)`, a class's MRO, a module-level list,
  or a `while` loop, is now heuristic: it shows with `--heuristic` or when its rule is selected,
  and `--fix --include-size-dependent` or `--fix --profile` applies its fix only then. Such loops
  run as many times as the program has parts, however large the input, so the rewrite rarely pays
  off. `OPT113` is unchanged: it already asks for loops over parameters.
- In a workspace without `src`, the default output can change: more calls between members
  resolve, so reports through them can appear, and the module names of member files (in
  messages and baseline targets) are now relative to the member's source root. The language
  server and `heki check --watch` also reload when `hatch.toml` changes.
- Contract reports name the write kind in words ("through a helper", "by attribute", "as a
  `__dict__` item") instead of an internal tag, and name a contract without a `name` by its table
  and position.
- The README and the adoption guide recommend the
  [heki-pre-commit](https://github.com/koxudaxi/heki-pre-commit) mirror for the pre-commit hook:
  it installs heki from the PyPI wheel, so no Rust toolchain is needed, and its tags follow heki
  releases, so `pre-commit autoupdate` works. The in-repo hook, which builds from source, stays.
- The README and the documentation home page show the report a broken `write-owners` contract
  prints, and list the six contract kinds with what each one keeps and its main keys.

### Fixed

- `heki inspect` no longer calls a function pure when it calls a method on a value typed `Any`
  or `object`, calls a value typed `Callable`, or calls a name nothing binds. Such a call now
  counts as unresolved for every consumer: the purity verdict is `unknown` with
  `unresolved_calls`, and `unknown_at` names the function. `heki recommend` now also lists a
  call on a union with such a member (`x: Any | None`) as a blind spot. No rule's reports
  change.

## [0.2.3] - 2026-11-22

### Added

- `MUT115` (`shallow-copy-nested-mutation`, opt-in, heuristic): changing in place an object below
  a shallow copy the function made of state that outlives the call (`result = options.copy();
  result["bases"].append(base)`, `copied = field.model_copy(); copied.aliases.append(a)`,
  `clone = copy.copy(node); clone.children.append(child)`): the copied value holds the same
  object, so it sees the change. Reported directly or through a helper; a change of the copy
  itself, a level rebound before the change or named by `update=` / a `replace` keyword, deep
  copies, `__dict__` stores, and iterations over the copy are no report.
- `MUT118` (`sentinel-lost-in-deepcopy`), heuristic: a `copy.deepcopy` call that copies an
  instance holding a module-level `object()` sentinel in an attribute that a function tests
  against the sentinel with `is` / `is not`. The copy holds a new object in the attribute, so
  the test gives the opposite answer on the copy. A class holds the sentinel when its own code
  stores it: the default of a field that a stdlib dataclass's generated `__init__` stores,
  `self.attr = SENTINEL`, `self.attr = param` of a parameter declared `param=SENTINEL`, or the
  default of a field of a `pydantic.BaseModel` subclass that nothing may validate (no
  `validate_default` in the field's annotation, and no `model_config` or `Config` in the class
  or a project base). An instance holding the sentinel below the deep-copied object's
  attributes, found by the attributes' types (an optional attribute, the items of a list or
  dict, the classes implementing a protocol; down to 64 classes below), is a heuristic report
  naming the attribute path (`copy.deepcopy` may copy, in `reference.source`, an instance of
  `DataModel`). No report when the sentinel copies as itself (`typing_extensions.Sentinel`),
  when the class or a base decides how it is copied (`__deepcopy__`, `__reduce__`,
  `__reduce_ex__`, `__getstate__`, `__setstate__`, a `copyreg` registration), or when the call
  passes a `memo`. `heki recommend` lists it as worth enabling. It runs when named
  (`--extend-select MUT118`) or with `--heuristic`.
- `protocol-subclasses` on `write-owners`, `read-owners`, and `call-owners` (default `true`, the
  behaviour so far): with `false`, an `allowed-protocols` pattern names only the protocols it
  matches, so accesses through a protocol deriving from an allowed one under another name stay
  judged.
- The ecosystem catalog describes how a pydantic model stores its attributes
  (`pydantic.BaseModel.__setattr__` / `__delattr__` store on the instance itself or raise, and a
  field read finds the stored value: `stores_on_instance`), deep-copies
  (`pydantic.BaseModel.__deepcopy__`, a deep copy sanitizer), and keeps a hashable field default
  as the default object itself (`pydantic.BaseModel`: `keeps_hashable_defaults`).

### Changed

- `EFF101` and `EFF103`: a read of a property is followed into its getter when every class the
  object may be finds one of the project's getters first for the name (no base heki does not know
  before it, no `__getattribute__`, no metaclass heki does not know, no class attribute shadowing
  it). An `async def` reading a property whose getter waits on every path is now an exact
  `EFF101` report (it was `EFF111`), and a loop reading a property that queries on every path an
  exact `EFF103` report (it was `EFF113`). A `functools.cached_property` read stays heuristic.
- `abc.ABC` counts as a base that runs no code when an attribute is read (it defines nothing but
  an empty `__slots__`, and `abc.ABCMeta` installs no descriptor): an `OPT113` join keyed by an
  attribute of an instance of a class deriving from it (`a.key == b.key`) can now be an exact
  report, as it is for a class without bases, so the default output can show it.
- `OPT130`: the page says where "Builtin type by construction" is established (heki reports only
  a call of the builtin constructor) and that an argument of unknown type leaves "Rewrite proven
  safe" open, not the builtin type.

### Fixed

- A function changing an object its parameter holds as an item or an element
  (`p["tags"].append(x)`, `p[0].x = v`, `for row in p: row.clear()`, `p.get("k").append(x)`),
  also through its own shallow copy of the parameter (`draft = dict(p); draft["tags"].append(x)`,
  a slice), now changes that parameter in its summary: `MUT202` follows such a helper of a shared
  value, `EFF201` `mutates-params` reports it (also through a copy handed to a reached function),
  and `heki inspect` lists it as `p[...]`. A function that first gives that item a new object
  (`draft["tags"] = []`) changes only its copy. A producer that is not `deep` shares only its
  object: a helper changing its items does not change it.
- `MUT112` takes an item or attribute of a shallow copy of borrowed state (`dict(x)["k"]`) as the
  item of `x` it holds, borrowed, and `copy.deepcopy(x)` / `copy.copy(x)` called on the `copy`
  module as a copy (a copy a flag of the caller's picks).
- `collections.OrderedDict(x)`, `collections.deque(x)`, and `bytearray(x)` are shallow copies for
  `MUT202` and `MUT114`, which follow the objects below them.
- `MUT201`: with `unlisted-dict-keys = "report"`, a `__dict__` key that another `write-owners`
  contract's target names for the written object's class is no longer reported as "a `__dict__`
  key no target names"; that contract judges the write alone. A contract with
  `allowed-writers = ["*"]` lists the keys its targets name.

## [0.2.2] - 2026-11-22

### Added

- `heki check --generate-prompt [QUESTION]` (experimental) prints a prompt for consulting a
  language model about the run, from the analysis `heki check` runs with the same options: the
  effective configuration (the project root, the configuration file, the target version, the
  source roots, the rule selection, the baseline, and the declared contracts as TOML), the rules
  that apply with their code, name, certainty, activation, and what a report states, the run's
  diagnostics in the `concise` form (up to 16 KiB of lines, with a note counting the rest, and the
  files heki could not analyze), the question, and how to answer (fix at the root cause, do not
  suppress, check heuristic reports, rely on proven fixes, how a contract is written). With
  `--output-format json` it prints the same content as one versioned object, whose JSON Schema
  the new `heki check --output-format-json-schema generate-prompt` prints. It writes no file and
  exits with 0 once the prompt is printed; it cannot be combined with `--fix`, `--diff`,
  `--watch`, `--update-baseline`, `--profile`, or `--include-size-dependent`. A word after the
  option is the question, so paths go before it.
- `heki recommend [PATHS]` (experimental): advice on the configuration of a project, with counts
  from the analysis `heki check` runs on it, and the `[tool.heki]` keys to add. It takes
  `heki check`'s analysis options (`--select`, `--extend-select`, `--ignore`, `--heuristic`,
  `--config`, `--target-version`, `--baseline`) and prints what `heki check` shows with them
  (exact and heuristic reports, the heuristic reports and rules `lint.heuristic` leaves out, and
  with a baseline the allowed reports and the regressions), the rules worth enabling, a note when
  the paths given leave Python files below the project root out, and the keys to add for the
  file the project reads its configuration from. The rules worth enabling are every rule the
  configuration leaves off, and every exact rule whose heuristic reports it withholds, each with
  the reports naming it would add on the project, its consequence, and the published measurement
  of how often its reports are right (or "not measured"). Its block enables a rule in
  `lint.extend-select` when the rule reports there, is not experimental, reports bugs, and no
  published measurement puts its share of real harm below 10%; the other rules are listed with
  the reason they stay out. `--output-format json` prints one object, whose JSON Schema
  `heki recommend --output-format-json-schema` prints and the documentation publishes. It
  writes no file, and exits with 0, or 2 for configuration, I/O, or syntax errors. See
  Configuration Advice in the documentation.
- An Agent Skill for coding agents (experimental), at `skills/heki/` in the repository: it
  teaches an agent to run `heki inspect` before editing a function and `heki check --output-format
  json` after the edit, to follow `related` to the root cause and read `heki rule <CODE>`, to treat
  heuristic reports as possibly wrong, to apply only the fixes heki proves safe, and to use
  `heki check --generate-prompt` when unsure. Claude Code installs it from the repository's
  marketplace (`claude plugin marketplace add koxudaxi/heki`, then
  `claude plugin install heki@heki`), Codex and other agents with
  `gh skill install koxudaxi/heki heki --agent <agent>` or `npx skills add koxudaxi/heki`, or by
  copying the directory; the Coding Agents page documents each way.
- A pre-commit hook in heki's own repository: `repo: https://github.com/koxudaxi/heki` with a
  `rev` and `id: heki` runs `heki check` on the whole project. On its first run, pre-commit builds
  heki from that release's source with cargo (Rust 1.99 or newer; when cargo is missing, the
  build installs Rust into a cache directory first). The `uvx heki check` local hook stays the
  alternative that runs the PyPI wheel and needs no compile.
- `heki rule --output-format json` lists the premises of each exact rule's claim, with what each
  states and where heki decides it (`premises`, empty for a rule without an exact claim). The
  rule pages list the same premises under "What a report states".
- `own-receiver` on `[[tool.heki.write-owners]]`, `[[tool.heki.read-owners]]`, and
  `[[tool.heki.call-owners]]`: `"report"` (default, the behaviour so far) or `"allow"`. With
  `"allow"`, an access through the receiver of the method it is judged in is allowed: the
  function reported (with `attribution = "lexical"`, the function holding the access) is a method
  that is no static method, and the object the member is looked up on may be its first parameter
  (`self._cache[k] = v`, `self._seen`, `cls._kind()`, `super()._label()`, `self._norm(x)` of a
  static method, `Resolver._label(self)`, `setattr(self, name, v)`), also for a member the class
  inherits. Another parameter, an attribute of the receiver, a static method called through its
  class, the parameter of a static method or of a function, and a nested `def`, lambda, or
  comprehension using the enclosing method's `self` stay reported. A layer rule such as "a module
  reaches a private member of another layer only through its own receiver" needs no list of
  methods.
- `allowed-protocols` on `[[tool.heki.write-owners]]`, `[[tool.heki.read-owners]]`, and
  `[[tool.heki.call-owners]]`: project protocols, as class patterns (their subclasses included).
  A read, call, or write through a value typed with a protocol the key names that declares the
  member, itself or through its protocol bases, is allowed wherever it is judged:
  `allowed-protocols = ["*Host"]` allows `parser._flag` with `parser: RenderHost` and
  `class RenderHost(RuntimeFlags, Protocol)` when `RuntimeFlags` declares `_flag`, also a write
  (for the protocol's member and each implementation's attribute), one a private helper makes, and
  a reference `references` counts (`return h._helper`), while the same access through
  `flags: RuntimeFlags`, through the implementation's class, or through a protocol that does not
  declare the member stays reported.
- `unlisted-dict-keys` on `[[tool.heki.write-owners]]`: `"ignore"` (default, the behaviour so far)
  or `"report"`. With `"report"`, `MUT201` also reports a constant key written through the
  namespace of an object of a class a target covers (`field.__dict__[KEY] = v`,
  `field.__dict__.setdefault("_name_cache", v)`, `del vars(field)["k"]`) when no target covering
  that class names the key: "writes `pkg.model.Field._type_cache` (dict_direct), a `__dict__` key
  no target names". A new cache key on a guarded class then needs a target first. A target names
  the keys its attribute pattern matches, and an entry target names its container; the contract's
  allowed writers, exempt methods, own initialization, `fresh-objects`, and `attribution` apply as
  to a target write. A key computed at run time, a plain attribute store, and a write in a helper
  that does not see the object's class are not reported this way.
- `references = "reads"` on `call-owners` and on effect boundaries (`calls`): what
  `"calls-and-bases"` counts, and every other use of a target's value, reported as "`build` reads
  `pkg.core.Keys`": the object of an attribute access and a method's receiver (`Keys.of(names)`,
  `Keys.__annotations__`, `Code.OK`), an argument of a call that only names it (`isinstance(value,
  Keys)`, `cast(Keys, x)`), a subscript or its index (`Pair: TypeAlias = tuple[Keys, int]`), an
  operand (`f is decide`), a tested condition, an iterated, awaited, formatted, or `with` value, a
  dict display's key, the class of a class pattern (`case Keys():`), the types of an `except` clause
  an exception may reach, a decorator, a default of a function or lambda, a keyword of a class
  statement, and the cause of `raise ... from`, also through copies and the displays holding it. An
  annotation, evaluated or not (and a `type` statement's value), an import, a name bound to the
  target by itself (`Alias = Keys`), and a value nothing uses are no read; a load handing a target
  on stays a hand-on, and a read is matched as a construction is. The other values report as
  before.

### Changed

- `MUT201`, `MUT203`, `MUT204`: an access matching several targets of one contract is reported
  once, naming the others. A write on an instance of a subclass matching a target on the class and
  one on the subclass, or a write through a protocol matching the protocol's member and the
  implementation's attribute, was one report per target; it is now one report of the contract,
  under the target configured first, with the others listed in its message (`(also
  `pkg.parser._flags.RuntimeFlags._flag`)`). Accesses of different targets behind one call stay
  one report each. This changes the default output of contracts whose targets overlap: fewer
  reports, each naming the targets it stands for.
- `heki rule --output-format json` prints each rule's published precision: `certification` (the
  release that certified an exact rule, and the reports of its census and holdout run with the
  false claims among them) and `measurement` (the latest round: the sample, its C / P / B / F
  classes, the share right about the code with its 95% interval, and the share of real harm),
  `null` when there is none. The tables of the Rule Precision page are written from the same
  data.
- Rule pages name each premise once: `DATA101`'s "On every iteration" is "Every iteration", as
  on `EFF103`'s page, its loop-carried premise is "Loop-carried on every path", and the `OPT`
  pages' "Builtin list", "Builtin set or dict", "Immutable type", and "Builtin container" are
  "Builtin type by construction".
- The Coding Agents page's typical instruction for an agent runs `heki check --output-format json`
  (with `--heuristic` as an option) instead of always adding `--heuristic`, and ends with
  `heki check --generate-prompt` for unclear cases.
- `OPT120` / `OPT121` fixes reuse an existing `from collections import deque` or
  `import collections` only when nothing else binds or deletes the name: an import that a
  function deletes (`global deque; del deque`) is no longer reused (the fix adds
  `import collections`), and in a module with a star import the rewrite is left to be made by
  hand. Reports are unchanged. Choosing the import no longer walks the module body once per
  block, so checking a module body with many loops is faster.

### Fixed

- Several analyses no longer take time quadratic in the size of their input, and their reports
  are unchanged. The type inference hands a function's closure cells to the generator expressions
  it creates (and to its comprehensions with a scope of their own, before Python 3.12) in time
  linear in the cells' bindings. The iterables those scopes receive from the function creating
  them are sized once per function, for the IR's loop bounds and for the rules that skip loops of
  fixed size (`EFF102`, `EFF103`, `DATA101`, `OPT112`, `OPT113`), and several over the same value
  are sized once. `MUT202`, `MUT114`, and `OPT112` look up the call site of each call, and the
  facts a call runs where the object it returns is used, instead of scanning a module's calls.
  Under an `invalidation` contract, the contracts announced after each project call and write,
  and the next call after it, are looked up instead of scanned. `MUT203` and `MUT204` walk the
  callers of a function once for the accesses they report at the same places (the generator
  expressions of a function share one qualname, so each of their call sites is still reported for
  the accesses of all of them). The constants that argument lists name are looked up from the
  parameters each call binds, instead of comparing every parameter name of every argument list
  with the parameters of every call's callees. The owner contracts decide once per function and
  object whether an access only runs inside allowed functions or a class's own initialization,
  instead of once per access: a public helper making a thousand accesses on its own `self`, run
  by a thousand methods the initializer calls, took about two minutes and now takes a fraction of
  a second.
- A module that hands the dict `globals()` returns to code that may change it no longer keeps its
  constants. A call of a function that the module, an import, a parameter, or a local binds to the
  name of a reading builtin (`def len(ns): ns["KEY"] = "other"`, then `len(globals())`), the dict as
  an index (`obj[globals()]`), as the left operand of `in` (`globals() in obj`), compared with
  another object by `==`, `<`, or another rich comparison (`obj == globals()`), or as an argument
  after the first of a reading builtin (`iter(f, globals())`) now leaves the module's names unfixed:
  a `Final` key of such a module gives `MUT205` in `obj.__dict__[KEY]` instead of a `MUT201` naming
  the attribute of its first value. Reading the dict with the real builtins (`len(globals())`,
  `globals()[name]`, `name in globals()`, `globals() is obj`) still keeps them.
- A module with a star import fixes none of the names the import may bind. A module-level name
  bound before the import holds no constant, also one that starts with an underscore (the imported
  module's `__all__` may list it), and no module-level name counts as bound once for the path
  facts. The module's builtins are no longer taken for the real ones: the import may bind the name
  of any builtin (`from numpy import *` binds `sum`, `min`, `max`, `any`, and `all`), heki does not
  read which names the imported module exports, and a function may run after the import wherever
  it stands. So, in such a module, `time.sleep(_PAUSE)` with `_PAUSE` bound before the import is
  a wait for `EFF101`, and a `__dict__` key in such a name gives `MUT205` instead of a `MUT201`
  naming the attribute; `len(globals())` may hand the dict of module globals to another `len`, so
  the module's names are not fixed (a `Final` key in `obj.__dict__[KEY]` is a `MUT205` write, no
  longer a `MUT201` one); and a size that rests on a builtin (`range(len(rows))`, `range(3)`,
  `min` / `max` bounds, `len`, `sorted`, or `list` of a display) is not known: no exact report
  claims it
  (`EFF103` no longer says the loop runs once for each row), and the loop counts as data-sized for
  the rules that report data-sized loops (`EFF113`, `OPT113`). In modules with a star import, the
  default output can therefore show new `EFF101` reports and `MUT205` reports in place of `MUT201`
  ones, and no longer shows the `EFF103` reports that rested on a builtin's size.
- A name a module imports holds the constant of the imported module only where the module binds
  the name nowhere else. An import the module binds again (in a function declaring it `global`,
  in another module-level store, with `del`), or any import of a module whose star import,
  `exec`, or `globals()` may rebind its names, is no constant there, also for the modules
  re-exporting it. With `from settings import FLAG` and a `def flip(): global FLAG; FLAG = False`,
  `levels(kind=FLAG)` no longer matches an argument list naming `kind=True` (`MUT204`, `EFF201`);
  a catalog argument read from such a name is one the call waits on (`EFF101`: `time.sleep(PAUSE)`
  after `global PAUSE; PAUSE = 1` in a function), a string key or name read from it is unknown
  (`MUT201` reports such a forced write as `MUT205`), and a small display read from it is no
  constant (`OPT113`). A global of the same name another module binds for itself changes nothing.
  Existing code in such modules can get new `EFF101` and `OPT113` reports.
- `reads-environment` effect boundaries (`EFF201`) follow the `__path__` of the packages an
  `importlib.import_module` or `importlib.util.find_spec` call imports through. A name under a
  package (`f"pkg.{name}"`) is the project's only while neither that package nor any package below
  it has its `__path__` changed: `pkg/plugins/__init__.py` assigning `__path__` used to leave
  `import_module(f"pkg.{name}")` unreported, although `name` may be `plugins.thirdparty`, an
  installed module. heki follows what any module of the project does to a package's `__path__`,
  its own or another's through an import. Directories added after the package's own
  (`__path__.append(d)`, `extend`, `+=`, `__path__ + ds`, `pkgutil.extend_path`, also on
  `__import__("pkgutil")`, and `pkg_resources.declare_namespace`) let installed modules answer the
  names the package does not hold, so a name under the package is reported, while its own modules
  (`import_module("pkg.plugins.builtin")`) are still found first. Any other change
  (`__path__ = [d]`, `__path__.insert(0, d)`, a slice store, `del __path__`), handing the list to
  a function other than a builtin that only reads it and `pkgutil.iter_modules`, `walk_packages`,
  and `extend_path`, and a package heki cannot read make every import below the package a read of
  the environment, its own modules included. Reading the path (`pkgutil.iter_modules(__path__)`,
  iterating it, `__path__[0]`) changes nothing, and a regular package of the project, and its
  modules, stay the project's below a package that only adds directories after its own. The
  language server follows a package gaining or losing such a change, and a package with one
  appearing below an imported name. Boundaries that forbid `reads-environment` can report imports
  they passed before.
- A class statement's bases are the values the statement passes where it runs, not the classes
  the module imports under the same names. After `from pkg.core import Rule`, a class whose base
  is a parameter, a local, a local bound on one path, an enclosing function's parameter, or a
  class-body name of that name (`def factory(Rule): class Derived(Rule): ...`), or an attribute of
  such a name (`core.Rule` with a parameter `core`), is no longer a subclass of `pkg.core.Rule`:
  constructing it no longer gives `MUT204` "constructs `pkg.core.Rule`", a method it does not
  define no longer resolves to `Rule`'s (`MUT204` "calls `Rule.check`", `EFF101` and `EFF111`
  through a waiting call of `Rule`'s), its overrides no longer join the calls on a `Rule`
  receiver, and with `references = "calls-and-bases"` it no longer gives `MUT204` or `EFF201`
  "subclasses `pkg.core.Rule`". A base reached through a local alias of the import
  (`Base = Rule`, then `class Derived(Base)`), an import in the function, a class-body alias, or a
  name the class body binds only after the statement (which Python then reads from the module) is
  now the class, and `references = "calls-and-bases"` also counts a base read from a closure cell
  holding it. A module-level base whose name holds the class on one path and another class on
  another (`try: from pkg.core import Base` / `except ImportError: Base = object`) no longer counts
  for `"calls-and-bases"`, as a construction through that name does not. Projects with
  `call-owners` contracts or effect boundaries can get new `MUT204` and `EFF201` reports for such
  aliased bases, and lose the false ones above.
- A base heki names no class for keeps its place in the class's MRO as a base heki knows nothing
  of: a value its class statement's scope binds, an expression (`with_metaclass(Meta)`, `*bases`),
  a module variable (`Base = declarative_base()`), and the bases of a class statement in a function
  too large to model. A method or special method no project class along the MRO defines may come
  from it, so a call of one is unresolved instead of one an instance lacks, `super().__new__(cls)`
  is no plain allocation, and a union holding the class no longer drops it from a call it may
  answer.
- A value annotated `type[C]` or `typing.Type[C]` (a parameter, a local, an attribute, a module
  global, a return or property annotation, the items of a container, also optional or quoted) is
  the class object of `C` or of a subclass, as `cls` in a class method is: calling it constructs
  `C`, a class method called on it runs `C`'s, and an attribute read through it reads `C`'s class
  attribute. `MUT204` missed these constructions and calls (also for a target with an argument
  list, `factory(is_dict=True)` with `factory: type[DataType]`) and now reports them; a class
  object of a protocol, of `Any`, or of one of several classes is of no known class, as before.
  `typing.Type[C]` of such a class is now of no known class too, as `type[C]` was.
- Calling a property's value, `self.data_type(is_dict=True)`, runs the getter as reading the
  property does and calls what the getter's return annotation says it returns, so a property
  returning `type[DataType]` constructs `DataType` there and one returning an instance calls its
  `__call__`. heki took such a call for a call of the getter with the call's arguments, so `MUT204`
  missed it, and a target with an argument list never matched it.
- `MUT203` (`read-owners`) and an effect boundary's `read-targets` see reads through a class
  object, which read the class attribute: `DataType.HOLDS_MEMBERS`, `cls.HOLDS_MEMBERS` in a class
  method, `type(data).HOLDS_MEMBERS`, and `model_type.HOLDS_MEMBERS` with `model_type:
  type[DataType]`, also through `getattr`. Only reads through an instance were reported, so
  contracts on class attributes can get new reports.
- A call target with an argument list (`pkg.f(kind=True)`) reads a keyword as Python binds it: a
  keyword naming a positional-only parameter no longer passes its value to that parameter. With
  `def f(kind=False, /, **kwargs)`, `f(kind=True)` leaves `kind` false and puts `True` in
  `kwargs`, so `MUT204` and `EFF201` no longer report it as a call of `f(kind=True)`, and report it
  as one of `f(kind=False)`; `f(True, kind=False)` passes `True`. A call that raises `TypeError`
  instead of running the function passes nothing: a parameter bound by a position (or the
  receiver) and a keyword, a keyword naming no parameter of a function without `**kwargs`, a
  position past the parameters of a function without `*args`, or a parameter without a default
  left unbound (`guarded(kind=True)` with `def guarded(required, *, kind=True)`), unless `*` or
  `**` unpacking may bind it. The receiver of a method call is its first position: with
  `def check(*args, kind=False)` in a class, `obj.check(kind=True)` passes `kind=True` (the
  receiver lands in `*args`), and a method taking no positional parameter and no `*args` raises.
  A keyword naming no parameter of a function with `**kwargs` still passes its value under its
  name, and a keyword never binds `*args` or `**kwargs` themselves. The rules that follow an
  argument into the project function it is passed to (a parameter the function changes, consumes,
  or tests against a constant) no longer bind such a keyword to a positional-only parameter or to
  `*args` / `**kwargs` either.
- An argument list matches a module's number or boolean constant bound once, as `EFF101` evaluates
  them: with `FLAG = True` or `LIMIT = 0` in a module (also imported from another module, unless a
  module rebinds it), `f(kind=FLAG)` passes `True` and `f(level=LIMIT)` passes `0`. It reads a
  module's constants through every form of the read: a name the function imports itself
  (`from settings import FLAG` inside it) and an attribute of the module (`settings.FLAG`,
  `cfg.LIMIT`) pass their values as a module-level name does, under the same rules on rebinding.
  The language server follows the constant's module changing it. `MUT204` and `EFF201` report the
  calls passing such constants, which no argument list matched before.
- A call target with an argument list (`"pkg.types.DataType(is_dict=True)"`), and an effect
  boundary's `call-targets` entry with one, match a call passing the constant through a `**` dict
  display with string constant keys that nothing changes: `DataType(**{"is_dict": True})`,
  `flags = {"is_dict": True}` then `DataType(**flags)`. The display's entries bind as written
  keywords bind, also into `**kwargs`, a parameter without a default, or a dataclass field. A call
  naming one keyword twice (`DataType(is_dict=True, **{"is_dict": True})`, or in two displays)
  raises `TypeError` and passes nothing; `MUT204` reported such a call. Any other `**` mapping (a
  parameter, `dict(...)`, a display something changes, a display with a computed key) still passes
  nothing it holds.
- A positional argument binds only a positional parameter, as Python binds it: one past them lands
  in `*args` (a new tuple holding it), or the call raises `TypeError`, and binds no parameter of
  the function. With `def log(msg, *args, extra=None)`, `log("x", items)` no longer binds `items`
  to `extra` (a false `MUT110` when `log` changes `extra`), and with `def drain(*its)` iterating
  `its`, `drain(gen)` no longer consumes `gen` (a false `MUT106`). The rules that follow an
  argument into the project function it is passed to all bind positions this way. Whether the
  function keeps such an argument is what it does with `*args`, which holds it: a copy handed to a
  helper's `*objs` in a second position is no longer taken to be under construction when the
  helper keeps the tuple (`MUT201` / `MUT205` missed the write after it, and now report it), and
  one handed beside a keyword-only parameter is judged by `*args`, not by that parameter. A copy
  handed by keyword after `*` unpacking (`show(*extra, label=dup)`) is bound to its parameter
  exactly: a helper that does not keep that parameter no longer makes the copy leave its
  construction (a false `MUT205` / `MUT201`).
- With `references = "calls"` (or `"calls-and-bases"`) on `call-owners` and on the `calls` token of
  effect boundaries, a scope nested in a function hands on what the function binds to a name it
  reads: a class body (`class Config: options = staticmethod(Options)` after `from pkg.core import
  Options` in the function), a nested function, a lambda, a generator expression, and a
  comprehension with a scope of its own (before Python 3.12), also inside a class body. `MUT204`
  and `EFF201` missed these references and now report them at the name the nested scope reads, as
  a module import read there already was.
- A write through an alias of a guarded attribute is followed into the scopes nested in the
  function binding it: `extras = field.extras` and then `def inner(): extras["a"] = 1`,
  `lambda: extras.setdefault("b", 2)`, a comprehension or generator expression with a scope of its
  own, at any depth, is a `MUT201` write of `Field.extras`, as the same write in the function is.
  An alias of an entry of the attribute's container (`entry = field.meta["k"]`) is one too, and,
  with `unresolved = "report"`, an alias of an attribute of an object of unknown class is a
  `MUT205` write. A variable a nested scope rebinds (`nonlocal`), or one the function binds to two
  different attributes, holds no alias. `write-owners` contracts can report these writes, which
  they missed.
- `vars(obj)` (the builtin, not a name shadowing it) is `obj.__dict__`, and `|=` updates either in
  place. `vars(field)[KEY] = 1`, `vars(field).setdefault("required", v)`, `del vars(field)[KEY]`,
  and a local alias of the namespace are `MUT201` writes of the attribute they name;
  `vars(field).update(...)` and `field.__dict__ |= {...}` (also through `vars` or an alias) are
  `MUT205` writes of a name heki cannot tell, as `field.__dict__.update(...)` is. Reads through
  `vars(obj)` are reads (`MUT203`, `MUT206`, `MUT111`, `reads-targets` boundaries), and
  `vars(self).pop("prop", None)` invalidates a cached property for `MUT101`, as
  `self.__dict__.pop("prop", None)` does. An object the function constructs stays under
  construction when it is handed to `vars`, and rebinding an attribute of a shallow copy through
  `vars(copy)` or `copy.__dict__ |= ...` makes it the copy's own, so changing it no longer changes
  the original (`MUT114`, `MUT201` through helpers). Contracts can report these writes and reads,
  which they missed.
- With `unresolved = "report"`, a `write-owners` contract reports (`MUT205`) an attribute name
  computed at run time written on an object of unknown class (`setattr(target, name, v)`,
  `target.__dict__[key] = v`, `vars(target).update(...)` with `target` unannotated), which may
  write any target: "writes an attribute named at run time (set_attr) on an object of unknown
  class". Each half alone was reported already (a computed name on a target class, a target's name
  on an object of unknown class); together they were silent. A parameter that every caller path
  binds to an object of a class no target covers is not reported, nor a helper that only a
  guarded class's initializer runs on its own `self` (`_setup(self, name, value)` in `__init__`).
- `MUT201`, `MUT203`, `MUT204`, `MUT205` with `attribution = "lexical"`: a class's own
  initialization stays allowed through the helpers it passes `self` to, as the configuration
  documentation says. A method or function whose every path of project callers starts in an
  initializer (`__init__`, `__post_init__`, `__new__`, `model_post_init`, `__setstate__`) of a
  target class handing it its own `self` (`self._process_validators()`, `self._add_decorator(self)`,
  `_setup(self)`, a chain of such helpers) is no longer reported for accessing that object. A helper
  also called from elsewhere, or handed another object, is still reported.
- `MUT202` reads what a call runs from the sites of the object that call returns only: a call
  whose generator or coroutine is never iterated or awaited (`kept = gen(shared)`) is no longer
  reported because another call of the same function with the same argument is
  (`for _ in gen(shared):`). The call whose object is iterated, handed to a function iterating
  it, or awaited is still reported.
- `EFF101`, `EFF103`, `DATA101`: looking up a method raises nothing only when no class the value
  may be under R2 runs code on the read. A class that defines `__getattribute__` or has a
  metaclass heki does not know, or a project subclass or one of its other bases that binds the
  name to a property or other code, now puts an exception edge before the call, so a handler
  that goes on after such a lookup leaves the claim open (`EFF111` / `EFF113` / a heuristic
  `DATA101` report instead of a false exact one). `OPT113`: a key a property computes in a mixin
  of a project subclass leaves the exact tier (the report is heuristic), as one the class or a
  subclass computes already did. These were exact reports in 0.2.1 that could be wrong; 0.2.2
  makes them heuristic, so the default output no longer shows them.
- A relative import names the package's own module: `from .typing import TYPE_CHECKING` no
  longer decides a branch as `typing.TYPE_CHECKING` does, and `from . import subprocess` no
  longer counts as the standard library's module for the path facts (looking up its members may
  raise). Exact `EFF101`, `EFF103`, and `DATA101` claims that relied on either are left open:
  these reports are now heuristic, and the default output no longer shows them.
- A branch the module's constants rule out no longer keeps a loop from its path facts. A length
  test that every path to a loop passes, except such a branch (`if DEBUG: ... else: if
  len(rows) > 8: raise`), now caps the loop's count as a test on every path does (`EFF103`,
  `DATA101`, `OPT113`), and a loop that waits on every way back except such a branch
  (`while True: if DEBUG: continue ... time.sleep(1)`) is paced by time, as one that waits on every
  way back is (`EFF102`, `EFF103`, `DATA101`, `OPT112`). A report on such a loop leaves the exact
  tier (or is not made under 16 trips) instead of claiming a count heki does not know to grow,
  and the reports that need a loop sized by data are not made for a paced loop, so the default
  output shows fewer reports on these loops.
- `EFF101` evaluates more catalog arguments read from module constants: a constant computed from
  other constants (`PAUSE = BASE - 2`), one bound after a star import (`from x import *` then
  `PAUSE = 0`), an attribute of the module (`settings.PAUSE`), and a name a function imports
  itself (`from settings import PAUSE` inside it), under the rules on rebinding above.
  `time.sleep(PAUSE)` or `time.sleep(settings.PAUSE)` with such a constant equal to zero is no
  wait, and a database name read as `settings.DB_PATH` names its file. These were exact reports
  in 0.2.1 that could be wrong; 0.2.2 drops them.
- The language server runs its analyses one at a time, in the order of the editor's messages (an
  edit's analysis takes its place when its debounce ends). Each analysis ran on its own thread
  before, in no particular order, so the diagnostics could depend on which one started first: of
  documents opened together, one importing a document opened just before it could be analyzed
  first and keep diagnostics without that document until the next save.
- The language server could keep a deleted module for the rest of a session on Windows: a
  document was keyed by the file's own resolved path, which Windows reports under
  `\$Extend\$Deleted` while a deletion is in progress, so closing the document missed it and the
  following Deleted event was skipped. Documents are now keyed by their resolved directory and
  file name, a Deleted event stays authoritative until the file is created, changed, or saved
  again, and a file counts as gone only when reading it finds no file (not when `exists()` says
  so).

## [0.2.1] - 2026-11-21

### Added

- `heki check` colors its `full` and `concise` output and `--diff` on a terminal, as Ruff does:
  paths in bold, rule codes in red, the severity, the source frame and its caret, and the lines a
  diff removes and adds. `--watch` is colored the same way. The output stays plain when stdout is
  not a terminal, or when `NO_COLOR` is set (or `CLICOLOR=0`); `FORCE_COLOR` or `CLICOLOR_FORCE`
  color it anywhere, also over `NO_COLOR`, and the new `heki check --color auto|always|never`
  decides over every variable. `json`, `github`, and `sarif` output, stderr, and the language server
  are unchanged.
- `heki inspect <SYMBOL> [PATHS]...` (experimental) says what heki knows about one function, from
  the analysis `heki check` runs for the same configuration and selection: the effects it reaches
  with their call chains and guards, the parameters, `self` attributes, other objects, module
  globals, and closure cells it changes (with the chain to the body that changes them), the
  parameters it keeps, what it returns, whether it is pure in heki's sense (`pure`, `impure` with
  the reasons, or `unknown` with the first function whose calls heki cannot resolve, and what the
  verdict assumes), its callers (`--callers --depth N` transitively), the reports `heki check` makes
  in it, and the contracts naming it. The symbol is a dotted name, a dotted suffix, or a glob,
  `path.py:LINE`, or `path.py::NAME`; `--output-format json` writes one versioned object. A symbol
  naming no single function exits with 2 and says why on stderr, listing the candidates when there
  are any; with `--output-format json`, an error object with the same candidates takes the place of
  the report.
- `EFF109` (`lock-reacquired-while-held`, opt-in, experimental) reports a non-reentrant lock
  (`threading.Lock`, `asyncio.Lock`, `asyncio.Condition`, `multiprocessing.Lock`) taken again while
  it is held: by a nested `with` or `acquire()`, or by a function the holder calls on its own thread
  or task, any number of calls deep and across modules (a helper on `self`, an awaited coroutine, a
  property, a generator iterated there), when both sides name the lock the same way (an attribute of
  `self` or of another parameter, a module global, a variable of an enclosing function). It does not
  report an acquisition a constant argument switches off, one behind a test of state the holder
  changes (an attribute of the lock's owner, also through its callees, or a module global it sets,
  tested by the function taking the lock or by one on the way to it), a lock given back before it is
  taken again, a lock whose name may be bound to another object first (by the holder, by a function
  it calls, or on the way to the inner acquisition), or a lock another thread gives back as a
  signal. Its facts are computed only while it is selected. `[[tool.heki.ecosystem]]` takes
  `non-reentrant-lock = true` for other lock classes.
- `EFF110` (`exclusive-object-fanout`, opt-in, experimental) reports an object that allows one
  operation at a time (`asyncio.StreamReader`, an asyncpg `Connection`, a websockets connection, an
  aiohttp WebSocket response) used by tasks a function starts together: two of them, or one started
  for every item, through `asyncio.gather`, `asyncio.wait`, an `asyncio.TaskGroup`, or an anyio task
  group, through helpers and keyword arguments. SQLAlchemy's `AsyncSession` is reported only where
  the fan-out can be its first operation since it was made or committed. It does not report
  different objects (a process's `stdout` and `stderr`), uses under a lock, an object each task gets
  for itself, a task started again only once it is done, or a task that may bind the object's name
  first. Its facts are computed only while it is selected. `[[tool.heki.ecosystem]]` takes
  `one-at-a-time` for other methods.
- `effect-boundaries` scopes can check module bodies, what runs when a module is imported: a scope
  naming `<module>` itself (`pkg.gen:<module>`, `pkg.*:<module>`, `pkg.gen.<module>`, or `<module>`
  for every module) makes `EFF201` check the bodies of the modules it names as it checks a scope
  function, through the calls they make. Their module-level environment reads (`PLATFORM =
  sys.platform`, `if sys.version_info >= (3, 14):`), import probes (`try: import yaml` / `except
  ImportError:`), calls, blocking calls, and writes are reported under the qualname `<module>`, and
  so is what the bodies of their classes take from outside the project (`class Settings: home =
  os.getenv("HOME")`). A scope naming only the module (`pkg.*`, `pkg.gen:*`) still leaves its body
  out, so existing boundaries report as before.
- `attribution` on `[[tool.heki.write-owners]]`, `[[tool.heki.read-owners]]`, and
  `[[tool.heki.call-owners]]`: `"call-graph"` (default, the behaviour so far) or `"lexical"`. With
  `"lexical"`, an access is judged in the function whose code holds it, whoever calls that function:
  a private helper reports its writes, reads, and calls itself instead of handing them to its
  callers, and a function that only runs inside allowed functions is no longer allowed. A lambda,
  comprehension, or generator expression is part of the function it is written in, and a class
  body's code part of the function running the class statement. A class's own initialization,
  `exempt-methods`, `fresh-objects`, and the targets of a call contract calling each other stay
  allowed; for `write-owners`, a call handing a typed object to a helper that changes it without
  knowing its class stays the caller's write. With `unresolved = "report"` (`MUT205`, `MUT206`,
  `MUT207`), the callers binding a parameter then only tell its object's class, allowed callers
  included.
- `references = "calls-and-bases"` on `call-owners` and on effect boundaries (`calls`): what
  `"calls"` counts, and a class statement naming a class target among its bases (`class
  Derived(Base)`, also `core.Base` and `Base[int]`), reported as "`<module>` subclasses
  `pkg.core.Base`" for the function running the class statement. A base is matched as a construction
  is, so with `subclasses = false` only the class itself counts; a keyword (`metaclass=Base`) is no
  base. `"calls"` keeps leaving bases out.
- A `call-owners` target, or an effect boundary's `call-targets` entry, may end in an argument list
  of `parameter=value` entries: `"DataType(is_dict=True)"`, `'container_flags(kind="dict")'`. It
  names only the calls that pass each constant (`True`, `False`, `None`, an integer, or a quoted
  string): heki must establish that the argument bound to the parameter is that constant, a literal
  or a string constant bound once, passed by keyword (also to a dataclass or a pydantic model), by
  position where every function the call may run binds it to the parameter, or left out where every
  such default is the value (`True`, `False`, `None`, `0`, or `""`). A call whose argument heki
  cannot tell is not reported, a reference never matches, and such a target names nothing outside
  the project. Reports name the target with its list (`` `bypass_dict` constructs
  `pkg.types.DataType(is_dict=True)` ``). An argument list heki cannot read is a configuration
  error. `MUT207` matches such a target by its name before the list.

### Changed

- Must-fact chains share their callee's hops, which lowers the peak heap of `heki check` and the
  language server by about 0.5 MiB on the memory gate's project (#90).

### Fixed

- `MUT108` and `MUT110` find the call chain down to the function that changes an argument in time
  linear in the calls they pass: an argument handed down through thousands of functions of one
  module no longer takes time quadratic in them.
- A module that only reads the dict `globals()` returns (`globals().get(name)`, `globals()[name]`,
  `name in globals()`, iterating it, `len(globals())`, also through a local alias) keeps its
  constants: a `Final` key of such a module names its attribute again in `obj.__dict__[KEY]` (a
  `MUT201` write, as in 0.1.2, where 0.2.0 gave `MUT205`). Storing into the dict, deleting from it,
  a method changing it (`update`, `setdefault`, `pop`), or handing it on (an argument of a call that
  does not only read it, a returned or stored value, the builtin `globals` itself) still leaves the
  module's names unfixed.
- `reads-environment` effect boundaries (`EFF201`) no longer report `importlib.import_module` and
  `importlib.util.find_spec` importing a module of the project: every text the name may hold names a
  project module (`"pkg.config"`, a module constant, also an imported one), or starts with a project
  package and a dot (`f"pkg.parser.{name}"`, `"pkg.parser." + name`, `"pkg.%s" % name`) whose
  `__init__.py` heki reads and does not rebind `__path__`. A relative name is anchored at `package`,
  a text or the module's own `__package__` or `__name__`. A name heki cannot tell, a module the
  project does not have, a namespace package, and a call inside a `try` that takes an `ImportError`
  stay reported, and a `call-targets` entry naming `importlib.import_module` still matches every
  call of it. The language server follows a module being created or deleted.
- A variable of an enclosing function read in a nested scope keeps its class: `self` and the other
  variables a method or function binds have the class of what it binds to them in its comprehensions
  and generator expressions with a scope of their own (all generator expressions, and comprehensions
  before 3.12), lambdas, nested functions, and nested classes. Their reads and calls were of unknown
  class, so `unresolved = "report"` contracts reported them under `MUT205`, `MUT206`, and `MUT207`
  (`[name for name in names if name in self._given]` in a method), `MUT201`, `MUT203`, and `MUT204`
  missed the ones on a target class, and the default rules did not follow the calls they make
  (`EFF103` through `any(self._query(k) for _ in ...)`). A comprehension's iteration variable read
  by a lambda or generator expression nested in the comprehension has the class of its items too,
  from 3.12 as before (`[any(n in m.names for n in names) for m in models]`). A variable that a
  nested scope rebinds (`nonlocal`, or an assignment expression in a comprehension before 3.12), or
  that the function binds to a value of unknown class, stays of unknown class.
- `type(obj)` of an instance of a project class is a class object that is the class or a subclass of
  it, as `cls` in a class method is: `type(schema)._first_typed(schema)` calls the `_first_typed` of
  the class and of its subclasses that override it, and `MUT204` reports it where `MUT207` reported
  a call on an object of unknown class. It stays unknown for a union, a protocol, and a class
  outside the project; `obj.__class__` is not followed (a class or a subclass may rebind it).
- `MUT110` and `MUT114` no longer state their exact claim where a project subclass of the builtin
  container overrides the changing method or operator (`reverse`, `setdefault`, `sort`, `|=`,
  `__setitem__`, ...), has a custom metaclass, or defines `__getattribute__` (for a named method
  call; operators and item stores bypass it): under R2 the value may be an instance of that
  subclass, so the line may change nothing. These were exact reports in 0.2.0 that could be wrong;
  0.2.1 makes them heuristic. A cached result the function builds with a display, a comprehension or
  a builtin constructor is exactly the builtin class and stays exact. `OPT113` reads the same fact
  for `__iter__` and the view methods, now for any binding of the name in a project subclass.
- `MUT110` no longer reports a change it reaches only through a helper whose parameter is annotated,
  read-only (that helper is checked on its own) or mutable (a type checker reports the argument).
  Those were exact reports in 0.2.0 that could be wrong; 0.2.1 drops them.
- `EFF101` no longer makes an exact report that a catalog call waits when its argument is a module
  constant, bound once, that ends the wait at once: `time.sleep(PAUSE)` with `PAUSE = 0`, a `data:`
  URL constant for `urlopen`, a `localhost` constant for `getaddrinfo` or `gethostbyname`. Those
  were exact reports in 0.2.0 that could be wrong; 0.2.1 drops them. Imported constants count too,
  unless another module rebinds them.

## [0.2.0] - 2026-11-21

### Breaking changes

- Module names change for projects with a `python/` directory or a directory named after the
  project: they follow the source roots ty detects. Besides `src/`, a `python/` directory (the
  maturin layout) and a directory named after the project that holds one of the same name
  (`acme/acme/`) are source roots when they are not packages, so `python/acme/io.py` is
  `acme.io`, not `python.acme.io`, and the imports of `acme` resolve. The names in messages,
  in contract patterns, and in baseline `target`s change with them, and the default rules can
  report calls through the imports that now resolve. `src = ["src"]` restores the earlier names
  (`src = []` for a project without a `src/` layout).
- The project root of a project without a configuration file changes: it is the current
  directory when that holds the checked paths (the language server: its workspace folder), as
  Ruff and ty root it, instead of the top of the enclosing Git working tree, which stays the
  root when heki runs above it. Outside a Git working tree, `heki check pkg` is rooted in the
  current directory, not in `pkg`. Module names, the `path`s of a `--baseline` file, and the
  place of `.heki-summary-snapshot.json` move with the root; a configuration file keeps the
  root where it is.
- Warnings no longer make `heki check` fail: a run that reports only `warning` diagnostics
  (slower code, by default) prints them and exits 0; an `error` (a bug) still exits 1. The new
  `[tool.heki.lint] fail-on = "warning"` and `heki check --fail-on warning` make warnings fail
  the run again (`--fail-on error` overrides the configuration the other way), in every output
  format and in `--watch`. With a baseline, the same threshold applies to the Ratchet
  regressions; a refused `--update-baseline` and pending `--diff` changes still exit 1.

### Added

- `src` (`[tool.heki]`) lists the source roots, as Ruff's `src` and ty's `environment.root`
  do: directories relative to the project root whose files are named relative to them, so a
  subdirectory application (`src = ["backend"]`, for `backend/config/env.py` imported as
  `config.env`) and a `lib/` layout (`src = ["lib"]`) resolve their imports. It replaces the
  detected source roots.
- The JSON output gives every diagnostic its `certainty`, `"exact"` or `"heuristic"`. SARIF
  gives every rule descriptor `properties.precision` (`very-high` when all its reports are
  exact, `medium` otherwise) and the tag `heuristic` to a heuristic descriptor and to every
  heuristic result, read by GitHub code scanning. The language server sets `data.certainty` on
  every diagnostic and links its code to the rule's page (`codeDescription`). `heki rule --output-format json` gives each
  rule's `certainty`, `activation` (`default`, `opt-in`, or `contract`), `heuristic_note`, and
  `default_enabled` (whether it runs with no configuration).
- `[tool.heki.lint] heuristic`, `heki check --heuristic` / `--no-heuristic`, and
  `heki server --heuristic` / `--no-heuristic`: see the first entry under Changed. A `full` or
  `concise` run that leaves heuristic rules off, or heuristic reports out, says how many, and
  how to show them.
- Every rule page says what a report states: the premises of its claim, and which of them a
  heuristic report may not have established. `docs/precision.md` defines exact and heuristic
  reports, the assumptions R1-R7 exact claims rest on, how a rule is certified, and what each
  rule measured.
- `EFF111` (`async-possibly-blocking-call`) and `EFF113` (`loop-possible-db-query`), heuristic: the
  reports `EFF101` and `EFF103` made before, where the new exact claims are not established. See the
  `EFF101` and `EFF103` entry under Changed.
- `sqlite3.connect` of an in-memory database (`":memory:"`, `file::memory:`, `mode=memory`) does not
  wait, and neither do the statements on that connection. A connection waits only where heki
  establishes that it was opened on a file (a literal or a module constant without an in-memory
  form, or a path built from such parts and `__file__`); any other, one opened from a parameter, an
  f-string, or an environment lookup, or only named by an annotation, may be in memory, so its waits
  are not established (`EFF111`; its statements still count for `EFF103`). Reports name such
  connections' methods by the library's API (`sqlite3.Connection.execute`). A pragma that only reads
  or sets an option of the connection (`PRAGMA busy_timeout = 5000`) does not wait.
- Test code, which `lint.relax-async-in-tests` leaves out of `EFF101`, `EFF111`, `EFF105`, and
  `EFF106`, is what pytest discovers: `test_*` functions and the functions nested in them,
  `test_*.py` and `*_test.py` files at any depth, and files under `test/` or `tests/`.
- The ecosystem catalog says when a call waits. A blocking effect waits for input or output or for
  another thread (`blocking_sync`), which can have done its part already. Every wait entry lists the
  arguments that end it at once: `time.sleep(0)`, `Popen.wait(timeout=0)`, a numeric host or
  `localhost` for `socket.getaddrinfo` and `socket.gethostbyname`, a `data:` URL for `urlopen`; no
  rule reports those calls as waiting. Database entries carry `emits` (`always`,
  `on-identity-map-miss` for `Session.get`, `if-pending` for `Session.flush` / `commit` and a
  driver's `commit()` / `rollback()`, `unless-cached` for Django's `QuerySet.count()` / `exists()` /
  `first()` / `last()`, `unless-connected` for a pool checkout), and context managers
  `exit_suppresses` (`false` for files, locks, HTTP sessions, and database connections; `true` for
  `contextlib.suppress`), and calls whose results the environment sizes `items` (`rows`, `lines`,
  `entries`, `text`). New argument tests: `one_of` and `numeric_address`.
- `MUT206` (`unresolved-guarded-read`) and `MUT207` (`unresolved-guarded-call`): `read-owners`
  and `call-owners` contracts take `unresolved = "report"`, as `write-owners` does, and then
  report the reads of an attribute and the calls of a method named like a target on an object of
  unknown class (an unannotated parameter, a loop variable, an untyped call result, `Any`,
  `object`, or a protocol whose implementations heki cannot list), unless every caller binds an
  instance of a project class outside the targets' classes (for a call target naming no class,
  `reset`, one whose MRO finds no `reset` the target names).
- Contract keys and dynamic names follow module-level string constants bound once in their
  module, and class constants declared `ClassVar` or `Final` and bound once, read on the class,
  an instance, or `cls`; a constant without `Final` stops being one when another module rebinds
  or deletes it (`keys.KEY = "x"`, `Keys.KEY = "x"`), and a class constant when its own module
  stores it on the class or an instance outside the class body, or when a subclass's MRO finds
  another definition. A `Final` field of a dataclass is no constant on an instance.
- `MUT112` (`conditional-ownership-mutation`, opt-in, experimental) reports an in-place change of
  a container that is a new object on one path and borrowed state on another
  (`items = given or []`, `d.get(k, {})`, a callee returning a memo or its argument), made
  directly, through a helper, or in a closure, and a store of such a value in `self.<attr>` that a
  method of the class family changes in place.
- `MUT114` (`cached-result-mutation`) reports an in-place change of an object that a
  `functools.lru_cache` / `functools.cache` function returned, which `MUT202` reported without
  configuration before. It runs by default, and a report is exact when the function changes in place
  the list, dict, or set that the cached function returned, the same object on every path: the
  decorator resolves through the imports to `functools` (a module's own `cache` decorator does not
  count), its `maxsize` is left out, `None`, or a literal number above `0`, the function takes a
  parameter besides `self` / `cls`, and every return a run can reach hands out that kind of
  container, by its return annotation or by construction (`html.escape(text).split("\n")` included).
  Its other reports (through wrappers or helpers, an object below the result, a class instance) are
  heuristic.
- `MUT113` (`iterated-container-mutation`, opt-in, experimental) reports a dict, set, or deque
  of `self` changed in place while a method iterates it: by another method of the class while a
  generator is suspended inside the iteration, or by a function the loop's body calls; the next
  step raises `RuntimeError`.
- SARIF output lists every file heki could not read or parse as an `error` notification of the
  run (`invocations[0].toolExecutionNotifications`, with its location), and then sets
  `executionSuccessful` to `false`; the results of the other files are kept. JSON output is
  unchanged: the errors stay on stderr, and the exit code is still `2`.
- `call-owners` takes `subclasses = false`: a class target then means constructing exactly the
  class, so raising a subclass of a guarded exception class is no `MUT204` report. `Class.method`
  targets keep covering overrides.
- Contract names take a module part, `module:qualname`, which names definitions of one module
  without its submodules: `pkg:*` names what `pkg/__init__.py` defines, where `pkg.*` also covers
  `pkg.sub.user.sub_user`. The module part matches the whole module name, exactly or as a glob
  (`pkg.*:run`), and works in every key that names project functions or classes, the class of
  `Class.attr` targets included (`pkg.model:DataModel.fields`).
- Effect boundaries check what a scope reads of the environment it runs in. `call-targets` name
  functions and classes outside the project by their full dotted name (`os.getenv`, `platform.*`),
  and `read-targets` module attributes (`sys.platform`, `os.environ`, also read through
  `from sys import platform`); a dotted suffix or a leading glob still names project functions only.
  The `forbid` token `reads-environment` forbids the calls and reads the ecosystem catalog tags with
  the new `environment` key (`os.getenv`, `platform.system`, `importlib.util.find_spec`,
  `importlib.metadata.version`, `os.environ`, `sys.version_info`, ...), in one report per scope
  function, and with `import-probes = "report"` the imports inside a `try` whose `except` clause
  names `ImportError` or `ModuleNotFoundError`.
- `call-owners` and effect boundaries (for `calls`) take `references = "calls"`: a reference handing
  a target on to be called later counts as a call of it, reported as "`f` hands on
  `pkg.core.decide`": passed to a call (`partial(decide)`, `field(default_factory=Rule)`), stored,
  returned, yielded, raised, or held by such a display, also through an import or a module alias.
  Uses that only name a class (`isinstance`, `except`, a base class, `cast`, a typing subscript, an
  annotation, a comparison) are no reference.

### Changed

- `DATA101` marks a report exact when every premise is established (the update returns on every
  iteration that completes, every path around the back edge carries it, the loop steps through a
  parameter, the rows of a query, the lines of a file, or directory entries, and its trip count is
  not fixed) and heuristic otherwise; its message names the loop's origin and drops "(quadratic
  copying)".
- `EFF101` and `EFF103` state exact claims, each premise established: `EFF101` that whenever the
  reported call returns, a call that waits for the network, a database, a child process, or a sleep
  has run on the event loop's thread, through functions that each make the next call on every path
  on which they return (exception edges included), with every implementation of each call followed
  (protocol receivers are not); `EFF103` that every iteration of a loop over a parameter, the rows
  of a query, the lines of a file, or the entries of a directory sends a database statement. Their
  messages state the claim and its witnesses only: a call whose implementations reach different
  statements names each with the function that makes it, and relates each where it is, and "N+1" and
  "batch the queries" are gone. Everything else they reported is `EFF111` / `EFF113`. Waits on
  another thread (`Thread.join()`, `Event.wait()`, locks, `Queue.get()`, `put()` on a bounded queue,
  `Future.result()`) are `EFF111` only. Both are certified exact, as is `DATA101`
  (`docs/precision.md` has their census and holdout counts), and run by default.
- Only exact reports are shown by default. A report is *exact* when every premise of its claim was
  established and its rule was certified (a false exact report is a bug), and *heuristic* when a
  premise can be open, so that it can be wrong about the code. A heuristic rule runs when `select`
  or `extend-select` names its code or name, and with the new `[tool.heki.lint] heuristic = true`
  (`--heuristic`) also by default and for every prefix and `ALL`, as Ruff's `preview` does. An exact
  rule's heuristic reports (an `OPT` report whose rewrite is not proven) are shown under the same
  conditions. A contract rule runs when its contract is declared, whatever its certainty. The proven
  tier of the eight `OPT` rewrite rules (`OPT101`-`OPT103`, `OPT110`, `OPT111`, `OPT120`, `OPT121`,
  `OPT130`) is exact: a census of every one of its 234 reports on the Stage 0-A corpus, and a check
  of the 235 of one run on a frozen holdout corpus of 100 packages, found none wrong. `OPT113`'s
  exact tier is certified too (8 reports in the census and 6 in the holdout run, none wrong) and
  runs by default. `EFF101`, `EFF103`, `DATA101`, `MUT110`, and `MUT114` are exact too
  (`docs/precision.md` has their census and holdout counts, and lists their certifications).
  `heki check` with no configuration runs the exact rules (`EFF101`, `EFF103`, `DATA101`, `MUT110`,
  `MUT114`, and the proven tier of the `OPT` rules above) and the contract rules and shows the
  reports whose rewrite is proven safe, and `heki check --fix` applies the proven fixes of `OPT101`
  and `OPT102`. `lint.heuristic = true` restores the rules of 0.1; baselines keep their keys, except
  the reports that move to `MUT114` (below).
- `MUT202` (`readonly-return-mutation`) is a contract rule: it reports the declared
  `readonly-returns` producers, and runs when such a contract is declared. Changes of `@lru_cache` /
  `@cache` results move to `MUT114` (`cached-result-mutation`): regenerate a baseline that holds
  them, or add `MUT114` to `ignore`.
- Every output labels heuristic reports: `[error, heuristic]` in `full`,
  `EFF102 [heuristic] ...` in `concise`, `title=heki EFF102 (heuristic)` in `github`, and
  ` [heuristic]` after the language server's message. `heki rule --all` lists each rule's
  certainty and when it runs (`on`, `off`, `opt-in`, or `contract`) instead of
  `default=true` / `false`.
- A rule's default severity follows what happens in the code it reports, not its family: a bug (a
  wrong result, an exception, a lost update, a deadlock, or a broken contract) is an `error`, slower
  code a `warning`. `EFF101`, `EFF102`, `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules default
  to `warning` instead of `error`; the other rules stay `error`. This changes the output label, the
  SARIF level, the language server's severity, and the exit code (see Breaking changes: a warning no
  longer fails the run). `[tool.heki.lint.severity]` still overrides it. Each rule page shows its
  default severity, and `heki rule --output-format json` gives each rule's `consequence` (`bug`,
  `minor-bug`, or `slowdown`). A bug that is rarely harmful is a `warning` too: `MUT110`
  (`readonly-param-mutation`), a broken read-only annotation.
- `MUT110` names the line where the helper changes the parameter, in the message and as a related
  location: "`median` passes its read-only parameter `values` to `helpers.sort_values`; whenever
  line 2 of `sort_values` runs, it changes the caller's object in place". It no longer says that
  every call changes it. `MUT110` is exact and runs by default when the line changes a builtin
  container (`list`, `dict`, `set`, ... by annotation, construction, or an `isinstance` test); a
  change of a value heki does not know as one (a helper that types nothing), or one heki finds only
  where a generator another function returns is iterated, names no line, and that report is
  heuristic.
- `OPT` messages state their claim and nothing else: what the statement does each time it runs in
  the loop (`` `rows = rows + [...]` copies the whole list each time it runs in the loop ``),
  without "on every iteration", which heki does not establish, and without cost estimates
  ("(quadratic)", "(O(n) per iteration)", "(O(n²))", "(O(n·m))"). `OPT110` names the container it
  scans (a list or a tuple), and `OPT130` says the constructor builds a new container for the
  membership test, not "the same container", which only a proven rewrite establishes. The rule pages
  state the claim the same way: its premises are the container's builtin type, the loop, and, for a
  rule's exact tier, the proven rewrite; no size is claimed. A proven report of a size-dependent
  `OPT` rule in a loop whose trip count the code fixes or caps (`range(50)`, `rows[:100]`, a display
  of 20 items, a length test such as `if len(rows) > 100: raise ...`) is heuristic: true, but no
  evidence either way.
- `OPT113` reports carry a tier. A report is in the exact tier when each key the inner loop loads is
  a plain attribute of an item whose class heki knows (a dataclass, `attrs`, or `NamedTuple` field,
  or what the class stores, with no property or other descriptor of that name in the project) or an
  item of a builtin container, both loops step through the function's inputs (parameters, or
  attributes or items of them), an inner item whose key differs runs nothing but the comparison (no
  statement before the test or after the `if`, no earlier `and` operand, and an inner iterable that
  is a builtin container by its type or construction, not a value of unknown type, a generator,
  `map`, `filter`, or another call), and the inner loop steps through the same collection, with the
  same keys, on every outer iteration; a loop whose trip count the code fixes or caps has no exact
  report. Its message states that claim ("for each item of `orders`, the loop over `customers`
  compares `order.customer_id == customer.id` and does nothing else for an item that does not
  match"); the other reports are heuristic. The help names a `set` or `dict` only for keys known to
  be hashable, and an index built before the outer loop only for an inner collection that stays the
  same; otherwise it states the condition ("if the keys are hashable, ..."). For a mapping the inner
  loop steps through by its own keys, it says to look each outer key up in the mapping.
- `OPT103`'s help for a `tuple` accumulator says to extend a list and convert it once with
  `tuple(...)`, not to join the pieces.
- `EFF102` and `EFF113` also report the function a builtin calls once per item: the function
  handed to `map`, `filter`, `itertools.starmap`, `itertools.filterfalse`, and
  `functools.reduce`, and the `key` of `sorted`, `list.sort`, `min`, `max`, and
  `itertools.groupby` (`sorted(users, key=lambda u: score(conn, u))`), when the items are not a
  fixed number and heki can tell which function it is. Its body runs at the call for every rule,
  so `EFF111` sees its blocking calls too. A `functools.partial` handed to such a builtin is
  followed to the function it calls.
- `MUT107` (`hash-attr-mutation`) is opt-in: it runs only when `select` or `extend-select` names it,
  also with `lint.heuristic = true`. Its message states the claim only: "`Tag.rename` rebinds
  `self.name` outside initialization, and `Tag.__hash__` reads it".

### Fixed

- An f-string's replacement fields are reads of their values: each is converted and formatted
  where it stands, as CPython does (which may run the value's `__str__`, `__repr__`, or
  `__format__`), also in a format specification and in a template string's specifications,
  and the f-string is computed from them. The Soundness lane no longer proves a
  `collections.deque` rewrite safe for a list an f-string shows (`OPT120` / `OPT121`: the
  text of a `deque` differs), and `OPT113` no longer reports a traversal whose inner collection
  is computed from the outer element through an f-string (`index[f"{name}"]`).
- A project module that cannot be read or does not parse still owns its module name: the names
  under it resolve to nothing, never to a module of the same name the catalog lists. A broken
  `requests.py` in the project no longer makes `requests.get` a blocking call. The language
  server and `heki check --watch` keep such a file as the same unknown module while it does not
  parse.
- `heki check --fix` no longer rewrites `s = s | t` to `s |= t` (`OPT102`) where the set's
  iteration order can be seen afterwards. Growing a set in place can order the same elements
  differently from copying it, so a function that iterated, converted, formatted, or returned the
  set could return another result after the fix. The set form is fixed only when the set is just
  tested afterwards (`in`, `len`, truthiness, `==`); its other reports say
  `[not auto-fixable: SetOrderUnobserved(...)]`. The dict forms keep their insertion order and
  are fixed as before.
- `EFF102` and `EFF103` no longer count a `functools.cached_property` getter as running on
  every read: it runs once per instance, like a lazy initialization of `self`, also when
  `cached_property` comes from a module that re-exports it (`kombu.utils.cached_property`). A
  loop reading it on an instance the loop does not construct is not reported.
- `EFF102` and `EFF103` no longer report a client or query created only while a local variable
  the loop carries is unset (`if conn is None: conn = connect()`), only while a first-iteration
  flag holds (`if first: ...; first = False`), or only while a module global is unset
  (`global _session`).
- `EFF102` and `EFF103` no longer report a client or query that every way on from leaves the
  loop (followed by `return`, `break`, or `raise`): it runs once per run of the loop.
- `EFF101` no longer reports `result()` or `exception()` of a `concurrent.futures.Future` known
  to be done: under `if f.done():`, or once `await asyncio.wrap_future(f)` has returned.
- `EFF111` no longer reports `put()` on a `queue.Queue`, `LifoQueue`, or `PriorityQueue` that is not
  known to be bounded: built without a positive `maxsize`, or one heki cannot follow to where it is
  built. A `put` waits only while its queue is full. heki follows the queue into local variables,
  the attributes its class family stores, module globals, and parameters whose callers bind known
  queues; an `effect-boundaries` contract forbidding `blocking-sync` counts a `put` the same way.
- `EFF107` (`unretained-async-task`, opt-in) no longer reports a task whose bound method is
  passed to a call or stored, as in `self.addCleanup(task.cancel)` or
  `loop.call_later(1, task.cancel)`: the bound method holds the task.
- `EFF107` no longer reports a call that makes no new task because its argument is known not
  to be a coroutine: the result of a plain `def` or a generator function, such as a method
  returning a future (`asyncio.ensure_future(event.wait())`), or a future from
  `loop.run_in_executor`, `loop.create_future`, `asyncio.gather`, `asyncio.wrap_future`, or an
  annotation. The `coro=` and `coro_or_future=` keyword forms are checked the same way.
- Calling an `async def` gives a coroutine: a method called on the result without `await` no
  longer resolves on the function's return annotation, so the rules stop following it there.
  `await` and `async with` still give the annotated type, and awaiting a future gives what it
  holds, not the future.
- A value typed with a project `Protocol` and handed to a helper that does not type its
  parameter is an instance of the protocol and of its implementations: the helper's writes are
  `MUT201` writes of those classes, and `MUT205` reports a write to a protocol whose
  implementations heki cannot list. `MUT109` matches such a write against the targets of each
  class once.
- A call target naming no class (`reset`) gives `MUT204` the initialization of the classes
  defining the methods it names: `self.reset()` in their `__init__` is no report.
- `MUT205` uses the class an `isinstance` test around a write narrows its object to.
- A list or set comprehension that collects the results of a call no longer binds each result to
  the call's first parameter: `[load(graph, raw) for raw in items]`, with `load` returning a
  `readonly-returns` value, is no `MUT202` report.
- A `return` no run reaches (after a `while True:` loop that no `break` leaves, or under
  `if False:`) is not what the function returns: a wrapper returning a cached or
  `readonly-returns` value only there is no producer, and changing its result is no `MUT202`
  report.
- `MUT112` no longer counts an attribute of an object the function makes itself
  (`visitor = Visitor()`, then `visitor.errors`) as borrowed state, nor a value that a flag
  parameter copies (`if not in_place: x = x.copy()`).
- `MUT113` no longer counts the changes a function makes to a container it has just bound to the
  attribute (`self.xref = {}`, then `self.xref[k] = v`), nor a store or a `defaultdict` read under
  a key the container holds (past `if self.items.get(k) is None: raise KeyError(k)`, inside
  `if k in self.items:` at any depth).
- `MUT107` reads the `__hash__` of the writer's instances: each `self` method and property the hash
  calls is the one the writer's class finds along its MRO, not an override in another subclass
  (`Expression.__hash__` reading `self.identity` reads `self.lhs` only on the instances of the
  subclass whose `identity` reads it).
- `MUT101` and `MUT107` no longer report a write that is no plain store: to an attribute that a
  class along the MRO binds to a property (`@property`, `@x.setter`, `@x.deleter`,
  `x = property(...)`; a raising deleter changes nothing), on a class whose MRO defines
  `__setattr__` or `__delattr__`, and on a class with a base heki names no class for
  (`class Proxy(with_metaclass(Meta))`, `Base = declarative_base()`), whose metaclass may install
  descriptors.
- `MUT107` (`hash-attr-mutation`) no longer reports a write that cannot change a hash a `set` or
  `dict` has filed: an in-place change (an item store, `append`) of an attribute `__hash__`
  hands whole to `hash()` (`hash(self.items)`: a list or `bytearray` there cannot be hashed, and
  a project value answers for its own hash), a writer whose class defines its own `__hash__`
  (or `__eq__` alone) below the hash's class, and a private helper that only `__init__` and
  other such helpers call (`__init__` -> `self._load()` -> `self._decode()`). A writer in a
  subclass with its own `__hash__` is now reported against that hash.
- `MUT202` (`readonly-return-mutation`) no longer reports a shared object filling its own memo
  (a cache-named attribute changed in place, a store under `if k not in ...`, `setdefault`, a
  lazy initialization), also in a method or helper it is handed to, nor a change of a copy a
  project class's own `copy()` makes (it copies as deeply as its body does).
- `MUT202` reports a change below a shallow copy made with `dict(...)`, `list(...)`,
  `tuple(...)`, `set(...)`, `frozenset(...)`, or a display that only unpacks the shared value
  (`{**shared}`, `[*rows]`), as for `.copy()`; they shared the values below and were taken as new
  objects. A helper changing an attribute's object below its own shallow copy of a parameter
  (`draft = copy.copy(post); draft.tags.append(t)`) now changes that parameter (`MUT202`,
  `MUT108`, `EFF201` `mutates-params`).
- `DATA101` no longer reports a value rebuilt from arithmetic on the previous one, such as a
  recursion that computes `x = np.concatenate((x - np.outer(d, a), [a]))` or a fixed-size
  quaternion product: every entry of the new array changed, so there are no unchanged parts to
  collect and combine once. A list that holds the previous value (`pd.concat([df] + parts)`)
  is still reported.
- A helper taking a path or a buffer is no longer taken to open the file (or fetch the URL) when
  its caller hands it a buffer or `None` (`EFF101`, `EFF102`, `EFF103`, `EFF105`, `EFF106`,
  `DATA101`): `hasattr(buf, "write")` and `isinstance` with the `io` classes are guards too, an
  `io.StringIO` / `io.BytesIO` the caller constructs, a display, or a comprehension decides
  them, and a test of a parameter the helper rebinds on some paths (`if buf is None: buf =
  StringIO()`) is decided per path. `EFF201` still reads no guards.
- Sizes the code states are no longer taken as data-sized (`EFF102`, `EFF103`, `DATA101`, and
  the `OPT` rules): a builtin constructor of a fixed iterable (`list(range(7))`,
  `tuple(".;:")`), a string constant, a comprehension over fixed iterables or a new list filled
  a fixed number of times (`[c for c in LABELS if c in seen]`, `ids.append(...)` for each of a
  few cards), a slice with constant bounds (`cases[:3]`), and an iterable a length test on every
  path to the loop caps (`if not 1 <= len(cards) <= 6: raise ...`, `assert len(xs) <= 3`). A
  module body's loops and comprehensions over imported constants, and generator expressions
  and comprehensions before 3.12 over constants of other modules, get the same sizes as the
  code of a function.
- A module-level tuple or string stays fixed when other code puts it in a list or passes it to
  a function (an `EFF103` report on a loop of `CREATE TABLE` statements).
- `DATA101` no longer reports an accumulation in a loop whose trip count the code fixes
  (`for is_p_wave in [False, True]`, `range(4)`).
- Polls and retries are no longer taken for loops over data (`EFF102`, `EFF103`, and the
  size-dependent rules): a loop that sleeps or waits with a timeout on every path back to its
  test (`while not job_done(): time.sleep(5)`, `for _ in range(30): ... sleep(1)`), a `while`
  loop over a counter the code bounds (`i = 1` ... `while i < 6:` ... `i += 1`), a loop until a
  stop event is set (`while not stop_event.is_set():`), and a retry over a tuple target naming
  the attempt (`for attempt, proxy in enumerate(proxies):`).
- `EFF103` no longer reports DDL built at run time or taken from constants: an f-string, `%`,
  or `.format()` starting with `CREATE` / `ALTER` / `DROP` / `PRAGMA`, SQLAlchemy's `text()` of
  one, and the statements of a module's schema constants (a tuple of statements, the pieces of
  `SCHEMA.split(";")` or `SCHEMA.splitlines()`).
- `EFF101` no longer reports `socket.getaddrinfo` with the `AI_NUMERICHOST` flag, which parses
  a numeric address and never asks a resolver.
- A file that is one definition, class, lambda, or generator expression with nothing after it
  (no final newline) is checked: its function was taken for the module body, which has the same
  span, so it was never analyzed, and `heki check` panicked on such a generator expression
  (`(x async for x in xs)`).
- `heki check` no longer overflows its stack on a loop no path enters (after a `return`,
  `raise`, or `break`) that computes a value from itself (`d = d.x`, `d = d[mask]`): the value
  was defined by itself, and the walks along definitions went around it forever.
- A module-level name bound once to another object by name is that object, in its module and
  imported from it, unless another module rebinds it: `_set = object.__setattr__` makes
  `_set(node, "kind", v)` a `MUT201` write, and `sleep = time.sleep` makes `sleep(1)` in an
  `async def` an `EFF101` report. Any other global a module binds is never the builtin of the same
  name: after `open = functools.partial(...)`, `open(path)` is no blocking `builtins.open`
  (`EFF105`), and a call of it is unresolved unless a `[[tool.heki.ecosystem]]` entry declares it. A
  name heki does not see the module bind (a compiled submodule, a star import of one) keeps what the
  catalog says of it (`mypkg._native.read`).
- A method that no project class of the receiver's MRO defines is no longer taken from a base
  outside the project that is not known to define it (`abc.ABC._copy_model_type`,
  `typing.Generic.result_type`): the call is unresolved, as a call heki cannot follow. Special
  methods, public methods of builtin types, and the members the catalog lists still come from the
  base, when no base heki knows nothing of comes before it.
- `getattr(obj, "attr"[, default])` with a constant name is a load of the attribute for the write
  contracts, also behind a walrus
  (`if (extras := getattr(self, "extras", None)) is not None: extras["k"] = 2` is a `MUT201` write
  of `Node.extras["k"]`).
- A method, property, or function that returns an attribute of an argument on every `return`
  (`return self.items`) hands out that object: `node.members().append(1)` and `node.view.append(1)`
  are `MUT201` writes of `Node.items`. It does so on a class whose reads run it: not through a
  `cached_property` (an assignment can replace what the instance keeps), not on a member of a union,
  or a class, whose own attribute of the name comes first or is stored on the class outside its
  body, and not for a function that stores the attribute itself
  (`items = self.items; self.items = []; return items`) or a keyword-only parameter.
- `object.__new__(Node)`, also through an alias, and `Node.__new__(Node)` where no class of the MRO
  defines `__new__` construct a `Node`: the new object has its class, and with
  `fresh-objects = "allow"` a helper filling it is no `MUT201` report.
- A glob in the last segment of a `call-owners` target or an effect boundary's `call-targets`
  matches within the function, method, or class name, as the attribute of a `Class.attr` target
  does: `pkg.*._*` no longer names every function of a private module (`pkg.parser._concern.typed`),
  nor `pkg.api_*` the functions of `pkg.api_helpers`, so such functions are no targets that may call
  the others, and their calls are reported.
- A report of a glob target names the attribute, function, or class it matched
  (`reads `pkg.types.DataType._flag``, was `reads `pkg.*._*``), and one report standing for several
  members lists the others; the diagnostic target, and so the baseline key, stays the configured
  text.
- `call-owners` contracts (`MUT204`) and the `calls` of effect boundaries look a call's targets up
  from the callee's names instead of trying every target, and `MUT204` indexes the targets of all
  its contracts together: a contract of 1,300 targets on a 200,000-line project took about 30 s and
  now takes about 1 s, with the same reports.
- A read or a call through a value typed with a project `Protocol` that declares the member is
  judged by the protocol, the type the code uses it through: `def f(h: Host): h._m` is no `MUT203`
  read of `_m` of the classes implementing `Host`, `h._helper()` no `MUT204` call of theirs, and
  what an implementation's private method reads or calls inside stays with it instead of being
  handed to the caller (also when other callers call it through the class and take it over). A
  member the protocol does not declare is still one of the implementations', and a write through the
  protocol still writes their attribute.

## [0.1.2] - 2026-11-21

### Fixed

- The source distribution carries the pages, changelog, and documentation generator its tests
  read, so `cargo test --workspace` passes in the unpacked archive (the 0.1.1 release stopped
  there before publishing to PyPI).

## [0.1.1] - 2026-11-21

### Changed

- `MUT111` and `heki check --profile` are experimental: `MUT111` reports the readers of the stale
  writes `MUT101` finds, so it shares `MUT101`'s precision, and `--profile` reads the output of
  CPython 3.15's sampling profiler, whose format can still change. The new
  [Experimental Features](https://heki.koxudaxi.dev/experimental/) page lists every experimental
  feature, and `heki rule` says when a rule is experimental.
- Small displays and loop bounds now go up to 16 items (8 before), so loops whose fixed trip
  count is 9 to 16 and containers of 9 to 16 items no longer get size-dependent reports
  (`OPT103`, `OPT110`, `OPT111`, `OPT112`, `OPT113`, `OPT120`, `OPT121`, `OPT130`, `EFF102`,
  `EFF103`).

### Fixed

- The errors of files that cannot be read or parsed (and of files that changed on disk during
  `--fix`) print the paths diagnostics print: relative to the working directory, without a
  leading `./` (`error: pkg/broken.py:1:7: syntax error: ...`, was `./pkg/broken.py`), also
  in `--watch`, `heki snapshot`, and `heki assumptions`. The hazards `heki assumptions` lists
  print those paths too, also for a directory given as an absolute path.
- On Windows, `json` output, errors, and `heki assumptions` write paths with `/` separators,
  as the other output formats do (`pkg/a.py`, was `pkg\a.py`), and the paths heki resolves
  (the project root and the files under it that messages name, such as a configured baseline,
  and the language server's paths in its log) no longer start with `\\?\`.
- On Windows, a checkout keeps the repository's LF line breaks (`.gitattributes`), so a heki
  built there prints the rule documentation (`heki rule`) as written, without CR characters.
- The language server, when the client names no workspace folder, indexes the working directory
  in the form it compares document paths in; on Windows a document could otherwise be missed
  as part of the project.
- `OPT113` (`nested-loop-equijoin`) no longer reports a join when the code fixes the size of
  either loop, such as a module tuple of operation names or `range(10)`: the cost then grows
  with the other side only. Its help for the grouped index now says to read each outer key with
  `.get(key, [])`, so that a key with no element keeps its empty list.

## [0.1.0] - 2026-11-21

The first public preview.

### Added

- `heki check` checks a project, or the files and directories given, with Ruff-style rule
  selection (`select`, `extend-select`, `ignore`, `per-file-ignores`), suppression comments
  (`# heki: ignore[CODE]`, and `# noqa: CODE` for compatibility), output formats (`full`,
  `concise`, `json`, `github`, `sarif`; paths relative to the working directory, as in Ruff),
  and exit codes `0` / `1` / `2`. The target Python version (`py311` to `py315`) comes from
  `requires-python` or `--target-version`, and `--watch` re-checks on every change.
- 31 rules in four families:
  - Mutation and state: `MUT107`, `MUT109`, `MUT110`, `MUT201`, `MUT202`, `MUT203`, `MUT204`,
    `MUT205`, and the opt-in `MUT103`, `MUT106`, `MUT108`, and `MUT111`, and `MUT101`
    (experimental: its precision outside a few code bases is still low, and it may change).
  - Execution effects: `EFF101`, `EFF102`, `EFF103`, `EFF201`, and the opt-in `EFF105`,
    `EFF106`, and `EFF107`.
  - Data pipelines: `DATA101`.
  - Complexity rewrites: `OPT101`, `OPT102`, `OPT103`, `OPT110`, `OPT111`, `OPT112`, `OPT113`,
    `OPT120`, `OPT121`, and `OPT130`.
- `MUT111` (`cached-property-stale-read`, opt-in) reports each function that reads a
  `@cached_property` that a method can leave stale (a `MUT101` finding), with the writers as
  related locations; under a Ratchet baseline, a new reader of a stale value is one new
  diagnostic.
- Proven-safe rewrites: `heki check --fix` applies the unconditional `OPT101` / `OPT102` fixes,
  `--include-size-dependent` adds the size-dependent ones in every function, `--profile` alone
  applies them in the hot functions of a sampling profile (CPython 3.15's profiler or py-spy),
  and `--diff` previews them. A fix that turns a list into a `collections.deque` also rewrites its `list` annotation
  and adds the import in sorted order to the standard-library imports.
- Contracts in `[tool.heki]`: `write-owners` (`MUT201`), `read-owners` (`MUT203`),
  `call-owners` (`MUT204`), `readonly-returns` (`MUT202`, followed through the functions that
  return a producer's result), `invalidation` (`MUT109`), and `effect-boundaries` (`EFF201`, with
  `reads-targets`, `calls`, and `allow-writes` / `write-universe`); `forbidden-writers` /
  `forbidden-readers` / `forbidden-callers` restrict an owner contract to a layer. Targets can
  name container entries (`Class.attr["key"]`) and use module-level `Final` string constants as
  keys; `fresh-objects = "allow" | "report"` decides whether a write that constructs its object
  counts (allowed by default), and `unresolved = "report"` makes a `write-owners` contract count
  the writes heki cannot tie to a class (`MUT205`).
- A catalog of library behavior (blocking network, database, and file calls, their async
  counterparts, offloading helpers, locks and transactions) for the standard library, requests,
  httpx, urllib3, aiohttp, SQLAlchemy, SQLModel, psycopg, psycopg2, PyMySQL, Django, redis,
  pymongo, boto3, pandas, numpy, the offloading helpers of anyio, trio, Starlette, and FastAPI,
  and asgiref (`sync_to_async`), asyncer (`asyncify`), and Django Channels
  (`database_sync_to_async`), also followed as decorators; extensible with
  `[[tool.heki.ecosystem]]`.
- Generator functions are followed where their generators are iterated (`for`, comprehensions,
  unpacking, `yield from`, consuming calls, lazy wrappers, project functions iterating them),
  generators returned by helpers included; a generator handed to a framework
  (`StreamingResponse(rows())`) is not reported.
- Receiver typing for the call graph: container item types (`list[Model]`), return annotations
  along the MRO, `Self`, copies, `functools.partial`, `typing.cast`, unions of up to three
  classes, `isinstance` narrowing, and the structural implementations of project `Protocol`s.
- Effect guards: a branch the caller's arguments switch off is not followed
  (`load(name, cache=False)`), and a client created by a lazy initialization counts once per
  object, not once per loop iteration.
- Ratchet baselines (`--baseline`, `--update-baseline`), keyed by file, function, rule, and
  target instead of line numbers, that count violation sites (`version = 2`); older files keep
  counting reports until `--update-baseline`.
- Every diagnostic is one sentence saying what happens, and what to do about it is a separate
  help text: a `= help:` line in the `full` output, a `help` field in JSON (`null` when a rule
  has no advice for the report), `properties.help` in SARIF, and the last related-information
  entry in the language server; `concise` and `github` print the message only. A contract's
  `message` is the help of its reports.
- `heki snapshot` saves the effect summaries of public functions for `MUT103`.
- `heki server` (alias `heki lsp`), an incremental language server: call chains as related
  information, quick fixes for the proven-safe rewrites, and suppression quick fixes.
- `heki rule` (alias `heki explain`) explains a rule; `heki assumptions` lists the functions the
  rewrite proofs cannot see through (`eval`, `exec`, `locals()`, frame introspection, and
  functions too large to model).
- A size budget per function bounds heki's memory on any input: a function whose model would
  pass it is left unmodeled (no rewrite in it, its body one call heki cannot resolve), and a
  function whose rewrite proof would be too large gets no `OPT` finding.
- Wheels for Linux (x86_64 and aarch64 with glibc, x86_64 with musl), macOS (arm64 and x86_64),
  and Windows (x86_64), and a source distribution.

[0.43.2]: https://github.com/koxudaxi/heki/compare/v0.43.1...v0.43.2
[0.43.1]: https://github.com/koxudaxi/heki/compare/v0.43.0...v0.43.1
[0.43.0]: https://github.com/koxudaxi/heki/compare/v0.42.0...v0.43.0
[0.42.0]: https://github.com/koxudaxi/heki/compare/v0.41.0...v0.42.0
[0.41.0]: https://github.com/koxudaxi/heki/compare/v0.40.0...v0.41.0
[0.40.0]: https://github.com/koxudaxi/heki/compare/v0.39.0...v0.40.0
[0.39.0]: https://github.com/koxudaxi/heki/compare/v0.38.0...v0.39.0
[0.38.0]: https://github.com/koxudaxi/heki/compare/v0.37.0...v0.38.0
[0.37.0]: https://github.com/koxudaxi/heki/compare/v0.36.0...v0.37.0
[0.36.0]: https://github.com/koxudaxi/heki/compare/v0.35.0...v0.36.0
[0.35.0]: https://github.com/koxudaxi/heki/compare/v0.34.0...v0.35.0
[0.34.0]: https://github.com/koxudaxi/heki/compare/v0.33.0...v0.34.0
[0.33.0]: https://github.com/koxudaxi/heki/compare/v0.32.1...v0.33.0
[0.32.1]: https://github.com/koxudaxi/heki/compare/v0.32.0...v0.32.1
[0.32.0]: https://github.com/koxudaxi/heki/compare/v0.31.0...v0.32.0
[0.31.0]: https://github.com/koxudaxi/heki/compare/v0.30.0...v0.31.0
[0.30.0]: https://github.com/koxudaxi/heki/compare/v0.29.0...v0.30.0
[0.29.0]: https://github.com/koxudaxi/heki/compare/v0.28.0...v0.29.0
[0.28.0]: https://github.com/koxudaxi/heki/compare/v0.27.0...v0.28.0
[0.27.0]: https://github.com/koxudaxi/heki/compare/v0.26.0...v0.27.0
[0.26.0]: https://github.com/koxudaxi/heki/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/koxudaxi/heki/compare/v0.24.0...v0.25.0
[0.24.0]: https://github.com/koxudaxi/heki/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/koxudaxi/heki/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/koxudaxi/heki/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/koxudaxi/heki/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/koxudaxi/heki/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/koxudaxi/heki/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/koxudaxi/heki/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/koxudaxi/heki/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/koxudaxi/heki/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/koxudaxi/heki/compare/v0.14.2...v0.15.0
[0.14.2]: https://github.com/koxudaxi/heki/compare/v0.14.1...v0.14.2
[0.14.1]: https://github.com/koxudaxi/heki/compare/v0.14.0...v0.14.1
[0.14.0]: https://github.com/koxudaxi/heki/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/koxudaxi/heki/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/koxudaxi/heki/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/koxudaxi/heki/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/koxudaxi/heki/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/koxudaxi/heki/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/koxudaxi/heki/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/koxudaxi/heki/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/koxudaxi/heki/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/koxudaxi/heki/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/koxudaxi/heki/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/koxudaxi/heki/compare/v0.2.7...v0.3.0
[0.2.7]: https://github.com/koxudaxi/heki/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/koxudaxi/heki/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/koxudaxi/heki/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/koxudaxi/heki/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/koxudaxi/heki/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/koxudaxi/heki/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/koxudaxi/heki/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/koxudaxi/heki/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/koxudaxi/heki/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/koxudaxi/heki/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/koxudaxi/heki/releases/tag/v0.1.0
