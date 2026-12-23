//! `EFF109` (`lock-reacquired-while-held`, opt-in): a non-reentrant lock taken again while it is
//! held, by the function itself or by the calls it makes on its own thread or task.
//!
//! A lock is held from a `with` / `async with` over it to the `ExitWith` of that statement, and
//! from an awaited or blocking `acquire()` to a `release()`, certainly (on every path,
//! [`held::at_entry`]), and while nothing binds its name again: the holder itself, or a function
//! it calls (`heki_effect::ProjectIndex::site_rebinds`). The acquisitions a call makes come from
//! the callees' summaries (`LockFacts::acquires`, [`heki_effect::ProjectIndex::site_locks`]), in
//! the caller's names: the same `self.<attr>`, module global, or closure variable on both sides.
//!
//! An acquisition behind a test of the lock owner's state that the holder, or what it calls,
//! changes, or of a module global the holder sets, in the acquiring function or in one on the
//! way to it, is not reported: such code keeps a flag of its own to know whether it holds the
//! lock (`if self._starting: return`, `if _LIB is not None:
//! return _LIB`), which heki does not evaluate. Neither is a lock some function of the module
//! releases without holding it: another thread gives that lock back as a signal (a handoff),
//! so taking it again waits for that thread, by design.
//!
//! A report is exact when its premises (`crate::premises::of_rule`) are established: the
//! lock's class is one no project class changes the acquisition of ([`non_reentrant`]), and the
//! reported call attempts the acquisition whenever it returns, through every implementation
//! of each call on the way ([`heki_effect::ProjectIndex::site_must_take`]), and no suspension of
//! a generator holding the lock comes between ([`Suspensions`]). Same lock holds for every
//! report, and so does Held but for those suspensions: an acquisition is reported only where the
//! lock is held on every path and both sides name it the same way.

use crate::{CheckContext, ModuleUnit, SitesBySpan};
use heki_ast::Span;
use heki_ast::text;
use heki_diagnostics::{Diagnostic, RelatedLocation};
use heki_effect::ProjectDecls;
use heki_effect::held::{self, Change, HeldSet};
use heki_effect::locks::{self, ANY_LOCK, LockSteps, ObjRef, SiteLock, Taken};
use heki_effect::ownership;
use heki_effect::{EffectSummary, FuncKey, Runner, TypeCtx, Val, anchors_call_site};

use heki_ir::walk::{Answer, FnShape};
use heki_ir::{BlockId, FunctionKind, Inst, InstKind, IrFunction, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::Cell;
use std::collections::BTreeSet;

/// A function's lock steps, in the blocks a run reaches (`live`).
struct Steps<'f> {
    shape: FnShape<'f>,
    live: ownership::Live,
    locks: LockSteps,
    /// Whether the function itself may give back any lock ([`locks::unfollowed`]).
    gives_any: bool,
}

/// A lock as every function of a module can name it ([`handoff_key`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ModuleLock {
    /// A module global or a closure variable.
    Obj(ObjRef),
    /// An attribute of `self` in the methods of a class.
    Attr { class: String, attr: String },
}

/// How every function of the module names `lock` of `f`: a global or a closure variable by
/// itself, an attribute of `self` by its class; `None` for an attribute of another parameter.
fn handoff_key(f: &IrFunction, lock: &ObjRef) -> Option<ModuleLock> {
    match lock {
        ObjRef::Global(_) | ObjRef::Cell { .. } => Some(ModuleLock::Obj(lock.clone())),
        ObjRef::Param {
            param: 0,
            attr: Some(attr),
        } => Some(ModuleLock::Attr {
            class: f.owner_class_qualname.clone()?,
            attr: attr.clone(),
        }),
        ObjRef::Param { .. } => None,
    }
}

/// Whether `f` gives back a lock it is handed or one no name reaches, not one of its own `self`.
fn gives_back_handed(f: &EffectSummary) -> bool {
    (f.lock_facts().gives_back.iter()).any(|lock| match lock {
        ObjRef::Param { attr, .. } => attr.is_none() || f.owner_class_qualname.is_none(),
        _ => *lock == ANY_LOCK,
    })
}

