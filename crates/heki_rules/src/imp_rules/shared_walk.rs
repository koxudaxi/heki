//! The walks of one `import-boundaries` contract with `reach`, from all its importers at once.
//!
//! A walk from an importer reaches every module a chain of imports leads to, nearest first, and
//! a report's chain is the one through the module that first lists the next step. Of the
//! shortest chains to a module, that is the one whose steps come first in the lists of the
//! modules along it, compared from the importer on. The modules a walk reaches lead to the
//! modules the contract reports, the targets, by the same steps whatever the importer is, so a
//! walk backwards from each target gives every module its distance to it, and an importer's chain
//! to the target takes, from each module on, the first step one nearer. Each module is reached
//! once per target instead of once per importer.
//!
//! When the reach-table budget runs out partway through the targets, the completed targets are
//! kept and a single backwards BFS from the remaining targets marks which nodes can reach any
//! incomplete target (`reaches_incomplete`); only importers that can reach an incomplete target
//! fall back to a per-importer walk.
//!
//! For `reach = "import-time"`, each completed target also builds a split-site reversed graph
//! over the nodes reaching that target and computes its post-dominator tree once via
//! [`heki_ir::walk::dominators::immediate_dominators`], giving the cut site nearest the target
//! in O(1) for every importer none of whose strict parent packages can reach the target.
//!
//! A walk never enters a module holding its importer: the importer's packages run before it. The
//! distances here are of the chains through no module holding every importer. A chain read off
//! them that enters a package of the importer (or the importer itself) is no chain of the
//! importer's walk, which may then find a longer one: that importer walks on its own.

