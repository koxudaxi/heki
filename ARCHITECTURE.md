# heki architecture

This is a map of the code base for people and agents who change heki. What heki checks, its
rules, commands, and configuration are in the user documentation (`docs/`, published at
<https://heki.koxudaxi.dev>) and in the rule pages (`crates/heki_rules/rule-docs/`).
[AGENTS.md](AGENTS.md) lists the invariants every change keeps, and
[docs/development.md](docs/development.md) the builds, checks, and releases.

## Workspace

heki is one Rust binary with a command line and a language server. It is a Cargo workspace
(Rust 2024, `unsafe_code = "forbid"`) published on PyPI with maturin (`bindings = "bin"`).

```text
crates/
  heki_ast/          the parser facade, the only crate that uses the ruff parser crates
  heki_semantic/     scopes, bindings, imports, and the light class hierarchy
  heki_ir/           the SSA control flow graph IR, facts both lanes share, bounded walks
  heki_kb/           the knowledge bases, embedded and projected at start-up
  heki_env/          the runtime profile, the environment, configuration and its schema
  heki_effect/       the Advisory lane: receiver typing, effect summaries, the project index
  heki_soundness/    the Soundness lane: alias analysis and proof obligations for rewrites
  heki_rules/        the rules, rule selection, project discovery, recommend, inspect
  heki_diagnostics/  diagnostics, output formats, suppressions, baselines, fixes
  heki_lsp/          the incremental engine of `heki server` and `heki check --watch`
  heki/              the command line, and the end-to-end tests in crates/heki/tests/
kb/
  soundness/         Layer 1, the semantics of builtins for the Soundness lane
  ecosystem/         Layer 2, the effects and types of the standard library and of packages
docs/                the user documentation (Zensical), generated rule pages, llms.txt, schemas
skills/heki/         the Agent Skill that `heki skill install` writes
scripts/             documentation generators, memory and analysis-cost checks, release scripts
tests/               checks against CPython, sentinels, differential tests, fixtures
```

## Data flow

```text
source files
  -> heki_ast          parse with ruff_python_parser, decode the text as CPython does
  -> heki_semantic     scope tree, bindings, LEGB resolution, imports, class hierarchy
  -> heki_ir           one SSA-CFG per function, with exception edges and loop facts
  -> heki_effect       Advisory lane  -> EffectSummary per function, FileSummary per file,
                                         ProjectIndex with the reverse call graph
     heki_soundness    Soundness lane -> OPT candidates with proof obligations and edits
  -> heki_rules        rules over summaries, the index, declarations, and OPT candidates
  -> heki_diagnostics  suppressions, fixes, the Ratchet baseline, output formats
  -> heki              `heki check`, `recommend`, `inspect`, `snapshot`, ...
     heki_lsp          `heki server` and `heki check --watch`, on the same index
```

`heki check` (`crates/heki/src/check.rs`) runs these steps in order. Discovery and parsing are
shared by every command and the server (`heki_rules::project`). Files are parsed and lowered in
parallel; each file's IR is summarized and then dropped, so only summaries stay for the
cross-function rules.

The Advisory lane works in four steps (`heki_effect`).

1. `resolver` reads module names, import maps, and the project declarations (`ProjectDecls`),
   and types receivers by four priorities, with `infer` and `types` behind it.
2. `summary` extracts one function's local effects and call sites into an `EffectSummary`, with
   the guards of each effect (`guards`).
3. `scc` and `callgraph` propagate the summaries bottom-up over Tarjan components until a
   fixpoint, mapping each callee's guards across its call sites.
4. `report` keeps a report at the boundary where an effect enters, not at every caller.

The Soundness lane (`heki_soundness`) runs an abstract interpretation (`interpreter`), a
backward liveness (`liveness`), and three-valued proof obligations (`obligations`), then matches
the `OPT` patterns and builds byte-span edits (`opt_rules`). `heki_rules::opt_rules` turns the
candidates into diagnostics, and `heki_diagnostics::fix` applies the fixes.

## Two lanes

The Soundness lane proves rewrites. It never trusts type annotations, and it falls back to
unknown whenever anything is unclear. Its only knowledge is
Layer 1 (`EffectiveSoundnessKb`) and the target's `RuntimeProfile`.

The Advisory lane finds effects and mutations across functions. It reads PEP 484 annotations,
`self` attributes, and the class hierarchy where name resolution alone cannot decide a call.
Each report says which premises of its claim are established, and a report with an open
premise is heuristic (docs/precision.md).

The crate boundary keeps them apart. `heki_soundness` does not depend on `heki_effect`; CI checks
it with `cargo tree`, and a source test in `crates/heki_soundness/src/lib.rs` fails on such a
dependency and on any read of annotations. `OPT112` and `OPT113` are Advisory reports in the
`OPT` family, with no rewrite.

## Incremental index and the language server

`heki_effect::ProjectIndex` keeps each file's `FileSummary` and the reverse call graph, and the
server's `Workspace` what each file's check read (interned key ids). Neither keeps IR or the
semantic model. A source test in `crates/heki_lsp/src/lib.rs` fails when a field of
`ProjectIndex`, `FileSummary`, `EffectSummary`, or the server's resident state (`Workspace`,
`FileMeta`, `State`, `Doc`) names a type that holds IR, a parsed module, or a semantic model
(`ModuleIr`, `IrFunction`, `TypeCtx`, ...). It reads those fields only, not the types they
name in turn.

