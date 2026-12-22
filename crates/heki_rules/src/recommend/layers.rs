//! Static `import-boundaries` layer proposer for `heki recommend`.
//!
//! Builds the top-level subpackage dependency graph from `ImportGraph` (exact static project
//! imports), condenses cycles via iterative Tarjan SCC, and proposes clear acyclic architectural
//! layer boundaries (`[[import-boundaries]]`). Clean layers (0 reverse edges) are `ready = true`;
//! nearly clean layers inside an SCC (1–3 reverse-edge outliers with >= 3:1 forward dominance)
//! are proposed at medium confidence with those edges explicitly excluded and surfaced.

use super::contracts::{Candidate, Entry, Seen, is_synthetic};
use crate::imp_rules::{ImportPolicy, MAX_POLICY_PAIR_CHECKS};
use crate::names_module_literally;
use crate::selection::RuleSelection;
use heki_effect::imports::{ImportGraph, ModuleRef, Target, Timing};
use heki_effect::{ProjectDecls, ProjectIndex};
use heki_env::{HekiConfig, ImportBoundaryRule, ImportExclusion, with_defaults};
use heki_ir::walk::Answer;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// Maximum subpackages in one condensed SCC lower-layer boundary.
const MAX_SCC_LAYER: usize = 3;

/// Maximum reverse-edge import pairs surfaced as outliers for a near-clean layer boundary.
pub(super) const MAX_REVERSE_OUTLIERS: usize = 3;

/// Maximum candidates expanded per package per pass before truncation, keeping ancestry expansion
/// bounded on very large subpackage chains.
const MAX_LAYER_CANDIDATES: usize = 64;

/// Maximum upper-layer subpackages materialized in one `forbid-imports` list.
const MAX_FORBID_LAYERS: usize = 32;

/// Maximum SCC nodes visited per bounded reverse-BFS ancestor expansion.
const MAX_ANCESTOR_VISITS: usize = 64;

/// Maximum nodes visited while verifying that removing direct reverse edges breaks an SCC cycle.
const MAX_CYCLE_VISITS: usize = 256;

