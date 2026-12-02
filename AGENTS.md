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
     `ruff_text_size` (pinned to `tag = "0.17.6"`, which parses Python 3.15 PEP 810
     `lazy import`).
3. A pure Layer 1, and no analysis inside known packages.
   - `kb/soundness/` never holds advisory effects.
   - The on-demand analysis of unregistered dependencies (Layer 3) never enters the standard
     library or packages registered in Layer 2 (`opaque_packages`).
4. Safety and profitability are decided apart.
   - The default `heki check --fix` applies only fixes that are `safe` and `unconditional`
     (`OPT101`, and `OPT102` for `{**d, ...}` with the accumulator leading, `d = d | other` on
     exact operands, and `s = s | t` on exact sets whose iteration order nothing observes).
   - Framework knowledge enters as catalog data, never as a rule of its own.
5. Incremental index.
   - `heki_effect::ProjectIndex` never keeps IR. It keeps the light `FileSummary`, the reverse
     call graph, and Early Cutoff. Facts a rule needs across functions go into `EffectSummary` /
     `FileSummary` and take part in the Early Cutoff comparison.
   - Import facts go into `FileSummary`; which module an import loads is decided only in
     `heki_effect::imports` and `ProjectDecls`, never in a rule. Contracts read from other
     tools' files become ordinary heki contracts in `heki_env::import_contracts`.
6. One interface with Ruff and `t-linter`.
   - Configuration lives under `[tool.heki]` in kebab-case; suppression comments are
     `# heki: ignore[...]` (primary) and `# noqa:` (compatible); exit codes are `0 / 1 / 2`.
7. English only, in code, comments, documentation, tests, and commit messages.
8. Bounded walks (`heki_ir::walk`).
   - Walks over IR ids, the call graph, or the class hierarchy go through `heki_ir::walk`. Its
     engines keep each answer per value, join facts with a pass limit, end on cycles, and spend
     one budget per owner.
   - A question an analysis cannot decide answers `Answer::Open`, and each use states what that
     means to it. A rewrite takes it as "no rewrite", an exact report as "no finding".
   - `crates/heki/tests/walks.allow` (checked by `architecture_walks.rs`) only shrinks.

## 3. Checks
```bash
cargo fmt --all -- --check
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
  and certified as `docs/precision.md` describes; only then can it run by default.
- A rule's page lists the premises of its claim. A false claim of an exact rule is fixed in the
  fact of the premise behind it, never by an exclusion in the rule. A new suggestion kind of
  `heki recommend` passes the same gate, with premises of its own.
- Every new rule and every filter change comes with true-positive and true-negative end-to-end
  tests through the real binary (`crates/heki/tests/`), plus `tests/semantic/fixtures.py` or
  `tests/difftest/` where they apply.
- A rule reads other files only through the index or the declarations (never another checked
  unit's IR), so that the language server's single-file check equals `heki check`. Every new
  rule, cross-file fact, and suggestion kind gets a step in `crates/heki/tests/lsp_oracle.rs`.
- A new walk, fixpoint, or per-function state follows "Analysis cost" in `docs/development.md`,
  with a shape in `crates/heki/tests/e2e_analysis_bounds.rs` for each bound, and is run over a
  large corpus under a memory cap and a timeout before it is merged.

## 5. Documentation
- A rule's page is `crates/heki_rules/rule-docs/<CODE>.md`. A change to a feature, a rule, a
  contract kind or key, a command or option, or a rule's tier updates the feature page that
  covers it (`docs/ownership.md`, `effects.md`, `imports.md`, `fixes.md`, `recommend.md`,
  `coding-agents.md`) in the same change, with the tier `heki rule --all` prints. Regenerate
  `docs/rules/` and the llms files with `scripts/build_docs.py` and `scripts/build_llms_txt.py`.
- `README.md` stays within 130 lines and `docs/index.md` within 90
  (`scripts/build_docs.py --check` fails past them). A new detail goes into the page that covers
  it, never onto the landing pages. A new page is added to `zensical.toml` and opens with the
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
- No development history in code or tests: no review, lane, branch, or snapshot identifiers, and
  no measurements of particular projects. They belong in commit messages and documents.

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
