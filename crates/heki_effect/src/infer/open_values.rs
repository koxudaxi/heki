//! The values whose class rests on a true `isinstance` test of a class another class may pass,
//! beyond the blocks the test guards ([`super::NarrowedVals::certain_val_at`]).

use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{BlockId, InstKind, VarId};
use rustc_hash::FxHashSet;

/// The owner of the steps of [`open_values`].
const OPEN_VALUES_OWNER: &str = "heki_effect::infer::open_values";

/// The values an open value (`open_at(bb, var)`: the checks guarding block `bb` leave the value
/// `var` names open) flows into: a phi joining one, typed as the checks guarding the phi's block
/// narrow its inputs, and a value read from one through its class ([`read_through_class`]). A
/// class the test lets through need not define a method or an attribute as the tested class
/// declares it, so what is read so is of a class known no better than the open value's,
/// whatever the declarations say. Where a true test decides the class of such a value
/// (`decided_at(bb, var)`), what is read from it there rests on that test alone, and so does a
/// phi's input a test decides on the edge it comes in by (`decided_input(phi, pred)`).
pub(super) fn open_values(
    shape: &FnShape<'_>,
    open_at: impl Fn(BlockId, VarId) -> bool,
    decided_at: impl Fn(BlockId, VarId) -> bool,
    decided_input: impl Fn(VarId, BlockId) -> bool,
) -> FxHashSet<VarId> {
    let f = shape.f;
    let mut starts = Vec::new();
    for b in &f.blocks {
        let joined = (b.phis.iter()).filter(|p| {
            (p.incoming.iter())
                .any(|(q, v)| *v != p.dst && open_at(b.id, *v) && !decided_input(p.dst, *q))
        });
        starts.extend(joined.map(|p| p.dst));
        let read = (b.insts.iter()).filter_map(|i| read_through_class(&i.kind));
        starts.extend(
            read.filter(|(_, from)| open_at(b.id, *from))
                .map(|(dst, _)| dst),
        );
    }
    let next = |v: VarId, out: &mut Vec<VarId>| {
        for u in shape.readers(v) {
            match *u {
                Use::Inst(bb, _) if decided_at(bb, v) => {}
                Use::Phi(bb, i) => {
                    let phi = &f.block(bb).phis[i as usize];
                    let joined =
                        (phi.incoming.iter()).any(|(q, x)| *x == v && !decided_input(phi.dst, *q));
                    out.extend(joined.then_some(phi.dst));
                }
                Use::Inst(bb, i) => out.extend(
                    read_through_class(&f.block(bb).insts[i as usize].kind)
                        .filter(|(_, from)| *from == v)
                        .map(|(dst, _)| dst),
                ),
                Use::Terminator(_) => {}
            }
        }
    };
    let mut open = FxHashSet::default();
    // Each value is visited once, within the budget of the function's units.
    let budget = Budget::of_function(OPEN_VALUES_OWNER, f);
    let _ = reach(&budget, starts, next, |v| {
        open.insert(v);
        Visit::<()>::Expand
    });
    open
}

/// The value `kind` binds and the operand it reads it from through that operand's class: a copy,
/// the result of a method call or of calling the operand, an attribute, an item, an iterator and
/// what it yields, an awaited result, and what `with` binds.
fn read_through_class(kind: &InstKind) -> Option<(VarId, VarId)> {
    match *kind {
        InstKind::Copy { dst, src: from }
        | InstKind::MethodCall {
            dst, recv: from, ..
        }
        | InstKind::Call {
            dst,
            callee_var: Some(from),
            ..
        }
        | InstKind::AttrLoad { dst, obj: from, .. }
        | InstKind::SubscriptLoad { dst, obj: from, .. }
        | InstKind::MakeIter {
            dst,
            iterable: from,
            ..
        }
        | InstKind::IterNext {
            dst, iter: from, ..
        }
        | InstKind::Await { dst, value: from }
        | InstKind::EnterWith { dst, mgr: from, .. } => Some((dst, from)),
        _ => None,
    }
}