/// The locks some function of the module releases where it does not hold them: a signal
/// between threads. A lock of an open receiver counts: an instance of the class may be one.
/// `None`: any may be, as a task or a thread running a function of this file gives one back, or
/// a function that calls `release()` may give back any ([`Steps::gives_any`]).
fn handoffs(
    cx: &CheckContext<'_>,
    tcx: &TypeCtx<'_>,
    unit: &ModuleUnit<'_>,
    sites: &SitesBySpan<'_>,
) -> Option<FxHashSet<ModuleLock>> {
    let mut out = FxHashSet::default();
    let file = cx.index.files.get(&unit.input.path);
    let handed = (file.into_iter().flat_map(|f| f.unawaited_handoffs()))
        // `filter` and its like, which test the result, run the function in the caller.
        .flat_map(|(_, calls)| calls.iter().filter(|c| !c.tests_result))
        .flat_map(|call| &call.callees)
        .filter_map(|callee| file?.functions.get(callee).map(|f| &**f));
    let tasks = sites.all().flat_map(|site| {
        let callees = (site.project_callees().iter()).filter_map(|bc| cx.index.summary(&bc.callee));
        let task = |f: &EffectSummary| f.is_async && !f.is_generator && !f.makes_context_manager;
        callees.filter(move |f| site.runner == Runner::Worker || !site.is_awaited && task(f))
    });
    if handed.chain(tasks).any(gives_back_handed) {
        return None;
    }
    let functions = unit.input.ir.functions.iter().filter(|f| !f.is_class_body);
    for f in functions.filter(|f| locks::calls_release(f)) {
        let key = CheckContext::key(unit, f);
        let types = tcx.infer(f).into_iter();
        let types = types.map(|(v, held)| (v, held.closed().clone())).collect();
        let steps = lock_steps(cx, tcx, sites, f, (&key, &types));
        if steps.gives_any {
            return None;
        }
        for lock in locks::unheld_releases(&steps.shape, &steps.locks) {
            out.extend(handoff_key(f, &lock));
        }
    }
    Some(out)
}

/// The methods by which code takes and gives back a lock, each with whether it is looked up by
/// name (a special method of a `with` is looked up on the class).
const LOCK_METHODS: &[(&str, bool)] = &[
    ("acquire", true),
    ("release", true),
    ("__enter__", false),
    ("__exit__", false),
    ("__aenter__", false),
    ("__aexit__", false),
];

/// Non-reentrant: no class a lock of the catalog class `class` may be (R2) changes how it is
/// taken or given back, so it is the catalog's non-reentrant lock.
fn non_reentrant(decls: &ProjectDecls, kb: &EffectiveEcosystemKb, class: &str) -> bool {
    LOCK_METHODS
        .iter()
        .all(|(method, by_name)| decls.method_not_overridden(class, method, *by_name, kb))
}

