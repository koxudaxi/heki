//! The loops over items heki does not follow that `EFF103` leaves out of its exact tier
//! (`premises::ROUND_TRIP_PER_ITEM`). Its claim holds for them too, as it says nothing of the
//! items: this decides only where one statement for all of them could save round trips.

use crate::mut_rules::CallInst;
use crate::premises::{self, ConditionCause};
use heki_effect::resolver::{Callee, Val, batch_size};
use heki_effect::{CallHop, TypeCtx};
use heki_ir::walk::{Answer, Budget};
use heki_ir::{FunctionId, ItemOrigin, ItemOrigins, ItemSource};

/// The databases that run in the process: a statement costs no round trip.
const IN_PROCESS: &[&str] = &["sqlite3.", "duckdb."];

/// Why a loop is left out that sends a statement by one of `calls` on each iteration.
pub(super) fn in_process(calls: &[&CallHop]) -> Option<&'static ConditionCause> {
    let runs_here = |h: &&CallHop| IN_PROCESS.iter().any(|p| h.callee.starts_with(p));
    (calls.iter().any(runs_here)).then_some(&premises::DATABASE_IN_THE_PROCESS)
}

/// Why the loop `li` of function `f` is left out whatever it sends, for what it steps through.
pub(super) fn left_out(
    tcx: &TypeCtx<'_>,
    (origins, budget): (&ItemOrigins<'_>, &Budget),
    (f, li): (FunctionId, usize),
) -> Option<&'static ConditionCause> {
    let ix = origins.index(f);
    let Some(items) = ix.loop_iterable(&ix.f.loops[li]) else {
        return Some(&premises::WHILE_LOOP);
    };
    let Answer::Known(bounds) = origins.bounds_of(budget, f, items) else {
        return None;
    };
    let causes = |o: &ItemOrigin| cause_of(tcx, origins, o);
    let causes: Option<Vec<&ConditionCause>> = bounds.iter().map(causes).collect();
    causes?.into_iter().next()
}

/// Whether the code fixes how many items `origin` gives, or each stands for many.
fn cause_of(
    tcx: &TypeCtx<'_>,
    origins: &ItemOrigins<'_>,
    origin: &ItemOrigin,
) -> Option<&'static ConditionCause> {
    let (block, index) = match origin.source {
        ItemSource::Fixed => return Some(&premises::ROUND_TRIPS_FIXED),
        ItemSource::Call { block, index } => (block, index),
        ItemSource::Param(_) | ItemSource::ParamPart(_) | ItemSource::Receiver => return None,
    };
    let f = tcx.ir().function(origin.function);
    let inst = &f.block(block).insts[index as usize];
    let types = tcx.infer_at(f, inst);
    // Unmetered: a call has as many operands as the source writes. Counted for `--walk-steps`,
    // since a function is asked once for each generator expression in it.
    Budget::unmetered("heki_rules::eff_rules::round_trips::types").take(types.len());
    if let Some(Val::Ref(class)) = types.get(&inst.kind.dst()?) {
        let class = tcx.project.canonical(class);
        return (tcx.project.is_enumeration(&class)).then_some(&premises::ROUND_TRIPS_FIXED);
    }
    let ix = origins.index(origin.function);
    let fixed_int = |v| ix.fixed_int(v);
    let batches = origins.batch_step(origin.function, inst).is_some()
        || CallInst::of(&inst.kind).is_some_and(|call| match call.callee(tcx, &types) {
            Callee::External(symbol) => batch_size(&symbol, inst, fixed_int).is_some(),
            Callee::Project(keys, binds) => tcx.gives_batches((&keys, binds), inst, fixed_int),
            Callee::TooMany(_) | Callee::Unresolved => false,
        });
    batches.then_some(&premises::BATCHES)
}
