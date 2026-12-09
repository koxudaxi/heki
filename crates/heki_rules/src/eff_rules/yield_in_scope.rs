//! `EFF119` (`yield-in-cancel-scope`, opt-in, heuristic until certified): a `yield` of a plain
//! generator while a cancel scope of the running task is open. While the generator is suspended
//! at the `yield`, a cancellation of the scope (a timeout firing, a child task failing) lands in
//! the code iterating it, and the scope exits wherever the generator is resumed or closed: in
//! another task when the asyncgen finalizer closes an abandoned generator.
//!
//! The claim's premises (`crate::premises::of_rule`) are decided in their homes and each report
//! records the ones it leaves open:
//!
//! - **Plain generator** ([`plain_generator`]): a generator function outside test code whose
//!   decorators keep the call (`heki_effect::task_scopes::GeneratorDecorators`), bound once
//!   (`MustExec::bound_twice`), and only called: a reference handing it on goes to a call the
//!   catalog says makes a context manager of it (`wraps-generator`: no report) or elsewhere
//!   (`handed-on`). A `contextmanager`, `asynccontextmanager`, fixture, or `as_safe_channel`
//!   generator is no report.
//! - **Scope held** (`heki_effect::task_scopes::ScopeHeld::of`): on every path into the yield a
//!   `with` over a task scope was entered and not exited; one the function did not make is
//!   `made-elsewhere`.
//! - **Holds across its yield** ([`through_project`]): a project context manager entered there
//!   holds a scope at every one of its yields (`EffectSummary::holds_task_scope`, joined over
//!   the call graph), at some only (`some-yields`), or a project class enters one in its enter
//!   method (`class-enter`, closed by `task-scope = true` on the class).

use crate::premises::{self, OpenCause};
use crate::{CheckContext, ModuleUnit, SitesBySpan};
use heki_ast::Span;
use heki_ast::text;
use heki_diagnostics::{Diagnostic, OpenRecord, RelatedLocation};
use heki_effect::task_scopes::{
    GeneratorDecorators, HandedOn, HeldScope, HoldsScope, ScopeHeld, ScopeSource,
};
use heki_effect::{FuncKey, TypeCtx, code_kind, ownership};
use heki_ir::walk::{Answer, FnShape};
use heki_ir::{FunctionKind, Inst, InstKind, IrFunction, VarId};
use rustc_hash::FxHashMap;

const CODE: &str = "EFF119";

/// The `with` sites of project context managers down a chain, each in its module.
type WithSites = Vec<(std::path::PathBuf, Span)>;

/// The most related locations a report lists: the `with`, then each project context manager's
/// `with` down to the one making the scope.
const MAX_RELATED: usize = 8;

pub(super) fn run(
    cx: &CheckContext<'_>,
    hand_ons: &HandedOn<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    if !cx.enabled(CODE, unit)
        || code_kind::is_test_module(&unit.input.rel_path, &cx.config.test_files)
    {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let mut sites: Option<SitesBySpan<'_>> = None;
    for f in unit.input.ir.functions.iter() {
        if f.is_class_body
            || f.is_module_body
            || !matches!(
                f.kind,
                FunctionKind::Generator | FunctionKind::AsyncGenerator
            )
            || !has_with(f)
        {
            continue;
        }
        let key = CheckContext::key(unit, f);
        let Some(plain) = plain_generator(cx, hand_ons, &tcx, f, &key) else {
            continue;
        };
        let sites = sites.get_or_insert_with(|| cx.sites_by_span(unit));
        let defs: FxHashMap<VarId, &Inst> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| Some((i.kind.dst()?, i)))
            .collect();
        let shape = FnShape::new(f);
        let types = tcx.infer(f);
        let live = ownership::Live::of(f, &defs);
        let held = ScopeHeld::of(&tcx, &shape, &types, &live, |(b, i)| {
            let span = f.block(b).insts[i].span;
            let here = sites.at(&key.qualname, span);
            here.iter()
                .any(|s| !s.project_callees().is_empty())
                .then_some(span)
        });
        // The catalog symbol of each `with`, once per function when a yield is reported.
        let mut names: Option<FxHashMap<Span, Option<String>>> = None;
        for y in &held.yields {
            let Some(found) = judge(cx, sites, &held, &key, &y.held) else {
                continue;
            };
            let mut open: Vec<&'static OpenCause> = plain.clone();
            open.extend(found.open.iter().copied());
            let names = names.get_or_insert_with(|| scope_names(&tcx, &shape, &types, f));
            report(cx, unit, names, &key, y.span, &found, open, out);
        }
    }
}

