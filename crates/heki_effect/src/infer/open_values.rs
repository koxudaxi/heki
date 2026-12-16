//! The values whose class rests on a true `isinstance` test of a class another class may pass,
//! beyond the blocks the test guards ([`super::NarrowedVals::certain_val_at`]).

use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{BlockId, BuiltinKind, ConstLiteral, InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::types::{Change, Container, Elem, Operands};

/// The owner of the steps of [`open_values`].
const OPEN_VALUES_OWNER: &str = "heki_effect::infer::open_values";

/// A call an instruction makes ([`Typed::runs`]).
pub(super) struct Call<'i> {
    /// The value called, or the receiver of the method called.
    pub(super) callee: VarId,
    /// The method called on `callee`.
    pub(super) method: Option<&'i str>,
    /// The positional arguments.
    pub(super) args: &'i [VarId],
    /// The keyword arguments, `None` for an unpacked mapping (`**kw`).
    pub(super) kwargs: &'i [(Option<String>, VarId)],
    /// The index of the first positional argument unpacked with `*`.
    pub(super) star_from: Option<u8>,
}

impl Call<'_> {
    /// Each argument the call is handed, by position or by keyword.
    fn handed(&self) -> impl Iterator<Item = VarId> + '_ {
        (self.args.iter().copied()).chain(self.kwargs.iter().map(|(_, v)| *v))
    }
}

/// What a call runs, as far as what it gives back of what it is handed goes ([`Typed::runs`]).
#[derive(PartialEq, Eq)]
pub(super) enum Runs {
    /// Code outside the project that gives back what it reads of each argument, by position or
    /// by keyword, as the builtins heki types do (`next(it, default)`, `found.get(key, default)`).
    Outside,
    /// Code outside the project that fixes the class of what it gives to a builtin scalar,
    /// whatever it is handed.
    Scalar,
    /// Code of the project, or code heki does not resolve: it may add what it is handed to a
    /// container it is handed too ([`Typed::keeps`]).
    Other,
}

