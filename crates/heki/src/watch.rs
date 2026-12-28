//! `heki check --watch`: one full check, then incremental re-checks of changed files through the
//! LSP engine (`heki_lsp::Workspace`: summaries stay resident, IR is rebuilt per changed file,
//! callers and importers are re-analyzed only when a summary or declaration changed).
//!
//! Files are polled (no platform watcher dependency). A change to the configuration, the
//! summary snapshot, or the Ratchet baseline, or a switch of the module layout, reloads the whole
//! workspace. A reload that fails, a path that disappears, and a check that fails on a rule option are
//! reported while the watch goes on.

use crate::check::{BaselineRun, Notices, Unparsed, not_checked};
use crate::{CheckArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::{Diagnostic, FileLines, Stylesheet, sort_diagnostics};
use heki_env::{HekiConfig, Problem};
use heki_lsp::{EditOutcome, Source, Workspace};
use heki_rules::project::{
    Facts, FileError, ProjectEnv, ProjectOptions, RunScope, collect_files, display_path,
    exclude_set, rel_posix,
};
use heki_rules::{FoldedCount, RunTexts};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_millis(200);

/// After a poll finds changed files, the watch polls again this long later, until a poll finds
/// no further change (at most `SETTLE_ROUNDS` times): files saved together, or written in
/// steps, are re-checked once, in their final state.
const SETTLE: Duration = Duration::from_millis(100);
const SETTLE_ROUNDS: usize = 10;

/// Files whose timestamps are younger than this at a poll may still change without changing
/// them (file systems with coarse timestamps): their content is compared too (`Stamp`).
const RACY: Duration = Duration::from_secs(2);

/// What a poll compares of a file: its size and modification time and, on Unix, its inode and
/// status-change time, which every write and every replacement update, also one that restores
/// the modification time (as file synchronization tools do).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    status_changed: (i64, i64),
    #[cfg(unix)]
    inode: (u64, u64),
}

impl Signature {
    fn of(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            status_changed: (meta.ctime(), meta.ctime_nsec()),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
        }
    }

    /// The latest time the file is stamped with.
    fn latest(&self) -> Option<SystemTime> {
        #[cfg(unix)]
        {
            let (secs, nanos) = self.status_changed;
            let status = u64::try_from(secs).ok().map(|s| {
                SystemTime::UNIX_EPOCH + Duration::new(s, u32::try_from(nanos).unwrap_or_default())
            });
            self.modified.max(status)
        }
        #[cfg(not(unix))]
        self.modified
    }
}

/// A file as one poll saw it. A file stamped within `RACY` of the poll could change again
/// inside the resolution of its timestamps, so its content is hashed, at that poll and at the
/// next one (when such a change has to show).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    signature: Signature,
    content: Option<u64>,
    racy: bool,
}

impl Stamp {
    /// `path` as a poll at `now` sees it (`None`: it cannot be looked at); `earlier`: as the
    /// previous poll saw it.
    fn take(path: &Path, earlier: Option<&Stamp>, now: SystemTime) -> Option<Self> {
        let signature = Signature::of(&std::fs::metadata(path).ok()?);
        let racy = signature
            .latest()
            .is_none_or(|t| now.duration_since(t).map_or(true, |age| age < RACY));
        let content = (racy || earlier.is_some_and(|e| e.racy))
            .then(|| std::fs::read(path).ok())
            .flatten()
            .map(|bytes| {
                let mut hasher = std::hash::DefaultHasher::new();
                bytes.hash(&mut hasher);
                hasher.finish()
            });
        Some(Self {
            signature,
            content,
            racy,
        })
    }

    /// The file is as it was at `earlier`: the same signature and, where both polls read it,
    /// the same content.
    fn same_as(&self, earlier: &Self) -> bool {
        self.signature == earlier.signature
            && !matches!((self.content, earlier.content), (Some(a), Some(b)) if a != b)
    }
}

/// Stamps of files: the Python files of the project (keyed like `ParsedFile::path`), or those
/// whose change reloads the workspace (absent files have none).
type Stamps = BTreeMap<PathBuf, Stamp>;

