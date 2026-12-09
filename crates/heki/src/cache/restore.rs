//! The warm path of `heki check`: the analysis a run with the same settings kept, restored into
//! the language server's engine, which analyzes again only what changed since and what that
//! reaches by the engine's own rules. When changed files leave all declaration and non-span local
//! facts identical, the fast path updates only the edited entries and any files whose diagnostics
//! point into them, deferring propagated span remaps on untouched summaries until a later warm
//! run decodes them. Whatever a restore cannot vouch for sends the run to the analysis of the
//! whole project.

use super::{
    Cache, Captured, CapturedFile, EntryDecls, EntryMeta, EntryReads, FileAt, FileEntry, Findings,
    Glance, Kept, Key, Kind, Manifest, Pack, PendingRemap, Reads, RunState, SharedReports,
    StoredDiags, StoredSummary, decode, decode_file_entry, diag_holders_of, encode, file_ir_digest,
    library_reads, pack_sections, read_entry, readers_of, split_sections, structure_digest,
    unframe, unresolved_site_path,
};
use crate::OutputFormat;
use heki_ast::LineIndex;
use heki_diagnostics::Diagnostic;
use heki_effect::FileSummary;
use heki_effect::resolver::{
    DeclPasses, HeldDecls, ModuleDecls, ModuleLoader, StoredDeclPasses, check_held_decls,
};
use heki_effect::span_remap::{
    LocalFactMatch, SpanMap, compare_local_facts, remap_external_summary, update_edited_summary,
};
use heki_lsp::engine::{
    RefreshLimit, Restored, RestoredCheck, RestoredFile, Source, Workspace, shown_places_digest,
    text_digest_of,
};
use heki_rules::allowance_uses::AllowanceUses;
use heki_rules::project::{
    Facts, FileError, IndexFacts, ParsedFile, ProjectEnv, ProjectSources, RulesRun,
    imported_modules, parse_source, retain_unsuppressed,
};
use heki_rules::selection::RuleSelection;
use heki_rules::{RunTexts, SummarySnapshot};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// The environment variable that makes `heki check` say on stderr where its findings came from:
/// the result of a run of the same files (`hit`), the analysis a run kept with what changed
/// since analyzed again (`warm`), or the analysis of the whole project (`cold`, with the
/// reason). The output is otherwise the same.
pub(crate) const TRACE_ENV: &str = "HEKI_CACHE_TRACE";

/// Optional diagnostic flag printing how many entry sections a warm run decoded.
const DECODE_STATS_ENV: &str = "HEKI_CACHE_DECODE_STATS";

/// Maximum number of deferred span remaps queued before a warm run forces a full restore that
/// folds older epochs back into rewritten entries.
const MAX_PENDING_REMAPS: usize = 16;

/// Audited rule codes whose `message`, `help`, `evidence`, `blocker`, and `related[i].message`
/// contain no line numbers, column numbers, or source slices from the edited file.
const SPAN_REMAPPABLE_RULES: &[&str] = &[
    "EFF101", "EFF102", "EFF103", "EFF105", "EFF201", "IMP101", "IMP102", "IMP104", "IMP201",
    "IMP202", "IMP301", "IMP302", "MUT201", "MUT202", "MUT203", "MUT204", "MUT205", "MUT206",
    "MUT207", "MUT208",
];

fn is_span_remappable_rule(code: &str) -> bool {
    SPAN_REMAPPABLE_RULES.contains(&code)
}

/// Say `line` on stderr when [`TRACE_ENV`] is set.
pub(crate) fn trace(line: impl FnOnce() -> String) {
    if std::env::var_os(TRACE_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        eprintln!("heki cache: {}", line());
    }
}

fn trace_fallback(reason: &str) {
    if std::env::var_os(DECODE_STATS_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        eprintln!("heki cache fast-fallback: {reason}");
    }
}

fn trace_decode(
    path: &str,
    files: usize,
    full: usize,
    meta: usize,
    decls: usize,
    reads: usize,
    summary: usize,
) {
    if std::env::var_os(DECODE_STATS_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        eprintln!(
            "heki cache decode: path={path} files={files} full={full} meta={meta} decls={decls} reads={reads} summary={summary}"
        );
    }
}

/// The reason a kept run that cannot be read gives.
const DAMAGED: &str = "the kept analysis is missing or damaged";

