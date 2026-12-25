//! The premises of `MUT106`'s claim, decided per report: a full pass over the iterator has always
//! ended before the second one, and nothing gives it items again.

use super::Prior;
use crate::CheckContext;
use crate::eff_rules::fanout_exclusive::call_parts;
use crate::eff_rules::never_iterated::Generators;
use crate::eff_rules::recursion_handlers::EXITS;
use crate::mut_rules::CallInst;
use crate::premises::{self, OpenCause};
use heki_effect::consumption::{Consumption, IterFlow, ends_for_good, taken_args};
use heki_effect::{Callee, NarrowedVals, TypeCtx, Val};
use heki_ir::walk::{Answer, Budget, Visit, reach};
use heki_ir::{BlockDominators, BlockId, Terminator, VarId};
use heki_ir::{ConstLiteral, FnIndex, GlobalStores, InstKind, Must, Paths, Progress};
use rustc_hash::{FxHashMap, FxHashSet};

/// The keywords of a library call that hand it no item to take.
const NO_ITEMS: &[&str] = &["default", "key", "maxlen", "reverse", "start", "strict"];

/// The builtin containers, whose iterators give nothing after their end.
const CONTAINERS: &[&str] = &["bytes", "dict", "list", "range", "set", "str", "tuple"];

/// What the names of the library functions have in common that may hand on a `StopIteration`.
const STEPS: &[&str] = &["next", "send", "functools.", "operator."];

pub(super) struct Certainty<'c, 'a> {
    pub cx: &'c CheckContext<'a>,
    pub tcx: &'c TypeCtx<'c>,
    pub ix: &'c FnIndex<'c>,
    pub flow: &'c IterFlow,
    pub types: &'c FxHashMap<VarId, Val>,
    pub narrowed: &'c NarrowedVals,
    pub paths: &'c Paths<'c, 'c>,
    pub dominators: Option<BlockDominators>,
    /// The stores of the module's names, for its body.
    pub stores: GlobalStores<'c>,
    pub budget: Budget,
}

