//! The values whose class rests on a true `isinstance` test of a class another class may pass,
//! beyond the blocks the test guards ([`super::NarrowedVals::certain_val_at`]).

use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{BlockId, BuiltinKind, ConstLiteral, DictEntry, InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

/// The owner of the steps of [`open_values`].
const OPEN_VALUES_OWNER: &str = "heki_effect::infer::open_values";

/// The values an open value (`open_at(bb, var)`: the checks guarding block `bb` leave the value
/// `var` names open) flows into: a phi joining one, typed as the checks guarding the phi's block
/// narrow its inputs, and a value made from one ([`sources`]). A class the test lets through need
/// not define a method or an attribute as the tested class declares it, so what is read so is of
/// a class known no better than the open value's, whatever the declarations say. A read of a
/// closure cell an enclosing function binds to such a value is one too (`open_read`). Where a
/// true test decides the class of such a value (`decided_at(bb, var)`), what is read from it
/// there rests on that test alone, and so does a phi's input a test decides on the edge it comes
/// in by (`decided_input(phi, pred)`). `outside(kind)` says whether the call `kind` runs no code
/// of the project.
pub(super) fn open_values(
    shape: &FnShape<'_>,
    open_at: impl Fn(BlockId, VarId) -> bool,
    decided_at: impl Fn(BlockId, VarId) -> bool,
    decided_input: impl Fn(VarId, BlockId) -> bool,
    outside: impl Fn(&InstKind) -> bool,
    open_read: impl Fn(&InstKind) -> bool,
) -> FxHashSet<VarId> {
    let f = shape.f;
    // The reads of each item of a tuple display at its position ([`position`]).
    let mut item_reads: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(item) = position(shape, &inst.kind) {
            item_reads.entry(item).or_default().extend(inst.kind.dst());
        }
    }
    let flows = |kind: &InstKind, from: VarId, out: &mut Vec<VarId>| {
        flows_into(shape, kind, from, &outside, &item_reads, out);
    };
    let mut starts = Vec::new();
    let mut open = Vec::new();
    for b in &f.blocks {
        let joined = (b.phis.iter()).filter(|p| {
            (p.incoming.iter())
                .any(|(q, v)| *v != p.dst && open_at(b.id, *v) && !decided_input(p.dst, *q))
        });
        starts.extend(joined.map(|p| p.dst));
        for inst in &b.insts {
            if open_read(&inst.kind) {
                starts.extend(inst.kind.dst());
            }
            open.clear();
            let _ = sources(&inst.kind, &outside, |from| {
                if open_at(b.id, from) && !open.contains(&from) {
                    open.push(from);
                }
            });
            for &from in &open {
                flows(&inst.kind, from, &mut starts);
            }
        }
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
                Use::Inst(bb, i) => flows(&f.block(bb).insts[i as usize].kind, v, out),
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

/// The values the operand `from` of `kind` flows into: the value `kind` makes of it
/// ([`sources`]). An unpacking or a constant index reads the item of a tuple display at its
/// position ([`position`]): the item flows into the display and into those reads of it
/// (`item_reads`), and such a read takes nothing from the rest of the display.
fn flows_into(
    shape: &FnShape<'_>,
    kind: &InstKind,
    from: VarId,
    outside: &impl Fn(&InstKind) -> bool,
    item_reads: &FxHashMap<VarId, Vec<VarId>>,
    out: &mut Vec<VarId>,
) {
    if position(shape, kind).is_some() {
        return;
    }
    let mut read = false;
    let Some(dst) = sources(kind, outside, |v| read |= v == from) else {
        return;
    };
    if read {
        out.push(dst);
        if let InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            ..
        } = kind
        {
            out.extend(item_reads.get(&from).into_iter().flatten());
        }
    }
}

/// The item of a tuple display `kind` reads by a constant index in it (an unpacking reads each
/// target's position so), where no item is unpacked into the display (`(*xs, x)`).
fn position(shape: &FnShape<'_>, kind: &InstKind) -> Option<VarId> {
    let InstKind::SubscriptLoad {
        obj,
        index,
        is_slice: false,
        ..
    } = kind
    else {
        return None;
    };
    let InstKind::AllocBuiltin {
        kind: BuiltinKind::Tuple,
        elems,
        ..
    } = &shape.inst(*obj)?.kind
    else {
        return None;
    };
    let InstKind::Const {
        literal: ConstLiteral::Int(n),
        ..
    } = shape.inst(*index)?.kind
    else {
        return None;
    };
    if shape.f.starred.iter().any(|(d, _)| d == obj) {
        return None;
    }
    let len = i64::try_from(elems.len()).ok()?;
    let at = usize::try_from(if n < 0 { len + n } else { n }).ok()?;
    elems.get(at).copied()
}

/// The value `kind` makes and each operand it is made from (`each`): what it reads through the
/// operand's class ([`read_through_class`]), an operator's result from both operands, a display
/// from its items (keys and values), and a comprehension or generator from what it iterates and
/// holds. A call that runs no code of the project (`outside`) gives what it reads of what it is
/// handed, so its result is made from every operand.
fn sources(
    kind: &InstKind,
    outside: &impl Fn(&InstKind) -> bool,
    mut each: impl FnMut(VarId),
) -> Option<VarId> {
    match kind {
        InstKind::AllocBuiltin { dst, elems, .. } => {
            elems.iter().copied().for_each(each);
            Some(*dst)
        }
        InstKind::DictLiteral { dst, entries } => {
            for e in entries {
                match *e {
                    DictEntry::KeyValue { key, value } => {
                        each(key);
                        each(value);
                    }
                    DictEntry::Unpack { dict } => each(dict),
                }
            }
            Some(*dst)
        }
        InstKind::BinOp { dst, lhs, rhs, .. } => {
            each(*lhs);
            each(*rhs);
            Some(*dst)
        }
        InstKind::UnaryOp { dst, operand, .. } => {
            each(*operand);
            Some(*dst)
        }
        InstKind::MakeGenExpr {
            dst,
            outer_iter,
            captured,
            ..
        } => {
            each(*outer_iter);
            captured.iter().copied().for_each(each);
            Some(*dst)
        }
        InstKind::Call {
            dst,
            callee_var,
            callee,
            args,
            kwargs,
            ..
        } if heki_ir::comprehension_id(*callee_var, callee).is_some() || outside(kind) => {
            callee_var.iter().chain(args).copied().for_each(&mut each);
            kwargs.iter().for_each(|(_, v)| each(*v));
            Some(*dst)
        }
        InstKind::MethodCall {
            dst,
            recv,
            args,
            kwargs,
            ..
        } if outside(kind) => {
            std::iter::once(recv)
                .chain(args)
                .copied()
                .for_each(&mut each);
            kwargs.iter().for_each(|(_, v)| each(*v));
            Some(*dst)
        }
        _ => {
            let (dst, from) = read_through_class(kind)?;
            each(from);
            Some(dst)
        }
    }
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
