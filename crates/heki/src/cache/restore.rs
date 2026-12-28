//! The warm path of `heki check`: the analysis a run with the same settings kept, restored into
//! the language server's engine, which analyzes again only what changed since and what that
//! reaches by the engine's own rules. Whatever a restore cannot vouch for sends the run to the
//! analysis of the whole project.

use super::{
    Cache, Captured, CapturedFile, FileAt, FileEntry, Findings, Glance, Keeps, Kept, Key, Kind,
    Manifest, Reads, RunState, SharedReports, StoredCheck, StoredDiags, StoredSummary, decode,
    imports_digest, library_reads, read_entry, readers_of, structure_digest, unframe,
};
use crate::OutputFormat;
use crate::check::shown_text;
use heki_diagnostics::{Diagnostic, RatchetBaseline};
use heki_effect::resolver::{DerivedPasses, ModuleDecls};
use heki_kb::EnvironmentReads;
use heki_lsp::engine::{RefreshLimit, Restored, RestoredCheck, RestoredFile, Source, Workspace};
use heki_rules::allowance_uses::AllowanceUses;
use heki_rules::project::{
    Facts, FileError, IndexFacts, ParsedFile, ProjectEnv, ProjectSources, parse_source,
};
use heki_rules::recommend::source_roots::{Searched, missed_line};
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

/// The reason a kept run that cannot be read gives.
const DAMAGED: &str = "the kept analysis is missing or damaged";

/// The reason a kept run gives whose searches past allowances may not all fit the budgets that a run
/// from nothing gives them.
const OUT_OF_STEPS: &str = "the searches past allowances ran out of steps";

/// The reason a kept run whose analysis the settings of this run cannot take gives.
const DOES_NOT_FIT: &str = "the kept analysis does not fit this run";

impl Cache {
    /// The state of the run of `key`'s settings kept, whatever its files were. `Err` with the
    /// reason when there is none, when the manifest or the state is missing, damaged, of
    /// another kind or format, or of another run, or when a path of the Python environment its
    /// analysis read no longer holds what it held.
    fn read_state(&self, key: &Key) -> Result<RunState<'static>, &'static str> {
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
        Ok(state)
    }

