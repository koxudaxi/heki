//! `heki` CLI — Ruff & `t-linter`-aligned interface for Python Effect & Alias semantic checking.

/// `eprintln!` through [`check::log_line`] for the output format of the run.
macro_rules! log {
    ($format:expr, $($arg:tt)*) => {
        $crate::check::log_line($format, &format!($($arg)*))
    };
}

#[macro_use]
mod streams;

mod baseline;
mod cache;
mod check;
mod color;
mod dump_facts;
mod dump_recommend_facts;
mod failure;
mod help;
mod init;
mod inspect;
mod library_env;
mod open_premises;
mod output;
mod progress;
mod prompt;
mod recommend;
mod rule_page;
mod schemas;
mod settings_notes;
mod since;
mod skill;
mod stack;
mod suppressed;
mod timing;
mod version;
mod watch;

use anyhow::Result;
use clap::parser::ValueSource;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use heki_ast::LineIndex;
use heki_diagnostics::Cell;
use heki_env::{Docs, Problem};
use heki_rules::experimental::{
    EXPERIMENTAL_FEATURES, EXPERIMENTAL_POLICY, ExperimentalFeature, experimental_rule,
};
use heki_rules::precision::{self, Certification, Measurement};
use heki_rules::project::{Facts, FileError, Indexed, Project, ProjectOptions};
use heki_rules::{CORE_RULES, RuleMeta, find_rule};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "heki",
    version,
    styles = color::help_styles(),
    about = "heki (壁, \"wall\") is a static checker for Python. It tracks side effects and mutations across function calls, and checks imports and the contracts you declare.",
    after_long_help = help::HEKI.render()
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Full,
    Concise,
    Json,
    Github,
    Sarif,
}

/// `--color`: when a command colors its text output (Ruff's `--color`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ColorChoice {
    Auto,
    Always,
    Never,
}

/// `--color` of the commands whose text output takes no other option of `heki check`.
#[derive(Debug, Clone, Copy, Args)]
struct ColorArgs {
    /// When to color the text output, as `heki check --color` decides it: `auto` colors it on a
    /// terminal unless `NO_COLOR` is set (`FORCE_COLOR` or `CLICOLOR_FORCE` color it anywhere),
    /// `always`, or `never`. JSON output is never colored.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
}

/// `--output-format-json-schema`: the JSON format whose JSON Schema `heki check` prints.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum JsonSchemaTarget {
    /// The object of `heki check --generate-prompt --output-format json`.
    GeneratePrompt,
    /// The array of `heki check --output-format json`.
    #[value(name = "check-1")]
    Check1,
    /// The file `heki check --report-suppressed` writes.
    #[value(name = "report-suppressed-1")]
    ReportSuppressed1,
    /// The summary snapshot file `heki snapshot --write` writes, version 2.
    #[value(name = "summary-snapshot-2")]
    SummarySnapshot2,
    /// A Ratchet baseline file, version 1 (counts diagnostics).
    #[value(name = "baseline-1")]
    Baseline1,
    /// A Ratchet baseline file, version 2 (counts violation sites).
    #[value(name = "baseline-2")]
    Baseline2,
    /// A Ratchet baseline file, version 3 (counts sites and the heuristic ones).
    #[value(name = "baseline-3")]
    Baseline3,
    /// A Ratchet baseline file, version 4 (version 3 with groups that give entries a reason).
    #[value(name = "baseline-4")]
    Baseline4,
    /// A Ratchet baseline file, version 5 (version 4 written with one inline table per entry).
    #[value(name = "baseline-5")]
    Baseline5,
    /// A Ratchet baseline file, version 6 (version 5 that names the heki release that wrote it).
    #[value(name = "baseline-6")]
    Baseline6,
    /// A Ratchet baseline file, version 7 (version 6 that names the contracts of entries).
    #[value(name = "baseline-7")]
    Baseline7,
    /// A Ratchet baseline file, version 8 (version 7 keyed by what the code of a contract report
    /// reaches, and by the cached property of a stale-cache report).
    #[value(name = "baseline-8")]
    Baseline8,
    /// The output of `heki baseline upgrade --output-format json`.
    #[value(name = "baseline-upgrade-1")]
    BaselineUpgrade1,
    /// The output of `heki baseline summary --output-format json`.
    #[value(name = "baseline-summary-2")]
    BaselineSummary2,
    /// The output of `heki inspect --output-format json`.
    #[value(name = "inspect-1")]
    Inspect1,
    /// The output of `heki inspect --imports --output-format json`.
    #[value(name = "inspect-imports-1")]
    InspectImports1,
    /// The output of `heki inspect --contracts --output-format json`.
    #[value(name = "inspect-contracts-1")]
    InspectContracts1,
    /// The output of `heki rule --output-format json`.
    #[value(name = "rule-3")]
    Rule3,
    /// The output of `heki assumptions --json`.
    #[value(name = "assumptions-1")]
    Assumptions1,
    /// What a failed command writes to stdout with `--output-format json`.
    #[value(name = "error-1")]
    Error1,
    /// The configuration, `heki.toml` or `[tool.heki]`: its keys, and the default of each key that has a fixed one.
    #[value(name = "config-1")]
    Config1,
}

/// A severity on the command line (`--fail-on`, `--unmatched-paths`).
#[derive(Debug, Clone, Copy, ValueEnum)]
enum SeverityArg {
    Error,
    Warning,
}