/// Whether no file of `earlier` changed, appeared, or disappeared in `now`.
fn unchanged(earlier: &Stamps, now: &Stamps) -> bool {
    earlier.len() == now.len()
        && now
            .iter()
            .all(|(p, s)| earlier.get(p).is_some_and(|e| s.same_as(e)))
}

/// Test hook: stop after this many re-checks (the watch otherwise runs until interrupted).
const MAX_RUNS_ENV: &str = "HEKI_WATCH_MAX_RUNS";

/// Stamps of `paths` at a poll; `earlier`: as the previous poll saw them.
fn stamps_of<'p>(paths: impl IntoIterator<Item = &'p PathBuf>, earlier: &Stamps) -> Stamps {
    let now = SystemTime::now();
    paths
        .into_iter()
        .filter_map(|p| Some((p.clone(), Stamp::take(p, earlier.get(p), now)?)))
        .collect()
}

struct Watcher<'a> {
    args: &'a CheckArgs,
    styles: &'a Stylesheet,
}

/// A loaded workspace with what it was loaded from.
struct Loaded {
    ws: Workspace,
    errors: Vec<FileError>,
    files: Stamps,
    /// The configuration files, the summary snapshot, and the Ratchet baseline.
    config_files: Vec<PathBuf>,
    config: Stamps,
}

