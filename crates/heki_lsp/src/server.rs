//! `heki server` / `heki lsp`: the stdio LSP transport over [`Workspace`]
//! (docs/lsp.md).
//!
//! - `initialized`: index the workspace in the background, then publish diagnostics of every
//!   open document; register file watchers when the client supports them.
//! - `didOpen` / `didChange` / `didSave` / `didClose` change the documents in message order;
//!   the analyses run after, one at a time and in message order too (`Backend::blocking`), on
//!   the documents as they are then. Closing a document with unsaved changes re-analyzes the
//!   file from the disk.
//! - `didChange`: after a 250 ms debounce, re-analyze only the edited document (its summary
//!   update uses Early Cutoff); files it affects are queued.
//! - `didSave`: re-analyze the document, then every queued file and, in turn, what those
//!   affect (`Workspace::refresh_all`), and publish their diagnostics.
//! - `workspace/didChangeWatchedFiles`: files changed on the disk are re-analyzed like saved
//!   documents, deleted ones leave the project (and stay out, whatever the disk still shows,
//!   until an event or a save names them again), and a change of the configuration or of an
//!   ignore file re-indexes it.
//! - `codeAction`: `OPT` fixes and `# heki: ignore[CODE]` insertions.
//! - `heki/stats`: engine counters (`EngineStats`), used to verify Early Cutoff, the number of
//!   open documents, and the work still in flight (`Activity`), which lets a client wait until
//!   every analysis has been published without timing assumptions.
//!
//! Publications are created under the state lock and sent after it, one analysis's after the
//! other's in the order the analyses ran (`Backend::blocking`), so the client receives the same
//! sequence whatever the time each analysis takes, and ends with the newest diagnostics of each
//! file.

use crate::convert;
use crate::engine::{CONFIG_FILES, EngineStats, Selectors, Source, Workspace};
use heki_ast::LineIndex;
use heki_diagnostics::Diagnostic;
use heki_effect::ModuleLayout;
use heki_env::Explain as _;
use heki_rules::project::{Facts, FileError, IGNORE_FILES, ProjectOptions, canonical, find_root};
use heki_rules::{FileText, RunTexts};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tower_lsp::jsonrpc::{Request, Result as RpcResult};
use tower_lsp::lsp_types::{
    CodeActionOptions, CodeActionOrCommand, CodeActionParams, CodeActionProviderCapability,
    CodeActionResponse, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidChangeWorkspaceFoldersParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    FileChangeType, FileEvent, FileSystemWatcher, GlobPattern, InitializeParams, InitializeResult,
    InitializedParams, MessageType, OneOf, Registration, SaveOptions, ServerCapabilities,
    ServerInfo, TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Unregistration, Url, WorkspaceFolder,
    WorkspaceFoldersServerCapabilities, WorkspaceServerCapabilities,
};
use tower_lsp::{Client, LanguageServer, LspService, Server};

/// Delay between the last `didChange` and the re-analysis of the document.
pub const DEBOUNCE: Duration = Duration::from_millis(250);

struct Doc {
    uri: Url,
    text: String,
    version: i32,
}

/// The diagnostics last published for a file, and the version of the document they were
/// computed on (`None`: the file on the disk). Their fixes and suppressions are edits of that
/// text only.
struct Published {
    version: Option<i32>,
    diags: Vec<Diagnostic>,
}

/// Work the server has accepted but not finished (`heki/stats`: `in_flight`, `published`).
///
/// Every notification handler starts a [`Work`] before its first `await`, and notifications
/// are polled in the order they arrive, so a `heki/stats` request sent after a notification
/// always counts that notification's work. A unit ends after its diagnostics are published
/// (a debounced edit after its re-analysis, or when a newer edit supersedes it). When
/// `in_flight` is 0, nothing more is published until the client sends something new, and the
/// client has seen everything once it has received `published` notifications in total.
#[derive(Default)]
struct Activity {
    in_flight: AtomicUsize,
    published: AtomicU64,
    /// Analyses run one at a time, in the order of the messages that asked for them (see
    /// `Backend::blocking`).
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Publications go out one batch at a time, in the order the analyses that made them ran
    /// (see `Backend::blocking`).
    gate: tokio::sync::Mutex<()>,
}

/// One unit of accepted work; dropping it (after its publications, or on a panic) ends it.
struct Work(Arc<Activity>);