impl From<SeverityArg> for heki_env::Severity {
    fn from(s: SeverityArg) -> Self {
        match s {
            SeverityArg::Error => Self::Error,
            SeverityArg::Warning => Self::Warning,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Check Python files or directories for blocking calls, mutations, imports, and broken contracts.
    #[command(after_long_help = help::CHECK.render())]
    Check(CheckArgs),
    /// Start the incremental Language Server Protocol (LSP) server.
    #[command(visible_alias = "lsp", after_long_help = help::SERVER.render())]
    Server(ServerArgs),
    /// Explain a rule, its Proof Obligations, and counterexamples (`ruff rule` style).
    #[command(visible_alias = "explain", after_long_help = help::RULE.render())]
    Rule(RuleArgs),
    /// Manage interprocedural effect summary snapshots (`MUT103`).
    #[command(after_long_help = help::SNAPSHOT.render())]
    Snapshot(SnapshotArgs),
    /// List Assumption A1 hazards (`eval`, `exec`, `locals()`, frame introspection, functions too
    /// large to model) in a project.
    #[command(after_long_help = help::ASSUMPTIONS.render())]
    Assumptions(AssumptionsArgs),
    /// Experimental: what heki knows about one function (its effects, what it changes, keeps, and
    /// returns, whether it is pure, the functions it calls, its callers, reports, and contracts).
    #[command(after_long_help = help::INSPECT.render())]
    Inspect(InspectArgs),
    /// Experimental: advice on the configuration of a project, with counts from its analysis, and
    /// the keys to add (it changes no file of the project).
    #[command(after_long_help = help::RECOMMEND.render())]
    Recommend(RecommendArgs),
    /// Set up heki in a repository: a configuration file with the keys `heki recommend`
    /// proposes commented out, or on request the contracts the code keeps with high confidence
    /// enabled, a Ratchet baseline, the coding agents' skill, instructions and Stop hook, and the
    /// workflow for pull requests, from a few questions or the options.
    #[command(after_long_help = help::INIT.render())]
    Init(InitArgs),
    /// The Python environment library types are read from (`[tool.heki.library-types]`).
    #[command(name = "library-types")]
    LibraryTypes(LibraryTypesArgs),
    /// Work on the Ratchet baseline.
    Baseline(BaselineArgs),
    /// Experimental: install heki's Agent Skill where a coding agent reads skills.
    Skill(SkillArgs),
    /// Print the version of this heki, and with `--changelog` what this release changed.
    #[command(after_long_help = help::VERSION.render())]
    Version(VersionArgs),
    /// Remove the cache of `heki check` and `heki recommend` that a run in the current directory
    /// uses: the files heki wrote in it, and the folder when nothing else is in it. A folder
    /// without heki's `CACHEDIR.TAG` is left as it is.
    Clean(CleanArgs),
    /// Internal/testing: dump `heki_semantic` scope tree as JSON for CPython `symtable` verification.
    #[command(hide = true)]
    DumpSemantic(DumpSemanticArgs),
    /// Internal/testing: dump `heki_ir` SSA-CFG IR as JSON for debugging and verification.
    #[command(hide = true)]
    DumpIr(DumpSemanticArgs),
    /// Internal/testing: dump the path and loop facts of `heki_ir::facts` as JSON.
    #[command(hide = true)]
    DumpFacts(DumpSemanticArgs),
    /// Internal/testing: dump the facts `heki recommend` reads besides the rules as JSON.
    #[command(hide = true)]
    DumpRecommendFacts(DumpRecommendFactsArgs),
    /// Internal: dump the experimental features as JSON for `scripts/build_docs.py`.
    #[command(hide = true)]
    DumpExperimental,
    /// Internal/testing: dump the reports of `heki check`, with the premises each heuristic
    /// report of an exact claim left open, as JSON.
    #[command(hide = true)]
    DumpOpenPremises(DumpOpenPremisesArgs),
    /// Internal/testing: dump the rows the declaration reader gives for a directory of stubs, in
    /// the grammar of `scripts/build_typeshed_kb.py`.
    #[command(hide = true)]
    DumpLibraryTypes(DumpLibraryTypesArgs),
    /// Internal: dump the certifications and measurements as JSON for `scripts/build_docs.py`.
    #[command(hide = true)]
    DumpPrecision,
}

#[derive(Debug, Clone, Args)]
struct CheckArgs {
    /// Directories to analyze, and files to report on: a file is checked in its project, as
    /// `--touched` does from the project root. With directories, every path given is analyzed
    /// and every report shown. A file outside any project is analyzed alone.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Apply the safe fixes of the rules that run: `OPT101` and `OPT102`, and the proven rewrites
    /// of the size-dependent rules a selection adds (`OPT110`, `OPT111`, `OPT120`, `OPT121`,
    /// `OPT130`). `lint.unfixable` keeps the rules it names out.
    #[arg(long)]
    fix: bool,
    /// Removed in 0.25.0: selecting a size-dependent rule is what lets `--fix` apply its
    /// proven rewrites. Given, the run stops with that hint.
    #[arg(long, hide = true)]
    include_size_dependent: bool,
    /// With `--fix` or `--diff`, also apply the unsafe fixes, which change what the program does
    /// in a way the rule's page states (`MUT118`).
    #[arg(long)]
    unsafe_fixes: bool,
    /// Preview fixes as a unified diff without writing files.
    #[arg(long)]
    diff: bool,
    /// Show and fail on only the diagnostics in one of these files or with a hop of their call
    /// chain (`related`) in one, such as the files a commit or a pull request changed, and let
    /// `--fix` and `--diff` rewrite only these files; the analysis still covers PATHS (put PATHS
    /// before the option). With a baseline, every Ratchet regression is shown, wherever it is;
    /// without one, a note counts the diagnostics that would fail the run and are not shown. A
    /// configuration file (`pyproject.toml`, `heki.toml`, a file its `include` lists, the
    /// `pyproject.toml` of a workspace member, the baseline) or an ignore file (`.hekiignore`, `.gitignore`, `.ignore`, at any level) shows every diagnostic. Another TOML file is passed over, and another path that
    /// is not an analyzed file is named in a warning (an error with `--unmatched-paths error`).
    #[arg(
        long,
        value_name = "FILE",
        num_args = 1..,
        conflicts_with_all = ["watch", "update_baseline"]
    )]
    touched: Vec<PathBuf>,
    /// Show and fail on only the diagnostics the project did not have at git REF (for example
    /// `origin/main` or `HEAD~1`; the merge base with it). PATHS are analyzed whole, now and as
    /// REF had them, so a change is reported wherever it breaks something, also in a file it does
    /// not edit; a note counts the diagnostics REF had already. A new exact diagnostic outside
    /// test code fails the run whatever its rule's default severity. Inline suppression comments
    /// of every tool (`# heki: ignore`, `# noqa`, `# type: ignore`, ...) on lines the change adds
    /// or modifies are denied, unless the configuration sets `lint.inline-suppressions` to
    /// `"allow"` or to a table, which then decides.
    #[arg(
        long,
        value_name = "REF",
        conflicts_with_all = [
            "touched",
            "watch",
            "generate_prompt",
            "report_suppressed"
        ]
    )]
    since: Option<String>,
    /// With `--since`, read the settings as REF has them: the configuration and the files its
    /// `include` lists, the baseline, the summary snapshot, and the ignore files. A change cannot
    /// loosen its own check then; what it does to them counts once it is merged. A REF without a
    /// heki configuration is checked with the default settings.
    #[arg(
        long,
        requires = "since",
        visible_alias = "config-from-base",
        conflicts_with = "update_baseline"
    )]
    locked_config: bool,
    /// With `--since`, fail when the change edits the walls REF has: a contract it edits or
    /// removes, any other setting, a baseline entry it adds or lets grow, a pattern of an ignore
    /// file, the summary snapshot. It also fails when a contract checks fewer places than at
    /// REF and more cannot be tied to it. A contract it adds, with its baseline entries, passes.
    /// Whether an edit loosens a wall is for a person to say: check without it after a review.
    #[arg(
        long,
        requires = "since",
        conflicts_with_all = ["locked_config", "update_baseline", "diff"]
    )]
    deny_wall_changes: bool,
    /// Show every individual `invalid-syntax` diagnostic in text output even when more than five
    /// files fail to parse or decode (by default, larger bursts are collapsed into a 1-line
    /// summary).
    #[arg(long)]
    show_parse_errors: bool,
    #[command(flatten)]
    analysis: AnalysisArgs,
    /// Exit with code 1 on reports of this severity or higher: `error` (the default), or
    /// `warning` to fail on warnings too (`lint.fail-on`). A heuristic report, and in test code any
    /// report of a default rule, is a warning unless
    /// `lint.severity` sets its severity or the configuration makes it fail (`lint.fail`,
    /// or a contract with `fail = true`), which makes it an error. A report of a contract with
    /// `fail = true` fails the run at either.
    #[arg(long, value_enum)]
    fail_on: Option<SeverityArg>,
    /// What to do with a path given to report on (`--touched`, a file among PATHS) that names no
    /// analyzed file, or a directory among PATHS with no analyzed file below it: `warning` (the
    /// default) names it and goes on, `error` stops the run with exit code 2 before it reports or
    /// rewrites anything (`lint.unmatched-paths`).
    #[arg(long, value_enum, value_name = "SEVERITY")]
    unmatched_paths: Option<SeverityArg>,
    /// Output format: `full`, or `github` in GitHub Actions (`GITHUB_ACTIONS=true`);
    /// `HEKI_OUTPUT_FORMAT` sets it when the option is not given.
    #[arg(
        long,
        value_enum,
        env = "HEKI_OUTPUT_FORMAT",
        hide_env = true,
        default_value_t = OutputFormat::Full,
        hide_default_value = true
    )]
    output_format: OutputFormat,
    /// When to color the `full` and `concise` output, its summary, and `--diff`, as Ruff does:
    /// `auto` colors them on a terminal unless `NO_COLOR` is set (`FORCE_COLOR` or
    /// `CLICOLOR_FORCE` color them anywhere), `always`, or `never`.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    /// Generate or shrink-update the Ratchet baseline file, from directories: the entries of
    /// files the paths leave out stay as they are.
    #[arg(long)]
    update_baseline: bool,
    /// With `--update-baseline`: let an entry that now matches fewer sites give them to new
    /// reports of the same rule and target (a renamed function, a moved file), one site for one,
    /// and print a `moved:` line for each. A report no entry can give sites to still refuses the
    /// update.
    #[arg(long, requires = "update_baseline", conflicts_with = "since")]
    accept_moves: bool,
    /// With `--update-baseline`: record the reports of the contract NAME too, the old violations
    /// of a contract added to a project that has a baseline (repeat it for several), and print a
    /// `recorded:` line for each. A contract the baseline has entries of, or may have, as they name
    /// none, is not new: with `--since REF`, the reports the code of REF has under it are recorded,
    /// after an edit of the contract, and no others. A report of any other contract or rule still
    /// refuses the update. A NAME no contract has is an error.
    #[arg(long, value_name = "NAME", requires = "update_baseline")]
    record_contract: Vec<String>,
    /// Compare with no Ratchet baseline, not the one the configuration names either: the run
    /// shows and judges every report, those the baseline records among them.
    #[arg(long, conflicts_with_all = ["baseline", "update_baseline", "watch"])]
    no_baseline: bool,
    #[command(flatten)]
    cache: CacheArgs,
    /// Watch the directories given for file changes and re-run incrementally.
    #[arg(long, conflicts_with = "snapshot")]
    watch: bool,
    /// Experimental: print a prompt for consulting a language model about this run instead of
    /// the report: the configuration, the rules that apply, the diagnostics, how to answer, and
    /// QUESTION when given (put PATHS before the option). `--output-format json` prints it as
    /// JSON. Writes no file and exits with 0.
    #[arg(
        long,
        value_name = "QUESTION",
        num_args = 0..=1,
        default_missing_value = "",
        conflicts_with_all = ["fix", "diff", "watch", "update_baseline"]
    )]
    generate_prompt: Option<String>,
    /// Write the reports that inline suppressions hid (`# heki: ignore[...]`, `# noqa`) to this
    /// JSON file, next to any `--output-format`, so CI can compare it with the file of the
    /// protected base branch and find the suppressions a change adds. It lists the reports of
    /// the files the run shows (`--touched`, PATHS that are files); a baseline changes nothing
    /// in it. Each entry names the report (`code`, `file`, `function`, `target` as its
    /// baseline key, `line`, `column`) and the `directive` that hid it (`kind`, `file`, `line`,
    /// `column`); the entries are sorted, and the same project gives the same bytes. Exits with
    /// 2 when the file cannot be written.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = [
            "watch", "generate_prompt", "update_baseline", "fix", "diff", "output_format_json_schema"
        ]
    )]
    report_suppressed: Option<PathBuf>,
    /// Print the JSON Schema of a JSON format heki writes and exit: `generate-prompt` (the object
    /// of `--generate-prompt --output-format json`), or a published schema by its name and
    /// version, such as `check-1` or `baseline-3` (docs/output-formats.md lists them).
    #[arg(long, value_enum, value_name = "TARGET")]
    output_format_json_schema: Option<JsonSchemaTarget>,
    /// Internal: write the steps each owner's walks took per function to this JSON file
    /// (`scripts/check_walk_shapes.py`).
    #[arg(long, hide = true)]
    walk_steps: Option<PathBuf>,
    /// The run is `heki baseline upgrade`: `update_baseline` that records what the release adds.
    #[arg(skip)]
    upgrade_baseline: bool,
}