impl Watcher<'_> {
    /// Whether the watch prints text, which ends with its counts.
    fn prints_text(&self) -> bool {
        matches!(
            self.args.output_format,
            OutputFormat::Full | OutputFormat::Concise
        )
    }

    fn opts(&self) -> ProjectOptions<'_> {
        ProjectOptions {
            paths: &self.args.paths,
            config: self.args.analysis.config.as_deref(),
            working_dir: None,
            target_version: self.args.analysis.target_version.as_deref(),
            python: self.args.analysis.environment.choices(),
            ..ProjectOptions::default()
        }
    }

    /// Stamps first (a change during the analysis shows up on the next poll), then the
    /// workspace.
    fn load(&self, earlier: (&Stamps, &Stamps)) -> Result<Loaded> {
        let mut env = ProjectEnv::load(&self.opts())?;
        crate::library_env::warn(&env, self.args.output_format);
        let selectors = crate::check::selectors(&self.args.analysis);
        env.select(&selectors)?;
        let config_files = crate::check::project_wide_files(&self.args.analysis, &env);
        let config = stamps_of(&config_files, earlier.1);
        let files = self.scan(&env, earlier.0)?;
        // The workspace loads the catalogs again: kept through its analysis, these would be a
        // second copy at the peak.
        drop(env);
        let (mut ws, errors) = Workspace::load(
            &self.opts(),
            &selectors,
            self.args.analysis.baseline.as_deref(),
            Facts::Check,
            &RunTexts::new(&Source::read_text),
        )?;
        ws.compare_baseline_by_project();
        if self.prints_text() {
            ws.count_withheld();
        }
        Ok(Loaded {
            ws,
            errors,
            files,
            config_files,
            config,
        })
    }

    /// The Python files of the project with their stamps. A path of the command line that does
    /// not exist (any more) holds no files: the watch goes on, and its files come back with it.
    fn scan(&self, env: &ProjectEnv, earlier: &Stamps) -> Result<Stamps> {
        let exclude = exclude_set(&env.cfg)?;
        let present: Vec<PathBuf> = self
            .args
            .paths
            .iter()
            .filter(|p| p.exists())
            .cloned()
            .collect();
        let files: Vec<PathBuf> = collect_files(&present, &env.root, &exclude)?
            .iter()
            .map(|p| display_path(p))
            .collect();
        Ok(stamps_of(&files, earlier))
    }

    /// Print `report`, of which `all` are the reports the run shows, and the `notices` of the
    /// run. Returns whether they would make the run fail (exit code 1), as they make `heki check`
    /// fail.
    fn print(
        &self,
        report: &Report,
        mut all: Vec<Diagnostic>,
        notices: Notices,
        ws: Option<&Workspace>,
    ) -> bool {
        // The paths `heki check` prints.
        let base = crate::check::output_base(self.args.output_format);
        crate::check::show_paths(&mut all, &base);
        sort_diagnostics(&mut all);
        // As `heki check` prints them: across every file.
        heki_rules::fold_root_causes(&mut all);
        let failed = notices.fail();
        let mut failures = notices.found;
        failures.extend(crate::check::shown_failures(report.errors.values(), &base));
        let no_config = HekiConfig::default();
        let cfg = ws.map_or(&no_config, |ws| &ws.env.cfg);
        let fail_on = crate::check::fail_on(self.args, &cfg.lint);
        let sources = FileLines::new(base, BTreeMap::new());
        crate::output::print_reports(self.args, &all, &failures, self.styles, &sources, cfg);
        let errors = crate::failure::of_files(report.errors.values());
        for e in report.failure.iter().chain(&errors) {
            crate::failure::print(self.args.output_format, e);
        }
        if self.prints_text() {
            eprintln!(
                "[heki watch] {} diagnostic(s) in {} file(s); watching for changes.",
                all.len(),
                report.diags.len()
            );
            let counts = ws.filter(|ws| ws.selection().counts_withheld());
            let note = counts.and_then(|ws| {
                let withheld = withheld_shown(report, ws);
                ws.selection().heuristic_hint(&withheld, None)
            });
            crate::color::print_part(note);
        }
        if matches!(self.args.output_format, OutputFormat::Full) {
            crate::check::rule_pages(&all, cfg, &crate::color::stderr_styles(self.args.color));
        }
        failed || crate::check::any_failing(&all, fail_on)
    }

    /// Print `report` of `ws` and return the exit code the watch ends with after it. While a
    /// check fails on a rule option ([`Workspace::check_failure`]), the error is printed alone,
    /// as a configuration that fails to load is: `heki check` fails with it and reports nothing.
    fn show(&self, report: &mut Report, ws: Option<&Workspace>) -> ExitCode {
        let format = self.args.output_format;
        let mut notices = Notices::new(format);
        let shown = match ws {
            Some(ws) => match ws.check_failure() {
                Some(failure) => Err(failure),
                None => note_not_checked(report, ws, &mut notices)
                    .and_then(|()| judged(report, ws, &mut notices))
                    .map_err(|e| crate::failure::explain(&e)),
            },
            None => Ok(report.diags.values().flatten().cloned().collect()),
        };
        match shown {
            Ok(all) => report.exit_code(self.print(report, all, notices, ws)),
            Err(failure) => {
                let failed = Report {
                    failure: Some(failure),
                    ..Report::default()
                };
                failed.exit_code(self.print(&failed, Vec::new(), Notices::new(format), None))
            }
        }
    }
}

/// What the check of `ws` leaves unchecked of the declared contracts, as `heki check` says it of
/// the whole project.
fn note_not_checked(report: &mut Report, ws: &Workspace, notices: &mut Notices) -> Result<()> {
    let (env, index, decls) = (&ws.env, ws.index(), ws.declarations());
    let files =
        || (ws.modules().filter(|(_, _, read)| *read)).map(|(path, module, _)| (path, module));
    let imports = heki_rules::project::import_candidates(env, index, decls, true);
    let left = heki_rules::unjudged_importers(env, index, decls, ws.selection())?;
    let unjudged = heki_rules::UnjudgedImporters::messages_for(&left, files(), None);
    let found = not_checked(env, ws.selection(), ws.modules(), &imports, ([], unjudged))?;
    notices.not_checked(&env.root, found, false, &mut report.said);
    Ok(())
}

