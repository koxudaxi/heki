//! Files put in the index together, with the facts of the functions they change propagated once
//! however many files changed ([`ProjectIndex::update_files`]).

use crate::index_reads::changed_code;
use crate::{
    DeclKeys, EffectSummary, FileSummary, FuncKey, KeyKind, ProjectIndex, SmallSet, callgraph,
    capacity, fresh, module_precedence, positions,
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The final summaries of a file's functions ([`FileSummary::functions`]).
type FinalSummaries = FxHashMap<FuncKey, Arc<EffectSummary>>;

/// The final summaries of `old`'s functions with the places of the file moved as `relocation`
/// says, and the functions whose places callers copy moved among them
/// ([`EffectSummary::same_for_callers`]); `None` when one holds an offset of the file that
/// `relocation` does not.
fn moved_final_facts(
    old: &FileSummary,
    relocation: &positions::Relocation,
) -> Option<(FinalSummaries, SmallSet<FuncKey>)> {
    let path = &old.path;
    let mut functions = FxHashMap::default();
    let mut moved = SmallSet::new();
    for (func, held) in &old.functions {
        let summary = match positions::relocated(&**held, path, path, relocation)? {
            Some(summary) => {
                if !held.same_for_callers(&summary) {
                    moved.insert(func.clone());
                }
                Arc::new(summary)
            }
            None => Arc::clone(held),
        };
        functions.insert(func.clone(), summary);
    }
    Some((functions, moved))
}

/// Early Cutoff also compares what class families read before propagation. The join over
/// all overrides may stay the same when the reads on one subclass change.
#[derive(Clone)]
struct FinalFacts {
    path: PathBuf,
    summary: Arc<EffectSummary>,
    local: Arc<EffectSummary>,
    fresh_return: Option<fresh::FreshReturn>,
}

impl FinalFacts {
    /// What callers read of `file`'s `func` after propagation.
    fn of(file: &FileSummary, func: &FuncKey) -> Option<Self> {
        let tables = file.opt_in_tables.as_ref();
        Some(Self {
            path: file.path.clone(),
            summary: Arc::clone(file.functions.get(func)?),
            local: Arc::clone(file.local_functions.get(func)?),
            fresh_return: tables
                .and_then(|t| t.fresh_returns.resolved.get(func))
                .cloned(),
        })
    }

    /// Equality of the facts and of the file holding them, wherever they are in it
    /// ([`EffectSummary::same_facts`]).
    fn same_facts(&self, other: &Self) -> bool {
        self.same_facts_for_checks(other) && self.summary.same_facts(&other.summary)
    }

    /// [`Self::same_facts`] of what the check of a file reads
    /// ([`EffectSummary::same_facts_for_callers`]).
    fn same_facts_for_checks(&self, other: &Self) -> bool {
        self.path == other.path
            && self.same_facts_for_callers(other)
            && self.local.reads_self_attrs == other.local.reads_self_attrs
            && self.local.item_read_self_attrs == other.local.item_read_self_attrs
    }

    /// [`Self::same_facts`] of what callers read ([`EffectSummary::same_facts_for_callers`]).
    fn same_facts_for_callers(&self, other: &Self) -> bool {
        self.summary.same_facts_for_callers(&other.summary)
            && self.fresh_return == other.fresh_return
    }
}

/// Result of an update of the index (Early Cutoff indicator for `heki_lsp`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IncrementalUpdate {
    /// True if any function's `EffectSummary` changed and callers need re-evaluation.
    pub summary_changed: bool,
    /// Functions (transitive callers) that depend on changed summaries.
    pub affected_callers: Vec<FuncKey>,
    /// The functions of the files (and of call cycles through them) whose facts changed or that
    /// disappeared, and the callers whose facts changed with them, sorted.
    pub changed: Vec<FuncKey>,
    /// What of the functions a check may have read changed ([`crate::ProjectDecls::record_check`]):
    /// the code and the callers of the functions of the files, and the final facts of those of
    /// `changed` whose facts for a check changed.
    pub functions: DeclKeys,
    /// The import facts of a file changed, wherever its sites are written
    /// ([`crate::imports::ModuleImports::same_facts`]), or it appeared or disappeared with some:
    /// the import graph changed.
    pub imports_changed: bool,
    /// The files whose summaries differ from the held ones. A file whose facts are the held ones
    /// but for where they are in its text comes with where each of their offsets went: the places
    /// other files' summaries copied from it moved with them.
    pub files: Vec<(PathBuf, Option<positions::Relocation>)>,
}