impl Work {
    fn start(activity: &Arc<Activity>) -> Self {
        activity.in_flight.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(activity))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One `publishDiagnostics` notification.
struct Publish {
    /// The file it is for.
    path: PathBuf,
    uri: Url,
    diagnostics: Vec<tower_lsp::lsp_types::Diagnostic>,
    version: Option<i32>,
}

/// The path a file is known by: its directory resolved (symbolic links, an 8.3 short name on
/// Windows) and its own name as that directory lists it, as discovery names the files it walks.
/// What the file resolves to is taken only for the spelling of that name (its case, where the
/// file system ignores case): a document's key must not follow the file elsewhere. A symbolic
/// link resolves to another file, and on Windows a file resolved while it is being deleted is
/// found in `\$Extend\$Deleted`, so a `didClose` racing the deletion would miss the document,
/// which then stays open and keeps the deleted module in the project. A path whose directory
/// does not exist is kept as it is.
fn file_path(path: &Path) -> PathBuf {
    let Some((dir, name)) = path
        .parent()
        .zip(path.file_name())
        .and_then(|(parent, name)| Some((canonical(parent).ok()?, name)))
    else {
        return path.to_path_buf();
    };
    let spelled = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    match canonical(path) {
        Ok(resolved)
            if resolved.parent() == Some(dir.as_path())
                && spelled(&resolved) == spelled(Path::new(name)) =>
        {
            resolved
        }
        _ => dir.join(name),
    }
}

/// The workspace folder, resolved.
fn folder_path(path: &Path) -> PathBuf {
    canonical(path).unwrap_or_else(|_| file_path(path))
}

/// The paths of the workspace folders `folders` names, as it names them.
fn folder_paths(folders: Vec<WorkspaceFolder>) -> Vec<PathBuf> {
    (folders.into_iter())
        .filter_map(|f| f.uri.to_file_path().ok())
        .collect()
}

fn path_of(uri: &Url) -> Option<PathBuf> {
    uri.to_file_path().ok().map(|p| file_path(&p))
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A workspace folder: a project of its own, with the configuration `heki check` finds for it
/// ([`State::load`]).
struct Folder {
    /// The folder as the client named it: a removal names it so, also once it is gone.
    named: PathBuf,
    /// The folder, resolved.
    root: PathBuf,
    workspace: Option<Workspace>,
    /// The project root the last load found ([`find_root`]), also when that load failed: a
    /// change of a configuration file there, its deletion too, reloads the folder, though the
    /// search from the folder may now find another root.
    loaded_root: Option<PathBuf>,
    /// The Ratchet baseline the configuration names, as the last load resolved it, also when
    /// that load failed on it: its repair reloads the folder.
    baseline: Option<PathBuf>,
    /// The files pulled in with `include`, as the last load resolved them.
    included: Vec<PathBuf>,
    /// Files to re-analyze on the next save.
    pending: BTreeSet<PathBuf>,
    /// Files whose checks only are made again on the next save (`EditOutcome::rechecked`).
    rechecked: BTreeSet<PathBuf>,
    /// Files refreshed in a deferred batch that skipped a debouncing pending caller, mapped from
    /// that caller to `(batch_id -> consumer set)` so its own timer rechecks only the ones its
    /// update invalidates.
    deferred_rechecks: FxHashMap<PathBuf, FxHashMap<u64, Arc<BTreeSet<PathBuf>>>>,
    /// The error the checks of the loaded workspace fail on, as last logged
    /// ([`State::show_failures`]): while they fail, the folder shows no diagnostics.
    failed: Option<heki_env::Problem>,
    /// The file of the `config` initialization option, at its resolved path: the configuration
    /// of the folder, as `heki check --config` takes it.
    config: Option<PathBuf>,
}

impl Folder {
    fn new(named: PathBuf, config: Option<&Path>) -> Self {
        let root = folder_path(&named);
        Self {
            config: config.map(|c| file_path(&root.join(c))),
            root,
            named,
            workspace: None,
            loaded_root: None,
            baseline: None,
            included: Vec::new(),
            pending: BTreeSet::new(),
            rechecked: BTreeSet::new(),
            deferred_rechecks: FxHashMap::default(),
            failed: None,
        }
    }

    /// Whether the folder's project, as loaded, has `path` among its files.
    fn accepts(&self, path: &Path) -> bool {
        self.workspace.as_ref().is_some_and(|ws| ws.accepts(path))
    }

    /// The files the main configuration of the folder pulls in with `include`, at their
    /// resolved paths, from the file on the disk.
    fn included_config_files(&self) -> Vec<PathBuf> {
        let config_root = find_root(&self.root, &self.root);
        (self.config.clone())
            .or_else(|| heki_env::HekiConfig::file_in(&config_root))
            .map(|main| heki_env::included_files(&main))
            .unwrap_or_default()
            .iter()
            .map(|i| file_path(i))
            .collect()
    }

    /// Whether a change of `path` loads the folder again: its configuration, as the folder
    /// finds it now or as the last load read it, a file the configuration includes (also when
    /// the configuration as loaded last was invalid), an ignore file in the folder or above it
    /// (which changes the files of the project), or its baseline.
    fn reloads_on(&self, path: &Path, included: &[PathBuf]) -> bool {
        let configures = |root: &Path| CONFIG_FILES.iter().any(|n| root.join(n) == path);
        configures(&find_root(&self.root, &self.root))
            || self.loaded_root.as_deref().is_some_and(configures)
            || included.iter().any(|i| i == path)
            || self.config.as_deref() == Some(path)
            || (path.file_name()).is_some_and(|n| IGNORE_FILES.iter().any(|i| n == *i))
                && (path.parent())
                    .is_some_and(|d| d.starts_with(&self.root) || self.root.starts_with(d))
            || self.baseline.as_deref() == Some(path)
    }

    /// Whether a package marker that appeared or disappeared (`src/__init__.py`, a root
    /// `__init__.py`), or the names a root `__init__.py` binds, switched the module layout the
    /// folder was indexed with (`ModuleLayout`): module names under `src/`, or the imports of a
    /// root that is a package, change with it.
    fn layout_changed(&self, deleted: &FxHashSet<PathBuf>) -> bool {
        self.workspace.as_ref().is_some_and(|ws| {
            let gone = |p: &Path| deleted.contains(p);
            ModuleLayout::detect_without(&ws.env.root, &ws.env.cfg, &gone) != ws.env.layout
        })
    }
}

#[derive(Default)]
struct State {
    /// The selection options of `heki server` over the configuration.
    selectors: Selectors,
    /// The `python` initialization option: the interpreter the editor selected, taken for the
    /// library types of a project that reads them.
    python: Option<PathBuf>,
    /// The `config` initialization option: the configuration file of every folder, relative to
    /// the folder or absolute, as `--config` names it.
    config: Option<PathBuf>,
    /// The workspace folders, each checked as a project of its own. A file shows the
    /// diagnostics of the innermost folder whose project has it ([`State::owner`]); every
    /// folder whose project has it analyzes its changes.
    folders: Vec<Folder>,
    /// The folder of the latest edit (`heki/stats`: `last_summary_changed` and the others).
    last_edited: Option<usize>,
    /// The client registers file watchers on request (`workspace/didChangeWatchedFiles`).
    watch_files: bool,
    /// The globs the client was asked to watch (see [`State::loaded_watch_change`]).
    watched_loaded: Vec<String>,
    docs: FxHashMap<PathBuf, Doc>,
    /// Last published heki diagnostics per file (code actions read them).
    diags: FxHashMap<PathBuf, Published>,
    /// The client applies versioned document edits (`workspaceEdit.documentChanges`).
    versioned_edits: bool,
    /// Files a `workspace/didChangeWatchedFiles` Deleted event reported, until a Created or
    /// Changed event or a save names them again: what the disk shows does not bring them back
    /// (`State::source_of`).
    deleted: FxHashSet<PathBuf>,
    /// Debounce tokens per document.
    generation: FxHashMap<PathBuf, u64>,
    /// Documents with a `didChange` edit still waiting for its debounce delay.
    debouncing: BTreeSet<PathBuf>,
    /// Debouncing documents superseded before a save, watched-file change, or close flushed them,
    /// whose next debounced analysis also flushes only the dependents it invalidates.
    flush_after_debounce: FxHashSet<PathBuf>,
    /// Monotonic counter incremented when a folder loads, a document opens, a file is removed or
    /// marked unreadable, or an analysis changes dependents or rechecked files.
    index_rev: u64,
    /// Monotonic identifier assigned to each deferred replay batch for O(1) deduplication.
    next_replay_batch: u64,
    /// Flushed or directly handled documents mapped to `index_rev` when the triggering
    /// operation finished, so their retained debounce timer is a no-op unless `index_rev` moves.
    flushed_rev: FxHashMap<PathBuf, u64>,
}

struct FolderTargets {
    folder: usize,
    pending: BTreeSet<PathBuf>,
    rechecked: BTreeSet<PathBuf>,
}

#[derive(Default)]
struct FlushedDebouncing {
    pubs: Vec<Publish>,
    /// Captured documents analyzed or handed off to the caller's own analysis, ready to record
    /// `index_rev` once the triggering operation finishes.
    flushed: Vec<PathBuf>,
}

fn insert_replay_batch(
    map: &mut FxHashMap<PathBuf, FxHashMap<u64, Arc<BTreeSet<PathBuf>>>>,
    caller: PathBuf,
    batch_id: u64,
    batch: &Arc<BTreeSet<PathBuf>>,
) {
    map.entry(caller)
        .or_default()
        .entry(batch_id)
        .or_insert_with(|| Arc::clone(batch));
}

/// The folder whose diagnostics `path` shows: the innermost of `folders` whose project has it.
fn owner(folders: &[Folder], path: &Path) -> Option<usize> {
    (0..folders.len())
        .filter(|&i| folders[i].accepts(path))
        .max_by_key(|&i| folders[i].root.components().count())
}

impl State {
    fn source_of(&self, path: &Path) -> Source {
        source_of(&self.docs, &self.deleted, path)
    }

    fn text_of(&self, path: &Path) -> Option<String> {
        self.source_of(path).text()
    }

    /// The open documents and the files published before.
    fn shown_files(&self) -> impl Iterator<Item = &PathBuf> {
        self.docs.keys().chain(self.diags.keys())
    }

    /// The files of [`Self::shown_files`] that show the diagnostics of folder `i` ([`owner`]).
    fn shown_in(&self, i: usize) -> BTreeSet<PathBuf> {
        (self.shown_files())
            .filter(|p| owner(&self.folders, p) == Some(i))
            .cloned()
            .collect()
    }

    /// Index every folder.
    fn load_all(&mut self) -> (Vec<Publish>, Vec<Log>, Option<usize>) {
        let (mut pubs, mut errors, mut indexed) = (Vec::new(), Vec::new(), None);
        for i in 0..self.folders.len() {
            let (p, e, n) = self.load(i);
            pubs.extend(p);
            errors.extend(e);
            indexed = n.map(|n| n + indexed.unwrap_or(0)).or(indexed);
        }
        (pubs, errors, indexed)
    }

    /// Index folder `i` (again, when its configuration or an ignore file changed), then publish
    /// the diagnostics of the files it showed or has now: open documents, files published
    /// before, the files that do not parse or decode, and, when it is indexed again, every file
    /// that entered its project (as a created file's are). Returns the number of indexed files
    /// (`None`: the configuration is invalid; nothing in the folder is analyzed).
    fn load(&mut self, i: usize) -> (Vec<Publish>, Vec<Log>, Option<usize>) {
        let shown_before = self.shown_in(i);
        let indexed_before: Option<BTreeSet<PathBuf>> =
            (self.folders[i].workspace.as_ref()).map(|ws| ws.indexed().cloned().collect());
        let overrides: FxHashMap<PathBuf, String> = self
            .docs
            .iter()
            .map(|(p, d)| (p.clone(), d.text.clone()))
            .collect();
        let removed: FxHashSet<PathBuf> = self
            .deleted
            .iter()
            .filter(|p| !self.docs.contains_key(*p))
            .cloned()
            .collect();
        let paths = [self.folders[i].root.clone()];
        let config = self.folders[i].config.clone();
        // The root the load below finds, as `ProjectOptions` searches from the folder.
        let loaded_root = find_root(&paths[0], &paths[0]);
        let opts = ProjectOptions {
            paths: &paths,
            working_dir: Some(&paths[0]),
            config: config.as_deref(),
            overrides: Some(&overrides),
            removed: Some(&removed),
            python: heki_env::environment::Choices {
                python: self.python.as_deref(),
                discover: None,
            },
            ..ProjectOptions::default()
        };
        let loaded = {
            let read = run_reader(&self.docs, &self.deleted);
            let texts = RunTexts::new(&read);
            let loaded = Workspace::load(&opts, &self.selectors, None, Facts::Inspect, &texts);
            // The checks may fail on a rule option in a file no one opened: the error is
            // logged when the folder loads ([`Self::show_failures`]), as `heki check` fails.
            loaded.map(|(mut ws, errors)| {
                ws.check_option_modules(&texts);
                (ws, errors)
            })
        };
        let folder = &mut self.folders[i];
        folder.loaded_root = Some(loaded_root);
        folder.included = folder.included_config_files();
        folder.pending.clear();
        folder.rechecked.clear();
        folder.deferred_rechecks.clear();
        let (workspace, errors, reported) = match loaded {
            Ok((ws, errors)) => {
                folder.baseline = ws.baseline_path().map(Path::to_path_buf);
                let environment = environment_warnings(&ws.env.python);
                let unjudged = unjudged_importers(&ws);
                let unmatched = unmatched_entries(&ws, &paths[0]);
                // A file that does not parse or decode is a report of its own
                // (`Workspace::diagnose`), published with the others: only a failed read is
                // logged.
                let (reported, failed): (Vec<FileError>, Vec<FileError>) =
                    errors.into_iter().partition(|e| e.kind.is_report());
                let reported = reported.into_iter().map(|e| e.path).collect();
                (
                    Some(ws),
                    (failed.iter().map(ToString::to_string))
                        .chain(environment)
                        .chain(unjudged)
                        .map(Log::from)
                        .chain(unmatched)
                        .collect(),
                    reported,
                )
            }
            Err(e) => {
                folder.baseline = e.baseline_path();
                let problem = e.explain().locate(opts.config_file().as_deref());
                (None, vec![Log::from(logged(&problem))], Vec::new())
            }
        };
        let indexed = workspace.as_ref().map(|ws| ws.stats().indexed_files);
        let entered: Vec<PathBuf> = match (&workspace, &indexed_before) {
            (Some(ws), Some(before)) => (ws.indexed())
                .filter(|p| !before.contains(*p))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        self.folders[i].workspace = workspace;
        // A reload logs the error its checks fail on again, as a failed load logs its own.
        self.folders[i].failed = None;
        let mut files = shown_before;
        files.extend(entered);
        let reported: Vec<PathBuf> = (reported.into_iter())
            .filter(|p| owner(&self.folders, p) == Some(i))
            .collect();
        files.extend(reported);
        let now_shown: Vec<PathBuf> = (self.shown_files())
            .filter(|p| owner(&self.folders, p).is_none_or(|o| o == i))
            .cloned()
            .collect();
        files.extend(now_shown);
        self.index_rev += 1;
        (self.republish(files), errors, indexed)
    }

    /// Publish the diagnostics of `files` from the folder each shows ([`owner`]), checked
    /// against its index as it is (a file that is not text in its encoding has its report); a
    /// file no folder has shows none.
    fn republish(&mut self, files: BTreeSet<PathBuf>) -> Vec<Publish> {
        let read = run_reader(&self.docs, &self.deleted);
        let texts = RunTexts::new(&read);
        let mut pubs = Vec::new();
        for p in files {
            let ws = owner(&self.folders, &p).and_then(|o| self.folders[o].workspace.as_mut());
            let diags = match (ws, texts.get(&p)) {
                (Some(ws), Some(file)) => ws.diagnose(&p, &file.text, &texts),
                (Some(ws), None) => file_report(ws, &p, &source_of(&self.docs, &self.deleted, &p)),
                (None, _) => Vec::new(),
            };
            pubs.extend(publish(&mut self.diags, &self.docs, &texts, &p, diags));
        }
        pubs
    }

    /// `pubs` and `errors` of an analysis, with what the checks that fail on a rule option change
    /// in them ([`Workspace::check_failure`]). A folder whose checks fail shows no diagnostics,
    /// and logs the error when it starts or changes, as a configuration that fails to load does:
    /// `heki check` fails with the error and reports nothing. A folder whose checks pass again
    /// publishes what its files show.
    fn show_failures(
        &mut self,
        (mut pubs, mut errors): (Vec<Publish>, Vec<Log>),
    ) -> (Vec<Publish>, Vec<Log>) {
        for i in 0..self.folders.len() {
            let failure = (self.folders[i].workspace.as_ref()).and_then(Workspace::check_failure);
            let before = std::mem::replace(&mut self.folders[i].failed, failure.clone());
            let Some(failure) = failure else {
                if before.is_some() {
                    let files = self.shown_in(i);
                    pubs.extend(self.republish(files));
                }
                continue;
            };
            if before.as_ref() != Some(&failure) {
                errors.push(Log::from(logged(&failure)));
            }
            // What the analysis publishes in the folder shows nothing, and once the checks start
            // failing, neither does what its files showed before.
            for p in (pubs.iter_mut()).filter(|p| owner(&self.folders, &p.path) == Some(i)) {
                p.diagnostics.clear();
                if let Some(published) = self.diags.get_mut(&p.path) {
                    published.diags.clear();
                }
            }
            if before.is_none() {
                let read = run_reader(&self.docs, &self.deleted);
                let texts = RunTexts::new(&read);
                for path in self.shown_in(i) {
                    pubs.extend(publish(
                        &mut self.diags,
                        &self.docs,
                        &texts,
                        &path,
                        Vec::new(),
                    ));
                }
            }
        }
        (pubs, errors)
    }

    /// Re-analyze one document (or saved file) in every folder whose project has it, and queue
    /// the files it affects there.
    fn reanalyze(&mut self, path: &Path, text: &str) -> Option<Publish> {
        self.reanalyze_except(path, text, &[])
    }

    /// [`Self::reanalyze`] in the folders other than `loaded`, which were just loaded with the
    /// text and showed it.
    fn reanalyze_except(&mut self, path: &Path, text: &str, loaded: &[usize]) -> Option<Publish> {
        self.reanalyze_with_targets(path, text, loaded, false).0
    }

    /// Analyze `path` in the folders other than `loaded` and return its publication plus, when
    /// `collect_targets` is set, the dependents and rechecked files each affected folder queued.
    fn reanalyze_with_targets(
        &mut self,
        path: &Path,
        text: &str,
        loaded: &[usize],
        collect_targets: bool,
    ) -> (Option<Publish>, Vec<FolderTargets>) {
        let read = run_reader(&self.docs, &self.deleted);
        let texts = RunTexts::new(&read);
        let shows = owner(&self.folders, path);
        let mut shown = None;
        let mut targets = Vec::new();
        for (i, folder) in self.folders.iter_mut().enumerate() {
            let Some(ws) =
                (folder.workspace.as_mut()).filter(|ws| !loaded.contains(&i) && ws.accepts(path))
            else {
                continue;
            };
            let outcome = ws.edit(path, text, &texts);
            self.last_edited = Some(i);
            // Analyzed against the current index: no queued re-analysis of it is left to do.
            folder.pending.remove(path);
            folder.rechecked.remove(path);
            let stats = ws.stats();
            let has_targets = !outcome.affected.is_empty() || !outcome.rechecked.is_empty();
            if has_targets
                || stats.last_summary_changed
                || stats.last_decls_changed
                || stats.last_structure_changed
            {
                self.index_rev += 1;
            }
            if collect_targets && has_targets {
                targets.push(FolderTargets {
                    folder: i,
                    pending: outcome.affected.iter().cloned().collect(),
                    rechecked: outcome.rechecked.iter().cloned().collect(),
                });
            }
            folder.pending.extend(outcome.affected);
            folder.rechecked.extend(outcome.rechecked);
            if shows == Some(i) {
                shown = Some(outcome.diagnostics);
            }
        }
        let pub_ = match shown {
            Some(diags) => publish(&mut self.diags, &self.docs, &texts, path, diags),
            // No folder has the file: once one is loaded, it shows nothing.
            None if shows.is_none() && self.folders.iter().any(|f| f.workspace.is_some()) => {
                publish(&mut self.diags, &self.docs, &texts, path, Vec::new())
            }
            None => None,
        };
        (pub_, targets)
    }

    /// Re-analyze every queued file and, in turn, what those re-analyses affect, in each
    /// folder; a queued file that is neither open nor readable has no diagnostics
    /// (`State::source_of`). A file shows what the folder it belongs to found ([`owner`]).
    fn flush_pending(&mut self) -> Vec<Publish> {
        let targets = (0..self.folders.len())
            .map(|i| FolderTargets {
                folder: i,
                pending: std::mem::take(&mut self.folders[i].pending),
                rechecked: std::mem::take(&mut self.folders[i].rechecked),
            })
            .filter(|t| !t.pending.is_empty() || !t.rechecked.is_empty())
            .collect();
        self.flush_targets(targets)
    }

    /// Re-analyze only the queued `targets` (and transitively what those re-analyses affect),
    /// leaving unrelated entries in each folder's queues untouched.
    fn flush_targets(&mut self, targets: Vec<FolderTargets>) -> Vec<Publish> {
        let mut pubs = Vec::new();
        let (docs, deleted) = (&self.docs, &self.deleted);
        let read = run_reader(docs, deleted);
        let texts = RunTexts::new(&read);
        let mut changed = false;
        for target in targets {
            let i = target.folder;
            let folder = &mut self.folders[i];
            for p in &target.pending {
                folder.pending.remove(p);
            }
            for p in &target.rechecked {
                folder.rechecked.remove(p);
            }
            let ws = (folder.workspace.as_mut())
                .expect("files are queued only by an analysis of the loaded folder");
            let (results, skipped_debouncing) = ws.refresh_edited_preserving(
                target.pending,
                target.rechecked,
                &folder.pending,
                &self.debouncing,
                &|p| source_of(docs, deleted, p),
                &texts,
            );
            changed |= !results.is_empty();
            if !skipped_debouncing.is_empty() && !results.is_empty() {
                let batch_id = self.next_replay_batch;
                self.next_replay_batch += 1;
                let consumers = Arc::new(results.keys().cloned().collect::<BTreeSet<_>>());
                let folder = &mut self.folders[i];
                for caller in skipped_debouncing {
                    insert_replay_batch(
                        &mut folder.deferred_rechecks,
                        caller,
                        batch_id,
                        &consumers,
                    );
                }
            }
            let folder = &mut self.folders[i];
            for path in results.keys() {
                folder.pending.remove(path);
                folder.rechecked.remove(path);
            }
            for (path, outcome) in results {
                if owner(&self.folders, &path).is_some_and(|o| o != i) {
                    continue;
                }
                match outcome {
                    Some(outcome) => {
                        pubs.extend(publish(
                            &mut self.diags,
                            docs,
                            &texts,
                            &path,
                            outcome.diagnostics,
                        ));
                    }
                    None => pubs.extend(clear(&mut self.diags, docs, &path)),
                }
            }
        }
        if changed {
            self.index_rev += 1;
        }
        pubs
    }

    fn clear_deferred_rechecks(&mut self, caller: &Path) {
        for folder in &mut self.folders {
            folder.deferred_rechecks.remove(caller);
        }
    }

    fn take_deferred_rechecks(
        &mut self,
        caller: &Path,
        targets: Vec<FolderTargets>,
    ) -> Vec<FolderTargets> {
        let mut out = Vec::new();
        for target in targets {
            let i = target.folder;
            if let Some(batches) = self.folders[i].deferred_rechecks.remove(caller) {
                let mut rechecked = BTreeSet::new();
                let mut skipped_check_only = Vec::new();
                for (is_pending, p) in target
                    .pending
                    .into_iter()
                    .map(|p| (true, p))
                    .chain(target.rechecked.into_iter().map(|p| (false, p)))
                {
                    if !batches.values().any(|batch| batch.contains(&p)) {
                        continue;
                    }
                    if self.debouncing.contains(&p) {
                        if is_pending {
                            for (&batch_id, batch) in &batches {
                                insert_replay_batch(
                                    &mut self.folders[i].deferred_rechecks,
                                    p.clone(),
                                    batch_id,
                                    batch,
                                );
                            }
                        } else if self.folders[i].pending.contains(&p) {
                            skipped_check_only.push(p);
                        }
                        continue;
                    }
                    rechecked.insert(p);
                }
                if !rechecked.is_empty() {
                    if !skipped_check_only.is_empty() {
                        let batch_id = self.next_replay_batch;
                        self.next_replay_batch += 1;
                        let batch = Arc::new(rechecked.clone());
                        for p in skipped_check_only {
                            insert_replay_batch(
                                &mut self.folders[i].deferred_rechecks,
                                p,
                                batch_id,
                                &batch,
                            );
                        }
                    }
                    out.push(FolderTargets {
                        folder: i,
                        pending: BTreeSet::new(),
                        rechecked,
                    });
                }
            }
        }
        self.clear_deferred_rechecks(caller);
        out
    }

    /// Run a debounced edit timer for `path` at `generation`, skipping duplicate work when
    /// `index_rev` has not moved since a flush and replaying any deferred consumer rechecks
    /// invalidated by this edit.
    fn debounce_tick(&mut self, path: &Path, generation: u64) -> Vec<Publish> {
        let Some(text) = (self.generation.get(path) == Some(&generation))
            .then(|| self.docs.get(path).map(|d| d.text.clone()))
            .flatten()
        else {
            return Vec::new();
        };
        if self.flushed_rev.remove(path) == Some(self.index_rev) {
            return Vec::new();
        }
        self.debouncing.remove(path);
        let deferred = self.flush_after_debounce.remove(path);
        let has_rechecks = self
            .folders
            .iter()
            .any(|f| f.deferred_rechecks.contains_key(path));
        let (p, targets) = self.reanalyze_with_targets(path, &text, &[], deferred || has_rechecks);
        let mut pubs: Vec<Publish> = p.into_iter().collect();
        if deferred {
            self.clear_deferred_rechecks(path);
            pubs.extend(self.flush_targets(targets));
        } else if has_rechecks {
            let rechecks = self.take_deferred_rechecks(path, targets);
            if !rechecks.is_empty() {
                pubs.extend(self.flush_targets(rechecks));
            }
        }
        pubs
    }

    /// Cancel any pending debounced analysis of `path`.
    fn clear_debounce(&mut self, path: &Path) {
        self.debouncing.remove(path);
        self.flush_after_debounce.remove(path);
        self.clear_deferred_rechecks(path);
        self.flushed_rev.remove(path);
        if let Some(g) = self.generation.get_mut(path) {
            *g += 1;
        }
    }

    /// Capture every document currently waiting for its debounce delay together with its
    /// generation, so a triggering notification only flushes edits received before it.
    fn snapshot_debouncing(&self) -> Vec<(PathBuf, u64)> {
        self.debouncing
            .iter()
            .filter_map(|p| Some((p.clone(), *self.generation.get(p)?)))
            .collect()
    }

    /// Analyze every document from `snapshot` whose debounced edit is still pending (other than
    /// those `skip` names) so their summaries enter the index before a save, watched-file change,
    /// or close runs. Edits to non-skipped documents received after `snapshot` was taken keep
    /// their own debounce timer (and flush only their own invalidated dependents when they run);
    /// captured documents handled now (including skipped ones) keep their timer so an
    /// intervening `didOpen` or index change still rechecks them, while recording `index_rev`
    /// afterward via [`Self::record_flushed`] avoids redundant rechecks when nothing changed.
    fn flush_debouncing(
        &mut self,
        snapshot: &[(PathBuf, u64)],
        skip: impl Fn(&Path) -> bool,
        loaded: &[usize],
    ) -> FlushedDebouncing {
        let mut out = FlushedDebouncing::default();
        for (path, expected_gen) in snapshot {
            if !self.debouncing.contains(path) {
                continue;
            }
            if skip(path) {
                // The caller analyzes `path` directly and flushes its dependents, so clear any
                // deferred-flush or consumer-recheck markers even when a newer edit superseded
                // `expected_gen`.
                self.flush_after_debounce.remove(path);
                self.clear_deferred_rechecks(path);
                if self.generation.get(path) == Some(expected_gen) {
                    self.debouncing.remove(path);
                    out.flushed.push(path.clone());
                }
                continue;
            }
            if self.generation.get(path) != Some(expected_gen) {
                self.flush_after_debounce.insert(path.clone());
                continue;
            }
            self.debouncing.remove(path);
            self.flush_after_debounce.remove(path);
            self.clear_deferred_rechecks(path);
            if let Some(text) = self.docs.get(path).map(|d| d.text.clone()) {
                out.pubs.extend(self.reanalyze_except(path, &text, loaded));
                out.flushed.push(path.clone());
            }
        }
        out
    }

    /// Record the current `index_rev` for documents already analyzed or handled by a save,
    /// watched-file change, or close so their retained debounce timer skips duplicate work.
    fn record_flushed(&mut self, flushed: Vec<PathBuf>) {
        for path in flushed {
            self.flushed_rev.insert(path, self.index_rev);
        }
    }

    /// A document was saved: the folders whose module layout the save switched are loaded
    /// again, the others re-analyze it, then every queued file.
    fn saved(&mut self, path: &Path, debouncing: &[(PathBuf, u64)]) -> (Vec<Publish>, Vec<Log>) {
        let (mut pubs, mut errors) = (Vec::new(), Vec::new());
        let loaded: Vec<usize> = (0..self.folders.len())
            .filter(|&i| self.folders[i].layout_changed(&self.deleted))
            .collect();
        for &i in &loaded {
            let (p, e, _) = self.load(i);
            pubs.extend(p);
            errors.extend(e);
        }
        let Some(text) = self.text_of(path) else {
            return (pubs, errors);
        };
        let flushed = self.flush_debouncing(debouncing, |p| p == path, &loaded);
        pubs.extend(flushed.pubs);
        pubs.extend(self.reanalyze_except(path, &text, &loaded));
        self.note_data_directories();
        pubs.extend(self.flush_pending());
        self.record_flushed(flushed.flushed);
        (pubs, errors)
    }

    /// Files changed on the disk (`workspace/didChangeWatchedFiles`): a folder whose
    /// configuration, summary snapshot, ignore file, or module layout changed is loaded again,
    /// as `heki check --watch` does. In the others, a created or changed file is re-analyzed
    /// like a saved document (an open document with its own text), one that cannot be read is
    /// a module heki knows nothing about, a deleted one leaves the project; then everything they
    /// affect is re-analyzed.
    fn files_changed(
        &mut self,
        changes: Vec<FileEvent>,
        debouncing: &[(PathBuf, u64)],
    ) -> (Vec<Publish>, Vec<Log>) {
        let changes: Vec<(PathBuf, FileChangeType)> = changes
            .into_iter()
            .filter_map(|c| Some((path_of(&c.uri)?, c.typ)))
            .collect();
        // Before the configuration or the layout is looked at: a deleted package marker or
        // module counts as gone for both.
        for (path, typ) in &changes {
            if *typ == FileChangeType::DELETED {
                self.deleted.insert(path.clone());
            } else {
                self.deleted.remove(path);
            }
        }
        let loaded: Vec<usize> = (0..self.folders.len())
            .filter(|&i| {
                let folder = &self.folders[i];
                let included = folder.included_config_files();
                changes.iter().any(|(p, _)| folder.reloads_on(p, &included))
                    || folder.layout_changed(&self.deleted)
            })
            .collect();
        let (mut pubs, mut errors) = (Vec::new(), Vec::new());
        for &i in &loaded {
            let (p, e, _) = self.load(i);
            pubs.extend(p);
            errors.extend(e);
        }
        let active: Vec<(PathBuf, Vec<usize>)> = changes
            .into_iter()
            .filter_map(|(path, typ)| {
                let folders: Vec<usize> = (0..self.folders.len())
                    .filter(|i| !loaded.contains(i) && self.folders[*i].accepts(&path))
                    .collect();
                // An open document's text is the file's until it is closed (`State::closed`), also
                // when the file leaves the disk.
                if folders.is_empty()
                    || (typ == FileChangeType::DELETED && self.docs.contains_key(&path))
                {
                    return None;
                }
                Some((path, folders))
            })
            .collect();
        let mut flushed = Vec::new();
        if !active.is_empty() {
            let changing: FxHashSet<&Path> = active.iter().map(|(p, _)| p.as_path()).collect();
            let done = self.flush_debouncing(debouncing, |p| changing.contains(p), &loaded);
            pubs.extend(done.pubs);
            flushed = done.flushed;
        }
        for (path, folders) in active {
            match self.source_of(&path) {
                Source::Text(text) => pubs.extend(self.reanalyze_except(&path, &text, &loaded)),
                gone_or_unreadable => {
                    self.index_rev += 1;
                    let read = run_reader(&self.docs, &self.deleted);
                    let texts = RunTexts::new(&read);
                    // A file that is not text in its encoding keeps its report, as in
                    // `heki check`, from the folder that shows it.
                    let report = (owner(&self.folders, &path))
                        .and_then(|o| self.folders[o].workspace.as_ref())
                        .map(|ws| file_report(ws, &path, &gone_or_unreadable))
                        .unwrap_or_default();
                    for i in folders {
                        let folder = &mut self.folders[i];
                        let ws = folder.workspace.as_mut().expect("it accepts the file");
                        let affected = if matches!(gone_or_unreadable, Source::Gone) {
                            ws.remove(&path, &texts)
                        } else {
                            ws.unreadable(&path, &texts)
                        };
                        folder.pending.extend(affected);
                        folder.pending.remove(&path);
                        folder.rechecked.remove(&path);
                    }
                    pubs.extend(if report.is_empty() {
                        clear(&mut self.diags, &self.docs, &path)
                    } else {
                        publish(&mut self.diags, &self.docs, &texts, &path, report)
                    });
                }
            }
        }
        self.note_data_directories();
        pubs.extend(self.flush_pending());
        self.record_flushed(flushed);
        (pubs, errors)
    }

    /// Queue the files whose checks the files on the disk that are no modules change
    /// ([`Workspace::note_data_directories`]).
    fn note_data_directories(&mut self) {
        for folder in &mut self.folders {
            if let Some(ws) = folder.workspace.as_mut() {
                // Other files are not watched all the time: the disk tells whether they are there.
                let watched =
                    |path: &Path| path.extension().is_some_and(|e| e == "py" || e == "toml");
                // An open document is there, as in `Self::load`.
                let gone = |path: &Path| {
                    watched(path) && self.deleted.contains(path) && !self.docs.contains_key(path)
                };
                folder.rechecked.extend(ws.note_data_directories(&gone));
            }
        }
    }

    /// Workspace folders were added or removed: the files a removed folder showed show what
    /// the folder that has them now finds, or nothing; an added folder is loaded.
    fn folders_changed(
        &mut self,
        added: Vec<PathBuf>,
        removed: &[PathBuf],
    ) -> (Vec<Publish>, Vec<Log>) {
        let removed_roots: Vec<PathBuf> = removed.iter().map(|p| folder_path(p)).collect();
        let gone = |f: &Folder| removed.contains(&f.named) || removed_roots.contains(&f.root);
        let orphaned: BTreeSet<PathBuf> = (self.shown_files())
            .filter(|p| owner(&self.folders, p).is_some_and(|o| gone(&self.folders[o])))
            .cloned()
            .collect();
        self.folders.retain(|f| !gone(f));
        self.last_edited = None;
        let mut pubs = self.republish(orphaned);
        let mut errors = Vec::new();
        let config = self.config.clone();
        for folder in added.into_iter().map(|f| Folder::new(f, config.as_deref())) {
            if self.folders.iter().all(|f| f.root != folder.root) {
                self.folders.push(folder);
                let (p, e, _) = self.load(self.folders.len() - 1);
                pubs.extend(p);
                errors.extend(e);
            }
        }
        (pubs, errors)
    }

    /// What the client has to be told so that it watches the baselines and the `include`d
    /// files the last loads named, and the directories [`Workspace::gone_module_directories`]
    /// tells, whatever files they hold, with the files of their name beside them (an extension
    /// module or its source): the registration made for others is withdrawn, then the new one is
    /// made.
    fn loaded_watch_change(&mut self) -> Option<(bool, Option<Registration>)> {
        let glob = |path: &Path| literal_glob(&path.to_string_lossy());
        let files = (self.folders.iter())
            .flat_map(|f| f.baseline.iter().chain(&f.included).chain(&f.config));
        let directories = (self.folders.iter().filter_map(|f| f.workspace.as_ref()))
            .flat_map(Workspace::gone_module_directories)
            .flat_map(|directory| ["/**", ".*"].map(|files| glob(&directory) + files));
        let loaded: Vec<String> = (files.map(|path| glob(path)).chain(directories))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !self.watch_files || self.watched_loaded == loaded {
            return None;
        }
        let withdraw = !self.watched_loaded.is_empty();
        let register = (!loaded.is_empty()).then(|| loaded_files_registration(&loaded));
        self.watched_loaded = loaded;
        Some((withdraw, register))
    }

    /// The engine counters of the loaded folders added up; the outcome of the latest edit is
    /// that of its folder.
    fn engine_stats(&self) -> EngineStats {
        let mut total = EngineStats::default();
        for ws in self.folders.iter().filter_map(|f| f.workspace.as_ref()) {
            let s = ws.stats();
            total.indexed_files += s.indexed_files;
            total.edited_reanalyses += s.edited_reanalyses;
            total.dependent_reanalyses += s.dependent_reanalyses;
            total.shared_judgments += s.shared_judgments;
        }
        let latest = (self.last_edited).and_then(|i| self.folders.get(i)?.workspace.as_ref());
        if let Some(s) = latest.map(Workspace::stats) {
            total.last_summary_changed = s.last_summary_changed;
            total.last_decls_changed = s.last_decls_changed;
            total.last_structure_changed = s.last_structure_changed;
        }
        total
    }

    /// A document was closed (`was_open`: it was open): the file on the disk is its text again.
    /// In each folder whose index took another text (an unsaved edit was discarded, or one
    /// still waiting for its debounced analysis), the index forgets it: the file is re-analyzed
    /// from the disk, stays a module heki knows nothing about when the disk text cannot be
    /// read, or leaves the project when it is not on the disk or a Deleted event reported it,
    /// and so is everything that affects. The document's diagnostics leave with it, except the
    /// report of a disk text that is not text in its encoding, which `heki check` shows too.
    fn closed(
        &mut self,
        path: &Path,
        uri: Url,
        was_open: bool,
        debouncing: &[(PathBuf, u64)],
    ) -> (Vec<Publish>, Vec<Log>) {
        let mut pubs = Vec::new();
        let disk = self.source_of(path);
        let report = (owner(&self.folders, path))
            .and_then(|o| self.folders[o].workspace.as_ref())
            .map(|ws| file_report(ws, path, &disk))
            .unwrap_or_default();
        let mut queued = false;
        {
            let read = run_reader(&self.docs, &self.deleted);
            let texts = RunTexts::new(&read);
            for folder in &mut self.folders {
                let Some(ws) = (folder.workspace.as_mut()).filter(|ws| {
                    was_open
                        && ws.accepts(path)
                        && !matches!(&disk, Source::Text(on_disk) if ws.took(path, on_disk))
                }) else {
                    continue;
                };
                // The run ends before the re-analyses it queued.
                queued = true;
                match &disk {
                    Source::Text(on_disk) => {
                        let outcome = ws.edit(path, on_disk, &texts);
                        folder.pending.remove(path);
                        folder.rechecked.remove(path);
                        folder.pending.extend(outcome.affected);
                        folder.rechecked.extend(outcome.rechecked);
                    }
                    Source::Unreadable(_) => {
                        let affected = ws.unreadable(path, &texts);
                        folder.pending.extend(affected);
                    }
                    Source::Gone => {
                        let affected = ws.remove(path, &texts);
                        folder.pending.extend(affected);
                        folder.pending.remove(path);
                        folder.rechecked.remove(path);
                    }
                }
            }
        }
        if queued {
            self.index_rev += 1;
            let flushed = self.flush_debouncing(debouncing, |_| false, &[]);
            pubs.extend(flushed.pubs);
            self.note_data_directories();
            pubs.extend(self.flush_pending());
            self.record_flushed(flushed.flushed);
        }
        self.diags.remove(path);
        if report.is_empty() {
            pubs.push(Publish {
                path: path.to_path_buf(),
                uri,
                diagnostics: Vec::new(),
                version: None,
            });
        } else {
            let read = run_reader(&self.docs, &self.deleted);
            pubs.extend(publish(
                &mut self.diags,
                &self.docs,
                &RunTexts::new(&read),
                path,
                report,
            ));
        }
        (pubs, Vec::new())
    }
}

/// The text of a related file: the open document or deletion `texts` holds, else the disk,
/// read here without the state lock and dropped once its locations are converted.
fn related_text(texts: &FxHashMap<PathBuf, Option<String>>, path: &Path) -> Option<String> {
    match texts.get(path) {
        Some(text) => text.clone(),
        None => Source::read(path).text(),
    }
}

/// An open document's text; else nothing for a file a Deleted event reported (on Windows a
/// deleted file stays visible on the disk, unreadable, until its last handle closes); else what
/// reading the disk finds.
fn source_of(docs: &FxHashMap<PathBuf, Doc>, deleted: &FxHashSet<PathBuf>, path: &Path) -> Source {
    match docs.get(path) {
        Some(d) => Source::Text(d.text.clone()),
        None if deleted.contains(path) => Source::Gone,
        None => Source::read(path),
    }
}

/// What the server logs for `problem`: what `heki check` prints for it.
fn logged(problem: &heki_env::Problem) -> String {
    let text = heki_diagnostics::render_problem(
        problem,
        &heki_diagnostics::Stylesheet::plain(),
        &heki_diagnostics::file_line,
    );
    text.trim_end().to_owned()
}

/// The report of `path` that `ws` shows when `source` is not text in its encoding
/// ([`Workspace::file_report`]); none for a file with a text, one that cannot be read, or one
/// that is gone.
fn file_report(ws: &Workspace, path: &Path, source: &Source) -> Vec<Diagnostic> {
    match source {
        Source::Unreadable(cause) => ws.file_report(&FileError::unreadable(path, cause)),
        Source::Text(_) | Source::Gone => Vec::new(),
    }
}

const LOADED_WATCH_ID: &str = "heki-loaded-files";

/// `path` as a glob that matches only that path: the glob metacharacters of a directory or file
/// name are put in a character class. The LSP glob syntax (3.17, "Glob Pattern") has no escape
/// character and uses `/` as its separator, so a `\` is a separator on Windows and becomes `/`,
/// and elsewhere it is a file-name character, kept in a class like the metacharacters.
fn literal_glob(path: &str) -> String {
    literal_glob_for(path, cfg!(windows))
}

fn literal_glob_for(path: &str, backslash_separates: bool) -> String {
    path.chars()
        .map(|c| match c {
            '\\' if backslash_separates => "/".to_owned(),
            '\\' | '*' | '?' | '[' | '{' | '}' => format!("[{c}]"),
            c => c.to_string(),
        })
        .collect()
}

/// `workspace/didChangeWatchedFiles` registration for the files `globs` name besides those of
/// the project ([`State::loaded_watch_change`]).
fn loaded_files_registration(globs: &[String]) -> Registration {
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: globs
            .iter()
            .map(|glob| FileSystemWatcher {
                glob_pattern: GlobPattern::String(glob.clone()),
                kind: None,
            })
            .collect(),
    };
    Registration {
        id: LOADED_WATCH_ID.into(),
        method: "workspace/didChangeWatchedFiles".into(),
        register_options: serde_json::to_value(options).ok(),
    }
}

/// What one run of the server reads of the files it does not analyze (the places its reports
/// point into, the configuration): the text [`source_of`] finds, the documents as they are now.
fn run_reader<'s>(
    docs: &'s FxHashMap<PathBuf, Doc>,
    deleted: &'s FxHashSet<PathBuf>,
) -> impl Fn(&Path) -> Option<String> + Sync + 's {
    move |p| source_of(docs, deleted, p).text()
}