/// The reports of `report` the run shows, compared as one project with the Ratchet baseline of
/// `ws` and its entries judged into `notices`, as `heki check` compares and judges them.
fn judged(report: &Report, ws: &Workspace, notices: &mut Notices) -> Result<Vec<Diagnostic>> {
    let mut all: Vec<Diagnostic> = report.diags.values().flatten().cloned().collect();
    let Some((bp, baseline)) = ws.baseline() else {
        return Ok(all);
    };
    let root = &ws.env.root;
    let key_path = |p: &Path| rel_posix(p, root);
    let withheld: Vec<Diagnostic> = ws.withheld_reports().cloned().collect();
    let reports = (&mut all, &withheld[..]);
    let (cmp, _) = crate::check::compare_with_baseline(bp, baseline, reports, &key_path)?;
    // A file that cannot be read fails the run: only one that does not parse is a report.
    let (parsed, unparsed): (Vec<_>, Vec<_>) = (ws.modules())
        .filter(|(path, _, _)| !report.errors.contains_key(*path))
        .map(|(path, module, read)| (rel_posix(path, root), module, read))
        .partition(|(_, _, read)| *read);
    let files = (parsed.iter()).map(|(rel, module, _)| (rel.as_str(), *module));
    let scope = RunScope::new(root, ws.walked(), files);
    let unparsed = (unparsed.into_iter()).map(|(rel, module, _)| (module.to_owned(), rel));
    let run = BaselineRun {
        path: bp,
        baseline,
        run: ws.rules_run(),
        scope: &scope,
        unparsed: &Unparsed::new(unparsed),
    };
    run.judge(&cmp, &|_, _| true, notices);
    Ok(all)
}

/// The reports `ws` withholds that the watch would show beside those of `report` if it withheld
/// none.
fn withheld_shown(report: &Report, ws: &Workspace) -> FoldedCount {
    let counted = ws.withheld_heuristic();
    let Some((_, baseline)) = ws.baseline().filter(|_| counted.shown() > 0) else {
        return counted;
    };
    let all: Vec<Diagnostic> = report.diags.values().flatten().cloned().collect();
    let withheld: Vec<Diagnostic> = ws.withheld_reports().cloned().collect();
    let key_path = |p: &Path| rel_posix(p, &ws.env.root);
    FoldedCount::of(&baseline.past_entries(&all, &withheld, &key_path))
}

/// The error of each file that could not be read, parsed, or checked when it was last looked at:
/// it is reported after every re-check until the file changes.
type Errors = BTreeMap<PathBuf, FileError>;

/// What the watch reports after each re-check.
#[derive(Default)]
struct Report {
    diags: BTreeMap<PathBuf, Vec<Diagnostic>>,
    errors: Errors,
    /// Why nothing is checked: the configuration became invalid, or the files could not be
    /// listed. Reported until a change fixes it.
    failure: Option<Problem>,
    /// The warnings and notes the log has since the configuration was loaded.
    said: BTreeSet<String>,
}

impl Report {
    /// Everything a freshly loaded workspace reports.
    fn of(ws: &mut Workspace, errors: Vec<FileError>) -> Self {
        let (mut diags, more) = ws.diagnose_all(&RunTexts::new(&Source::read_text));
        // A file that does not parse or decode is a report of its own, as for `heki check`.
        let (reports, errors): (Vec<FileError>, Vec<FileError>) = (errors.into_iter())
            .chain(more)
            .partition(|e| e.kind.is_report());
        for e in reports {
            diags.insert(e.path.clone(), ws.file_report(&e));
        }
        Self {
            diags,
            errors: errors.into_iter().map(|e| (e.path.clone(), e)).collect(),
            ..Self::default()
        }
    }

    fn failed(error: &anyhow::Error, config_file: Option<&Path>) -> Self {
        Self {
            failure: Some(crate::failure::explain(error).locate(config_file)),
            ..Self::default()
        }
    }

    /// Keep the latest result of one re-analyzed file: its diagnostics (the report of a file
    /// that does not parse among them), or none when it left the project (`None`).
    fn record(&mut self, path: &Path, outcome: Option<EditOutcome>) {
        self.errors.remove(path);
        match outcome {
            Some(outcome) => {
                self.diags.insert(path.to_path_buf(), outcome.diagnostics);
            }
            None => {
                self.diags.remove(path);
            }
        }
    }

