//! What a check reads of the functions of an index, noted where it is read
//! ([`crate::ProjectDecls::record_check`]): the code of a function, the functions that call it, and its
//! final facts. A check reads other functions through these methods, never the files that hold
//! them, so that no rule has to name what it reads and an edit reaches each check that read a
//! function it changed ([`crate::IncrementalUpdate::functions`]).

use crate::blind_spots::BlindCall;
use crate::cache_flow::CacheFlow;
use crate::invalidation::FuncFlow;
use crate::resolver::reads::{
    function_hash, key_hash, note_function, note_indexed, recording_functions,
};
use crate::resolver::{DeclKeys, KeyKind};
use crate::{
    Asker, CallSite, ClassOwner, DecoratedFunction, EffectSummary, ExternalAccess, FileSummary,
    Files, FuncKey, FunctionDecl, ModuleInput, ProjectDecls, ProjectIndex, positions,
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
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

/// The methods of classes, by the fully qualified name of the class: reading those of one notes
/// that they were listed.
pub struct MethodsByClass<T>(BTreeMap<String, Vec<T>>);

impl<T> MethodsByClass<T> {
    pub fn of(&self, class: &str) -> &[T] {
        note_indexed(KeyKind::ClassMethods, [class]);
        self.0.get(class).map_or(&[], Vec::as_slice)
    }

    /// The families of the classes, whose hierarchy `decls` holds.
    pub fn families(&self, decls: &ProjectDecls) -> ClassFamilies {
        ClassFamilies::of(decls, self.0.keys())
    }
}

/// By class, the classes with methods whose families it is in: those with it among their
/// [`ProjectDecls::relatives_of`]. Reading those of a class notes that they were asked for.
pub struct ClassFamilies(FxHashMap<String, Vec<String>>);

impl ClassFamilies {
    /// The families of `classes`. A recording takes none of what finding them reads: it takes
    /// the classes asked for, which an update compares ([`ProjectIndex::changed_families`]).
    fn of<'c>(decls: &ProjectDecls, classes: impl Iterator<Item = &'c String>) -> Self {
        decls.apart(|| {
            let mut out: FxHashMap<String, Vec<String>> = FxHashMap::default();
            for class in classes {
                let (subclasses, ancestors) = decls.relatives_of(class);
                for relative in subclasses.into_iter().chain(ancestors) {
                    out.entry(relative).or_default().push(class.clone());
                }
            }
            Self(out)
        })
    }

    /// What every check notes that asked for the classes around one: an update need not compare
    /// them when no check read it.
    pub fn asked() -> DeclKeys {
        DeclKeys::from_hashes(vec![key_hash(KeyKind::ClassFamilies, [])])
    }

    pub fn around(&self, class: &str) -> &[String] {
        note_indexed(KeyKind::ClassFamilies, []);
        note_indexed(KeyKind::ClassFamilies, [class]);
        self.0.get(class).map_or(&[], Vec::as_slice)
    }
}

