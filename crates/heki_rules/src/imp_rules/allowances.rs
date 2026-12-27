//! Shared allowance-marking walks for `import-boundaries` contracts with `reach`.
//!
//! Instead of running a full BFS per importer, importers are grouped by the set `P` of touched
//! partial strict parent-package holders (`parents(m) ∩ touched_partial_pkg_holders`). Within a
//! group `P`, self-holding never blocks reachability, so a single bounded multi-source BFS with
//! 3-state reachability (`Unvisited -> One(m) -> Many(m1, m2)`) traverses each node and edge at
//! most twice (`O(V + E)` per group), and [`PastCuts`] dead-sets are shared across the group
//! while preserving per-file `Judging::file(...)` cache attribution and `heki check == LSP`
//! parity.

use super::{Findings, Holders, ImportContracts, Imported, Reach, Run, graphs};
use crate::allowance_uses::Judging;
use crate::eff_rules::{Searching, count_budget};
use crate::{CheckContext, RuleConfigError};
use heki_effect::imports::{ImportGraph, ModuleRef, Target};
use heki_env::HekiConfig;
use heki_ir::walk::{Answer, Budget, Closure, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

/// `config` with the allowing keys of its `import-boundaries` contracts empty.
pub(super) fn without_allowances(config: &HekiConfig) -> HekiConfig {
    let mut out = config.clone();
    for rule in &mut out.import_boundaries {
        rule.allow_imports.clear();
        rule.exclude.clear();
    }
    out
}

/// [`mark_walks`] for the checks of single files that make up a run, which leave it to the run
/// ([`crate::SharedTables`]): from the modules of all its files. Returns the files it judged.
pub(crate) fn mark_left_walks(cx: &CheckContext<'_>) -> Result<Vec<PathBuf>, RuleConfigError> {
    if cx.allowance_uses.is_none() || !super::walks_imports(cx.config, cx.selection) {
        return Ok(Vec::new());
    }
    let contracts = ImportContracts::new(cx.config, cx.allowance_uses, Some(cx.decls))?;
    let graph = graphs::project_graph(cx);
    let checked = super::checked_modules(cx, &graph);
    if !mark_walks(cx, &contracts, &graph, &checked)? {
        return Ok(Vec::new());
    }
    let paths = checked.iter().map(|&m| graph.path(m).to_path_buf());
    Ok(paths.collect())
}

/// Mark what the walks of the `reach` contracts from the modules `checked`, ascending, use of
/// their allowing keys, and the importer patterns of their `exclude` that exempt one. The
/// judgments of one contract share its budgets. Returns whether there is anything to judge.
pub(super) fn mark_walks(
    cx: &CheckContext<'_>,
    contracts: &ImportContracts<'_>,
    graph: &ImportGraph<'_>,
    checked: &[u32],
) -> Result<bool, RuleConfigError> {
    let marked = |c: usize| contracts.contracts[c].marks.allowed.is_on();
    let (walks, _) = graphs::contract_walks(cx);
    let mut judged = walks.judging(checked);
    judged.retain(|&(c, _)| marked(c) || contracts.judges_pairs(c));
    let probed = contracts.probed(|reach| reach != Reach::Statement);
    if judged.is_empty() && probed.is_empty() {
        return Ok(false);
    }
    let unmarked = ImportContracts::new(cx.config, None, Some(cx.decls))?;
    let bare_config = without_allowances(cx.config);
    let bare = ImportContracts::new(&bare_config, None, Some(cx.decls))?;
    for (c, importers) in judged {
        // The entries naming the steps a walk stops are judged by the contract without its
        // allowing keys.
        let past = marked(c).then_some(&bare);
        let judged = (contracts, past.unwrap_or(&unmarked), past);
        mark_walked_allowances(cx, judged, graph, (c, importers), checked);
    }
    for c in probed {
        mark_exempt_importers(cx, (contracts, &bare), graph, c, checked);
    }
    Ok(true)
}

impl ImportContracts<'_> {
    /// The contracts of a reach `wanted` admits that judge the importer patterns of their
    /// `exclude`.
    pub(super) fn probed(&self, wanted: impl Fn(Reach) -> bool) -> Vec<usize> {
        (self.contracts.iter().enumerate())
            .filter(|(_, contract)| wanted(contract.reach) && contract.marks.excluded.is_on())
            .map(|(c, _)| c)
            .filter(|&c| self.exempts_importers(c))
            .collect()
    }
}

