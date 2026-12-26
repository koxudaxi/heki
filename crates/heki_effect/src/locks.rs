//! The non-reentrant locks a function takes (`EFF109`).
//!
//! A lock is named by where the function reaches it ([`ObjRef`]): an attribute of a parameter
//! (`self._lock`), a module global (`_LOCK`, `locks._LOCK`), or a variable of an enclosing
//! function that closures capture. An
//! acquisition is a `with` or `async with` over an instance of a catalog class flagged
//! `non_reentrant_lock`, an awaited `acquire()` of one, or a blocking `acquire()` the catalog
//! lists. [`LockFacts::acquires`] holds the function's own acquisitions and those of the calls
//! that run in its body on its own thread or task, in the function's names: a callee's
//! parameter becomes the caller's argument; a global and a cell stay what they are. A call that
//! only creates a coroutine or a generator, a function run on a worker thread, and a callable
//! handed to code heki does not follow take nothing at the call.
//!
//! A name is the same object on both sides only while nothing binds it again: a function that
//! may bind a name ([`LockFacts::rebinds`] for a global or a closure variable,
//! `EffectSummary::mutated_param_paths` for an attribute of a parameter), itself or through its
//! calls, takes no lock under that name for its callers, and a holder that binds it, or calls
//! such a function, no longer holds what the name reaches. The tests of state on every path to
//! an acquisition ([`StateTests`]) are those of the acquiring function and of every function on
//! the way from the holder's call: each call site keeps the tests on every path to it.
//!
//! The exact tier asks for more (`heki_rules::premises`): an acquisition the function attempts
//! whenever it returns normally ([`LockAcquire::on_every_return`]), itself or through calls
//! whose every implementation does ([`crate::ProjectIndex::site_must_take`]), and no lock given
//! back under its name where the function did not take it ([`LockFacts::gives_back`]): a helper
//! that releases its caller's lock, or another thread's signal.

mod reached;

use crate::guards;
use crate::held::{Acquisitions, Change};
use crate::ownership::Live;
use crate::resolver::{TypeCtx, Val};
use crate::{
    BoundCallee, CallHop, CallSite, EffectGuards, EffectSummary, FuncKey, InputGuard, SharedChain,
    SharedHop,
};
use crate::{callgraph, owned_chain};
use heki_ast::Span;
use heki_ir::small::{SmallMap, SmallSet};
use heki_ir::walk::{Answer, FnShape};
use heki_ir::{
    BlockId, ConstLiteral, DominatorTree, Inst, InstKind, IrFunction, Terminator, UnaryOpKind,
    VarId,
};
use heki_kb::ExecEffectKind;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

pub use reached::Reached;

/// In [`LockFacts::gives_back`]: a lock handed on that no name reaches. It may be any lock.
pub const ANY_LOCK: ObjRef = ObjRef::Global(String::new());

/// An object a function reaches from its inputs or from state that outlives its calls.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ObjRef {
    /// Parameter `param` itself (`None`), or its attribute `attr` (`self._lock`).
    Param { param: u8, attr: Option<String> },
    /// A module global, by its fully qualified name (`pkg.locks._LOCK`), read by its name or
    /// on its module.
    Global(String),
    /// The variable `name` of the function `owner` (fully qualified) that its closures capture.
    Cell { owner: String, name: String },
}

impl ObjRef {
    /// The same object in the names of a caller whose call binds the callee's parameters as
    /// `bc` says (`None`: the caller has no name for it).
    pub fn through(&self, bc: &BoundCallee) -> Option<ObjRef> {
        match self {
            Self::Param { param, attr } => {
                let (p, outer) = bc.params.get(usize::from(*param))?.param.as_ref()?;
                match (outer, attr) {
                    (None, attr) => Some(Self::Param {
                        param: *p,
                        attr: attr.clone(),
                    }),
                    (Some(a), None) => Some(Self::Param {
                        param: *p,
                        attr: Some(a.clone()),
                    }),
                    (Some(_), Some(_)) => None,
                }
            }
            Self::Global(_) | Self::Cell { .. } => Some(self.clone()),
        }
    }

    /// How the code of `f` names the object: `self._lock`, `_LOCK`, `lock`.
    pub fn name_in(&self, f: &IrFunction) -> String {
        match self {
            Self::Param { param, attr } => {
                let p = f
                    .params
                    .get(usize::from(*param))
                    .map_or("?", |p| p.name.as_str());
                match attr {
                    Some(a) => format!("{p}.{a}"),
                    None => p.to_owned(),
                }
            }
            Self::Global(fqn) => fqn.clone(),
            Self::Cell { name, .. } => name.clone(),
        }
    }
}

/// One lock a function takes ([`LockFacts::acquires`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockAcquire {
    /// The lock's catalog class (`threading.Lock`).
    pub class: String,
    /// The calls from the function to the acquisition, then the acquisition itself: a hop from
    /// the acquiring function to the lock's class, at the `with` item or the `acquire()` call.
    pub chain: SharedChain,
    /// Tests of the function's inputs that every acquisition needs (`guards`; `once_per` is
    /// never set): a call whose argument decides one against it takes nothing.
    pub guards: EffectGuards,
    /// The tests of state on every path to every acquisition, in the acquiring function and in
    /// the functions on the way to it; open past the most tests kept, where every test may be
    /// one.
    pub tests: Answer<OwnerTests>,
    /// The function attempts the acquisition whenever it returns normally: its own at a point
    /// every normal return has passed, or through a call it has made whenever it returns, whose
    /// every implementation attempts it whenever it returns (`chain` is then that way). Never
    /// for a name the function may give back ([`LockFacts::gives_back`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_every_return: bool,
}

/// The tests of state on the way to the acquisitions of one lock. Code changing one of them
/// before it gets there may keep it from taking the lock.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerTests {
    /// For a lock held by a parameter (`self._lock`): the attributes of that object tested
    /// (`if self._closed: return`).
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub attrs: SmallSet<String>,
    /// For a lock held by a parameter: the project methods called on that object whose result
    /// is tested (`if self._owns_lock(): return`); what they read counts as tested.
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub calls: SmallSet<FuncKey>,
    /// The module globals (fully qualified) tested (`if _LIB is not None: return _LIB`).
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub globals: SmallSet<String>,
}

