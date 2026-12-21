//! `heki check`: discover -> parse / IR (parallel) -> effect summaries -> rules -> inline
//! suppressions -> fixes -> Ratchet baseline -> output. Exit codes: 0 nothing that fails the run,
//! 1 a report at the `fail-on` severity (an error by default; with a baseline, only regressions
//! are reported), a baseline update refused, or pending `--diff` changes, 2 configuration / I/O /
//! unknown rule errors.

use crate::cache::{BaselineInput, Cache, Captured, Command, Findings, Key};
use crate::color::{print_part, stderr_styles, stdout_styles};
use crate::failure;
use crate::progress::{Spinner, counted};
use crate::{AnalysisArgs, CheckArgs, OutputFormat, SnapshotArgs};
use anyhow::{Result, bail};
use heki_ast::LineIndex;
use heki_diagnostics::{
    BaselineKey, BaselineUpgrade, BaselineVersion, Cell, Certainty, CountUnit, Diagnostic,
    EntryContract, Groups, KeyCounts, NoticeKind, RatchetBaseline, RatchetComparison, Regression,
    Release, RunNotice, StaleEntry, Stylesheet, Tally, TextEdit, UpgradeCause, baseline_contracts,
    baseline_counts, fix_python_source, github_escape, path_bytes, path_text, render, unified_diff,
};
use heki_effect::ProjectIndex;
use heki_env::problem::INVALID_SYNTAX;
use heki_env::{
    Docs, HekiConfig, LintConfig, Problem, Reasons, Setting, Severity, UnmatchedEntries,
};
use heki_rules::project::{
    CommandPaths, Facts, FileError, Hidden, IndexFacts, Indexed, LeftOutImport, ParsedModule,
    Project, ProjectEnv, ProjectOptions, ProjectSources, RulesRun, RunScope, canonical,
    canonical_allowing_missing, imports_left_out, loaded_left_out, paths_leave_out, rel_posix,
};
use heki_rules::{
    ProjectLayout, RuleSelection, SNAPSHOT_FILE, SNAPSHOT_RULES, Selectors, SummarySnapshot,
    find_rule, fixes_unconditionally, fold_root_causes, recommend,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The selection options of the command line.
pub(crate) fn selectors(args: &AnalysisArgs) -> Selectors {
    Selectors {
        select: args.select.clone(),
        extend_select: args.extend_select.clone(),
        ignore: args.ignore.clone(),
        heuristic: args.modes.heuristic(),
    }
}

/// Rule selection of a run (the command line's `selectors` over the config).
pub(crate) fn selection<T, C>(
    selectors: &Selectors,
    project: &Project<T, C>,
) -> Result<RuleSelection> {
    Ok(RuleSelection::resolve(&project.env.cfg.lint, selectors)?)
}

/// `--fail-on` over `lint.fail-on`: the least severity whose reports make the run fail.
pub(crate) fn fail_on(args: &CheckArgs, lint: &LintConfig) -> Severity {
    args.fail_on
        .map_or_else(|| lint.fail_on_severity(), Severity::from)
}

/// `--unmatched-paths` over `lint.unmatched-paths`: what a run does with a path it is given to
/// report on that names no analyzed file ([`Touched::of_run`]).
pub(crate) fn unmatched_paths(args: &CheckArgs, lint: &LintConfig) -> Severity {
    args.unmatched_paths
        .map_or_else(|| lint.unmatched_paths_severity(), Severity::from)
}

/// Whether one of the reports `diags` makes the run fail (exit code 1) at `fail_on`
/// ([`Diagnostic::fails_run`]).
pub(crate) fn any_failing(diags: &[Diagnostic], fail_on: Severity) -> bool {
    diags.iter().any(|d| d.fails_run(fail_on))
}

/// The summary snapshot `MUT103` and `IMP107` compare with: the file `--snapshot` names, which
/// must load and needs one of them enabled, else the saved one at the project root when one of
/// them is enabled (`None` if missing, with a warning when `MUT103` is enabled).
fn snapshot_for(
    selection: &RuleSelection,
    root: &Path,
    explicit: Option<&Path>,
    format: OutputFormat,
) -> Result<Option<SummarySnapshot>> {
    let enabled = SNAPSHOT_RULES.iter().any(|code| selection.is_enabled(code));
    if let Some(path) = explicit {
        if !enabled {
            bail!(
                "`--snapshot {}` is given but neither `MUT103` nor `IMP107` is enabled; select one with `--select`",
                path.display()
            );
        }
        return Ok(Some(loaded_snapshot(path, selection, format)?));
    }
    if !enabled {
        return Ok(None);
    }
    let path = root.join(SNAPSHOT_FILE);
    if path.exists() {
        return Ok(Some(loaded_snapshot(&path, selection, format)?));
    }
    if selection.is_enabled("MUT103") {
        log!(
            format,
            "warning: `MUT103` is enabled but `{}` does not exist; run `heki snapshot --write` first",
            path.display()
        );
    }
    Ok(None)
}

/// The summary snapshot at `path`, with a warning when another version of heki wrote it, and
/// when `MUT103` is enabled in `selection` and the file holds no effect summaries.
fn loaded_snapshot(
    path: &Path,
    selection: &RuleSelection,
    format: OutputFormat,
) -> Result<SummarySnapshot> {
    let snapshot = SummarySnapshot::load(path)?;
    if snapshot.functions.is_none() && selection.is_enabled("MUT103") {
        log!(
            format,
            "warning: `MUT103` is enabled but the summary snapshot `{}` holds no effect summaries: `MUT103` was not enabled where it was written; enable it in the configuration and run `heki snapshot --write`",
            path.display()
        );
    }
    if snapshot.heki != heki_env::VERSION {
        log!(
            format,
            "warning: heki {} wrote the summary snapshot `{}`, and this is heki {}: a report may come from how the two versions read the code; `heki snapshot --write` writes it again",
            snapshot.heki,
            path.display(),
            heki_env::VERSION
        );
    }
    Ok(snapshot)
}

/// The project at `paths` (with `overrides` in place of files' text), with the rule selection of
/// `selectors` and the summary snapshot `heki check` compares with for `analysis`. `format` is the
/// output format the run's warnings follow.
pub(crate) fn load(
    paths: &[PathBuf],
    analysis: &AnalysisArgs,
    selectors: &Selectors,
    format: OutputFormat,
    overrides: Option<&FxHashMap<PathBuf, String>>,
) -> Result<(Project, RuleSelection, Option<SummarySnapshot>)> {
    let (sources, selection, snapshot) = read(paths, analysis, selectors, format, overrides)?;
    Ok((sources.parse()?, selection, snapshot))
}

/// [`load`] before the files are parsed: what a cache key is made of.
pub(crate) fn read(
    paths: &[PathBuf],
    analysis: &AnalysisArgs,
    selectors: &Selectors,
    format: OutputFormat,
    overrides: Option<&FxHashMap<PathBuf, String>>,
) -> Result<(ProjectSources, RuleSelection, Option<SummarySnapshot>)> {
    let mut project = Project::read(&ProjectOptions {
        paths,
        config: analysis.config.as_deref(),
        working_dir: None,
        target_version: analysis.target_version.as_deref(),
        overrides,
        python: analysis.environment.choices(),
        ..ProjectOptions::default()
    })?;
    warn_missing_source_roots(&project.env.cfg, &project.env.root, format);
    crate::library_env::warn(&project.env, format);
    let selection = selection(selectors, &project)?;
    warn_each(format, selection.warnings());
    warn_each(
        format,
        heki_rules::unselected_unresolved_warnings(&project.env.cfg, &selection),
    );
    let snapshot = snapshot_for(
        &selection,
        &project.env.root,
        analysis.snapshot.as_deref(),
        format,
    )?;
    project.note_data_directories(&selection, snapshot.as_ref());
    Ok((project, selection, snapshot))
}

/// A warning for each `src` entry that names no path under `root`: module names are taken
/// below the source roots, so a misspelled entry silently drops the links between files.
fn warn_missing_source_roots(cfg: &HekiConfig, root: &Path, format: OutputFormat) {
    for (entry, place) in cfg.src.iter().flatten().zip(&cfg.src_places) {
        if !entry.is_empty() && !root.join(entry).exists() {
            log!(
                format,
                "warning: `src` entry `{entry}` (from {}:{}) names no path under the project root",
                place.file,
                place.line
            );
        }
    }
}

/// [`load`] with the index `heki check` builds for `analysis`, with `facts`.
pub(crate) fn load_and_index(
    paths: &[PathBuf],
    analysis: &AnalysisArgs,
    selectors: &Selectors,
    format: OutputFormat,
    overrides: Option<&FxHashMap<PathBuf, String>>,
    facts: Facts,
) -> Result<Indexed> {
    let (project, selection, snapshot) = load(paths, analysis, selectors, format, overrides)?;
    Ok(Indexed::build(project, selection, snapshot, facts)?)
}

/// One analysis pass: the project, and what its analysis found.
struct Analyzed {
    project: ProjectSources<()>,
    /// Dropped between fix passes and left to the operating system when the final report exits.
    analysis: Option<(ProjectIndex, Vec<ParsedModule>)>,
    found: Findings,
    /// The reports inline suppressions and exempting decorators hid, when `--report-suppressed`
    /// is given.
    hidden: Vec<Hidden>,
    selection: RuleSelection,
    /// Whether the run compared with a summary snapshot.
    snapshot: bool,
    /// The files of `--touched`, when it is given.
    touched: Option<Touched>,
    /// Whether the run analyzed every Python file of the project ([`analyzes_whole_project`]).
    whole_project: bool,
}

impl Analyzed {
    fn rules_run(&self) -> RulesRun<'_> {
        RulesRun {
            selection: &self.selection,
            snapshot: self.snapshot,
            lint: &self.project.env.cfg.lint,
        }
    }
}

/// What one pass reads before its analysis: the project's files, the rules it runs, and the
/// summary snapshot it compares with.
struct Read {
    sources: ProjectSources,
    selection: RuleSelection,
    snapshot: Option<SummarySnapshot>,
    /// Whether the files are read from disk, not with the text a fix pass of `--fix` / `--diff`
    /// gives them: only such a pass is reported.
    on_disk: bool,
}

/// [`Read`] for one pass. `overrides` holds the text a fix pass gives files.
fn read_pass(
    args: &CheckArgs,
    paths: &CommandPaths,
    overrides: Option<&FxHashMap<PathBuf, String>>,
) -> Result<Read> {
    let reading = heki_ir::walk::phase("read");
    let (sources, selection, snapshot) = read(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        args.output_format,
        overrides,
    )?;
    drop(reading);
    Ok(Read {
        sources,
        selection,
        snapshot,
        on_disk: overrides.is_none(),
    })
}

/// [`Analyzed`] for the pass that read `read`, comparing with `baseline`. A disk result with no
/// applicable fixes also answers the first fix pass. A preview may read that result. Only a
/// check of the files on disk, outside a preview, writes a pack.
fn analyze(
    args: &CheckArgs,
    paths: &CommandPaths,
    read: Read,
    baseline: &RunBaseline,
) -> Result<Analyzed> {
    let Read {
        mut sources,
        selection,
        snapshot,
        on_disk: reported,
    } = read;
    let whole_project = analyzes_whole_project(&sources)?;
    let judges_unmatched =
        reported && heki_rules::judges_unmatched(&sources.env.cfg, whole_project);
    // The runs that write what their analysis did keep no cache.
    let cached_run = reported && args.report_suppressed.is_none() && args.walk_steps.is_none();
    let cache = (cached_run
        .then(|| Cache::of(&args.cache, &sources.env))
        .flatten())
    .map(|cache| {
        let command = Command::Check {
            judges_unmatched,
            whole_project,
        };
        let selectors = selectors(&args.analysis);
        let key = Key::of(
            &sources,
            &selection,
            snapshot.as_ref(),
            baseline.input(),
            &command,
            &args.analysis,
            &selectors,
        );
        (cache, key)
    });
    let snapshot_used = snapshot.is_some();
    if let Some(pack) = cache
        .as_ref()
        .and_then(|(cache, key)| cache.read::<Findings>(key))
        && (!(args.fix || args.diff)
            || !pack
                .result()
                .diags
                .iter()
                .any(|d| applicable(d, args, &selection)))
    {
        crate::cache::restore::trace(|| "hit".to_owned());
        let found = pack.restore(&mut sources);
        let touched = Touched::of_run(args, paths, &sources)?;
        return Ok(Analyzed {
            project: sources.without_catalogs(),
            analysis: None,
            found,
            hidden: Vec::new(),
            selection,
            snapshot: snapshot_used,
            touched,
            whole_project,
        });
    }
    // A run that leaves files out reads the by-name imports of the import facts: the modules
    // they load may be among the files left out ([`note_imports_left_out`]).
    let facts = if whole_project {
        Facts::Check
    } else {
        Facts::Imports
    };
    // A run of the same settings that kept its analysis: what changed since is analyzed again
    // from it. `--fix` and `--diff` passes analyze the project.
    if let Some((cache, key)) = &cache {
        let cause = if args.fix || args.diff {
            "fixes are asked for".to_owned()
        } else {
            let run = crate::cache::restore::WarmRun {
                cache,
                key,
                selection: &selection,
                snapshot: snapshot.as_ref(),
                facts,
                judges_unmatched,
                format: args.output_format,
            };
            let warming = heki_ir::walk::phase("warm");
            let warm = crate::cache::restore::warm(&run, &mut sources);
            drop(warming);
            match warm {
                Ok(found) => {
                    let touched = Touched::of_run(args, paths, &sources)?;
                    return Ok(Analyzed {
                        project: sources.without_catalogs(),
                        analysis: None,
                        found,
                        hidden: Vec::new(),
                        selection,
                        snapshot: snapshot_used,
                        touched,
                        whole_project,
                    });
                }
                Err(cause) => cause,
            }
        };
        crate::cache::restore::trace(|| format!("cold ({cause})"));
    }
    let spinner = Spinner::start(format!(
        "Analyzing {}",
        counted(sources.files.len(), "file")
    ));
    let parsing = heki_ir::walk::phase("parse");
    let project = sources.parse()?;
    drop(parsing);
    let touched = Touched::of_run(args, paths, &project)?;
    // A run that writes its cache builds the index as the language server's engine loads one,
    // and keeps what it holds for a later run to take.
    let writes = cache.is_some() && !args.diff;
    let indexed = if writes {
        Indexed::build_kept(project, selection, snapshot, facts)?
    } else {
        Indexed::build(project, selection, snapshot, facts)?
    };
    let rules = heki_ir::walk::phase("rules");
    // A run that keeps its analysis writes the entries of its files while the rules run: they
    // hold the analysis alone, and what the checks found goes into the state after them.
    let keeps = cache.as_ref().filter(|_| writes);
    let mut entries = None;
    let judged = rayon::in_place_scope(|scope| {
        if let Some((cache, key)) = keeps {
            scope.spawn(|_| entries = cache.write_entries(&indexed, key));
        }
        find(args, &indexed, judges_unmatched)
    });
    let (found, hidden) = judged?;
    drop(rules);
    drop(spinner);
    if let Some((cache, key)) = keeps {
        let capturing = heki_ir::walk::phase("capture");
        let captured = entries.and_then(|entries| Captured::of(&indexed, &found, entries));
        drop(capturing);
        let _writing = heki_ir::walk::phase("write");
        cache.write(
            key,
            &indexed.project.errors,
            crate::cache::library_reads(indexed.project.env.kb.environment.as_deref()),
            (&found, captured),
            args.output_format,
        );
    }
    let Indexed {
        project,
        index,
        selection,
        kept,
        ..
    } = indexed;
    // The process ends after the report: freeing what the run kept for the cache one allocation
    // at a time would only cost time, as freeing the analysis would.
    std::mem::forget(kept);
    let (project, parsed) = project.into_sources();
    Ok(Analyzed {
        project,
        analysis: Some((index, parsed)),
        found,
        hidden,
        selection,
        snapshot: snapshot_used,
        touched,
        whole_project,
    })
}

