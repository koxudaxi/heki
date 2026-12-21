//! Shared allowance-marking walks for `import-boundaries` contracts with `reach`.
//!
//! Instead of running a full BFS per importer, importers are grouped by the set `P` of touched
//! partial strict parent-package holders (`parents(m) ∩ touched_partial_pkg_holders`). Within a
//! group `P`, self-holding never blocks reachability, so a single bounded multi-source BFS with
//! 3-state reachability (`Unvisited -> One(m) -> Many(m1, m2)`) traverses each node and edge at
//! most twice (`O(V + E)` per group), and [`PastCuts`] dead-sets are shared across the group
//! while preserving per-file `Judging::file(...)` cache attribution and `heki check == LSP`
//! parity.

use super::{Holders, ImportContracts, Imported, NamedStep, Run};
use crate::CheckContext;
use crate::allowance_uses::Judging;
use heki_effect::imports::{ImportGraph, ModuleRef, Target};
use heki_ir::walk::{Answer, Budget, Closure, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;

/// What judges the `allow-imports` entries naming the steps the walks of one contract stop,
/// past them: the contracts with their allowing keys empty, and the budget those judgments share,
/// apart from the walks' own. A walk enters no module holding its importer, so whether a module
/// leads to an import the contract breaks is kept once for the contract by the chains through no
/// module holding every importer (`reaches`, past which no walk finds one) and by the chains
/// through no module holding any (`avoiding`, along which every walk finds one).
pub(super) struct PastCuts<'p> {
    bare: &'p ImportContracts<'p>,
    budget: Budget,
    reaches: Closure<ModuleRef, bool>,
    avoiding: Closure<ModuleRef, bool>,
    /// By module past a step, the modules of the last chain found from it to a breach: it is
    /// one for every importer holding none of them, shared by reference across groups.
    chains: RefCell<FxHashMap<ModuleRef, Arc<FxHashSet<ModuleRef>>>>,
}

/// Three-state reachability in a shared multi-source BFS over one importer group `P`.
///
/// Absent from the map means unvisited. Every node enters the queue at most twice: once on
/// `Unvisited -> One(m)` and at most once more on `One(m) -> Many(m, other)`. The first
/// witness importer is preserved on transition so attribution stays stable across incremental
/// runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReachedBy {
    One(u32),
    Many(u32, u32),
}

impl ReachedBy {
    fn first(self) -> u32 {
        match self {
            Self::One(m) | Self::Many(m, _) => m,
        }
    }

    /// An importer in this group that reaches `node` strictly past its own start (`m != node`),
    /// if any.
    fn other_than(self, node: ModuleRef) -> Option<u32> {
        match self {
            Self::One(m) => (ModuleRef::Project(m) != node).then_some(m),
            Self::Many(m1, m2) => Some(if ModuleRef::Project(m1) == node {
                m2
            } else {
                m1
            }),
        }
    }
}