impl LockAcquire {
    /// Whether this is `theirs` with the hops of `leads` in front of its chain.
    fn is_behind(&self, leads: [&[SharedHop]; 2], theirs: &Self) -> bool {
        let Self {
            class,
            chain,
            guards,
            tests,
            on_every_return,
        } = theirs;
        self.on_every_return == *on_every_return
            && (self.chain.iter()).eq(leads.into_iter().flatten().chain(chain))
            && self.class == *class
            && self.guards == *guards
            && self.tests == *tests
    }

    /// Copy with every source location zeroed (Early Cutoff).
    pub(crate) fn without_locations(&self) -> Self {
        let mut out = self.clone();
        crate::zero_hop_spans(&mut out.chain);
        out
    }
}

/// A function's `EFF109` facts (`EffectSummary::locks`; computed only while the rule runs,
/// `OptInFacts::locks`, and `rebinds` while `EFF110` does too). Both are propagated to callers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockFacts {
    /// The locks the function takes when its body runs, itself or through the calls that run
    /// there on its thread or task, in its own names.
    #[serde(default, skip_serializing_if = "Reached::is_empty")]
    pub acquires: Reached<LockAcquire>,
    /// The module globals and closure variables the function may bind or delete, itself or
    /// through its calls. The attributes of parameters it may bind are in
    /// `EffectSummary::mutated_param_paths`.
    #[serde(default, skip_serializing_if = "Reached::is_empty")]
    pub rebinds: Reached<()>,
    /// The locks the function may give back where it has not taken them, itself or through the
    /// calls it makes and the threads and tasks it starts, in its own names or as [`ANY_LOCK`]
    /// ([`unheld_releases`]): a helper releasing its caller's lock, or a signal to another thread.
    /// A caller holding one no longer certainly holds it after the call, and the function takes
    /// none of them on every return.
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub gives_back: SmallSet<ObjRef>,
}

pub(crate) static NO_LOCK_FACTS: LazyLock<LockFacts> = LazyLock::new(LockFacts::default);

impl LockFacts {
    /// The function may give back `lock`, which it then takes on no return.
    pub(crate) fn give_back(&mut self, lock: ObjRef) {
        if let Some(acq) = self.acquires.own_mut().get_mut(&lock) {
            acq.on_every_return = false;
        }
        self.gives_back.insert(lock);
    }

    /// Copy with every source location zeroed (Early Cutoff).
    pub(crate) fn without_locations(&self) -> Self {
        Self {
            acquires: Reached::of(
                (self.acquires.iter())
                    .map(|(lock, acq)| (lock.clone(), acq.without_locations()))
                    .collect(),
            ),
            rebinds: self.rebinds.clone(),
            gives_back: self.gives_back.clone(),
        }
    }

    /// Add the facts of `other`: its acquisitions ([`add_acquisition`]), what it binds, and
    /// what it gives back, under whose names no lock is taken on every return any more.
    pub(crate) fn absorb(&mut self, other: LockFacts) {
        let acquires = self.acquires.own_mut();
        for (lock, acq) in other.acquires.iter() {
            add_acquisition(acquires, lock.clone(), acq);
        }
        self.rebinds.join(&other.rebinds);
        self.gives_back.extend(other.gives_back);
        for lock in &self.gives_back {
            if let Some(acq) = acquires.get_mut(lock) {
                acq.on_every_return = false;
            }
        }
    }
}

/// Whether the function with facts `facts` may bind the name `lock` (its own names): then the
/// lock its body takes (or the object it uses, `EFF110`) under that name may be another object
/// than the one the name reached at the call.
pub fn may_rebind(facts: &crate::EffectSummary, lock: &ObjRef) -> bool {
    match lock {
        ObjRef::Param {
            param,
            attr: Some(attr),
        } => facts
            .mutated_param_paths
            .get(param)
            .is_some_and(|paths| paths.contains(attr)),
        ObjRef::Param { attr: None, .. } => false,
        ObjRef::Global(_) | ObjRef::Cell { .. } => facts.lock_facts().rebinds.contains(lock),
    }
}

/// The locks the function with facts `facts`, called as `bc` binds it, may give back
/// ([`LockFacts::gives_back`]), in the caller's names. [`ANY_LOCK`] is one the caller has no name
/// for: a lock it hands over, itself or in an object made for the call (`with Unlock(LOCK)`).
pub(crate) fn given_back<'f>(
    facts: &'f EffectSummary,
    bc: &'f BoundCallee,
) -> impl Iterator<Item = ObjRef> + 'f {
    let made = |p: u8| (bc.params.get(usize::from(p))).is_some_and(|arg| arg.fresh);
    (facts.lock_facts().gives_back.iter()).filter_map(move |lock| {
        let any = matches!(lock, ObjRef::Param { param, attr } if attr.is_none() || made(*param));
        lock.through(bc).or(any.then_some(ANY_LOCK))
    })
}

/// Whether that function may give back `lock` (its own name).
pub fn may_give_back(facts: &EffectSummary, bc: &BoundCallee, lock: &ObjRef) -> bool {
    given_back(facts, bc).any(|given| given == ANY_LOCK || Some(given) == lock.through(bc))
}

/// Whether `f` calls a method `release`: without one it gives no lock back
/// ([`unheld_releases`]).
pub fn calls_release(f: &IrFunction) -> bool {
    (f.blocks.iter().flat_map(|b| &b.insts))
        .any(|i| matches!(&i.kind, InstKind::MethodCall { method, .. } if method == "release"))
}