/// An open document's URI, else the file's.
fn uri_of(docs: &FxHashMap<PathBuf, Doc>, path: &Path) -> Option<Url> {
    match docs.get(path) {
        Some(d) => Some(d.uri.clone()),
        None => Url::from_file_path(path).ok(),
    }
}

/// The text of a file that is not text in its encoding, whose one report is at its start
/// (`invalid-syntax`): empty, which places it. `None` for other reports, which need the text.
fn without_text(diags: &[Diagnostic]) -> Option<Arc<FileText>> {
    (diags.iter())
        .all(|d| d.rule_code == heki_env::problem::INVALID_SYNTAX)
        .then(|| {
            Arc::new(FileText {
                text: String::new(),
                lines: LineIndex::from_source(""),
            })
        })
}

/// The diagnostics of `path` to publish, recorded in `published`; their positions are converted
/// with the texts of the run that found them.
fn publish(
    published: &mut FxHashMap<PathBuf, Published>,
    docs: &FxHashMap<PathBuf, Doc>,
    texts: &RunTexts<'_>,
    path: &Path,
    mut diags: Vec<Diagnostic>,
) -> Option<Publish> {
    let uri = uri_of(docs, path)?;
    // Per file: the document always shows its own boundaries (docs/lsp.md).
    heki_rules::fold_root_causes(&mut diags);
    // Positions are converted with the text; a file without diagnostics needs none (it may be
    // gone).
    let lsp = if diags.is_empty() {
        Vec::new()
    } else {
        let own = texts.get(path).or_else(|| without_text(&diags))?;
        (diags.iter())
            .map(|d| convert::diagnostic(d, &own, texts))
            .collect()
    };
    // Analyses run on the documents as they are under the state lock, so the version now is the
    // version analyzed.
    let version = docs.get(path).map(|d| d.version);
    published.insert(path.to_path_buf(), Published { version, diags });
    Some(Publish {
        path: path.to_path_buf(),
        uri,
        diagnostics: lsp,
        version,
    })
}

