//! Walks over the index that answer a question about one function: IR-free, each with a visited
//! set per question and linear in the states it visits (docs/development.md, "Analysis cost").

use crate::resolver::{FixtureCaller, FixtureCallers};
use crate::{
    AttrKeyPath, BlindSpotReach, BoundCallee, CallHop, CallSite, CellChange, ELEMENTS_PATH,
    EffectSummary, Facts, FuncKey, ProjectIndex, Runner, SharedState, SiteRole, Slot,
};
use heki_ir::walk::{Answer, Budget, Closure, Visit, reach, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

/// What a function changes of its parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParamChange {
    /// The argument itself, in place (`p.append(x)`, `p[k] = v`).
    Itself,
    /// The container held in a slot of the argument, in place (`p.a.append(x)`,
    /// `p["k"][i] = v`).
    InSlot(Slot),
    /// An attribute of the argument, rebound or deleted ([`EffectSummary::rebinds_param_attr`]).
    Rebinding(String),
}

impl EffectSummary {
    /// Whether the summary changes its parameter `j` as `what` says.
    pub fn changes_param(&self, j: u8, what: &ParamChange) -> bool {
        match what {
            ParamChange::Itself => self
                .mutated_param_paths
                .get(&j)
                .is_some_and(|paths| paths.contains("")),
            ParamChange::InSlot(slot) => self
                .inplace_param_slots
                .get(&j)
                .is_some_and(|slots| slots.contains(slot)),
            ParamChange::Rebinding(attr) => self.rebinds_param_attr(j, attr),
        }
    }

    /// The attributes of parameter `j` the function rebinds or deletes (`p.a = v`, `del p.a`,
    /// `setattr(p, "a", v)`), itself or through its calls, and changes nothing below: the
    /// paths of `mutated_param_paths` that `changed_param_attrs` leaves out.
    pub fn rebound_param_attrs(&self, j: u8) -> impl Iterator<Item = &str> {
        let below = self.changed_param_attrs.get(&j);
        self.mutated_param_paths
            .get(&j)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(move |a| {
                !a.is_empty() && *a != ELEMENTS_PATH && below.is_none_or(|b| !b.contains(*a))
            })
    }

    /// Whether `attr` is one of [`Self::rebound_param_attrs`] of parameter `j`.
    pub fn rebinds_param_attr(&self, j: u8, attr: &str) -> bool {
        self.rebound_param_attrs(j).any(|a| a == attr)
    }
}

/// The call sites of each function in the order of its file's call sites, indexed by caller
/// one file at a time, on the first function of the file a walk needs the calls of. The walks of
/// one run share it ([`ProjectIndex::calls_by_caller`]), so neither a walk through many
/// functions of one module nor many walks into one module rescan its sites.
pub struct CallsByCaller<'i> {
    index: &'i ProjectIndex,
    by_file: FxHashMap<&'i Path, FxHashMap<&'i FuncKey, Vec<&'i CallSite>>>,
}

impl<'i> CallsByCaller<'i> {
    /// The call sites of `func`, a summarized function, in its defining file.
    pub fn of(&mut self, func: &FuncKey) -> &[&'i CallSite] {
        let path = self
            .index
            .file_of(func)
            .expect("call sites are asked of summarized functions");
        let file = &self.index.files[path];
        let calls = self.by_file.entry(path).or_insert_with(|| {
            let mut by_caller: FxHashMap<&FuncKey, Vec<&CallSite>> = FxHashMap::default();
            for site in &file.call_sites {
                by_caller.entry(&site.caller).or_default().push(site);
            }
            by_caller
        });
        calls.get(func).map_or(&[][..], Vec::as_slice)
    }
}

/// Shared state a call hands to a callee that changes it ([`ProjectIndex::handed_changes_of`]).
#[derive(Debug, Clone, Copy)]
pub struct HandedChange<'s> {
    pub site: &'s CallSite,
    pub callee: &'s BoundCallee,
    /// The callee's parameter the state is.
    pub param: u8,
    pub state: &'s SharedState,
}

impl SharedState {
    /// Whether this is a module global (`cell` `None`) or the closure cell `cell`.
    pub fn is_change_of(&self, cell: Option<&CellChange>) -> bool {
        match (cell, self) {
            (None, SharedState::Global(_)) => true,
            (Some(c), SharedState::Cell(d)) => c == d,
            _ => false,
        }
    }
}

/// A call of a function [`ProjectIndex::callers_within`] found.
#[derive(Debug, Clone)]
pub struct CallerSite<'i> {
    /// The calling function.
    pub caller: &'i FuncKey,
    /// The function it calls here: the start, or a caller found one level below.
    pub callee: &'i FuncKey,
    /// 1 for a direct caller of the start.
    pub depth: usize,
    /// The caller's file.
    pub path: &'i Path,
    /// The sites at the call's position: the call, then the uses of its result (iterated,
    /// returned, handed on). Empty for a call pytest makes.
    pub sites: Vec<&'i CallSite>,
    /// The request of a test or a fixture for which pytest calls the fixture `callee`.
    pub request: Option<FixtureCaller>,
}