/// Mark the entries of the allowing keys of the `reach` contract `c` that the walks from its
/// importers use, in the order of the modules. Grouping and witness selection run over all
/// importers of `c` in the index (independent of which subset is in `checked`) so per-file
/// allowance attribution stays identical across cold and warm incremental rechecks.
pub(super) fn mark_walked_allowances(
    cx: &CheckContext<'_>,
    (contracts, probe_contracts, bare): (
        &ImportContracts<'_>,
        &ImportContracts<'_>,
        Option<&ImportContracts<'_>>,
    ),
    graph: &ImportGraph<'_>,
    c: usize,
    checked: &[u32],
) {
    let mut dropped = Vec::new();
    let run = Run {
        cx,
        contracts,
        graph,
        out: &mut dropped,
    };
    let importers: Vec<u32> = (0..graph.module_count())
        .filter(|&m| {
            contracts
                .judging(graph.name(ModuleRef::Project(m)))
                .contains(&c)
        })
        .collect();
    if importers.is_empty() {
        return;
    }

    let holders = run.holders(c);
    let contract = &contracts.contracts[c];
    let want_named = bare.is_some() && contract.marks.allowed.is_on();
    let budget = graph.budget("import_allowance_walks");

    let touched_partial = match touched_partial_pkg_holders(
        &run,
        probe_contracts,
        c,
        &importers,
        &holders,
        &budget,
    ) {
        Some(set) => set,
        None => {
            mark_all_under(contracts, graph, c, &importers);
            return;
        }
    };

    // Group importers by their blocked strict parent-package set `P`, keeping groups in order of
    // their first importer so `budget` and attribution are identical across cold and warm runs.
    let mut group_index: FxHashMap<Vec<ModuleRef>, usize> = FxHashMap::default();
    let mut groups: Vec<(Vec<ModuleRef>, Vec<u32>)> = Vec::new();
    for &m in &importers {
        let mut blocked: Vec<ModuleRef> = graph
            .parents(ModuleRef::Project(m))
            .into_iter()
            .filter(|h| touched_partial.contains(h))
            .collect();
        blocked.sort_unstable();
        blocked.dedup();
        if let Some(&idx) = group_index.get(&blocked) {
            groups[idx].1.push(m);
        } else {
            let idx = groups.len();
            group_index.insert(blocked.clone(), idx);
            groups.push((blocked, vec![m]));
        }
    }

    let past = bare
        .filter(|_| contract.marks.allowed.is_on())
        .map(|bare| PastCuts {
            bare,
            budget: graph.budget("import_named_cuts"),
            reaches: Closure::new(),
            avoiding: Closure::new(),
            chains: RefCell::default(),
        });

    for (g_idx, (blocked, group_importers)) in groups.iter().enumerate() {
        let Some(walk) = group_walk(
            &run,
            c,
            group_importers,
            &holders,
            blocked,
            want_named,
            &budget,
        ) else {
            for (_, remaining) in &groups[g_idx..] {
                mark_all_under(contracts, graph, c, remaining);
            }
            return;
        };

        if let Some(past) = past.as_ref() {
            mark_group_named(&run, c, &holders, blocked, group_importers, &walk, past);
        }

        let checked_in_group: Vec<u32> = group_importers
            .iter()
            .copied()
            .filter(|m| checked.binary_search(m).is_ok())
            .collect();
        if !checked_in_group.is_empty() {
            mark_group_findings(&run, c, &checked_in_group, &walk, group_importers.len());
        }
    }
}

/// Mark all allowances of contract `c` under each importer's file judgment when the shared walk
/// budget is exhausted.
fn mark_all_under(
    contracts: &ImportContracts<'_>,
    graph: &ImportGraph<'_>,
    c: usize,
    importers: &[u32],
) {
    let contract = &contracts.contracts[c];
    for &m in importers {
        let _judging = Judging::file(graph.path(m));
        contract.marks.allowed.set_all();
        contracts.mark_pairs(c);
    }
}

/// Strict parent packages of importers of contract `c` that do not hold every importer and are
/// actually entered by at least one edge from the importers (walked over `probe_contracts`,
/// which holds no live allowance marks). Returns `None` if `budget` is exhausted.
fn touched_partial_pkg_holders(
    run: &Run<'_, '_, '_>,
    probe_contracts: &ImportContracts<'_>,
    c: usize,
    all_importers: &[u32],
    holders: &Holders,
    budget: &Budget,
) -> Option<FxHashSet<ModuleRef>> {
    let graph = run.graph;
    let mut partial: FxHashSet<ModuleRef> = FxHashSet::default();
    for &m in all_importers {
        for h in graph.parents(ModuleRef::Project(m)) {
            if !holders.of_every(h) {
                partial.insert(h);
            }
        }
    }
    if partial.is_empty() {
        return Some(partial);
    }

    let mut dropped = Vec::new();
    let probe = Run {
        cx: run.cx,
        contracts: probe_contracts,
        graph,
        out: &mut dropped,
    };
    let mut touched: FxHashSet<ModuleRef> = FxHashSet::default();
    let mut steps = Vec::new();
    let walked = reach_breadth_first::<_, ()>(
        budget,
        all_importers.iter().map(|&m| ModuleRef::Project(m)),
        |k, next| {
            steps.clear();
            probe.steps(c, k, |w| !holders.of_every(w), &mut steps, None);
            for &(_, w) in &steps {
                if partial.contains(&w) {
                    touched.insert(w);
                }
                next.push(w);
            }
        },
        |_| Visit::Expand,
    );
    if walked.is_open() {
        return None;
    }
    Some(touched)
}

