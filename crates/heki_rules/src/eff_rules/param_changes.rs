//! What the functions a search reaches change of what their callers hand them: the parameters of
//! the scope function (`mutates-params`) and the state outside it (`global-state`), by one flow
//! along the followed calls.

use super::{Boundary, EntryWrites, Reach, RootCode, body_locals, chain_to, initializes_own_self};
use crate::CheckContext;
use crate::mut_rules::{self, SiteId};
use heki_ast::Span;
use heki_effect::{AccessKind, BoundCallee, CallHop, Facts, FuncKey, Origins, SharedState};
use heki_ir::walk::{self, Budget, JoinMap, Or, Sparse, Visit, fixpoint, reach_breadth_first};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::iter::once;

/// A change that the body of a function makes of what one of its parameters holds.
pub(super) struct ParamChange {
    pub param: u8,
    pub places: Vec<Span>,
    /// It may change an object below the parameter's own top level, which a shallow copy shares.
    pub below: bool,
}

impl ParamChange {
    /// The changes made at `at` of the objects `of`.
    pub(super) fn made_at(at: Span, of: Origins) -> impl Iterator<Item = Self> {
        (0..64u8)
            .filter(move |p| (of.params | of.elements) & (1 << p) != 0)
            .map(move |param| Self {
                param,
                places: vec![at],
                below: of.elements & (1 << param) != 0,
            })
    }
}

/// The changes the body of `func` makes of its parameters, when a node of `facts` runs it.
pub(super) fn param_changes(
    cx: &CheckContext<'_>,
    func: &FuncKey,
    facts: Facts,
) -> Vec<ParamChange> {
    let Some(local) = body_locals(cx, func, facts) else {
        return Vec::new();
    };
    let mut out: Vec<ParamChange> = (0..64u8)
        .filter(|k| local.mutates_params & (1u64 << k) != 0)
        .map(|param| ParamChange {
            param,
            places: (local.param_change_sites.get(&param).into_iter().flatten())
                .copied()
                .collect(),
            below: (local.changed_param_attrs.get(&param)).is_some_and(|a| !a.is_empty()),
        })
        .collect();
    for (state, at) in (local.outer_state().into_iter()).flat_map(|o| &o.changed) {
        let of = cx.index.whose(func, state, false);
        out.extend(ParamChange::made_at(*at, of));
    }
    out
}

impl Boundary {
    /// Whether the change `func` makes at `at` is one a function outside the project makes of its
    /// argument (`random.shuffle(xs)`) that `allow-calls` names, marking the entry.
    pub(super) fn allows_change(&self, cx: &CheckContext<'_>, func: &FuncKey, at: Span) -> bool {
        let made = cx.external_accesses(func).find(|(_, a)| {
            a.kind == AccessKind::Call && a.span == at && self.allows_symbol(cx, &a.name)
        });
        made.inspect(|(_, a)| self.mark_named(cx, &a.name, &a.name))
            .is_some()
    }

