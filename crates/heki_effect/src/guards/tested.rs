//! What a branch of a test finds of the value it tests ([`Found`], [`tested_set_on`]), and where
//! a branch found a value true ([`edges_finding_true`]): the result of an `acquire()`
//! that may fail, tested by `if ok:`, `if not lock.acquire(timeout=1): return`, `assert`,
//! `while not`, or as an operand of a condition (`if ok and ready:`).

use super::{ConstArg, ConstClass};
use heki_ir::walk::{Budget, Def, FnShape, Use, Visit, reach};
use heki_ir::{
    BlockId, CompareOpKind, ConstLiteral, InstKind, PhiNode, Terminator, UnaryOpKind, VarId,
};
use rustc_hash::FxHashSet;
use std::cell::RefCell;

/// What a branch of a `None` or truthiness test finds the tested value to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    /// The `then` block of `is None` / `== None`, the `else` block of `is not None` / `!= None`.
    None,
    /// The `then` block of `if not x:`, the `else` block of `if x:`.
    Falsy,
    /// The other blocks of these tests.
    NotNone,
    Truthy,
}

impl Found {
    /// Not set yet: what a lazy initialization runs on.
    pub(super) fn unset(self) -> bool {
        matches!(self, Self::None | Self::Falsy)
    }

    /// Whether the constant `c` takes this branch of the test.
    pub(super) fn takes(self, c: ConstArg) -> bool {
        match self {
            Self::None | Self::NotNone => (c.class == ConstClass::None) == (self == Self::None),
            Self::Falsy | Self::Truthy => c.truthy == Some(self == Self::Truthy),
        }
    }

    /// Whether the constant `c` takes the test's other branch.
    pub(super) fn excluded_by(self, c: ConstArg) -> bool {
        match self {
            Self::None => c.class != ConstClass::None,
            Self::NotNone => c.class == ConstClass::None,
            Self::Falsy => c.truthy == Some(true),
            Self::Truthy => c.truthy == Some(false),
        }
    }
}

/// Whether the value `v` a phi of the block `to` takes from its predecessor `pred` comes from a
/// test of `v` itself finding it set, truthy or not `None`: on the edge from `pred`, or, when
/// `pred` has one predecessor and only jumps on, on the edge into `pred` (`v or {}`, `v if v is
/// not None else {}`, the fall-through past `if v is None: v = {}` or `if not v: v = {}`).
pub(crate) fn tested_set_on(shape: &FnShape<'_>, pred: BlockId, to: BlockId, v: VarId) -> bool {
    let f = shape.f;
    let (from, into) = match (&f.block(pred).terminator, shape.preds(pred)) {
        (Terminator::Jump(_), [from]) => (*from, pred),
        _ => (pred, to),
    };
    let Terminator::Branch {
        cond,
        then_bb,
        else_bb,
    } = &f.block(from).terminator
    else {
        return false;
    };
    let taken_then = *then_bb == into && *else_bb != into;
    let taken_else = *else_bb == into && *then_bb != into;
    let root = shape.copy_root(v);
    let same = |x: &VarId| shape.copy_root(*x) == root;
    let def = |x: &VarId| shape.inst(shape.copy_root(*x)).map(|i| &i.kind);
    let none = |x: &VarId| crate::guarded::is_none(shape, *x);
    match def(cond) {
        _ if same(cond) => taken_then,
        Some(InstKind::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        }) if same(operand) => taken_else,
        Some(InstKind::Compare { op, lhs, rhs, .. })
            if (same(lhs) && none(rhs)) || (same(rhs) && none(lhs)) =>
        {
            let negated = matches!(op, CompareOpKind::IsNot | CompareOpKind::NotEq);
            let plain = matches!(op, CompareOpKind::Is | CompareOpKind::Eq);
            (negated && taken_then) || (plain && taken_else)
        }
        _ => false,
    }
}