/// Mark the importer patterns of the `exclude` of contract `c` that exempt one of `importers` of
/// which the contract would report something with its allowing keys empty (`bare`): each is judged
/// by that contract once, with the same statements, walk, and module reads, its reports dropped.
pub(super) fn mark_exempt_importers(
    cx: &CheckContext<'_>,
    (contracts, bare): (&ImportContracts<'_>, &ImportContracts<'_>),
    graph: &ImportGraph<'_>,
    c: usize,
    importers: &[u32],
) {
    let marks = &contracts.contracts[c].marks.excluded;
    let budget = graph.budget("import_boundaries");
    let mut dropped = Vec::new();
    for &m in importers {
        let _judging = Judging::file(graph.path(m));
        let importer = graph.name(ModuleRef::Project(m));
        let exempting: Vec<usize> = (contracts.exempting(importer))
            .filter(|&(k, _)| k == c)
            .map(|(_, position)| position)
            .collect();
        if exempting.is_empty() || !contracts.importing(importer).contains(&c) {
            continue;
        }
        dropped.clear();
        let mut run = Run {
            cx,
            contracts: bare,
            graph,
            out: &mut dropped,
        };
        let judged = match bare.contracts[c].reach {
            Reach::Statement => {
                run.statements(c, m);
                true
            }
            _ => {
                let cut_budget = graph.budget("import_cuts");
                run.walk(c, m, &budget, Findings::Reported(&cut_budget))
            }
        };
        if bare.contracts[c].module_reads {
            run.module_reads(c, m);
        }
        if !judged || !dropped.is_empty() {
            exempting.iter().for_each(|&p| marks.set(p));
        }
    }
    count_budget(cx, Searching::ExemptImporters(c), &budget);
}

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
    /// Append-only binary-lifting forest of witness-chain holder sets shared across all importer
    /// groups of one contract.
    chain_forest: RefCell<ChainForest>,
    /// By module past a step, the latest forest node id (`None` = empty holder set) found from it
    /// to a breach.
    chains: RefCell<FxHashMap<ModuleRef, Option<u32>>>,
}

/// Append-only binary-lifting forest of witness-chain holder sets shared across all importer
/// groups of one contract.
///
/// Extending any chain by `k` new holders takes `O(k log V)` time and memory (never cloning
/// cached holder sets), and holder membership queries take `O(log V)` per occurrence of `h`.
#[derive(Default)]
struct ChainForest {
    nodes: Vec<ForestNode>,
    /// Forest node ids where each holder was pushed.
    node_of: FxHashMap<ModuleRef, Vec<u32>>,
}

struct ForestNode {
    /// `up[j]` is the `2^j`-th ancestor in `nodes`.
    up: Vec<u32>,
    depth: u32,
}

impl ChainForest {
    fn push_holder(&mut self, h: ModuleRef, parent: Option<u32>) -> u32 {
        let id = self.nodes.len() as u32;
        let (depth, up) = match parent {
            Some(p) => {
                let mut up = vec![p];
                let mut j = 0usize;
                while let Some(&mid) = self.nodes[up[j] as usize].up.get(j) {
                    up.push(mid);
                    j += 1;
                }
                (self.nodes[p as usize].depth + 1, up)
            }
            None => (0, Vec::new()),
        };
        self.nodes.push(ForestNode { up, depth });
        self.node_of.entry(h).or_default().push(id);
        id
    }