/// What the analysis of `indexed` found, and the reports inline suppressions and exempting
/// decorators hid when `--report-suppressed` asks for them.
fn find(
    args: &CheckArgs,
    indexed: &Indexed,
    judges_unmatched: bool,
) -> Result<(Findings, Vec<Hidden>)> {
    let env = &indexed.project.env;
    let (diags, withheld, hidden) = if args.report_suppressed.is_some() {
        let found = indexed.diagnose_recording_hidden()?;
        (found.diags, found.withheld, found.hidden)
    } else {
        let (diags, withheld) = indexed.diagnose()?;
        (diags, withheld, Vec::new())
    };
    let unmatched_entries = (judges_unmatched)
        .then(|| {
            let (index, decls) = (&indexed.index, &indexed.decls);
            heki_rules::unmatched_entries(env, index, decls, &indexed.selection)
        })
        .transpose()?;
    let unused_allowances = (indexed.allowance_uses.as_ref()).map(|uses| uses.unused(&env.cfg));
    let unjudged_importers =
        heki_rules::unjudged_importers(env, &indexed.index, &indexed.decls, &indexed.selection)?;
    let imports = indexed.project.import_candidates(&indexed.index);
    let hook_notes = attr_hook_notes(indexed);
    let found = Findings {
        hook_notes,
        imports,
        diags,
        withheld,
        unused_allowances,
        unmatched_entries,
        unjudged_importers,
        functions: (indexed.project.files.iter())
            .map(|f| f.analysis.ir.functions.len())
            .sum(),
    };
    Ok((found, hidden))
}

/// Whether `--fix` / `--diff` applies this diagnostic's fix, which a report carries only when
/// the rewrite is proven safe: the fixes of `safe` rules (`OPT101` / `OPT102`, and the
/// `size-dependent` opt-in rules, which run only when selected) and of reports on suppression
/// comments always, and unsafe ones (`MUT118`) with `--unsafe-fixes`. `lint.unfixable` keeps
/// the rules it names out.
fn applicable(d: &Diagnostic, args: &CheckArgs, selection: &RuleSelection) -> bool {
    let rule = find_rule(&d.rule_code);
    d.fix.is_some()
        && !selection.is_unfixable(&d.rule_code)
        && (fixes_unconditionally(d)
            || rule.is_some_and(|r| r.size_dependent_fix)
            || rule.is_some_and(|r| r.unsafe_fix) && args.unsafe_fixes)
}

/// The error of the removed `--include-size-dependent`.
fn removed_include_size_dependent() -> Problem {
    Problem::new("`--include-size-dependent` was removed in 0.25.0")
        .help("select the rule (for example `--extend-select OPT110`) and `--fix` applies its proven rewrites, unless `lint.unfixable` lists it")
        .docs(Docs::Fixes)
}

/// Fix passes before `--fix` / `--diff` stop (each pass re-proves every candidate on the text
/// the previous pass produced; a pass that applies nothing ends the loop).
const MAX_FIX_PASSES: usize = 10;

/// One file changed by `--fix` / `--diff`.
struct FixedFile {
    path: PathBuf,
    original: String,
    fixed: String,
    /// The fixes applied to it.
    fixes: usize,
}

/// How `heki check` prints the path of a checked file, in every output format, in `--diff`
/// headers, and in its errors (as Ruff does): relative to the working directory when it is
/// inside it (also through a symbolic link), otherwise as given.
pub(crate) fn shown_path(p: &Path) -> PathBuf {
    shown_path_from(p, &std::env::current_dir().unwrap_or_default())
}

/// [`shown_path`] relative to `base`: the working directory for most output, the checkout root
/// for the CI formats ([`output_base`]). A path outside `base` is printed absolute.
pub(crate) fn shown_path_from(p: &Path, base: &Path) -> PathBuf {
    let in_cwd = base == std::env::current_dir().unwrap_or_default();
    if p.is_relative() && in_cwd {
        return p.to_path_buf();
    }
    let abs = if p.is_relative() {
        against_cwd(p)
    } else {
        p.to_path_buf()
    };
    abs.strip_prefix(base)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let abs = canonical_allowing_missing(&abs).ok()?;
            let rel = abs.strip_prefix(canonical(base).ok()?).ok()?;
            Some(rel.to_path_buf())
        })
        .unwrap_or(abs)
}

/// A relative path made absolute against the working directory.
fn against_cwd(p: &Path) -> PathBuf {
    std::env::current_dir().unwrap_or_default().join(p)
}

/// The directory the paths of `format` are relative to. GitHub resolves the `file=` of an
/// annotation and the uri of a SARIF location from the root of the checkout, not from the
/// directory the run started in: `GITHUB_WORKSPACE` when set, else the top of the Git working
/// tree, else the working directory. The other formats print working-directory paths.
pub(crate) fn output_base(format: OutputFormat) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_default();
    if !matches!(format, OutputFormat::Github | OutputFormat::Sarif) {
        return cwd;
    }
    match std::env::var_os("GITHUB_WORKSPACE").filter(|w| !w.is_empty()) {
        Some(workspace) => PathBuf::from(workspace),
        None => heki_rules::project::working_tree_top_of(&cwd).unwrap_or(cwd),
    }
}

/// [`shown_path`] as reports write it.
pub(crate) fn shown_text(p: &Path) -> String {
    path_text(&shown_path(p))
}

/// [`shown_path`] as the bytes of the name, for a patch header.
pub(crate) fn shown_bytes(p: &Path) -> Vec<u8> {
    path_bytes(&shown_path(p))
}

/// [`shown_text`] of a directory: `.` for the working directory itself.
pub(crate) fn shown_dir(p: &Path) -> String {
    match shown_text(p) {
        shown if shown.is_empty() => ".".to_owned(),
        shown => shown,
    }
}

/// File errors as `heki check` prints them: with the paths it prints ([`shown_text`]).
pub(crate) fn shown_errors<'a>(errors: impl IntoIterator<Item = &'a FileError>) -> Vec<String> {
    errors
        .into_iter()
        .map(|e| e.report(&shown_text(&e.path)))
        .collect()
}

/// File errors as the notices of the run ([`RunNotice`]), with the paths `heki check` prints.
pub(crate) fn shown_failures<'a>(
    errors: impl IntoIterator<Item = &'a FileError>,
    base: &Path,
) -> Vec<RunNotice> {
    errors
        .into_iter()
        .map(|e| RunNotice {
            kind: NoticeKind::Execution,
            level: Severity::Error,
            path: Some(shown_path_from(&e.path, base)),
            position: e.position,
            message: e.message.clone(),
        })
        .collect()
}

/// The notices of a run besides its file errors: the configuration and baseline entries its
/// settings judge, and a refused baseline update. Each is written to stderr as it is found, in
/// every format; GitHub and SARIF output carry them too, and an `error` among them fails the run.
pub(crate) struct Notices {
    format: OutputFormat,
    /// The directory the notices' paths are relative to ([`output_base`]).
    base: PathBuf,
    pub(crate) found: Vec<RunNotice>,
}

impl Notices {
    pub(crate) fn new(format: OutputFormat) -> Self {
        Self {
            format,
            base: output_base(format),
            found: Vec::new(),
        }
    }

    /// A notice of an entry `setting` judges, at the entry's `place` (relative to `root`).
    fn entry(
        &mut self,
        setting: &'static str,
        level: Severity,
        place: Option<(&Path, &str, u32)>,
        message: String,
    ) {
        self.at(NoticeKind::Configuration(setting), level, place, message);
    }

    /// A notice at `place` in the configuration (relative to `root`).
    fn at(
        &mut self,
        kind: NoticeKind,
        level: Severity,
        place: Option<(&Path, &str, u32)>,
        message: String,
    ) {
        let notice = RunNotice {
            kind,
            level,
            path: place.map(|(root, file, _)| shown_path_from(&root.join(file), &self.base)),
            position: place.map(|(_, _, line)| (line, 1)),
            message,
        };
        log_line(self.format, &notice.line());
        self.found.push(notice);
    }

    /// A notice of a baseline entry `setting` judges, in the baseline file at `path`.
    fn baseline_entry(&mut self, setting: &'static str, path: &Path, message: String) {
        let notice = RunNotice {
            kind: NoticeKind::Configuration(setting),
            level: Severity::Error,
            path: Some(shown_path_from(path, &self.base)),
            position: None,
            message,
        };
        log_line(self.format, &notice.line());
        self.found.push(notice);
    }

    /// Whether one of them fails the run.
    pub(crate) fn fail(&self) -> bool {
        self.found.iter().any(RunNotice::fails)
    }
}

/// The files `--touched` names, and the files PATHS name in a project ([`CommandPaths`]), among
/// the files the run analyzed. A run with them shows and fails on only the reports that touch
/// one of them (in the file, or with a hop of the call chain, `related`, in it), and rewrites
/// only them. The analysis still covers the whole of what it analyzes, since a report in a file
/// the change left alone can come from a callee it changed. That is all such a run can promise:
/// whether a change added a report elsewhere (through a re-export, or an annotation another
/// module relied on) cannot be told from one state of the code. So with a baseline, which
/// compares every report, it shows every regression, and without one it counts the failing
/// reports it does not show ([`Touched::failing_not_shown`]).
pub(crate) struct Touched {
    /// Keyed like [`heki_rules::project::ProjectFile::path`], as reports name files.
    files: FxHashSet<PathBuf>,
    /// A named path is a file whose change can move any report ([`project_wide_files`]): the
    /// run shows every report, and still rewrites only `files`.
    every_report: bool,
    /// The baseline paths of `files`.
    baseline_paths: FxHashSet<String>,
    /// The paths `--touched` gives that name no analyzed file.
    unknown: Vec<PathBuf>,
    /// The files PATHS give that are not analyzed.
    unknown_files: Vec<PathBuf>,
}

impl Touched {
    /// The files `touched` (`--touched`) and `files` (of PATHS) name in `project`, or `None`
    /// when both are empty; `wide` are the files whose change can move any report. Paths are
    /// compared as the file system resolves them, so `./a.py`, an absolute path, and a link name
    /// the same file.
    pub(crate) fn of<T, C>(
        touched: &[PathBuf],
        files: &[PathBuf],
        project: &Project<T, C>,
        wide: &[PathBuf],
    ) -> Option<Self> {
        if touched.is_empty() && files.is_empty() {
            return None;
        }
        let wanted: FxHashSet<PathBuf> = touched
            .iter()
            .chain(files)
            .filter_map(|p| canonical(p).ok())
            .collect();
        let root = &project.env.root;
        // A file that could not be parsed is touched too: its error is the report.
        let analyzed = project
            .files
            .iter()
            .map(|f| (&f.path, f.rel.clone()))
            .chain(
                project
                    .errors
                    .iter()
                    .map(|e| (&e.path, rel_posix(&e.path, root))),
            );
        // The ignore files decide which files are analyzed, at any directory level.
        let ignore_file = |p: &PathBuf| {
            let name = p.file_name().and_then(|n| n.to_str());
            name.is_some_and(|n| heki_rules::project::IGNORE_FILES.contains(&n))
                && p.starts_with(canonical(root).unwrap_or_else(|_| root.clone()))
        };
        let mut found: FxHashSet<PathBuf> = (wide.iter())
            .filter_map(|p| canonical(p).ok())
            .chain(wanted.iter().filter(|p| ignore_file(p)).cloned())
            .filter(|p| wanted.contains(p))
            .collect();
        let every_report = !found.is_empty();
        let (mut analyzed_files, mut baseline_paths) = (FxHashSet::default(), FxHashSet::default());
        for (path, rel) in analyzed {
            let Some(resolved) = canonical(path).ok().filter(|p| wanted.contains(p)) else {
                continue;
            };
            found.insert(resolved);
            analyzed_files.insert(path.clone());
            baseline_paths.insert(rel);
        }
        let not_found = |given: &[PathBuf]| -> Vec<PathBuf> {
            given
                .iter()
                .filter(|p| canonical(p).map_or(true, |p| !found.contains(&p)))
                .cloned()
                .collect()
        };
        // A TOML file that is no configuration file changes no report: the pre-commit hook
        // passes every staged one, since a file `include` lists may have any name.
        let other_toml = |p: &PathBuf| p.is_file() && p.extension().is_some_and(|e| e == "toml");
        Some(Self {
            unknown: (not_found(touched).into_iter())
                .filter(|p| !other_toml(p))
                .collect(),
            unknown_files: not_found(files),
            files: analyzed_files,
            every_report,
            baseline_paths,
        })
    }

    /// The files a `heki check` run with `args` over `paths` reports on in `project`. A given path
    /// that names no analyzed file, and a given directory below which no file is analyzed, stop the
    /// run when [`unmatched_paths`] is an error, before it prints a report, a diff, or a prompt, or rewrites a file: a gate given a wrong path would
    /// pass on nothing. Otherwise [`Self::warn`] names it.
    pub(crate) fn of_run<T, C>(
        args: &CheckArgs,
        paths: &CommandPaths,
        project: &Project<T, C>,
    ) -> Result<Option<Self>> {
        let wide = project_wide_files(&args.analysis, &project.env);
        let touched = Self::of(&args.touched, &paths.files, project, &wide);
        let lint = &project.env.cfg.lint;
        let mut unmatched = touched.as_ref().map(Self::unmatched).unwrap_or_default();
        let empty = Self::empty_directories(&args.paths, project);
        if unmatched_paths(args, lint) == Severity::Warning {
            // The paths of `touched` are named by [`Self::warn`]; these are named here.
            if let Some(sentence) = &empty {
                log!(args.output_format, "warning: {sentence}");
            }
            return Ok(touched);
        }
        unmatched.extend(empty);
        if unmatched.is_empty() {
            return Ok(touched);
        }
        let problem = Problem::new(unmatched.join("; "))
            .help("name the Python files the run analyzes: below PATHS, and not left out by `exclude` or `extend-exclude`")
            .docs(Docs::CliCheck);
        // A path is an error only by the setting: the error shows the key that made it one.
        Err(match (args.unmatched_paths, lint.unmatched_paths) {
            (None, Some(_)) => problem.setting(Setting::of_context("lint.unmatched-paths", None)),
            _ => problem,
        }
        .into())
    }

