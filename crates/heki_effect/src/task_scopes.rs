//! The cancel scopes of the running task (task groups, nurseries, timeouts, cancel scopes) a
//! generator holds across its `yield`s: while a generator is suspended inside one, a
//! cancellation of the scope lands in the code iterating it, and the scope exits wherever the
//! generator is resumed or closed.
//!
//! - **Scope held** ([`ScopeHeld::of`]): the `with` regions of a function over a task scope, as a
//!   forward must-dataflow ([`held`]), so a `yield` counts as inside one only when every path
//!   into it entered it. A scope is made by a call of a catalog symbol marked `task_scope`
//!   (`heki_kb::EcosystemEntry::task_scope`, through copies and module aliases), held through a
//!   call of project functions (whose own facts say whether they hold one across their yields),
//!   or made elsewhere (an attribute or a parameter of a task scope class: open).
//! - **Holds across its yields** ([`HoldsScope`]): a context-manager generator
//!   (`contextlib.contextmanager` / `asynccontextmanager`) holding a task scope at every one of
//!   its yields, at some, or at none. A yield inside project context managers only is decided at
//!   their call sites ([`TaskScopeFacts::needs`]), joined over the call graph by propagation.

use crate::consumption::resolve_inst;
use crate::held;
use crate::resolver::{Callee, TypeCtx, Val};
use heki_ast::Span;
use heki_ir::walk::{Answer, Def, FnShape};
use heki_ir::{BlockId, InstKind, VarId};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::{FuncKey, ProjectIndex};

/// How a `with` manager holds a task scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeSource {
    /// Made in the function by a call of a catalog task scope.
    Catalog,
    /// The result of a call of project functions, at the site with this span: it holds a scope
    /// when every one of them holds one across every yield ([`HoldsScope::Every`]).
    Project(Span),
    /// An instance of a catalog task scope class the function did not make (an attribute, a
    /// parameter): it may be entered already, or be another scope.
    Elsewhere,
}

/// One `with` over a task scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldScope {
    pub source: ScopeSource,
    /// The span of the `with` item entering it.
    pub entered_at: Span,
}

/// A `yield` or `yield from` of a function, with the task scopes certainly held there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YieldPoint {
    pub at: (BlockId, usize),
    pub span: Span,
    /// Innermost last.
    pub held: Vec<HeldScope>,
}

/// The task scopes held at each yield of one function.
#[derive(Debug, Default)]
pub struct ScopeHeld {
    pub yields: Vec<YieldPoint>,
}

impl ScopeHeld {
    /// The yields of `f` (live blocks only) with the task scopes held at each. `project_call`
    /// gives the site span of a call of project functions at a position.
    pub fn of(
        tcx: &TypeCtx<'_>,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
        live: &crate::ownership::Live,
        project_call: impl Fn((BlockId, usize)) -> Option<Span>,
    ) -> Self {
        let f = shape.f;
        let mut taken: held::Acquisitions<HeldScope> = held::Acquisitions::default();
        let mut changes: FxHashMap<(BlockId, usize), held::Change> = FxHashMap::default();
        let mut exits: Vec<((BlockId, usize), VarId)> = Vec::new();
        let mut yields: Vec<((BlockId, usize), Span)> = Vec::new();
        for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
            for (i, inst) in bb.insts.iter().enumerate() {
                match &inst.kind {
                    InstKind::EnterWith { mgr, .. } => {
                        if let Some(source) = scope_source(tcx, types, shape, *mgr, &project_call) {
                            let scope = HeldScope {
                                source,
                                entered_at: inst.span,
                            };
                            let k = taken.add(inst.span, Some(*mgr), scope);
                            changes.insert((bb.id, i), held::Change::Take(k));
                        }
                    }
                    InstKind::ExitWith { mgr, .. } => exits.push(((bb.id, i), *mgr)),
                    InstKind::Yield { .. } | InstKind::YieldFrom { .. } => {
                        yields.push(((bb.id, i), inst.span));
                    }
                    _ => {}
                }
            }
        }
        if taken.is_empty() {
            let yields = yields.into_iter().map(|(at, span)| YieldPoint {
                at,
                span,
                held: Vec::new(),
            });
            return Self {
                yields: yields.collect(),
            };
        }
        for (at, mgr) in exits {
            let span = f.block(at.0).insts[at.1].span;
            changes.insert(at, held::Change::Give(taken.exited(mgr, span)));
        }
        let entry = held::at_entry(shape, taken.len(), |b, i| changes.get(&(b, i)));
        let mut at_yield: FxHashMap<(BlockId, usize), Vec<HeldScope>> = FxHashMap::default();
        for (b, state) in entry.into_iter().enumerate() {
            let Some(mut state) = state else { continue };
            let bb = &f.blocks[b];
            for i in 0..bb.insts.len() {
                if matches!(
                    bb.insts[i].kind,
                    InstKind::Yield { .. } | InstKind::YieldFrom { .. }
                ) {
                    let mut held: Vec<HeldScope> = state.ones().map(|k| *taken.item(k)).collect();
                    held.sort_by_key(|s| s.entered_at.start);
                    at_yield.insert((bb.id, i), held);
                }
                state.apply(changes.get(&(bb.id, i)));
            }
        }
        let yields = yields.into_iter().map(|(at, span)| YieldPoint {
            at,
            span,
            held: at_yield.remove(&at).unwrap_or_default(),
        });
        Self {
            yields: yields.collect(),
        }
    }

    /// The local facts of a context-manager generator: its yields, those a catalog scope covers,
    /// and, for each other yield, the project calls whose scopes may cover it.
    pub fn facts(&self) -> TaskScopeFacts {
        let mut covered = 0;
        let mut needs = Vec::new();
        for y in &self.yields {
            if y.held.iter().any(|s| s.source == ScopeSource::Catalog) {
                covered += 1;
                continue;
            }
            let mut sites: Vec<Span> = (y.held.iter())
                .filter_map(|s| match s.source {
                    ScopeSource::Project(site) => Some(site),
                    _ => None,
                })
                .collect();
            sites.sort_by_key(|s| (s.start, s.end));
            sites.dedup();
            needs.push(sites);
        }
        TaskScopeFacts {
            yields: self.yields.len() as u32,
            covered,
            needs,
        }
    }
}