    fn contains(&self, chain_id: Option<u32>, h: ModuleRef) -> bool {
        let Some(start) = chain_id else {
            return false;
        };
        let Some(targets) = self.node_of.get(&h) else {
            return false;
        };
        let node_depth = self.nodes[start as usize].depth;
        targets.iter().any(|&target| {
            let target_depth = self.nodes[target as usize].depth;
            if target_depth > node_depth {
                return false;
            }
            let mut cur = start;
            let mut diff = node_depth - target_depth;
            let mut bit = 0usize;
            while diff > 0 {
                if diff & 1 != 0 {
                    cur = self.nodes[cur as usize].up[bit];
                }
                diff >>= 1;
                bit += 1;
            }
            cur == target
        })
    }
}

/// Per-group view of witness chains backed by [`PastCuts::chain_forest`].
#[derive(Default)]
struct GroupChains {
    /// By module reached in this group, its forest node id (`None` = empty holder set).
    chains: FxHashMap<ModuleRef, Option<u32>>,
    /// Memoized `avoids_blocked(chain_id)` verdict for this group's `blocked` set.
    avoids_memo: FxHashMap<u32, bool>,
}

impl GroupChains {
    /// Record a path `path_nodes` (ordered from `found` back to `w`) into this group's view and
    /// into `past`'s shared forest so later groups reuse both fresh and extended witness chains.
    fn record_path(&mut self, path_nodes: &[ModuleRef], holders: &Holders, past: &PastCuts<'_>) {
        let found = path_nodes[0];
        let (mut cur_id, slice) = if let Some(&tail_id) = self.chains.get(&found) {
            (tail_id, &path_nodes[1..])
        } else {
            (None, path_nodes)
        };
        let mut forest = past.chain_forest.borrow_mut();
        let mut past_chains = past.chains.borrow_mut();
        for &node in slice {
            if holders.of_any(node) && !forest.contains(cur_id, node) {
                cur_id = Some(forest.push_holder(node, cur_id));
            }
            self.chains.insert(node, cur_id);
            past_chains.insert(node, cur_id);
        }
    }

    /// Import `w`'s cross-group witness chain from `past` into this group if it avoids `blocked`.
    fn try_import_past(&mut self, w: ModuleRef, past: &PastCuts<'_>, blocked: &[ModuleRef]) {
        if self.chains.contains_key(&w) {
            return;
        }
        let Some(cid_opt) = past.chains.borrow().get(&w).copied() else {
            return;
        };
        let ok = cid_opt.is_none_or(|cid| {
            *self.avoids_memo.entry(cid).or_insert_with(|| {
                let forest = past.chain_forest.borrow();
                blocked.iter().all(|&h| !forest.contains(Some(cid), h))
            })
        });
        if ok {
            self.chains.insert(w, cid_opt);
        }
    }
}