    /// These files as the run reports on them: `None` when a named file selects every report.
    pub(crate) fn selecting(touched: Option<&Self>) -> Option<&Self> {
        touched.filter(|t| !t.every_report)
    }

    /// How many analyzed files are touched.
    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Whether `d` is in a touched file or has a hop of its call chain in one.
    fn touches(&self, d: &Diagnostic) -> bool {
        self.files.contains(&d.path) || d.related.iter().any(|r| self.files.contains(&r.path))
    }

    /// Whether a run with `touched` shows `d`.
    pub(crate) fn shows(touched: Option<&Self>, d: &Diagnostic) -> bool {
        touched.is_none_or(|t| t.every_report || t.touches(d))
    }

    /// How many of `diags` fail the run at `fail_on` and are not shown: a run without a baseline
    /// ends with a note counting them, since its pass is no pass of the whole project.
    pub(crate) fn failing_not_shown(&self, diags: &[Diagnostic], fail_on: Severity) -> usize {
        (diags.iter())
            .filter(|d| d.fails_run(fail_on) && !Self::shows(Some(self), d))
            .count()
    }

    /// The file errors of `errors` a run with `touched` reports and fails on, as it does its
    /// reports: only those of a touched file. A note names the others once: a run over given
    /// files says with its exit code whether those files could be analyzed, and another file
    /// that cannot be read only leaves out the reports that need its code.
    pub(crate) fn errors<'e>(
        touched: Option<&Self>,
        errors: &'e [FileError],
        format: OutputFormat,
    ) -> Vec<&'e FileError> {
        let (shown, others): (Vec<&FileError>, Vec<&FileError>) = (errors.iter())
            .partition(|e| touched.is_none_or(|t| t.every_report || t.files.contains(&e.path)));
        if !others.is_empty() {
            let mut paths: Vec<String> = (others.iter().take(recommend::MAX_EXAMPLES))
                .map(|e| format!("`{}`", shown_text(&e.path)))
                .collect();
            if others.len() > recommend::MAX_EXAMPLES {
                paths.push("...".to_owned());
            }
            log!(
                format,
                "note: {} file(s) the run does not report on could not be analyzed: {}; reports that need their code are missing: name a file to see its error, or exclude it with `extend-exclude`",
                others.len(),
                paths.join(", ")
            );
        }
        shown
    }

    /// Whether `--fix` and `--diff` in a run with `touched` apply the fix of `d`, a report it
    /// shows: only in a touched file.
    fn rewrites(touched: Option<&Self>, d: &Diagnostic) -> bool {
        touched.is_none_or(|t| t.files.contains(&d.path))
    }

    /// How many of `diags` a run with `touched` shows, counted as output prints them: reports
    /// sharing a root cause folded into one ([`heki_rules::FoldedCount`]).
    pub(crate) fn shown(touched: Option<&Self>, diags: &[Diagnostic]) -> heki_rules::FoldedCount {
        heki_rules::FoldedCount::of(diags.iter().filter(|d| Self::shows(touched, d)))
    }

    /// Drop the reports of `diags`, the reports left after a baseline when `compared`, that a run
    /// with these files does not show: those that touch no touched file, and none after a
    /// baseline. An entry counts every report of its key, so a regression fails wherever it is.
    pub(crate) fn keep(&self, diags: &mut Vec<Diagnostic>, compared: bool) {
        if !compared {
            diags.retain(|d| Self::shows(Some(self), d));
        }
    }

    /// The touched files as reports print them, in order.
    pub(crate) fn shown_files(&self) -> Vec<String> {
        let mut shown: Vec<String> = self.files.iter().map(|p| shown_text(p)).collect();
        shown.sort_unstable();
        shown
    }

    /// The stale baseline entries a run with these files judges, of the reports `diags` before
    /// the comparison.
    fn baseline_view(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
        baseline: &RatchetBaseline,
    ) -> BaselineView<'_> {
        BaselineView {
            touched: self,
            keys: diags
                .iter()
                .filter(|d| self.touches(d))
                .flat_map(|d| baseline.keys_of(d, key_path(&d.path)))
                .map(|(key, _)| key)
                .collect(),
        }
    }

    /// What the given paths that name no analyzed file are: one sentence for the files of PATHS,
    /// one for the paths of `--touched`, and none when every path names one.
    fn unmatched(&self) -> Vec<String> {
        let listed = |paths: &[PathBuf]| -> String {
            (paths.iter())
                .map(|p| format!("`{}`", path_text(p)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut sentences = Vec::new();
        if !self.unknown_files.is_empty() {
            sentences.push(format!(
                "PATHS name {} file(s) that are not among the analyzed files (not a Python file of the project or below the directories given, or excluded): {}",
                self.unknown_files.len(),
                listed(&self.unknown_files)
            ));
        }
        if !self.unknown.is_empty() {
            sentences.push(format!(
                "`--touched` names {} path(s) that are not among the analyzed files (missing, not a Python file under PATHS, or excluded): {}",
                self.unknown.len(),
                listed(&self.unknown)
            ));
        }
        sentences
    }

    /// The sentence for the directories among `given` that hold no analyzed file of `project`: a
    /// run over them checks nothing there, whether they hold no Python file or every one is
    /// excluded.
    fn empty_directories<T, C>(given: &[PathBuf], project: &Project<T, C>) -> Option<String> {
        let analyzed = |dir: &Path| -> bool {
            // The file's own spelling stays: discovery lists a symbolic link to a file under the
            // directory that holds the link, and only its directory is resolved.
            let held = |path: &PathBuf| {
                let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
                let parent = canonical(parent.unwrap_or(Path::new("."))).ok();
                parent.is_some_and(|parent| parent.starts_with(dir))
            };
            (project.files.iter().map(|f| &f.path))
                .chain(project.errors.iter().map(|e| &e.path))
                .any(held)
        };
        let empty: Vec<PathBuf> = given
            .iter()
            .filter(|p| p.is_dir() && canonical(p).is_ok_and(|dir| !analyzed(&dir)))
            .cloned()
            .collect();
        (!empty.is_empty()).then(|| {
            let listed: Vec<String> = empty.iter().map(|p| format!("`{}`", path_text(p))).collect();
            format!(
                "PATHS name {} director(ies) with no analyzed file below them (no Python file, or every one excluded): {}",
                empty.len(),
                listed.join(", ")
            )
        })
    }

    /// Warn once about the given paths that name no analyzed file.
    pub(crate) fn warn(&self, format: OutputFormat) {
        warn_each(format, self.unmatched());
    }
}

/// Print each of `sentences` as a warning of a run in `format`.
pub(crate) fn warn_each(format: OutputFormat, sentences: Vec<String>) {
    for sentence in sentences {
        log!(format, "warning: {sentence}");
    }
}

/// Warn about the files PATHS name that `project` does not analyze, for a command that reports
/// on everything it analyzes (`heki recommend`, `heki inspect`, `heki snapshot`): a file names
/// its project, and with directories, it is analyzed only below them.
pub(crate) fn warn_files_not_analyzed<T, C>(
    paths: &CommandPaths,
    project: &Project<T, C>,
    format: OutputFormat,
) {
    if let Some(named) = Touched::of(&[], &paths.files, project, &[]) {
        named.warn(format);
    }
}

/// The stale baseline entries a `--touched` run judges: an entry of a touched file, and an entry
/// with a report that touches one. A grown entry is a regression wherever it is, but the
/// reports of a stale one elsewhere are not shown, so its count is left to a run over the whole
/// project.
struct BaselineView<'t> {
    touched: &'t Touched,
    keys: FxHashSet<BaselineKey>,
}

impl BaselineView<'_> {
    /// Whether the run judges the entry or report `key`; a group entry also when it holds a
    /// shown group, one of `within`.
    fn shows(&self, key: &BaselineKey, within: &[BaselineKey]) -> bool {
        self.keys.contains(key)
            || self.touched.baseline_paths.contains(&key.path)
            || within.iter().any(|g| self.keys.contains(g))
    }
}

/// What `--fix` / `--diff` would do.
struct FixRun {
    fixes: usize,
    files: Vec<FixedFile>,
    /// Files whose fixes would not parse, left unchanged.
    refused: Vec<String>,
    /// The last pass: its read / syntax errors and the files of `--touched`. When no fix applied
    /// it is the analysis of the files on disk.
    last: Analyzed,
    /// The fixes of shown reports in files that are not touched, left unapplied in the last
    /// pass.
    not_touched: usize,
}

/// Apply fixes in memory until nothing more applies, from `first`, the analysis of the files on
/// disk. Each pass fixes the reports it shows against `baseline` ([`RunBaseline::keep_shown`]).
fn fix_in_memory(
    args: &CheckArgs,
    paths: &CommandPaths,
    first: Analyzed,
    baseline: &RunBaseline,
) -> Result<FixRun> {
    let mut overrides: FxHashMap<PathBuf, String> = FxHashMap::default();
    let mut originals: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut applied_to: FxHashMap<PathBuf, usize> = FxHashMap::default();
    let mut total = 0;
    let mut not_touched;
    let mut passes = 0;
    let mut refused: Vec<String> = Vec::new();
    let mut a = first;
    let last = loop {
        let mut shown = a.found.diags.clone();
        let key_path = a.project.baseline_key();
        baseline.keep_shown(&mut shown, &key_path, a.touched.as_ref())?;
        // The next pass replaces `a`, which the keys borrow.
        drop(key_path);
        let by_path;
        (by_path, not_touched) = fixes_to_apply(&shown, a.touched.as_ref(), &|d| {
            applicable(d, args, &a.selection)
        });
        let mut pass = 0;
        for file in &a.project.files {
            let Some(groups) = by_path.get(file.path.as_path()) else {
                continue;
            };
            let fixed = fix_python_source(&shown_text(&file.path), &file.source, groups);
            pass += fixed.applied.len();
            *applied_to.entry(file.path.clone()).or_default() += fixed.applied.len();
            refused.extend(fixed.refused);
            originals
                .entry(file.path.clone())
                .or_insert_with(|| file.source.clone());
            overrides.insert(file.path.clone(), fixed.text);
        }
        total += pass;
        passes += 1;
        if pass == 0 || passes == MAX_FIX_PASSES {
            break a;
        }
        let read = read_pass(args, paths, Some(&overrides))?;
        a = analyze(args, paths, read, baseline)?;
    };
    let files = originals
        .into_iter()
        .filter_map(|(path, original)| {
            let fixed = overrides.remove(&path)?;
            let fixes = applied_to.get(&path).copied().unwrap_or_default();
            (fixed != original).then_some(FixedFile {
                path,
                original,
                fixed,
                fixes,
            })
        })
        .collect();
    // A file whose fixes break it is refused again in every later pass.
    refused.sort_unstable();
    refused.dedup();
    Ok(FixRun {
        fixes: total,
        files,
        refused,
        last,
        not_touched,
    })
}

/// The fixes of `diags`, the reports a run with `touched` shows ([`RunBaseline::keep_shown`]),
/// that `--fix` and `--diff` apply, by file, and how many fixes in files that are not touched
/// they leave: a run over touched files rewrites only them, since a pre-commit hook must never
/// change a file the commit left alone. `applicable` says which fixes the options apply
/// ([`applicable`]).
fn fixes_to_apply<'d>(
    diags: &'d [Diagnostic],
    touched: Option<&Touched>,
    applicable: &dyn Fn(&Diagnostic) -> bool,
) -> (BTreeMap<&'d Path, Vec<&'d [TextEdit]>>, usize) {
    let mut by_path: BTreeMap<&Path, Vec<&[TextEdit]>> = BTreeMap::new();
    let mut not_touched = 0;
    for d in diags.iter().filter(|d| applicable(d)) {
        let Some(edits) = &d.fix else { continue };
        if Touched::rewrites(touched, d) {
            by_path.entry(d.path.as_path()).or_default().push(edits);
        } else {
            not_touched += 1;
        }
    }
    (by_path, not_touched)
}

/// Print the [`unified_diff`] of a file's text and its new text, `path` as the header names it:
/// as bytes, so that a patch tool reads the lines in the file's own encoding.
pub(crate) fn print_diff(path: &[u8], old: &str, new: &str, styles: &Stylesheet) -> Result<()> {
    std::io::stdout().write_all(&unified_diff(path, old, new, styles))?;
    Ok(())
}

/// The line after the summary of `--fix` and `--diff` that says how many fixes a run over
/// touched files left in the other files, empty when it left none.
fn not_touched_note(not_touched: usize) -> String {
    if not_touched == 0 {
        return String::new();
    }
    format!(
        "note: {not_touched} fix(es) in files outside the touched ones not applied; name the files to fix them\n"
    )
}