/// Empty diagnostics for a file that left the project.
fn clear(
    published: &mut FxHashMap<PathBuf, Published>,
    docs: &FxHashMap<PathBuf, Doc>,
    path: &Path,
) -> Option<Publish> {
    published.remove(path);
    Some(Publish {
        uri: uri_of(docs, path)?,
        path: path.to_path_buf(),
        diagnostics: Vec::new(),
        version: None,
    })
}

/// `workspace/didChangeWatchedFiles` registration for Python files and the configuration.
fn watched_files_registration() -> Registration {
    let watcher = |glob: String| FileSystemWatcher {
        glob_pattern: GlobPattern::String(glob),
        kind: None,
    };
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: vec![
            watcher("**/*.{py,pyi}".into()),
            watcher(format!("**/{{{}}}", CONFIG_FILES.join(","))),
            watcher(format!("**/{{{}}}", IGNORE_FILES.join(","))),
            // Ratchet baselines (any name; the configuration says which).
            watcher("**/*.toml".into()),
        ],
    };
    Registration {
        id: "heki-watched-files".into(),
        method: "workspace/didChangeWatchedFiles".into(),
        register_options: serde_json::to_value(options).ok(),
    }
}

pub struct Backend {
    client: Client,
    state: Arc<Mutex<State>>,
    activity: Arc<Activity>,
    /// The client sent `shutdown`: the process exits with 0 (else 1) when the session ends.
    shut_down: Arc<AtomicBool>,
    /// Held while the client's registration of the baseline is replaced, so that two changes of
    /// the baseline never interleave their unregister and register requests.
    loaded_registration: Arc<tokio::sync::Mutex<()>>,
}

