//! Second attempts of one call over the same input, for `EFF124`: a call that runs again after
//! a first call of the same function raised and a clause took the exception, or after the first
//! call's result was replaced without being used.
//!
//! - **Handler retry** ([`AttemptKind::Handler`]): the first call in a `try` body (inside `with`
//!   statements there too, whose managers are taken to let the exception through), the second
//!   in the body of an `except` clause of that `try`.
//! - **Retry loop** ([`AttemptKind::Loop`]): a call in the `try` body of a loop the builder
//!   recognizes as a retry loop (`LoopBound::RetryPattern`), with a clause of the `try` inside
//!   the loop that can go round it again (`continue`, falling through to the loop's end, or
//!   raising into a clause of an enclosing `try` in the loop that does): the next iteration runs
//!   the call again. A clause leaving the loop (`break`, `return`, `raise` past the loop) runs
//!   nothing again.
//! - **Redo** ([`AttemptKind::Redo`]): `r = f(x)`, then `r = f(x2)` on a way one outcome of a
//!   test of the first result takes and the other does not, before the first call runs again.
//!   Nothing else reads the first result: every use of it ends in a test or in the join with
//!   the second result, and a call it is passed to is one of [`VALUE_BUILTINS`]. `len` runs the
//!   operand's `__len__`, which may keep it, so a value passed to `len` must be one the caller
//!   knows to be a builtin container.
//! - **Same callee**: the caller says which calls run the same functions (`callee`).
//! - **Same input** ([`Input`]): every argument of the first call that is no constant is passed
//!   at the same position or keyword of the second, as the same value or as a value built from
//!   it in the function (`[n.replace(".", "_") for n in names]` from `names`). The receiver of a
//!   method call is no input. A call unpacking arguments (`*xs`, `**kw`) is left out.
//!
//! Which classes a clause takes, and whether the effects of the attempts reach one target, are
//! the rule's questions. For one class, [`Attempt::runs_again_as`] tells whether the checks of
//! the exception a clause binds let it run the call again. Every walk spends the function's
//! budget, and past it the answer is open. The walks asking whether an attribute may be stored
//! between two places spend a budget of their own ([`Values::attr_stored_between`]): past it an
//! attribute read twice holds no object both reads share, and the rest of the rule goes on.

use crate::handlers::{Clause, clause_chain, dispatch_blocks, with_exit};
use crate::infer::Inferred;
use crate::types::Ty;
use crate::{FuncKey, FunctionDecl, TypeCtx, Val};
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{
    BlockId, CompareOpKind, ConstLiteral, InstKind, IrFunction, LoopBound, ModuleConstants,
    Terminator, UnaryOpKind, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

/// The most first calls a second call is tried against: past them a second call over the same
/// input as a later one is not found.
pub const MAX_TRIED: usize = 8;

/// The builtins a test of a first result may pass it to: each computes a value from its
/// arguments and neither keeps nor shows them.
const VALUE_BUILTINS: &[&str] = &["all", "any", "bool", "isinstance", "len"];

/// How the second call comes to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptKind {
    Handler,
    Loop,
    Redo,
}

/// How the second call's input relates to the first call's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Input {
    /// Every input of the first call is passed again as itself.
    Same,
    /// One is passed as a value built from it.
    Built,
}

/// A call instruction: its block, its place in the block, its span, and its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallAt<'f> {
    pub block: BlockId,
    pub at: usize,
    pub span: Span,
    /// The receiver of a method call, `None` for a call of a function.
    pub recv: Option<VarId>,
    /// The positional arguments.
    pub args: &'f [VarId],
    /// The keyword arguments.
    pub kwargs: &'f [(Option<String>, VarId)],
}

impl CallAt<'_> {
    /// The argument the call binds to the parameter at `position` of the callee (past a bound
    /// receiver): the positional argument there, else a keyword argument for which `names_param`
    /// holds. The calls of an attempt unpack no argument.
    pub fn argument_for(
        &self,
        position: usize,
        names_param: impl Fn(&str) -> bool,
    ) -> Option<VarId> {
        crate::infer::Passed::new(self.args, self.kwargs, None)
            .bound_argument(position, names_param)
    }
}

/// A second attempt of a call.
#[derive(Debug, Clone)]
pub struct Attempt<'f> {
    pub kind: AttemptKind,
    pub first: CallAt<'f>,
    /// The first call again for a retry loop.
    pub second: CallAt<'f>,
    /// For a handler retry or a retry loop: the clauses of the `try` in the order Python tests
    /// them, up to the one whose body runs the second call or goes round the loop.
    pub clauses: Vec<Clause<'f>>,
    pub input: Input,
}

/// The receiver, positional and keyword arguments of a call instruction a source call writes,
/// and its result.
struct CallArgs<'f> {
    recv: Option<VarId>,
    args: &'f [VarId],
    kwargs: &'f [(Option<String>, VarId)],
    unpacks: bool,
    dst: VarId,
}

fn call_args(kind: &InstKind) -> Option<CallArgs<'_>> {
    let (recv, args, kwargs, star_from, dst) = match kind {
        InstKind::Call {
            dst,
            args,
            kwargs,
            star_from,
            ..
        } => (None, args, kwargs, star_from, dst),
        InstKind::MethodCall {
            dst,
            recv,
            args,
            kwargs,
            star_from,
            synthesized: false,
            ..
        } => (Some(*recv), args, kwargs, star_from, dst),
        _ => return None,
    };
    Some(CallArgs {
        recv,
        args,
        kwargs,
        unpacks: star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none()),
        dst: *dst,
    })
}

/// How a value is used.
#[derive(Debug, Clone, Copy)]
enum Use {
    /// In computing this value.
    Value(VarId),
    /// As the operand of `len` computing this value: its `__len__` runs, which a class of the
    /// project may define to keep the operand.
    Len(VarId),
    /// As the condition of a branch to these two blocks.
    Test(BlockId, BlockId),
    /// Joined at the phi defining this value.
    Join(VarId),
    /// As the accumulator a comprehension fills.
    Fill,
    /// Any other way: stored, returned, raised, passed to a call that may keep or show it, or
    /// read by an instruction with no result.
    Other,
}

/// How an instruction reads its operands ([`Values::reading`]).
#[derive(Debug, Clone, Copy)]
enum Reading {
    /// Computes its value from them, and neither keeps nor shows them.
    Computes,
    /// As [`Self::Computes`], through `len`, which runs the operand's `__len__`.
    Len,
    /// May keep or show them.
    Observes,
}

/// The uses of a first result a redo allows ([`Values::only_tested`]).
struct Tested {
    /// The two outcomes of each test of it.
    tests: Vec<(BlockId, BlockId)>,
    /// The phis joining it.
    joins: Vec<VarId>,
}

/// A question of [`Values::attr_stored_between`]: an attribute and two places of the function.
type StoredBetween<'f> = (&'f str, (BlockId, usize), (BlockId, usize));

/// The values of one function: what defines each, what each is used by.
pub struct Values<'f> {
    f: &'f IrFunction,
    defs: FxHashMap<VarId, &'f InstKind>,
    /// The block defining each value (parameters aside).
    blocks: FxHashMap<VarId, BlockId>,
    /// The block and the index of the instruction defining each value an instruction defines.
    places: FxHashMap<VarId, (BlockId, usize)>,
    /// The instructions storing or deleting each attribute, of any object: per block, their
    /// indices in order.
    attr_stores: FxHashMap<&'f str, FxHashMap<BlockId, Vec<usize>>>,
    /// The answers of [`Self::attr_stored_between`] known so far.
    stored: RefCell<FxHashMap<StoredBetween<'f>, bool>>,
    /// The steps of the walks of [`Self::attr_stored_between`].
    stores_budget: Budget,
    joins: FxHashMap<VarId, Vec<VarId>>,
    uses: FxHashMap<VarId, Vec<Use>>,
    /// The elements a comprehension appends to the accumulator it builds.
    filled: FxHashMap<VarId, Vec<VarId>>,
    /// The value each value walked by [`Self::root`] is a copy of.
    roots: RefCell<FxHashMap<VarId, VarId>>,
    /// The types of the values, inferred on the first ask ([`Self::types_in`]).
    types: OnceCell<Rc<Inferred>>,
}

