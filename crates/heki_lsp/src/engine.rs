//! Incremental engine behind `heki server` and `heki check --watch`.
//!
//! Resident state is the configuration, the knowledge bases, per-file metadata, and the
//! `ProjectIndex` (lightweight `FileSummary`s + reverse call graph). IR is built for one file at a
//! time and dropped as soon as its summary and diagnostics are computed.

use heki_diagnostics::{Diagnostic, RatchetBaseline};
use heki_effect::positions::Relocation;
use heki_effect::resolver::DerivedPasses;
use heki_effect::{
    CallSite, DeclKeys, DeclPasses, EntryKey, FileSummary, FuncKey, ProjectIndex, SiteRole,
    UnreadModule, summarize_project_with_reads,
};
pub use heki_rules::Selectors;
use heki_rules::project::{
    ExcludeSet, Facts, FileError, IndexFacts, ParsedFile, Project, ProjectEnv, ProjectError,
    ProjectOptions, RulesRun, data_directories, discovers, exclude_set, parse_source, rel_posix,
    retain_unsuppressed, unread_module,
};
use heki_rules::{
    CHAIN_RULES, ChainFacts, CheckExtras, EXAMPLE_RULES, ExampleOwners, FoldedCount, ModuleUnit,
    ProjectLayout, ProjectShared, RuleSelection, RunTexts, SNAPSHOT_FILE, SNAPSHOT_RULES,
    SelectionError, SentinelTestKey, SharedSites, SnapshotError, StaleWriteKey, SummarySnapshot,
    chain_facts, check_project, circular_failure_files, deep_copy_files, dependency_report_files,
    development_import_files, directories_asked, example_digest, example_digests, family_readers,
    import_cycle_files, kept_removals_in, lazy_setup_files, placed_report_files, sentinel_tests_in,
    stale_writes_by_file,
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error(transparent)]
    Project(ProjectError),
    #[error(transparent)]
    Selection(SelectionError),
    #[error(transparent)]
    Snapshot(SnapshotError),
    #[error(transparent)]
    Rules(heki_rules::RuleConfigError),
    #[error(transparent)]
    Baseline(Box<heki_diagnostics::BaselineError>),
    /// A kept analysis that does not hold what a restore needs.
    #[error("the kept analysis does not fit this run")]
    Restore,
}

impl EngineError {
    /// The Ratchet baseline the load failed on: with the configuration unchanged, only a change
    /// of that file can make the next load succeed.
    pub fn baseline_path(&self) -> Option<PathBuf> {
        match self {
            Self::Baseline(e) => heki_env::Explain::explain(&**e).location.map(|l| l.path),
            _ => None,
        }
    }
}

impl heki_env::Explain for EngineError {
    fn explain(&self) -> heki_env::Problem {
        match self {
            Self::Project(e) => e.explain(),
            Self::Selection(e) => e.explain(),
            Self::Snapshot(e) => e.explain(),
            Self::Rules(e) => e.explain(),
            Self::Baseline(e) => e.explain(),
            Self::Restore => heki_env::Problem::new(self.to_string()),
        }
    }
}

/// The files of a project root whose change reloads the whole workspace: the configuration, the
/// `hatch.toml` whose workspace members are source roots, pytest's settings files
/// (`heki_env::PYTEST_SETTINGS_FILES`), and the summary snapshot (`MUT103`, `IMP107`).
pub const CONFIG_FILES: &[&str] = &[
    "pyproject.toml",
    "heki.toml",
    ".heki.toml",
    "hatch.toml",
    "pytest.toml",
    ".pytest.toml",
    "pytest.ini",
    ".pytest.ini",
    "tox.ini",
    "setup.cfg",
    SNAPSHOT_FILE,
];

/// Counters exposed through the `heki/stats` request (Early Cutoff verification).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EngineStats {
    /// Files in the index.
    pub indexed_files: usize,
    /// Re-analyses of edited / saved files.
    pub edited_reanalyses: usize,
    /// Re-analyses of *other* files (affected callers, declaration dependents).
    pub dependent_reanalyses: usize,
    /// Judgments of the rules over the whole index after a change of the index: one per edit,
    /// and one per round of the re-analyses an edit queues, however many files a round takes.
    pub shared_judgments: usize,
    /// Outcome of the last edit: a final summary changed (`false`: Early Cutoff, or an edit
    /// with the text the index took, which only checks the file).
    pub last_summary_changed: bool,
    /// Outcome of the last edit: the module's declarations changed.
    pub last_decls_changed: bool,
    /// Outcome of the last edit: the module's pass-1 declarations changed, which the other
    /// modules' declarations are completed against (`false` for an unchanged text).
    pub last_structure_changed: bool,
}

#[derive(Debug, Clone)]
struct FileMeta {
    module_name: String,
    /// The digest of where the spans of the file that other files' diagnostics can show are in
    /// its text ([`shown_places_digest`]); `None` when that is not known (a restored file whose
    /// text changed since its summary was made, kept without it): any places it gets then
    /// count as moved.
    shown_places: Option<u64>,
    /// What the help of contract reports can name of the file's functions, as of its latest
    /// analysis (`heki_rules::example_digest`; 0 for none).
    example_digest: u64,
    /// The digest of the text the file's facts in the index come from ([`text_digest`]);
    /// `None` for a module heki could not read or parse.
    text_digest: Option<u64>,
}

/// The digest [`FileMeta::text_digest`] keeps of a file's text.
/// The digest of `places` ([`shown_places`]) that [`FileMeta`] compares.
fn places_digest(places: &[SitePlace]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    places.hash(&mut hasher);
    hasher.finish()
}

/// The digest of the places in its text `source` of the spans of `file` that other files'
/// diagnostics can show ([`shown_places`]), which a workspace compares when the file is
/// analyzed again: a restored file keeps the one its analysis had ([`RestoredFile`]).
pub fn shown_places_digest(file: &heki_effect::FileSummary, source: &str) -> u64 {
    places_digest(&shown_places(file, source))
}

/// The digest of a file with no places (a module heki could not read or parse).
fn no_places() -> u64 {
    places_digest(&[])
}

fn text_digest(text: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A span, the line and columns of both its ends (`(line, byte column, UTF-16 column)`, as the
/// CLI and the LSP show a related location), and what is there. A span can keep its bytes while
/// its line changes (a comment above it turned into a blank line), and two calls of one length
/// that swap keep every span while each call moves.
type SitePlace = (heki_ast::Span, [(u32, u32, u32); 2], ShownAt);

/// What is at a place other files' diagnostics can show.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum ShownAt {
    /// A call site, with its project callees.
    Call(Vec<FuncKey>),
    /// A call of a function outside the project that an effect boundary forbids.
    ExternalCall(String),
    /// A method's own change of the container a `self` attribute holds.
    Change(String),
    /// A function's own in-place change of the object its parameter holds (the line `MUT110`
    /// names).
    ParamChange(u8),
    /// A function's own comparison of an attribute with an `object()` sentinel (the tests
    /// `MUT118` names), by function, attribute, and sentinel.
    SentinelTest(String, String, String),
    /// An import site, by the function holding it (the steps of import chains).
    Import(String),
    /// A write of shared state made holding a lock (the writes `EFF117` names), by the state.
    LockedWrite(String),
    /// A test a walk makes of the keys or items of a document, by its text, which `MUT209`
    /// quotes in the reports of the mirrors that do not make it.
    WalkTest(String),
    /// Any other place of the file's facts: the reports of other files show its line (where
    /// `EFF112`'s set takes its order), which a comment turned into blank lines moves without
    /// moving a byte.
    Fact,
}

/// The files the selected import rules that read every module's imports report in: `IMP101`'s,
/// `IMP102`'s, `IMP104`'s, `IMP107`'s of a gone module or name, and `IMP302`'s, sorted.
fn import_report_files(
    env: &ProjectEnv,
    selection: &RuleSelection,
    snapshot: Option<&SummarySnapshot>,
    index: &ProjectIndex,
    decls: &heki_effect::ProjectDecls,
) -> Result<Vec<PathBuf>, heki_rules::RuleConfigError> {
    let mut files = Vec::new();
    if selection.is_enabled("IMP101") {
        files.extend(import_cycle_files(&env.cfg, index, decls)?);
    }
    if selection.is_enabled("IMP102") {
        files.extend(circular_failure_files(index, decls));
    }
    let layout = ProjectLayout {
        root: &env.root,
        modules: &env.layout,
    };
    files.extend(dependency_report_files(
        selection, &env.cfg, &env.kb, layout, index, decls,
    ));
    files.extend(development_import_files(
        selection, &env.cfg, layout, index, decls,
    ));
    files.extend(placed_report_files(selection, snapshot, index, decls));
    files.sort();
    files.dedup();
    Ok(files)
}

/// The places in its text `source` of the spans of `file` that other files' diagnostics can
/// show: its call and reference sites and the calls outside the project an effect boundary
/// forbids (the hops of call chains), the changes its methods make to their own containers (the
/// methods `MUT113` names), the in-place changes its functions make to their parameters (the
/// lines `MUT110` names), the comparisons with sentinels its functions make (the tests
/// `MUT118` names), the writes of shared state made holding a lock (`EFF117`'s), its import
/// sites (the steps of import chains), and every other place of its facts.
fn shown_places(file: &heki_effect::FileSummary, source: &str) -> Vec<SitePlace> {
    let lines = heki_ast::LineIndex::from_source(source);
    let place = |offset: u32| {
        let (line, column) = lines.line_col(offset);
        let start = lines.line_start(line).unwrap_or(0) as usize;
        let utf16 = source
            .get(start..offset as usize)
            .map_or(0, |t| t.encode_utf16().count());
        (line, column, u32::try_from(utf16).unwrap_or(u32::MAX))
    };
    let mut changes: Vec<(heki_ast::Span, ShownAt)> = file
        .local_functions
        .values()
        .flat_map(|s| &s.iteration_facts().self_container_change_sites)
        .flat_map(|(attr, spans)| {
            spans
                .iter()
                .map(|span| (*span, ShownAt::Change(attr.clone())))
        })
        .chain(
            file.local_functions
                .values()
                .flat_map(|s| &s.param_inplace_sites)
                .flat_map(|(p, spans)| spans.iter().map(|span| (*span, ShownAt::ParamChange(*p)))),
        )
        .collect();
    changes.extend(
        (file.local_functions.values())
            .flat_map(|s| s.guarded.iter().flat_map(|g| &g.locked_writes))
            .map(|w| (w.span, ShownAt::LockedWrite(w.state.display()))),
    );
    changes.extend(
        file.local_functions
            .iter()
            .flat_map(|(func, s)| s.sentinel_test_sites().map(move |t| (func, t)))
            .map(|(func, t)| {
                let at = ShownAt::SentinelTest(
                    func.qualname.clone(),
                    t.attr.clone(),
                    t.sentinel.clone(),
                );
                (t.span, at)
            }),
    );
    let tests = (file.local_functions.values())
        .filter_map(|s| s.walks.as_deref())
        .flat_map(|w| w.filters.iter().chain(w.returns_test.iter().flatten()))
        .map(|t| {
            let text = source.get(t.span.start as usize..t.span.end as usize);
            (
                t.span,
                ShownAt::WalkTest(text.unwrap_or_default().to_owned()),
            )
        });
    changes.extend(tests);
    changes.sort();
    let calls = file
        .call_sites
        .iter()
        .chain(&file.reference_sites)
        .map(|s| {
            let callees = s.project_callees().iter().map(|bc| bc.callee.clone());
            (s.span, ShownAt::Call(callees.collect()))
        });
    let mut external: Vec<(heki_ast::Span, ShownAt)> = file
        .external_accesses
        .values()
        .flatten()
        .filter(|a| a.kind == heki_effect::AccessKind::Call)
        .map(|a| (a.span, ShownAt::ExternalCall(a.name.clone())))
        .collect();
    external.sort();
    let imports = (file.imports().into_iter().flat_map(|i| &i.sites))
        .map(|site| (site.span, ShownAt::Import(site.qualname.clone())));
    let facts = (file.places().into_iter()).map(|span| (span, ShownAt::Fact));
    calls
        .chain(external)
        .chain(changes)
        .chain(imports)
        .chain(facts)
        .map(|(span, at)| (span, [place(span.start), place(span.end)], at))
        .collect()
}

/// Result of re-analyzing one file.
#[derive(Debug, Clone, Default)]
pub struct EditOutcome {
    pub diagnostics: Vec<Diagnostic>,
    /// Other files whose results may change: callers of changed summaries, files whose summary
    /// or check read changed declarations, files of functions whose callers here changed their
    /// calls, the class families of changed methods, the `MUT108` / `MUT110` reports above
    /// functions whose own in-place changes or calls their call chains walk changed, files whose
    /// diagnostics show places of this file that moved, and every checked file when the project
    /// starts or stops patching `builtins`.
    pub affected: Vec<PathBuf>,
    /// Of the other files whose results may change, those whose summaries the re-analysis
    /// leaves as they are: their checks are made again against the final state, and they are not
    /// in `affected`. [`Workspace::refresh_edited`] takes them with the queue of an edit outside
    /// a round.
    pub rechecked: Vec<PathBuf>,
    /// The heuristic reports of exact rules the check withheld
    /// (`RuleSelection::withhold_heuristic`), set where `diagnostics` come from a check.
    pub withheld: Vec<Diagnostic>,
    /// What the check of a file [`Workspace::refresh_all`] re-analyzed read of its own module
    /// besides the index.
    pub unit: Option<UnitFacts>,
}

/// What `heki check` reads of a module it checks besides the index ([`EditOutcome::unit`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitFacts {
    /// The number of its functions.
    pub functions: usize,
    /// The modules its import statements may load
    /// ([`heki_rules::project::imported_modules`]).
    pub imported: Vec<[Option<String>; 2]>,
}

/// What a check of one file finds ([`Workspace::checked`]), reduced on its own thread to what
/// the engine keeps: checks side by side hold their results until they are kept in path order.
struct Checked {
    /// The diagnostics shown: neither withheld nor in the Ratchet baseline.
    diags: Vec<Diagnostic>,
    /// What the check read of the declarations, as interned ids.
    reads: KeySet,
    /// Whether a report of `heki_rules::CHAIN_RULES` was found, withheld or not.
    chains: bool,
    /// Whether a report of `heki_rules::EXAMPLE_RULES` was found.
    examples: bool,
    /// The heuristic reports of exact rules that were withheld.
    withheld: Vec<Diagnostic>,
    /// The other files the reports point into.
    shown: FxHashSet<PathBuf>,
    /// The rule option error the check failed on, which left it no diagnostics.
    failure: Option<heki_rules::RuleConfigError>,
}

/// What [`Workspace::speculate`] computed for one file against the state before its wave.
struct Speculated {
    parsed: ParsedFile,
    /// The file's summary when the passes hold its declarations, which holds while the
    /// refreshes before it leave the passes and the modules of the index as they were.
    held: Option<FileSummary>,
}

/// What [`Workspace::summarize`] changed.
struct Summarized {
    update: heki_effect::IncrementalUpdate,
    /// What changed in the declarations.
    change: DeclKeys,
    /// The module's pass-1 declarations changed.
    restructured: bool,
    /// Neither the passes nor the modules of the index changed: a summary computed against
    /// the state before still holds.
    decls_kept: bool,
    places_moved: bool,
    examples_moved: bool,
    /// Files whose reports from the rules over the whole index changed.
    shared_changed: Vec<PathBuf>,
}

/// What a re-analysis of one file changed ([`Workspace::analyze`]).
/// The other files a re-analysis affects ([`EditOutcome::affected`]).
struct Affected {
    /// The files whose summaries read what changed.
    reanalyzed: Vec<PathBuf>,
    /// The others, whose checks only may change ([`EditOutcome::rechecked`]).
    rechecked: Vec<PathBuf>,
}

struct Reanalyzed {
    summary_changed: bool,
    decls_changed: bool,
    structure_changed: bool,
    /// As [`Summarized::decls_kept`].
    decls_kept: bool,
}

/// A project file as a re-analysis finds it.
#[derive(Debug)]
pub enum Source {
    /// Its text: an open document's, or the file's on the disk.
    Text(String),
    /// A file heki cannot read (its encoding, its permissions): a module heki knows nothing
    /// about, as for `heki check` ([`Workspace::unreadable`]).
    Unreadable(std::io::Error),
    /// No file any more ([`Workspace::remove`]).
    Gone,
}

impl Source {
    /// The file on the disk, decided by the read alone: only a read that finds no file says it
    /// is gone. Asking whether the path exists after a failed read would answer for another
    /// moment, and on Windows a deleted file stays visible until its last handle closes while
    /// every read of it fails.
    pub fn read(path: &Path) -> Self {
        match heki_ast::read_source(path) {
            Ok(text) => Self::Text(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::Gone,
            Err(e) => Self::Unreadable(e),
        }
    }

    /// The text of the file on the disk; `None` when it cannot be read or is gone.
    pub fn read_text(path: &Path) -> Option<String> {
        Self::read(path).text()
    }

    /// Its text; `None` for a file that cannot be read or is gone.
    pub fn text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::Unreadable(_) | Self::Gone => None,
        }
    }
}

