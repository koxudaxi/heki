//! The warm path of `heki check`: the analysis a run with the same settings kept, restored into
//! the language server's engine, which analyzes again only what changed since and what that
//! reaches by the engine's own rules. Whatever a restore cannot vouch for sends the run to the
//! analysis of the whole project.

use super::{
    Cache, Captured, FileAt, FileEntry, Findings, Kept, Key, Kind, Manifest, Reads, RunState,
    SharedReports, StoredDiags, StoredSummary, decode, library_reads, read_entry, unframe,
};
use crate::OutputFormat;
use heki_diagnostics::Diagnostic;
use heki_effect::resolver::ModuleDecls;
use heki_lsp::engine::{RefreshLimit, Restored, RestoredCheck, RestoredFile, Source, Workspace};
use heki_rules::allowance_uses::AllowanceUses;
use heki_rules::project::{Facts, FileError, ProjectSources, parse_source};
use heki_rules::selection::RuleSelection;
use heki_rules::{RunTexts, SummarySnapshot};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The environment variable that makes `heki check` say on stderr where its findings came from:
/// the result of a run of the same files (`hit`), the analysis a run kept with what changed
/// since analyzed again (`warm`), or the analysis of the whole project (`cold`, with the
/// reason). The output is otherwise the same.
pub(crate) const TRACE_ENV: &str = "HEKI_CACHE_TRACE";

/// Say `line` on stderr when [`TRACE_ENV`] is set.
pub(crate) fn trace(line: impl FnOnce() -> String) {
    if std::env::var_os(TRACE_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        eprintln!("heki cache: {}", line());
    }
}

/// An entry as a run reads it back.
type ReadEntry = super::FileEntryOf<'static>;

/// What a run kept of its analysis: its state, and the entry of each file of its index with
/// the entry's name.
struct KeptRun {
    state: RunState<'static>,
    entries: Vec<(String, ReadEntry)>,
}

impl Cache {
    /// What the run of `key`'s settings kept, whatever its files were. `Err` with the reason
    /// when there is none, when the manifest, the state, or an entry is missing, damaged, of
    /// another kind or format, or of another run, or when a path of the Python environment its
    /// analysis read no longer holds what it held.
    fn read_kept(&self, key: &Key) -> Result<KeptRun, &'static str> {
        const DAMAGED: &str = "the kept analysis is missing or damaged";
        let bytes = std::fs::read(self.pack(key)).map_err(|_| "no run with these settings")?;
        let (body, _) = unframe(Kind::Manifest, &bytes).ok_or(DAMAGED)?;
        let manifest: Manifest = serde_json::from_slice(body).map_err(|_| DAMAGED)?;
        if manifest.run != key.run.to_hex().as_str() {
            return Err(DAMAGED);
        }
        let state = manifest.state.ok_or("the run kept no analysis")?;
        let folder = self.folder();
        let state: RunState<'static> =
            (read_entry(&folder, &state).and_then(|body| decode(&body))).ok_or(DAMAGED)?;
        if !state.library.hold() {
            return Err("the Python environment changed");
        }
        let entries: Option<Vec<(String, ReadEntry)>> = (state.files.par_iter())
            .map(|at| {
                let entry: ReadEntry = decode(&read_entry(&folder, &at.entry)?)?;
                (*entry.summary.path == *at.path).then(|| (at.entry.clone(), entry))
            })
            .collect();
        let entries = entries.ok_or(DAMAGED)?;
        Ok(KeptRun { state, entries })
    }
}

/// Test hook: the re-analyses a warm run may make before it analyzes the whole project
/// instead, or `none` for no limit.
const REFRESH_LIMIT_ENV: &str = "HEKI_CACHE_REFRESH_LIMIT";