/// What [`open_values`] reads of the function's values and calls, as its inference types them.
pub(super) trait Typed {
    /// Whether `var` is of a builtin scalar class (`str`, `int`, ...), or holds only values of
    /// them: no call through what it gives runs code of the project, so it passes no class on.
    fn inert(&self, var: VarId) -> bool;
    /// What `call` runs.
    fn runs(&self, call: &Call<'_>) -> Runs;
    /// Whether `call`, of code of the project or code heki does not resolve ([`Runs::Other`]),
    /// may keep its argument `arg`: store it or hand it to another call.
    fn keeps(&self, call: &Call<'_>, arg: VarId) -> bool;
    /// Whether calling `callee` calls `zip`, whose items are tuples of an item of each argument,
    /// by position.
    fn zips(&self, callee: VarId) -> bool;
}

/// The values an open value (`open_at(bb, var)`: the checks guarding block `bb` leave the value
/// `var` names open) flows into: a phi joining one, typed as the checks guarding the phi's block
/// narrow its inputs, and a value made from one ([`made_from`]). A class the test lets through
/// need not define a method or an attribute as the tested class declares it, so what is made so
/// is of a class known no better than the open value's, whatever the declarations say. The values
/// the function receives open are ones too (`received`: what it reads of a closure cell an
/// enclosing function binds to such a value, and the iterable such a function hands it), and so
/// is a display the function adds one to ([`added_to`]: `display_of(var)` is the display built in
/// the function that `var` holds, with its kind), or hands to a call of code that may add one to
/// it ([`handed_with`]). Where a true test decides the class of such a value (`decided_at(bb,
/// var)`), what is read from it there rests on that test alone, and so does a phi's input a test
/// decides on the edge it comes in by (`decided_input(phi, pred)`). An open value of a builtin
/// scalar class passes nothing on ([`Typed::inert`]).
pub(super) fn open_values(
    shape: &FnShape<'_>,
    open_at: impl Fn(BlockId, VarId) -> bool,
    decided_at: impl Fn(BlockId, VarId) -> bool,
    decided_input: impl Fn(VarId, BlockId) -> bool,
    calls: &impl Typed,
    received: &[VarId],
    display_of: impl Fn(VarId) -> Option<(VarId, BuiltinKind)>,
) -> FxHashSet<VarId> {
    let f = shape.f;
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    // What iterating each call of `zip` yields, with the call and its arguments.
    let mut zipped: FxHashMap<VarId, (VarId, &[VarId])> = FxHashMap::default();
    let kind_of = |v: VarId| shape.inst(v).map(|i| &i.kind);
    for inst in insts() {
        if let InstKind::IterNext { dst, iter, .. } = inst.kind
            && let Some(InstKind::MakeIter { iterable, .. }) = kind_of(iter)
            && let Some(InstKind::Call {
                dst: call,
                callee_var: Some(callee),
                args,
                star_from: None,
                ..
            }) = kind_of(shape.copy_root(*iterable))
            && calls.zips(*callee)
        {
            zipped.insert(dst, (*call, &args[..]));
        }
    }
    // The reads of each item at its position ([`position`]), by what holds the items and the item:
    // the item flows into them, and they take nothing from the other items.
    let mut item_reads: FxHashMap<(VarId, VarId), Vec<VarId>> = FxHashMap::default();
    for inst in insts() {
        if let Some(at) = position(shape, &inst.kind, &zipped) {
            item_reads.entry(at).or_default().extend(inst.kind.dst());
        }
    }
    // Whether the operand `v` flows into the value `made` says an instruction makes.
    let flows = |made: &MadeOf<'_>, v: VarId| match made {
        MadeOf::One(from) => *from == v,
        MadeOf::Every => true,
        MadeOf::Called(call) => call.callee == v || calls.runs(call) == Runs::Outside,
    };
    // The values `kind` makes of its operand `v`.
    let into = |kind: &InstKind, v: VarId, out: &mut Vec<VarId>| {
        let made = made_from(kind);
        if position(shape, kind, &zipped).is_none()
            && let Some((dst, made)) = &made
            && flows(made, v)
        {
            out.push(*dst);
        }
        if let Some(dst) = kind.dst() {
            out.extend(item_reads.get(&(dst, v)).into_iter().flatten());
        }
        let added = added_to(kind, &display_of).filter(|(_, changed)| *changed != v);
        out.extend(added.map(|(display, _)| display));
        if let Some((_, MadeOf::Called(call))) = &made {
            out.extend(handed_with(call, v, calls, &display_of));
        }
    };
    let mut starts = received.to_vec();
    for b in &f.blocks {
        let joined = (b.phis.iter()).filter(|p| {
            (p.incoming.iter())
                .any(|(q, v)| *v != p.dst && open_at(b.id, *v) && !decided_input(p.dst, *q))
        });
        starts.extend(joined.map(|p| p.dst));
        for inst in &b.insts {
            let mut open = inst.kind.operands();
            open.retain(|v| open_at(b.id, *v) && !calls.inert(*v));
            for v in open {
                into(&inst.kind, v, &mut starts);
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
                Use::Inst(bb, i) => into(&f.block(bb).insts[i as usize].kind, v, out),
                Use::Terminator(_) => {}
            }
        }
    };
    let mut open = FxHashSet::default();
    // Each value is visited once, within the budget of the function's units.
    let budget = Budget::of_function(OPEN_VALUES_OWNER, f);
    let _ = reach(&budget, starts, next, |v| {
        open.insert(v);
        if calls.inert(v) {
            Visit::<()>::Prune
        } else {
            Visit::Expand
        }
    });
    open
}

/// What the value an instruction makes is made from ([`made_from`]).
enum MadeOf<'i> {
    /// Every operand of the instruction.
    Every,
    /// This operand.
    One(VarId),
    /// The callee or receiver of the call, and each argument where the call runs code outside
    /// the project that gives back what it reads of them ([`Runs::Outside`]).
    Called(Call<'i>),
}

/// The value `kind` makes and what it is made from: what it reads through an operand's class
/// ([`read_through_class`]), every operand of an operator, a display (its items, keys and
/// values), a comprehension or a generator (what it iterates and holds), and what a call gives
/// back of its arguments.
fn made_from(kind: &InstKind) -> Option<(VarId, MadeOf<'_>)> {
    let (dst, callee, method, args) = match kind {
        InstKind::AllocBuiltin { dst, .. }
        | InstKind::DictLiteral { dst, .. }
        | InstKind::BinOp { dst, .. }
        | InstKind::UnaryOp { dst, .. }
        | InstKind::MakeGenExpr { dst, .. } => return Some((*dst, MadeOf::Every)),
        InstKind::Call {
            dst,
            callee_var: None,
            callee,
            ..
        } if heki_ir::comprehension_id(None, callee).is_some() => {
            return Some((*dst, MadeOf::Every));
        }
        InstKind::Call {
            dst,
            callee_var: Some(callee),
            args,
            kwargs,
            star_from,
            ..
        } => (*dst, *callee, None, (args, kwargs, *star_from)),
        InstKind::MethodCall {
            dst,
            recv,
            method,
            args,
            kwargs,
            star_from,
            ..
        } => (
            *dst,
            *recv,
            Some(method.as_str()),
            (args, kwargs, *star_from),
        ),
        _ => return read_through_class(kind).map(|(dst, from)| (dst, MadeOf::One(from))),
    };
    let call = Call {
        callee,
        method,
        args: args.0,
        kwargs: args.1,
        star_from: args.2,
    };
    Some((dst, MadeOf::Called(call)))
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

/// The displays built in the function (`display_of`) that `call`, handed the open value `v`
/// (as its callee, its receiver or an argument), is handed as arguments, where it runs code that
/// may add `v` to them ([`Runs::Other`], [`Typed::keeps`]: `register(found, item=source.store)`
/// appending its `item` to `found`). An open callee or receiver may run any code.
fn handed_with(
    call: &Call<'_>,
    v: VarId,
    calls: &impl Typed,
    display_of: &impl Fn(VarId) -> Option<(VarId, BuiltinKind)>,
) -> Vec<VarId> {
    let displays: Vec<VarId> = (call.handed().filter(|a| *a != v))
        .filter_map(|a| Some(display_of(a)?.0))
        .collect();
    let keeps = || call.callee == v || calls.keeps(call, v);
    match calls.runs(call) {
        Runs::Other if keeps() => displays,
        _ => Vec::new(),
    }
}

/// Operands of no known type: [`added_to`] asks only whether a change adds anything.
struct Untyped;

impl Operands for Untyped {
    fn operand_item(&self, _: VarId) -> Elem {
        Elem::Unknown
    }
}

/// What holds the item `kind` reads by a constant index (an unpacking reads each target's
/// position so), and that item: a tuple display no item is unpacked into (`(*xs, x)`), or what
/// iterating a call of `zip` yields (`zipped`), of which each position is an item of that
/// argument.
fn position(
    shape: &FnShape<'_>,
    kind: &InstKind,
    zipped: &FxHashMap<VarId, (VarId, &[VarId])>,
) -> Option<(VarId, VarId)> {
    let InstKind::SubscriptLoad {
        obj,
        index,
        is_slice: false,
        ..
    } = kind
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
    let read = shape.copy_root(*obj);
    let (holder, items) = match &shape.inst(read)?.kind {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        } if shape.first_starred(read).is_none() => (read, &elems[..]),
        _ => *zipped.get(&read)?,
    };
    let len = i64::try_from(items.len()).ok()?;
    let at = usize::try_from(if n < 0 { len + n } else { n }).ok()?;
    Some((holder, *items.get(at)?))
}

/// The value `kind` binds and the operand it reads it from through that operand's class: a copy,
/// an attribute, an item, an iterator and what it yields, an awaited result, and what `with`
/// binds.
fn read_through_class(kind: &InstKind) -> Option<(VarId, VarId)> {
    match *kind {
        InstKind::Copy { dst, src: from }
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