    /// Whether the change a helper makes of its parameter, one of `class` for an attribute,
    /// counts as a write of its caller: neither judged as a write of its own (`entries`) nor
    /// made in calls `allow-calls` names alone ([`Self::allows_change`]).
    pub(super) fn counts_change(
        &self,
        cx: &CheckContext<'_>,
        (func, param, change): (&FuncKey, usize, mut_rules::ParamChange<'_>),
        class: &str,
        entries: &EntryWrites,
    ) -> bool {
        if let mut_rules::ParamChange::Attr(attr) = change
            && !entries.is_empty()
            && entries.get(&(func.clone(), param, class.to_owned(), attr.to_owned())) == Some(&true)
        {
            return false;
        }
        let places = (cx.index.local_summary(func).zip(u8::try_from(param).ok()))
            .and_then(|(s, p)| s.param_change_sites.get(&p));
        !places.is_some_and(|places| places.iter().all(|at| self.allows_change(cx, func, *at)))
    }
}

/// What a call hands a parameter of its callee.
#[derive(Clone)]
pub(super) struct Handed {
    param: u8,
    /// The caller's parameters whose objects it is.
    of: Origins,
    /// The bits of the shared state it is.
    shared: u64,
    /// It is a new object holding those.
    below: bool,
}

/// What a `call` of `caller` hands its callee ([`heki_effect::ProjectIndex::handed_to`]), with the
/// bits `shared` gives each shared state.
pub(super) fn handed_state(
    cx: &CheckContext<'_>,
    caller: &FuncKey,
    call: (Span, &BoundCallee),
    shared: &mut dyn FnMut(&FuncKey, &SharedState) -> u64,
) -> Vec<Handed> {
    (cx.index.handed_to(caller, call).into_iter())
        .map(|(param, state, below)| Handed {
            param,
            of: cx.index.whose(caller, &state, false),
            shared: shared(caller, &state),
            below,
        })
        .filter(|h| h.shared != 0 || h.of.params | h.of.elements != 0)
        .collect()
}

/// What the parameters of a node's function hold of the parameters of the search's start, by
/// parameter: the start parameters it holds or holds an object of (any change counts), and those
/// it holds a shallow copy of (only a change below the copy's top level counts), as bits.
pub(super) type ParamHolds = JoinMap<usize, (Or, Or)>;

/// What the followed calls hand on ([`Reach::param_holds`]).
pub(super) struct Holds {
    /// By node, what the parameters of its function hold.
    found: Vec<Option<ParamHolds>>,
    /// By node, the followed calls into it, by place in [`Reach::edges`], each with what it hands.
    into: Vec<Vec<(usize, Vec<Handed>)>>,
    /// How many parameters of the start are followed.
    params: usize,
}

impl Holds {
    /// What parameter `p` of node `i`'s function holds ([`ParamHolds`]).
    pub(super) fn of(&self, i: usize, p: u8) -> (u64, u64) {
        let held = self.found.get(i).and_then(Option::as_ref);
        let bits = held.and_then(|h| h.get(&usize::from(p)));
        bits.map_or((0, 0), |(full, below)| (full.0, below.0))
    }
}

/// An object a call hands on, by the node of the calling function: what one of its parameters
/// holds (`Some`, with whether it is a shallow copy), or state its body names.
type Carried = (usize, Option<(u8, bool)>);

/// What [`Reach::changed_params`] found: the changed parameters of the start as bits, the sites of
/// the changes, and by parameter the first of them.
#[derive(Default)]
pub(super) struct ParamsChanged {
    pub bits: u64,
    pub sites: BTreeSet<SiteId>,
    pub first: BTreeMap<u8, (Carried, Span)>,
}

/// Join into `held` what a call that hands on `handed` hands each parameter of the callee, when
/// what the caller's parameter `p` holds is `of(p)` ([`ParamHolds`]).
pub(super) fn hand_params(handed: &[Handed], of: impl Fn(u8) -> (u64, u64), held: &mut ParamHolds) {
    for h in handed {
        let mut bits = (h.shared, 0);
        for p in (0..64u8).filter(|p| (h.of.params | h.of.elements) & (1 << p) != 0) {
            let (full, below) = of(p);
            bits.0 |= full;
            if h.of.elements & (1 << p) != 0 {
                bits.0 |= below;
            } else {
                bits.1 |= below;
            }
        }
        if h.below {
            bits = (0, bits.0 | bits.1);
        }
        if bits != (0, 0) {
            held.insert(usize::from(h.param), (Or(bits.0), Or(bits.1)));
        }
    }
}

impl Reach<'_> {
    /// Parameters of the scope function that a reached function mutates
    /// ([`Self::param_holds`]), and the distinct sites of those changes (each in the body making
    /// it).
    pub(super) fn mutated_params(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        params: usize,
    ) -> (Holds, ParamsChanged) {
        let holds = self.param_holds(cx, params, false, &mut |_, _| 0);
        let changed = self.changed_params(cx, b, &holds);
        (holds, changed)
    }