pub struct Workspace {
    pub env: ProjectEnv,
    selection: RuleSelection,
    snapshot: Option<SummarySnapshot>,
    /// The Ratchet baseline the diagnostics are compared with, and its file.
    baseline: Option<(PathBuf, RatchetBaseline)>,
    /// Set when the caller compares every report of the project with the baseline
    /// ([`Self::compare_baseline_by_project`]): the heuristic reports the latest check of each
    /// file withheld, which still match their entries.
    baseline_withheld: Option<FxHashMap<PathBuf, Vec<Diagnostic>>>,
    /// The directories discovery walks (`ProjectOptions::paths`).
    walked: Vec<PathBuf>,
    exclude: ExcludeSet,
    files: BTreeMap<PathBuf, FileMeta>,
    index: ProjectIndex,
    /// Declarations of every indexed module (both passes), updated in place by edits.
    decls: DeclPasses,
    /// What the checks of the current index and declarations share (the reports of the rules
    /// judged over the whole index, the parsed contracts): replaced by every change of either.
    project_shared: ProjectShared,
    /// The judgments the latest checks of the files took, while re-analyses since left the
    /// current state unjudged ([`Self::unjudge_shared`]): the next judgment
    /// ([`Self::judge_changes`]) tells the files whose reports from them changed.
    shared_before: Option<ProjectShared>,
    /// The other files the latest diagnostics of each file point into (related locations):
    /// when an edit moves call sites of one of them, those diagnostics change.
    shown: FxHashMap<PathBuf, FxHashSet<PathBuf>>,
    /// The files whose latest diagnostics include a report of `heki_rules::CHAIN_RULES`: its
    /// call chain walks the own in-place changes and calls of functions in other files
    /// (`heki_rules::ChainFacts`).
    chain_reports: FxHashSet<PathBuf>,
    /// The functions the contracts accept as places to access their targets from (`None`
    /// without an owner or `invalidation` contract).
    example_owners: Option<ExampleOwners>,
    /// The files whose latest diagnostics include a report of `heki_rules::EXAMPLE_RULES`: its
    /// help names allowed functions of any file.
    example_reports: FxHashSet<PathBuf>,
    /// The heuristic reports of exact rules the latest check of each file withheld
    /// (`RuleSelection::withhold_heuristic`).
    withheld: FxHashMap<PathBuf, FoldedCount>,
    /// What the latest check of each file read of the declarations (what its summary read is
    /// in its `FileSummary`).
    check_reads: CheckReads,
    /// The indexed files that may patch `builtins` (they import it or touch `__builtins__`):
    /// while there is one, no module trusts builtin names (Assumption A1(b)).
    patching_builtins: FxHashSet<PathBuf>,
    /// The writes that leave a `@cached_property` stale (`MUT101`'s) in the methods of each file,
    /// as of the file's latest analysis; kept while `MUT111` is selected: the files reading a
    /// property whose writes change need a new check.
    stale_writes: FxHashMap<PathBuf, BTreeSet<StaleWriteKey>>,
    /// The comparisons with `object()` sentinels in the functions of each file, as of the file's
    /// latest analysis; kept while `MUT118` is selected: the files with deep copies need a new
    /// check when they change.
    sentinel_tests: FxHashMap<PathBuf, BTreeSet<SentinelTestKey>>,
    /// The names under which the functions of each file remove a value an object keeps by
    /// name, as of the file's latest analysis; kept while `MUT101` or `MUT111` is selected: the
    /// files of the cached properties of those names need a new check when they change (their
    /// lazy setup steps read whether any function removes them).
    kept_removals: FxHashMap<PathBuf, BTreeSet<String>>,
    /// The files the import rules reading every module's imports report in, as of the latest
    /// analysis ([`import_report_files`]): kept while `IMP101`, `IMP102`, `IMP104`, `IMP107`, or `IMP302`
    /// is selected (`Workspace::note_import_reports`).
    import_report_files: Vec<PathBuf>,
    /// Whether the targets of the project's imports moved since the last `note_import_reports`
    /// ([`ProjectShared::import_targets_differ_from`]).
    import_targets_moved: bool,
    /// What the configured contracts read across functions (`Workspace::affected_by`).
    reach: ContractReach,
    /// The files a change reported as affected that were not analyzed since: their facts may
    /// be out of date whatever their text.
    stale: FxHashSet<PathBuf>,
    /// The files whose summary holds no record of what it read of the declarations (restored
    /// from a run that did not record it, [`Workspace::restore`]): any change of the
    /// declarations may change it.
    unknown_reads: FxHashSet<PathBuf>,
    /// Where the checks mark the allowance entries that allow an access, by judgment, in a
    /// restored workspace whose run reports the unused ones ([`Workspace::restore`]).
    allowance_uses: Option<heki_rules::allowance_uses::AllowanceUses>,
    /// How many re-analyses [`Self::refresh_all`] may make before it stops
    /// ([`Self::refresh_exceeded`]).
    refresh_limit: Option<RefreshLimit>,
    refresh_exceeded: bool,
    /// The rule option error the latest check of each file failed on ([`Self::check_failure`]).
    check_failures: BTreeMap<PathBuf, heki_rules::RuleConfigError>,
    stats: EngineStats,
}

/// The final facts of the summaries of a workspace at one time ([`Workspace::mark_summaries`]).
/// Holding each final summary keeps a later store from changing it in place, so a summary still
/// held by the index at the same address holds the same facts.
pub struct SummaryMarks(FxHashMap<PathBuf, FileMarks>);

/// The final summaries of the functions of one file, and its fresh returns.
type FileMarks = (
    Vec<(FuncKey, std::sync::Arc<heki_effect::EffectSummary>)>,
    Option<heki_effect::fresh::FreshReturns>,
);

/// When [`Workspace::refresh_all`] stops: a run that can analyze the project from scratch
/// instead (`heki check` restoring a workspace) stops a refresh that costs about as much.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshLimit {
    /// The files it may re-analyze: it stops as soon as the files it re-analyzed or queued
    /// are more, before it re-analyzes them. The files it checks again only are not counted.
    pub files: usize,
}

/// The tables of a workspace that are read off its index and declarations
/// ([`Workspace::load`], [`Workspace::restore`]).
struct SideTables {
    stale_writes: FxHashMap<PathBuf, BTreeSet<StaleWriteKey>>,
    sentinel_tests: FxHashMap<PathBuf, BTreeSet<SentinelTestKey>>,
    kept_removals: FxHashMap<PathBuf, BTreeSet<String>>,
    import_report_files: Vec<PathBuf>,
}

impl SideTables {
    fn of(
        env: &ProjectEnv,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
        index: &ProjectIndex,
        decls: &heki_effect::ProjectDecls,
    ) -> Result<Self, EngineError> {
        let stale_writes = if selection.is_enabled("MUT111") {
            stale_writes_by_file(index, decls, &env.kb, |_| true)
        } else {
            FxHashMap::default()
        };
        let sentinel_tests = if selection.is_enabled("MUT118") {
            index
                .files
                .keys()
                .map(|path| (path.clone(), sentinel_tests_in(index, path)))
                .filter(|(_, tests)| !tests.is_empty())
                .collect()
        } else {
            FxHashMap::default()
        };
        let kept_removals = if kept_values(selection) {
            index
                .files
                .keys()
                .map(|path| (path.clone(), kept_removals_in(index, path)))
                .filter(|(_, names)| !names.is_empty())
                .collect()
        } else {
            FxHashMap::default()
        };
        let import_report_files = import_report_files(env, selection, snapshot, index, decls)
            .map_err(EngineError::Rules)?;
        Ok(Self {
            stale_writes,
            sentinel_tests,
            kept_removals,
            import_report_files,
        })
    }
}

/// The module name and the path of each of `files`.
fn modules_of(files: &BTreeMap<PathBuf, FileMeta>) -> impl Iterator<Item = (&str, &Path)> {
    (files.iter()).map(|(path, meta)| (meta.module_name.as_str(), path.as_path()))
}

/// What the configured contracts of `cfg` read across functions.
fn contract_reach(cfg: &heki_env::HekiConfig, selection: &RuleSelection) -> ContractReach {
    ContractReach {
        owners: !cfg.write_owners.is_empty()
            || !cfg.read_owners.is_empty()
            || !cfg.call_owners.is_empty()
            || !cfg.invalidation.is_empty(),
        calls: !cfg.call_owners.is_empty()
            || cfg
                .effect_boundaries
                .iter()
                .any(|b| !b.forbid_calls.is_empty() || b.unresolved.as_deref() == Some("report")),
        ecosystem_calls: !cfg.effect_boundaries.is_empty(),
        import_walks: heki_rules::walks_imports(cfg, selection),
    }
}

/// One file of the index of a run that kept its analysis ([`Workspace::restore`]).
pub struct RestoredFile {
    /// Its summary, with its final facts.
    pub summary: FileSummary,
    /// Whether the summary holds what it read of the declarations.
    pub summary_reads: bool,
    /// The text the summary was made of; `None` when that is not known (the file changed since)
    /// or for a module heki could not read or parse.
    pub text: Option<String>,
    /// Whether it may patch `builtins` ([`ParsedFile::patches_builtins`]).
    pub patches_builtins: bool,
    /// The digest of its shown places in the text its summary was made of
    /// ([`shown_places_digest`], [`Workspace::shown_places`]); `None` when it was not kept, and
    /// then they are read off `text` when that is known.
    pub shown_places: Option<u64>,
    /// What the help of contract reports can name of its functions as of its summary
    /// (`heki_rules::example_digest`, [`Workspace::example_digest`]).
    pub example_digest: u64,
    /// What its check found, or `None` for a module heki could not read or parse.
    pub check: Option<RestoredCheck>,
}

/// What the check of a file of a restored run found, before the Ratchet baseline.
pub struct RestoredCheck {
    pub diags: Vec<Diagnostic>,
    /// The heuristic reports of exact rules it withheld.
    pub withheld: Vec<Diagnostic>,
    /// What it read of the declarations; `None` when that was not recorded.
    pub reads: Option<DeclKeys>,
}

/// What [`Workspace::restore`] takes besides the configuration: the analysis a run kept.
pub struct Restored {
    pub files: Vec<RestoredFile>,
    /// Pass 1 of the declarations of the modules where it is not the projection of their
    /// completed ones ([`DeclPasses::of_passes`]).
    pub pass1: FxHashMap<String, std::sync::Arc<heki_effect::resolver::ModuleDecls>>,
    /// The reports of the rules judged over the whole index, by rule and file
    /// ([`ProjectShared::restored`]).
    pub shared: Vec<FxHashMap<PathBuf, Vec<Diagnostic>>>,
    /// The indexes both passes of the declarations derive from their modules
    /// ([`DeclPasses::of_passes_derived`]).
    pub derived: DerivedPasses,
}

/// Whether `selection` runs a rule reading the kept-value facts (`MUT101`, `MUT111`).
fn kept_values(selection: &RuleSelection) -> bool {
    selection.is_enabled("MUT101") || selection.is_enabled("MUT111")
}

/// What the latest check of each file read of the declarations ([`DeclKeys`]). A check reads
/// about every module and class of the project, so the keys would grow with the number of files
/// times the number of declarations: every key is numbered once, and a file keeps the numbers of
/// the keys its check read.
#[derive(Debug, Default)]
struct CheckReads {
    /// Key ids by the hash of the key, and the hashes by id. Checks running side by side
    /// number their keys into it.
    ids: Mutex<(FxHashMap<u64, u32>, Vec<u64>)>,
    files: FxHashMap<PathBuf, KeySet>,
}

impl CheckReads {
    /// The ids of `keys`, giving each key read for the first time the next id.
    fn intern(&self, keys: &DeclKeys) -> KeySet {
        let read = {
            let mut table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
            let (ids, hashes) = &mut *table;
            (keys.hashes().iter())
                .map(|&hash| {
                    *ids.entry(hash).or_insert_with(|| {
                        hashes.push(hash);
                        (hashes.len() - 1) as u32
                    })
                })
                .collect()
        };
        KeySet::new(read)
    }

    fn insert(&mut self, path: PathBuf, read: KeySet) {
        self.files.insert(path, read);
    }

    fn remove(&mut self, path: &Path) {
        self.files.remove(path);
    }

    /// Every file with a recorded check.
    fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    /// The files whose latest check read a key of `change` (a key no check read has no id),
    /// and those whose reads were not recorded, when `change` is not empty.
    fn reading<'a>(&'a self, change: &DeclKeys) -> impl Iterator<Item = &'a PathBuf> + 'a {
        let table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let changed: Vec<u32> = (change.hashes().iter())
            .filter_map(|hash| table.0.get(hash).copied())
            .collect();
        let any = !change.is_empty();
        self.files
            .iter()
            .filter(move |(_, read)| match read {
                KeySet::All => any,
                read => changed.iter().any(|&id| read.contains(id)),
            })
            .map(|(path, _)| path)
    }

    /// What the latest check of the file at `path` read; `None` when its reads were not
    /// recorded or it has no check.
    fn keys_of(&self, path: &Path) -> Option<DeclKeys> {
        let read = self.files.get(path)?;
        if *read == KeySet::All {
            return None;
        }
        let table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let hashes = read.ids().into_iter().map(|id| table.1[id as usize]);
        Some(DeclKeys::from_hashes(hashes.collect()))
    }
}

/// A set of key ids: a bitset when that is smaller (a check that read most keys), else the
/// sorted ids. `All` is every key, for a check whose reads were not recorded (a restored one a
/// run without recording made): any change of the declarations may change it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeySet {
    Sparse(Box<[u32]>),
    Dense(Box<[u64]>),
    All,
}

impl KeySet {
    fn new(mut ids: Vec<u32>) -> Self {
        ids.sort_unstable();
        let words = ids.last().map_or(0, |&max| max as usize / 64 + 1);
        if words * 2 < ids.len() {
            let mut bits = vec![0u64; words];
            for id in ids {
                bits[id as usize / 64] |= 1 << (id % 64);
            }
            Self::Dense(bits.into_boxed_slice())
        } else {
            Self::Sparse(ids.into_boxed_slice())
        }
    }

    fn contains(&self, id: u32) -> bool {
        match self {
            Self::Sparse(ids) => ids.binary_search(&id).is_ok(),
            Self::Dense(bits) => bits
                .get(id as usize / 64)
                .is_some_and(|w| w & (1 << (id % 64)) != 0),
            Self::All => true,
        }
    }

    /// The ids of the set, and none for [`Self::All`].
    fn ids(&self) -> Vec<u32> {
        match self {
            Self::Sparse(ids) => ids.to_vec(),
            Self::Dense(bits) => (bits.iter().enumerate())
                .flat_map(|(i, w)| {
                    (0..64)
                        .filter(move |b| w & (1 << b) != 0)
                        .map(move |b| (i * 64 + b) as u32)
                })
                .collect(),
            Self::All => Vec::new(),
        }
    }
}

/// What the configured contracts read across functions besides the summaries of callees.
#[derive(Debug, Clone, Copy, Default)]
struct ContractReach {
    /// An owner contract (`write-owners`, `read-owners`, `call-owners`) or an `invalidation`
    /// contract: whether a function only runs inside allowed callers, or whether every caller
    /// path announces its write, is decided by walking every caller above it, so a change of
    /// the calls of a function can change the reports of everything below it.
    owners: bool,
    /// A contract on calls (`call-owners`, an effect boundary forbidding `calls`): a call of a
    /// target is reported at the callers of the private helper making it, or at a scope function
    /// any number of calls above it, and a call of a function without effects changes no
    /// summary. A strict boundary also reads which objects those calls hand to helpers.
    calls: bool,
    /// An effect boundary: a scope function's report names the ecosystem calls and the
    /// accesses outside the project it reaches any number of calls below (which
    /// `allow-calls` may allow one by one) and counts them, while the summaries keep the
    /// effects with one chain each and no such access.
    ecosystem_calls: bool,
    /// An `import-boundaries` contract walking what its importers import (`reach`), judged by a
    /// selected rule: an importer's report reads the imports of every module its walk reaches,
    /// and the walks share a budget.
    import_walks: bool,
}

/// Per function of one file: its project call sites without positions, and the cached
/// properties it invalidates (see `Workspace::callee_files`).
type CallerView = BTreeMap<FuncKey, (Vec<CallSite>, BTreeSet<String>)>;

/// Per function of one file: what it calls and accesses outside the project code, without
/// positions (see `Workspace::affected_by`).
type EcosystemView = BTreeMap<FuncKey, EcosystemFacts>;

/// What one function calls and accesses outside the project code, without positions.
#[derive(Debug, Default, PartialEq, Eq)]
struct EcosystemFacts {
    /// Its ecosystem (Layer 2) call sites.
    layer2: Vec<CallSite>,
    /// Its accesses outside the project that a contract names.
    accesses: Vec<heki_effect::ExternalAccess>,
}