use super::{
    CutChanges, Findings, Hop, ImportContracts, Reach, Run, cut_changes, cut_help, walks_imports,
};
use crate::{CheckContext, RuleConfigError};
use heki_effect::imports::{ImportGraph, ModuleRef, Timing};
use heki_env::EntryPlace;
use heki_ir::walk::dominators::{UNREACHED, immediate_dominators};
use heki_ir::walk::{Answer, Budget, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// A modifiable cut site (`(module_id, site_index)`) together with how it can change.
type ChosenCut = ((u32, usize), CutChanges);

/// Precomputed best modifiable cut site for every module reaching one completed target `t`
/// under `reach = "import-time"`.
struct TargetCuts {
    /// For every node `k` in `R(t)`, the cut site nearest the target that can change (if any).
    /// Key presence also answers `k ∈ R(t)` in O(1).
    best: FxHashMap<u32, Option<ChosenCut>>,
}

impl TargetCuts {
    fn contains(&self, node: u32) -> bool {
        self.best.contains_key(&node)
    }

    fn best_cut(&self, node: u32) -> Option<ChosenCut> {
        self.best.get(&node).copied().flatten()
    }
}

/// What the walks from the importers of one contract share ([`Run::judge_walks`]).
pub(super) struct SharedWalk {
    /// The modules the walks from the importers reach, the importers first.
    nodes: Vec<ModuleRef>,
    node_of: FxHashMap<ModuleRef, u32>,
    /// By node, the steps out of it ([`Run::steps`]), into no module holding every importer.
    steps: Vec<Vec<(Hop, u32)>>,
    /// The completed target nodes ([`Run::breaks_past`]), ascending by node id.
    targets: Vec<u32>,
    /// By node, each completed target it leads to, ascending by target index.
    toward: Vec<Vec<Toward>>,
    /// By node, whether any path leads to a target whose backwards walk did not complete.
    reaches_incomplete: Vec<bool>,
    /// For `reach = "import-time"`, per completed target, its precomputed post-dominator cuts.
    target_cuts: Vec<Option<TargetCuts>>,
}

/// A target a node leads to ([`SharedWalk::toward`]).
#[derive(Clone, Copy)]
struct Toward {
    /// Its index in [`SharedWalk::targets`].
    target: u32,
    /// The fewest steps from the node to it.
    distance: u32,
    /// The place in the node's steps of the first step one nearer to it (none at the target).
    step: u32,
}

impl SharedWalk {
    /// The walks of contract `c` in `run` from every module the contract judges, whatever modules
    /// a check reports on, so that `heki check` and the language server read the same answers.
    pub(super) fn of(
        run: &Run<'_, '_, '_>,
        c: usize,
        budget: &Budget,
        cut_budget: Option<&Budget>,
    ) -> Self {
        let graph = run.graph;
        let holders = run.holders(c);
        let importers = (0..graph.module_count())
            .map(ModuleRef::Project)
            .filter(|&m| run.contracts.judging(graph.name(m)).contains(&c));
        let mut nodes = Vec::new();
        let mut listed: Vec<Vec<(Hop, ModuleRef)>> = Vec::new();
        let _ = reach_breadth_first::<_, ()>(
            budget,
            importers,
            |k, next| {
                let mut steps = Vec::new();
                run.steps(c, k, |w| !holders.of_every(w), &mut steps, None);
                next.extend(steps.iter().map(|&(_, w)| w));
                listed.push(steps);
            },
            |k| {
                nodes.push(k);
                Visit::Expand
            },
        );
        let node_of: FxHashMap<ModuleRef, u32> = (nodes.iter().enumerate())
            .map(|(i, &k)| (k, i as u32))
            .collect();
        let steps: Vec<Vec<(Hop, u32)>> = (listed.into_iter())
            .map(|steps| {
                (steps.into_iter())
                    .filter_map(|(hop, w)| Some((hop, *node_of.get(&w)?)))
                    .collect()
            })
            .collect();
        // By node, the nodes with a step into it, each with the place of its first such step: a
        // module importing another in many places lists it once.
        let mut listing: Vec<Vec<(u32, u32)>> = vec![Vec::new(); nodes.len()];
        let want_cuts =
            cut_budget.is_some() && run.contracts.contracts[c].reach == Reach::ImportTime;
        // For `reach = "import-time"`, every distinct `(from_node, site_index)` entering each
        // node, so split-site post-dominator graphs only visit edges inside `R(t)`.
        let mut listing_sites: Vec<Vec<(u32, usize)>> = if want_cuts {
            vec![Vec::new(); nodes.len()]
        } else {
            Vec::new()
        };
        for (k, steps) in steps.iter().enumerate() {
            for (i, &(hop, w)) in steps.iter().enumerate() {
                let before = &mut listing[w as usize];
                if before.last().is_none_or(|&(p, _)| p as usize != k) {
                    before.push((k as u32, i as u32));
                }
                if want_cuts {
                    let sites = &mut listing_sites[w as usize];
                    let entry = (k as u32, hop.site);
                    if sites.last() != Some(&entry) {
                        sites.push(entry);
                    }
                }
            }
        }
        let mut targets: Vec<u32> = (0..nodes.len() as u32)
            .filter(|&k| {
                let k = nodes[k as usize];
                !holders.of_every(k) && run.breaks_past(c, k)
            })
            .collect();
        let mut toward: Vec<Vec<Toward>> = vec![Vec::new(); nodes.len()];
        let mut target_cuts: Vec<Option<TargetCuts>> = Vec::new();
        // By node, its distance to the target walked from and the place of its first step one
        // nearer, until the next target.
        let mut distance: Vec<(u32, u32)> = vec![(u32::MAX, u32::MAX); nodes.len()];
        let mut touched: Vec<u32> = Vec::new();
        let mut pending: Vec<(u32, Toward)> = Vec::new();
        let mut local_of: Vec<u32> = if want_cuts {
            vec![UNREACHED; nodes.len()]
        } else {
            Vec::new()
        };
        let mut completed = 0usize;
        for (t, &target) in targets.iter().enumerate() {
            touched
                .drain(..)
                .for_each(|k| distance[k as usize] = (u32::MAX, u32::MAX));
            pending.clear();
            distance[target as usize] = (0, u32::MAX);
            touched.push(target);
            let open = reach_breadth_first::<_, ()>(
                budget,
                [target],
                |k, next| {
                    let (at, step) = distance[k as usize];
                    pending.push((
                        k,
                        Toward {
                            target: t as u32,
                            distance: at,
                            step,
                        },
                    ));
                    for &(p, i) in (listing[k as usize].iter()).take_while(|_| budget.take(1)) {
                        let (d, first) = &mut distance[p as usize];
                        if *d == u32::MAX {
                            (*d, *first) = (at + 1, i);
                            touched.push(p);
                        } else if *d == at + 1 {
                            *first = (*first).min(i);
                        }
                        next.push(p);
                    }
                },
                |_| Visit::Expand,
            )
            .is_open()
                || budget.spent();
            if open {
                pending.clear();
                break;
            }
            for (k, entry) in pending.drain(..) {
                toward[k as usize].push(entry);
            }
            if want_cuts {
                let cut_budget = cut_budget.expect("want_cuts requires cut_budget");
                target_cuts.push(build_target_cuts(
                    run,
                    &nodes,
                    &listing_sites,
                    target,
                    &touched,
                    &mut local_of,
                    cut_budget,
                ));
            }
            completed = t + 1;
        }
        // One multi-source backwards BFS from any incomplete targets identifies which importers
        // must fall back to per-importer walks; all other importers still use the completed
        // reach tables.
        let mut reaches_incomplete = vec![false; nodes.len()];
        if completed < targets.len() {
            let mut queue: VecDeque<u32> = VecDeque::new();
            for &t in &targets[completed..] {
                if !reaches_incomplete[t as usize] {
                    reaches_incomplete[t as usize] = true;
                    queue.push_back(t);
                }
            }
            while let Some(k) = queue.pop_front() {
                for &(p, _) in &listing[k as usize] {
                    if !reaches_incomplete[p as usize] {
                        reaches_incomplete[p as usize] = true;
                        queue.push_back(p);
                    }
                }
            }
        }
        targets.truncate(completed);
        Self {
            nodes,
            node_of,
            steps,
            targets,
            toward,
            reaches_incomplete,
            target_cuts,
        }
    }

    /// What node `k` knows of target `t`, when it leads there.
    fn toward(&self, k: u32, t: u32) -> Option<Toward> {
        let found = &self.toward[k as usize];
        let at = found
            .binary_search_by_key(&t, |toward| toward.target)
            .ok()?;
        Some(found[at])
    }

    /// Precomputed cut help for importer `m` reaching `module` along `hops` under
    /// `reach = "import-time"`.
    ///
    /// Returns `Some(help)` when the shared post-dominator table decides the cut (including
    /// `Some(None)` when no modifiable cut exists), or `None` when the caller must fall back
    /// to `run.cut` (a strict parent package of `m` is in `R(t)`, the target has no cut table,
    /// or `module` is not a shared target).
    pub(super) fn cut_for(
        &self,
        run: &Run<'_, '_, '_>,
        c: usize,
        m: u32,
        module: ModuleRef,
        hops: &[(Hop, ModuleRef)],
    ) -> Option<Option<String>> {
        if run.contracts.contracts[c].reach != Reach::ImportTime {
            return Some(None);
        }
        let target_node = *self.node_of.get(&module)?;
        let t = self.targets.binary_search(&target_node).ok()?;
        let tc = self.target_cuts.get(t)?.as_ref()?;
        let graph = run.graph;
        let importer_ref = ModuleRef::Project(m);
        // If any strict parent package of `m` can reach `target`, removing it for `m`'s own walk
        // could expose a cut that is not a cut in `R(t)`: fall back to `run.cut`.
        for h in graph.parents(importer_ref) {
            if self.node_of.get(&h).is_some_and(|&hn| tc.contains(hn)) {
                return None;
            }
        }
        let start = *self.node_of.get(&importer_ref)?;
        let Some(chosen) = tc.best_cut(start) else {
            return Some(None);
        };
        let reported = (m, hops.first()?.0.site);
        let importer = graph.name(importer_ref);
        let reached = graph.name(module);
        let what = format!("chain of imports from `{importer}` to `{reached}`");
        Some(Some(cut_help(graph, chosen, reported, &what)))
    }

    /// Judge contract `c` in `run` on the importer `m` as its walk ([`Run::walk`]) does, its
    /// findings as `findings` says, spending `budget` on the importer and the modules its chains
    /// pass. `false` when `budget` ran out.
    pub(super) fn judge(
        &self,
        run: &mut Run<'_, '_, '_>,
        c: usize,
        m: u32,
        budget: &Budget,
        findings: Findings<'_>,
    ) -> bool {
        if budget.spent() {
            return false;
        }
        let graph = run.graph;
        let importer = ModuleRef::Project(m);
        let held = |k: u32| graph.holds(self.nodes[k as usize], m);
        let start = self.node_of[&importer];
        if self.reaches_incomplete[start as usize] {
            return run.walk(c, m, budget, findings);
        }
        // The importer's first step into each module, with its place in the list: what its own
        // walk takes first.
        let mut listed: FxHashSet<u32> = FxHashSet::default();
        let own: Vec<(usize, Hop, u32)> = (self.steps[start as usize].iter().enumerate())
            .filter(|&(_, &(_, w))| !held(w) && listed.insert(w))
            .map(|(i, &(hop, w))| (i, hop, w))
            .collect();
        // The fewest steps from the importer to each target it leads to, with the first of its
        // steps one nearer.
        let mut fewest: FxHashMap<u32, (u32, usize)> = FxHashMap::default();
        for (o, &(_, _, w)) in own.iter().enumerate() {
            for toward in &self.toward[w as usize] {
                let found = (toward.distance + 1, o);
                let fewest = fewest.entry(toward.target).or_insert(found);
                *fewest = (*fewest).min(found);
            }
        }
        // Each module the importer's walk reaches that it judges.
        let mut reached: Vec<Reached> = (own.iter())
            .map(|&(i, hop, w)| {
                let module = self.nodes[w as usize];
                Reached {
                    distance: 1,
                    places: vec![i],
                    module,
                    hops: vec![(hop, module)],
                }
            })
            .collect();
        let mut targets: Vec<(u32, (u32, usize))> = fewest.into_iter().collect();
        targets.sort_unstable_by_key(|&(t, _)| t);
        // The modules the chains pass, the importer's own steps first.
        let mut passed = listed.clone();
        for (t, (distance, o)) in targets {
            // A walk enters no module holding its importer, so a target holding it is not
            // reached, and a target one step away is among the importer's own steps.
            if distance == 1 || held(self.targets[t as usize]) {
                continue;
            }
            let Some(chain) = self.chain(own[o], (t, distance), &held, &mut passed) else {
                return run.walk(c, m, budget, findings);
            };
            reached.push(chain);
        }
        // The importer's own walk would take a step for it and for each module the chains pass,
        // and more: the importers judged are at least those such walks judge in the budget.
        if !budget.take(1 + passed.len()) {
            return false;
        }
        let Findings::Reported(cut_budget) = findings else {
            return true;
        };
        // In the order the walk reaches them.
        reached.sort_by(|a, b| (a.distance, &a.places).cmp(&(b.distance, &b.places)));
        let order: Vec<ModuleRef> = std::iter::once(importer)
            .chain(reached.iter().map(|r| r.module))
            .collect();
        let hops: FxHashMap<ModuleRef, &[(Hop, ModuleRef)]> = (reached.iter())
            .map(|r| (r.module, r.hops.as_slice()))
            .collect();
        let hops_to = |module: ModuleRef| hops.get(&module).map_or(Vec::new(), |h| h.to_vec());
        let listed_by_m =
            |module: ModuleRef| (self.node_of.get(&module)).is_some_and(|k| listed.contains(k));
        run.report_reached(
            c,
            m,
            &order,
            (&listed_by_m, &hops_to),
            cut_budget,
            Some(self),
        );
        true
    }

    /// Target `t`, `d` steps away from the importer whose first step one nearer to it is `first`
    /// (its place in the importer's steps, its hop and the node it enters), with the chain of the
    /// importer's walk to it: from each module on, the first step one nearer to it, each module
    /// it passes added to `passed`. `None` when it enters a module `held` (the importer or a
    /// package of it): no chain of the importer's walk.
    fn chain(
        &self,
        (i, hop, first): (usize, Hop, u32),
        (t, d): (u32, u32),
        held: &dyn Fn(u32) -> bool,
        passed: &mut FxHashSet<u32>,
    ) -> Option<Reached> {
        let (mut places, mut hops) = (vec![i], vec![(hop, self.nodes[first as usize])]);
        let target = self.targets[t as usize];
        let mut at = first;
        while at != target {
            let toward = self
                .toward(at, t)
                .expect("a module of a chain leads to its target");
            let step = toward.step as usize;
            let (hop, w) = self.steps[at as usize][step];
            if held(w) {
                return None;
            }
            passed.insert(w);
            places.push(step);
            hops.push((hop, self.nodes[w as usize]));
            at = w;
        }
        Some(Reached {
            distance: d,
            places,
            module: self.nodes[target as usize],
            hops,
        })
    }
}

/// Build the split-site reversed graph `R_rev(target)` over `touched` (`R(target)`) and compute
/// `best_cut[node]` in one top-down pass over its post-dominator tree.
fn build_target_cuts(
    run: &Run<'_, '_, '_>,
    nodes: &[ModuleRef],
    listing_sites: &[Vec<(u32, usize)>],
    target: u32,
    touched: &[u32],
    local_of: &mut [u32],
    cut_budget: &Budget,
) -> Option<TargetCuts> {
    if cut_budget.spent() {
        return None;
    }
    let num_mods = touched.len();
    debug_assert_eq!(touched.first().copied(), Some(target));
    for (idx, &k) in touched.iter().enumerate() {
        local_of[k as usize] = idx as u32;
    }

    let mut preds: Vec<Vec<u32>> = vec![Vec::new(); num_mods];
    let mut site_map: FxHashMap<(u32, usize), u32> = FxHashMap::default();
    let mut site_nodes: Vec<(u32, usize)> = Vec::new();

    for (w_local, &w_global) in touched.iter().enumerate() {
        for &(u_global, site_idx) in &listing_sites[w_global as usize] {
            if u_global == target {
                continue;
            }
            let u_local = local_of[u_global as usize];
            debug_assert_ne!(u_local, UNREACHED);
            let s_id = *site_map.entry((u_local, site_idx)).or_insert_with(|| {
                let id = preds.len() as u32;
                preds.push(Vec::new());
                site_nodes.push((u_global, site_idx));
                // Forward `u -> s(u, j)` reverses to `s(u, j) -> u`.
                preds[u_local as usize].push(id);
                id
            });
            // Forward `s(u, j) -> w` reverses to `w -> s(u, j)`.
            preds[s_id as usize].push(w_local as u32);
        }
    }

    for &k in touched {
        local_of[k as usize] = UNREACHED;
    }

    // `Answer::Open` means the cut budget ran out: omit precomputed cuts for this target so the
    // caller falls back to reporting without a cut suggestion.
    let Answer::Known(idom) = immediate_dominators(&preds, cut_budget) else {
        return None;
    };
    let total = idom.len();
    let mut first_child = vec![UNREACHED; total];
    let mut next_sibling = vec![UNREACHED; total];
    for (x, &parent) in idom.iter().enumerate().skip(1) {
        if parent != UNREACHED && parent as usize != x {
            next_sibling[x] = first_child[parent as usize];
            first_child[parent as usize] = x as u32;
        }
    }

    // Top-down pass over the post-dominator tree rooted at `0` (`target`): the first modifiable
    // site node on the path from `target` down to `node` is the cut nearest the target.
    let graph = run.graph;
    let mut best_local: Vec<Option<ChosenCut>> = vec![None; total];
    let mut stack: Vec<u32> = Vec::with_capacity(total.min(64));
    stack.push(0);
    while let Some(parent) = stack.pop() {
        let inherited = best_local[parent as usize];
        let mut child = first_child[parent as usize];
        while child != UNREACHED {
            let c_idx = child as usize;
            best_local[c_idx] = inherited.or_else(|| {
                if c_idx >= num_mods {
                    let (u_global, site_idx) = site_nodes[c_idx - num_mods];
                    let u_proj = nodes[u_global as usize]
                        .project()
                        .expect("only project modules have import sites");
                    let (site, _) = &graph.sites(u_proj).expect("a cut is at a site")[site_idx];
                    let elsewhere =
                        (site.binds.as_deref()).and_then(|name| graph.read_elsewhere(u_proj, name));
                    cut_changes(run.cx, site, elsewhere, |t| t == Timing::Body)
                        .map(|changes| ((u_proj, site_idx), changes))
                } else {
                    None
                }
            });
            stack.push(child);
            child = next_sibling[c_idx];
        }
    }

    let mut best = FxHashMap::with_capacity_and_hasher(num_mods, Default::default());
    for (idx, &k) in touched.iter().enumerate() {
        best.insert(k, best_local[idx]);
    }
    Some(TargetCuts { best })
}

/// A module the walk from an importer reaches that it judges ([`SharedWalk::judge`]).
struct Reached {
    distance: u32,
    /// The place of each step of its chain in the list of the module it leaves: of the shortest
    /// chains, the walk takes the one whose places come first.
    places: Vec<usize>,
    module: ModuleRef,
    /// The hops of its chain, each with the module it enters.
    hops: Vec<(Hop, ModuleRef)>,
}

/// The most importers left that a warning names.
const MAX_NAMED_LEFT: usize = 3;

/// An `import-boundaries` contract with `reach` whose walks ran out of their budget before they
/// judged every importer: the importers left get no report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnjudgedImporters {
    /// The contract as messages name it ([`heki_env::contract_label`]).
    pub contract: String,
    /// Where the contract's table is defined.
    pub contract_at: Option<EntryPlace>,
    /// The importers judged before the walks reached their budget, in module order.
    pub judged: Vec<String>,
    /// The importers left unjudged, in module order.
    pub left: Vec<String>,
}