/// Whether `f` enters any `with`: a generator without one holds no scope.
fn has_with(f: &IrFunction) -> bool {
    (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| matches!(i.kind, InstKind::EnterWith { .. }))
}

/// The open causes of the Plain generator premise of `f`, or `None` when `f` is no plain
/// generator: a decorator of the table that does not keep the call makes something else of it,
/// and a function the project only hands to calls the catalog says make a context manager of a
/// generator (`wraps-generator`) is one.
fn plain_generator(
    cx: &CheckContext<'_>,
    hand_ons: &HandedOn<'_>,
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    key: &FuncKey,
) -> Option<Vec<&'static OpenCause>> {
    let mut open = Vec::new();
    match GeneratorDecorators::of(f, tcx.module) {
        GeneratorDecorators::Wrapped => return None,
        GeneratorDecorators::Unknown => open.push(&premises::UNKNOWN_DECORATOR),
        GeneratorDecorators::Plain => {}
    }
    match hand_ons.of(key) {
        Answer::Open => open.push(&premises::HANDED_ON),
        Answer::Known([]) => {}
        Answer::Known(refs) if refs.iter().all(|r| r.into_wrapper) => return None,
        Answer::Known(_) => open.push(&premises::HANDED_ON),
    }
    let summary = cx.index.summary(key);
    if summary
        .and_then(|s| s.must_exec.as_deref())
        .is_some_and(|m| m.bound_twice)
    {
        open.push(&premises::BOUND_TWICE);
    }
    Some(open)
}

/// What holds the scope a yield is reported for.
enum Holder {
    /// A catalog task scope made in the function (or a project symbol the configuration marks
    /// `task-scope`).
    Catalog,
    /// Project context managers, the first named, and the `with` sites down the chain.
    Project(String, WithSites),
    /// A project class entering a scope in its enter method, by fqn.
    Class(String),
    /// A task scope the function did not make.
    Elsewhere,
}

struct Found {
    held: HeldScope,
    holder: Holder,
    open: Vec<&'static OpenCause>,
}

/// The scope a yield holding `held` is reported for: an established one first (innermost), else
/// the innermost open one; `None` when no `with` there may hold a task scope.
fn judge(
    cx: &CheckContext<'_>,
    sites: &SitesBySpan<'_>,
    scopes: &ScopeHeld,
    key: &FuncKey,
    held: &[HeldScope],
) -> Option<Found> {
    let mut open: Option<Found> = None;
    for h in held.iter().rev() {
        let (holder, cause) = match h.source {
            ScopeSource::Catalog => (Holder::Catalog, None),
            ScopeSource::Elsewhere => (Holder::Elsewhere, Some(&premises::MADE_ELSEWHERE)),
            // A project manager holding no scope leaves the scopes around it to judge.
            ScopeSource::Project(site) => match through_project(cx, sites, key, site) {
                None => continue,
                Some((name, chain, HoldsScope::Every)) => (Holder::Project(name, chain), None),
                Some((name, chain, _)) => {
                    (Holder::Project(name, chain), Some(&premises::SOME_YIELDS))
                }
            },
            ScopeSource::ProjectClass(k) => {
                let class = &scopes.classes[k as usize];
                let enters = ["__aenter__", "__enter__"].iter().any(|m| {
                    (cx.decls.mro_method(class, m))
                        .and_then(|enter| cx.index.summary(&enter))
                        .is_some_and(|s| s.enters_task_scope)
                });
                if !enters {
                    continue;
                }
                (Holder::Class(class.clone()), Some(&premises::CLASS_ENTER))
            }
        };
        let found = Found {
            held: *h,
            holder,
            open: cause.into_iter().collect(),
        };
        if found.open.is_empty() {
            return Some(found);
        }
        open.get_or_insert(found);
    }
    open
}

/// The project context managers the call at `site` of `key` runs, when one may hold a task
/// scope: the first one's name, the `with` sites down the chain to the manager making the
/// scope, and whether every one holds it at every yield (every implementation the call can run,
/// R2).
fn through_project(
    cx: &CheckContext<'_>,
    sites: &SitesBySpan<'_>,
    key: &FuncKey,
    site: Span,
) -> Option<(String, WithSites, HoldsScope)> {
    let here = sites.at(&key.qualname, site);
    let callees: Vec<&FuncKey> = here
        .iter()
        .flat_map(|s| s.project_callees())
        .map(|bc| &bc.callee)
        .collect();
    let holds = |k: &FuncKey| {
        cx.index
            .summary(k)
            .map_or(HoldsScope::None, |s| s.holds_task_scope)
    };
    let best = callees.iter().map(|k| holds(k)).max()?;
    if best == HoldsScope::None {
        return None;
    }
    let complete = here.iter().all(|s| s.complete);
    let every = complete && callees.iter().all(|k| holds(k) == HoldsScope::Every);
    let first = callees.iter().find(|k| holds(k) == best)?;
    Some((
        first.qualname.clone(),
        chain_below(cx, first),
        if every {
            HoldsScope::Every
        } else {
            HoldsScope::Some
        },
    ))
}

