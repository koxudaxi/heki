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
//! A walk never enters a module holding its importer: the importer's packages run before it. The
//! distances here are of the chains through no module holding every importer. A chain read off
//! them that enters a package of the importer (or the importer itself) is no chain of the
//! importer's walk, which may then find a longer one: that importer walks on its own.

use super::{Findings, Hop, ImportContracts, Reach, Run, walks_imports};
use crate::{CheckContext, RuleConfigError};
use heki_effect::imports::{ImportGraph, ModuleRef};
use heki_env::{EntryPlace, contract_label};
use heki_ir::walk::{Budget, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// What the walks from the importers of one contract share ([`Run::judge_walks`]).
pub(super) struct SharedWalk {
    /// The modules the walks from the importers reach, the importers first.
    nodes: Vec<ModuleRef>,
    node_of: FxHashMap<ModuleRef, u32>,
    /// By node, the steps out of it ([`Run::steps`]), into no module holding every importer.
    steps: Vec<Vec<(Hop, u32)>>,
    /// The nodes the walk past an importer's own imports reports ([`Run::breaks_past`]).
    targets: Vec<u32>,
    /// By node, each target it leads to (its index in `targets`) with the fewest steps there,
    /// by target.
    distances: Vec<Vec<(u32, u32)>>,
}

impl SharedWalk {
    /// The walks of contract `c` in `run` from every module the contract judges, whatever modules
    /// a check reports on, so that `heki check` and the language server read the same answers.
    /// `None` when they take more than `budget`: then each importer walks on its own.
    pub(super) fn of(run: &Run<'_, '_, '_>, c: usize, budget: &Budget) -> Option<Self> {
        let graph = run.graph;
        let holders = run.holders(c);
        let importers = (0..graph.module_count())
            .map(ModuleRef::Project)
            .filter(|&m| run.contracts.judging(graph.name(m)).contains(&c));
        let mut nodes = Vec::new();
        let mut listed: Vec<Vec<(Hop, ModuleRef)>> = Vec::new();
        let forward = reach_breadth_first::<_, ()>(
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
        // Every module a step enters is a node, unless the walk ran past its budget.
        let steps: Vec<Vec<(Hop, u32)>> = (listed.into_iter())
            .map(|steps| {
                (steps.into_iter())
                    .filter_map(|(hop, w)| Some((hop, *node_of.get(&w)?)))
                    .collect()
            })
            .collect();
        let mut listing: Vec<Vec<u32>> = vec![Vec::new(); nodes.len()];
        for (k, steps) in steps.iter().enumerate() {
            for &(_, w) in steps {
                listing[w as usize].push(k as u32);
            }
        }
        let targets: Vec<u32> = (0..nodes.len() as u32)
            .filter(|&k| {
                let k = nodes[k as usize];
                !holders.of_every(k) && run.breaks_past(c, k)
            })
            .collect();
        let mut distances: Vec<Vec<(u32, u32)>> = vec![Vec::new(); nodes.len()];
        // By node, its distance to the target walked from, until the next target.
        let mut distance: Vec<u32> = vec![u32::MAX; nodes.len()];
        let mut touched: Vec<u32> = Vec::new();
        // A walk past the budget leaves some module without its distances: each importer then
        // walks on its own.
        let mut open = forward.is_open();
        for (t, &target) in targets.iter().enumerate() {
            if open {
                break;
            }
            touched
                .drain(..)
                .for_each(|k| distance[k as usize] = u32::MAX);
            distance[target as usize] = 0;
            touched.push(target);
            open = reach_breadth_first::<_, ()>(
                budget,
                [target],
                |k, next| {
                    let at = distance[k as usize];
                    distances[k as usize].push((t as u32, at));
                    for &w in &listing[k as usize] {
                        if distance[w as usize] == u32::MAX {
                            distance[w as usize] = at + 1;
                            touched.push(w);
                        }
                        next.push(w);
                    }
                },
                |_| Visit::Expand,
            )
            .is_open();
        }
        if open {
            return None;
        }
        Some(Self {
            nodes,
            node_of,
            steps,
            targets,
            distances,
        })
    }

    /// The fewest steps from node `k` to target `t`.
    fn distance(&self, k: u32, t: u32) -> Option<u32> {
        let found = &self.distances[k as usize];
        let at = found.binary_search_by_key(&t, |&(t, _)| t).ok()?;
        Some(found[at].1)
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
        // The importer's steps, each with its place in the list: what its own walk takes first.
        let own: Vec<(usize, Hop, u32)> = (self.steps[start as usize].iter().enumerate())
            .filter(|&(_, &(_, w))| !held(w))
            .map(|(i, &(hop, w))| (i, hop, w))
            .collect();
        // The fewest steps from the importer to each target it leads to.
        let mut fewest: FxHashMap<u32, u32> = FxHashMap::default();
        for &(_, _, w) in &own {
            for &(t, d) in &self.distances[w as usize] {
                let fewest = fewest.entry(t).or_insert(d + 1);
                *fewest = (*fewest).min(d + 1);
            }
        }
        // Each module the importer's walk reaches that it judges.
        let mut reached: Vec<Reached> = Vec::new();
        let mut listed: FxHashSet<u32> = FxHashSet::default();
        for &(i, hop, w) in &own {
            if listed.insert(w) {
                let module = self.nodes[w as usize];
                let (places, hops) = (vec![i], vec![(hop, module)]);
                reached.push(Reached {
                    distance: 1,
                    places,
                    module,
                    hops,
                });
            }
        }
        let mut targets: Vec<(u32, u32)> = fewest.into_iter().collect();
        targets.sort_unstable();
        // The modules the chains pass, the importer's own steps first.
        let mut passed = listed.clone();
        for (t, distance) in targets {
            // A walk enters no module holding its importer, so a target holding it is not
            // reached, and a target one step away is among the importer's own steps.
            if distance == 1 || held(self.targets[t as usize]) {
                continue;
            }
            let Some(chain) = self.chain(&own, (t, distance), &held, &mut passed) else {
                return run.walk(c, m, budget, None, findings);
            };
            reached.push(chain);
        }
        // The importer's own walk would take a step for it and for each module the chains pass,
        // and more: the importers judged are at least those such walks judge in the budget.
        if !budget.take(1 + passed.len()) {
            return false;
        }
        if matches!(findings, Findings::Skipped) {
            return true;
        }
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
        run.report_reached(c, m, &order, (&listed_by_m, &hops_to), findings);
        true
    }

    /// Target `t`, `d` steps away from the importer whose steps are `own`, with the chain of the
    /// importer's walk to it: from each module on, the first step one nearer to it, each module
    /// it passes added to `passed`. `None` when it enters a module `held` (the importer or a
    /// package of it): no chain of the importer's walk.
    fn chain(
        &self,
        own: &[(usize, Hop, u32)],
        (t, d): (u32, u32),
        held: &dyn Fn(u32) -> bool,
        passed: &mut FxHashSet<u32>,
    ) -> Option<Reached> {
        let nearer = |k: u32, from: u32| self.distance(k, t) == Some(from - 1);
        let &(i, hop, mut at) = (own.iter())
            .find(|&&(_, _, w)| nearer(w, d))
            .expect("an importer leading to a target has a step one nearer");
        let (mut places, mut hops) = (vec![i], vec![(hop, self.nodes[at as usize])]);
        let target = self.targets[t as usize];
        while at != target {
            let from = self
                .distance(at, t)
                .expect("a module of a chain leads to its target");
            let (i, &(hop, w)) = (self.steps[at as usize].iter().enumerate())
                .find(|&(_, &(_, w))| nearer(w, from))
                .expect("a module leading to a target has a step one nearer");
            if held(w) {
                return None;
            }
            passed.insert(w);
            places.push(i);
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
    pub judged: usize,
    pub left: usize,
    /// The first importers left, in the order of the modules ([`MAX_NAMED_LEFT`]).
    pub first_left: Vec<String>,
}

impl UnjudgedImporters {
    /// The warning in one line.
    pub fn message(&self) -> String {
        let mut named: Vec<String> = (self.first_left.iter()).map(|m| format!("`{m}`")).collect();
        if self.left > named.len() {
            named.push("...".to_owned());
        }
        format!(
            "{} judged {} of its {} importers before its walks reached their budget: the {} left ({}) get no report",
            self.contract,
            self.judged,
            self.judged + self.left,
            self.left,
            named.join(", ")
        )
    }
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
    let contracts = ImportContracts::new(rules, None, Some(cx.decls))?;
    let graph = ImportGraph::build(cx.index.files.values(), cx.decls);
    let end = graph.module_count();
    let mut run = Run {
        cx,
        contracts: &contracts,
        graph: &graph,
        out: &mut Vec::new(),
    };
    let mut found = Vec::new();
    for (c, contract) in contracts.contracts.iter().enumerate() {
        if contract.reach == Reach::Statement {
            continue;
        }
        let (judged, left) = run.judge_walks(c, end, &|_| false);
        if left.is_empty() {
            continue;
        }
        found.push(UnjudgedImporters {
            contract: format!(
                "the `import-boundaries` contract {}",
                contract_label(&rules[c].name)
            ),
            contract_at: (cx.config.sources.contract("import-boundaries", c))
                .map(|at| at.place.clone()),
            judged,
            left: left.len(),
            first_left: (left.iter().take(MAX_NAMED_LEFT))
                .map(|&m| graph.name(ModuleRef::Project(m)).to_owned())
                .collect(),
        });
    }
    Ok(found)
}