/// Propose `[[import-boundaries]]` candidates from the project's static subpackage import graph.
pub(super) fn propose(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    cfg: &HekiConfig,
    selection: &RuleSelection,
    root: &Path,
    apart: &FxHashSet<&Path>,
    test_modules: &FxHashSet<&str>,
) -> Vec<Candidate> {
    let graph = ImportGraph::build(index.files.values(), decls);
    let existing = (!cfg.import_boundaries.is_empty())
        .then(|| ImportPolicy::new(&cfg.import_boundaries, decls))
        .flatten();
    // Collect prefixes holding test/apart or unspellable modules so a wildcard `subpkg.*` never
    // accidentally captures them (avoiding both unused `exclude` entries and unspellable leaks).
    let mut unsafe_wildcard_prefixes: FxHashSet<String> = FxHashSet::default();
    let mut mark_unsafe = |name: &str| {
        unsafe_wildcard_prefixes.insert(name.to_owned());
        for (dot, _) in name.match_indices('.') {
            unsafe_wildcard_prefixes.insert(name[..dot].to_owned());
        }
    };
    for &t in test_modules {
        mark_unsafe(t);
    }
    // Group non-apart spellable project modules by top-level package.
    let mut by_root: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for id in 0..graph.module_count() {
        let name = graph.name(ModuleRef::Project(id));
        if apart.contains(graph.path(id)) || !names_module_literally(name) {
            mark_unsafe(name);
            continue;
        }
        let root = name.split('.').next().unwrap_or(name);
        by_root.entry(root.to_owned()).or_default().push(id);
    }
    let mut out = Vec::new();
    for (pkg_root, mod_ids) in by_root {
        propose_for_package(
            &pkg_root,
            &mod_ids,
            &graph,
            index,
            decls,
            cfg,
            selection,
            root,
            existing.as_ref(),
            &unsafe_wildcard_prefixes,
            &mut out,
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn propose_for_package(
    root: &str,
    mod_ids: &[u32],
    graph: &ImportGraph<'_>,
    index: &ProjectIndex,
    decls: &ProjectDecls,
    cfg: &HekiConfig,
    selection: &RuleSelection,
    project_root: &Path,
    existing: Option<&ImportPolicy<'_>>,
    unsafe_wildcard_prefixes: &FxHashSet<String>,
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
    // Build directed subpackage edges from definite static runtime imports (default excludes
    // `TYPE_CHECKING`).
    let mut edge_pairs: BTreeMap<(usize, usize), BTreeSet<(String, String)>> = BTreeMap::new();
    let mut adj_sets: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); subpkgs.len()];
    for (&m, &from_sub) in &mod_to_sub {
        let from_name = graph.name(ModuleRef::Project(m));
        for (j, (site, target)) in graph.sites(m).into_iter().flatten().enumerate() {
            if site.timing == Answer::Known(Timing::TypeChecking) || graph.hook_before(m, j) {
                continue;
            }
            let target = graph.strict_target(m, j, target);
            record_target_edges(
                graph,
                &mod_to_sub,
                from_sub,
                from_name,
                &target,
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
    // Build reverse SCC edges (callee SCC -> direct caller SCCs) in O(V + E) so ancestry
    // expansion runs only for top-ranked candidates under a deterministic budget.
    let mut scc_rev_sets: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); sccs.len()];
    let mut direct_in_edges: Vec<usize> = vec![0usize; sccs.len()];
    for (&(u, v), pairs) in &edge_pairs {
        let (cu, cv) = (scc_of[u], scc_of[v]);
        if cu != cv {
            scc_rev_sets[cv].insert(cu);
            direct_in_edges[cv] += pairs.len();
        }
    }
    let scc_rev: Vec<Vec<usize>> = scc_rev_sets
        .into_iter()
        .map(|s| s.into_iter().collect())
        .collect();

    // Step A: rank clean acyclic SCC candidates by direct-edge evidence before expanding ancestors.
    let mut clean_ranked: Vec<(Reverse<usize>, Reverse<usize>, usize)> = sccs
        .iter()
        .enumerate()
        .filter(|&(cid, comp)| {
            !scc_rev[cid].is_empty() && comp.len() <= MAX_SCC_LAYER && comp.len() < subpkgs.len()
        })
        .map(|(cid, comp)| {
            let guarded: usize = comp.iter().map(|&s| sub_modules[s].len()).sum();
            let impact = direct_in_edges[cid].max(1) * guarded.max(1);
            (Reverse(impact), Reverse(guarded), cid)
        })
        .collect();
    clean_ranked.sort_unstable();
    clean_ranked.truncate(MAX_LAYER_CANDIDATES);

    for (_, _, cid) in clean_ranked {
        let mut lower_subs: Vec<usize> = sccs[cid].clone();
        lower_subs.sort_unstable();
        let upper_subs = bounded_ancestors(cid, &scc_rev, &sccs);
        if let Some(candidate) = build_candidate(
            &subpkgs,
            &sub_modules,
            &lower_subs,
            &upper_subs,
            &edge_pairs,
            &BTreeSet::new(),
            graph,
            index,
            decls,
            cfg,
            selection,
            project_root,
            existing,
            unsafe_wildcard_prefixes,
        ) {
            out.push(candidate);
        }
    }

    // Step B: near-clean layer boundaries inside multi-node SCCs (1–3 reverse-edge outliers).
    // Group actual intra-SCC incoming edges by destination in O(E) so sparse rings never incur
    // quadratic all-pairs scans, and enforce `MAX_FORBID_LAYERS` on `upper_in_scc`.
    let mut incoming_in_scc: Vec<Vec<(usize, usize)>> = vec![Vec::new(); subpkgs.len()];
    for (&(u, v), pairs) in &edge_pairs {
        if scc_of[u] == scc_of[v] && sccs[scc_of[v]].len() >= 2 {
            incoming_in_scc[v].push((u, pairs.len()));
        }
    }
    struct NearClean {
        cid: usize,
        node: usize,
        upper_in_scc: Vec<usize>,
        reverse_pairs: BTreeSet<(String, String)>,
        rank: (Reverse<usize>, Reverse<usize>, usize),
    }
    let mut near_ranked: Vec<NearClean> = Vec::new();
    for (v, incoming) in incoming_in_scc.into_iter().enumerate() {
        if incoming.is_empty() {
            continue;
        }
        let cid = scc_of[v];
        let mut candidates: Vec<(usize, usize)> = incoming
            .into_iter()
            .filter(|&(u, fwd)| {
                let rev = edge_pairs.get(&(v, u)).map_or(0, BTreeSet::len);
                fwd > rev
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // Cap intra-SCC upper layers to `MAX_FORBID_LAYERS` (highest forward count first) before
        // verifying outlier count and dominance so `forbid-imports` always respects the cap.
        if candidates.len() > MAX_FORBID_LAYERS {
            candidates.sort_by_key(|&(u, fwd)| (Reverse(fwd), u));
            candidates.truncate(MAX_FORBID_LAYERS);
        }
        let mut upper_in_scc: Vec<usize> = Vec::with_capacity(candidates.len());
        let mut forward_count = 0usize;
        let mut reverse_pairs: BTreeSet<(String, String)> = BTreeSet::new();
        for (u, fwd) in candidates {
            upper_in_scc.push(u);
            forward_count += fwd;
            if let Some(pairs) = edge_pairs.get(&(v, u)) {
                reverse_pairs.extend(pairs.iter().cloned());
            }
        }
        if reverse_pairs.is_empty()
            || reverse_pairs.len() > MAX_REVERSE_OUTLIERS
            || forward_count < 3 * reverse_pairs.len()
        {
            continue;
        }
        let guarded = sub_modules[v].len();
        near_ranked.push(NearClean {
            cid,
            node: v,
            upper_in_scc,
            reverse_pairs,
            rank: (Reverse(forward_count * guarded.max(1)), Reverse(guarded), v),
        });
    }
    near_ranked.sort_by_key(|n| n.rank);
    near_ranked.truncate(MAX_LAYER_CANDIDATES);

    for item in near_ranked {
        let comp_set: FxHashSet<usize> = sccs[item.cid].iter().copied().collect();
        let upper_set: FxHashSet<usize> = item.upper_in_scc.iter().copied().collect();
        if can_reach_without_direct_edges(item.node, &upper_set, &comp_set, &adj) {
            continue;
        }
        let mut upper_all: Vec<usize> = item.upper_in_scc;
        extend_uppers(&mut upper_all, bounded_ancestors(item.cid, &scc_rev, &sccs));
        upper_all.sort_unstable();
        if let Some(candidate) = build_candidate(
            &subpkgs,
            &sub_modules,
            &[item.node],
            &upper_all,
            &edge_pairs,
            &item.reverse_pairs,
            graph,
            index,
            decls,
            cfg,
            selection,
            project_root,
            existing,
            unsafe_wildcard_prefixes,
        ) {
            out.push(candidate);
        }
    }
}

/// Append unique `ancestors` onto `upper_all` up to [`MAX_FORBID_LAYERS`].
fn extend_uppers(upper_all: &mut Vec<usize>, ancestors: impl IntoIterator<Item = usize>) {
    for u in ancestors {
        if upper_all.len() >= MAX_FORBID_LAYERS {
            break;
        }
        if !upper_all.contains(&u) {
            upper_all.push(u);
        }
    }
}

/// Bounded reverse BFS over `scc_rev` starting from `start_cid`, collecting at most
/// [`MAX_FORBID_LAYERS`] upper-layer subpackage ids while visiting at most
/// [`MAX_ANCESTOR_VISITS`] SCC nodes.
fn bounded_ancestors(start_cid: usize, scc_rev: &[Vec<usize>], sccs: &[Vec<usize>]) -> Vec<usize> {
    let mut visited: FxHashSet<usize> = FxHashSet::default();
    let mut queue: VecDeque<usize> = VecDeque::new();
    visited.insert(start_cid);
    for &caller in &scc_rev[start_cid] {
        if visited.insert(caller) {
            queue.push_back(caller);
        }
    }
    let mut upper: Vec<usize> = Vec::new();
    let mut visits = 0usize;
    while let Some(cid) = queue.pop_front() {
        visits += 1;
        for &sub in &sccs[cid] {
            if upper.len() >= MAX_FORBID_LAYERS {
                break;
            }
            upper.push(sub);
        }
        if upper.len() >= MAX_FORBID_LAYERS || visits >= MAX_ANCESTOR_VISITS {
            break;
        }
        for &caller in &scc_rev[cid] {
            if visited.insert(caller) {
                queue.push_back(caller);
            }
        }
    }
    upper.sort_unstable();
    upper.dedup();
    upper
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
    decls: &ProjectDecls,
    cfg: &HekiConfig,
    selection: &RuleSelection,
    project_root: &Path,
    existing: Option<&ImportPolicy<'_>>,
    unsafe_wildcard_prefixes: &FxHashSet<String>,
) -> Option<Candidate> {
    // Emit `subpkg.*` when no test/apart or unspellable module sits under `subpkg`; otherwise
    // list the positive production modules explicitly so no test `exclude` entries are needed
    // (satisfying `unused-allowances = "error"`) and unspellable test files never leak in.
    let mut importers: Vec<String> = Vec::new();
    let mut lower_mods: Vec<(&str, &Path)> = Vec::new();
    for &s in lower_subs {
        let mut mods: Vec<(&str, &Path)> = sub_modules[s]
            .iter()
            .filter_map(|&m| {
                let name = graph.name(ModuleRef::Project(m));
                let path = graph.path(m);
                if unsafe_wildcard_prefixes.contains(&subpkgs[s])
                    && matches!(
                        path.file_name().and_then(|f| f.to_str()),
                        Some("__init__.py" | "__init__.pyi")
                    )
                    && index
                        .files
                        .get(path)
                        .is_some_and(crate::unmatched::holds_no_code)
                {
                    return None;
                }
                Some((name, path))
            })
            .collect();
        mods.sort_unstable_by(|a, b| a.0.cmp(b.0));
        mods.dedup_by(|a, b| a.0 == b.0);
        if mods.is_empty() {
            continue;
        }
        lower_mods.extend(mods.iter().copied());
        if unsafe_wildcard_prefixes.contains(&subpkgs[s]) {
            importers.extend(mods.into_iter().map(|(n, _)| n.to_owned()));
        } else {
            importers.push(format!("{}.*", subpkgs[s]));
        }
    }
    if importers.is_empty() || lower_mods.is_empty() {
        return None;
    }

    let mut exclude: Vec<ImportExclusion> = Vec::new();
    let mut outliers = Vec::new();
    for (imp_from, imp_to) in reverse_pairs {
        exclude.push(pair_exclusion(imp_from, imp_to));
        outliers.push(format!("{imp_from} -> {imp_to}"));
    }
    // Preserve inherited `import-boundaries-defaults.exclude` because `with_defaults` replaces
    // the whole list whenever a rule defines its own `exclude`.
    if !exclude.is_empty()
        && let Some(defaults) = cfg.import_boundaries_defaults.as_ref()
    {
        exclude.splice(0..0, defaults.exclude.iter().cloned());
    }

    // Actual production modules in each upper subpackage, for evaluating real policy semantics.
    let upper_mods = |u: usize| -> Vec<&str> {
        let mut mods: Vec<&str> = sub_modules[u]
            .iter()
            .map(|&m| graph.name(ModuleRef::Project(m)))
            .collect();
        mods.sort_unstable();
        mods.dedup();
        mods
    };
    let candidate_rule = |uppers: &[usize]| ImportBoundaryRule {
        importers: Some(importers.clone()),
        exclude: exclude.clone(),
        forbid_imports: uppers
            .iter()
            .map(|&s| format!("{}.*", subpkgs[s]))
            .collect(),
        ..ImportBoundaryRule::default()
    };

    // Filter out upper subpackages neutralized by inherited `import-boundaries-defaults`
    // (e.g., `allow-imports = ["<project>"]` or `relative-imports`) under a deterministic budget.
    let probe_rule = with_defaults(
        &candidate_rule(upper_subs),
        cfg.import_boundaries_defaults.as_ref(),
    );
    let effective_policy = ImportPolicy::new(std::slice::from_ref(&probe_rule), decls)?;
    let guarded_lower_names: Vec<&str> = lower_mods
        .into_iter()
        .filter(|&(imp, path)| {
            effective_policy.judges(imp)
                && !selection
                    .is_ignored_for("IMP201", &crate::project::rel_posix(path, project_root))
        })
        .map(|(imp, _)| imp)
        .collect();
    if guarded_lower_names.is_empty() {
        return None;
    }
    let mut probe_remaining = MAX_POLICY_PAIR_CHECKS;
    let mut effective_uppers: Vec<usize> = Vec::new();
    for &u in upper_subs {
        let targets = upper_mods(u);
        if effective_policy.enforces_any(&guarded_lower_names, &targets, &mut probe_remaining) {
            effective_uppers.push(u);
        }
    }
    if effective_uppers.is_empty() {
        return None;
    }

    // Rebuild the effective policy over `effective_uppers` and check existing coverage only over
    // pairs the effective candidate actually forbids (respecting inherited defaults and exclusions).
    let final_rule = candidate_rule(&effective_uppers);
    let final_probe = with_defaults(&final_rule, cfg.import_boundaries_defaults.as_ref());
    let final_effective = ImportPolicy::new(std::slice::from_ref(&final_probe), decls)?;
    if let Some(existing) = existing {
        let upper_all_mods: Vec<&str> = effective_uppers
            .iter()
            .flat_map(|&u| upper_mods(u))
            .collect();
        if existing.already_covers(&guarded_lower_names, &upper_all_mods, &final_effective) {
            return None;
        }
    }

    let guarded_lower_set: FxHashSet<&str> = guarded_lower_names.iter().copied().collect();
    let mut guarded_modules = BTreeSet::new();
    let mut guarded_functions = BTreeSet::new();
    for &s in lower_subs {
        for &m in &sub_modules[s] {
            let name = graph.name(ModuleRef::Project(m));
            if !guarded_lower_set.contains(name) {
                continue;
            }
            guarded_modules.insert(name.to_owned());
            for func in index
                .files
                .get(graph.path(m))
                .into_iter()
                .flat_map(|file| file.local_functions.keys())
            {
                if !is_synthetic(func) {
                    guarded_functions.insert(func.fqn());
                }
            }
        }
    }
    let mut audience = BTreeSet::new();
    for &u in &effective_uppers {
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
        entry: Entry::Import(final_rule),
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

/// Record directed subpackage edges from `from_sub` to any other production subpackage definitely
/// loaded by `target`. Ambiguous submodules of `Target::PackageOrSubmodule`, conditional
/// alternatives of `Target::AnyOf`, and non-production/test/apart targets are excluded from
/// definite positive layer evidence.
fn record_target_edges(
    graph: &ImportGraph<'_>,
    mod_to_sub: &FxHashMap<u32, usize>,
    from_sub: usize,
    from_name: &str,
    target: &Target,
    adj: &mut [BTreeSet<usize>],
    edge_pairs: &mut BTreeMap<(usize, usize), BTreeSet<(String, String)>>,
) {
    let mut add_project_module = |target_id: u32| {
        if let Some(&to_sub) = mod_to_sub.get(&target_id)
            && to_sub != from_sub
        {
            let target_name = graph.name(ModuleRef::Project(target_id));
            adj[from_sub].insert(to_sub);
            edge_pairs
                .entry((from_sub, to_sub))
                .or_default()
                .insert((from_name.to_owned(), target_name.to_owned()));
        }
    };
    match target {
        Target::Module(ModuleRef::Project(t))
        | Target::PackageOrSubmodule {
            package: ModuleRef::Project(t),
            ..
        } => add_project_module(*t),
        _ => {}
    }
}

/// Whether `start` can reach any node in `targets` inside `allowed`, ignoring direct edges from
/// `start` into `targets`. Conservatively returns `true` if the bounded walk budget is reached.
fn can_reach_without_direct_edges(
    start: usize,
    targets: &FxHashSet<usize>,
    allowed: &FxHashSet<usize>,
    adj: &[Vec<usize>],
) -> bool {
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut stack = vec![start];
    seen.insert(start);
    let mut visits = 0usize;
    while let Some(node) = stack.pop() {
        visits += 1;
        if visits > MAX_CYCLE_VISITS {
            return true;
        }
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
            if seen.insert(next) {
                stack.push(next);
            }
        }
    }
    false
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
    }

    #[test]
    fn indirect_reachability_detects_remaining_cycle() {
        // 0 -> 1 -> 2 -> 0 with an outside edge 1 -> 3: removing direct edge 0 -> 2 still allows
        // 0 -> 1 -> 2, while outside node 3 is ignored.
        let adj = vec![vec![1, 2], vec![3, 2], vec![0], vec![]];
        let allowed: FxHashSet<usize> = [0, 1, 2].into_iter().collect();
        let targets: FxHashSet<usize> = [2].into_iter().collect();
        assert!(can_reach_without_direct_edges(0, &targets, &allowed, &adj));
        // Without edge 1 -> 2, removing direct 0 -> 2 leaves 2 unreachable from 0.
        let acyclic = vec![vec![1, 2], vec![3], vec![0], vec![]];
        assert!(!can_reach_without_direct_edges(
            0, &targets, &allowed, &acyclic
        ));
        // Exhausting `MAX_CYCLE_VISITS` conservatively returns `true`.
        let n = MAX_CYCLE_VISITS + 4;
        let mut long_adj = vec![Vec::new(); n];
        for (i, edges) in long_adj.iter_mut().enumerate().take(n - 1) {
            edges.push(i + 1);
        }
        let all_allowed: FxHashSet<usize> = (0..n).collect();
        let far_target: FxHashSet<usize> = [n - 1].into_iter().collect();
        assert!(can_reach_without_direct_edges(
            0,
            &far_target,
            &all_allowed,
            &long_adj
        ));
    }

    #[test]
    fn bounded_ancestors_and_extend_uppers_cap_long_chains() {
        let n = 100;
        let mut sccs: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
        // Multi-node SCC right at the `MAX_FORBID_LAYERS` boundary exercises the inner break.
        let boundary = n - 1 - MAX_FORBID_LAYERS;
        sccs[boundary].push(n);
        let mut scc_rev: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, callers) in scc_rev.iter_mut().enumerate().take(n).skip(1) {
            callers.push(i - 1);
        }
        let upper = bounded_ancestors(n - 1, &scc_rev, &sccs);
        assert_eq!(upper.len(), MAX_FORBID_LAYERS);
        assert!(upper.contains(&(n - 2)));

        let mut merged = vec![0, 1];
        extend_uppers(&mut merged, 1..=(MAX_FORBID_LAYERS + 5));
        assert_eq!(merged.len(), MAX_FORBID_LAYERS);
        assert_eq!(merged[0], 0);
        assert_eq!(merged[1], 1);
    }
}