/// Where a warm run over `files` indexed files stops analyzing again: past a quarter of the
/// files (at least 32), or at a third round of judgments, the analysis of the whole project
/// costs about as much ([`REFRESH_LIMIT_ENV`] sets the files, or lifts the limit).
fn refresh_limit(files: usize) -> Option<RefreshLimit> {
    let set = std::env::var(REFRESH_LIMIT_ENV).ok();
    match set.as_deref().map(str::parse::<usize>) {
        Some(Ok(files)) => Some(RefreshLimit { files, rounds: 2 }),
        Some(Err(_)) => None,
        None => Some(RefreshLimit {
            files: (files / 4).max(32),
            rounds: 2,
        }),
    }
}

/// What a warm run takes besides the project: the settings of its key.
pub(crate) struct WarmRun<'a> {
    pub cache: &'a Cache,
    pub key: &'a Key,
    pub selection: &'a RuleSelection,
    pub snapshot: Option<&'a SummarySnapshot>,
    pub facts: Facts,
    pub judges_unmatched: bool,
    pub format: OutputFormat,
}

/// What a file's entry held besides its summary, as the warm run assembles its findings.
struct Before {
    name: String,
    functions: usize,
    imported: Vec<[Option<String>; 2]>,
    marks: Vec<u32>,
}

/// The check of a file in the findings: its reports and withheld reports, its functions, and
/// what its imports may load.
struct FileCheck {
    diags: Vec<Diagnostic>,
    withheld: Vec<Diagnostic>,
    functions: usize,
    imported: Vec<[Option<String>; 2]>,
}

