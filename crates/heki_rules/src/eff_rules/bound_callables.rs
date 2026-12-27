//! The parameters of the functions a search reaches that hold known functions, or a module or a
//! tuple whose called members and items are known, on every followed call.

use super::Reach;
use crate::CheckContext;
use heki_effect::ArgOrigin;
use heki_ir::walk::{self, Answer, Budget};
use rustc_hash::FxHashMap;

/// By node of a [`Reach`], the parameters of its function (bit `k`) that every followed call into
/// it binds to a value whose calls the search judges, `None` included: calling it, or a member of
/// it, raises before any function runs.
pub(super) struct BoundCallables {
    /// Functions, all known, whose sites the reach follows (`ArgOrigin::handed`).
    pub(super) functions: Vec<u64>,
    /// A module or a tuple whose functions the callee calls are known
    /// (`ArgOrigin::members_handed`).
    pub(super) modules: Vec<u64>,
}

/// By edge, the parameters of the callee that hold a parameter of the caller as itself (a cell of
/// one, for a nested function): `(k, q)` for the callee's `k` and the caller's `q`.
type HandedOn = Vec<Vec<(u8, u8)>>;

/// A parameter of the function of a node.
type Param = (usize, u8);

impl Reach<'_> {
    /// What every followed call binds the parameters of each node to. A parameter handed on is
    /// bound like the caller's, where what the callee calls of a module or a tuple is judged
    /// ([`Self::unjudged_parts`]).
    pub(super) fn bound_callables(&self, cx: &CheckContext<'_>) -> BoundCallables {
        let handed_on = self.handed_on(cx);
        let unjudged = self.unjudged_parts(cx, &handed_on);
        let bound = |known: fn(&ArgOrigin) -> bool| {
            let mut bound = self.bound_where(&handed_on, |arg| known(arg) || arg.is_none());
            (bound.iter_mut().zip(&unjudged)).for_each(|(bound, open)| *bound &= !open);
            bound
        };
        BoundCallables {
            functions: bound(|arg| arg.handed),
            modules: bound(|arg| arg.members_handed),
        }
    }

    /// By node: the parameters of which its function calls something that a call handing the
    /// module or the tuple over makes no site for. Such a call makes one for what its own callee
    /// lists (`ProjectDecls::called_parts`), whatever the callee hands the parameter on to. Past
    /// the budget each parameter handed on is one.
    fn unjudged_parts(&self, cx: &CheckContext<'_>, handed_on: &[Vec<(u8, u8)>]) -> Vec<u64> {
        let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut starts: Vec<(Param, Param)> = Vec::new();
        for (e, edge) in self.edges.iter().enumerate() {
            out_edges[edge.from].push(e);
            let bound = (0..64u8).zip(&edge.bc().params);
            starts.extend(
                bound
                    .filter(|(_, arg)| arg.handed || arg.members_handed)
                    .map(|(k, _)| ((edge.to, k), (edge.to, k))),
            );
        }
        let next = |(start, (i, q)): (Param, Param), out: &mut Vec<(Param, Param)>| {
            for &e in &out_edges[i] {
                let holding = handed_on[e].iter().filter(|(_, on)| *on == q);
                out.extend(holding.map(|(k, _)| (start, (self.edges[e].to, *k))));
            }
        };
        let units = self.nodes.len() + self.edges.len();
        let budget = Budget::of_graph("eff_rules::Reach::unjudged_parts", units);
        let mut reached = Vec::new();
        let walked = walk::reach(&budget, starts, next, |on| {
            reached.push(on);
            walk::Visit::<()>::Expand
        });
        let mut open = vec![0; self.nodes.len()];
        if matches!(walked, Answer::Open) {
            for (edge, handed) in self.edges.iter().zip(handed_on) {
                (handed.iter()).for_each(|(k, _)| open[edge.to] |= 1u64 << k);
            }
            return open;
        }
        let mut parts = FxHashMap::default();
        for at in reached.iter().flat_map(|(start, at)| [start, at]) {
            (parts.entry(*at)).or_insert_with(|| cx.decls.called_parts(&self.nodes[at.0].0, at.1));
        }
        for (start, at) in reached {
            if !parts[&start].is_superset(&parts[&at]) {
                open[at.0] |= 1u64 << at.1;
            }
        }
        open
    }

    fn handed_on(&self, cx: &CheckContext<'_>) -> HandedOn {
        (self.edges.iter())
            .map(|e| {
                let decl = cx.decls.function_decl(&e.bc().callee);
                let captured = decl.and_then(|d| d.captured_params.as_deref());
                let first = captured.map_or(u8::MAX, |c| c.first);
                (0..64u8)
                    .zip(&e.bc().params)
                    .filter_map(|(k, arg)| match arg.param {
                        Some((q, None)) => Some((k, q)),
                        None if k >= first && arg.may_params.count_ones() == 1 => {
                            Some((k, u8::try_from(arg.may_params.trailing_zeros()).ok()?))
                        }
                        _ => None,
                    })
                    .filter(|(_, q)| *q < 64)
                    .collect()
            })
            .collect()
    }

    /// By node: the parameters every followed call into it binds to a value that is `known`, or to
    /// a parameter of the caller that is bound so itself, as `handed_on` tells. The complement of
    /// what reaches the node unbound: every parameter of the scope function (its callers are
    /// outside the reach), and what a call binds to anything else, handed on down the calls passing
    /// the caller's parameter; one visit per node and parameter.
    fn bound_where(
        &self,
        handed_on: &[Vec<(u8, u8)>],
        known: impl Fn(&ArgOrigin) -> bool,
    ) -> Vec<u64> {
        let known: Vec<u64> = (self.edges.iter())
            .map(|e| {
                (0..64u8)
                    .zip(&e.bc().params)
                    .filter(|(_, arg)| known(arg))
                    .fold(0, |mask, (k, _)| mask | 1u64 << k)
            })
            .collect();
        let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut unbound: Vec<(usize, u8)> = (0..64).map(|k| (0, k)).collect();
        for (e, edge) in self.edges.iter().enumerate() {
            out_edges[edge.from].push(e);
            let told = (handed_on[e].iter()).fold(known[e], |mask, (k, _)| mask | 1u64 << k);
            unbound.extend(
                (0..64u8)
                    .filter(|k| told & (1u64 << k) == 0)
                    .map(|k| (edge.to, k)),
            );
        }
        let next = |(i, q): (usize, u8), out: &mut Vec<(usize, u8)>| {
            for &e in &out_edges[i] {
                let open =
                    (handed_on[e].iter()).filter(|(k, on)| *on == q && known[e] & (1u64 << k) == 0);
                out.extend(open.map(|(k, _)| (self.edges[e].to, *k)));
            }
        };
        let mut bound = vec![u64::MAX; self.nodes.len()];
        // The budget is unmetered: one visit per node and parameter.
        let budget = Budget::unmetered("eff_rules::Reach::bound_where");
        let _ = walk::reach(&budget, unbound, next, |(i, k)| {
            bound[i] &= !(1u64 << k);
            walk::Visit::<()>::Expand
        })
        .open_means(None);
        bound
    }
}