impl UnjudgedImporters {
    /// The warning in one line, counting every importer of the contract.
    pub fn message(&self) -> String {
        self.message_for(|_| true)
            .expect("an unjudged contract has at least one importer left")
    }

    /// The warning in one line, counting only importers accepted by `counted` (`None` when none of
    /// the left importers is accepted).
    pub fn message_for(&self, counted: impl Fn(&str) -> bool) -> Option<String> {
        let mut left = 0usize;
        let mut named: Vec<String> = Vec::new();
        for m in &self.left {
            if !counted(m) {
                continue;
            }
            left += 1;
            if named.len() < MAX_NAMED_LEFT {
                named.push(format!("`{m}`"));
            }
        }
        if left == 0 {
            return None;
        }
        if left > named.len() {
            named.push("...".to_owned());
        }
        let judged = self.judged.iter().filter(|m| counted(m)).count();
        Some(format!(
            "{} judged {} of its {} importers before its walks reached their budget: the {} left ({}) get no report",
            self.contract,
            judged,
            judged + left,
            left,
            named.join(", ")
        ))
    }

    /// Warnings for `unjudged`, scoped to `reported` files of `project` (including unread and
    /// unparsed files, matching `ImportGraph`'s `module_precedence` ownership) when `Some`, or
    /// counting every importer of each contract when `None`.
    pub fn messages_for_project<'a, T, C>(
        unjudged: &'a [Self],
        project: &'a crate::project::Project<T, C>,
        reported: Option<&FxHashSet<std::path::PathBuf>>,
    ) -> Vec<(Option<&'a EntryPlace>, String)> {
        let files = (project.files.iter())
            .map(|f| (f.path.as_path(), f.module_name.as_str()))
            .chain((project.unread.iter()).map(|u| (u.path.as_path(), u.module_name.as_str())));
        Self::messages_for(unjudged, files, reported)
    }

    /// Warnings for `unjudged`, scoped to `reported` files when `Some` (matching `ImportGraph`'s
    /// `module_precedence` ownership), or counting every importer of each contract when `None`.
    pub fn messages_for<'a>(
        unjudged: &'a [Self],
        files: impl IntoIterator<Item = (&'a std::path::Path, &'a str)>,
        reported: Option<&FxHashSet<std::path::PathBuf>>,
    ) -> Vec<(Option<&'a EntryPlace>, String)> {
        if unjudged.is_empty() {
            return Vec::new();
        }
        let modules = reported.map(|only| reported_modules(files, |p| only.contains(p)));
        unjudged
            .iter()
            .filter_map(|u| {
                let msg = match &modules {
                    Some(modules) => u.message_for(|m| modules.contains(m))?,
                    None => u.message(),
                };
                Some((u.contract_at.as_ref(), msg))
            })
            .collect()
    }
}