/// The findings of `heki check` over `sources` from the analysis the run of `run.key`'s settings
/// kept, with what changed since analyzed again, and the cache written for the next run.
/// `Err` with the reason when the run analyzes the whole project instead; `sources` is then
/// as it was.
pub(crate) fn warm(run: &WarmRun<'_>, sources: &mut ProjectSources) -> Result<Findings, String> {
    let reading = heki_ir::walk::phase("read kept");
    let KeptRun { state, entries } = run.cache.read_kept(run.key)?;
    drop(reading);
    let RunState {
        shared,
        elsewhere,
        withheld_elsewhere,
        shared_marks,
        library,
        ..
    } = state;
    if !(elsewhere.into_owned().is_empty() && withheld_elsewhere.into_owned().is_empty()) {
        return Err("the kept analysis has reports in no file of its index".into());
    }
    let texts: FxHashMap<&Path, &str> = (sources.files.iter())
        .map(|f| (f.path.as_path(), f.source.as_str()))
        .collect();
    let digests: FxHashMap<&Path, String> = (run.key.file_digests.iter())
        .map(|(path, digest)| (path.as_path(), digest.to_hex().to_string()))
        .collect();
    let unread_now: FxHashSet<&Path> = sources.unread.iter().map(|m| m.path.as_path()).collect();

    // What changed since: the files whose text is not the one the entry was made of or that
    // heki can read no longer, the new files, and the files gone.
    let mut queued: Vec<PathBuf> = Vec::new();
    let mut stored_paths: FxHashSet<&Path> = FxHashSet::default();
    for (_, entry) in &entries {
        let path: &Path = &entry.summary.path;
        stored_paths.insert(path);
        let now = digests.get(path);
        let unchanged = match (&entry.digest, now) {
            (Some(was), Some(now)) => was == now,
            (None, None) => unread_now.contains(path),
            (Some(_), None) | (None, Some(_)) => false,
        };
        if !unchanged {
            queued.push(path.to_path_buf());
        }
    }
    let new = (digests.keys().chain(&unread_now)).filter(|p| !stored_paths.contains(**p));
    queued.extend(new.map(|p| p.to_path_buf()));
    let queued_set: FxHashSet<&Path> = queued.iter().map(PathBuf::as_path).collect();

    let mut pass1: FxHashMap<String, Arc<ModuleDecls>> = FxHashMap::default();
    let mut before: FxHashMap<PathBuf, Before> = FxHashMap::default();
    let mut stored_checks: BTreeMap<PathBuf, (Vec<Diagnostic>, Vec<Diagnostic>)> = BTreeMap::new();
    let mut files = Vec::with_capacity(entries.len());
    for (name, entry) in entries {
        let FileEntry {
            digest: _,
            parsed,
            summary,
            summary_reads,
            pass1: module_pass1,
            patches_builtins,
            shown_places,
            check_reads,
            diags,
            withheld,
            functions,
            imported,
            marks,
        } = entry;
        let summary = summary.into_summary();
        let path = summary.path.clone();
        if let Some(decls) = module_pass1 {
            pass1.insert(summary.module_name.clone(), Arc::new(decls.into_owned()));
        }
        let unchanged = !queued_set.contains(path.as_path());
        let check = parsed.then(|| {
            let (diags, withheld) = (diags.into_owned(), withheld.into_owned());
            stored_checks.insert(path.clone(), (diags.clone(), withheld.clone()));
            RestoredCheck {
                diags,
                withheld,
                reads: check_reads.map(Cow::into_owned),
            }
        });
        files.push(RestoredFile {
            text: (parsed && unchanged)
                .then(|| texts.get(path.as_path()).map(|t| (*t).to_owned()))
                .flatten(),
            summary,
            summary_reads: summary_reads == Reads::Recorded,
            patches_builtins,
            shown_places,
            check,
        });
        before.insert(
            path,
            Before {
                name,
                functions,
                imported,
                marks,
            },
        );
    }
    let shared = (shared.into_iter())
        .map(|lists| {
            (lists.into_iter())
                .map(|s: SharedReports<'_>| (s.path.into_owned(), s.reports.into_owned()))
                .collect()
        })
        .collect();

    let restoring = heki_ir::walk::phase("restore");
    let env = (sources.env_with_catalogs()).map_err(|_| "the library types did not load")?;
    let uses = AllowanceUses::of(&env.cfg, run.selection).map(AllowanceUses::attributed);
    let text_of = |path: &Path| texts.get(path).map(|t| (*t).to_owned());
    let run_texts = RunTexts::new(&text_of);
    let restored = Restored {
        files,
        pass1,
        shared,
    };
    let mut ws = Workspace::restore(
        env,
        &sources.paths,
        run.selection.clone(),
        run.snapshot.cloned(),
        run.facts,
        restored,
        uses,
        &run_texts,
    )
    .map_err(|_| "the kept analysis does not fit this run")?;

    // Analyze again what changed, and what that reaches, unless that costs about what the
    // analysis of the whole project does.
    drop(restoring);
    let refreshing = heki_ir::walk::phase("refresh");
    let marks = ws.mark_summaries();
    if let Some(limit) = refresh_limit(ws.index().files.len()) {
        ws.limit_refresh(limit);
    }
    // A file heki cannot read is a module it knows nothing about, as in the analysis of the
    // whole project. The run's own read gave its report.
    let source_of = |path: &Path| match texts.get(path) {
        Some(text) => Source::Text((*text).to_owned()),
        None if unread_now.contains(path) => Source::Unreadable(std::io::Error::other("unread")),
        None => Source::Gone,
    };
    let outcomes = ws.refresh_all(queued, &source_of, &run_texts);
    if ws.refresh_exceeded() {
        return Err("the change reaches too many files".into());
    }
    if let Some(cause) = ws.reload_cause() {
        return Err(cause.into());
    }

    drop(refreshing);
    let assembling = heki_ir::walk::phase("assemble");
    // The checks of the files: the kept ones, and the new ones of the files analyzed again.
    let mut checks: BTreeMap<PathBuf, FileCheck> = BTreeMap::new();
    for (path, (diags, withheld)) in stored_checks {
        let was = &before[&path];
        checks.insert(
            path,
            FileCheck {
                diags,
                withheld,
                functions: was.functions,
                imported: was.imported.clone(),
            },
        );
    }
    let analyzed: FxHashSet<PathBuf> = outcomes.keys().cloned().collect();
    for (path, outcome) in outcomes {
        checks.remove(&path);
        if let Some(outcome) = outcome
            && let Some(unit) = outcome.unit
        {
            let check = FileCheck {
                diags: outcome.diagnostics,
                withheld: outcome.withheld,
                functions: unit.functions,
                imported: unit.imported,
            };
            checks.insert(path, check);
        }
    }
    // A check reports in its own file. Every file of the run that is not checked does not
    // parse: its syntax error is the report it gets.
    for (path, check) in &checks {
        let elsewhere = (check.diags.iter().chain(&check.withheld)).any(|d| d.path != *path);
        if elsewhere || ws.summary(path).is_none() {
            return Err(format!("the check of `{}` does not fit", path.display()));
        }
    }
    let env = &ws.env;
    let mut syntax_errors: Vec<FileError> = Vec::new();
    for f in &sources.files {
        if checks.contains_key(&f.path) {
            continue;
        }
        let parsed = parse_source(
            &f.path,
            &env.root,
            f.source.clone(),
            &env.layout,
            env.runtime,
            &env.cfg.test_files,
        );
        match parsed {
            Err(error) => syntax_errors.push(error),
            Ok(_) => return Err(format!("`{}` has no check", f.path.display())),
        }
    }

    let unused_allowances = match ws.allowance_uses() {
        Some(uses) => {
            let by = uses
                .marked_by()
                .ok_or("an allowance was marked outside a judgment")?;
            let shared = if ws.stats().shared_judgments > 0 {
                &by.shared
            } else {
                &shared_marks
            };
            let mut marked: FxHashSet<u32> = shared.iter().copied().collect();
            for path in checks.keys() {
                let file = if analyzed.contains(path) {
                    by.files.get(path).map(Vec::as_slice)
                } else {
                    before.get(path).map(|b| b.marks.as_slice())
                };
                marked.extend(file.into_iter().flatten().copied());
            }
            Some(uses.unused_of(&env.cfg, &marked))
        }
        None => None,
    };
    let unmatched_entries = (run.judges_unmatched)
        .then(|| heki_rules::unmatched_entries(env, ws.index(), ws.declarations(), ws.selection()))
        .transpose()
        .map_err(|_| "the contract entries did not judge")?;
    let imports = heki_rules::project::import_candidates_of(
        (checks.iter()).map(|(path, c)| (path.as_path(), c.imported.iter().cloned())),
        ws.index(),
    );
    let hook_notes = crate::check::attr_hook_notes_of(run.selection, || {
        crate::check::hook_places_in(ws.index(), &|path, place| {
            let text = texts.get(path)?;
            let parsed = parse_source(
                path,
                &env.root,
                (*text).to_owned(),
                &env.layout,
                env.runtime,
                &env.cfg.test_files,
            );
            parsed.ok().map(|f| place(&f.source, &f.ir))
        })
    });
    let functions = checks.values().map(|c| c.functions).sum();
    let (mut diags, mut withheld) = (Vec::new(), Vec::new());
    // The functions and the imported names of each file.
    let mut units = FxHashMap::default();
    for (path, check) in checks {
        diags.extend(check.diags);
        withheld.extend(check.withheld);
        units.insert(path, (check.functions, check.imported));
    }
    let found = Findings {
        hook_notes,
        imports,
        diags,
        withheld,
        unused_decorators: Vec::new(),
        unused_allowances,
        unmatched_entries,
        functions,
    };
    let stats = ws.stats();
    trace(|| {
        format!(
            "warm ({} analyzed again, {} over the whole index)",
            crate::progress::counted(analyzed.len(), "file"),
            crate::progress::counted(stats.shared_judgments, "judgment")
        )
    });

    drop(assembling);
    let writing = heki_ir::walk::phase("write");
    // What the next run takes: a new entry for each file whose summary, check, or pass 1 the
    // run made again, the kept entry of each other file.
    let mut rewrite: FxHashSet<PathBuf> = analyzed.iter().cloned().collect();
    rewrite.extend(ws.summaries_changed(&marks));
    let modules: FxHashSet<&str> = (analyzed.iter())
        .filter_map(|path| ws.summary(path))
        .map(|s| s.module_name.as_str())
        .collect();
    let sharing: Vec<PathBuf> = (ws.index().files.values())
        .filter(|s| modules.contains(s.module_name.as_str()))
        .map(|s| s.path.clone())
        .collect();
    rewrite.extend(sharing);
    let marked = ws.allowance_uses().and_then(AllowanceUses::marked_by);
    let pass1: FxHashMap<&str, Arc<ModuleDecls>> = (rewrite.iter())
        .filter_map(|path| ws.summary(path))
        .filter_map(|s| Some((s.module_name.as_str(), ws.pass1_differing(&s.module_name)?)))
        .collect();
    let mut by_file: FxHashMap<&Path, (Vec<&Diagnostic>, Vec<&Diagnostic>)> = FxHashMap::default();
    for d in &found.diags {
        by_file.entry(d.path.as_path()).or_default().0.push(d);
    }
    for d in &found.withheld {
        by_file.entry(d.path.as_path()).or_default().1.push(d);
    }
    let mut paths: Vec<&PathBuf> = ws.index().files.keys().collect();
    paths.sort_unstable();
    let mut kept_files = Vec::with_capacity(paths.len());
    for path in paths {
        let was = before.get(path);
        let entry = match was {
            Some(was) if !rewrite.contains(path) => Kept::Written(was.name.clone()),
            _ => {
                let summary = ws.summary(path).expect("an indexed file has a summary");
                let (diags, withheld) = by_file.remove(path.as_path()).unwrap_or_default();
                let unit = units.get(path);
                let marks = if analyzed.contains(path) {
                    (marked.as_ref())
                        .and_then(|m| m.files.get(path).cloned())
                        .unwrap_or_default()
                } else {
                    was.map(|b| b.marks.clone()).unwrap_or_default()
                };
                Kept::New(Box::new(FileEntry {
                    // None for a file heki cannot read now.
                    digest: digests.get(path.as_path()).cloned(),
                    parsed: unit.is_some(),
                    summary: StoredSummary::of(summary),
                    summary_reads: if ws.summary_reads_known(path) {
                        Reads::Recorded
                    } else {
                        Reads::Unknown
                    },
                    pass1: (pass1.get(summary.module_name.as_str())).map(|d| Cow::Borrowed(&**d)),
                    patches_builtins: ws.patches_builtins(path),
                    shown_places: ws.shown_places(path),
                    check_reads: ws.check_reads(path).map(Cow::Owned),
                    diags: StoredDiags::Borrowed(diags),
                    withheld: StoredDiags::Borrowed(withheld),
                    functions: unit.map_or(0, |u| u.0),
                    imported: unit.map(|u| u.1.clone()).unwrap_or_default(),
                    marks,
                }))
            }
        };
        kept_files.push((path.clone(), entry));
    }
    let mut library = library;
    library.extend(&library_reads(env.kb.environment.as_deref()));
    let captured = ws.shared_reports().map(|reports| {
        let shared = (reports.into_iter())
            .map(|lists| {
                (lists.into_iter())
                    .map(|(path, reports)| SharedReports {
                        path: Cow::Borrowed(path),
                        reports: StoredDiags::Borrowed(reports.iter().collect()),
                    })
                    .collect()
            })
            .collect();
        let shared_marks = match &marked {
            Some(m) if ws.stats().shared_judgments > 0 => m.shared.clone(),
            _ => shared_marks.clone(),
        };
        Captured {
            files: kept_files,
            state: RunState {
                files: Vec::<FileAt>::new(),
                shared,
                elsewhere: StoredDiags::Owned(Vec::new()),
                withheld_elsewhere: StoredDiags::Owned(Vec::new()),
                shared_marks,
                library: library.clone(),
            },
        }
    });
    let mut errors = sources.errors.clone();
    errors.extend(syntax_errors.iter().cloned());
    run.cache
        .write(run.key, &errors, library, (&found, captured), run.format);
    drop(writing);
    sources.restore_syntax_errors(&syntax_errors);
    Ok(found)
}
