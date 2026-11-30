# AGENTS.md — Rules for Developing and Handing Over `heki`

This repository is **heki**, the third layer of Python static analysis: an **Effect & Alias
semantic checker** (a single Rust binary with a CLI and an incremental LSP server). Every agent
that implements or changes anything here follows the invariants and procedures below.

## 1. Required reading (in this order)
1. `ARCHITECTURE.md`: the overall design, the rule families, and the CLI, configuration, and LSP.
2. `docs/scope.md`: what heki checks and does not check, how it behaves when it cannot tell, and
   the gate a new rule has to pass.
3. `docs/ANALYSIS_AND_KB_SPEC.md`: the IR, `EffectSummary`, the Soundness lane's abstract domain
   and proof obligations, the knowledge bases, and the Stage 0-A measurements.
4. `docs/DESIGN_HISTORY_AND_ADR.md`: ADR-001 to ADR-023, what was decided and why the
   alternatives were rejected.

When a document and the implementation disagree, update the document in the same change.

## 2. Architecture invariants (never break them)
1. **Two physically separated lanes (ADR-004)**:
   - `crates/heki_soundness` never depends on `crates/heki_effect`.
   - `heki_soundness` never trusts PEP 484 annotations; it uses only `EffectiveSoundnessKb`
     (Layer 1) and `RuntimeProfile`.
2. **Parser isolation (ADR-009 / ADR-016)**:
   - Only `crates/heki_ast` depends on `ruff_python_parser` / `ruff_python_ast` /
     `ruff_text_size` (pinned to `tag = "0.17.6"`, which parses Python 3.15 PEP 810
     `lazy import`).
3. **A pure Layer 1 and no dives into known packages (ADR-005)**:
   - `kb/soundness/` never holds advisory effects.
   - The on-demand analysis of unregistered dependencies (Layer 3, planned) never enters the
     standard library or packages registered in Layer 2 (`opaque_packages`).
4. **Safety × Profitability orthogonality (ADR-007 / ADR-011)**:
   - The default `heki check --fix` applies only fixes that are `safe` and `unconditional`
     (`OPT101`, and `OPT102`: `{**d, ...}` with the accumulator leading, `d = d | other` on
     exact operands, and `s = s | t` on exact sets whose iteration order nothing observes).
   - Custom decorators, custom contract APIs, Lean 4, native extensions, and framework-specific
     heuristic rules are non-goals: do not add them. Framework knowledge enters as catalog data.
5. **Incremental LSP (ADR-017)**:
   - `heki_effect::ProjectIndex` never keeps IR: it keeps the light `FileSummary`, the reverse
     call graph, and Early Cutoff. Facts a rule needs across functions go into `EffectSummary` /
     `FileSummary` and take part in the Early Cutoff comparison.
   - Import facts (ADR-022) go into `FileSummary`; which module an import loads is decided only
     in `heki_effect::imports` and `ProjectDecls`, never in a rule. Contracts read from other
     tools' files become ordinary heki contracts in `heki_env::import_contracts`.
6. **One interface with Ruff and `t-linter` (ADR-017)**:
   - Configuration lives under `[tool.heki]` in kebab-case; suppression comments are
     `# heki: ignore[...]` (primary) and `# noqa:` (compatible); exit codes are `0 / 1 / 2`.
7. **English only**: everything in the repository (code, comments, documentation, tests, and
   commit messages) is written in English.
8. **Bounded walks (`heki_ir::walk`)**:
   - Walks over IR ids, the call graph, or the class hierarchy go through `heki_ir::walk`: its
     engines keep each answer per value, join facts with a pass limit, end on cycles, and spend
     one budget per owner.
   - A question an analysis cannot decide answers `Answer::Open`, and each use states what that
     means to it: a rewrite takes it as "no rewrite", an exact report as "no finding".
   - `crates/heki/tests/walks.allow`, checked by `crates/heki/tests/architecture_walks.rs`, only
     shrinks.

