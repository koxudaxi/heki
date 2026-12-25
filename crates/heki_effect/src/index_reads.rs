//! What a check reads of the functions of an index, noted where it is read
//! ([`crate::ProjectDecls::record_check`]): the code of a function, the functions that call it, and its
//! final facts. A check reads other functions through these methods, never the files that hold
//! them, so that no rule has to name what it reads and an edit reaches each check that read a
//! function it changed ([`crate::IncrementalUpdate::functions`]).

use crate::blind_spots::BlindCall;
use crate::cache_flow::CacheFlow;
use crate::invalidation::FuncFlow;
use crate::resolver::reads::{note_function, recording_functions};
use crate::resolver::{DeclKeys, KeyKind};
use crate::{
    CallSite, ClassOwner, DecoratedFunction, EffectSummary, ExternalAccess, FileSummary, Files,
    FuncKey, FunctionDecl, ModuleInput, ProjectIndex, positions,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;

const ONE_BY_ONE: &str = "a check reads the functions of other files one by one";

/// Facts of the code of functions, by function: reading those of one notes that its code was
/// read.
#[derive(Debug, Clone)]
pub struct ByFunction<'a, T>(FxHashMap<&'a FuncKey, T>);

impl<'a, T> ByFunction<'a, T> {
    pub fn get(&self, func: &FuncKey) -> Option<&T> {
        note_function(KeyKind::FunctionBody, func);
        self.0.get(func)
    }

    /// The functions with facts, which no check may ask for ([`ProjectIndex::files`]).
    pub fn functions(&self) -> impl Iterator<Item = &'a FuncKey> {
        debug_assert!(!recording_functions(), "{ONE_BY_ONE}");
        self.0.keys().copied()
    }

    /// The facts of every function, noted as the code of none: for a limit, or to leave out work
    /// that changes no answer.
    pub fn every(&self) -> impl ExactSizeIterator<Item = &T> {
        self.0.values()
    }

    /// The facts of the functions `keep` takes.
    pub fn only(&self, keep: impl Fn(&FuncKey) -> bool) -> Self
    where
        T: Clone,
    {
        let kept = self.0.iter().filter(|(func, _)| keep(func));
        Self(kept.map(|(func, facts)| (*func, facts.clone())).collect())
    }
}

/// The call sites of functions, each with the file it is in, in source order.
pub type SitesByCaller<'a> = ByFunction<'a, Vec<(&'a Path, &'a CallSite)>>;

impl ProjectIndex {
    /// Every file of the project. No check that records what it reads may ask for them: what one
    /// reads of all of them is found apart from it, with the state, and compared across states.
    pub fn files(&self) -> &Files {
        debug_assert!(!recording_functions(), "{ONE_BY_ONE}");
        &self.files
    }

    /// The facts of the file `input`, which the check is given.
    pub fn own_file(&self, input: &ModuleInput<'_>) -> Option<&FileSummary> {
        self.files.get(&input.path)
    }

    /// Whether `paths` hold every file of the project.
    pub fn is_all_of(&self, paths: &FxHashSet<&Path>) -> bool {
        self.files.keys().all(|path| paths.contains(path.as_path()))
    }

    /// The file defining `func`, for the facts of the code of its module body.
    pub(crate) fn module_of(&self, func: &FuncKey) -> Option<&FileSummary> {
        let file = self.files.get(self.func_files.get(func)?)?;
        if recording_functions() {
            note_function(KeyKind::FunctionBody, &module_body(file));
        }
        Some(file)
    }

    /// The file at `path`, for the facts of the code of `func` it holds.
    pub(crate) fn code_of(&self, path: &Path, func: &FuncKey) -> Option<&FileSummary> {
        note_function(KeyKind::FunctionBody, func);
        self.files.get(path)
    }

    /// The summary of `func` before propagation (its own body's facts).
    pub fn local_summary(&self, func: &FuncKey) -> Option<&EffectSummary> {
        self.local_summary_in(self.file_of(func)?, func)
    }