/// The branch edges (from a block, into one) only taken where the Boolean `v` is true. The walk
/// starts at `v` and goes on to the values whose truthiness says so too: a copy, a `not` of one,
/// a comparison of one with `True` or `False`, and a phi every way into which says it
/// ([`phi_says`]). No edge once the budget is spent.
pub(crate) fn edges_finding_true(
    shape: &FnShape<'_>,
    v: VarId,
    budget: &Budget,
) -> Vec<(BlockId, BlockId)> {
    let f = shape.f;
    // The values, each with the truthiness that says `v` is true.
    let saying: RefCell<FxHashSet<(VarId, bool)>> = RefCell::default();
    let mut edges = Vec::new();
    let boolean = |x: VarId| match shape.inst(shape.copy_root(x)).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::Bool(b),
            ..
        }) => Some(*b),
        _ => None,
    };
    let next = |(x, holds): (VarId, bool), out: &mut Vec<(VarId, bool)>| {
        for r in shape.readers(x) {
            match *r {
                Use::Phi(b, i) => {
                    let phi = &f.block(b).phis[i as usize];
                    budget.take(phi.incoming.len());
                    if phi_says(shape, (b, phi), holds, &saying.borrow()) {
                        out.push((phi.dst, holds));
                    }
                }
                Use::Inst(b, i) => match f.block(b).insts[i as usize].kind {
                    InstKind::Copy { dst, .. } => out.push((dst, holds)),
                    InstKind::UnaryOp {
                        dst,
                        op: UnaryOpKind::Not,
                        ..
                    } => out.push((dst, !holds)),
                    // `ok is True`, `ok != False`. Only a value of `v` itself is one of the
                    // two: what a join gives may be another object, equal to neither.
                    InstKind::Compare { dst, op, lhs, rhs } => {
                        let equal = matches!(op, CompareOpKind::Is | CompareOpKind::Eq);
                        let differs = matches!(op, CompareOpKind::IsNot | CompareOpKind::NotEq);
                        if (equal || differs)
                            && let Some(b) = boolean(lhs).or_else(|| boolean(rhs))
                            && (b == holds
                                || !matches!(shape.def(shape.copy_root(x)), Def::Phi(..)))
                        {
                            out.push((dst, (b == holds) == equal));
                        }
                    }
                    _ => {}
                },
                Use::Terminator(b) => {
                    if let Terminator::Branch {
                        then_bb, else_bb, ..
                    } = f.block(b).terminator
                        && then_bb != else_bb
                    {
                        edges.push((b, if holds { then_bb } else { else_bb }));
                    }
                }
            }
        }
    };
    let walked = reach(budget, [(v, true)], next, |at| {
        saying.borrow_mut().insert(at);
        Visit::<()>::Expand
    });
    walked.map(|_| edges).open_means(Vec::new())
}

/// Whether the phi of block `b` having the truthiness `holds` says what `saying` says: on each
/// way in the phi takes a value that says it, or cannot have that truthiness (a constant, an
/// operand of `and` / `or` that short-circuits there), or passed such an operand going the
/// other way (`ok` in `ok and ready`: the last operand is only evaluated where it was true).
fn phi_says(
    shape: &FnShape<'_>,
    (b, phi): (BlockId, &PhiNode),
    holds: bool,
    saying: &FxHashSet<(VarId, bool)>,
) -> bool {
    let short_circuits = |pred: BlockId, x: VarId| match shape.f.block(pred).terminator {
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            shape.copy_root(cond) == shape.copy_root(x)
                && (then_bb == b) != (else_bb == b)
                && (then_bb == b) != holds
        }
        _ => false,
    };
    let constant = |x: VarId| match shape.inst(shape.copy_root(x)).map(|i| &i.kind) {
        Some(InstKind::Const { literal, .. }) => {
            ConstArg::of_literal(literal).and_then(|c| c.truthy) == Some(!holds)
        }
        _ => false,
    };
    let passed: Vec<BlockId> = (phi.incoming.iter())
        .filter(|&&(pred, x)| saying.contains(&(x, holds)) && short_circuits(pred, x))
        .map(|&(pred, _)| pred)
        .collect();
    phi.incoming.iter().all(|&(pred, x)| {
        saying.contains(&(x, holds))
            || constant(x)
            || short_circuits(pred, x)
            || passed
                .iter()
                .any(|&p| shape.dominators().dominates(p, pred))
    })
}