/// The `with` sites of project context managers below `cm` holding its scope: each step the
/// first call of a project manager holding one at every yield that a yield of the manager above
/// needs, at most [`MAX_RELATED`] - 1.
fn chain_below(cx: &CheckContext<'_>, cm: &FuncKey) -> WithSites {
    let mut out = Vec::new();
    let mut at = cm.clone();
    // A manager on the chain holds a scope, so it has its facts and its module.
    while out.len() + 1 < MAX_RELATED
        && let Some(facts) = cx.index.summary(&at).and_then(|s| s.task_scopes.as_deref())
        && let Some(path) = cx.index.file_of(&at)
    {
        let file = &cx.index.files[path];
        let next = (facts.needs.iter().flatten()).find_map(|span| {
            file.call_sites
                .iter()
                .filter(|s| s.caller == at && s.span == *span)
                .flat_map(|s| s.project_callees())
                .find(|bc| {
                    (cx.index.summary(&bc.callee))
                        .is_some_and(|c| c.holds_task_scope == HoldsScope::Every)
                })
                .map(|bc| (*span, bc.callee.clone()))
        });
        let Some((span, callee)) = next else {
            break;
        };
        out.push((path.to_path_buf(), span));
        if out.iter().filter(|(_, s)| *s == span).count() > 1 {
            break;
        }
        at = callee;
    }
    out
}

/// The catalog symbol (or class) each `with` of `f` makes its scope from, by the span it is
/// entered at: one pass over `f` with the shape and types [`run`] built for it.
fn scope_names(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, heki_effect::Val>,
    f: &IrFunction,
) -> FxHashMap<Span, Option<String>> {
    let name = |mgr: VarId| {
        let mgr = shape.copy_root(mgr);
        if let Some((_, inst)) = shape.defining(mgr)
            && let heki_effect::Callee::External(symbol) =
                heki_effect::consumption::resolve_inst(tcx, types, &inst.kind)
        {
            return Some(symbol);
        }
        match types.get(&mgr) {
            Some(heki_effect::Val::Inst(class, _)) => Some(class.clone()),
            _ => None,
        }
    };
    let mut out = FxHashMap::default();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::EnterWith { mgr, .. } = i.kind {
            out.entry(i.span).or_insert_with(|| name(mgr));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    names: &FxHashMap<Span, Option<String>>,
    key: &FuncKey,
    span: Span,
    found: &Found,
    open: Vec<&'static OpenCause>,
    out: &mut Vec<Diagnostic>,
) {
    let path = unit.input.path.as_path();
    let line = cx.line(path, found.held.entered_at);
    let (scope, target) = match &found.holder {
        Holder::Catalog | Holder::Elsewhere => {
            let name = (names.get(&found.held.entered_at).cloned().flatten())
                .unwrap_or_else(|| "task".into());
            (format!("the `{name}` scope"), name)
        }
        Holder::Project(name, _) => (
            format!("the task scope `{name}` holds across its `yield`"),
            name.clone(),
        ),
        Holder::Class(class) => (
            format!("the task scope `{class}` enters in its enter method"),
            class.clone(),
        ),
    };
    let message = text![
        format!("`{}` yields while {scope}, entered at line ", key.qualname),
        line,
        ", is open: a cancellation of the scope while the generator is suspended lands in the \
         code iterating it"
    ];
    let help = "move the yield out of the scope (bound only the wait for the next item), or make \
                the function a context manager";
    let mut related: Vec<RelatedLocation> = vec![cx.related_at(
        path,
        found.held.entered_at,
        "the task scope is entered here".to_owned(),
    )];
    if let Holder::Project(_, chain) = &found.holder {
        for (p, s) in chain {
            related.push(cx.related_at(
                p,
                *s,
                "a project context manager holding the scope enters the next one here".to_owned(),
            ));
        }
    }
    let at = Some(related[0].clone());
    let d = cx
        .emit(
            out,
            CODE,
            unit,
            span,
            &key.qualname,
            target,
            message,
            Some(help.into()),
            &[],
        )
        .expect("`run` checked that EFF119 runs on the unit");
    d.related = related;
    d.certainty = premises::tier(CODE, open.is_empty()).at_most(d.certainty);
    if cx.open_premises {
        d.open_records = (open.iter())
            .map(|c| OpenRecord::from(c.open_at(at.clone(), None)))
            .collect();
    }
}