/// How the new local summary of a file differs from the held one.
enum Replaced {
    /// In what it read of the declarations at most, which is no fact of the file.
    Same(FileSummary),
    /// Otherwise, with where the offsets of its facts went when they only moved.
    Differs(FileSummary, Option<positions::Relocation>),
    Gone(PathBuf),
}

/// A file whose facts are propagated again.
struct Edited {
    path: PathBuf,
    /// The summary the index held, once it is taken out.
    old: Option<FileSummary>,
    /// The new one until the index has it, `None` for a file that is gone.
    new: Option<FileSummary>,
    relocation: Option<positions::Relocation>,
    /// The file itself did not change ([`ProjectIndex::beside`]).
    beside: bool,
}

impl Edited {
    fn new(
        path: PathBuf,
        new: Option<FileSummary>,
        relocation: Option<positions::Relocation>,
    ) -> Self {
        Self {
            path,
            old: None,
            new,
            relocation,
            beside: false,
        }
    }

    fn imports_changed(&self) -> bool {
        let [old, new] = [&self.old, &self.new].map(|f| f.as_ref().and_then(FileSummary::imports));
        match (old, new) {
            (Some(old), Some(new)) => !old.same_facts(new),
            (old, new) => old.is_some() != new.is_some(),
        }
    }
}

impl FileSummary {
    /// The opt-in tables as propagation starts from them.
    fn local_tables(&self) -> Option<crate::OptInTables> {
        let mut tables = self.opt_in_tables.as_deref().cloned()?;
        tables.fresh_returns.resolved.clear();
        Some(tables)
    }

    /// Whether propagation starts from the same facts for `other`, made of the same text. What
    /// the summaries read of the declarations is left out: it says which changes of them make
    /// the file summarize again.
    fn same_local(&self, other: &Self) -> bool {
        let FileSummary {
            path,
            module_name,
            content_hash,
            functions: _,
            local_functions,
            call_sites,
            reference_sites,
            decls,
            decl_reads: _,
            flows,
            cache_flows,
            external_accesses,
            named_capacities,
            opt_in_tables: _,
        } = self;
        *path == other.path
            && *module_name == other.module_name
            && *content_hash == other.content_hash
            && *local_functions == other.local_functions
            && *call_sites == other.call_sites
            && *reference_sites == other.reference_sites
            && *decls == other.decls
            && *flows == other.flows
            && *cache_flows == other.cache_flows
            && *external_accesses == other.external_accesses
            && *named_capacities == other.named_capacities
            && self.local_tables() == other.local_tables()
    }

    /// The final facts as the local ones, where propagation starts.
    pub(crate) fn reset_final_facts(&mut self) {
        self.functions = self.local_functions.clone();
        if let Some(tables) = &mut self.opt_in_tables {
            tables.fresh_returns.resolved = tables.fresh_returns.local.clone();
        }
    }

    /// Where the offsets this file's local facts keep in its text went, from the same facts of
    /// `old`, when the two are equal but for them ([`positions::relocation`]), the declaration
    /// keys the summaries recorded as read left out ([`ProjectIndex::update_files`]). They are
    /// compared one call site and one function's facts at a time: a module whose call sites
    /// share what they hold would write far more tokens at once than it holds.
    pub(crate) fn relocation_from(&self, old: &Self) -> Option<positions::Relocation> {
        let FileSummary {
            path,
            module_name,
            content_hash: _,
            functions: _,
            local_functions,
            call_sites,
            reference_sites,
            decls,
            decl_reads: _,
            flows,
            cache_flows,
            external_accesses,
            named_capacities,
            opt_in_tables: _,
        } = self;
        let mut relocating = positions::Relocating::new(path);
        relocating.part(&(&old.path, &old.module_name), &(path, module_name))?;
        relocating.entries(&old.local_functions, local_functions)?;
        relocating.items(&old.call_sites, call_sites)?;
        relocating.items(&old.reference_sites, reference_sites)?;
        relocating.part(&old.decls, decls)?;
        relocating.entries(&old.flows, flows)?;
        relocating.entries(&old.cache_flows, cache_flows)?;
        relocating.entries(&old.external_accesses, external_accesses)?;
        relocating.part(&old.named_capacities, named_capacities)?;
        relocating.part(&old.local_tables(), &self.local_tables())?;
        relocating.finish()
    }
}