/// The locks `steps` (of a function of shape `shape`) give back where the function does not
/// hold them by its own acquisitions, at each `release()` a run reaches.
pub fn unheld_releases(shape: &FnShape<'_>, steps: &LockSteps) -> Vec<ObjRef> {
    let mut out = Vec::new();
    if steps.releases.is_empty() {
        return out;
    }
    let entry = crate::held::at_entry(shape, steps.taken.len(), |b, i| steps.changes.get(&(b, i)));
    let reached = entry
        .into_iter()
        .enumerate()
        .filter_map(|(b, s)| Some((BlockId(b as u32), s?)));
    for (bb, mut state) in reached {
        for i in 0..shape.f.block(bb).insts.len() {
            if let Some(lock) = steps.releases.get(&(bb, i))
                && !state.ones().any(|k| steps.taken.item(k).lock == *lock)
                && !out.contains(lock)
            {
                out.push(lock.clone());
            }
            state.apply(steps.changes.get(&(bb, i)));
        }
    }
    out
}

/// Add one more acquisition of `lock`: the guards, tests, and calls every acquisition needs,
/// whether one is attempted on every return, and the shortest chain of those that are, if any.
pub(crate) fn add_acquisition(
    acquires: &mut SmallMap<ObjRef, LockAcquire>,
    lock: ObjRef,
    acq: LockAcquire,
) {
    match acquires.get_mut(&lock) {
        None => {
            acquires.insert(lock, acq);
        }
        Some(cur) => {
            cur.guards.inputs.retain(|g| acq.guards.inputs.contains(g));
            // The tests on the way to every acquisition: an open answer stands for every test,
            // so the other acquisition's tests are the common ones.
            cur.tests = match (std::mem::replace(&mut cur.tests, Answer::Open), acq.tests) {
                (Answer::Known(mut a), Answer::Known(b)) => {
                    a.attrs.retain(|x| b.attrs.contains(x));
                    a.calls.retain(|k| b.calls.contains(k));
                    a.globals.retain(|g| b.globals.contains(g));
                    Answer::Known(a)
                }
                (Answer::Open, other) | (other, Answer::Open) => other,
            };
            let shorter = acq.chain.len() < cur.chain.len();
            if (acq.on_every_return, shorter) > (cur.on_every_return, false) {
                cur.chain = acq.chain;
                cur.class = acq.class;
            }
            cur.on_every_return |= acq.on_every_return;
        }
    }
}

/// What one acquisition of a callee becomes in the caller at `site` (bound by `bc`): the lock
/// in the caller's names, with the call in front of its chain and the guards mapped across the
/// call. `None` when the callee runs on a worker thread, the caller has no name for the lock,
/// or an argument decides a guard against the acquisition. `own_writes` are the caller's own
/// writes of its parameters' attributes: a test of one of those is no guard on its input.
#[allow(clippy::too_many_arguments)]
pub(crate) fn through_call(
    site: &CallSite,
    bc: &BoundCallee,
    lock: &ObjRef,
    acq: LockAcquire,
    lead: &[SharedHop],
    rewrite: bool,
    own_writes: &SmallMap<u8, SmallSet<String>>,
    capacities: &crate::capacity::ParamCapacities,
) -> Option<(ObjRef, LockAcquire)> {
    if site.runner.on_worker() {
        return None;
    }
    let mapped = lock.through(bc)?;
    let resets = guards::ResetLoops::default();
    let mut through =
        guards::through_call(site, bc, Some(&acq.guards), None, capacities, &[], resets)?;
    through.guards.once_per = None;
    through.guards.forced = crate::MayGiven::default();
    through.guards.retain_inputs(|g| !assigned(g, own_writes));
    Some((
        mapped,
        LockAcquire {
            class: acq.class,
            chain: callgraph::extend_chain(lead, &acq.chain, rewrite),
            guards: through.guards,
            tests: acq.tests,
            // Whether every implementation of the call attempts it is the site's question
            // (`ProjectIndex::site_must_take`).
            on_every_return: false,
        },
    ))
}

/// The locks the function attempts to take whenever it returns normally through the project
/// calls that have returned whenever it returns ([`crate::OnEveryReturn::returned`]): each
/// lock that every implementation of such a call attempts whenever it returns
/// ([`crate::ProjectIndex::site_must_takes`]), unless the function may give it back
/// ([`LockFacts::gives_back`]). A name bound to two definitions gains nothing, as for
/// `callgraph::must_through_calls`.
pub(crate) fn must_takes_through_calls(
    index: &crate::ProjectIndex,
    sites: &[(PathBuf, usize)],
    s: &mut EffectSummary,
) {
    if s.must_exec.as_ref().is_some_and(|m| m.bound_twice) {
        return;
    }
    let Some(facts) = s.locks.as_deref_mut().filter(|f| !f.acquires.is_empty()) else {
        return;
    };
    // Per lock, the shortest chain of the calls that take it on every return.
    let mut found: SmallMap<_, LockAcquire> = SmallMap::new();
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        if site.project_callees().is_empty() || !site.on_every_return.returned {
            continue;
        }
        for (lock, taken) in index.site_must_takes(path, site) {
            if (found.get(&lock)).is_none_or(|b| taken.chain.len() < b.chain.len()) {
                found.insert(lock, taken);
            }
        }
    }
    found.retain(|lock, _| !facts.gives_back.contains(lock));
    let acquires = facts.acquires.own_mut();
    for (lock, taken) in found {
        // The call's own transfer added the acquisition, in the same names.
        let Some(acq) = acquires.get_mut(&lock).filter(|acq| !acq.on_every_return) else {
            continue;
        };
        *acq = LockAcquire {
            guards: std::mem::take(&mut acq.guards),
            tests: std::mem::replace(&mut acq.tests, Answer::Open),
            ..taken
        };
    }
}

/// Where a function's calls take locks from: the acquisitions of each callee behind the hops of
/// its call, those that reach the function's body and those that reach its result.
pub(crate) type TakenFrom<'i> = [Vec<(SharedChain, &'i Reached<LockAcquire>)>; 2];