impl CheckArgs {
    /// The check that `heki baseline upgrade` runs: `--update-baseline` that upgrades.
    fn upgrading(args: BaselineUpgradeArgs) -> Self {
        let output_format = match args.output_format {
            ReportFormat::Text => OutputFormat::Full,
            ReportFormat::Json => OutputFormat::Json,
        };
        Self {
            paths: args.paths,
            fix: false,
            include_size_dependent: false,
            unsafe_fixes: false,
            diff: false,
            touched: Vec::new(),
            since: None,
            locked_config: false,
            deny_wall_changes: false,
            show_parse_errors: false,
            analysis: args.analysis,
            fail_on: None,
            unmatched_paths: None,
            output_format,
            color: args.color.color,
            update_baseline: true,
            accept_moves: false,
            record_contract: Vec::new(),
            no_baseline: false,
            cache: args.cache,
            watch: false,
            generate_prompt: None,
            report_suppressed: None,
            output_format_json_schema: None,
            walk_steps: args.walk_steps,
            upgrade_baseline: true,
        }
    }
}

#[derive(Debug, Args)]
struct BaselineArgs {
    #[command(subcommand)]
    command: BaselineCommand,
}

#[derive(Debug, Subcommand)]
enum BaselineCommand {
    /// Right after upgrading heki, on unchanged code: give each entry the key the new release gives
    /// its reports, record the release's other new reports in a group `heki-<version>`, and remove
    /// the entries that match nothing. Runs only on a baseline an older heki wrote (or one
    /// that does not say), over paths that cover every entry, with the rules of every entry that
    /// the configuration runs.
    Upgrade(Box<BaselineUpgradeArgs>),
    /// Count what the baseline allows per rule and per contract, exact and heuristic sites apart,
    /// from the file alone (no analysis).
    Summary(BaselineSummaryArgs),
}

#[derive(Debug, Args)]
struct BaselineSummaryArgs {
    /// The baseline file (default: `baseline` of the configuration, relative to the project
    /// root).
    baseline: Option<PathBuf>,
    /// Explicit configuration file whose `baseline` names the file: a `pyproject.toml` (its
    /// `[tool.heki]` table) or a file with the keys at its top level, like `heki.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// `text`, a table of the rules and one of the contracts, or `json`, one object (schema
    /// `baseline-summary-2`).
    #[arg(long, value_enum, default_value_t = ReportFormat::Text)]
    output_format: ReportFormat,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Args)]
struct BaselineUpgradeArgs {
    /// The directories the baseline was recorded over: they cover the file of every entry and
    /// every module of a group entry.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    #[command(flatten)]
    analysis: AnalysisArgs,
    /// `text`, the changes counted by cause and rule on stderr, or `json` with each change on
    /// stdout.
    #[arg(long, value_enum, default_value_t = ReportFormat::Text)]
    output_format: ReportFormat,
    #[command(flatten)]
    color: ColorArgs,
    #[command(flatten)]
    cache: CacheArgs,
    /// Internal: write the steps each owner's walks took, and the keys the pairing of entries
    /// with reports compared, to this JSON file (`crates/heki/tests/e2e_analysis_bounds.rs`).
    #[arg(long, hide = true)]
    walk_steps: Option<PathBuf>,
}

/// The options that decide what `heki check` computes: the rule selection (whether typed writes
/// propagate), the configuration (the contracts), the target version, and the baseline (the
/// status of each report). Every command that reports from `heki check`'s analysis takes them.
#[derive(Debug, Clone, Args)]
struct AnalysisArgs {
    /// Comma-separated rule codes, prefixes, or slugs to enable. The declared contracts are checked
    /// besides them (`--ignore` turns a contract's rule off).
    #[arg(long, value_delimiter = ',')]
    select: Vec<String>,
    /// Additional rules to enable on top of defaults/config.
    #[arg(long, value_delimiter = ',')]
    extend_select: Vec<String>,
    /// Comma-separated rule codes or slugs to ignore.
    #[arg(long, value_delimiter = ',')]
    ignore: Vec<String>,
    #[command(flatten)]
    modes: RuleModeArgs,
    /// Explicit configuration file: a `pyproject.toml` (its `[tool.heki]` table) or a file
    /// with the keys at its top level, like `heki.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Target Python version (`py311`, `py312`, `py313`, `py314`, `py315`).
    #[arg(long)]
    target_version: Option<String>,
    /// Ratchet baseline TOML file (line-number-independent).
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Summary snapshot (`heki snapshot` output) that `MUT103` compares with, in place of
    /// `.heki-summary-snapshot.json` at the project root. A file that is missing, unreadable,
    /// malformed or of an unsupported version is an error (exit code 2), and so is a run in
    /// which `MUT103` is not enabled.
    #[arg(long, value_name = "PATH")]
    snapshot: Option<PathBuf>,
    #[command(flatten)]
    environment: EnvironmentArgs,
}

/// The Python environment library types are read from, over `[tool.heki.library-types]`.
#[derive(Debug, Clone, Args)]
struct EnvironmentArgs {
    /// The Python environment library types are read from, over `library-types.python`: a
    /// virtual environment or prefix directory, or a Python executable inside one, read from
    /// files and never run. It is taken only when the project reads library types (`python` or
    /// `discover-python = true` in `[tool.heki.library-types]`, or `--discover-python`).
    #[arg(long, value_name = "PATH")]
    python: Option<PathBuf>,
    /// Without `python`, take the first of ty's `environment.python`, `VIRTUAL_ENV`, an active
    /// Conda or Pixi environment that is not a base one, and `.venv` in the project root
    /// (`library-types.discover-python = true`).
    #[arg(long, overrides_with = "no_discover_python")]
    discover_python: bool,
    /// Find no environment (`library-types.discover-python = false`).
    #[arg(long, overrides_with = "discover_python")]
    no_discover_python: bool,
}

#[derive(Debug, Args)]
struct LibraryTypesArgs {
    #[command(subcommand)]
    command: LibraryTypesCommand,
}

#[derive(Debug, Subcommand)]
enum LibraryTypesCommand {
    /// Print the Python environment taken and the step that chose it, the directories modules
    /// are found in (each site-packages directory, then the directories its `.pth` files name),
    /// the `.pyi` declarations they hold, and for each file among PATHS whether it takes the
    /// environment.
    Show(LibraryTypesShowArgs),
}

#[derive(Debug, Args)]
struct LibraryTypesShowArgs {
    /// The project's directory, or files of it.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Explicit configuration file: a `pyproject.toml` (its `[tool.heki]` table) or a file
    /// with the keys at its top level, like `heki.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(flatten)]
    environment: EnvironmentArgs,
    #[command(flatten)]
    color: ColorArgs,
}