impl ProjectIndex {
    fn final_facts(&self, func: &FuncKey) -> Option<FinalFacts> {
        FinalFacts::of(self.files.get(self.func_files.get(func)?)?, func)
    }

    /// [`Self::update_files`] of one file.
    pub fn update_file(&mut self, new_file: FileSummary) -> IncrementalUpdate {
        self.update_files(vec![(new_file.path.clone(), Some(new_file))])
    }

    /// Drop a deleted file: its functions disappear and their callers are re-propagated (an
    /// unknown path changes nothing).
    pub fn remove_file(&mut self, path: &Path) -> IncrementalUpdate {
        self.update_files(vec![(path.to_path_buf(), None)])
    }

    /// Put the new local summaries of `files`, each path named once, in the index and propagate
    /// again what they change: `None` drops the file. A file whose facts are the held ones, or
    /// only moved with its text, is no reason to propagate anything (Early Cutoff): the callers
    /// that copied moved places take them where they went.
    ///
    /// The functions of all changed files are propagated together with those on the calls between
    /// them ([`callgraph::scc_closure`]), callees first, so a function of one file that calls
    /// into another reads its new facts, whatever the order of `files`. Then the callers of what
    /// changed follow once.
    pub fn update_files(
        &mut self,
        files: Vec<(PathBuf, Option<FileSummary>)>,
    ) -> IncrementalUpdate {
        let mut out = IncrementalUpdate::default();
        let mut edited = Vec::new();
        for replaced in self.compared(files) {
            match replaced {
                Replaced::Same(new_file) => {
                    if let Some(held) = self.files.get_mut(&new_file.path) {
                        held.decl_reads = new_file.decl_reads;
                    }
                }
                Replaced::Differs(mut new_file, relocation) => {
                    let path = new_file.path.clone();
                    let moved = (relocation.as_ref())
                        .and_then(|relocation| self.move_facts(&mut new_file, relocation));
                    if moved.is_some() {
                        // The call edges are the held ones: the links stay.
                        self.files.insert(path.clone(), new_file);
                        out.files.push((path, relocation));
                    } else {
                        edited.push(Edited::new(path, Some(new_file), relocation));
                    }
                }
                Replaced::Gone(path) => edited.push(Edited::new(path, None, None)),
            }
        }
        if !edited.is_empty() {
            edited.extend(self.beside(&edited));
            self.replace(edited, &mut out);
        }
        out
    }

    /// The other files that define a module of the `edited` ones (a `.pyi` stub next to its
    /// `.py` implementation). They are put in place again with their own facts: a full build
    /// gives the propagated facts to the file of the highest rank and leaves the others their
    /// local ones ([`module_precedence`]), and which one that is may change with the `edited`.
    fn beside(&self, edited: &[Edited]) -> Vec<Edited> {
        let paths: FxHashSet<&Path> = edited.iter().map(|e| e.path.as_path()).collect();
        let modules: FxHashSet<&str> = (edited.iter())
            .flat_map(|e| [self.files.get(&e.path), e.new.as_ref()])
            .flatten()
            .map(|file| file.module_name.as_str())
            .collect();
        (self.files.values())
            .filter(|f| modules.contains(f.module_name.as_str()))
            .filter(|f| !paths.contains(f.path.as_path()))
            .map(|held| {
                let mut file = held.clone();
                file.reset_final_facts();
                Edited {
                    beside: true,
                    ..Edited::new(held.path.clone(), Some(file), held.relocation_from(held))
                }
            })
            .collect()
    }

    /// Each of `files` against what the index holds, side by side.
    fn compared(&self, files: Vec<(PathBuf, Option<FileSummary>)>) -> Vec<Replaced> {
        (files.into_par_iter())
            .filter_map(|(path, new_file)| {
                let held = self.files.get(&path);
                let Some(mut new_file) = new_file else {
                    return held.is_some().then_some(Replaced::Gone(path));
                };
                if held.is_some_and(|held| new_file.same_local(held)) {
                    return Some(Replaced::Same(new_file));
                }
                let relocation = held.and_then(|held| new_file.relocation_from(held));
                new_file.reset_final_facts();
                Some(Replaced::Differs(new_file, relocation))
            })
            .collect()
    }