impl Cache {
    /// The result entry name and the state of the run of `key`'s settings kept, whatever its
    /// files were. `Err` with the reason when there is none, when the manifest or the state is
    /// missing, damaged, of another kind or format, or of another run, or when a path of the
    /// Python environment its analysis read no longer holds what it held.
    fn read_state(&self, key: &Key) -> Result<(String, RunState<'static>), &'static str> {
        let bytes = std::fs::read(self.pack(key)).map_err(|_| "no run with these settings")?;
        let (body, _) = unframe(Kind::Manifest, &bytes).ok_or(DAMAGED)?;
        let manifest: Manifest = serde_json::from_slice(body).map_err(|_| DAMAGED)?;
        if manifest.run != key.run.to_hex().as_str() {
            return Err(DAMAGED);
        }
        let result_name = manifest.entries.first().cloned().ok_or(DAMAGED)?;
        let state = manifest.state.ok_or("the run kept no analysis")?;
        let folder = self.folder();
        let state: RunState<'static> =
            (read_entry(&folder, &state).and_then(|body| decode(&body))).ok_or(DAMAGED)?;
        if !state.library.hold() {
            return Err("the Python environment changed");
        }
        Ok((result_name, state))
    }

    /// Read and BLAKE3-verify the raw sectioned body of every kept file entry in parallel.
    fn read_raw_entries(&self, files: &[FileAt]) -> Option<Vec<Vec<u8>>> {
        let folder = self.folder();
        files
            .par_iter()
            .map(|at| read_entry(&folder, &at.entry))
            .collect()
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
    pub selection: &'a RuleSelection,
    pub snapshot: Option<&'a SummarySnapshot>,
    pub facts: Facts,
    pub judges_unmatched: bool,
    pub format: OutputFormat,
}

/// What a file's entry held besides its summary, as the warm run assembles its findings.
struct Before {
    idx: usize,
    glance: Glance,
    name: String,
    epoch: u64,
    ir_digest: Option<[u8; 32]>,
    functions: usize,
    imported: Vec<[Option<String>; 2]>,
    marks: Vec<u32>,
}

/// The check of a file in the findings: its reports and withheld reports, its functions, and
/// what its imports may load.
struct FileCheck {
    diags: Vec<Diagnostic>,
    withheld: Vec<Diagnostic>,
    raw_diags: Vec<Diagnostic>,
    functions: usize,
    imported: Vec<[Option<String>; 2]>,
}

/// Apply all deferred remaps newer than `entry_epoch` to `summary` in ascending epoch order.
fn apply_pending_remaps(
    summary: &mut FileSummary,
    entry_epoch: u64,
    pending: &[PendingRemap],
) -> bool {
    for remap in pending {
        if remap.epoch > entry_epoch
            && !remap_external_summary(summary, &remap.path, &remap.module_name, &remap.map)
        {
            return false;
        }
    }
    true
}

type LazyDeclSlot = OnceLock<Option<(Arc<ModuleDecls>, Option<Arc<ModuleDecls>>)>>;

struct EditedRemap<'a> {
    map: &'a SpanMap,
    lines: &'a LineIndex,
    is_exact: bool,
    places_same: bool,
}

fn remap_diagnostic(
    d: &mut Diagnostic,
    is_shared: bool,
    edited: &FxHashMap<&Path, EditedRemap<'_>>,
) -> bool {
    let touches_owner = edited.contains_key(d.path.as_path());
    let touches_related = d
        .related
        .iter()
        .any(|r| edited.contains_key(r.path.as_path()));
    let touches_unresolved = d
        .unresolved_sites
        .iter()
        .any(|s| edited.contains_key(unresolved_site_path(s)));
    let touches_contract = d
        .contract_locations
        .iter()
        .any(|c| edited.contains_key(c.path.as_path()));
    if !touches_owner && !touches_related && !touches_unresolved && !touches_contract {
        return true;
    }
    if touches_unresolved || touches_contract {
        return false;
    }
    if !is_span_remappable_rule(&d.rule_code) {
        return false;
    }
    let mut any_non_exact = false;
    let mut any_places_changed = false;
    let mut moved = false;
    if let Some(info) = edited.get(d.path.as_path()) {
        any_non_exact |= !info.is_exact;
        any_places_changed |= !info.places_same;
        if !info.is_exact {
            let Some(mapped) = info.map.get(d.span) else {
                return false;
            };
            d.span = mapped;
        }
        if !is_shared || d.line != 0 || d.column != 0 {
            let (line, column) = info.lines.line_col(d.span.start);
            moved |= line != d.line || column != d.column;
            d.line = line;
            d.column = column;
        }
    }
    for r in &mut d.related {
        if let Some(info) = edited.get(r.path.as_path()) {
            any_non_exact |= !info.is_exact;
            any_places_changed |= !info.places_same;
            if !info.is_exact {
                let Some(mapped) = info.map.get(r.span) else {
                    return false;
                };
                r.span = mapped;
            }
            if !is_shared || r.line != 0 || r.column != 0 {
                let (line, column) = info.lines.line_col(r.span.start);
                moved |= line != r.line || column != r.column;
                r.line = line;
                r.column = column;
            }
        }
    }
    if any_non_exact && (d.fix.is_some() || d.fold_key.is_some()) {
        return false;
    }
    if (any_places_changed || moved) && d.fix.is_some() {
        return false;
    }
    true
}

/// Replace diagnostics for every path present in `updates` while keeping sorted-path order and
/// preserving the original slices of untouched files.
fn patch_diag_list(
    existing: Vec<Diagnostic>,
    mut updates: BTreeMap<PathBuf, Vec<Diagnostic>>,
) -> Vec<Diagnostic> {
    if updates.is_empty() {
        return existing;
    }
    let replaced: FxHashSet<PathBuf> = updates.keys().cloned().collect();
    let mut out = Vec::with_capacity(existing.len());
    for d in existing {
        while let Some(next_key) = updates.keys().next() {
            if next_key.as_path() <= d.path.as_path() {
                let key = next_key.clone();
                if let Some(list) = updates.remove(&key) {
                    out.extend(list);
                }
            } else {
                break;
            }
        }
        if !replaced.contains(&d.path) {
            out.push(d);
        }
    }
    for (_, list) in updates {
        out.extend(list);
    }
    out
}

#[allow(clippy::large_enum_variant)]
enum FastOutcome {
    Done(Findings),
    Fallback(Option<StoredDeclPasses>),
    TooWide,
    Fatal(&'static str),
}

struct PreparedEdit<'a> {
    idx: usize,
    parsed: &'a ParsedFile,
    meta: EntryMeta<'static>,
    decls: EntryDecls<Cow<'static, ModuleDecls>>,
    reads: EntryReads<'static>,
    old_summary: FileSummary,
    new_ir_digest: [u8; 32],
    new_functions: usize,
    new_imported: Vec<[Option<String>; 2]>,
    own_decls: (Arc<ModuleDecls>, heki_effect::resolver::DeclKeys),
}

struct MatchedEdit<'a> {
    idx: usize,
    parsed: &'a ParsedFile,
    meta: EntryMeta<'static>,
    decls: EntryDecls<Cow<'static, ModuleDecls>>,
    reads: EntryReads<'static>,
    updated_summary: FileSummary,
    map: SpanMap,
    is_exact: bool,
    new_shown_places: Option<u64>,
    places_same: bool,
    new_lines: LineIndex,
    new_ir_digest: [u8; 32],
    new_functions: usize,
    new_imported: Vec<[Option<String>; 2]>,
}

