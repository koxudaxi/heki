//! A helper that resets an attribute or a global (`self._drop()`, `close(pool)`) in a loop
//! undoes the lazy initialization of every other call in that loop that keeps it on the same
//! object, and the caller's own lazy initialization of it in the loop: the next iteration's
//! lookup makes it again. The callee's drops name its parameters and the caller's summary names
//! only the caller's own, so only the caller's IR tells which of its objects the two calls
//! share.

use crate::mut_rules::{CallInst, bind_arguments};
use crate::{CheckContext, FnSites};
use heki_effect::guards::loop_bit;
use heki_effect::{
    BoundCallee, CallSite, DroppedSlot, InputGuard, KeptSlot, ProjectDecls, Runner, SiteRole,
};
use heki_ir::walk::{Budget, Def, FnShape};
use heki_ir::{BlockId, InstKind, NaturalLoop, VarId};
use rustc_hash::FxHashMap;

/// What a reset leaves unset: an attribute of a parameter of the function or of an object it
/// constructs, or a module global by its fully qualified name.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot<'i> {
    Attr(VarId, &'i str),
    Global(&'i str),
}

pub(super) struct LoopResets<'s, 'i> {
    shape: &'s FnShape<'i>,
    sites: FnSites<'s, 'i>,
    decls: &'i ProjectDecls,
    budget: Budget,
    /// The loops around each block, as many as the budget allowed.
    around: Vec<Vec<&'i NaturalLoop>>,
    /// The slots each loop (by header) resets through a call in its body, the reset lasting
    /// until that call returns ([`heki_effect::CallDrop::lasts`]), and whether it deletes the
    /// attribute ([`heki_effect::CallDrop::deletes`]), with the guards of the calls making it
    /// ([`CallSite::guards`]), each set once. One call whose guards test no parameter stands
    /// for all.
    resets: FxHashMap<(BlockId, Slot<'i>, bool), Vec<&'i [InputGuard]>>,
}

impl<'s, 'i> LoopResets<'s, 'i> {
    pub(super) fn new(
        cx: &'i CheckContext<'_>,
        shape: &'s FnShape<'i>,
        sites: FnSites<'s, 'i>,
    ) -> Self {
        let f = shape.f;
        let mut out = Self {
            shape,
            sites,
            decls: cx.decls,
            budget: Budget::of_function("eff_rules::loop_resets", f),
            around: Vec::new(),
            resets: FxHashMap::default(),
        };
        for bb in f.blocks.iter().filter(|bb| shape.loop_depth(bb.id) > 0) {
            for (i, inst) in bb.insts.iter().enumerate() {
                for site in sites.at(inst.span).iter().filter(|s| direct(s)) {
                    for bc in site.project_callees() {
                        let Some(facts) = (cx.index.summary(&bc.callee))
                            .and_then(|s| cx.index.changes_in_body(site, s))
                        else {
                            continue;
                        };
                        // Only a reset of a global or of an attribute lasts.
                        for drop in facts.drops().iter().filter(|d| d.lasts_at(site, bc)) {
                            let p = drop.params.trailing_zeros() as usize;
                            let slot = if let DroppedSlot::Global(name) = &drop.slot {
                                Slot::Global(name)
                            } else if let DroppedSlot::Attr(attr) = &drop.slot
                                && let Some(root) = out.root(&inst.kind, site, bc, p)
                            {
                                Slot::Attr(root, attr)
                            } else {
                                continue;
                            };
                            out.record((bb.id, i), slot, drop.deletes, &site.guards);
                        }
                    }
                }
            }
        }
        out
    }

    /// Notes that the loops around instruction `i` of `block` that go round again after it
    /// ([`FnShape::repeats_after`]) reset `slot`, deleting it when `deletes`, by a call under
    /// `guards`: a reset followed by `break`, `return`, or `raise` leaves nothing unset for the
    /// next iteration, and one in a loop heki could not walk may. A loop past the budget is not
    /// indexed: its resets mark nothing, and its lookups count as before.
    fn record(
        &mut self,
        (block, i): (BlockId, usize),
        slot: Slot<'i>,
        deletes: bool,
        guards: &'i [InputGuard],
    ) {
        if self.around.is_empty() {
            let f = self.shape.f;
            self.around.resize_with(f.blocks.len(), Vec::new);
            for lp in
                (f.loops.iter()).filter(|lp| lp.depth <= 64 && self.budget.take(lp.body.len()))
            {
                for b in &lp.body {
                    self.around[b.0 as usize].push(lp);
                }
            }
        }
        let repeats = |lp: &&&NaturalLoop| self.shape.repeats_after(lp, block, i).open_means(true);
        let unguarded = |g: &[InputGuard]| g.iter().all(|g| g.subject.attr.is_some());
        for lp in self.around[block.0 as usize].iter().filter(repeats) {
            // Each run of a constructor inside the loop makes an object of its own: whether a
            // lookup on it repeats is decided by its freshness.
            let made_inside = matches!(slot, Slot::Attr(root, _)
                if matches!(self.shape.def(root), Def::Inst(b, _) if self.shape.in_body(lp, b)));
            if made_inside {
                continue;
            }
            let calls = self.resets.entry((lp.header, slot, deletes)).or_default();
            if !calls.iter().any(|g| unguarded(g) || *g == guards) {
                calls.push(guards);
            }
        }
    }

    /// The loops around the call `site` (in block `block`, at the instruction `kind`) whose body
    /// resets what a lazy initialization keeps in `kept`: an effect's of the callee `bc`, in its
    /// terms, or with no callee the caller's own around the call, in the caller's terms. Only a
    /// lookup keeping one slot counts: one under two lazy initializations runs again only when
    /// both are reset.
    pub(super) fn dropped(
        &self,
        block: BlockId,
        kind: &InstKind,
        site: &CallSite,
        bc: Option<&BoundCallee>,
        kept: &'i [KeptSlot],
    ) -> u64 {
        if self.resets.is_empty() || bc.is_some() && !direct(site) {
            return 0;
        }
        let (slot, presence) = match kept {
            [
                KeptSlot::Attr {
                    param: Some(p),
                    attr,
                    direct: true,
                    presence,
                    ..
                },
            ] => {
                let p = usize::from(*p);
                let root = match bc {
                    Some(bc) => self.root(kind, site, bc, p),
                    None => self.shape.f.params.get(p).map(|param| param.var),
                };
                match root {
                    Some(root) => (Slot::Attr(root, attr), *presence),
                    None => return 0,
                }
            }
            [
                KeptSlot::Global {
                    name,
                    container: false,
                },
            ] => (Slot::Global(name), false),
            _ => return 0,
        };
        // A `None` stored in an attribute kept by its presence leaves it there. A reset on the
        // other arm of a test of a parameter than the lookup never runs in the same iteration.
        let reaches = |key| {
            (self.resets.get(&key).into_iter().flatten())
                .any(|g| !InputGuard::exclusive(g, &site.guards))
        };
        let resets = |lp: &NaturalLoop| {
            reaches((lp.header, slot, true)) || !presence && reaches((lp.header, slot, false))
        };
        // The caller's own call, where every way on leaves the loop, runs once in it whatever
        // the loop resets (`CallSite::once_loops`). A loop heki could not walk may go round
        // after it.
        let goes_round =
            |lp: &NaturalLoop| bc.is_some() || self.shape.repeats(lp, block).open_means(true);
        (self.around[block.0 as usize].iter())
            .filter(|&&lp| resets(lp) && goes_round(lp))
            .fold(0, |mask, lp| mask | loop_bit(lp))
    }

    /// The object the call passes for the callee's parameter `param`: a parameter of the
    /// function, or an object it constructs. Any other value may be another object at each call.
    /// Past the budget there is no object: the call marks no loop.
    fn root(
        &self,
        kind: &InstKind,
        site: &CallSite,
        bc: &BoundCallee,
        param: usize,
    ) -> Option<VarId> {
        let decl = self.decls.function_decl(&bc.callee)?;
        // A decorator may hand the definition other arguments than the call's
        // (`fn(current_pool(), *args, **kwargs)`): only the receiver binds its parameter.
        let as_written = self.decls.binds_call_arguments(decl);
        if !as_written && !(param == 0 && site.binds_recv) {
            return None;
        }
        // The call graph binds the parameters as the call runs them, also through a bound method
        // or a `functools.partial` object (`drop = pool.reset; drop()`, `partial(close, pool)()`).
        let origin = bc.params.get(param)?;
        if let Some((p, None)) = &origin.param {
            return self.shape.f.params.get(usize::from(*p)).map(|p| p.var);
        }
        if !origin.fresh {
            return None;
        }
        // An object the function constructs is found through the call's own operands.
        let value = if let InstKind::AttrLoad { obj, .. } = kind {
            // A property read runs the getter on its object: `bc.params` holds only the
            // receiver, so `param` is 0 here.
            *obj
        } else {
            let call = CallInst::of(kind)?;
            // Past an argument unpacked with `*`, heki cannot tell which parameter one binds.
            let starred = (kind.dst()).is_some_and(|d| self.shape.first_starred(d).is_some());
            let shown = if starred || !as_written {
                0
            } else {
                call.args.len()
            };
            let args = &call.args[..shown];
            let kwargs = if as_written { call.kwargs } else { &[][..] };
            self.budget
                .take(1 + args.len() + kwargs.len())
                .then_some(())?;
            let recv = call.recv.map(|(v, _)| v);
            (bind_arguments(decl, site.binds_recv, recv, (0, args), kwargs).into_iter())
                .find(|(i, _)| *i == param)?
                .1
        };
        // A constructor runs as a call of the class (`Pool()`) or of a module's attribute
        // (`pools.Pool()`, a method call in the IR).
        let root = self.shape.copy_root(value);
        let made = self.shape.inst(root)?;
        let constructs = |s: &&CallSite| s.constructs.is_some();
        (CallInst::of(&made.kind).is_some() && self.sites.at(made.span).iter().any(constructs))
            .then_some(root)
    }
}

/// A call the caller makes itself, at its position: not one a helper or a pool runs, nor a
/// construction (whose `__init__` gets a new object).
fn direct(site: &CallSite) -> bool {
    site.role == SiteRole::Call
        && site.runner == Runner::Caller
        && site.handed_callable.is_none()
        && site.constructs.is_none()
        && site.per_item.is_none()
}