pub(super) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("EFF109", unit) {
        return;
    }
    debug_assert!(
        cx.index.opt_in_facts().locks,
        "`opt_in_facts` decides for EFF109"
    );
    let tcx = unit.type_ctx(cx);
    let mut sites = None;
    let mut signals = None;
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        // Only a function taking a lock itself can hold one.
        let takes = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| match &i.kind {
                InstKind::EnterWith { .. } => true,
                InstKind::MethodCall { method, .. } => method == "acquire",
                _ => false,
            });
        if !takes {
            continue;
        }
        let key = CheckContext::key(unit, f);
        let sites = sites.get_or_insert_with(|| cx.sites_by_span(unit));
        let steps = lock_steps(cx, &tcx, sites, f, (&key, &tcx.infer(f)));
        if steps.locks.taken.is_empty() {
            continue;
        }
        let Some(signals) = signals.get_or_insert_with(|| handoffs(cx, &tcx, unit, sites)) else {
            return;
        };
        let summary = cx.index.summary(&key);
        // The globals the function sets (`global _LIB; _LIB = lib`).
        let sets: FxHashSet<String> = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, .. } if !f.is_module_body => {
                    Some(tcx.global_fqn(name))
                }
                _ => None,
            })
            .collect();
        let state_of = HolderState {
            summary,
            sets: &sets,
        };
        let entry = held::at_entry(&steps.shape, steps.locks.taken.len(), |b, i| {
            steps.locks.changes.get(&(b, i))
        });
        let suspensions = Suspensions::of(f, &steps);
        let mut reported: FxHashSet<(Span, ObjRef)> = FxHashSet::default();
        for (b, state) in entry.into_iter().enumerate() {
            let Some(mut state) = state else {
                continue;
            };
            let bb = BlockId(b as u32);
            if !steps.live.block(bb) {
                continue;
            }
            let mut calm = suspensions.as_ref().map(|s| s.calm[b].clone());
            for (i, inst) in f.block(bb).insts.iter().enumerate() {
                if !state.is_empty() {
                    let own = steps.locks.takes.get(&(bb, i)).map(|lock| {
                        let taken = &steps.locks.taken;
                        let k = (0..taken.len()).find(|k| taken.span(*k) == inst.span);
                        (lock, k.map_or("", |k| taken.item(k).class.as_str()))
                    });
                    for (lock, retake) in retakes(cx, unit, sites, &key, &state_of, own, inst) {
                        if handoff_key(f, &lock).is_some_and(|k| signals.contains(&k)) {
                            continue;
                        }
                        // The outermost acquisition of the lock names the report.
                        let Some(k) = state
                            .ones()
                            .filter(|k| steps.locks.taken.item(*k).lock == lock)
                            .min_by_key(|k| steps.locks.taken.span(*k).start)
                        else {
                            continue;
                        };
                        if reported.insert((inst.span, lock.clone())) {
                            let held = (steps.locks.taken.span(k), steps.locks.taken.item(k));
                            let calm_holds = calm.as_ref().is_none_or(|c| {
                                c.as_ref().is_some_and(|c| {
                                    c.ones().any(|k| steps.locks.taken.item(k).lock == lock)
                                })
                            });
                            let exact = retake.on_every_return
                                && calm_holds
                                && non_reentrant(cx.decls, cx.kb, &held.1.class)
                                && non_reentrant(cx.decls, cx.kb, &retake.class);
                            let d = report(cx, unit, f, &key, inst.span, held, retake.chain, out);
                            d.certainty =
                                crate::premises::tier("EFF109", exact).at_most(d.certainty);
                        }
                    }
                }
                state.apply(steps.locks.changes.get(&(bb, i)));
                if let (Some(s), Some(Some(c))) = (&suspensions, &mut calm) {
                    c.apply(s.change(&steps, (bb, i)));
                }
            }
        }
    }
}

/// Where a generator holding a lock hands control to the code iterating it, which may give the
/// lock back before the generator resumes (the Held premise is then open): every `yield` and
/// `yield from`, and in an async generator every `await` as well.
struct Suspensions {
    /// The suspension points, each giving back what is held, then taking the lock it waits for
    /// itself, if any ([`Change::Suspend`]).
    points: FxHashMap<(BlockId, usize), Change>,
    /// The acquisitions held on entry to each block with no suspension since they were taken
    /// (`None`: unreachable).
    calm: Vec<Option<HeldSet>>,
}

