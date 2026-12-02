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
use crate::engine::{CONFIG_FILES, Selectors, Source, Workspace};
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
    CodeActionKind, CodeActionOptions, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, CodeActionResponse, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    FileChangeType, FileEvent, FileSystemWatcher, GlobPattern, InitializeParams, InitializeResult,
    InitializedParams, MessageType, Registration, SaveOptions, ServerCapabilities, ServerInfo,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Unregistration, Url,
};
use tower_lsp::{Client, LanguageServer, LspService, Server};

/// Delay between the last `didChange` and the re-analysis of the document.
pub const DEBOUNCE: Duration = Duration::from_millis(250);

struct Doc {
    uri: Url,
    text: String,
    version: i32,
}

#[derive(Default)]
struct State {
    /// The selection options of `heki server` over the configuration.
    selectors: Selectors,
    root: Option<PathBuf>,
    /// The client registers file watchers on request (`workspace/didChangeWatchedFiles`).
    watch_files: bool,
    workspace: Option<Workspace>,
    /// The Ratchet baseline the configuration names, as the last load resolved it, also when
    /// that load failed on it: its repair reloads the workspace.
    baseline: Option<PathBuf>,
    /// The files pulled in with `include`, as the last load resolved them.
    included: Vec<PathBuf>,
    /// The paths the client was asked to watch (see [`State::loaded_watch_change`]).
    watched_loaded: Vec<PathBuf>,
    /// Workspace folders after the first: one folder is checked per server.
    unchecked_folders: Vec<String>,
    docs: FxHashMap<PathBuf, Doc>,
    /// Last published heki diagnostics per file (code actions read them).
    diags: FxHashMap<PathBuf, Published>,
    /// The client applies versioned document edits (`workspaceEdit.documentChanges`).
    versioned_edits: bool,
    /// Files to re-analyze on the next save.
    pending: BTreeSet<PathBuf>,
    /// Files a `workspace/didChangeWatchedFiles` Deleted event reported, until a Created or
    /// Changed event or a save names them again: what the disk shows does not bring them back
    /// (`State::source_of`).
    deleted: FxHashSet<PathBuf>,
    /// Debounce tokens per document.
    generation: FxHashMap<PathBuf, u64>,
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

fn path_of(uri: &Url) -> Option<PathBuf> {
    uri.to_file_path().ok().map(|p| file_path(&p))
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl State {
    fn source_of(&self, path: &Path) -> Source {
        source_of(&self.docs, &self.deleted, path)
    }

    fn text_of(&self, path: &Path) -> Option<String> {
        self.source_of(path).text()
    }

    /// Index the workspace (again, when the configuration or an ignore file changed), then
    /// publish the diagnostics of every open document, of every file published before, and,
    /// when it is indexed again, of every file that entered the project (as a created file's
    /// are). Returns the number of indexed files (`None`: the configuration is invalid; nothing
    /// is analyzed).
    fn load(&mut self) -> (Vec<Publish>, Vec<String>, Option<usize>) {
        let root = self.root.clone().unwrap_or_else(|| PathBuf::from("."));
        let texts: FxHashMap<PathBuf, String> = self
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
        let paths = [root];
        let opts = ProjectOptions {
            paths: &paths,
            working_dir: Some(&paths[0]),
            overrides: Some(&texts),
            removed: Some(&removed),
            ..ProjectOptions::default()
        };
        let read = run_reader(&self.docs, &self.deleted);
        let texts = RunTexts::new(&read);
        let loaded = Workspace::load(&opts, &self.selectors, None, Facts::Inspect, &texts);
        self.included = self.included_config_files();
        self.pending.clear();
        let mut files: BTreeSet<PathBuf> =
            self.docs.keys().chain(self.diags.keys()).cloned().collect();
        let indexed_before: Option<BTreeSet<PathBuf>> = self
            .workspace
            .as_ref()
            .map(|ws| ws.indexed().cloned().collect());
        let (mut ws, errors) = match loaded {
            // A file that does not parse or decode is a report of its own (`Workspace::diagnose`).
            Ok((ws, errors)) => (
                ws,
                (errors.iter())
                    .filter(|e| !e.kind.is_report())
                    .map(ToString::to_string)
                    .collect(),
            ),
            Err(e) => {
                self.workspace = None;
                self.baseline = e.baseline_path();
                let pubs = files
                    .iter()
                    .filter_map(|p| clear(&mut self.diags, &self.docs, p))
                    .collect();
                // What `heki check` prints for the same configuration.
                let problem = e.explain().locate(opts.config_file().as_deref());
                let text = heki_diagnostics::render_problem(
                    &problem,
                    &heki_diagnostics::Stylesheet::plain(),
                    &heki_diagnostics::file_line,
                );
                return (pubs, vec![text.trim_end().to_owned()], None);
            }
        };
        let n = ws.stats().indexed_files;
        if let Some(before) = &indexed_before {
            files.extend(ws.indexed().filter(|p| !before.contains(*p)).cloned());
        }
        let checked: Vec<(PathBuf, Vec<Diagnostic>)> = files
            .into_iter()
            .map(|p| {
                let diags = match texts.get(&p) {
                    Some(file) if ws.accepts(&p) => ws.diagnose(&p, &file.text, &texts),
                    _ => Vec::new(),
                };
                (p, diags)
            })
            .collect();
        self.baseline = ws.baseline_path().map(Path::to_path_buf);
        self.workspace = Some(ws);
        let pubs = checked
            .into_iter()
            .filter_map(|(p, diags)| publish(&mut self.diags, &self.docs, &texts, &p, diags))
            .collect();
        (pubs, errors, Some(n))
    }

    /// Re-analyze one document (or saved file) and queue the files it affects.
    fn reanalyze(&mut self, path: &Path, text: &str) -> Option<Publish> {
        let read = run_reader(&self.docs, &self.deleted);
        let texts = RunTexts::new(&read);
        let ws = self.workspace.as_mut()?;
        if !ws.accepts(path) {
            return publish(&mut self.diags, &self.docs, &texts, path, Vec::new());
        }
        let outcome = ws.edit(path, text, &texts);
        // Analyzed against the current index: no queued re-analysis of it is left to do.
        self.pending.remove(path);
        self.pending.extend(outcome.affected);
        publish(
            &mut self.diags,
            &self.docs,
            &texts,
            path,
            outcome.diagnostics,
        )
    }

    /// Re-analyze every queued file and, in turn, what those re-analyses affect; a queued
    /// file that is neither open nor readable has no diagnostics (`State::source_of`).
    fn flush_pending(&mut self) -> Vec<Publish> {
        let pending = std::mem::take(&mut self.pending);
        if pending.is_empty() {
            return Vec::new();
        }
        let ws = self
            .workspace
            .as_mut()
            .expect("files are queued only by an analysis of the loaded workspace");
        let (docs, deleted) = (&self.docs, &self.deleted);
        let read = run_reader(docs, deleted);
        let texts = RunTexts::new(&read);
        let results = ws.refresh_all(pending, &|p| source_of(docs, deleted, p), &texts);
        let mut pubs = Vec::new();
        for (path, outcome) in results {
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
        pubs
    }

    /// Files changed on the disk (`workspace/didChangeWatchedFiles`): a created or changed
    /// file is re-analyzed like a saved document (an open document with its own text), one that
    /// cannot be read is a module heki knows nothing about, a deleted one leaves the project;
    /// then everything they affect is re-analyzed.
    fn files_changed(&mut self, changes: Vec<FileEvent>) -> (Vec<Publish>, Vec<String>) {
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
        // The configuration, the summary snapshot, or an ignore file changed: everything is
        // analyzed again (an ignore file changes which files belong to the project), as
        // `heki check --watch` does.
        let workspace_root = self.root.as_deref().unwrap_or(Path::new("."));
        let config_root = find_root(workspace_root, workspace_root);
        // A file the configuration includes is part of it, also when the configuration as
        // loaded last was invalid.
        let included = self.included_config_files();
        let reloads = |p: &Path| {
            CONFIG_FILES.iter().any(|n| config_root.join(n) == p)
                || included.iter().any(|i| i == p)
                || p.file_name()
                    .is_some_and(|n| IGNORE_FILES.iter().any(|i| n == *i))
                || self.baseline.as_deref() == Some(p)
        };
        if changes.iter().any(|(p, _)| reloads(p)) || self.layout_changed() {
            let (pubs, errors, _) = self.load();
            return (pubs, errors);
        }
        let mut pubs = Vec::new();
        let changes: Vec<(PathBuf, FileChangeType)> = changes
            .into_iter()
            .filter(|(path, _)| self.workspace.as_ref().is_some_and(|ws| ws.accepts(path)))
            .collect();
        for (path, typ) in changes {
            // An open document's text is the file's until it is closed (`State::closed`), also
            // when the file leaves the disk.
            if typ == FileChangeType::DELETED && self.docs.contains_key(&path) {
                continue;
            }
            match self.source_of(&path) {
                Source::Text(text) => pubs.extend(self.reanalyze(&path, &text)),
                gone_or_unreadable => {
                    let read = run_reader(&self.docs, &self.deleted);
                    let texts = RunTexts::new(&read);
                    let ws = self.workspace.as_mut().expect("checked above");
                    // A file that is not text in its encoding keeps its report, as in
                    // `heki check`.
                    let report = match &gone_or_unreadable {
                        Source::Unreadable(cause) => {
                            ws.file_report(&FileError::unreadable(&path, cause))
                        }
                        _ => Vec::new(),
                    };
                    let affected = match gone_or_unreadable {
                        Source::Gone => ws.remove(&path, &texts),
                        _ => ws.unreadable(&path, &texts),
                    };
                    self.pending.extend(affected);
                    self.pending.remove(&path);
                    pubs.extend(if report.is_empty() {
                        clear(&mut self.diags, &self.docs, &path)
                    } else {
                        publish(&mut self.diags, &self.docs, &texts, &path, report)
                    });
                }
            }
        }
        pubs.extend(self.flush_pending());
        (pubs, Vec::new())
    }

    /// Whether a package marker that appeared or disappeared (`src/__init__.py`, a root
    /// `__init__.py`) switched the module layout the workspace was indexed with
    /// (`ModuleLayout`): module names under `src/`, or relative imports climbing to the root,
    /// change with it.
    /// What the client has to be told so that it watches the baseline the last load named: the
    /// registration made for another baseline is withdrawn, then the new one is made.
    fn loaded_watch_change(&mut self) -> Option<(bool, Option<Registration>)> {
        let loaded: Vec<PathBuf> = self
            .baseline
            .iter()
            .chain(&self.included)
            .cloned()
            .collect();
        if !self.watch_files || self.watched_loaded == loaded {
            return None;
        }
        let withdraw = !self.watched_loaded.is_empty();
        let register = (!loaded.is_empty()).then(|| loaded_files_registration(&loaded));
        self.watched_loaded = loaded;
        Some((withdraw, register))
    }

    /// The files the main configuration of the workspace pulls in with `include`, at their
    /// resolved paths, from the file on the disk.
    fn included_config_files(&self) -> Vec<PathBuf> {
        let workspace_root = self.root.as_deref().unwrap_or(Path::new("."));
        let config_root = find_root(workspace_root, workspace_root);
        heki_env::HekiConfig::file_in(&config_root)
            .map(|main| heki_env::included_files(&main))
            .unwrap_or_default()
            .iter()
            .map(|i| file_path(i))
            .collect()
    }

    fn layout_changed(&self) -> bool {
        self.workspace.as_ref().is_some_and(|ws| {
            let gone = |p: &Path| self.deleted.contains(p);
            ModuleLayout::detect_without(&ws.env.root, &ws.env.cfg, &gone) != ws.env.layout
        })
    }

    /// A document was closed (`text`: what it held): the file on the disk is its text again.
    /// When they differ (an unsaved edit was discarded), the index forgets the editor's text: the
    /// file is re-analyzed from the disk, stays a module heki knows nothing about when the disk
    /// text cannot be read, or leaves the project when it is not on the disk or a Deleted event
    /// reported it, and so is everything that affects. The document's diagnostics leave with it,
    /// except the report of a disk text that is not text in its encoding, which `heki check`
    /// shows too.
    fn closed(
        &mut self,
        path: &Path,
        uri: Url,
        text: Option<String>,
    ) -> (Vec<Publish>, Vec<String>) {
        let mut pubs = Vec::new();
        let disk = self.source_of(path);
        let report = match (&disk, &self.workspace) {
            (Source::Unreadable(cause), Some(ws)) if ws.accepts(path) => {
                ws.file_report(&FileError::unreadable(path, cause))
            }
            _ => Vec::new(),
        };
        let differs = match &disk {
            Source::Text(on_disk) => text.as_ref() != Some(on_disk),
            Source::Unreadable(_) | Source::Gone => true,
        };
        let indexed = self.workspace.as_ref().is_some_and(|ws| ws.accepts(path));
        if text.is_some() && differs && indexed {
            // The run ends before the re-analyses it queued.
            {
                let read = run_reader(&self.docs, &self.deleted);
                let texts = RunTexts::new(&read);
                let ws = self.workspace.as_mut().expect("checked above");
                match disk {
                    Source::Text(on_disk) => {
                        let outcome = ws.edit(path, &on_disk, &texts);
                        self.pending.remove(path);
                        self.pending.extend(outcome.affected);
                    }
                    Source::Unreadable(_) => {
                        let affected = ws.unreadable(path, &texts);
                        self.pending.extend(affected);
                    }
                    Source::Gone => {
                        let affected = ws.remove(path, &texts);
                        self.pending.extend(affected);
                        self.pending.remove(path);
                    }
                }
            }
            pubs.extend(self.flush_pending());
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

/// `workspace/didChangeWatchedFiles` registration for the files the last load read besides
/// the project (the baseline, the `include`d files), whatever their names and places.
fn loaded_files_registration(paths: &[PathBuf]) -> Registration {
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: paths
            .iter()
            .map(|path| FileSystemWatcher {
                glob_pattern: GlobPattern::String(literal_glob(&path.to_string_lossy())),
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

/// The diagnostics of `path` to publish, recorded in `published`; their positions are converted
/// with the texts of the run that found them.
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
        errors: Vec<String>,
    ) {
        for e in errors {
            client
                .log_message(MessageType::WARNING, format!("heki: {e}"))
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

    /// `heki/stats`: engine counters plus whether the index is ready, how many documents are
    /// open (a client can tell when an earlier `didOpen` has been applied), and the work in
    /// flight (see [`Activity`]).
    async fn stats(&self) -> RpcResult<serde_json::Value> {
        // `in_flight` first: work that has ended has counted its publications already.
        let in_flight = self.activity.in_flight.load(Ordering::SeqCst);
        let published = self.activity.published.load(Ordering::SeqCst);
        let st = lock(&self.state);
        let mut v = match &st.workspace {
            Some(ws) => {
                let mut v = serde_json::to_value(ws.stats()).unwrap_or_default();
                v["ready"] = serde_json::Value::Bool(true);
                v
            }
            None => serde_json::json!({ "ready": false }),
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
        let root = params
            .workspace_folders
            .as_ref()
            .and_then(|f| f.first())
            .map(|f| f.uri.clone())
            .or(params.root_uri)
            .and_then(|u| u.to_file_path().ok())
            .or_else(|| std::env::current_dir().ok())
            .map(|dir| folder_path(&dir));
        let unchecked_folders = (params.workspace_folders.iter().flatten().skip(1))
            .map(|f| f.name.clone())
            .collect();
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
        st.root = root;
        st.unchecked_folders = unchecked_folders;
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
                code_action_provider: Some(CodeActionProviderCapability::Options(
                    CodeActionOptions {
                        code_action_kinds: Some(vec![
                            CodeActionKind::QUICKFIX,
                            CodeActionKind::new(convert::REWRITE_KIND),
                        ]),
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
        let ((pubs, errors, indexed), gate) = Self::blocking(&work, &self.state, State::load).await;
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
        let unchecked = lock(&self.state).unchecked_folders.join(", ");
        if !unchecked.is_empty() {
            self.client
                .show_message(
                    MessageType::WARNING,
                    format!(
                        "heki checks the first workspace folder only; not checked: {unchecked}"
                    ),
                )
                .await;
        }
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
        lock(&self.state).docs.insert(
            path.clone(),
            Doc {
                uri: params.text_document.uri,
                text: params.text_document.text,
                version: params.text_document.version,
            },
        );
        let ((pubs, errors), gate) = Self::blocking(&work, &self.state, move |st| {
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
            let g = st.generation.entry(path.clone()).or_default();
            *g += 1;
            *g
        };
        let state = Arc::clone(&self.state);
        let client = self.client.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DEBOUNCE).await;
            let ((pubs, errors), gate) = Self::blocking(&work, &state, move |st| {
                if st.generation.get(&path) != Some(&generation) {
                    return (Vec::new(), Vec::new());
                }
                let Some(text) = st.docs.get(&path).map(|d| d.text.clone()) else {
                    return (Vec::new(), Vec::new());
                };
                let p = st.reanalyze(&path, &text);
                (p.into_iter().collect(), Vec::new())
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
        {
            let mut st = lock(&self.state);
            // The editor wrote the file.
            st.deleted.remove(&path);
            if let (Some(text), Some(doc)) = (params.text, st.docs.get_mut(&path)) {
                doc.text = text;
            }
        }
        let ((pubs, errors), gate) = Self::blocking(&work, &self.state, move |st| {
            if st.layout_changed() {
                let (pubs, errors, _) = st.load();
                return (pubs, errors);
            }
            let Some(text) = st.text_of(&path) else {
                return (Vec::new(), Vec::new());
            };
            let mut pubs: Vec<Publish> = st.reanalyze(&path, &text).into_iter().collect();
            pubs.extend(st.flush_pending());
            (pubs, Vec::new())
        })
        .await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let work = Work::start(&self.activity);
        let ((pubs, errors), gate) = Self::blocking(&work, &self.state, move |st| {
            st.files_changed(params.changes)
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
        let closed = lock(&self.state).docs.remove(&path).map(|d| d.text);
        let uri = params.text_document.uri;
        let ((pubs, errors), gate) =
            Self::blocking(&work, &self.state, move |st| st.closed(&path, uri, closed)).await;
        Self::send(&work, &self.client, gate, pubs, errors).await;
    }

    async fn code_action(&self, params: CodeActionParams) -> RpcResult<Option<CodeActionResponse>> {
        let Some(path) = path_of(&params.text_document.uri) else {
            return Ok(None);
        };
        let (text, uri, version, hits, texts) = {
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
            (doc.text.clone(), doc.uri.clone(), version, hits, texts)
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
            let lsp: Vec<_> = hits
                .iter()
                .map(|d| convert::diagnostic(d, &own, &run))
                .collect();
            let target = convert::EditTarget { uri: &uri, version };
            let refs: Vec<_> = hits.iter().collect();
            convert::code_actions(&target, &own.text, &own.lines, &refs, &lsp)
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

#[cfg(test)]
mod tests {
    use super::literal_glob_for;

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