/// Hold the acquisitions of `s` as its callees hold them ([`Reached::share`]).
pub(crate) fn share_acquisitions(s: &mut EffectSummary, [body, result]: TakenFrom<'_>) {
    let iterated = (s.iterated.as_deref_mut()).and_then(|i| i.locks.as_deref_mut());
    for (facts, callees) in [(s.locks.as_deref_mut(), body), (iterated, result)] {
        if let Some(facts) = facts.filter(|_| !callees.is_empty()) {
            facts.acquires.share(callees);
        }
    }
}

/// Add to the caller's facts `t` the locks a callee may give back ([`given_back`]).
pub(crate) fn add_given_back(t: &mut EffectSummary, facts: &EffectSummary, bc: &BoundCallee) {
    for lock in given_back(facts, bc) {
        t.lock_facts_mut().give_back(lock);
    }
}

/// A guard on an attribute the function assigns itself.
fn assigned(g: &InputGuard, own_writes: &SmallMap<u8, SmallSet<String>>) -> bool {
    g.subject.attr.as_ref().is_some_and(|a| {
        own_writes
            .get(&g.subject.param)
            .is_some_and(|paths| paths.contains(a))
    })
}

/// One lock the callees of a call site take there ([`crate::ProjectIndex::site_locks`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteLock {
    /// The lock, in the names of the site's caller.
    pub lock: ObjRef,
    /// Starts with the hop of this call site; ends at the acquisition.
    pub chain: Vec<CallHop>,
    pub class: String,
    /// [`LockAcquire::tests`].
    pub tests: Answer<OwnerTests>,
}

impl crate::ProjectIndex {
    /// The locks the project callees of `site` (in file `path`) take in its caller's body, on
    /// the caller's thread or task ([`Self::delivery`]), in the caller's names; not one taken
    /// under a name the callee may bind first ([`may_rebind`]) or give back ([`may_give_back`]).
    pub fn site_locks(&self, path: &Path, site: &CallSite) -> Vec<SiteLock> {
        let mut out = Vec::new();
        for bc in site.project_callees() {
            let Some((callee, d, facts)) = self.summary(&bc.callee).and_then(|callee| {
                let d = self
                    .delivery(site, callee)
                    .filter(|d| d.into == crate::Facts::Body)?;
                Some((callee, d, callee.facts(d.from)?))
            }) else {
                continue;
            };
            let lead = callgraph::lead_hops(site, path, &bc.callee, d.via);
            let rewrite = callgraph::rewrites(callee, d.from);
            for (lock, acq) in facts.lock_facts().acquires.iter() {
                if may_rebind(facts, lock) || may_give_back(facts, bc, lock) {
                    continue;
                }
                let Some((lock, acq)) = through_call(
                    site,
                    bc,
                    lock,
                    acq,
                    &lead,
                    rewrite,
                    &SmallMap::new(),
                    &self.param_capacities,
                ) else {
                    continue;
                };
                out.push(SiteLock {
                    lock,
                    chain: owned_chain(&acq.chain),
                    class: acq.class,
                    tests: acq.tests,
                });
            }
        }
        out
    }

    /// The acquisitions (in the caller's names) that every implementation the call at
    /// `site` (in file `path`) can run attempts whenever it returns normally: the steps of
    /// "Every implementation" that [`callgraph::site_must_chain`] takes for an effect. The call
    /// runs its targets there, on the caller's thread or task; they are every implementation it
    /// can run ([`CallSite::complete`]); each but an abstract method (which never runs) runs its
    /// body at the call, as written (no decorator that may replace it, its name bound once);
    /// and each attempts the acquisition under that name whenever it returns
    /// ([`LockAcquire::on_every_return`]), under no name it may bind or give back. The first
    /// target's acquisitions, with the call in front of their chains; none when a step fails or
    /// no target runs.
    pub fn site_must_takes(&self, path: &Path, site: &CallSite) -> SmallMap<ObjRef, LockAcquire> {
        let mut every: Option<SmallMap<ObjRef, LockAcquire>> = None;
        for target in self.must_targets(path, site).unwrap_or_default() {
            let callgraph::MustTarget {
                bc,
                facts,
                lead,
                rewrite,
            } = target;
            let mut taken = SmallMap::new();
            for (n, acq) in facts.lock_facts().acquires.iter() {
                if !acq.on_every_return || may_rebind(facts, n) || may_give_back(facts, bc, n) {
                    continue;
                }
                let caps = &self.param_capacities;
                let writes = SmallMap::new();
                if let Some((mapped, mut acq)) =
                    through_call(site, bc, n, acq, &lead, rewrite, &writes, caps)
                {
                    acq.on_every_return = true;
                    taken.entry(mapped).or_insert(acq);
                }
            }
            match &mut every {
                Some(every) => every.retain(|lock, _| taken.contains_key(lock)),
                None => every = Some(taken),
            }
        }
        every.unwrap_or_default()
    }

    /// The acquisition of `lock` among [`Self::site_must_takes`].
    pub fn site_must_take(
        &self,
        path: &Path,
        site: &CallSite,
        lock: &ObjRef,
    ) -> Option<LockAcquire> {
        self.site_must_takes(path, site).remove(lock)
    }