impl Suspensions {
    /// `None` for a function that does not suspend to its consumer.
    fn of(f: &IrFunction, steps: &Steps<'_>) -> Option<Self> {
        let awaits_count = f.kind == FunctionKind::AsyncGenerator;
        // An awaited `acquire()` takes its lock at the call, before the `await` waiting for it.
        let awaited_take: FxHashMap<VarId, usize> = (steps.locks.changes.iter())
            .filter_map(|((bb, i), change)| match change {
                Change::Take(k) => Some((f.block(*bb).insts[*i].kind.dst()?, *k)),
                _ => None,
            })
            .collect();
        let mut points = FxHashMap::default();
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let to_consumer = matches!(
                    inst.kind,
                    InstKind::Yield { .. } | InstKind::YieldFrom { .. }
                );
                if !to_consumer && !(awaits_count && inst.kind.suspends()) {
                    continue;
                }
                let take = match (&inst.kind, steps.locks.changes.get(&(bb.id, i))) {
                    (_, Some(Change::Take(k))) => Some(*k),
                    (InstKind::Await { value, .. }, _) => awaited_take.get(value).copied(),
                    _ => None,
                };
                points.insert((bb.id, i), Change::Suspend(take));
            }
        }
        if points.is_empty() {
            return None;
        }
        let calm = held::at_entry(&steps.shape, steps.locks.taken.len(), |b, i| {
            calm_change(&points, steps, (b, i))
        });
        Some(Self { points, calm })
    }

    /// What instruction `at` does to the acquisitions held with no suspension since.
    fn change<'s>(&'s self, steps: &'s Steps<'_>, at: (BlockId, usize)) -> Option<&'s Change> {
        calm_change(&self.points, steps, at)
    }
}

/// [`Suspensions::change`], from its suspension points.
fn calm_change<'s>(
    points: &'s FxHashMap<(BlockId, usize), Change>,
    steps: &'s Steps<'_>,
    at: (BlockId, usize),
) -> Option<&'s Change> {
    points.get(&at).or_else(|| steps.locks.changes.get(&at))
}

/// The lock acquisitions of `f` and what each instruction does to them, the names its calls
/// may bind among them.
fn lock_steps<'f>(
    cx: &CheckContext<'_>,
    tcx: &TypeCtx<'_>,
    sites: &SitesBySpan<'_>,
    f: &'f IrFunction,
    (key, types): (&FuncKey, &FxHashMap<VarId, Val>),
) -> Steps<'f> {
    let defs: FxHashMap<VarId, &Inst> = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| Some((i.kind.dst()?, i)))
        .collect();
    let def = |v: VarId| defs.get(&v).copied();
    let live = ownership::Live::of(f, &defs);
    let gives_any = Cell::new(false);
    let rebound = |inst: &Inst| -> Vec<ObjRef> {
        if locks::unfollowed(f, types, &def, &inst.kind) {
            gives_any.set(true);
            return vec![ANY_LOCK];
        }
        let own = locks::rebound_name(tcx, f, key, types, &def, &inst.kind);
        let mut names: Vec<ObjRef> = own.into_iter().collect();
        if anchors_call_site(&inst.kind) {
            let here = sites.at(&key.qualname, inst.span);
            names.extend(here.iter().flat_map(|site| cx.index.site_rebinds(site)));
        }
        names
    };
    let locks = locks::lock_steps(tcx, f, key, types, &def, &live, Some(&rebound));
    Steps {
        shape: FnShape::new(f),
        live,
        locks,
        gives_any: gives_any.get(),
    }
}

/// One way `inst` takes a lock again ([`retakes`]).
struct Retake {
    /// The calls to where it takes the lock: empty for its own acquisition.
    chain: Vec<heki_effect::CallHop>,
    /// The lock's catalog class there.
    class: String,
    /// `inst` attempts the acquisition whenever it returns ([`ProjectIndex::site_must_take`]):
    /// always for its own; `chain` is then that way.
    on_every_return: bool,
}

/// The locks `inst` takes while `state`'s locks may be held: its own acquisition, and those
/// its call sites' callees make.
#[allow(clippy::too_many_arguments)]
fn retakes(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    sites: &SitesBySpan<'_>,
    key: &FuncKey,
    holder: &HolderState<'_>,
    own: Option<(&ObjRef, &str)>,
    inst: &Inst,
) -> Vec<(ObjRef, Retake)> {
    let mut out = Vec::new();
    if let Some((lock, class)) = own {
        let retake = Retake {
            chain: Vec::new(),
            class: class.to_owned(),
            on_every_return: true,
        };
        out.push((lock.clone(), retake));
    }
    if anchors_call_site(&inst.kind) {
        for site in sites.at(&key.qualname, inst.span) {
            for found in cx.index.site_locks(&unit.input.path, site) {
                if holder.guards(cx, &found) {
                    continue;
                }
                let must = cx.index.site_must_take(&unit.input.path, site, &found.lock);
                let retake = match must {
                    Some(taken) => Retake {
                        chain: heki_effect::owned_chain(&taken.chain),
                        class: taken.class,
                        on_every_return: true,
                    },
                    None => Retake {
                        chain: found.chain,
                        class: found.class,
                        on_every_return: false,
                    },
                };
                out.push((found.lock, retake));
            }
        }
    }
    out
}

