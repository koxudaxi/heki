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

use super::graphs::JudgedGraphs;
use super::{
    CutChanges, Findings, Holders, Hop, ImportContracts, Reach, Run, cut_changes, cut_help,
    walks_imports,
};
use crate::project::{Indexed, rel_posix};
use crate::{CheckContext, RuleConfigError};
use heki_effect::imports::{ImportGraph, ModuleRef, Timing};
use heki_env::{EntryPlace, ImportExclusion};
use heki_ir::walk::dominators::{UNREACHED, immediate_dominators};
use heki_ir::walk::{Answer, Budget, Closure, Join, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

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

/// The modules holding every importer of a contract ([`Holders`]), which its walks do not enter:
/// packages around them all, or the one importer.
#[derive(Clone)]
struct AroundAll(Vec<u32>);

impl AroundAll {
    fn of(graph: &ImportGraph<'_>, importers: &[u32]) -> Self {
        let holders = Holders::of(graph, importers);
        let every = (holders.0.iter()).filter(|&(_, &held)| held == holders.1);
        Self(every.map(|(&h, _)| h).collect())
    }

    fn holds(&self, k: ModuleRef) -> bool {
        k.project().is_some_and(|k| self.0.contains(&k))
    }
}

/// How far the walks from the importers of a contract go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaching {
    /// To every module they load.
    All,
    /// To the modules of their own imports.
    Own,
}

/// What the walks from the importers of one contract share, or of several that differ in their
/// importers alone ([`ContractWalks`]).
pub(super) struct SharedWalk {
    around: AroundAll,
    /// Whether the budgets sufficed for every target and its cuts.
    complete: bool,
    /// The modules the reports take ([`Self::trimmed`]), in the order the walks from the importers
    /// reach them.
    nodes: Vec<ModuleRef>,
    node_of: FxHashMap<ModuleRef, u32>,
    /// By node, the steps out of it into no module holding every importer: of an importer all of
    /// them, of another module those into a module that leads to a target.
    steps: Vec<Vec<Step>>,
    /// The completed target nodes ([`Run::breaks_past`]), ascending by node id; [`UNREACHED`] one
    /// that only importers walking on their own lead to.
    targets: Vec<u32>,
    /// By node, each completed target it leads to, ascending by target index.
    toward: Vec<Vec<Toward>>,
    /// By node, whether any path leads to a target whose backwards walk did not complete.
    reaches_incomplete: Vec<bool>,
    /// For `reach = "import-time"`, per completed target, its precomputed post-dominator cuts.
    target_cuts: Vec<Option<TargetCuts>>,
}

/// The first of a module's steps ([`Run::steps`]) into another.
#[derive(Clone, Copy)]
struct Step {
    /// Its place among them.
    place: u32,
    hop: Hop,
    /// The module it enters.
    node: u32,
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
    /// The walks of contract `c` in `run` from every module it judges, `importers`, whatever
    /// modules a check reports on, so that `heki check` and the language server read the same
    /// answers.
    fn of(run: &Run<'_, '_, '_>, c: usize, importers: &[u32], need_cuts: bool) -> Self {
        let around = AroundAll::of(run.graph, importers);
        Self::reaching(Reaching::All, run, c, (around, importers), need_cuts)
    }