impl Backend {
    fn new(client: Client, selectors: Selectors) -> Self {
        Self {
            client,
            state: Arc::new(Mutex::new(State {
                selectors,
                ..State::default()
            })),
            activity: Arc::default(),
            shut_down: Arc::default(),
            loaded_registration: Arc::default(),
        }
    }

    /// Log `errors` and send `pubs` through the `gate` [`Self::blocking`] took for them. A
    /// file published twice in one batch (re-analyzed again after the files it affected) goes
    /// out once, with its latest diagnostics; a later batch goes out later, so the client ends
    /// with the newest diagnostics of each file.
    async fn send(
        work: &Work,
        client: &Client,
        gate: tokio::sync::MutexGuard<'_, ()>,
        pubs: Vec<Publish>,
        errors: Vec<Log>,
    ) {
        for e in errors {
            client
                .log_message(e.level, format!("heki: {}", e.text))
                .await;
        }
        let latest: FxHashMap<PathBuf, usize> = (pubs.iter().enumerate())
            .map(|(i, p)| (p.path.clone(), i))
            .collect();
        for (_, p) in (pubs.into_iter().enumerate()).filter(|(i, p)| latest[&p.path] == *i) {
            client
                .publish_diagnostics(p.uri, p.diagnostics, p.version)
                .await;
            work.0.published.fetch_add(1, Ordering::SeqCst);
        }
        drop(gate);
    }