    /// The names of the caller of `site` that its project callees may bind ([`may_rebind`]) or
    /// give a lock back under ([`may_give_back`]), in the caller's names: an attribute of a
    /// parameter, a module global, a closure variable. A lock held under one of them may not be
    /// held after the call.
    pub fn site_rebinds(&self, site: &CallSite) -> Vec<ObjRef> {
        let callees = site
            .project_callees()
            .iter()
            .filter_map(|bc| Some((bc, self.summary(&bc.callee)?)));
        callees
            .flat_map(|(bc, callee)| {
                let attrs = callee
                    .mutated_param_paths
                    .iter()
                    .flat_map(|(param, paths)| {
                        (paths
                            .iter()
                            .filter(|a| !a.is_empty() && *a != crate::ELEMENTS_PATH))
                        .map(|a| ObjRef::Param {
                            param: *param,
                            attr: Some(a.clone()),
                        })
                    });
                let rebinds = &callee.lock_facts().rebinds;
                let names = attrs.chain(rebinds.iter().map(|(name, ())| name.clone()));
                names
                    .filter_map(|name| name.through(bc))
                    .chain(given_back(callee, bc))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

/// The names an instruction binds, for [`lock_steps`].
type Rebound<'r> = &'r dyn Fn(&Inst) -> Vec<ObjRef>;

/// What an acquisition holds: the lock and its class.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub lock: ObjRef,
    pub class: String,
}

/// A function's lock acquisitions, what each instruction does to them, and the lock each
/// acquiring instruction takes (also one a `finally` copy takes again) and each `release()`
/// gives back.
pub struct LockSteps {
    pub taken: Acquisitions<Taken>,
    pub changes: FxHashMap<(BlockId, usize), Change>,
    pub takes: FxHashMap<(BlockId, usize), ObjRef>,
    pub releases: FxHashMap<(BlockId, usize), ObjRef>,
}

/// The lock acquisitions of `f` (the function `key`) in the blocks a run reaches, and what
/// each instruction does to them: a `with` or an `acquire()` takes one, a `release()` gives
/// back the acquisitions of its lock, an `ExitWith` those of its `with` statement, and an
/// instruction binding the name of a lock those of that name, which no longer reaches the held
/// object: `rebound` gives the names an instruction binds ([`rebound_name`]) and its calls may
/// bind (`ProjectIndex::site_rebinds`), empty where only whether a lock is held matters. `None`
/// asks what `f` gives back: a value whose class heki cannot tell may then be a lock (of the class
/// `""`), and one no name reaches is [`ANY_LOCK`].
pub fn lock_steps<'i>(
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    key: &FuncKey,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    live: &Live,
    rebound: Option<Rebound<'_>>,
) -> LockSteps {
    let class_of = |v: VarId| {
        let known = |c: &String| tcx.project.protocol(c).is_none();
        let other = matches!(types.get(&v), Some(Val::Inst(c, _)) if known(c));
        lock_class(tcx, f, types, def, v)
            .or_else(|| (rebound.is_none() && !other).then(String::new))
    };
    let named = |v: VarId| {
        let class = class_of(v)?;
        let any = (rebound.is_none() && !class.is_empty()).then_some(ANY_LOCK);
        Some((class, obj_ref(tcx, f, key, types, def, v).or(any)?))
    };
    let mut steps = LockSteps {
        taken: Acquisitions::default(),
        changes: FxHashMap::default(),
        takes: FxHashMap::default(),
        releases: FxHashMap::default(),
    };
    let mut bound = Vec::new();
    for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
        for (i, inst) in bb.insts.iter().enumerate() {
            match lock_step(tcx, &inst.kind, def, &class_of) {
                Some(LockStep::Acquire(v)) => {
                    let Some((class, lock)) = named(v) else {
                        continue;
                    };
                    let mgr = matches!(inst.kind, InstKind::EnterWith { .. }).then_some(v);
                    let taken = Taken {
                        lock: lock.clone(),
                        class,
                    };
                    let k = steps.taken.add(inst.span, mgr, taken);
                    steps.changes.insert((bb.id, i), Change::Take(k));
                    steps.takes.insert((bb.id, i), lock);
                }
                Some(LockStep::Release(v)) => {
                    if let Some((_, lock)) = named(v) {
                        steps.releases.insert((bb.id, i), lock);
                    }
                }
                None => {
                    let names = rebound.map_or_else(Vec::new, |names| names(inst));
                    if !names.is_empty() {
                        bound.push(((bb.id, i), names));
                    }
                }
            }
        }
    }
    for (at, names) in bound {
        let any = (names.contains(&ANY_LOCK)).then_some(Change::Suspend(None));
        let named = || Change::Give(steps.taken.released(|t| names.contains(&t.lock)));
        steps.changes.insert(at, any.unwrap_or_else(named));
    }
    for bb in &f.blocks {
        for (i, inst) in bb.insts.iter().enumerate() {
            if let InstKind::ExitWith { mgr, .. } = inst.kind {
                let given = steps.taken.exited(mgr, inst.span);
                steps.changes.insert((bb.id, i), Change::Give(given));
            }
        }
    }
    for (at, lock) in &steps.releases {
        let given = steps.taken.released(|t| t.lock == *lock);
        steps.changes.insert(*at, Change::Give(given));
    }
    steps
}

/// The name an instruction of `f` (the function `key`) binds or deletes, as [`obj_ref`] names
/// objects: an attribute of a parameter or of a module, a module global, or a variable that
/// closures capture (in the function binding it, or `nonlocal`).
pub fn rebound_name<'i>(
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    key: &FuncKey,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    kind: &InstKind,
) -> Option<ObjRef> {
    let own_cell = |name: &str| {
        f.captured_vars
            .iter()
            .any(|c| c == name)
            .then(|| ObjRef::Cell {
                owner: key.fqn(),
                name: name.to_owned(),
            })
    };
    match kind {
        InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
            let obj = through_copies(def, *obj);
            if let Some(param) = f.params.iter().take(64).position(|p| p.var == obj) {
                return Some(ObjRef::Param {
                    param: u8::try_from(param).ok()?,
                    attr: Some(attr.clone()),
                });
            }
            match types.get(&obj) {
                Some(Val::Ref(fqn)) => Some(ObjRef::Global(
                    tcx.project.canonical(&format!("{fqn}.{attr}")),
                )),
                _ => None,
            }
        }
        InstKind::StoreGlobal { name, .. }
        | InstKind::Delete {
            name, global: true, ..
        } => Some(ObjRef::Global(tcx.global_fqn(name))),
        InstKind::StoreDeref { name, .. } | InstKind::Delete { name, .. } => {
            match tcx.captured(f, name) {
                Some((owner, _)) => Some(ObjRef::Cell {
                    owner,
                    name: name.clone(),
                }),
                None => own_cell(name),
            }
        }
        // Reading a captured variable, or the cell of one of the function's own, binds nothing.
        InstKind::LoadDeref { .. } | InstKind::LoadCell { .. } => None,
        _ => own_cell(f.var_name(kind.dst()?)?),
    }
}