#[allow(clippy::too_many_arguments)]
fn try_fast_warm(
    run: &WarmRun<'_>,
    sources: &mut ProjectSources,
    env: &ProjectEnv,
    result_name: &str,
    state: &mut RunState<'static>,
    raw_entries: &Arc<Vec<Vec<u8>>>,
    changed_indices: &[usize],
    parsed_changed: &FxHashMap<usize, Result<ParsedFile, FileError>>,
    digests: &FxHashMap<&Path, String>,
    limit: Option<RefreshLimit>,
) -> FastOutcome {
    let Some(stored_indexes) = state.decl_indexes.take().map(Cow::into_owned) else {
        return FastOutcome::Fallback(None);
    };
    if changed_indices.is_empty() || state.pending_remaps.len() >= MAX_PENDING_REMAPS {
        return FastOutcome::Fallback(Some(stored_indexes));
    }
    if heki_effect::resolver::ModuleLayout::detect(&env.root, &env.cfg) != env.layout {
        return FastOutcome::Fallback(Some(stored_indexes));
    }

    // Require every changed file to parse cleanly and own a unique module name.
    let mut mod_counts: FxHashMap<&str, usize> = FxHashMap::default();
    for at in &state.files {
        *mod_counts.entry(at.module_name.as_str()).or_default() += 1;
    }
    let mut parsed_list: Vec<(usize, &ParsedFile)> = Vec::with_capacity(changed_indices.len());
    for &idx in changed_indices {
        let Some(Ok(parsed)) = parsed_changed.get(&idx) else {
            return FastOutcome::Fallback(Some(stored_indexes));
        };
        if mod_counts
            .get(state.files[idx].module_name.as_str())
            .copied()
            .unwrap_or(0)
            != 1
            || parsed.module_name != state.files[idx].module_name
        {
            return FastOutcome::Fallback(Some(stored_indexes));
        }
        parsed_list.push((idx, parsed));
    }

    // Decode full entries ONLY for the changed files.
    let mut decoded_changed: FxHashMap<usize, super::FileEntryOf<'static>> = FxHashMap::default();
    for &(idx, _) in &parsed_list {
        let Some(entry) = decode_file_entry(&raw_entries[idx]) else {
            return FastOutcome::Fatal(DAMAGED);
        };
        if *entry.meta.path != *state.files[idx].path {
            return FastOutcome::Fatal(DAMAGED);
        }
        decoded_changed.insert(idx, entry);
    }

    // Build lazy DeclPasses sharing one OnceLock per module name across pass 1 and pass 2.
    let mut owners: FxHashMap<&str, usize> = FxHashMap::default();
    for (idx, at) in state.files.iter().enumerate() {
        owners
            .entry(at.module_name.as_str())
            .and_modify(|prev| {
                if heki_effect::module_precedence(&at.path)
                    >= heki_effect::module_precedence(&state.files[*prev].path)
                {
                    *prev = idx;
                }
            })
            .or_insert(idx);
    }
    let decls_decoded = Arc::new(AtomicUsize::new(0));
    let decode_damaged = Arc::new(AtomicBool::new(false));
    let mut structural_loaders: Vec<(String, ModuleLoader)> = Vec::with_capacity(owners.len());
    let mut completed_loaders: Vec<(String, ModuleLoader)> = Vec::with_capacity(owners.len());
    for (module_name, idx) in owners {
        let slot: Arc<LazyDeclSlot> = Arc::new(OnceLock::new());
        if let Some(entry) = decoded_changed.get(&idx) {
            let completed = Arc::new(entry.decls.decls.as_ref().clone());
            let pass1 = entry.decls.pass1.as_deref().map(|d| Arc::new(d.clone()));
            let _ = slot.set(Some((completed, pass1)));
        }
        let load_pair = {
            let raw = Arc::clone(raw_entries);
            let slot = Arc::clone(&slot);
            let count = Arc::clone(&decls_decoded);
            let damaged = Arc::clone(&decode_damaged);
            move || -> Option<(Arc<ModuleDecls>, Option<Arc<ModuleDecls>>)> {
                slot.get_or_init(|| {
                    let sections = match split_sections(&raw[idx]) {
                        Some(s) => s,
                        None => {
                            damaged.store(true, Ordering::Relaxed);
                            return None;
                        }
                    };
                    let decoded: EntryDecls<ModuleDecls> = match decode(sections.decls) {
                        Some(d) => d,
                        None => {
                            damaged.store(true, Ordering::Relaxed);
                            return None;
                        }
                    };
                    count.fetch_add(1, Ordering::Relaxed);
                    Some((Arc::new(decoded.decls), decoded.pass1.map(Arc::new)))
                })
                .clone()
            }
        };
        let load_structural = {
            let load_pair = load_pair.clone();
            Arc::new(move || {
                let (completed, pass1) = load_pair()?;
                Some(pass1.unwrap_or_else(|| Arc::new(completed.structural())))
            }) as ModuleLoader
        };
        let load_completed =
            Arc::new(move || load_pair().map(|(completed, _)| completed)) as ModuleLoader;
        structural_loaders.push((module_name.to_owned(), load_structural));
        completed_loaders.push((module_name.to_owned(), load_completed));
    }
    let passes =
        DeclPasses::from_stored_lazy(stored_indexes, structural_loaders, completed_loaders);

    // Check pass-1 and pass-2 declarations lazily in parallel with building summary contracts.
    // A changed declaration on a hub module exits immediately to cold before decoding other
    // entries.
    let (decl_results, index_facts_res) = rayon::join(
        || {
            parsed_list
                .par_iter()
                .map(|&(idx, parsed)| (idx, check_held_decls(&parsed.input(), &env.kb, &passes)))
                .collect::<Vec<(usize, HeldDecls)>>()
        },
        || IndexFacts::of(run.facts, &env.cfg, &env.kb, run.selection),
    );
    if decode_damaged.load(Ordering::Relaxed) {
        return FastOutcome::Fatal(DAMAGED);
    }
    let mut held_map: FxHashMap<usize, (Arc<ModuleDecls>, heki_effect::resolver::DeclKeys)> =
        FxHashMap::default();
    let mut decls_changed_reach: usize = 0;
    let mut any_decl_changed = false;
    for (idx, res) in decl_results {
        match res {
            HeldDecls::Held(completed, reads) => {
                held_map.insert(idx, (completed, *reads));
            }
            HeldDecls::CompletedChanged | HeldDecls::StructuralChanged => {
                any_decl_changed = true;
                decls_changed_reach += state.files[idx].glance.readers as usize;
            }
        }
    }
    if any_decl_changed {
        if limit.is_some_and(|l| changed_indices.len() + decls_changed_reach > l.files) {
            trace_decode(
                "too-wide",
                state.files.len(),
                decoded_changed.len(),
                decoded_changed.len(),
                decoded_changed.len() + decls_decoded.load(Ordering::Relaxed),
                decoded_changed.len(),
                decoded_changed.len(),
            );
            return FastOutcome::TooWide;
        }
        return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
    }

    // Check cheap per-file invariants and unplaced IR digests before re-summarizing.
    let hook_rules_enabled =
        run.selection.is_enabled("MUT101") || run.selection.is_enabled("MUT111");
    let mut prepared: Vec<PreparedEdit<'_>> = Vec::with_capacity(parsed_list.len());
    for &(idx, parsed) in &parsed_list {
        let entry = decoded_changed.remove(&idx).expect("decoded above");
        if !entry.meta.parsed
            || parsed.patches_builtins() != entry.meta.patches_builtins
            || (hook_rules_enabled && entry.meta.has_attr_hook)
        {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        }
        let new_functions = parsed.analysis.ir.functions.len();
        let new_imported: Vec<[Option<String>; 2]> = imported_modules(parsed).collect();
        if new_functions != entry.meta.functions || new_imported != entry.meta.imported {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        }
        let Some(new_ir_digest) = file_ir_digest(parsed) else {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        };
        if entry.meta.ir_digest != Some(new_ir_digest) {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        }
        let mut old_summary = entry.summary.into_summary(
            entry.meta.path.as_ref().to_path_buf(),
            entry.meta.module_name.as_ref().to_owned(),
            entry.meta.content_hash.as_ref().to_owned(),
            entry.decls.decls.as_ref().clone(),
            entry.reads.decl_reads.as_ref().clone(),
        );
        if !apply_pending_remaps(
            &mut old_summary,
            state.files[idx].epoch,
            &state.pending_remaps,
        ) {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        }
        let own_decls = held_map.remove(&idx).expect("checked held above");
        prepared.push(PreparedEdit {
            idx,
            parsed,
            meta: entry.meta,
            decls: entry.decls,
            reads: entry.reads,
            old_summary,
            new_ir_digest,
            new_functions,
            new_imported,
            own_decls,
        });
    }

    let Ok(index_facts) = index_facts_res else {
        trace_fallback("index_facts");
        return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
    };
    if let Some(c) = &index_facts.contracts {
        c.read_rows(passes.completed());
        if decode_damaged.load(Ordering::Relaxed) {
            return FastOutcome::Fatal(DAMAGED);
        }
    }

    // Re-extract local facts for each changed file and compare ignoring spans.
    let summarized: Vec<Result<MatchedEdit<'_>, &'static str>> = prepared
        .into_par_iter()
        .map(|edit| {
            let new_local = heki_effect::summarize_module_against(
                &edit.parsed.input(),
                passes.completed(),
                &env.kb,
                Some(&env.soundness_kb),
                edit.own_decls,
                index_facts.contracts.as_deref(),
                index_facts.opt_in,
            );
            let (map, is_exact) = match compare_local_facts(&edit.old_summary, &new_local) {
                LocalFactMatch::Exact => (SpanMap::default(), true),
                LocalFactMatch::SpansOnly(map) => (map, false),
                LocalFactMatch::Changed => return Err("compare_local_facts"),
            };
            let new_shown_places = Some(shown_places_digest(&new_local, &edit.parsed.source));
            let places_same = new_shown_places == edit.meta.shown_places;
            let updated_summary = if is_exact {
                let mut kept = edit.old_summary;
                kept.decl_reads = new_local.decl_reads;
                kept
            } else {
                update_edited_summary(&edit.old_summary, new_local, &map)?
            };
            let new_lines = LineIndex::from_source(&edit.parsed.source);
            Ok(MatchedEdit {
                idx: edit.idx,
                parsed: edit.parsed,
                meta: edit.meta,
                decls: edit.decls,
                reads: edit.reads,
                updated_summary,
                map,
                is_exact,
                new_shown_places,
                places_same,
                new_lines,
                new_ir_digest: edit.new_ir_digest,
                new_functions: edit.new_functions,
                new_imported: edit.new_imported,
            })
        })
        .collect();
    if decode_damaged.load(Ordering::Relaxed) {
        return FastOutcome::Fatal(DAMAGED);
    }
    let mut matched: Vec<MatchedEdit<'_>> = Vec::with_capacity(summarized.len());
    for item in summarized {
        match item {
            Ok(m) => matched.push(m),
            Err(reason) => {
                trace_fallback(reason);
                return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
            }
        }
    }

    // For multi-file edits, fold each non-identity map into the other edited files' summaries.
    if matched.len() > 1 {
        let maps: Vec<(PathBuf, String, SpanMap)> = matched
            .iter()
            .filter(|m| !m.is_exact && !m.map.is_identity())
            .map(|m| {
                (
                    m.parsed.path.clone(),
                    m.parsed.module_name.clone(),
                    m.map.clone(),
                )
            })
            .collect();
        for m in &mut matched {
            for (path, module_name, map) in &maps {
                if !remap_external_summary(&mut m.updated_summary, path, module_name, map) {
                    return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
                }
            }
        }
    }

    // Read previous Pack<Findings> so untouched files' diagnostics never need decoding.
    let folder = run.cache.folder();
    let Some(prev_pack) = read_entry(&folder, result_name)
        .and_then(|bytes| serde_json::from_slice::<Pack<Findings>>(&bytes).ok())
    else {
        return FastOutcome::Fatal(DAMAGED);
    };

    // Bail out if any contract allowance/unmatched notice names an edited Python file's line.
    let edited_rels: FxHashSet<&str> = matched.iter().map(|m| m.parsed.rel.as_str()).collect();
    if let Some(unused) = &prev_pack.result.unused_allowances
        && unused.iter().any(|u| {
            u.entry_at
                .iter()
                .chain(&u.contract_at)
                .any(|p| edited_rels.contains(p.file.as_str()))
        })
    {
        return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
    }
    if let Some(unmatched) = &prev_pack.result.unmatched_entries
        && unmatched.iter().any(|u| {
            u.written_at
                .iter()
                .chain(&u.entry_at)
                .chain(&u.contracts_at)
                .any(|p| edited_rels.contains(p.file.as_str()))
        })
    {
        return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
    }

    let edited_remaps: FxHashMap<&Path, EditedRemap<'_>> = matched
        .iter()
        .map(|m| {
            (
                m.parsed.path.as_path(),
                EditedRemap {
                    map: &m.map,
                    lines: &m.new_lines,
                    is_exact: m.is_exact,
                    places_same: m.places_same,
                },
            )
        })
        .collect();

    // Clone and remap shared reports before mutating `state`.
    let mut holder_paths: FxHashSet<PathBuf> = FxHashSet::default();
    let mut new_shared: Vec<Vec<SharedReports<'static>>> = Vec::with_capacity(state.shared.len());
    for lists in &state.shared {
        let mut new_lists = Vec::with_capacity(lists.len());
        for s in lists {
            let mut reports: Vec<Diagnostic> = match &s.reports {
                StoredDiags::Owned(v) => v.clone(),
                StoredDiags::Borrowed(v) => v.iter().copied().cloned().collect(),
            };
            let owner = s.path.as_ref();
            for d in &mut reports {
                let refs_edited = !edited_remaps.contains_key(owner)
                    && (d
                        .related
                        .iter()
                        .any(|r| edited_remaps.contains_key(r.path.as_path()))
                        || d.unresolved_sites
                            .iter()
                            .any(|u| edited_remaps.contains_key(unresolved_site_path(u)))
                        || d.contract_locations
                            .iter()
                            .any(|c| edited_remaps.contains_key(c.path.as_path())));
                if refs_edited {
                    holder_paths.insert(owner.to_path_buf());
                }
                if !remap_diagnostic(d, true, &edited_remaps) {
                    trace_fallback("remap_shared");
                    return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
                }
            }
            new_lists.push(SharedReports {
                path: Cow::Owned(owner.to_path_buf()),
                reports: StoredDiags::Owned(reports),
            });
        }
        new_shared.push(new_lists);
    }

    for (target, holders) in &state.diag_holders {
        if edited_remaps.contains_key(target.as_path()) {
            for h in holders {
                if !edited_remaps.contains_key(h.as_path()) {
                    holder_paths.insert(h.clone());
                }
            }
        }
    }

    // Remap and re-filter diagnostics for each edited file with the real inline suppression pass.
    let rules_run = RulesRun {
        selection: run.selection,
        snapshot: run.snapshot.is_some(),
        lint: &env.cfg.lint,
    };
    let mut updated_diags: BTreeMap<PathBuf, Vec<Diagnostic>> = BTreeMap::new();
    let mut updated_withheld: BTreeMap<PathBuf, Vec<Diagnostic>> = BTreeMap::new();
    let mut edited_raw: FxHashMap<usize, Vec<Diagnostic>> = FxHashMap::default();
    for m in &matched {
        let mut raw: Vec<Diagnostic> = match &m.meta.raw_diags {
            StoredDiags::Owned(v) => v.clone(),
            StoredDiags::Borrowed(v) => v.iter().copied().cloned().collect(),
        };
        for d in &mut raw {
            if !remap_diagnostic(d, false, &edited_remaps) {
                trace_fallback("remap_edited");
                return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
            }
        }
        heki_diagnostics::sort_diagnostics(&mut raw);
        let mut diags = raw.clone();
        retain_unsuppressed(&mut diags, [m.parsed], &rules_run);
        let withheld = run.selection.take_heuristic(&mut diags);
        updated_diags.insert(m.parsed.path.clone(), diags);
        updated_withheld.insert(m.parsed.path.clone(), withheld);
        edited_raw.insert(m.idx, raw);
    }

    // Remap ONLY the `meta` section of external files whose diagnostics point into edited files;
    // their `decls`, `reads`, and `summary` compressed bytes remain untouched (and keep their old
    // `FileAt::epoch`).
    let path_to_idx: FxHashMap<&Path, usize> = state
        .files
        .iter()
        .enumerate()
        .map(|(i, at)| (at.path.as_path(), i))
        .collect();
    let mut holder_bodies: FxHashMap<usize, Vec<u8>> = FxHashMap::default();
    let mut meta_decoded = matched.len();
    for holder_path in holder_paths {
        let Some(&idx) = path_to_idx.get(holder_path.as_path()) else {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        };
        let Some(sections) = split_sections(&raw_entries[idx]) else {
            return FastOutcome::Fatal(DAMAGED);
        };
        let Some(mut meta) = decode::<EntryMeta<'static>>(sections.meta) else {
            return FastOutcome::Fatal(DAMAGED);
        };
        meta_decoded += 1;
        if *meta.path != holder_path {
            return FastOutcome::Fatal(DAMAGED);
        }
        let mut raw = meta.raw_diags.into_owned();
        let mut diags = meta.diags.into_owned();
        let mut withheld = meta.withheld.into_owned();
        for d in raw.iter_mut().chain(&mut diags).chain(&mut withheld) {
            if !remap_diagnostic(d, false, &edited_remaps) {
                trace_fallback("remap_holder");
                return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
            }
        }
        heki_diagnostics::sort_diagnostics(&mut raw);
        heki_diagnostics::sort_diagnostics(&mut diags);
        heki_diagnostics::sort_diagnostics(&mut withheld);
        updated_diags.insert(holder_path.clone(), diags.clone());
        updated_withheld.insert(holder_path, withheld.clone());
        meta.raw_diags = StoredDiags::Owned(raw);
        meta.diags = StoredDiags::Owned(diags);
        meta.withheld = StoredDiags::Owned(withheld);
        let Some(new_meta_bytes) = encode(&meta) else {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        };
        let Some(repacked) = pack_sections(
            &new_meta_bytes,
            sections.decls,
            sections.reads,
            sections.summary,
        ) else {
            return FastOutcome::Fallback(Some(passes.into_stored_indexes()));
        };
        holder_bodies.insert(idx, repacked);
    }

    let extra_decls = decls_decoded.load(Ordering::Relaxed);
    let stored_indexes = passes.into_stored_indexes();
    trace_decode(
        "fast",
        state.files.len(),
        matched.len(),
        meta_decoded,
        matched.len() + extra_decls,
        matched.len(),
        matched.len(),
    );

    // Advance epoch and record deferred remaps for non-identity span shifts.
    let mut epoch = state.epoch;
    let mut pending_remaps = std::mem::take(&mut state.pending_remaps);
    for m in &matched {
        if !m.is_exact && !m.map.is_identity() {
            epoch += 1;
            pending_remaps.push(PendingRemap {
                epoch,
                path: m.parsed.path.clone(),
                module_name: m.parsed.module_name.clone(),
                map: m.map.clone(),
            });
        }
    }

    let mut found = prev_pack.result;
    found.diags = patch_diag_list(found.diags, updated_diags.clone());
    found.withheld = patch_diag_list(found.withheld, updated_withheld.clone());

    trace(|| {
        format!(
            "warm ({} analyzed again, 0 judgments over the whole index)",
            crate::progress::counted(matched.len(), "file")
        )
    });

    let writing = heki_ir::walk::phase("write");
    let mut matched_by_idx: FxHashMap<usize, MatchedEdit<'_>> =
        matched.into_iter().map(|m| (m.idx, m)).collect();
    let mut kept_files: Vec<CapturedFile<'_>> = Vec::with_capacity(state.files.len());
    let mut min_epoch = epoch;
    for (idx, at) in state.files.iter().enumerate() {
        if let Some(m) = matched_by_idx.remove(&idx) {
            let digest = digests.get(at.path.as_path()).cloned();
            let glance = Glance {
                digest: digest.clone(),
                ..at.glance.clone()
            };
            let raw = edited_raw.remove(&idx).unwrap_or_default();
            let diags = updated_diags.remove(&at.path).unwrap_or_default();
            let withheld = updated_withheld.remove(&at.path).unwrap_or_default();
            let new_entry = FileEntry {
                meta: EntryMeta {
                    path: Cow::Owned(m.updated_summary.path.clone()),
                    module_name: Cow::Owned(m.updated_summary.module_name.clone()),
                    content_hash: Cow::Owned(m.updated_summary.content_hash.clone()),
                    digest,
                    parsed: true,
                    summary_reads: Reads::Recorded,
                    patches_builtins: m.meta.patches_builtins,
                    shown_places: m.new_shown_places,
                    example_digest: m.meta.example_digest,
                    ir_digest: Some(m.new_ir_digest),
                    has_attr_hook: m.meta.has_attr_hook,
                    raw_diags: StoredDiags::Owned(raw),
                    diags: StoredDiags::Owned(diags),
                    withheld: StoredDiags::Owned(withheld),
                    functions: m.new_functions,
                    imported: m.new_imported,
                    marks: m.meta.marks,
                },
                decls: m.decls,
                reads: EntryReads {
                    decl_reads: Cow::Owned(m.updated_summary.decl_reads.clone()),
                    check_reads: m.reads.check_reads,
                },
                summary: owned_stored_summary(&m.updated_summary),
            };
            kept_files.push(CapturedFile {
                path: at.path.clone(),
                module_name: at.module_name.clone(),
                epoch,
                glance,
                entry: Kept::New(Box::new(new_entry)),
            });
        } else if let Some(body) = holder_bodies.remove(&idx) {
            min_epoch = min_epoch.min(at.epoch);
            kept_files.push(CapturedFile {
                path: at.path.clone(),
                module_name: at.module_name.clone(),
                epoch: at.epoch,
                glance: at.glance.clone(),
                entry: Kept::Raw(body),
            });
        } else {
            min_epoch = min_epoch.min(at.epoch);
            kept_files.push(CapturedFile {
                path: at.path.clone(),
                module_name: at.module_name.clone(),
                epoch: at.epoch,
                glance: at.glance.clone(),
                entry: Kept::Written(at.entry.clone()),
            });
        }
    }
    pending_remaps.retain(|r| r.epoch > min_epoch);

    let mut library = state.library.clone();
    library.extend(&library_reads(env.kb.environment.as_deref()));
    let captured = Captured {
        files: kept_files,
        state: RunState {
            files: Vec::new(),
            shared: new_shared,
            shared_marks: state.shared_marks.clone(),
            unmatched: found.unmatched_entries.as_deref().map(Cow::Borrowed),
            library: library.clone(),
            epoch,
            pending_remaps,
            decl_indexes: Some(Cow::Owned(stored_indexes)),
            diag_holders: std::mem::take(&mut state.diag_holders),
        },
    };
    let mut errors = sources.errors.clone();
    errors.extend(prev_pack.syntax_errors.iter().cloned());
    run.cache.write(
        run.key,
        &errors,
        library,
        (&found, Some(captured)),
        run.format,
    );
    drop(writing);
    sources.restore_syntax_errors(&prev_pack.syntax_errors);
    FastOutcome::Done(found)
}