/// Contract-wide cache and per-group step list for imports cut by `allow-imports` name entries.
///
/// Only the boolean match verdict is cached by `(target, taken_name)` during group walks; matching
/// entry positions are deferred until a cut actually leads to a breach so distinct imported names
/// with many overlapping allow globs retain `O(1)` per site.
#[derive(Default)]
pub(super) struct NamedSteps<'r> {
    intern: FxHashMap<(ModuleRef, &'r str), bool>,
    steps: Vec<(u32, ModuleRef, &'r str)>,
}

impl<'r> NamedSteps<'r> {
    pub(super) fn matches_name(
        &mut self,
        target: ModuleRef,
        taken: Option<&'r str>,
        matches_any: impl FnOnce() -> bool,
    ) -> Option<&'r str> {
        let taken = taken?;
        (*self
            .intern
            .entry((target, taken))
            .or_insert_with(matches_any))
        .then_some(taken)
    }

    pub(super) fn push(&mut self, from: u32, target: ModuleRef, taken: &'r str) {
        self.steps.push((from, target, taken));
    }

    fn clear_steps(&mut self) {
        self.steps.clear();
    }

    fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    fn iter(&self) -> impl Iterator<Item = (u32, ModuleRef, &'r str)> + '_ {
        self.steps.iter().copied()
    }
}

impl ImportContracts<'_> {
    /// Whether contract `c` stops a walk at its step importing `module` by `importer`: it accepts
    /// the import (an import pair of `exclude`), or names the name the import takes, as an allowed import
    /// or as an accepted one of `importer`. The pairs are marked without following the chain past
    /// them, whatever lies there. `Some` holds the `allow-imports` entries naming the name: one
    /// is used only where the walk past the step reaches an import that breaks the contract with
    /// its allowing keys empty ([`mark_group_named`]), as at a statement.
    pub(super) fn cuts<'r>(
        &self,
        c: usize,
        importer: &str,
        module: Imported<'r>,
        named: Option<(&mut NamedSteps<'r>, ModuleRef)>,
    ) -> Option<Option<&'r str>> {
        let pairs = self.ignoring(c, importer, |p| p.matches(module) || p.names(module));
        let marks = &self.contracts[c].marks;
        pairs.iter().for_each(|&p| marks.excluded.set(p));
        // The taken name is recorded only for a caller that judges named cuts; matching
        // `allow-imports` entry positions are deferred until a cut actually leads to a breach.
        if let Some((named, t)) = named {
            let taken =
                named.matches_name(t, module.taken, || self.naming(c, module).next().is_some());
            (!pairs.is_empty() || taken.is_some()).then_some(taken)
        } else {
            // What a module no analyzed file defines loads is not known, so nothing says that an
            // entry naming a name of it is unused.
            if module.project && !module.analyzed {
                (self.naming(c, module)).for_each(|position| marks.allowed.set(position));
            }
            (!pairs.is_empty() || self.naming(c, module).next().is_some()).then_some(None)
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
fn mark_walked_allowances(
    cx: &CheckContext<'_>,
    (contracts, probe_contracts, bare): (
        &ImportContracts<'_>,
        &ImportContracts<'_>,
        Option<&ImportContracts<'_>>,
    ),
    graph: &ImportGraph<'_>,
    (c, importers): (usize, &[u32]),
    checked: &[u32],
) {
    let mut dropped = Vec::new();
    let run = Run {
        cx,
        contracts,
        graph,
        out: &mut dropped,
    };
    let holders = Holders::of(graph, importers);
    let contract = &contracts.contracts[c];
    let want_named = bare.is_some() && contract.marks.allowed.is_on();
    let budget = graph.budget("import_allowance_walks");

    let touched_partial =
        touched_partial_pkg_holders(&run, probe_contracts, c, importers, &holders, &budget);

    // Group importers by their blocked strict parent-package set `P`, keeping groups in order of
    // their first importer so `budget` and attribution are identical across cold and warm runs.
    let mut group_index: FxHashMap<Vec<ModuleRef>, usize> = FxHashMap::default();
    let mut groups: Vec<(Vec<ModuleRef>, Vec<u32>)> = Vec::new();
    for &m in importers {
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
            chain_forest: RefCell::default(),
            chains: RefCell::default(),
        });

    let mut named = NamedSteps::default();
    for (g_idx, (blocked, group_importers)) in groups.iter().enumerate() {
        named.clear_steps();
        let Some(walk) = group_walk(
            &run,
            c,
            group_importers,
            &holders,
            blocked,
            want_named.then_some(&mut named),
            &budget,
        ) else {
            for (_, remaining) in &groups[g_idx..] {
                mark_all_under(contracts, graph, c, remaining);
            }
            return;
        };

        if let Some(past) = past.as_ref() {
            mark_group_named(
                &run,
                c,
                &holders,
                blocked,
                group_importers,
                &walk,
                &named,
                past,
            );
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
}

/// Bounded multi-source BFS for one importer group `P` (`Unvisited -> One(m) -> Many(m1, m2)`).
///
/// Each reached node enters the queue at most twice, so total work is `O(V + E)` per group.
/// Calling `run.steps` on a node's first expansion also marks `exclude` import pairs under the
/// first witness importer's file judgment.
fn group_walk<'r>(
    run: &Run<'r, '_, '_>,
    c: usize,
    group_importers: &[u32],
    holders: &Holders,
    blocked: &[ModuleRef],
    mut named: Option<&mut NamedSteps<'r>>,
    budget: &Budget,
) -> Option<GroupWalk> {
    let graph = run.graph;
    let is_blocked = |w: ModuleRef| holders.of_every(w) || blocked.contains(&w);
    let mut state: FxHashMap<ModuleRef, ReachedBy> = FxHashMap::default();
    let mut out_edges: FxHashMap<ModuleRef, Vec<ModuleRef>> = FxHashMap::default();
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
            run.steps(c, u, |w| !is_blocked(w), &mut steps, named.as_deref_mut());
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

    Some(GroupWalk { state, out_edges })
}

/// Mark `allow-imports` entries naming the steps in `named` where the `bare` walk past the step
/// reaches a breach, sharing `dead` sets and witness chains across all importers in group `P`.
#[allow(clippy::too_many_arguments)]
fn mark_group_named(
    run: &Run<'_, '_, '_>,
    c: usize,
    holders: &Holders,
    blocked: &[ModuleRef],
    group_importers: &[u32],
    walk: &GroupWalk,
    named: &NamedSteps<'_>,
    past: &PastCuts<'_>,
) {
    if named.is_empty() {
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
    let mut group_chains = GroupChains::default();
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
                                    group_chains: &mut GroupChains|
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
                } else if {
                    group_chains.try_import_past(k, past, blocked);
                    group_chains.chains.get(&k).is_some_and(|&cid| {
                        !past
                            .chain_forest
                            .borrow()
                            .contains(cid, ModuleRef::Project(m))
                    })
                } || around_holders(k)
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
                        .all(|n| !group_chains.chains.contains_key(n))
                    {
                        group_chains.record_path(&path_nodes, holders, past);
                    }
                    true
                }
            })
            .open_means(true);
        self_verdict.insert((m, w), res);
        res
    };

    // Per-target reverse-reachability verdicts for `ReachingSet::Many` reduced-DAG searches:
    // `Some(m)` means importer `m` reaches the node and is valid for `w`; `None` means no
    // importer in `group_importers` reaching the node is valid for `w`.
    let mut rev_for_w: FxHashMap<ModuleRef, FxHashMap<ModuleRef, Option<u32>>> =
        FxHashMap::default();
    // Pair- and target-independent exact reaching-importer summaries computed lazily by SCC on
    // `rev`, collapsing `One(m)` and `Exact` predecessors once into each `ManyNode::direct` list
    // so shared fan-in hubs are never rescanned across witness pairs or targets.
    let mut reaching_cache: FxHashMap<ModuleRef, ReachingSet> = FxHashMap::default();
    let mut rev_queue: VecDeque<Arc<ManyNode>> = VecDeque::new();
    let mut rev_seen: FxHashSet<ModuleRef> = FxHashSet::default();
    let mut rev_parent: FxHashMap<ModuleRef, ModuleRef> = FxHashMap::default();

    // Memoize the winning importer per `(from, to)` within this group so repeated aliases of the
    // same named import (`from a import X as x_i`) never re-run the reverse BFS or self search.
    let mut named_verdict: FxHashMap<(u32, ModuleRef), Option<u32>> = FxHashMap::default();

    for (from, to, taken) in named.iter() {
        let marked_by = if let Some(&cached) = named_verdict.get(&(from, to)) {
            cached
        } else {
            let reached_from = walk.state[&ModuleRef::Project(from)];
            // First check whether `from` is itself an importer in this group whose own direct
            // import of `to` breaks `bare` (e.g. `<private>` or `entry-packages`).
            let mut marked_by: Option<u32> = None;
            if group_importers.binary_search(&from).is_ok() {
                let importer = run.importer(from);
                let own_breaks = (graph.parents(to).into_iter().chain([to]))
                    .filter(|&w| !graph.holds(w, from))
                    .any(|w| bare.disallows(c, w, Some(importer)));
                if own_breaks {
                    marked_by = Some(from);
                }
            }

            if marked_by.is_none() {
                'targets: for w in graph.parents(to).into_iter().chain([to]) {
                    if is_blocked(w) || !bare.enters(c, w) {
                        continue;
                    }
                    let Some(witness_m) = reached_from.other_than(w) else {
                        // Only `w` itself reaches `from`, and `w` holds itself.
                        continue;
                    };
                    if !anywhere(w) || group_dead.contains(&w) {
                        continue;
                    }
                    group_chains.try_import_past(w, past, blocked);

                    // When only one importer reaches `from`, check cached chains that avoid it
                    // and otherwise search avoiding it directly so its own outgoing edges are
                    // never expanded in a group BFS.
                    let ReachedBy::Many(m1, m2) = reached_from else {
                        let m_ref = ModuleRef::Project(witness_m);
                        let cached_ok = group_chains.chains.get(&w).is_some_and(|&chain_id| {
                            !past.chain_forest.borrow().contains(chain_id, m_ref)
                        });
                        if cached_ok
                            || search_avoiding_self(
                                w,
                                witness_m,
                                &mut group_dead,
                                &mut group_chains,
                            )
                        {
                            marked_by = Some(witness_m);
                            break 'targets;
                        }
                        continue;
                    };

                    let has_chain = if group_chains.chains.contains_key(&w) {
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
                                } else if {
                                    group_chains.try_import_past(k, past, blocked);
                                    group_chains.chains.contains_key(&k)
                                } || around_holders(k)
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
                                group_chains.record_path(&path_nodes, holders, past);
                                true
                            }
                        })
                    };
                    let found_m = has_chain
                        .map(|yes| {
                            if !yes {
                                return None;
                            }
                            let chain_id = group_chains.chains[&w];
                            let mut candidates: Vec<u32> = Vec::with_capacity(2);
                            candidates.push(witness_m);
                            let other = if witness_m == m1 { m2 } else { m1 };
                            if ModuleRef::Project(other) != w {
                                candidates.push(other);
                            }
                            if let Some(&m) = candidates.iter().find(|&&m| {
                                !past
                                    .chain_forest
                                    .borrow()
                                    .contains(chain_id, ModuleRef::Project(m))
                            }) {
                                return Some(m);
                            }
                            if let Some(&m) = candidates.iter().find(|&&m| {
                                search_avoiding_self(w, m, &mut group_dead, &mut group_chains)
                            }) {
                                return Some(m);
                            }
                            // Both recorded witnesses lie on `chain` and failed `search_avoiding_self`:
                            // when the group has more than these two importers, consult the exact
                            // pair- and target-independent reaching-importer set of `from`, falling
                            // back to a per-target reverse BFS only when more than `REACHING_CAP`
                            // importers reach `from` and every sampled importer is blocked.
                            if group_importers.len() <= 2 {
                                return None;
                            }
                            let rev = rev_edges.get_or_init(|| reverse_graph(&walk.out_edges));
                            let gset =
                                group_set.get_or_init(|| group_importers.iter().copied().collect());
                            let from_ref = ModuleRef::Project(from);
                            let mut third_viable = |m: u32,
                                                    group_dead: &mut FxHashSet<ModuleRef>,
                                                    group_chains: &mut GroupChains|
                             -> bool {
                                let mr = ModuleRef::Project(m);
                                m != m1
                                    && m != m2
                                    && mr != w
                                    && (!past.chain_forest.borrow().contains(chain_id, mr)
                                        || search_avoiding_self(w, m, group_dead, group_chains))
                            };
                            compute_reaching(
                                from_ref,
                                rev,
                                walk,
                                gset,
                                &mut reaching_cache,
                                &past.budget,
                            )
                            .map(|reaching| match reaching {
                                ReachingSet::Exact(imps) => imps
                                    .iter()
                                    .copied()
                                    .find(|&m| third_viable(m, &mut group_dead, &mut group_chains)),
                                ReachingSet::Many(start_node) => {
                                    let start_rep = start_node.rep;
                                    rev_queue.clear();
                                    rev_seen.clear();
                                    rev_parent.clear();
                                    rev_seen.insert(start_rep);
                                    rev_queue.push_back(start_node);
                                    let mut rev_found: Option<(u32, ModuleRef)> = None;
                                    'rev_bfs: while !past.budget.spent()
                                        && let Some(node) = rev_queue.pop_front()
                                    {
                                        let k = node.rep;
                                        if let Some(&cached) =
                                            rev_for_w.get(&w).and_then(|map| map.get(&k))
                                        {
                                            if let Some(m) = cached {
                                                rev_found = Some((m, k));
                                                break 'rev_bfs;
                                            }
                                            continue;
                                        }
                                        if let Some(&m) = node
                                            .direct
                                            .iter()
                                            .take_while(|_| past.budget.take(1))
                                            .find(|&&m| {
                                                third_viable(m, &mut group_dead, &mut group_chains)
                                            })
                                        {
                                            rev_found = Some((m, k));
                                            break 'rev_bfs;
                                        }
                                        for pred in node
                                            .many_preds
                                            .iter()
                                            .take_while(|_| past.budget.take(1))
                                        {
                                            if rev_seen.insert(pred.rep) {
                                                rev_parent.insert(pred.rep, k);
                                                rev_queue.push_back(Arc::clone(pred));
                                            }
                                        }
                                    }
                                    if let Some((m, at_start)) = rev_found {
                                        let w_cache = rev_for_w.entry(w).or_default();
                                        let mut at = at_start;
                                        loop {
                                            w_cache.insert(at, Some(m));
                                            if at == start_rep {
                                                break;
                                            }
                                            at = rev_parent[&at];
                                        }
                                        return Some(m);
                                    }
                                    let w_cache = rev_for_w.entry(w).or_default();
                                    for node in
                                        rev_seen.drain().take_while(|_| !past.budget.spent())
                                    {
                                        w_cache.insert(node, None);
                                    }
                                    past.budget.spent().then_some(witness_m)
                                }
                            })
                            .open_means(Some(witness_m))
                        })
                        .open_means(Some(witness_m));
                    if let Some(m) = found_m {
                        marked_by = Some(m);
                        break 'targets;
                    }
                }
            }

            named_verdict.insert((from, to), marked_by);
            marked_by
        };

        if let Some(attr_m) = marked_by {
            let _judging = Judging::file(graph.path(attr_m));
            let mut imported = Imported::of(graph, to);
            imported.taken = Some(taken);
            run.contracts.naming(c, imported).for_each(|p| marks.set(p));
        }
    }
}