impl Workspace {
    /// Index every Python file under `paths` (each file's IR is dropped once its summary is made,
    /// before propagation). `overrides` replaces the disk text of open documents. `baseline`
    /// replaces the Ratchet baseline of the configuration (`--baseline`). `facts`:
    /// [`Facts::Inspect`] for the language server, [`Facts::Check`] for `heki check --watch`.
    pub fn load(
        opts: &ProjectOptions<'_>,
        selectors: &Selectors,
        baseline: Option<&Path>,
        facts: Facts,
        texts: &RunTexts<'_>,
    ) -> Result<(Self, Vec<FileError>), EngineError> {
        let project = Project::load(opts).map_err(EngineError::Project)?;
        let patching_builtins = project
            .files
            .iter()
            .filter(|f| f.patches_builtins())
            .map(|f| f.path.clone())
            .collect();
        let (project, parsed) = project.split_parses();
        let env_cfg = &project.env.cfg;
        let selection =
            RuleSelection::resolve(&env_cfg.lint, selectors).map_err(EngineError::Selection)?;
        let snapshot_path = project.env.root.join(SNAPSHOT_FILE);
        let compares = SNAPSHOT_RULES.iter().any(|code| selection.is_enabled(code));
        let snapshot = if compares && snapshot_path.exists() {
            Some(SummarySnapshot::load(&snapshot_path).map_err(EngineError::Snapshot)?)
        } else {
            None
        };
        let baseline_path = baseline
            .map(Path::to_path_buf)
            .or_else(|| env_cfg.baseline.as_ref().map(|b| project.env.root.join(b)));
        let baseline = match baseline_path {
            Some(path) => {
                let recorded = heki_rules::load_baseline(&path)
                    .map_err(|e| EngineError::Baseline(Box::new(e)))?;
                Some((path, recorded))
            }
            None => None,
        };
        let exclude = exclude_set(env_cfg).map_err(EngineError::Project)?;
        let IndexFacts {
            contracts,
            typed_writes,
            opt_in,
        } = IndexFacts::of(
            facts,
            env_cfg,
            &project.env.kb,
            &selection,
            snapshot.as_ref(),
        )
        .map_err(EngineError::Rules)?;
        // Each file's IR and semantic model go as soon as its summary is made.
        let (summaries, mut decls) = summarize_project_with_reads(
            project.files.iter().zip(parsed).collect(),
            |(file, module)| file.input_of(module),
            &project.unread,
            &project.env.kb,
            Some(&project.env.soundness_kb),
            contracts.as_deref(),
            opt_in,
        );
        let unread = project.unread.iter().map(|m| {
            (
                m.path.clone(),
                FileMeta {
                    module_name: m.module_name.clone(),
                    shown_places: Some(no_places()),
                    example_digest: 0,
                    text_digest: None,
                },
            )
        });
        let mut files: BTreeMap<PathBuf, FileMeta> = project
            .files
            .iter()
            .zip(&summaries)
            .map(|(f, summary)| {
                (
                    f.path.clone(),
                    FileMeta {
                        module_name: f.module_name.clone(),
                        shown_places: Some(shown_places_digest(summary, &f.source)),
                        example_digest: 0,
                        text_digest: Some(text_digest(&f.source)),
                    },
                )
            })
            .chain(unread)
            .collect();
        decls.set_data_directories(data_directories(
            &project.env.root,
            &selection,
            snapshot.as_ref(),
            modules_of(&files),
            &|path| opts.removed.is_some_and(|removed| removed.contains(path)),
        ));
        let reach = contract_reach(env_cfg, &selection);
        let example_owners = ExampleOwners::new(env_cfg);
        // Every file's text goes before propagation: only the index stays.
        let Project {
            env,
            files: sources,
            errors,
            ..
        } = project;
        drop(sources);
        let index = ProjectIndex::build_for(summaries, contracts, typed_writes, opt_in);
        // What the help of contract reports names comes from the propagated summaries.
        if let Some(owners) = &example_owners {
            let digests = example_digests(owners, &index);
            for (path, meta) in &mut files {
                meta.example_digest = digests.get(path.as_path()).copied().unwrap_or(0);
            }
        }
        // The options of the rules (contract targets and patterns) are read by every check, and
        // an invalid one fails them all: the workspace fails to load, as `heki check` fails
        // before it reports anything.
        let project_shared = ProjectShared::default();
        let extras = CheckExtras {
            soundness_kb: &env.soundness_kb,
            snapshot: snapshot.as_ref(),
            covered: None,
            decls: Some(decls.completed()),
            project_patches_builtins: Some(false),
            texts: Some(texts),
            open_premises: false,
            layout: ProjectLayout {
                root: &env.root,
                modules: &env.layout,
            },
            runtime: env.runtime,
            allowance_uses: None,
            project_shared: Some(&project_shared),
            sites: None,
        };
        // The check over no file judges the rules over the whole index, which the first checks
        // of files take.
        check_project(&[], &env.cfg, &env.kb, &index, &selection, &extras)
            .map_err(EngineError::Rules)?;
        let completed = decls.completed();
        let SideTables {
            stale_writes,
            sentinel_tests,
            kept_removals,
            import_report_files,
        } = SideTables::of(&env, &selection, snapshot.as_ref(), &index, completed)?;
        let stats = EngineStats {
            indexed_files: index.files.len(),
            ..EngineStats::default()
        };
        Ok((
            Self {
                env,
                selection,
                snapshot,
                baseline,
                walked: opts.paths.to_vec(),
                exclude,
                files,
                index,
                decls,
                project_shared,
                shared_before: None,
                shown: FxHashMap::default(),
                chain_reports: FxHashSet::default(),
                example_owners,
                example_reports: FxHashSet::default(),
                withheld: FxHashMap::default(),
                baseline_withheld: None,
                check_reads: CheckReads::default(),
                patching_builtins,
                stale_writes,
                sentinel_tests,
                kept_removals,
                import_report_files,
                import_targets_moved: false,
                reach,
                stale: FxHashSet::default(),
                unknown_reads: FxHashSet::default(),
                allowance_uses: None,
                refresh_limit: None,
                refresh_exceeded: false,
                check_failures: BTreeMap::new(),
                stats,
            },
            errors,
        ))
    }