    /// Make the client watch the baseline and the `include`d files the last load read. The client's answers are not awaited.
    fn watch_loaded_files(&self) {
        let state = self.state.clone();
        let client = self.client.clone();
        let one_at_a_time = self.loaded_registration.clone();
        tokio::spawn(async move {
            // What to register is decided once the turn comes, from the newest load, so a task
            // that ran late finds the work done.
            let _turn = one_at_a_time.lock().await;
            let change = lock(&state).loaded_watch_change();
            if let Some((withdraw, register)) = change {
                if withdraw {
                    let _ = client
                        .unregister_capability(vec![Unregistration {
                            id: LOADED_WATCH_ID.into(),
                            method: "workspace/didChangeWatchedFiles".into(),
                        }])
                        .await;
                }
                if let Some(registration) = register {
                    let _ = client.register_capability(vec![registration]).await;
                }
            }
        });
    }

    /// Run the analysis `f` on the state on the analysis threads ([`analyze`]), once the
    /// analyses asked for before it have run. A panic in `f` yields `T::default()` (nothing to
    /// publish). Returns its result and the gate its publications go out through
    /// ([`Self::send`]).
    ///
    /// Each analysis leaves the index the next one reads, and the files it affects wait for a
    /// save, so the order of the analyses decides what is published: a document opened after a
    /// module it imports has to be analyzed after that module entered the index. The pool's
    /// threads take the state lock in no particular order; the turn is a fair lock that a handler
    /// queues for before its first other `await`, and handlers are first polled in message order
    /// (a debounced edit queues when its delay ends). The turn is held until `f` has returned
    /// and the handler has queued for the gate, also a fair lock, so batches go out in the order
    /// the analyses ran, whatever the time each takes to send.
    async fn blocking<'w, T: Default + Send + 'static>(
        work: &'w Work,
        state: &Arc<Mutex<State>>,
        f: impl FnOnce(&mut State) -> T + Send + 'static,
    ) -> (T, tokio::sync::MutexGuard<'w, ()>) {
        let turn = Arc::clone(&work.0.turn).lock_owned().await;
        let state = Arc::clone(state);
        let out = analyze(move || f(&mut lock(&state)))
            .await
            .unwrap_or_default();
        let gate = work.0.gate.lock().await;
        drop(turn);
        (out, gate)
    }