    /// The entry of each file `files` name, with the entry's name. `Err` when one is missing,
    /// damaged, or of another file.
    fn read_entries(&self, files: &[FileAt<'_>]) -> Result<Vec<(String, ReadEntry)>, &'static str> {
        let folder = self.folder();
        let entries: Option<Vec<(String, ReadEntry)>> = (files.par_iter())
            .map(|at| {
                let entry: ReadEntry = decode(&read_entry(&folder, &at.entry)?)?;
                (*entry.summary.path == *at.path).then(|| (at.entry.clone(), entry))
            })
            .collect();
        entries.ok_or(DAMAGED)
    }

    /// The indexes the declarations of a kept run derive from their modules, in the entry
    /// `name`. `Err` when it is missing or damaged.
    fn read_derived(&self, name: &str) -> Result<DerivedPasses, &'static str> {
        (read_entry(&self.folder(), name).and_then(|body| decode(&body))).ok_or(DAMAGED)
    }
}

/// Whether the file at `path`, whose entry was made of the text of digest `was` (`None` for a
/// module heki could not read), is as it was: its text now has that digest, or heki can read it
/// no more than then.
fn unchanged(
    path: &Path,
    was: Option<&str>,
    digests: &FxHashMap<&Path, String>,
    unread_now: &FxHashSet<&Path>,
) -> bool {
    match (was, digests.get(path)) {
        (Some(was), Some(now)) => was == now,
        (None, None) => unread_now.contains(path),
        (Some(_), None) | (None, Some(_)) => false,
    }
}

/// The file at `path` with `text`, parsed as the run of `env` parses it.
fn parsed(path: &Path, text: &str, env: &ProjectEnv) -> Result<ParsedFile, FileError> {
    let (layout, test_files) = (&env.layout, &env.cfg.test_files);
    parse_source(
        path,
        &env.root,
        text.to_owned(),
        layout,
        env.runtime,
        test_files,
    )
}

/// Whether the edits since a kept run of `files` would have a warm run analyze again more than
/// `limit` files, as far as the files' glances tell before any entry is read: each changed, new,
/// or gone file, and for each whose pass 1 changed or that is gone, the files whose summaries
/// read its module. A body edit can change the module's completed declarations too: the
/// refresh limit stops that reach. The changed files are parsed only when they alone stay
/// within the limit.
fn foreseen_past(
    files: &[FileAt<'_>],
    texts: &FxHashMap<&Path, &str>,
    digests: &FxHashMap<&Path, String>,
    unread_now: &FxHashSet<&Path>,
    env: &ProjectEnv,
    limit: usize,
) -> bool {
    let listed: FxHashSet<&Path> = files.iter().map(|at| at.path.as_path()).collect();
    let new = (digests.keys().chain(unread_now))
        .filter(|path| !listed.contains(**path))
        .count();
    let changed: Vec<&FileAt<'_>> = (files.iter())
        .filter(|at| !unchanged(&at.path, at.glance.digest.as_deref(), digests, unread_now))
        .collect();
    if new + changed.len() > limit {
        return true;
    }
    let reached: usize = (changed.into_par_iter())
        .map(|at| {
            let path = at.path.as_path();
            let Glance {
                structure, readers, ..
            } = &at.glance;
            let reached = 1 + *readers as usize;
            let Some(text) = texts.get(path) else {
                return reached;
            };
            let now = parsed(path, text, env).ok().map(|parsed| {
                let decls = heki_effect::resolver::module_structure(&parsed.input(), &env.kb);
                structure_digest(&decls)
            });
            if now == Some(*structure) { 1 } else { reached }
        })
        .sum();
    new + reached > limit
}

/// Test hook: the re-analyses a warm run may make before it analyzes the whole project
/// instead, or `none` for no limit.
const REFRESH_LIMIT_ENV: &str = "HEKI_CACHE_REFRESH_LIMIT";

/// Where a warm run over `files` indexed files stops analyzing again: past a quarter of the
/// files (at least 32), the analysis of the whole project costs about as much
/// ([`REFRESH_LIMIT_ENV`] sets the files, or lifts the limit).
fn refresh_limit(files: usize) -> Option<RefreshLimit> {
    let set = std::env::var(REFRESH_LIMIT_ENV).ok();
    match set.as_deref().map(str::parse::<usize>) {
        Some(Ok(files)) => Some(RefreshLimit { files }),
        Some(Err(_)) => None,
        None => Some(RefreshLimit {
            files: (files / 4).max(32),
        }),
    }
}

/// What a warm run takes besides the project: the settings of its key.
pub(crate) struct WarmRun<'a> {
    pub cache: &'a Cache,
    pub key: &'a Key,
    /// For the base of `--since`, the run whose analysis it starts from, of the same settings
    /// ([`Key::analyzes_as`]). Such a run gives the reports of the files alone and writes nothing.
    pub base_of: Option<&'a Key>,
    pub selection: &'a RuleSelection,
    pub snapshot: Option<&'a SummarySnapshot>,
    pub facts: Facts,
    pub judges_unmatched: bool,
    pub whole_project: bool,
    pub baseline: Option<&'a RatchetBaseline>,
    pub format: OutputFormat,
}

/// What a warm run found, and the engine it leaves.
pub(crate) struct Warmed {
    pub found: Findings,
    /// On the heap: where the host refuses the stack of the analysis ([`crate::stack`]), it goes
    /// up to the report on that of the main thread, 1 MiB on Windows.
    pub ws: Box<Workspace>,
    /// What the analysis read of the Python environment.
    pub library: EnvironmentReads,
}

/// What a file's entry held besides its summary, as the warm run assembles its findings.
struct Before {
    glance: Glance,
    name: String,
    functions: usize,
    marks: Vec<u32>,
}

/// The check of a file in the findings: its reports, its withheld reports, and its functions.
struct FileCheck {
    diags: Vec<Diagnostic>,
    withheld: Vec<Diagnostic>,
    functions: usize,
}

/// What the cache gives a run over `sources`: the result of a run of the same files, else what
/// [`warm`] finds, with the engine it leaves. None, with the reason traced, when the run analyzes
/// the whole project. The passes of `--fix` and `--diff` do: with `applies`, whether such a run
/// applies the fix of a report, it takes a result only when it has nothing to fix.
pub(crate) fn taken(
    run: &WarmRun<'_>,
    sources: &mut ProjectSources,
    applies: Option<&dyn Fn(&Diagnostic) -> bool>,
) -> Option<(Findings, Option<Box<Workspace>>)> {
    let same = run.cache.read::<Findings>(run.key);
    let fixed = |found: &Findings| applies.is_some_and(|applies| found.diags.iter().any(applies));
    if let Some(pack) = same.filter(|pack| !fixed(pack.result())) {
        trace(|| "hit".to_owned());
        return Some((pack.restore(sources), None));
    }
    let warmed = if applies.is_some() {
        Err("fixes are asked for".to_owned())
    } else {
        let _warming = heki_ir::walk::phase("warm");
        warm(run, sources)
    };
    let Warmed { found, ws, .. } = warmed
        .inspect_err(|cause| trace(|| format!("cold ({cause})")))
        .ok()?;
    Some((found, Some(ws)))
}

/// The findings of `heki check` over `sources` from the analysis the run of `run.key`'s settings
/// kept, with what changed since analyzed again, and the cache written for the next run.
/// `Err` with the reason when the run analyzes the whole project instead; `sources` is then
/// as it was.
pub(crate) fn warm(run: &WarmRun<'_>, sources: &mut ProjectSources) -> Result<Warmed, String> {
    let reading = heki_ir::walk::phase("read kept");
    let state = run.cache.read_state(run.base_of.unwrap_or(run.key))?;
    // A budget that ran out marked the entries of searches it never made. A run over part of the
    // project judges no allowance, and nothing reads the marks of a base.
    if run.whole_project && run.base_of.is_none() && state.search_steps.ran_out() {
        return Err(OUT_OF_STEPS.into());
    }
    let texts: FxHashMap<&Path, &str> = (sources.files.iter())
        .map(|f| (f.path.as_path(), f.source.as_str()))
        .collect();
    let digests: FxHashMap<&Path, String> = (run.key.file_digests.iter())
        .map(|(path, digest)| (path.as_path(), digest.to_hex().to_string()))
        .collect();
    let unread_now: FxHashSet<&Path> = sources.unread.iter().map(|m| m.path.as_path()).collect();
    let env = (sources.env_with_catalogs()).map_err(|_| "the library types did not load")?;
    // The run analyzes the whole project before it reads an entry when the edits since reach
    // more files than it may analyze again.
    let limit = refresh_limit(state.files.len());
    if let Some(limit) = limit
        && foreseen_past(
            &state.files,
            &texts,
            &digests,
            &unread_now,
            &env,
            limit.files,
        )
    {
        return Err("the change reaches too many files".into());
    }
    // The facts the index reads depend on the settings alone, so they are made while the
    // entries are read.
    let ((entries, derived), facts) = rayon::join(
        || {
            rayon::join(
                || run.cache.read_entries(&state.files),
                || run.cache.read_derived(&state.decls),
            )
        },
        || IndexFacts::of(run.facts, &env.cfg, &env.kb, run.selection, run.snapshot),
    );
    let (entries, derived) = (entries?, derived?);
    let facts = facts.map_err(|_| DOES_NOT_FIT)?;
    drop(reading);
    let RunState {
        files: kept,
        decls: _,
        shared,
        reads,
        shared_marks,
        mut search_steps,
        unmatched,
        unjudged,
        missed_roots,
        library,
    } = state;

    let patching_unread: FxHashSet<&Path> = (sources.errors.iter())
        .filter(|e| e.may_patch_builtins())
        .map(|e| e.path.as_path())
        .collect();
    // What changed since: the files whose text is not the one the entry was made of or that
    // heki can read no longer, the new files, and the files gone. A file heki could not read
    // then and cannot now has no digest: what counts of it is whether it may patch `builtins`.
    let mut queued: Vec<PathBuf> = Vec::new();
    let mut stored_paths: FxHashSet<&Path> = FxHashSet::default();
    for (_, entry) in &entries {
        let path: &Path = &entry.summary.path;
        stored_paths.insert(path);
        let patches_as_before =
            entry.digest.is_some() || entry.patches_builtins == patching_unread.contains(path);
        if !(unchanged(path, entry.digest.as_deref(), &digests, &unread_now) && patches_as_before) {
            queued.push(path.to_path_buf());
        }
    }
    let new = (digests.keys().chain(&unread_now)).filter(|p| !stored_paths.contains(**p));
    queued.extend(new.map(|p| p.to_path_buf()));
    // What the search for missed source roots reads of them now; a file gone has none.
    let imports_now: FxHashMap<PathBuf, u64> = (queued.par_iter())
        .filter_map(|path| {
            let digest = match texts.get(path.as_path()) {
                Some(text) => parsed(path, text, &env).map_or(0, |f| imports_digest(&f)),
                None => unread_now.contains(path.as_path()).then_some(0)?,
            };
            Some((path.clone(), digest))
        })
        .collect();
    let queued_set: FxHashSet<&Path> = queued.iter().map(PathBuf::as_path).collect();

    let mut pass1: FxHashMap<String, Arc<ModuleDecls>> = FxHashMap::default();
    // The module names of the files that changed since, as their entries name them.
    let mut changed_modules: FxHashSet<String> = FxHashSet::default();
    let mut before: FxHashMap<PathBuf, Before> = FxHashMap::default();
    let mut stored_checks: BTreeMap<PathBuf, (Vec<Diagnostic>, Vec<Diagnostic>)> = BTreeMap::new();
    let mut files = Vec::with_capacity(entries.len());
    // The entries are those the state names, in its order ([`Cache::read_entries`]).
    for (at, (name, entry)) in kept.into_iter().zip(entries) {
        let FileAt {
            glance,
            check: stored,
            ..
        } = at;
        let FileEntry {
            digest: _,
            parsed,
            summary,
            summary_reads,
            pass1: module_pass1,
            patches_builtins,
            shown_places,
            example_digest,
            functions,
        } = entry;
        let summary = summary.into_summary();
        let path = summary.path.clone();
        if let Some(decls) = module_pass1 {
            pass1.insert(summary.module_name.clone(), Arc::new(decls.into_owned()));
        }
        let unchanged = !queued_set.contains(path.as_path());
        if !unchanged {
            changed_modules.insert(summary.module_name.clone());
        }
        let check = parsed.then(|| {
            let (diags, withheld) = (stored.diags.into_owned(), stored.withheld.into_owned());
            stored_checks.insert(path.clone(), (diags.clone(), withheld.clone()));
            RestoredCheck { diags, withheld }
        });
        files.push(RestoredFile {
            text: (parsed && unchanged)
                .then(|| texts.get(path.as_path()).map(|t| (*t).to_owned()))
                .flatten(),
            summary,
            summary_reads: summary_reads == Reads::Recorded,
            patches_builtins,
            shown_places,
            example_digest,
            check,
        });
        before.insert(
            path,
            Before {
                glance,
                name,
                functions,
                marks: stored.marks,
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

    let imports_stand = (queued.iter()).all(|path| {
        before.get(path).map(|was| was.glance.imports) == imports_now.get(path).copied()
    });
    let restoring = heki_ir::walk::phase("restore");
    let uses = AllowanceUses::of(&env.cfg, run.selection).map(AllowanceUses::attributed);
    let text_of = |path: &Path| texts.get(path).map(|t| (*t).to_owned());
    let run_texts = RunTexts::new(&text_of);
    let restored = Restored {
        files,
        reads,
        pass1,
        shared,
        derived,
        data_directories: sources.data_directories.clone(),
        // The base is compared report by report, with no count of its own.
        counts_withheld: run.base_of.is_none() && run.selection.counts_withheld(),
    };
    let mut ws = Workspace::restore(
        env,
        &sources.paths,
        run.selection.clone(),
        run.snapshot.cloned(),
        facts,
        restored,
        uses,
        &run_texts,
    )
    .map(Box::new)
    .map_err(|_| DOES_NOT_FIT)?;

    // Analyze again what changed, and what that reaches, unless that costs about what the
    // analysis of the whole project does.
    drop(restoring);
    let refreshing = heki_ir::walk::phase("refresh");
    let marks = ws.mark_summaries();
    if let Some(limit) = limit {
        ws.limit_refresh(limit);
    }
    // A file heki cannot read is a module it knows nothing about, as in the analysis of the
    // whole project. The run's own read gave its report.
    let source_of = |path: &Path| match texts.get(path) {
        Some(text) => Source::Text((*text).to_owned()),
        None if patching_unread.contains(path) => {
            Source::Unreadable(std::io::Error::other("unread"))
        }
        None if unread_now.contains(path) => {
            Source::Unreadable(std::io::ErrorKind::InvalidData.into())
        }
        None => Source::Gone,
    };
    let outcomes = ws.refresh_all(queued, &source_of, &run_texts);
    if ws.refresh_exceeded() {
        return Err("the change reaches too many files".into());
    }
    if ws.contracts_moved() {
        return Err("the contracts stand for other code".into());
    }
    // The analysis of the whole project reports the error.
    if ws.check_failure().is_some() {
        return Err("a check failed on the rule options".into());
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
            },
        );
    }
    let analyzed: FxHashSet<PathBuf> = outcomes.keys().cloned().collect();
    for (path, outcome) in outcomes {
        checks.remove(&path);
        if let Some(outcome) = outcome
            && let Some(functions) = outcome.functions
        {
            let check = FileCheck {
                diags: outcome.diagnostics,
                withheld: outcome.withheld,
                functions,
            };
            checks.insert(path, check);
        }
    }
    // A check reports in its own file. Every file of the run that is not checked does not
    // parse: its syntax error is the report it gets.
    let fit = (checks.iter()).all(|(path, check)| {
        let own = (check.diags.iter().chain(&check.withheld)).all(|d| d.path == *path);
        own && ws.summary(path).is_some()
    });
    fit.then_some(()).ok_or("a check reports in another file")?;
    let env = &ws.env;
    let mut syntax_errors: Vec<FileError> = Vec::new();
    for f in &sources.files {
        if checks.contains_key(&f.path) {
            continue;
        }
        let parsed = parsed(&f.path, &f.source, env);
        syntax_errors.push(parsed.err().ok_or("a file that parses has no check")?);
    }
    let mut errors = sources.errors.clone();
    errors.extend(syntax_errors.iter().cloned());
    // A path of the Python environment that changed since the run started: the kept summaries
    // read what it held before, and the analysis of the whole project reads it again.
    let library_now = || {
        let read_now = library_reads(env.kb.environment.as_deref());
        (library.agree(&read_now))
            .then_some(())
            .ok_or("the Python environment changed")?;
        let mut library = library.clone();
        library.extend(&read_now);
        Ok::<_, &str>(library)
    };
    let traced = |of: &str| {
        trace(|| {
            format!(
                "{of}warm ({} analyzed again, {} over the whole index)",
                crate::progress::counted(analyzed.len(), "file"),
                crate::progress::counted(ws.stats().shared_judgments, "judgment")
            )
        });
    };
    if run.base_of.is_some() {
        let library = library_now()?;
        traced("base ");
        let mut found = Findings::default();
        for check in checks.into_values() {
            found.diags.extend(check.diags);
            found.withheld.extend(check.withheld);
        }
        sources.restore_syntax_errors(&syntax_errors);
        return Ok(Warmed { found, ws, library });
    }
    let missed_roots = if imports_stand || !run.whole_project || env.cfg.src.is_some() {
        missed_roots
    } else {
        let files: Vec<ParsedFile> = (sources.files.par_iter())
            .filter_map(|f| parsed(&f.path, &f.source, env).ok())
            .collect();
        let searched = Searched {
            env,
            files: &files,
            errors: &errors,
            data_directories: &sources.data_directories,
        };
        missed_line(searched, run.baseline, &shown_text)
    };

    let (unused_allowances, checking_nothing) = match ws.allowance_uses() {
        Some(uses) => {
            let by = uses
                .marked_by()
                .ok_or("an allowance was marked outside a judgment")?;
            search_steps.add(&by.search_steps);
            if run.whole_project && !ws.makes_all(&search_steps) {
                return Err(OUT_OF_STEPS.into());
            }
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
            uses.found_of(&env.cfg, &marked)
        }
        None => Default::default(),
    };
    // The kept entries stand while the judgments over the whole index do.
    let unmatched_entries = match unmatched {
        Some(kept) if run.judges_unmatched && ws.stats().shared_judgments == 0 => {
            Some(kept.into_owned())
        }
        _ => (run.judges_unmatched)
            .then(|| {
                heki_rules::unmatched_entries(env, ws.index(), ws.declarations(), ws.selection())
            })
            .transpose()
            .map_err(|_| "the contract entries did not judge")?,
    };
    let unjudged_importers = match unjudged {
        kept if ws.stats().shared_judgments == 0 => kept.into_owned(),
        _ => heki_rules::unjudged_importers(env, ws.index(), ws.declarations(), ws.selection())
            .map_err(|_| "the import walks did not judge")?,
    };
    let imports = heki_rules::project::import_candidates(
        env,
        ws.index(),
        ws.declarations(),
        run.whole_project,
    );
    let hook_notes = crate::check::attr_hook_notes_of(run.selection, || {
        crate::check::hook_places_in(ws.index(), &|path, place| {
            let text = texts.get(path)?;
            parsed(path, text, env)
                .ok()
                .map(|f| place(&f.source, &f.ir))
        })
    });
    let functions = checks.values().map(|c| c.functions).sum();
    let (mut diags, mut withheld) = (Vec::new(), Vec::new());
    let mut functions_of = FxHashMap::default();
    for (path, check) in checks {
        diags.extend(check.diags);
        withheld.extend(check.withheld);
        functions_of.insert(path, check.functions);
    }
    let found = Findings {
        hook_notes,
        imports,
        diags,
        withheld,
        unused_allowances,
        checking_nothing,
        unmatched_entries,
        unjudged_importers,
        missed_roots,
        functions,
    };
    let library = library_now()?;
    traced("");

    drop(assembling);
    let writing = heki_ir::walk::phase("write");
    // What the next run takes: a new entry for each file the run analyzed again or whose summary
    // or pass 1 it made again, the kept entry of each other file, and the check of every file.
    // The entries of the files sharing a module name each hold pass 1 of the module: a file
    // analyzed again or gone leaves the others' out of date.
    let mut rewrite: FxHashSet<PathBuf> = analyzed.iter().cloned().collect();
    rewrite.extend(ws.summaries_changed(&marks));
    let modules: FxHashSet<&str> = (analyzed.iter())
        .filter_map(|path| ws.summary(path))
        .map(|s| s.module_name.as_str())
        .chain(changed_modules.iter().map(String::as_str))
        .collect();
    let sharing: Vec<PathBuf> = (ws.index().files().values())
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
    let mut paths: Vec<&PathBuf> = ws.index().files().keys().collect();
    paths.sort_unstable();
    let mut kept_files = Vec::with_capacity(paths.len());
    let readers = readers_of(ws.index());
    for path in paths {
        let was = before.get(path);
        let summary = ws.summary(path).expect("an indexed file has a summary");
        let readers = readers
            .get(summary.module_name.as_str())
            .copied()
            .unwrap_or(0);
        // The check of every file goes into the state: the kept one, or the one made again.
        let (diags, withheld) = by_file.remove(path.as_path()).unwrap_or_default();
        let marks = if analyzed.contains(path) {
            (marked.as_ref())
                .and_then(|m| m.files.get(path).cloned())
                .unwrap_or_default()
        } else {
            was.map(|b| b.marks.clone()).unwrap_or_default()
        };
        let check = StoredCheck {
            diags: StoredDiags::Borrowed(diags),
            withheld: StoredDiags::Borrowed(withheld),
            marks,
        };
        let (glance, entry) = match was {
            Some(was) if !rewrite.contains(path) => {
                let glance = Glance {
                    readers,
                    ..was.glance.clone()
                };
                (glance, Kept::Written(was.name.clone()))
            }
            _ => {
                let glance = Glance {
                    digest: digests.get(path.as_path()).cloned(),
                    structure: (ws.structure(&summary.module_name)).map_or(0, structure_digest),
                    readers,
                    imports: (imports_now.get(path).copied())
                        .unwrap_or_else(|| was.map_or(0, |b| b.glance.imports)),
                };
                let functions = functions_of.get(path);
                let entry = Kept::New(Box::new(FileEntry {
                    // None for a file heki cannot read now.
                    digest: digests.get(path.as_path()).cloned(),
                    parsed: functions.is_some(),
                    summary: StoredSummary::of(summary),
                    summary_reads: Reads::of(ws.summary_reads_known(path)),
                    pass1: (pass1.get(summary.module_name.as_str())).map(|d| Cow::Borrowed(&**d)),
                    patches_builtins: ws.patches_builtins(path),
                    shown_places: ws.shown_places(path),
                    example_digest: ws.example_digest(path),
                    functions: functions.map_or(0, |&n| n),
                }));
                (glance, entry)
            }
        };
        kept_files.push(CapturedFile {
            path: path.clone(),
            glance,
            entry,
            check,
        });
    }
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
            decls: Kept::New(Cow::Owned(ws.derived_decls())),
            state: RunState {
                files: Vec::new(),
                decls: String::new(),
                shared,
                reads: ws.kept_reads(),
                shared_marks,
                search_steps,
                unmatched: found.unmatched_entries.as_deref().map(Cow::Borrowed),
                unjudged: Cow::Borrowed(&found.unjudged_importers),
                missed_roots: found.missed_roots.clone(),
                library: library.clone(),
            },
        }
    });
    let keeps = Keeps::Own(captured.map(Box::new));
    (run.cache).write(
        run.key,
        &errors,
        library.clone(),
        (&found, keeps),
        run.format,
    );
    drop(writing);
    sources.restore_syntax_errors(&syntax_errors);
    Ok(Warmed { found, ws, library })
}
