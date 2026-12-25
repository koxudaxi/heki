# Rules for working on heki

heki is a static checker for Python, one Rust binary with a command line and an incremental
language server. Every change in this repository keeps the rules below.

## 1. Where to read
Read [ARCHITECTURE.md](ARCHITECTURE.md), the map of the code base, and the code where you work.
`docs/scope.md` says what heki checks and the gate a new rule passes. A change updates only the
user documentation (`docs/`) and the rule pages (`crates/heki_rules/rule-docs/`) that cover it.

## 2. Architecture invariants (never break them)
1. Two separated lanes.
   - `crates/heki_soundness` never depends on `crates/heki_effect`.
   - `heki_soundness` never trusts PEP 484 annotations; it uses only `EffectiveSoundnessKb`
     (Layer 1) and `RuntimeProfile`.
2. Parser isolation.
   - Only `crates/heki_ast` depends on `ruff_python_parser` / `ruff_python_ast` /
     `ruff_text_size` (pinned to `tag = "0.17.8"`, which parses Python 3.15 PEP 810
     `lazy import`).
3. A pure Layer 1, and no analysis inside known packages.
   - `kb/soundness/` never holds advisory effects.
   - The on-demand analysis of unregistered dependencies (Layer 3) never enters the standard
     library or packages registered in Layer 2 (`opaque_packages`).
4. Safety and profitability are decided apart.
   - A fix is marked `auto_fix_default` only when it is `safe` and `unconditional` (test
     `default_fix_is_safe_and_unconditional`).
   - Framework knowledge enters as catalog data, never as a rule of its own.
5. Incremental index.
   - `ProjectIndex`, `FileSummary`, and `EffectSummary` keep no IR (`resident_state_holds_no_ir`).
     Facts a rule needs across functions go into `EffectSummary` / `FileSummary` and take part
     in the Early Cutoff comparison.
   - Import facts go into `FileSummary`; which module an import loads is decided only in
     `heki_effect::imports` and `ProjectDecls`, never in a rule.
6. One interface with Ruff and `t-linter`.
   - Configuration lives under `[tool.heki]` in kebab-case; suppression comments are
     `# heki: ignore[...]` (primary) and `# noqa:` (compatible); exit codes are `0 / 1 / 2`.
7. English only in code, comments, docs, tests, and commit messages (`build_docs.py --check`).
8. Bounded walks (`heki_ir::walk`).
   - Walks over IR ids, the call graph, or the class hierarchy go through `heki_ir::walk`. Its
     engines keep each answer per value, join facts with a pass limit, end on cycles, and spend
     one budget per owner.
   - A question an analysis cannot decide answers `Answer::Open`, and each use states what that
     means to it. A rewrite takes it as "no rewrite", an exact report as "no finding".
   - `crates/heki/tests/walks.allow` (checked by `architecture_walks.rs`) only shrinks.
9. Static binding boundary (Clean R1).
   - Advisory rules analyze Python under the static binding model defined in `docs/precision.md`
     (R1), matching the assumptions of Python type checkers (mypy, Pyright, ty).
   - Runtime monkeypatching and dynamic metaprogramming outside R1 (replacing functions, methods,
     or module bindings via `setattr`/`delattr`/`__dict__`, mutating `sys.modules`/`__bases__`/
     `__class__`/`__code__`, dynamic subclass creation with `type()`, mutating module-level tables
     through aliases or escaping references, replacing library client internals or adapters, or
     borrowing unbound methods onto unrelated classes) are out of scope for predicting runtime
     replacement in Advisory resolution. Do not add analyzer code to chase them.
   - Contracts (`MUT201`–`MUT208`, `EFF201`) still intentionally detect prohibited writes through
     `setattr`/`delattr`/`__dict__` on guarded targets, and `heki_soundness` keeps its independent
     local soundness model (`docs/fixes.md`). Neither is relaxed by Clean R1.
10. Source file and struct size ratchets (`architecture_size.rs`).
    - New `.rs` source files under `crates/*/src/` stay at or below 2,000 lines; existing files
      above 2,000 lines are listed in `crates/heki/tests/file_sizes.allow`, which only shrinks.
    - Core summary and declaration structs (`EffectSummary`, `CallSite`, `ProjectDecls`,
      `ModuleDecls`, `ClassDecl`, `FunctionDecl`) have field-count ceilings in
      `architecture_size.rs` that only shrink. Rule-specific facts belong in isolated modules or
      extension types, not new top-level fields.