/// How an instruction takes or gives back a lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockStep {
    /// `with lock:` / `async with lock:`, `await lock.acquire()`, a blocking `lock.acquire()`.
    Acquire(VarId),
    /// `lock.release()`.
    Release(VarId),
}

/// The lock step of `kind`, when its value is a non-reentrant lock (`class_of` gives the
/// catalog class of a value, [`lock_class`]). A sync `acquire()` counts only where the catalog
/// says it blocks (`threading.Lock.acquire`) and its arguments normalize to `blocking=True,
/// timeout=-1` ([`acquisition`]): a timeout or
/// `blocking=False` returns.
pub fn lock_step<'i>(
    tcx: &TypeCtx<'_>,
    kind: &InstKind,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    class_of: &dyn Fn(VarId) -> Option<String>,
) -> Option<LockStep> {
    match kind {
        InstKind::EnterWith { mgr, .. } => {
            class_of(*mgr)?;
            Some(LockStep::Acquire(*mgr))
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            is_awaited,
            star_from,
            ..
        } => {
            let class = class_of(*recv)?;
            let bare = args.is_empty() && kwargs.is_empty();
            match method.as_str() {
                "release" if bare || !class.is_empty() => Some(LockStep::Release(*recv)),
                "acquire" if *is_awaited => bare.then_some(LockStep::Acquire(*recv)),
                "acquire" => {
                    let entry = tcx.kb.lookup(&format!("{class}.acquire"));
                    let blocks = class.is_empty()
                        || entry.is_some_and(|e| e.effects.contains(&ExecEffectKind::BlockingSync));
                    let waits = acquisition(&class, def, (args, *star_from), kwargs);
                    (blocks && waits == Acquisition::Waits).then_some(LockStep::Acquire(*recv))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// What a sync `acquire()` of a thread lock does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acquisition {
    /// It returns only once it holds the lock.
    Waits,
    /// It may return `False` without the lock.
    MayFail,
}

/// What `acquire(blocking=True, timeout=-1)` of the lock class `class`, called with `args` (and
/// where `*` starts in them) and `kwargs`, does (the documented signature of
/// `threading.Lock.acquire`): it waits without limit where `blocking` is true and `timeout` is
/// -1, each given or defaulted. The default `timeout` of a semaphore is `None`, and a negative
/// one returns at once. An argument that is not a literal, a wrong number or an unknown keyword
/// may fail.
pub fn acquisition<'i>(
    class: &str,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    (args, star_from): (&[VarId], Option<u8>),
    kwargs: &[(Option<String>, VarId)],
) -> Acquisition {
    if args.len() > 2 || star_from.is_some() {
        return Acquisition::MayFail;
    }
    let mut slots = [args.first().copied(), args.get(1).copied()];
    for (name, arg) in kwargs {
        let index = match name.as_deref() {
            Some("blocking") => 0,
            Some("timeout") => 1,
            _ => return Acquisition::MayFail,
        };
        if slots[index].replace(*arg).is_some() {
            return Acquisition::MayFail;
        }
    }
    let [blocking, timeout] = slots;
    let literal = |v: VarId| match def(v).map(|i| &i.kind) {
        Some(InstKind::Const { literal, .. }) => Some(literal),
        _ => None,
    };
    let blocks = blocking.is_none_or(|v| {
        matches!(
            literal(v),
            Some(ConstLiteral::Bool(true) | ConstLiteral::Int(1))
        )
    });
    let is_minus_one = |v: VarId| match def(v).map(|i| &i.kind) {
        // The IR folds an integer `-1` into one constant; `-1.0` stays a negation of a float.
        Some(InstKind::Const {
            literal: ConstLiteral::Int(-1),
            ..
        }) => true,
        Some(InstKind::UnaryOp {
            op: UnaryOpKind::USub,
            operand,
            ..
        }) => {
            matches!(literal(*operand), Some(ConstLiteral::Float(text)) if text.parse::<f64>() == Ok(1.0))
        }
        _ => false,
    };
    let semaphore = matches!(class, "threading.Semaphore" | "threading.BoundedSemaphore");
    let unlimited = timeout.is_none_or(|v| {
        if semaphore {
            matches!(literal(v), Some(ConstLiteral::None))
        } else {
            is_minus_one(v)
        }
    });
    if blocks && unlimited {
        Acquisition::Waits
    } else {
        Acquisition::MayFail
    }
}

/// The catalog class of `var` when it is an instance of a non-reentrant lock: from its inferred
/// value (`types`), or, for a closure's variable of an enclosing function, from what that
/// function binds to it.
pub fn lock_class<'i>(
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    var: VarId,
) -> Option<String> {
    let class = match types.get(&var) {
        Some(Val::Inst(c, _)) => c.clone(),
        _ => match def(through_copies(def, var)).map(|i| &i.kind) {
            Some(InstKind::LoadDeref { name, .. }) => tcx.captured(f, name)?.1?,
            Some(InstKind::LoadCell { name, .. }) if f.captured_vars.contains(name) => {
                tcx.bound_class(f, name)?
            }
            _ => return None,
        },
    };
    tcx.kb
        .lookup(&class)
        .is_some_and(|e| e.non_reentrant_lock)
        .then_some(class)
}

/// Whether `kind` enters, or calls a method of, a variable `f` reads as a closure cell though no
/// nested scope is seen to use it (`IrFunction::captured_vars`): one only declares it
/// (`nonlocal x`), or binds its own variable of the name. heki does not follow what such a cell
/// holds: it has no lock class and no name, and the call may give back any lock.
pub fn unfollowed<'i>(
    f: &IrFunction,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    kind: &InstKind,
) -> bool {
    let (InstKind::EnterWith { mgr: var, .. } | InstKind::MethodCall { recv: var, .. }) = kind
    else {
        return false;
    };
    if matches!(types.get(var), Some(Val::Inst(..))) {
        return false;
    }
    let read = def(through_copies(def, *var)).map(|i| &i.kind);
    matches!(read, Some(InstKind::LoadCell { name, .. }) if !f.captured_vars.contains(name))
}

/// The object `var` is, in the names of `f` (the function `key`): a parameter or its
/// attribute, a module global (read by name or on its module), or a variable of an enclosing
/// function (or of `f`) that closures capture, through copies.
pub fn obj_ref<'i>(
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    key: &FuncKey,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    var: VarId,
) -> Option<ObjRef> {
    obj_ref_in_scope(tcx, f, key, types, def, var).or_else(|| {
        match &def(through_copies(def, var))?.kind {
            InstKind::LoadDeref { name, .. } => Some(ObjRef::Cell {
                owner: tcx.captured(f, name)?.0,
                name: name.clone(),
            }),
            _ => None,
        }
    })
}