impl<'f> Values<'f> {
    /// The values of `f`, a function of the module whose constants are `constants`.
    pub fn of(f: &'f IrFunction, constants: &ModuleConstants) -> Self {
        let mut flow = Self {
            f,
            defs: FxHashMap::default(),
            blocks: FxHashMap::default(),
            places: FxHashMap::default(),
            attr_stores: FxHashMap::default(),
            stored: RefCell::default(),
            stores_budget: Budget::of_function("attempts::attr_stored_between", f),
            joins: FxHashMap::default(),
            uses: FxHashMap::default(),
            filled: FxHashMap::default(),
            roots: RefCell::default(),
            types: OnceCell::new(),
        };
        for b in &f.blocks {
            for phi in &b.phis {
                (flow.joins.entry(phi.dst).or_default()).extend(phi.incoming.iter().map(|i| i.1));
                flow.blocks.insert(phi.dst, b.id);
            }
            for (at, inst) in b.insts.iter().enumerate() {
                if let Some(d) = inst.kind.dst() {
                    flow.defs.insert(d, &inst.kind);
                    flow.blocks.insert(d, b.id);
                    flow.places.insert(d, (b.id, at));
                }
                if let InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } =
                    &inst.kind
                {
                    let blocks = flow.attr_stores.entry(attr).or_default();
                    blocks.entry(b.id).or_default().push(at);
                }
            }
        }
        for b in &f.blocks {
            for phi in &b.phis {
                for &(_, v) in &phi.incoming {
                    flow.uses.entry(v).or_default().push(Use::Join(phi.dst));
                }
            }
            for inst in &b.insts {
                let dst = inst.kind.dst();
                let fills = match &inst.kind {
                    InstKind::MethodCall {
                        recv,
                        synthesized: true,
                        ..
                    } => Some(*recv),
                    _ => None,
                };
                let reading = flow.reading(&inst.kind, constants);
                for v in f.reads(&inst.kind) {
                    let used = match (fills, dst, reading) {
                        (Some(acc), _, _) if acc == v => Use::Fill,
                        (Some(acc), _, _) => {
                            flow.filled.entry(acc).or_default().push(v);
                            Use::Value(acc)
                        }
                        (None, Some(d), Reading::Computes) => Use::Value(d),
                        (None, Some(d), Reading::Len) => Use::Len(d),
                        (None, _, _) => Use::Other,
                    };
                    flow.uses.entry(v).or_default().push(used);
                }
            }
            let read = match b.terminator {
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } => Some((cond, Use::Test(then_bb, else_bb))),
                Terminator::Return(Some(v)) | Terminator::Raise(Some(v)) => Some((v, Use::Other)),
                _ => None,
            };
            if let Some((v, used)) = read {
                flow.uses.entry(v).or_default().push(used);
            }
        }
        flow
    }

    /// How the instruction `kind` reads its operands: any call a source call writes may keep
    /// or show them, but one of [`VALUE_BUILTINS`] the module never rebinds, and of those `len`
    /// runs its operand's `__len__`.
    fn reading(&self, kind: &InstKind, constants: &ModuleConstants) -> Reading {
        match kind {
            InstKind::Call {
                callee_var, callee, ..
            } => {
                let builtin = (callee_var.and_then(|v| self.defs.get(&v))).is_some_and(|def| {
                    matches!(def, InstKind::LoadGlobal {
                        name,
                        is_lazy_import: false,
                        ..
                    } if name == callee
                        && VALUE_BUILTINS.contains(&name.as_str())
                        && constants.trusts_builtin(name))
                });
                match (builtin, callee.as_str()) {
                    (false, _) => Reading::Observes,
                    (true, "len") => Reading::Len,
                    (true, _) => Reading::Computes,
                }
            }
            InstKind::MethodCall { synthesized, .. } if !synthesized => Reading::Observes,
            _ => Reading::Computes,
        }
    }

    /// Whether an instruction may store or delete the attribute `attr`, of any object (heki
    /// does not tell the objects apart), on a way from the place `from` to the place `to` of
    /// the function (a block and the index of an instruction in it), normal and exception
    /// edges alike. One walk from `from` notes whether it has passed a store of the attribute,
    /// so each block is visited at most three times whatever the number of stores. The
    /// walks share a budget of the function: past it the answer is open, which the callers read
    /// as a store.
    pub fn attr_stored_between(
        &self,
        attr: &str,
        from: (BlockId, usize),
        to: (BlockId, usize),
    ) -> Answer<bool> {
        let Some((&attr, stores)) = self.attr_stores.get_key_value(attr) else {
            return Answer::Known(false);
        };
        if let Some(&known) = self.stored.borrow().get(&(attr, from, to)) {
            return Answer::Known(known);
        }
        let f = self.f;
        // The stores of block `b` at or after the index `entry`.
        let from_entry = |b: BlockId, entry: usize| {
            let at = stores.get(&b).map_or(&[][..], Vec::as_slice);
            &at[at.partition_point(|&i| i < entry)..]
        };
        // A walk from just after `from`: a node is a block, the index the walk enters it at, and
        // whether a store has run on the way.
        let found = reach(
            &self.stores_budget,
            [(from.0, from.1 + 1, false)],
            |(b, entry, passed), next| {
                let passed = passed || !from_entry(b, entry).is_empty();
                let block = f.block(b);
                let successors = block.terminator.successors().into_iter();
                next.extend(successors.chain(block.exc_target).map(|s| (s, 0, passed)));
            },
            |(b, entry, passed)| {
                if b == to.0 && (passed || from_entry(b, entry).first().is_some_and(|&i| i < to.1))
                {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        )
        .map(|w| w.is_some());
        if let Answer::Known(known) = found {
            self.stored.borrow_mut().insert((attr, from, to), known);
        }
        found
    }

    /// The value `v` is a copy of. Each value's answer is kept, so a chain of copies is walked
    /// once.
    fn root(&self, budget: &Budget, v: VarId) -> Answer<VarId> {
        let mut chain = Vec::new();
        let mut root = v;
        let walked = reach(
            budget,
            [v],
            |w, next| {
                if let Some(InstKind::Copy { src, .. }) = self.defs.get(&w) {
                    next.push(*src);
                }
            },
            |w| {
                if let Some(&known) = self.roots.borrow().get(&w) {
                    root = known;
                    return Visit::<()>::Prune;
                }
                chain.push(w);
                root = w;
                Visit::Expand
            },
        );
        walked.map(|_| {
            let mut roots = self.roots.borrow_mut();
            roots.extend(chain.into_iter().map(|w| (w, root)));
            root
        })
    }

    /// [`Self::root`] inside another walk: past the budget `v` itself, and the walk answers
    /// open ([`settled`]).
    fn root_in(&self, budget: &Budget, v: VarId) -> VarId {
        self.root(budget, v).open_means(v)
    }

    /// Whether `v` is a copy of a constant.
    fn is_const(&self, budget: &Budget, v: VarId) -> bool {
        matches!(
            self.defs.get(&self.root_in(budget, v)),
            Some(InstKind::Const { .. })
        )
    }

    /// Whether `a` and `b` hold the same object: one value, or reads of one name, or of one
    /// attribute of objects that are the same this way, with no store of that attribute
    /// between the two reads ([`Self::attr_stored_between`]).
    fn same(&self, budget: &Budget, a: VarId, b: VarId) -> Answer<bool> {
        let def = |v: VarId| self.defs.get(&self.root_in(budget, v));
        let found = reach(
            budget,
            [(a, b)],
            |(a, b), next| {
                if let (
                    Some(InstKind::AttrLoad { obj: o1, .. }),
                    Some(InstKind::AttrLoad { obj: o2, .. }),
                ) = (def(a), def(b))
                {
                    next.push((*o1, *o2));
                }
            },
            |(a, b)| {
                if self.root_in(budget, a) == self.root_in(budget, b) {
                    return Visit::Stop(true);
                }
                match (def(a), def(b)) {
                    (
                        Some(InstKind::LoadGlobal { name: x, .. }),
                        Some(InstKind::LoadGlobal { name: y, .. }),
                    ) => Visit::Stop(x == y),
                    (
                        Some(InstKind::AttrLoad { attr: x, .. }),
                        Some(InstKind::AttrLoad { attr: y, .. }),
                    ) if x == y => {
                        let place = |v| self.places.get(&self.root_in(budget, v)).copied();
                        let stored = |p, q| self.attr_stored_between(x, p, q);
                        // A store either way round, or one not decided, may replace the object.
                        let kept = (place(a).zip(place(b)))
                            .map(|(pa, pb)| stored(pa, pb).zip(stored(pb, pa)));
                        match kept {
                            Some(Answer::Known((false, false))) => Visit::Expand,
                            _ => Visit::Stop(false),
                        }
                    }
                    _ => Visit::Stop(false),
                }
            },
        );
        settled(budget, found.map(|same| same == Some(true)))
    }

    /// Whether `b` is built from `a` in the function: `a` is among the values its computation
    /// reads, through phis and the elements a comprehension appends.
    fn built_from(&self, budget: &Budget, a: VarId, b: VarId) -> Answer<bool> {
        let found = reach(
            budget,
            [b],
            |v, next| {
                if let Some(kind) = self.defs.get(&v) {
                    next.extend(self.f.reads(kind));
                }
                next.extend(self.joins.get(&v).into_iter().flatten());
                next.extend(self.filled.get(&v).into_iter().flatten());
            },
            |v| {
                if self.same(budget, v, a).open_means(false) {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        settled(budget, found.map(|f| f.is_some()))
    }

    /// How the second call's input relates to the first's ([`Input`]), or `None` when one of
    /// the first call's inputs is not passed again as itself or built from it.
    fn input(
        &self,
        budget: &Budget,
        first: &CallArgs<'_>,
        second: &CallArgs<'_>,
    ) -> Answer<Option<Input>> {
        if first.unpacks || second.unpacks {
            return Answer::Known(None);
        }
        let positional = first
            .args
            .iter()
            .enumerate()
            .map(|(i, a)| (*a, second.args.get(i).copied()));
        let keywords = first.kwargs.iter().map(|(k, a)| {
            let again = second
                .kwargs
                .iter()
                .find(|(k2, _)| k2 == k)
                .map(|(_, v)| *v);
            (*a, again)
        });
        let mut input = Input::Same;
        for (a, again) in positional.chain(keywords) {
            if self.is_const(budget, a) {
                continue;
            }
            let Some(b) = again else {
                return Answer::Known(None);
            };
            let relation = self.same(budget, a, b).and_then(|same| match same {
                true => Answer::Known(Some(Input::Same)),
                false => (self.built_from(budget, a, b)).map(|built| built.then_some(Input::Built)),
            });
            match relation {
                Answer::Known(Some(relation)) => input = input.max(relation),
                other => return other.map(|_| None),
            }
        }
        settled(budget, Answer::Known(Some(input)))
    }

    /// The name the source binds the call result `v` to: its own, or that of the one copy of it.
    fn bound_name(&self, v: VarId) -> Option<&'f str> {
        (self.f.source_var_name(v)).or_else(|| match self.uses.get(&v).map(Vec::as_slice) {
            Some([Use::Value(d)]) if matches!(self.defs.get(d), Some(InstKind::Copy { .. })) => {
                self.f.source_var_name(*d)
            }
            _ => None,
        })
    }

    /// The tests and joins of the value `v`, when every use of it, and of the values computed
    /// from it, ends in a test or in a phi: `None` when one is used another way or computes a
    /// value nothing uses, or is passed to `len` and not one `builtin` knows to be a builtin
    /// container.
    fn only_tested(
        &self,
        budget: &Budget,
        v: VarId,
        builtin: &dyn Fn(VarId) -> bool,
    ) -> Answer<Option<Tested>> {
        let mut tested = Tested {
            tests: Vec::new(),
            joins: Vec::new(),
        };
        let other = reach(
            budget,
            [v],
            |w, next| {
                for u in self.uses.get(&w).into_iter().flatten() {
                    if let Use::Value(d) | Use::Len(d) = u {
                        next.push(*d);
                    }
                }
            },
            |w| {
                let uses = self.uses.get(&w).map_or(&[][..], Vec::as_slice);
                let kept = |u: &Use| match u {
                    Use::Other => true,
                    Use::Len(_) => !builtin(w),
                    _ => false,
                };
                if uses.is_empty() || uses.iter().any(kept) {
                    return Visit::Stop(());
                }
                for u in uses {
                    match *u {
                        Use::Test(then_bb, else_bb) => tested.tests.push((then_bb, else_bb)),
                        Use::Join(phi) => tested.joins.push(phi),
                        Use::Value(_) | Use::Len(_) | Use::Fill | Use::Other => {}
                    }
                }
                Visit::Expand
            },
        );
        other.map(|o| (o.is_none() && !tested.tests.is_empty()).then_some(tested))
    }

    /// Whether each phi of `joins` joins the result `replacement` (or a copy of it): the first
    /// result then reaches no use past the phi that the replacement does not.
    fn join_only_with(&self, budget: &Budget, joins: &[VarId], replacement: VarId) -> bool {
        joins.iter().all(|phi| {
            (self.joins.get(phi).into_iter().flatten())
                .any(|&v| self.root_in(budget, v) == replacement)
        })
    }
}

/// `answer`, or open when the budget is spent: a walk asked while deciding it may have taken
/// an open answer as a fact.
fn settled<T>(budget: &Budget, answer: Answer<T>) -> Answer<T> {
    if budget.spent() { Answer::Open } else { answer }
}

/// The block an exception of an instruction of block `b` goes to, past the exits of the `with`
/// statements around it ([`with_exit`]), whose managers are taken to let it through: `None`
/// when it leaves the function.
fn handler_of(shape: &FnShape<'_>, budget: &Budget, b: BlockId) -> Answer<Option<BlockId>> {
    let into = |handler: Option<BlockId>| handler.map(|h| shape.raised_into(h));
    reach(
        budget,
        into(shape.f.block(b).exc_target),
        |at, next| next.extend(into(with_exit(shape, at).and_then(|exit| exit.onward))),
        |at| match with_exit(shape, at) {
            Some(_) => Visit::Expand,
            None => Visit::Stop(at),
        },
    )
}

/// [`handler_of`] when it is a dispatch with clauses.
fn dispatch_of(
    shape: &FnShape<'_>,
    budget: &Budget,
    chains: &FxHashMap<BlockId, Vec<Clause<'_>>>,
    b: BlockId,
) -> Answer<Option<BlockId>> {
    handler_of(shape, budget, b).map(|at| at.filter(|at| chains.contains_key(at)))
}

/// The blocks from which normal edges reach block `to` without passing block `avoid`. The walk
/// goes back from `to` and stops at `avoid`, so it visits no block past `to` that cannot reach
/// it again.
fn reaching(
    shape: &FnShape<'_>,
    budget: &Budget,
    to: BlockId,
    avoid: BlockId,
) -> Answer<FxHashSet<BlockId>> {
    let f = shape.f;
    let mut found = FxHashSet::default();
    let walked = reach(
        budget,
        (to != avoid).then_some(to),
        |b, next| {
            let normal = |p: &&BlockId| f.block(**p).terminator.successors().contains(&b);
            next.extend(shape.preds(b).iter().filter(normal));
        },
        |b| {
            if b == avoid {
                Visit::<()>::Prune
            } else {
                found.insert(b);
                Visit::Expand
            }
        },
    );
    walked.map(|_| found)
}

/// Whether the code from block `from` can go round loop `li` (an index into the loops of the
/// function of `shape`): reach its header without leaving its body ([`reaches`]), a `raise`
/// going on where its exception goes.
fn goes_round(shape: &FnShape<'_>, budget: &Budget, li: usize, from: BlockId) -> Answer<bool> {
    let header = shape.f.loops[li].header;
    reaches(
        shape,
        budget,
        from,
        header,
        Raising::Raise,
        |b| shape.in_loop(li, b),
        |_, _| true,
    )
}

/// Which blocks of a walk ([`reaches`]) go on where their exception goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Raising {
    /// Those ending in a `raise`.
    Raise,
    /// Every block, since any instruction may raise.
    Any,
}

/// Whether the code from block `from` reaches block `to` through blocks `keep` holds for, `to`
/// among them, by the normal edges `taken` holds for. A block `raising` names goes on in the
/// block its exception goes to ([`handler_of`]), where a clause of an enclosing `try` may run
/// on.
fn reaches(
    shape: &FnShape<'_>,
    budget: &Budget,
    from: BlockId,
    to: BlockId,
    raising: Raising,
    keep: impl Fn(BlockId) -> bool,
    taken: impl Fn(BlockId, BlockId) -> bool,
) -> Answer<bool> {
    let f = shape.f;
    let found = reach(
        budget,
        [from],
        |b, next| {
            let terminator = &f.block(b).terminator;
            next.extend((terminator.successors().into_iter()).filter(|s| taken(b, *s)));
            if raising == Raising::Any || matches!(terminator, Terminator::Raise(_)) {
                // Past the budget the walk answers open, and so does every attempt (`settled`).
                next.extend(handler_of(shape, budget, b).open_means(None));
            }
        },
        |b| {
            if !keep(b) {
                Visit::Prune
            } else if b == to {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    found.map(|f| f.is_some())
}

/// The most values [`ReturnsByClass`] keeps of a function: past them it has none.
pub const MAX_CLASS_RETURNS: usize = 16;

/// What a function returns where its parameters are instances of some classes
/// ([`crate::EffectSummary::returns_by_class`], `EFF124`): every value one of its `return`s
/// gives (of a returned `and`, `or` or other phi, the value each live edge brings), what it is,
/// and the instances the checks before it leave its parameters. A call whose arguments are
/// instances of a class returns only the values where its parameters may be such instances
/// ([`Self::returned_for`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReturnsByClass(pub Vec<ClassReturn>);

/// One value a function returns ([`ReturnsByClass`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClassReturn {
    pub value: Returned,
    /// The parameters the checks before the return narrow, as type inference narrows them
    /// ([`Inferred::ty_in`]: `isinstance`, a class pattern, a call of a function declared to
    /// return `TypeIs` or `TypeGuard`), each with the instances it may be there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub narrowed: Vec<(u8, Vec<Instance>)>,
}

/// An instance a narrowed parameter may be ([`ClassReturn::narrowed`]): of the class `class`,
/// and of none of the project subclasses `excluded` that a failed `isinstance` ruled out.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Instance {
    pub class: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<String>,
}

/// What a returned value is ([`ClassReturn::value`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Returned {
    /// `None`, also of a bare `return` and of the end of the body.
    None,
    /// A constant other than `None`, true or false.
    Constant(bool),
    /// The condition of the branch whose edge brings it into a returned phi: true on the then
    /// edge, false on the else edge (`x and y` gives `x` only where `x` is false).
    Condition(bool),
    /// `isinstance(p, classes)` of parameter `param`, or its negation: true exactly where the
    /// test's outcome is `holds`.
    IsInstance {
        param: u8,
        classes: Vec<String>,
        holds: bool,
    },
    /// Parameter `param` itself.
    Param(u8),
    /// An instance a construction makes.
    New,
    /// Anything else.
    Other,
}

/// What a call gives ([`ReturnsByClass::returned_for`]): whether it is `None`, whether it is
/// true, and whether it is the exception an argument holds; `None` where it may be either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gives {
    pub none: Option<bool>,
    pub truthy: Option<bool>,
    pub exception: bool,
}

impl Gives {
    /// What one of two values gives: what both give.
    fn join(self, other: Self) -> Self {
        let agreed = |a: Option<bool>, b: Option<bool>| if a == b { a } else { None };
        Self {
            none: agreed(self.none, other.none),
            truthy: agreed(self.truthy, other.truthy),
            exception: self.exception && other.exception,
        }
    }
}

impl ReturnsByClass {
    /// What a call returns where the arguments it binds to the parameters `holding` (bits) are
    /// an exception of the class whose MRO is `mro`, or of a subclass: what the values give
    /// whose narrowed parameters may be such an exception there ([`admits`]). `None` when no
    /// value is left.
    pub fn returned_for(&self, tcx: &TypeCtx<'_>, mro: &[String], holding: u64) -> Option<Gives> {
        let held = |p: u8| p < 64 && holding & (1u64 << p) != 0;
        (self.0.iter())
            .filter(|r| {
                (r.narrowed.iter()).all(|(p, may_be)| {
                    !held(*p) || (may_be.iter()).any(|i| admits(tcx, mro, &i.class, &i.excluded))
                })
            })
            .map(|r| r.value.outcome_for(tcx, mro, &held))
            .reduce(Gives::join)
    }
}

impl Returned {
    /// What the value gives where the parameters `held` holds hold an exception of the class
    /// whose MRO is `mro`: `isinstance` gives a `bool`, and an exception is no `None`.
    fn outcome_for(&self, tcx: &TypeCtx<'_>, mro: &[String], held: &dyn Fn(u8) -> bool) -> Gives {
        let (none, truthy, exception) = match self {
            Self::None => (Some(true), Some(false), false),
            Self::Constant(truth) => (Some(false), Some(*truth), false),
            Self::Condition(true) => (Some(false), Some(true), false),
            Self::Condition(false) => (None, Some(false), false),
            Self::IsInstance {
                param,
                classes,
                holds,
            } => {
                let outcome = held(*param).then(|| instance_outcome(tcx, mro, classes));
                (Some(false), outcome.flatten().map(|o| o == *holds), false)
            }
            Self::Param(p) if held(*p) => (Some(false), None, true),
            Self::New => (Some(false), None, false),
            Self::Param(_) | Self::Other => (None, None, false),
        };
        Gives {
            none,
            truthy,
            exception,
        }
    }
}

/// A project function a call may run ([`Attempt::runs_again_as`]): what it returns by the
/// classes of its parameters, its declaration, and whether the call binds its receiver to the
/// first parameter ([`crate::CallSite::binds_recv`]), which shifts the positions.
pub struct Helper<'h> {
    pub callee: &'h FuncKey,
    pub returns: Option<&'h ReturnsByClass>,
    pub decl: Option<&'h FunctionDecl>,
    pub binds_recv: bool,
}