    /// [`Self::local_summary`] of the definition of `func` in the file at `path`: two files may
    /// define one module.
    pub fn local_summary_in(&self, path: &Path, func: &FuncKey) -> Option<&EffectSummary> {
        let file = self.code_of(path, func)?;
        file.local_functions.get(func).map(Arc::as_ref)
    }

    /// The final summary of `func` as the code of the file at `path` calls it: where two files
    /// define one module, each calls the functions it holds itself. Only the local facts are known
    /// of those of the file that does not define the module.
    pub fn summary_from(&self, path: &Path, func: &FuncKey) -> Option<&EffectSummary> {
        let holds = |file: &FileSummary| file.module_name == func.module;
        if self.file_of(func)? != path && self.files.get(path).is_some_and(holds) {
            self.local_summary_in(path, func)
        } else {
            self.summary(func)
        }
    }

    /// The call sites of `func` in the file at `path`, in source order.
    pub fn calls_in<'a>(
        &'a self,
        path: &Path,
        func: &FuncKey,
    ) -> impl Iterator<Item = &'a CallSite> {
        let file = self.code_of(path, func);
        (file.into_iter().flat_map(|file| &file.call_sites)).filter(move |s| s.caller == *func)
    }

    /// The definitions of `func` in the file at `path`, as the caches they fill and empty.
    pub fn cache_flows_in(&self, path: &Path, func: &FuncKey) -> &[CacheFlow] {
        let flows = self
            .code_of(path, func)
            .and_then(|f| f.cache_flows.get(func));
        flows.map_or(&[], Vec::as_slice)
    }

    /// The definitions of `func` in the file at `path`, as the writes and announcements of
    /// `invalidation` contracts.
    pub fn flows_in(&self, path: &Path, func: &FuncKey) -> &[FuncFlow] {
        let flows = self.code_of(path, func).and_then(|f| f.flows.get(func));
        flows.map_or(&[], Vec::as_slice)
    }

    /// The calls of `func` heki is blind to ([`FileSummary::blind_calls_of`]).
    pub fn blind_spots_of(&self, func: &FuncKey) -> &[BlindCall] {
        let file = (self.file_of(func)).and_then(|path| self.code_of(path, func));
        file.map_or(&[], |file| file.blind_calls_of(func))
    }

    /// What `func` accesses outside the project that a contract names, in its own body and in
    /// the class bodies it runs ([`FileSummary::external_accesses`]).
    pub fn external_accesses_of(&self, func: &FuncKey) -> &[ExternalAccess] {
        let accesses = (self.file_of(func)).and_then(|path| {
            (self.code_of(path, func)?.external_accesses.get(func)).map(Vec::as_slice)
        });
        accesses.unwrap_or(&[])
    }

    /// The functions with a resolved call of `func` ([`FileSummary::call_edges`]).
    pub fn callers(&self, func: &FuncKey) -> Option<&FxHashSet<FuncKey>> {
        note_function(KeyKind::FunctionCallers, func);
        self.reverse_call_graph.get(func)
    }

    /// The call sites `sites` gives of each file, by the function they are in, each from the
    /// file defining it.
    pub fn sites_by_caller<'a, I>(
        &'a self,
        sites: impl Fn(&'a FileSummary) -> I,
    ) -> SitesByCaller<'a>
    where
        I: IntoIterator<Item = &'a CallSite>,
    {
        let mut out: FxHashMap<&FuncKey, Vec<(&Path, &CallSite)>> = FxHashMap::default();
        for (path, file) in &self.files {
            for site in sites(file) {
                if self.func_files.get(&site.caller) == Some(path) {
                    let of_caller = out.entry(&site.caller).or_default();
                    of_caller.push((path.as_path(), site));
                }
            }
        }
        for sites in out.values_mut() {
            sites.sort_by_key(|(_, s)| s.span);
        }
        ByFunction(out)
    }

    /// What `facts` makes of the file at `path`, by the function whose code it is a fact of.
    pub fn facts_in<'a, T>(
        &'a self,
        path: &Path,
        facts: impl FnOnce(&'a FileSummary) -> FxHashMap<&'a FuncKey, T>,
    ) -> ByFunction<'a, T> {
        ByFunction(self.files.get(path).map(facts).unwrap_or_default())
    }
}