/// The cache of the commands that keep their result between runs over unchanged files.
#[derive(Debug, Clone, Args)]
struct CacheArgs {
    /// Read and write no cache: analyze the project again, and keep nothing of the run.
    #[arg(short = 'n', long, env = "HEKI_NO_CACHE")]
    no_cache: bool,
    #[command(flatten)]
    dir: CacheDirArgs,
}

#[derive(Debug, Clone, Args)]
struct CacheDirArgs {
    /// The cache folder (default: `cache-dir` of the configuration, else `.heki_cache` in the
    /// project root).
    #[arg(long, env = "HEKI_CACHE_DIR", value_name = "CACHE_DIR")]
    cache_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct CleanArgs {
    /// Explicit configuration file whose `cache-dir` names the folder: a `pyproject.toml` (its
    /// `[tool.heki]` table) or a file with the keys at its top level, like `heki.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(flatten)]
    dir: CacheDirArgs,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Args)]
struct InspectArgs {
    /// A dotted name (`pkg.mod.Class.method`, a dotted suffix such as `Class.method`, or a
    /// glob), `module:Class.method`, `path.py:LINE`, or `path.py::NAME`. `-` reads such symbols from standard input,
    /// one per line, and reports on every function they name, a glob on each function it
    /// matches, from one analysis: a JSON array, or one text section per function. With
    /// `--project` or `--contracts` there is no symbol: every argument is a path.
    #[arg(required_unless_present_any = ["project", "contracts", "walk"])]
    symbol: Option<String>,
    /// The project to analyze, as for `heki check` (default: `.`).
    paths: Vec<PathBuf>,
    /// `text` (the default), or `json`. `--project` writes JSON Lines only.
    #[arg(long, value_enum)]
    output_format: Option<ReportFormat>,
    /// Preview: write the facts of every function, method, lambda, and module body of the
    /// project as JSON Lines, one record per scope, file by file: its reads of class
    /// attributes and module names, its writes with the calls that reach them, its calls
    /// (library functions included), and its accesses on objects of unknown class.
    #[arg(long, conflicts_with_all = ["callers", "imports"])]
    project: bool,
    /// With `--project`, write the records to this file instead of standard output.
    #[arg(long, value_name = "FILE", requires = "project")]
    output: Option<PathBuf>,
    /// List the callers transitively, and the reports above the function.
    #[arg(long)]
    callers: bool,
    /// How many caller levels `--callers` lists.
    #[arg(long, requires = "callers", default_value_t = 3, value_parser = clap::value_parser!(u16).range(1..=100))]
    depth: u16,
    /// Preview: list the tests pytest collects whose run reaches the function, by node ID: those
    /// whose calls reach it, and those for which pytest calls a fixture whose calls reach it.
    /// A test is a function `test*` a test file defines or binds by import, or a method `test*`
    /// of a class `Test*` (or a `unittest.TestCase`) it binds, its inherited methods included.
    /// The other tests whose run makes a call heki does not resolve are listed as open.
    #[arg(long, conflicts_with_all = ["callers", "imports", "project", "contracts"])]
    tests: bool,
    /// Show the imports of the project modules SYMBOL names (a module name or a glob over
    /// module names): each import with when it runs and what it loads, and what loading the
    /// module loads while it loads.
    #[arg(long, conflicts_with = "callers")]
    imports: bool,
    /// Summarize the contracts of the configuration: for each, the entries of its allowing keys
    /// by what they name (a module, one function, method, class, or attribute, or a pattern),
    /// the entries that allowed nothing in this run, that name nothing, and that another entry
    /// of their list covers, each at its place, the violations the baseline records of it, and
    /// each `<kind>-defaults` table with how many tables take each of its keys. Changes no file.
    #[arg(long, conflicts_with_all = ["callers", "imports", "project"])]
    contracts: bool,
    /// List the places the `walk-mirrors` contract NAME compares, each with the line of its home
    /// that reaches it, and the places each mirror does not read. Changes no file.
    #[arg(
        long,
        value_name = "NAME",
        conflicts_with_all = ["callers", "imports", "project", "contracts", "output_format"]
    )]
    walk: Option<String>,
    #[command(flatten)]
    color: ColorArgs,
    #[command(flatten)]
    analysis: AnalysisArgs,
    /// Internal: write the steps each owner's walks took to this JSON file
    /// (`crates/heki/tests/e2e_analysis_bounds.rs`).
    #[arg(long, hide = true)]
    walk_steps: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RecommendArgs {
    /// The project to analyze, as for `heki check`.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// `text`, or `json` (one object, described by the JSON Schema its `$schema` names).
    #[arg(long, value_enum, default_value_t = ReportFormat::Text)]
    output_format: ReportFormat,
    /// Print the JSON Schema of the object of `--output-format json` and exit.
    #[arg(long)]
    output_format_json_schema: bool,
    /// Print every section: the evidence of each rule, the contracts the code keeps, why some
    /// reports are heuristic, and the code heki cannot see into. The JSON object lists every
    /// contract, up to 50 of the sites keeping one at `unresolved = "ignore"`, and every
    /// suggestion group.
    #[arg(long)]
    all: bool,
    /// Print one section in full, alone: `types`, the suggestions with every exact group (with
    /// `--all`, the heuristic ones too). The JSON object keeps every field.
    #[arg(long, value_enum)]
    focus: Option<RecommendFocus>,
    /// With `--focus types`, print the exact suggestion groups as one unified diff that
    /// `git apply` or `patch -p1` applies, in place of the report: annotations and the imports
    /// they need, nothing else. Writes no file.
    #[arg(
        long,
        requires = "focus",
        conflicts_with_all = ["all", "output_format", "output_format_json_schema"]
    )]
    diff: bool,
    /// List, and with `--diff` apply, only the suggestion groups whose every file matches this
    /// glob or lies in a directory it matches, the path as the report writes it. Repeatable. The
    /// analysis is still the whole project's.
    #[arg(long, value_name = "GLOB", value_parser = recommend::only_path)]
    only_path: Vec<heki_env::glob::AnyGlob>,
    /// List, and with `--diff` apply, only the suggestion groups of private functions: a leading
    /// underscore on the function, an enclosing class, or a module along its name (a special
    /// method such as `__init__` is as public as its class).
    #[arg(long)]
    only_private: bool,
    /// When to color the text report, as `heki check --color` decides it: `auto` colors it on a
    /// terminal unless `NO_COLOR` is set (`FORCE_COLOR` or `CLICOLOR_FORCE` color it anywhere),
    /// `always`, or `never`. JSON output and `--diff` are never colored.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    #[command(flatten)]
    analysis: AnalysisArgs,
    #[command(flatten)]
    cache: CacheArgs,
}