pub(crate) fn run(args: &CheckArgs) -> Result<ExitCode> {
    if args.include_size_dependent {
        return Err(removed_include_size_dependent().into());
    }
    if let Some(target) = args.output_format_json_schema {
        print!("{}", crate::schemas::json_schema(target));
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(question) = &args.generate_prompt {
        return crate::prompt::run(args, question);
    }
    let timing = std::env::var_os(TIMING_ENV).is_some_and(|v| !v.is_empty());
    if timing {
        heki_ir::walk::record_phases();
    }
    let code = {
        let _phase = heki_ir::walk::phase("check");
        recording_steps(args.walk_steps.as_deref(), || run_check(args))
    };
    if timing {
        eprint!("{}", phase_table(&heki_ir::walk::recorded_phases()));
    }
    code
}

/// The owner of the steps `heki baseline upgrade` takes to pair entries with reports: one per key
/// compared ([`RatchetBaseline::upgraded`]).
const UPGRADE_PAIRING: &str = "heki_diagnostics::RatchetBaseline::upgrade_pairs";

/// Set (to any value but empty), `heki check` prints to stderr the wall and CPU time of each
/// phase of the run: for measuring heki itself, not a setting.
const TIMING_ENV: &str = "HEKI_TIMING";

/// One line per phase of `phases`, indented by its depth: the name, the wall time, the CPU time
/// of every thread in it (`-` where unknown), and their ratio, which is near 1 for a phase that
/// runs on one thread.
fn phase_table(phases: &[heki_ir::walk::PhaseRecord]) -> String {
    phases
        .iter()
        .map(|p| {
            let wall = p.wall.as_secs_f64();
            let cpu = p.cpu.map(|cpu| cpu.as_secs_f64());
            let ratio =
                cpu.map_or_else(|| "-".to_owned(), |c| format!("{:.1}", c / wall.max(1e-9)));
            let cpu = cpu.map_or_else(|| "-".to_owned(), |c| format!("{c:.3}"));
            let name = format!("{}{}", "  ".repeat(p.depth), p.name);
            format!(
                "heki timing: {name:<16} wall {wall:>8.3} s  cpu {cpu:>8} s  cpu/wall {ratio}\n"
            )
        })
        .collect()
}

/// `run()`, with the steps of every walk written to `path` when one is given
/// (`--walk-steps`).
pub(crate) fn recording_steps(
    path: Option<&Path>,
    run: impl FnOnce() -> Result<ExitCode>,
) -> Result<ExitCode> {
    let Some(path) = path else {
        return run();
    };
    heki_ir::walk::record_steps();
    let code = run()?;
    let steps = serde_json::to_string_pretty(&heki_ir::walk::recorded_steps())?;
    heki_ast::write_atomically(path, (steps + "\n").as_bytes())
        .map_err(|e| failure::unwritable(path, &e))?;
    Ok(code)
}

fn run_check(args: &CheckArgs) -> Result<ExitCode> {
    let styles = stdout_styles(args.color);
    let paths = command_paths(args)?;
    if args.watch {
        return crate::watch::run(args, &styles);
    }
    let read = read_pass(args, &paths, None)?;
    // A baseline that cannot be read stops the run before a fix is planned or a file written.
    // It is read once, before the cache key takes its digest.
    let baseline = RunBaseline::load(args, &read.sources.env)?;
    let first = analyze(args, &paths, read, &baseline)?;
    if args.diff {
        let run = fix_in_memory(args, &paths, first, &baseline)?;
        if let Some(touched) = &run.last.touched {
            touched.warn(args.output_format);
        }
        for f in &run.files {
            print_diff(&shown_bytes(&f.path), &f.original, &f.fixed, &styles)?;
        }
        eprintln!(
            "Would fix {} issue(s) in {} file(s).",
            run.fixes,
            run.files.len()
        );
        eprint!("{}", not_touched_note(run.not_touched));
        let code = if run.fixes == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
        let shown = Touched::errors(
            run.last.touched.as_ref(),
            &run.last.project.errors,
            args.output_format,
        );
        // A file that does not parse has no fix: its report is shown, as `heki check` shows it,
        // and fails no preview, as in Ruff, where the exit code of `--diff` says whether fixes
        // are pending.
        let mut errors = failure::of_unanalyzed(shown);
        errors.extend(run.refused.iter().map(Problem::new));
        return finish(args.output_format, &errors, code);
    }
    let mut refused = Vec::new();
    let mut conflicts = Vec::new();
    let mut analyzed = first;
    if args.fix {
        let run = fix_in_memory(args, &paths, analyzed, &baseline)?;
        let (fixes, written);
        (fixes, written, conflicts) = write_fixed(&run.files)?;
        eprintln!("Fixed {fixes} issue(s) in {written} file(s).");
        eprint!("{}", not_touched_note(run.not_touched));
        refused = run.refused;
        // With nothing to fix the last analysis is the one of the files on disk.
        analyzed = if run.fixes == 0 {
            run.last
        } else {
            analyze(args, &paths, read_pass(args, &paths, None)?, &baseline)?
        };
    }
    analyzed.project.errors.extend(conflicts);
    let diags = std::mem::take(&mut analyzed.found.diags);
    if let Some(path) = &args.report_suppressed {
        let touched = Touched::selecting(analyzed.touched.as_ref());
        crate::suppressed::write(path, &analyzed.hidden, &analyzed.project, touched)?;
    }
    let output = heki_ir::walk::phase("output");
    let code = report(args, &analyzed, diags, &baseline, &styles)?;
    drop(output);
    let Analyzed {
        project, analysis, ..
    } = analyzed;
    // The process ends here: freeing the index and the parsed files one allocation at a time
    // would only cost time.
    std::mem::forget(analysis);
    std::mem::forget(project);
    let refused: Vec<Problem> = refused.iter().map(Problem::new).collect();
    finish(args.output_format, &refused, code)
}

/// What the PATHS of `args` name ([`CommandPaths`]). A file names the files to report on, which
/// neither a baseline update nor a watch can take: a baseline records every report of what the
/// run covers, and `--watch` shows every report of what it analyzes.
pub(crate) fn command_paths(args: &CheckArgs) -> Result<CommandPaths> {
    let paths = CommandPaths::of(&args.paths);
    let Some(file) = paths.named_file() else {
        return Ok(paths);
    };
    let file = path_text(file);
    if args.update_baseline {
        return Err(Problem::new(format!(
            "{} records the reports of directories, and `{file}` is a file",
            recording(args)
        ))
        .help("record the project with `heki check --update-baseline`, or the entries of one directory with `heki check <dir> --update-baseline`: the entries of the other files stay as they are")
        .docs(Docs::Baselines)
        .into());
    }
    if args.watch {
        return Err(Problem::new(format!(
            "`--watch` watches directories, and `{file}` is a file"
        ))
        .help("watch the project with `heki check --watch`, or run `heki server` in the editor")
        .docs(Docs::CliCheck)
        .into());
    }
    Ok(paths)
}

/// Write the fixed files whose disk text is still the text the fixes were proven on. A file
/// that changed meanwhile (an editor saved it during the analysis) is left as it is: writing
/// the fixed text would replace that save. Returns the fixes and files written and an error
/// for each file left.
fn write_fixed(files: &[FixedFile]) -> Result<(usize, usize, Vec<FileError>)> {
    let (mut fixes, mut written, mut conflicts) = (0, 0, Vec::new());
    for f in files {
        if heki_ast::read_source(&f.path).ok().as_ref() != Some(&f.original) {
            conflicts.push(FileError::changed_while_fixing(&f.path));
            continue;
        }
        heki_ast::write_source(&f.path, &f.fixed).map_err(|e| failure::unwritable(&f.path, &e))?;
        fixes += f.fixes;
        written += 1;
    }
    Ok((fixes, written, conflicts))
}

/// The Ratchet baseline a run compares its reports with: `--baseline`, else the `baseline` of
/// the configuration, relative to the project root.
pub(crate) fn baseline_path<C>(analysis: &AnalysisArgs, env: &ProjectEnv<C>) -> Option<PathBuf> {
    analysis
        .baseline
        .clone()
        .or_else(|| env.cfg.baseline.as_ref().map(|b| env.root.join(b)))
}

/// The files whose change can move any report: the ignore files (`heki_rules::project::IGNORE_FILES`,
/// at any directory level of the project; [`Touched::of`] matches them by name), the configuration files at the project root
/// (`heki_lsp::CONFIG_FILES`, with the default summary snapshot), the `pyproject.toml` of each
/// workspace member (they decide the packages other members' calls resolve to), `--config`, the summary
/// snapshot `--snapshot` names, and the Ratchet baseline.
/// `--watch` reloads the whole workspace when one changes, and naming one in `--touched` or
/// PATHS selects every report.
pub(crate) fn project_wide_files<C>(analysis: &AnalysisArgs, env: &ProjectEnv<C>) -> Vec<PathBuf> {
    let root = &env.root;
    let mut files: Vec<PathBuf> = (heki_lsp::CONFIG_FILES.iter())
        .map(|n| root.join(n))
        .collect();
    files.extend(analysis.config.clone());
    files.extend(analysis.snapshot.clone());
    files.extend(env.cfg.sources.included.iter().cloned());
    files.extend(heki_effect::ModuleLayout::member_manifests(root, &env.cfg));
    files.extend(baseline_path(analysis, env));
    files
}

/// Every path of `diags` as the output formats print it ([`shown_path_from`]).
pub(crate) fn show_paths(diags: &mut [Diagnostic], base: &Path) {
    for d in diags {
        d.path = shown_path_from(&d.path, base);
        for r in &mut d.related {
            r.path = shown_path_from(&r.path, base);
        }
        for c in &mut d.contract_locations {
            c.path = shown_path_from(&c.path, base);
        }
        for s in &mut d.unresolved_sites {
            let path = s.path_mut();
            *path = shown_path_from(path, base);
        }
        // The stored paths fixed the order, and shown paths can order differently.
        d.unresolved_sites.sort();
    }
}

/// The targets of `keys` for a note: "`a, b` and `c, d`".
fn targets(keys: &[BaselineKey]) -> String {
    let mut quoted: Vec<String> = keys.iter().map(|k| format!("`{}`", k.target)).collect();
    let last = quoted.pop().unwrap_or_default();
    if quoted.is_empty() {
        last
    } else {
        format!("{} and {last}", quoted.join(", "))
    }
}

/// An entry's allowance, with `noun` after its count, and what a run found, as notes write them:
/// with the exact sites (`1 site(s) (0 exact)`) when they differ and the counts alone do not
/// tell them.
fn tallies(allowed: Tally, found: Tally, noun: &str) -> (String, String) {
    let tiers = allowed.exact() != found.exact() && (allowed.heuristic > 0 || found.heuristic > 0);
    let shown = |t: Tally, noun: &str| {
        let count = [t.count.to_string(), noun.to_owned()].join(" ");
        let count = count.trim_end();
        if tiers {
            format!("{count} ({} exact)", t.exact())
        } else {
            count.to_owned()
        }
    };
    (shown(allowed, noun), shown(found, ""))
}

/// The note on a regression: the counts of its key, or what a new group joins.
fn regression_note(regression: &Regression, unit: CountUnit) -> String {
    let Regression {
        key,
        allowed,
        found,
        joins,
    } = regression;
    if !key.is_group() {
        let (allowed, found) = tallies(*allowed, *found, unit.noun());
        return format!("note: baseline entry {key} allows {allowed}, found {found}");
    }
    let outside = key.members_outside(joins).join(", ");
    let how = match &joins[..] {
        [] => "no baseline entry holds any of its modules".to_owned(),
        [_] => format!("`{outside}` joined the baseline group {}", targets(joins)),
        _ if outside.is_empty() => format!("it joins the baseline groups {}", targets(joins)),
        _ => format!(
            "it joins the baseline groups {} with `{outside}`",
            targets(joins)
        ),
    };
    format!("note: {key} is a new group: {how}")
}

/// The note of a run compared with a baseline written before version 3: what its entries allow
/// that the current format does not, until `--update-baseline` rewrites it.
/// How the run that records a baseline is named in messages.
fn recording(args: &CheckArgs) -> &'static str {
    if args.upgrade_baseline {
        "`heki baseline upgrade`"
    } else {
        "`--update-baseline`"
    }
}

/// The files of a run that do not parse or decode: the module each would define, and its
/// baseline path.
pub(crate) struct Unparsed(Vec<(String, String)>);

impl Unparsed {
    fn of<T, C>(project: &Project<T, C>, key_path: &dyn Fn(&Path) -> String) -> Self {
        let reported: FxHashSet<&Path> = (project.errors.iter())
            .filter(|e| e.kind.is_report())
            .map(|e| e.path.as_path())
            .collect();
        let files = (project.unread.iter())
            .filter(|m| reported.contains(m.path.as_path()))
            .map(|m| (m.module_name.clone(), key_path(&m.path)));
        Self::new(files)
    }

    /// The files that do not parse or decode, as module and baseline path.
    pub(crate) fn new(files: impl IntoIterator<Item = (String, String)>) -> Self {
        Self(files.into_iter().collect())
    }

    /// The files that do not parse whose reports the entry `key` holds: its own file, other
    /// than for the entry of that file's own report, or the files of the modules of a group.
    /// The entry waits for a run that reads them, since no run sees those reports until then.
    fn files_of(&self, key: &BaselineKey) -> Vec<&str> {
        let members = if key.is_group() {
            key.members()
        } else {
            BTreeSet::new()
        };
        let own = |path: &String| key.rule_code != INVALID_SYNTAX && *path == key.path;
        (self.0.iter())
            .filter(|(module, path)| members.contains(module.as_str()) || own(path))
            .map(|(_, path)| path.as_str())
            .collect()
    }

    fn waits(&self, key: &BaselineKey) -> bool {
        !self.files_of(key).is_empty()
    }
}

/// The refusal of an upgrade that would stamp this release on entries it does not judge: the
/// first [`recommend::MAX_EXAMPLES`] of `entries` are named, and `cause` says what leaves them
/// out.
fn leaves_out(path: &Path, entries: &[&BaselineKey], cause: &str, help: &str) -> Problem {
    let mut named: Vec<String> = (entries.iter().take(recommend::MAX_EXAMPLES))
        .map(|key| key.to_string())
        .collect();
    if entries.len() > recommend::MAX_EXAMPLES {
        named.push("...".to_owned());
    }
    Problem::new(format!(
        "baseline `{}` has {} entry(ies) {cause}: {}",
        shown_text(path),
        entries.len(),
        named.join("; ")
    ))
    .help(help)
    .docs(Docs::Baselines)
}

/// The entries of `baseline` that a command line which narrows the rules keeps this run from
/// judging: the configuration alone (no `--select`, `--ignore` or `--no-heuristic`) runs their
/// rule on all their files, and `run` does not. The upgrade would remove them as matching no
/// report. An entry the configuration itself turns off (`select`, `per-file-ignores`,
/// `lint.heuristic`) and one of a rule heki does not have are judged by no run: they go as
/// before.
fn narrowed_out<'b, T, C>(
    baseline: &'b RatchetBaseline,
    project: &Project<T, C>,
    run: RulesRun<'_>,
) -> Result<Vec<&'b BaselineKey>> {
    let configured = selection(&Selectors::default(), project)?;
    let configured = RulesRun {
        selection: &configured,
        snapshot: run.snapshot || project.env.root.join(SNAPSHOT_FILE).exists(),
        lint: run.lint,
    };
    let scope = project.scope();
    Ok((baseline.counts.keys())
        .filter(|key| {
            let files = scope.entry_files(key).0;
            configured.runs_entry_rule(key, &files) && !run.runs_entry_rule(key, &files)
        })
        .collect())
}

/// Whether `heki baseline upgrade` may rewrite `baseline`, recorded at `path`, from the run
/// `run` over `project`: an older heki wrote it, or it does not say, the paths of the run cover
/// every entry ([`Project::covers_entry`]), the run runs the rule of every entry that the
/// configuration runs ([`narrowed_out`]), and no entry waits for a file that does not parse
/// (`unparsed`). The upgraded file names this heki as the writer of every entry, so it holds no
/// entry the run did not see. A project that checks part of its tree upgrades its baseline over
/// that part.
fn upgradable<T, C>(
    path: &Path,
    baseline: &RatchetBaseline,
    project: &Project<T, C>,
    unparsed: &Unparsed,
    run: RulesRun<'_>,
) -> Result<()> {
    if let Some(writer) = baseline.written_by.filter(|_| !baseline.upgradable()) {
        return Err(Problem::new(format!(
            "baseline `{}` was written by heki {writer}, and this is heki {}: there is nothing to upgrade",
            shown_text(path),
            Release::RUNNING
        ))
        .help("run `heki baseline upgrade` once right after upgrading heki, before the baseline is written again. After that, `heki check --update-baseline --accept-moves` records sites that moved, and `--record-contract <name>` the findings of a new contract")
        .docs(Docs::Baselines)
        .into());
    }
    let covered = project.scope().covers_entry();
    let left_out: Vec<&BaselineKey> = (baseline.counts.keys()).filter(|k| !covered(k)).collect();
    if !left_out.is_empty() {
        return Err(leaves_out(
            path,
            &left_out,
            "the paths of this run leave out",
            "`heki baseline upgrade` rewrites every entry: give it the paths the baseline was recorded over, or none for the whole project",
        )
        .into());
    }
    let narrowed = narrowed_out(baseline, project, run)?;
    if !narrowed.is_empty() {
        return Err(leaves_out(
            path,
            &narrowed,
            "of rules this run leaves out",
            "`heki baseline upgrade` rewrites every entry: run it with the rules the configuration runs, without a `--select`, `--ignore` or `--no-heuristic` that leaves out the rule of an entry",
        )
        .into());
    }
    let waiting: BTreeSet<&str> = (baseline.counts.keys())
        .flat_map(|key| unparsed.files_of(key))
        .collect();
    if !waiting.is_empty() {
        let files: Vec<String> = waiting.iter().map(|f| format!("`{f}`")).collect();
        return Err(Problem::new(format!(
            "baseline `{}` has entries in {} file(s) that do not parse or decode: {}",
            shown_text(path),
            waiting.len(),
            files.join(", ")
        ))
        .help("`heki baseline upgrade` upgrades the entries of the files it analyzes: repair these files, which `heki check` reports as `invalid-syntax`, and run it again")
        .docs(Docs::Baselines)
        .into());
    }
    Ok(())
}