    /// Keep what a file that could not be read gives: the report of one that is not text in its
    /// encoding, as `heki check` shows it, or the error of the read.
    fn record_unreadable(&mut self, ws: &Workspace, path: &Path, error: &FileError) {
        if error.kind.is_report() {
            // The file reads now: an earlier failure to read it is over.
            self.errors.remove(path);
            self.diags.insert(path.to_path_buf(), ws.file_report(error));
        } else {
            self.diags.remove(path);
            self.errors.insert(path.to_path_buf(), error.clone());
        }
    }

    /// Apply the files that changed between two polls (`before` -> `now`) to `ws`.
    fn apply(&mut self, ws: &mut Workspace, before: &Stamps, now: &Stamps) {
        // Files to re-analyze once the batch is in the index. A file of the batch is analyzed
        // against the index as the files before it left it: what a later one changes for it
        // queues it again.
        let mut affected: BTreeSet<PathBuf> = BTreeSet::new();
        // The others whose checks only may change: not summarized again.
        let mut rechecked: BTreeSet<PathBuf> = BTreeSet::new();
        let texts = RunTexts::new(&Source::read_text);
        let changed: Vec<(&PathBuf, Source)> = now
            .iter()
            .filter(|(p, s)| before.get(*p).is_none_or(|b| !s.same_as(b)))
            .map(|(p, _)| (p, Source::read(p)))
            .collect();
        // Gone: not listed any more, or deleted after the poll listed it.
        let deleted = changed
            .iter()
            .filter(|(_, source)| matches!(source, Source::Gone))
            .map(|(p, _)| *p);
        for gone in before
            .keys()
            .filter(|p| !now.contains_key(*p))
            .chain(deleted)
        {
            let out = ws.remove(gone, &texts);
            affected.extend(out.affected);
            rechecked.extend(out.rechecked);
            self.diags.remove(gone);
            self.errors.remove(gone);
        }
        for (p, source) in changed {
            if let Source::Text(text) = source {
                let out = ws.edit(p, &text, &texts);
                affected.remove(p);
                rechecked.remove(p);
                affected.extend(out.affected.iter().cloned());
                rechecked.extend(out.rechecked.iter().cloned());
                self.record(p, Some(out));
            } else if let Source::Unreadable(e) = source {
                // A file that cannot be read is a module heki knows nothing about, as for
                // `heki check`: its facts leave the index, and what they affected is
                // re-analyzed.
                affected.remove(p);
                rechecked.remove(p);
                let error = FileError::unreadable(p, &e);
                let out = ws.unreadable(p, &error, &texts);
                affected.extend(out.affected);
                rechecked.extend(out.rechecked);
                self.record_unreadable(ws, p, &error);
            }
        }
        rechecked.extend(ws.note_data_directories(heki_effect::ProjectTree::disk()));
        for (p, out) in ws.refresh_edited(affected, rechecked, &Source::read, &texts) {
            self.record(&p, out);
        }
    }

    fn exit_code(&self, failing: bool) -> ExitCode {
        if self.failure.is_some() || !self.errors.is_empty() {
            ExitCode::from(2)
        } else if failing {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        }
    }
}