#[derive(Debug, Clone, Args)]
struct InitArgs {
    /// Take the default answer of every question the options leave open, without asking:
    /// `heki.toml` and a baseline when `heki check` reports something, the contracts commented
    /// out, and the coding agents and the workflow only as `--skill`, `--agents-md`, `--hook` and
    /// `--ci` say.
    #[arg(short, long)]
    yes: bool,
    /// Set up everything for a coding agent at once, without a question: `--yes --contracts high
    /// --agents-md --ci github`, the skill, and for Claude Code (the agent when none is named)
    /// the Stop hook. Another `--contracts` beside it is kept.
    #[arg(long, value_enum, value_name = "AGENT", num_args = 0..=1, default_missing_value = "claude-code")]
    agent: Option<SkillAgent>,
    /// Where the configuration goes: `heki.toml`, or the `[tool.heki]` table of `pyproject.toml`
    /// (the default when the project has that table).
    #[arg(long, value_name = "FILE", value_parser = [init::CONFIG_FILE, init::PYPROJECT])]
    config: Option<String>,
    /// Run `heki recommend` and add the coarse keys it proposes to the configuration, commented
    /// out (the default): those commented keys change nothing until you remove their `#`. The
    /// `[lint]` table with `inline-suppressions` is written either way.
    #[arg(long, overrides_with = "no_recommend")]
    recommend: bool,
    /// Do not run `heki recommend`, which takes longer than `heki check` on a large project.
    #[arg(long, overrides_with = "recommend")]
    no_recommend: bool,
    /// Experimental: `high` writes the `import-boundaries` contracts the package structure shows
    /// and no import crosses, at most 3, enabled with their `message`, so that `heki check` fails
    /// on a change that breaks one. The contracts of import-linter or tach that hold are enabled
    /// too, however many. With fewer than 3 of both together, it also enables one `write-owners`
    /// contract, on the public attribute most modules read and one module writes. It leaves the
    /// other ownership contracts out (inspect them with `heki recommend`). `all` enables the
    /// ownership contracts (`write-owners`, `call-owners`) the code keeps with high confidence too.
    /// When an enabled contract needs the source roots `heki recommend` proposes, `src` is enabled
    /// with them, and the baseline is of what `heki check` reports with the configuration written.
    /// `commented` (the default answer) comments them out. `effect-boundaries` candidates of at
    /// most 3 scopes, up to 3, are always commented out.
    /// Without it, `heki init` asks when there are contracts to enable. With `high`, `all`, or yes
    /// to that question, a new suppression comment of any tool (`# noqa`, `# type: ignore`) fails
    /// `heki check` (`inline-suppressions = { deny = "all" }`), and the baseline records those the
    /// code has now.
    #[arg(
        long,
        value_enum,
        value_name = "WHICH",
        conflicts_with = "no_recommend"
    )]
    contracts: Option<InitContracts>,
    /// When `heki check` reports something now, record it in the Ratchet baseline
    /// `heki-baseline.toml` and set `baseline`, so that only new reports fail.
    #[arg(long, overrides_with = "no_baseline")]
    baseline: bool,
    /// Do not write a baseline.
    #[arg(long, overrides_with = "baseline")]
    no_baseline: bool,
    /// Write the files that cannot be parsed or decoded into `extend-exclude`, for data that is
    /// broken on purpose. Without it `heki init` lists them as files to repair and keeps checking
    /// them: `heki check` reports each (`invalid-syntax`), and the baseline records the reports.
    #[arg(long)]
    exclude_unparseable: bool,
    /// Install the Agent Skill into the project for this coding agent, as `heki skill install`
    /// does; give it twice for both. A new suppression comment then fails `heki check`, as with
    /// `--contracts high`.
    #[arg(long, value_enum, value_name = "AGENT")]
    skill: Vec<SkillAgent>,
    /// Add a heki section to `AGENTS.md` and `CLAUDE.md`, those the project has (a `CLAUDE.md`
    /// with an `@AGENTS.md` line reads that file already), or to a new `AGENTS.md`. A new
    /// suppression comment then fails `heki check`, as with `--contracts high`.
    #[arg(long)]
    agents_md: bool,
    /// Write the workflow that checks what a pull request adds, `.github/workflows/heki.yml` at
    /// the top of the repository, and with a baseline the whole project too.
    #[arg(long, value_name = "SERVICE", value_parser = ["github"])]
    ci: Option<String>,
    /// Write a Stop hook, `.claude/hooks/heki-stop.sh`, and register it in
    /// `.claude/settings.json`, which keeps the rest: when the agent is about to end its turn, it
    /// checks what the change adds to the default branch of `origin`, with the settings of that
    /// branch. A new suppression comment then fails `heki check`, as with `--contracts high`.
    #[arg(long, value_name = "AGENT", value_parser = ["claude-code"])]
    hook: Option<String>,
    /// Print the files it would write, the text ones as diffs, and write nothing.
    #[arg(long)]
    dry_run: bool,
    /// Replace a heki configuration (`heki.toml`, `.heki.toml`, the `[tool.heki]` table), a
    /// baseline, a skill, a heki section, a workflow, or a hook script that is there already. With
    /// `--agent`, `--ci` or `--hook`, a configuration and its baseline stay, unless an option on
    /// them (`--config`, `--contracts`, `--baseline`, ...) is given too.
    #[arg(long)]
    force: bool,
    /// When to color the summary and the diffs of `--dry-run`, as `heki check --color` decides
    /// it: `auto` colors each stream on a terminal unless `NO_COLOR` is set (`FORCE_COLOR` or
    /// `CLICOLOR_FORCE` color it anywhere), `always`, or `never`.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
}

/// `--<name>` / `--no-<name>`, the last one given winning: `None` when neither is given.
fn on_off(on: bool, off: bool) -> Option<bool> {
    match (on, off) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// The sections `heki recommend --focus` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum RecommendFocus {
    Types,
}

#[derive(Debug, Args)]
struct ServerArgs {
    /// Use stdio transport (default LSP mode).
    #[arg(long, default_value_t = true)]
    stdio: bool,
    #[command(flatten)]
    modes: RuleModeArgs,
}

/// `--heuristic` / `--no-heuristic` over `lint.heuristic`: the last one given wins.
#[derive(Debug, Clone, Args)]
struct RuleModeArgs {
    /// Also show the heuristic reports, which can be wrong about the code, of the rules that run
    /// without their code or name being selected (`lint.heuristic = true`). It runs no other
    /// rule.
    #[arg(long, overrides_with = "no_heuristic")]
    heuristic: bool,
    /// Show the heuristic reports of a default rule only when its code or name is selected
    /// (`lint.heuristic = false`).
    #[arg(long, overrides_with = "heuristic")]
    no_heuristic: bool,
}

impl RuleModeArgs {
    /// `lint.heuristic` from the command line; `None`: the configuration decides.
    fn heuristic(&self) -> Option<bool> {
        on_off(self.heuristic, self.no_heuristic)
    }

    /// The option that gives the same value again (`--heuristic`, `--no-heuristic`).
    fn words(&self) -> impl Iterator<Item = String> {
        self.heuristic()
            .map(|on| format!("--{}heuristic", if on { "" } else { "no-" }))
            .into_iter()
    }
}

#[derive(Debug, Args)]
struct RuleArgs {
    /// Rule code (`EFF101`) or slug (`async-blocking-call`), or `--all` to list all rules.
    rule: Option<String>,
    #[arg(long)]
    all: bool,
    /// List the rule codes heki no longer has, with their old names and the rule that has their
    /// reports now, so that old suppression comments and selections can be mapped.
    #[arg(long, conflicts_with_all = ["rule", "all"])]
    removed: bool,
    /// Print the rule's whole page: what it leaves out, its options, and its limits too. The
    /// short page says what a report states, with one example and its repair. JSON always holds
    /// the whole page.
    #[arg(long, conflicts_with_all = ["all", "removed"])]
    full: bool,
    /// `text`, or `json` with each rule's metadata and documentation.
    #[arg(long, value_enum, default_value_t = ReportFormat::Text)]
    output_format: ReportFormat,
    /// When to color the text, as `heki check --color` decides it: `auto` colors it on a
    /// terminal unless `NO_COLOR` is set (`FORCE_COLOR` or `CLICOLOR_FORCE` color it anywhere),
    /// `always`, or `never`. JSON output is never colored.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ReportFormat {
    Text,
    Json,
}

/// A rule as `heki rule --output-format json` prints it.
#[derive(serde::Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
struct RuleRecord {
    #[serde(flatten)]
    rule: &'static RuleMeta,
    /// Whether the rule runs with no configuration.
    default_enabled: bool,
    /// What a heuristic rule's reports mean and how the rule is selected; none for an exact
    /// rule.
    heuristic_note: Option<String>,
    /// Why the rule is experimental; none for a stable rule.
    experimental: Option<&'static ExperimentalFeature>,
    /// The severity the rule's exact reports have unless the configuration overrides it. In test
    /// code the reports of a default rule are warnings.
    default_severity: heki_env::Severity,
    /// The premises of the rule's exact claim (`heki_rules::premises`), empty for a rule
    /// without one.
    premises: &'static [&'static heki_rules::premises::Premise],
    /// How the rule became exact; none for a rule that is not certified.
    certification: Option<Certification>,
    /// The latest measurement of how often its reports are right about the code.
    #[schemars(with = "Option<heki_rules::precision::PublishedMeasurement>")]
    measurement: Option<Measurement>,
    /// The configuration table of the contracts the rule reports for (`call-owners`), which a
    /// baseline entry's `contracts` name; none for a rule that is no contract's.
    contract_kind: Option<&'static str>,
    /// The codes heki no longer has whose reports this rule has now, oldest first.
    replaces: Vec<RemovedRecord>,
}

/// A rule code heki no longer has, as `heki rule --removed --output-format json` lists it and
/// the `replaces` of the rule that has its reports names it.
#[derive(serde::Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
struct RemovedRecord {
    /// The code (`MUT109`). Naming it in a selection or a suppression comment is an unknown rule.
    code: &'static str,
    /// Its name, when no rule has that name now. None when the rule that has its reports kept
    /// the name.
    name: Option<&'static str>,
    /// What became of it.
    how: Fate,
    /// The code of the rule that has its reports now, or none when no rule has them.
    now: Option<&'static str>,
    /// What became of it, as `heki check` says when a configuration names it.
    note: String,
}

