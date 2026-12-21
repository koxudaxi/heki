//! Static `import-boundaries` layer proposer for `heki recommend`.
//!
//! Builds the top-level subpackage dependency graph from `ImportGraph` (exact static project
//! imports), condenses cycles via iterative Tarjan SCC, and proposes clear acyclic architectural
//! layer boundaries (`[[import-boundaries]]`). Clean layers (0 reverse edges) are `ready = true`;
//! nearly clean layers inside an SCC (1–3 reverse-edge outliers with >= 3:1 forward dominance)
//! are proposed at medium confidence with those edges explicitly excluded and surfaced.

use super::contracts::{Candidate, Entry, Seen, is_synthetic};
use crate::names_module_literally;
use heki_effect::imports::{ImportGraph, ModuleRef, Target, Timing};
use heki_effect::{ProjectDecls, ProjectIndex};
use heki_env::{HekiConfig, ImportBoundaryRule, ImportExclusion};
use heki_ir::walk::Answer;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Maximum subpackages in one condensed SCC lower-layer boundary.
const MAX_SCC_LAYER: usize = 3;

/// Maximum reverse-edge import pairs surfaced as outliers for a near-clean layer boundary.
pub(super) const MAX_REVERSE_OUTLIERS: usize = 3;

/// Propose `[[import-boundaries]]` candidates from the project's static subpackage import graph.
pub(super) fn propose(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    cfg: &HekiConfig,
    apart: &FxHashSet<&Path>,
    test_modules: &FxHashSet<&str>,
) -> Vec<Candidate> {
    let graph = ImportGraph::build(index.files.values(), decls);
    // Group non-apart project modules by top-level package.
    let mut by_root: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for id in 0..graph.module_count() {
        if apart.contains(graph.path(id)) {
            continue;
        }
        let name = graph.name(ModuleRef::Project(id));
        if !names_module_literally(name) {
            continue;
        }
        let root = name.split('.').next().unwrap_or(name);
        by_root.entry(root.to_owned()).or_default().push(id);
    }
    let mut out = Vec::new();
    for (root, mod_ids) in by_root {
        propose_for_package(&root, &mod_ids, &graph, index, cfg, test_modules, &mut out);
    }
    out
}