pub(crate) fn run(args: &CheckArgs, styles: &Stylesheet) -> Result<ExitCode> {
    if args.fix || args.diff || args.update_baseline {
        eprintln!(
            "warning: `--watch` only reports diagnostics; `--fix`, `--diff`, and `--update-baseline` are ignored."
        );
    }
    let w = Watcher { args, styles };
    let max_runs: Option<usize> = std::env::var(MAX_RUNS_ENV)
        .ok()
        .and_then(|v| v.parse().ok());
    // What fails before the first check (a missing path, an invalid configuration) ends the
    // run, as it ends `heki check`; later, the watch reports it and waits for a fix.
    let loaded = w.load((&Stamps::new(), &Stamps::new()))?;
    let (mut files, mut config_files, mut config) =
        (loaded.files, loaded.config_files, loaded.config);
    let mut ws = Some(loaded.ws);
    let mut report = Report::of(ws.as_mut().expect("just loaded"), loaded.errors);
    let mut code = w.show(&mut report, ws.as_ref());
    let mut runs = 0;
    while max_runs.is_none_or(|m| runs < m) && !crate::streams::stopped() {
        std::thread::sleep(POLL);
        let now_config = stamps_of(&config_files, &config);
        let reconfigured = !unchanged(&config, &now_config);
        // The racy files' content hashes of this poll are what the next one compares.
        config = now_config;
        // A switch of the module layout: the workspace no longer stands for the project
        // (`Workspace::reload_cause`). A `heki check` keys its cache on the layout instead.
        let relayout = ws.as_ref().is_some_and(|ws| ws.reload_cause().is_some());
        if reconfigured || relayout {
            match w.load((&files, &config)) {
                Ok(loaded) => {
                    (files, config_files, config) =
                        (loaded.files, loaded.config_files, loaded.config);
                    let fresh = ws.insert(loaded.ws);
                    report = Report::of(fresh, loaded.errors);
                }
                Err(e) => {
                    ws = None;
                    // The load failed, possibly on an `include` that was just added: watch the
                    // files the main file lists as far as it parses, so creating or fixing one
                    // reloads.
                    let listed = (w.opts().config_file().as_deref())
                        .map(heki_env::included_files)
                        .unwrap_or_default();
                    // Likewise a baseline that does not exist yet: creating it reloads.
                    let baseline = (e.downcast_ref::<heki_lsp::EngineError>())
                        .and_then(heki_lsp::EngineError::baseline_path);
                    for watched in listed.into_iter().chain(baseline) {
                        if !config_files.contains(&watched) {
                            config_files.push(watched);
                        }
                    }
                    config = stamps_of(&config_files, &config);
                    report = Report::failed(&e, w.opts().config_file().as_deref());
                }
            }
        } else if let Some(ws) = ws.as_mut() {
            let now_files = match w.scan(&ws.env, &files) {
                Ok(now_files) => now_files,
                Err(e) => {
                    let failure = Some(crate::failure::explain(&e));
                    if report.failure != failure {
                        report.failure = failure;
                        runs += 1;
                        code = w.show(&mut report, Some(&*ws));
                    }
                    continue;
                }
            };
            if unchanged(&files, &now_files) && report.failure.is_none() {
                // The racy files' content hashes of this poll are what the next one compares.
                files = now_files;
                continue;
            }
            let mut now_files = now_files;
            for _ in 0..SETTLE_ROUNDS {
                std::thread::sleep(SETTLE);
                match w.scan(&ws.env, &now_files) {
                    Ok(settled) if !unchanged(&now_files, &settled) => now_files = settled,
                    _ => break,
                }
            }
            report.failure = None;
            report.apply(ws, &files, &now_files);
            files = now_files;
            // The next poll loads the project again, and shows its reports.
            if ws.reload_cause().is_some() {
                continue;
            }
        } else {
            continue;
        }
        runs += 1;
        code = w.show(&mut report, ws.as_ref());
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_compare_content_while_timestamps_are_racy() {
        let dir = std::env::temp_dir().join(format!("heki_watch_stamps_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.py");
        std::fs::write(&path, "x = 1\n").unwrap();
        let now = SystemTime::now();
        let first = Stamp::take(&path, None, now).unwrap();
        assert!(first.racy && first.content.is_some(), "{first:?}");
        // Long after, the file is no longer racy, but the poll after a racy one still reads it.
        let later = now + RACY * 2;
        let second = Stamp::take(&path, Some(&first), later).unwrap();
        assert!(!second.racy && second.content.is_some(), "{second:?}");
        assert!(second.same_as(&first));
        let third = Stamp::take(&path, Some(&second), later).unwrap();
        assert_eq!(third.content, None);
        assert!(third.same_as(&second));
        // A change the signature misses (a timestamp too coarse to move) shows in the content.
        let mut rewritten = first.clone();
        rewritten.content = Some(first.content.unwrap() ^ 1);
        assert!(!rewritten.same_as(&first));
        assert!(Stamp::take(&dir.join("missing.py"), None, now).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