/// What became of a rule code heki no longer has.
#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Fate {
    /// The rule has another code now: write that code instead.
    Renamed,
    /// Its reports are the heuristic reports of another rule: write that rule's code instead.
    Folded,
    /// No rule has its reports: the code can be dropped.
    Removed,
}

impl RemovedRecord {
    fn new(r: &'static heki_rules::RemovedRule) -> Self {
        use heki_rules::Removal;
        Self {
            code: r.code,
            name: r.slug,
            how: match r.fate {
                Removal::Renamed(_) => Fate::Renamed,
                Removal::Folded(_) => Fate::Folded,
                Removal::Removed(_) => Fate::Removed,
            },
            now: r.now(),
            note: r.note(),
        }
    }
}

impl RuleRecord {
    fn new(rule: &'static RuleMeta) -> Self {
        Self {
            replaces: (heki_rules::REMOVED_RULES.iter())
                .filter(|r| r.now() == Some(rule.code))
                .map(RemovedRecord::new)
                .collect(),
            rule,
            default_enabled: rule.runs_unnamed(),
            heuristic_note: rule.heuristic_note(),
            experimental: experimental_rule(rule.code),
            default_severity: rule.default_severity(),
            premises: heki_rules::premises::of_rule(rule.code),
            certification: precision::certification(rule.code),
            measurement: precision::measurement(rule.code),
            contract_kind: heki_rules::contract_table_of_rule(rule.code),
        }
    }
}

/// The line under the `heki rule --all` table: what each word of its `Activation` column means.
const ACTIVATION_LEGEND: &str = "default: runs without a selection. opt-in: runs when a code, a name, a prefix, or `ALL` selects it; an experimental one only by its code or name. contract: runs when a declared contract selects it.";

/// When a rule runs, as `heki rule --all` lists it: the word of its activation, with
/// `, experimental` for an experimental rule.
fn activation_word(rule: &RuleMeta) -> String {
    let word = rule.activation.word();
    if experimental_rule(rule.code).is_some() {
        format!("{word}, experimental")
    } else {
        word.to_owned()
    }
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    /// Directories to summarize; a file names its project, as for `heki check`.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Write `.heki-summary-snapshot.json` at the project root (default: print it). A run over
    /// directories below the root rewrites the records of the modules it analyzes and keeps
    /// the others.
    #[arg(long)]
    write: bool,
    /// Explicit configuration file: a `pyproject.toml` (its `[tool.heki]` table) or a file
    /// with the keys at its top level, like `heki.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Target Python version (`py311`..`py315`).
    #[arg(long)]
    target_version: Option<String>,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Args)]
struct AssumptionsArgs {
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Target Python version (`py311`, `py312`, `py313`, `py314`, `py315`).
    #[arg(long)]
    target_version: Option<String>,
    /// Output machine-readable JSON.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Args)]
struct DumpRecommendFactsArgs {
    /// The project to analyze, as for `heki check`.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Print only the counts per project.
    #[arg(long)]
    totals: bool,
    #[command(flatten)]
    analysis: AnalysisArgs,
}

#[derive(Debug, Args)]
struct DumpSemanticArgs {
    /// Python source file to parse and dump semantic scopes for.
    file: PathBuf,
    #[arg(long, default_value = "py315")]
    target_version: String,
}

#[derive(Debug, Args)]
struct DumpLibraryTypesArgs {
    /// typeshed's `stubs/` directory: the rows of the namespaces heki bundles, each read from
    /// its distribution's directory beside the standard library at `../stdlib`. With
    /// `--stdlib`, a standard-library stub directory (`VERSIONS` beside the modules).
    dir: PathBuf,
    /// Read `dir` as the standard library's stubs and print their rows.
    #[arg(long)]
    stdlib: bool,
    /// Read each bundled namespace on its own, without typeshed's `stdlib/`, as heki reads a
    /// library's stubs at run time: the names it takes from the standard library and from the
    /// other bundled namespaces resolve through the skeletons heki embeds.
    #[arg(long, conflicts_with = "stdlib")]
    skeletons: bool,
}

#[derive(Debug, Args)]
struct VersionArgs {
    /// Also print this release's section of the changelog, the one the binary was built with,
    /// without a network.
    #[arg(long)]
    changelog: bool,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Args)]
struct SkillArgs {
    #[command(subcommand)]
    command: SkillCommand,
}

#[derive(Debug, Subcommand)]
enum SkillCommand {
    /// Copy the Agent Skill this heki was built with into the coding agent's skills directory.
    #[command(after_long_help = help::SKILL_INSTALL.render())]
    Install(SkillInstallArgs),
}

