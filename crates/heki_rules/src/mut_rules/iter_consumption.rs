//! `MUT106` (`iterator-double-consumption`, opt-in): a single-pass iterator or generator (an
//! SSA value that is not rebound) consumed a second time; the second pass gets no items of it.
//!
//! The first consumption must run to exhaustion (a `for` loop leaving early is the partial-pass
//! idiom), and the second must be reachable from where the first finished along normal control
//! flow without passing the source's definition again (exclusive branches never pair). A source
//! defined outside a loop and consumed to exhaustion inside it is exhausted on the next
//! iteration.

mod certainty;

use crate::eff_rules::fanout_exclusive::call_parts;
use crate::imp_rules::tier::leave_open;
use crate::mut_rules::{CallInst, bind_arguments};
use crate::premises;
use crate::{CheckContext, ModuleUnit, SitesBySpan};
use certainty::Certainty;
use heki_ast::Span;
use heki_ast::text;
use heki_diagnostics::Diagnostic;
use heki_effect::consumption::{Consumption, IterFlow, Roots};
use heki_effect::{Callee, EffectSummary, Facts, SiteRole};
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{BlockId, InstKind, IrFunction, LoopBound, NaturalLoop, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::mem::discriminant;

pub(super) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("MUT106", unit) {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let sites = cx.sites_by_span(unit);
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        let types = tcx.infer(f);
        let qualname = CheckContext::key(unit, f).qualname;
        let ix = heki_ir::FnIndex::new(f, &unit.input.ir.constants);
        // The project callees the call sites record (`site_call`).
        let fn_sites = sites.of(&qualname);
        let recorded = |inst: &heki_ir::Inst| {
            Some(super::site_call(&|v| ix.shape.inst(v), fn_sites, inst, false)?.callee)
        };
        let mut flow = IterFlow::new(&ix.shape, &tcx, &types, Roots::SinglePass, &recorded);
        if flow.root_of.is_empty() {
            continue;
        }
        add_callee_consumption(cx, &sites, &qualname, f, &mut flow);
        if !flow.events.iter().any(|c| c.full) {
            continue;
        }
        flow.events.sort_by_key(|c| c.span);
        let (types, narrowed) = tcx.infer_narrowed(f);
        let owner = "mut_rules::iter_consumption";
        heki_effect::with_paths(&tcx, f, &types, owner, |paths, ix| {
            let dom = paths.block_dominators().map(Some).open_means(None);
            let live = |b| ix.decided().is_live(b) && dom.as_ref().is_none_or(|d| d.reaches(b));
            flow.events.retain(|e| live(e.block));
            let mut seen = FxHashSet::default();
            let insts = f.blocks.iter().flat_map(|b| &b.insts);
            let places = insts.map(|i| (i.span, discriminant(&i.kind)));
            let certainty = Certainty {
                cx,
                tcx: &tcx,
                ix,
                flow: &flow,
                types: &types,
                narrowed: &narrowed,
                paths,
                dominators: dom,
                ended: ended(&flow, &ix.shape, paths.budget),
                copied: places.filter(|at| !seen.insert(*at)).collect(),
            };
            report(unit, &qualname, &certainty, out);
        });
    }
}

/// Whether the body of the project callee `key` runs at the call at `span` of `qualname`, by its
/// call site ([`heki_effect::ProjectIndex::delivery`]): an `async def` that is neither awaited
/// nor driven, a generator function, and a function an offloading decorator runs on another
/// thread do not run there.
fn body_runs<'a>(
    cx: &CheckContext<'a>,
    sites: &SitesBySpan<'a>,
    qualname: &str,
    span: Span,
    key: &heki_effect::FuncKey,
) -> Option<&'a EffectSummary> {
    let summary = cx.index.summary(key)?;
    sites
        .at(qualname, span)
        .iter()
        .filter(|s| s.role == SiteRole::Call)
        .filter(|s| s.project_callees().iter().any(|bc| bc.callee == *key))
        .any(|s| {
            cx.index
                .delivery(s, summary)
                .is_some_and(|d| d.from == Facts::Body)
        })
        .then_some(summary)
}