/// Cap on exact per-node reaching-importer sets collapsed into a single flat list.
const REACHING_CAP: usize = 4;

/// Pair- and target-independent summary of importers in `group_importers` reaching a node in
/// `walk.out_edges`.
///
/// Every `One(m)` and `Exact` predecessor is collapsed once into `ManyNode::direct`, while `Many`
/// child SCCs are referenced as an acyclic `Arc<ManyNode>` DAG, bounding total retained memory to
/// `O(V + E)` without ever rescanning raw high-fan-in reverse edges per target.
#[derive(Clone)]
enum ReachingSet {
    /// Complete deduplicated set of reaching importers (length `<= REACHING_CAP`).
    Exact(Arc<[u32]>),
    /// Strictly more than `REACHING_CAP` importers reach this node, represented exactly as the
    /// union of `direct` across all nodes reachable in the condensed `many_preds` DAG.
    Many(Arc<ManyNode>),
}

struct ManyNode {
    rep: ModuleRef,
    direct: Arc<[u32]>,
    many_preds: Box<[Arc<ManyNode>]>,
}

/// Compute the pair- and target-independent [`ReachingSet`] for `start` and every reverse-reachable
/// `Many` SCC in `rev`, treating `ReachedBy::One(m)` nodes and already-cached nodes as leaves.
/// Returns `Answer::Open` if `budget` runs out before `start`'s SCC finishes; any child SCC that
/// finished before exhaustion remains exact in `cache`.
fn compute_reaching(
    start: ModuleRef,
    rev: &FxHashMap<ModuleRef, Vec<ModuleRef>>,
    walk: &GroupWalk,
    gset: &FxHashSet<u32>,
    cache: &mut FxHashMap<ModuleRef, ReachingSet>,
    budget: &Budget,
) -> Answer<ReachingSet> {
    if let Some(found) = cache.get(&start) {
        return Answer::Known(found.clone());
    }
    let mut index_of: FxHashMap<ModuleRef, u32> = FxHashMap::default();
    let mut lowlink: FxHashMap<ModuleRef, u32> = FxHashMap::default();
    let mut tarjan_stack: Vec<ModuleRef> = Vec::new();
    let mut next_index: u32 = 0;
    let mut dfs: Vec<(ModuleRef, usize)> = Vec::new();
    let push_node = |u: ModuleRef,
                     index_of: &mut FxHashMap<ModuleRef, u32>,
                     lowlink: &mut FxHashMap<ModuleRef, u32>,
                     tarjan_stack: &mut Vec<ModuleRef>,
                     next_index: &mut u32,
                     dfs: &mut Vec<(ModuleRef, usize)>| {
        let idx = *next_index;
        *next_index += 1;
        index_of.insert(u, idx);
        lowlink.insert(u, idx);
        tarjan_stack.push(u);
        dfs.push((u, 0));
    };

    push_node(
        start,
        &mut index_of,
        &mut lowlink,
        &mut tarjan_stack,
        &mut next_index,
        &mut dfs,
    );

    while !budget.spent()
        && let Some((u, edge_i)) = dfs.last_mut()
    {
        let u = *u;
        let preds = rev.get(&u).map(Vec::as_slice).unwrap_or(&[]);
        if *edge_i < preds.len() {
            let p = preds[*edge_i];
            *edge_i += 1;
            if !budget.take(1)
                || cache.contains_key(&p)
                || matches!(walk.state.get(&p), Some(ReachedBy::One(_)))
            {
                continue;
            }
            if let Some(&p_idx) = index_of.get(&p) {
                let u_low = lowlink.get_mut(&u).expect("visited");
                *u_low = (*u_low).min(p_idx);
            } else {
                push_node(
                    p,
                    &mut index_of,
                    &mut lowlink,
                    &mut tarjan_stack,
                    &mut next_index,
                    &mut dfs,
                );
            }
            continue;
        }
        dfs.pop();
        let u_low = lowlink[&u];
        if let Some(&(parent, _)) = dfs.last() {
            let p_low = lowlink.get_mut(&parent).expect("visited");
            *p_low = (*p_low).min(u_low);
        }
        if u_low == index_of[&u] {
            let mut scc = Vec::new();
            while let Some(v) = tarjan_stack.pop() {
                scc.push(v);
                if v == u {
                    break;
                }
            }
            let mut direct: Vec<u32> = Vec::new();
            let mut many_preds: Vec<Arc<ManyNode>> = Vec::new();
            for &v in &scc {
                if let ModuleRef::Project(m) = v
                    && gset.contains(&m)
                {
                    direct.push(m);
                }
                for &p in rev.get(&v).into_iter().flatten() {
                    if let Some(ReachedBy::One(m)) = walk.state.get(&p) {
                        direct.push(*m);
                    } else if let Some(cached) = cache.get(&p) {
                        match cached {
                            ReachingSet::Exact(s) => direct.extend_from_slice(s),
                            ReachingSet::Many(node) => many_preds.push(Arc::clone(node)),
                        }
                    }
                }
            }
            direct.sort_unstable();
            direct.dedup();
            many_preds.sort_unstable_by_key(|n| n.rep);
            many_preds.dedup_by_key(|n| n.rep);
            let set = if many_preds.is_empty() && direct.len() <= REACHING_CAP {
                ReachingSet::Exact(Arc::from(direct.as_slice()))
            } else {
                ReachingSet::Many(Arc::new(ManyNode {
                    rep: u,
                    direct: Arc::from(direct.as_slice()),
                    many_preds: many_preds.into_boxed_slice(),
                }))
            };
            for v in scc {
                cache.insert(v, set.clone());
            }
        }
    }
    (!budget.spent())
        .then(|| cache[&start].clone())
        .map_or(Answer::Open, Answer::Known)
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

/// Mark the allowances used by the checked importers in one group:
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