/// The parameter `var` is, through copies.
fn param_of<'i>(f: &IrFunction, def: &dyn Fn(VarId) -> Option<&'i Inst>, var: VarId) -> Option<u8> {
    let v = through_copies(def, var);
    (f.params.iter().take(64).position(|p| p.var == v)).and_then(|i| u8::try_from(i).ok())
}

/// [`obj_ref`] but for a variable of an enclosing function read through its closure cell,
/// which needs a lookup of the enclosing scopes: `None` for it.
pub fn obj_ref_in_scope<'i>(
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    key: &FuncKey,
    types: &FxHashMap<VarId, Val>,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    var: VarId,
) -> Option<ObjRef> {
    let param = |v: VarId| param_of(f, def, v);
    if let Some(p) = param(var) {
        return Some(ObjRef::Param {
            param: p,
            attr: None,
        });
    }
    // A variable of `f` its closures capture is a cell: the name, not the value it holds now.
    let mut cur = var;
    let mut seen = FxHashSet::default();
    while seen.insert(cur) {
        let kind = def(cur).map(|i| &i.kind);
        if let Some(name) = f.var_name(cur)
            && f.captured_vars.iter().any(|c| c == name)
            && !matches!(kind, Some(InstKind::LoadDeref { .. }))
        {
            return Some(ObjRef::Cell {
                owner: key.fqn(),
                name: name.to_owned(),
            });
        }
        match kind {
            Some(InstKind::Copy { src, .. }) => cur = *src,
            _ => break,
        }
    }
    match &def(cur)?.kind {
        InstKind::AttrLoad { obj, attr, .. } => {
            if let Some(p) = param(*obj) {
                return Some(ObjRef::Param {
                    param: p,
                    attr: Some(attr.clone()),
                });
            }
            match types.get(&through_copies(def, *obj)) {
                Some(Val::Ref(fqn)) => Some(ObjRef::Global(
                    tcx.project.canonical(&format!("{fqn}.{attr}")),
                )),
                _ => None,
            }
        }
        InstKind::LoadGlobal { name, .. } => Some(ObjRef::Global(tcx.global_fqn(name))),
        _ => None,
    }
}

/// `var` before the copies that produced it.
fn through_copies<'i>(def: &dyn Fn(VarId) -> Option<&'i Inst>, mut var: VarId) -> VarId {
    let mut seen = FxHashSet::default();
    while seen.insert(var) {
        match def(var).map(|i| &i.kind) {
            Some(InstKind::Copy { src, .. }) => var = *src,
            _ => break,
        }
    }
    var
}

/// The most tests of state a block or an acquisition keeps; past it, every test may be one, and
/// an acquisition behind them counts as guarded ([`LockAcquire::tests`] is open).
const MAX_OWNER_TESTS: usize = 16;

/// The tests of state on every path to a block or a call site: the attributes of the
/// parameters that the branch conditions read, the project methods called on a parameter whose
/// result they test, and the module globals they read. Code changing one of them before it gets
/// there may keep it from going on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateTests {
    /// `(parameter, attribute)`.
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub attrs: SmallSet<(u8, String)>,
    /// `(parameter, method)`.
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub calls: SmallSet<(u8, FuncKey)>,
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub globals: SmallSet<String>,
}

impl StateTests {
    fn len(&self) -> usize {
        self.attrs.len() + self.calls.len() + self.globals.len()
    }
}

/// The tests of state on every path to each block of a function a run reaches
/// ([`StateTests`], open past [`MAX_OWNER_TESTS`]): those of its immediate dominator, and what
/// the condition of the branch ending that dominator reads. Blocks below no branch share their
/// dominator's tests, so the walk is one pass over the dominator tree.
pub struct BlockTests {
    dom: DominatorTree,
    /// Per block, in `sets`: the tests on every path to it, and those on every path past its
    /// terminator (its branch read too). The call sites below one branch share its set.
    at: Vec<Option<(usize, usize)>>,
    sets: Vec<Arc<Answer<StateTests>>>,
}