/// Calls of project functions that iterate a parameter to exhaustion consume the argument (every
/// CHA candidate must, and its body must run at the call).
fn add_callee_consumption(
    cx: &CheckContext<'_>,
    sites: &SitesBySpan<'_>,
    qualname: &str,
    f: &IrFunction,
    flow: &mut IterFlow,
) {
    let mut found = Vec::new();
    for bb in &f.blocks {
        for (index, inst) in bb.insts.iter().enumerate() {
            let Some((args, kwargs, star_from)) = call_parts(&inst.kind) else {
                continue;
            };
            let recv = CallInst::of(&inst.kind).and_then(|call| Some(call.recv?.0));
            // Past a `*` argument, the parameter an argument binds is not known.
            let positional =
                &args[..star_from.map_or(args.len(), |s| usize::from(s).min(args.len()))];
            let Some(Callee::Project(keys, binds_recv)) = flow.callees.get(&(bb.id, index)) else {
                continue;
            };
            // An abstract method never runs: an override does.
            let runs = |key: &&_| !cx.index.summary(key).is_some_and(|s| s.is_abstract());
            let consumed = keys.iter().filter(runs).map(|key| {
                let summary = body_runs(cx, sites, qualname, inst.span, key);
                let decl = cx.decls.function_decl(key).cloned().unwrap_or_default();
                let mask = summary.map_or(0, |s| s.consumes_params);
                let bound = bind_arguments(&decl, *binds_recv, recv, (0, positional), kwargs);
                (bound.into_iter())
                    .filter(|(p, _)| *p < 64 && mask & (1u64 << p) != 0)
                    .map(|(_, v)| v)
                    .collect::<FxHashSet<VarId>>()
            });
            let consumed = consumed.reduce(|a, b| &a & &b);
            let mut values: Vec<VarId> = consumed.into_iter().flatten().collect();
            values.sort();
            found.push((bb.id, index, inst.span, values));
        }
    }
    for (block, index, span, values) in found {
        flow.add_full(block, index, span, &values);
    }
}

/// Why a consumption sees an exhausted iterator.
enum Prior<'c> {
    /// Consumed to exhaustion before, by this consumption, and whether on every path.
    Before(&'c Consumption, bool),
    /// Consumed to exhaustion by the previous iteration of this loop (its index).
    Loop(usize),
}