/// Result of one group's bounded multi-source BFS.
struct GroupWalk {
    /// Reachability state of every module reached by at least one importer in the group.
    state: FxHashMap<ModuleRef, ReachedBy>,
    /// Outgoing neighbors of each expanded module (already filtered by `!is_blocked(w)`).
    out_edges: FxHashMap<ModuleRef, Vec<ModuleRef>>,
    /// Steps stopped by `allow-imports` entries naming a name, collected once per reached node.
    named: Vec<NamedStep>,
}

/// Bounded multi-source BFS for one importer group `P` (`Unvisited -> One(m) -> Many(m1, m2)`).
///
/// Each reached node enters the queue at most twice, so total work is `O(V + E)` per group.
/// Calling `run.steps` on a node's first expansion also marks `exclude` import pairs under the
/// first witness importer's file judgment.
fn group_walk(
    run: &Run<'_, '_, '_>,
    c: usize,
    group_importers: &[u32],
    holders: &Holders,
    blocked: &[ModuleRef],
    want_named: bool,
    budget: &Budget,
) -> Option<GroupWalk> {
    let graph = run.graph;
    let is_blocked = |w: ModuleRef| holders.of_every(w) || blocked.contains(&w);
    let mut state: FxHashMap<ModuleRef, ReachedBy> = FxHashMap::default();
    let mut out_edges: FxHashMap<ModuleRef, Vec<ModuleRef>> = FxHashMap::default();
    let mut named: Vec<NamedStep> = Vec::new();
    let mut queue: VecDeque<ModuleRef> = VecDeque::with_capacity(group_importers.len());

    for &m in group_importers {
        let k = ModuleRef::Project(m);
        state.insert(k, ReachedBy::One(m));
        queue.push_back(k);
    }

    let mut steps = Vec::new();
    while let Some(u) = queue.pop_front() {
        if !budget.take(1) {
            return None;
        }
        let cur = state[&u];
        let neighbors = out_edges.entry(u).or_insert_with(|| {
            let _judging = Judging::file(graph.path(cur.first()));
            steps.clear();
            run.steps(
                c,
                u,
                |w| !is_blocked(w),
                &mut steps,
                want_named.then_some(&mut named),
            );
            let mut seen = FxHashSet::default();
            steps
                .iter()
                .map(|&(_, w)| w)
                .filter(|&w| seen.insert(w))
                .collect()
        });
        for &w in neighbors.iter() {
            let changed = match (cur, state.get(&w).copied()) {
                (ReachedBy::One(m), None) => {
                    state.insert(w, ReachedBy::One(m));
                    true
                }
                (ReachedBy::One(m), Some(ReachedBy::One(existing))) if existing != m => {
                    state.insert(w, ReachedBy::Many(existing, m));
                    true
                }
                (ReachedBy::Many(m1, m2), None) => {
                    state.insert(w, ReachedBy::Many(m1, m2));
                    true
                }
                (ReachedBy::Many(m1, m2), Some(ReachedBy::One(existing))) => {
                    let second = if existing == m1 { m2 } else { m1 };
                    state.insert(w, ReachedBy::Many(existing, second));
                    true
                }
                _ => false,
            };
            if changed {
                queue.push_back(w);
            }
        }
    }

    Some(GroupWalk {
        state,
        out_edges,
        named,
    })
}