/// The module names whose owning file (`heki_effect::module_precedence`, matching `ImportGraph`)
/// satisfies `reported`.
fn reported_modules<'a>(
    files: impl IntoIterator<Item = (&'a std::path::Path, &'a str)>,
    reported: impl Fn(&std::path::Path) -> bool,
) -> FxHashSet<&'a str> {
    let mut files: Vec<(&'a std::path::Path, &'a str)> = files
        .into_iter()
        .filter(|(_, module)| !module.is_empty())
        .collect();
    files.sort_by(|a, b| {
        heki_effect::module_precedence(a.0).cmp(&heki_effect::module_precedence(b.0))
    });
    let owners: FxHashMap<&'a str, &'a std::path::Path> =
        files.into_iter().map(|(p, m)| (m, p)).collect();
    owners
        .into_iter()
        .filter_map(|(module, path)| reported(path).then_some(module))
        .collect()
}

/// The `import-boundaries` contracts with `reach` that leave importers unjudged in the project
/// `cx` indexes, as a check of every file walks them.
pub(crate) fn unjudged_importers(
    cx: &CheckContext<'_>,
) -> Result<Vec<UnjudgedImporters>, RuleConfigError> {
    if !walks_imports(cx.config, cx.selection) {
        return Ok(Vec::new());
    }
    let rules = &cx.config.import_boundaries;
    let contracts = ImportContracts::new(cx.config, None, Some(cx.decls))?;
    let graph = ImportGraph::build(cx.index.files.values(), cx.decls);
    let end = graph.module_count();
    let mut run = Run {
        cx,
        contracts: &contracts,
        graph: &graph,
        out: &mut Vec::new(),
    };
    let mut found: Vec<UnjudgedImporters> = Vec::new();
    let mut table = None;
    for (c, contract) in contracts.contracts.iter().enumerate() {
        if contract.reach == Reach::Statement {
            continue;
        }
        let (judged, left) = run.judge_walks(c, end, &|_| false, false);
        let names = |ms: Vec<u32>| -> Vec<String> {
            ms.into_iter()
                .map(|m| graph.name(ModuleRef::Project(m)).to_owned())
                .collect()
        };
        // The layers of a table are one contract to its reader.
        if table.replace(contract.rule) == Some(contract.rule)
            && let Some(before) = found.last_mut()
        {
            before.judged.extend(names(judged));
            before.left.extend(names(left));
            continue;
        }
        found.push(UnjudgedImporters {
            contract: format!(
                "the `import-boundaries` contract {}",
                (cx.config.sources).label(
                    "import-boundaries",
                    contract.rule,
                    &rules[contract.rule].name
                )
            ),
            contract_at: (cx
                .config
                .sources
                .contract("import-boundaries", contract.rule))
            .map(|at| at.place.clone()),
            judged: names(judged),
            left: names(left),
        });
    }
    found.retain(|contract| !contract.left.is_empty());
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn messages_for_scopes_counts_and_respects_module_precedence() {
        let entry = UnjudgedImporters {
            contract: "the `import-boundaries` contract `no-json`".to_owned(),
            contract_at: None,
            judged: vec!["c.m0".to_owned(), "c.m1".to_owned()],
            left: vec![
                "c.m2".to_owned(),
                "c.m3".to_owned(),
                "c.m4".to_owned(),
                "c.m5".to_owned(),
            ],
        };
        let files = [
            (Path::new("c/m0.py"), "c.m0"),
            (Path::new("c/m1.py"), "c.m1"),
            (Path::new("c/m2.py"), "c.m2"),
            (Path::new("c/m2/__init__.py"), "c.m2"),
            (Path::new("c/m3.py"), "c.m3"),
            (Path::new("c/m4.py"), "c.m4"),
            (Path::new("c/m5.py"), "c.m5"),
            (Path::new("script.py"), ""),
        ];
        let entries = [entry];
        // Whole project (None): all importers counted, ellipsis after 3 left.
        let all = UnjudgedImporters::messages_for(&entries, files, None);
        assert_eq!(all.len(), 1);
        assert_eq!(
            all[0].1,
            "the `import-boundaries` contract `no-json` judged 2 of its 6 importers before its walks reached their budget: the 4 left (`c.m2`, `c.m3`, `c.m4`, ...) get no report"
        );
        // Only a judged importer reported: no warning.
        let judged_only = FxHashSet::from_iter([PathBuf::from("c/m0.py")]);
        assert!(UnjudgedImporters::messages_for(&entries, files, Some(&judged_only)).is_empty());
        // Shadowed file `c/m2.py` does not own `c.m2` when `c/m2/__init__.py` exists.
        let shadowed = FxHashSet::from_iter([PathBuf::from("c/m2.py")]);
        assert!(UnjudgedImporters::messages_for(&entries, files, Some(&shadowed)).is_empty());
        // Owner `c/m2/__init__.py` + judged `c/m0.py`: 1 of 2 judged, 1 left (`c.m2`).
        let mixed =
            FxHashSet::from_iter([PathBuf::from("c/m0.py"), PathBuf::from("c/m2/__init__.py")]);
        let scoped = UnjudgedImporters::messages_for(&entries, files, Some(&mixed));
        assert_eq!(scoped.len(), 1);
        assert_eq!(
            scoped[0].1,
            "the `import-boundaries` contract `no-json` judged 1 of its 2 importers before its walks reached their budget: the 1 left (`c.m2`) get no report"
        );
    }
}