    /// The calls that hand on the object `bit` stands for ([`Self::param_holds`]), a parameter of
    /// the start or state a function on the way names, until it is `held`: from the start, the
    /// fewest past the function that hands it on first.
    pub(super) fn carrying(&self, holds: &Holds, held: Carried, bit: u64) -> Vec<CallHop> {
        let mut next: FxHashMap<Carried, (Carried, usize)> = FxHashMap::default();
        let givers = |to: Carried, out: &mut Vec<Carried>| {
            let (node, held) = to;
            let (param, copied) = held.expect("the walk stops where nothing hands it on");
            for (e, handed) in &holds.into[node] {
                let from = self.edges[*e].from;
                let gives = |giver: &Option<(u8, bool)>| {
                    let of = |p| match (holds.of(from, p), giver) {
                        ((full, _), Some((q, false))) if p == *q => (full & bit, 0),
                        ((_, below), Some((q, true))) if p == *q => (0, below & bit),
                        _ => (0, 0),
                    };
                    let mut held = ParamHolds::new();
                    hand_params(handed, of, &mut held);
                    (held.get(&usize::from(param))).is_some_and(|(full, below)| {
                        bit & if copied { below.0 } else { full.0 } != 0
                    })
                };
                let params = (0..64).flat_map(|p| [Some((p, false)), Some((p, true))]);
                for giver in once(None).chain(params).filter(gives) {
                    next.entry((from, giver)).or_insert((to, *e));
                    out.push((from, giver));
                }
            }
        };
        let first = |at: Carried| match at {
            (_, None) => Visit::Stop(at),
            (0, Some((p, _))) if usize::from(p) < holds.params && bit == 1 << p => Visit::Stop(at),
            _ => Visit::Expand,
        };
        // Unmetered: each parameter of a node is visited at most twice, once per report.
        let budget = Budget::unmetered("eff_rules::Reach::carrying");
        let found = reach_breadth_first(&budget, [held], givers, first).open_means(None);
        let mut at = found.unwrap_or(held);
        let mut chain = match at {
            (from, None) => chain_to(&self.nodes, from),
            _ => Vec::new(),
        };
        while at != held {
            let (to, e) = next[&at];
            chain.extend(self.edges[e].hops(&self.nodes));
            at = to;
        }
        chain
    }

