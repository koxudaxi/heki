//! The premises of `MUT106`'s claim, decided per report: a full pass over the iterator has always
//! ended before the second one, and nothing gives it items again.

use super::{Ended, Prior};
use crate::CheckContext;
use crate::eff_rules::fanout_exclusive::call_parts;
use crate::eff_rules::never_iterated::Generators;
use crate::eff_rules::recursion_handlers::EXITS;
use crate::mut_rules::CallInst;
use crate::premises::{self, OpenCause};
use heki_effect::consumption::{Consumption, IterFlow, ends_for_good};
use heki_effect::{Callee, NarrowedVals, TypeCtx, Val, items_run_no_project_code};
use heki_ir::walk::{Answer, Budget, Visit, reach};
use heki_ir::{BlockDominators, BlockId, Terminator, VarId};
use heki_ir::{ConstLiteral, FnIndex, GlobalStores, InstKind, Must, Paths, Progress};
use rustc_hash::{FxHashMap, FxHashSet};

/// The library calls that take every item of the one iterable they are given, or whose result does
/// (`map`), and give nothing but those items, with the keywords that change nothing of that. Any
/// other call leaves its premise open: `{4}.union(it)` gives 4 too, and `{1}.intersection(it)` may
/// end before `it`. `any` and `all` may too, and are no full pass where they come first.
const TAKES_ALL: &[(&str, &[&str])] = &[
    ("builtins.all", &[]),
    ("builtins.any", &[]),
    ("builtins.dict", &[]),
    ("builtins.enumerate", &["start"]),
    ("builtins.filter", &[]),
    ("builtins.frozenset", &[]),
    ("builtins.iter", &[]),
    ("builtins.list", &[]),
    ("builtins.list.extend", &[]),
    ("builtins.map", &[]),
    ("builtins.max", &["key"]),
    ("builtins.min", &["key"]),
    ("builtins.reversed", &[]),
    ("builtins.set", &[]),
    ("builtins.sorted", &["key", "reverse"]),
    ("builtins.str.join", &[]),
    ("builtins.sum", &[]),
    ("builtins.tuple", &[]),
    ("builtins.zip", &["strict"]),
    ("collections.Counter", &[]),
    ("itertools.chain", &[]),
];

/// The builtins `map` and `filter` may call per item: they run a method of the item only.
const PER_ITEM: &[&str] = &["bool", "float", "int", "repr", "str"];