/// [`ProjectIndex::callers_within`].
#[derive(Debug, Clone, Default)]
pub struct Callers<'i> {
    /// Level by level, each level by callee, caller, and position.
    pub sites: Vec<CallerSite<'i>>,
    /// The walk stopped at its limit of sites.
    pub truncated: bool,
}

/// One state of [`ProjectIndex::param_change_chain`]'s breadth-first walk: a function whose
/// parameter changes `what`, the state it was reached from, and the call into it.
struct ChainState {
    func: FuncKey,
    param: u8,
    what: ParamChange,
    parent: Option<usize>,
    hop: Option<CallHop>,
    /// The hop's call may hand the callee a copy of the object ([`CallSite::may_pass_copies`]).
    copies: bool,
}

/// [`ProjectIndex::param_change_chain`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeChain {
    /// One hop per call, from the start function down to the function whose own body makes the
    /// change; empty when the start function makes it itself or no body is found.
    pub hops: Vec<CallHop>,
    /// The function whose own body makes the change (the start function when `hops` is
    /// empty), `None` when no function on the way makes it in its own body.
    pub changed_in: Option<FuncKey>,
    /// [`ProjectIndex::param_change_chain`]: the parameter of `changed_in` whose change it is.
    pub param: Option<u8>,
    /// [`ProjectIndex::param_change_chain`]: a call of the chain may hand on a copy of the
    /// object, not the object itself: a worker that may run in another process
    /// ([`CallSite::may_pass_copies`]).
    pub may_copy: bool,
}