impl Attempt<'_> {
    /// Whether the attempt runs again after the first call raised an exception of one class
    /// its last clause takes, the class whose MRO is `mro`: the clause body reaches the second
    /// call (a handler retry) or goes round the loop (a retry loop) by the ways the checks of
    /// the exception leave open for that class ([`ClassWalk`]). Any instruction there may raise
    /// into a `try` inside the clause or around it. A class heki cannot place, a clause binding
    /// no name, and an `except*` clause run again for every class they take. `helpers` gives
    /// the project functions a call at a span may run, `None` for a call with none.
    pub fn runs_again_as<'h>(
        &self,
        shape: &FnShape<'_>,
        budget: &Budget,
        flow: &Values<'_>,
        tcx: &TypeCtx<'_>,
        mro: Option<&[String]>,
        helpers: &dyn Fn(Span) -> Option<Vec<Helper<'h>>>,
    ) -> Answer<bool> {
        // The name an `except*` clause binds holds a group, not the exception.
        let bound = |c: &Clause<'_>| c.caught.filter(|_| !c.is_star);
        let Some((clause, caught, mro)) =
            (self.clauses.last()).and_then(|c| Some((c, bound(c)?, mro?)))
        else {
            return Answer::Known(true);
        };
        let round =
            (shape.innermost_index(self.first.block)).filter(|_| self.kind == AttemptKind::Loop);
        // The second call of a handler retry is in the clause body, whose first block dominates
        // it.
        let to = round.map_or(self.second.block, |li| shape.f.loops[li].header);
        let inside = |b: BlockId| match round {
            Some(li) => shape.in_loop(li, b),
            None => shape.dominators().dominates(clause.body, b),
        };
        let walk = ClassWalk::in_clause(
            shape,
            budget,
            flow,
            tcx,
            mro,
            caught,
            clause.body,
            &inside,
            helpers,
        );
        reaches(
            shape,
            budget,
            clause.body,
            to,
            Raising::Any,
            |b| inside(b) && walk.admits_in(b),
            |b, s| walk.takes(b, s),
        )
    }
}

