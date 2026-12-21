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
use std::cell::{Cell, OnceCell, RefCell};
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

/// Append-only forest of holder nodes on witness chains within one importer group `P`, using
/// binary-lifting ancestor pointers so extending a cached chain by `k` new holders takes
/// `O(k log V)` time and memory (never cloning cached holder sets) and membership queries take
/// `O(log V)` time.
#[derive(Default)]
struct ChainForest {
    nodes: Vec<ForestNode>,
    /// Each holder added via [`Self::push_holder`] has a unique node id in this group.
    node_of: FxHashMap<ModuleRef, u32>,
}

struct ForestNode {
    /// `up[j]` is the `2^j`-th ancestor in `nodes`.
    up: Vec<u32>,
    depth: u32,
    /// Optional holder set inherited from `past.chains` at the root of this branch.
    root_set: Option<Arc<FxHashSet<ModuleRef>>>,
}

impl ChainForest {
    fn push_shared(&mut self, set: Arc<FxHashSet<ModuleRef>>) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(ForestNode {
            up: Vec::new(),
            depth: 0,
            root_set: Some(set),
        });
        id
    }

    fn push_holder(&mut self, h: ModuleRef, parent: Option<u32>) -> u32 {
        let id = self.nodes.len() as u32;
        let (depth, root_set, up) = match parent {
            Some(p) => {
                let pn = &self.nodes[p as usize];
                let mut up = vec![p];
                let mut j = 0usize;
                while let Some(&mid) = self.nodes[up[j] as usize].up.get(j) {
                    up.push(mid);
                    j += 1;
                }
                (pn.depth + 1, pn.root_set.clone(), up)
            }
            None => (0, None, Vec::new()),
        };
        self.nodes.push(ForestNode {
            up,
            depth,
            root_set,
        });
        self.node_of.insert(h, id);
        id
    }

    fn contains(&self, chain_id: Option<u32>, h: ModuleRef) -> bool {
        let Some(mut cur) = chain_id else {
            return false;
        };
        let node = &self.nodes[cur as usize];
        if node.root_set.as_ref().is_some_and(|set| set.contains(&h)) {
            return true;
        }
        let Some(&target) = self.node_of.get(&h) else {
            return false;
        };
        let target_depth = self.nodes[target as usize].depth;
        if target_depth > node.depth {
            return false;
        }
        let mut diff = node.depth - target_depth;
        let mut bit = 0usize;
        while diff > 0 {
            if diff & 1 != 0 {
                cur = self.nodes[cur as usize].up[bit];
            }
            diff >>= 1;
            bit += 1;
        }
        cur == target
    }

    /// Record a path `path_nodes` (ordered from `found` back to `w`) into `group_chains` and, for
    /// a fresh root path (not extending an existing `group_chains` entry), into `past_chains`.
    fn record_path(
        &mut self,
        w: ModuleRef,
        path_nodes: &[ModuleRef],
        holders: &Holders,
        group_chains: &mut FxHashMap<ModuleRef, Option<u32>>,
        past_chains: &RefCell<FxHashMap<ModuleRef, Arc<FxHashSet<ModuleRef>>>>,
    ) {
        let found = path_nodes[0];
        if let Some(&tail_id) = group_chains.get(&found) {
            let mut cur_id = tail_id;
            for &node in &path_nodes[1..] {
                if holders.of_any(node) && !self.contains(cur_id, node) {
                    cur_id = Some(self.push_holder(node, cur_id));
                }
                group_chains.insert(node, cur_id);
            }
        } else {
            let mut cur_id = None;
            let mut path_holders = FxHashSet::default();
            for &node in path_nodes {
                if holders.of_any(node) {
                    path_holders.insert(node);
                    cur_id = Some(self.push_holder(node, cur_id));
                }
                group_chains.insert(node, cur_id);
            }
            past_chains.borrow_mut().insert(w, Arc::new(path_holders));
        }
    }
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

    let touched_partial =
        touched_partial_pkg_holders(&run, probe_contracts, c, &importers, &holders, &budget);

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
/// which holds no live allowance marks). Each module is visited at most once on a fresh graph
/// budget, so the walk always finishes.
fn touched_partial_pkg_holders(
    run: &Run<'_, '_, '_>,
    probe_contracts: &ImportContracts<'_>,
    c: usize,
    all_importers: &[u32],
    holders: &Holders,
    budget: &Budget,
) -> FxHashSet<ModuleRef> {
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
        return partial;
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
    let _ = reach_breadth_first::<_, ()>(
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
    touched
}

/// Transition rule for 3-state reachability (`Unvisited -> One(m) -> Many(m1, m2)`).
/// Returns `Some(next)` when `prev` advances and the target node should be queued.
fn merge_reached(cur: ReachedBy, prev: Option<ReachedBy>) -> Option<ReachedBy> {
    match (cur, prev) {
        (ReachedBy::One(m), None) => Some(ReachedBy::One(m)),
        (ReachedBy::One(m), Some(ReachedBy::One(existing))) if existing != m => {
            Some(ReachedBy::Many(existing, m))
        }
        (ReachedBy::Many(m1, m2), None) => Some(ReachedBy::Many(m1, m2)),
        (ReachedBy::Many(m1, m2), Some(ReachedBy::One(existing))) => {
            let second = if existing == m1 { m2 } else { m1 };
            Some(ReachedBy::Many(existing, second))
        }
        _ => None,
    }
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
            if let Some(next_state) = merge_reached(cur, state.get(&w).copied()) {
                state.insert(w, next_state);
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
    let mut group_forest = ChainForest::default();
    let mut group_chains: FxHashMap<ModuleRef, Option<u32>> = FxHashMap::default();
    let mut searched = Vec::new();
    let mut into: FxHashMap<ModuleRef, ModuleRef> = FxHashMap::default();
    // Built lazily only when both witness importers of a `Many` node lie on a witness chain.
    let rev_edges: OnceCell<FxHashMap<ModuleRef, Vec<ModuleRef>>> = OnceCell::new();
    let group_set: OnceCell<FxHashSet<u32>> = OnceCell::new();

    // Rare fallback when a witness chain passes back through an importer `m` itself, and direct
    // search when only one importer reaches `from`. Cache both positive and negative results per
    // `(m, w)`, record found chains in `past.chains` / `group_chains`, and promote dead regions
    // to `group_dead` whenever `m`-specific self-holding was never hit.
    let mut self_verdict: FxHashMap<(u32, ModuleRef), bool> = FxHashMap::default();
    let mut self_dead: FxHashMap<u32, FxHashSet<ModuleRef>> = FxHashMap::default();
    let mut self_searched = Vec::new();
    let mut self_into: FxHashMap<ModuleRef, ModuleRef> = FxHashMap::default();
    let mut search_avoiding_self = |w: ModuleRef,
                                    m: u32,
                                    group_dead: &mut FxHashSet<ModuleRef>,
                                    group_forest: &mut ChainForest,
                                    group_chains: &mut FxHashMap<ModuleRef, Option<u32>>|
     -> bool {
        if let Some(&res) = self_verdict.get(&(m, w)) {
            return res;
        }
        let m_dead = self_dead.entry(m).or_default();
        self_searched.clear();
        self_into.clear();
        let hit_self = Cell::new(false);
        let mut hit_m_dead = false;
        let found = reach_breadth_first(
            &past.budget,
            [w],
            |k, out| {
                next(
                    k,
                    &|v| {
                        if graph.holds(v, m) {
                            if !is_blocked(v) {
                                hit_self.set(true);
                            }
                            false
                        } else {
                            true
                        }
                    },
                    out,
                );
                for &v in out.iter() {
                    self_into.entry(v).or_insert(k);
                }
            },
            |k| {
                if group_dead.contains(&k) || !anywhere(k) {
                    Visit::Prune
                } else if m_dead.contains(&k) {
                    hit_m_dead = true;
                    Visit::Prune
                } else if group_chains
                    .get(&k)
                    .is_some_and(|&cid| !group_forest.contains(cid, ModuleRef::Project(m)))
                    || around_holders(k)
                    || (holders.of_any(k) && bare.breaks_past(c, k))
                {
                    Visit::Stop(k)
                } else {
                    self_searched.push(k);
                    Visit::Expand
                }
            },
        );
        let res = found
            .map(|found| match found {
                None => {
                    if !hit_self.get() && !hit_m_dead {
                        group_dead.extend(self_searched.iter().copied());
                    } else {
                        m_dead.extend(self_searched.iter().copied());
                    }
                    false
                }
                Some(found) => {
                    let mut path_nodes = Vec::new();
                    let mut at = found;
                    loop {
                        path_nodes.push(at);
                        if at == w {
                            break;
                        }
                        at = self_into[&at];
                    }
                    if path_nodes[1..]
                        .iter()
                        .all(|n| !group_chains.contains_key(n))
                    {
                        group_forest.record_path(
                            w,
                            &path_nodes,
                            holders,
                            group_chains,
                            &past.chains,
                        );
                    }
                    true
                }
            })
            .open_means(true);
        self_verdict.insert((m, w), res);
        res
    };

    // Per-target reverse-reachability verdicts for nodes in `walk.out_edges`:
    // `Some(m)` means importer `m` reaches the node and is valid for `w`; `None` means no
    // importer in `group_importers` reaching the node is valid for `w`.
    let mut rev_for_w: FxHashMap<ModuleRef, FxHashMap<ModuleRef, Option<u32>>> =
        FxHashMap::default();
    // Nodes proven to have NO third importer outside `(m1.min(m2), m1.max(m2))` reaching them
    // (independent of target `w`), preventing repeated fan-in scans across distinct targets.
    let mut no_other_for_pair: FxHashSet<((u32, u32), ModuleRef)> = FxHashSet::default();
    // Third importers already discovered to reach a node (independent of `w`), checked in O(1)
    // across distinct targets at the same high-fan-in node before touching `rev`.
    let mut known_third_at: FxHashMap<ModuleRef, Vec<u32>> = FxHashMap::default();
    let mut rev_queue: VecDeque<ModuleRef> = VecDeque::new();
    let mut rev_seen: FxHashSet<ModuleRef> = FxHashSet::default();
    let mut rev_parent: FxHashMap<ModuleRef, ModuleRef> = FxHashMap::default();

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
                    if !anywhere(w) || group_dead.contains(&w) {
                        continue;
                    }
                    // When only one importer reaches `from`, check cached chains that avoid it
                    // and otherwise search avoiding it directly so its own outgoing edges are
                    // never expanded in a group BFS.
                    let ReachedBy::Many(m1, m2) = reached_from else {
                        let m_ref = ModuleRef::Project(witness_m);
                        let cached_ok = group_chains
                            .get(&w)
                            .is_some_and(|&chain_id| !group_forest.contains(chain_id, m_ref))
                            || past.chains.borrow().get(&w).is_some_and(|chain| {
                                !blocked.iter().any(|h| chain.contains(h))
                                    && !chain.contains(&m_ref)
                            });
                        if cached_ok
                            || search_avoiding_self(
                                w,
                                witness_m,
                                &mut group_dead,
                                &mut group_forest,
                                &mut group_chains,
                            )
                        {
                            marked_by = Some(witness_m);
                            break 'targets;
                        }
                        continue;
                    };

                    if let std::collections::hash_map::Entry::Vacant(slot) = group_chains.entry(w)
                        && let Some(chain) = past.chains.borrow().get(&w)
                        && !blocked.iter().any(|h| chain.contains(h))
                    {
                        slot.insert(Some(group_forest.push_shared(Arc::clone(chain))));
                    }
                    let has_chain = if group_chains.contains_key(&w) {
                        Answer::Known(true)
                    } else {
                        searched.clear();
                        into.clear();
                        reach_breadth_first(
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
                                } else if group_chains.contains_key(&k)
                                    || around_holders(k)
                                    || (holders.of_any(k) && bare.breaks_past(c, k))
                                {
                                    Visit::Stop(k)
                                } else {
                                    searched.push(k);
                                    Visit::Expand
                                }
                            },
                        )
                        .map(|found| match found {
                            None => {
                                group_dead.extend(searched.iter().copied());
                                false
                            }
                            Some(found) => {
                                let mut path_nodes = Vec::new();
                                let mut at = found;
                                loop {
                                    path_nodes.push(at);
                                    if at == w {
                                        break;
                                    }
                                    at = into[&at];
                                }
                                group_forest.record_path(
                                    w,
                                    &path_nodes,
                                    holders,
                                    &mut group_chains,
                                    &past.chains,
                                );
                                true
                            }
                        })
                    };
                    let found_m = has_chain
                        .map(|yes| {
                            if !yes {
                                return None;
                            }
                            let chain_id = group_chains[&w];
                            let mut candidates: Vec<u32> = Vec::with_capacity(2);
                            candidates.push(witness_m);
                            let other = if witness_m == m1 { m2 } else { m1 };
                            if ModuleRef::Project(other) != w {
                                candidates.push(other);
                            }
                            if let Some(&m) = candidates
                                .iter()
                                .find(|&&m| !group_forest.contains(chain_id, ModuleRef::Project(m)))
                            {
                                return Some(m);
                            }
                            if let Some(&m) = candidates.iter().find(|&&m| {
                                search_avoiding_self(
                                    w,
                                    m,
                                    &mut group_dead,
                                    &mut group_forest,
                                    &mut group_chains,
                                )
                            }) {
                                return Some(m);
                            }
                            // Both recorded witnesses lie on `chain` and failed `search_avoiding_self`:
                            // when the group has more than these two importers, search backwards for
                            // any other viable importer in group `P` reaching `from`, caching both
                            // positive and negative verdicts per target `w`, caching nodes with no
                            // third importer per `(m1, m2)` pair, and reusing discovered third
                            // importers across targets at high-fan-in nodes.
                            if group_importers.len() <= 2 {
                                return None;
                            }
                            let rev = rev_edges.get_or_init(|| reverse_graph(&walk.out_edges));
                            let gset =
                                group_set.get_or_init(|| group_importers.iter().copied().collect());
                            let from_ref = ModuleRef::Project(*from);
                            let pair = (m1.min(m2), m1.max(m2));
                            rev_queue.clear();
                            rev_seen.clear();
                            rev_parent.clear();
                            rev_seen.insert(from_ref);
                            rev_queue.push_back(from_ref);

                            let mut saw_other_importer = false;
                            let mut rev_found: Option<(u32, ModuleRef)> = None;
                            let mut third_viable =
                                |m: u32,
                                 group_dead: &mut FxHashSet<ModuleRef>,
                                 group_forest: &mut ChainForest,
                                 group_chains: &mut FxHashMap<ModuleRef, Option<u32>>|
                                 -> bool {
                                    let mr = ModuleRef::Project(m);
                                    m != m1
                                        && m != m2
                                        && mr != w
                                        && (!group_forest.contains(chain_id, mr)
                                            || search_avoiding_self(
                                                w,
                                                m,
                                                group_dead,
                                                group_forest,
                                                group_chains,
                                            ))
                                };
                            'rev_bfs: while !past.budget.spent()
                                && let Some(k) = rev_queue.pop_front()
                            {
                                if no_other_for_pair.contains(&(pair, k)) {
                                    continue;
                                }
                                if let Some(&cached) = rev_for_w.get(&w).and_then(|map| map.get(&k))
                                {
                                    if let Some(m) = cached {
                                        rev_found = Some((m, k));
                                        break 'rev_bfs;
                                    }
                                    saw_other_importer = true;
                                    continue;
                                }
                                if let Some(known) = known_third_at.get(&k) {
                                    if known.iter().any(|&m| m != m1 && m != m2) {
                                        saw_other_importer = true;
                                    }
                                    if let Some(&m) = known.iter().find(|&&m| {
                                        third_viable(
                                            m,
                                            &mut group_dead,
                                            &mut group_forest,
                                            &mut group_chains,
                                        )
                                    }) {
                                        rev_found = Some((m, k));
                                        break 'rev_bfs;
                                    }
                                }
                                let Some(preds) = rev.get(&k) else {
                                    continue;
                                };
                                for &pred in preds.iter().take_while(|_| past.budget.take(1)) {
                                    if !rev_seen.insert(pred) {
                                        continue;
                                    }
                                    if matches!(
                                        walk.state.get(&pred),
                                        Some(ReachedBy::One(m)) if *m == m1 || *m == m2
                                    ) {
                                        continue;
                                    }
                                    if let ModuleRef::Project(m) = pred
                                        && m != m1
                                        && m != m2
                                        && gset.contains(&m)
                                    {
                                        saw_other_importer = true;
                                        if third_viable(
                                            m,
                                            &mut group_dead,
                                            &mut group_forest,
                                            &mut group_chains,
                                        ) {
                                            rev_parent.insert(pred, k);
                                            rev_found = Some((m, pred));
                                            break 'rev_bfs;
                                        }
                                    }
                                    rev_parent.insert(pred, k);
                                    rev_queue.push_back(pred);
                                }
                            }

                            if let Some((m, at_start)) = rev_found {
                                let w_cache = rev_for_w.entry(w).or_default();
                                let mut at = at_start;
                                loop {
                                    w_cache.insert(at, Some(m));
                                    let known = known_third_at.entry(at).or_default();
                                    if known.len() < 4 && !known.contains(&m) {
                                        known.push(m);
                                    }
                                    if at == from_ref {
                                        break;
                                    }
                                    at = rev_parent[&at];
                                }
                                return Some(m);
                            }
                            let w_cache = rev_for_w.entry(w).or_default();
                            for node in rev_seen.drain().take_while(|_| !past.budget.spent()) {
                                w_cache.insert(node, None);
                                if !saw_other_importer {
                                    no_other_for_pair.insert((pair, node));
                                }
                            }
                            past.budget.spent().then_some(witness_m)
                        })
                        .open_means(Some(witness_m));
                    if let Some(m) = found_m {
                        marked_by = Some(m);
                        break 'targets;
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
        for &w in &walk.out_edges[&ModuleRef::Project(m)] {
            if graph.holds(w, m) {
                continue;
            }
            let imported = Imported::of(graph, w).by(Some(importer));
            let _ = contracts.violates(c, imported, &contracts.matched(imported.name));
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
        for &w in &out_edges[&u] {
            if let Some(next_state) = merge_reached(cur, state.get(&w).copied()) {
                state.insert(w, next_state);
                queue.push_back(w);
            }
        }
    }
    state
}