fn report<'c>(
    unit: &ModuleUnit<'_>,
    qualname: &str,
    certainty: &Certainty<'c, '_>,
    out: &mut Vec<Diagnostic>,
) {
    let (cx, flow, f) = (certainty.cx, certainty.flow, certainty.ix.f);
    for (j, c2) in flow.events.iter().enumerate() {
        let follows = |&s: &VarId| Some((s, prior(certainty, j, s)?));
        let doubled: Vec<(VarId, Prior<'c>)> = c2.roots.iter().filter_map(follows).collect();
        for (s, why) in &doubled {
            // `list(e)` twice with `e = enumerate(rows)`: report `e`, not also `rows`.
            let inner = (doubled.iter()).any(|(o, _)| o != s && flow.expand(&[*o]).contains(s));
            let named = name_of(f, flow, *s).filter(|_| !inner);
            let Some((name, (first, open))) =
                named.and_then(|name| Some((name, certainty.first_and_open(c2, *s, why)?)))
            else {
                continue;
            };
            let line = |span: Span| cx.line(&unit.input.path, span);
            let how = match why {
                Prior::Before(..) => text!["already consumed at line ", line(first.span)],
                // The header evaluates the loop's target or condition on the loop's own line;
                // `while flag:` over a local evaluates nothing there.
                Prior::Loop(li) => match f.block(f.loops[*li].header).insts.first() {
                    Some(i) => text![
                        "consumed by the previous iteration of the loop at line ",
                        line(i.span)
                    ],
                    None => "consumed by the previous iteration of its loop".into(),
                },
            };
            let gets = match open.contains(&&premises::TAKES_OTHER_ITEMS) {
                true => ", so this pass gets no items from it",
                false => ", so this pass sees no items",
            };
            let d = cx.emit(
                out,
                "MUT106",
                unit,
                c2.span,
                qualname,
                name.clone(),
                text![
                    format!("`{name}` is a single-pass iterator "),
                    how,
                    gets
                ],
                Some(
                    "build a `list` once to iterate it more than once, or create a new iterator for each pass"
                        .to_owned(),
                ),
                &[],
            );
            if let Some(d) = d {
                leave_open(cx, d, &open);
            }
        }
    }
}

/// The earlier exhaustion of root `s` that consumption `j` follows, if any: the first in the source
/// that ends on every path to it, else the first that ends on some.
fn prior<'c>(certainty: &Certainty<'c, '_>, j: usize, s: VarId) -> Option<Prior<'c>> {
    let (ix, flow) = (certainty.ix, certainty.flow);
    let (shape, c2) = (&ix.shape, &flow.events[j]);
    let def_block = flow.def_at.get(&s).map(|(b, _)| *b);
    let mut firsts = (flow.events.iter().enumerate())
        .filter(|(i, c1)| *i != j && c1.full && c1.roots.contains(&s));
    if let Some((_, first)) = (firsts.clone()).find(|(_, c1)| certainty.always_before(c1, c2)) {
        return Some(Prior::Before(first, true));
    }
    let ended = certainty.ended.get(&(s, c2.block));
    if let Some((_, first)) = firsts.find(|(i, _)| ended.is_some_and(|e| e.contains(i))) {
        return Some(Prior::Before(first, false));
    }
    if !c2.full {
        return None;
    }
    // The innermost loop that repeats the consumption on the same object.
    (shape.f.loops.iter().enumerate())
        .filter(|(_, lp)| shape.in_body(lp, c2.block))
        .filter(|(_, lp)| def_block.is_none_or(|d| !shape.in_body(lp, d)))
        .filter(|(_, lp)| !matches!(lp.bound, LoopBound::ConstSmall(0 | 1)))
        // Consuming the rest of `s` inside a loop over it ends the loop.
        .filter(|(_, lp)| (ix.loop_iterable(lp)).is_none_or(|it| !flow.expand(&[it]).contains(&s)))
        .filter(|(_, lp)| {
            let walked = lead_on(shape, certainty.paths.budget, c2.done.0, |b| match b {
                _ if b == lp.header => Visit::Stop(()),
                _ if shape.in_body(lp, b) => Visit::Expand,
                _ => Visit::Prune,
            });
            // Past the budget, the pass is not known to be repeated, and is not reported.
            walked == Answer::Known(Some(()))
        })
        .max_by_key(|(_, lp)| lp.depth)
        .map(|(li, _)| Prior::Loop(li))
}

/// Normal-flow successors of `b`, without the back edges of loops that run at most once.
fn successors(shape: &FnShape<'_>, b: BlockId) -> Vec<BlockId> {
    let once = |lp: &NaturalLoop| matches!(lp.bound, LoopBound::ConstSmall(0 | 1));
    let around = |s, lp: &NaturalLoop| lp.header == s && shape.in_body(lp, b) && once(lp);
    let mut out = shape.f.block(b).terminator.successors();
    out.retain(|s| !shape.innermost(*s).is_some_and(|lp| around(*s, lp)));
    out
}

/// Walk on from the end of the block `from` over [`successors`].
fn lead_on<T>(
    shape: &FnShape<'_>,
    budget: &Budget,
    from: BlockId,
    visit: impl FnMut(BlockId) -> Visit<T>,
) -> Answer<Option<T>> {
    let next = |b, out: &mut Vec<BlockId>| out.extend(successors(shape, b));
    reach(budget, successors(shape, from), next, visit)
}

/// Per iterator and block, the first two full passes in the source whose end leads on to the
/// block: two, as a pass does not follow itself.
type Ended = FxHashMap<(VarId, BlockId), Vec<usize>>;

/// Only for iterators with another pass. Going around the iterator's definition binds a fresh
/// object. Past the budget, the passes found so far: one they do not lead to is not reported.
fn ended(flow: &IterFlow, shape: &FnShape<'_>, budget: &Budget) -> Ended {
    let mut seen = FxHashSet::default();
    let roots = flow.events.iter().flat_map(|e| &e.roots);
    let again: FxHashSet<_> = roots.filter(|r| !seen.insert(*r)).collect();
    let mut ended = Ended::default();
    for (i, pass) in flow.events.iter().enumerate().filter(|(_, e)| e.full) {
        for &root in pass.roots.iter().filter(|r| again.contains(r)) {
            let bound = flow.def_at.get(&root).map(|(b, _)| *b);
            let _ = lead_on(shape, budget, pass.done.0, |b| {
                let before = ended.entry((root, b)).or_default();
                if Some(b) == bound || before.len() == 2 {
                    return Visit::<()>::Prune;
                }
                before.push(i);
                Visit::Expand
            });
        }
    }
    ended
}

/// The source's variable name: its own (a parameter, an annotated local) or the first name it
/// is bound to. Unnamed temporaries are never reported.
fn name_of(f: &IrFunction, flow: &IterFlow, s: VarId) -> Option<String> {
    let proper = |v: VarId| f.var_name(v).filter(|n| !n.starts_with('.'));
    if let Some(n) = proper(s) {
        return Some(n.to_owned());
    }
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i.kind {
            InstKind::Copy { dst, .. } if flow.root_of.get(&dst) == Some(&s) => {
                proper(dst).map(|n| (i.span, n))
            }
            _ => None,
        })
        .min_by_key(|(span, _)| span.start)
        .map(|(_, n)| n.to_owned())
}