/// Print what `heki baseline upgrade` changed of the baseline at `path`: each change on stdout
/// with `--output-format json`, else a summary line and the changes counted by cause and rule,
/// one aligned row per cause.
fn upgrade_report(
    path: &Path,
    upgraded: &RatchetBaseline,
    upgrade: &BaselineUpgrade,
    fmt: OutputFormat,
    styles: &Stylesheet,
) -> Result<()> {
    if matches!(fmt, OutputFormat::Json) {
        println!("{}", serde_json::to_string_pretty(upgrade)?);
        return Ok(());
    }
    let from = (upgrade.from.as_deref()).map_or(String::new(), |from| format!(" from heki {from}"));
    log!(
        fmt,
        "{}",
        styles.heading(format_args!(
            "Upgraded Ratchet baseline {}{from} to {} ({} entries).",
            shown_text(path),
            upgrade.to,
            upgraded.counts.len()
        ))
    );
    let mut by_cause: BTreeMap<UpgradeCause, BTreeMap<&str, usize>> = BTreeMap::new();
    for change in &upgrade.changes {
        *by_cause
            .entry(change.cause)
            .or_default()
            .entry(&change.rule_code)
            .or_default() += 1;
    }
    let rows: Vec<Vec<(Cell, String)>> = (by_cause.iter())
        .map(|(cause, rules)| {
            let mut row = vec![(Cell::Plain, format!("{}:", cause.label()))];
            for (code, n) in rules {
                row.push((Cell::RuleCode, (*code).to_owned()));
                row.push((Cell::Count, n.to_string()));
            }
            row
        })
        .collect();
    let lines: Vec<String> = styles
        .rows(&rows)
        .into_iter()
        .map(|l| format!("  {l}"))
        .collect();
    print_part(lines);
    if upgraded.groups.reasons.contains_key(&upgrade.group) {
        print_part([format!(
            "The recorded reports are in group `{}`: review them, and fix or keep them as other entries.",
            upgrade.group
        )]);
    }
    Ok(())
}

fn outdated_baseline_note(path: &Path, version: BaselineVersion, fmt: OutputFormat) {
    let path = path.display();
    match version {
        BaselineVersion::V1 => log!(
            fmt,
            "note: baseline {path} counts diagnostics, not violation sites (written before version {}); `--update-baseline` rewrites it to count sites",
            BaselineVersion::V2.number()
        ),
        BaselineVersion::V2 => log!(
            fmt,
            "note: baseline {path} does not record which sites were heuristic (written before version {}), so a recorded heuristic report that is exact now is no regression; `--update-baseline` rewrites it to record them",
            BaselineVersion::V3.number()
        ),
        BaselineVersion::V3
        | BaselineVersion::V4
        | BaselineVersion::V5
        | BaselineVersion::V6
        | BaselineVersion::V7
        | BaselineVersion::V8 => {}
    }
}

/// Baseline handling, rendering, summary, and exit code of the reports `diags` of `analyzed`.
/// The Ratchet baseline of a run ([`baseline_path`]), read once before any fix plan, so that
/// `check`, `--diff` and `--fix` work from the reports it lets the run show
/// ([`Self::keep_shown`]).
pub(crate) struct RunBaseline {
    pub(crate) path: Option<PathBuf>,
    /// The entries read from `path`: none without a baseline, or when `--update-baseline`
    /// records into a missing file.
    recorded: Option<RatchetBaseline>,
    /// The digest of the bytes `recorded` was read from, which the cache key takes.
    digest: Option<blake3::Hash>,
}

/// A Ratchet baseline file read once: its entries, and the digest of the bytes they were read
/// from. A run that keys its cache on the baseline takes the digest from here and does not open
/// the file again, as a pipe or a FIFO gives its bytes only to the first read.
pub(crate) struct ReadBaseline {
    pub(crate) entries: RatchetBaseline,
    pub(crate) digest: blake3::Hash,
}

impl ReadBaseline {
    pub(crate) fn of(path: &Path) -> Result<Self> {
        let text = RatchetBaseline::read_text(path)?;
        Ok(Self {
            entries: heki_rules::parse_baseline(&text, path)?,
            digest: blake3::hash(text.as_bytes()),
        })
    }
}

impl RunBaseline {
    pub(crate) fn load<C>(args: &CheckArgs, env: &ProjectEnv<C>) -> Result<Self> {
        let path = (!args.no_baseline)
            .then(|| baseline_path(&args.analysis, env))
            .flatten();
        if let Some(name) =
            (args.record_contract.iter()).find(|name| !heki_rules::names_contract(&env.cfg, name))
        {
            return Err(Problem::new(format!(
                "`--record-contract {name}` names no contract of the configuration"
            ))
            .help("give the `name` of a contract, as `heki inspect --contracts` lists them")
            .docs(Docs::Baselines)
            .into());
        }
        // The two options change what an existing baseline allows: without one, the first
        // recording would take every finding.
        let changing = args.accept_moves || !args.record_contract.is_empty();
        if let Some(bp) = path.as_ref().filter(|bp| changing && !bp.exists()) {
            return Err(Problem::new(format!(
                "`--accept-moves` and `--record-contract` change the baseline `{}`, which does not exist",
                shown_text(bp)
            ))
            .help(format!(
                "restore the baseline, or record a first one with `heki check --baseline {} --update-baseline`",
                shown_text(bp)
            ))
            .docs(Docs::Baselines)
            .into());
        }
        if args.update_baseline && path.is_none() {
            return Err(
                Problem::new(format!("{} needs a baseline file", recording(args)))
                    .help(
                        "name it with `--baseline <path>`, or set `baseline` in the configuration",
                    )
                    .docs(Docs::Baselines)
                    .into(),
            );
        }
        // `--update-baseline` records the current findings into a missing baseline, and
        // otherwise only lets it shrink: it compares like a check first. An upgrade needs the
        // file.
        let read = match &path {
            Some(bp) if !args.update_baseline || args.upgrade_baseline || bp.exists() => {
                Some(ReadBaseline::of(bp)?)
            }
            _ => None,
        };
        let (recorded, digest) = read.map(|read| (read.entries, read.digest)).unzip();
        Ok(Self {
            path,
            recorded,
            digest,
        })
    }

    /// The baseline as a cache key holds it ([`BaselineInput`]).
    pub(crate) fn input(&self) -> BaselineInput<'_> {
        (self.path.as_deref()).map(|path| (self.digest, path))
    }

    /// Keep the reports of `diags` the run shows, the one set its output, `--diff` and `--fix`
    /// work from: against a baseline, those of the keys past their entries and those a baseline
    /// never holds, wherever they are; without one, in a `--touched` run, those that touch a
    /// touched file. Returns the comparison with the baseline, with the number of reports its
    /// entries hold back; legacy entries compare in their own unit, before `--update-baseline`
    /// rewrites them.
    pub(crate) fn keep_shown(
        &self,
        diags: &mut Vec<Diagnostic>,
        key_path: &dyn Fn(&Path) -> String,
        touched: Option<&Touched>,
    ) -> Result<Option<(RatchetComparison, usize)>> {
        let compared = match (&self.path, &self.recorded) {
            (Some(bp), Some(baseline)) => {
                Some(compare_with_baseline(bp, baseline, diags, key_path)?)
            }
            _ => None,
        };
        if let Some(touched) = touched {
            touched.keep(diags, compared.is_some());
        }
        Ok(compared)
    }
}

/// Keep the reports of `diags`, every report of a run, that the Ratchet baseline `baseline` (read
/// from `bp`) lets the run show: those of the keys past their entries and those a baseline never
/// holds. Returns the comparison, with the number of reports its entries hold back.
pub(crate) fn compare_with_baseline(
    bp: &Path,
    baseline: &RatchetBaseline,
    diags: &mut Vec<Diagnostic>,
    key_path: &dyn Fn(&Path) -> String,
) -> Result<(RatchetComparison, usize)> {
    never_entries_refused(bp, baseline, diags, key_path)?;
    let found = diags.len();
    let cmp = baseline.keep_regressions(diags, key_path);
    Ok((cmp, found - diags.len()))
}

/// What judges the entries of a run's Ratchet baseline once every report of the run was compared
/// with it ([`compare_with_baseline`]), for `heki check` and `--watch` alike.
pub(crate) struct BaselineRun<'a> {
    pub(crate) path: &'a Path,
    pub(crate) baseline: &'a RatchetBaseline,
    pub(crate) key_path: &'a dyn Fn(&Path) -> String,
    pub(crate) run: RulesRun<'a>,
    pub(crate) scope: &'a RunScope<'a>,
    pub(crate) unparsed: &'a Unparsed,
}

impl BaselineRun<'_> {
    /// The notes and notices of the entries after the comparison `cmp`: an outdated version, the
    /// entries of no group under `lint.baseline-reasons = "required"`, and the stale entries the
    /// run judges, which `lint.baseline-exact` and `lint.report-unused-suppressions` fail.
    /// `withheld` are the reports the run withheld, and `shown` says which stale entries a run
    /// judges of those it covers.
    pub(crate) fn judge(
        &self,
        cmp: &RatchetComparison,
        withheld: &[Diagnostic],
        shown: &dyn Fn(&BaselineKey, &[BaselineKey]) -> bool,
        notices: &mut Notices,
    ) {
        let Self {
            path: bp,
            baseline,
            key_path,
            run,
            scope,
            unparsed,
        } = self;
        let fmt = notices.format;
        outdated_baseline_note(bp, baseline.version, fmt);
        if run.lint.baseline_reasons == Some(Reasons::Required) {
            for key in baseline.ungrouped() {
                notices.baseline_entry(
                    "baseline-reasons",
                    bp,
                    format!("baseline entry {key} is in no group (`lint.baseline-reasons = \"required\"`)"),
                );
            }
        }
        // An entry counts every report of its key, so the baseline compares all of them. Every
        // report is on a file the run covers. An entry is judged by a run covering its file: one
        // of a group, of no one file, by a run over the whole project, whose root its empty path
        // names.
        let covered = scope.covers_entry();
        let checked = scope.checked();
        let withheld = baseline.counts_of(withheld, key_path);
        let withheld = KeyCounts::of(&withheld);
        // A report withheld because `lint.heuristic` is off still matches its entry. An entry
        // that waits for a file that does not parse is judged by a run that reads the file, as
        // `--update-baseline` keeps it.
        let judged = (cmp.stale_entries.iter())
            .filter(|e| covered(&e.key) && shown(&e.key, &e.within) && !unparsed.waits(&e.key));
        for entry in judged {
            let StaleEntry {
                key,
                allowed,
                found,
                within,
            } = entry;
            let (files, _) = scope.entry_files(key);
            let matched = *found + withheld.found(key);
            if run.unused_entry(key, matched.count, &files, &checked) {
                notices.baseline_entry(
                    "report-unused-suppressions",
                    bp,
                    format!(
                        "baseline entry {key} matched no report (`--update-baseline` removes it)"
                    ),
                );
                continue;
            }
            // An exact baseline holds every report of the key, the withheld ones among them.
            let fails = run.shrinking_entry_fails(key, &files, &checked)
                && baseline.shrinks(entry, matched);
            let message = if within.is_empty() {
                let (allowed, found) = tallies(*allowed, if fails { matched } else { *found }, "");
                format!(
                    "baseline entry {key} can shrink {allowed} -> {found} (`--update-baseline`)"
                )
            } else {
                format!(
                    "baseline entry {key} can shrink to {} (`--update-baseline`)",
                    targets(within)
                )
            };
            if fails {
                notices.baseline_entry("baseline-exact", bp, message);
            } else {
                log!(fmt, "note: {message}");
            }
        }
    }
}

/// The keys of `baseline` ([`RatchetBaseline::keys_of`]) whose every report of `diags` is of
/// contracts `--record-contract` names, and of no other.
fn named_contract_keys(
    baseline: &RatchetBaseline,
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
    contracts_of: &dyn Fn(&Diagnostic) -> Vec<EntryContract>,
    args: &CheckArgs,
) -> BTreeSet<BaselineKey> {
    if args.record_contract.is_empty() {
        return BTreeSet::new();
    }
    let names =
        |c: &EntryContract| matches!(c, EntryContract::Name(n) if args.record_contract.contains(n));
    let named = |d: &Diagnostic| {
        let contracts = contracts_of(d);
        !contracts.is_empty() && contracts.iter().all(names)
    };
    let mut of_named: BTreeMap<BaselineKey, bool> = BTreeMap::new();
    for d in diags {
        let named = named(d);
        for (key, _) in baseline.keys_of(d, key_path(&d.path)) {
            *of_named.entry(key).or_insert(true) &= named;
        }
    }
    (of_named.into_iter())
        .filter_map(|(key, named)| named.then_some(key))
        .collect()
}

/// A contract with `baseline = "never"` lists every allowed site itself: a baseline entry that
/// holds only its reports of `diags` is an error.
fn never_entries_refused(
    bp: &Path,
    baseline: &RatchetBaseline,
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
) -> Result<()> {
    let never = baseline.never_entries(diags, key_path);
    if never.is_empty() {
        return Ok(());
    }
    let entries: Vec<String> = never
        .iter()
        .map(|k| format!("baseline entry {k}"))
        .collect();
    Err(Problem::new(format!(
        "baseline `{}` holds only reports of contracts with `baseline = \"never\"`: {}",
        bp.display(),
        entries.join("; ")
    ))
    .help("remove the entries: such a contract allows a site in its own allowance lists, and a baseline never holds its reports")
    .docs(Docs::Baselines)
    .into())
}