## 3. Checks
```bash
cargo fmt --all -- --check crates/heki/tests/*.rs
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --profile ci
cargo tree -p heki_soundness -e normal,build,dev   # no heki_effect in it
cargo build --release -p heki
python3.15 scripts/build_docs.py --heki target/release/heki --check
python3.15 scripts/build_llms_txt.py --check
```
[docs/development.md](docs/development.md#every-check) lists every check.

## 4. Adding or changing rules
- A new rule passes the gate in `docs/scope.md`. What a single-file syntax check or a type
  checker can decide belongs to Ruff or ty; heki takes only what needs control flow, the call
  graph, alias facts, or the project's import facts. It is measured on a corpus and reviewed by
  hand, and it is heuristic until it is exact, its reports built from established premises only
  and certified as `docs/precision.md` describes. Only then can it run by default.
- A rule's page lists the premises of its claim. A false claim of an exact rule is fixed in the
  fact of the premise behind it, never by an exclusion in the rule, **only when the reproduction
  stays within the static binding model (R1)**. A reproduction that relies on runtime
  monkeypatching or dynamic binding mutation outside R1 is closed as `outside-r1`, not patched in
  the resolver or summary extractor. A new suggestion kind of `heki recommend` passes the same
  gate, with premises of its own.
- A single bug fix that adds more than 300 lines across `crates/*/src/` requires an architecture
  review before implementation to verify it does not duplicate an existing abstraction (and, for
  Advisory-resolution fixes, that it belongs inside R1).
- Every new rule and every filter change comes with true-positive and true-negative end-to-end
  tests through the real binary (`crates/heki/tests/`), plus `tests/semantic/fixtures.py` or
  `tests/difftest/` where they apply.
- A rule reads other files only through the index or the declarations (never another checked
  unit's IR), so that the language server's single-file check equals `heki check`. Every new
  rule (`every_rule_has_a_step`), cross-file fact, and suggestion kind has an `lsp_oracle.rs` step.
- A new walk, fixpoint, or per-function state follows "Analysis cost" in `docs/development.md`,
  with a shape in `crates/heki/tests/e2e_analysis_bounds.rs` for each bound, and is run over a
  large corpus under a memory cap and a timeout before it is merged.

## 5. Documentation
- A rule's page is `crates/heki_rules/rule-docs/<CODE>.md`. A change to a feature, a rule, a
  contract kind or key, a command or option, or a rule's tier updates the feature page that
  covers it (`docs/ownership.md`, `effects.md`, `imports.md`, `fixes.md`, `recommend.md`,
  `coding-agents.md`) in the same change, with the tier `heki rule --all` prints. Regenerate
  `docs/rules/` and the llms files with `scripts/build_docs.py` and `scripts/build_llms_txt.py`.
- Text output for a person uses the stylesheet and layout of `docs/development.md` (Text
  output): no color or layout of a command's own.
- A new detail goes into the page that covers it, never onto the landing pages (`README.md`,
  `docs/index.md`). `docs/index.md` is generated from `README.md`: edit the README, then run
  `scripts/build_docs.py`. A new page is in `zensical.toml` (`build_docs.py --check`) and opens with the
  sentence that becomes its line in `llms.txt`.

## 6. Names, structure, and comments
- Say what the code does through names and structure: name functions, types, and variables
  after what they mean, and split a long function into named steps instead of commenting its
  paragraphs.
- A comment explains only why: the Python semantics the code models (evaluation order, binding
  rules), the reason a rewrite or a report is blocked, an invariant, or a constraint the code
  cannot show.
- A `///` comment on an item adds what its name and signature do not say. It does not restate
  the name, and a call site does not repeat its callee's documentation.
- No development history in code or tests (`build_docs.py --check` for comments).

## 7. Pull requests that overlap
- Before opening a pull request while others are open, merge the open ones and yours onto
  `main` one after another in a scratch clone, then run the checks that compare derived data
  (`scripts/build_docs.py --check`, `scripts/build_llms_txt.py --check`, the Layer 2 catalog
  mirror test in `heki_kb`). Two branches that each merge cleanly can still conflict together.
- A branch that conflicts with an open pull request, or changes the same function, goes on top of
  it as a GitHub stack (`gh stack`,
  https://docs.github.com/en/pull-requests/get-started/about-stacked-prs), not as another branch
  from `main`. The conflict is resolved once, in the upper branch.
- The pull request whose derived data must include the others (a catalog mirror, generated docs)
  goes on top.
- `main` is merged into a branch only when its pull request conflicts with `main`.