/// What the checks of an exception of one class leave open in a clause
/// ([`Attempt::runs_again_as`]). The values holding the exception are the name the clause binds
/// and the results of the calls of project functions giving back the argument that holds it
/// ([`ReturnsByClass::returned_for`]). The checks narrow each as type inference says
/// ([`Inferred::ty_in`]), and a block where one holds only instances the exception surely is
/// not ([`admits`]) is one it never reaches. A branch on what such a call gives (`if
/// plan(error) is None:`, `if not retryable(error):`) takes the edge that outcome decides.
struct ClassWalk<'w, 't> {
    tcx: &'w TypeCtx<'t>,
    mro: &'w [String],
    types: &'w Inferred,
    defs: &'w FxHashMap<VarId, &'w InstKind>,
    shape: &'w FnShape<'w>,
    /// The values holding the exception.
    holders: Vec<VarId>,
    /// What each call given the exception gives, by its result (a copy root).
    gives: FxHashMap<VarId, Gives>,
}

impl<'w, 't> ClassWalk<'w, 't> {
    /// The holders and the calls of the blocks from `body` on that `inside` holds for (a
    /// reverse postorder visits a value's definition before its uses), within the budget: past
    /// it the calls left unread decide nothing.
    #[allow(clippy::too_many_arguments)]
    fn in_clause<'h>(
        shape: &'w FnShape<'w>,
        budget: &Budget,
        flow: &'w Values<'_>,
        tcx: &'w TypeCtx<'t>,
        mro: &'w [String],
        caught: VarId,
        body: BlockId,
        inside: &dyn Fn(BlockId) -> bool,
        helpers: &dyn Fn(Span) -> Option<Vec<Helper<'h>>>,
    ) -> Self {
        let f = shape.f;
        let mut walk = Self {
            tcx,
            mro,
            types: flow.types_in(tcx),
            defs: &flow.defs,
            shape,
            holders: vec![caught],
            gives: FxHashMap::default(),
        };
        let mut blocks = Vec::new();
        // Past the budget, the walk of the clause that follows answers open too.
        let _ = reach(
            budget,
            [body],
            |b, next| {
                let raised = handler_of(shape, budget, b).open_means(None);
                let succs = f.block(b).terminator.successors().into_iter().chain(raised);
                next.extend(succs.filter(|s| inside(*s)));
            },
            |b| {
                blocks.push(b);
                Visit::<()>::Expand
            },
        );
        blocks.sort_by_key(|b| shape.rpo_index(*b));
        let mut held: FxHashSet<VarId> = FxHashSet::from_iter([shape.copy_root(caught)]);
        for inst in blocks.iter().flat_map(|b| &f.block(*b).insts) {
            // A `functools.partial` object passes the arguments it holds first, which moves the
            // positions the call's own arguments bind.
            let partial = matches!(&inst.kind, InstKind::Call { callee_var: Some(c), .. }
                if matches!(walk.types.ty(*c), Some(Ty::Partial(..))));
            let Some(call) = call_args(&inst.kind).filter(|c| !c.unpacks && !partial) else {
                continue;
            };
            let holds = |v: &VarId| held.contains(&shape.copy_root(*v));
            let mut operands =
                (call.recv.iter().chain(call.args)).chain(call.kwargs.iter().map(|k| &k.1));
            if !operands.any(holds) {
                continue;
            }
            let Some(given) = helpers(inst.span).and_then(|callees| {
                (callees.iter())
                    .map(|h| h.call_returns(tcx, mro, &call, &holds))
                    .reduce(|a, b| Some(a?.join(b?)))?
            }) else {
                continue;
            };
            walk.gives.insert(call.dst, given);
            if given.exception {
                held.insert(call.dst);
                walk.holders.push(call.dst);
            }
        }
        walk
    }

    /// Whether every holder may hold the exception in block `b`.
    fn admits_in(&self, b: BlockId) -> bool {
        (self.holders.iter()).all(|h| {
            self.types.ty_in(b, *h).is_none_or(|t| {
                let members = t.members();
                members.is_empty()
                    || (members.iter())
                        .any(|o| admits(self.tcx, self.mro, &o.class, o.excluded.ruled_out()))
            })
        })
    }

    /// Whether the run may go from block `b` on to its successor `s`: not when `b` branches on
    /// what a call given the exception gives and that outcome takes the other edge.
    fn takes(&self, b: BlockId, s: BlockId) -> bool {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &self.shape.f.block(b).terminator
        else {
            return true;
        };
        let to = |o: bool| if o { *then_bb } else { *else_bb };
        then_bb == else_bb || self.outcome(*cond).is_none_or(|o| s == to(o))
    }

    /// The truth of the condition `cond` where the calls given the exception give what
    /// [`Self::gives`] says and the holders hold it: such a result, an `isinstance` test of a
    /// holder ([`instance_outcome`]), their negation, or a result's comparison with `None` by
    /// `is` or `is not`.
    fn outcome(&self, cond: VarId) -> Option<bool> {
        let none = |v: &VarId| {
            matches!(
                self.defs.get(&self.shape.copy_root(*v)),
                Some(InstKind::Const {
                    literal: ConstLiteral::None,
                    ..
                })
            )
        };
        let mut v = cond;
        let mut negated = false;
        // A chain of `not` is as long as the source writes it.
        loop {
            let root = self.shape.copy_root(v);
            if let Some(g) = self.gives.get(&root) {
                return g.truthy.map(|t| t != negated);
            }
            match self.defs.get(&root)? {
                InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                } => {
                    v = *operand;
                    negated = !negated;
                }
                InstKind::Compare {
                    op: op @ (CompareOpKind::Is | CompareOpKind::IsNot),
                    lhs,
                    rhs,
                    ..
                } => {
                    let side = (none(rhs).then_some(lhs)).or(none(lhs).then_some(rhs))?;
                    let is_none = self.gives.get(&self.shape.copy_root(*side))?.none?;
                    return Some((is_none == (*op == CompareOpKind::Is)) != negated);
                }
                // Type inference leaves a caught exception of unknown class, so a failed test of
                // it narrows nothing: the test is decided here, as a returned one is
                // ([`Returned::IsInstance`]).
                kind => {
                    let (x, classes, _) = self.types.isinstance_test(kind, self.tcx.project)?;
                    let x = self.shape.copy_root(x);
                    (self.holders.iter()).find(|h| self.shape.copy_root(**h) == x)?;
                    return instance_outcome(self.tcx, self.mro, &classes).map(|o| o != negated);
                }
            }
        }
    }
}

