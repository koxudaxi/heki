//! The values whose class rests on a true `isinstance` test of a class another class may pass,
//! beyond the blocks the test guards ([`super::NarrowedVals::certain_val_at`]).

use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{BlockId, BuiltinKind, ConstLiteral, InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::types::{Change, Container, Elem, Operands};

/// The owner of the steps of [`open_values`].
const OPEN_VALUES_OWNER: &str = "heki_effect::infer::open_values";

/// The values an open value (`open_at(bb, var)`: the checks guarding block `bb` leave the value
/// `var` names open) flows into: a phi joining one, typed as the checks guarding the phi's block
/// narrow its inputs, and a value made from one ([`made_from`]). A class the test lets through
/// need not define a method or an attribute as the tested class declares it, so what is made so
/// is of a class known no better than the open value's, whatever the declarations say. A read of
/// a closure cell an enclosing function binds to such a value is one too (`open_read`), and so is
/// a display the function adds one to ([`added_to`]). Where a true test decides the class of such
/// a value (`decided_at(bb, var)`), what is read from it there rests on that test alone, and so
/// does a phi's input a test decides on the edge it comes in by (`decided_input(phi, pred)`).
/// `outside(var, method)` says whether a call of `var`, or of its method `method`, calls a
/// function or class outside the project, and `display_of(var)` which display built in the
/// function the variable holds, of which kind.
pub(super) fn open_values(
    shape: &FnShape<'_>,
    open_at: impl Fn(BlockId, VarId) -> bool,
    decided_at: impl Fn(BlockId, VarId) -> bool,
    decided_input: impl Fn(VarId, BlockId) -> bool,
    outside: impl Fn(VarId, Option<&str>) -> bool,
    open_read: impl Fn(&InstKind) -> bool,
    display_of: impl Fn(VarId) -> Option<(VarId, BuiltinKind)>,
) -> FxHashSet<VarId> {
    let f = shape.f;
    // The reads of each item of a tuple display at its position ([`position`]): the item flows
    // into them, and they take nothing from the rest of the display.
    let mut item_reads: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(item) = position(shape, &inst.kind) {
            item_reads.entry(item).or_default().extend(inst.kind.dst());
        }
    }
    let made =
        |kind: &InstKind| made_from(kind, &outside).filter(|_| position(shape, kind).is_none());
    let mut starts = Vec::new();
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
            let open = |v: &VarId| open_at(b.id, *v);
            let read = match made(&inst.kind) {
                Some((dst, MadeOf::One(v))) => open(&v).then_some(dst),
                Some((dst, MadeOf::Every)) => inst.kind.operands().iter().any(open).then_some(dst),
                None => None,
            };
            starts.extend(read);
            let items = tuple_items(&inst.kind).iter().filter(|v| open(v));
            starts.extend(items.filter_map(|v| item_reads.get(v)).flatten());
            if let Some((display, changed)) = added_to(&inst.kind, &display_of)
                && (inst.kind.operands().iter()).any(|v| *v != changed && open(v))
            {
                starts.push(display);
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
                // The instruction reads `v`: it is one of its operands.
                Use::Inst(bb, i) => {
                    let kind = &f.block(bb).insts[i as usize].kind;
                    out.extend(made(kind).and_then(|(dst, of)| match of {
                        MadeOf::One(from) => (from == v).then_some(dst),
                        MadeOf::Every => Some(dst),
                    }));
                    if !tuple_items(kind).is_empty() {
                        out.extend(item_reads.get(&v).into_iter().flatten());
                    }
                    let added = added_to(kind, &display_of).filter(|(_, changed)| *changed != v);
                    out.extend(added.map(|(display, _)| display));
                }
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

/// What the value an instruction makes is made from ([`made_from`]).
enum MadeOf {
    /// Every operand of the instruction.
    Every,
    /// This operand.
    One(VarId),
}

/// The value `kind` makes and what it is made from: what it reads through an operand's class
/// ([`read_through_class`]), or every operand of an operator, a display (its items, keys and
/// values), a comprehension or a generator (what it iterates and holds), and a call of a function
/// or class outside the project (`outside`), which gives what it reads of what it is handed.
fn made_from(
    kind: &InstKind,
    outside: &impl Fn(VarId, Option<&str>) -> bool,
) -> Option<(VarId, MadeOf)> {
    match kind {
        InstKind::AllocBuiltin { dst, .. }
        | InstKind::DictLiteral { dst, .. }
        | InstKind::BinOp { dst, .. }
        | InstKind::UnaryOp { dst, .. }
        | InstKind::MakeGenExpr { dst, .. } => Some((*dst, MadeOf::Every)),
        InstKind::Call {
            dst,
            callee_var: None,
            callee,
            ..
        } if heki_ir::comprehension_id(None, callee).is_some() => Some((*dst, MadeOf::Every)),
        InstKind::Call {
            dst,
            callee_var: Some(callee),
            ..
        } if outside(*callee, None) => Some((*dst, MadeOf::Every)),
        InstKind::MethodCall {
            dst, recv, method, ..
        } if outside(*recv, Some(method)) => Some((*dst, MadeOf::Every)),
        _ => read_through_class(kind).map(|(dst, from)| (dst, MadeOf::One(from))),
    }
}

/// The items of the tuple display `kind` builds, none for any other instruction.
fn tuple_items(kind: &InstKind) -> &[VarId] {
    match kind {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        } => elems,
        _ => &[],
    }
}

/// The display `kind` adds what it is handed to, and the variable naming the object it changes: a
/// display built in the function (`display_of`) that a method, an operator, or an item store adds
/// items, keys or values to as its kind takes them ([`Container::added`]), as each element of a
/// comprehension is appended.
fn added_to(
    kind: &InstKind,
    display_of: &impl Fn(VarId) -> Option<(VarId, BuiltinKind)>,
) -> Option<(VarId, VarId)> {
    let (changed, change) = Change::of(kind)?;
    let (display, built) = display_of(changed)?;
    Container::of_display(built)?.added(&change, &Untyped)?;
    Some((display, changed))
}

/// Operands of no known type: [`added_to`] asks only whether a change adds anything.
struct Untyped;

impl Operands for Untyped {
    fn operand_item(&self, _: VarId) -> Elem {
        Elem::Unknown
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
    let (
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        },
        InstKind::Const {
            literal: ConstLiteral::Int(n),
            ..
        },
    ) = (&shape.inst(*obj)?.kind, &shape.inst(*index)?.kind)
    else {
        return None;
    };
    let unpacked_into = shape.f.starred.iter().any(|(d, _)| d == obj);
    let len = i64::try_from(elems.len()).ok()?;
    let at = usize::try_from(if *n < 0 { len + n } else { *n }).ok()?;
    elems.get(at).copied().filter(|_| !unpacked_into)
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
