//! A helper that resets an attribute or a global (`self._drop()`, `close(pool)`) in a loop
//! undoes the lazy initialization of every other call in that loop that keeps it on the same
//! object: the next iteration's lookup makes it again. The callee's drops name its parameters
//! and the caller's summary names only the caller's own, so only the caller's IR tells which of
//! its objects the two calls share.

use crate::mut_rules::{CallInst, bind_arguments};
use crate::{CheckContext, FnSites};
use heki_effect::guards::loop_bit;
use heki_effect::{BoundCallee, CallSite, DroppedSlot, KeptSlot, ProjectDecls, Runner, SiteRole};
use heki_ir::walk::{Budget, Def, FnShape};
use heki_ir::{BlockId, InstKind, NaturalLoop, VarId};
use rustc_hash::FxHashSet;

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
    /// until that call returns ([`heki_effect::CallDrop::lasts`]).
    resets: FxHashSet<(BlockId, Slot<'i>)>,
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
            resets: FxHashSet::default(),
        };
        for bb in f.blocks.iter().filter(|bb| shape.loop_depth(bb.id) > 0) {
            for inst in &bb.insts {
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
                            out.record(bb.id, slot);
                        }
                    }
                }
            }
        }
        out
    }

    /// Notes that the loops around `block` that go round again after it ([`FnShape::repeats`])
    /// reset `slot`: a reset followed by `break`, `return`, or `raise` leaves nothing unset for
    /// the next iteration. A loop past the budget is not indexed: its resets mark nothing, and
    /// its lookups count as before.
    fn record(&mut self, block: BlockId, slot: Slot<'i>) {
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
        let repeats = |lp: &&&NaturalLoop| self.shape.repeats(lp, block);
        for lp in self.around[block.0 as usize].iter().filter(repeats) {
            // Each run of a constructor inside the loop makes an object of its own: whether a
            // lookup on it repeats is decided by its freshness.
            let made_inside = matches!(slot, Slot::Attr(root, _)
                if matches!(self.shape.def(root), Def::Inst(b, _) if self.shape.in_body(lp, b)));
            if !made_inside {
                self.resets.insert((lp.header, slot));
            }
        }
    }

    /// The loops around the lookup `site` (in block `block`, at the instruction `kind`) whose
    /// body resets what an effect of `bc` keeps in `kept`. Only a lookup keeping one slot counts:
    /// one under two lazy initializations runs again only when both are reset.
    pub(super) fn dropped(
        &self,
        block: BlockId,
        kind: &InstKind,
        site: &CallSite,
        bc: &BoundCallee,
        kept: &'i [KeptSlot],
    ) -> u64 {
        if self.resets.is_empty() || !direct(site) {
            return 0;
        }
        let slot = match kept {
            [
                KeptSlot::Attr {
                    param: Some(p),
                    attr,
                    direct: true,
                    ..
                },
            ] => match self.root(kind, site, bc, usize::from(*p)) {
                Some(root) => Slot::Attr(root, attr),
                None => return 0,
            },
            [
                KeptSlot::Global {
                    name,
                    container: false,
                },
            ] => Slot::Global(name),
            _ => return 0,
        };
        (self.around[block.0 as usize].iter())
            .filter(|lp| self.resets.contains(&(lp.header, slot)))
            .fold(0, |mask, lp| mask | loop_bit(lp))
    }

    /// The object the call passes for the callee's parameter `param`, through copies: a
    /// parameter of the function, or an object it constructs. Any other value may be another
    /// object at each call. Past the budget there is no object: the call marks no loop.
    fn root(
        &self,
        kind: &InstKind,
        site: &CallSite,
        bc: &BoundCallee,
        param: usize,
    ) -> Option<VarId> {
        let decl = self.decls.function_decl(&bc.callee)?;
        let value = if let InstKind::AttrLoad { obj, .. } = kind {
            // A property read runs the getter on its object.
            (param == 0).then_some(*obj)?
        } else {
            let call = CallInst::of(kind)?;
            // Past an argument unpacked with `*`, heki cannot tell which parameter one binds.
            let starred = (kind.dst()).is_some_and(|d| self.shape.first_starred(d).is_some());
            let args = if starred { &[][..] } else { call.args };
            self.budget
                .take(1 + args.len() + call.kwargs.len())
                .then_some(())?;
            let recv = call.recv.map(|(v, _)| v);
            (bind_arguments(decl, site.binds_recv, recv, args, call.kwargs).into_iter())
                .find(|(i, _)| *i == param)?
                .1
        };
        let root = self.shape.copy_root(value);
        if self.shape.def(root) == Def::Param {
            return Some(root);
        }
        let made = self.shape.inst(root)?;
        let constructs = |s: &&CallSite| s.constructs.is_some();
        (matches!(made.kind, InstKind::Call { .. })
            && self.sites.at(made.span).iter().any(constructs))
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