    /// The workspace [`Self::load`] would make of the files `restored` holds, from what a run
    /// over them kept (`heki check`'s cache): `env`, `selection`, and `snapshot` are those of
    /// that run, which compared with no Ratchet baseline, `facts` the facts its index read
    /// ([`IndexFacts::of`]), and `paths` the directories it walked. The facts that run did not
    /// record what they read of the declarations for depend on any change of them
    /// ([`RestoredFile::summary_reads`], [`RestoredCheck::reads`]).
    /// With `allowance_uses` (attributed), the checks mark the allowance entries they use, by
    /// judgment. `texts` gives the text of every file.
    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        env: ProjectEnv,
        paths: &[PathBuf],
        selection: RuleSelection,
        snapshot: Option<SummarySnapshot>,
        facts: IndexFacts,
        restored: Restored,
        allowance_uses: Option<heki_rules::allowance_uses::AllowanceUses>,
        texts: &RunTexts<'_>,
    ) -> Result<Self, EngineError> {
        let Restored {
            files: restored_files,
            pass1,
            shared,
            derived,
        } = restored;
        let exclude = exclude_set(&env.cfg).map_err(EngineError::Project)?;
        let IndexFacts {
            contracts,
            typed_writes,
            opt_in,
        } = facts;
        let mut files = BTreeMap::new();
        let mut summaries = Vec::with_capacity(restored_files.len());
        let mut checks = Vec::new();
        let (mut patching_builtins, mut unknown_reads) =
            (FxHashSet::default(), FxHashSet::default());
        for file in restored_files {
            let path = file.summary.path.clone();
            let meta = FileMeta {
                module_name: file.summary.module_name.clone(),
                shown_places: file.shown_places.or_else(|| {
                    (file.text.as_deref()).map(|text| shown_places_digest(&file.summary, text))
                }),
                example_digest: file.example_digest,
                text_digest: file.text.as_deref().map(text_digest),
            };
            files.insert(path.clone(), meta);
            if file.patches_builtins {
                patching_builtins.insert(path.clone());
            }
            if !file.summary_reads {
                unknown_reads.insert(path.clone());
            }
            checks.extend(file.check.map(|check| (path, check)));
            summaries.push(file.summary);
        }
        // The declarations in the order the load's are made in: the owner of a module name
        // several files share last.
        summaries.sort_by(|a, b| {
            heki_effect::module_precedence(&a.path).cmp(&heki_effect::module_precedence(&b.path))
        });
        let modules: Vec<_> = summaries.iter().map(|f| f.decls.clone()).collect();
        let (decls, index) = rayon::join(
            || DeclPasses::of_passes_derived(modules, &pass1, derived),
            || ProjectIndex::of_propagated(summaries, contracts, typed_writes, opt_in),
        );
        let reach = contract_reach(&env.cfg, &selection);
        let example_owners = ExampleOwners::new(&env.cfg);
        let completed = decls.completed();
        let tables = SideTables::of(&env, &selection, snapshot.as_ref(), &index, completed)?;
        let mut ws = Self {
            env,
            selection,
            snapshot,
            baseline: None,
            walked: paths.to_vec(),
            exclude,
            files,
            index,
            decls,
            project_shared: ProjectShared::default(),
            shared_before: None,
            shown: FxHashMap::default(),
            chain_reports: FxHashSet::default(),
            example_owners,
            example_reports: FxHashSet::default(),
            withheld: FxHashMap::default(),
            baseline_withheld: None,
            check_reads: CheckReads::default(),
            patching_builtins,
            stale_writes: tables.stale_writes,
            sentinel_tests: tables.sentinel_tests,
            kept_removals: tables.kept_removals,
            import_report_files: tables.import_report_files,
            import_targets_moved: false,
            reach,
            stale: FxHashSet::default(),
            unknown_reads,
            allowance_uses,
            refresh_limit: None,
            refresh_exceeded: false,
            check_failures: BTreeMap::new(),
            stats: EngineStats::default(),
        };
        ws.stats.indexed_files = ws.index.files.len();
        ws.note_data_directories(&|_| false);
        let extras = ws.check_extras(texts);
        let (env, index) = (&ws.env, &ws.index);
        let project_shared =
            ProjectShared::restored(shared, &env.cfg, &env.kb, index, &ws.selection, &extras);
        ws.project_shared = project_shared.ok_or(EngineError::Restore)?;
        for (path, check) in checks {
            let RestoredCheck {
                diags,
                withheld,
                reads,
            } = check;
            let reads = match reads {
                Some(keys) => ws.check_reads.intern(&keys),
                None => KeySet::All,
            };
            let checked = ws.checked_from(&path, diags, withheld, reads);
            ws.take_check(&path, checked);
        }
        Ok(ws)
    }

    /// What a check of the file at `path` that found `diags` and withheld `withheld` (both
    /// before the Ratchet baseline) keeps, having read `reads`.
    fn checked_from(
        &self,
        path: &Path,
        diags: Vec<Diagnostic>,
        withheld: Vec<Diagnostic>,
        reads: KeySet,
    ) -> Checked {
        let found = || diags.iter().chain(&withheld);
        let chains = found().any(|d| CHAIN_RULES.contains(&d.rule_code.as_str()));
        let examples = found().any(|d| EXAMPLE_RULES.contains(&d.rule_code.as_str()));
        let shown = (diags.iter().flat_map(|d| &d.related))
            .filter(|r| r.path != path)
            .map(|r| r.path.clone())
            .collect();
        Checked {
            diags,
            reads,
            chains,
            examples,
            withheld,
            shown,
            failure: None,
        }
    }

    /// Stop [`Self::refresh_all`] past `limit` ([`Self::refresh_exceeded`]).
    pub fn limit_refresh(&mut self, limit: RefreshLimit) {
        self.refresh_limit = Some(limit);
    }

    /// Whether a refresh stopped at its limit ([`Self::limit_refresh`]): the workspace is out of
    /// date.
    pub fn refresh_exceeded(&self) -> bool {
        self.refresh_exceeded
    }

    /// Why the checks fail: the rule option error the latest check of a file failed on (of the
    /// first such file by path), located in the configuration as `heki check` locates it. An
    /// option that names what the project no longer holds (a `lambda-parameters` pattern whose
    /// classes are gone) fails the checks of the files it reads, which then find nothing, where
    /// `heki check` fails with the error. The error lasts until the checks of those files pass
    /// again or the files leave the project.
    pub fn check_failure(&self) -> Option<heki_env::Problem> {
        let error = self.check_failures.values().next()?;
        let problem = heki_env::Explain::explain(error);
        Some(problem.locate(self.env.config_file.as_deref()))
    }

    /// Check the files whose checks alone can fail on a rule option
    /// ([`heki_rules::modules_checked_against_options`]): the load fails on every other option
    /// error, so [`Self::check_failure`] then says whether `heki check` fails, though the
    /// language server checks only the files it shows.
    pub fn check_option_modules(&mut self, texts: &RunTexts<'_>) {
        let modules = heki_rules::modules_checked_against_options(
            &self.env.cfg,
            &self.index,
            self.decls.completed(),
        );
        let paths: Vec<PathBuf> = (self.files.iter())
            .filter(|(_, meta)| modules.contains(&meta.module_name))
            .map(|(path, _)| path.clone())
            .collect();
        for path in paths {
            // A file that does not parse is a report of its own, as in `heki check`.
            let parsed = texts
                .get(&path)
                .and_then(|f| self.parse(&path, &f.text).ok());
            if let Some(parsed) = parsed {
                self.check(&parsed, texts);
            }
        }
    }

    /// The summary of the file at `path` in the index.
    pub fn summary(&self, path: &Path) -> Option<&FileSummary> {
        self.index.files.get(path)
    }

    /// Whether the summary of the file at `path` holds what it read of the declarations.
    pub fn summary_reads_known(&self, path: &Path) -> bool {
        !self.unknown_reads.contains(path)
    }

    /// What the latest check of the file at `path` read of the declarations; `None` when that
    /// was not recorded or it has no check.
    pub fn check_reads(&self, path: &Path) -> Option<DeclKeys> {
        self.check_reads.keys_of(path)
    }

    /// Pass 1 of the declarations of the module `name` ([`DeclPasses::structural_of`]).
    pub fn structure(&self, name: &str) -> Option<&heki_effect::resolver::ModuleDecls> {
        self.decls.structural_of(name)
    }

    /// The indexes both passes of the declarations derive from their modules
    /// ([`Restored::derived`]).
    pub fn derived_decls(&self) -> DerivedPasses {
        self.decls.derived()
    }

    /// Pass 1 of the declarations of the module `name`, when it is not the projection of its
    /// completed ones ([`DeclPasses::of_passes`]).
    pub fn pass1_differing(
        &self,
        name: &str,
    ) -> Option<std::sync::Arc<heki_effect::resolver::ModuleDecls>> {
        self.decls.pass1_of(name)
    }

    /// The digest of the shown places of the file at `path` in the text of its latest analysis
    /// ([`shown_places_digest`]); `None` when that is not known.
    pub fn shown_places(&self, path: &Path) -> Option<u64> {
        self.files.get(path).and_then(|m| m.shown_places)
    }

    /// What the help of contract reports can name of the functions of the file at `path`, as
    /// of its latest analysis (`heki_rules::example_digest`; 0 for none).
    pub fn example_digest(&self, path: &Path) -> u64 {
        self.files.get(path).map_or(0, |m| m.example_digest)
    }

    /// Whether the file at `path` may patch `builtins`.
    pub fn patches_builtins(&self, path: &Path) -> bool {
        self.patching_builtins.contains(path)
    }

    /// The reports of the rules judged over the whole index in the current state, by rule and
    /// file ([`ProjectShared::reports_by_file`]), or `None` when it is not judged.
    pub fn shared_reports(&self) -> Option<Vec<heki_rules::FileReports<'_>>> {
        self.project_shared.reports_by_file()
    }

    /// Where the checks marked the allowance entries ([`Self::restore`]).
    pub fn allowance_uses(&self) -> Option<&heki_rules::allowance_uses::AllowanceUses> {
        self.allowance_uses.as_ref()
    }

    /// The index of the project's summaries.
    pub fn index(&self) -> &ProjectIndex {
        &self.index
    }

    /// The completed declarations of the project.
    pub fn declarations(&self) -> &heki_effect::ProjectDecls {
        self.decls.completed()
    }

    /// The rules the workspace runs.
    pub fn selection(&self) -> &RuleSelection {
        &self.selection
    }

    /// What the final facts of each file's summary are now, to tell later which of them a
    /// re-analysis of other files changed ([`Self::summaries_changed`]).
    pub fn mark_summaries(&self) -> SummaryMarks {
        let files = self.index.files.iter().map(|(path, file)| {
            let functions: Vec<(FuncKey, std::sync::Arc<heki_effect::EffectSummary>)> =
                (file.functions.iter())
                    .map(|(k, s)| (k.clone(), s.clone()))
                    .collect();
            let fresh = file.opt_in_tables.as_ref().map(|t| t.fresh_returns.clone());
            (path.clone(), (functions, fresh))
        });
        SummaryMarks(files.collect())
    }

    /// The files whose summary is not the one it was when `marks` were taken, the files that
    /// were not in the index then included. A final summary that propagation stored again is a
    /// change even when it holds the same facts.
    pub fn summaries_changed(&self, marks: &SummaryMarks) -> Vec<PathBuf> {
        let changed = self.index.files.iter().filter(|(path, file)| {
            let Some((functions, fresh)) = marks.0.get(*path) else {
                return true;
            };
            let same = functions.len() == file.functions.len()
                && (functions.iter()).all(|(k, s)| {
                    (file.functions.get(k)).is_some_and(|now| std::sync::Arc::ptr_eq(now, s))
                })
                && *fresh == file.opt_in_tables.as_ref().map(|t| t.fresh_returns.clone());
            !same
        });
        let mut out: Vec<PathBuf> = changed.map(|(path, _)| path.clone()).collect();
        out.sort_unstable();
        out
    }

    /// Why the workspace no longer stands for the project and is loaded again: a switch of the
    /// module layout (`src/__init__.py` appearing or disappearing changes every module name
    /// under it, a root `__init__.py` what the imports of the project resolve to).
    pub fn reload_cause(&self) -> Option<&'static str> {
        (heki_effect::resolver::ModuleLayout::detect(&self.env.root, &self.env.cfg)
            != self.env.layout)
            .then_some("the module layout changed")
    }

    pub fn stats(&self) -> &EngineStats {
        &self.stats
    }

    /// The heuristic reports of exact rules the latest checks of the files withheld, counted as
    /// output prints them: reports sharing a root cause across the files folded into one.
    pub fn withheld_heuristic(&self) -> FoldedCount {
        let mut all = FoldedCount::default();
        for count in self.withheld.values() {
            all.add(count);
        }
        all
    }

    /// The files in the index.
    pub fn indexed(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    /// Compare every report of the project with the Ratchet baseline, as `heki check` does,
    /// instead of each file's reports with its entries: the checks from now on give their reports
    /// as found, and the workspace keeps the reports they withhold ([`Self::withheld_reports`]).
    pub fn compare_baseline_by_project(&mut self) {
        self.baseline_withheld = Some(FxHashMap::default());
    }

    /// The Ratchet baseline each file's reports are compared with: none when the caller compares
    /// the whole project ([`Self::compare_baseline_by_project`]).
    fn file_baseline(&self) -> Option<&RatchetBaseline> {
        (self.baseline.as_ref())
            .filter(|_| self.baseline_withheld.is_none())
            .map(|(_, baseline)| baseline)
    }

    /// The Ratchet baseline and its file.
    pub fn baseline(&self) -> Option<(&Path, &RatchetBaseline)> {
        (self.baseline.as_ref()).map(|(path, baseline)| (path.as_path(), baseline))
    }

    /// The heuristic reports the latest checks of the files withheld, kept while the caller
    /// compares the whole project with the baseline ([`Self::compare_baseline_by_project`]).
    pub fn withheld_reports(&self) -> impl Iterator<Item = &Diagnostic> {
        (self.baseline_withheld.iter()).flat_map(|kept| kept.values().flatten())
    }

    /// The rules the checks run, and the settings that judge their reports.
    pub fn rules_run(&self) -> RulesRun<'_> {
        RulesRun {
            selection: &self.selection,
            snapshot: self.snapshot.is_some(),
            lint: &self.env.cfg.lint,
        }
    }

    /// The paths discovery walks.
    pub fn walked(&self) -> &[PathBuf] {
        &self.walked
    }

    /// Each file of the workspace with the module it defines, and whether it was read and
    /// parsed.
    pub fn modules(&self) -> impl Iterator<Item = (&Path, &str, bool)> {
        (self.files.iter()).map(|(path, meta)| {
            (
                path.as_path(),
                meta.module_name.as_str(),
                meta.text_digest.is_some(),
            )
        })
    }

    /// The Ratchet baseline file the diagnostics are compared with: a change of it changes them
    /// all.
    pub fn baseline_path(&self) -> Option<&Path> {
        self.baseline.as_ref().map(|(path, _)| path.as_path())
    }

    /// A Python file the project indexes: one that discovery finds (`collect_files`: ignore
    /// files, hidden directories, and `exclude` leave files out), as `heki check` does.
    pub fn accepts(&self, path: &Path) -> bool {
        self.files.contains_key(path)
            || self
                .walked
                .iter()
                .any(|dir| discovers(dir, &self.env.root, &self.exclude, path))
    }

    fn parse(&self, path: &Path, text: &str) -> Result<ParsedFile, FileError> {
        parse_source(
            path,
            &self.env.root,
            text.to_owned(),
            &self.env.layout,
            self.env.runtime,
            &self.env.cfg.test_files,
        )
    }

    /// Diagnostics of one parsed file against the current index and, as `heki check` reports
    /// them, against the Ratchet baseline; records which other files they point into and what
    /// the check read of the declarations.
    fn check(&mut self, parsed: &ParsedFile, texts: &RunTexts<'_>) -> Vec<Diagnostic> {
        let checked = self.checked(parsed, texts, None);
        self.take_check(&parsed.path, checked).0
    }

    /// What [`Self::check`] finds against the current state, without changing it: files are
    /// checked side by side, sharing the site tables of the state when given
    /// ([`Self::shared_sites`]).
    fn checked(
        &self,
        parsed: &ParsedFile,
        texts: &RunTexts<'_>,
        sites: Option<&SharedSites<'_>>,
    ) -> Checked {
        let unit = parsed.unit();
        self.judge_shared(std::slice::from_ref(&unit), texts);
        let extras = CheckExtras {
            sites,
            ..self.check_extras(texts)
        };
        let (checked, reads) = self.decls.completed().record(|| {
            let mut diags = check_project(
                std::slice::from_ref(&unit),
                &self.env.cfg,
                &self.env.kb,
                &self.index,
                &self.selection,
                &extras,
            )?;
            retain_unsuppressed(&mut diags, [parsed], &self.rules_run());
            Ok(diags)
        });
        let (mut diags, failure) = match checked {
            Ok(diags) => (diags, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        // A withheld report counts: an edit to its call chain can make it exact.
        let chains = diags
            .iter()
            .any(|d| CHAIN_RULES.contains(&d.rule_code.as_str()));
        let examples = diags
            .iter()
            .any(|d| EXAMPLE_RULES.contains(&d.rule_code.as_str()));
        let withheld = self.selection.take_heuristic(&mut diags);
        let shown = diags
            .iter()
            .flat_map(|d| &d.related)
            .filter(|r| r.path != parsed.path)
            .map(|r| r.path.clone())
            .collect();
        // Baseline keys name the file, so the counts of one file are the counts of its keys.
        if let Some(baseline) = self.file_baseline() {
            baseline.keep_file_regressions(&mut diags, &|_| parsed.rel.clone());
        }
        Checked {
            diags,
            reads: self.check_reads.intern(&reads),
            chains,
            examples,
            withheld,
            shown,
            failure,
        }
    }

    /// Keep what a check of the file at `path` found, and give its diagnostics as
    /// [`Self::check`] does, and the heuristic reports it withheld.
    fn take_check(&mut self, path: &Path, checked: Checked) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
        let Checked {
            diags,
            reads,
            chains,
            examples,
            withheld,
            shown,
            failure,
        } = checked;
        if chains {
            self.chain_reports.insert(path.to_path_buf());
        } else {
            self.chain_reports.remove(path);
        }
        if examples {
            self.example_reports.insert(path.to_path_buf());
        } else {
            self.example_reports.remove(path);
        }
        // Most files withhold nothing: they keep no entry.
        if withheld.is_empty() {
            self.withheld.remove(path);
        } else {
            self.withheld
                .insert(path.to_path_buf(), FoldedCount::of(&withheld));
        }
        if let Some(kept) = &mut self.baseline_withheld {
            if withheld.is_empty() {
                kept.remove(path);
            } else {
                kept.insert(path.to_path_buf(), withheld.clone());
            }
        }
        self.shown.insert(path.to_path_buf(), shown);
        self.check_reads.insert(path.to_path_buf(), reads);
        if let Some(e) = failure {
            self.check_failures.insert(path.to_path_buf(), e);
        } else {
            self.check_failures.remove(path);
        }
        (diags, withheld)
    }

    /// What the checks of files against the current index are given besides it.
    fn check_extras<'s>(&'s self, texts: &'s RunTexts<'_>) -> CheckExtras<'s> {
        CheckExtras {
            soundness_kb: &self.env.soundness_kb,
            snapshot: self.snapshot.as_ref(),
            covered: None,
            decls: Some(self.decls.completed()),
            project_patches_builtins: Some(!self.patching_builtins.is_empty()),
            texts: Some(texts),
            open_premises: false,
            layout: ProjectLayout {
                root: &self.env.root,
                modules: &self.env.layout,
            },
            runtime: self.env.runtime,
            allowance_uses: self.allowance_uses.as_ref(),
            project_shared: Some(&self.project_shared),
            sites: None,
        }
    }

    /// The site tables the checks of many files against the current index share, built once
    /// for them ([`SharedSites::of`]).
    fn shared_sites(&self) -> Option<SharedSites<'_>> {
        SharedSites::of(&self.index, &self.env.cfg, &self.selection)
    }

    /// Judge the rules over the whole index for its current state, once, before the checks take
    /// their reports: the checks then record only what they read themselves. The places the
    /// reports show in the files of `units` take their lines from the text given there (an
    /// edited document may not be saved). Whether it judged: a state restored or moved
    /// ([`Self::relocate_shared`]) is not judged again.
    fn judge_shared(&self, units: &[ModuleUnit<'_>], texts: &RunTexts<'_>) -> bool {
        let extras = self.check_extras(texts);
        let (env, index) = (&self.env, &self.index);
        (self.project_shared).judge(units, &env.cfg, &env.kb, index, &self.selection, &extras)
    }

    /// Replace the judgments over the whole index after a change of the index, the declarations,
    /// or the places the reports show (in the files of `units`, as [`Self::judge_shared`]): the
    /// files whose reports from them changed, or every file when the contracts every check takes
    /// parse differently or read an entry two ways differently, and the files `EFF117` may report
    /// in differently ([`Self::note_guarded`]).
    fn rejudge_shared(&mut self, units: &[ModuleUnit<'_>], texts: &RunTexts<'_>) -> Vec<PathBuf> {
        self.unjudge_shared();
        self.judge_changes(units, texts)
    }

    /// Drop the judgments over the whole index after a change of the index, the declarations, or
    /// the places the reports show, keeping the ones the latest checks of the files took until
    /// [`Self::judge_changes`] judges the state: the re-analyses of one round judge it once.
    fn unjudge_shared(&mut self) {
        self.replace_shared(ProjectShared::default());
    }

    /// Move the judgments over the whole index to the new places of `path`, whose facts are the
    /// ones the index held but for where they are in its text (`relocation`), instead of
    /// judging them again: as [`Self::unjudge_shared`], the ones the latest checks took are kept
    /// until [`Self::judge_changes`] tells the files whose reports moved. False when they cannot
    /// move ([`ProjectShared::relocate`]).
    fn relocate_shared(
        &mut self,
        path: &Path,
        relocation: &Relocation,
        texts: &RunTexts<'_>,
    ) -> bool {
        let extras = self.check_extras(texts);
        let (env, index) = (&self.env, &self.index);
        let moved = (self.project_shared).relocate(
            path,
            relocation,
            &env.cfg,
            &env.kb,
            index,
            &self.selection,
            &extras,
        );
        moved.map(|moved| self.replace_shared(moved)).is_some()
    }

    /// Put `now` in place of the current judgments over the whole index, keeping the ones the
    /// latest checks of the files took ([`Self::shared_before`]).
    fn replace_shared(&mut self, now: ProjectShared) {
        let judged = std::mem::replace(&mut self.project_shared, now);
        self.shared_before.get_or_insert(judged);
    }

    /// Judge the state [`Self::unjudge_shared`] left unjudged (in the files of `units`, as
    /// [`Self::judge_shared`]) and give the files whose reports from it differ from the ones
    /// their latest checks took, as [`Self::rejudge_shared`]; none when nothing changed since.
    fn judge_changes(&mut self, units: &[ModuleUnit<'_>], texts: &RunTexts<'_>) -> Vec<PathBuf> {
        let Some(before) = self.shared_before.take() else {
            return Vec::new();
        };
        if self.judge_shared(units, texts) {
            self.stats.shared_judgments += 1;
        }
        let mut changed = if self.project_shared.contracts_differ_from(&before) {
            self.files.keys().cloned().collect()
        } else {
            // The rules over the import graph report only in the files `import_report_files`
            // lists: a target that moved changes the reports of those before and after it, which
            // the update's `note_import_reports` re-checks.
            self.import_targets_moved |= self.project_shared.import_targets_differ_from(&before);
            self.project_shared.files_changed_from(&before)
        };
        changed.extend(self.note_guarded(&before));
        // An effect boundary judges a change in place through an attribute against the other
        // attributes holding the same container, which construction sites anywhere decide.
        if self.selection.is_enabled("EFF201") {
            let moved = self.project_shared.shared_holders_moved_from(&before);
            if !moved.is_empty() {
                changed.extend(self.changing_in_place(&moved));
            }
        }
        changed
    }

    /// The files of the functions changing in place an attribute named in `attrs`, and of every
    /// function above them: an effect boundary reaches a change through the helpers its scope
    /// calls.
    fn changing_in_place(&self, attrs: &std::collections::BTreeSet<String>) -> Vec<PathBuf> {
        let changes = |s: &heki_effect::EffectSummary| {
            (s.typed_field_write_sites.iter()).any(|w| !w.kind.rebinds() && attrs.contains(&w.attr))
        };
        let mut writers: Vec<&FuncKey> = Vec::new();
        let mut out: FxHashSet<PathBuf> = FxHashSet::default();
        for f in self.index.files.values() {
            for (key, summary) in f.functions.iter().chain(&f.local_functions) {
                if changes(summary) {
                    writers.push(key);
                    out.insert(f.path.clone());
                }
            }
        }
        out.extend(self.above_files(&writers));
        out.into_iter().collect()
    }

    /// Diagnostics of `text` as `path` against the current index (the summaries are unchanged).
    pub fn diagnose(&mut self, path: &Path, text: &str, texts: &RunTexts<'_>) -> Vec<Diagnostic> {
        match self.parse(path, text) {
            Ok(parsed) => self.check(&parsed, texts),
            Err(e) => self.file_report(&e),
        }
    }

    /// The report of the file of `error`, which does not parse or decode, as `heki check` shows
    /// it against the Ratchet baseline ([`FileError::diagnostic`]); none for a file that cannot
    /// be read.
    pub fn file_report(&self, error: &FileError) -> Vec<Diagnostic> {
        let mut diags: Vec<Diagnostic> = error.diagnostic().into_iter().collect();
        if let Some(baseline) = self.file_baseline() {
            let rel = rel_posix(&error.path, &self.env.root);
            baseline.keep_file_regressions(&mut diags, &|_| rel.clone());
        }
        diags
    }

    /// Files other than `path` whose latest diagnostics point into `path`.
    fn showing(&self, path: &Path) -> Vec<PathBuf> {
        self.shown
            .iter()
            .filter(|(file, shown)| file.as_path() != path && shown.contains(path))
            .map(|(file, _)| file.clone())
            .collect()
    }

    /// Files whose summary read declarations in `change` (a re-export, a class's methods,
    /// bases, or attribute types, a property getter, a subclass), or holds no record of what it
    /// read: their names may resolve differently now, and their summaries with them. The
    /// summary of every other file depends on its text and what it read only, so it stays.
    fn summaries_reading(&self, change: &DeclKeys) -> FxHashSet<PathBuf> {
        let mut out: FxHashSet<PathBuf> = self
            .index
            .files
            .values()
            .filter(|f| f.decl_reads.intersects(change))
            .map(|f| f.path.clone())
            .collect();
        if !change.is_empty() {
            out.extend(self.unknown_reads.iter().cloned());
        }
        out
    }

    /// What the callees of `path`'s functions see of them: per function, its project call
    /// sites and constructions of project classes, and its references handing one on (without
    /// positions), and the cached properties it invalidates.
    fn caller_view(&self, path: &Path) -> CallerView {
        let mut out = CallerView::new();
        let Some(file) = self.index.files.get(path) else {
            return out;
        };
        for site in file
            .call_sites
            .iter()
            .filter(|s| !s.project_callees().is_empty() || s.constructs.is_some())
            .chain(&file.reference_sites)
        {
            out.entry(site.caller.clone())
                .or_default()
                .0
                .push(site.unplaced());
        }
        for (key, (_, invalidated)) in &mut out {
            *invalidated = self
                .index
                .summary(key)
                .map(|s| s.invalidates_cached.clone())
                .unwrap_or_default();
        }
        out
    }

    /// What the functions of `path` call and access outside the project code
    /// (`EcosystemView`).
    fn ecosystem_view(&self, path: &Path) -> EcosystemView {
        let mut out = EcosystemView::new();
        let file = self.index.files.get(path);
        let unplaced = heki_ast::Span { start: 0, end: 0 };
        for site in file
            .into_iter()
            .flat_map(|f| &f.call_sites)
            .filter(|s| matches!(s.target, heki_effect::CallTarget::Layer2 { .. }))
        {
            out.entry(site.caller.clone())
                .or_default()
                .layer2
                .push(site.unplaced());
        }
        for (func, accesses) in file.into_iter().flat_map(|f| &f.external_accesses) {
            let accesses = accesses.iter().map(|a| heki_effect::ExternalAccess {
                span: unplaced,
                ..a.clone()
            });
            out.entry(func.clone())
                .or_default()
                .accesses
                .extend(accesses);
        }
        out
    }

    /// Files of the functions whose callers changed what they see of them: calls gained, lost,
    /// or bound differently (a function's `MUT201` / `MUT203` reports depend on the contexts
    /// it runs in), or the cached properties a caller invalidates (`MUT101`).
    fn callee_files(&self, before: &CallerView, after: &CallerView) -> Vec<PathBuf> {
        let mut out = FxHashSet::default();
        for caller in before.keys().chain(after.keys()) {
            let (old, new) = (before.get(caller), after.get(caller));
            if old == new {
                continue;
            }
            for (sites, ..) in old.into_iter().chain(new) {
                out.extend(
                    sites
                        .iter()
                        .flat_map(CallSite::project_callees)
                        .filter_map(|bc| self.index.file_of(&bc.callee).map(Path::to_path_buf)),
                );
            }
        }
        out.into_iter().collect()
    }

    /// Files defining classes whose `MUT101` / `MUT107` / `MUT112` / `MUT113` reports read the
    /// summaries of the `changed` methods (class families span modules), or the calls of
    /// `callees` (`MUT113` follows a generator's object through its callers): those of the
    /// functions whose call sites changed, before and after the change.
    fn family_files(&self, changed: &[FuncKey], callees: &[&FuncKey]) -> Vec<PathBuf> {
        let classes = family_readers(
            &self.index,
            self.decls.completed(),
            changed,
            callees,
            self.selection.is_enabled("MUT112"),
        );
        self.index
            .files
            .values()
            .filter(|f| {
                f.decls
                    .classes
                    .keys()
                    .any(|q| classes.contains(&format!("{}.{q}", f.module_name)))
            })
            .map(|f| f.path.clone())
            .collect()
    }

    /// Record whether `path` patches `builtins`; when that changes whether the project does,
    /// every checked file's `OPT` diagnostics may change: returns those files.
    fn note_builtins(&mut self, path: &Path, patches: bool) -> Vec<PathBuf> {
        let before = self.patching_builtins.is_empty();
        if patches {
            self.patching_builtins.insert(path.to_path_buf());
        } else {
            self.patching_builtins.remove(path);
        }
        if before == self.patching_builtins.is_empty() {
            return Vec::new();
        }
        self.check_reads.paths().cloned().collect()
    }

    /// Record the stale writes (`MUT101`'s) in the methods of `path` against the current index;
    /// when they changed, the files reading the cached properties they leave stale (`MUT111`)
    /// may report differently: returns those files.
    fn note_stale_writes(&mut self, path: &Path) -> Vec<PathBuf> {
        if !self.selection.is_enabled("MUT111") {
            return Vec::new();
        }
        let now = stale_writes_by_file(&self.index, self.decls.completed(), &self.env.kb, |p| {
            p == path
        })
        .remove(path)
        .unwrap_or_default();
        let before = if now.is_empty() {
            self.stale_writes.remove(path)
        } else {
            self.stale_writes.insert(path.to_path_buf(), now.clone())
        }
        .unwrap_or_default();
        let props: BTreeSet<&str> = before
            .symmetric_difference(&now)
            .map(|w| {
                w.prop
                    .qualname
                    .rsplit('.')
                    .next()
                    .unwrap_or(&w.prop.qualname)
            })
            .collect();
        if props.is_empty() {
            return Vec::new();
        }
        self.index
            .files
            .values()
            .filter(|f| {
                f.local_functions.values().any(|s| {
                    s.typed_field_read_sites
                        .iter()
                        .any(|r| props.contains(r.attr.as_str()))
                })
            })
            .map(|f| f.path.clone())
            .collect()
    }

    /// Compare what `EFF117` reads of the whole project in `before` and in the current state:
    /// when the states some writer changes holding a lock, those writers, or whether a thread
    /// runs them changed, every file may report differently (a write in any file is reported
    /// against them); when the functions a thread runs, called only holding a lock, or run only
    /// while objects are built changed, their files may, and so may the files of the functions
    /// where the threads running a writer start. Returns those files.
    fn note_guarded(&self, before: &ProjectShared) -> Vec<PathBuf> {
        let (Some(before), Some(now)) = (before.guarded_view(), self.project_shared.guarded_view())
        else {
            return Vec::new();
        };
        if before.guards_differ(now) {
            self.index.files.keys().cloned().collect()
        } else {
            (before.moved_functions(now))
                .filter_map(|k| self.index.file_of(k).map(Path::to_path_buf))
                .collect()
        }
    }

    /// Record the sentinel comparisons in the functions of `path` against the current index; when
    /// they changed, the deep copies `MUT118` reports may report differently: returns the files
    /// with deep copies.
    fn note_sentinel_tests(&mut self, path: &Path) -> Vec<PathBuf> {
        if !self.selection.is_enabled("MUT118") {
            return Vec::new();
        }
        let now = sentinel_tests_in(&self.index, path);
        let before = if now.is_empty() {
            self.sentinel_tests.remove(path)
        } else {
            self.sentinel_tests.insert(path.to_path_buf(), now.clone())
        }
        .unwrap_or_default();
        if before == now {
            return Vec::new();
        }
        deep_copy_files(&self.index)
    }

    /// Record the files `IMP101`, `IMP102`, `IMP104`, `IMP107` (a gone module or name), and `IMP302`
    /// report in against the current index. Their reports read the imports of every module: when some file's imports changed
    /// (`imports_changed`), or those files did, the files reporting before and after need a new
    /// check, and are returned.
    fn note_import_reports(&mut self, imports_changed: bool) -> Vec<PathBuf> {
        let imports_changed = imports_changed || std::mem::take(&mut self.import_targets_moved);
        let now = import_report_files(
            &self.env,
            &self.selection,
            self.snapshot.as_ref(),
            &self.index,
            self.decls.completed(),
        )
        .expect("invalid rule options fail `Workspace::load`");
        let before = std::mem::replace(&mut self.import_report_files, now);
        if !imports_changed && before == self.import_report_files {
            return Vec::new();
        }
        before
            .into_iter()
            .chain(self.import_report_files.iter().cloned())
            .collect()
    }

    /// Record the names under which the functions of `path` remove a kept value by name; when
    /// they changed, the lazy setup steps of the cached properties of those names may change
    /// tier: returns their files.
    fn note_kept_removals(&mut self, path: &Path) -> Vec<PathBuf> {
        if !kept_values(&self.selection) {
            return Vec::new();
        }
        let now = kept_removals_in(&self.index, path);
        let before = if now.is_empty() {
            self.kept_removals.remove(path)
        } else {
            self.kept_removals.insert(path.to_path_buf(), now.clone())
        }
        .unwrap_or_default();
        let changed: BTreeSet<&str> = before
            .symmetric_difference(&now)
            .map(String::as_str)
            .collect();
        if changed.is_empty() {
            return Vec::new();
        }
        lazy_setup_files(&self.index, &changed)
    }

    /// Re-summarize one parsed file: the update, what changed in the declarations, whether the
    /// places other files' diagnostics can show changed ([`shown_places`]), and whether what the
    /// help of contract reports can name of it changed since its latest analysis
    /// (`heki_rules::example_digest`). `held` is the file's summary computed while the passes
    /// held its declarations ([`ProjectIndex::summarize_held`]): the passes stay as they are.
    /// In a round of re-analyses (`in_round`) the judgments over the whole index are left to
    /// its end ([`Self::unjudge_shared`]).
    fn summarize(
        &mut self,
        parsed: &ParsedFile,
        held: Option<FileSummary>,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> Summarized {
        let summary_before = self.index.files.get(&parsed.path).cloned();
        let decls_kept = held.is_some() && summary_before.is_some();
        let out = match held {
            Some(file) => (self.index.update_file(file), DeclKeys::default(), false),
            None => self.index.reanalyze_module_cached(
                &parsed.input(),
                &self.env.kb,
                Some(&self.env.soundness_kb),
                &mut self.decls,
            ),
        };
        // The new summary records what it read of the declarations.
        self.unknown_reads.remove(&parsed.path);
        let places = self
            .index
            .files
            .get(&parsed.path)
            .map_or_else(no_places, |f| shown_places_digest(f, &parsed.source));
        let example_digest = (self.example_owners.as_ref()).map_or(0, |owners| {
            example_digest(owners, &self.index, &parsed.path)
        });
        let before = self.files.insert(
            parsed.path.clone(),
            FileMeta {
                module_name: parsed.module_name.clone(),
                shown_places: Some(places),
                example_digest,
                text_digest: Some(text_digest(&parsed.source)),
            },
        );
        let moved = before
            .as_ref()
            .is_none_or(|b| b.shown_places != self.files[&parsed.path].shown_places);
        let examples_moved = before.map_or(0, |b| b.example_digest) != example_digest;
        self.stats.indexed_files = self.index.files.len();
        let update = &out.0;
        let index_changed = update.summary_changed
            || update.imports_changed
            || !update.changed.is_empty()
            || !update.affected_callers.is_empty()
            || !out.1.is_empty()
            || self.index.files.get(&parsed.path) != summary_before.as_ref();
        // The reports over the whole index hold places, which each check renders from the texts:
        // they change with the index, not with lines that moved. When the file's facts only
        // moved with its text, so do those reports.
        let relocation = (update.relocated.as_ref()).filter(|_| out.1.is_empty() && !out.2);
        let shared_changed = if !index_changed {
            Vec::new()
        } else if let Some(relocation) = relocation
            && self.relocate_shared(&parsed.path, relocation, texts)
        {
            if in_round {
                Vec::new()
            } else {
                self.judge_changes(std::slice::from_ref(&parsed.unit()), texts)
            }
        } else if in_round {
            self.unjudge_shared();
            Vec::new()
        } else {
            self.rejudge_shared(std::slice::from_ref(&parsed.unit()), texts)
        };
        Summarized {
            update: out.0,
            change: out.1,
            restructured: out.2,
            decls_kept,
            places_moved: moved,
            examples_moved,
            shared_changed,
        }
    }

    /// Files of the generators handed to the `changed` functions (`SiteRole::Through`): whether
    /// such a call runs a generator depends on the function iterating the parameter it is
    /// handed, and so do the generator's `MUT201` / `MUT203` reports (it hands them only to
    /// callers that run it).
    fn handed_over_files(&self, changed: &[FuncKey]) -> Vec<PathBuf> {
        let index = &self.index;
        let callers = |p: &FuncKey| index.reverse_call_graph.get(p).into_iter().flatten();
        // The files defining a caller of a changed function, each read once: a function called
        // from thousands of functions of one module would otherwise have that module's sites
        // read once per caller. The sites of a caller are those of the file defining it.
        let files: FxHashSet<&Path> = (changed.iter())
            .flat_map(callers)
            .filter_map(|caller| index.file_of(caller))
            .collect();
        let changed: FxHashSet<&FuncKey> = changed.iter().collect();
        let mut out = FxHashSet::default();
        for path in files {
            let sites = (index.files.get(path).into_iter())
                .flat_map(|file| &file.call_sites)
                .filter(|s| index.file_of(&s.caller) == Some(path));
            for site in sites {
                let SiteRole::Through { via, .. } = &site.role else {
                    continue;
                };
                // A site handing its value through a changed function its caller calls.
                let handed = via.iter().any(|(k, _)| {
                    let calls = |callers: &FxHashSet<FuncKey>| callers.contains(&site.caller);
                    changed.contains(k) && index.reverse_call_graph.get(k).is_some_and(calls)
                });
                if handed {
                    out.extend(
                        (site.project_callees().iter())
                            .filter_map(|bc| index.file_of(&bc.callee).map(Path::to_path_buf)),
                    );
                }
            }
        }
        out.into_iter().collect()
    }

    /// The files an update of the index affects besides the updated file: the files of changed
    /// summaries and of their callers, readers of changed declarations, callees whose callers changed, generators
    /// handed to changed functions, class families whose members changed, the files with
    /// `MUT108` / `MUT110` reports above functions whose chain facts (`chains`, before and
    /// after) changed, and with an effect boundary the files above functions whose ecosystem
    /// calls (`ecosystem`, before and after) changed.
    fn affected_by(
        &self,
        update: &heki_effect::IncrementalUpdate,
        change: &DeclKeys,
        callers: (&CallerView, &CallerView),
        chains: (&ChainFacts, &ChainFacts),
        ecosystem: (&EcosystemView, &EcosystemView),
    ) -> FxHashSet<PathBuf> {
        // The functions whose facts changed include the other members of a call cycle through
        // the file: their own reports (`MUT103` against the snapshot, ...) read them.
        let mut affected: FxHashSet<PathBuf> = update
            .affected_callers
            .iter()
            .chain(&update.changed)
            .filter_map(|k: &FuncKey| self.index.file_of(k).map(Path::to_path_buf))
            .collect();
        affected.extend(self.check_reads.reading(change).cloned());
        affected.extend(self.callee_files(callers.0, callers.1));
        affected.extend(self.handed_over_files(&update.changed));
        // `EFF121` reports at the origins of an entry point's exceptions, in the files below
        // it: a function's changed fact changes the reports at the origins it lets through. One
        // it stops letting through is re-checked by its report, whose related locations hold
        // the calls on the way.
        if self.selection.is_enabled("EFF121") {
            let origins = (update.affected_callers.iter().chain(&update.changed))
                .filter_map(|k| self.index.summary(k)?.raises.as_deref())
                .flat_map(|may| may.classes.values())
                .flat_map(|ways| &ways.ways)
                .map(|way| way.origin.path.clone());
            affected.extend(origins);
        }
        let changed: Vec<&FuncKey> = callers
            .0
            .keys()
            .chain(callers.1.keys())
            .filter(|k| callers.0.get(*k) != callers.1.get(*k))
            .collect();
        let callees: Vec<&FuncKey> = changed
            .iter()
            .flat_map(|k| callers.0.get(*k).into_iter().chain(callers.1.get(*k)))
            .flat_map(|(sites, ..)| sites)
            .flat_map(CallSite::project_callees)
            .map(|bc| &bc.callee)
            .collect();
        affected.extend(self.family_files(&update.changed, &callees));
        if self.reach.owners {
            affected.extend(self.below_files(&changed, callers));
        }
        if self.reach.calls {
            affected.extend(self.above_files(&changed));
        } else if self.reach.ecosystem_calls && self.selection.is_enabled("EFF201") {
            // A boundary that skips unknown calls still judges what a helper does to an
            // object of the class a call hands it: the methods it calls on its parameter, the
            // attributes it reads or writes there, the helpers it hands the object on to, and
            // the items it stores there under a key a parameter holds, which count only beside
            // an object that may be of the class the store is typed with (a member of a union
            // annotation). Compare only calls to those helpers, so a change to an unrelated call
            // in the same function leaves its callers alone.
            let decls = self.decls.completed();
            let index = &self.index;
            let uses_class = |callee: &FuncKey| {
                decls
                    .function_decl(callee)
                    .is_some_and(|d| d.calls_members.is_some() || d.passes_params != 0)
                    || index.summary(callee).is_some_and(|s| {
                        (s.unresolved_access_sites.iter()).any(|a| a.obj_params != 0)
                            || (s.unresolved_write_sites.iter()).any(|w| w.obj_params != 0)
                            || (s.typed_field_write_sites.iter()).any(|w| {
                                w.obj_params != 0 && matches!(w.key_from, EntryKey::Param(_))
                            })
                    })
            };
            let hands_receiver = |site: &&CallSite| {
                (site.project_callees().iter())
                    .any(|bc| !bc.params.is_empty() && uses_class(&bc.callee))
            };
            let changed_receiver = |k: &&FuncKey| {
                let [before, after] = [callers.0, callers.1].map(|view| {
                    view.get(*k)
                        .into_iter()
                        .flat_map(|(sites, _)| sites)
                        .filter(hands_receiver)
                });
                before.ne(after)
            };
            let handing: Vec<_> = changed.iter().copied().filter(changed_receiver).collect();
            affected.extend(self.above_files(&handing));
        }
        if self.reach.import_walks && update.imports_changed {
            affected.extend(self.walking_importers());
        }
        // An effect boundary reads these facts below a scope function, a contract on calls the
        // calls they hold below a private helper too: the reports above a function calling
        // differently change while no summary does.
        if self.reach.ecosystem_calls || self.reach.calls {
            let calling_differently: Vec<&FuncKey> = ecosystem
                .0
                .keys()
                .chain(ecosystem.1.keys())
                .filter(|k| ecosystem.0.get(*k) != ecosystem.1.get(*k))
                .collect();
            affected.extend(self.above_files(&calling_differently));
        }
        // A `MUT108` / `MUT110` call chain ends at the first function whose own body makes the
        // change and walks the calls of the functions before it: when a function moves the
        // change to or from a function it calls, or changes those calls, the chains of the
        // reports above it change while no summary does (and no report appears or disappears).
        let walked: Vec<&FuncKey> = chains
            .0
            .keys()
            .chain(chains.1.keys())
            .filter(|k| chains.0.get(*k) != chains.1.get(*k))
            .collect();
        if !walked.is_empty() && !self.chain_reports.is_empty() {
            let above = self.above_files(&walked);
            affected.extend(above.into_iter().filter(|f| self.chain_reports.contains(f)));
        }
        affected
    }

    /// The files of the modules an `import-boundaries` contract walking imports judges.
    fn walking_importers(&self) -> Vec<PathBuf> {
        let modules = (self.files.iter()).map(|(path, meta)| (meta.module_name.as_str(), path));
        heki_rules::walking_importers(&self.env.cfg, modules)
            .expect("invalid contract options fail `Workspace::load`")
            .into_iter()
            .cloned()
            .collect()
    }

    /// Files of every function below the `changed` callers (their callees before and after
    /// the edit, and transitively the callees of those): the allowed-context walk of the owner
    /// contracts and the announcement walk of `invalidation` contracts read the calls of every
    /// caller above a function.
    fn below_files(
        &self,
        changed: &[&FuncKey],
        callers: (&CallerView, &CallerView),
    ) -> FxHashSet<PathBuf> {
        let mut out = FxHashSet::default();
        if changed.is_empty() {
            return out;
        }
        let mut below: FxHashMap<&FuncKey, Vec<&FuncKey>> = FxHashMap::default();
        for site in self.index.files.values().flat_map(|f| &f.call_sites) {
            below
                .entry(&site.caller)
                .or_default()
                .extend(site.project_callees().iter().map(|bc| &bc.callee));
        }
        let mut queue: Vec<&FuncKey> = changed
            .iter()
            .flat_map(|k| [callers.0.get(*k), callers.1.get(*k)])
            .flatten()
            .flat_map(|(sites, ..)| sites.iter().flat_map(CallSite::project_callees))
            .map(|bc| &bc.callee)
            .collect();
        let mut seen: FxHashSet<&FuncKey> = queue.iter().copied().collect();
        while let Some(func) = queue.pop() {
            out.extend(self.index.file_of(func).map(Path::to_path_buf));
            for next in below.get(func).into_iter().flatten() {
                if seen.insert(next) {
                    queue.push(next);
                }
            }
        }
        out
    }

    /// Files of every function above the `changed` callers on the reverse call graph: their
    /// calls of `call-owners` targets are reported there when they are private helpers, and
    /// effect boundaries reach their calls and methods on their arguments from any scope above.
    fn above_files(&self, changed: &[&FuncKey]) -> FxHashSet<PathBuf> {
        let mut queue: Vec<&FuncKey> = changed.to_vec();
        let mut seen: FxHashSet<&FuncKey> = queue.iter().copied().collect();
        let mut out = FxHashSet::default();
        while let Some(func) = queue.pop() {
            for caller in self
                .index
                .reverse_call_graph
                .get(func)
                .into_iter()
                .flatten()
            {
                if seen.insert(caller) {
                    out.extend(self.index.file_of(caller).map(Path::to_path_buf));
                    queue.push(caller);
                }
            }
        }
        out
    }

    /// Re-analyze an edited file: update its summary (Early Cutoff when no fact changed) and
    /// return its diagnostics plus the other files that need re-analysis. The text the file's
    /// facts already come from, when no change left them out of date, is only checked: a
    /// re-analysis would change nothing.
    pub fn edit(&mut self, path: &Path, text: &str, texts: &RunTexts<'_>) -> EditOutcome {
        if self.holds(path, text) {
            let parsed = (self.parse(path, text)).expect("the index took its facts from this text");
            self.stats.last_summary_changed = false;
            self.stats.last_decls_changed = false;
            self.stats.last_structure_changed = false;
            return EditOutcome {
                diagnostics: self.check(&parsed, texts),
                affected: Vec::new(),
                ..EditOutcome::default()
            };
        }
        let (outcome, update) = self.analyze(path, text, texts);
        if let Some(update) = update {
            self.stats.edited_reanalyses += 1;
            self.stats.last_summary_changed = update.summary_changed;
            self.stats.last_decls_changed = update.decls_changed;
            self.stats.last_structure_changed = update.structure_changed;
        }
        outcome
    }

    /// Whether the facts of `path` in the index come from `text`, and no change since left them
    /// out of date.
    fn holds(&self, path: &Path, text: &str) -> bool {
        !self.stale.contains(path) && self.took(path, text)
    }

    /// Whether the latest analysis of `path` read `text`, the text its facts in the index come
    /// from.
    pub fn took(&self, path: &Path, text: &str) -> bool {
        self.files.get(path).and_then(|m| m.text_digest) == Some(text_digest(text))
    }

    /// Re-analyze a file an edit of another file affects (its callees, the declarations it
    /// resolves names through, or the call sites its diagnostics show changed) in a round of
    /// re-analyses ([`Self::refresh_all`]), with the summary [`Self::speculate`] computed for it
    /// if any. Counted as a re-analysis of another file. What it affects in turn is in the
    /// outcome, and what it changed is the second value (`None` when the file does not parse).
    /// The outcome of a file that parses has no diagnostics yet: the round checks it at its end.
    fn refresh(
        &mut self,
        path: &Path,
        text: &str,
        speculated: Option<Speculated>,
        texts: &RunTexts<'_>,
    ) -> (EditOutcome, Option<Reanalyzed>) {
        let (parsed, summary) = match speculated {
            Some(s) => (s.parsed, s.held),
            None => match self.parse(path, text) {
                Ok(parsed) => (parsed, None),
                Err(e) => {
                    let unread = unread_module(path, &self.env.root, &self.env.layout);
                    let outcome = EditOutcome {
                        diagnostics: self.file_report(&e),
                        affected: self.replace_file(path, Some(unread), true, texts),
                        ..EditOutcome::default()
                    };
                    return (outcome, None);
                }
            },
        };
        let (affected, update) = self.analyze_parsed(&parsed, summary, true, texts);
        self.stats.dependent_reanalyses += 1;
        let outcome = EditOutcome {
            diagnostics: Vec::new(),
            affected: affected.reanalyzed,
            rechecked: affected.rechecked,
            ..EditOutcome::default()
        };
        (outcome, Some(update))
    }

    /// Re-summarize one file and check it. The second value is what changed, or `None` when
    /// the file does not parse: it then stays in the index as a module heki knows nothing about
    /// ([`Self::unreadable`]).
    fn analyze(
        &mut self,
        path: &Path,
        text: &str,
        texts: &RunTexts<'_>,
    ) -> (EditOutcome, Option<Reanalyzed>) {
        let parsed = match self.parse(path, text) {
            Ok(parsed) => parsed,
            Err(e) => {
                let unread = unread_module(path, &self.env.root, &self.env.layout);
                let (affected, update) =
                    self.replace_file_reporting(path, Some(unread), false, texts);
                self.stats.last_summary_changed = update.summary_changed;
                self.stats.last_decls_changed = update.decls_changed;
                self.stats.last_structure_changed = update.structure_changed;
                let outcome = EditOutcome {
                    diagnostics: self.file_report(&e),
                    affected,
                    ..EditOutcome::default()
                };
                return (outcome, None);
            }
        };
        let (affected, update) = self.analyze_parsed(&parsed, None, false, texts);
        let outcome = EditOutcome {
            diagnostics: self.check(&parsed, texts),
            affected: affected.reanalyzed,
            rechecked: affected.rechecked,
            ..EditOutcome::default()
        };
        (outcome, Some(update))
    }

    /// Re-summarize a parsed file, without checking it: the other files the re-analysis
    /// affects, and what changed. `summary` is the file's summary computed against the state
    /// before this re-analysis ([`Self::speculate`]). `in_round` as for [`Self::summarize`].
    fn analyze_parsed(
        &mut self,
        parsed: &ParsedFile,
        summary: Option<FileSummary>,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> (Affected, Reanalyzed) {
        let callers_before = self.caller_view(&parsed.path);
        let chains_before = chain_facts(&self.index, &parsed.path);
        let ecosystem_before = self.ecosystem_view(&parsed.path);
        let summarized = self.summarize(parsed, summary, in_round, texts);
        let callers_after = self.caller_view(&parsed.path);
        let chains_after = chain_facts(&self.index, &parsed.path);
        let ecosystem_after = self.ecosystem_view(&parsed.path);
        let mut affected = self.affected_by(
            &summarized.update,
            &summarized.change,
            (&callers_before, &callers_after),
            (&chains_before, &chains_after),
            (&ecosystem_before, &ecosystem_after),
        );
        affected.extend(summarized.shared_changed.iter().cloned());
        affected.extend(self.note_builtins(&parsed.path, parsed.patches_builtins()));
        affected.extend(self.note_stale_writes(&parsed.path));
        affected.extend(self.note_sentinel_tests(&parsed.path));
        affected.extend(self.note_kept_removals(&parsed.path));
        affected.extend(self.note_import_reports(summarized.update.imports_changed));
        // The reports of other files show places of this file (call chains its call sites,
        // `MUT113` the container changes of its methods, `EFF112` where its sets take their
        // order): when they move, those diagnostics move with them.
        if summarized.places_moved {
            affected.extend(self.showing(&parsed.path));
        }
        // The help of a contract report names the allowed functions of every file.
        if summarized.examples_moved {
            affected.extend(self.example_reports.iter().cloned());
        }
        let mut reanalyzed = self.summaries_reading(&summarized.change);
        reanalyzed.remove(&parsed.path);
        affected.remove(&parsed.path);
        let mut rechecked: Vec<PathBuf> = (affected.into_iter())
            .filter(|p| !reanalyzed.contains(p))
            .collect();
        let mut reanalyzed: Vec<PathBuf> = reanalyzed.into_iter().collect();
        rechecked.sort();
        reanalyzed.sort();
        self.stale.remove(&parsed.path);
        self.stale
            .extend(reanalyzed.iter().chain(&rechecked).cloned());
        let update = Reanalyzed {
            summary_changed: summarized.update.summary_changed,
            decls_changed: !summarized.change.is_empty(),
            structure_changed: summarized.restructured,
            decls_kept: summarized.decls_kept,
        };
        (
            Affected {
                reanalyzed,
                rechecked,
            },
            update,
        )
    }

    /// Re-analyze the `queued` files and, in turn, every file those re-analyses affect, until
    /// none is left. `source_of` reads a file (an open document's text, else the disk); a file
    /// it cannot read stays a module heki knows nothing about, and a file it finds gone leaves
    /// the project. Both give `None` in the result unless a decoding error has a report.
    /// Returns the latest outcome of every file re-analyzed or checked again.
    ///
    /// The files in the queue and those whose summaries read what their re-analyses changed are
    /// re-summarized, without judging the rules over the whole index or checking a file. The
    /// state is then judged once. The other files whose results may change
    /// ([`EditOutcome::rechecked`]) or whose reports from the judgment changed are read for
    /// checking. A lost source among them starts another round with the files it affects.
    /// Once all sources are accounted for, the files are checked side by side against the
    /// final state.
    ///
    /// It ends: re-analyzing a file whose inputs did not change since its last re-analysis
    /// changes nothing and affects no file, and each file's inputs change finitely often.
    pub fn refresh_all(
        &mut self,
        queued: impl IntoIterator<Item = PathBuf>,
        source_of: &dyn Fn(&Path) -> Source,
        texts: &RunTexts<'_>,
    ) -> BTreeMap<PathBuf, Option<EditOutcome>> {
        self.refresh_edited(queued, Vec::new(), source_of, texts)
    }

    /// [`Self::refresh_all`] after edits ([`Self::edit`]): `queued` are the files whose
    /// summaries read what the edits changed, `rechecked` the others whose checks only may
    /// change ([`EditOutcome::rechecked`]), which are checked again without being summarized
    /// again, as `heki check` does for a changed file.
    pub fn refresh_edited(
        &mut self,
        queued: impl IntoIterator<Item = PathBuf>,
        rechecked: impl IntoIterator<Item = PathBuf>,
        source_of: &dyn Fn(&Path) -> Source,
        texts: &RunTexts<'_>,
    ) -> BTreeMap<PathBuf, Option<EditOutcome>> {
        self.refresh_edited_preserving(
            queued,
            rechecked,
            &BTreeSet::new(),
            &BTreeSet::new(),
            source_of,
            texts,
        )
        .0
    }

    /// Like [`Self::refresh_edited`], except check-only refreshes that overlap
    /// `pending_elsewhere` are promoted to full reanalyses unless the file is still in
    /// `debouncing`, returning those skipped paths for their own debounce timers.
    pub fn refresh_edited_preserving(
        &mut self,
        queued: impl IntoIterator<Item = PathBuf>,
        rechecked: impl IntoIterator<Item = PathBuf>,
        pending_elsewhere: &BTreeSet<PathBuf>,
        debouncing: &BTreeSet<PathBuf>,
        source_of: &dyn Fn(&Path) -> Source,
        texts: &RunTexts<'_>,
    ) -> (BTreeMap<PathBuf, Option<EditOutcome>>, Vec<PathBuf>) {
        let mut queue: BTreeSet<PathBuf> = queued.into_iter().collect();
        let mut out: BTreeMap<PathBuf, Option<EditOutcome>> = BTreeMap::new();
        let mut skipped: Vec<PathBuf> = Vec::new();
        // The files to check again against the final state whose summaries stay.
        let mut rechecked: BTreeSet<PathBuf> = rechecked.into_iter().collect();
        // Every file re-analyzed or queued, which the limit bounds.
        let mut reached: FxHashSet<PathBuf> = queue.iter().cloned().collect();
        let files_limit = self.refresh_limit.map_or(usize::MAX, |l| l.files);
        // The text of every file re-analyzed, checked once no file is left.
        let mut unchecked: BTreeMap<PathBuf, String> = BTreeMap::new();
        // The next files in the queue (a wave) are summarized side by side against the state
        // before them, then re-analyzed one at a time in the queue's order, each taking its
        // summary while the re-analyses before it leave the declarations and the modules of the
        // index as they were. So each summary is the one-at-a-time summary. A re-analysis that
        // changes the declarations drops the rest of the wave and the next wave is two files,
        // so a file that keeps its declarations is seen again (a file taken alone has no
        // summary computed ahead, so it never could). A wave used to its end doubles the next
        // one, up to twice the threads: a wave holds its files parsed until they are taken, so
        // what it holds stays a fixed number of files per thread whatever the queue's length.
        let threads = rayon::current_num_threads();
        // One thread speculates nothing: there is no other thread to run a wave on.
        let most = threads * threads.min(2);
        let mut speculated: FxHashMap<PathBuf, Option<Speculated>> = FxHashMap::default();
        let mut wave = threads;
        let restart = most.min(2);
        // Keep the result of a failed read. Reading again can see another file.
        let mut failed = BTreeMap::new();
        let mut invalidated = BTreeSet::new();
        loop {
            if queue.is_empty() {
                rechecked.extend(self.judge_changes(&[], texts));
                rechecked.extend(self.note_import_reports(false));
                self.judge_shared(&[], texts);
                for path in std::mem::take(&mut rechecked) {
                    if out.contains_key(&path) {
                        continue;
                    }
                    if pending_elsewhere.contains(&path) {
                        if debouncing.contains(&path) {
                            // Leave newer unsaved edits pending for their own debounce timer.
                            skipped.push(path);
                            continue;
                        }
                        reached.insert(path.clone());
                        queue.insert(path);
                        continue;
                    }
                    match source_of(&path) {
                        Source::Text(text) => {
                            out.insert(path.clone(), Some(EditOutcome::default()));
                            self.stale.remove(&path);
                            unchecked.insert(path, text);
                        }
                        source => {
                            // Removing the old summary can change other files' answers.
                            reached.insert(path.clone());
                            queue.insert(path.clone());
                            failed.insert(path, source);
                        }
                    }
                }
            }
            let Some(path) = queue.pop_first() else { break };
            if reached.len() > files_limit {
                self.refresh_exceeded = true;
                return (out, skipped);
            }
            // Losing a file can queue it again when it used to report an
            // import cycle. Keep its read failure until the next refresh.
            if invalidated.contains(&path) {
                continue;
            }
            // What a wave holds counts the files left of the waves before it.
            if failed.is_empty() && !speculated.contains_key(&path) {
                let room = wave.saturating_sub(speculated.len() + 1);
                let next: Vec<&PathBuf> = (queue.iter())
                    .filter(|p| !speculated.contains_key(*p) && !invalidated.contains(*p))
                    .take(room)
                    .collect();
                if !next.is_empty() {
                    let files: Vec<PathBuf> = std::iter::once(&path).chain(next).cloned().collect();
                    speculated.extend(self.speculate(&files, source_of));
                }
            }
            // A file the wave tried and could not parse is not tried again in it.
            let in_wave = speculated.remove(&path);
            unchecked.remove(&path);
            let source = if let Some(source) = failed.remove(&path) {
                invalidated.insert(path.clone());
                source
            } else {
                source_of(&path)
            };
            let outcome = match source {
                Source::Text(text) => {
                    let in_wave = in_wave.flatten().filter(|s| s.parsed.source == text);
                    let (mut outcome, update) = self.refresh(&path, &text, in_wave, texts);
                    if update.as_ref().is_some_and(|u| u.decls_kept) {
                        if speculated.is_empty() {
                            wave = (wave * 2).min(most);
                        }
                    } else {
                        speculated.clear();
                        wave = restart;
                    }
                    if update.is_some() {
                        unchecked.insert(path.clone(), text);
                    }
                    reached.extend(outcome.affected.iter().cloned());
                    queue.extend(outcome.affected.iter().cloned());
                    rechecked.extend(std::mem::take(&mut outcome.rechecked));
                    Some(outcome)
                }
                Source::Unreadable(cause) => {
                    speculated.clear();
                    wave = restart;
                    let unread = unread_module(&path, &self.env.root, &self.env.layout);
                    let affected = self.replace_file(&path, Some(unread), true, texts);
                    reached.extend(affected.iter().cloned());
                    queue.extend(affected);
                    // A file that is not text in its encoding is a report of its own, as for
                    // `heki check`; one that cannot be read has no diagnostics.
                    let error = FileError::unreadable(&path, &cause);
                    error.kind.is_report().then(|| EditOutcome {
                        diagnostics: self.file_report(&error),
                        affected: Vec::new(),
                        ..EditOutcome::default()
                    })
                }
                Source::Gone => {
                    speculated.clear();
                    wave = restart;
                    let affected = self.replace_file(&path, None, true, texts);
                    reached.extend(affected.iter().cloned());
                    queue.extend(affected);
                    None
                }
            };
            out.insert(path, outcome);
        }
        // A file checked again that does not parse (it stays a module heki knows nothing
        // about) has its syntax error for a report, as when a re-analysis finds it so.
        let this = &*self;
        let sites = this.shared_sites();
        let check = |(path, text): (PathBuf, String)| {
            let checked = this.parse(&path, &text).map(|parsed| {
                let unit = UnitFacts {
                    functions: parsed.analysis.ir.functions.len(),
                    imported: heki_rules::project::imported_modules(&parsed).collect(),
                };
                (this.checked(&parsed, texts, sites.as_ref()), unit)
            });
            (path, checked)
        };
        let checked: Vec<_> = unchecked.into_par_iter().map(check).collect();
        for (path, checked) in checked {
            let (diagnostics, withheld, unit) = match checked {
                Ok((checked, unit)) => {
                    let (diagnostics, withheld) = self.take_check(&path, checked);
                    (diagnostics, withheld, Some(unit))
                }
                Err(e) => (self.file_report(&e), Vec::new(), None),
            };
            let outcome = out.get_mut(&path).and_then(Option::as_mut);
            let outcome = outcome.expect("a file the round re-analyzed has an outcome");
            outcome.diagnostics = diagnostics;
            outcome.withheld = withheld;
            outcome.unit = unit;
        }
        (out, skipped)
    }

    /// Each of `files` parsed, with its summary when the passes hold its declarations, computed
    /// side by side against the current state; `None` for a file that does not read as text or
    /// parse.
    fn speculate(
        &self,
        files: &[PathBuf],
        source_of: &dyn Fn(&Path) -> Source,
    ) -> FxHashMap<PathBuf, Option<Speculated>> {
        let mut sources = Vec::new();
        for path in files {
            if let Source::Text(text) = source_of(path) {
                sources.push((path, text));
            }
        }
        let mut speculated: FxHashMap<PathBuf, Option<Speculated>> = (sources.into_par_iter())
            .map(|(path, text)| {
                let speculated = self.parse(path, &text).ok().map(|parsed| {
                    let (kb, soundness) = (&self.env.kb, Some(&self.env.soundness_kb));
                    let held =
                        (self.index).summarize_held(&parsed.input(), kb, soundness, &self.decls);
                    Speculated { parsed, held }
                });
                (path.clone(), speculated)
            })
            .collect();
        for path in files {
            speculated.entry(path.clone()).or_insert(None);
        }
        speculated
    }

    /// Look again for the directories that `IMP107` may read as namespace packages
    /// ([`data_directories`], with `gone`); returns the files whose checks that affects. A change
    /// of files that are no modules, or the deletion of a module, can change them.
    pub fn note_data_directories(&mut self, gone: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
        let (selection, snapshot) = (&self.selection, self.snapshot.as_ref());
        let files = modules_of(&self.files);
        let held = data_directories(&self.env.root, selection, snapshot, files, gone);
        let change = self.decls.set_data_directories(held);
        self.check_reads.reading(&change).cloned().collect()
    }

    /// The directories of the modules the summary snapshot records and the project no longer
    /// has, and of the names it records that their package no longer binds: a file that appears in
    /// one, or the last one to go, changes a report ([`Self::note_data_directories`]).
    pub fn gone_module_directories(&self) -> impl Iterator<Item = PathBuf> {
        let (decls, snapshot) = (self.decls.completed(), self.snapshot.as_ref());
        let asked = directories_asked(&self.selection, snapshot, modules_of(&self.files));
        let reported = move |name: &str| {
            let (package, member) = name.rsplit_once('.').unwrap_or_default();
            snapshot.is_some_and(|s| s.api.modules.contains_key(name))
                || !decls
                    .module(package)
                    .is_some_and(|m| m.binds_at_end(member))
        };
        (asked.into_iter()).filter_map(move |(name, dir)| reported(&name).then_some(dir))
    }

    /// Drop a deleted file; returns the files it affects.
    pub fn remove(&mut self, path: &Path, texts: &RunTexts<'_>) -> Vec<PathBuf> {
        self.replace_file(path, None, false, texts)
    }

    /// Keep a file of the project that heki cannot read or parse as a module it knows nothing
    /// about, as `heki check` does: a name under it resolves to nothing, not to the catalog.
    /// Returns the files it affects.
    pub fn unreadable(&mut self, path: &Path, texts: &RunTexts<'_>) -> Vec<PathBuf> {
        let module = unread_module(path, &self.env.root, &self.env.layout);
        self.replace_file(path, Some(module), false, texts)
    }

    /// Take the facts of `path` out of the index, leaving the module heki could not read in
    /// their place (`unread`) or nothing, and return the files that affects. `in_round` as
    /// for [`Self::summarize`].
    fn replace_file(
        &mut self,
        path: &Path,
        unread: Option<UnreadModule>,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> Vec<PathBuf> {
        self.replace_file_reporting(path, unread, in_round, texts).0
    }

    fn replace_file_reporting(
        &mut self,
        path: &Path,
        unread: Option<UnreadModule>,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> (Vec<PathBuf>, Reanalyzed) {
        let unchanged = Reanalyzed {
            summary_changed: false,
            decls_changed: false,
            structure_changed: false,
            decls_kept: true,
        };
        self.shown.remove(path);
        self.chain_reports.remove(path);
        self.example_reports.remove(path);
        self.withheld.remove(path);
        if let Some(kept) = &mut self.baseline_withheld {
            kept.remove(path);
        }
        self.check_reads.remove(path);
        self.check_failures.remove(path);
        self.unknown_reads.remove(path);
        let named_examples = self.files.get(path).is_some_and(|m| m.example_digest != 0);
        let module_name = match &unread {
            Some(m) => {
                let meta = FileMeta {
                    module_name: m.module_name.clone(),
                    shown_places: Some(no_places()),
                    example_digest: 0,
                    text_digest: None,
                };
                self.files.insert(path.to_path_buf(), meta);
                m.module_name.clone()
            }
            None => match self.files.remove(path) {
                Some(meta) => meta.module_name,
                None => return (Vec::new(), unchanged),
            },
        };
        let callers_before = self.caller_view(path);
        let chains_before = chain_facts(&self.index, path);
        let ecosystem_before = self.ecosystem_view(path);
        let update = match &unread {
            Some(m) => self.index.update_file(FileSummary::unread(m)),
            None => self.index.remove_file(path),
        };
        let change = match self.index.module_decls(&module_name) {
            Some(owner) => self.decls.replace(owner),
            None => self.decls.remove(&module_name),
        };
        let shared_changed = if in_round {
            self.unjudge_shared();
            Vec::new()
        } else {
            self.rejudge_shared(&[], texts)
        };
        self.stats.indexed_files = self.index.files.len();
        let mut affected = self.affected_by(
            &update,
            &change,
            (&callers_before, &CallerView::new()),
            (&chains_before, &ChainFacts::new()),
            (&ecosystem_before, &EcosystemView::new()),
        );
        // The file's declarations are gone or unread: the summaries reading them are analyzed
        // again, with the other files affected.
        affected.extend(self.summaries_reading(&change));
        affected.extend(shared_changed);
        affected.extend(self.note_builtins(path, false));
        affected.extend(self.note_stale_writes(path));
        affected.extend(self.note_sentinel_tests(path));
        affected.extend(self.note_kept_removals(path));
        affected.extend(self.note_import_reports(update.imports_changed));
        if named_examples {
            affected.extend(self.example_reports.iter().cloned());
        }
        let mut v: Vec<PathBuf> = affected.into_iter().collect();
        v.sort();
        self.stale.remove(path);
        self.stale.extend(v.iter().cloned());
        let reanalyzed = Reanalyzed {
            summary_changed: update.summary_changed,
            decls_changed: !change.is_empty(),
            structure_changed: !change.is_empty(),
            decls_kept: change.is_empty(),
        };
        (v, reanalyzed)
    }

    /// Diagnostics of every indexed file, read from the disk, and the errors of those that can
    /// no longer be read (a file that does not parse or decode has its report among the
    /// diagnostics).
    pub fn diagnose_all(
        &mut self,
        texts: &RunTexts<'_>,
    ) -> (BTreeMap<PathBuf, Vec<Diagnostic>>, Vec<FileError>) {
        let mut out = BTreeMap::new();
        let mut errors = Vec::new();
        let paths: Vec<PathBuf> = self.files.keys().cloned().collect();
        // The first check judges the rules over the whole index if nothing did since it
        // changed (with the places its file shows, as before). The checks change only what
        // they keep of their own file, so they all read one state: they run side by side and
        // are kept in path order, twice as many files as threads at a time, since a check holds
        // what it found (`Checked`) until it is kept.
        let batch = 2 * rayon::current_num_threads();
        let (first, rest) = paths.split_at(paths.len().min(1));
        for files in std::iter::once(first).chain(rest.chunks(batch)) {
            let sites = self.shared_sites();
            let checked: Vec<_> = (files.par_iter())
                .map(|path| {
                    let text =
                        heki_ast::read_source(path).map_err(|e| FileError::unreadable(path, &e))?;
                    let f = self.parse(path, &text)?;
                    Ok::<_, FileError>((self.checked(&f, texts, sites.as_ref()), f.path))
                })
                .collect();
            drop(sites);
            for checked in checked {
                match checked {
                    Ok((checked, path)) => {
                        let (d, _) = self.take_check(&path, checked);
                        out.insert(path, d);
                    }
                    Err(e) if e.kind.is_report() => {
                        out.insert(e.path.clone(), self.file_report(&e));
                    }
                    Err(e) => errors.push(e),
                }
            }
        }
        (out, errors)
    }
}

// The `panels` project of the end-to-end tests, which `lsp_oracle`'s `registrations` group
// edits through the server.
#[cfg(test)]
#[path = "../../heki/tests/common/panels.rs"]
mod panels;

#[cfg(test)]
mod tests {
    use super::*;
    use heki_effect::KeyKind;
    use heki_env::Explain as _;

    /// The server explains a workspace that does not load as `heki check` explains its error.
    #[test]
    fn engine_errors_explain_as_their_causes() {
        let missing = || ProjectError::MissingPath(PathBuf::from("m.py"));
        let selector = || SelectionError::UnknownRule {
            selector: "NOPE1".to_owned(),
            origin: "--select",
        };
        let snapshot = || SnapshotError::Version {
            path: PathBuf::from("s.json"),
            found: 9,
        };
        let rules = || heki_rules::RuleConfigError::TooManyInvalidations(99);
        let baseline = || heki_diagnostics::BaselineError::Version {
            path: PathBuf::from("b.toml"),
            version: 9,
        };
        let cases = [
            (EngineError::Project(missing()), missing().explain()),
            (EngineError::Selection(selector()), selector().explain()),
            (EngineError::Snapshot(snapshot()), snapshot().explain()),
            (EngineError::Rules(rules()), rules().explain()),
            (
                EngineError::Baseline(Box::new(baseline())),
                baseline().explain(),
            ),
        ];
        for (error, cause) in cases {
            assert_eq!(error.explain(), cause);
        }
    }

    /// A run that keeps its analysis for later runs (`heki check` writing its cache) holds what
    /// the engine's load holds besides what the summaries read of the declarations, which it
    /// does not record: every summary with its final facts, and the completed declarations, on
    /// a project with contracts, a stub beside its module, and a file that does not parse.
    #[test]
    fn a_kept_index_holds_what_the_load_holds() {
        let dir = std::env::temp_dir().join(format!("heki_lsp_kept_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("panels")).unwrap();
        let config = "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"Left.journal\"]\nallowed-writers = [\"panels.owners.Left.stamp\"]\nunused-allowances = \"warning\"\n";
        std::fs::write(dir.join("pyproject.toml"), config).unwrap();
        std::fs::write(dir.join("panels/__init__.py"), "").unwrap();
        for (file, text) in panels::files(&[]) {
            std::fs::write(dir.join("panels").join(file), text).unwrap();
        }
        std::fs::write(dir.join("panels/typed.pyi"), "def size() -> int: ...\n").unwrap();
        std::fs::write(dir.join("panels/typed.py"), "def size():\n    return 1\n").unwrap();
        std::fs::write(dir.join("panels/broken.py"), "def f(:\n").unwrap();
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let texts = RunTexts::new(&Source::read_text);
        let (ws, _) =
            Workspace::load(&opts, &Selectors::default(), None, Facts::Check, &texts).unwrap();
        let project = Project::load(&opts).unwrap();
        let selection =
            RuleSelection::resolve(&project.env.cfg.lint, &Selectors::default()).unwrap();
        let kept = heki_rules::project::Indexed::build_kept(project, selection, None, Facts::Check)
            .unwrap();
        assert!(kept.kept.is_some());
        assert!(kept.project.unread.len() == 1, "{:?}", kept.project.unread);
        assert_eq!(
            kept.index.files.keys().collect::<BTreeSet<_>>(),
            ws.index.files.keys().collect::<BTreeSet<_>>()
        );
        for (path, loaded) in &ws.index.files {
            let captured = &kept.index.files[path];
            // A kept run records what its summaries read, as the load does.
            assert!(captured == loaded, "{path:?}");
            let module = loaded.module_name.as_str();
            let completed = ws.decls.completed().module(module);
            assert!(kept.decls.module(module) == completed, "{module}");
        }
        // Pass 1 of the declarations comes back from the modules where it is not the
        // projection of the completed ones.
        let pass1: FxHashMap<String, std::sync::Arc<heki_effect::resolver::ModuleDecls>> =
            (kept.kept.as_ref().unwrap().pass1.iter().cloned()).collect();
        let mut summaries: Vec<&FileSummary> = kept.index.files.values().collect();
        summaries.sort_by(|a, b| {
            heki_effect::module_precedence(&a.path).cmp(&heki_effect::module_precedence(&b.path))
        });
        let passes = DeclPasses::of_passes(summaries.iter().map(|f| f.decls.clone()), &pass1);
        assert!(passes.pass1_differing() == ws.decls.pass1_differing());
        // So do the indexes both passes derive from their modules.
        assert!(kept.kept.as_ref().unwrap().derived.as_ref() == Some(&passes.derived()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A project in a folder of its own, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("heki_lsp_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let folder = Self(dir);
            for (rel, text) in files {
                let path = folder.path(rel);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            folder
        }

        /// The path of `rel` (`/`-separated) in the folder, spelled with the platform's
        /// separator as the discovery of the files spells it: the engine keeps a path as it is
        /// given, and a report names it so.
        fn path(&self, rel: &str) -> PathBuf {
            rel.split('/')
                .fold(self.0.clone(), |path, part| path.join(part))
        }

        fn write(&self, rel: &str, text: &str) {
            std::fs::write(self.path(rel), text).unwrap();
        }

        fn load(&self) -> Workspace {
            let paths = [self.0.clone()];
            let opts = ProjectOptions {
                paths: &paths,
                ..ProjectOptions::default()
            };
            let texts = RunTexts::new(&Source::read_text);
            let (ws, errors) =
                Workspace::load(&opts, &Selectors::default(), None, Facts::Check, &texts).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            ws
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// How a test restores each file: whether its summary holds what it read of the
    /// declarations (`false`: it is stored with none, as a cold run stores it), what its check
    /// read (`None`: not recorded), and reports to put in its stored check.
    struct Kept<'k> {
        summary_reads: &'k dyn Fn(&Path) -> bool,
        check_reads: &'k dyn Fn(&Path, &Workspace) -> Option<DeclKeys>,
        planted: &'k dyn Fn(&Path) -> Vec<Diagnostic>,
    }

    /// A workspace restored from what `ws`, loaded from `folder`, holds, as `kept` says. The
    /// summaries of files whose reads are not held lose the reads the load recorded.
    fn restored(folder: &Folder, ws: Workspace, kept: &Kept<'_>) -> Workspace {
        restoring(folder, ws, kept, &|_| ()).unwrap()
    }

    /// [`restored`], with what `tamper` makes of the kept state first.
    fn restoring(
        folder: &Folder,
        mut ws: Workspace,
        kept: &Kept<'_>,
        tamper: &dyn Fn(&mut Restored),
    ) -> Result<Workspace, EngineError> {
        let texts = RunTexts::new(&Source::read_text);
        let (diags, errors) = ws.diagnose_all(&texts);
        assert!(errors.is_empty(), "{errors:?}");
        let files = (ws.index.files.values())
            .map(|summary| {
                let path = summary.path.as_path();
                let known = (kept.summary_reads)(path);
                let summary = FileSummary {
                    decl_reads: if known {
                        summary.decl_reads.clone()
                    } else {
                        DeclKeys::default()
                    },
                    ..summary.clone()
                };
                let mut found = diags.get(path).cloned().unwrap_or_default();
                found.extend((kept.planted)(path));
                RestoredFile {
                    text: Source::read_text(path),
                    summary_reads: known,
                    patches_builtins: ws.patches_builtins(path),
                    shown_places: ws.shown_places(path),
                    example_digest: ws.example_digest(path),
                    check: Some(RestoredCheck {
                        diags: found,
                        withheld: Vec::new(),
                        reads: (kept.check_reads)(path, &ws),
                    }),
                    summary,
                }
            })
            .collect();
        let shared = ws.shared_reports().unwrap();
        let shared = (shared.into_iter())
            .map(|lists| {
                (lists.into_iter())
                    .map(|(path, reports)| (path.to_path_buf(), reports.to_vec()))
                    .collect()
            })
            .collect();
        let mut restored = Restored {
            files,
            pass1: ws.decls.pass1_differing().into_iter().collect(),
            shared,
            derived: ws.decls.derived(),
        };
        tamper(&mut restored);
        let paths = [folder.0.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let env = Project::read(&opts).unwrap().env_with_catalogs().unwrap();
        let selection = ws.selection.clone();
        let facts = IndexFacts::of(Facts::Check, &env.cfg, &env.kb, &selection, None).unwrap();
        Workspace::restore(env, &paths, selection, None, facts, restored, None, &texts)
    }

    /// The reports of `rel` after `ws` re-analyzes the files `changed` gives, as they are on
    /// the disk now; `None` when it does not analyze `rel` again.
    fn refreshed(
        folder: &Folder,
        ws: &mut Workspace,
        changed: &[&str],
        rel: &str,
    ) -> Option<Vec<Diagnostic>> {
        let texts = RunTexts::new(&Source::read_text);
        let queued = changed.iter().map(|c| folder.path(c));
        let outcomes = ws.refresh_all(queued, &|p| Source::read(p), &texts);
        let outcome = outcomes.get(&folder.path(rel))?.as_ref()?;
        Some(outcome.diagnostics.clone())
    }

    const UNKNOWN_HELPERS: &str = "def other():\n    pass\n";
    const UNKNOWN_HELPERS_DECLARING: &str =
        "import time\n\n\ndef other():\n    pass\n\n\ndef fetch():\n    time.sleep(1)\n";
    const UNKNOWN_USER: &str = "from pkg.helpers import fetch\n\n\nasync def run():\n    fetch()\n";
    const UNKNOWN_UNRELATED: &str = "def alone():\n    pass\n";

    fn unknown_reads_project(name: &str) -> Folder {
        Folder::new(
            name,
            &[
                ("pyproject.toml", "[project]\nname = \"t\"\n"),
                ("pkg/__init__.py", ""),
                ("pkg/helpers.py", UNKNOWN_HELPERS),
                ("pkg/user.py", UNKNOWN_USER),
                ("pkg/unrelated.py", UNKNOWN_UNRELATED),
            ],
        )
    }

    /// A report no analysis makes, planted in a stored check: a run that shows it answered from
    /// the stored facts.
    fn planted(path: &Path) -> Diagnostic {
        static TEMPLATE: std::sync::OnceLock<Diagnostic> = std::sync::OnceLock::new();
        let template = TEMPLATE.get_or_init(|| {
            let folder = Folder::new(
                "planted_template",
                &[
                    ("pyproject.toml", "[project]\nname = \"t\"\n"),
                    (
                        "m.py",
                        "import time\n\n\nasync def run():\n    time.sleep(1)\n",
                    ),
                ],
            );
            let mut ws = folder.load();
            let (diags, _) = ws.diagnose_all(&RunTexts::new(&Source::read_text));
            diags
                .into_values()
                .flatten()
                .next()
                .expect("a waiting call")
        });
        Diagnostic {
            path: path.to_path_buf(),
            message: "planted in the stored check".into(),
            ..template.clone()
        }
    }

    /// The owner's requirement for the cache of `heki check`: a file whose summary or check
    /// reads a cold run stored as not recorded is analyzed again on the first change of the
    /// declarations, and never answers from its stored facts.
    ///
    /// `pkg/user.py` calls a name `pkg/helpers.py` does not declare yet, and its stored check
    /// holds a planted report. With its summary's reads not recorded, any change of the
    /// declarations (one of a module it never names included) reads it, and when
    /// `pkg/helpers.py` comes to declare the name, the restored workspace analyzes
    /// `pkg/user.py` again: it reports what a fresh load reports (the waiting call), without the
    /// planted report. With its check's reads not recorded, a change of the declarations of a
    /// module it never reads checks it again, and the planted report goes. Each half has a
    /// control in which the reads are held (recorded, and empty): no change of those
    /// declarations reads the file then, so a run that takes the not-recorded reads for held
    /// ones answers from the stored facts and fails the test.
    #[test]
    fn a_file_whose_reads_were_not_recorded_is_analyzed_again_on_any_declaration_change() {
        let user = |folder: &Folder| folder.path("pkg/user.py");
        let fresh = |folder: &Folder| {
            let mut ws = folder.load();
            let (diags, _) = ws.diagnose_all(&RunTexts::new(&Source::read_text));
            diags.get(&user(folder)).cloned().unwrap_or_default()
        };
        let is_planted = |d: &Diagnostic| d.message == "planted in the stored check";
        let user_only = |path: &Path| {
            if path.ends_with("pkg/user.py") {
                vec![planted(path)]
            } else {
                Vec::new()
            }
        };
        let mut elsewhere = DeclKeys::default();
        elsewhere.insert(KeyKind::Module, "pkg.never_named");

        // The summary's reads were not recorded.
        for summary_known in [false, true] {
            let folder = unknown_reads_project(&format!("unknown_summary_{summary_known}"));
            let ws = folder.load();
            let kept = Kept {
                summary_reads: &|path| summary_known || !path.ends_with("pkg/user.py"),
                check_reads: &|path, ws| ws.check_reads.keys_of(path),
                planted: &user_only,
            };
            let mut ws = restored(&folder, ws, &kept);
            let reading = ws.summaries_reading(&elsewhere).contains(&user(&folder));
            assert_eq!(
                reading, !summary_known,
                "summary reads held: {summary_known}"
            );
            if summary_known {
                continue;
            }
            folder.write("pkg/helpers.py", UNKNOWN_HELPERS_DECLARING);
            let found = refreshed(&folder, &mut ws, &["pkg/helpers.py"], "pkg/user.py");
            let found = found.expect("`pkg/user.py` is analyzed again");
            let expected = fresh(&folder);
            assert!(
                expected.iter().any(|d| d.rule_code == "EFF101"),
                "{expected:?}"
            );
            assert!(!found.iter().any(is_planted), "{found:?}");
            assert_eq!(found, expected);
            assert!(ws.summary_reads_known(&user(&folder)));
        }

        // The check's reads were not recorded.
        for check_known in [false, true] {
            let folder = unknown_reads_project(&format!("unknown_check_{check_known}"));
            let ws = folder.load();
            let kept = Kept {
                summary_reads: &|_| true,
                check_reads: &|path, ws| {
                    if !path.ends_with("pkg/user.py") {
                        ws.check_reads.keys_of(path)
                    } else if check_known {
                        Some(DeclKeys::default())
                    } else {
                        None
                    }
                },
                planted: &user_only,
            };
            let mut ws = restored(&folder, ws, &kept);
            let reading = (ws.check_reads.reading(&elsewhere)).any(|p| *p == user(&folder));
            assert_eq!(reading, !check_known, "check reads held: {check_known}");
            let added = "def alone():\n    pass\n\n\ndef added():\n    pass\n";
            folder.write("pkg/unrelated.py", added);
            let found = refreshed(&folder, &mut ws, &["pkg/unrelated.py"], "pkg/user.py");
            if check_known {
                assert_eq!(found, None, "a check said to have read nothing stays");
            } else {
                let found = found.expect("`pkg/user.py` is checked again");
                assert!(!found.iter().any(is_planted), "{found:?}");
                assert_eq!(found, fresh(&folder));
                assert!(ws.check_reads(&user(&folder)).is_some());
            }
        }
    }

    /// Only the check of helpers has unrecorded reads. Adding an unrelated
    /// declaration reaches it at the end of the round, before any client event
    /// announces that helpers disappeared or became unreadable.
    #[test]
    fn a_rechecked_file_that_cannot_be_read_loses_its_old_facts() {
        use std::io::ErrorKind::{InvalidData, NotFound, PermissionDenied};

        for failure in [NotFound, InvalidData, PermissionDenied] {
            let folder = unknown_reads_project(&format!("rechecked_missing_{failure:?}"));
            folder.write("pkg/helpers.py", UNKNOWN_HELPERS_DECLARING);
            let helpers = folder.path("pkg/helpers.py");
            let user = folder.path("pkg/user.py");
            let kept = Kept {
                summary_reads: &|_| true,
                check_reads: &|path, ws| {
                    if path == helpers {
                        None
                    } else {
                        ws.check_reads.keys_of(path)
                    }
                },
                planted: &|_| Vec::new(),
            };
            let mut ws = restored(&folder, folder.load(), &kept);
            let before = ws.diagnose(&user, UNKNOWN_USER, &RunTexts::new(&Source::read_text));
            assert!(before.iter().any(|d| d.rule_code == "EFF101"), "{before:?}");

            folder.write(
                "pkg/unrelated.py",
                "def alone():\n    pass\n\n\ndef added():\n    pass\n",
            );
            if failure == NotFound {
                std::fs::remove_file(&helpers).unwrap();
            } else if failure == InvalidData {
                std::fs::write(&helpers, b"\xff\xfe").unwrap();
            }
            // A transient denial must count even if a second read would succeed.
            let denied = std::cell::Cell::new(failure == PermissionDenied);
            let source = |path: &Path| {
                if path == helpers && denied.replace(false) {
                    Source::Unreadable(PermissionDenied.into())
                } else {
                    Source::read(path)
                }
            };
            let texts = RunTexts::new(&Source::read_text);
            let out = ws.refresh_all([folder.path("pkg/unrelated.py")], &source, &texts);
            let outcome = out.get(&helpers).expect("helpers has a new outcome");
            if failure == InvalidData {
                let found = &outcome.as_ref().unwrap().diagnostics;
                assert_eq!(found.len(), 1, "{found:?}");
                assert_eq!(found[0].rule_code, "invalid-syntax");
            } else {
                assert!(outcome.is_none());
            }
            if failure == NotFound {
                assert!(ws.summary(&helpers).is_none());
            } else {
                let summary = ws.summary(&helpers).unwrap();
                assert!(summary.decls.unread && summary.functions.is_empty());
            }
            let after = &out[&user].as_ref().unwrap().diagnostics;
            assert!(!after.iter().any(|d| d.rule_code == "EFF101"), "{after:?}");
        }
    }

    /// Losing the reporting file breaks the cycle and queues its former
    /// reporter again. A second read would see the old file this time.
    #[test]
    fn a_requeued_import_reporter_keeps_the_failed_read_for_the_round() {
        let folder = Folder::new(
            "cycle_reporting_file_lost",
            &[
                (
                    "pyproject.toml",
                    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP101\"]\n",
                ),
                ("a.py", "import b\n"),
                ("b.py", "import a\n"),
                ("c.py", "value = 1\n"),
            ],
        );
        let mut ws = folder.load();
        assert_eq!(
            ws.import_report_files.len(),
            1,
            "{:?}",
            ws.import_report_files
        );
        let reporter = ws.import_report_files[0].clone();
        folder.write("c.py", "import a\n");
        let denied = std::cell::Cell::new(true);
        let source = |path: &Path| {
            if path == reporter && denied.replace(false) {
                Source::Unreadable(std::io::ErrorKind::PermissionDenied.into())
            } else {
                Source::read(path)
            }
        };
        let texts = RunTexts::new(&Source::read_text);
        let out = ws.refresh_all([folder.path("c.py")], &source, &texts);
        assert!(!denied.get());
        assert!(out[&reporter].is_none());
        assert!(ws.summary(&reporter).unwrap().decls.unread);
        assert!(ws.import_report_files.is_empty());
    }

    /// A workspace restored from what a load holds, with every read recorded, and refreshed
    /// with no change, holds the load's checks.
    #[test]
    fn a_restored_workspace_refreshed_with_no_change_keeps_the_stored_checks() {
        let folder = unknown_reads_project("restored_unchanged");
        let mut loaded = folder.load();
        let (expected, _) = loaded.diagnose_all(&RunTexts::new(&Source::read_text));
        let kept = Kept {
            summary_reads: &|_| true,
            check_reads: &|path, ws| ws.check_reads.keys_of(path),
            planted: &|_| Vec::new(),
        };
        let mut ws = restored(&folder, folder.load(), &kept);
        let texts = RunTexts::new(&Source::read_text);
        assert!(
            ws.refresh_all(Vec::new(), &|p| Source::read(p), &texts)
                .is_empty()
        );
        let (found, _) = ws.diagnose_all(&texts);
        assert_eq!(found, expected);
        assert_eq!(ws.stats().shared_judgments, 0);
    }

    /// A kept state whose shared reports do not match the rules judged over the whole index
    /// is refused, so the run analyzes the whole project.
    #[test]
    fn a_kept_state_of_other_shared_rules_is_refused() {
        let folder = unknown_reads_project("restored_other_rules");
        let kept = Kept {
            summary_reads: &|_| true,
            check_reads: &|path, ws| ws.check_reads.keys_of(path),
            planted: &|_| Vec::new(),
        };
        let refused = restoring(&folder, folder.load(), &kept, &|r| {
            r.shared.pop();
        });
        let error = refused
            .err()
            .expect("a state missing a rule's reports is refused");
        assert!(matches!(error, EngineError::Restore));
        let problem = heki_env::Explain::explain(&error);
        assert_eq!(problem.message, "the kept analysis does not fit this run");
    }

    /// A refresh past its limit stops before it re-analyzes the files past it, and says so:
    /// before its first file when the files it reached are more than it may re-analyze.
    #[test]
    fn a_refresh_past_its_limit_stops_and_says_so() {
        let folder = unknown_reads_project("restored_limit");
        let kept = Kept {
            summary_reads: &|_| true,
            check_reads: &|path, ws| ws.check_reads.keys_of(path),
            planted: &|_| Vec::new(),
        };
        let texts = RunTexts::new(&Source::read_text);
        let limit = RefreshLimit { files: 0 };
        let mut ws = restored(&folder, folder.load(), &kept);
        ws.limit_refresh(limit);
        let queued = [folder.path("pkg/user.py")];
        let out = ws.refresh_all(queued, &|p| Source::read(p), &texts);
        assert!(out.is_empty(), "{limit:?}");
        assert!(ws.refresh_exceeded(), "{limit:?}");
    }

    #[test]
    fn the_unknown_key_set_is_read_by_every_change() {
        let mut reads = CheckReads::default();
        reads.insert(PathBuf::from("all.py"), KeySet::All);
        reads.insert(PathBuf::from("none.py"), KeySet::new(Vec::new()));
        let none: Vec<&PathBuf> = reads.reading(&DeclKeys::default()).collect();
        assert!(none.is_empty(), "{none:?}");
        let mut change = DeclKeys::default();
        change.insert(KeyKind::Module, "pkg.never_read");
        let reading: Vec<&PathBuf> = reads.reading(&change).collect();
        assert_eq!(reading, [&PathBuf::from("all.py")]);
        assert_eq!(reads.keys_of(Path::new("all.py")), None);
        assert_eq!(
            reads.keys_of(Path::new("none.py")),
            Some(DeclKeys::default())
        );
    }

    #[test]
    fn key_sets_hold_exactly_their_ids_in_either_form() {
        let cases: [(&[u32], bool); 5] = [
            (&[], false),
            (&[7], false),
            (&[3, 900, 41], false),
            (&[0, 1, 2, 63, 64, 5], true),
            (&[130, 2, 129, 128, 70, 71, 4], true),
        ];
        for (ids, dense) in cases {
            let set = KeySet::new(ids.to_vec());
            assert_eq!(matches!(set, KeySet::Dense(_)), dense, "{ids:?}");
            for id in 0..1000 {
                assert_eq!(set.contains(id), ids.contains(&id), "{ids:?} {id}");
            }
        }
        // The set of a check whose reads were not recorded holds every id and lists none.
        assert!((0..1000).all(|id| KeySet::All.contains(id)));
        assert_eq!(KeySet::All.ids(), Vec::<u32>::new());
    }

    #[test]
    fn diagnose_all_reports_indexed_files_that_can_no_longer_be_read() {
        let dir = std::env::temp_dir().join(format!("heki_lsp_engine_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pyproject.toml"), "[project]\nname = \"t\"\n").unwrap();
        std::fs::write(dir.join("a.py"), "x = 1\n").unwrap();
        std::fs::write(dir.join("b.py"), "y = 2\n").unwrap();
        std::fs::write(dir.join("c.py"), "z = 3\n").unwrap();
        std::fs::write(dir.join("d.py"), "w = 4\n").unwrap();
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let (mut ws, errors) = Workspace::load(
            &opts,
            &Selectors::default(),
            None,
            Facts::Check,
            &RunTexts::new(&Source::read_text),
        )
        .unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        // After indexing (a race a process cannot set up portably), `b.py` stops being UTF-8,
        // `c.py` stops parsing, and `d.py` is deleted: the first two are reports of their own,
        // the last an error, and `a.py` is still checked.
        std::fs::write(dir.join("b.py"), b"\xff\xfe").unwrap();
        std::fs::write(dir.join("c.py"), "def f(:\n").unwrap();
        std::fs::remove_file(dir.join("d.py")).unwrap();
        let (diags, errors) = ws.diagnose_all(&RunTexts::new(&Source::read_text));
        let reports = |file: &str| {
            diags[&dir.join(file)]
                .iter()
                .map(|d| (d.rule_code.as_str(), d.line, d.column, d.message.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(reports("a.py"), []);
        assert_eq!(
            reports("b.py"),
            [(
                "invalid-syntax",
                1,
                1,
                "the file is not text in its encoding: stream did not contain valid UTF-8"
            )]
        );
        let c = reports("c.py");
        assert_eq!(
            (c.len(), c[0].0, c[0].1, c[0].2),
            (1, "invalid-syntax", 1, 7)
        );
        assert!(c[0].3.starts_with("syntax error: "), "{c:?}");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(
            (&errors[0].path, errors[0].kind),
            (
                &dir.join("d.py"),
                heki_rules::project::FileErrorKind::Unreadable
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The registration contexts of the live index follow the edits of `lsp_oracle`'s
    /// `registrations` group (a registration, the signature the adapter fills, the final write)
    /// and their restores, as the server applies them: after each, they and the summary of the
    /// final write equal those of a workspace loaded from the files. The server's diagnostics
    /// and `heki inspect` (a fresh process) show neither.
    #[test]
    fn registration_facts_of_the_live_index_equal_a_fresh_load() {
        let dir =
            std::env::temp_dir().join(format!("heki_lsp_registrations_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("panels")).unwrap();
        std::fs::write(dir.join("pyproject.toml"), "[project]\nname = \"t\"\n").unwrap();
        std::fs::write(dir.join("panels/__init__.py"), "").unwrap();
        let shared = ("owners.py", "capture(Deck, self)", "capture(Page, self)");
        let keyword_only = (
            "views.py",
            "async def choose(self, owner, event):",
            "async def choose(self, owner, *, event):",
        );
        let read = (
            "owners.py",
            "self.journal.append(1)",
            "self.journal.count(1)",
        );
        let write = |edits: &[(&str, &str, &str)]| -> Vec<(PathBuf, String)> {
            (panels::files(edits).into_iter())
                .map(|(file, text)| (dir.join("panels").join(file), text))
                .filter(|(path, text)| std::fs::read_to_string(path).ok().as_ref() != Some(text))
                .inspect(|(path, text)| std::fs::write(path, text).unwrap())
                .collect()
        };
        write(&[shared]);
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let load = || {
            let (ws, errors) = Workspace::load(
                &opts,
                &Selectors::default(),
                None,
                Facts::Inspect,
                &RunTexts::new(&Source::read_text),
            )
            .unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            ws
        };
        let stamp = FuncKey {
            module: "panels.owners".to_owned(),
            qualname: "Left.stamp".to_owned(),
        };
        let facts = |ws: &Workspace| {
            let contexts = heki_effect::dispatch::contexts(&ws.index, ws.decls.completed());
            let stamp = ws.index.summary(&stamp).unwrap().without_locations();
            (contexts, stamp)
        };
        let mut live = load();
        // Each owner's registration reaches the three members of the view the lookup may find.
        assert_eq!(facts(&live).0.len(), 6);
        let steps: [&[(&str, &str, &str)]; 6] = [
            &[],
            &[shared],
            &[shared, keyword_only],
            &[shared],
            &[shared, read],
            &[shared],
        ];
        for edits in steps {
            for (path, text) in write(edits) {
                let texts = RunTexts::new(&Source::read_text);
                let outcome = live.edit(&path, &text, &texts);
                live.refresh_edited(outcome.affected, outcome.rechecked, &Source::read, &texts);
            }
            assert!(facts(&live) == facts(&load()), "{edits:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refresh_edited_preserving_skips_debouncing_and_promotes_saved_pending() {
        let dir = std::env::temp_dir().join(format!("heki_lsp_preserve_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        let file = pkg.join("mod.py");
        std::fs::write(pkg.join("__init__.py"), "").unwrap();
        std::fs::write(&file, "x = 1\n").unwrap();
        let canonical = heki_rules::project::canonical(&file).unwrap();

        let texts = RunTexts::new(&Source::read_text);
        let opts = ProjectOptions {
            paths: std::slice::from_ref(&dir),
            working_dir: Some(&dir),
            ..ProjectOptions::default()
        };
        let (mut ws, _) =
            Workspace::load(&opts, &Selectors::default(), None, Facts::Inspect, &texts).unwrap();

        let pending = BTreeSet::from([canonical.clone()]);
        let debouncing = BTreeSet::from([canonical.clone()]);
        let (results, skipped) = ws.refresh_edited_preserving(
            Vec::new(),
            [canonical.clone()],
            &pending,
            &debouncing,
            &Source::read,
            &texts,
        );
        assert!(results.is_empty(), "{results:?}");
        assert_eq!(skipped, vec![canonical.clone()]);

        let (results, skipped) = ws.refresh_edited_preserving(
            Vec::new(),
            [canonical.clone()],
            &pending,
            &BTreeSet::new(),
            &Source::read,
            &texts,
        );
        assert!(results.contains_key(&canonical), "{results:?}");
        assert!(skipped.is_empty(), "{skipped:?}");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