impl<'c> Certainty<'c, '_> {
    /// The first pass a report of `second` names, and why it is not certain that `second` gets
    /// no item of `root` after it. `None` when `second` never follows a full pass.
    pub(super) fn first_and_open(
        &self,
        second: &'c Consumption,
        root: VarId,
        prior: &Prior<'c>,
    ) -> Option<(&'c Consumption, Vec<&'static OpenCause>)> {
        let bb = second.block;
        let (skipped, first) = match prior {
            _ if !self.ix.decided().is_live(bb) => return None,
            Prior::Before(first, sure) => ((!sure).then_some(&premises::NOT_ON_EVERY_PATH), *first),
            Prior::Loop(li) => (self.may_not_repeat(*li, second)?, second),
        };
        let open = [
            self.may_give_again(root, bb),
            (!self.takes_it_alone(first, root, bb)).then_some(&premises::MAY_END_EARLY),
            skipped,
            (!self.takes_it_alone(second, root, bb)).then_some(&premises::TAKES_OTHER_ITEMS),
        ];
        Some((first, open.into_iter().flatten().collect()))
    }

    pub(super) fn always_before(&self, first: &Consumption, second: &Consumption) -> bool {
        let (end, at) = first.done;
        let after = |e: &Consumption| {
            (e.block == end && at <= e.index)
                || (self.dominators.as_ref()).is_some_and(|d| d.passes((end, at > 0), e.block))
        };
        // A `finally` body has a copy per way into it.
        let mut copies = self.flow.events.iter().filter(|e| e.span == second.span);
        copies.all(after)
    }

    /// `None` when no iteration of the loop `li` follows one that ran `pass`.
    fn may_not_repeat(&self, li: usize, pass: &Consumption) -> Option<Option<&'static OpenCause>> {
        let paths = self.paths;
        let runs = paths.on_every_iteration(li, pass.done, Progress::Called);
        let Answer::Known(Must::Every) = runs else {
            let never = matches!(runs, Answer::Known(Must::NeverCompletes | Must::Dead));
            return (!never).then_some(Some(&premises::NOT_EVERY_ITERATION));
        };
        let (shape, lp) = (&self.ix.shape, &self.ix.f.loops[li]);
        // `sys.exit(1)` ends the loop as `raise` does; an inner loop may run no time.
        let returns = |kind: &InstKind, b| {
            let known = |name: String| !EXITS.contains(&&*name) && name.starts_with("builtins.");
            CallInst::of(kind).is_none() || self.library(kind, b).is_some_and(known)
        };
        let leaves = |b: &BlockId| {
            let block = shape.f.block(*b);
            let own = shape.innermost_index(*b) == Some(li);
            matches!(
                block.terminator,
                Terminator::Return(_) | Terminator::Raise(Some(_))
            ) || (block.terminator.successors().iter()).any(|s| !shape.in_body(lp, *s))
                || own && !block.insts.iter().all(|i| returns(&i.kind, *b))
        };
        let left = lp.body.iter().any(|b| *b != lp.header && leaves(b));
        Some(left.then_some(&premises::NOT_ON_EVERY_PATH))
    }

    /// What `v` holds at block `bb`, where the code there establishes its class.
    fn val(&self, v: VarId, bb: BlockId) -> Option<&Val> {
        match self.ix.source(v).map(|i| &i.kind) {
            Some(
                InstKind::AllocBuiltin { .. }
                | InstKind::DictLiteral { .. }
                | InstKind::Const { .. }
                | InstKind::MakeClosure { .. },
            ) => self.types.get(&v),
            _ => self.narrowed.certain_val_at(bb, v, self.types),
        }
    }

    /// What the call `kind` runs, by the classes the code establishes at block `bb`, where that
    /// is every implementation it can run.
    fn resolved(&self, kind: &InstKind, bb: BlockId) -> Option<Callee> {
        let val = |v| self.val(v, bb);
        let (call, read) = (CallInst::of(kind)?, (&self.ix.shape, self.types));
        let callee = match call.recv {
            Some((recv, method)) => self.tcx.resolve_method(val(recv), method),
            None => self.tcx.resolve_held_call(call.callee_var, read, val),
        };
        (self.tcx.inst_targets_complete(kind, read, val)).then_some(callee)
    }

    fn library(&self, kind: &InstKind, bb: BlockId) -> Option<String> {
        match self.resolved(kind, bb)? {
            Callee::External(symbol) => Some(symbol),
            _ => None,
        }
    }

    /// The instruction making the iterator `v` holds; `None` for a parameter and any other value.
    fn made(&self, v: VarId) -> Option<&'c InstKind> {
        let (b, i) = *self.flow.def_at.get(self.flow.root_of.get(&v)?)?;
        Some(&self.ix.f.block(b).insts[i].kind)
    }

    /// Why the iterator `root` may give items after its end.
    fn may_give_again(&self, root: VarId, bb: BlockId) -> Option<&'static OpenCause> {
        let again = &premises::MAY_GIVE_ITEMS_AGAIN;
        // A function called between two passes of the module body may bind another iterator.
        let (f, stores) = (self.ix.f, &self.stores);
        let twice = |v| (f.var_name(v)).is_some_and(|n| stores.binds(n) && !stores.once(n));
        if (self.flow.root_of.iter()).any(|(v, r)| *r == root && twice(*v)) {
            return Some(again);
        }
        let taken = |k| Some(taken_args(&self.library(k, bb)?, CallInst::of(k)?.args));
        let inputs = |v: VarId, out: &mut Vec<VarId>| {
            out.extend(self.made(v).and_then(taken).into_iter().flatten());
        };
        let plain = |keys: &[_]| Generators::of(self.cx, keys, true).is_some_and(|g| g.exact);
        let walked = reach(&self.budget, [root], inputs, |v| {
            let made = self.made(v);
            let resolved = made.and_then(|kind| self.resolved(kind, bb));
            match (resolved, made.and_then(CallInst::of)) {
                (_, None) if matches!(made, Some(InstKind::MakeGenExpr { .. })) => Visit::Prune,
                (_, None) if made.is_none() && self.is_container(v, bb) => Visit::Prune,
                (Some(Callee::External(s)), Some(c)) if ends_for_good(&s, c.args) => Visit::Prune,
                (Some(Callee::External(s)), _) if self.takes_items_only(&s, made) => Visit::Expand,
                (Some(Callee::External(_)), _) | (_, None) => Visit::Stop(again),
                (Some(Callee::Project(keys, _)), _) if plain(&keys) => Visit::Prune,
                _ => Visit::Stop(&premises::INCOMPLETE_TARGETS),
            }
        });
        walked.open_means(Some(again))
    }

    /// Whether `v` holds a builtin container that no project subclass iterates in its own way.
    fn is_container(&self, v: VarId, bb: BlockId) -> bool {
        let made = self
            .ix
            .source(v)
            .and_then(|made| self.library(&made.kind, bb));
        let val = made.map_or_else(|| self.val(v, bb), |_| self.types.get(&v));
        let kept = |c: &str, m| (self.cx.decls).method_not_overridden(c, m, false, self.cx.kb);
        matches!(val, Some(Val::Inst(class, _))
            if class.strip_prefix("builtins.").is_some_and(|c| CONTAINERS.contains(&c))
                && kept(class, "__iter__") && kept(class, "__reversed__"))
    }

    /// Whether every call `pass` goes through on the way to `root` takes all items of one
    /// iterator, and nothing else.
    fn takes_it_alone(&self, pass: &Consumption, root: VarId, bb: BlockId) -> bool {
        let below: FxHashSet<VarId> = self.flow.expand(&[root]).into_iter().collect();
        let around = (pass.roots.iter()).filter(|r| !below.contains(r));
        let end = &self.ix.f.block(pass.block).insts[pass.index].kind;
        (around.filter_map(|r| self.made(*r)).chain([end])).all(|kind| match CallInst::of(kind) {
            Some(call) if call.callee_var.is_some() || call.recv.is_some() => {
                let one = |s: &String| taken_args(s, call.args).len() == 1;
                (self.library(kind, bb).filter(one))
                    .is_some_and(|symbol| self.takes_items_only(&symbol, Some(kind)))
            }
            // A loop, an unpacking, a generator expression, or a comprehension.
            _ => true,
        })
    }

    /// Whether the call `call` of `symbol` ends where the inputs it takes do, and gives nothing
    /// but their items: every other argument is `None` or a function that ends no pass.
    fn takes_items_only(&self, symbol: &str, call: Option<&InstKind>) -> bool {
        // Their own steps run code of the items, or catch the `StopIteration` of `key`.
        const OPEN: &[&str] = &["heapq.merge", "itertools.accumulate", "itertools.groupby"];
        let Some((args, kwargs, None)) = call.and_then(call_parts) else {
            return false;
        };
        let taken = taken_args(symbol, args);
        !OPEN.contains(&symbol)
            && (kwargs.iter()).all(|(k, _)| k.as_deref().is_some_and(|k| NO_ITEMS.contains(&k)))
            && (args.iter()).all(|a| taken.contains(a) || self.ends_no_pass(*a))
    }

    /// Whether `v` is `None`, or a function whose call raises no `StopIteration`, which would end
    /// the pass calling it per item: one of the standard library, or one written here that calls
    /// only those. An attribute, an operator, or a subscript may run code of the project.
    fn ends_no_pass(&self, v: VarId) -> bool {
        let id = match self.ix.source(v).map(|i| &i.kind) {
            Some(InstKind::Const { literal, .. }) => return *literal == ConstLiteral::None,
            Some(InstKind::MakeClosure {
                func_id: Some(id), ..
            }) => *id,
            _ => return matches!(self.types.get(&v), Some(Val::Ref(s)) if raises_no_stop(s)),
        };
        let body = self.tcx.ir().function(id);
        let types = self.tcx.infer(body);
        body.blocks.iter().all(|b| {
            !matches!(b.terminator, Terminator::Raise(_))
                && b.insts.iter().all(|i| match CallInst::of(&i.kind) {
                    Some(call) => {
                        let callee = call.callee(self.tcx, &types);
                        call.kwargs.is_empty()
                            && matches!(callee, Callee::External(s) if raises_no_stop(&s))
                    }
                    None => matches!(i.kind, InstKind::LoadGlobal { .. }) || !i.kind.may_raise(),
                })
        })
    }
}

/// Whether `symbol` is of the standard library, and hands on no `StopIteration` of an iterator.
fn raises_no_stop(symbol: &str) -> bool {
    let steps = STEPS.iter().any(|s| symbol.contains(s));
    let module = symbol.split('.').next().unwrap_or_default();
    !steps && heki_env::is_stdlib_module(module)
}