## 3. Required verification commands
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# Every line is covered except three parser-rejected arms (docs/development.md).
cargo llvm-cov --workspace --summary-only --fail-uncovered-lines 3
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
uv run --no-project --python 3.12 --with "packaging==25.0" python tests/sentinel/verify_ecosystem_kb.py
# Adversarial Soundness counterexamples (every one Blocked or Disproved)
python3.15 tests/difftest/counterexamples.py
python3.15 tests/difftest/soundness_e2e_counterexamples.py
# Classes a value of a container ABC may be (each runs project code the exact claim rules out)
python3.15 tests/difftest/container_abc_counterexamples.py
# Calls that may run an implementation heki does not see (the exact claim rules them out)
python3.15 tests/difftest/cached_result_counterexamples.py
# Shapes the IR models (frames, bindings, paths); CPython 3.15 only (template strings, PEP 798)
python3.15 tests/difftest/ir_counterexamples.py
# The declaration reader against scripts/build_typeshed_kb.py on typeshed and the fixtures
python3.15 tests/library_types/differential.py --heki target/debug/heki
# Generated documentation
cargo build --release -p heki
python3.15 scripts/build_docs.py --heki target/release/heki --check
python3.15 scripts/build_llms_txt.py --check
# Peak heap of `heki check` and the `--watch` engine on a generated project (a counting build)
cargo build --release -p heki --features count-alloc
python3.15 scripts/check_memory.py --heki target/release/heki
# Analysis cost of generated shapes at the largest size heki models (1 s / 1 GiB per shape)
python3.15 scripts/check_walk_shapes.py --heki target/release/heki
# The scripts of the release workflows
uvx --python 3.12 --from "pytest==8.4.2" --with "pyyaml==6.0.3" --with "jsonschema==4.25.1" pytest scripts/tests
```

## 4. Adding or changing rules
- heki's scope (`docs/scope.md`, "What heki covers"; ADR-022): the core is what a program does
  across functions and modules (effects, changes, aliasing, purity, async and resource behavior),
  which one file or one type cannot decide. Walls are contracts the user writes or heki proposes
  on who may write, read, call, reach an effect, and import what. Single-file patterns and style
  (Ruff, isort) and type correctness (type checkers) are out of scope. An idea from another
  language is taken when it fits the core or the walls and passes the evidence gate: counts on a
  corpus, real harm, and no false exact claim. Framework knowledge enters as catalog data.
- A new rule passes the gate in `docs/scope.md`: what a single-file syntax check or a type
  checker can decide belongs to Ruff or ty; heki takes only what needs control flow, the call
  graph, alias facts, or the project's import facts (ADR-022). It is also measured on a corpus
  and reviewed by hand before it is enabled by default (ADR-010). A new rule is heuristic: it
  runs by default only once it is exact, its reports built from established premises only and
  its certification passed (ADR-018, release gate 3). Its page says what a report states: the
  premises of its claim, and which of them a heuristic report may not have established. A false
  claim of an exact rule is fixed in the fact of the premise behind it, never by an exclusion in
  the rule.
- A new suggestion kind of `heki recommend` (ADR-023) passes the same gate as a rule: counts on a
  corpus, a sample judged by hand with no false claim (ADR-018 decision 12), and the mechanical
  checks on every group. Its premises are listed like a rule's, a false exact suggestion is fixed
  in the fact of a premise, and it gets a step in `crates/heki/tests/lsp_oracle.rs` that compares
  the server's suggestions with `heki recommend FILE`.
- Every new rule and every filter change comes with true-positive and true-negative regression
  tests: end-to-end tests through the real binary in `crates/heki/tests/`, plus
  `tests/semantic/fixtures.py` or `tests/difftest/` where they apply.
- A rule's documentation lives in `crates/heki_rules/rule-docs/<CODE>.md`; regenerate
  `docs/rules/` and `llms.txt` with `scripts/build_docs.py` and `scripts/build_llms_txt.py`.
- The feature pages group the capabilities by problem: `docs/ownership.md` (state ownership and
  mutation), `docs/effects.md` (async and execution effects), `docs/imports.md` (imports and
  module boundaries), `docs/fixes.md`, `docs/recommend.md`, and `docs/coding-agents.md`. A change
  that adds or changes a feature, a rule, a contract kind or key, or a command or option, or
  that makes a rule default or exact, updates the page that covers it in the same change, with
  its tier (default, opt-in, experimental, heuristic) as `heki rule --all` prints it.
- Documentation budget. `README.md` stays within 130 lines and `docs/index.md` within 90
  (`scripts/build_docs.py --check` fails past them). A new feature, command, option, contract key,
  rule, or knowledge-base detail goes only into the reference or guide page that covers it, never
  as a new bullet or table row on the landing pages. They change only when the highlights
  themselves change. Update `zensical.toml` when a change adds a page.
  Regenerate `docs/llms.txt` and `docs/llms-full.txt` with `scripts/build_llms_txt.py`. A new
  page opens with a sentence that says which problems, contracts, and commands it covers: that
  sentence is its line in `llms.txt`.
- A rule reads other files only through the index or the declarations (never another checked
  unit's IR), so that the language server's single-file check equals `heki check`. Every new
  rule and every new cross-file fact gets a step in `crates/heki/tests/lsp_oracle.rs`, which
  compares the server with `heki check` after each step of an editing session.
- A new walk, fixpoint, or per-function state follows "Analysis cost" in
  `docs/development.md`: it goes through the engines of `heki_ir::walk` (answers kept per value,
  fixpoints that join and have a pass limit, a budget per owner), and comes with a shape in
  `crates/heki/tests/e2e_analysis_bounds.rs` for each bound. Such a change is also run over a large corpus under a memory cap and a timeout
  before it is merged.
- Rules the Stage 0-A measurements rejected (`MUT102a/b`, `DATA102`, `EFF104`, `MUT104` for
  `ALL_CAPS` constants, `MUT105`, `EFF108`) are not revived without new evidence.

## 5. Names, structure, and comments
- Say what the code does through names and structure: name functions, types, and variables
  after what they mean, and split a long function into named steps instead of commenting its
  paragraphs.
- A comment explains only why: the Python semantics the code models (evaluation order, binding
  rules), the reason a rewrite or a report is blocked, an invariant, or a constraint the code
  cannot show.
- A `///` comment on an item adds what its name and signature do not say. It does not restate
  the name, and a call site does not repeat its callee's documentation.
- No development history in code or tests: no review, lane, branch, or snapshot identifiers, and
  no measurements of particular projects. They belong in commit messages and documents.