fn report(
    args: &CheckArgs,
    analyzed: &Analyzed,
    mut diags: Vec<Diagnostic>,
    baseline: &RunBaseline,
    styles: &Stylesheet,
) -> Result<ExitCode> {
    let project = &analyzed.project;
    add_file_reports(&mut diags, &project.errors);
    let key_path = project.baseline_key();
    let RunBaseline {
        path: baseline_path,
        recorded,
        digest: _,
    } = baseline;
    let fmt = args.output_format;
    if let Some(touched) = &analyzed.touched {
        touched.warn(fmt);
    }
    let touched = Touched::selecting(analyzed.touched.as_ref());
    let fail_on = fail_on(args, &project.env.cfg.lint);
    // A rewrite keys the reports as the format it writes does.
    let written =
        (recorded.as_ref()).map_or_else(BaselineVersion::default, |b| b.version.rewritten_keys());
    let current = baseline_counts(&diags, &key_path, written);
    let contracts_of = heki_rules::entry_contracts(&project.env.cfg);
    // The contracts each recorded entry names, of the reports before the check keeps only
    // regressions.
    let contracts = if args.update_baseline {
        baseline_contracts(&diags, &key_path, &contracts_of, written)
    } else {
        BTreeMap::new()
    };
    let unparsed = Unparsed::of(project, &key_path);
    // A run over part of the project knows nothing of the other files' reports: it leaves their
    // entries as they are.
    let scope = project.scope();
    let covered = scope.covers_entry();
    let run = analyzed.rules_run();
    // A run decides the entries whose files it covers and whose rule it ran there, and keeps
    // the others: a run with `--select` knows nothing of the reports of the rules it left out.
    // A syntax error while recording loses no entry.
    let decided = |key: &BaselineKey| {
        covered(key) && run.runs_entry_rule(key, &scope.entry_files(key).0) && !unparsed.waits(key)
    };
    // What the rewrite takes from the reports before the check keeps only regressions: the
    // entries it takes groups from, what each entry allows its own code once the reports of the
    // other code of its family took their part, the report keys whose every report is of a
    // contract `--record-contract` names, and the sites `--accept-moves` moves to the other
    // report keys from the entries the run decides.
    let (entries_of, left_to_own_code, of_named, moves) =
        match recorded.as_ref().filter(|_| args.update_baseline) {
            Some(b) => {
                let own = b.counts_of(&diags, &key_path);
                let of_named = named_contract_keys(b, &diags, &key_path, &contracts_of, args);
                let moves = if args.accept_moves {
                    let cmp = b.compare(&own);
                    b.moves(&cmp, &own, &decided, &|key| !of_named.contains(key))
                } else {
                    Vec::new()
                };
                let entries_of = b.entries_of(&diags, &key_path, &own, &moves);
                (entries_of, b.left_to_own_code(&own), of_named, moves)
            }
            None => Default::default(),
        };
    // A `--touched` run judges the stale entries in view, of the reports before the comparison.
    let in_view = (touched.zip(recorded.as_ref()))
        .map(|(t, baseline)| t.baseline_view(&diags, &key_path, baseline));
    // Without a baseline, a `--touched` run counts the failing reports it does not show.
    let not_shown = (touched)
        .filter(|_| recorded.is_none())
        .map_or(0, |t| t.failing_not_shown(&diags, fail_on));
    let upgrade = match (&baseline_path, &recorded) {
        (Some(bp), Some(recorded)) if args.upgrade_baseline => {
            upgradable(bp, recorded, project, &unparsed, analyzed.rules_run())?;
            // A report withheld because `lint.heuristic` is off still matches its entry.
            let reports: Vec<Diagnostic> = (diags.iter().chain(&analyzed.found.withheld))
                .cloned()
                .collect();
            let renamed = heki_rules::renamed_entry_targets(&project.env.cfg);
            let pairing = heki_ir::walk::Budget::unmetered(UPGRADE_PAIRING);
            let step = || {
                pairing.take(1);
            };
            Some(recorded.upgraded(&reports, &key_path, &contracts_of, &renamed, &step))
        }
        _ => None,
    };
    let left_out = diags.iter().filter(|d| d.baseline_never).count();
    let found = diags.len() - left_out;
    let mut regressions = 0;
    let mut notices = Notices::new(fmt);
    let compared = baseline.keep_shown(&mut diags, &key_path, touched)?;
    let held = compared.as_ref().map_or(0, |(_, held)| *held);
    if let (Some(bp), Some(baseline), Some((cmp, _))) = (baseline_path, recorded, compared) {
        let unit = baseline.version.unit();
        if !args.update_baseline {
            let judged = BaselineRun {
                path: bp,
                baseline,
                key_path: &key_path,
                run: analyzed.rules_run(),
                scope: &scope,
                unparsed: &unparsed,
            };
            // A `--touched` run judges only the stale entries in view.
            let shown = |key: &BaselineKey, within: &[BaselineKey]| {
                in_view.as_ref().is_none_or(|v| v.shows(key, within))
            };
            judged.judge(&cmp, &analyzed.found.withheld, &shown, &mut notices);
        }
        // An upgrade records the regressions, and `--accept-moves` and `--record-contract` the
        // ones they take: the run shows the others.
        if upgrade.is_none() {
            let moved: BTreeSet<&BaselineKey> = moves.iter().map(|m| &m.key).collect();
            let refused: Vec<Regression> = (cmp.regressions.iter())
                .filter(|r| !moved.contains(&r.key) && !of_named.contains(&r.key))
                .cloned()
                .collect();
            if refused.len() < cmp.regressions.len() {
                baseline.keep_regressed(&mut diags, &key_path, &refused);
            }
            for regression in &refused {
                log!(fmt, "{}", regression_note(regression, unit));
            }
            regressions = refused.len();
        }
    }
    if let Some(bp) = baseline_path.as_ref().filter(|_| args.update_baseline) {
        let unread: Vec<&FileError> = failures(&project.errors).collect();
        if !unread.is_empty() {
            failure::print(fmt, &not_written("baseline", bp, unread.len()));
            return finish(fmt, &failure::of_files(unread), ExitCode::SUCCESS);
        }
        // A kept entry, one the run does not decide, keeps what the reports of the other code of
        // its family left it. A group it reports that a kept entry holds is that entry's: the
        // entry may hold modules the run does not see, so it stays and the group is not counted
        // beside it.
        let kept: Vec<(&BaselineKey, Tally)> = (left_to_own_code.into_iter())
            .filter(|(key, left)| !decided(key) && left.count > 0)
            .collect();
        // A file of an earlier version is rewritten only whole: a version 1 file counts
        // diagnostics, and site counts beside its entries would mix units; a version 2 file keys
        // some exact EFF101 and EFF103 reports by another call than version 3 does, and a file
        // of versions 5 to 7 keys contract reports by their contracts' entries, which version 8
        // keys by what the code reaches. Its kept entries cannot be keyed again without the
        // reports of the files the run does not cover. An upgrade keeps no entry it does not
        // decide.
        let rekeyed = |key: &BaselineKey| {
            let by_code = upgrade.is_none() && heki_rules::keyed_anew_in_version_8(&key.rule_code);
            recorded
                .as_ref()
                .is_some_and(|b| b.version.rewrite_rekeys(by_code))
        };
        let legacy_kept = recorded
            .as_ref()
            .map(|b| b.version)
            .filter(|_| kept.iter().any(|(key, _)| rekeyed(key)));
        if regressions > 0 {
            let refused = Problem::new(format!(
                "baseline `{}` not updated: {regressions} entry(ies) grew",
                bp.display()
            ))
            .help("a Ratchet baseline only shrinks: fix the regressions reported above. A maintainer who accepts a change records a renamed function or moved file with `heki check --update-baseline --accept-moves`, and the old violations of a new contract with `heki check --update-baseline --record-contract <name>`")
            .docs(Docs::Baselines);
            refuse_update(fmt, &mut notices, bp, &refused);
        } else if let Some(version) = legacy_kept {
            let (written, rewrite) = match version.unit() {
                CountUnit::Diagnostics => (
                    format!(
                        "it counts diagnostics (written before version {})",
                        BaselineVersion::V2.number()
                    ),
                    "count sites",
                ),
                CountUnit::Sites => (
                    format!(
                        "it was written before version {}, which keys some reports another way",
                        version.rewritten_keys().number()
                    ),
                    "use the current keys",
                ),
            };
            let refused = Problem::new(format!(
                "baseline `{}` not updated: {written}, and this run covers part of the project",
                bp.display(),
            ))
            .help(format!("update it once from the project root with `heki check --update-baseline`, which rewrites it to {rewrite}"))
            .docs(Docs::Baselines);
            refuse_update(fmt, &mut notices, bp, &refused);
        } else if let Some((upgraded, changes)) = upgrade {
            upgraded.save(bp)?;
            upgrade_report(bp, &upgraded, &changes, fmt, &stderr_styles(args.color))?;
            return finish(fmt, &[], ExitCode::SUCCESS);
        } else {
            let mut counts = current;
            let kept_groups = Groups::of(kept.iter().map(|(entry, _)| *entry));
            // A run records every group it reports, and the entries of the files it covers.
            counts.retain(|key, _| {
                if key.is_group() {
                    return kept_groups.holding(key).next().is_none();
                }
                covered(key)
            });
            counts.extend(kept.into_iter().map(|(key, count)| (key.clone(), count)));
            let baseline = match &recorded {
                Some(recorded) => recorded.rewritten(counts, &contracts, &entries_of),
                None => RatchetBaseline::from_counts(counts, contracts),
            };
            baseline.save(bp)?;
            let noun = recorded
                .as_ref()
                .map_or(CountUnit::Sites, |b| b.version.unit())
                .noun();
            for m in &moves {
                let (to, sites) = (&m.key, m.sites.count);
                log!(
                    fmt,
                    "moved: baseline entry {} -> {}::{} ({sites} {noun})",
                    m.entry,
                    to.path,
                    to.qualname
                );
            }
            log!(
                fmt,
                "Wrote Ratchet baseline {} ({} entries, {found} diagnostic(s)).",
                bp.display(),
                baseline.counts.len(),
            );
            if left_out > 0 {
                log!(
                    fmt,
                    "Left out {left_out} finding(s) of contracts with `baseline = \"never\"`: a baseline never holds them."
                );
            }
            return finish(fmt, &[], ExitCode::SUCCESS);
        }
    }

    report_unmatched_entries(analyzed, &mut notices);
    report_unused_allowances(analyzed, &mut notices)?;
    report_unjudged_importers(analyzed, recorded.is_none(), &mut notices);
    if !analyzed.whole_project {
        note_imports_left_out(project, &analyzed.found.imports, fmt)?;
    }
    let errors: Vec<&FileError> =
        failures(Touched::errors(touched, &project.errors, fmt)).collect();
    // Suppressions and the baseline saw every report; only output folds them, among the ones
    // it shows.
    fold_root_causes(&mut diags);
    // The text formats print the paths `--diff` prints; the CI formats print checkout paths.
    let base = output_base(args.output_format);
    show_paths(&mut diags, &base);
    let by_shown = std::cell::LazyCell::new(|| {
        project
            .files
            .iter()
            .map(|f| {
                (
                    shown_path_from(&f.path, &base),
                    (&f.source, std::cell::OnceCell::new()),
                )
            })
            .collect::<FxHashMap<_, _>>()
    });
    // Syntax errors have no analyzed source; the renderer can still show their physical line.
    let source_line = |p: &Path, line: u32| match by_shown.get(p) {
        Some((source, lines)) => lines
            .get_or_init(|| LineIndex::from_source(source))
            .line_text(source, line)
            .map(str::to_owned),
        None => heki_diagnostics::file_line(p, line),
    };
    let failed = notices.fail();
    let mut notices = notices.found;
    notices.extend(shown_failures(errors.iter().copied(), &base));
    let text = matches!(
        args.output_format,
        OutputFormat::Full | OutputFormat::Concise
    );
    let format = format_of(args.output_format);
    print!("{}", render(&diags, &notices, format, styles, &source_line));
    let passed = diags.is_empty() && errors.is_empty() && !failed && touched.is_none();
    let notes = stderr_styles(args.color);
    if text {
        // The full format ends every report with a blank line, the concise one does not.
        if !diags.is_empty() && matches!(args.output_format, OutputFormat::Concise) {
            eprintln!();
        }
        summary(
            &diags,
            errors.len(),
            failed,
            (
                project.files.len(),
                project.errors.iter().filter(|e| e.kind.is_report()).count(),
            ),
            baseline_path.as_deref().map(|bp| (bp, held)),
            touched.map(Touched::file_count),
            &checked_note(analyzed),
            &notes,
        );
    }
    // Every format: a JSON array has no place for it.
    not_shown_note(not_shown, fmt);
    if text {
        for note in &analyzed.found.hook_notes {
            eprintln!("{note}");
        }
        let not_failing = not_failing_hint(&diags, fail_on, baseline_path.is_some())
            .map(|note| notes.dim(note).to_string());
        let cfg = &project.env.cfg;
        let heuristic = heki_rules::heuristic_hint(
            &Touched::shown(touched, &analyzed.found.withheld),
            cfg,
            baseline_path.is_some(),
        );
        // A file given as a path selects what is shown, as `--touched` does.
        let next = (passed && heki_rules::shows_next_steps(cfg, baseline_path.is_some()))
            .then(|| heki_rules::RECOMMEND_HINT.to_owned());
        let lines = [not_failing, heuristic, next].into_iter().flatten();
        // A run that shows nothing prints at most three lines: no blank line sets the notes
        // apart from reports.
        if passed {
            lines.for_each(|line| eprintln!("{line}"));
        } else {
            print_part(lines);
        }
    }
    if matches!(args.output_format, OutputFormat::Full) {
        rule_pages(&diags, &notes);
    }
    let code = if failed || any_failing(&diags, fail_on) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    };
    finish(
        args.output_format,
        &failure::of_files(errors.iter().copied()),
        code,
    )
}

/// Add to `diags`, in report order, the reports of the files of `errors` that do not parse or
/// decode ([`FileError::diagnostic`]): a baseline then records them, and they fail the run as
/// the errors they are.
pub(crate) fn add_file_reports(diags: &mut Vec<Diagnostic>, errors: &[FileError]) {
    for report in errors.iter().filter_map(FileError::diagnostic) {
        let at = diags.partition_point(|d| d.sort_key() <= report.sort_key());
        diags.insert(at, report);
    }
}

/// The file errors that fail the run (exit code 2): the files that cannot be read or changed
/// while fixing. The others are reports ([`add_file_reports`]).
pub(crate) fn failures<'e>(
    errors: impl IntoIterator<Item = &'e FileError>,
) -> impl Iterator<Item = &'e FileError> {
    errors.into_iter().filter(|e| !e.kind.is_report())
}

/// A `--update-baseline` the run refused: it fails whatever the reports' severity.
fn refuse_update(fmt: OutputFormat, notices: &mut Notices, baseline: &Path, refused: &Problem) {
    failure::print(fmt, refused);
    notices.found.push(RunNotice {
        kind: NoticeKind::Execution,
        level: Severity::Error,
        path: Some(shown_path_from(baseline, &notices.base)),
        position: None,
        message: refused.message.clone(),
    });
}