impl ProjectDecls {
    /// The project subclasses of `class`, and its project ancestors, nearest first.
    pub fn relatives_of(&self, class: &str) -> (Vec<String>, Vec<String>) {
        (
            self.subclasses_of(class, Asker::Tests),
            self.ancestors_of(class),
        )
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

    /// The declaration of a summarized function, from its file's declarations.
    pub(crate) fn function_decl(&self, func: &FuncKey) -> Option<&FunctionDecl> {
        note_function(KeyKind::FunctionBody, func);
        let file = self.files.get(self.func_files.get(func)?)?;
        file.decls.functions.get(&func.qualname).map(Box::as_ref)
    }

    /// The file defining `func`, for the facts of the code of its module body.
    pub(crate) fn module_of(&self, func: &FuncKey) -> Option<&FileSummary> {
        note_indexed(KeyKind::FunctionBody, [&func.module, MODULE_BODY]);
        self.files.get(self.func_files.get(func)?)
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

    /// What `of` makes of each method of each class, in the order of their names and paths: two
    /// files may define one method (the same module under two source roots), each with its own
    /// definition.
    pub fn methods_by_class<'a, T>(
        &'a self,
        of: impl Fn(&'a FuncKey, &'a Path) -> T,
    ) -> MethodsByClass<T> {
        let files = self.files.iter();
        let mut methods: Vec<_> = files
            .flat_map(|(path, file)| methods(file).map(move |(class, key)| (class, key, path)))
            .collect();
        methods.sort();
        let mut by_class: BTreeMap<String, Vec<T>> = BTreeMap::new();
        for (class, key, path) in methods {
            by_class.entry(class).or_default().push(of(key, path));
        }
        MethodsByClass(by_class)
    }

    /// The classes around which [`ClassFamilies`] holds others once the files at `paths` are
    /// `files`. `before`: the declarations as they were, when they answered otherwise than
    /// `decls`.
    pub(crate) fn changed_families(
        &self,
        paths: &[&Path],
        files: &[Option<FileSummary>],
        before: Option<&ProjectDecls>,
        decls: &ProjectDecls,
    ) -> DeclKeys {
        let old = classes(paths.iter().filter_map(|path| self.files.get(*path)));
        let new = classes(files.iter().flatten());
        if before.is_none() && old == new {
            return DeclKeys::default();
        }
        let paths: FxHashSet<&Path> = paths.iter().copied().collect();
        let others = self.files.iter();
        let others = others.filter(|(path, _)| !paths.contains(path.as_path()));
        let others = classes(others.map(|(_, file)| file));
        let around = |class: &(&str, &str), changed: &FxHashSet<_>, decls: &ProjectDecls| {
            if !changed.contains(class) && !others.contains(class) {
                return FxHashSet::default();
            }
            let (subclasses, ancestors) = decls.relatives_of(&format!("{}.{}", class.0, class.1));
            let relatives = subclasses.iter().chain(&ancestors);
            relatives
                .map(|relative| key_hash(KeyKind::ClassFamilies, [relative]))
                .collect()
        };
        let all: FxHashSet<_> = others.iter().chain(&old).chain(&new).collect();
        let moved = all.into_par_iter().flat_map_iter(|class| {
            let was = around(class, &old, before.unwrap_or(decls));
            let is = around(class, &new, decls);
            was.symmetric_difference(&is).copied().collect::<Vec<u64>>()
        });
        DeclKeys::from_hashes(moved.collect())
    }

    /// Whether a function of the project removes the value an object keeps under `name` by its
    /// name, on its own instance or on another object ([`FileSummary::kept_removals`]).
    pub fn removes_kept(&self, name: &str) -> bool {
        note_indexed(KeyKind::KeptRemoval, [name]);
        (self.files.values()).any(|file| file.kept_removals().any(|removed| removed == name))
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

const MODULE_BODY: &str = "<module>";

fn module_body(file: &FileSummary) -> FuncKey {
    FuncKey {
        module: file.module_name.clone(),
        qualname: MODULE_BODY.to_owned(),
    }
}

/// The methods `file` defines, each with the fully qualified name of its class.
fn methods(file: &FileSummary) -> impl Iterator<Item = (String, &FuncKey)> {
    (file.local_functions.iter()).filter_map(|(key, summary)| {
        let class = summary.owner_class_qualname.as_deref()?;
        Some((format!("{}.{class}", key.module), key))
    })
}

/// The classes with methods in `files`, each by its module and its name in it.
fn classes<'a>(files: impl Iterator<Item = &'a FileSummary>) -> FxHashSet<(&'a str, &'a str)> {
    files
        .flat_map(|file| &file.local_functions)
        .filter_map(|(key, summary)| {
            let class = summary.owner_class_qualname.as_deref()?;
            Some((key.module.as_str(), class))
        })
        .collect()
}

/// The code of one function in a file, as the methods above give it.
#[derive(Default, PartialEq)]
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

impl Code<'_> {
    /// Whether `old`, the code of the same function of the file at `path`, is this code but for
    /// where it is in the text. They are compared one call site at a time, as whole files are
    /// ([`FileSummary::relocation_from`]).
    fn moved_from(&self, old: &Self, path: &Path) -> Option<()> {
        let Self {
            decl,
            local,
            calls,
            callbacks,
            references,
            flows,
            cache_flows,
            accesses,
            blind,
            classes,
            decorated,
        } = self;
        let mut relocating = positions::Relocating::new(path);
        relocating.items(&old.calls, calls)?;
        relocating.items(&old.callbacks, callbacks)?;
        relocating.items(&old.references, references)?;
        relocating.part(&old.decl, decl)?;
        relocating.part(&old.local, local)?;
        relocating.items(old.flows, flows)?;
        relocating.items(old.cache_flows, cache_flows)?;
        relocating.items(old.accesses, accesses)?;
        relocating.items(old.blind, blind)?;
        relocating.items(old.classes, classes)?;
        relocating.items(old.decorated, decorated)?;
        relocating.finish().map(drop)
    }
}

/// What `file` adds to the tables made of every file, which a check asks by one key: the key,
/// with the function a table holds under it.
fn listed(file: &FileSummary) -> FxHashSet<(u64, Option<&FuncKey>)> {
    let calls = (file.call_edges())
        .map(|(by, func, _)| (function_hash(KeyKind::FunctionCallers, func), Some(by)));
    let hand_ons = (file.reference_sites.iter())
        .filter(|site| !site.is_read)
        .flat_map(|site| {
            let callees = site.project_callees().iter();
            callees.map(|bc| {
                let key = function_hash(KeyKind::FunctionHandOns, &bc.callee);
                (key, Some(&site.caller))
            })
        });
    let methods = methods(file)
        .map(|(class, method)| (key_hash(KeyKind::ClassMethods, [&class]), Some(method)));
    let removals =
        (file.kept_removals()).map(|name| (key_hash(KeyKind::KeptRemoval, [name]), None));
    calls
        .chain(hand_ons)
        .chain(methods)
        .chain(removals)
        .collect()
}

/// Note in `changed` what differs between the code of the functions of a file before and after an
/// edit, but for where it is in the text, and the keys under which the file adds something else
/// to the tables made of every file.
pub(crate) fn changed_code(
    path: &Path,
    old: Option<&FileSummary>,
    new: Option<&FileSummary>,
    changed: &mut DeclKeys,
) {
    let [before, after] = [old, new].map(|file| file.map(code_by_function).unwrap_or_default());
    let appeared = after.keys().filter(|func| !before.contains_key(*func));
    for func in before.keys().chain(appeared) {
        let same = (before.get(func).zip(after.get(func)))
            .is_some_and(|(old, new)| old == new || new.moved_from(old, path).is_some());
        if !same {
            changed.insert_function(KeyKind::FunctionBody, func);
        }
    }
    let [before, after] = [old, new].map(|file| file.map(listed).unwrap_or_default());
    for (key, _) in before.symmetric_difference(&after) {
        changed.insert_hash(*key);
    }
}