/// What the holder changes: its facts (`summary`) and the globals it sets.
struct HolderState<'s> {
    summary: Option<&'s EffectSummary>,
    sets: &'s FxHashSet<String>,
}

impl HolderState<'_> {
    /// Whether an acquisition is behind a test of state the holder changes: a module global it
    /// sets, or, for a lock a parameter holds, an attribute of that object it (or what it
    /// calls) changes; or behind more tests than heki keeps.
    fn guards(&self, cx: &CheckContext<'_>, found: &SiteLock) -> bool {
        // Open: every test may be one of state the holder changes, so no finding.
        let Answer::Known(tests) = &found.tests else {
            return true;
        };
        if tests.globals.iter().any(|g| self.sets.contains(g)) {
            return true;
        }
        let (
            ObjRef::Param {
                param,
                attr: Some(_),
            },
            Some(s),
        ) = (&found.lock, self.summary)
        else {
            return false;
        };
        let mut tested: BTreeSet<&str> = tests.attrs.iter().map(String::as_str).collect();
        let callees = tests.calls.iter().filter_map(|k| cx.index.summary(k));
        tested.extend(callees.flat_map(|c| c.reads_self_attrs.iter().map(|r| r.attr.as_str())));
        let writes_param = s
            .mutated_param_paths
            .get(param)
            .is_some_and(|paths| paths.iter().any(|a| tested.contains(a.as_str())));
        let writes_self = *param == 0
            && s.owner_class_qualname.is_some()
            && s.mutates_self_attrs
                .iter()
                .any(|w| tested.contains(w.attr.as_str()));
        writes_param || writes_self
    }
}

#[allow(clippy::too_many_arguments)]
fn report<'d>(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    f: &IrFunction,
    key: &FuncKey,
    span: Span,
    (taken, held): (Span, &Taken),
    chain: Vec<heki_effect::CallHop>,
    out: &'d mut Vec<Diagnostic>,
) -> &'d mut Diagnostic {
    let name = held.lock.name_in(f);
    let line = cx.line(&unit.input.path, taken);
    let class = &held.class;
    let (message, target, help) = match chain.first() {
        None => (
            text![
                format!(
                    "`{}` takes `{name}` again while it holds it (taken at line ",
                    key.qualname
                ),
                line,
                format!("); `{class}` is not reentrant, so this waits forever")
            ],
            format!("{name}->again"),
            "take the lock once: drop the inner acquisition",
        ),
        Some(first) => (
            text![
                format!(
                    "`{}` calls `{}`, which takes `{name}` while `{}` holds it (taken at line ",
                    key.qualname, first.callee, key.qualname
                ),
                line,
                format!("); `{class}` is not reentrant, so this waits forever")
            ],
            format!("{name}->{}", first.callee),
            "call a variant that expects the lock to be held, or make the call after releasing \
             the lock",
        ),
    };
    let d = cx
        .emit(
            out,
            "EFF109",
            unit,
            span,
            &key.qualname,
            target,
            message,
            Some(help.to_owned()),
            &[],
        )
        .expect("`run` checked that EFF109 runs on the unit");
    let mut related: Vec<RelatedLocation> = vec![cx.related_at(
        &unit.input.path,
        taken,
        format!("`{}` takes `{name}` here", key.qualname),
    )];
    if let Some((last, calls)) = chain.split_last() {
        for hop in calls {
            related.push(cx.related_at(
                &hop.path,
                hop.span,
                format!("`{}` calls `{}`", hop.caller.qualname, hop.callee),
            ));
        }
        related.push(cx.related_at(
            &last.path,
            last.span,
            format!("`{}` takes the lock again here", last.caller.qualname),
        ));
    }
    d.related = related;
    d
}