impl Helper<'_> {
    /// What the call `call` gives where the values `holds` holds hold an exception of the class
    /// whose MRO is `mro` ([`ReturnsByClass::returned_for`]): the parameters it binds them to
    /// are the positions past the receiver it binds ([`Self::binds_recv`], not to a static
    /// method), and those keywords name. `None` when the function has no such fact, when its
    /// name may hold another function on some path (`retry = lambda error: ...` under an `if`,
    /// [`crate::ProjectDecls::holds_definition`]), or when the call binds no holder.
    fn call_returns(
        &self,
        tcx: &TypeCtx<'_>,
        mro: &[String],
        call: &CallArgs<'_>,
        holds: &dyn Fn(&VarId) -> bool,
    ) -> Option<Gives> {
        let holds_it = || {
            tcx.project
                .holds_definition(&self.callee.fqn(), tcx.asker())
        };
        let returns = self.returns.filter(|_| holds_it())?;
        let offset = usize::from(self.binds_recv && !self.decl.is_some_and(|d| d.is_staticmethod));
        let positions =
            (call.args.iter().enumerate()).filter_map(|(i, a)| holds(a).then_some(i + offset));
        let keywords = (call.kwargs.iter())
            .filter(|(_, a)| holds(a))
            .filter_map(|(name, _)| self.decl?.keyword_param(name.as_deref()?));
        let holding = (positions.chain(keywords))
            .filter(|p| *p < 64)
            .fold(0u64, |bits, p| bits | 1u64 << p);
        (holding != 0)
            .then(|| returns.returned_for(tcx, mro, holding))
            .flatten()
    }
}

/// Whether an exception of the class whose MRO is `mro` may be an instance of the class `class`
/// that is no instance of the project subclasses `excluded` ([`may_be_instance`]): not when one
/// of those is on `mro`.
fn admits(tcx: &TypeCtx<'_>, mro: &[String], class: &str, excluded: &[String]) -> bool {
    may_be_instance(tcx, mro, class) && !excluded.iter().any(|c| mro.contains(c))
}

/// The outcome of `isinstance(e, classes)` for an exception `e` of the class whose MRO is
/// `mro`: true when one of them is on `mro`, false when it surely is an instance of none
/// ([`may_be_instance`]).
fn instance_outcome(tcx: &TypeCtx<'_>, mro: &[String], classes: &[String]) -> Option<bool> {
    if classes.iter().any(|c| mro.contains(c)) {
        Some(true)
    } else if classes.iter().all(|c| !may_be_instance(tcx, mro, c)) {
        Some(false)
    } else {
        None
    }
}