    /// [`Self::blocking`] for an analysis `f` that publishes, with what the checks that fail on
    /// a rule option change in it ([`State::show_failures`]).
    async fn publishing<'w>(
        work: &'w Work,
        state: &Arc<Mutex<State>>,
        f: impl FnOnce(&mut State) -> (Vec<Publish>, Vec<Log>) + Send + 'static,
    ) -> ((Vec<Publish>, Vec<Log>), tokio::sync::MutexGuard<'w, ()>) {
        Self::blocking(work, state, move |st| {
            let out = f(st);
            st.show_failures(out)
        })
        .await
    }

    /// `heki/stats`: engine counters plus whether the index is ready, how many documents are
    /// open (a client can tell when an earlier `didOpen` has been applied), and the work in
    /// flight (see [`Activity`]).
    async fn stats(&self) -> RpcResult<serde_json::Value> {
        // `in_flight` first: work that has ended has counted its publications already.
        let in_flight = self.activity.in_flight.load(Ordering::SeqCst);
        let published = self.activity.published.load(Ordering::SeqCst);
        let st = lock(&self.state);
        let mut v = if st.folders.iter().all(|f| f.workspace.is_some()) {
            let mut v = serde_json::to_value(st.engine_stats()).unwrap_or_default();
            v["ready"] = serde_json::Value::Bool(true);
            v
        } else {
            serde_json::json!({ "ready": false })
        };
        v["open_documents"] = serde_json::json!(st.docs.len());
        v["in_flight"] = serde_json::json!(in_flight);
        v["published"] = serde_json::json!(published);
        Ok(v)
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> RpcResult<InitializeResult> {
        #[allow(deprecated)]
        let named: Vec<PathBuf> = match params.workspace_folders.filter(|f| !f.is_empty()) {
            Some(folders) => folder_paths(folders),
            None => (params.root_uri.and_then(|u| u.to_file_path().ok()))
                .or_else(|| std::env::current_dir().ok())
                .into_iter()
                .collect(),
        };
        let option = |key: &str| {
            let options = params.initialization_options.as_ref();
            options.and_then(|options| options.get(key)?.as_str().map(PathBuf::from))
        };
        let (python, config) = (option("python"), option("config"));
        let mut folders: Vec<Folder> = Vec::new();
        for folder in named.into_iter().map(|f| Folder::new(f, config.as_deref())) {
            if folders.iter().all(|f| f.root != folder.root) {
                folders.push(folder);
            }
        }
        if folders.is_empty() {
            folders.push(Folder::new(PathBuf::from("."), config.as_deref()));
        }
        let workspace = params.capabilities.workspace;
        let watch_files = workspace
            .as_ref()
            .and_then(|w| w.did_change_watched_files)
            .and_then(|w| w.dynamic_registration)
            .unwrap_or(false);
        let versioned_edits = workspace
            .and_then(|w| w.workspace_edit)
            .and_then(|e| e.document_changes)
            .unwrap_or(false);
        let mut st = lock(&self.state);
        st.python = python;
        st.config = config;
        st.folders = folders;
        st.watch_files = watch_files;
        st.versioned_edits = versioned_edits;
        drop(st);
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                            include_text: Some(true),
                        })),
                        ..Default::default()
                    },
                )),
                workspace: Some(WorkspaceServerCapabilities {
                    workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                        supported: Some(true),
                        change_notifications: Some(OneOf::Left(true)),
                    }),
                    file_operations: None,
                }),
                code_action_provider: Some(CodeActionProviderCapability::Options(
                    CodeActionOptions {
                        code_action_kinds: Some(convert::OFFERED_KINDS.to_vec()),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "heki".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let work = Work::start(&self.activity);
        if lock(&self.state).watch_files {
            // Files created, changed, or deleted outside the editor (`git checkout`, code
            // generators) reach the index through these events. A client that refuses the
            // registration sends none; its documents are still analyzed.
            let client = self.client.clone();
            tokio::spawn(async move {
                let _ = client
                    .register_capability(vec![watched_files_registration()])
                    .await;
            });
        }
        let started = Instant::now();
        let ((pubs, errors, indexed), gate) = Self::blocking(&work, &self.state, |st| {
            let (pubs, errors, indexed) = st.load_all();
            let (pubs, errors) = st.show_failures((pubs, errors));
            (pubs, errors, indexed)
        })
        .await;
        if let Some(n) = indexed {
            self.client
                .log_message(
                    MessageType::INFO,
                    format!(
                        "heki: indexed {n} file(s) in {} ms",
                        started.elapsed().as_millis()
                    ),
                )
                .await;
        }
        Self::send(&work, &self.client, gate, pubs, errors).await;
        self.watch_loaded_files();
    }

    async fn shutdown(&self) -> RpcResult<()> {
        self.shut_down.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let work = Work::start(&self.activity);
        let Some(path) = path_of(&params.text_document.uri) else {
            return;
        };
        // Documents change in message order (a `didChange` or `didClose` right after this one
        // applies after it); only the analysis runs later, on the document as it is then.
        {
            let mut st = lock(&self.state);
            st.clear_debounce(&path);
            st.docs.insert(
                path.clone(),
                Doc {
                    uri: params.text_document.uri,
                    text: params.text_document.text,
                    version: params.text_document.version,
                },
            );
        }
        let ((pubs, errors), gate) = Self::publishing(&work, &self.state, move |st| {
            let text = st.docs.get(&path).map(|d| d.text.clone());
            let p = text.and_then(|text| st.reanalyze(&path, &text));
            (p.into_iter().collect(), Vec::new())
        })
        .await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let work = Work::start(&self.activity);
        let Some(path) = path_of(&params.text_document.uri) else {
            return;
        };
        let generation = {
            let mut st = lock(&self.state);
            let Some(doc) = st.docs.get_mut(&path) else {
                return;
            };
            if params.text_document.version < doc.version {
                return;
            }
            if let Some(change) = params.content_changes.into_iter().last() {
                doc.text = change.text;
            }
            doc.version = params.text_document.version;
            st.debouncing.insert(path.clone());
            st.flushed_rev.remove(&path);
            let g = st.generation.entry(path.clone()).or_default();
            *g += 1;
            *g
        };
        let state = Arc::clone(&self.state);
        let client = self.client.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DEBOUNCE).await;
            let ((pubs, errors), gate) = Self::publishing(&work, &state, move |st| {
                (st.debounce_tick(&path, generation), Vec::new())
            })
            .await;
            Self::send(&work, &client, gate, pubs, errors).await;
        });
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let work = Work::start(&self.activity);
        let Some(path) = path_of(&params.text_document.uri) else {
            return;
        };
        let debouncing = {
            let mut st = lock(&self.state);
            // The editor wrote the file.
            st.deleted.remove(&path);
            if let (Some(text), Some(doc)) = (params.text, st.docs.get_mut(&path)) {
                doc.text = text;
            }
            st.snapshot_debouncing()
        };
        let ((pubs, errors), gate) =
            Self::publishing(&work, &self.state, move |st| st.saved(&path, &debouncing)).await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
        self.watch_loaded_files();
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let work = Work::start(&self.activity);
        let debouncing = lock(&self.state).snapshot_debouncing();
        let ((pubs, errors), gate) = Self::publishing(&work, &self.state, move |st| {
            st.files_changed(params.changes, &debouncing)
        })
        .await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
        self.watch_loaded_files();
    }

    async fn did_change_workspace_folders(&self, params: DidChangeWorkspaceFoldersParams) {
        let work = Work::start(&self.activity);
        let added = folder_paths(params.event.added);
        let removed = folder_paths(params.event.removed);
        let ((pubs, errors), gate) = Self::publishing(&work, &self.state, move |st| {
            st.folders_changed(added, &removed)
        })
        .await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
        self.watch_loaded_files();
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let work = Work::start(&self.activity);
        let Some(path) = path_of(&params.text_document.uri) else {
            return;
        };
        let (was_open, debouncing) = {
            let mut st = lock(&self.state);
            st.clear_debounce(&path);
            let was_open = st.docs.remove(&path).is_some();
            (was_open, st.snapshot_debouncing())
        };
        let uri = params.text_document.uri;
        let ((pubs, errors), gate) = Self::publishing(&work, &self.state, move |st| {
            st.closed(&path, uri, was_open, &debouncing)
        })
        .await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
        self.watch_loaded_files();
    }

    async fn code_action(&self, params: CodeActionParams) -> RpcResult<Option<CodeActionResponse>> {
        let Some(path) = path_of(&params.text_document.uri) else {
            return Ok(None);
        };
        let only = params.context.only;
        if !convert::RequestedKinds(only.as_deref()).any_offered() {
            return Ok(Some(Vec::new()));
        }
        let (text, uri, version, hits, texts, lint) = {
            let st = lock(&self.state);
            let (Some(doc), Some(published)) = (st.docs.get(&path), st.diags.get(&path)) else {
                return Ok(None);
            };
            // Edits computed on another version of the document (an edit is waiting for its
            // debounced analysis) would land on the wrong text.
            if published.version != Some(doc.version) {
                return Ok(None);
            }
            let lines = LineIndex::from_source(&doc.text);
            let hits: Vec<_> =
                convert::touching(&doc.text, &lines, &published.diags, &params.range)
                    .into_iter()
                    .cloned()
                    .collect();
            let mut texts = FxHashMap::default();
            for p in hits.iter().flat_map(|d| {
                let related = d.related.iter().map(|r| &r.path);
                related.chain(d.contract_locations.iter().map(|c| &c.path))
            }) {
                match st.docs.get(p) {
                    Some(d) => {
                        texts.insert(p.clone(), Some(d.text.clone()));
                    }
                    None if st.deleted.contains(p) => {
                        texts.insert(p.clone(), None);
                    }
                    None => {}
                }
            }
            let version = st.versioned_edits.then_some(doc.version);
            let lint = (owner(&st.folders, &path))
                .and_then(|o| st.folders[o].workspace.as_ref())
                .map(|ws| ws.env.cfg.lint.clone())
                .unwrap_or_default();
            (
                doc.text.clone(),
                doc.uri.clone(),
                version,
                hits,
                texts,
                lint,
            )
        };
        if hits.is_empty() {
            return Ok(Some(Vec::new()));
        }
        // The edits are checked by parsing the document, which needs the analysis stack.
        let actions = analyze(move || {
            let read = |p: &Path| related_text(&texts, p);
            let run = RunTexts::new(&read);
            let own = FileText {
                lines: LineIndex::from_source(&text),
                text,
            };
            let lsp = |d: &Diagnostic| convert::diagnostic(d, &own, &run);
            let target = convert::EditTarget { uri: &uri, version };
            let refs: Vec<_> = hits.iter().collect();
            let kinds = convert::RequestedKinds(only.as_deref());
            convert::code_actions(&target, &own.text, &own.lines, &refs, &lsp, &lint, &kinds)
        })
        .await
        .unwrap_or_default();
        Ok(Some(
            actions
                .into_iter()
                .map(CodeActionOrCommand::CodeAction)
                .collect(),
        ))
    }
}

/// The service, ending the session at the `exit` notification: tower-lsp stops serving only at
/// the next message or the end of stdin, and a client may keep stdin open after `exit`.
struct EndAtExit<S> {
    inner: S,
    exit: Arc<tokio::sync::Notify>,
}

impl<S: tower_service::Service<Request>> tower_service::Service<Request> for EndAtExit<S> {
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let exit = request.method() == "exit";
        let handled = self.inner.call(request);
        if exit {
            self.exit.notify_one();
        }
        handled
    }
}

/// Runs `work` on the global thread pool, whose threads the command gives the stack that the
/// parser and the walks over a syntax tree need, as deep as the source is long; the runtime's
/// threads, which handle the protocol, have the platform's default. `None` when `work` panicked.
async fn analyze<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (done, result) = tokio::sync::oneshot::channel();
    rayon::spawn(move || {
        // The handler waiting for the result is gone when the session ended first.
        let _ = done.send(std::panic::catch_unwind(AssertUnwindSafe(work)));
    });
    result.await.ok()?.ok()
}

/// The runtime of the threads that handle the protocol. Tokio reports a thread the host refuses
/// to create only by panicking, and the unwinding then waits for the threads it already started,
/// which never stop: the server would hang without an answer. Nothing else runs while the
/// runtime starts, so a panic then ends the process with the error, as a pool the host refuses
/// does.
fn protocol_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(|panic| {
        let reason = panic.payload_as_str().unwrap_or_default();
        eprintln!("error: cannot create the threads that handle the protocol: {reason}");
        std::process::exit(2);
    }));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    std::panic::set_hook(report);
    runtime
}

/// How much of the client's input the server reads ahead of the protocol loop. A handler that
/// needs the state waits while an analysis holds it, and the loop waits with it; stdin is read
/// apart from the loop so that its end is seen at once. Past this much unread input the client
/// waits, as on a full pipe, and the end is seen once the loop reads again.
const INPUT_READ_AHEAD: usize = 8 << 20;

/// Serve LSP over stdin / stdout with `selectors` over the configuration of the workspace, until
/// `exit` or the end of stdin (the client closed it or went away), whatever analysis is in
/// flight: tower-lsp's `Server::serve` would first finish every handler it has started. Returns
/// whether the session ended as the protocol asks, after `shutdown`: the exit code is then 0,
/// else 1. The analyses run on the global thread pool ([`analyze`]).
pub fn run_stdio(selectors: Selectors) -> std::io::Result<bool> {
    let runtime = protocol_runtime()?;
    let shut_down = runtime.block_on(async {
        let (service, socket) = LspService::build(|client| Backend::new(client, selectors))
            .custom_method("heki/stats", Backend::stats)
            .finish();
        let shut_down = Arc::clone(&service.inner().shut_down);
        let exit = Arc::new(tokio::sync::Notify::new());
        let service = EndAtExit {
            inner: service,
            exit: Arc::clone(&exit),
        };
        let (received, mut input) = tokio::io::simplex(INPUT_READ_AHEAD);
        let mut stdin = tokio::io::stdin();
        // The loop runs on a worker thread, which a handler may hold; this thread only passes
        // the input on and watches for the end of the session.
        let serving =
            tokio::spawn(Server::new(received, tokio::io::stdout(), socket).serve(service));
        tokio::select! {
            _ = serving => {}
            _ = tokio::io::copy(&mut stdin, &mut input) => {}
            () = exit.notified() => {}
        }
        shut_down.load(Ordering::SeqCst)
    });
    // Neither the blocking thread reading stdin nor an analysis in flight is waited for.
    runtime.shutdown_background();
    Ok(shut_down)
}