- An edit (`didChange`, 250 ms debounce) parses and analyzes only the edited file and reports
  from the cached summaries of the others.
- When the file's summaries are equal before and after the edit (Early Cutoff), no other file's
  facts are computed again. Otherwise the callers on the reverse call graph are re-evaluated, and
  so are the files that read a changed declaration.
- A check notes what it reads of the declarations and of the functions of the index where it reads
  it (`ProjectDecls::record_check`, `heki_effect::index_reads`): the code of a function, its
  callers, or its final facts. An update names those it changed (`IncrementalUpdate::functions`),
  and the files whose latest check read one of them are checked again, so no rule lists what it
  reads. A check never asks for all files of the index (`ProjectIndex::files` asserts it): what it
  needs of all of them is found once per state, apart from its record (`ProjectDecls::apart`), and
  compared across states.
- When the file's facts are the ones the index held but for where they are in its text (a
  comment, blank lines), `ProjectIndex::update_file` returns how their offsets moved
  (`heki_effect::positions::Relocation`). The callers' summaries that copied those places, and
  the reports of the rules over the whole index (`ProjectShared::relocate`), take the new places
  instead of being propagated and judged again. The files whose diagnostics show a moved place
  are checked again.
- Files that changed together are taken together (`ProjectIndex::redeclare`): the pass 1
  declarations of all of them, then the completed ones, then a summary of each file against
  those. The indexes over all declarations are made once per pass, whatever the number of files,
  and what the declarations answer differently is told by comparing the state before with the one
  after. A single edit is the case of one file.
- The files an edit affects are re-analyzed in rounds (`Workspace::refresh_all`), all files of
  the queue at a time. The rules over the whole index (the owner contracts, `MUT205`, `EFF112`,
  `EFF121`) are judged once at the end of a round. A missing or unreadable file starts another
  round to remove its old facts and update the files that read them. The engine checks all
  affected files side by side against the final state.
- A check takes the files of one module, and what it finds follows from those files, the index, and
  the declarations. A run that keeps its analysis checks every module by itself, as the engine
  does, so what a rule judges with the whole project is judged once per state of the index,
  outside the checks: a walk over the import graph, the family of a class (`ProjectRun::Shared`,
  the tables of `ProjectShared` and `SharedTables`). The tables keep what finding an answer read
  of the declarations, and each check taking it counts those reads as its own. The marks of
  allowances whose searches share a budget over the files are made once after the checks of such
  a run (`SharedTables::left`); a later check makes those of its own files.
- `crates/heki/tests/lsp_oracle.rs` compares the server with `heki check` after every step of
  an editing session, so the incremental index always equals a full build.

The engine is `heki_lsp::engine`, the stdio transport `heki_lsp::server`, and the conversion to
LSP diagnostics and code actions `heki_lsp::convert`. `heki check --watch`
(`crates/heki/src/watch.rs`) runs the same engine.

## Where things are