/// Whether an exception of the class whose MRO is `mro` may be an instance of the class `class`
/// (by fqn). It surely is not when the MRO alone decides an `isinstance` test of `class` (a
/// project class with no metaclass, ABC or protocol on its MRO,
/// [`crate::ProjectDecls::nominal_classes`], whose name holds no other class on some path,
/// [`crate::ProjectDecls::holds_class_alone`]), `class` is not on `mro`, and neither `class`
/// nor a project subclass of the exception's class derives from both: a raise may make an
/// instance of a subclass (`OSError(errno.ETIMEDOUT, ...)` makes a `TimeoutError`, and a raise
/// of a parameter declared `Problem` may raise a `TimedOut(Problem, Retryable)`). Walking the
/// subclasses of the exception's class, not of `class`, keeps a check of a class that many
/// raised classes derive from (`Retryable`) from walking all of them for each. A library class
/// decides nothing: on some Python versions it is another class's alias
/// (`asyncio.TimeoutError`).
fn may_be_instance(tcx: &TypeCtx<'_>, mro: &[String], class: &str) -> bool {
    let project = tcx.project;
    let shares_a_subclass = |raised: &String| {
        project.derives_from(class, raised)
            || (project.subclasses_of(raised, tcx.asker()).iter())
                .any(|sub| project.derives_from(sub, class))
    };
    mro.iter().any(|c| c == class)
        || !project.nominal_classes(&[class.to_owned()])
        || !project.holds_class_alone(class, tcx.asker())
        || mro.first().is_some_and(shares_a_subclass)
}

/// The second attempts in the function of `shape`, whose values are `flow`. `callee` gives what
/// a call at a span runs, `None` for a call the rule does not follow. Two calls run the same
/// functions when it gives equal answers. `builtin` tells the values known to be builtin
/// containers, whose `len` runs no `__len__` of the project.
pub fn attempts<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    flow: &Values<'f>,
    callee: impl Fn(Span) -> Option<K>,
    builtin: &dyn Fn(VarId) -> bool,
) -> Answer<Vec<Attempt<'f>>> {
    let found = find(shape, budget, flow, callee, builtin).map_or(Answer::Open, Answer::Known);
    settled(budget, found)
}

/// The value of a known answer, `None` past the budget.
fn known<T>(answer: Answer<T>) -> Option<T> {
    answer.map(Some).open_means(None)
}

/// A call found in the function: where it is, its operands, and what it runs.
type Found<'f, K> = (CallAt<'f>, CallArgs<'f>, K);

/// [`attempts`], `None` past the budget.
fn find<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    flow: &Values<'f>,
    callee: impl Fn(Span) -> Option<K>,
    builtin: &dyn Fn(VarId) -> bool,
) -> Option<Vec<Attempt<'f>>> {
    let f = shape.f;
    let mut calls: Vec<Found<'f, K>> = Vec::new();
    for b in &f.blocks {
        for (at, inst) in b.insts.iter().enumerate() {
            if let (Some(args), Some(key)) = (call_args(&inst.kind), callee(inst.span)) {
                let place = CallAt {
                    block: b.id,
                    at,
                    span: inst.span,
                    recv: args.recv,
                    args: args.args,
                    kwargs: args.kwargs,
                };
                calls.push((place, args, key));
            }
        }
    }
    let mut out = Vec::new();
    if calls.len() < 2
        && f.loops
            .iter()
            .all(|l| !matches!(l.bound, LoopBound::RetryPattern))
    {
        return Some(out);
    }
    retries(shape, budget, flow, &calls, &mut out)?;
    redos(shape, budget, flow, &calls, builtin, &mut out)?;
    out.sort_by_key(|a| (a.second.span.start, a.first.span.start));
    Some(out)
}

/// The handler retries and retry loops among `calls`, into `out`. `None` past the budget.
fn retries<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    flow: &Values<'f>,
    calls: &[Found<'f, K>],
    out: &mut Vec<Attempt<'f>>,
) -> Option<()> {
    let f = shape.f;
    let mut dispatches: Vec<BlockId> = dispatch_blocks(shape).into_iter().collect();
    dispatches.sort_unstable();
    let chains: FxHashMap<BlockId, Vec<Clause<'f>>> = (dispatches.iter())
        .map(|&d| (d, clause_chain(shape, d).0))
        .filter(|(_, chain)| !chain.is_empty())
        .collect();
    // The calls of each `try` body by what they run, in order.
    let mut firsts: FxHashMap<BlockId, FxHashMap<&K, Vec<usize>>> = FxHashMap::default();
    for (i, (first, _, key)) in calls.iter().enumerate() {
        if let Some(d) = known(dispatch_of(shape, budget, &chains, first.block))? {
            (firsts.entry(d).or_default().entry(key).or_default()).push(i);
        }
    }
    // The calls by where their source starts: those inside a clause are one run of them.
    let mut by_start: Vec<usize> = (0..calls.len()).collect();
    by_start.sort_by_key(|&i| (calls[i].0.span.start, i));
    // Whether the body of a clause goes round a loop, by clause body and loop.
    let mut rounds: FxHashMap<(BlockId, usize), bool> = FxHashMap::default();
    for d in &dispatches {
        let (Some(chain), Some(firsts)) = (chains.get(d), firsts.get(d)) else {
            continue;
        };
        // The first calls a retry loop runs again, with that loop: an input made in the loop
        // is another object in the next iteration.
        let looped: Vec<(usize, usize)> = (firsts.values().flatten())
            .filter_map(|&i| {
                let (first, args, _) = &calls[i];
                let li = (shape.innermost_index(first.block))
                    .filter(|&li| matches!(f.loops[li].bound, LoopBound::RetryPattern))?;
                let mut inputs = args.args.iter().chain(args.kwargs.iter().map(|(_, v)| v));
                let again = !args.unpacks
                    && inputs.all(|&v| {
                        flow.is_const(budget, v) || !flow.defined_in(shape, budget, v, li)
                    });
                again.then_some((i, li))
            })
            .collect();
        for (k, clause) in chain.iter().enumerate() {
            let from = by_start.partition_point(|&i| calls[i].0.span.start < clause.span.start);
            let inside =
                (by_start[from..].iter()).take_while(|&&i| calls[i].0.span.start < clause.span.end);
            for &c in inside {
                budget.take(1).then_some(())?;
                let (second, again, key) = &calls[c];
                for &i in firsts.get(key).into_iter().flatten().take(MAX_TRIED) {
                    budget.take(1).then_some(())?;
                    let (first, args, _) = &calls[i];
                    if let Some(input) = known(flow.input(budget, args, again))? {
                        out.push(Attempt {
                            kind: AttemptKind::Handler,
                            first: *first,
                            second: *second,
                            clauses: chain[..=k].to_vec(),
                            input,
                        });
                        break;
                    }
                }
            }
            for &(i, li) in &looped {
                budget.take(1).then_some(())?;
                let round = match rounds.get(&(clause.body, li)).copied() {
                    Some(round) => round,
                    None => {
                        let round = goes_round(shape, budget, li, clause.body);
                        let round = known(round)?;
                        rounds.insert((clause.body, li), round);
                        round
                    }
                };
                if round {
                    let first = calls[i].0;
                    out.push(Attempt {
                        kind: AttemptKind::Loop,
                        first,
                        second: first,
                        clauses: chain[..=k].to_vec(),
                        input: Input::Same,
                    });
                }
            }
        }
    }
    Some(())
}