    /// Give `new_file`, whose local facts are the held ones but for where they are in its text,
    /// its final facts without propagating anything: those a full build derives are the held ones
    /// moved the same way, the file's own and the places of the file its callers copied. `None`,
    /// with nothing moved, when that cannot be told. The capacities of queues are computed again
    /// only with the functions they reach.
    fn move_facts(
        &mut self,
        new_file: &mut FileSummary,
        relocation: &positions::Relocation,
    ) -> Option<()> {
        let held = self.files.get(&new_file.path)?;
        (!self.param_capacities.touched_by([held, &*new_file])).then_some(())?;
        let (functions, moved) = moved_final_facts(held, relocation)?;
        let fresh = (held.opt_in_tables.as_ref()).map(|held| held.fresh_returns.resolved.clone());
        let path = new_file.path.as_path();
        let callers: Vec<FuncKey> = (self.callers_closure(&moved, &FxHashSet::default()))
            .into_iter()
            .filter(|k| self.func_files.get(k).is_none_or(|p| p.as_path() != path))
            .collect();
        self.relocate_callers(path, relocation, &callers, &FxHashSet::default())?;
        new_file.functions = functions;
        if let (Some(tables), Some(fresh)) = (&mut new_file.opt_in_tables, fresh) {
            tables.fresh_returns.resolved = fresh;
        }
        Some(())
    }

