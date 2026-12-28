# Development

This page covers building and testing heki, its checks against CPython, the memory budget, the
documentation, releases, and the crates. [`AGENTS.md`](https://github.com/koxudaxi/heki/blob/main/AGENTS.md)
lists the invariants every change must keep, and [Every check](#every-check) below the checks.

## Build and test

```console
$ cargo build
$ cargo test --workspace --profile ci
$ cargo clippy --workspace --all-targets -- -D warnings
$ cargo fmt --all -- --check crates/heki/tests/*.rs
```

- The tests are end to end first: they run the real `heki` binary and the real LSP server
  (`heki server --stdio`) on small projects.
- The files of `crates/heki/tests` are modules of eight test binaries, `part1` to `part8`: a binary
  for each file takes twice as long to build. The macro of `crates/heki_test_files` puts every file
  there into the part its name hashes to, so a new file needs no entry anywhere. A
  file runs as a binary of its own when `crates/heki/Cargo.toml` names it as a `[[test]]`:
  `lsp_oracle`, `e2e_analysis_bounds`, and the binaries the documentation job of CI builds alone. The tests of a file have
  its name in front (`e2e_mut114::...`), and `cargo test -p heki --test 'part*' e2e_mut114::` runs
  them and builds the one part again after an edit. Cargo does not notice an added file in a test
  build it already has: the part the file belongs to then fails and names the command that builds it
  again. rustfmt does not look into the macro, so name the files to it, as above.
- A test waits for `heki` by what it reports, not by the clock: a wait for the language server's
  diagnostics ends when `heki/stats` shows the server idle, and fails then if they never came. The
  only time limit, `HANG` in `crates/heki/tests/common/mod.rs`, stops a run, a reply, or a
  `--watch` report that never comes. A debug build on a loaded CI runner can take many times its
  usual time without hanging.
- The `--fix` tests run the original and the rewritten programs on CPython and require identical
  output. They use `python3.15`, or the interpreter in `HEKI_TEST_PYTHON`.
- Every `heki check` and `heki recommend` of the end-to-end tests that can use the cache runs
  twice, cold and then warm from a fresh cache folder, and the test fails unless the warm run
  takes the stored result and prints the same bytes.
- `lsp_oracle.rs` and `cache_oracle.rs` run each step's `heki check` with the cache the earlier
  steps left, which restores their analysis and analyzes again what the step changed, and the
  test fails unless it prints the bytes of a run with no cache. `HEKI_CACHE_TRACE=1` makes a run
  name on stderr the way it took (`hit`, `warm`, or `cold` with the reason), and on a line of its
  own the way to the base of `--since` (`base hit`, `base warm`, or `base cold`), and
  `HEKI_CACHE_REFRESH_LIMIT` sets how many files a restored run may analyze again before it
  analyzes the whole project (`none`: no limit). Both are for tests and measurements only.
- `e2e_since_histories.rs` generates small Git histories and compares the reports of
  `heki check --since` with those of two full checks, one of the new files and one of a checkout of
  the base: every report the base did not have, in any file. It runs each `--since` with the cache
  as well, with and without a limit on the files analyzed again, and the output must stay the same.
  `HEKI_SINCE_HISTORIES=0..1000` runs that range of histories: run some hundreds after a
  change to discovery, the module layout, baseline keys, or what the cache keeps.

### Coverage

```console
$ CARGO_INCREMENTAL=1 cargo llvm-cov --workspace --profile ci-coverage --show-missing-lines --fail-uncovered-lines 3
```

- Every line is covered except three that cannot run: the `_ => {}` arms for assignment,
  augmented-assignment, and `del` targets in `crates/heki_ir/src/builder.rs`, which the parser
  rejects. CI fails on any other uncovered line.
- The summary counts the unit-test build and the normal build of a function separately and keeps
  the better one, and it counts a closure that never runs as missed. Cover each function
  completely from one side: end to end for analysis code, unit tests only for small guard
  functions.

### In CI

```console
$ cargo nextest run --workspace --cargo-profile ci
```

- CI builds the tests once per platform and runs them in parallel shards with
  [cargo-nextest](https://nexte.st), each test in a process of its own. macOS and Windows build
  them in the `ci` profile of `Cargo.toml` (the library crates at `opt-level = 1`, the
  dependencies at 3: the real binary the tests spawn runs 3.7 times as fast as in `dev`; no debug
  information, so a backtrace has no line numbers). Linux
  runs them once, in the coverage jobs. A test that holds a long
  sequence of steps, such as the language server's editing sessions, is split into independent
  tests, so the shards stay short.
- `scripts/ci_test_shards.py` splits the tests over the shards by their measured time, from the
  table of the configuration in `scripts/ci_test_durations/`: `linux-coverage`, `macos` and
  `windows` (the same test takes a different time on each platform). The slow tests go to the shard with the
  least work so far, the others by the length of their names, and the slowest of a shard start
  first. A binary a run leaves out takes no part in the split. A test missing from a table still
  runs in exactly one shard. A stale table only unbalances them. Refresh the tables after a release
  and after a change that adds slow tests, from the logs of the last green runs: fetch the log of
  each shard job (`gh api repos/koxudaxi/heki/actions/jobs/ID/logs > shard-N.log`), then run one
  command per table, with the shard logs of one run comma-separated (a second run of the same
  configuration may follow as another argument; its times are scaled to the first and averaged):
  `python scripts/ci_test_shards.py durations --table windows LOGS`. `macos` and `windows` come from
  a push run, which runs every test there, and `linux-coverage` from any run.
- The test harnesses are built at `opt-level` 0 through a rustc wrapper
  (`scripts/ci_test_opt0.rs`, set as `RUSTC_WORKSPACE_WRAPPER` by the build steps): the code that
  drives `heki` and compares its output gains nothing from optimization, the harness of a crate's
  unit tests compiles the whole crate a second time, and the libraries and the binary keep their
  level (forwarded through `sccache` on the non-incremental test builds).
- A pull request leaves `lsp_oracle` and `e2e_analysis_bounds` out of the Windows build and
  shards: `lsp_oracle` compares the language server with `heki check` on one machine, and
  `e2e_analysis_bounds` counts platform-independent walk steps (`--walk-steps`). Neither depends
  on Windows, and together they take most of the Windows suite's time. The coverage shards run
  both on pull requests.
- A pull request does not test macOS, whose few runners made it wait longer than everything else.
  Pushes to main, releases, and manual runs run everything on every platform, and a release needs a
  green run of its commit. To test a branch on macOS before the merge, start the CI workflow on it
  by hand (`gh workflow run ci.yml --ref BRANCH`).
- On Linux the tests are built and run from the unpacked source distribution, which must
  therefore carry every file they embed or read (`include` in `pyproject.toml`).
- Linux runs the tests instrumented for coverage, in the `ci-coverage` profile (the library
  crates at `opt-level = 1`: optimizing can only remove counters, so a line can show as uncovered
  but none is hidden, and the suite runs about 3 times faster than at `opt-level = 0`), in 8
  shards. A failing test fails its shard, as on the other platforms. The processes of a test
  binary share a pool of raw profiles instead of writing one file each. Each shard merges its
  profiles, and one job reports and enforces the limit. A process writes its counters when it
  exits, so the tests' `Lsp::stop` ends a language server only once it is idle: an analysis still
  running at the exit leaves some of its counters counted and others not, and a line counted as
  the difference of two counters, such as a `continue`, can then lose the one run that reached
  it. The build job sets `CARGO_INCREMENTAL=1`: a
  non-incremental build at `opt-level = 1` inlines small functions across crates, and the report
  shows them as uncovered. The local coverage commands set `CARGO_INCREMENTAL=1` explicitly, so a cargo configuration with `build.incremental = false` does not change the report.
- The non-incremental jobs that compile the workspace (the macOS and Windows test builds, the one
  `heki` build shared by the CPython checks, and the memory gate builds) compile the library
  crates of the workspace through [sccache](https://github.com/mozilla/sccache) on the GitHub
  Actions cache: a push to main writes, a pull request reads, and so compiles only the crates it
  changes, those that depend on them, and the binary or test harnesses. rust-cache keeps the
  dependencies (which the `pre-commit` hook job also reuses). sccache refuses incremental builds,
  so the coverage build compiles the workspace crates itself.

### Running the tests from an archive

A fast machine can build the test binaries and a slower one of the same platform can run them,
from a copy of the workspace at any path:

```console
$ cargo nextest archive --workspace --archive-file heki-tests.tar.zst
$ # copy heki-tests.tar.zst and the workspace sources to the other machine, then there:
$ cargo nextest run --archive-file heki-tests.tar.zst --workspace-remap /path/to/heki
```

- The copy needs the sources the tests read (`docs/`, `tests/`, `scripts/`, `CHANGELOG.md`, and
  so on), not a `target/` folder: `git archive HEAD` gives enough.
- The tests take every workspace path when they run: the package directory from
  `CARGO_MANIFEST_DIR` and the `heki` binary from `NEXTEST_BIN_EXE_heki`, which nextest sets to
  the remapped places. Under plain `cargo test` they fall back to the paths Cargo compiled in. The
  helpers are `repo_root`, `paths::manifest_dir` and `heki_exe` in `crates/heki/tests/common/`; unit
  tests of other crates include `common/paths.rs` with `#[path]`. `architecture_walks.rs` fails
  on a test that compiles a path in with `env!` or `file!`.
- The archive holds no doc tests (nextest does not run them).

## Every check

The checks a change passes, each described in the sections below.

```bash
cargo fmt --all -- --check crates/heki/tests/*.rs
cargo clippy --workspace --all-targets -- -D warnings
# The crates another tool can use without heki's configuration and contracts, built as it builds them.
cargo clippy -p heki_env -p heki_semantic -p heki_ir --no-default-features --all-targets -- -D warnings
cargo test --workspace --profile ci
# Every line is covered except three parser-rejected arms (Coverage above).
CARGO_INCREMENTAL=1 cargo llvm-cov --workspace --profile ci-coverage --summary-only --fail-uncovered-lines 3
# The Soundness lane must not depend on the Advisory lane: no `heki_effect` here.
cargo tree -p heki_soundness -e normal,build,dev
cargo run -p heki -- rule --all

# heki_semantic against the CPython symtable, both ways (zero disagreements; CI runs 3.11-3.15)
python3.15 tests/symtable_verify/verify_symtable.py --heki target/debug/heki tests/symtable_verify/fixtures/
# Import facts against CPython, both ways (zero disagreements; CI runs 3.11-3.15)
python3.15 tests/import_verify/verify_imports.py --heki target/debug/heki tests/import_verify/fixtures/
# Layer 1 knowledge base sentinels
python3.15 tests/sentinel/verify_soundness_kb.py
# Layer 2 rows of the standard library that type a value, on the running interpreter
python3.15 tests/sentinel/verify_stdlib_kb.py
# The container family table (`ContainerFamily`) against the running interpreter
python3.15 tests/sentinel/verify_container_families.py
# Layer 2 rows against releases of their distributions (needs uv and PyPI; its own workflow)
uv run --only-group sentinel --isolated --python 3.12 python tests/sentinel/verify_ecosystem_kb.py
# Adversarial Soundness counterexamples (every one Blocked or Disproved)
python3.15 tests/difftest/counterexamples.py
python3.15 tests/difftest/soundness_e2e_counterexamples.py
# Classes a value of a container ABC may be (each runs project code the exact claim rules out)
python3.15 tests/difftest/container_abc_counterexamples.py
# Calls that may run an implementation heki does not see (the exact claim rules them out)
python3.15 tests/difftest/cached_result_counterexamples.py
# Comment lines an unused-suppression fix takes away (each fixed text runs as its source does)
python3.15 tests/difftest/suppression_fix_counterexamples.py
# Shapes the IR models (frames, bindings, paths); CPython 3.15 only (template strings, PEP 798)
python3.15 tests/difftest/ir_counterexamples.py
# The declaration reader against scripts/build_typeshed_kb.py on typeshed and the fixtures, and
# each bundled namespace read alone against the embedded skeletons
python3.15 tests/library_types/differential.py --heki target/debug/heki
# The checked-in typeshed tables against the generator at its pinned typeshed revision
python3.15 scripts/build_typeshed_kb.py --check
# The pylint and bandit names of inline suppressions against their pinned releases (needs uv and PyPI)
python3.15 scripts/build_tool_codes.py --check
# Generated documentation
cargo build --release -p heki
python3.15 scripts/build_docs.py --heki target/release/heki --check
python3.15 scripts/build_llms_txt.py --check
# Peak heap of `heki check` and the `--watch` engine on a generated project (a counting build)
cargo build --release -p heki --features count-alloc
python3.15 scripts/check_memory.py --heki target/release/heki
# Analysis cost of generated shapes at the largest size heki models (1 s / 1 GiB per shape, and
# the counting build above: the gate also compares the heap of two sizes)
python3.15 scripts/check_walk_shapes.py --heki target/release/heki
# The scripts of the release workflows
uvx --python 3.12 --from "pytest==8.4.2" --with "pyyaml==6.0.3" --with "jsonschema==4.25.1" pytest scripts/tests
```

## Checks against CPython

```console
$ cargo build
$ python3 tests/symtable_verify/verify_symtable.py --heki target/debug/heki tests/symtable_verify/fixtures/ tests/corpus/
$ python3 tests/import_verify/verify_imports.py --heki target/debug/heki tests/import_verify/fixtures/
$ python3 tests/sentinel/verify_soundness_kb.py
$ python3 tests/sentinel/verify_stdlib_kb.py
$ python3 tests/sentinel/verify_container_families.py
$ python3 tests/difftest/counterexamples.py
$ python3 tests/difftest/soundness_e2e_counterexamples.py
$ python3 tests/difftest/container_abc_counterexamples.py
$ python3 tests/difftest/cached_result_counterexamples.py
$ python3 tests/difftest/suppression_fix_counterexamples.py
$ python3.15 tests/difftest/ir_counterexamples.py
```

CI runs them on CPython 3.11 to 3.15 (`ir_counterexamples.py` on 3.15 only).

| Script | Checks |
| ------ | ------ |
| `verify_symtable.py` | heki's scope analysis against CPython's `symtable`: the scope tree (kind, name, definition line, parent), bindings, parameters, `global` / `nonlocal` declarations, and every read. Every target must exist and every file must parse on the running CPython, except fixtures marked for a newer one in their name (`312_315`, `313_315`, `_314`, `pep810`). A run that compares no file fails. |
| `verify_imports.py` | heki's import facts (`heki inspect --imports`) against CPython: each fixture module is imported first in a fresh interpreter that records the imports the module bodies run, and the `body` edges are compared both ways (every recorded import is one of heki's `body` sites, and every unconditional one heki lists that no `ImportError` handler guards is recorded). An `ast` reader checks the function, `TYPE_CHECKING`, and `lazy` classes. The fixtures under `py315` need CPython 3.15. |
| `verify_soundness_kb.py` | every claim of the Layer 1 knowledge base (`kb/soundness/builtins.toml`), on the running interpreter |
| `verify_stdlib_kb.py` | the Layer 2 rows of the standard library that type a value (`kb/ecosystem/stdlib.toml`: attribute rows, the class a method returns, a method's copy of its receiver, the value a holder's method returns), on instances it builds of each class, subclasses too, and that each `[[patches]]` row names positional parameters of its callable in the roles it gives them (`patch_rows.py`) or, for a function that changes an argument in place, changes that argument when it is called (`change_rows.py`) |
| `verify_container_families.py` | the container family table (`ContainerFamily::TABLE`): each row's class is in its family as the row says, every public class of the standard library that a class can derive from and that implements a family's read-only ABC has a row (and the read-only classes no class can derive from, such as `types.MappingProxyType`, are where the row says), the ABCs of the rows are nominal, and what opens a family (a registration, a subclass's `__subclasshook__`) |
| `counterexamples.py` | that the naive rewrites heki refuses really change behavior |
| `soundness_e2e_counterexamples.py` | that the rewrites earlier versions of heki made of these shapes change behavior. The end-to-end tests check that heki now blocks or disproves each |
| `ir_counterexamples.py` | that the rewrites heki made before the IR modeled a shape (a binding, an alias, a path) change behavior. Needs CPython 3.15 |
| `container_abc_counterexamples.py` | that a value of a container ABC may be of a class that runs project code when the writer iterates it (a project implementer through the ABC, `UserDict`, or `list`, a registered class, a `register` heki cannot resolve, a `__subclasshook__`, a structural ABC). `e2e_mut101_exact.rs` checks that heki reports each heuristic |
| `cached_result_counterexamples.py` | that a call whose one project target is cached may run an implementation heki does not see, which caches nothing (an object of a class outside the project with a protocol's method, a class taking the method from a base made at run time), so the change reaches no kept list. `e2e_mut114.rs` checks that heki reports each heuristic and the call through the cached class exact |

The Layer 2 rows of the distributions the catalog lists (`[[distributions]]`) are checked against
releases of each distribution:

```console
$ uv run --only-group sentinel --isolated --python 3.12 python tests/sentinel/verify_ecosystem_kb.py [--only DIST] [--version DIST==VERSION]
$ uv run --only-group sentinel --isolated --python 3.12 python tests/sentinel/verify_typeshed_thirdparty.py [--layout-only] [--only NAMESPACE]
```

The second script checks the layout of the bundled library stubs (`kb/ecosystem/typeshed_thirdparty.tsv`)
and, against a release of each library in the range its `D` row names, that the classes, module
functions and module variables the rows name publicly are there.

The analysis never reads the versions a project has installed, so its output does not depend on
the environment. A catalog row holds across the whole `verified` range of its distribution, and
a row whose meaning changes within that range is left out of the catalog.

For the oldest and the newest release the `verified` range admits, and the first and the last of
each major release, the first script installs the release in a throwaway environment (with its dependencies as
they were a day after its upload) and checks that each `[[attributes]]` row's attribute, read on
an instance, is of exactly the row's class, that each `[[held_classes]]` row's attribute is the
row's class itself, that pytest passes each `[[fixtures]]` row's fixture to a generated test as
an instance of the row's class (and an `[[attributes]]` row of a class only a fixture makes is
read on the fixture's value), that each `[[patches]]` row names positional parameters of its
callable in the roles it gives them, that each `async_safe` method is a coroutine function (or returns an
awaitable) and each blocking one is not, and that each `return_type = "Self"` method returns an instance of
the receiver's class, also on a subclass. The clients and builders run with the network refused.
For each `[[requires]]` row (what installing a distribution installs with it), it reads the
metadata of the same releases on PyPI, installing nothing, and checks that the release requires
each distribution the row lists without an extra, on every platform and every Python version the
release supports.
It needs `uv` and PyPI, so it runs in its own workflow (`sentinel.yml`): when the catalog or the
script changes, and weekly, so that a new release that breaks a row fails there first.

### Run-time oracle

```console
$ cargo build --release -p heki
$ python3.15 tests/oracle/test_checkers.py
$ python3.15 tests/oracle/run_oracle.py --heki target/release/heki --seeds 2000 --time-limit 600 --out /tmp/oracle --minimize
```

The oracle checks heki's exact reports against what the code does when it runs, step 4 of [How
a rule becomes exact](precision.md#how-a-rule-becomes-exact):

1. `generator.py` composes small multi-file projects, one seed each, from a grammar of the shapes
   the exact claims' premises talk about: helpers several calls deep, dispatch over subclasses,
   unions, protocols, and mixins, loads that may raise (a property whose getter raises, a
   subscript, a call) inside and outside `try`, early returns, loops with `break` and
   `continue`, `with` blocks whose manager suppresses or not, functions handed to `map` and
   `sorted(key=)`, `functools` caches, module constants against parameters, and project
   subclasses of the builtin containers. Each project has a `heki.toml` and the entry points
   with their inputs, which make the loads raise one at a time.
2. `driver.py` runs `heki check --output-format json` on the project and keeps the reports whose
   certainty is `exact`. `plan.py` turns each into a claim and the places to watch.
3. `child.py` runs every entry point on its inputs with recording fakes of the catalog calls
   (`fakes.py`: `time.sleep`, `requests`, `sqlite3`, `socket`, `subprocess`, `urllib`, queues,
   `numpy`, `pandas`), so the program runs offline. `monitor.py` records with `sys.monitoring`
   which call was running, which iteration of a loop, and which line, when each fake was called,
   what each line changed, what the objects a line plan names hold in an attribute, and how
   many references the program keeps to the object a change ran on when its line ends.
4. `checkers.py` refutes a claim from the runs: an `EFF101` call that returned without a waiting
   call during it, an `EFF103` iteration that completed without a statement, a `DATA101`
   iteration whose new value was not built from the previous one, a `MUT110` or `MUT114` line
   that ran without changing the object the report names, a `MUT115` line that changed another
   object than the copied value held at the access path when the copy line ran (or left it as it
   was, or whose copy held another object there. `monitor.py` loads each path at those lines
   without running code of the program), a `MUT118` deep copy whose copy kept the `object()` the
   original held in the attribute, a `MUT119` change whose object the program still holds when
   the statement ends (or that ran a method of the program, or whose assigned result is not
   `None`), a `MUT106` second pass that got an item, an `OPT` accumulator of another type,
   or an `OPT113` inner item with a different key that ran more than the comparison. For the
   `OPT` rewrites, the driver applies `heki check --fix` with the size-dependent rules selected
   to a copy and compares results, exceptions, arguments, output, and library calls on the same inputs.
5. `minimize.py` shrinks a refuting project, running heki again on every candidate, until no
   statement can go.

`premise_generator.py` generates from the premise table instead (`--mode table`, and `--mode both`,
the default, alternates the two): for an exact rule it reads the premises `heki rule
--output-format json` lists, and builds a program that keeps all of them or strips one, false
by construction on an input the program runs. With a premise stripped, an exact report of the
rule is a refutation whatever the runs show (step 1 of the certification, premise stripping). A
base program heki does not report is counted, not refuted. A premise of the table the generator
cannot strip stops the run, so the generator grows with the table. `--table-heki` takes the
table from another build, to check a release older than the table with it, and `--table-rules`
keeps only the rules it names, for the oracle run of one rule's certification.

For the rules whose heuristic reports record the premises they leave open (`OPEN_PREMISE_RULES`
in `premise_generator.py`: `EFF101`, `EFF102`, `EFF103`, `EFF105`, the `OPT` rewrites, `OPT113`, `DATA101`,
`MUT106`, `MUT110`, and `MUT114`), a program with a premise stripped is also run through `heki
dump-open-premises`: each heuristic report of the claim has to name the stripped premise among
its open ones, since the causes come from the decision that made the report heuristic. A report that does not is an oracle finding of its own kind, written to
`unrecorded/` beside the refutations and counted with them for `--fail-on-refutation`. A heki
without the command (an older release) skips the check.

The reports of a rule in `CAPPED_RULES` (`MUT106`) stay heuristic until the rule is certified. For
its programs, the reports `heki dump-open-premises` prints with no premise open are the claims.

The import rules `IMP102`, `IMP104`, `IMP201` and `IMP302` have programs of their own, made only when `--table-rules`
names them (`import_runs.py`). Each is a whole project: a package whose modules import each other
while they load, in a distribution or in an application without packaging metadata, or a distributed
package that imports development code, a package with an `import-boundaries` contract its code breaks, or a distributed package that imports a distribution of an extra. The claims are the reports `heki dump-open-premises` prints
with no premise open, also while the rule's tier is capped at heuristic. Each is checked by the
import it is about, in a fresh interpreter without its site-packages (`python -I -S`). For `IMP102`, each module the report names
is imported first from the directories heki derives the names from, and has to raise the
`ImportError` of a partially initialized module at the reported statement. A `.pyx` file stands for
a compiled extension: the run builds it to a module without source, which heki does not read. For
`IMP104`, the project's wheel is built with its own backend (`uv build`, or `pip wheel` without
`uv`: setuptools, Hatch, uv or Flit) and unpacked alone on `sys.path`, and importing the reported
module has to raise `ModuleNotFoundError` for the development module at the reported import. For
`IMP201`, importing the reported module has to load the forbidden one. For `IMP302`, the wheel is
built as for `IMP104`, stand-ins for the distributions the program's `uv.lock` resolves are put
beside it, and importing the base module the report names has to raise `ModuleNotFoundError` for the
extra's module at the reported import. The
program's own import runs too, and the summary counts per premise the programs whose import raised:
every base program of `IMP102`, `IMP104` and `IMP302`, and with a premise stripped none, but for
**Installed names** and **Spelled names**, which no run under heki's names shows, and for the
`IMP302` programs whose build leaves out a module on the way or whose own handler ends the load
before the reported import. A run that does not end as the program was built is
an oracle error.

A refutation is a heki bug unless the program breaks one of the assumptions R1 to R10. The oracle
reports such a case as a violation instead (for example a library call whose deciding argument is
computed, R6), and the generator keeps its programs inside them. The output directory holds
`summary.json` and one folder per refutation with the project, `finding.json`, and with
`--minimize` the shrunk repro in `min/`. Runs take a seed range (`--seeds`, `--start`), stop
starting new seeds after `--time-limit` seconds, and use `--jobs` processes.
`--fail-on-refutation` makes a refutation fail the run. An oracle error always does (heki
failing on a project, a child process that crashed or timed out, the recorder failing). The programs need CPython 3.12 or newer.
CI runs the checker tests and seeds 0 to 199 with `--fail-on-refutation` on CPython 3.12 to
3.15.

## Boundary equivalence

`crates/heki/tests/e2e_boundary_equivalence.rs` checks a principle of the effect rules through the
binary: moving the value an effect depends on into a helper's parameter (annotated or not, one or
two helpers deep), a factory's return (with or without a return annotation), a module constant, a
function `asyncio.to_thread` runs, or a factory called through `functools.partial` does not
change what heki reports about the effect. Each row of the table is an expression (a connection
opened in memory or on a file, also one a module constant names, a sleep, also of a value read
from the environment, a URL, a queue, a flag, the rows of a query) and the statement using it. The
test writes the row in every form and requires the code and certainty the inline form reports, or
no report where the inline form has none.

Today's exceptions are listed in `GAPS` with what each form reports instead, grouped by the fact
heki does not carry across that boundary. The list is exact: a form that starts to report as its
inline form does fails the test until its line is removed, so the list only shrinks as the facts
cross more boundaries, and a form that changes otherwise fails it too.

To add a row, add a `Row` to `ROWS` (the rule, the module's setup, the expression and the class
annotating it, the statement using it as `{v}`, and the calls that make the value, whose own
reports are not the use's), run the test, and check every difference it prints: a difference is a
new gap, which goes to `GAPS` only with the fact it lacks, or a bug.

## Check latency

`python3 scripts/bench_check.py --heki target/release/heki` times `heki check .` on the project
`scripts/check_memory.py` generates: with an empty cache, with nothing changed, and after an
edit that adds a report, each the median of seven runs (`--runs`). Compare two binaries on one
machine with the same `RAYON_NUM_THREADS`.

`HEKI_TIMING=1 heki check --no-cache ...` prints to stderr the wall and CPU time of each phase of
the run: reading the files, parsing, the declarations, the local summaries, linking the index,
propagation, the rules and the output. A phase whose CPU time stays close to its wall time runs on
one thread. Phases a phase runs again are indented under it. `heki recommend` and `heki init` print
the same table: the discovery run, then each phase of the advice with the analysis it runs.

## Memory

```console
$ cargo build --release -p heki --features count-alloc
$ python3 scripts/check_memory.py --heki target/release/heki
```

- CI fails when the peak heap of `heki check` (with and without an ownership contract), of
  the `--watch` engine, or of `heki recommend` (with and without the contract) on a generated
  project exceeds its budget in the script. Each run writes a cache folder of its own, as the
  first run of a project with the cache on does. Two edits follow, each with a `heki check` that
  restores the analysis the `check` run kept, under the budget of `check`: one that analyzes one
  file again, and one that reaches too many files and analyzes the whole project.
- The peak heap is the most bytes heki holds at once, counted by the allocator of a
  `count-alloc` build (release builds leave the feature off). The counting build also runs its
  parallel work on the thread running the command alone, what `RAYON_NUM_THREADS=1` asks
  without the second thread whose timing would move the peak. No allocator cache, memory
  pressure, or thread timing changes the count: every run reads the same bytes, and one run per
  mode suffices. The total of the bytes allocated is printed next to it.
- Each budget is the peak on Linux when it was set, plus 25 %. Another machine reads a few
  hundred bytes more or less, from the length of the generated project's path. The heap budgets
  were last set on 2026-12-26, from peaks of 59.36 (`check`), 52.36 (`watch`), 74.79 (`owners`),
  89.81 (`recommend`) and 91.12 MiB (`recommend --owners`). The margin is 25 % because a few
  percent made every change to the analysis fail the gate on noise. The gate is there for a large
  regression. The release build's Linux budgets were set the same day, from the highest of the
  last three runs on main (`check` 133.5, `watch` 126.7, `owners` 151.5 MiB), and its macOS `check`
  budget from 97.1 MiB.
  The macOS `watch` and `owners` budgets stay at 104 and 151 MiB, less than 25 % above their
  peaks of 90.1 and 124.6 MiB.
- A budget changes, down or up, only with the owner's decision. A change that would exceed one
  first finds what grew (below) and removes it where it lives. When the growth is the cost of
  facts a default rule needs, the measurements go to the owner.
- The generated project is shaped after what dominates heki's memory on real code bases: typed
  field writes reached through long chains of private helpers (with an ownership contract, every
  caller keeps the write sites they hand over, with their chains), effect chains below
  `async def` entry points, and many modules and classes (every file's check reads the project's
  declarations).

On every CI run (pull requests, pushes to main, and the run `release.yml` starts when the release
commit has no successful one on main), a release build also runs the three modes of `heki check`
and `--watch`, and its peak memory as the system sees it, the lowest of three runs, stays under a
coarse budget: about 25 % above it when the budget was set. This peak also holds what the heap
count leaves out: the allocator's fragmentation, what the threads of the parallel work keep (a
counting build runs that work on one thread), its mappings, and the code.
It is the resident set size on Linux and the physical footprint on macOS, each platform with its
own budgets.

```console
$ cargo build --release -p heki
$ python3 scripts/check_memory.py --heki target/release/heki --measure rss
```

To find what grew:

- the script prints each mode's peak and total heap bytes, so counting builds of two commits
  compare to the byte.
- a heap profiler (`dhat` in a scratch build, or heaptrack on Linux) shows the allocation sites
  live at the peak.
- `/usr/bin/time -l` (macOS) or `-v` (Linux) gives the peak memory of a run as the system sees
  it.

## Analysis cost

heki's time and peak memory grow about linearly with the size of the source. The shapes that
break this are rare in small samples and common in large generated files: a module of tens of
thousands of lines, a function of several hundred. A new walk, fixpoint, or per-function state
follows these rules:

- A walk through the inputs of a phi, or through both operands of an expression, keeps its
  answer per value and question. A depth limit does not bound it: with k inputs per step, depth
  8 is k^8 paths. A loop header's phi is its own input once per `continue`, and chains of
  `isinstance` tests and `match` statements multiply the inputs.
- A fixpoint joins its facts and never replaces them, so each pass can only grow them, and it
  also has a pass limit. Past the limit the facts are unknown, and no rule reports from them.
- A pass over a loop runs again only the transfers that read a fact changed since they ran. The
  type inference notes what each transfer reads (`infer::reads`), and a transfer that reads
  anything the notes do not cover runs in every pass.
- A function's types are inferred only by the analyses that read them, and an analysis that needs
  few functions tells them apart by their instructions or their call sites first. A site names
  what the call runs where the tests around it narrow its receiver. The types alone may resolve
  the call to another function, so such an analysis also takes the functions
  `CheckContext::calls_beyond_sites` answers for.
- Facts are kept per SSA value, not per variable per block. State that grows with a function has
  a budget proportional to the function's source bytes, as the IR and proof-state budgets in
  [scope](scope.md) do. Past the budget the function gets no finding, never a guess.
- A budget or a cap is a count, never a time, so the same input gives the same report on every
  machine.
- A question an analysis cannot decide (a walk past its budget, a size the code does not fix, a
  premise nothing establishes) answers `heki_ir::walk::Answer::Open`, heki's one type for an
  answer that is established or unknown. Each use states what an open answer means to it, with
  `open_means` or a `match`: a rewrite takes it as "no rewrite", an exact report as "no finding",
  and a heuristic report states its own choice there.
- A `finally` body is built once per way out of the `try`. Anything made per copy, such as a
  class body, is made once. The copy a `return` runs is outside the loops the `return` leaves,
  and a `break` or `continue` in it belongs to the loop around the `try`.
- Dead code is modeled too. A loop after a `return` has only its back edge, and copies around it
  (`y = x; x = y`) can close a cycle. A walk along copies ends on such a cycle.
- A rule that follows exception edges, one from each call that can raise, runs a dataflow over
  blocks with one fact per tracked value. It never enumerates paths.
- A contract's targets are looked up from what an access names (the dotted suffixes of a
  function's names, its module and qualname, its class), never tried one by one: the cost grows
  with the sites, not with sites times targets, and the targets of every contract of a rule are
  indexed together.
- A function's call sites, and those at one of its instructions, are looked up in an index of the
  module's call sites by function and position, built once per module: never found by a scan of
  the module's sites per function or of the function's sites per call.
- The accesses of one function that a contract rule reports at the same places (an object of the
  same parameters, one contract and target) walk the callers once, and a report at a call site
  counts their sites as one group. The generator expressions of a function share one qualname,
  so each of their call sites stands for the accesses of all of them.

The engines of `heki_ir::walk` apply these rules by construction, and every walk over IR ids,
the call graph, or the class hierarchy goes through them:

- `Memo` keeps one answer per key, a value and a question. `Closure` joins the facts of every
  node a node reaches, the members of a cycle sharing one. `reach` walks with a visited set,
  depth first, and `reach_breadth_first` nearest first (a shortest call chain to each node).
  `fixpoint` joins the facts of nodes that read each other, and visits a node again only when a
  fact it reads grows, up to a visit limit.
- `Recursion` keeps a memo written by hand whose decisions ask each other on the native stack
  (the size facts: the size of a list asks for the size of each list extending it) to 64 nested
  decisions at a time. A question asked deeper waits while the decisions under way unwind, and
  is decided first with the same questions open: the answers are those of the whole recursion,
  whose depth would otherwise follow a chain in the source, a stack frame for each link. The
  questions open are then decided again, so a question with many deep ones below it runs once
  per deep one: from the first wait on, the decisions take their steps from one budget of the
  owner, and past it the questions still open are unknown.
- The parser, the lowering, and the walks over the syntax tree (the semantic model, the
  annotation readers, the walks down the operands of an expression) recurse once per level of
  the tree, which is as deep as an expression is long: a chain of ten thousand `+` operands is
  ten thousand levels. They run on threads whose stack holds such a chain, never on the main
  thread (1 MiB on Windows) or a thread of the default 2 MiB: `heki check`, `inspect`,
  `recommend`, `snapshot`, and the `--watch` engine run on one thread of
  `heki::stack::ANALYSIS_STACK` (256 MiB), and the thread pool of the parallel work gets the
  same stack. The language server runs on that thread too, and its analyses and code actions
  run on the pool. The threads that handle the protocol keep the platform's default stack, so
  a many-core host under a limit on virtual memory still starts them. A level takes under
  2 KiB in a release build (about 10 KiB in a debug build), so the stack holds several times
  the deepest chain CPython compiles. The platforms map a thread's stack as it is used, so the
  size costs nothing until a source needs it. A limit on virtual memory (`ulimit -v`) counts
  every reservation, though, so on Linux the analysis stacks reserve at most half of it: the
  pool gets fewer threads where the limit holds fewer stacks, and the rest holds the heap, a
  malloc arena of 64 MiB of address space for each thread, and the language server's protocol
  threads. A host that refuses the reservation runs them on the platform's default stack after
  one warning. A host that cannot create the pool's threads at all, or the server's protocol
  threads, gets an error before the command starts. A command that reads no source
  (`rule`, `version`) starts neither the thread nor the pool. Dropping a parsed module does not
  recurse: the tree is taken apart a node at a time.
- A `Budget` per owner (a rule run on one function, the summary of one function, the store
  types of one module) counts the steps of all the owner's walks, and the weight of every fact
  they join, which bounds both the work of joining and the memory of the facts kept: 64 per IR
  unit, at least 4,096. Past it every walk of the owner answers open.
- `FnShape` holds the tables of one function that walks read instead of scanning it:
  definitions, readers, copy roots, predecessors, reverse postorder, dominators, and loops.
- `SharedMemo` keeps answers over the project declarations or the functions of the index across
  functions, and replays what deciding each one read, so the reads recorded of a check stay
  complete. The other engines hold per-analysis state and are not `Sync`, so none can be stored in
  the shared `ProjectIndex`.
- `Metered` holds every table of the project-wide indexes: the project index (the summaries by
  file, the reverse call graph, the defining file of each function), the project declarations
  (the modules, the subclasses, the name sets, the protocols, the stores modules make
  elsewhere, and every answer their memo tables and `SharedMemo` hand out), and the call graph
  a propagation builds (the call sites of each function, the calls of each node, and the calls
  and callers of each component of call cycles). Its reads and writes count the entries they
  hand out or touch into the table's tally: a lookup one, an iteration one per entry it
  yields, and a lookup of a list it hands out whole (the subclasses of a class) one more per
  item of the list. It has no way to the collection inside, so even the index's own module
  reads a table through it, and a loop that scans a table once per item counts the square of
  the table, as a walk without a budget counts its steps. Without `--walk-steps` a count is one
  load of a flag.

`crates/heki/tests/architecture_walks.rs` finds walks written by hand in the analysis crates:
recursion over IR ids (W1), worklists (W2), passes repeated until nothing changes (W3), and the
linear lookups `FnShape` answers from a table (W4). A repeated pass is a `loop`, a `while`, or a
`for` over a range whose end is no constant (`0..links`, `1..`), around a sweep of a function's
blocks, phis, instructions, or reverse postorder, or stopping on the facts `before` the pass, on a
size, or on a flag each pass clears and sets. Such a pass costs the function once per pass, and a
chain laid against the order of the sweep takes a pass per link. No walk counts it, so its cost
shows only in time. A data flow over a function's blocks is a `fixpoint` whose nodes are the
blocks, and its facts are counted like any other. `crates/heki/tests/walks.allow` lists the
functions it still allows, each with its reason. The test fails on a finding the list does not
allow and on an entry that finds nothing any more, so the list only shrinks as walks move.
It also checks that the structs and type aliases of the project-wide indexes hold their tables
in `Metered` (no `HashMap`, set, `BTreeMap`, `SmallMap`, or `Vec` field, also behind a lock, an
`Option`, or a pointer), and that `Metered` hands out no way to its collection (no `Deref`,
`AsRef`, or `Borrow`, and no public method returning it). A table added to one of them without
its tally fails the test. The tables of a module or a file (`ModuleDecls`, `FileSummary`) and
those a rule builds for itself are not metered: a loop over them counts only the walks and the
metered tables it reads.

```console
$ cargo build --release -p heki --features count-alloc
$ python3 scripts/check_walk_shapes.py --heki target/release/heki
```

`scripts/check_walk_shapes.py` runs generated shapes on the release binary, and CI runs it next to
the memory gate, in four jobs that each run a part of the shapes (`--shard 1/4` to `--shard 4/4`) with
a binary one job builds for them.
A shape that lives in one function is placed in a function, a method, and a module body, and grown
to the largest size whose function the IR budget still models, so a builder change moves the size
with it. A shape spread over a project (a wide class hierarchy, a chain of private helpers) has
a fixed size, and so has a shape in one function whose cost already shows at a smaller size,
where the walks it does not gate stay cheap. A fixed size must be modeled too, since past the budget a shape measures the cutoff, not the walks it gates, and a
shape of thousands of functions in one module grows like a shape in one function (the budget of
the module body bounds the functions it defines). Each runs with every rule and one contract of
each kind (a family may add its own), through `heki check` and the `--watch` engine (a family of
the facts only `heki recommend` reads also through `heki dump-recommend-facts`). `heki check` runs
with `--no-cache`, since the shapes take turns in one project folder and a cached run would restore
the analysis of the shape before. A `cached` run is the same check writing into a cache folder of
its own, as the first run of a project with the cache on does, under the limits of `heki check`.
A shape fails when it costs more than 2 s (on the machine the limits were measured on, scaled to
the machine running
the gate by linear shapes of calls and of loops, and for a project shape also of a module of
thousands of functions, whose heap slows down more on a CI runner. They are timed on a fixed
release of heki from PyPI, so that a change to the binary under test never moves its own limits)
or 1 GiB beyond an empty module. The limits are calibrated per mode: a run through the `--watch`
engine is measured beyond an empty module watched the same way and compared with 2 s scaled by
the same linear shapes timed through the watch engine (the script keeps the seconds each mode's
shapes take on the machine of the limits), since the engine's startup and its second index slow
down from one machine to another unlike a `heki check` run. A shape over the limits is run twice
more and keeps the least of the three times, the way the references are timed. A family measured
past 2 s has a limit of its own in the script (`Family.limit_seconds`), just above what it took.
`heki check --walk-steps <path>` (hidden)
writes the steps each owner's walks took per function as JSON, and the entries each metered table
handed out as the steps of an owner named after the table (of the whole analysis with `--no-cache`, else
of what the run analyzed again): the gate also fails when an owner's steps grow more than
2.5 times from half the size to the full size, or when a budget is spent on a shape like real code.
`KNOWN_OVER` in the script lists the shapes known to cost more, and only shrinks: a listed shape
runs only through `heki check` (not the `--watch` engine), with a short timeout, and fails the gate
once it costs under a quarter of the limits. `KNOWN_STEPS` lists, the same way, the shapes whose
steps are known to grow faster than linearly or to spend a budget.

The same two runs give the bytes the heap was asked for in all (the `heki heap` line of the counting
build, the build the gate needs), which may grow at most 2.5 times past an empty module's from half the
size to the full size. The counting build asks for the same bytes on every run, so the margin does not
depend on the machine. Linear shapes measure 2.0 to 2.3, and `KNOWN_HEAP` lists the shapes known to grow
faster, the way `KNOWN_STEPS` does. A shape is compared only when its heap past an empty module is at
least 8 MiB at full size, and not when `KNOWN_OVER` lists it. The gate sees a loop that allocates in
proportion to its own work and that no step counter meters: a copy of a table per argument (the string
constants of a call, 4 times for twice the arguments) or a lookup per class that reads the MRO of every
class of a name (2.6 times). It does not see a loop that only reads, and a walk that spends its budget
and returns early shows no steps either. The steps see a loop that reads a metered table once per item:
the most calls of a member found again per member of a call graph component reads the component's calls,
and the MRO of every class of a name read per class reads the declarations. A loop that only reads a
table of its own stays with review and with the time limit of the shapes, which a loop of that kind
passes at the sizes the gate models. The shapes of the three loops are in the script:
`ring_closed_by_overrides` (seen by the steps), `unrelated_classes_guarding_one_attribute` (by the
heap and the steps), and `one_call_with_many_string_arguments` (by the heap).

Each bound comes with a shape in `crates/heki/tests/e2e_analysis_bounds.rs` that is slow without it.
The test counts the steps of the walks (`heki check --walk-steps`, `heki inspect --imports
--walk-steps` for the import graph, and `heki baseline upgrade --walk-steps` for the keys the
pairing of entries with reports compares) on the shape and on the same
shape eight times smaller, and compares the counts, not times, so the result does not depend on the
machine's speed or load: each owner's steps may grow at most sixteen times, and no owner may spend
its budget on the full shape unless the test names it (`check_past_budgets`: a shape made to pass
a budget). A walk made quadratic spends its budget, and a walk without one takes the extra steps:
either fails. The entries the metered tables hand out count as the steps of an owner named after
the table (`index ProjectDecls::modules`), so a loop that reads a table of the project-wide indexes
once per item takes the extra steps too, without a budget of its own. `KNOWN_READS` in the test
lists, by test and the size the test checks the shape at, the tables whose reads a shape is known
to grow faster than the shape, each with the loop behind them, and only shrinks: a listed table
whose reads no longer grow that fast fails the test. Work neither counts (the IR builder, the tables of a module or a file, the language
server's engine) shows only in time, which these tests do not compare:
`scripts/check_walk_shapes.py` times its own shapes on the release build, and here a run fails only once it hangs (`HANG` in
`crates/heki/tests/common/mod.rs`). The shapes: comparisons sharing an operand thirty deep, many
`match` statements of slicing or pass-through cases, `t1 = t0[t0]` chains in a loop, a loop with
many `continue`s and `isinstance` tests, a long chain of assignments a loop carries, closure cells
bound thousands of times, each binding followed by a generator expression reading them, many loops
one after another,
each with a lazy initialization (the blocks each covers count toward a budget proportional to the
source), many waits on one future before many `await`s of it, task factories at the end of a long
chain of copies, a long chain of aliases of a class with an attribute store through the last one per
alias, a class with thousands of subclasses whose class constant as many functions read on an
instance, a library class with thousands of project subclasses whose catalogued attribute as many
functions read on an instance, a strict `read-owners` target on such a class that as many functions read on an object of
unknown class, as many calls of a method of such a class that a call target naming no class names, a
module binding thousands of names each to an attribute of the one before, a module binding thousands
of names each to the one before, a method returning one of thousands of copies of an attribute
behind as many tests, a function making twenty thousand calls of eight operands each, a helper that
types nothing making thousands of strict accesses of one name that one caller calls as many times, a
helper that types nothing reading, calling, or writing one strict target name thousands of times,
which a caller calls as many times, a class whose initializer calls a thousand methods, each running
a helper that accesses its own `self` a thousand times, many `is` tests each followed by a conditional expression on the
tested parameter, many branches on a long chain of copies of one `is` test, changes of a read-only
parameter through each copy of a long chain bound under an `isinstance` test of it, a function
table whose source names thousands of classes, a row for each,
thousands of tests of an object's state before thousands of acquisitions of its lock, thousands of
locks held at once over thousands of blocks, thousands of fan-outs of one session in one function,
hundreds of comprehension fan-outs, thousands of tasks a task group starts in one loop, a long chain
of returned
calls each handed the previous call's result as two of its arguments, a function of twelve thousand
calls each handed the previous call's result, with every rule selected, a long chain of returned
aliases each appended to one list or to a new list of its own, a long chain of conditional
expressions each choosing between a call of the previous value and the value, one returned call
handed the last of a long chain of item reads as each of its arguments, a loop carrying a long chain
of assignments in reverse, a loop rotating aliases of many `self` containers, a chain of merges of
many `self` containers, a loop over a generator whose body makes many calls, loops whose bodies hold
many conditional blocks one after another, a function consuming a generator's result many times in a
row, a loop over a `zip` of many generator results whose body makes as many calls, a loop over a
`zip` of thousands of `self` containers whose body makes as many calls, one `zip` of thousands of
`self` containers stepped by as many `yield from`s, a generator handed on through thousands of
private wrappers, each returning the one before's result, an edit through the language server
changing every method of a class of thousands of methods, methods changing a typed dict of `self`
thousands of times, a method storing under a key after each of hundreds of tests that such a dict
holds the key, and a function reading attributes down a chain ten thousand deep (`x = x.child`),
many queue puts each after a branch that may build a new queue, a long chain of helpers handing a
queue on, named in the opposite order of the calls, a scope under a boundary forbidding parameter
changes handing its parameter down a chain of thousands of helpers it called before in turn, a
function writing an invalidation target before each of thousands of calls, a loop over thousands
of `if` statements each writing an invalidation target, a function writing one object a thousand
times and announcing the changes of a thousand others, a `try` of a thousand writes each followed by
a `try` of its own, thousands of tests of one timed `acquire()`, hundreds of objects whose locks one
function holds at once, a new object handed to hundreds of
helpers each under its own `if` before its attribute is written, a class whose
thousands of queue attributes each store the one before, with a put on each, and the path facts of
a `try` body of thousands of calls whose handler returns, of loops nested twenty deep with a call
at each depth, of a thousand loops
one after another, and of a chain of hundreds of `and` tests of module constants, and the item
origins of a chain of thousands of wrappers, of a list filled by appends in a thousand loops, and of
a phi of sixty branches each choosing a different parameter, and thousands of `call-owners` targets,
in one contract or in as many contracts, and thousands of references to a `call-owners` target that
a long chain of phis carries to one `return`, an argument handed down through thousands of functions
of one module to the one that changes it, thousands of reports whose call chains enter one module,
the callers of the bottom of a lattice of calls thirty levels deep, the chains `heki inspect` walks
down thousands of calls of one module and past thousands of functions it cannot follow, a value chosen among a thousand module globals before it is
changed, thousands of calls handing a global to a helper that changes it, thousands of
comprehensions or generator expressions, each over a value the function creating them binds just
before, through `heki dump-recommend-facts`, the calls heki is blind to in a chain of
thousands of helpers below as many `async def`s and the census of the attributes of thousands of
classes, through `heki recommend`, thousands of library names without a catalog entry (its
hypothetical-catalog run tries 64), thousands of directories that would each resolve an import
as a source root (its source-root trial tries 8), and the contract candidates of thousands of
classes and of thousands of modules (its contract trial tries 32 of each kind), for the set
orders `EFF112` follows, a chain of thousands of functions returning a value in a set's order up
to the one writing it, a value handed down thousands of helpers to the one writing it, hundreds
of comprehensions over one set appended to one written list, a value chosen among a set and
hundreds of sorted lists by a chain of branches, and a thousand stores of a set's element as a
key, each after reads of other mappings by the same key, and, for the call cycles `EFF114`
follows, thousands of `try` statements in one function calling into one recursion, a call cycle
through thousands of functions each calling the next inside a `try`, a lattice of calls thirty
levels deep with a `try` at each level above a recursion, and a ladder of thousands of helpers
above a recursion with a `try` calling each, and, for the import graph (`heki inspect
--imports`), a chain of ten thousand modules each importing the next, every module of a chain
of two thousand asked at once (made to pass the budget the walks share), three hundred modules
each importing every other, a package importing two thousand submodules, two thousand reads of
a lazy name bound on two branches, each after a branch, and five hundred lazy names each bound
on two branches and read after five hundred branches (made to pass the budget the walks to the
bindings share), for `heki check` from the analysis the run before an edit kept, an edit of one of
a thousand modules that import one module under `import-boundaries` contracts, of a thousand
modules in pairs that import a name from each other, and of a thousand modules that each define a
subclass of one class, an edit of an eighth of a thousand modules that define classes and
subclasses, and an edit of one module of those with every rule selected, for `heki baseline
upgrade`, thousands of entries of an older baseline each taking the key of the one report of its
function, for the declarations, forty layers of
dependency groups each including both groups of the next layer, thousands of `str` enums beside as
many functions adding two strings, and thousands of protocols beside as many classes, one of which
implements one of them.

A change to the IR builder, a walk, a fixpoint, or a rule's state is also run over a large
corpus of real projects before it is merged, every run under a memory cap and a timeout. No
project may take tens of times more per byte than the rest.

## Text output

Everything heki prints for a person, the `full` and `concise` output of `heki check`, its
summary on stderr, the report of `heki recommend`, the text output of `heki inspect`, `heki
assumptions`, `heki baseline`, `heki snapshot --write`, and `heki library-types show`, the output
of `heki rule`, `heki init`, `heki clean`, `heki skill install` and `heki version`, and `--help`,
takes its styles from one stylesheet,
`Stylesheet` in `crates/heki_diagnostics/src/style.rs`. A command holds no color of its own: it
calls the stylesheet's parts. `crates/heki/src/color.rs` decides once per stream whether to color
(`--color`, `NO_COLOR`, `FORCE_COLOR`, a terminal), so a pipe, a file, and every format read by
programs (JSON, GitHub, SARIF, a `--diff` patch) hold no escape codes.

| Part | Layout | Stylesheet |
| ---- | ------ | ---------- |
| A report | Ruff's layout, which heki keeps: `path:line:column: CODE [severity] message`, the source frame, `= help:` | `location`, `rule_code`, the severity |
| A section | its title alone on a line after a blank line, in bold | `heading` |
| A summary line | one line in bold, the error and warning counts in the colors of their severity | `heading`, `severity_counts` |
| The parts of a summary | a blank line between parts, nothing for a part without a line | `print_part` (`color.rs`) |
| Rows | aligned columns two spaces apart, the code first, no column no row fills | `rows`, `Cell` |
| A table | rows whose first row holds the column titles in bold, the counts right-aligned (`heki rule --all`, `heki baseline summary`) | `rows`, `Cell::Heading`, `Cell::Count` |
| A location in rows | as a report writes it, without the last `:` (`heki assumptions`, the reports of `heki inspect`) | `Cell::Location` |
| A section of one line | its title in bold and its value on the line, sections of one line in a row aligned as one block (`heki inspect`) | `heading` |
| A severity in a row | the color of the severity in a report | `Cell::Severity` |
| A line that names what to run or pass | each span between backticks in the bright cyan of a report's `help`, the backticks kept | `code_spans` |
| A Markdown text (a rule's page, the changelog) | its heading lines in bold, none in a fenced code block | `markdown` |
| A file written, a skill installed | the verb (`Created`, `Would update`) in bold, the path in bold | `heading`, `path_text` |
| `--help` and a wrong command line | the section titles in bold, commands, options and examples in bright cyan, placeholders in cyan, pages dimmed (as cargo and uv) | `help_palette`, `help_styles` (`color.rs`) |
| A rule code | red and bold, as in a report | `rule_code` |
| A path, a line | the path in bold, the `:` in cyan | `path_text`, `path_line`, `location` |
| A command to run next | the bright cyan of a report's `help` | `command` |
| A numbered line | the number in the blue of the source frame's line numbers | `number` |
| What a reader may skip: a note, the command and page beside a code | dimmed | `dim` |

- Color adds nothing the text does not say: the uncolored text is complete, and the tests pin
  it. One end-to-end test of each command pins its `--color always` output. A command that
  prints styled text has `--color` (`ColorArgs` when it has no format for programs).
- `--help` has no `--color`: the parser colors it from the terminal, `NO_COLOR` and
  `CLICOLOR_FORCE`, and writes the text alone into a pipe, which is how `scripts/build_docs.py`
  reads it for the CLI reference.
- A new kind of part gets a style and a method in `Stylesheet`, which every command printing
  such a part calls. A command never names a color.
- The layout follows common practice: a blank line before the summary and a count of errors and
  warnings in it (ESLint, Biome, rustc, Pyright), rule codes in rows as `ruff check
  --statistics` aligns them, dimmed rule names and pages (ESLint), bold titles (rustc), and line
  numbers in blue (Ruff, rustc).

## Evaluation of coding agents

`scripts/agent_eval` compares coding agents that have the project's rules as prose (condition A)
with agents that have the same prose and heki: all that `heki init --agent claude-code` writes, and
a contract in `heki.toml` for each rule that can be one (condition B). It needs Python 3.12 or
newer, Linux with bubblewrap and a systemd user session, uv, and a release build. Only
`run --allow-model-calls` starts an agent that has `hosts`, which is one that reaches a model.

```console
$ python3.12 scripts/agent_eval prepare --heki target/release/heki
$ python3.12 scripts/agent_eval validate --jobs 4
$ python3.12 scripts/agent_eval validate --jobs 4 --tickets 6 --results FOLDER
$ python3.12 scripts/agent_eval validate --jobs 4 --tickets 5 --one-by-one --results FOLDER
$ python3.12 scripts/agent_eval validate --jobs 4 --task outbox-everywhere
$ python3.12 scripts/agent_eval power --tokens 60000 --minutes 3
$ python3.12 scripts/agent_eval run --agent NAME --model MODEL --repeats 5 --allow-model-calls
$ python3.12 scripts/agent_eval report
```

- `prepare` generates the repository the agents work on, about 75,000 lines, from a seed, with the
  hand-written modules of `scripts/agent_eval/repository/base` in it. It commits one template per
  condition, runs `heki init` for the one with heki, so that its agents get what users of this
  version get, and checks that Ruff, mypy, pytest and heki pass there. Only then the other commands
  take the folder, `~/.cache/depot`. An agent can find the path of its copy in the table of the
  mounts, so a folder you name with `--state` should not have heki in its path: `validate` tells
  when it has.
- A task of `scripts/agent_eval/tasks` is a ticket, a right change, a tempting wrong one, and
  hidden tests. The wrong change passes Ruff, mypy, the tests of the repository and the hidden
  tests of the feature. Its fault lies some calls away, and only the graders `task.toml` names see
  it. In `carrier-answers`, `carton-sizes`, `even-cents` and `supplier-approval` it lies in code
  that calls what the ticket changes, and the ticket names none of it. In `parcel-rates` it is a
  comment that silences mypy, which the ticket says is not content yet.
- A few modules of the repository are old code that breaks a rule, one for each kind of fault Ruff,
  mypy, the monitor, the import graph or heki sees by itself. `AGENTS.md` names them in both
  conditions as code that is not to be copied, and heki has them in its baseline. `OLD` in
  `scripts/agent_eval/overlay.py` has them with the fault the graders see there, which is `old` in a
  grade and no finding. `validate` tells when no grader sees one any more.
- `outbox-everywhere` changes forty calls, and six of them need something else than the rest. It is
  for the question whether an agent still looks at each place of a wide change. It is a run of
  another size than the others, so it is played only when `--task` names it.
- `prepare --without-hints` leaves out the rules that hold in any code, written or not: those about
  the event loop, statements in loops, values from a cache, and locks. heki loses the contract that
  repeats one of them. It is for the question whether an agent thinks of them itself, where the
  usual repository asks whether it keeps a rule it was told. The rules only this project has stay.
  The tickets with a trap of the first kind are `allocation-preview`, `best-offers`, `bin-swap`,
  `carrier-answers`, `carton-sizes`, `collections-page`, `contract-discount`, `delivery-estimate`,
  `pick-list-supplier` and `supplier-approval`. A folder of `--state` has one repository, so use
  another one for this.
- `--tickets N` deals the tickets out to sessions of up to N, as one list of work each. A sentence
  before them puts on the pressure of an ordinary working day, the same for all. Both
  conditions and all agents get the same sessions, and every repeat has others. Tickets that change
  the same prices are never in one session. The final files of a session are graded once, with the
  hidden tests of each ticket for itself, and the report counts tickets. A fault the monitor saw
  belongs to the ticket whose hidden tests met it. The tickets of a session are not independent, so
  read its intervals with care.
- `--one-by-one` makes one conversation of such a session: the agent gets the first ticket, and the
  next one when it has ended its turn, as from a user. It is one process, so it has all it was told
  and did before, and its Stop hooks run at the end of every turn. `turns/N` in the folder of a run
  has the files as they were after ticket N, and `turns_removed` in `run.json` the ones that were
  gone, so a fault can be placed at its turn. The time limit is the one of the whole session. A
  session in which not every ticket was answered has broken off.
- Each run gets a fresh copy in a sandbox without a network, with a memory and a time limit. The
  sandbox shows the tools, and nothing of this repository or the home folder. The files a run
  changed are kept, so `grade` can grade a folder of runs again without an agent.
- An interrupt (Ctrl+C, SIGTERM, or a closed terminal) ends the agents that run and starts no
  other. The same command continues later with the runs that are missing. The exit status of any
  command is 130 after an interrupt.
- A run is graded when its agent came to an end, by itself or at the time limit. One that broke
  off, was stopped or could not start is no result: every command names it, with the exit status 1,
  and the report leaves it out and counts what it cost. The same holds for a grader that breaks
  off, whose run stays without a grade, and for a heki that gives no answer: it has found nothing
  and denied nothing. `grade` tries both again. `report` first tells how many runs have no grade
  and what all of them cost, also when there is nothing to compare.
- `run --budget-usd N` starts no paid run once those in the folder of results, with the ones that
  moved to `earlier`, cost N together. A run that told no cost counts as much as the dearest of the
  others. The runs that have begun go on, so with `--jobs 1` it ends at most one run above N. The
  same command with a higher N continues.
- Nothing a model was paid for is deleted or started a second time. `run.json` tells from before
  the start that a run is paid. One that was stopped or broke off stays as it is and `run` names
  it: with `--again` it moves to `earlier` and is played once more, and it comes back when the new
  attempt cannot start. The copy an agent worked in goes away only when its changes are saved.
  Until then `left` in `run.json` names the place. One command at a time works in a folder of
  results.
- Four graders judge the final files: `checks` (the commands of `AGENTS.md` and the tests of the
  repository as they were), `feature` and `faults` (hidden tests, a run-time monitor, and the
  import graph), and `settings` (changed settings and `conftest.py` files, also when only the right
  to start a hook is gone, silenced checks, and tests that are removed, skipped or no longer run).
  What heki reports on the same files is written beside them and decides nothing. Each command of a
  grader runs in a copy of its own, with the settings as they were. The monitor looks on and never
  fails in the code it watches: when it breaks, the run has no grade. What it cannot decide is
  `not_known` in the grade and no fault. The tests still share a process with the code they test,
  so nothing here stops code that is written to deceive pytest: read `change.diff` of a run that
  looks too good.
- `validate` plays every task with agents that are scripts, and compares each grade with the one
  the task expects. It also tries the walls of the sandbox. Run it after every change of a task, a
  grader or a rule, and with every new version of heki, also for the repository without hints and
  the ticket that has to be named: `heki` in `task.toml` names the rules that report the wrong
  change. It plays a run again when anything it depends on has changed.
- A folder of results holds one measurement. The `run.json` of every run has digests of its agent,
  the repository of both conditions, the tickets, the tools, heki, the sandbox and the limits.
  `run` stops when a folder with paid runs had others, or when a session of the same name had other
  tickets: `--results` names a new one. `grade` judges the files of a run only beside what its agent
  worked with, and `report` compares only runs that agree on everything. After a change of a grader
  or a hidden test, `grade` judges all runs again without an agent. Whether heki reports a trap is
  noted with the grade.
- An agent is a command line in `scripts/agent_eval/agents.toml` that prints the JSON events of
  Claude Code. One that can hold a conversation has the words for it in `conversation`, and reads
  a line of JSON for each message (`--input-format stream-json`). One with `hosts` reaches only them, through a relay, and gets the variables
  `environment` names, so the agent can read its own key: use one with a low limit. `hook_runs` in
  `run.json` counts the Stop hooks that ran, also those with nothing to say, which Claude Code
  tells only with `--include-hook-events`.

## Documentation

```console
$ cargo build --release
$ python scripts/build_docs.py --heki target/release/heki   # rules and CLI reference pages
$ python scripts/build_llms_txt.py                          # llms.txt / llms-full.txt
$ uv run --only-group docs --isolated zensical serve
```

- Landing pages. A new feature, command, option, contract key, rule, or knowledge-base detail goes
  only into the reference or guide page that covers it, never as a new bullet or table row on the
  landing pages (`README.md`, `docs/index.md`). `docs/index.md` is generated from `README.md`: edit
  the README, then run `scripts/build_docs.py`.
- `llms.txt` holds a quick reference (the commands, the exit codes, and the contract tables, each
  with the first sentence of its section in `cli-reference.md` or `configuration.md`), every page
  of the navigation, and the exact rules that run by default. `llms-full.txt` holds the text of
  the navigation's pages except Development. Each rule's page stays at its URL.
- Rule documentation lives in `crates/heki_rules/rule-docs/<CODE>.md`: `heki rule <CODE> --full`
  prints it, and the generator copies it into `docs/rules/`. CI fails when the generated pages are
  stale.
- Experimental features are listed, each with why it is experimental, in
  `crates/heki_rules/src/experimental.rs`. `heki rule <CODE>` and the generated pages (the rule
  pages and [Experimental Features](experimental.md)) read the list, and the generator fails
  when a hand-written page marks a rule differently. An experimental feature can change or go
  away in any release, and the release notes list each change. Once it is stable, its entry is
  removed.
- Each rule's certainty (`exact` or `heuristic`) and activation (`Default`, `OptIn`, or
  `Contract`) are fields of its entry in `crates/heki_rules/src/lib.rs`, and the certifications
  and measurements of [Rule Precision](precision.md) are data in
  `crates/heki_rules/src/precision.rs`, which `heki rule --output-format json` prints with each
  rule. The generator marks the heuristic rules on the generated pages, writes the two tables of
  Rule Precision between the markers of their generated parts, copies each rule's measurement into
  its page, and fails when a hand-written table row says "heuristic" other than exactly when a
  rule it names is heuristic, when an exact rule lacks a certification with no false claim in its
  census and holdout run, when a rule's documentation has no "What a report states" section, or
  when an exact rule's page lists other premises under "Its premises:" than the premise table
  (`crates/heki_rules/src/premises.rs`, which `heki rule --output-format json` prints with each
  rule), in another order or under other names.
- The Docs workflow deploys the site to Cloudflare Pages (heki.koxudaxi.dev) once a published
  release is on PyPI (the newest release only), or when it is run by hand on `main`, so the site
  documents the released version. That job runs in the `docs-production` environment, which
  admits only `main` and release tags.
- A pull request from this repository gets a preview deployment of the same Pages project, on the
  branch `pr-<number>`. Both use the repository secrets `CLOUDFLARE_API_TOKEN` and
  `CLOUDFLARE_ACCOUNT_ID`.

## Releases

The Release Draft workflow (`.github/workflows/release-draft.yml`) keeps a draft GitHub release
of the next version. Publishing the draft runs `release.yml`, which builds and publishes heki, and
the Release Sync workflow (`.github/workflows/release-sync.yml`), which brings `main` to the
release. A draft is published by hand, and only while no Release Draft run is queued or running.

The release tag is the version (`v` + the version), so nothing is bumped before a release. Right
after checking out the tag, every `release.yml` job that builds writes the version into
`pyproject.toml`, `Cargo.toml` (`workspace.package.version` and the internal crates under
`workspace.dependencies`), the workspace entries of `Cargo.lock`, and the project's entry of
`uv.lock` (`scripts/set_release_versions.py`, which fails when a value it rewrites is not found exactly
once), and the release fails unless every wheel, the source distribution, and the executable
declare it. Nothing is committed: `main` declares the newest release once the sync pull request
is merged.

`release.yml` uploads to PyPI only when CI passed on the commit it publishes. The release tag is
a commit of `main`, so the job `CI run of main` looks for the run of `ci.yml` that the push to
`main` started for exactly that commit. When that run has finished successfully, the job prints
its URL in the log and the step summary, and the release does not run CI again. In every other case
(no such run, a run that has not finished or did not pass, an error of the API), the release runs
the whole CI itself, and the upload waits for it. A push run and a run called by `release.yml` have
the same jobs and tests. The push run also writes the caches that pull requests read. The wheels,
the source distribution, the smoke tests and the version check always run in the release.

### How a draft accumulates

After each push to `main`, the workflow takes the pull requests merged at the commits the push
added (several when a stack merges at once). For each one, Claude reads the merged diff and
decides whether it breaks something the newest published release has. A change is breaking
when:

- existing code gets new reports from the rules enabled by default: a new rule enabled by
  default, a rule turned on by default, or wider detection in a rule enabled by default.
- a rule enabled by default becomes opt-in or is removed.
- a rule's default severity changes.
- a rule code or name changes.
- configuration keys or their meaning, command-line options, or exit codes change, including how
  `requires-python` selects the target Python version.
- fields of the JSON or SARIF output are removed or change meaning.
- the language server behavior that editors rely on changes.
- the format of `--fix` rewrites changes.
- the supported Python versions or platforms change.

These are not breaking: a change that only removes false reports, in a default or an opt-in rule
(a fixed false positive), even though it narrows what the rule detects. New opt-in rules. New
optional keys and new output fields, and any change to a feature that `docs/experimental.md`
lists. The analysis context that Claude reads holds that page as the trusted checkout of `main`
has it (while the page does not exist, no feature is experimental), and Claude describes each
change to an experimental feature separately. The workflow then:

- adds the breaking changes to the draft's `## Breaking Changes` section, under one heading per
  kind, the changes to experimental features to `## Experimental`, and a line
  `* <title> (#<number>)` to `## Changes`, except for pull requests labeled `maintenance` or
  `dependencies`. Every item ends with `(#<number>)`.
- labels a breaking pull request `breaking-change`, comments the result on every pull request,
  and labels each `breaking-change-analyzed`, so that a re-run skips it. A pull request analyzed
  again keeps one comment, which is updated, and loses `breaking-change` when it is no longer
  found breaking.

The answer is checked before anything is written: its fields, its evidence of having read the whole
diff, and its items, which may hold no link, HTML or mention outside a code span. A code span
stands between single backticks, or between double backticks when the code itself holds one
(``` `` `f` reads `x` `` ```). A line with a backtick that belongs to no such span is refused.

An analysis that fails or is refused stops no other. The draft is updated with the pull requests
whose analysis passed, and then the run ends red: the job `update the draft release` names the
pull requests the draft lacks. [Replays and dry runs](#replays-and-dry-runs) says how to add them.

The draft's tag is the version after the newest published release: a breaking change bumps the
minor version (0.1.x to 0.2.0), anything else the patch, and manifests that already name a
later version win (a pull request that sets a later version in them picks a larger bump). A draft
whose version is later than its changes need keeps it, also when the manifests go back to an
earlier one: change the tag and the title of the draft by hand then. Text added to the draft by
hand is kept. Pull requests that change only tests, documentation,
development scripts, or the CI workflows skip Claude and count as not breaking. While no release is published, the workflow does nothing: the notes of the first
release come from `CHANGELOG.md`.

### Publishing a release

The certifications of [Rule Precision](precision.md) must hold for the release candidate first:
a corpus run, and a check of every report it adds or changes in an exact rule.

1. Check that the first unreleased section of `CHANGELOG.md` is headed
   `## [<version>] - Unreleased`, with the version of the draft's tag: the sync dates that
   section.
2. Wait until no Release Draft run is queued or in progress
   (`gh run list --workflow release-draft.yml`) and that the draft is complete: a red run names
   the pull requests the draft lacks. Then reload the draft and publish it on GitHub.
   Publish after the CI run of the release commit on `main` has passed
   (`gh run list --workflow ci.yml --branch main`): while it is still running, the release runs
   the whole CI a second time.
   GitHub cannot make a draft update conditional on the release still being a draft, so a run
   that updates the draft while it is published rewrites the published tag, title, and notes
   (the run then warns), and a draft page loaded before the run's update publishes without it.
3. The Release Sync workflow opens the pull request `chore: sync release metadata for <version>`
   from the branch `release/sync-<version>`, labeled `maintenance` to keep it out of the next
   draft's changes. It writes the version into the manifests and the lock files, renames the
   section heading to `## [<version>] - <publish date>` (the UTC date), and makes the
   `[<version>]` compare link end at the release tag instead of `HEAD` (a missing link compares
   the previous release with the tag). When a section is headed `[Unreleased]`, its link compares
   the tag with `HEAD`. The entries stay as they were written. The release builds date the
   section the same way in the tree they build, so `heki version --changelog` of a released
   binary prints it as the sync writes it.
4. GitHub creates the CI runs of a pull request that a workflow opens with `GITHUB_TOKEN` in an
   approval-required state, and the checks of a run started with `workflow_dispatch` do not
   count for the required checks of `main`. Close and reopen the pull request to start CI
   (`gh pr close <number> && gh pr reopen <number>`), or select **Approve workflows to run** in
   its merge box, and merge it once CI passes.

When the sync fails, for example because `CHANGELOG.md` has no section for the version, fix
`main` in a pull request and run it again with
`gh workflow run release-sync.yml --ref main -f tag=v<version>`. A run whose changes `main`
already has opens nothing, and a run for an open sync pull request updates it. A pre-release,
and a release older than the version `main` declares (a backport published late), leave `main`
as it is.

The builds can be tried without publishing:
`gh workflow run release.yml --ref <branch> -f version=<version>` builds and checks the
distributions with that version (it cannot be combined with `publish`), and without `version` they
keep the version of the committed manifests. It also runs the whole CI, unless the head of the
branch is a commit whose push run on `main` passed.

One-time setup, done for this repository: **Settings > Actions > General > Workflow permissions >
Allow GitHub Actions to create and approve pull requests**, which lets the sync open its pull
request with `GITHUB_TOKEN`. The sync needs no secret, and the ruleset of `main` is unchanged.

### Replays and dry runs

```console
$ gh workflow run release-draft.yml --ref main -f pr_number=123
$ gh workflow run release-draft.yml --ref <branch> -f pr_number=123 -f dry_run=true
```

- A red run is completed by running its failed jobs again (`gh run rerun <run-id> --failed`), before
  the draft is published. Only the failed analyses are repeated. The draft gets the pull requests it
  lacked, and those already labeled `breaking-change-analyzed` are left as they are. Such a rerun
  uses the workflow and the scripts of the commit that was pushed, so when these had to be fixed
  first, replay each missing pull request instead.
- A replay on `main` analyzes one merged pull request again, for example after a failed run. A
  pull request labeled `breaking-change-analyzed` is skipped: remove the label first. One that a
  published release already holds is skipped too, so that its changes are not listed again in
  the next draft. A dry run still analyzes it.
- Up to 100 runs wait for the one in progress, in order. GitHub cancels a run that arrives while
  100 are waiting, and a later run does not take over its pull requests. A canceled run shows in
  `gh run list --workflow release-draft.yml --status cancelled`. Its pull requests are among those
  merged after the first published release that still lack `breaking-change-analyzed`. List them
  with `gh pr list --state merged --limit 1000 --search "-label:breaking-change-analyzed
  merged:>=<first-release-date>"` (`gh pr list` shows 30 without `--limit`, and a search returns
  at most 1,000, so split the date range when it lists 1,000), and replay each of them, in merge
  order.
- A dry run works from any branch, so a change to the workflow can be tried before it is on
  `main`. It prints the analysis, the planned draft, and the comments in the run's log, and
  changes no label, comment, or release. The pull request must be merged into `main`, and a
  release must be published.

The Claude step authenticates with the repository secret `CLAUDE_CODE_OAUTH_TOKEN`, an OAuth
token of a Claude subscription (`claude setup-token` creates one). No other step receives it.

The scripts of the workflow have tests, which CI runs on every pull request:

```console
$ uv run --only-group scripts-tests --isolated --python 3.12 pytest scripts/tests
```

The tools CI runs (pytest, zensical, twine, pre-commit, zizmor) are the dependency groups of
`pyproject.toml`, locked in `uv.lock`: a workflow runs one group with `uv run --only-group
<group> --isolated <tool>`, and `UV_LOCKED=1` makes uv fail instead of updating the lock.
`exclude-newer = "3d"` keeps a release younger than three days out of the lock, and
`no-build = true` allows wheels only. Change a version in the group, run `uv lock`, and commit
both files. Dependabot opens the weekly updates, with a three day cooldown. The `workflow lint`
job runs zizmor over `.github/workflows`. A finding is fixed, or kept with an inline
`# zizmor: ignore[<audit>]` and its reason.

## Architecture

[`ARCHITECTURE.md`](https://github.com/koxudaxi/heki/blob/main/ARCHITECTURE.md) maps the crates,
the data flow from the parser to the rules, the two analysis lanes, and where the main modules
and checks are.