/// The redos among `calls`, into `out`. `None` past the budget.
fn redos<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    flow: &Values<'f>,
    calls: &[Found<'f, K>],
    builtin: &dyn Fn(VarId) -> bool,
    out: &mut Vec<Attempt<'f>>,
) -> Option<()> {
    // The calls binding their result to each name, by what they run, in order.
    let mut bound: FxHashMap<(&str, &K), Vec<usize>> = FxHashMap::default();
    for (i, (_, args, key)) in calls.iter().enumerate() {
        if let Some(name) = flow.bound_name(args.dst) {
            bound.entry((name, key)).or_default().push(i);
        }
    }
    let mut groups: Vec<&Vec<usize>> = bound.values().filter(|g| g.len() > 1).collect();
    groups.sort_unstable();
    for group in groups {
        for (n, &i) in group.iter().enumerate() {
            let (first, args, _) = &calls[i];
            let mut tested = None;
            for &j in group[n + 1..].iter().take(MAX_TRIED) {
                let (second, again, _) = &calls[j];
                budget.take(1).then_some(())?;
                let tested = match &tested {
                    Some(t) => t,
                    None => tested.insert(known(flow.only_tested(budget, args.dst, builtin))?),
                };
                let Some(tested) = tested else {
                    break;
                };
                if !flow.join_only_with(budget, &tested.joins, again.dst) {
                    continue;
                }
                // A test selects the second call when one of its outcomes reaches it before the
                // first call runs again and the other does not.
                let reaching = known(reaching(shape, budget, second.block, first.block))?;
                let selects =
                    |(then_bb, else_bb)| reaching.contains(&then_bb) != reaching.contains(&else_bb);
                if !tested.tests.iter().copied().any(selects) {
                    continue;
                }
                if let Some(input) = known(flow.input(budget, args, again))? {
                    out.push(Attempt {
                        kind: AttemptKind::Redo,
                        first: *first,
                        second: *second,
                        clauses: Vec::new(),
                        input,
                    });
                    break;
                }
            }
        }
    }
    Some(())
}

impl<'f> Values<'f> {
    /// Whether the values `a` and `b` hold the same object ([`Self::same`]), and for a call run
    /// again by the loop `inside` (an index into the loops of the function of `shape`), `a` is
    /// defined outside it (one iteration's object is not the next's).
    pub fn same_object(
        &self,
        shape: &FnShape<'_>,
        budget: &Budget,
        a: VarId,
        b: VarId,
        inside: Option<usize>,
    ) -> bool {
        // Past the budget they count as different objects: no target is shared.
        (self.same(budget, a, b)).open_means(false)
            && !inside.is_some_and(|li| self.defined_in(shape, budget, a, li))
    }

    /// The types of the function's values, inferred on the first ask in `tcx`, the context of
    /// its module.
    fn types_in(&self, tcx: &TypeCtx<'_>) -> &Inferred {
        self.types.get_or_init(|| tcx.infer_types(self.f))
    }

    /// The value `v` holds as `tcx`, the context of the function's module, infers it
    /// ([`TypeCtx::infer`]).
    pub fn inferred_val(&self, tcx: &TypeCtx<'_>, v: VarId) -> Option<Val> {
        self.types_in(tcx).seen_val(v)
    }