impl BlockTests {
    /// `dom`: the dominator tree over the edges a run can take. `resolve` gives the definitions
    /// of a method called on a value, `global` the fully qualified name of a module global.
    pub fn of<'i>(
        shape: &FnShape<'_>,
        dom: DominatorTree,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        resolve: &dyn Fn(VarId, &str) -> Vec<FuncKey>,
        global: &dyn Fn(&str) -> String,
    ) -> Self {
        let f = shape.f;
        let param_of = |v: VarId| {
            let v = through_copies(def, v);
            (f.params.iter().take(64))
                .position(|p| p.var == v)
                .and_then(|i| u8::try_from(i).ok())
        };
        let mut sets = vec![Arc::new(Answer::Known(StateTests::default()))];
        let mut at: Vec<Option<(usize, usize)>> = vec![None; f.blocks.len()];
        // A dominator comes before the blocks it dominates in reverse postorder.
        for &b in shape.rpo() {
            let to = match dom.strict_dominator(b) {
                Some(d) => at[d.0 as usize].expect("a dominator comes first").1,
                None if dom.number(b).is_some() => 0,
                // Only an edge a run cannot take leads there.
                None => continue,
            };
            let past = match f.block(b).terminator {
                Terminator::Branch { cond, .. } => {
                    let tests = Answer::clone(&sets[to]).and_then(|mut tests| {
                        read_condition(def, cond, &param_of, resolve, global, &mut tests);
                        let count = tests.len();
                        kept(tests, count)
                    });
                    sets.push(Arc::new(tests));
                    sets.len() - 1
                }
                _ => to,
            };
            at[b.0 as usize] = Some((to, past));
        }
        Self { dom, at, sets }
    }

    /// The tests on every path to every block of `blocks` (blocks a run reaches): those of
    /// their nearest common dominator, and its branch when it is not one of them.
    pub fn common(&self, blocks: &SmallSet<BlockId>) -> Option<&Answer<StateTests>> {
        let by_number = |b: &&BlockId| self.dom.number(**b);
        let lo = blocks.iter().min_by_key(by_number)?;
        let hi = blocks.iter().max_by_key(by_number)?;
        let common = self.dom.common(*lo, *hi);
        let (to, past) = self.at[common.0 as usize]?;
        Some(&self.sets[if blocks.contains(&common) { to } else { past }])
    }

    /// The tests on every path to a call site in block `b`, before it: `None` when there is
    /// none, or when no run reaches the block.
    pub fn of_site(&self, b: BlockId) -> Option<Arc<Answer<StateTests>>> {
        let tests = &self.sets[self.at[b.0 as usize]?.0];
        let none = matches!(**tests, Answer::Known(ref t) if t.len() == 0);
        (!none).then(|| Arc::clone(tests))
    }
}

/// What a branch condition `cond` reads into `tests`: the attributes of a parameter
/// (`param_of`), the project methods called on one, and the module globals, through copies,
/// `not`, and comparisons.
fn read_condition<'i>(
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    cond: VarId,
    param_of: &dyn Fn(VarId) -> Option<u8>,
    resolve: &dyn Fn(VarId, &str) -> Vec<FuncKey>,
    global: &dyn Fn(&str) -> String,
    tests: &mut StateTests,
) {
    let mut stack = vec![cond];
    // A value read twice (`x == x`) is read once.
    let mut seen: FxHashSet<VarId> = stack.iter().copied().collect();
    let mut operands = Vec::new();
    while let Some(v) = stack.pop() {
        match def(v).map(|i| &i.kind) {
            Some(InstKind::Copy { src, .. }) => operands.push(*src),
            Some(InstKind::UnaryOp { operand, .. }) => operands.push(*operand),
            Some(InstKind::Compare { lhs, rhs, .. }) => operands.extend([*lhs, *rhs]),
            Some(InstKind::AttrLoad { obj, attr, .. }) => {
                if let Some(p) = param_of(*obj) {
                    tests.attrs.insert((p, attr.clone()));
                }
            }
            Some(InstKind::MethodCall { recv, method, .. }) => {
                if let Some(p) = param_of(*recv) {
                    tests
                        .calls
                        .extend(resolve(*recv, method).into_iter().map(|k| (p, k)));
                }
            }
            Some(InstKind::LoadGlobal { name, .. }) => {
                tests.globals.insert(global(name));
            }
            _ => {}
        }
        stack.extend(operands.drain(..).filter(|w| seen.insert(*w)));
    }
}

/// The tests of state among `tests` on the way to an acquisition of `lock`: the attributes and
/// methods of the lock's owner (the parameter holding it) and the globals.
pub(crate) fn owner_tests(lock: &ObjRef, tests: &Answer<StateTests>) -> Answer<OwnerTests> {
    let owner = match lock {
        ObjRef::Param {
            param,
            attr: Some(_),
        } => Some(*param),
        _ => None,
    };
    let of_owner = |p: &u8| Some(*p) == owner;
    tests.as_ref().map(|t| OwnerTests {
        attrs: (t.attrs.iter())
            .filter(|(p, _)| of_owner(p))
            .map(|(_, a)| a.clone())
            .collect(),
        calls: (t.calls.iter())
            .filter(|(p, _)| of_owner(p))
            .map(|(_, k)| k.clone())
            .collect(),
        globals: t.globals.clone(),
    })
}

/// Add the tests of state `tests` of a call site on the way to an acquisition of `lock`
/// ([`crate::CallSite::state_tests`]): open when either is, or past [`MAX_OWNER_TESTS`].
pub(crate) fn add_owner_tests(acq: &mut LockAcquire, lock: &ObjRef, tests: &Answer<StateTests>) {
    let more = owner_tests(lock, tests);
    let tests = std::mem::replace(&mut acq.tests, Answer::Open);
    acq.tests = tests.zip(more).and_then(|(mut t, more)| {
        t.attrs.extend(more.attrs);
        t.calls.extend(more.calls);
        t.globals.extend(more.globals);
        let count = t.attrs.len() + t.calls.len() + t.globals.len();
        kept(t, count)
    });
}

/// `count` tests of state, open past [`MAX_OWNER_TESTS`].
fn kept<T>(tests: T, count: usize) -> Answer<T> {
    if count > MAX_OWNER_TESTS {
        Answer::Open
    } else {
        Answer::Known(tests)
    }
}

/// The acquisition [`LockAcquire`] for a lock of class `class` taken by the function `caller`
/// at `span`, with its guards (the tests of state on the way are set once every acquisition is
/// known, [`owner_tests`]); `on_every_return`: every normal return has passed it.
pub(crate) fn own_acquisition(
    caller: &FuncKey,
    path: &Path,
    (class, span): (String, Span),
    guards: EffectGuards,
    on_every_return: bool,
) -> LockAcquire {
    let hop = CallHop {
        caller: caller.clone(),
        callee: class.clone(),
        span,
        path: path.to_path_buf(),
    };
    LockAcquire {
        class,
        chain: vec![SharedHop::from(hop)],
        guards: EffectGuards {
            once_per: None,
            forced: crate::MayGiven::default(),
            kept: Vec::new(),
            ..guards
        },
        tests: Answer::Known(OwnerTests::default()),
        on_every_return,
    }
}