/// Mark `allow-imports` entries naming the steps in `walk.named` where the `bare` walk past the
/// step reaches a breach, sharing `dead` sets and `Arc`-shared witness chains across all
/// importers in group `P`.
fn mark_group_named(
    run: &Run<'_, '_, '_>,
    c: usize,
    holders: &Holders,
    blocked: &[ModuleRef],
    group_importers: &[u32],
    walk: &GroupWalk,
    past: &PastCuts<'_>,
) {
    if walk.named.is_empty() {
        return;
    }
    let graph = run.graph;
    let marks = &run.contracts.contracts[c].marks.allowed;
    let is_blocked = |w: ModuleRef| holders.of_every(w) || blocked.contains(&w);
    let mut dropped = Vec::new();
    let bare = Run {
        cx: run.cx,
        contracts: past.bare,
        graph,
        out: &mut dropped,
    };
    let steps = RefCell::new(Vec::new());
    let next = |k: ModuleRef, enters: &dyn Fn(ModuleRef) -> bool, out: &mut Vec<ModuleRef>| {
        let mut steps = steps.borrow_mut();
        steps.clear();
        bare.steps(c, k, enters, &mut steps, None);
        out.extend(steps.iter().map(|&(_, w)| w));
    };
    let leads =
        |facts: &Closure<ModuleRef, bool>, start: ModuleRef, enters: &dyn Fn(ModuleRef) -> bool| {
            (facts.ask(
                &past.budget,
                start,
                |k| bare.breaks_past(c, k),
                |k, out| next(k, enters, out),
            ))
            .map(|leads| *leads)
            .open_means(true)
        };
    let anywhere =
        |k: ModuleRef| !holders.of_every(k) && leads(&past.reaches, k, &|w| !holders.of_every(w));
    let around_holders =
        |k: ModuleRef| !holders.of_any(k) && leads(&past.avoiding, k, &|w| !holders.of_any(w));

    // Shared across the entire group `P`: any node that cannot reach a breach when only `P` and
    // `holders.of_every` are blocked cannot reach a breach for any individual importer in `P`.
    let mut group_dead: FxHashSet<ModuleRef> = FxHashSet::default();
    let mut group_chains: FxHashMap<ModuleRef, Arc<FxHashSet<ModuleRef>>> = FxHashMap::default();
    let mut searched = Vec::new();
    let mut into: FxHashMap<ModuleRef, ModuleRef> = FxHashMap::default();
    // Built lazily only when both witness importers of a `Many` node lie on a witness chain.
    let rev_edges: OnceCell<FxHashMap<ModuleRef, Vec<ModuleRef>>> = OnceCell::new();
    let group_set: OnceCell<FxHashSet<u32>> = OnceCell::new();

    enum GroupBreach {
        No,
        Open,
        Yes,
    }

    // Rare fallback when a witness chain passes back through an importer `m` itself.
    // Cache both positive and negative results per `(m, w)` plus dead subgraphs per `m` so
    // repeated distinct importing modules never re-walk the same subgraph.
    let mut self_verdict: FxHashMap<(u32, ModuleRef), bool> = FxHashMap::default();
    let mut self_dead: FxHashMap<u32, FxHashSet<ModuleRef>> = FxHashMap::default();
    let mut self_searched = Vec::new();
    let mut search_avoiding_self = |w: ModuleRef, m: u32, dead: &FxHashSet<ModuleRef>| -> bool {
        if let Some(&res) = self_verdict.get(&(m, w)) {
            return res;
        }
        let m_dead = self_dead.entry(m).or_default();
        self_searched.clear();
        let found = reach_breadth_first(
            &past.budget,
            [w],
            |k, out| next(k, &|v| !graph.holds(v, m), out),
            |k| {
                if dead.contains(&k) || m_dead.contains(&k) || !anywhere(k) {
                    Visit::Prune
                } else if around_holders(k) || (holders.of_any(k) && bare.breaks_past(c, k)) {
                    Visit::Stop(k)
                } else {
                    self_searched.push(k);
                    Visit::Expand
                }
            },
        );
        if matches!(found, Answer::Known(None)) {
            m_dead.extend(self_searched.iter().copied());
        }
        let res = found.map(|f| f.is_some()).open_means(true);
        self_verdict.insert((m, w), res);
        res
    };

    // Nodes known to have no viable importer in `group_importers` for target `w` reaching them.
    let mut dead_rev_for_w: FxHashMap<ModuleRef, FxHashSet<ModuleRef>> = FxHashMap::default();
    let mut rev_searched = Vec::new();

    // Memoize the winning importer per `(from, to)` within this group so repeated aliases of the
    // same named import (`from a import X as x_i`) never re-run the reverse BFS or self search.
    let mut named_verdict: FxHashMap<(u32, ModuleRef), Option<u32>> = FxHashMap::default();

    for (from, to, entries) in &walk.named {
        let marked_by = if let Some(&cached) = named_verdict.get(&(*from, *to)) {
            cached
        } else {
            let reached_from = walk.state[&ModuleRef::Project(*from)];
            // First check whether `*from` is itself an importer in this group whose own direct
            // import of `to` breaks `bare` (e.g. `<private>` or `entry-packages`).
            let mut marked_by: Option<u32> = None;
            if group_importers.binary_search(from).is_ok() {
                let importer = run.importer(*from);
                let own_breaks = (graph.parents(*to).into_iter().chain([*to]))
                    .filter(|&w| !graph.holds(w, *from))
                    .any(|w| bare.disallows(c, w, Some(importer)));
                if own_breaks {
                    marked_by = Some(*from);
                }
            }

            if marked_by.is_none() {
                'targets: for w in graph.parents(*to).into_iter().chain([*to]) {
                    if is_blocked(w) {
                        continue;
                    }
                    let Some(witness_m) = reached_from.other_than(w) else {
                        // Only `w` itself reaches `from`, and `w` holds itself.
                        continue;
                    };
                    let outcome = if !anywhere(w) || group_dead.contains(&w) {
                        GroupBreach::No
                    } else {
                        match group_chains.entry(w) {
                            std::collections::hash_map::Entry::Occupied(_) => GroupBreach::Yes,
                            std::collections::hash_map::Entry::Vacant(slot) => {
                                if let Some(chain) = past.chains.borrow().get(&w)
                                    && !blocked.iter().any(|h| chain.contains(h))
                                {
                                    slot.insert(Arc::clone(chain));
                                    GroupBreach::Yes
                                } else {
                                    searched.clear();
                                    into.clear();
                                    let found = reach_breadth_first(
                                        &past.budget,
                                        [w],
                                        |k, out| {
                                            next(k, &|v| !is_blocked(v), out);
                                            for &v in out.iter() {
                                                into.entry(v).or_insert(k);
                                            }
                                        },
                                        |k| {
                                            if group_dead.contains(&k) || !anywhere(k) {
                                                Visit::Prune
                                            } else if around_holders(k)
                                                || (holders.of_any(k) && bare.breaks_past(c, k))
                                            {
                                                Visit::Stop(k)
                                            } else {
                                                searched.push(k);
                                                Visit::Expand
                                            }
                                        },
                                    );
                                    match found {
                                        Answer::Known(None) => {
                                            group_dead.extend(searched.iter().copied());
                                            GroupBreach::No
                                        }
                                        Answer::Known(Some(found)) => {
                                            let mut chain = FxHashSet::from_iter([found]);
                                            let mut at = found;
                                            while at != w {
                                                at = into[&at];
                                                chain.insert(at);
                                            }
                                            let chain = Arc::new(chain);
                                            past.chains.borrow_mut().insert(w, Arc::clone(&chain));
                                            slot.insert(chain);
                                            GroupBreach::Yes
                                        }
                                        Answer::Open => GroupBreach::Open,
                                    }
                                }
                            }
                        }
                    };
                    match outcome {
                        GroupBreach::No => {}
                        GroupBreach::Open => {
                            marked_by = Some(witness_m);
                            break 'targets;
                        }
                        GroupBreach::Yes => {
                            let chain = &group_chains[&w];
                            let mut candidates: Vec<u32> = Vec::with_capacity(2);
                            candidates.push(witness_m);
                            if let ReachedBy::Many(m1, m2) = reached_from {
                                let other = if witness_m == m1 { m2 } else { m1 };
                                if ModuleRef::Project(other) != w {
                                    candidates.push(other);
                                }
                            }
                            if let Some(&m) = candidates
                                .iter()
                                .find(|&&m| !chain.contains(&ModuleRef::Project(m)))
                            {
                                marked_by = Some(m);
                                break 'targets;
                            }
                            if let Some(&m) = candidates
                                .iter()
                                .find(|&&m| search_avoiding_self(w, m, &group_dead))
                            {
                                marked_by = Some(m);
                                break 'targets;
                            }
                            // Both recorded witnesses lie on `chain` and failed `search_avoiding_self`:
                            // when the group has more than these two importers, search backwards for
                            // any other viable importer in group `P` reaching `from`, caching dead
                            // reverse regions per target `w`.
                            if let ReachedBy::Many(m1, m2) = reached_from
                                && group_importers.len() > 2
                            {
                                let dead_rev = dead_rev_for_w.entry(w).or_default();
                                let rev = rev_edges.get_or_init(|| reverse_graph(&walk.out_edges));
                                let gset = group_set
                                    .get_or_init(|| group_importers.iter().copied().collect());
                                rev_searched.clear();
                                let found_other = reach_breadth_first(
                                    &past.budget,
                                    [ModuleRef::Project(*from)],
                                    |k, out| {
                                        if let Some(preds) = rev.get(&k) {
                                            out.extend(preds.iter().copied());
                                        }
                                    },
                                    |k| {
                                        if dead_rev.contains(&k) {
                                            return Visit::Prune;
                                        }
                                        if let ModuleRef::Project(m) = k
                                            && m != m1
                                            && m != m2
                                            && k != w
                                            && gset.contains(&m)
                                            && (!chain.contains(&k)
                                                || search_avoiding_self(w, m, &group_dead))
                                        {
                                            return Visit::Stop(m);
                                        }
                                        rev_searched.push(k);
                                        Visit::Expand
                                    },
                                );
                                if matches!(found_other, Answer::Known(None)) {
                                    dead_rev.extend(rev_searched.iter().copied());
                                }
                                if let Some(m) = found_other.open_means(Some(witness_m)) {
                                    marked_by = Some(m);
                                    break 'targets;
                                }
                            }
                        }
                    }
                }
            }

            named_verdict.insert((*from, *to), marked_by);
            marked_by
        };

        if let Some(attr_m) = marked_by {
            let _judging = Judging::file(graph.path(attr_m));
            entries.iter().for_each(|&p| marks.set(p));
        }
    }
}