fn module_body(file: &FileSummary) -> FuncKey {
    FuncKey {
        module: file.module_name.clone(),
        qualname: "<module>".to_owned(),
    }
}

/// The code of one function in a file, as the methods above give it.
#[derive(Default, PartialEq, Serialize)]
struct Code<'a> {
    decl: Option<&'a FunctionDecl>,
    local: Option<Arc<EffectSummary>>,
    calls: Vec<&'a CallSite>,
    callbacks: Vec<&'a CallSite>,
    references: Vec<&'a CallSite>,
    flows: &'a [FuncFlow],
    cache_flows: &'a [CacheFlow],
    accesses: &'a [ExternalAccess],
    blind: &'a [BlindCall],
    /// Of a module body alone.
    classes: &'a [ClassOwner],
    decorated: &'a [DecoratedFunction],
}

/// The facts of `local` a check may read: [`EffectSummary::dispatch`] is for the join over the
/// whole index alone.
fn own_facts(local: &Arc<EffectSummary>) -> Arc<EffectSummary> {
    if local.dispatch.is_none() {
        return Arc::clone(local);
    }
    Arc::new(EffectSummary {
        dispatch: None,
        ..EffectSummary::clone(local)
    })
}

fn code_by_function(file: &FileSummary) -> FxHashMap<&FuncKey, Code<'_>> {
    let mut out: FxHashMap<&FuncKey, Code<'_>> = FxHashMap::default();
    for (func, local) in &file.local_functions {
        out.entry(func).or_default().local = Some(own_facts(local));
    }
    for site in &file.call_sites {
        out.entry(&site.caller).or_default().calls.push(site);
    }
    for site in file.callbacks() {
        out.entry(&site.caller).or_default().callbacks.push(site);
    }
    for site in &file.reference_sites {
        out.entry(&site.caller).or_default().references.push(site);
    }
    for (func, flows) in &file.flows {
        out.entry(func).or_default().flows = flows;
    }
    for (func, flows) in &file.cache_flows {
        out.entry(func).or_default().cache_flows = flows;
    }
    for (func, accesses) in &file.external_accesses {
        out.entry(func).or_default().accesses = accesses;
    }
    for (func, blind) in file.blind_calls() {
        out.entry(func).or_default().blind = blind;
    }
    for (func, code) in &mut out {
        let decl = file.decls.functions.get(&func.qualname);
        code.decl = decl.map(Box::as_ref);
    }
    if let Some(body) = out.get_mut(&module_body(file)) {
        body.classes = file.class_owners();
        body.decorated = (file.opt_in_tables.as_ref()).map_or(&[], |tables| &tables.decorated);
    }
    out
}

/// Each function a function of `file` calls or hands on, with that function.
fn uses(file: Option<&FileSummary>) -> FxHashSet<(&FuncKey, &FuncKey)> {
    let calls =
        (file.into_iter().flat_map(FileSummary::call_edges)).map(|(by, func, _)| (by, func));
    let references = (file.into_iter()).flat_map(|file| &file.reference_sites);
    let handed = references.flat_map(|site| {
        let callees = site.project_callees().iter();
        callees.map(|bc| (&site.caller, &bc.callee))
    });
    calls.chain(handed).collect()
}

/// Note in `changed` what differs between the code of the functions of a file before and after an
/// edit, but for where it is in the text, and the functions another set of them uses.
pub(crate) fn changed_code(
    path: &Path,
    old: Option<&FileSummary>,
    new: Option<&FileSummary>,
    changed: &mut DeclKeys,
) {
    let [before, after] = [old, new].map(|file| file.map(code_by_function).unwrap_or_default());
    let appeared = after.keys().filter(|func| !before.contains_key(*func));
    for func in before.keys().chain(appeared) {
        let (before, after) = (before.get(func), after.get(func));
        if before != after && positions::relocation(path, &before, &after).is_none() {
            changed.insert_function(KeyKind::FunctionBody, func);
        }
    }
    for (_, used) in uses(old).symmetric_difference(&uses(new)) {
        changed.insert_function(KeyKind::FunctionCallers, used);
    }
}