    /// Put the `edited` files in the place of the held ones, and propagate the functions of both
    /// and what calls them; notes in `out` what that changes.
    fn replace(&mut self, mut edited: Vec<Edited>, out: &mut IncrementalUpdate) {
        let mut previous: FxHashMap<FuncKey, FinalFacts> = FxHashMap::default();
        for edited in &mut edited {
            edited.old = self.files.remove(&edited.path);
            let functions =
                (edited.old.iter()).flat_map(|old| old.functions.keys().map(move |k| (old, k)));
            let owned = functions.filter(|(_, k)| self.func_files.get(*k) == Some(&edited.path));
            previous
                .extend(owned.filter_map(|(old, k)| Some((k.clone(), FinalFacts::of(old, k)?))));
        }
        let owned_before: FxHashSet<FuncKey> = previous.keys().cloned().collect();
        for old in edited.iter().filter_map(|edited| edited.old.as_ref()) {
            self.remove_file_links(old);
        }
        for new_file in edited.iter_mut().filter_map(|edited| edited.new.as_mut()) {
            // What the callers decided before the edit: the recomputation below reports a
            // function only when its flag differs from that.
            for (func, s) in &mut new_file.functions {
                if (previous.get(func)).is_some_and(|old| old.summary.sync_driven_only) {
                    Arc::make_mut(s).sync_driven_only = true;
                }
            }
            self.add_file_links(new_file);
        }
        let new_files = || edited.iter().filter_map(|edited| edited.new.as_ref());
        let own: FxHashSet<FuncKey> = new_files()
            .flat_map(|file| file.local_functions.keys().map(move |k| (k, &file.path)))
            .filter(|(k, path)| self.func_files.get(*k) == Some(*path))
            .map(|(k, _)| k.clone())
            .collect();
        // `sync_driven_only` can only change for the files' functions and the callees of their
        // old and new call sites.
        let mut sync_candidates: FxHashSet<FuncKey> = own.clone();
        for file in edited
            .iter()
            .filter_map(|e| e.old.as_ref())
            .chain(new_files())
        {
            sync_candidates.extend(file.local_functions.keys().cloned());
            sync_candidates.extend(file.call_edges().map(|(_, callee, _)| callee.clone()));
        }
        out.imports_changed = edited.iter().any(Edited::imports_changed);
        for edited in &mut edited {
            (self.files).extend(edited.new.take().map(|new| (edited.path.clone(), new)));
        }
        let replaced: Vec<(&Path, Option<&FileSummary>)> = (edited.iter())
            .map(|edited| (edited.path.as_path(), edited.old.as_ref()))
            .collect();
        let waiting = capacity::recapacitate(self, &replaced);
        // Region 0: own functions, queue-capacity/escape-boundary seeds, and every function
        // sharing a (cross-file) SCC with them, so cycles cannot keep stale effects alive.
        let mut seeds: FxHashSet<FuncKey> = own.iter().chain(&waiting).cloned().collect();
        for (path, old) in replaced {
            seeds.extend(callgraph::write_sites::escaping_changed_callers(
                self, old, path,
            ));
        }
        let mut region = callgraph::scc_closure(self, &seeds);
        for func in &region {
            if !own.contains(func)
                && let Some(facts) = self.final_facts(func)
            {
                previous.insert(func.clone(), facts);
            }
        }
        callgraph::reset_to_local(self, &region);
        callgraph::propagate(self, &region);
        let sync_changed = callgraph::recompute_sync_driven(self, &sync_candidates);

        let mut changed: SmallSet<FuncKey> = SmallSet::new();
        // Same facts, but positions callers copy (call chains, write sites) moved.
        let mut moved: SmallSet<FuncKey> = SmallSet::new();
        // Registration facts and local reads used by class families can change while
        // every fact a caller propagates stays the same.
        let mut own_only: SmallSet<FuncKey> = SmallSet::new();
        // Of those, the ones whose change only the join over the whole index reads.
        let mut for_no_check: SmallSet<FuncKey> = SmallSet::new();
        for func in &region {
            match (previous.get(func), self.final_facts(func)) {
                (Some(old), Some(new)) if old.same_facts_for_callers(&new) => {
                    if !old.same_facts(&new) {
                        own_only.insert(func.clone());
                        if old.same_facts_for_checks(&new) {
                            for_no_check.insert(func.clone());
                        }
                    }
                    if !old.summary.same_for_callers(&new.summary) {
                        moved.insert(func.clone());
                    }
                }
                _ => {
                    changed.insert(func.clone());
                }
            }
        }
        for func in owned_before {
            if !own.contains(&func) {
                changed.insert(func);
            }
        }
        changed.extend(sync_changed);
        // A wait whose queue changed changes the reports at its own call even where the
        // function blocks already for another reason (its summary unchanged).
        changed.extend(waiting);

        // Callers whose facts depend on changed summaries (Early Cutoff when there are none),
        // then callers that only copy moved positions: their summaries are refreshed too, so
        // the index keeps what a full build computes, but no caller's facts change.
        let affected = self.callers_closure(&changed, &FxHashSet::default());
        let excluded: FxHashSet<FuncKey> = changed.iter().chain(&affected).cloned().collect();
        let relocated = self.callers_closure(&moved, &excluded);
        out.summary_changed = !changed.is_empty();
        changed.extend(own_only);
        let mut changed: Vec<FuncKey> = changed.into_iter().collect();
        // Facts that moved with the text and changed in nothing else.
        let only_moved = changed.is_empty() && !out.imports_changed;
        for edited in &mut edited {
            edited.relocation.take_if(|_| !only_moved);
        }
        // The callers that only copy moved places take them where they went, which is what
        // propagating them again gives: the region recomputed above holds them already.
        let follow = !affected.is_empty()
            || !(relocated.is_empty()
                || (edited.iter()).all(|edited| {
                    (edited.relocation.as_ref()).is_some_and(|relocation| {
                        self.relocate_callers(&edited.path, relocation, &relocated, &region)
                            .is_some()
                    })
                }));
        if follow {
            // Whole SCCs, as a full build computes them: an edited function sharing one with a
            // caller is recomputed with it, not taken as a finished callee
            // (`Resolver::in_scc`).
            let callers: FxHashSet<FuncKey> = affected.iter().chain(&relocated).cloned().collect();
            region = callgraph::scc_closure(self, &callers);
            let before: FxHashMap<FuncKey, FinalFacts> = affected
                .iter()
                .filter_map(|k| Some((k.clone(), self.final_facts(k)?)))
                .collect();
            callgraph::reset_to_local(self, &region);
            callgraph::propagate(self, &region);
            callgraph::recompute_sync_driven(self, &sync_candidates);
            // The callers whose facts changed with them (a cached property whose helper now
            // reads an attribute): the rules reading their summaries elsewhere see the change
            // too.
            changed.extend(
                affected
                    .iter()
                    .filter(|k| {
                        before
                            .get(*k)
                            .zip(self.final_facts(k))
                            .is_none_or(|(old, new)| !old.same_facts(&new))
                    })
                    .cloned(),
            );
            changed.sort();
            changed.dedup();
        }
        for func in changed.iter().filter(|func| !for_no_check.contains(*func)) {
            (out.functions).insert_function(KeyKind::FunctionFacts, func);
        }
        out.affected_callers = affected;
        out.changed = changed;
        for edited in edited.iter().filter(|edited| edited.relocation.is_none()) {
            let new = self.files.get(&edited.path);
            changed_code(&edited.path, edited.old.as_ref(), new, &mut out.functions);
        }
        let changed_files = edited.into_iter().filter(|e| !e.beside);
        (out.files).extend(changed_files.map(|e| (e.path, e.relocation)));
    }