/// The contract entries that match nothing in the analyzed files, and the groups no contract
/// uses, as `lint.unmatched-contract-entries` says, each at the place it is written. Unset, an
/// entry of a contract's subject is an error ([`heki_rules::unmatched::UnmatchedEntry::fails_by_default`])
/// and any other a warning.
fn report_unmatched_entries(analyzed: &Analyzed, notices: &mut Notices) {
    let env = &analyzed.project.env;
    let configured = env.cfg.lint.unmatched_contract_entries;
    let severity = |fails_by_default: bool| match configured {
        Some(UnmatchedEntries::Error) => Severity::Error,
        None if fails_by_default => Severity::Error,
        _ => Severity::Warning,
    };
    if configured == Some(UnmatchedEntries::Ignore) {
        return;
    }
    let root = env.root.as_path();
    const SETTING: &str = "unmatched-contract-entries";
    // A group no contract uses names nothing whatever the paths are.
    for group in &env.cfg.sources.unused_groups {
        notices.entry(
            SETTING,
            severity(false),
            Some((root, &group.file, group.line)),
            heki_rules::unused_group_message(group),
        );
    }
    for entry in analyzed.found.unmatched_entries.iter().flatten() {
        let at = entry.entry_at.iter().chain(&entry.contracts_at).next();
        let place = at.map(|at| (root, at.file.as_str(), at.line));
        let severity = severity(entry.fails_by_default());
        notices.entry(SETTING, severity, place, entry.message());
    }
}

/// The `import-boundaries` contracts whose walks left importers unjudged, each at its table: a
/// warning, since the importers left get no report however they break the contract.
fn report_unjudged_importers(analyzed: &Analyzed, scoped: bool, notices: &mut Notices) {
    let p = &analyzed.project;
    let only = Touched::selecting(analyzed.touched.as_ref())
        .filter(|_| scoped)
        .map(|t| &t.files);
    let found = &analyzed.found.unjudged_importers;
    for (at, msg) in heki_rules::UnjudgedImporters::messages_for_project(found, p, only) {
        let place = at.map(|at| (p.env.root.as_path(), at.file.as_str(), at.line));
        notices.at(NoticeKind::Execution, Severity::Warning, place, msg);
    }
}

/// The allowance entries that allowed no access (`unused-allowances`), in a run over the whole
/// project only: a file the paths leave out may hold the access an entry allows, or change what
/// the analyzed code reaches. Another run says in a note that it judged none.
fn report_unused_allowances(analyzed: &Analyzed, notices: &mut Notices) -> Result<()> {
    let Some(unused) = &analyzed.found.unused_allowances else {
        return Ok(());
    };
    let project = &analyzed.project;
    let max = recommend::MAX_CENSUS_ENTRIES;
    let (left_out, complete) = paths_leave_out(project, recommend::MAX_EXAMPLES + 1, max)?;
    if !left_out.is_empty() || !complete {
        note_allowances_unjudged(project, &left_out, notices.format);
        return Ok(());
    }
    let root = analyzed.project.env.root.as_path();
    for entry in unused {
        let severity = if entry.error {
            Severity::Error
        } else {
            Severity::Warning
        };
        let at = entry.entry_at.as_ref().or(entry.contract_at.as_ref());
        let place = at.map(|at| (root, at.file.as_str(), at.line));
        notices.entry("unused-allowances", severity, place, entry.message());
    }
    Ok(())
}

/// Note that the run judged no allowance: it leaves out the files `left_out` names (the first
/// [`recommend::MAX_EXAMPLES`], and one more when there are more), or its count of the files
/// stopped before it could tell.
fn note_allowances_unjudged<T, C>(
    project: &Project<T, C>,
    left_out: &[PathBuf],
    format: OutputFormat,
) {
    let root = &project.env.root;
    let why = if left_out.is_empty() {
        "the count of the files below the root stopped before its end, so the run cannot tell whether PATHS leave a file out".to_owned()
    } else {
        let mut shown: Vec<String> = (left_out.iter())
            .take(recommend::MAX_EXAMPLES)
            .map(|path| format!("`{}`", rel_posix(path, root)))
            .collect();
        if left_out.len() > recommend::MAX_EXAMPLES {
            shown.push("...".to_owned());
        }
        format!("PATHS leave out project files ({})", shown.join(", "))
    };
    log!(
        format,
        "note: `unused-allowances` judged no entry: {why}, and code there may use an entry. Check the project root `{}`, or exclude the files no contract is about (`extend-exclude`)",
        shown_root(root)
    );
}

/// Whether a run over `project` judges allowances: it analyzes every Python file of the project
/// ([`analyzes_whole_project`]). A run that does not says so in a note
/// ([`note_allowances_unjudged`]).
pub(crate) fn judges_allowances<T, C>(
    project: &Project<T, C>,
    format: OutputFormat,
) -> Result<bool> {
    let max = recommend::MAX_CENSUS_ENTRIES;
    let (left_out, complete) = paths_leave_out(project, recommend::MAX_EXAMPLES + 1, max)?;
    let whole = left_out.is_empty() && complete;
    if !whole {
        note_allowances_unjudged(project, &left_out, format);
    }
    Ok(whole)
}

/// Whether the run analyzes every Python file of the project: its paths leave none out, and
/// the census of the files saw every entry below the root (one that stops at its cap or at an
/// entry it cannot read may have missed a file the paths leave out).
fn analyzes_whole_project<T, C>(project: &Project<T, C>) -> Result<bool> {
    let (left_out, complete) = paths_leave_out(project, 1, recommend::MAX_CENSUS_ENTRIES)?;
    Ok(left_out.is_empty() && complete)
}

/// Note the project modules the analyzed files import and the paths of the run leave out
/// ([`imports_left_out`]): reports that need their code are missing, and an exact report may
/// not hold for the project.
fn note_imports_left_out(
    project: &ProjectSources<()>,
    imports: &[[Option<String>; 2]],
    format: OutputFormat,
) -> Result<()> {
    let (left_out, _) = loaded_left_out(project, recommend::MAX_CENSUS_ENTRIES, imports)?;
    if left_out.is_empty() {
        return Ok(());
    }
    let root = &project.env.root;
    log!(
        format,
        "note: the analyzed files import {} project module(s) that PATHS leave out: {}; reports that need their code are missing: check the project root `{}`, with `--touched` for the files to report on",
        left_out.len(),
        shown_modules(&left_out, root),
        shown_root(root)
    );
    Ok(())
}

/// The first [`recommend::MAX_EXAMPLES`] of `left_out`, each with its file.
fn shown_modules(left_out: &[LeftOutImport], root: &Path) -> String {
    let mut modules: Vec<String> = left_out
        .iter()
        .take(recommend::MAX_EXAMPLES)
        .map(|m| format!("`{}` ({})", m.module, rel_posix(&m.path, root)))
        .collect();
    if left_out.len() > recommend::MAX_EXAMPLES {
        modules.push("...".to_owned());
    }
    modules.join(", ")
}

/// [`shown_dir`] of the project root, written `..` for each level the working directory is
/// below it.
fn shown_root(root: &Path) -> String {
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|d| canonical(&d).ok());
    let depth = cwd
        .as_deref()
        .and_then(|cwd| cwd.strip_prefix(root).ok())
        .map(|below| below.components().count());
    match depth {
        Some(depth) if depth > 0 => vec![".."; depth].join("/"),
        _ => shown_dir(root),
    }
}

/// `heki snapshot [PATHS...] [--write]`: print or save the normalized summaries (`MUT103`).
pub(crate) fn run_snapshot(args: &SnapshotArgs) -> Result<ExitCode> {
    // `heki snapshot summary --write` is accepted as an alias.
    let paths: Vec<PathBuf> = args
        .paths
        .iter()
        .enumerate()
        .filter(|(i, p)| !(*i == 0 && p.as_os_str() == "summary" && !p.exists()))
        .map(|(_, p)| p.clone())
        .collect();
    let paths = CommandPaths::of(&paths);
    let project = Project::load(&ProjectOptions {
        paths: &paths.analyzed,
        config: args.config.as_deref(),
        working_dir: None,
        target_version: args.target_version.as_deref(),
        ..ProjectOptions::default()
    })?;
    warn_files_not_analyzed(&paths, &project, OutputFormat::Full);
    let spinner = Spinner::start(format!(
        "Analyzing {}",
        counted(project.files.len(), "file")
    ));
    let index = project.index(IndexFacts::snapshot());
    let units = project.units();
    // The effect summaries are written for `MUT103` as the configuration enables it.
    let effects = selection(&Selectors::default(), &project)?.is_enabled("MUT103");
    let layout = ProjectLayout {
        root: &project.env.root,
        modules: &project.env.layout,
    };
    let snap = SummarySnapshot::build(&units, &index, layout, &project.env.cfg, effects);
    drop(spinner);
    if args.write {
        let path = project.env.root.join(SNAPSHOT_FILE);
        if !project.errors.is_empty() {
            failure::print(
                OutputFormat::Full,
                &not_written("summary snapshot", &path, project.errors.len()),
            );
            let problems = failure::of_unanalyzed(&project.errors);
            return finish(OutputFormat::Full, &problems, ExitCode::from(2));
        }
        let imports = project.import_candidates(&index);
        let (left_out, complete) =
            imports_left_out(&project, recommend::MAX_CENSUS_ENTRIES, &imports)?;
        if !complete {
            return Err(Problem::new(format!(
                "summary snapshot `{}` not written: the check for project modules that PATHS leave out could not finish (the project has more than {} entries below its root); the records could miss the effects reached through them",
                path.display(),
                recommend::MAX_CENSUS_ENTRIES
            ))
            .help(format!(
                "name the directories the analyzed files import from too, or write from the project root `{}`",
                shown_root(&project.env.root)
            ))
            .docs(Docs::Snapshots)
            .into());
        }
        if !left_out.is_empty() {
            return Err(Problem::new(format!(
                "summary snapshot `{}` not written: the analyzed files import {} project module(s) that PATHS leave out: {}; the records would miss the effects reached through them",
                path.display(),
                left_out.len(),
                shown_modules(&left_out, &project.env.root)
            ))
            .help(format!(
                "name their directories too, or write from the project root `{}`",
                shown_root(&project.env.root)
            ))
            .docs(Docs::Snapshots)
            .into());
        }
        let written = snap.functions.as_ref().map_or(0, BTreeMap::len);
        // A run over part of the project knows nothing of the other modules' functions: it
        // decides the records of the modules it analyzed and keeps the others.
        let snap = if project.scope().covered()("") || !path.exists() {
            snap
        } else {
            snap.keeping(
                SummarySnapshot::load(&path)?,
                project.scope().covers_module(),
            )
        };
        snap.save(&path)?;
        let effects = (snap.functions.as_ref()).map_or(String::new(), |functions| {
            let kept = kept_note(functions.len() - written);
            format!(", {} function(s){kept}", functions.len())
        });
        eprintln!(
            "{}",
            stderr_styles(args.color.color).heading(format_args!(
                "Wrote summary snapshot {} ({} public module(s){effects}).",
                path.display(),
                snap.api.modules.len(),
            ))
        );
    } else {
        print!("{}", snap.to_json());
    }
    finish(
        OutputFormat::Full,
        &failure::of_unanalyzed(&project.errors),
        ExitCode::SUCCESS,
    )
}

/// The records a write over part of the project kept, as the end of its summary line.
fn kept_note(kept: usize) -> String {
    if kept == 0 {
        String::new()
    } else {
        format!(", {kept} kept from modules the run did not analyze")
    }
}

/// Why a run that could not analyze every file keeps the `what` at `path` as it is: written
/// from the other files, it would drop the entries of the failed ones, and a later run would
/// compare them against nothing.
pub(crate) fn not_written(what: &str, path: &Path, failed: usize) -> Problem {
    let docs = if what == "baseline" {
        Docs::Baselines
    } else {
        Docs::Snapshots
    };
    Problem::new(format!(
        "{what} `{}` not written: {failed} file(s) could not be analyzed",
        path.display()
    ))
    .help("fix the files listed below, or exclude them with `extend-exclude`, then run again")
    .docs(docs)
}

/// The last line of a text run, with the number of file errors it reports and whether an error
/// it printed above fails it (a contract entry that matches nothing, a baseline entry that
/// matches no report, a refused baseline update); `touched` is the number of analyzed files
/// `--touched` names. Only a run of everything that passes says that all checks passed: a run
/// over touched files says what it looked at, every regression with a baseline, and the reports
/// that touch the files without one.
/// `files`: the files analyzed, and those that do not parse or decode, which a run over the
/// whole of them checked too (each has its report). `baseline`: its path and the reports its
/// entries hold back, which a run that passes names, so that it does not read as clean.
/// `checked`: what the run checked ([`checked_note`]), which a run that shows nothing starts
/// with, so that its first line says what heki looked for, not that the code is right.
#[allow(clippy::too_many_arguments)]
fn summary(
    diags: &[Diagnostic],
    errors: usize,
    failed: bool,
    (files, unparsed): (usize, usize),
    baseline: Option<(&Path, usize)>,
    touched: Option<usize>,
    checked_rules: &str,
    styles: &Stylesheet,
) {
    let what = if baseline.is_some() {
        "Ratchet regression(s)"
    } else {
        "diagnostic(s)"
    };
    let found = diags.len();
    let count = |severity| diags.iter().filter(|d| d.severity == severity).count();
    let (error_count, warning_count) = (count(Severity::Error), count(Severity::Warning));
    let heuristic = (diags.iter())
        .filter(|d| d.certainty == Certainty::Heuristic)
        .count();
    let heuristic = match heuristic {
        0 => String::new(),
        n => format!(" ({n} heuristic)"),
    };
    let checked = files + unparsed;
    let scope = match touched.filter(|_| baseline.is_none()) {
        None => format!("in {checked} file(s)"),
        Some(touched) => format!("for {touched} touched file(s) ({files} file(s) analyzed)"),
    };
    let line = match (found, errors, failed, touched) {
        (0, 0, false, None) => match baseline {
            Some((path, held)) if held > 0 => format!(
                "{checked_rules}: no reports besides the {held} recorded in {}.",
                shown_path(path).display()
            ),
            _ => format!("{checked_rules}: no reports."),
        },
        // Only warnings: the line says what was checked, as a run with no report does.
        (_, 0, false, None) if baseline.is_none() && error_count == 0 => {
            format!("{checked_rules}: no errors, {warning_count} warning(s){heuristic}.")
        }
        (0, 0, false, Some(_)) if baseline.is_some() => format!("No Ratchet regressions {scope}."),
        (0, 0, false, Some(touched)) => format!(
            "No reports in or through {touched} touched file(s) ({files} file(s) analyzed)."
        ),
        (0, 0, true, _) => format!("Found 0 {what} {scope}; the errors above fail the run."),
        (0, errors, failed, _) => {
            let notices = if failed {
                ", and the errors above fail the run"
            } else {
                ""
            };
            format!("Found 0 {what} {scope}; {errors} file(s) could not be analyzed{notices}.")
        }
        (found, errors, _, _) => {
            let unanalyzed = match errors {
                0 => String::new(),
                n => format!("; {n} file(s) could not be analyzed"),
            };
            let line = match baseline {
                Some(_) => format!(
                    "{} {}{heuristic}{unanalyzed}.",
                    styles.heading(format!("Found {found} {what} {scope}:")),
                    styles.severity_counts(error_count, warning_count, ", "),
                ),
                None => format!(
                    "{} {} {scope}{heuristic}{unanalyzed}.",
                    styles.heading("Found"),
                    styles.severity_counts(error_count, warning_count, " and "),
                ),
            };
            eprintln!("{line}");
            return;
        }
    };
    eprintln!("{}", styles.heading(line));
}