/// Deterministic reverse adjacency map of `out_edges`, built lazily only when a `Many` witness
/// pair both lie on a witness chain.
fn reverse_graph(
    out_edges: &FxHashMap<ModuleRef, Vec<ModuleRef>>,
) -> FxHashMap<ModuleRef, Vec<ModuleRef>> {
    let mut rev: FxHashMap<ModuleRef, Vec<ModuleRef>> = FxHashMap::default();
    for (&u, neighbors) in out_edges {
        for &w in neighbors {
            rev.entry(w).or_default().push(u);
        }
    }
    for preds in rev.values_mut() {
        preds.sort_unstable();
        preds.dedup();
    }
    rev
}

/// Mark the allowances used by `Findings::Judged` for the checked importers in one group:
/// direct imports and own sites per checked importer, plus transitive modules and sites once
/// per reached node (reusing `walk.state` when every importer in the group is checked, or
/// running an unmetered reachability pass over `walk.out_edges` when only a subset is checked).
fn mark_group_findings(
    run: &Run<'_, '_, '_>,
    c: usize,
    checked_importers: &[u32],
    walk: &GroupWalk,
    group_len: usize,
) {
    let (contracts, graph) = (run.contracts, run.graph);
    let contract = &contracts.contracts[c];

    // 1. Direct imports (`own = Some(importer)`) and own counted sites (`own = true`) of each
    // checked importer.
    for &m in checked_importers {
        let _judging = Judging::file(graph.path(m));
        let importer = run.importer(m);
        if let Some(neighbors) = walk.out_edges.get(&ModuleRef::Project(m)) {
            for &w in neighbors {
                if graph.holds(w, m) {
                    continue;
                }
                let imported = Imported::of(graph, w).by(Some(importer));
                let _ = contracts.violates(c, imported, &contracts.matched(imported.name));
            }
        }
        for (_, site, target) in run.counted(c, m) {
            let _ = run.verdict(c, m, site, target, true, true);
        }
    }

    // 2. Transitive modules and sites reached from `checked_importers` (once per reached node).
    let subset_state;
    let checked_state = if checked_importers.len() == group_len {
        &walk.state
    } else {
        subset_state = reachable_from_subset(checked_importers, &walk.out_edges);
        &subset_state
    };

    for (&module, &reached_by) in checked_state {
        let Some(attr_m) = reached_by.other_than(module) else {
            continue;
        };
        let _judging = Judging::file(graph.path(attr_m));
        let imported = Imported::of(graph, module).by(None);
        let _ = contracts.violates(c, imported, &contracts.matched(imported.name));

        let ModuleRef::Project(r) = module else {
            continue;
        };
        for (_, site, target) in run.counted(c, r) {
            if matches!(target, Target::Module(_)) && !contract.forbidden.names() {
                continue;
            }
            let _ = run.verdict(c, r, site, target, false, true);
        }
    }
}