fn owned_stored_summary(summary: &FileSummary) -> StoredSummary<'static> {
    let borrowed = StoredSummary::of(summary);
    StoredSummary {
        functions: Cow::Owned(borrowed.functions.into_owned()),
        local_functions: borrowed
            .local_functions
            .into_iter()
            .map(|(k, v)| {
                (
                    Cow::Owned(k.into_owned()),
                    v.map(|s| Cow::Owned(s.into_owned())),
                )
            })
            .collect(),
        call_sites: Cow::Owned(borrowed.call_sites.into_owned()),
        reference_sites: Cow::Owned(borrowed.reference_sites.into_owned()),
        flows: Cow::Owned(borrowed.flows.into_owned()),
        cache_flows: Cow::Owned(borrowed.cache_flows.into_owned()),
        external_accesses: Cow::Owned(borrowed.external_accesses.into_owned()),
        unbound_calls: Cow::Owned(borrowed.unbound_calls.into_owned()),
        opt_in_tables: borrowed.opt_in_tables.map(|t| Cow::Owned(t.into_owned())),
    }
}

/// The findings of `heki check` over `sources` from the analysis the run of `run.key`'s settings
/// kept, with what changed since analyzed again, and the cache written for the next run.
/// `Err` with the reason when the run analyzes the whole project instead; `sources` is then
/// as it was.
pub(crate) fn warm(run: &WarmRun<'_>, sources: &mut ProjectSources) -> Result<Findings, String> {
    let reading = heki_ir::walk::phase("read kept");
    let (result_name, mut state) = run.cache.read_state(run.key)?;
    let texts: FxHashMap<&Path, &str> = (sources.files.iter())
        .map(|f| (f.path.as_path(), f.source.as_str()))
        .collect();
    let digests: FxHashMap<&Path, String> = (run.key.file_digests.iter())
        .map(|(path, digest)| (path.as_path(), digest.to_hex().to_string()))
        .collect();
    let unread_now: FxHashSet<&Path> = sources.unread.iter().map(|m| m.path.as_path()).collect();
    let limit = refresh_limit(state.files.len());

    let listed: FxHashSet<&Path> = state.files.iter().map(|at| at.path.as_path()).collect();
    let new_files: Vec<PathBuf> = (digests.keys().chain(&unread_now))
        .filter(|path| !listed.contains(**path))
        .map(|p| p.to_path_buf())
        .collect();
    let mut changed_indices: Vec<usize> = Vec::new();
    let mut gone_or_unreadable: Vec<usize> = Vec::new();
    for (idx, at) in state.files.iter().enumerate() {
        let path = at.path.as_path();
        if !unchanged(path, at.glance.digest.as_deref(), &digests, &unread_now) {
            if texts.contains_key(path) {
                changed_indices.push(idx);
            } else {
                gone_or_unreadable.push(idx);
            }
        }
    }
    let min_reach = new_files.len()
        + changed_indices.len()
        + gone_or_unreadable
            .iter()
            .map(|&idx| 1 + state.files[idx].glance.readers as usize)
            .sum::<usize>();
    if limit.is_some_and(|l| min_reach > l.files) {
        return Err("the change reaches too many files".into());
    }

    // Overlap loading library catalogs, reading/verifying kept entry files, and parsing each
    // changed file once (parsing does not depend on library catalogs).
    let (env_res, (raw_entries_opt, parsed_changed)) = rayon::join(
        || sources.env_with_catalogs(),
        || {
            rayon::join(
                || run.cache.read_raw_entries(&state.files),
                || {
                    let base_env = &sources.env;
                    changed_indices
                        .par_iter()
                        .map(|&idx| {
                            let path = state.files[idx].path.as_path();
                            let text = texts[path];
                            let parsed = parse_source(
                                path,
                                &base_env.root,
                                text.to_owned(),
                                &base_env.layout,
                                base_env.runtime,
                                &base_env.cfg.test_files,
                            );
                            (idx, parsed)
                        })
                        .collect::<FxHashMap<usize, Result<ParsedFile, FileError>>>()
                },
            )
        },
    );
    let env = env_res.map_err(|_| "the library types did not load")?;

    let mut any_structural_changed = false;
    if let Some(limit) = limit {
        let structural_flags: Vec<(bool, usize)> = changed_indices
            .par_iter()
            .map(|&idx| {
                let at = &state.files[idx];
                let reached = 1 + at.glance.readers as usize;
                let now = parsed_changed[&idx].as_ref().ok().map(|parsed| {
                    let decls = heki_effect::resolver::module_structure(&parsed.input(), &env.kb);
                    structure_digest(&decls)
                });
                if now == Some(at.glance.structure) {
                    (false, 1)
                } else {
                    (true, reached)
                }
            })
            .collect();
        any_structural_changed = structural_flags.iter().any(|(changed, _)| *changed);
        let changed_reach: usize = structural_flags.iter().map(|(_, r)| *r).sum();
        let gone_reach: usize = gone_or_unreadable
            .iter()
            .map(|&idx| 1 + state.files[idx].glance.readers as usize)
            .sum();
        if new_files.len() + changed_reach + gone_reach > limit.files {
            return Err("the change reaches too many files".into());
        }
    }

    let raw_entries = Arc::new(raw_entries_opt.ok_or(DAMAGED)?);

    // Attempt the minimal-decode fact-preserving fast path before decoding untouched summaries.
    if new_files.is_empty()
        && gone_or_unreadable.is_empty()
        && !changed_indices.is_empty()
        && !any_structural_changed
    {
        let mut owned_sources_env_ok = true;
        if state.files.is_empty() {
            owned_sources_env_ok = false;
        }
        if owned_sources_env_ok {
            drop(reading);
            let fast_phase = heki_ir::walk::phase("fast warm");
            match try_fast_warm(
                run,
                sources,
                &env,
                &result_name,
                &mut state,
                &raw_entries,
                &changed_indices,
                &parsed_changed,
                &digests,
                limit,
            ) {
                FastOutcome::Done(found) => {
                    drop(fast_phase);
                    return Ok(found);
                }
                FastOutcome::TooWide => {
                    return Err("the change reaches too many files".into());
                }
                FastOutcome::Fatal(reason) => {
                    return Err(reason.into());
                }
                FastOutcome::Fallback(indexes) => {
                    state.decl_indexes = indexes.map(Cow::Owned);
                }
            }
            drop(fast_phase);
        }
    } else {
        drop(reading);
    }

    // Re-borrow `texts` is already valid because `try_fast_warm` only mutates `sources` on `Done`.
    let texts: FxHashMap<&Path, &str> = (sources.files.iter())
        .map(|f| (f.path.as_path(), f.source.as_str()))
        .collect();
    let unread_now: FxHashSet<&Path> = sources.unread.iter().map(|m| m.path.as_path()).collect();

    let decoding = heki_ir::walk::phase("decode kept");
    let flush_remaps = state.pending_remaps.len() >= MAX_PENDING_REMAPS;
    let RunState {
        files: file_ats,
        shared,
        shared_marks,
        unmatched,
        library,
        epoch,
        mut pending_remaps,
        decl_indexes,
        diag_holders: _,
    } = state;
    let n_files = file_ats.len();
    trace_decode("full", n_files, n_files, n_files, n_files, n_files, n_files);

    let mut queued: Vec<PathBuf> =
        Vec::with_capacity(changed_indices.len() + gone_or_unreadable.len() + new_files.len());
    for &idx in changed_indices.iter().chain(&gone_or_unreadable) {
        queued.push(file_ats[idx].path.clone());
    }
    queued.extend(new_files);
    let queued_set: FxHashSet<PathBuf> = queued.iter().cloned().collect();

    // Decode largest entries first so the tail entry never starts last on a worker thread.
    let mut order: Vec<usize> = (0..n_files).collect();
    order.sort_unstable_by_key(|&i| std::cmp::Reverse(raw_entries[i].len()));

    struct DecodedFile {
        idx: usize,
        path: PathBuf,
        module_name: String,
        pass1: Option<Arc<ModuleDecls>>,
        restored: RestoredFile,
        stored_check: Option<(Vec<Diagnostic>, Vec<Diagnostic>, Vec<Diagnostic>)>,
        before: Before,
    }

    let remap_failed = AtomicBool::new(false);
    let decoded: Option<Vec<DecodedFile>> = order
        .into_par_iter()
        .map(|idx| {
            let at = &file_ats[idx];
            let entry = decode_file_entry(&raw_entries[idx])?;
            if *entry.meta.path != *at.path {
                return None;
            }
            let FileEntry {
                meta,
                decls,
                reads,
                summary,
            } = entry;
            let mut summary = summary.into_summary(
                meta.path.into_owned(),
                meta.module_name.into_owned(),
                meta.content_hash.into_owned(),
                decls.decls.into_owned(),
                reads.decl_reads.into_owned(),
            );
            if !apply_pending_remaps(&mut summary, at.epoch, &pending_remaps) {
                remap_failed.store(true, Ordering::Relaxed);
                return None;
            }
            let path = summary.path.clone();
            let module_name = summary.module_name.clone();
            let pass1 = decls.pass1.map(|d| Arc::new(d.into_owned()));
            let unchanged = !queued_set.contains(&path)
                && unchanged(
                    path.as_path(),
                    meta.digest.as_deref(),
                    &digests,
                    &unread_now,
                );
            let (check, stored_check) = if meta.parsed {
                let (diags, withheld, raw_diags) = (
                    meta.diags.into_owned(),
                    meta.withheld.into_owned(),
                    meta.raw_diags.into_owned(),
                );
                let kept = (diags.clone(), withheld.clone(), raw_diags);
                let restored_check = RestoredCheck {
                    diags,
                    withheld,
                    reads: reads.check_reads.map(Cow::into_owned),
                };
                (Some(restored_check), Some(kept))
            } else {
                (None, None)
            };
            let source_text = (meta.parsed && unchanged)
                .then(|| texts.get(path.as_path()).copied())
                .flatten();
            // Avoid cloning all untouched source strings when `shown_places` is already cached.
            let (text, text_digest) = match (source_text, meta.shown_places) {
                (Some(t), Some(_)) => (None, Some(text_digest_of(t))),
                (Some(t), None) => (Some(t.to_owned()), Some(text_digest_of(t))),
                (None, _) => (None, None),
            };
            let restored = RestoredFile {
                text,
                text_digest,
                summary,
                summary_reads: meta.summary_reads == Reads::Recorded,
                patches_builtins: meta.patches_builtins,
                shown_places: meta.shown_places,
                example_digest: meta.example_digest,
                check,
            };
            let before = Before {
                idx,
                glance: at.glance.clone(),
                name: at.entry.clone(),
                epoch: at.epoch,
                ir_digest: meta.ir_digest,
                functions: meta.functions,
                imported: meta.imported,
                marks: meta.marks,
            };
            Some(DecodedFile {
                idx,
                path,
                module_name,
                pass1,
                restored,
                stored_check,
                before,
            })
        })
        .collect();
    let mut decoded = match decoded {
        Some(v) => v,
        None if remap_failed.load(Ordering::Relaxed) => {
            return Err("the kept spans could not be remapped".into());
        }
        None => return Err(DAMAGED.into()),
    };
    decoded.sort_unstable_by_key(|d| d.idx);

    let mut pass1: FxHashMap<String, Arc<ModuleDecls>> = FxHashMap::default();
    let mut before: FxHashMap<PathBuf, Before> = FxHashMap::default();
    type StoredDiagsTriple = (Vec<Diagnostic>, Vec<Diagnostic>, Vec<Diagnostic>);
    let mut stored_checks: BTreeMap<PathBuf, StoredDiagsTriple> = BTreeMap::new();
    let mut files = Vec::with_capacity(decoded.len());
    for item in decoded {
        if let Some(d) = item.pass1 {
            pass1.insert(item.module_name, d);
        }
        if let Some(check) = item.stored_check {
            stored_checks.insert(item.path.clone(), check);
        }
        files.push(item.restored);
        before.insert(item.path, item.before);
    }
    let shared = (shared.into_iter())
        .map(|lists| {
            (lists.into_iter())
                .map(|s: SharedReports<'_>| (s.path.into_owned(), s.reports.into_owned()))
                .collect()
        })
        .collect();
    drop(decoding);

    let restoring = heki_ir::walk::phase("restore");
    let uses = AllowanceUses::of(&env.cfg, run.selection).map(AllowanceUses::attributed);
    let text_of = |path: &Path| texts.get(path).map(|t| (*t).to_owned());
    let run_texts = RunTexts::new(&text_of);
    let restored = Restored {
        files,
        pass1,
        shared,
        decl_indexes: decl_indexes.map(Cow::into_owned),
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
    if let Some(limit) = limit {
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
    let mut checks: BTreeMap<PathBuf, FileCheck> = BTreeMap::new();
    for (path, (diags, withheld, raw_diags)) in stored_checks {
        let was = &before[&path];
        checks.insert(
            path,
            FileCheck {
                diags,
                withheld,
                raw_diags,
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
                raw_diags: outcome.raw_diags,
                functions: unit.functions,
                imported: unit.imported,
            };
            checks.insert(path, check);
        }
    }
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
        let parsed = parse_source(
            &f.path,
            &env.root,
            f.source.clone(),
            &env.layout,
            env.runtime,
            &env.cfg.test_files,
        );
        syntax_errors.push(parsed.err().ok_or("a file that parses has no check")?);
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
    let mut raw_by_path: FxHashMap<PathBuf, Vec<Diagnostic>> = FxHashMap::default();
    let mut units = FxHashMap::default();
    for (path, check) in checks {
        diags.extend(check.diags);
        withheld.extend(check.withheld);
        raw_by_path.insert(path.clone(), check.raw_diags);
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
    let summaries_changed: FxHashSet<PathBuf> = ws.summaries_changed(&marks).into_iter().collect();
    let mut full_rewrite: FxHashSet<PathBuf> = summaries_changed.clone();
    full_rewrite.extend(queued_set.iter().cloned());
    if flush_remaps {
        for (path, was) in &before {
            if was.epoch < epoch {
                full_rewrite.insert(path.clone());
            }
        }
    }
    let modules: FxHashSet<&str> = (summaries_changed.iter().chain(&queued_set))
        .filter_map(|path| ws.summary(path))
        .map(|s| s.module_name.as_str())
        .collect();
    for s in ws.index().files.values() {
        if modules.contains(s.module_name.as_str()) {
            full_rewrite.insert(s.path.clone());
        }
    }
    let mut rewrite: FxHashSet<PathBuf> = analyzed.iter().cloned().collect();
    rewrite.extend(full_rewrite.iter().cloned());

    // Recompute `ir_digest` only for parsed rewritten files whose text changed (or had none).
    let parsed_by_path: FxHashMap<&Path, &ParsedFile> = parsed_changed
        .values()
        .filter_map(|r| r.as_ref().ok())
        .map(|p| (p.path.as_path(), p))
        .collect();
    let need_ir: Vec<&PathBuf> = rewrite
        .iter()
        .filter(|p| {
            units.contains_key(*p)
                && (before.get(*p).and_then(|b| b.ir_digest).is_none() || queued_set.contains(*p))
        })
        .collect();
    let new_ir_digests: FxHashMap<&Path, Option<[u8; 32]>> = need_ir
        .par_iter()
        .map(|path| {
            let digest = if let Some(parsed) = parsed_by_path.get(path.as_path()) {
                file_ir_digest(parsed)
            } else {
                texts.get(path.as_path()).and_then(|text| {
                    parse_source(
                        path,
                        &env.root,
                        (*text).to_owned(),
                        &env.layout,
                        env.runtime,
                        &env.cfg.test_files,
                    )
                    .ok()
                    .and_then(|p| file_ir_digest(&p))
                })
            };
            (path.as_path(), digest)
        })
        .collect();

    let hook_paths: FxHashSet<PathBuf> = heki_rules::attr_hook_notes(ws.index())
        .into_iter()
        .map(|n| n.path)
        .collect();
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
    let readers = readers_of(ws.index());
    let mut min_epoch = epoch;
    for path in paths {
        let was = before.get(path);
        let summary = ws.summary(path).expect("an indexed file has a summary");
        let readers = readers
            .get(summary.module_name.as_str())
            .copied()
            .unwrap_or(0);
        let (file_epoch, glance, entry) = match was {
            Some(was) if !rewrite.contains(path) => {
                min_epoch = min_epoch.min(was.epoch);
                let glance = Glance {
                    readers,
                    ..was.glance.clone()
                };
                (was.epoch, glance, Kept::Written(was.name.clone()))
            }
            _ => {
                let digest = digests.get(path.as_path()).cloned();
                let glance = Glance {
                    digest: digest.clone(),
                    structure: (ws.structure(&summary.module_name)).map_or(0, structure_digest),
                    readers,
                };
                let (diags, withheld) = by_file.remove(path.as_path()).unwrap_or_default();
                let raw_diags = raw_by_path
                    .get(path)
                    .map(|v| v.iter().collect())
                    .unwrap_or_default();
                let unit = units.get(path);
                let marks = if analyzed.contains(path) {
                    (marked.as_ref())
                        .and_then(|m| m.files.get(path).cloned())
                        .unwrap_or_default()
                } else {
                    was.map(|b| b.marks.clone()).unwrap_or_default()
                };
                let ir_digest = if unit.is_some() {
                    new_ir_digests
                        .get(path.as_path())
                        .copied()
                        .unwrap_or_else(|| was.and_then(|b| b.ir_digest))
                } else {
                    None
                };
                let meta = EntryMeta {
                    path: Cow::Borrowed(summary.path.as_path()),
                    module_name: Cow::Borrowed(summary.module_name.as_str()),
                    content_hash: Cow::Borrowed(summary.content_hash.as_str()),
                    digest,
                    parsed: unit.is_some(),
                    summary_reads: Reads::of(ws.summary_reads_known(path)),
                    patches_builtins: ws.patches_builtins(path),
                    shown_places: ws.shown_places(path),
                    example_digest: ws.example_digest(path),
                    ir_digest,
                    has_attr_hook: hook_paths.contains(path.as_path()),
                    raw_diags: StoredDiags::Borrowed(raw_diags),
                    diags: StoredDiags::Borrowed(diags),
                    withheld: StoredDiags::Borrowed(withheld),
                    functions: unit.map_or(0, |u| u.0),
                    imported: unit.map(|u| u.1.clone()).unwrap_or_default(),
                    marks,
                };
                let reads = EntryReads {
                    decl_reads: Cow::Borrowed(&summary.decl_reads),
                    check_reads: ws.check_reads(path).map(Cow::Owned),
                };
                // A file that was only re-checked (its source, declarations, and summary did not
                // change) reuses its compressed `decls` and `summary` sections verbatim, keeping
                // its existing `epoch` for any deferred span remaps.
                if let Some(was) = was
                    && !full_rewrite.contains(path)
                    && let Some(sections) = split_sections(&raw_entries[was.idx])
                    && let (Some(meta_bytes), Some(reads_bytes)) = (encode(&meta), encode(&reads))
                    && let Some(repacked) =
                        pack_sections(&meta_bytes, sections.decls, &reads_bytes, sections.summary)
                {
                    min_epoch = min_epoch.min(was.epoch);
                    (was.epoch, glance, Kept::Raw(repacked))
                } else {
                    let entry = Kept::New(Box::new(FileEntry {
                        meta,
                        decls: EntryDecls {
                            decls: Cow::Borrowed(&*summary.decls),
                            pass1: (pass1.get(summary.module_name.as_str()))
                                .map(|d| Cow::Borrowed(&**d)),
                        },
                        reads,
                        summary: StoredSummary::of(summary),
                    }));
                    (epoch, glance, entry)
                }
            }
        };
        kept_files.push(CapturedFile {
            path: path.clone(),
            module_name: summary.module_name.clone(),
            epoch: file_epoch,
            glance,
            entry,
        });
    }
    pending_remaps.retain(|r| r.epoch > min_epoch);

    let mut library = library;
    library.extend(&library_reads(env.kb.environment.as_deref()));
    let captured = ws.shared_reports().map(|reports| {
        let shared_iter = reports
            .iter()
            .flat_map(|lists| lists.iter().flat_map(|(_, r)| r.iter()));
        let raw_iter = raw_by_path.values().flat_map(|v| v.iter());
        let diag_holders = diag_holders_of(raw_iter.chain(shared_iter));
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
                shared_marks,
                unmatched: found.unmatched_entries.as_deref().map(Cow::Borrowed),
                library: library.clone(),
                epoch,
                pending_remaps,
                decl_indexes: Some(Cow::Owned(ws.decl_indexes())),
                diag_holders,
            },
        }
    });
    let mut errors = sources.errors.clone();
    errors.extend(syntax_errors.iter().cloned());
    run.cache
        .write(run.key, &errors, library, (&found, captured), run.format);
    drop(writing);
    sources.restore_syntax_errors(&syntax_errors);
    // The process ends after the report: freeing the workspace one allocation at a time would
    // only cost time, as the cold run's analysis.
    std::mem::forget(ws);
    Ok(found)
}