/// The builtin containers, whose iterators give nothing after their end.
const CONTAINERS: &[&str] = &["bytes", "dict", "list", "range", "set", "str", "tuple"];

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
    pub ended: Ended,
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
            Prior::Before(first, sure) => ((!sure).then_some(&premises::NOT_ON_EVERY_PATH), *first),
            Prior::Loop(li) => (self.may_not_repeat(*li, second)?, second),
        };
        let open = [
            self.may_give_again(root, bb),
            (!self.takes_all(first, root, bb)).then_some(&premises::MAY_END_EARLY),
            skipped,
            (!self.takes_all(second, root, bb)).then_some(&premises::TAKES_OTHER_ITEMS),
        ];
        Some((first, open.into_iter().flatten().collect()))
    }

    pub(super) fn always_before(&self, first: &Consumption, second: &Consumption) -> bool {
        let (end, at) = first.done;
        let after = |e: &Consumption| {
            (e.block == end && at <= e.index)
                || (self.dominators.as_ref()).is_some_and(|d| d.passes((end, at > 0), e.block))
        };
        // A `finally` body has a copy per way into it. The passes are sorted by their span.
        let events = &self.flow.events;
        let copies = &events[events.partition_point(|e| e.span < second.span)..];
        (copies.iter().take_while(|e| e.span == second.span)).all(after)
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
            let (block, own) = (shape.f.block(*b), shape.innermost_index(*b) == Some(li));
            let end = &block.terminator;
            matches!(end, Terminator::Return(_) | Terminator::Raise(Some(_)))
                || end.successors().iter().any(|s| !shape.in_body(lp, *s))
                || own && !block.insts.iter().all(|i| returns(&i.kind, *b))
        };
        let known = self.budget.take(lp.body.len());
        let left = !known || lp.body.iter().any(|b| *b != lp.header && leaves(b));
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
        let taken = |v| self.taken(self.made(v)?, bb);
        let inputs = |v, out: &mut Vec<VarId>| out.extend(taken(v).into_iter().flatten());
        let plain = |keys: &[_]| Generators::of(self.cx, keys, true).is_some_and(|g| g.exact);
        let walked = reach(&self.budget, [root], inputs, |v| {
            let made = self.made(v);
            let resolved = made.and_then(|kind| self.resolved(kind, bb));
            match (resolved, made.and_then(call_parts)) {
                (_, None) if matches!(made, Some(InstKind::MakeGenExpr { .. })) => Visit::Prune,
                (_, None) if made.is_none() && self.is_container(v, bb) => Visit::Prune,
                // A `*` argument is any number of values: `iter(f, *())` is `iter(f)`.
                (Some(Callee::External(s)), Some((args, _, None))) if ends_for_good(&s, args) => {
                    Visit::Prune
                }
                (Some(Callee::External(_)), _) if taken(v).is_some() => Visit::Expand,
                (Some(Callee::External(_)), _) | (_, None) => Visit::Stop(again),
                (Some(Callee::Project(keys, _)), _) if plain(&keys) => Visit::Prune,
                _ => Visit::Stop(&premises::INCOMPLETE_TARGETS),
            }
        });
        walked.open_means(Some(again))
    }

    /// The value `v` holds where it is made here by a library call, else what the code establishes.
    fn container(&self, v: VarId, bb: BlockId) -> Option<&Val> {
        let made = (self.ix.source(v)).and_then(|made| self.library(&made.kind, bb));
        made.map_or_else(|| self.val(v, bb), |_| self.types.get(&v))
    }

    /// Whether `v` holds a builtin container that no project subclass iterates in its own way.
    fn is_container(&self, v: VarId, bb: BlockId) -> bool {
        let kept = |c: &str, m| (self.cx.decls).method_not_overridden(c, m, false, self.cx.kb);
        matches!(self.container(v, bb), Some(Val::Inst(class, _))
            if class.strip_prefix("builtins.").is_some_and(|c| CONTAINERS.contains(&c))
                && kept(class, "__iter__") && kept(class, "__reversed__"))
    }

    /// Whether every call `pass` goes through on the way to `root` takes all items of one iterator,
    /// and nothing else.
    fn takes_all(&self, pass: &Consumption, root: VarId, bb: BlockId) -> bool {
        let below: FxHashSet<VarId> = self.flow.expand(&[root]).into_iter().collect();
        let around = (pass.roots.iter()).filter(|r| !below.contains(r));
        let end = &self.ix.f.block(pass.block).insts[pass.index].kind;
        (around.filter_map(|r| self.made(*r)).chain([end])).all(|kind| {
            // A loop, an unpacking, or a comprehension: no call, or one without a callee.
            let by_itself = CallInst::of(kind)
                .is_none_or(|call| call.callee_var.is_none() && call.recv.is_none());
            by_itself || self.taken(kind, bb).is_some_and(|items| items.len() == 1)
        })
    }

    /// The iterables the call `kind` takes, where it is one of [`TAKES_ALL`], called as listed.
    fn taken(&self, kind: &'c InstKind, bb: BlockId) -> Option<&'c [VarId]> {
        let symbol = self.library(kind, bb)?;
        let (args, kwargs, None) = call_parts(kind)? else {
            return None;
        };
        let (_, keywords) = TAKES_ALL.iter().find(|(name, _)| *name == symbol)?;
        let mut names = kwargs.iter().map(|(k, _)| k.as_deref());
        let listed = names.all(|k| k.is_some_and(|k| keywords.contains(&k)));
        let per_item = matches!(&*symbol, "builtins.filter" | "builtins.map");
        let (function, items) = args.split_at_checked(usize::from(per_item))?;
        (listed && function.iter().all(|f| self.ends_no_pass(*f, items, bb))).then_some(items)
    }

    /// Whether calling `function` per item of `items` raises no `StopIteration`, which would end
    /// the pass: it is one of [`PER_ITEM`] or `None` (`filter`), and the items are builtin values.
    fn ends_no_pass(&self, function: VarId, items: &[VarId], bb: BlockId) -> bool {
        let (decls, kb) = (self.cx.decls, self.cx.kb);
        let listed = match self.ix.source(function).map(|i| &i.kind) {
            Some(InstKind::Const { literal, .. }) => *literal == ConstLiteral::None,
            _ => matches!(self.types.get(&function), Some(Val::Ref(symbol))
                if symbol.strip_prefix("builtins.").is_some_and(|f| PER_ITEM.contains(&f))),
        };
        listed
            && (items.iter().map(|v| self.container(*v, bb)))
                .all(|val| items_run_no_project_code(decls, kb, val, &["__str__"]))
    }
}