| Place | What it holds |
| ----- | ------------- |
| `heki_ast::source` | decoding of source files as CPython does |
| `heki_ast::{calls, literal}` | what calls and decorators pass and name, and the values literals write, borrowed from a parsed tree |
| `heki_ast::tokens` | what only the tokens tell: the lines of a clause's header and of a definition's keyword |
| `heki_semantic` | scopes, bindings, PEP 709 / 649 / 695 / 810, name mangling (`mangling`) |
| `heki_semantic::{guards, load_hints, fingerprint, exports, hazards, type_checking, executable, pytest}` | what a library caller asks of one module, computed when asked: its dead clauses, the modules and files it names, a hash of what it runs (of the whole, and of its import and each symbol with what they use), the names it gives to others, what it may do to the process and to state others see, the imports only annotations need, the lines and branches that run, the tests and fixtures pytest finds |
| `heki_semantic::module_loads` | every place of one module that may load others, computed when asked, and the reading of import statements that heki's import facts share with it |
| `heki_ir::builder` | lowering of the syntax tree into the IR |
| `heki_ir::facts` | size, lifetime, origin, and path facts both lanes share |
| `heki_ir::{cells, clause_tests}` | what the instructions leave open: the free variables of the scope an object is made of, with the cell each comes from, and the values the opaque tests of patterns and `except` clauses read |
| `heki_ir::small` | the ordered sets and maps the facts hold, compact for a few entries |
| `heki_ir::walk` | the engines every walk over IR ids, the call graph, or classes goes through |
| `heki_ir::special_methods` | the special methods Python looks up to run an instruction |
| `heki_kb` | Layer 1 and Layer 2 types, projection, and typeshed declarations (`stubs`) |
| `heki_env` | `RuntimeProfile`, the environment, globs, pytest settings |
| `heki_env::project_layout` | the source roots a project declares or shows, the module of a file, and the files of a module |
| `heki_env::config` | configuration (with `fold`, `schema`, `defaults`), behind the feature `contracts` that `heki_semantic` and `heki_ir` do without |
| `heki_env::declared` | what `pyproject.toml` declares about the distribution it builds |
| `heki_env::uv_workspace` | the uv workspace a directory belongs to, and its members |
| `heki_env::environment` | the Python environment of a run, and what is installed in one (entry points, extension modules) |
| `heki_effect::resolver` | module names, import maps, `ProjectDecls`, receiver typing |
| `heki_effect::summary` | one function's local effects, calls, and reads |
| `heki_effect::callgraph` | propagation of summaries over the call graph |
| `heki_effect::imports` | import facts, when each import runs, the import-time closure |
| `heki_effect::dispatch` | registration contexts, the argument a registration hands a callback |
| `heki_effect::query` | walks over the index that answer one question about a function |
| `heki_effect::library_types` | the declarations of library modules from typeshed, and those of the project's Python environment, read per namespace on the first lookup (`store`) |
| `heki_effect::edited` | a file analyzed again with annotation edits, for `heki recommend` |
| `heki_effect` fact modules | one per rule family, for example `cache_flow` (`MUT101`), `ownership` (`MUT112`), `readonly` (`MUT202`), `locks` (`EFF109`), `order_flow` (`EFF112`) |
| `heki_rules` (`lib`, `selection`, `severity`) | the rule registry, rule selection with Ruff's precedence, and the severity of a report |
| `heki_rules::project` | project discovery, parsing, and indexing |
| `heki_rules::contracts` | the declared contracts, built from the configuration |
| `heki_rules` rule modules | `mut_rules`, `eff_rules`, `data_rules`, `opt_rules`, `imp_rules` |
| `heki_rules::premises` | the premises of exact claims, one row per premise |
| `heki_rules::precision` | the published certification of each exact rule |
| `heki_rules::experimental` | the experimental features |
| `heki_rules::recommend` | `heki recommend`, its trials and suggestions |
| `heki_rules::inspect`, `import_view` | `heki inspect` and `heki inspect --imports` |
| `heki_rules::snapshot` | `heki snapshot` and `MUT103` |
| `heki_diagnostics` | diagnostics, output formats, baselines, `suppression`, `fix` |
| `heki_lsp` | `engine`, `server`, `convert` |
| `heki_test_files` | the macro that makes the files of `crates/heki/tests` modules of a few test binaries |
| `heki` | `main`, one module per command (`check`, `watch`, `init`, `recommend`, `inspect`, `prompt`, `skill`, `version`), and hidden `dump-*` commands |

## Knowledge bases

Layer 1 (`kb/soundness/`) gives builtins their exact return types and what each call does to
its arguments (read, changed, kept by the result, escaped). The Soundness lane uses it, and the
Advisory lane reads only which arguments a call only reads. An entry whose verified Python
version is older than the target becomes unknown at projection.

Layer 2 (`kb/ecosystem/`) holds every execution effect of the standard library and of
packages, with async safety, offloading, and types. `typeshed_stdlib.tsv` and
`typeshed_thirdparty.tsv` are generated by `scripts/build_typeshed_kb.py` and carry types and
signatures only, never effects. `typeshed_skeletons.tsv`, generated with them, holds what the
declaration reader needs from the modules it does not read (bindings, exports, declared names,
class bases, type aliases), so a library's stubs are read without typeshed's `stdlib/`. Projects
add their own rows in their configuration.

Every struct the files load into rejects unknown fields, so a Layer 2 field in a Layer 1 file
fails to load.

## Tests and checks

| Place | What it checks |
| ----- | -------------- |
| `crates/heki/tests/` | end-to-end tests through the real binary and the real server |
| `crates/heki/tests/lsp_oracle.rs` | the server against `heki check` after every editing step |
| `crates/heki/tests/e2e_analysis_bounds.rs` | one shape per bound of a walk, fixpoint, or budget |
| `crates/heki/tests/architecture_walks.rs` | walks outside `heki_ir::walk`, against `walks.allow` |
| `tests/symtable_verify/` | `heki_semantic` against CPython's `symtable`, both ways |
| `tests/import_verify/` | the import facts against CPython, both ways |
| `tests/sentinel/` | the knowledge bases against CPython and against package releases |
| `tests/difftest/` | adversarial counterexamples for every rewrite and for the IR |
| `tests/oracle/` | the run-time oracle (`sys.monitoring`) for the claims of exact rules |
| `tests/library_types/` | the typeshed declaration reader against the generator |
| `tests/semantic/` | regression and noise fixtures of the `MUT` and `EFF` rules |
| `scripts/check_memory.py` | the peak heap of `heki check` and of the `--watch` engine |
| `scripts/check_walk_shapes.py` | the analysis cost of generated shapes |

How to run each of them, and what CI runs, is in [docs/development.md](docs/development.md).