fn propose_for_package(
    root: &str,
    mod_ids: &[u32],
    graph: &ImportGraph<'_>,
    index: &ProjectIndex,
    cfg: &HekiConfig,
    test_modules: &FxHashSet<&str>,
    out: &mut Vec<Candidate>,
) {
    // Identify real subpackages `root.sub` (those with at least one strict submodule `root.sub.*`).
    let mut subpkg_set: BTreeSet<String> = BTreeSet::new();
    for &id in mod_ids {
        let name = graph.name(ModuleRef::Project(id));
        if let Some(sub) = strict_subpackage(root, name) {
            subpkg_set.insert(sub.to_owned());
        }
    }
    let subpkgs: Vec<String> = subpkg_set.into_iter().collect();
    if subpkgs.len() < 2 {
        return;
    }
    let subpkg_index: FxHashMap<&str, usize> = subpkgs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let mut mod_to_sub: FxHashMap<u32, usize> = FxHashMap::default();
    let mut sub_modules: Vec<Vec<u32>> = vec![Vec::new(); subpkgs.len()];
    for &id in mod_ids {
        let name = graph.name(ModuleRef::Project(id));
        if let Some(sub) = second_level_under(root, name)
            && let Some(&idx) = subpkg_index.get(sub)
        {
            mod_to_sub.insert(id, idx);
            sub_modules[idx].push(id);
        }
    }
    // Build directed subpackage edges from static runtime imports (default excludes TYPE_CHECKING).
    let mut edge_pairs: BTreeMap<(usize, usize), BTreeSet<(String, String)>> = BTreeMap::new();
    let mut adj_sets: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); subpkgs.len()];
    for (&m, &from_sub) in &mod_to_sub {
        let from_name = graph.name(ModuleRef::Project(m));
        for (site, target) in graph.sites(m).into_iter().flatten() {
            if site.timing == Answer::Known(Timing::TypeChecking) {
                continue;
            }
            record_target_edges(
                graph,
                root,
                &subpkg_index,
                from_sub,
                from_name,
                target,
                &mut adj_sets,
                &mut edge_pairs,
            );
        }
    }
    let adj: Vec<Vec<usize>> = adj_sets
        .into_iter()
        .map(|s| s.into_iter().collect())
        .collect();
    let sccs = tarjan_scc(subpkgs.len(), &adj);
    let mut scc_of = vec![0usize; subpkgs.len()];
    for (cid, comp) in sccs.iter().enumerate() {
        for &node in comp {
            scc_of[node] = cid;
        }
    }
    let mut scc_adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); sccs.len()];
    for (u, nbrs) in adj.iter().enumerate() {
        let cu = scc_of[u];
        for &v in nbrs {
            let cv = scc_of[v];
            if cu != cv {
                scc_adj[cu].insert(cv);
            }
        }
    }
    // `tarjan_scc` yields reverse topological order (callees first), so reversing gives callers first.
    let mut ancestors: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); sccs.len()];
    for c in (0..sccs.len()).rev() {
        let mine: Vec<usize> = ancestors[c].iter().copied().collect();
        for &next in &scc_adj[c] {
            ancestors[next].insert(c);
            ancestors[next].extend(mine.iter().copied());
        }
    }
    // Step A: clean acyclic layer boundaries (0 reverse edges).
    for (cid, comp) in sccs.iter().enumerate() {
        if ancestors[cid].is_empty() || comp.len() > MAX_SCC_LAYER || comp.len() >= subpkgs.len() {
            continue;
        }
        let mut lower_subs: Vec<usize> = comp.clone();
        lower_subs.sort_unstable();
        let mut upper_subs: Vec<usize> = ancestors[cid]
            .iter()
            .flat_map(|&a| sccs[a].iter().copied())
            .collect();
        upper_subs.sort_unstable();
        if let Some(candidate) = build_candidate(
            &subpkgs,
            &sub_modules,
            &lower_subs,
            &upper_subs,
            &edge_pairs,
            &BTreeSet::new(),
            graph,
            index,
            cfg,
            test_modules,
        ) {
            out.push(candidate);
        }
    }
    // Step B: near-clean layer boundaries inside multi-node SCCs (1–3 reverse-edge outliers).
    for (cid, comp) in sccs.iter().enumerate() {
        if comp.len() < 2 {
            continue;
        }
        let mut sorted_comp = comp.clone();
        sorted_comp.sort_unstable();
        let comp_set: FxHashSet<usize> = sorted_comp.iter().copied().collect();
        for &v in &sorted_comp {
            let mut upper_in_scc: Vec<usize> = Vec::new();
            let mut forward_count = 0usize;
            let mut reverse_pairs: BTreeSet<(String, String)> = BTreeSet::new();
            for &u in &sorted_comp {
                if u == v {
                    continue;
                }
                let fwd = edge_pairs.get(&(u, v)).map_or(0, BTreeSet::len);
                let rev = edge_pairs.get(&(v, u)).map_or(0, BTreeSet::len);
                if fwd > rev {
                    upper_in_scc.push(u);
                    forward_count += fwd;
                    if let Some(pairs) = edge_pairs.get(&(v, u)) {
                        reverse_pairs.extend(pairs.iter().cloned());
                    }
                }
            }
            if reverse_pairs.is_empty()
                || reverse_pairs.len() > MAX_REVERSE_OUTLIERS
                || forward_count < 3 * reverse_pairs.len()
            {
                continue;
            }
            let upper_set: FxHashSet<usize> = upper_in_scc.iter().copied().collect();
            if can_reach_without_direct_edges(v, &upper_set, &comp_set, &adj) {
                continue;
            }
            let mut upper_all: Vec<usize> = upper_in_scc;
            upper_all.extend(ancestors[cid].iter().flat_map(|&a| sccs[a].iter().copied()));
            upper_all.sort_unstable();
            upper_all.dedup();
            if let Some(candidate) = build_candidate(
                &subpkgs,
                &sub_modules,
                &[v],
                &upper_all,
                &edge_pairs,
                &reverse_pairs,
                graph,
                index,
                cfg,
                test_modules,
            ) {
                out.push(candidate);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_candidate(
    subpkgs: &[String],
    sub_modules: &[Vec<u32>],
    lower_subs: &[usize],
    upper_subs: &[usize],
    edge_pairs: &BTreeMap<(usize, usize), BTreeSet<(String, String)>>,
    reverse_pairs: &BTreeSet<(String, String)>,
    graph: &ImportGraph<'_>,
    index: &ProjectIndex,
    cfg: &HekiConfig,
    test_modules: &FxHashSet<&str>,
) -> Option<Candidate> {
    let importers: Vec<String> = lower_subs
        .iter()
        .map(|&s| format!("{}.*", subpkgs[s]))
        .collect();
    let forbid_imports: Vec<String> = upper_subs
        .iter()
        .map(|&s| format!("{}.*", subpkgs[s]))
        .collect();
    if already_declared(cfg, &importers, &forbid_imports) {
        return None;
    }
    let mut exclude: Vec<ImportExclusion> = Vec::new();
    let mut test_excludes: Vec<&str> = Vec::new();
    for &s in lower_subs {
        let prefix = format!("{}.", subpkgs[s]);
        for &t in test_modules {
            if (t == subpkgs[s] || t.starts_with(&prefix)) && names_module_literally(t) {
                test_excludes.push(t);
            }
        }
    }
    test_excludes.sort_unstable();
    test_excludes.dedup();
    for t in test_excludes {
        exclude.push(ImportExclusion::Importers(t.to_owned()));
    }
    let mut outliers = Vec::new();
    for (imp_from, imp_to) in reverse_pairs {
        exclude.push(pair_exclusion(imp_from, imp_to));
        outliers.push(format!("{imp_from} -> {imp_to}"));
    }
    let mut guarded_modules = BTreeSet::new();
    let mut guarded_functions = BTreeSet::new();
    for &s in lower_subs {
        for &m in &sub_modules[s] {
            guarded_modules.insert(graph.name(ModuleRef::Project(m)).to_owned());
            if let Some(file) = index.files.get(graph.path(m)) {
                for func in file.local_functions.keys() {
                    if !is_synthetic(func) {
                        guarded_functions.insert(func.fqn());
                    }
                }
            }
        }
    }
    let mut audience = BTreeSet::new();
    for &u in upper_subs {
        for &l in lower_subs {
            if let Some(pairs) = edge_pairs.get(&(u, l)) {
                for (from_mod, _) in pairs {
                    audience.insert(from_mod.clone());
                }
            }
        }
    }
    let shown = lower_subs
        .iter()
        .map(|&s| subpkgs[s].as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let name = format!("{shown} layer boundary");
    let impact = audience.len().max(1) * guarded_modules.len().max(1);
    Some(Candidate {
        entry: Entry::Import(ImportBoundaryRule {
            importers: Some(importers),
            exclude,
            forbid_imports,
            ..ImportBoundaryRule::default()
        }),
        shown,
        name: name.clone(),
        full_name: name,
        module: subpkgs[lower_subs[0]].clone(),
        seen: Seen {
            functions: guarded_functions,
            modules: guarded_modules.clone(),
            audience,
            in_place: false,
            unseen: BTreeSet::new(),
            through_self: BTreeSet::new(),
        },
        attribute: None,
        method: None,
        shared: None,
        outliers,
        rank: (
            !reverse_pairs.is_empty(),
            Reverse(impact),
            Reverse(guarded_modules.len()),
        ),
    })
}

/// Record directed subpackage edges from `from_sub` to any other subpackage referenced by `target`.
#[allow(clippy::too_many_arguments)]
fn record_target_edges(
    graph: &ImportGraph<'_>,
    root: &str,
    subpkg_index: &FxHashMap<&str, usize>,
    from_sub: usize,
    from_name: &str,
    target: &Target,
    adj: &mut [BTreeSet<usize>],
    edge_pairs: &mut BTreeMap<(usize, usize), BTreeSet<(String, String)>>,
) {
    let mut add_module = |target_name: &str| {
        if let Some(sub) = second_level_under(root, target_name)
            && let Some(&to_sub) = subpkg_index.get(sub)
            && to_sub != from_sub
        {
            adj[from_sub].insert(to_sub);
            edge_pairs
                .entry((from_sub, to_sub))
                .or_default()
                .insert((from_name.to_owned(), target_name.to_owned()));
        }
    };
    match target {
        Target::Module(ModuleRef::Project(t)) => add_module(graph.name(ModuleRef::Project(*t))),
        Target::PackageOrSubmodule {
            package: ModuleRef::Project(p),
            submodule,
        } => {
            add_module(graph.name(ModuleRef::Project(*p)));
            add_module(submodule);
        }
        Target::AnyOf(parts) => {
            for part in parts {
                if let Target::Module(ModuleRef::Project(t)) = part {
                    add_module(graph.name(ModuleRef::Project(*t)));
                }
            }
        }
        _ => {}
    }
}

/// Whether `start` can reach any node in `targets` inside `allowed`, ignoring direct edges from
/// `start` into `targets`.
fn can_reach_without_direct_edges(
    start: usize,
    targets: &FxHashSet<usize>,
    allowed: &FxHashSet<usize>,
    adj: &[Vec<usize>],
) -> bool {
    let mut seen = vec![false; adj.len()];
    let mut stack = vec![start];
    seen[start] = true;
    while let Some(node) = stack.pop() {
        for &next in &adj[node] {
            if !allowed.contains(&next) {
                continue;
            }
            if node == start && targets.contains(&next) {
                continue;
            }
            if targets.contains(&next) {
                return true;
            }
            if !seen[next] {
                seen[next] = true;
                stack.push(next);
            }
        }
    }
    false
}

/// Whether `cfg.import_boundaries` already declares a contract covering `importers` and `forbid`.
fn already_declared(cfg: &HekiConfig, importers: &[String], forbid: &[String]) -> bool {
    cfg.import_boundaries.iter().any(|rule| {
        let covers_importers = match &rule.importers {
            None => true,
            Some(list) => importers
                .iter()
                .all(|imp| list.iter().any(|p| p == imp || pattern_covers(p, imp))),
        };
        let covers_forbid = !rule.allow_imports.is_empty()
            || forbid.iter().all(|f| {
                rule.forbid_imports
                    .iter()
                    .any(|p| p == f || pattern_covers(p, f))
            });
        covers_importers && covers_forbid
    })
}

fn pattern_covers(existing: &str, proposed: &str) -> bool {
    existing.strip_suffix(".*").is_some_and(|prefix| {
        let bare = proposed.strip_suffix(".*").unwrap_or(proposed);
        bare == prefix || bare.starts_with(&format!("{prefix}."))
    })
}

/// Construct an `ImportExclusion::Pair` table cleanly via `heki_env`'s own deserializer.
fn pair_exclusion(importer: &str, imported: &str) -> ImportExclusion {
    serde_json::from_value(serde_json::json!({
        "importer": importer,
        "imported": imported,
    }))
    .expect("pair table with string importer and imported is valid")
}

/// If `module` is strictly below a second-level subpackage of `root` (`root.sub.leaf`), return
/// `Some("root.sub")`.
fn strict_subpackage<'a>(root: &str, module: &'a str) -> Option<&'a str> {
    let rest = module.strip_prefix(root)?.strip_prefix('.')?;
    let (sub, _) = rest.split_once('.')?;
    let end = root.len() + 1 + sub.len();
    Some(&module[..end])
}

/// The second-level prefix `root.sub` of `module` when `module` is `root.sub` or below it.
fn second_level_under<'a>(root: &str, module: &'a str) -> Option<&'a str> {
    let rest = module.strip_prefix(root)?.strip_prefix('.')?;
    let sub_len = rest.find('.').unwrap_or(rest.len());
    Some(&module[..root.len() + 1 + sub_len])
}

