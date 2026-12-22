//! The loops over items heki does not follow that `EFF103` leaves out of its exact tier
//! (`premises::ROUND_TRIP_PER_ITEM`). Its claim holds for them too, as it says nothing of the
//! items: this decides only where one statement for all of them could save round trips.

use crate::mut_rules::CallInst;
use crate::premises::{self, ConditionCause};
use heki_effect::resolver::{Callee, Val};
use heki_effect::{CallHop, TypeCtx};
use heki_ir::walk::{Answer, Budget};
use heki_ir::{FunctionId, ItemOrigin, ItemOrigins, ItemSource, VarId};
use rustc_hash::FxHashMap;

/// The databases that run in the process: a statement costs no round trip.
const IN_PROCESS: &[&str] = &["sqlite3.", "duckdb."];

/// The library calls whose items are batches of the items they are passed.
const BATCHING_CALLS: &[&str] = &[
    "itertools.batched",
    "more_itertools.batched",
    "more_itertools.chunked",
    "more_itertools.chunked_even",
    "more_itertools.ichunked",
    "more_itertools.sliced",
];

/// Why a loop is left out that sends a statement by one of `calls` on each iteration.
pub(super) fn in_process(calls: &[&CallHop]) -> Option<&'static ConditionCause> {
    let runs_here = |h: &&CallHop| IN_PROCESS.iter().any(|p| h.callee.starts_with(p));
    (calls.iter().any(runs_here)).then_some(&premises::DATABASE_IN_THE_PROCESS)
}

/// Why the loop `li` of function `f` is left out whatever it sends, for what it steps through.
/// `types` are those of `f`.
pub(super) fn left_out(
    tcx: &TypeCtx<'_>,
    (origins, budget): (&ItemOrigins<'_>, &Budget),
    (f, li): (FunctionId, usize),
    types: &FxHashMap<VarId, Val>,
) -> Option<&'static ConditionCause> {
    let ix = origins.index(f);
    let Some(items) = ix.loop_iterable(&ix.f.loops[li]) else {
        return Some(&premises::WHILE_LOOP);
    };
    let Answer::Known(bounds) = origins.bounds_of(budget, f, items) else {
        return None;
    };
    let causes = |o: &ItemOrigin| {
        if o.function == f {
            cause_of(tcx, origins, o, types)
        } else {
            cause_of(tcx, origins, o, &tcx.infer(tcx.ir().function(o.function)))
        }
    };
    let causes: Option<Vec<&ConditionCause>> = bounds.iter().map(causes).collect();
    causes?.into_iter().next()
}

/// Whether the code fixes how many items `origin` gives, or each stands for many.
fn cause_of(
    tcx: &TypeCtx<'_>,
    origins: &ItemOrigins<'_>,
    origin: &ItemOrigin,
    types: &FxHashMap<VarId, Val>,
) -> Option<&'static ConditionCause> {
    let (block, index) = match origin.source {
        ItemSource::Fixed => return Some(&premises::ROUND_TRIPS_FIXED),
        ItemSource::Call { block, index } => (block, index),
        ItemSource::Param(_) | ItemSource::ParamPart(_) | ItemSource::Receiver => return None,
    };
    let inst = &tcx.ir().function(origin.function).block(block).insts[index as usize];
    if let Some(Val::Ref(class)) = types.get(&inst.kind.dst()?) {
        let class = tcx.project.canonical(class);
        return (tcx.project.is_enumeration(&class)).then_some(&premises::ROUND_TRIPS_FIXED);
    }
    let batches = origins.is_batch_range(origin.function, inst)
        || CallInst::of(&inst.kind).is_some_and(|call| {
            matches!(call.callee(tcx, types), Callee::External(s) if BATCHING_CALLS.contains(&s.as_str()))
        });
    batches.then_some(&premises::BATCHES)
}