/// The warnings of `heki check` on the `import-boundaries` contracts whose walks leave importers
/// of the project `ws` indexes unjudged ([`heki_rules::UnjudgedImporters`]). A contract that
/// does not compile is logged by the checks.
fn unjudged_importers(ws: &Workspace) -> Vec<String> {
    let found =
        heki_rules::unjudged_importers(&ws.env, ws.index(), ws.declarations(), ws.selection());
    (found.into_iter().flatten())
        .map(|unjudged| unjudged.message())
        .collect()
}

/// A line the server logs to the client.
struct Log {
    level: MessageType,
    text: String,
}

impl From<String> for Log {
    /// A warning, as the server logs most of what it reports.
    fn from(text: String) -> Self {
        Self {
            level: MessageType::WARNING,
            text,
        }
    }
}

/// The warnings of `heki check` on the contract entries that match nothing in the project `ws`
/// indexes and on the groups no contract uses (`lint.unmatched-contract-entries`), in the texts
/// `heki check` uses. A folder that is not the project's root is a run over part of the project
/// (`heki check` over a subdirectory), which judges none by default; a run whose checks fail, or
/// a contract that does not compile, is logged by the checks.
fn unmatched_entries(ws: &Workspace, folder: &Path) -> Vec<Log> {
    let whole_project = ws.env.root.as_path() == folder;
    if ws.check_failure().is_some() || !heki_rules::judges_unmatched(&ws.env.cfg, whole_project) {
        return Vec::new();
    }
    let found =
        heki_rules::unmatched_entries(&ws.env, ws.index(), ws.declarations(), ws.selection());
    let groups = (ws.env.cfg.sources.unused_groups.iter()).map(heki_rules::unused_group_message);
    // The level of `heki check`'s notice for the setting.
    let level = match ws
        .env
        .cfg
        .lint
        .unmatched_contract_entries
        .unwrap_or_default()
    {
        heki_env::UnmatchedEntries::Error => MessageType::ERROR,
        _ => MessageType::WARNING,
    };
    groups
        .chain(found.into_iter().flatten().map(|entry| entry.message()))
        .map(|text| Log { level, text })
        .collect()
}

/// The warnings of the Python environment a project took. The editor sends its interpreter to
/// every project, so a project that reads no library types gets no warning about it.
fn environment_warnings(python: &heki_env::environment::Selection) -> Vec<String> {
    match python {
        heki_env::environment::Selection::Off { .. } => Vec::new(),
        selection => selection.warnings(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replay_fixture(name: &str) -> (PathBuf, State, [PathBuf; 5]) {
        let dir = std::env::temp_dir().join(format!("heki_lsp_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        let c_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
        let h_disk = "def other():\n    return 1\n";
        let caller = "from pkg.c import wait\nfrom pkg.h import extra\n\n\ndef helper():\n    wait()\n    extra()\n";
        let consumer = "from pkg.caller import helper\n\n\nasync def run():\n    helper()\n";
        let sibling = "from pkg.c import wait\n\n\nasync def other_run():\n    wait()\n";
        std::fs::write(pkg.join("__init__.py"), "").unwrap();
        for (n, s) in [
            ("c.py", c_blocking),
            ("h.py", h_disk),
            ("caller.py", caller),
            ("consumer.py", consumer),
            ("sibling.py", sibling),
        ] {
            std::fs::write(pkg.join(n), s).unwrap();
        }
        let paths = [
            file_path(&pkg.join("c.py")),
            file_path(&pkg.join("h.py")),
            file_path(&pkg.join("caller.py")),
            file_path(&pkg.join("consumer.py")),
            file_path(&pkg.join("sibling.py")),
        ];
        let mut st = State::default();
        st.folders.push(Folder::new(dir.clone(), None));
        let _ = st.load(0);
        for (p, s) in paths
            .iter()
            .zip([c_blocking, h_disk, caller, consumer, sibling])
        {
            st.docs.insert(
                p.clone(),
                Doc {
                    uri: Url::from_file_path(p).unwrap(),
                    text: s.to_owned(),
                    version: 1,
                },
            );
        }
        (dir, st, paths)
    }

    #[test]
    fn deferred_rechecks_replay_only_invalidated_non_debouncing_consumers() {
        let (dir, mut st, [c, h, caller, consumer, sibling]) = replay_fixture("replay");
        let h_open = "import time\n\n\ndef extra():\n    time.sleep(1)\n";
        let c_clean = "import time\n\n\ndef wait():\n    time.time()\n";
        let caller_commented = format!("# note\n{}", st.docs[&caller].text);
        st.docs.get_mut(&h).unwrap().text = h_open.to_owned();
        let _ = st.reanalyze(&h, h_open);
        assert!(st.folders[0].pending.contains(&caller));
        st.debouncing.insert(caller.clone());

        let (_, targets) = st.reanalyze_with_targets(&c, c_clean, &[], true);
        let pubs = st.flush_targets(targets);
        let consumer_pub = pubs.iter().find(|p| p.path == consumer).unwrap();
        assert!(
            consumer_pub.diagnostics.is_empty(),
            "{:?}",
            consumer_pub.diagnostics
        );
        assert!(st.folders[0].deferred_rechecks.contains_key(&caller));

        // Caller's debounce tick replays only `consumer` (not `sibling`), restoring EFF101 from `h.py`.
        st.docs.get_mut(&caller).unwrap().text = caller_commented;
        st.generation.insert(caller.clone(), 1);
        let pubs = st.debounce_tick(&caller, 1);
        let restored = pubs.iter().find(|p| p.path == consumer).unwrap();
        assert_eq!(restored.diagnostics.len(), 1, "{:?}", restored.diagnostics);
        assert!(format!("{:?}", restored.diagnostics[0]).contains("h.py"));
        assert!(!pubs.iter().any(|p| p.path == sibling));

        // A debouncing check-only target does not receive unrelated cross-batch replay
        // obligations even if it is in `folder.pending`; a caller-induced pending target shares
        // every batch for the skipped caller in O(1) without duplicating the same batch id.
        let batch = Arc::new(BTreeSet::from([consumer.clone()]));
        let batch_c = Arc::new(BTreeSet::from([sibling.clone()]));
        st.folders[0].deferred_rechecks.insert(
            caller.clone(),
            FxHashMap::from_iter([(1, Arc::clone(&batch))]),
        );
        st.debouncing.insert(consumer.clone());
        let empty = st.take_deferred_rechecks(
            &caller,
            vec![FolderTargets {
                folder: 0,
                pending: BTreeSet::new(),
                rechecked: BTreeSet::from([consumer.clone(), sibling.clone()]),
            }],
        );
        assert!(empty.is_empty());
        assert!(!st.folders[0].deferred_rechecks.contains_key(&consumer));

        st.folders[0].deferred_rechecks.insert(
            caller.clone(),
            FxHashMap::from_iter([(1, Arc::clone(&batch)), (2, Arc::clone(&batch_c))]),
        );
        st.folders[0].pending.insert(consumer.clone());
        let replayed = st.take_deferred_rechecks(
            &caller,
            vec![FolderTargets {
                folder: 0,
                pending: BTreeSet::new(),
                rechecked: BTreeSet::from([consumer.clone(), sibling.clone()]),
            }],
        );
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].rechecked, BTreeSet::from([sibling.clone()]));
        let forwarded = &st.folders[0].deferred_rechecks[&consumer];
        assert_eq!(forwarded.len(), 1);
        assert_eq!(
            **forwarded.values().next().unwrap(),
            BTreeSet::from([sibling.clone()])
        );
        st.folders[0].deferred_rechecks.remove(&consumer);
        st.folders[0].pending.remove(&consumer);

        st.folders[0].deferred_rechecks.insert(
            caller.clone(),
            FxHashMap::from_iter([(1, Arc::clone(&batch)), (2, Arc::clone(&batch_c))]),
        );
        insert_replay_batch(
            &mut st.folders[0].deferred_rechecks,
            consumer.clone(),
            1,
            &batch,
        );
        let empty = st.take_deferred_rechecks(
            &caller,
            vec![FolderTargets {
                folder: 0,
                pending: BTreeSet::from([consumer.clone()]),
                rechecked: BTreeSet::new(),
            }],
        );
        assert!(empty.is_empty());
        let forwarded = &st.folders[0].deferred_rechecks[&consumer];
        assert_eq!(forwarded.len(), 2);
        assert!(Arc::ptr_eq(&forwarded[&1], &batch));
        assert!(Arc::ptr_eq(&forwarded[&2], &batch_c));

        st.debouncing.remove(&consumer);
        st.debouncing.insert(caller.clone());
        st.generation.insert(caller.clone(), 2);
        st.folders[0].deferred_rechecks.insert(
            caller.clone(),
            FxHashMap::from_iter([(1, Arc::clone(&batch))]),
        );
        let _ = st.flush_debouncing(&[(caller.clone(), 2)], |p| p == caller, &[]);
        assert!(!st.folders[0].deferred_rechecks.contains_key(&caller));
        st.folders[0]
            .deferred_rechecks
            .insert(caller.clone(), FxHashMap::from_iter([(1, batch)]));
        let _ = st.load(0);
        assert!(st.folders[0].deferred_rechecks.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn literal_glob_keeps_a_backslash_where_it_is_a_name_character() {
        for (path, want) in [
            ("/p/a.toml", "/p/a.toml"),
            ("/p/we\\ird.toml", "/p/we[\\]ird.toml"),
            ("/p/a*b?[c]{d}", "/p/a[*]b[?][[]c][{]d[}]"),
        ] {
            assert_eq!(literal_glob_for(path, false), want);
        }
    }

    #[test]
    fn literal_glob_turns_a_backslash_into_a_separator_where_it_separates() {
        for (path, want) in [
            ("C:\\p\\a.toml", "C:/p/a.toml"),
            ("C:\\p\\a*b.toml", "C:/p/a[*]b.toml"),
        ] {
            assert_eq!(literal_glob_for(path, true), want);
        }
    }
}