/// How a `with` over `mgr` holds a task scope, when it may hold one.
fn scope_source(
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    shape: &FnShape<'_>,
    mgr: VarId,
    project_call: &impl Fn((BlockId, usize)) -> Option<Span>,
) -> Option<ScopeSource> {
    let mgr = shape.copy_root(mgr);
    if let Def::Inst(b, i) = shape.def(mgr)
        && let kind = &shape.f.block(b).insts[i as usize].kind
        && matches!(kind, InstKind::Call { .. } | InstKind::MethodCall { .. })
    {
        match resolve_inst(tcx, types, kind) {
            Callee::External(symbol) if tcx.catalog(&symbol).is_some_and(|e| e.task_scope) => {
                return Some(ScopeSource::Catalog);
            }
            Callee::Project(..) => return project_call((b, i as usize)).map(ScopeSource::Project),
            _ => {}
        }
    }
    let elsewhere = match types.get(&mgr) {
        Some(Val::Inst(class, _)) => tcx.catalog(class).is_some_and(|e| e.task_scope),
        _ => false,
    };
    elsewhere.then_some(ScopeSource::Elsewhere)
}

/// Whether a context-manager generator holds a task scope across its yields
/// ([`crate::EffectSummary::holds_task_scope`]). Ordered by what holds.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum HoldsScope {
    /// At no yield, or not a context-manager generator, or not decided.
    #[default]
    None,
    Some,
    Every,
}

impl HoldsScope {
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    /// Of `covered` yields out of `yields`.
    pub fn of(covered: u32, yields: u32) -> Self {
        match covered {
            0 => Self::None,
            c if c == yields => Self::Every,
            _ => Self::Some,
        }
    }
}

/// The local task-scope facts of a context-manager generator ([`ScopeHeld::facts`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskScopeFacts {
    /// Its yields (live blocks only).
    pub yields: u32,
    /// The yields a catalog task scope the function makes covers.
    pub covered: u32,
    /// For each other yield, the spans of the calls of project functions whose `with` is held
    /// there: the yield is covered when the targets of one of them all hold a scope at every
    /// yield.
    pub needs: Vec<Vec<Span>>,
}

/// A reference handing a project function on ([`crate::FileSummary::reference_sites`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandOn<'a> {
    /// The module holding the reference.
    pub path: &'a Path,
    pub span: Span,
    /// It hands a generator function to a call that makes it a context manager
    /// ([`crate::OptInTables::wrapped_generators`]).
    pub into_wrapper: bool,
}

/// The references handing each project function on ([`ProjectIndex::hand_ons`]).
#[derive(Debug, Default)]
pub struct HandedOn<'a> {
    by_function: FxHashMap<&'a FuncKey, Vec<HandOn<'a>>>,
    /// A module's references passed their budget: any function may be handed on there.
    open: bool,
}

impl<'a> HandedOn<'a> {
    pub(crate) fn of_index(index: &'a ProjectIndex) -> Self {
        let mut out = Self::default();
        for (path, file) in &index.files {
            let tables = file.opt_in_tables.as_deref();
            out.open |= tables.is_some_and(|t| t.references_open);
            let wrapped = tables.map_or(&[][..], |t| &t.wrapped_generators[..]);
            for site in file.reference_sites.iter().filter(|s| !s.is_read) {
                let into_wrapper = wrapped.contains(&site.span);
                for bc in site.project_callees() {
                    out.by_function.entry(&bc.callee).or_default().push(HandOn {
                        path,
                        span: site.span,
                        into_wrapper,
                    });
                }
            }
        }
        out
    }

    /// The references handing `func` on: open when a module's references passed their budget.
    pub fn of(&self, func: &FuncKey) -> Answer<&[HandOn<'a>]> {
        if self.open {
            return Answer::Open;
        }
        Answer::Known(self.by_function.get(func).map_or(&[][..], Vec::as_slice))
    }
}