#[derive(Debug, Args)]
struct SkillInstallArgs {
    /// The coding agent: Claude Code reads `.claude/skills/`, Codex `.agents/skills/`.
    #[arg(long, value_enum)]
    agent: SkillAgent,
    /// `project`: under the working directory; `user`: under the home directory, for every
    /// project.
    #[arg(long, value_enum, default_value_t = SkillScope::Project)]
    scope: SkillScope,
    /// Replace the skill already installed there.
    #[arg(long)]
    overwrite: bool,
    #[command(flatten)]
    color: ColorArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SkillAgent {
    ClaudeCode,
    Codex,
}

/// How `heki init` writes the contracts `heki recommend` keeps with high confidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum InitContracts {
    Commented,
    High,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SkillScope {
    Project,
    User,
}

#[derive(Debug, Args)]
struct DumpOpenPremisesArgs {
    /// The project to analyze, as for `heki check`.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    #[command(flatten)]
    analysis: AnalysisArgs,
}

/// `heki rule`: one rule's page ([`rule_page`]), or with `--all` a table of every rule.
fn rule(args: &RuleArgs) -> Result<ExitCode> {
    let json = args.output_format == ReportFormat::Json;
    let styles = color::stdout_styles(args.color);
    if args.removed {
        if json {
            let records: Vec<_> = (heki_rules::REMOVED_RULES.iter())
                .map(RemovedRecord::new)
                .collect();
            println!("{}", serde_json::to_string_pretty(&records)?);
        } else {
            for line in styles.rows(&removed_rows()) {
                println!("{line}");
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let Some(q) = args.rule.as_deref().filter(|_| !args.all) else {
        if json {
            let records: Vec<_> = CORE_RULES.iter().map(RuleRecord::new).collect();
            println!("{}", serde_json::to_string_pretty(&records)?);
        } else {
            for line in styles.rows(&rule_rows()) {
                println!("{line}");
            }
            println!("\n{}", styles.dim(ACTIVATION_LEGEND));
        }
        return Ok(ExitCode::SUCCESS);
    };
    let Some(r) = find_rule(q) else {
        let problem = Problem::new(format!("unknown rule `{q}`")).docs(Docs::Rules);
        return Err(heki_rules::selection::unknown_rule(problem, q, false).into());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&RuleRecord::new(r))?);
    } else {
        let page = if args.full {
            rule_page::full(r)
        } else {
            rule_page::short(r)
        };
        print!("{}", styles.markdown(&page));
    }
    Ok(ExitCode::SUCCESS)
}

/// The table of `heki rule --all`: a row of column titles, then one row per rule.
fn rule_rows() -> Vec<Vec<(Cell, String)>> {
    let titles = [
        "Code",
        "Name",
        "Certainty",
        "Severity",
        "Activation",
        "Fix",
        "Summary",
    ];
    let mut rows = vec![titles.map(|t| (Cell::Heading, t.to_owned())).to_vec()];
    rows.extend(CORE_RULES.iter().map(|r| {
        let severity = r.default_severity();
        let fix = if r.auto_fix_default { "yes" } else { "no" };
        vec![
            (Cell::RuleCode, r.code.to_owned()),
            (Cell::Plain, r.slug.to_owned()),
            (Cell::Plain, r.certainty.word().to_owned()),
            (Cell::Severity(severity), severity.word().to_owned()),
            (Cell::Plain, activation_word(r)),
            (Cell::Plain, fix.to_owned()),
            (Cell::Plain, r.summary.to_owned()),
        ]
    }));
    rows
}

/// The table of `heki rule --removed`: a row of column titles, then one row per code heki no
/// longer has, oldest first.
fn removed_rows() -> Vec<Vec<(Cell, String)>> {
    let titles = ["Code", "Name", "Now", "What became of it"];
    let mut rows = vec![titles.map(|t| (Cell::Heading, t.to_owned())).to_vec()];
    rows.extend(heki_rules::REMOVED_RULES.iter().map(|r| {
        vec![
            (Cell::RuleCode, r.code.to_owned()),
            (Cell::Plain, r.slug.unwrap_or_default().to_owned()),
            (Cell::RuleCode, r.now().unwrap_or_default().to_owned()),
            (Cell::Plain, r.note()),
        ]
    }));
    rows
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Commands::Check(args) => timing::timed("check", || check::run(&args)),
        Commands::Server(args) => {
            let selectors = heki_lsp::Selectors {
                heuristic: args.modes.heuristic(),
                ..heki_lsp::Selectors::default()
            };
            Ok(if heki_lsp::run_stdio(selectors)? {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        Commands::Rule(args) => rule(&args),
        Commands::Snapshot(args) => check::run_snapshot(&args),
        Commands::Assumptions(args) => run_assumptions(args),
        Commands::Inspect(args) => inspect::run(&args),
        Commands::Recommend(args) => timing::timed("recommend", || recommend::run(&args)),
        Commands::Init(args) => timing::timed("init", || init::run(&args)),
        Commands::LibraryTypes(LibraryTypesArgs {
            command: LibraryTypesCommand::Show(args),
        }) => library_env::show(&args),
        Commands::Baseline(BaselineArgs {
            command: BaselineCommand::Upgrade(args),
        }) => check::run(&CheckArgs::upgrading(*args)),
        Commands::Baseline(BaselineArgs {
            command: BaselineCommand::Summary(args),
        }) => baseline::run(&args),
        Commands::Skill(SkillArgs {
            command: SkillCommand::Install(args),
        }) => skill::install(&args),
        Commands::Version(args) => version::run(args.changelog, args.color.color),
        Commands::Clean(args) => cache::clean(&args),
        Commands::DumpSemantic(args) => {
            let (src, parsed) = parse_file(&args.file)?;
            let ver = heki_env::PythonVersion::parse_tag(&args.target_version)
                .unwrap_or(heki_env::PythonVersion::PY315);
            let model =
                heki_semantic::analyze_module(&parsed, &src, heki_env::RuntimeProfile::from(ver));
            println!("{}", serde_json::to_string_pretty(&model)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::DumpIr(args) => {
            let (src, parsed) = parse_file(&args.file)?;
            let ver = heki_env::PythonVersion::parse_tag(&args.target_version)
                .unwrap_or(heki_env::PythonVersion::PY315);
            let profile = heki_env::RuntimeProfile::from(ver);
            let model = heki_semantic::analyze_module(&parsed, &src, profile);
            let ir = heki_ir::build_module_ir(&parsed, &src, &model, profile);
            println!("{}", serde_json::to_string_pretty(&ir)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::DumpFacts(args) => {
            let (src, parsed) = parse_file(&args.file)?;
            let ver = heki_env::PythonVersion::parse_tag(&args.target_version)
                .unwrap_or(heki_env::PythonVersion::PY315);
            let profile = heki_env::RuntimeProfile::from(ver);
            let model = heki_semantic::analyze_module(&parsed, &src, profile);
            let ir = heki_ir::build_module_ir(&parsed, &src, &model, profile);
            let kb = heki_kb::EffectiveEcosystemKb::load_builtin(&[])?;
            let input = heki_effect::ModuleInput {
                module_name: args
                    .file
                    .file_stem()
                    .map_or_else(|| "m".to_owned(), |s| s.to_string_lossy().into_owned()),
                path: args.file.clone(),
                rel_path: args.file.to_string_lossy().replace('\\', "/"),
                source: &src,
                is_package: false,
                root_package: None,
                test_module: false,
                content_hash: String::new(),
                semantic: &model,
                ir: &ir,
            };
            let facts = dump_facts::module(&input, &src, &kb);
            println!("{}", serde_json::to_string_pretty(&facts)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::DumpRecommendFacts(args) => dump_recommend_facts::run(&args),
        Commands::DumpLibraryTypes(args) => dump_library_types(&args),
        Commands::DumpOpenPremises(args) => open_premises::run(&args),
        Commands::DumpExperimental => {
            let registry = serde_json::json!({
                "policy": EXPERIMENTAL_POLICY,
                "features": EXPERIMENTAL_FEATURES,
            });
            println!("{}", serde_json::to_string_pretty(&registry)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::DumpPrecision => {
            let published = serde_json::json!({
                "certifications": precision::certifications().collect::<Vec<_>>(),
                "measurements": precision::measurements().collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&published)?);
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// The source and syntax tree of `file`, for the `dump-*` commands.
/// `heki dump-library-types`: the rows on stdout, a note per module read without rows on
/// stderr; exit code 2 when the directory cannot be read.
fn dump_library_types(args: &DumpLibraryTypesArgs) -> Result<ExitCode> {
    use heki_effect::library_types::reader;
    use std::io::Write as _;
    let read = if args.stdlib {
        reader::stdlib_rows(&args.dir)
    } else {
        let kb = heki_kb::EffectiveEcosystemKb::load_builtin(&[])?;
        let bundled: Vec<(&str, &str)> = (kb.stubs().bundled().iter())
            .map(|s| (s.namespace, s.distribution))
            .collect();
        if args.skeletons {
            Ok(reader::bundled_rows_on_skeletons(&args.dir, &bundled))
        } else {
            reader::bundled_rows(&args.dir, &bundled)
        }
    };
    let read = match read {
        Ok(read) => read,
        Err(message) => {
            eprintln!("heki: {message}");
            return Ok(ExitCode::from(2));
        }
    };
    for note in &read.notes {
        eprintln!("note: {note}");
    }
    let mut out = streams::stdout();
    for row in &read.rows {
        writeln!(out, "{row}")?;
    }
    Ok(ExitCode::SUCCESS)
}

fn parse_file(file: &Path) -> Result<(String, heki_ast::ParsedModule)> {
    let src = heki_ast::read_source(file).map_err(|e| FileError::unreadable(file, &e))?;
    let parsed =
        heki_ast::parse_module(&src).map_err(|errs| FileError::syntax(file, &src, &errs))?;
    Ok((src, parsed))
}

/// One hazard of Assumption A1, as `heki assumptions --json` lists it.
#[derive(serde::Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
struct AssumptionRecord {
    /// The file, as `heki check` prints paths.
    path: String,
    /// The line of the hazard.
    line: u32,
    /// The byte column of the hazard.
    column: u32,
    /// The qualified name of the function it is in.
    qualname: String,
    /// What the hazard is (`eval`, `exec`, `locals()`, a frame introspection, or a function too
    /// large to model).
    kind: String,
}

/// `heki assumptions`: the A1 hazards of the files `heki check` would check (the same
/// discovery, configuration, and target version), with the same exit code 2 for paths that do not
/// exist and files that cannot be read. A file that does not parse or decode is named on stderr
/// by its `invalid-syntax` report, and the hazards of the other files are listed.
fn run_assumptions(args: AssumptionsArgs) -> Result<ExitCode> {
    let project = Project::load(&ProjectOptions {
        paths: &args.paths,
        config: None,
        working_dir: None,
        target_version: args.target_version.as_deref(),
        ..ProjectOptions::default()
    })?;
    let selection = check::selection(&heki_rules::Selectors::default(), &project)?;
    let indexed = Indexed::build(project, selection, None, Facts::Check)?;
    let project = &indexed.project;
    let mut total_fns = 0usize;
    let mut all_records = Vec::new();
    let mut hook_records = Vec::new();
    for place in check::hook_places(&indexed) {
        let n = &place.note;
        let quoted = |names: &[String]| {
            let names: Vec<String> = names.iter().map(|c| format!("`{c}`")).collect();
            names.join(", ")
        };
        let tests = ", for the code of test modules";
        let kind = match (n.classes.is_empty(), n.test_classes.is_empty()) {
            (true, true) => format!(
                "`{}` bound through a value that may be any class object{}: MUT101 and MUT111 keep the reports on the writes of every class heuristic",
                n.name,
                if n.in_tests { tests } else { "" }
            ),
            (false, true) => format!(
                "`{}` bound on {} after its body: MUT101 and MUT111 report no write on instances of these classes and their subclasses",
                n.name,
                quoted(&n.classes)
            ),
            (true, false) => format!(
                "`{}` bound on {} after its body{tests}: MUT101 and MUT111 report no write on instances of these classes and their subclasses",
                n.name,
                quoted(&n.test_classes)
            ),
            (false, false) => format!(
                "`{}` bound on {} after its body, and on {}{tests}: MUT101 and MUT111 report no write on instances of these classes and their subclasses",
                n.name,
                quoted(&n.classes),
                quoted(&n.test_classes)
            ),
        };
        hook_records.push(AssumptionRecord {
            path: place.path,
            line: place.line,
            column: place.column,
            qualname: place.qualname,
            kind,
        });
    }
    for file in &project.files {
        let lines = LineIndex::from_source(&file.source);
        total_fns += file.ir.functions.len();
        for (func, hazard) in file.ir.all_a1_hazards() {
            let (line, column) = lines.line_col(hazard.span.start);
            all_records.push(AssumptionRecord {
                path: check::shown_text(&file.path),
                line,
                column,
                qualname: func.qualname.clone(),
                kind: hazard.kind.clone(),
            });
        }
    }
    all_records.sort_by(|a, b| {
        (&a.path, a.line, a.column, &a.kind).cmp(&(&b.path, b.line, b.column, &b.kind))
    });

    if args.json {
        let records: Vec<_> = all_records.iter().chain(&hook_records).collect();
        println!("{}", serde_json::to_string_pretty(&records)?);
    } else {
        print_assumptions(&args, project, total_fns, &all_records, &hook_records);
    }
    check::finish(
        OutputFormat::Full,
        &failure::of_unanalyzed(&project.errors),
        ExitCode::SUCCESS,
    )
}

/// The text output of `heki assumptions`: one aligned row per hazard, then one per attribute
/// hook bound after a class body, on stdout (where, what, in which function), then the summary
/// on stderr after a blank line: a count line and what was checked.
fn print_assumptions(
    args: &AssumptionsArgs,
    project: &Project,
    functions: usize,
    records: &[AssumptionRecord],
    hooks: &[AssumptionRecord],
) {
    let styles = color::stdout_styles(args.color.color);
    let labeled = (records.iter().map(|r| (r, r.kind.clone())))
        .chain((hooks.iter()).map(|r| (r, format!("attribute hook: {}", r.kind))));
    let rows: Vec<Vec<(Cell, String)>> = labeled
        .map(|(r, what)| {
            vec![
                (
                    Cell::Location,
                    format!("{}:{}:{}", r.path, r.line, r.column),
                ),
                (Cell::Plain, what),
                (Cell::Dim, format!("in {}", r.qualname)),
            ]
        })
        .collect();
    for line in styles.rows(&rows) {
        println!("{line}");
    }
    let notes = color::stderr_styles(args.color.color);
    let files = project.files.len() + project.errors.len();
    let count = if records.is_empty() && hooks.is_empty() {
        format!("No A1 hazards ({files} file(s)).")
    } else {
        let with = (records.iter().chain(hooks).map(|r| &r.path))
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let hooks = match hooks.len() {
            0 => String::new(),
            n => format!(" and {n} attribute hook(s)"),
        };
        format!(
            "Found {} A1 hazard(s){hooks} in {with} file(s).",
            records.len()
        )
    };
    color::print_part([notes.heading(count).to_string()]);
    let unread = match project.errors.len() {
        0 => String::new(),
        n => format!(", {n} could not be read or parsed"),
    };
    color::print_part([notes
        .dim(format_args!(
            "Checked {files} file(s) and {functions} function(s){unread}."
        ))
        .to_string()]);
}

/// The command line. Without `--output-format` and `HEKI_OUTPUT_FORMAT`, `heki check` writes
/// GitHub Actions annotations in GitHub Actions, as basedpyright does: its job logs show them, and
/// the pull request shows them at the lines they are about.
fn parse_cli() -> Result<Cli, clap::Error> {
    let matches = Cli::command().try_get_matches()?;
    let mut cli = Cli::from_arg_matches(&matches)?;
    if let Commands::Check(args) = &mut cli.command
        && let Some((_, check)) = matches.subcommand()
        && check.value_source("output_format") == Some(ValueSource::DefaultValue)
        && std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true")
    {
        args.output_format = OutputFormat::Github;
    }
    Ok(cli)
}

/// The memory gate's allocator (`count-alloc`): it counts the bytes heki asks for, which do not
/// depend on the system allocator's caching or on the machine's memory pressure.
#[cfg(feature = "count-alloc")]
#[global_allocator]
static ALLOC: cap::Cap<std::alloc::System> = cap::Cap::new(std::alloc::System, usize::MAX);

/// The allocator of a release: jemalloc where it builds, mimalloc on Windows. The analysis allocates many
/// small, short-lived values from every thread of the pool, which both serve faster than the system allocators
/// (`heki check` takes a fifth less time on Linux and a tenth less on macOS).
/// A counting build keeps its own allocator. The jemalloc options
/// of `.cargo/config.toml` bound what its per-thread arenas keep.
#[cfg(all(
    not(feature = "count-alloc"),
    not(target_os = "windows"),
    not(target_os = "openbsd"),
    not(target_os = "aix"),
    not(target_os = "android"),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "powerpc64",
        target_arch = "riscv64"
    )
))]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(all(not(feature = "count-alloc"), target_os = "windows"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    streams::end(run_cli())
}

fn run_cli() -> ExitCode {
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(answer) => return streams::print_answer(&answer),
    };
    let failures = failure::Failures::of(&cli.command);
    let analyzes_source = stack::analyzes_source(&cli.command);
    let code = match stack::run(analyzes_source, move || run(cli)) {
        Ok(code) => code,
        Err(err) => {
            failures.fail(&err);
            ExitCode::from(2)
        }
    };
    #[cfg(feature = "count-alloc")]
    eprintln!(
        "heki heap: peak {} bytes, total {} bytes",
        ALLOC.max_allocated(),
        ALLOC.total_allocated()
    );
    code
}

#[cfg(test)]
mod tests {
    use super::{Cli, activation_word};
    use clap::CommandFactory;
    use heki_rules::experimental::{EXPERIMENTAL_FEATURES, ExperimentalKind};
    use heki_rules::{Activation, CORE_RULES, RuleMeta, find_rule};
    use std::collections::BTreeSet;

    type Target = (ExperimentalKind, String);

    /// Every key of `value` with its tables (`lint.select`); a list of tables has no default
    /// entry to take keys from.
    fn config_keys(value: &serde_json::Value, prefix: &str, out: &mut BTreeSet<Target>) {
        for (key, inner) in value.as_object().into_iter().flatten() {
            let path = format!("{prefix}{key}");
            config_keys(inner, &format!("{path}."), out);
            out.insert((ExperimentalKind::ConfigKey, path));
        }
    }

    /// What an entry can name: the rule codes, `heki <command>`, `heki <command> --<option>`,
    /// and the configuration keys. Output fields are not listed yet: an entry of that kind fails until
    /// they are.
    fn existing_targets() -> BTreeSet<Target> {
        let mut out: BTreeSet<Target> = CORE_RULES
            .iter()
            .map(|r| (ExperimentalKind::Rule, r.code.to_owned()))
            .collect();
        for command in Cli::command().get_subcommands() {
            let name = format!("heki {}", command.get_name());
            out.insert((ExperimentalKind::Command, name));
            for long in command.get_arguments().filter_map(|a| a.get_long()) {
                let option = format!("heki {} --{long}", command.get_name());
                out.insert((ExperimentalKind::CliOption, option));
            }
        }
        let config = serde_json::to_value(heki_env::HekiConfig::default()).unwrap();
        config_keys(&config, "", &mut out);
        out
    }

    #[test]
    fn experimental_entries_name_existing_rules_options_and_keys() {
        let existing = existing_targets();
        for key in ["lint.relax-async-in-tests", "write-owners"] {
            assert!(
                existing.contains(&(ExperimentalKind::ConfigKey, key.to_owned())),
                "{key}"
            );
        }
        // A behavior is described in words: there is no name to look up.
        for f in EXPERIMENTAL_FEATURES
            .iter()
            .filter(|f| f.kind != ExperimentalKind::Behavior)
        {
            assert!(
                existing.contains(&(f.kind, f.target.to_owned())),
                "{}: no {:?} `{}`",
                f.id,
                f.kind,
                f.target
            );
        }
    }

    #[test]
    fn the_rule_listing_says_when_each_rule_runs_with_no_configuration() {
        let rule = |code, activation| RuleMeta {
            activation,
            ..*find_rule(code).unwrap()
        };
        // `EFF102` is stable and `MUT111` experimental.
        for (code, activation, word) in [
            ("EFF102", Activation::Default, "default"),
            ("EFF102", Activation::OptIn, "opt-in"),
            ("EFF102", Activation::Contract, "contract"),
            ("MUT111", Activation::OptIn, "opt-in, experimental"),
        ] {
            assert_eq!(activation_word(&rule(code, activation)), word);
        }
    }
}
