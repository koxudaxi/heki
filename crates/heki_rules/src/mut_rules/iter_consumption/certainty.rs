//! The premises of `MUT106`'s claim, decided per report: a full pass over the iterator has always
//! ended before the second one, and nothing gives it items again.

use super::{Ended, Prior};
use crate::CheckContext;
use crate::eff_rules::fanout_exclusive::call_parts;
use crate::eff_rules::never_iterated::Generators;
use crate::eff_rules::recursion_handlers::EXITS;
use crate::mut_rules::CallInst;
use crate::premises::{self, OpenCause};
use heki_ast::Span;
use heki_effect::consumption::{Consumption, IterFlow, ends_for_good};
use heki_effect::{Callee, NarrowedVals, TypeCtx, Val, items_run_no_project_code};
use heki_ir::walk::{Answer, Visit, reach};
use heki_ir::{BlockDominators, BlockId, VarId};
use heki_ir::{ConstLiteral, FnIndex, InstKind, Must, Paths, Progress};
use rustc_hash::{FxHashMap, FxHashSet};
use std::mem::{Discriminant, discriminant};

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
    pub ended: Ended,
    pub copied: FxHashSet<(Span, Discriminant<InstKind>)>,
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
        let copied = (self.is_copied(second)).then_some(&premises::NOT_ON_EVERY_PATH);
        let open = [
            self.may_give_again(root, bb),
            (!self.takes_all(first, root, bb)).then_some(&premises::MAY_END_EARLY),
            skipped.or(copied),
            (!self.takes_all(second, root, bb)).then_some(&premises::TAKES_OTHER_ITEMS),
        ];
        Some((first, open.into_iter().flatten().collect()))
    }

    pub(super) fn always_before(&self, first: &Consumption, second: &Consumption) -> bool {
        let (end, at) = first.done;
        let passes = |d: &BlockDominators| d.passes((end, at > 0), second.block);
        (end == second.block && at <= second.index) || self.dominators.as_ref().is_some_and(passes)
    }

    /// Whether `pass` is in a `finally` body with a copy per way into it, each of which may find
    /// another object in the name: they share its position and kind.
    fn is_copied(&self, pass: &Consumption) -> bool {
        let end = &self.ix.f.block(pass.block).insts[pass.index];
        (self.copied).contains(&(end.span, discriminant(&end.kind)))
    }

    /// `None` when no iteration of the loop `li` follows one that ran `pass`.
    fn may_not_repeat(&self, li: usize, pass: &Consumption) -> Option<Option<&'static OpenCause>> {
        let runs = self
            .paths
            .on_every_iteration(li, pass.done, Progress::Called);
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
            // The end of the copy of a `finally` body that raises again has no position.
            let next = block.terminator.successors();
            (next.is_empty() && block.term_span.is_some())
                || next.iter().any(|s| !shape.in_body(lp, *s))
                || own && !block.insts.iter().all(|i| returns(&i.kind, *b))
        };
        let known = self.paths.budget.take(lp.body.len());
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
        let taken = |v| self.taken(self.made(v)?, bb);
        let inputs = |v, out: &mut Vec<VarId>| out.extend(taken(v).into_iter().flatten());
        let plain = |keys: &[_]| Generators::of(self.cx, keys, true).is_some_and(|g| g.exact);
        let walked = reach(self.paths.budget, [root], inputs, |v| {
            let made = self.made(v);
            let resolved = made.and_then(|kind| self.resolved(kind, bb));
            match (resolved, made.and_then(call_parts)) {
                // A function called between two passes of a module body may bind its names again.
                _ if self.ix.f.is_module_body => Visit::Stop(again),
                (_, None) if matches!(made, Some(InstKind::MakeGenExpr { .. })) => Visit::Prune,
                (_, None) if made.is_none() && self.is_container(v, bb) => Visit::Prune,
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
    /// and nothing else. A generator expression on the way may have been closed before its end.
    fn takes_all(&self, pass: &Consumption, root: VarId, bb: BlockId) -> bool {
        let below: FxHashSet<VarId> = self.flow.expand(&[root]).into_iter().collect();
        let mut around = (pass.roots.iter()).filter(|r| !below.contains(r));
        let alone = |kind| self.taken(kind, bb).is_some_and(|items| items.len() == 1);
        let end = &self.ix.f.block(pass.block).insts[pass.index].kind;
        // A loop, an unpacking, or a comprehension: no call, or one without a callee.
        let by_itself =
            CallInst::of(end).is_none_or(|call| call.callee_var.is_none() && call.recv.is_none());
        (by_itself || alone(end)) && around.all(|r| self.made(*r).is_some_and(alone))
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
        // The second argument of `enumerate` is where it starts to count.
        let start = usize::from(symbol == "builtins.enumerate" && items.len() == 2);
        let items = &items[..items.len() - start];
        (listed && function.iter().all(|f| self.ends_no_pass(*f, items, bb))).then_some(items)
    }

    /// Whether calling `function` per item of `items` raises no `StopIteration`, which would end
    /// the pass: it is one of [`PER_ITEM`] or `None` (`filter`), and the items are builtin values.
    fn ends_no_pass(&self, function: VarId, items: &[VarId], bb: BlockId) -> bool {
        let listed = match self.ix.source(function).map(|i| &i.kind) {
            Some(InstKind::Const { literal, .. }) => *literal == ConstLiteral::None,
            _ => matches!(self.types.get(&function), Some(Val::Ref(symbol))
                if symbol.strip_prefix("builtins.").is_some_and(|f| PER_ITEM.contains(&f))),
        };
        let plain = |val| items_run_no_project_code(self.cx.decls, self.cx.kb, val, &["__str__"]);
        listed && items.iter().all(|v| plain(self.container(*v, bb)))
    }
}