/// The note of a run over touched files without a baseline that leaves out `not_shown` reports
/// failing it at its `fail-on`, in every format.
fn not_shown_note(not_shown: usize, fmt: OutputFormat) {
    if not_shown > 0 {
        log!(
            fmt,
            "note: {not_shown} report(s) that would fail the run are not shown, as they do not touch the touched files; run `heki check` without `--touched` to see them"
        );
    }
}

/// After the summary of the full text format: where each reported rule is explained, one aligned
/// row per rule: its code, its name, the `heki rule` command, and its page.
pub(crate) fn rule_pages(diags: &[Diagnostic], styles: &Stylesheet) {
    let rules: BTreeMap<&str, &str> = diags
        .iter()
        .map(|d| (d.rule_code.as_str(), d.rule_slug.as_str()))
        .collect();
    let rows: Vec<Vec<(Cell, String)>> = (rules.into_iter())
        .map(|(code, slug)| {
            // A report of no rule (`invalid-syntax`, the reports on suppression comments) has no
            // `heki rule` page: its name, if it has one besides its code, and the page only.
            let name = if code == slug { "" } else { slug };
            let command = match heki_rules::find_rule(code) {
                Some(_) => format!("heki rule {code}"),
                None => String::new(),
            };
            vec![
                (Cell::RuleCode, code.to_owned()),
                (Cell::Plain, name.to_owned()),
                (Cell::Dim, command),
                (Cell::Dim, heki_env::problem::rule_page(slug)),
            ]
        })
        .collect();
    print_part(styles.rows(&rows));
}

/// After the summary of a text format: the reports it shows that do not fail the run at `fail_on`
/// ([`heki_rules::not_failing_note`]); `baseline` when the reports shown are Ratchet regressions.
fn not_failing_hint(diags: &[Diagnostic], fail_on: Severity, baseline: bool) -> Option<String> {
    let passing = diags.iter().filter(|d| !d.fails_run(fail_on)).count();
    (fail_on == Severity::Error && passing > 0).then(|| {
        let which = if baseline {
            "regression(s)"
        } else {
            "report(s) shown now"
        };
        heki_rules::not_failing_note(passing, which)
    })
}

/// What a run that shows nothing checked ([`heki_rules::checked_line`]): the analyzed files and
/// their functions, and the rules that ran without a contract. A rule comparing with the summary
/// snapshot runs only when the run has one.
fn checked_note(analyzed: &Analyzed) -> String {
    let rules: Vec<&heki_rules::RuleMeta> = (heki_rules::CORE_RULES.iter())
        .filter(|r| {
            r.activation != heki_rules::Activation::Contract
                && analyzed.selection.is_enabled(r.code)
                && (analyzed.snapshot || !SNAPSHOT_RULES.contains(&r.code))
        })
        .collect();
    let contracts = analyzed.project.env.cfg.declares_contracts();
    heki_rules::checked_line(
        analyzed.project.files.len(),
        analyzed.found.functions,
        &rules,
        contracts,
    )
}

/// Write one line to stderr. GitHub Actions reads every line of a job's log for workflow
/// commands (`::error file=...::`): in `github` output CR and LF are escaped as in annotations,
/// so text from the project (a file name, a baseline entry, an error message) never starts a
/// line of its own.
pub(crate) fn log_line(format: OutputFormat, line: &str) {
    crate::progress::hidden(|| {
        if matches!(format, OutputFormat::Github) {
            eprintln!("{}", github_escape(line));
        } else {
            eprintln!("{line}");
        }
    });
}

/// Syntax / read errors make the run fail with exit code 2 after the report.
pub(crate) fn finish(format: OutputFormat, errors: &[Problem], code: ExitCode) -> Result<ExitCode> {
    for e in errors {
        failure::print(format, e);
    }
    Ok(if errors.is_empty() {
        code
    } else {
        ExitCode::from(2)
    })
}

/// `f` as `heki_diagnostics` renders it.
pub(crate) fn format_of(f: OutputFormat) -> heki_diagnostics::OutputFormat {
    match f {
        OutputFormat::Full => heki_diagnostics::OutputFormat::Full,
        OutputFormat::Concise => heki_diagnostics::OutputFormat::Concise,
        OutputFormat::Json => heki_diagnostics::OutputFormat::Json,
        OutputFormat::Github => heki_diagnostics::OutputFormat::Github,
        OutputFormat::Sarif => heki_diagnostics::OutputFormat::Sarif,
    }
}

/// One place an attribute hook is bound after a class body ([`heki_rules::attr_hook_notes`]), as
/// `heki check` and `heki assumptions` name it.
pub(crate) struct HookPlace {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub qualname: String,
    pub note: heki_rules::AttrHookNote,
}

/// The places of [`heki_rules::attr_hook_notes`] in the files of `indexed`, from the line and
/// function indexes of each file built once for all its notes.
pub(crate) fn hook_places(indexed: &Indexed) -> Vec<HookPlace> {
    let files: FxHashMap<_, _> = (indexed.project.files.iter())
        .map(|f| (f.path.as_path(), f))
        .collect();
    hook_places_in(&indexed.index, &|path, place| {
        files.get(path).map(|f| place(&f.source, &f.ir))
    })
}

/// The line, column, and innermost function of each note of a file, in the order of the notes.
type Places = Vec<(u32, u32, String)>;

/// What a note's place takes of the file it is in: its text and IR.
pub(crate) type PlaceOf<'p> = dyn FnMut(&str, &heki_ir::ModuleIr) -> Places + 'p;

/// [`hook_places`] over `index`, whose files `with_file` gives: it calls the function it is
/// given with the text and IR of the file at a path, and `None` for a file it does not have.
pub(crate) fn hook_places_in(
    index: &heki_effect::ProjectIndex,
    with_file: &dyn Fn(&Path, &mut PlaceOf<'_>) -> Option<Places>,
) -> Vec<HookPlace> {
    let notes = heki_rules::attr_hook_notes(index);
    let mut starts_by_path: FxHashMap<&Path, Vec<u32>> = FxHashMap::default();
    for note in &notes {
        (starts_by_path.entry(note.path.as_path()).or_default()).push(note.start);
    }
    // The line, column, and innermost function of each note of a file, in the order of the
    // notes.
    let mut places: FxHashMap<PathBuf, std::vec::IntoIter<(u32, u32, String)>> =
        FxHashMap::default();
    for (path, starts) in starts_by_path {
        let mut place = |source: &str, ir: &heki_ir::ModuleIr| {
            let lines = LineIndex::from_source(source);
            let functions = heki_rules::project::FunctionLines::of(ir, &lines);
            (starts.iter())
                .map(|&start| {
                    let (line, column) = lines.line_col(start);
                    (line, column, functions.innermost(line).to_owned())
                })
                .collect()
        };
        if let Some(found) = with_file(path, &mut place) {
            places.insert(path.to_path_buf(), found.into_iter());
        }
    }
    (notes.into_iter())
        .filter_map(|note| {
            let (line, column, qualname) = places.get_mut(&note.path)?.next()?;
            Some(HookPlace {
                path: shown_text(&note.path),
                line,
                column,
                qualname,
                note,
            })
        })
        .collect()
}

/// The notes `heki check` prints for the attribute hooks that drop reports of the selected
/// rules among `MUT101` and `MUT111`: per store, one for the classes whose writes every module
/// sees hooked and one for those only test modules see hooked, each naming the rules, the hook,
/// the classes, and the place.
fn attr_hook_notes(indexed: &Indexed) -> Vec<String> {
    attr_hook_notes_of(&indexed.selection, || hook_places(indexed))
}

/// [`attr_hook_notes`] of the rules of `selection` at the places `places` gives.
pub(crate) fn attr_hook_notes_of(
    selection: &RuleSelection,
    places: impl FnOnce() -> Vec<HookPlace>,
) -> Vec<String> {
    let rules: Vec<&str> = (["MUT101", "MUT111"].into_iter())
        .filter(|r| selection.is_enabled(r))
        .collect();
    if rules.is_empty() {
        return Vec::new();
    }
    let verb = if rules.len() == 1 {
        "reports"
    } else {
        "report"
    };
    let rules = rules.join(" and ");
    let quoted = |names: &[String]| {
        let names: Vec<String> = names.iter().map(|c| format!("`{c}`")).collect();
        names.join(", ")
    };
    let mut notes = Vec::new();
    for p in places() {
        let n = &p.note;
        let test_scope = if n.in_tests {
            " (a test module: for the writes of test modules)"
        } else {
            " (handed over in a test module: for the writes of test modules)"
        };
        let groups = [
            (&n.dropped_for, &n.classes, ""),
            (&n.test_dropped_for, &n.test_classes, test_scope),
        ];
        for (dropped_for, classes, scope) in groups {
            if dropped_for.is_empty() {
                continue;
            }
            notes.push(format!(
                "note: {rules} {verb} no write of the attributes of {}: `{}` is bound on {} after its body at {}:{}:{}{scope}",
                quoted(dropped_for),
                n.name,
                quoted(classes),
                p.path,
                p.line,
                p.column
            ));
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A report at `path` with a fix, and a hop of its call chain at each of `related`.
    fn fixable(path: &str, related: &[&str]) -> Diagnostic {
        let span = heki_ast::Span { start: 0, end: 1 };
        Diagnostic {
            path: PathBuf::from(path),
            line: 1,
            column: 1,
            span,
            qualname: "f".to_owned(),
            rule_code: "OPT101".to_owned(),
            rule_slug: "list-quadratic-concat".to_owned(),
            target: "x".into(),
            severity: Severity::Warning,
            certainty: heki_diagnostics::Certainty::Exact,
            consequence: None,
            message: Default::default(),
            help: None,
            evidence: None,
            blocker: None,
            related: related
                .iter()
                .map(|p| heki_diagnostics::RelatedLocation {
                    path: PathBuf::from(p),
                    line: 1,
                    column: 1,
                    span,
                    message: Default::default(),
                })
                .collect(),
            contract_locations: Vec::new(),
            fix: Some(vec![TextEdit {
                span,
                replacement: "y".into(),
            }]),
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        }
    }

    #[test]
    fn unresolved_sites_are_in_path_order_as_shown() {
        // Stored as absolute and relative paths, `<cwd>/z.py` sorts before `a.py`; shown
        // relative, it sorts after it.
        let site = |path: PathBuf| {
            heki_diagnostics::UnresolvedSite::Write(heki_diagnostics::UnresolvedWrite {
                path,
                line: 1,
                column: 1,
                function: "f".to_owned(),
                attribute: None,
                kind: "set_attr".to_owned(),
                span: heki_ast::Span::default(),
            })
        };
        let inside = std::env::current_dir().unwrap().join("z.py");
        let mut report = fixable("a.py", &[]);
        report.unresolved_sites = vec![site(PathBuf::from("a.py")), site(inside)];
        report.unresolved_sites.sort();
        let order = |d: &mut Diagnostic| {
            (d.unresolved_sites.iter_mut())
                .map(|s| s.path_mut().clone())
                .collect::<Vec<_>>()
        };
        assert!(order(&mut report)[0].is_absolute());
        let mut diags = [report];
        show_paths(&mut diags, &std::env::current_dir().unwrap());
        assert_eq!(
            order(&mut diags[0]),
            [PathBuf::from("a.py"), PathBuf::from("z.py")]
        );
    }

    #[test]
    fn a_run_over_touched_files_fixes_only_them() {
        // No rule's fixable report has a hop in another file yet, so the binary cannot show one.
        let diags = vec![
            fixable("a.py", &[]),
            fixable("caller.py", &["a.py"]),
            fixable("other.py", &[]),
        ];
        let touched = Touched {
            files: FxHashSet::from_iter([PathBuf::from("a.py")]),
            every_report: false,
            baseline_paths: FxHashSet::default(),
            unknown: Vec::new(),
            unknown_files: Vec::new(),
        };
        let all = |_: &Diagnostic| true;
        let mut shown = diags.clone();
        touched.keep(&mut shown, false);
        let (by_path, not_touched) = fixes_to_apply(&shown, Some(&touched), &all);
        assert_eq!(
            by_path.keys().copied().collect::<Vec<_>>(),
            [Path::new("a.py")]
        );
        assert_eq!(not_touched, 1);
        let (by_path, not_touched) = fixes_to_apply(&diags, None, &all);
        assert_eq!(by_path.len(), 3);
        assert_eq!(not_touched, 0);
        let (by_path, _) = fixes_to_apply(&diags, None, &|d: &Diagnostic| d.related.is_empty());
        assert_eq!(by_path.len(), 2);
        assert_eq!(
            not_touched_note(1),
            "note: 1 fix(es) in files outside the touched ones not applied; name the files to fix them\n"
        );
        assert_eq!(not_touched_note(0), "");
    }

    #[test]
    fn fixes_are_not_written_over_a_save_made_while_fixing() {
        let dir = std::env::temp_dir().join(format!("heki_write_fixed_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (kept, fixed) = (dir.join("kept.py"), dir.join("fixed.py"));
        let file = |path: &Path, original: &str| FixedFile {
            path: path.to_path_buf(),
            original: original.to_owned(),
            fixed: "x.append(i)\n".to_owned(),
            fixes: 1,
        };
        // After the fixes were proven on `x = x + [i]`, an editor saved `kept.py` (a race a
        // process cannot set up portably).
        std::fs::write(&kept, "x = x + [i]  # saved\n").unwrap();
        std::fs::write(&fixed, "x = x + [i]\n").unwrap();
        let files = [file(&kept, "x = x + [i]\n"), file(&fixed, "x = x + [i]\n")];
        let (fixes, written, conflicts) = write_fixed(&files).unwrap();
        assert_eq!((fixes, written), (1, 1));
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].path, kept);
        let problem = heki_env::Explain::explain(&conflicts[0]);
        assert!(
            problem.message.starts_with("changed on disk"),
            "{problem:?}"
        );
        assert_eq!(problem.help, ["run `heki check --fix` again"]);
        assert_eq!(
            std::fs::read_to_string(&kept).unwrap(),
            "x = x + [i]  # saved\n"
        );
        assert_eq!(std::fs::read_to_string(&fixed).unwrap(), "x.append(i)\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