    /// [`Self::of`], as far as `reaching` says, entering none of `around`.
    fn reaching(
        reaching: Reaching,
        run: &Run<'_, '_, '_>,
        c: usize,
        (around, importers): (AroundAll, &[u32]),
        need_cuts: bool,
    ) -> Self {
        let graph = run.graph;
        let budget = &graph.budget("import_reach_tables");
        let want_cuts = need_cuts && run.contracts.contracts[c].reach == Reach::ImportTime;
        let cut_budget = want_cuts.then(|| graph.budget("import_cut_tables"));
        let mut nodes = Vec::new();
        let mut listed: Vec<Vec<(Hop, ModuleRef)>> = Vec::new();
        let _ = reach_breadth_first::<_, ()>(
            budget,
            importers.iter().copied().map(ModuleRef::Project),
            |k, next| {
                let mut steps = Vec::new();
                run.steps(c, k, |w| !around.holds(w), &mut steps, None);
                next.extend(steps.iter().map(|&(_, w)| w));
                listed.push(steps);
            },
            |k| {
                nodes.push(k);
                if reaching == Reaching::All || nodes.len() <= importers.len() {
                    Visit::Expand
                } else {
                    Visit::Prune
                }
            },
        );
        listed.resize_with(nodes.len(), Vec::new);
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
                !around.holds(k) && run.breaks_past(c, k)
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
            if let Some(cut_budget) = &cut_budget {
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
        let complete = !budget.spent() && target_cuts.iter().all(Option::is_some);
        targets.truncate(completed);
        targets.shrink_to_fit();
        let walk = Self {
            around,
            complete,
            nodes,
            node_of,
            steps: Vec::new(),
            targets,
            toward,
            reaches_incomplete,
            target_cuts,
        };
        walk.trimmed(importers, &steps)
    }

    /// The walks, whose modules have the steps `listed`, with the modules their reports take alone:
    /// the `importers`, the modules these step into, and the modules that lead them to a target.
    /// Where a contract holds, that leaves out the modules it shares with others. An importer that
    /// walks on its own ([`Self::reaches_incomplete`]) takes none.
    fn trimmed(mut self, importers: &[u32], listed: &[Vec<(Hop, u32)>]) -> Self {
        let leads = |k: usize| !self.toward[k].is_empty();
        let importers: Vec<u32> = (importers.iter())
            .map(|&m| self.node_of[&ModuleRef::Project(m)])
            .collect();
        let mut kept = vec![false; self.nodes.len()];
        let mut starts = vec![false; self.nodes.len()];
        for &k in &importers {
            kept[k as usize] = true;
            starts[k as usize] = !self.reaches_incomplete[k as usize];
        }
        let _ = reach_breadth_first::<_, ()>(
            &Budget::unmetered("import_kept_modules"),
            importers.into_iter().filter(|&k| starts[k as usize]),
            |k, next| {
                for &(_, w) in &listed[k as usize] {
                    if leads(w as usize) {
                        next.push(w);
                    } else if !starts[k as usize] {
                        continue;
                    }
                    kept[w as usize] = true;
                }
            },
            |_| Visit::Expand,
        );
        // Numbered anew in the order they had, which the targets are in.
        let kept: Vec<usize> = (0..kept.len()).filter(|&k| kept[k]).collect();
        let mut number = vec![UNREACHED; self.nodes.len()];
        for (new, &k) in (0..).zip(&kept) {
            number[k] = new;
        }
        // By module, the last one whose steps into it were looked at.
        let mut entered_from = vec![usize::MAX; self.nodes.len()];
        let mut first_steps = |k: usize| -> Vec<Step> {
            ((0..).zip(&listed[k]))
                .filter(|&(_, &(_, w))| {
                    let w = w as usize;
                    let takes = (starts[k] || leads(w)) && number[w] != UNREACHED;
                    takes && std::mem::replace(&mut entered_from[w], k) != k
                })
                .map(|(place, &(hop, w))| {
                    let node = number[w as usize];
                    Step { place, hop, node }
                })
                .collect()
        };
        self.steps = kept.iter().map(|&k| first_steps(k)).collect();
        self.nodes = kept.iter().map(|&k| self.nodes[k]).collect();
        self.node_of = self.nodes.iter().copied().zip(0..).collect();
        self.toward = (kept.iter())
            .map(|&k| std::mem::take(&mut self.toward[k]))
            .collect();
        self.reaches_incomplete = (kept.iter()).map(|&k| self.reaches_incomplete[k]).collect();
        for target in &mut self.targets {
            *target = number[*target as usize];
        }
        for cuts in self.target_cuts.iter_mut().flatten() {
            let best = std::mem::take(&mut cuts.best).into_iter();
            let best = best.map(|(k, cut)| (number[k as usize], cut));
            cuts.best = best.filter(|&(k, _)| k != UNREACHED).collect();
        }
        self
    }

    /// Whether they lead to no module the contract does not allow: only the own imports of an
    /// importer can break it, by the names these give.
    fn lead_nowhere(&self) -> bool {
        self.complete && self.targets.is_empty()
    }

    /// How many modules, steps, ways to a target and cuts the walks hold.
    fn size(&self) -> usize {
        let steps: usize = self.steps.iter().map(Vec::len).sum();
        let toward: usize = self.toward.iter().map(Vec::len).sum();
        let cuts: usize = (self.target_cuts.iter().flatten())
            .map(|cuts| cuts.best.len())
            .sum();
        self.nodes.len() + steps + toward + cuts
    }

    /// Whether the walks answer for `importers`, some of those they start from, as walks from
    /// these alone would, whose chains enter no package holding them all: none here does.
    fn answers_for(&self, graph: &ImportGraph<'_>, importers: &[u32]) -> bool {
        let held = Holders::of(graph, importers);
        let leads_on = |package: ModuleRef| {
            let node = self.node_of.get(&package);
            node.is_some_and(|&k| self.toward[k as usize].iter().any(|t| t.distance > 0))
        };
        let mut packages = held.0.keys().filter(|&&h| importers != [h]);
        self.complete
            && packages.all(|&h| {
                let h = ModuleRef::Project(h);
                !held.of_every(h) || self.around.holds(h) || !leads_on(h)
            })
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
        let graph = run.graph;
        let importer_ref = ModuleRef::Project(m);
        let start = *self.node_of.get(&importer_ref)?;
        let target_node = self.node_of.get(&module)?;
        let led_to = &self.toward[start as usize];
        let at = led_to.binary_search_by_key(target_node, |to| self.targets[to.target as usize]);
        let t = led_to[at.ok()?].target as usize;
        let tc = self.target_cuts.get(t)?.as_ref()?;
        // If any strict parent package of `m` can reach `target`, removing it for `m`'s own walk
        // could expose a cut that is not a cut in `R(t)`: fall back to `run.cut`.
        for h in graph.parents(importer_ref) {
            if self.node_of.get(&h).is_some_and(|&hn| tc.contains(hn)) {
                return None;
            }
        }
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
        let graph = run.graph;
        let importer = ModuleRef::Project(m);
        let held = |k: u32| graph.holds(self.nodes[k as usize], m);
        let start = self.node_of[&importer];
        if self.reaches_incomplete[start as usize] {
            return run.walk(c, m, budget, findings);
        }
        // The importer's first step into each module: what its own walk takes first.
        let own: Vec<Step> = (self.steps[start as usize].iter().copied())
            .filter(|step| !held(step.node))
            .collect();
        let listed: FxHashSet<u32> = own.iter().map(|step| step.node).collect();
        // The fewest steps from the importer to each target it leads to, with the first of its
        // steps one nearer.
        let mut fewest: FxHashMap<u32, (u32, usize)> = FxHashMap::default();
        for (o, step) in own.iter().enumerate() {
            for toward in &self.toward[step.node as usize] {
                let found = (toward.distance + 1, o);
                let fewest = fewest.entry(toward.target).or_insert(found);
                *fewest = (*fewest).min(found);
            }
        }
        // Each module the importer's walk reaches that it judges.
        let mut reached: Vec<Reached> = (own.iter())
            .map(|step| {
                let module = self.nodes[step.node as usize];
                Reached {
                    distance: 1,
                    places: vec![step.place],
                    module,
                    hops: vec![(step.hop, module)],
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

    /// Target `t`, `d` steps away from the importer whose first step one nearer to it is `first`,
    /// with the chain of the importer's walk to it: from each module on, the first step one nearer
    /// to it, each module it passes added to `passed`. `None` when it enters a module `held` (the
    /// importer or a package of it): no chain of the importer's walk.
    fn chain(
        &self,
        first: Step,
        (t, d): (u32, u32),
        held: &dyn Fn(u32) -> bool,
        passed: &mut FxHashSet<u32>,
    ) -> Option<Reached> {
        let mut places = vec![first.place];
        let mut hops = vec![(first.hop, self.nodes[first.node as usize])];
        let target = self.targets[t as usize];
        let mut at = first.node;
        while at != target {
            let toward = self
                .toward(at, t)
                .expect("a module of a chain leads to its target");
            let steps = &self.steps[at as usize];
            let step = steps.partition_point(|step| step.place < toward.step);
            let Step { place, hop, node } = steps[step];
            if held(node) {
                return None;
            }
            passed.insert(node);
            places.push(place);
            hops.push((hop, self.nodes[node as usize]));
            at = node;
        }
        Some(Reached {
            distance: d,
            places,
            module: self.nodes[target as usize],
            hops,
        })
    }
}

impl Run<'_, '_, '_> {
    /// The contracts `walking` in groups of those that differ in their importers alone, each with
    /// every importer of the group.
    fn alike(&self, walking: &[usize], importers: &[Vec<u32>]) -> Vec<(Vec<usize>, Vec<u32>)> {
        let mut groups: BTreeMap<_, (Vec<usize>, Vec<u32>)> = BTreeMap::new();
        for &c in walking {
            let contract = &self.contracts.contracts[c];
            // No two steps of a `layers` table are alike, and each would hold the whole table.
            let key = if contract.layer.is_some() {
                (Some(c), String::new())
            } else {
                let mut rule = self.cx.config.import_boundaries[contract.rule].clone();
                (rule.name, rule.importers, rule.message) = Default::default();
                (rule.exclude).retain(|entry| matches!(entry, ImportExclusion::Pair(_)));
                (None, format!("{rule:?}"))
            };
            let (alike, all) = groups.entry(key).or_default();
            alike.push(c);
            all.extend(&importers[c]);
        }
        for (_, all) in groups.values_mut() {
            all.sort_unstable();
            all.dedup();
        }
        groups.into_values().collect()
    }
}

/// The walks of every `reach` contract over one state of the project, from every module it judges,
/// whatever modules a check reports on: made once for the checks of the state
/// ([`super::graphs::ImportTables`]), so that none walks for the importers of the others.
#[derive(Default)]
pub(crate) struct ContractWalks {
    /// The walks of the contracts that differ in their importers alone, or of one of them.
    shared: Vec<Kept>,
    /// By contract, what it takes of them.
    contracts: BTreeMap<usize, ImporterWalks>,
}

/// What a state keeps of the walks of a contract for its reports.
enum Kept {
    Walks(SharedWalk),
    /// They lead nowhere ([`SharedWalk::lead_nowhere`]): the reports on an importer take its own
    /// imports alone.
    Nowhere(AroundAll),
    /// The walks before took the room there is (`import_kept_walks`): contracts that many modules
    /// break may each hold most of the project, and are walked again for their reports.
    Nothing,
}

/// The walks from the importers of one contract.
struct ImporterWalks {
    /// Their place in [`ContractWalks::shared`].
    shared: usize,
    /// The importers, ascending: one list for the contracts that judge the same modules.
    importers: Arc<[u32]>,
    /// How many of them the walks judge before they reach the budget the contract has.
    judged: usize,
}

impl ImporterWalks {
    /// The importers judged, and after them those left.
    fn sides(&self) -> (&[u32], &[u32]) {
        self.importers.split_at(self.judged)
    }
}

impl ContractWalks {
    /// The walks of `contracts` over `graphs`, with the cuts of their reports. Without `for_reports`,
    /// only how many importers each judges: no walk is kept.
    /// Contracts that differ in their importers alone are walked once, from the importers of all.
    pub(super) fn of(
        cx: &CheckContext<'_>,
        (contracts, graphs): (&ImportContracts<'_>, &JudgedGraphs<'_>),
        for_reports: bool,
    ) -> Self {
        let run = &mut Run {
            cx,
            contracts,
            graph: graphs.analyzed(),
            out: &mut Vec::new(),
        };
        let mut importers = run.contracts.importers_in(run.graph);
        let mut walks = Self::default();
        let mut lists: FxHashSet<Arc<[u32]>> = FxHashSet::default();
        let room = for_reports.then(|| run.graph.budget("import_kept_walks"));
        let kept = |walk: SharedWalk| match &room {
            _ if walk.lead_nowhere() => Kept::Nowhere(walk.around),
            Some(room) if room.take(walk.size()) => Kept::Walks(walk),
            _ => Kept::Nothing,
        };
        for (alike, all) in run.alike(&run.contracts.walking(), &importers) {
            run.graph = graphs.for_contract(&run.contracts.contracts[alike[0]]);
            let together = SharedWalk::of(run, alike[0], &all, for_reports);
            let place = walks.shared.len();
            walks.shared.push(Kept::Nothing);
            for &c in &alike {
                let importers = std::mem::take(&mut importers[c]);
                let answers = alike.len() == 1 || together.answers_for(run.graph, &importers);
                let alone = (!answers).then(|| SharedWalk::of(run, c, &importers, for_reports));
                let walk = alone.as_ref().unwrap_or(&together);
                let budget = run.graph.budget("import_boundaries");
                let judged = (importers.iter())
                    .take_while(|&&m| walk.judge(run, c, m, &budget, Findings::Skipped));
                let judged = judged.count();
                let shared = alone.map_or(place, |alone| {
                    walks.shared.push(kept(alone));
                    walks.shared.len() - 1
                });
                let held = lists.get(importers.as_slice()).cloned();
                let importers = held.unwrap_or_else(|| importers.into());
                lists.insert(Arc::clone(&importers));
                let of_contract = ImporterWalks {
                    shared,
                    importers,
                    judged,
                };
                walks.contracts.insert(c, of_contract);
            }
            walks.shared[place] = kept(together);
        }
        walks
    }

    /// The contracts that judge one of the modules `checked`, each with every module it judges.
    pub(super) fn judging(&self, checked: &[u32]) -> Vec<(usize, &[u32])> {
        (self.contracts.iter())
            .filter(|(_, of)| in_both(&of.importers, checked).next().is_some())
            .map(|(&c, of)| (c, &of.importers[..]))
            .collect()
    }

    /// Report what the walks from the modules `checked`, ascending, reach that their contracts do
    /// not allow, `run` having the contracts and `graphs` being the ones the walks are of. An
    /// importer left past the budget gets no report.
    pub(super) fn report<'r, 'g>(
        &self,
        run: &mut Run<'r, '_, 'g>,
        graphs: &'r JudgedGraphs<'g>,
        checked: &[u32],
    ) {
        let first = run.out.len();
        let mut by_walk: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (&c, of) in &self.contracts {
            if in_both(of.sides().0, checked).next().is_some() {
                by_walk.entry(of.shared).or_default().push(c);
            }
        }
        for (place, contracts) in by_walk {
            run.graph = graphs.for_contract(&run.contracts.contracts[contracts[0]]);
            let judged = |c: &usize| &self.contracts[c].importers[..];
            let again;
            let walk = match &self.shared[place] {
                Kept::Walks(walks) => walks,
                Kept::Nowhere(around) => {
                    let own = contracts.iter().flat_map(|c| in_both(judged(c), checked));
                    let from = (around.clone(), &ascending(own)[..]);
                    again = SharedWalk::reaching(Reaching::Own, run, contracts[0], from, false);
                    &again
                }
                Kept::Nothing => {
                    let all = contracts.iter().flat_map(judged).copied();
                    again = SharedWalk::of(run, contracts[0], &ascending(all), true);
                    &again
                }
            };
            for c in contracts {
                let budget = run.graph.budget("import_boundaries");
                for m in in_both(self.contracts[&c].sides().0, checked) {
                    // One budget for the searches of an importer's reports: past it, a report has
                    // the contract's help alone.
                    let cuts = run.graph.budget("import_cuts");
                    walk.judge(run, c, m, &budget, Findings::Reported(&cuts));
                }
            }
        }
        run.out[first..].sort_by(|a, b| a.contracts.cmp(&b.contracts));
    }
}

/// `modules`, each once.
fn ascending(modules: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut modules: Vec<u32> = modules.collect();
    modules.sort_unstable();
    modules.dedup();
    modules
}

/// The modules in both `a` and `b`, each ascending, by a search in the longer one for each of the
/// shorter: a check of the whole project asks for contracts of a module each.
fn in_both<'a>(a: &'a [u32], b: &'a [u32]) -> impl Iterator<Item = u32> + 'a {
    let (few, many) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    (few.iter().copied()).filter(|m| many.binary_search(m).is_ok())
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
                    let (site, _) = graph
                        .sites(u_proj)
                        .expect("a cut is at a site")
                        .at(site_idx);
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
    places: Vec<u32>,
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
    let contracts = ImportContracts::new(cx.config, None, Some(cx.decls))?;
    let graphs = JudgedGraphs::over(ImportGraph::build(cx.index, cx.decls), cx);
    // The contracts of a table, of its layers or of the values of a name, are one to its reader: a
    // module that one of them leaves is left.
    let mut tables: BTreeMap<usize, [BTreeSet<u32>; 2]> = BTreeMap::new();
    for (c, of) in ContractWalks::of(cx, (&contracts, &graphs), false).contracts {
        let (judged, left) = of.sides();
        let rule = contracts.contracts[c].rule;
        let table = (cx.config.sources).written("import-boundaries", rule);
        let [all_judged, all_left] = tables.entry(table).or_default();
        all_judged.extend(judged);
        all_left.extend(left);
    }
    let name = |&m: &u32| graphs.analyzed().name(ModuleRef::Project(m)).to_owned();
    let written = cx.config.as_written();
    let of_table = |(table, [judged, left]): (usize, [BTreeSet<u32>; 2])| UnjudgedImporters {
        contract: format!(
            "the `import-boundaries` contract {}",
            heki_env::contract_label(&written.import_boundaries[table].name)
        ),
        contract_at: (written.sources.contract("import-boundaries", table))
            .map(|at| at.place.clone()),
        judged: judged.difference(&left).map(name).collect(),
        left: left.iter().map(name).collect(),
    };
    let found = tables.into_iter().map(of_table);
    Ok(found.filter(|contract| !contract.left.is_empty()).collect())
}

/// What one table judges in a run: its layers and the values of its names are one contract to its
/// reader.
#[derive(Default)]
pub(crate) struct Judged {
    /// How many modules it judges.
    pub modules: usize,
    /// The first file of them whose reports `per-file-ignores` hides.
    pub hidden: Option<String>,
    /// A module it does not allow that the imports the code writes lead its importers to. Where it
    /// reports none, one of them is of a package holding the importer, which no walk enters.
    pub leads_to: Option<String>,
}

/// What each table `run` declares judges, in their order.
pub(crate) fn judged(run: &Indexed) -> Result<Vec<Judged>, RuleConfigError> {
    let (env, index) = (&run.project.env, &run.index);
    let (cfg, kb, soundness) = (&env.cfg, &env.kb, &env.soundness_kb);
    let cx = CheckContext::of_declarations(cfg, kb, soundness, index, &run.decls, &run.selection);
    let contracts = ImportContracts::new(cfg, None, Some(&run.decls))?;
    let graphs = JudgedGraphs::over(ImportGraph::build(index, &run.decls), &cx);
    let graph = graphs.analyzed();
    let importers = contracts.importers_in(graph);
    let hidden: Vec<Option<String>> = (0..graph.module_count())
        .map(|m| rel_posix(graph.path(m), &env.root))
        .map(|rel| (!run.selection.is_enabled_for("IMP201", &rel)).then_some(rel))
        .collect();
    let mut run = Run {
        cx: &cx,
        contracts: &contracts,
        graph,
        out: &mut Vec::new(),
    };
    let mut leads_to = vec![None; importers.len()];
    for (alike, _) in run.alike(&contracts.walking(), &importers) {
        run.graph = graphs.for_contract(&contracts.contracts[alike[0]]);
        let (ends, budget) = (Closure::new(), graph.budget("import_written_walks"));
        for c in alike {
            let mut judged = importers[c].iter();
            leads_to[c] = judged.find_map(|&m| run.written_end((c, m), &ends, &budget));
        }
    }
    let tables = cfg.as_written().import_boundaries.iter();
    let mut tables: Vec<Judged> = tables.map(|_| Judged::default()).collect();
    for ((contract, judged), leads_to) in contracts.contracts.iter().zip(&importers).zip(leads_to) {
        let table = &mut tables[(cfg.sources).written("import-boundaries", contract.rule)];
        table.modules += judged.len();
        let mut hiding = judged.iter().filter_map(|&m| hidden[m as usize].as_ref());
        table.hidden = table.hidden.take().or_else(|| hiding.next().cloned());
        table.leads_to = table.leads_to.take().or(leads_to);
    }
    Ok(tables)
}

impl Run<'_, '_, '_> {
    /// A module that contract `c` does not allow and the module `m` leads to over the imports the
    /// code writes: an import of `a.b` is none of `a`, though Python loads it first. Contracts that
    /// differ in their importers alone share `ends`. A walk past its budget found none, as the
    /// walks of a check report nothing for the importers left.
    fn written_end(
        &self,
        (c, m): (usize, u32),
        ends: &Closure<ModuleRef, End>,
        budget: &Budget,
    ) -> Option<String> {
        let written = |k| {
            let mut steps = Vec::new();
            self.steps(c, k, |_| true, &mut steps, None);
            (steps.into_iter()).filter_map(|(hop, w)| (!hop.parent).then_some(w))
        };
        let own = |k| End(written(k).find(|&w| self.disallows(c, w, None)));
        let found = ends.ask(budget, ModuleRef::Project(m), own, |k, next| {
            next.extend(written(k));
        });
        let end = found.map(|end| end.0).open_means(None)?;
        Some(self.graph.name(end).to_owned())
    }
}

/// A module that a contract does not allow, where one is reached.
#[derive(Clone, Copy, Default, PartialEq)]
struct End(Option<ModuleRef>);

impl Join for End {
    fn join(&mut self, other: &Self) -> bool {
        let grew = self.0.is_none() && other.0.is_some();
        self.0 = self.0.or(other.0);
        grew
    }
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