/// Iterative Tarjan SCC over `0..n` with adjacency lists `adj`.
/// Returns components in reverse topological order (callees before callers).
fn tarjan_scc(n: usize, adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNVISITED: usize = usize::MAX;
    let mut index = vec![UNVISITED; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut next_index = 0usize;
    let mut out = Vec::new();
    let mut frames: Vec<(usize, usize)> = Vec::new();

    for root in 0..n {
        if index[root] != UNVISITED {
            continue;
        }
        frames.push((root, 0));
        index[root] = next_index;
        lowlink[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;

        while let Some(&mut (v, ref mut pos)) = frames.last_mut() {
            if let Some(&w) = adj[v].get(*pos) {
                *pos += 1;
                if index[w] == UNVISITED {
                    index[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    frames.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index[w]);
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[v]);
            }
            if lowlink[v] == index[v] {
                let mut component = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                out.push(component);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tarjan_scc_condenses_cycles_callees_first() {
        let adj = vec![vec![1], vec![2], vec![1, 3], vec![]];
        let sccs = tarjan_scc(4, &adj);
        let pos = |n: usize| sccs.iter().position(|c| c.contains(&n)).unwrap();
        assert!(sccs.iter().any(|c| c.contains(&1) && c.contains(&2)));
        assert!(pos(3) < pos(1));
        assert!(pos(1) < pos(0));
    }

    #[test]
    fn subpackage_prefix_helpers_match_expected_shapes() {
        assert_eq!(
            strict_subpackage("app", "app.domain.orders"),
            Some("app.domain")
        );
        assert_eq!(strict_subpackage("app", "app.domain"), None);
        assert_eq!(strict_subpackage("app", "app"), None);
        assert_eq!(
            second_level_under("app", "app.domain.orders"),
            Some("app.domain")
        );
        assert_eq!(second_level_under("app", "app.domain"), Some("app.domain"));
        assert_eq!(second_level_under("app", "app"), None);
        assert!(pattern_covers("app.*", "app.domain.*"));
        assert!(!pattern_covers("app.web.*", "app.domain.*"));
    }

    #[test]
    fn indirect_reachability_detects_remaining_cycle() {
        // 0 -> 1 -> 2 -> 0: removing direct edge 0 -> 2 still allows 0 -> 1 -> 2.
        let adj = vec![vec![1, 2], vec![2], vec![0]];
        let allowed: FxHashSet<usize> = [0, 1, 2].into_iter().collect();
        let targets: FxHashSet<usize> = [2].into_iter().collect();
        assert!(can_reach_without_direct_edges(0, &targets, &allowed, &adj));
        // Without edge 1 -> 2, removing direct 0 -> 2 leaves 2 unreachable from 0.
        let acyclic = vec![vec![1, 2], vec![], vec![0]];
        assert!(!can_reach_without_direct_edges(
            0, &targets, &allowed, &acyclic
        ));
    }

    #[test]
    fn already_declared_matches_existing_import_boundaries() {
        let mut cfg = HekiConfig::default();
        cfg.import_boundaries.push(ImportBoundaryRule {
            name: "existing".into(),
            importers: Some(vec!["app.domain.*".into()]),
            forbid_imports: vec!["app.web.*".into()],
            ..ImportBoundaryRule::default()
        });
        assert!(already_declared(
            &cfg,
            &["app.domain.*".into()],
            &["app.web.*".into()]
        ));
        assert!(!already_declared(
            &cfg,
            &["app.utils.*".into()],
            &["app.web.*".into()]
        ));
    }
}