    /// By node, what the parameters of its function hold of the first `params` parameters of
    /// the start, through followed edges only (a forward flow of "callee parameter k is start
    /// parameter p, or an object it holds" bits, and of "callee parameter k is a shallow copy of
    /// start parameter p" bits, whose changes count only below the copy's top level). Each of
    /// those parameters of the start holds itself, or, with `copies`, a shallow copy of itself.
    /// A parameter also holds the bits `shared` gives the shared state a call hands it
    /// ([`SharedState`], with the calling function).
    pub(super) fn param_holds(
        &self,
        cx: &CheckContext<'_>,
        params: usize,
        copies: bool,
        shared: &mut dyn FnMut(&FuncKey, &SharedState) -> u64,
    ) -> Holds {
        let mut into: Vec<Vec<(usize, Vec<Handed>)>> = vec![Vec::new(); self.nodes.len()];
        let mut out_of: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        // A process changes copies of what it is handed.
        let edges = self.edges.iter().enumerate();
        for (i, e) in edges.filter(|(_, e)| !self.place[e.to].changes_copies()) {
            let caller = &self.nodes[e.from].0;
            let handed = handed_state(cx, caller, (e.call.site().span, e.bc()), shared);
            into[e.to].push((i, handed));
            out_of[e.from].push(e.to);
        }
        let handed = into.iter().flatten().flat_map(|(_, handed)| handed);
        if params == 0 && handed.map(|h| h.shared).all(|bits| bits == 0) {
            let found = Vec::new();
            return Holds {
                found,
                into,
                params,
            };
        }
        let readers = |i: usize, out: &mut Vec<usize>| out.extend(&out_of[i]);
        let transfer = |node: usize, known: &walk::Facts<ParamHolds>| -> Option<ParamHolds> {
            let mut held = ParamHolds::new();
            if node == 0 {
                for p in 0..params.min(64) {
                    let bit = 1u64 << p;
                    let bits = if copies { (0, bit) } else { (bit, 0) };
                    held.insert(p, (Or(bits.0), Or(bits.1)));
                }
            }
            for (e, handed) in &into[node] {
                let e = &self.edges[*e];
                let of = |p: u8| {
                    let bits = known.get(e.from).and_then(|h| h.get(&usize::from(p)));
                    bits.map_or((0, 0), |(full, below)| (full.0, below.0))
                };
                hand_params(handed, of, &mut held);
            }
            // No bits are no fact: a node holding none gains nothing and requeues no callee.
            (!held.is_empty()).then_some(held)
        };
        // A node is visited once, then again only after a node calling it gains a bit of one of
        // its parameters' two masks: at most the bits of every node's parameters.
        let parameters: usize = (0..self.nodes.len())
            .map(|j| {
                let handed = into[j].iter().flat_map(|(_, handed)| handed);
                let called = handed.map(|h| usize::from(h.param) + 1).max();
                called.unwrap_or(0).max(if j == 0 { params } else { 0 })
            })
            .sum();
        let spec = Sparse {
            nodes: self.nodes.len(),
            readers: &readers,
            max_visits: u32::try_from(1 + 2 * 64 * parameters).unwrap_or(u32::MAX),
        };
        let budget = Budget::unmetered("eff_rules::Reach::mutated_params");
        // Never open: the budget is unmetered and the visits stay within the limit above. Open,
        // no change of a parameter would be known, and none reported.
        let found = fixpoint(&budget, spec, transfer).map(walk::Facts::into_vec);
        let found = found.open_means(Vec::new());
        Holds {
            found,
            into,
            params,
        }
    }

    /// The parameters of the start that a reached function mutates, by what each node's
    /// parameters hold of them ([`Self::param_holds`]), and the distinct sites of those changes
    /// (each in the body making it). With `fresh-objects = "allow"`, the changes an initializer
    /// makes of its own `self` construct it, as a forbidden write of them would.
    pub(super) fn changed_params(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        holds: &Holds,
    ) -> ParamsChanged {
        let start = &self.nodes[0].0;
        let constructs = b.allow_fresh
            && (cx.index.summary(start)).is_some_and(|s| initializes_own_self(start, s, 1));
        let counted = if constructs { !1 } else { u64::MAX };
        let mut out = ParamsChanged::default();
        for (i, (func, facts, _)) in self.nodes.iter().enumerate() {
            let own = param_changes(cx, func, *facts);
            // The search adds them node by node.
            let from = self.nested.partition_point(|(node, _)| *node < i);
            let nested = self.nested[from..]
                .iter()
                .take_while(|(node, _)| *node == i);
            for change in own.iter().chain(nested.map(|(_, change)| change)) {
                let places = change.places.iter().copied();
                let places: Vec<Span> = places.filter(|&at| !self.outside_root(i, at)).collect();
                // The lambdas sharing the start's key, and so its summary, change their own.
                if places.is_empty() && i == 0 && !matches!(self.root, RootCode::Whole) {
                    continue;
                }
                let (full, copied) = holds.of(i, change.param);
                let below = if change.below { copied } else { 0 };
                let scope_params = (full | below) & counted;
                if scope_params == 0 {
                    continue;
                }
                let allowed = |at: &Span| b.allows_change(cx, func, *at);
                if !places.is_empty() && places.iter().all(allowed) {
                    continue;
                }
                out.bits |= scope_params;
                (out.sites).extend(places.iter().map(|span| (func.fqn(), *span)));
                for p in (0..64u8).filter(|p| scope_params & 1 << p != 0) {
                    let held = (i, Some((change.param, full & 1 << p == 0)));
                    let at = places.first().map(|at| (held, *at));
                    at.into_iter().for_each(|at| {
                        out.first.entry(p).or_insert(at);
                    });
                }
            }
        }
        out
    }
}