impl ProjectIndex {
    /// An empty [`CallsByCaller`] for the walks of one run.
    pub fn calls_by_caller(&self) -> CallsByCaller<'_> {
        CallsByCaller {
            index: self,
            by_file: FxHashMap::default(),
        }
    }

    /// [`BlindSpotReach`]: one walk from every `async def` over the calls that run what they
    /// hand on on the caller's thread, and one from every call inside a loop or once per item,
    /// each state visited once per walk. The states are a function's facts of one kind, its body
    /// or what iterating its result runs ([`Facts`]), as calls hand them on ([`Self::delivery`]):
    /// a helper returning a generator it does not iterate runs no generator body where it is
    /// called, only where its result is iterated.
    pub fn blind_spot_reach(&self) -> BlindSpotReach {
        let mut calls = self.calls_by_caller();
        let mut async_defs = Vec::new();
        let mut in_loops = Vec::new();
        for file in self.files.values() {
            for (func, s) in &file.functions {
                if s.is_async {
                    async_defs.push((func, self.own_facts(func)));
                }
            }
            for site in &file.call_sites {
                if site.loop_depth > 0 || site.per_item.is_some() {
                    in_loops.extend(self.handed_on(site, self.own_facts(&site.caller)));
                }
            }
        }
        BlindSpotReach {
            on_event_loop: self
                .run_from(&mut calls, async_defs, |site| site.runner != Runner::Worker),
            below_loop: self.run_from(&mut calls, in_loops, |_| true),
        }
    }

    /// The functions whose own body runs, itself or through what its calls hand on, a call heki
    /// is blind to (`OptInTables::blind_spots`), a call it cannot resolve or an A1 hazard
    /// (`EffectSummary::unknown_calls`), or a function whose body it does not know (defined only
    /// in a stub): what they do is not all seen ([`Self::functions_reaching`]).
    pub fn reaching_blind_spots(&self) -> FxHashSet<FuncKey> {
        self.functions_reaching("reaching_blind_spots", |func| self.own_body_unseen(func))
    }

    /// Whether heki does not see all that `func`'s own body does: it makes a call heki is blind
    /// to (`OptInTables::blind_spots`, a library function the catalog has no entry for among
    /// them), a call it cannot resolve or an A1 hazard (`EffectSummary::unknown_calls`), or only
    /// a stub declares it.
    pub fn own_body_unseen(&self, func: &FuncKey) -> bool {
        let path = self.file_of(func);
        self.summary(func).is_some_and(|s| s.unknown_calls)
            || path.is_some_and(crate::is_stub)
            || path.is_some_and(|p| {
                (self.files[p].opt_in_tables.as_ref())
                    .is_some_and(|t| t.blind_spots.contains_key(func))
            })
    }

    /// The functions whose own body runs, itself or through what its calls hand on, the body of
    /// a function `own` holds for. One closure over the facts calls hand on, as
    /// [`Self::blind_spot_reach`] walks them, each state expanded once, spending the budget of
    /// `owner`.
    pub fn functions_reaching(
        &self,
        owner: &'static str,
        own: impl Fn(&FuncKey) -> bool,
    ) -> FxHashSet<FuncKey> {
        self.functions_reaching_with(owner, true, own)
    }

    fn functions_reaching_with(
        &self,
        owner: &'static str,
        follow_unstarted_workers: bool,
        own: impl Fn(&FuncKey) -> bool,
    ) -> FxHashSet<FuncKey> {
        let (out, _) = self.reaching_closure(owner, follow_unstarted_workers, own);
        out
    }

    fn reaching_closure<'i>(
        &'i self,
        owner: &'static str,
        follow_unstarted_workers: bool,
        own: impl Fn(&FuncKey) -> bool,
    ) -> (FxHashSet<FuncKey>, Closure<(&'i FuncKey, Facts), bool>) {
        let mut calls = self.calls_by_caller();
        let closure: Closure<(&'i FuncKey, Facts), bool> = Closure::new();
        let budget = Budget::unmetered(owner);
        let holds = |(func, facts): (&FuncKey, Facts)| facts == self.own_facts(func) && own(func);
        let mut out = FxHashSet::default();
        let mut step = |(func, facts): (&'i FuncKey, Facts),
                        next: &mut Vec<(&'i FuncKey, Facts)>| {
            for site in calls.of(func) {
                if follow_unstarted_workers || !site.worker_unstarted {
                    next.extend(self.handed_on(site, facts));
                }
            }
        };
        for file in self.files.values() {
            for func in file.functions.keys() {
                let start = (func, self.own_facts(func));
                if closure.ask(&budget, start, holds, &mut step) == Answer::Known(Rc::new(true)) {
                    out.insert(func.clone());
                }
            }
        }
        (out, closure)
    }

    /// The facts the calls of `func`'s own body run in: its body, or, for a generator
    /// function, what iterating its result runs.
    fn own_facts(&self, func: &FuncKey) -> Facts {
        if self.summary(func).is_some_and(|s| s.is_generator) {
            Facts::Result
        } else {
            Facts::Body
        }
    }

    /// The facts of its project callees that `site` runs in its caller's facts `into`.
    fn handed_on<'s>(
        &'s self,
        site: &'s CallSite,
        into: Facts,
    ) -> impl Iterator<Item = (&'s FuncKey, Facts)> {
        let own = self.own_facts(&site.caller);
        site.project_callees().iter().filter_map(move |bc| {
            let d = self.delivery(site, self.summary(&bc.callee)?)?;
            let lands = if d.into == Facts::Body {
                own
            } else {
                Facts::Result
            };
            (lands == into).then_some((&bc.callee, d.from))
        })
    }

    /// The functions whose own body runs in `starts` or in what a call `follows` accepts hands
    /// on from one of them, transitively.
    fn run_from<'i>(
        &'i self,
        calls: &mut CallsByCaller<'i>,
        starts: Vec<(&'i FuncKey, Facts)>,
        follows: impl Fn(&CallSite) -> bool,
    ) -> FxHashSet<FuncKey> {
        let mut out = FxHashSet::default();
        let _ = reach::<_, ()>(
            &Budget::unmetered("blind_spot_reach"),
            starts,
            |(func, facts), next| {
                for site in calls.of(func) {
                    if follows(site) {
                        next.extend(self.handed_on(site, facts));
                    }
                }
            },
            |(func, facts)| {
                if facts == self.own_facts(func) {
                    out.insert(func.clone());
                }
                Visit::Expand
            },
        );
        out
    }

    /// The shortest chain of calls from `start`, whose parameter `param` changes `what` in place,
    /// down to the first function whose own (local) summary makes the change: breadth first over
    /// the calls that hand the argument on as itself, or the slot as the argument itself
    /// (`helper(p.a)`), in the order of each file's call sites.
    pub fn param_change_chain(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        param: u8,
        what: &ParamChange,
    ) -> ChangeChain {
        self.param_change_chain_entering(calls, start, param, what, &|_, _| true)
    }

    /// [`Self::param_change_chain`] entering only the callee parameters `enters` admits (`MUT110`
    /// leaves out a helper whose parameter is annotated, which is checked on its own).
    pub fn param_change_chain_entering(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        param: u8,
        what: &ParamChange,
        enters: &dyn Fn(&FuncKey, u8) -> bool,
    ) -> ChangeChain {
        let hop = |caller: &FuncKey, callee: &FuncKey, site: &CallSite, path: &Path| CallHop {
            caller: caller.clone(),
            callee: callee.fqn(),
            span: site.span,
            path: path.to_path_buf(),
        };
        let mut states = vec![ChainState {
            func: start.clone(),
            param,
            what: what.clone(),
            parent: None,
            hop: None,
            copies: false,
        }];
        let mut visited: FxHashSet<(FuncKey, u8, ParamChange)> = FxHashSet::default();
        visited.insert((start.clone(), param, what.clone()));
        let mut found = None;
        let mut i = 0;
        while i < states.len() {
            let (func, j, what) = (
                states[i].func.clone(),
                states[i].param,
                states[i].what.clone(),
            );
            let path = self
                .file_of(&func)
                .expect("states are summarized functions");
            if self.files[path]
                .local_functions
                .get(&func)
                .is_some_and(|local| local.changes_param(j, &what))
            {
                found = Some(i);
                break;
            }
            let sites = calls.of(&func);
            for &s in sites.iter().filter(|s| s.role == SiteRole::Call) {
                let callees = s
                    .project_callees()
                    .iter()
                    .filter_map(|c| Some((c, self.summary(&c.callee)?)));
                for (c, cs) in callees {
                    for (j2, o) in c.params.iter().enumerate().take(64) {
                        let j2 = u8::try_from(j2).expect("at most 64 parameters");
                        let as_itself = o.param == Some((j, None));
                        // The same change of the argument itself, or of a slot or attribute
                        // of it, or the argument itself when it is that slot (`helper(p.a)`).
                        let next = match &what {
                            _ if as_itself && cs.changes_param(j2, &what) => Some(what.clone()),
                            ParamChange::InSlot(slot) => (o.rare().param_slot.as_ref()
                                == Some(&(j, slot.clone()))
                                && cs.changes_param(j2, &ParamChange::Itself))
                            .then_some(ParamChange::Itself),
                            _ => None,
                        };
                        if let Some(next) = next
                            && enters(&c.callee, j2)
                            && visited.insert((c.callee.clone(), j2, next.clone()))
                        {
                            states.push(ChainState {
                                func: c.callee.clone(),
                                param: j2,
                                what: next,
                                parent: Some(i),
                                hop: Some(hop(&func, &c.callee, s, path)),
                                copies: s.may_pass_copies(),
                            });
                        }
                    }
                }
            }
            i += 1;
        }
        let mut hops = Vec::new();
        let mut may_copy = false;
        let mut at = found;
        while let Some(i) = at {
            hops.extend(states[i].hop.clone());
            may_copy |= states[i].copies;
            at = states[i].parent;
        }
        hops.reverse();
        ChangeChain {
            hops,
            changed_in: found.map(|i| states[i].func.clone()),
            param: found.map(|i| states[i].param),
            may_copy,
        }
    }
}

impl ProjectIndex {
    /// The calls of `func` and, breadth first up to `depth` levels, of the callers found: each
    /// function expanded once, at most `limit` calls (the sites at one position are one call).
    /// With `fixtures`, the calls pytest makes of a fixture function for a test or a fixture
    /// requesting it follow its calls.
    pub fn callers_within<'i>(
        &'i self,
        calls: &mut CallsByCaller<'i>,
        func: &FuncKey,
        depth: usize,
        limit: usize,
        fixtures: Option<&FixtureCallers<'_>>,
    ) -> Callers<'i> {
        let mut out = Callers::default();
        let (start, _) = self
            .func_files
            .get_key_value(func)
            .expect("callers are asked of summarized functions");
        let mut visited: FxHashSet<&FuncKey> = FxHashSet::from_iter([start]);
        let mut level = vec![start];
        for d in 1..=depth {
            let mut next = Vec::new();
            for &callee in &level {
                let mut callers: Vec<&FuncKey> = self
                    .reverse_call_graph
                    .get(callee)
                    .into_iter()
                    .flatten()
                    .collect();
                callers.sort();
                for caller in callers {
                    let path = self.func_files[caller].as_path();
                    let calling = calls
                        .of(caller)
                        .iter()
                        .filter(|s| s.project_callees().iter().any(|bc| bc.callee == *callee));
                    let first = out.sites.len();
                    for &site in calling {
                        if let Some(c) = out.sites[first..]
                            .iter_mut()
                            .find(|c| c.sites[0].span == site.span)
                        {
                            c.sites.push(site);
                            continue;
                        }
                        if out.sites.len() == limit {
                            out.truncated = true;
                            return out;
                        }
                        out.sites.push(CallerSite {
                            caller,
                            callee,
                            depth: d,
                            path,
                            sites: vec![site],
                            request: None,
                        });
                    }
                    if visited.insert(caller) {
                        next.push(caller);
                    }
                }
                let requests = (fixtures.map_or(&[][..], |f| f.requesters_of(callee)).iter())
                    .filter_map(|r| Some((r, self.func_files.get_key_value(&r.requester)?)));
                for (request, (caller, path)) in requests {
                    if out.sites.len() == limit {
                        out.truncated = true;
                        return out;
                    }
                    out.sites.push(CallerSite {
                        caller,
                        callee,
                        depth: d,
                        path: path.as_path(),
                        sites: Vec::new(),
                        request: Some(request.clone()),
                    });
                    if visited.insert(caller) {
                        next.push(caller);
                    }
                }
            }
            level = next;
        }
        out
    }

    /// The functions whose calls reach `func`, transitively, `func` among them: each function
    /// once. A call heki does not resolve reaches nothing.
    pub fn reaching<'i>(&'i self, func: &FuncKey) -> FxHashSet<&'i FuncKey> {
        let start = self.func_files.get_key_value(func).map(|(key, _)| key);
        self.reaching_any(start)
    }

    /// The functions whose calls reach, transitively, a function making a call heki does not
    /// resolve (`EffectSummary::unknown_calls`), those functions among them: what their runs
    /// call is not all known.
    pub fn reaching_unresolved(&self) -> FxHashSet<&FuncKey> {
        let unresolved = (self.func_files.keys())
            .filter(|func| self.summary(func).is_some_and(|s| s.unknown_calls));
        self.reaching_any(unresolved)
    }

    /// Compact fingerprint of each function's resolved call sites, external accesses, blind calls,
    /// and `unknown_calls` flag, keyed by `(file, qualname)` so entries stay stable when `src`
    /// renames modules.
    pub fn resolved_callee_fingerprints(&self) -> FxHashMap<(std::path::PathBuf, String), u64> {
        use std::hash::{Hash, Hasher};
        let mut out = FxHashMap::default();
        for (path, file) in &self.files {
            let class_spans = ClassSpanIndex::new(file.class_owners());
            let mut per_func: FxHashMap<&str, Vec<u64>> = FxHashMap::default();
            for site in &file.call_sites {
                if site.worker_unstarted {
                    continue;
                }
                let mut h = rustc_hash::FxHasher::default();
                site.span.hash(&mut h);
                match &site.target {
                    crate::CallTarget::Project(callees) => {
                        0u8.hash(&mut h);
                        let mut targets: Vec<(&std::path::Path, &str)> = callees
                            .iter()
                            .filter_map(|c| {
                                self.func_files
                                    .get(&c.callee)
                                    .map(|p| (p.as_path(), c.callee.qualname.as_str()))
                            })
                            .collect();
                        targets.sort_unstable();
                        targets.dedup();
                        targets.hash(&mut h);
                    }
                    crate::CallTarget::Layer2 {
                        symbol, effects, ..
                    } => {
                        1u8.hash(&mut h);
                        symbol.hash(&mut h);
                        effects.hash(&mut h);
                    }
                }
                let owner = class_spans.owner_at(&site.caller, site.span);
                per_func
                    .entry(owner.qualname.as_str())
                    .or_default()
                    .push(h.finish());
            }
            for (func, accesses) in &file.external_accesses {
                for access in accesses {
                    let mut h = rustc_hash::FxHasher::default();
                    2u8.hash(&mut h);
                    access.span.hash(&mut h);
                    std::mem::discriminant(&access.kind).hash(&mut h);
                    access.name.hash(&mut h);
                    access.imports_project_module.hash(&mut h);
                    let owner = class_spans.owner_at(func, access.span);
                    per_func
                        .entry(owner.qualname.as_str())
                        .or_default()
                        .push(h.finish());
                }
            }
            for (func, blinds) in file.blind_calls() {
                for blind in blinds {
                    let mut h = rustc_hash::FxHasher::default();
                    3u8.hash(&mut h);
                    blind.span.hash(&mut h);
                    std::mem::discriminant(&blind.blind).hash(&mut h);
                    let owner = class_spans.owner_at(func, blind.span);
                    per_func
                        .entry(owner.qualname.as_str())
                        .or_default()
                        .push(h.finish());
                }
            }
            for (func, summary) in &file.functions {
                if summary.unknown_calls {
                    per_func
                        .entry(func.qualname.as_str())
                        .or_default()
                        .push(0x9e37_79b9_7f4a_7c15);
                }
            }
            for (qualname, mut items) in per_func {
                items.sort_unstable();
                let mut h = rustc_hash::FxHasher::default();
                items.hash(&mut h);
                out.insert((path.clone(), qualname.to_owned()), h.finish());
            }
        }
        out
    }

    /// Functions (and class-body owners) whose delivered execution reaches a site whose resolved
    /// calls, external accesses, or blind calls changed compared to `before`, matching `EFF201`.
    pub fn callers_with_changed_callees(
        &self,
        before: &FxHashMap<(std::path::PathBuf, String), u64>,
    ) -> Vec<FuncKey> {
        let after = self.resolved_callee_fingerprints();
        let mut starts = FxHashSet::default();
        let mut changed_owners = Vec::new();
        let mut record = |path: &std::path::PathBuf, qualname: &String| {
            if let Some(file) = self.files.get(path) {
                let key = FuncKey {
                    module: file.module_name.clone(),
                    qualname: qualname.clone(),
                };
                if let Some((stored, _)) = file.local_functions.get_key_value(&key) {
                    starts.insert(stored);
                } else {
                    changed_owners.push(key);
                }
            }
        };
        for (key, next) in &after {
            let prev = before.get(key).copied().unwrap_or(0);
            if prev != *next {
                record(&key.0, &key.1);
            }
        }
        for key in before.keys() {
            if !after.contains_key(key) {
                record(&key.0, &key.1);
            }
        }
        let (reached, closure) =
            self.reaching_closure("boundary source root reach", false, |func| {
                starts.contains(func)
            });
        // Preserve class-body owners of module-level calls whose delivered `(callee, facts)`
        // state reaches a changed site (using cached answers from the walk above).
        let mut calls = self.calls_by_caller();
        let budget = Budget::unmetered("boundary source root class owners");
        let holds = |(func, facts): (&FuncKey, Facts)| {
            facts == self.own_facts(func) && starts.contains(func)
        };
        for func in reached.iter().filter(|f| f.qualname == "<module>") {
            if let Some(file) = self.func_files.get(func).and_then(|p| self.files.get(p)) {
                let class_spans = ClassSpanIndex::new(file.class_owners());
                for site in file
                    .call_sites
                    .iter()
                    .filter(|s| !s.worker_unstarted && s.caller == *func)
                {
                    let owner = class_spans.owner_at(&site.caller, site.span);
                    if owner != &site.caller
                        && self.handed_on(site, Facts::Body).any(|state| {
                            closure.ask(&budget, state, holds, |(f, facts), next| {
                                next.extend(
                                    calls
                                        .of(f)
                                        .iter()
                                        .filter(|s| !s.worker_unstarted)
                                        .flat_map(|s| self.handed_on(s, facts)),
                                );
                            }) == Answer::Known(Rc::new(true))
                        })
                    {
                        changed_owners.push(owner.clone());
                    }
                }
            }
        }
        let mut out: Vec<FuncKey> = reached.into_iter().collect();
        out.extend(changed_owners);
        out
    }

    /// The functions whose calls reach one of `starts`, transitively, `starts` among them.
    fn reaching_any<'i>(
        &'i self,
        starts: impl IntoIterator<Item = &'i FuncKey>,
    ) -> FxHashSet<&'i FuncKey> {
        let mut out = FxHashSet::default();
        let budget = Budget::unmetered("tests reach");
        let next = |callee: &'i FuncKey, next: &mut Vec<&'i FuncKey>| {
            next.extend(self.reverse_call_graph.get(callee).into_iter().flatten());
        };
        // An unmetered walk ends known: the functions are recorded on the way.
        let _ = reach(&budget, starts, next, |caller| {
            out.insert(caller);
            Visit::<()>::Expand
        });
        out
    }

    /// The chain from the method `start`, whose final summary changes `self.<attr>`, down to
    /// the function whose own body makes the change: breadth first over calls on `self` that
    /// change it, to a method that changes it itself or that hands `self.<attr>` to a call
    /// changing it, followed down through [`Self::param_change_chain`].
    pub fn self_attr_chain(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        attr: &AttrKeyPath,
    ) -> ChangeChain {
        let runs_here = |site: &CallSite, callee: &EffectSummary| {
            self.delivery(site, callee)
                .is_some_and(|d| d.into == Facts::Body)
        };
        let found = self.nearest(
            calls,
            start,
            |site, callee| {
                site.recv_is_self
                    && callee.mutates_self_attrs.contains(attr)
                    && runs_here(site, callee)
            },
            |key, sites| {
                self.local_summary(key)
                    .is_some_and(|l| l.mutates_self_attrs.contains(attr))
                    || sites.iter().any(|s| self.hands_on(s, attr).is_some())
            },
        );
        // A function handing the object on: the hop into the callee, then the callee's chain.
        let changes_itself = |f: &FuncKey| {
            self.local_summary(f)
                .is_some_and(|l| l.mutates_self_attrs.contains(attr))
        };
        let through = found
            .changed_in
            .clone()
            .filter(|f| !changes_itself(f))
            .and_then(|f| {
                let path = self.file_of(&f)?;
                let sites = calls.of(&f).to_vec();
                let (site, (bc, j, what)) = sites
                    .iter()
                    .find_map(|s| Some((s, self.hands_on(s, attr)?)))?;
                let hop = CallHop {
                    caller: f.clone(),
                    callee: bc.callee.fqn(),
                    span: site.span,
                    path: path.to_path_buf(),
                };
                let below = self.param_change_chain(calls, &bc.callee, j, &what);
                let mut hops = found.hops.clone();
                hops.push(hop);
                hops.extend(below.hops);
                Some(ChangeChain {
                    hops,
                    changed_in: below.changed_in.or_else(|| Some(bc.callee.clone())),
                    param: below.param.or(Some(j)),
                    may_copy: below.may_copy,
                })
            });
        through.unwrap_or(found)
    }

    /// A callee of `site` handed `self.<attr>` of the calling method that changes it
    /// (`helper(self.items)`), with the parameter and the change its chain follows.
    fn hands_on<'s>(
        &self,
        site: &'s CallSite,
        attr: &AttrKeyPath,
    ) -> Option<(&'s BoundCallee, u8, ParamChange)> {
        site.project_callees().iter().find_map(|bc| {
            let callee = self.summary(&bc.callee).filter(|c| {
                self.delivery(site, c)
                    .is_some_and(|d| d.into == Facts::Body)
            })?;
            bc.params.iter().enumerate().take(64).find_map(|(j, o)| {
                let j = u8::try_from(j).expect("at most 64 parameters");
                let paths = callee.mutated_param_paths.get(&j)?;
                if o.rare().self_attr.as_deref() != Some(attr.attr.as_str()) {
                    return None;
                }
                // The argument is the attribute's object: changed itself, or a slot of it.
                let slot = callee
                    .inplace_param_slots
                    .get(&j)
                    .and_then(|slots| slots.first())
                    .filter(|_| !paths.contains(""));
                let what = slot.map_or(ParamChange::Itself, |s| ParamChange::InSlot(s.clone()));
                Some((bc, j, what))
            })
        })
    }

    /// The functions whose own body heki does not see all of ([`Self::own_body_unseen`]) among
    /// `start` and the callees whose facts run in it (in its body, or in what iterating its
    /// result runs), nearest first, each with the shortest chain to it: at most `limit`. A call
    /// cycle stopped at its recomputation budget is unknown as a whole: each of its functions is
    /// found itself.
    pub fn unknown_within(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        limit: usize,
    ) -> Vec<ChangeChain> {
        self.found_within(
            calls,
            start,
            |site, callee| self.delivery(site, callee).is_some(),
            |key, _| self.own_body_unseen(key),
            limit,
        )
    }

    /// Every function whose own body changes a module global (`cell` `None`) or the closure
    /// cell `cell`, or hands it to a callee that changes it, among `start` and the callees whose
    /// facts run in it and hand that change on, each with the shortest chain to it.
    pub fn state_changes(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        cell: Option<&CellChange>,
    ) -> Vec<ChangeChain> {
        let hands_on = |s: &EffectSummary| match cell {
            Some(c) => s.changes_cells().contains(c),
            None => s.changes_globals(),
        };
        self.found_within(
            calls,
            start,
            |site, callee| hands_on(callee) && self.delivery(site, callee).is_some(),
            |key, sites| {
                let own = self.local_summary(key).is_some_and(|local| {
                    local
                        .changed_state()
                        .iter()
                        .any(|(state, _)| state.is_change_of(cell))
                });
                own || self
                    .handed_changes(key, sites)
                    .iter()
                    .any(|h| h.state.is_change_of(cell))
            },
            usize::MAX,
        )
    }

    /// [`Self::handed_changes`] of the calls of `func`.
    pub fn handed_changes_of<'i>(
        &'i self,
        calls: &mut CallsByCaller<'i>,
        func: &FuncKey,
    ) -> Vec<HandedChange<'i>> {
        let sites = calls.of(func).to_vec();
        self.handed_changes(func, &sites)
    }

    /// The shared state `func`'s calls `sites` hand to a callee whose facts running there change
    /// that argument (`helper(CACHE)`, `REGISTRY.add(x)`): the propagation of
    /// `SharedStateFacts::handed`, call by call.
    fn handed_changes<'s>(
        &'s self,
        func: &FuncKey,
        sites: &[&'s CallSite],
    ) -> Vec<HandedChange<'s>> {
        let Some(local) = self
            .local_summary(func)
            .filter(|l| l.shared_state.is_some())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for &site in sites {
            for (ci, bc) in site.project_callees().iter().enumerate() {
                let facts = self
                    .summary(&bc.callee)
                    .and_then(|callee| callee.facts(self.delivery(site, callee)?.from));
                for h in local.handed_at(site.span, ci) {
                    if facts.is_some_and(|f| f.changes_argument(h.param)) {
                        out.push(HandedChange {
                            site,
                            callee: bc,
                            param: h.param,
                            state: &h.state,
                        });
                    }
                }
            }
        }
        out
    }

    /// The nearest function, among `start` and the callees whose facts run in it, whose own
    /// typed writes include one on an object that none of its parameters is and that it does
    /// not construct: with typed writes left where they are made, its callers do not see it.
    pub fn first_object_write(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
    ) -> ChangeChain {
        self.nearest(
            calls,
            start,
            |site, callee| self.delivery(site, callee).is_some(),
            |key, _| {
                self.local_summary(key).is_some_and(|local| {
                    local
                        .typed_field_write_sites
                        .iter()
                        .any(|w| w.obj_params == 0 && !w.fresh)
                })
            },
        )
    }

    /// The summary of `func` before propagation (its own body's facts).
    pub fn local_summary(&self, func: &FuncKey) -> Option<&EffectSummary> {
        let path = self.file_of(func)?;
        self.files[path].local_functions.get(func).map(|s| &**s)
    }

    /// Breadth first from `start` over the calls `enters` accepts (given the site and the
    /// callee's final summary), the first function `found` accepts, with the hops to it (an
    /// empty chain without `changed_in` when there is none).
    fn nearest(
        &self,
        calls: &mut CallsByCaller<'_>,
        start: &FuncKey,
        enters: impl Fn(&CallSite, &EffectSummary) -> bool,
        found: impl Fn(&FuncKey, &[&CallSite]) -> bool,
    ) -> ChangeChain {
        self.found_within(calls, start, enters, found, 1)
            .pop()
            .unwrap_or_default()
    }

    /// Breadth first from `start` over the calls `enters` accepts, each function `found`
    /// accepts with the shortest hops to it, in the order reached: the first `limit`. Each
    /// function is entered once.
    fn found_within<'i>(
        &self,
        calls: &mut CallsByCaller<'i>,
        start: &FuncKey,
        enters: impl Fn(&CallSite, &EffectSummary) -> bool,
        found: impl Fn(&FuncKey, &[&CallSite]) -> bool,
        limit: usize,
    ) -> Vec<ChangeChain> {
        let (start, _) = calls
            .index
            .func_files
            .get_key_value(start)
            .expect("walks start at summarized functions");
        let calls = RefCell::new(calls);
        // The hop into each function from the first function listing it: the nearest one.
        let mut into: FxHashMap<&'i FuncKey, (&'i FuncKey, CallHop)> = FxHashMap::default();
        let mut reached: Vec<&'i FuncKey> = Vec::new();
        let _ = reach_breadth_first::<_, ()>(
            &Budget::unmetered("found_within"),
            [start],
            |func, next| {
                let path = self
                    .file_of(func)
                    .expect("functions reached are summarized");
                for &site in calls.borrow_mut().of(func) {
                    for bc in site.project_callees() {
                        if self
                            .summary(&bc.callee)
                            .is_some_and(|callee| enters(site, callee))
                        {
                            into.entry(&bc.callee).or_insert_with(|| {
                                let hop = CallHop {
                                    caller: func.clone(),
                                    callee: bc.callee.fqn(),
                                    span: site.span,
                                    path: path.to_path_buf(),
                                };
                                (func, hop)
                            });
                            next.push(&bc.callee);
                        }
                    }
                }
            },
            |func| {
                if !found(func, calls.borrow_mut().of(func)) {
                    return Visit::Expand;
                }
                reached.push(func);
                if reached.len() == limit {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        let chain_to = |func: &FuncKey| {
            let mut hops = Vec::new();
            let mut at = func;
            while at != start {
                let (caller, hop) = &into[at];
                hops.push(hop.clone());
                at = caller;
            }
            hops.reverse();
            ChangeChain {
                hops,
                changed_in: Some(func.clone()),
                param: None,
                may_copy: false,
            }
        };
        reached.into_iter().map(chain_to).collect()
    }
}

/// Non-overlapping class-statement spans of one file for O(log N) owner lookup.
struct ClassSpanIndex<'a> {
    segments: Vec<(u32, u32, &'a FuncKey)>,
}

impl<'a> ClassSpanIndex<'a> {
    fn new(owners: &'a [crate::ClassOwner]) -> Self {
        if owners.is_empty() {
            return Self {
                segments: Vec::new(),
            };
        }
        let mut sorted: Vec<_> = owners.iter().collect();
        sorted.sort_unstable_by_key(|c| (c.span.start, std::cmp::Reverse(c.span.end)));
        let mut segments = Vec::with_capacity(sorted.len() * 2);
        let mut open: Vec<(u32, &'a FuncKey)> = Vec::new();
        let mut cursor = 0u32;
        for owner in sorted {
            let closed = open
                .iter()
                .rev()
                .take_while(|&&(end, _)| end <= owner.span.start)
                .count();
            for (end, class) in open.drain(open.len() - closed..).rev() {
                if cursor < end {
                    segments.push((cursor, end, class));
                    cursor = end;
                }
            }
            if let Some(&(_, class)) = open.last()
                && cursor < owner.span.start
            {
                segments.push((cursor, owner.span.start, class));
            }
            cursor = cursor.max(owner.span.start);
            open.push((owner.span.end, &owner.class));
        }
        for (end, class) in open.into_iter().rev() {
            if cursor < end {
                segments.push((cursor, end, class));
                cursor = end;
            }
        }
        Self { segments }
    }

    fn owner_at<'f>(&self, func: &'f FuncKey, span: heki_ast::Span) -> &'f FuncKey
    where
        'a: 'f,
    {
        if func.qualname != "<module>" || self.segments.is_empty() {
            return func;
        }
        let idx = self
            .segments
            .partition_point(|&(start, _, _)| start <= span.start);
        idx.checked_sub(1)
            .and_then(|i| {
                let (_, end, class) = self.segments[i];
                (span.end <= end).then_some(class)
            })
            .unwrap_or(func)
    }
}

#[cfg(test)]
mod class_span_index_tests {
    use super::*;
    use heki_ast::Span;

    #[test]
    fn resolves_nested_and_sibling_class_owners() {
        let key = |q: &str| FuncKey {
            module: "m".to_owned(),
            qualname: q.to_owned(),
        };
        let module = key("<module>");
        let owners = [
            crate::ClassOwner {
                span: Span { start: 0, end: 100 },
                class: key("Outer"),
            },
            crate::ClassOwner {
                span: Span { start: 20, end: 60 },
                class: key("Outer.Inner"),
            },
            crate::ClassOwner {
                span: Span { start: 70, end: 90 },
                class: key("Outer.Sibling"),
            },
        ];
        let index = ClassSpanIndex::new(&owners);
        assert_eq!(
            index
                .owner_at(&module, Span { start: 10, end: 15 })
                .qualname,
            "Outer"
        );
        assert_eq!(
            index
                .owner_at(&module, Span { start: 30, end: 35 })
                .qualname,
            "Outer.Inner"
        );
        assert_eq!(
            index
                .owner_at(&module, Span { start: 65, end: 68 })
                .qualname,
            "Outer"
        );
        assert_eq!(
            index
                .owner_at(&module, Span { start: 75, end: 80 })
                .qualname,
            "Outer.Sibling"
        );
        assert_eq!(
            index
                .owner_at(&module, Span { start: 95, end: 99 })
                .qualname,
            "Outer"
        );
        assert_eq!(
            index
                .owner_at(
                    &module,
                    Span {
                        start: 105,
                        end: 110
                    }
                )
                .qualname,
            "<module>"
        );
        let f = key("f");
        assert_eq!(
            index.owner_at(&f, Span { start: 30, end: 35 }).qualname,
            "f"
        );
    }
}