/// 3-state reachability from a subset of importers over the already-bounded `out_edges` graph.
fn reachable_from_subset(
    starts: &[u32],
    out_edges: &FxHashMap<ModuleRef, Vec<ModuleRef>>,
) -> FxHashMap<ModuleRef, ReachedBy> {
    let mut state: FxHashMap<ModuleRef, ReachedBy> = FxHashMap::default();
    let mut queue: VecDeque<ModuleRef> = VecDeque::with_capacity(starts.len());
    for &m in starts {
        let k = ModuleRef::Project(m);
        state.insert(k, ReachedBy::One(m));
        queue.push_back(k);
    }
    while let Some(u) = queue.pop_front() {
        let cur = state[&u];
        let Some(neighbors) = out_edges.get(&u) else {
            continue;
        };
        for &w in neighbors {
            let changed = match (cur, state.get(&w).copied()) {
                (ReachedBy::One(m), None) => {
                    state.insert(w, ReachedBy::One(m));
                    true
                }
                (ReachedBy::One(m), Some(ReachedBy::One(existing))) if existing != m => {
                    state.insert(w, ReachedBy::Many(existing, m));
                    true
                }
                (ReachedBy::Many(m1, m2), None) => {
                    state.insert(w, ReachedBy::Many(m1, m2));
                    true
                }
                (ReachedBy::Many(m1, m2), Some(ReachedBy::One(existing))) => {
                    let second = if existing == m1 { m2 } else { m1 };
                    state.insert(w, ReachedBy::Many(existing, second));
                    true
                }
                _ => false,
            };
            if changed {
                queue.push_back(w);
            }
        }
    }
    state
}