    /// Whether the value `v` is a copy of one defined in the body of loop `li` (an index into
    /// the loops of the function of `shape`).
    fn defined_in(&self, shape: &FnShape<'_>, budget: &Budget, v: VarId, li: usize) -> bool {
        (self.blocks.get(&self.root_in(budget, v))).is_some_and(|&b| shape.in_loop(li, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};
    use heki_ir::build_module_ir;
    use heki_semantic::analyze_module;

    /// The attempts in function `name` of `src`, two calls being the same when they call the
    /// same name: `(kind, first line, second line, input, clauses)`. No value is known to be a
    /// builtin container.
    fn found(src: &str, name: &str) -> Vec<(AttemptKind, usize, usize, Input, usize)> {
        found_with(src, name, &|_| false)
    }

    /// [`found`], with the values `builtin` tells known to be builtin containers.
    fn found_with(
        src: &str,
        name: &str,
        builtin: &dyn Fn(VarId) -> bool,
    ) -> Vec<(AttemptKind, usize, usize, Input, usize)> {
        let parsed = parse_module(src).expect("valid python");
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let semantic = analyze_module(&parsed, src, profile);
        let ir = build_module_ir(&parsed, src, &semantic, profile);
        let f = ir.functions.iter().find(|f| f.name == name).unwrap();
        let shape = FnShape::new(f);
        let names: FxHashMap<Span, String> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| match &i.kind {
                InstKind::Call { callee, .. } => Some((i.span, callee.clone())),
                InstKind::MethodCall { method, .. } => Some((i.span, method.clone())),
                _ => None,
            })
            .filter(|(_, n)| n.contains("parse"))
            .collect();
        let line = |s: Span| src[..s.start as usize].matches('\n').count() + 1;
        let lines = |found: Answer<Vec<Attempt<'_>>>| {
            found.map(|found| {
                (found.iter())
                    .map(|a| {
                        (
                            a.kind,
                            line(a.first.span),
                            line(a.second.span),
                            a.input,
                            a.clauses.len(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };
        let run = |budget: &Budget| {
            let flow = Values::of(f, &ir.constants);
            lines(attempts(
                &shape,
                budget,
                &flow,
                |s| names.get(&s).cloned(),
                builtin,
            ))
        };
        let budget = Budget::of_function("attempts", f);
        let found = run(&budget);
        assert!(!found.is_open(), "open");
        let found = found.open_means(Vec::new());
        // With fewer steps than the whole run takes, the answer is open, never another one.
        let probe = Budget::of_function("attempts", f);
        let limit = std::iter::repeat_with(|| probe.take(1))
            .take_while(|took| *took)
            .count();
        for left in 0..budget.taken() {
            let short = Budget::of_function("attempts", f);
            assert!(short.take(limit - left));
            let answer = run(&short);
            assert!(
                answer.as_ref().is_open() || answer.as_ref().open_means(&found) == &found,
                "{left} steps left: {answer:?}"
            );
        }
        found
    }

    const PARSE: &str = "class Refused(Exception):\n    pass\n\n\ndef parse(names, strict=True):\n    return names\n\n\n";

    #[test]
    fn a_handler_retry_of_the_same_input_is_an_attempt() {
        let src = format!(
            "{PARSE}def load(names, other):
    try:
        return parse(names)
    except ValueError:
        return parse(other)
    except Refused:
        return parse(names, strict=False)
"
        );
        assert_eq!(
            found(&src, "load"),
            [(AttemptKind::Handler, 11, 15, Input::Same, 2)]
        );
    }

    #[test]
    fn a_first_call_inside_a_with_in_the_try_body_is_an_attempt() {
        let src = format!(
            "{PARSE}def load(names, lock):
    try:
        with lock:
            return parse(names)
    except Refused:
        return parse(names, strict=False)
"
        );
        assert_eq!(
            found(&src, "load"),
            [(AttemptKind::Handler, 12, 14, Input::Same, 1)]
        );
    }

    #[test]
    fn calls_of_other_inputs_or_unpacking_are_no_attempts() {
        let src = format!(
            "{PARSE}def fallback(primary, secondary):
    try:
        return parse(primary)
    except Refused:
        return parse(secondary)


def dropped(names, strict):
    try:
        return parse(names, strict)
    except Refused:
        return parse(names)


def unpacked(names, kw):
    try:
        return parse(names, **kw)
    except Refused:
        return parse(names)


def nested(names):
    try:
        try:
            return parse(names)
        except KeyError:
            pass
    except Refused:
        return parse(names)
"
        );
        for name in ["fallback", "dropped", "unpacked", "nested"] {
            assert_eq!(found(&src, name), [], "{name}");
        }
    }

    #[test]
    fn a_global_or_an_attribute_read_twice_is_the_same_input() {
        let src = format!(
            "{PARSE}NAMES = []


def of_global():
    try:
        return parse(NAMES)
    except Refused:
        return parse(NAMES, strict=False)


class Loader:
    def of_attribute(self):
        try:
            return parse(self.names)
        except Refused:
            return parse(self.names, strict=False)

    def replaced(self):
        try:
            return parse(self.names)
        except Refused:
            self.names = []
            return parse(self.names, strict=False)

    def replaced_elsewhere(self, other):
        try:
            return parse(self.names)
        except Refused:
            other.names = []
            return parse(self.names, strict=False)


def in_with(names, lock):
    with lock:
        parse(names)
    try:
        parse(names)
    finally:
        parse(names)
"
        );
        assert_eq!(
            found(&src, "of_global"),
            [(AttemptKind::Handler, 14, 16, Input::Same, 1)]
        );
        assert_eq!(
            found(&src, "of_attribute"),
            [(AttemptKind::Handler, 22, 24, Input::Same, 1)]
        );
        // A store of the attribute between the reads, on any object, may replace it.
        for name in ["replaced", "replaced_elsewhere"] {
            assert_eq!(found(&src, name), [], "{name}");
        }
        assert_eq!(found(&src, "in_with"), []);
    }

    #[test]
    fn a_retry_loop_runs_its_call_again() {
        let src = format!(
            "{PARSE}def retried(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            continue
    return []


def flagged(names):
    for strict in (True, False):
        try:
            return parse(names, strict=strict)
        except Refused:
            continue


def once(names):
    for name in names:
        try:
            parse(name)
        except Refused:
            continue
"
        );
        assert_eq!(
            found(&src, "retried"),
            [(AttemptKind::Loop, 12, 12, Input::Same, 1)]
        );
        assert_eq!(found(&src, "once"), []);
        assert_eq!(found(&src, "flagged"), []);
    }

    #[test]
    fn a_redo_replaces_a_result_only_tested() {
        let src = format!(
            "{PARSE}def redo(names):
    models = parse(names, strict=False)
    if any('.' in model for model in models):
        models = parse([name.replace('.', '_') for name in names], strict=False)
    return models


def len_tested(names):
    models = parse(names)
    if not models:
        models = parse(names)
    return models


def used(names):
    models = parse(names)
    print(models)
    if not models:
        models = parse(names)
    return models


def unconditional(names):
    models = parse(names)
    models = parse(names)
    return models


def tested_elsewhere(names, strict):
    models = parse(names)
    if strict:
        if not models:
            raise ValueError('nothing parsed')
    else:
        models = parse(names)
    return models
"
        );
        assert_eq!(
            found(&src, "redo"),
            [(AttemptKind::Redo, 10, 12, Input::Built, 0)]
        );
        assert_eq!(
            found(&src, "len_tested"),
            [(AttemptKind::Redo, 17, 19, Input::Same, 0)]
        );
        assert_eq!(found(&src, "used"), []);
        assert_eq!(found(&src, "unconditional"), []);
        // The second call runs on the branch that skips the test of the first result.
        assert_eq!(found(&src, "tested_elsewhere"), []);
    }

    #[test]
    fn a_loop_clause_that_leaves_the_loop_runs_nothing_again() {
        let src = format!(
            "{PARSE}def two_clauses(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            continue
        except ValueError:
            break
    return []


def broken(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            break
    return []


def returned(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            return []


def raised(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            raise ValueError('refused')


def fell_through(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            print('again')
    return []
"
        );
        assert_eq!(
            found(&src, "two_clauses"),
            [(AttemptKind::Loop, 12, 12, Input::Same, 1)]
        );
        for name in ["broken", "returned", "raised"] {
            assert_eq!(found(&src, name), [], "{name}");
        }
        assert_eq!(
            found(&src, "fell_through"),
            [(AttemptKind::Loop, 48, 48, Input::Same, 1)]
        );
    }

    #[test]
    fn a_clause_raising_into_an_enclosing_try_goes_round_through_its_clause() {
        let src = format!(
            "{PARSE}def translated(names):
    for attempt in range(3):
        try:
            try:
                result = parse(names)
            except Refused:
                raise ValueError('again')
            return result
        except ValueError:
            continue


def managed(names, lock):
    for attempt in range(3):
        try:
            with lock:
                try:
                    result = parse(names)
                except Refused:
                    raise
            if result:
                return result
        except Refused:
            continue


def managed_left(names, lock):
    for attempt in range(3):
        try:
            with lock:
                try:
                    result = parse(names)
                except Refused:
                    raise
            if result:
                return result
        except Refused:
            break
"
        );
        assert_eq!(
            found(&src, "translated"),
            [(AttemptKind::Loop, 13, 13, Input::Same, 1)]
        );
        assert_eq!(
            found(&src, "managed"),
            [(AttemptKind::Loop, 26, 26, Input::Same, 1)]
        );
        // The manager is taken to let the exception through, so the way past the `with` that
        // goes round the loop is not the raise's.
        assert_eq!(found(&src, "managed_left"), []);
    }

    #[test]
    fn a_retry_loop_unpacking_arguments_is_no_attempt() {
        let src = format!(
            "{PARSE}def starred(items):
    for attempt in range(3):
        try:
            return parse(*items)
        except Refused:
            continue


def keywords(names, kw):
    for attempt in range(3):
        try:
            return parse(names, **kw)
        except Refused:
            continue
"
        );
        for name in ["starred", "keywords"] {
            assert_eq!(found(&src, name), [], "{name}");
        }
    }

    #[test]
    fn a_redo_needs_a_test_selecting_it_and_no_other_use() {
        let src = format!(
            "{PARSE}def both_outcomes(names):
    models = parse(names)
    if models:
        print('parsed')
    models = parse(names)
    return models


def saved_on_the_side(names, keep):
    models = parse(names)
    saved = models if keep else None
    if not models:
        print(saved)
        models = parse(names)
    return models


def passed_to_a_call(names, store):
    models = parse(names)
    if store.save(models):
        models = parse(names)
    return models


def passed_to_a_function(names, save):
    models = parse(names)
    if save(models):
        models = parse(names)
    return models


def measured(names):
    models = parse(names)
    if len(models) == 0:
        models = parse(names)
    return models
"
        );
        for name in [
            "both_outcomes",
            "saved_on_the_side",
            "passed_to_a_call",
            "passed_to_a_function",
        ] {
            assert_eq!(found(&src, name), [], "{name}");
        }
        // `len` runs the first result's `__len__`, which may keep it, unless the result is
        // known to be a builtin container.
        assert_eq!(found(&src, "measured"), []);
        assert_eq!(
            found_with(&src, "measured", &|_| true),
            [(AttemptKind::Redo, 41, 43, Input::Same, 0)]
        );
    }

    #[test]
    fn a_module_level_retry_reads_a_name_it_never_binds_again() {
        let src = format!(
            "{PARSE}try:
    parse(NAMES)
except Refused:
    parse(NAMES, strict=False)
"
        );
        assert_eq!(
            found(&src, "<module>"),
            [(AttemptKind::Handler, 10, 12, Input::Same, 1)]
        );
    }

    #[test]
    fn two_calls_of_a_retry_loop_go_round_one_clause() {
        let src = format!(
            "{PARSE}def twice(names):
    for attempt in range(3):
        try:
            parse(names)
            return parse(names)
        except Refused:
            continue
"
        );
        assert_eq!(
            found(&src, "twice"),
            [
                (AttemptKind::Loop, 12, 12, Input::Same, 1),
                (AttemptKind::Loop, 13, 13, Input::Same, 1)
            ]
        );
    }

    #[test]
    fn a_redo_in_a_loop_stops_where_the_first_call_runs_again() {
        let src = format!(
            "{PARSE}def looped(names):
    while True:
        models = parse(names)
        if not models:
            models = parse(names)
        print(models)
"
        );
        assert_eq!(
            found(&src, "looped"),
            [(AttemptKind::Redo, 11, 13, Input::Same, 0)]
        );
    }

    /// The manager may swallow a raise of the second call, and the first result is then
    /// returned: it reaches a join without the second result.
    #[test]
    fn a_second_call_inside_a_with_is_no_redo() {
        let src = format!(
            "{PARSE}def quiet(names, lock):
    models = parse(names)
    if not models:
        with lock:
            models = parse(names)
    return models
"
        );
        assert_eq!(found(&src, "quiet"), []);
    }

    #[test]
    fn a_builtin_the_module_rebinds_may_keep_the_first_result() {
        let src = format!(
            "{PARSE}def len(models):
    return 0


def measured(names):
    models = parse(names)
    if len(models) == 0:
        models = parse(names)
    return models
"
        );
        assert_eq!(found(&src, "measured"), []);
    }

    #[test]
    fn a_long_copy_chain_is_resolved_within_the_budget() {
        let mut body = String::from("    n0 = names\n");
        for i in 1..200 {
            body.push_str(&format!("    n{i} = n{}\n", i - 1));
        }
        let src = format!(
            "{PARSE}def chained(names):
{body}    try:
        return parse(names)
    except Refused:
        return parse(n199, strict=False)
"
        );
        assert_eq!(
            found(&src, "chained"),
            [(AttemptKind::Handler, 211, 213, Input::Same, 1)]
        );
    }
}