    /// Link the functions of `file` to it, unless a file of higher rank defines its module too
    /// ([`module_precedence`]), and its calls to what they call.
    pub(crate) fn add_file_links(&mut self, file: &FileSummary) {
        for func in file.local_functions.keys() {
            let owned_elsewhere = self.func_files.get(func).is_some_and(|p| {
                p != &file.path && module_precedence(p) > module_precedence(&file.path)
            });
            if !owned_elsewhere {
                self.func_files.insert(func.clone(), file.path.clone());
            }
        }
        for (caller, callee, _) in file.call_edges() {
            self.reverse_call_graph
                .entry(callee.clone())
                .or_default()
                .insert(caller.clone());
        }
    }

    fn remove_file_links(&mut self, file: &FileSummary) {
        for func in file.local_functions.keys() {
            if self.func_files.get(func) == Some(&file.path) {
                self.func_files.remove(func);
            }
        }
        for (caller, callee, _) in file.call_edges() {
            if let Some(set) = self.reverse_call_graph.get_mut(callee) {
                set.remove(caller);
                if set.is_empty() {
                    self.reverse_call_graph.remove(callee);
                }
            }
        }
    }

    /// Move the places in `file` that the final summaries of `callers` (except those of
    /// `fresh`, propagated from the file's new facts) hold, as `relocation` says. Nothing moves
    /// when one holds an offset of the file that `relocation` does not.
    fn relocate_callers(
        &mut self,
        file: &Path,
        relocation: &positions::Relocation,
        callers: &[FuncKey],
        fresh: &FxHashSet<FuncKey>,
    ) -> Option<()> {
        let held = (callers.iter().filter(|k| !fresh.contains(*k))).filter_map(|k| {
            let holder = self.func_files.get(k)?;
            Some((k, holder, self.files.get(holder)?.functions.get(k)?))
        });
        let mut moved = Vec::new();
        for (k, holder, summary) in held {
            if let Some(summary) = positions::relocated(&**summary, holder, file, relocation)? {
                moved.push((holder.clone(), k.clone(), Arc::new(summary)));
            }
        }
        for (holder, k, summary) in moved {
            if let Some(f) = self.files.get_mut(&holder) {
                f.functions.insert(k, summary);
            }
        }
        Some(())
    }

    /// Transitive callers of `roots` on the reverse call graph, breadth first (sorted per
    /// level), without `roots` and `excluded`.
    fn callers_closure(
        &self,
        roots: &SmallSet<FuncKey>,
        excluded: &FxHashSet<FuncKey>,
    ) -> Vec<FuncKey> {
        let mut visited: FxHashSet<FuncKey> = roots.iter().chain(excluded).cloned().collect();
        let mut queue: std::collections::VecDeque<FuncKey> = roots.iter().cloned().collect();
        let mut out = Vec::new();
        while let Some(cur) = queue.pop_front() {
            let mut callers: Vec<&FuncKey> = self
                .reverse_call_graph
                .get(&cur)
                .map(|s| s.iter().collect())
                .unwrap_or_default();
            callers.sort();
            for caller in callers {
                if visited.insert(caller.clone()) {
                    out.push(caller.clone());
                    queue.push_back(caller.clone());
                }
            }
        }
        out
    }
}
