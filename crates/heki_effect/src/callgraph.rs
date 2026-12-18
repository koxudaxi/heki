//! Interprocedural propagation.
//!
//! `propagate` is the single fixpoint engine: it recomputes the final summaries of a
//! `region` of functions from their local facts and the current finals of their callees,
//! visiting Tarjan SCCs callees-first and iterating inside each SCC with a worklist.
//! `ProjectIndex::build` runs it over every function; `ProjectIndex::update_file` over the
//! edited file's SCC closure and then over the affected callers only.

use crate::cache_flow::{CacheFlow, CallLeaves};
use crate::fresh::FreshReturn;
use crate::guards;
use crate::guards::{given_at_call, returned_given};
use crate::iterations;
use crate::raises::Targets;
use crate::scc::tarjan_scc;
use crate::task_scopes::{HoldsScope, TaskScopeFacts};
use crate::witness;
use crate::{
    ArgOrigin, AttrKeyPath, BoundCallee, CallCycle, CallDrop, CallHop, CallSite, CallTarget,
    CallTests, CellChange, ClassLine, Construction, Delivery, EffectSummary, EntryKey, Facts,
    FuncKey, GuardTest, InputGuard, Keep, KeptBy, LocalOrigins, MayGiven, Need, NewArg, NewCond,
    NewFrom, NewKind, Origins, PROVIDED_CHAIN_LIMIT, PROVIDED_LIMIT, ParamCall, ParamChange, Prior,
    ProjectIndex, ProtectedReturn, ReturnsHolding, ReturnsNew, Runner, SharedChain, SharedState,
    SiteRole, Slot, TypedFieldWrite, TypedFieldWriteSite, UnresolvedWriteSite, WayFact, WriteKind,
    cache_flow, readonly,
};
use heki_ast::{Place, Span};
use heki_ir::walk::{Answer, Budget, Join, Metered, Sparse, fixpoint};
use heki_kb::ExecEffectKind;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Recomputations allowed per SCC member before the SCC is declared non-converged.
const MAX_ITERATIONS_PER_SCC_MEMBER: usize = 16;

/// Web-route decorator names that keep `sync_driven_only` off (`@app.get(...)`, ...).
const ROUTE_DECORATORS: &[&str] = &[
    "get",
    "post",
    "put",
    "delete",
    "patch",
    "head",
    "options",
    "trace",
    "route",
    "api_route",
    "websocket",
];

heki_ir::tally! {
    /// The tally of the call sites of each function a propagation loads ([`OutSites`]).
    OutSitesRead = "index call graph out sites";
    /// The tally of the calls between the nodes of a propagation ([`CycleCalls`]).
    CycleCallsRead = "index call graph cycle calls";
    /// The tally of the callers of each member of a component of call cycles.
    CycleCallersRead = "index call graph cycle callers";
}

/// The call sites of each function a propagation loads, as `(file, index)` pairs.
type OutSites = Metered<FxHashMap<FuncKey, Vec<(PathBuf, usize)>>, OutSitesRead>;

/// Add the outgoing call sites of every function of `path` (`caller -> [(file, index)]`; a
/// function's call sites all live in its own file). `path` is a defining file of
/// `func_files`, so it is indexed.
fn load_out_sites(index: &ProjectIndex, path: &Path, out: &mut OutSites) {
    for (i, site) in index.files[path].call_sites.iter().enumerate() {
        out.entry(site.caller.clone())
            .or_default()
            .push((path.to_path_buf(), i));
    }
}

/// Outgoing call sites of the functions of the files defining `funcs` (all files for a full
/// build, the edited region for an update: the cost follows the region, not the project).
fn out_sites_of<'f>(
    index: &ProjectIndex,
    funcs: impl IntoIterator<Item = &'f FuncKey>,
) -> OutSites {
    let files: FxHashSet<&Path> = funcs
        .into_iter()
        .filter_map(|f| index.func_files.get(f).map(PathBuf::as_path))
        .collect();
    let mut out = OutSites::default();
    for path in files {
        load_out_sites(index, path, &mut out);
    }
    for sites in out.values_mut() {
        sites.sort();
    }
    out
}

/// Reset the final summaries of `region` to their local facts. `sync_driven_only` is kept: it
/// is decided by the function's callers, not propagated from its callees, and recomputed only
/// for the functions whose callers may have changed ([`recompute_sync_driven_for`]).
pub(crate) fn reset_to_local(index: &mut ProjectIndex, region: &FxHashSet<FuncKey>) {
    for func in region {
        let Some(path) = index.func_files.get(func).cloned() else {
            continue;
        };
        let file = index
            .files
            .get_mut(&path)
            .expect("`func_files` names an indexed file");
        let mut local = file
            .local_functions
            .get(func)
            .cloned()
            .expect("the file `func_files` names defines the function");
        if file
            .functions
            .get(func)
            .is_some_and(|cur| cur.sync_driven_only)
        {
            Arc::make_mut(&mut local).sync_driven_only = true;
        }
        file.functions.insert(func.clone(), local);
        if let Some(tables) = &mut file.opt_in_tables {
            tables.fresh_returns.reset(func);
        }
    }
}

/// `own` plus every function on a call cycle through `own` (reachable from it and reaching it).
///
/// Every node on a path from `own` to a member of the closure also reaches `own`, so the
/// forward search only expands callers of `own` (computed first, on the reverse call graph):
/// call sites are loaded for the closure's files only.
pub(crate) fn scc_closure(index: &ProjectIndex, own: &FxHashSet<FuncKey>) -> FxHashSet<FuncKey> {
    let mut backward: FxHashSet<FuncKey> = own.clone();
    let mut stack: Vec<FuncKey> = own.iter().cloned().collect();
    while let Some(f) = stack.pop() {
        for caller in index.reverse_call_graph.get(&f).into_iter().flatten() {
            if backward.insert(caller.clone()) {
                stack.push(caller.clone());
            }
        }
    }
    let mut out = OutSites::default();
    let mut loaded: FxHashSet<PathBuf> = FxHashSet::default();
    let mut forward: FxHashSet<FuncKey> = own.clone();
    let mut stack: Vec<FuncKey> = own.iter().cloned().collect();
    while let Some(f) = stack.pop() {
        if let Some(path) = index.func_files.get(&f)
            && loaded.insert(path.clone())
        {
            load_out_sites(index, path, &mut out);
        }
        for (path, i) in out.get(&f).cloned().into_iter().flatten() {
            for c in index.files[&path].call_sites[i].project_callees() {
                if backward.contains(&c.callee) && forward.insert(c.callee.clone()) {
                    stack.push(c.callee.clone());
                }
            }
        }
    }
    let mut region: FxHashSet<FuncKey> = forward.intersection(&backward).cloned().collect();
    region.extend(own.iter().cloned());
    region
}

/// Recompute final summaries of `region` to a fixpoint (callees outside it stay fixed).
pub(crate) fn propagate(index: &mut ProjectIndex, region: &FxHashSet<FuncKey>) {
    propagate_with_budget(index, region, MAX_ITERATIONS_PER_SCC_MEMBER);
}

pub(crate) fn propagate_with_budget(
    index: &mut ProjectIndex,
    region: &FxHashSet<FuncKey>,
    max_iterations_per_member: usize,
) {
    let mut nodes: Vec<FuncKey> = region
        .iter()
        .filter(|k| index.func_files.contains_key(*k))
        .cloned()
        .collect();
    if nodes.is_empty() {
        return;
    }
    nodes.sort();
    let out = out_sites_of(index, &nodes);
    let pos: FxHashMap<&FuncKey, usize> = nodes.iter().enumerate().map(|(i, k)| (k, i)).collect();
    let mut succ: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, f) in nodes.iter().enumerate() {
        for (path, si) in out.get(f).into_iter().flatten() {
            for c in index.files[path].call_sites[*si].project_callees() {
                if let Some(&j) = pos.get(&c.callee) {
                    succ[i].push(j);
                    preds[j].push(i);
                }
            }
        }
        succ[i].sort_unstable();
        succ[i].dedup();
    }
    for p in &mut preds {
        p.sort_unstable();
        p.dedup();
    }
    let on_cycle = if index.opt_in.call_cycles {
        on_call_cycles(index, &out, &nodes, &pos)
    } else {
        vec![Membership::Off; nodes.len()]
    };

    let imports = index.opt_in.imported_modules;
    let sccs = tarjan_scc(nodes.len(), &succ);
    for level in scc_levels(&sccs, &succ) {
        // A component of one function that does not call itself takes one step of the worklist:
        // its new facts are read off the index as the levels below left it. A step reads the
        // facts of its own component and of the functions its call sites call only, which are
        // all below this level, so the components of one level never read each other's facts
        // and every lone one is solved at once, then stored.
        let (alone, cycles): (Vec<usize>, Vec<usize>) = level.into_iter().partition(|&c| {
            matches!(sccs[c][..], [i] if max_iterations_per_member > 0 && succ[i].binary_search(&i).is_err())
        });
        // A slice of them at a time, keeping only the facts that changed: the new facts of a
        // level of thousands of functions are never all held beside those in the index.
        for slice in alone.chunks(SOLVED_AT_ONCE) {
            let shared: &ProjectIndex = index;
            let solved: Vec<Solved> = slice
                .par_iter()
                .filter_map(|&c| {
                    let i = sccs[c][0];
                    let in_scc = |k: &FuncKey| pos.get(k) == Some(&i);
                    let new = recompute(shared, &out, &nodes[i], &in_scc, &on_cycle[i], imports);
                    let resolver = Resolver {
                        index: shared,
                        in_scc: &in_scc,
                    };
                    let fresh = resolver.resolve_fresh_return(&nodes[i]);
                    let fresh = (shared.fresh_return(&nodes[i]) != fresh.as_ref()).then_some(fresh);
                    let new = (shared.summary(&nodes[i]) != Some(&new)).then_some(new);
                    (new.is_some() || fresh.is_some()).then_some((i, new, fresh))
                })
                .collect();
            for (i, new, fresh) in solved {
                if let Some(fresh) = fresh {
                    store_fresh_return(index, &nodes[i], fresh);
                }
                if let Some(new) = new {
                    store(index, &nodes[i], new);
                }
            }
        }
        for c in cycles {
            let scc = &sccs[c];
            let members: FxHashSet<usize> = scc.iter().copied().collect();
            let mut queue: VecDeque<usize> = scc.iter().copied().collect();
            let mut queued: FxHashSet<usize> = members.clone();
            let budget = max_iterations_per_member * scc.len();
            let mut steps = 0;
            let mut converged = true;
            while let Some(i) = queue.pop_front() {
                queued.remove(&i);
                steps += 1;
                if steps > budget {
                    converged = false;
                    break;
                }
                let in_scc = |k: &FuncKey| pos.get(k).is_some_and(|j| members.contains(j));
                let mut new = recompute(index, &out, &nodes[i], &in_scc, &on_cycle[i], false);
                // The imports go round the cycle below, on their own passes.
                new.imported = index.summary(&nodes[i]).and_then(|s| s.imported.clone());
                let fresh = Resolver {
                    index,
                    in_scc: &in_scc,
                }
                .resolve_fresh_return(&nodes[i]);
                let fresh_changed = index.fresh_return(&nodes[i]) != fresh.as_ref();
                if fresh_changed {
                    store_fresh_return(index, &nodes[i], fresh);
                }
                let summary_changed = index.summary(&nodes[i]) != Some(&new);
                if summary_changed {
                    store(index, &nodes[i], new);
                }
                if summary_changed || fresh_changed {
                    for &p in &preds[i] {
                        if members.contains(&p) && queued.insert(p) {
                            queue.push_back(p);
                        }
                    }
                }
            }
            if !converged {
                for &i in scc {
                    if let Some(mut s) = index.summary(&nodes[i]).cloned() {
                        // Past the pass limit nothing the cycle reads is established.
                        s.lose_cycle_facts(index.opt_in.raises);
                        store(index, &nodes[i], s);
                    }
                }
            }
            if !imports {
                continue;
            }
            // The modules the members import go round the cycle once its other facts are
            // settled, on passes of their own that never spend those facts' limit. Past the
            // limit a member keeps what it imports itself and through calls leaving the cycle,
            // and may import more: its fact no longer changes with the others'.
            let mut queue: VecDeque<usize> = scc.iter().copied().collect();
            let mut queued: FxHashSet<usize> = members.clone();
            let mut steps = 0;
            while let Some(i) = queue.pop_front() {
                queued.remove(&i);
                steps += 1;
                let past = steps > budget;
                let in_scc = |k: &FuncKey| pos.get(k).is_some_and(|j| members.contains(j));
                let func = &nodes[i];
                let local = &index.files[&index.func_files[func]].local_functions[func];
                let sites = out.get(func).map_or(&[][..], Vec::as_slice);
                let imported =
                    imports_through_calls(index, local.imported.as_deref(), sites, |k| {
                        past && in_scc(k)
                    });
                let mut s = index
                    .summary(func)
                    .expect("a cycle member is stored")
                    .clone();
                if s.imported != imported {
                    s.imported = imported;
                    store(index, func, s);
                    for &p in &preds[i] {
                        if members.contains(&p) && queued.insert(p) {
                            queue.push_back(p);
                        }
                    }
                }
            }
        }
    }
}

/// How many lone components of a level [`propagate_with_budget`] solves before it stores their
/// facts: enough for every thread, and few enough that the facts it holds stay small.
const SOLVED_AT_ONCE: usize = 256;

/// The names a function records as possibly stored in its instance's `__dict__`
/// ([`crate::ReturnsHolding::stored`]) when its flows have fewer blocks and events. Past both, it
/// records a value stored under any name (`*`), as for keys heki cannot list, so a chain of
/// `self` helpers each storing a name of its own keeps a bounded set per helper.
const STORED_NAMES_KEPT: usize = 64;

/// A lone component solved: its function, and its new summary and fresh return where they
/// changed.
type Solved = (usize, Option<EffectSummary>, Option<Option<FreshReturn>>);

/// The components `sccs` (in [`tarjan_scc`] order, callees first) of the graph `succ` by level,
/// each level in that order: a component calling no other is on level 0, any other one level
/// above the highest component it calls. A level calls only the levels below it.
fn scc_levels(sccs: &[Vec<usize>], succ: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut component = vec![0; succ.len()];
    for (c, scc) in sccs.iter().enumerate() {
        for &i in scc {
            component[i] = c;
        }
    }
    let mut level_of = vec![0; sccs.len()];
    let mut levels: Vec<Vec<usize>> = Vec::new();
    for (c, scc) in sccs.iter().enumerate() {
        let callees = scc.iter().flat_map(|&i| &succ[i]).map(|&j| component[j]);
        let level = (callees.filter(|&d| d != c))
            .map(|d| level_of[d] + 1)
            .max()
            .unwrap_or(0);
        level_of[c] = level;
        if levels.len() <= level {
            levels.resize_with(level + 1, Vec::new);
        }
        levels[level].push(c);
    }
    levels
}

/// Whether a context-manager generator with the local `facts` holds a task scope across its
/// yields: a yield its own catalog scope does not cover counts when, of one of the calls of
/// project functions entered there, every site at that span runs every implementation it can
/// (`CallSite::complete`) and each holds a scope at every yield. A least fixpoint over a cycle
/// of managers entering each other: a scope must be made somewhere.
fn holds_task_scope(
    index: &ProjectIndex,
    out: &[(PathBuf, usize)],
    facts: &TaskScopeFacts,
) -> HoldsScope {
    if facts.needs.is_empty() {
        return HoldsScope::of(facts.covered, facts.yields);
    }
    let mut by_span: FxHashMap<Span, Vec<&CallSite>> = FxHashMap::default();
    for (path, i) in out {
        let site = &index.files[path].call_sites[*i];
        by_span.entry(site.span).or_default().push(site);
    }
    let holds_at = |span: &Span| {
        let sites = by_span.get(span).map_or(&[][..], Vec::as_slice);
        let mut callees = sites.iter().flat_map(|s| s.project_callees()).peekable();
        callees.peek().is_some()
            && sites.iter().all(|s| s.complete)
            && callees.all(|bc| {
                index
                    .summary(&bc.callee)
                    .is_some_and(|c| c.holds_task_scope == HoldsScope::Every)
            })
    };
    let through_calls = facts.needs.iter().filter(|n| n.iter().any(holds_at));
    HoldsScope::of(facts.covered + through_calls.count() as u32, facts.yields)
}

/// `func` is a propagation node, and `propagate_with_budget` keeps only the functions of indexed
/// files as nodes.
fn store(index: &mut ProjectIndex, func: &FuncKey, summary: EffectSummary) {
    let file = index
        .files
        .get_mut(&index.func_files[func])
        .expect("a propagation node belongs to an indexed file");
    let summary = match file.local_functions.get(func) {
        Some(local) if **local == summary => Arc::clone(local),
        _ => Arc::new(summary),
    };
    file.functions.insert(func.clone(), summary);
}

/// Store the final `MUT119` fact of `func`, a propagation node like [`store`]'s.
fn store_fresh_return(index: &mut ProjectIndex, func: &FuncKey, fact: Option<FreshReturn>) {
    let file = index
        .files
        .get_mut(&index.func_files[func])
        .expect("a propagation node belongs to an indexed file");
    match fact {
        Some(fact) => {
            (file.opt_in_tables_mut().fresh_returns.resolved).insert(func.clone(), fact);
        }
        None => {
            if let Some(tables) = &mut file.opt_in_tables {
                tables.fresh_returns.resolved.remove(func);
            }
        }
    }
}

/// Whether a propagation node is on a call cycle ([`on_call_cycles`]).
#[derive(Clone)]
enum Membership {
    Off,
    On,
    /// Only when its parameters are instances of the classes of one of these sets of needs:
    /// every cycle through it runs an implementation a subclass gives a call on a parameter.
    OnWhen(Vec<Vec<Need>>),
}

/// The calls a propagation node makes to nodes, each with its site, callee binding, and callee.
type CycleCalls<'i> =
    Metered<Vec<Vec<(usize, &'i CallSite, &'i BoundCallee, &'i EffectSummary)>>, CycleCallsRead>;

/// The callers of each member of a component of call cycles, numbered as its members.
type CycleCallers = Metered<Vec<Vec<usize>>, CycleCallersRead>;

/// The propagation nodes on a call cycle ([`CallCycle`]): the members of the components, over
/// the calls whose targets are every implementation they can run ([`CallSite::complete`]) and
/// whose callee's body runs on the caller's stack ([`body_runs_on_stack`]), of more than one
/// node or with a call of the node itself. A target taken from a name alone (a receiver typed by
/// a protocol, a union member that does not resolve) closes no cycle: whether that function runs
/// there is what heki does not know. A cycle lies within the region a propagation recomputes:
/// the region holds every function sharing a cycle with an edited one, and every caller of a
/// changed one, each member of its cycle included.
///
/// A member is on a cycle whatever its parameters are when a cycle through it calls no
/// subclass's implementation chosen by the class of a parameter ([`CallSite::provider`]).
/// Otherwise it is on one only under the needs of its ways back to itself ([`returns_to`]), as a
/// caller takes a callee's facts ([`arrival_of`]).
fn on_call_cycles(
    index: &ProjectIndex,
    out: &OutSites,
    nodes: &[FuncKey],
    pos: &FxHashMap<&FuncKey, usize>,
) -> Vec<Membership> {
    let calls: CycleCalls<'_> = (nodes.iter())
        .map(|f| {
            let mut to = Vec::new();
            for (path, si) in out.get(f).into_iter().flatten() {
                let site = &index.files[path].call_sites[*si];
                for c in site.project_callees() {
                    let runs = (index.summary(&c.callee))
                        .filter(|callee| body_runs_on_stack(site, callee) && site.complete);
                    if let (Some(callee), Some(&j)) = (runs, pos.get(&c.callee)) {
                        to.push((j, site, c, callee));
                    }
                }
            }
            to
        })
        .collect();
    let targets = |provided: bool| -> Vec<Vec<usize>> {
        (calls.iter())
            .map(|out| {
                let mut to: Vec<usize> = (out.iter())
                    .filter(|(_, site, bc, _)| provided || site.provider(bc).is_none())
                    .map(|(j, ..)| *j)
                    .collect();
                to.sort_unstable();
                to.dedup();
                to
            })
            .collect()
    };
    let cycles = |succ: &[Vec<usize>]| {
        let mut on = vec![false; succ.len()];
        for component in tarjan_scc(succ.len(), succ) {
            if let [only] = component[..]
                && !succ[only].contains(&only)
            {
                continue;
            }
            for i in component {
                on[i] = true;
            }
        }
        on
    };
    let succ = targets(true);
    let unconditional = cycles(&targets(false));
    let mut membership = vec![Membership::Off; nodes.len()];
    for component in tarjan_scc(nodes.len(), &succ) {
        if let [only] = component[..]
            && !succ[only].contains(&only)
        {
            continue;
        }
        // Nodes are sorted by key, so a region of the language server holding the component
        // visits its members and calls in the order `heki check` does.
        let mut component = component;
        component.sort_unstable();
        let local: FxHashMap<usize, usize> = (component.iter().enumerate())
            .map(|(m, &g)| (g, m))
            .collect();
        let member_calls: CycleCalls<'_> = (component.iter())
            .map(|&g| {
                (calls[g].iter())
                    .filter_map(|&(j, site, bc, callee)| Some((*local.get(&j)?, site, bc, callee)))
                    .collect()
            })
            .collect();
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); component.len()];
        for (m, out) in member_calls.iter().enumerate() {
            for &(to, ..) in out {
                callers[to].push(m);
            }
        }
        for c in &mut callers {
            c.dedup();
        }
        let callers = CycleCallers::new(callers);
        let budget = Budget::of_graph(
            "call_cycle_members",
            member_calls.iter().map(Vec::len).sum::<usize>(),
        );
        let most_calls = member_calls.iter().map(Vec::len).max().unwrap_or(0);
        for (m, &f) in component.iter().enumerate() {
            membership[f] = if unconditional[f] {
                Membership::On
            } else {
                returns_to(&member_calls, &callers, most_calls, m, &budget)
            };
        }
    }
    membership
}

/// Under which needs the member `f` of a component of call cycles is on a cycle: the ways its
/// calls come back to it, each as its caller takes the callee's facts ([`arrival_of`]). `calls`
/// and `callers` list the calls between the members, numbered in the component's order, and
/// `most_calls` is the most any one of them makes (found once per component). The facts are those of a [`fixpoint`] over the members, taking steps from `budget`, the
/// component's: past it the member is on a cycle whatever its parameters are.
fn returns_to(
    calls: &CycleCalls<'_>,
    callers: &CycleCallers,
    most_calls: usize,
    f: usize,
    budget: &Budget,
) -> Membership {
    // A member is visited again only when the ways back of a member it calls grow, at most
    // PROVIDED_LIMIT + 1 times each before they are taken whatever the parameters are.
    let spec = Sparse {
        nodes: calls.len(),
        // `f` reads no ways back of its own: a call of `f` has come back.
        readers: &|h, out| {
            if h != f {
                out.extend_from_slice(&callers[h]);
            }
        },
        max_visits: u32::try_from(1 + (PROVIDED_LIMIT + 1) * most_calls).unwrap_or(u32::MAX),
    };
    let back = fixpoint(budget, spec, |g, back| {
        // Each visit looks at every call of the member again.
        if !budget.take(calls[g].len()) {
            return None;
        }
        let mut joined = Arrival::Never;
        for &(h, site, bc, callee) in &calls[g] {
            let (unconditional, ways) = match back.get(h) {
                // A call of `f` itself has come back, whatever ways `f` comes back by.
                _ if h == f => (Some(()), &[][..]),
                Some(Arrival::Always(())) => (Some(()), &[][..]),
                Some(Arrival::Provided(ways)) => (None, &ways[..]),
                Some(Arrival::Never) | None => continue,
            };
            let ways = ways.iter().map(|(needs, ())| (needs.as_slice(), ()));
            joined.join(&arrival_of(
                unconditional,
                ways,
                |(), ()| false,
                callee,
                site,
                bc,
            ));
        }
        (!matches!(joined, Arrival::Never)).then_some(joined)
    });
    match back.map(|back| back.into_vec().swap_remove(f)) {
        Answer::Known(Some(Arrival::Provided(ways))) if !budget.spent() => {
            Membership::OnWhen(ways.into_iter().map(|(needs, ())| needs).collect())
        }
        Answer::Known(None | Some(Arrival::Never)) if !budget.spent() => Membership::Off,
        // Past the budget or the visits, or back whatever the parameters are.
        Answer::Known(_) | Answer::Open => Membership::On,
    }
}

/// The ways a member of a component of call cycles comes back to another ([`returns_to`]),
/// joined like [`EffectSummary::add_provided_fact`]: past [`PROVIDED_LIMIT`] ways, or a way past
/// [`PROVIDED_CHAIN_LIMIT`] needs, whatever the parameters are.
impl Join for Arrival<()> {
    fn join(&mut self, other: &Self) -> bool {
        match (&mut *self, other) {
            (_, Arrival::Never) | (Arrival::Always(()), _) => false,
            (_, Arrival::Always(())) => {
                *self = Arrival::Always(());
                true
            }
            (Arrival::Never, Arrival::Provided(_)) => {
                *self = Arrival::Provided(Vec::new());
                self.join(other);
                true
            }
            (Arrival::Provided(kept), Arrival::Provided(ways)) => {
                let mut grew = false;
                for way in ways {
                    if !kept.contains(way) {
                        kept.push(way.clone());
                        grew = true;
                    }
                }
                if kept.len() > PROVIDED_LIMIT
                    || kept
                        .iter()
                        .any(|(needs, ())| needs.len() > PROVIDED_CHAIN_LIMIT)
                {
                    *self = Arrival::Always(());
                }
                grew
            }
        }
    }

    fn weight(&self) -> usize {
        match self {
            Arrival::Provided(ways) => ways.len(),
            Arrival::Never | Arrival::Always(()) => 1,
        }
    }
}

/// Whether the callee's body runs on the caller's stack at `site`: called there (not a
/// coroutine only created, nor a generator only made), or a generator iterated there, never on a
/// worker thread.
fn body_runs_on_stack(site: &CallSite, callee: &EffectSummary) -> bool {
    site.runner != Runner::Worker
        && match site.role {
            SiteRole::Call => runs_at_call(callee, site),
            SiteRole::Iterate => callee.is_generator,
            SiteRole::Return | SiteRole::Through { .. } => false,
        }
}

/// [`EffectSummary::drops`] of the function calling at `sites`: its own (`local`), and those of
/// the callees whose bodies the calls run in its body, in its terms. They are gathered before
/// any edge is applied, since the guards each edge maps read the drops of the other calls. A
/// worker in another process drops only its own copies ([`changes_in_body`]).
fn drops_through_calls(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    local: &EffectSummary,
) -> Vec<CallDrop> {
    let mut out = local.drops().to_vec();
    let sites = (sites.iter()).map(|(path, i)| &index.files[path].call_sites[*i]);
    for site in sites {
        for bc in site.project_callees() {
            let facts = index
                .summary(&bc.callee)
                .and_then(|callee| changes_in_body(|k| index.summary(k), site, callee));
            for d in facts.map_or(&[][..], EffectSummary::drops) {
                if let Some(d) = guards::drop_in_caller(d, site, bc) {
                    guards::add_drop(&mut out, d);
                }
            }
        }
    }
    out
}

/// Final summary of `func` = its local facts joined with every outgoing edge's transfer;
/// `on_cycle`: whether `func` is on a call cycle ([`on_call_cycles`]).
fn recompute(
    index: &ProjectIndex,
    out: &OutSites,
    func: &FuncKey,
    in_scc: &dyn Fn(&FuncKey) -> bool,
    on_cycle: &Membership,
    imports: bool,
) -> EffectSummary {
    let path = &index.func_files[func];
    let file = &index.files[path];
    let local = &file.local_functions[func];
    let mut s = EffectSummary::clone(local);
    match on_cycle {
        Membership::Off => {}
        Membership::On => s.call_cycle = Some(CallCycle::On),
        Membership::OnWhen(ways) => {
            s.call_cycle = Some(CallCycle::On);
            for needs in ways {
                let way = s.provided_way_mut(needs);
                way.call_cycle = true;
                way.on_call_cycle = true;
            }
        }
    }
    index.param_capacities.realize(local, &mut s);
    s.sync_driven_only = file
        .functions
        .get(func)
        .is_some_and(|cur| cur.sync_driven_only);
    let contracts = index.contracts.as_deref();
    let resolver = Resolver { index, in_scc };
    // The local facts first: the sites the edges add are resolved already.
    resolver.resolve_own(&mut s);
    let sites = out.get(func).map_or(&[][..], Vec::as_slice);
    let drops = drops_through_calls(index, sites, local);
    // The callees of the `self` calls of a getter holding attributes by reference.
    let mut self_calls: Vec<(&CallSite, &EffectSummary)> = Vec::new();
    for (site_path, i) in out.get(func).into_iter().flatten() {
        let site = &index.files[site_path].call_sites[*i];
        // `MUT106`: the call consumes what every function it may run consumes.
        let mut consumed: Option<u64> = None;
        for bc in site.project_callees() {
            if index.opt_in.only_read {
                let callee = index.summary(&bc.callee);
                s.only_read_params &= !crate::only_read::not_only_read_through(callee, bc);
                if let Some(callee) = callee {
                    crate::only_read::read_kinds_through(&mut s, callee, bc);
                }
            }
            let Some(callee) = index.summary(&bc.callee) else {
                consumed = Some(0);
                continue;
            };
            // What the callee returns or runs may rest on the environment's declarations.
            s.environment_types |= callee.environment_types;
            if site.recv_is_self && !local.returns_self_attrs.is_empty() {
                self_calls.push((site, callee));
            }
            let here = apply_edge(
                index, &mut s, local, func, site, bc, callee, site_path, &resolver, &drops,
            );
            if !callee.is_abstract() {
                consumed = Some(consumed.map_or(here, |c| c & here));
            }
            return_flow_edge(&mut s, contracts, func, site, bc, callee, site_path);
        }
        s.consumes_params |= consumed.unwrap_or(0) & s.unconditional_forwards;
    }
    s.drops = (!drops.is_empty()).then(|| Box::new(drops));
    param_calls_through_hand_ons(
        index,
        out.get(func).map(Vec::as_slice).unwrap_or(&[]),
        in_scc,
        &mut s,
    );
    if let Some(facts) = &local.task_scopes {
        s.holds_task_scope = holds_task_scope(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            facts,
        );
    }
    // Tuple positions holding nothing shared tell a caller nothing when no exit returns a shared
    // value either.
    if s.returns_protected.is_none()
        && (s.returned_items.as_deref()).is_some_and(|i| !i.has_shared() && !i.open)
    {
        s.returned_items = None;
    }
    if index.opt_in.return_origins {
        returned_results(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            &mut s,
        );
    }
    if index.opt_in.set_order {
        crate::order_flow::propagate(&|k| index.summary(k), func, path, &mut s);
    }
    if index.opt_in.data_values {
        crate::data_values::propagate(&|k| index.summary(k), &mut s);
    }
    if index.opt_in.listed_paths {
        crate::data_values::listed::propagate(&|k| index.summary(k), &mut s);
    }
    if let Some(facts) = s.walks.as_deref_mut() {
        crate::walks::propagate(&|k| index.summary(k), in_scc, facts);
    }
    if index.opt_in.must_effects {
        must_through_calls(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            &mut s,
        );
    }
    if index.opt_in.locks {
        must_takes_through_calls(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            &mut s,
        );
    }
    if index.opt_in.path_changes {
        crate::fs_paths::must_changes_through_calls(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            &mut s,
        );
    }
    if index.opt_in.kept_values {
        must_reads_through_self_calls(
            index,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            in_scc,
            &mut s,
        );
        returns_keeping_through_self_calls(
            index,
            func,
            out.get(func).map(Vec::as_slice).unwrap_or(&[]),
            in_scc,
            &mut s,
        );
    }
    if !s.returns_self_attrs.is_empty() {
        drop_attrs_read_by_discarded_calls(index, &self_calls, local, &mut s);
    }
    keep_attrs_constructions_hold(
        index,
        out.get(func).map(Vec::as_slice).unwrap_or(&[]),
        local,
        &mut s,
    );
    let hidden = std::mem::take(&mut s.declared_hidden);
    s.hide_exec_effects(&hidden);
    s.declared_hidden = hidden;
    let name = func.qualname.rsplit('.').next().unwrap_or_default();
    // A cache stores a result only when the body returns: one that never returns normally
    // keeps nothing, and every call runs it again.
    let stores = !s.must_exec.as_ref().is_some_and(|m| m.never_returns);
    if s.is_cached_property && stores {
        let slot = crate::KeptSlot::Attr {
            param: Some(0),
            attr: name.to_owned(),
            container: false,
            direct: true,
            presence: true,
        };
        guards::kept_per(&mut s, 1, &slot);
    }
    if let Some(params) = s.cached_per_arguments.filter(|_| stores) {
        let slot = crate::KeptSlot::Cache {
            function: func.fqn(),
        };
        guards::kept_per(&mut s, params, &slot);
    }
    // Returned objects that run nothing when iterated hand nothing out.
    if s.iterated
        .as_deref()
        .is_some_and(|i| *i == EffectSummary::default())
    {
        s.iterated = None;
    }
    if let Some(c) = contracts {
        let sites = out.get(func).map(Vec::as_slice).unwrap_or(&[]);
        crate::invalidation::propagate_facts(index, c, func, sites, &mut s);
    }
    if index.opt_in.raises {
        join_raises(index, out.get(func).map_or(&[], Vec::as_slice), &mut s);
    }
    if imports {
        let sites = out.get(func).map_or(&[][..], Vec::as_slice);
        s.imported = imports_through_calls(index, local.imported.as_deref(), sites, |_| false);
    }
    s.refresh_typed_field_writes(func);
    s
}

/// [`EffectSummary::imported`] of a function calling at `sites`: its own imports (`local`)
/// joined with what each callee whose body a call runs on the caller's stack imports, a module
/// the callee's parameter names being the one the call passes for it
/// ([`crate::imports::ImportedModules::join_call`]). The callees `left_out` gives are not
/// joined, and the fact then says the function may import more.
fn imports_through_calls(
    index: &ProjectIndex,
    local: Option<&crate::imports::ImportedModules>,
    sites: &[(PathBuf, usize)],
    left_out: impl Fn(&FuncKey) -> bool,
) -> Option<Box<crate::imports::ImportedModules>> {
    let mut imported = local.cloned().unwrap_or_default();
    let mut any_left_out = false;
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        let callees = (site.project_callees().iter())
            .filter(|bc| {
                let out = left_out(&bc.callee);
                any_left_out |= out;
                !out
            })
            .filter_map(|bc| Some((bc, index.summary(&bc.callee)?)))
            .filter(|(_, callee)| body_runs_on_stack(site, callee))
            .filter_map(|(bc, callee)| Some((bc, callee.imported.as_deref()?)));
        for (bc, theirs) in callees {
            let hop = Arc::new(site_hop(site, path, bc.callee.fqn()));
            imported.join_call((&bc.callee, theirs), &hop, |p| bc.passed_key(p));
        }
    }
    imported.more |= any_left_out;
    (imported != crate::imports::ImportedModules::default()).then(|| Box::new(imported))
}

/// [`EffectSummary::raises`]: the local fact joined with what each call running a callee's body
/// there lets through its clauses ([`crate::raises::MayRaise::join_call`]).
fn join_raises(index: &ProjectIndex, sites: &[(PathBuf, usize)], s: &mut EffectSummary) {
    let mut may = s.raises.take().map_or_else(Default::default, |b| *b);
    join_sites(index, sites, &mut may);
    // The order is local: the final summary keeps only the sides it joins.
    if let Some(order) = may.order.take() {
        let calls = call_effects(index, sites, &may, s);
        may.join_around(&order, &calls);
    }
    if may != crate::raises::MayRaise::default() {
        s.raises = Some(Box::new(may));
    }
}

impl ProjectIndex {
    /// What the code of `func` whose calls `keep` accepts (by span) may raise, from the
    /// function's fact `whole`: its ways whose first call `keep` accepts, and what each call
    /// `keep` accepts lets through its clauses, joined as the whole fact joins them. The part
    /// keeps a way of its own per origin, where the whole fact keeps one for the function: the
    /// `__main__` blocks of a module body making a call the body also makes before them
    /// (`EFF121`).
    pub fn raises_of_part(
        &self,
        func: &FuncKey,
        whole: &crate::raises::MayRaise,
        keep: impl Fn(Span) -> bool,
    ) -> crate::raises::MayRaise {
        let mut part = crate::raises::MayRaise {
            exits_with_one: whole.exits_with_one,
            catches: whole.catches.clone(),
            ..Default::default()
        };
        for (class, ways) in &whole.classes {
            let kept = (ways.ways.iter()).filter(|w| w.chain.first().is_some_and(|h| keep(h.span)));
            for way in kept {
                part.add(class, ways.mro.as_ref(), way.clone());
            }
        }
        let sites: Vec<(PathBuf, usize)> = (self.file_of(func).into_iter())
            .flat_map(|path| {
                (self.files[path].call_sites.iter().enumerate())
                    .filter(|(_, s)| &s.caller == func && keep(s.span))
                    .map(move |(i, _)| (path.to_path_buf(), i))
            })
            .collect();
        join_sites(self, &sites, &mut part);
        part.catches = Vec::new();
        part
    }
}

/// What each call of `sites` running a callee's body there changes, and what its callees change
/// around the raises it lets through its clauses, mapped into the caller
/// ([`crate::raises::MayRaise::join_around`]).
fn call_effects(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    may: &crate::raises::MayRaise,
    local: &EffectSummary,
) -> Vec<crate::raises::CallEffects> {
    use crate::raises::CallEffects;
    let mut out = Vec::with_capacity(sites.len());
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        let mut call = CallEffects {
            span: site.span,
            whole: Targets::default(),
            raised: BTreeMap::new(),
        };
        let callees = (site.project_callees().iter())
            .filter_map(|bc| Some((bc, index.summary(&bc.callee)?)))
            .filter(|(_, callee)| body_runs_on_stack(site, callee));
        for (bc, callee) in callees {
            let map = |t: &Targets| targets_at_call(t, local, site, bc);
            call.whole.join(&map(&Targets::of_summary(callee)));
            let Some(raised) = callee.raises.as_deref() else {
                continue;
            };
            for (class, ways) in &raised.classes {
                if !may.lets_through(site.span, ways.mro.as_deref()) {
                    continue;
                }
                let sides = call.raised.entry(class.clone()).or_default();
                if let Some(a) = raised.around.get(class) {
                    sides.before.join(&map(&a.before));
                    sides.after.join(&map(&a.after));
                }
            }
        }
        out.push(call);
    }
    out
}

/// The targets `t` of a callee in the terms of the caller (whose local facts are `local`) at
/// `site`: a changed parameter is the caller's parameters, or the attribute of the caller's
/// `self`, the argument may be, or the shared state the caller hands it
/// ([`handed_changes`]); a change of an object the caller made itself does not outlive it, and
/// a shallow copy shares only a change below its top level ([`copy_shares`]). The callee's
/// `self` attributes are the caller's when the call is on the caller's `self`.
fn targets_at_call(
    t: &Targets,
    local: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
) -> Targets {
    let mut out = Targets {
        globals: t.globals,
        output: t.output,
        open: t.open,
        ..Targets::default()
    };
    let bits = |ps: &mut dyn Iterator<Item = u8>| {
        ps.filter(|p| *p < 64).fold(0, |acc, p| acc | (1u64 << p))
    };
    for (k, o) in bc.params.iter().enumerate().take(64) {
        if t.params & (1u64 << k) == 0 {
            continue;
        }
        let below = t.params_below & (1u64 << k) != 0;
        let whole = o.may_params | bits(&mut o.param.iter().map(|(p, _)| *p));
        let held = o.rare().typed_field_holder
            | bits(&mut (o.param.iter().filter(|(_, a)| a.is_some()).map(|(p, _)| *p)))
            | bits(&mut o.rare().param_elements.iter().map(|(p, _)| *p))
            | bits(&mut copy_shares(o, below).map(|(p, _)| *p).into_iter());
        out.params |= whole | held;
        out.params_below |= held | if below { whole } else { 0 };
        if let Some(attr) = &o.rare().self_attr {
            out.add_self_attr(attr);
        }
    }
    if site.recv_is_self {
        for attr in &t.self_attrs {
            out.add_self_attr(attr);
        }
    }
    let changes = |j: u8| {
        1u64.checked_shl(u32::from(j))
            .is_some_and(|bit| t.params & bit != 0)
    };
    out.globals |= (handed_changes(local, site, bc, changes))
        .any(|state| matches!(state, SharedState::Global(_)));
    out
}

/// The caller's parameter and the path a shallow copy `o` of it hands a callee: it shares a
/// change of the callee's parameter only below the copied top level (`below`).
fn copy_shares(o: &ArgOrigin, below: bool) -> Option<&(u8, Option<String>)> {
    o.rare().param_copy.as_ref().filter(|_| below)
}

/// Join into `may` what each call of `sites` running a callee's body there lets through its
/// clauses ([`crate::raises::MayRaise::join_call`]).
fn join_sites(index: &ProjectIndex, sites: &[(PathBuf, usize)], may: &mut crate::raises::MayRaise) {
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        // A callee summarized nowhere is no function heki reads: it raises nothing it knows of.
        let callees = (site.project_callees().iter())
            .filter_map(|bc| Some((bc, index.summary(&bc.callee)?)))
            .filter_map(|(bc, callee)| Some((bc, callee, callee.raises.as_deref()?)));
        for (bc, callee, raised) in callees {
            if body_runs_on_stack(site, callee) {
                let hop = Arc::new(site_hop(site, path, bc.callee.fqn()));
                may.join_call(site.span, raised, &hop);
            }
        }
    }
}

/// [`EffectSummary::param_calls`] of the parameters the function hands on ([`crate::HandedOn`]): its own
/// calls' facts joined with those of each call handing the parameter on, which are each callee's
/// facts of the parameter the call binds it to, mapped across the call
/// ([`guards::through_call`]). Such a call has the callee's call returned on every normal return
/// only when it binds that one callee, names every target, and has returned itself. A callee
/// without facts of a parameter it calls, or one of the function's own call-graph component
/// (so the facts need no fixpoint of their own), leaves the parameter without any; a callee whose
/// body does not run at the call, that does not call the parameter, or whose test the call
/// decides against adds nothing.
fn param_calls_through_hand_ons(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    in_scc: &dyn Fn(&FuncKey) -> bool,
    s: &mut EffectSummary,
) {
    let Some(calls) = s.param_calls.as_deref_mut() else {
        return;
    };
    if calls.values().all(|c| c.handed_on.is_none()) {
        return;
    }
    // Looked up by span once per call handing a parameter on: one pass over the sites.
    let mut by_span: FxHashMap<Span, Vec<&CallSite>> = FxHashMap::default();
    for site in (sites.iter())
        .map(|(path, i)| &index.files[path].call_sites[*i])
        .filter(|site| site.role == SiteRole::Call && site.runner == Runner::Caller)
    {
        by_span.entry(site.span).or_default().push(site);
    }
    calls.retain(|&p, call| match call.handed_on.take() {
        None => true,
        Some(on) => match through_hand_ons(
            index,
            &by_span,
            in_scc,
            p,
            (on.own).then(|| call.clone()),
            &on.calls,
        ) {
            Some(joined) => {
                *call = joined;
                true
            }
            None => false,
        },
    });
    if calls.is_empty() {
        s.param_calls = None;
    }
}

/// The facts of parameter `p` of [`param_calls_through_hand_ons`] from its own calls' `own` and
/// the calls handing it on at `spans`, whose sites `by_span` holds; `None` when they are not known.
fn through_hand_ons(
    index: &ProjectIndex,
    by_span: &FxHashMap<Span, Vec<&CallSite>>,
    in_scc: &dyn Fn(&FuncKey) -> bool,
    p: u8,
    own: Option<ParamCall>,
    spans: &[(Span, bool)],
) -> Option<ParamCall> {
    let mut joined = own;
    for &(span, returned) in spans {
        for site in by_span.get(&span).into_iter().flatten() {
            let callees = site.project_callees();
            for bc in callees {
                let bound = (bc.params.iter().take(64).enumerate())
                    .filter(|(_, arg)| arg.param == Some((p, None)))
                    .filter_map(|(k, _)| u8::try_from(k).ok());
                for k in bound {
                    if in_scc(&bc.callee) {
                        return None;
                    }
                    let callee = index.summary(&bc.callee)?;
                    let calls_k = (index.function_decl(&bc.callee))
                        .is_some_and(|d| d.calls_params & (1u64 << k) != 0);
                    if !calls_k || !runs_at_call(callee, site) {
                        continue;
                    }
                    let theirs = (callee.param_calls.as_deref())
                        .and_then(|calls| calls.get(&k))
                        .filter(|c| c.handed_on.is_none())?;
                    let Some(through) = guards::through_call(
                        site,
                        bc,
                        Some(&theirs.guards),
                        None,
                        &index.param_capacities,
                        &[],
                        guards::ResetLoops::default(),
                    ) else {
                        continue;
                    };
                    let here = ParamCall {
                        guards: through.guards,
                        on_every_return: returned
                            && theirs.on_every_return
                            && callees.len() == 1
                            && site.complete
                            && !callee.decorator_may_replace,
                        handed_on: None,
                    };
                    match &mut joined {
                        Some(call) => {
                            call.guards.join(&here.guards);
                            call.on_every_return |= here.on_every_return;
                        }
                        None => joined = Some(here),
                    }
                }
            }
        }
    }
    joined
}

/// [`crate::KeptFacts::must_read_self_attrs`] the function gets from the `self` methods it has
/// called and the properties it has read, and that returned, whenever it returns normally: the
/// attributes every target reads on every path, when the targets are every implementation the
/// call can run and each runs its body at every call (a cached property or function may hand
/// out what an earlier call computed). A callee of the function's own call-graph component adds nothing, so the fact
/// needs no fixpoint of its own. A name bound to two definitions gains nothing: each site's
/// paths are its own definition's, and a call runs one of them.
fn must_reads_through_self_calls(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    in_scc: &dyn Fn(&FuncKey) -> bool,
    s: &mut EffectSummary,
) {
    if s.must_exec.as_ref().is_some_and(|m| m.bound_twice) {
        return;
    }
    let mut gained: BTreeSet<AttrKeyPath> = BTreeSet::new();
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        if !site.on_every_return.returned {
            continue;
        }
        let Some(targets) = self_call_targets(index, site, in_scc) else {
            continue;
        };
        let mut common: Option<BTreeSet<AttrKeyPath>> = None;
        for (_, callee) in targets {
            let reads = callee.map(EffectSummary::must_read_self_attrs);
            let reads: BTreeSet<AttrKeyPath> = reads.into_iter().flatten().cloned().collect();
            common = Some(match common {
                None => reads,
                Some(c) => must_reads_of_both(&c, &reads),
            });
        }
        gained.extend(common.into_iter().flatten());
    }
    if gained.is_empty() {
        return;
    }
    s.kept_mut().must_read_self_attrs.extend(gained);
}

/// [`crate::KeptFacts::returns_holding_cached`] of the function from its cache flows, one per
/// definition bound to its name, each `self` call leaving what its targets may return holding
/// ([`self_call_leaves`]). A name the function removes by name holds what the walk of its flows
/// finds. Any other it may store a value under, itself or through a `self` call, may hold that
/// value beside what the walk finds for every name ([`EffectSummary::returns_holding_cached`]).
fn returns_keeping_through_self_calls(
    index: &ProjectIndex,
    func: &FuncKey,
    sites: &[(PathBuf, usize)],
    in_scc: &dyn Fn(&FuncKey) -> bool,
    s: &mut EffectSummary,
) {
    let flows =
        (index.func_files.get(func)).and_then(|path| index.files[path].cache_flows.get(func));
    let Some(flows) = flows else {
        return;
    };
    let mut by_span: FxHashMap<Span, Vec<&CallSite>> = FxHashMap::default();
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        if site.caller == *func && (site.recv_is_self || hands_instance(site)) {
            by_span.entry(site.span).or_default().push(site);
        }
    }
    // A call handing the instance to a function that removes entries of its own instance
    // removes them from this one, under the names the call passes ([`handed_call_leaves`]).
    let handed: Vec<String> = (by_span.values().flatten())
        .filter(|site| !site.recv_is_self)
        .flat_map(|site| {
            (site.project_callees().iter())
                .filter_map(|bc| Some((bc, instance_facts_at(index, site, bc, in_scc)?)))
        })
        .flat_map(|(bc, t)| caller_entry_names(&t.invalidates_cached, bc))
        .collect();
    s.invalidates_cached.extend(handed);
    let mut holding: BTreeMap<String, ReturnsHolding> = BTreeMap::new();
    let mut raising: BTreeMap<String, ReturnsHolding> = BTreeMap::new();
    // A function that removes no entry leaves each one held, whatever its flows say.
    if !s.invalidates_cached.is_empty() {
        let call_leaves = |span: Span, name: Option<&str>| {
            by_span.get(&span).map_or(CallLeaves::KEEPS, |sites| {
                (sites.iter())
                    .map(|site| call_leaves(index, site, name, in_scc))
                    .fold(CallLeaves::default(), CallLeaves::join)
            })
        };
        let every = s.invalidates_cached.contains("*");
        for flow in flows {
            let units = flow.blocks.iter().map(|b| 1 + b.events.len()).sum();
            let budget = Budget::of_graph("heki_effect::callgraph::returns_keeping", units);
            let also = (s.invalidates_cached.iter())
                .map(String::as_str)
                .filter(|name| *name != "*");
            for (name, held) in cache_flow::returns_keeping(flow, &budget, also, every, call_leaves)
            {
                for (into, held) in [(&mut holding, held.returns), (&mut raising, held.raises)] {
                    if held != ReturnsHolding::default() {
                        let joined = into.entry(name.clone()).or_default();
                        *joined = joined.join(held);
                    }
                }
            }
        }
    }
    let mut targets: FxHashSet<*const EffectSummary> = FxHashSet::default();
    let own = flows.iter().flat_map(CacheFlow::stored_names);
    // An entry a target names by its parameter is one under the name the call passes, which
    // the call's own removal adds to the names walked above.
    let through_calls = (by_span.values().flatten())
        .filter(|site| site.recv_is_self)
        .filter_map(|site| self_call_targets(index, site, in_scc))
        .flatten()
        .filter_map(|(_, t)| t)
        .filter(|t| targets.insert(std::ptr::from_ref(*t)))
        .filter_map(|t| t.kept.as_deref())
        .flat_map(|k| &k.returns_holding_cached)
        .filter(|(name, held)| held.stored && crate::param_naming_entry(name).is_none())
        .map(|(name, _)| name.as_str());
    let walked = |name: &str| name != "*" && s.invalidates_cached.contains(name);
    let size: usize = (flows.iter().flat_map(|f| &f.blocks))
        .map(|b| 1 + b.events.len())
        .sum();
    let limit = size.max(STORED_NAMES_KEPT);
    let mut stored: BTreeSet<&str> = BTreeSet::new();
    for name in own.chain(through_calls).filter(|name| !walked(name)) {
        stored.insert(name);
        if stored.len() > limit {
            stored = BTreeSet::from(["*"]);
            break;
        }
    }
    for name in stored {
        holding.entry(name.to_owned()).or_default().stored = true;
    }
    if !holding.is_empty() {
        s.kept_mut().returns_holding_cached = holding;
    }
    if !raising.is_empty() {
        s.kept_mut().raises_holding_cached = raising;
    }
}

/// What the call `site` leaves of the entry of the cached property `name` in the caller's
/// instance (`None`: of every entry at once): a `self` call as its targets' facts tell
/// ([`self_call_leaves`]), and a project call handed the instance as [`handed_call_leaves`].
/// The entry under the name a parameter of the caller binds
/// ([`crate::entry_named_by_param`]) is one only the callers that pass the name know: a call
/// that may remove some entry may remove that one, and the value from before may remain after
/// it ([`ReturnsHolding::may_remain`]), and any other call keeps it.
fn call_leaves(
    index: &ProjectIndex,
    site: &CallSite,
    name: Option<&str>,
    in_scc: &dyn Fn(&FuncKey) -> bool,
) -> CallLeaves {
    let leaves = |name| {
        if site.recv_is_self {
            self_call_leaves(index, site, name, in_scc)
        } else {
            handed_call_leaves(index, site, name, in_scc)
        }
    };
    if !name.is_some_and(|n| crate::param_naming_entry(n).is_some()) {
        return leaves(name);
    }
    if !leaves(None).removes {
        return CallLeaves::KEEPS;
    }
    let may_remain = ReturnsHolding {
        may_remain: true,
        ..ReturnsHolding::default()
    };
    CallLeaves {
        holding: may_remain,
        raised: may_remain,
        removes: true,
        reads: false,
    }
}

/// The caller's name, at the call binding `bc`, of the entry a callee's facts name `name`: the
/// name itself, or for one the callee names by its parameter ([`crate::entry_named_by_param`])
/// the string the call passes for it or its literal default (`None` for any other argument,
/// whose name heki cannot read).
fn caller_entry_name(name: &str, bc: &BoundCallee) -> Option<String> {
    match crate::param_naming_entry(name) {
        None => Some(name.to_owned()),
        Some(p) => bc.passed_key(p).0,
    }
}

/// The names the call binding `bc` makes the caller's [`EffectSummary::invalidates_cached`]
/// gain from the callee's `names` ([`caller_entry_name`]): an entry under a name heki cannot
/// read may be any entry, `*`.
fn caller_entry_names<'n>(
    names: &'n BTreeSet<String>,
    bc: &'n BoundCallee,
) -> impl Iterator<Item = String> + 'n {
    (names.iter()).map(|k| caller_entry_name(k, bc).unwrap_or_else(|| "*".to_owned()))
}

/// Whether the callee `t`, called binding `bc`, removes an entry under a name of its parameter
/// that the call passes in a form heki cannot read ([`caller_entry_name`]).
fn removes_unread(t: &EffectSummary, bc: &BoundCallee) -> bool {
    crate::entries_named_by_params(&t.invalidates_cached).any(|(_, p)| bc.passed_key(p).0.is_none())
}

/// Whether the callee `t`, called binding `bc`, may remove the entry `name` of the instance it
/// is handed by its facts ([`EffectSummary::invalidates_cached`], each name as the call makes
/// it, [`caller_entry_name`]): a name heki cannot read may be `name`. `None` asks for some entry.
fn removes_at_call(t: &EffectSummary, bc: &BoundCallee, name: Option<&str>) -> bool {
    match name {
        None => !t.invalidates_cached.is_empty(),
        Some(name) => {
            let names = &t.invalidates_cached;
            names.contains(name)
                || names.contains("*")
                || crate::entries_named_by_params(names)
                    .any(|(_, p)| bc.passed_key(p).0.is_none_or(|n| n == name))
        }
    }
}

/// What the callee `t`, called binding `bc`, may hold in the entry `name` of the instance it is
/// handed by `facts` ([`EffectSummary::returns_holding_cached`] or
/// [`EffectSummary::raises_holding_cached`]): under each name it removes by a parameter the
/// call passes `name` for, joined, and beside a value it may store under `name` where it does
/// not remove `name` by name too. Where it removes `name` under more than one spelling (its own
/// and a parameter's, or two parameters'), or also removes an entry under a name heki cannot
/// read (that name may be `name`), a value may remain there unless every walk says the entry is
/// absent, with no exact claim on it ([`ReturnsHolding::may_remain`]): no walk sees the removals
/// under the other spellings.
fn holding_at_call(
    t: &EffectSummary,
    bc: &BoundCallee,
    name: &str,
    facts: impl Fn(&EffectSummary, &str) -> ReturnsHolding,
) -> ReturnsHolding {
    let own = facts(t, name);
    let by_name = t.invalidates_cached.contains(name);
    let mut spellings = usize::from(by_name);
    let mut unread = false;
    let mut by_param: Option<ReturnsHolding> = None;
    for (k, p) in crate::entries_named_by_params(&t.invalidates_cached) {
        match bc.passed_key(p).0 {
            Some(n) if n == name => {
                spellings += 1;
                by_param = Some(by_param.unwrap_or_default().join(facts(t, k)));
            }
            Some(_) => {}
            None => unread = true,
        }
    }
    // A value one walk leaves may be one another removes after it (`pop(name)`,
    // `getattr(obj, name)`, then `pop("summary")` passed "summary"), or on a path the other
    // spelling's removal already took (`if dependent != name:`): only an entry every walk leaves
    // absent is known.
    let unsure = |held: ReturnsHolding| {
        if held.kept || held.computed || held.changed || held.open || held.may_remain {
            ReturnsHolding {
                may_remain: true,
                stored: held.stored,
                ..ReturnsHolding::default()
            }
        } else {
            held
        }
    };
    let held = match by_param {
        None => own,
        Some(held) if by_name || t.invalidates_cached.contains("*") => held.join(own),
        Some(held) => ReturnsHolding {
            stored: held.stored || own.stored,
            ..held
        },
    };
    if unread || spellings > 1 {
        unsure(held)
    } else {
        held
    }
}

/// What the `self` call `site` leaves of the entry of the cached property `name` in the caller's
/// instance (`None`: of every entry at once, [`ReturnsHolding::kept`], [`ReturnsHolding::open`]
/// and [`ReturnsHolding::may_remain`] only): what each of its targets ([`self_call_targets`]) may return
/// holding ([`EffectSummary::returns_holding_cached`]) and may hold where it raises
/// ([`EffectSummary::raises_holding_cached`]), joined, and whether some callee heki sees removes
/// the entry or reads the property (a target a decorator may replace included), each name as
/// the call makes it ([`removes_at_call`], [`holding_at_call`]). Open where some callee removes
/// the entry and heki cannot list the targets or one has no facts that hold for the caller's
/// instance: a call whose callees remove the entry nowhere keeps it, as any call. A callee of
/// `in_scc`, the caller's own call-graph component whose facts are not final yet, counts as
/// removing the entry whenever it returns: of a recursion that ends, the calls that return are
/// those of the paths that do. Where such a call raises, heki cannot tell.
fn self_call_leaves(
    index: &ProjectIndex,
    site: &CallSite,
    name: Option<&str>,
    in_scc: &dyn Fn(&FuncKey) -> bool,
) -> CallLeaves {
    let targets = self_call_targets(index, site, in_scc);
    let cyclic = (site.project_callees().iter()).any(|bc| in_scc(&bc.callee));
    let unknown = (targets.as_ref()).is_none_or(|t| t.iter().any(|(_, t)| t.is_none()));
    let callees =
        || (site.project_callees().iter()).filter_map(|bc| Some((bc, index.summary(&bc.callee)?)));
    let removes = callees().any(|(bc, s)| removes_at_call(s, bc, name)) || cyclic;
    let reads = name.is_some_and(|name| {
        callees().any(|(_, s)| s.reads_self_attrs.iter().any(|r| r.attr == name))
    });
    let targets: Vec<(&BoundCallee, &EffectSummary)> = (targets.into_iter().flatten())
        .filter_map(|(bc, t)| Some((bc, t?)))
        .collect();
    let known = ReturnsHolding {
        kept: !removes,
        open: unknown && removes && !cyclic,
        ..ReturnsHolding::default()
    };
    let known_raised = ReturnsHolding {
        kept: !removes,
        open: unknown && removes,
        ..ReturnsHolding::default()
    };
    leaves_of_targets(&targets, name, (known, known_raised), removes, reads)
}

/// What a call whose targets heki has the facts of ([`EffectSummary::returns_holding_cached`],
/// [`EffectSummary::raises_holding_cached`], each called binding its [`BoundCallee`]) leaves of
/// the entry `name` (`None`: of every entry at once): what each may return holding and hold
/// where it raises, joined with `known` (what the call leaves where it returns and where it
/// raises beside its targets' facts).
fn leaves_of_targets(
    targets: &[(&BoundCallee, &EffectSummary)],
    name: Option<&str>,
    (known, known_raised): (ReturnsHolding, ReturnsHolding),
    removes: bool,
    reads: bool,
) -> CallLeaves {
    // Every entry at once: what the target's walk over every name says, which a removal under
    // any name ends (a path it keeps passes none), and the value from before as it may remain
    // where it removes one under a name heki cannot read and not every entry.
    let every =
        |bc: &BoundCallee,
         t: &EffectSummary,
         facts: fn(&crate::KeptFacts) -> &BTreeMap<String, ReturnsHolding>| {
            if t.invalidates_cached.is_empty() {
                ReturnsHolding::KEPT
            } else if !t.invalidates_cached.contains("*") && removes_unread(t, bc) {
                ReturnsHolding {
                    may_remain: true,
                    ..ReturnsHolding::default()
                }
            } else {
                (t.kept.as_deref())
                    .and_then(|k| facts(k).get("*"))
                    .copied()
                    .unwrap_or_default()
            }
        };
    let holding = |(bc, t): &(&BoundCallee, &EffectSummary)| match name {
        Some(name) => holding_at_call(t, bc, name, EffectSummary::returns_holding_cached),
        None => every(bc, t, |k| &k.returns_holding_cached),
    };
    let raised = |(bc, t): &(&BoundCallee, &EffectSummary)| match name {
        Some(name) => holding_at_call(t, bc, name, EffectSummary::raises_holding_cached),
        None => every(bc, t, |k| &k.raises_holding_cached),
    };
    CallLeaves {
        holding: targets
            .iter()
            .map(holding)
            .fold(known, ReturnsHolding::join),
        raised: targets
            .iter()
            .map(raised)
            .fold(known_raised, ReturnsHolding::join),
        removes,
        reads,
    }
}

/// Whether the call `site` of a method hands the method's own instance (its first parameter as
/// itself) to a project callee.
pub fn hands_instance(site: &CallSite) -> bool {
    (site.project_callees().iter())
        .any(|bc| (bc.params.iter()).any(|arg| arg.param == Some((0, None))))
}

/// The facts of the callee `bc` of the call `site` on its own instance
/// ([`EffectSummary::invalidates_cached`], [`EffectSummary::returns_holding_cached`]) where they
/// hold for the caller's: the call binds the caller's instance to the first parameter of a
/// function whose own instance that parameter binds (one defined outside a class, or a method
/// called through its class), whose body runs at the call, that no decorator may replace, and
/// that is not of `in_scc`, the caller's own call-graph component, whose facts are not final yet.
fn instance_facts_at<'i>(
    index: &'i ProjectIndex,
    site: &CallSite,
    bc: &BoundCallee,
    in_scc: &dyn Fn(&FuncKey) -> bool,
) -> Option<&'i EffectSummary> {
    let callee = index.summary(&bc.callee)?;
    let binds_instance = (bc.params.first()).is_some_and(|arg| arg.param == Some((0, None)));
    (binds_instance
        && (callee.binds_self() || callee.owner_class_qualname.is_none())
        && runs_at_call(callee, site)
        && !callee.decorator_may_replace
        && !in_scc(&bc.callee))
    .then_some(callee)
}

/// What a project call on another receiver leaves of the entry of the cached property `name` in
/// the caller's instance (`None`: of every entry at once). Where it binds the instance to the
/// first parameter of functions whose facts on their own instance hold
/// ([`instance_facts_at`]), and some of them remove the entry by those facts (any entry, for
/// every entry at once) while none may remove it otherwise, it leaves what they may return
/// holding and hold where they raise, as the targets of a `self` call do
/// ([`leaves_of_targets`]), with the value from before as it may remain
/// ([`ReturnsHolding::may_remain`]) where one of them keeps it. Otherwise, where it is handed the
/// instance and every target it can run changes the parameter it binds it to under the name
/// (under some name, for every entry at once: [`EffectSummary::mutated_param_paths`]) and may
/// remove the value kept under it ([`EffectSummary::removes_kept`]), as `del obj.<name>` and a
/// removal from `obj.__dict__` do, the call may remove the entry. No fact of the target tells
/// whether it does on every path, or where it raises: the value from before may remain after
/// the call and where it raises, with no exact claim on it ([`ReturnsHolding::may_remain`]).
/// That answer stays what it is through the `self` calls of the caller's callers: unlike the
/// open answer of a `self` call whose code heki cannot see, no rule takes it for a removal. Any
/// other call leaves the entry as it was, changed.
fn handed_call_leaves(
    index: &ProjectIndex,
    site: &CallSite,
    name: Option<&str>,
    in_scc: &dyn Fn(&FuncKey) -> bool,
) -> CallLeaves {
    let may_remove = |bc: &BoundCallee| {
        let handed = (bc.params.iter().zip(0u8..)).filter(|(arg, _)| arg.param == Some((0, None)));
        index.summary(&bc.callee).is_some_and(|callee| {
            let removed = callee.removes_kept();
            let named = |path: &String| {
                name.map_or(!path.contains(['.', '[', '*']) && !path.is_empty(), |n| {
                    path == n
                }) && removed.removes(path)
            };
            runs_at_call(callee, site)
                && handed.clone().any(|(_, i)| {
                    (callee.mutated_param_paths.get(&i))
                        .is_some_and(|paths| paths.iter().any(named))
                })
        })
    };
    let callees = site.project_callees();
    let calls = site.complete
        && site.role == SiteRole::Call
        && site.runner == Runner::Caller
        && !callees.is_empty();
    let removes = |t: &EffectSummary, bc: &BoundCallee| removes_at_call(t, bc, name);
    let by_facts: Option<Vec<(&BoundCallee, &EffectSummary)>> = (callees.iter())
        .map(|bc| {
            let t = instance_facts_at(index, site, bc, in_scc)?;
            (removes(t, bc) || !may_remove(bc)).then_some((bc, t))
        })
        .collect();
    if calls && let Some(targets) = by_facts {
        if !targets.iter().any(|(bc, t)| removes(t, bc)) {
            return CallLeaves::KEEPS;
        }
        let known = ReturnsHolding::default();
        let leaves = leaves_of_targets(&targets, name, (known, known), true, false);
        // A function that keeps the entry on some path may still remove it at this call, as
        // its paths may turn on what the call passes (`if force:`): the value from before may
        // remain there, as after the call of a function the facts say nothing of.
        let may_remain = |held: ReturnsHolding| ReturnsHolding {
            kept: false,
            may_remain: held.may_remain || held.kept,
            ..held
        };
        return CallLeaves {
            holding: may_remain(leaves.holding),
            raised: may_remain(leaves.raised),
            ..leaves
        };
    }
    if calls && callees.iter().all(may_remove) {
        let may_remain = ReturnsHolding {
            may_remain: true,
            ..ReturnsHolding::default()
        };
        CallLeaves {
            holding: may_remain,
            raised: may_remain,
            removes: true,
            reads: false,
        }
    } else {
        CallLeaves::KEEPS
    }
}

/// The targets of the `self` call `site` whose facts hold for the caller's instance once the call
/// returned ([`must_reads_through_self_calls`], [`returns_keeping_through_self_calls`],
/// [`ProjectIndex::call_leaves_cached`]), one per target with the binding of its call (its
/// facts `None` where they do not apply: a static or class method, a callee of `in_scc`, a generator or an
/// unawaited coroutine function, one a decorator may replace), an abstract method left out as it
/// never runs. `None` unless the targets are every implementation the call can run, called by
/// the caller itself.
fn self_call_targets<'i, 's>(
    index: &'i ProjectIndex,
    site: &'s CallSite,
    in_scc: &dyn Fn(&FuncKey) -> bool,
) -> Option<Vec<(&'s BoundCallee, Option<&'i EffectSummary>)>> {
    if !site.recv_is_self
        || !site.complete
        || site.role != SiteRole::Call
        || site.runner != Runner::Caller
    {
        return None;
    }
    let mut targets = Vec::new();
    for bc in site.project_callees() {
        let callee = index.summary(&bc.callee);
        // An abstract method never runs: an override does.
        if callee.is_some_and(EffectSummary::is_abstract) {
            continue;
        }
        targets.push((
            bc,
            callee.filter(|callee| {
                callee.binds_self()
                    && !in_scc(&bc.callee)
                    && runs_at_call(callee, site)
                    && !callee.decorator_may_replace
            }),
        ));
    }
    Some(targets)
}

impl ProjectIndex {
    /// What the call `site` leaves of the entry of the cached property `prop` in the instance
    /// ([`call_leaves`]): for a `self` call, what its targets may return holding
    /// ([`ReturnsHolding::kept`] when one removes no entry named so or keeps it on some path,
    /// [`ReturnsHolding::open`] when heki cannot tell) and hold where they raise, and whether a
    /// callee removes the entry or reads the property. A project call handed the instance whose
    /// targets may remove the entry of the parameter they bind it to leaves the value from before
    /// as it may remain ([`ReturnsHolding::may_remain`], [`handed_call_leaves`]).
    pub fn call_leaves_cached(&self, site: &CallSite, prop: &str) -> CallLeaves {
        call_leaves(self, site, Some(prop), &|_| false)
    }
}

/// The reads both `a` and `b` make on every path ([`crate::KeptFacts::must_read_self_attrs`]): an
/// attribute read as a whole covers each of its keys.
pub(crate) fn must_reads_of_both(
    a: &BTreeSet<AttrKeyPath>,
    b: &BTreeSet<AttrKeyPath>,
) -> BTreeSet<AttrKeyPath> {
    let covers = |reads: &BTreeSet<AttrKeyPath>, r: &AttrKeyPath| {
        reads.contains(r)
            || reads.contains(&AttrKeyPath {
                attr: r.attr.clone(),
                const_key: None,
            })
    };
    a.iter()
        .chain(b)
        .filter(|r| covers(a, r) && covers(b, r))
        .cloned()
        .collect()
}

/// The must-facts the function gets from the project calls it makes whenever it returns
/// normally ([`CallSite::made_on_every_return`]): an effect every target of a complete call has
/// run whenever it returns ([`site_must_chain`]).
fn must_through_calls(index: &ProjectIndex, sites: &[(PathBuf, usize)], s: &mut EffectSummary) {
    if s.must_exec.as_ref().is_some_and(|m| m.bound_twice) {
        return;
    }
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        // A patch in force may bind any name the call rests on to a double.
        if site.under_patch {
            continue;
        }
        let kinds: BTreeSet<ExecEffectKind> = match &site.target {
            // A library target of a call running one of several: what it has on every call is
            // the call's with the other targets' (`site_steps`), which the function's own facts
            // do not take.
            CallTarget::Layer2 {
                effects,
                unconditional,
                ..
            } if site.one_of.is_some() => (effects.iter().copied())
                .filter(|e| unconditional & crate::effect_bit(*e) != 0)
                .collect(),
            _ => (site.project_callees().iter())
                .filter_map(|bc| index.summary(&bc.callee)?.must_exec.as_deref())
                .flat_map(|m| m.effects.keys().copied().chain(m.given.effects()))
                .collect(),
        };
        let kinds = kinds.into_iter().filter(|e| site.made_on_every_return(*e));
        for e in kinds {
            let found = site_steps(index, path, site, e, true, &mut |_| ControlFlow::Break(()));
            let Some(found) = found else {
                continue;
            };
            let must = s.must_exec.get_or_insert_with(Box::default);
            // The claim names every call the implementations end in, not only the kept
            // chain's.
            let witnesses = if found.witnesses.len() > 1 {
                found.witnesses
            } else {
                Vec::new()
            };
            if !found.needs.is_empty() {
                must.given.insert(e, found.needs, found.chain, witnesses);
                continue;
            }
            match must.effects.get(&e) {
                Some(kept) if kept.len() <= found.chain.len() => {}
                _ => {
                    must.effects.insert(e, found.chain);
                    if witnesses.is_empty() {
                        must.alternatives.remove(&e);
                    } else {
                        must.alternatives.insert(e, witnesses);
                    }
                }
            }
        }
    }
    // What the function runs whatever its callers pass needs nothing of them.
    if let Some(must) = &mut s.must_exec {
        let crate::MustExec { effects, given, .. } = &mut **must;
        given.retain(|c| effects.get(&c.effect).is_none());
    }
}

/// One implementation a call runs whenever it is made ([`ProjectIndex::must_targets`]): the
/// facts its body gives the caller, and the hops leading to it.
pub struct MustTarget<'s> {
    pub bc: &'s BoundCallee,
    pub facts: &'s EffectSummary,
    pub lead: Vec<Arc<CallHop>>,
    /// [`rewrites`] of the callee's chains.
    pub rewrite: bool,
}

impl ProjectIndex {
    /// The implementations the call at `site` (in file `path`) runs there, when they are every
    /// implementation it can run and each runs its body at the call as written: the call runs
    /// its targets there, on the caller's thread or task, and is complete
    /// ([`CallSite::complete`]); each target but an abstract method (which never runs) runs at
    /// the call, has no decorator that may replace it, and its name is bound once. `None` when a
    /// step fails.
    pub fn must_targets<'s>(
        &'s self,
        path: &Path,
        site: &'s CallSite,
    ) -> Option<Vec<MustTarget<'s>>> {
        if !site.runs_targets_here() || !site.complete {
            return None;
        }
        let mut out = Vec::new();
        for bc in site.project_callees() {
            let callee = self.summary(&bc.callee)?;
            if callee.is_abstract() {
                continue;
            }
            let as_written = runs_at_call(callee, site)
                && !callee.decorator_may_replace
                && !callee.must_exec.as_ref().is_some_and(|m| m.bound_twice);
            if !as_written {
                return None;
            }
            let d = (self.delivery(site, callee)).filter(|d| d.into == crate::Facts::Body)?;
            out.push(MustTarget {
                bc,
                facts: callee.facts(d.from)?,
                lead: lead_hops(site, path, &bc.callee, d.via),
                rewrite: rewrites(callee, d.from),
            });
        }
        Some(out)
    }
}

/// The locks the function attempts to take whenever it returns normally through the project
/// calls that have returned whenever it returns ([`crate::OnEveryReturn::returned`]): each
/// lock that every implementation of such a call attempts whenever it returns
/// ([`ProjectIndex::site_must_take`]), unless the function may give it back
/// (`LockFacts::gives_back`). A name bound to two definitions gains nothing, as for
/// [`must_through_calls`].
fn must_takes_through_calls(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    s: &mut EffectSummary,
) {
    if s.must_exec.as_ref().is_some_and(|m| m.bound_twice) {
        return;
    }
    let facts = s.lock_facts();
    let open: Vec<crate::locks::ObjRef> = (facts.acquires.iter())
        .filter(|(lock, acq)| !acq.on_every_return && !facts.gives_back.contains(*lock))
        .map(|(lock, _)| lock.clone())
        .collect();
    if open.is_empty() {
        return;
    }
    // Per lock, the shortest chain of the calls that take it on every return.
    let mut found: Vec<Option<crate::locks::LockAcquire>> = vec![None; open.len()];
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        if site.project_callees().is_empty() || !site.on_every_return.returned {
            continue;
        }
        for (lock, best) in open.iter().zip(&mut found) {
            if let Some(taken) = index.site_must_take(path, site, lock)
                && best
                    .as_ref()
                    .is_none_or(|b| taken.chain.len() < b.chain.len())
            {
                *best = Some(taken);
            }
        }
    }
    for (lock, taken) in open.iter().zip(found) {
        // The call's own transfer added the acquisition, in the same names.
        let (Some(taken), Some(acq)) = (taken, s.lock_facts_mut().acquires.get_mut(lock)) else {
            continue;
        };
        *acq = crate::locks::LockAcquire {
            guards: std::mem::take(&mut acq.guards),
            tests: std::mem::replace(&mut acq.tests, heki_ir::walk::Answer::Open),
            ..taken
        };
    }
}

/// Whether every implementation the call at `site` (in `path`) can run has run effect `e`
/// whenever the call returns ([`SiteMust`]): a Layer 2 call that has `e` whatever it does not
/// show, or a complete set of project targets whose bodies run at the call, each run as
/// written (its decorators call it each time), each having run `e` whenever it returns. An
/// abstract method never runs (an override does); a target that never returns normally has
/// run anything whenever it returns, and shows nothing.
pub(crate) fn site_must_chain(
    index: &ProjectIndex,
    path: &Path,
    site: &CallSite,
    e: ExecEffectKind,
) -> Option<SiteMust> {
    site_must_steps(index, path, site, e, &mut |_| ControlFlow::Break(()))
}

/// The chain of `must`'s [`crate::MustExec::given`] chains of `e` that a call binding `bc`
/// establishes: each test the chain needs is passed by the value the call binds there
/// ([`guards::given`]), or, with `caller_binds`, handed on to the caller's own parameter the call
/// passes. The chain needing the fewest of the caller's tests, then the shortest, with them.
fn given_chain<'m>(
    must: &'m crate::MustExec,
    e: ExecEffectKind,
    bc: &BoundCallee,
    caller_binds: bool,
) -> Option<(crate::ParamTests, &'m crate::GivenChain)> {
    must.given
        .of(e)
        .filter_map(|g| {
            let mut needs = Vec::new();
            for (p, test) in &g.needs {
                let b = bc.params.get(usize::from(*p))?.binding.as_ref()?;
                match guards::given(b, test) {
                    guards::Given::Holds => {}
                    guards::Given::Caller(q) if caller_binds => needs.push((q, test.clone())),
                    guards::Given::Caller(_) | guards::Given::Fails => return None,
                }
            }
            Some((needs, g))
        })
        .min_by_key(|(needs, g)| (needs.len(), g.chain.len()))
}

/// A step of a must-fact that does not hold: why a call has not been established to have run
/// an effect whenever it returns, or a call of a chain to have made the next one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MustGap {
    /// The call never returns normally: every target is abstract or always raises.
    NeverReturns,
    /// The caller returns normally on a path on which it has not made the call
    /// ([`CallSite::made_on_every_return`]).
    NotOnEveryReturn,
    /// The targets may not be every implementation the call can run ([`CallSite::complete`]).
    IncompleteTargets,
    /// The targets are every implementation the call can run as declarations of the Python
    /// environment say, which nothing pins ([`CallSite::unlocked`]).
    UnlockedLibraryType,
    /// The call does not run a body there and then: it iterates or hands on what a call
    /// returns, an API runs the callable, or the target (`Some`) is a generator or an
    /// `async def`.
    NotRunAtCall(Option<FuncKey>),
    /// A decorator of the target may not run its body on every call.
    Decorated(FuncKey),
    /// The target's name is bound to more than one definition.
    DefinedTwice(FuncKey),
    /// The target has not run the effect whenever it returns.
    WithoutTheFact(FuncKey),
    /// The Layer 2 call does not have the effect on every call
    /// (`CallTarget::Layer2::unconditional`).
    Conditional,
}

/// A [`MustGap`] at the call of the hop `hop` of a reported chain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HopGap {
    pub hop: usize,
    pub gap: MustGap,
}

/// The steps [`site_must_steps`] found open, told to `gaps`: a decision stops at the first one
/// (`ControlFlow::Break`), an explanation goes on through the others.
struct Steps<'g, G> {
    gaps: &'g mut G,
    open: bool,
}

impl<G: FnMut(MustGap) -> ControlFlow<()>> Steps<'_, G> {
    /// Records `gap`; true when the decision stops at it.
    fn stops_at(&mut self, gap: MustGap) -> bool {
        self.open = true;
        (self.gaps)(gap).is_break()
    }
}

/// The decision of [`site_must_chain`], telling each step that does not hold to `gaps`. Every
/// step that makes the decision fail is told, so the result is `None` exactly when `gaps` heard
/// of one. Past a call that runs no body at the call, the targets' facts are not read: they are
/// not what runs there. A call made by a function whose analysis rests on declarations of the
/// Python environment ([`EffectSummary::environment_types`]) is never established: its targets
/// and what reaches them are what those declarations say, and nothing pins them. The facts
/// propagation derives ([`site_steps`]) are kept, so only the reports change. Nor is a call made
/// while a patch is in force ([`CallSite::under_patch`]): it may run a double of any name it
/// rests on.
pub(crate) fn site_must_steps(
    index: &ProjectIndex,
    path: &Path,
    site: &CallSite,
    e: ExecEffectKind,
    gaps: &mut impl FnMut(MustGap) -> ControlFlow<()>,
) -> Option<SiteMust> {
    let patched = site.under_patch;
    if patched && gaps(MustGap::IncompleteTargets).is_break() {
        return None;
    }
    let unlocked = index
        .summary(&site.caller)
        .is_some_and(|caller| caller.environment_types);
    if unlocked && gaps(MustGap::UnlockedLibraryType).is_break() {
        return None;
    }
    // The call's own gaps of those kinds are the ones told above.
    let mut rest = |gap: MustGap| {
        let told = (gap == MustGap::IncompleteTargets && patched)
            || (gap == MustGap::UnlockedLibraryType && unlocked);
        if told {
            ControlFlow::Continue(())
        } else {
            gaps(gap)
        }
    };
    site_steps(index, path, site, e, false, &mut rest).filter(|_| !unlocked && !patched)
}

/// [`site_must_steps`], also taking, with `caller_binds`, the facts of the targets that hold
/// when the caller's callers pass values passing tests of its parameters ([`SiteMust::needs`]).
fn site_steps(
    index: &ProjectIndex,
    path: &Path,
    site: &CallSite,
    e: ExecEffectKind,
    caller_binds: bool,
    gaps: &mut impl FnMut(MustGap) -> ControlFlow<()>,
) -> Option<SiteMust> {
    let mut steps = Steps { gaps, open: false };
    if !index.runs_targets_at(site) {
        steps.stops_at(MustGap::NotRunAtCall(None));
        return None;
    }
    if let Some(target) = site.one_of {
        return one_of_steps(index, path, site, target.of, e, caller_binds, &mut steps);
    }
    if !site.complete {
        let gap = if site.unlocked {
            MustGap::UnlockedLibraryType
        } else {
            MustGap::IncompleteTargets
        };
        if steps.stops_at(gap) {
            return None;
        }
    }
    target_steps(index, path, site, e, caller_binds, &mut steps)
}

/// [`site_steps`] at a site of one of the `of` targets of a call running one of several
/// ([`CallSite::one_of`]): the call has run `e` whenever it returns when each target has, at
/// each of its sites at the call. A target heki does not resolve has no site there, and has not.
fn one_of_steps<G: FnMut(MustGap) -> ControlFlow<()>>(
    index: &ProjectIndex,
    path: &Path,
    site: &CallSite,
    of: u16,
    e: ExecEffectKind,
    caller_binds: bool,
    steps: &mut Steps<'_, G>,
) -> Option<SiteMust> {
    let members = (sites_of_call(&index.files[path].call_sites, site).iter())
        .filter_map(|s| Some((s, s.one_of?.at)));
    let mut seen: Vec<u16> = Vec::new();
    let mut out = SiteMust::default();
    for (member, at) in members {
        if !seen.contains(&at) {
            seen.push(at);
        }
        let Some(found) = target_steps(index, path, member, e, caller_binds, steps) else {
            continue;
        };
        out.needs.extend(found.needs);
        for witness in found.witnesses {
            if !out.witnesses.contains(&witness) {
                out.witnesses.push(witness);
            }
        }
        if out.chain.is_empty() || found.chain.len() < out.chain.len() {
            out.chain = found.chain;
        }
    }
    if seen.len() < usize::from(of) && steps.stops_at(MustGap::IncompleteTargets) {
        return None;
    }
    (!steps.open).then_some(out)
}

/// The sites the call of `site` records, a site of `sites`: those next to it at its span, in its
/// caller, as the extractor records a call's sites one after another. A site of another list has
/// none.
fn sites_of_call<'s>(sites: &'s [CallSite], site: &CallSite) -> &'s [CallSite] {
    let offset = (std::ptr::from_ref(site) as usize).wrapping_sub(sites.as_ptr() as usize);
    let at = (offset / std::mem::size_of::<CallSite>()).min(sites.len());
    let of_call = |s: &&CallSite| s.span == site.span && s.caller == site.caller;
    let start = at - sites[..at].iter().rev().take_while(of_call).count();
    let end = at + sites[at..].iter().take_while(of_call).count();
    &sites[start..end]
}

/// What the targets of `site` have run whenever the call returns ([`site_steps`], past the
/// steps of the call itself).
fn target_steps<G: FnMut(MustGap) -> ControlFlow<()>>(
    index: &ProjectIndex,
    path: &Path,
    site: &CallSite,
    e: ExecEffectKind,
    caller_binds: bool,
    steps: &mut Steps<'_, G>,
) -> Option<SiteMust> {
    match &site.target {
        CallTarget::Layer2 {
            symbol,
            effects,
            unconditional,
            ..
        } => {
            // The mask is computed only for a complete call or a target of a call running one
            // of several: of another, it tells nothing.
            let computed = site.complete || site.one_of.is_some();
            let has_it = effects.contains(&e) && unconditional & crate::effect_bit(e) != 0;
            if computed && !has_it && steps.stops_at(MustGap::Conditional) {
                return None;
            }
            (!steps.open).then(|| {
                let hop = Arc::new(site_hop(site, path, symbol.clone()));
                SiteMust {
                    chain: vec![Arc::clone(&hop)],
                    witnesses: vec![hop],
                    needs: Vec::new(),
                }
            })
        }
        CallTarget::Project(callees) => {
            let mut out = SiteMust::default();
            for bc in callees {
                let key = || bc.callee.clone();
                let callee = index.summary(&bc.callee);
                // An abstract method never runs.
                if callee.is_some_and(EffectSummary::is_abstract) {
                    continue;
                }
                // What the body has run is not what runs at a call that does not run it.
                if callee.is_some_and(|c| !runs_at_call(c, site)) {
                    if steps.stops_at(MustGap::NotRunAtCall(Some(key()))) {
                        return None;
                    }
                    continue;
                }
                if callee.is_some_and(|c| c.decorator_may_replace)
                    && steps.stops_at(MustGap::Decorated(key()))
                {
                    return None;
                }
                // A summary without facts has none.
                let must = callee.and_then(|c| c.must_exec.as_deref());
                // The chain, and the calls the callee's own implementations end in when they
                // differ.
                let found = match must.and_then(|m| Some((m.chain(e)?, m))) {
                    Some((chain, m)) => {
                        let ends = m.alternatives.get(&e).map_or(&[][..], Vec::as_slice);
                        Some((Vec::new(), chain, ends))
                    }
                    None => must
                        .filter(|m| !m.bound_twice)
                        .and_then(|m| given_chain(m, e, bc, caller_binds))
                        .map(|(needs, g)| (needs, g.chain.as_slice(), g.witnesses.as_slice())),
                };
                let Some((needs, chain, alternatives)) = found else {
                    let gap = if must.is_some_and(|m| m.bound_twice) {
                        MustGap::DefinedTwice(key())
                    } else {
                        MustGap::WithoutTheFact(key())
                    };
                    if steps.stops_at(gap) {
                        return None;
                    }
                    continue;
                };
                out.needs.extend(needs);
                let Some(sink) = chain.last() else {
                    continue;
                };
                // A callee whose own implementations end in different calls has each of them.
                let ends = if alternatives.is_empty() {
                    std::slice::from_ref(sink)
                } else {
                    alternatives
                };
                for end in ends {
                    if !out.witnesses.contains(end) {
                        out.witnesses.push(Arc::clone(end));
                    }
                }
                if out.chain.is_empty() || chain.len() + 1 < out.chain.len() {
                    // The callee's hops are shared, not copied: a chain through every caller up
                    // a call chain adds one hop per caller.
                    out.chain = std::iter::once(Arc::new(site_hop(site, path, bc.callee.fqn())))
                        .chain(chain.iter().cloned())
                        .collect();
                }
            }
            if !steps.open && out.chain.is_empty() && steps.stops_at(MustGap::NeverReturns) {
                return None;
            }
            (!steps.open).then_some(out)
        }
    }
}

/// Why must-facts do not hold, for the reports of one run: the call site each chain hop names,
/// found in a table built once, and each call's own gaps ([`site_must_steps`]) decided once and
/// shared by every report whose chain passes it. A report's walk visits only the hops of its
/// own chain, so the work grows with the chains the reports show.
pub struct MustExplainer<'i> {
    index: &'i ProjectIndex,
    sites: FxHashMap<(&'i Path, &'i FuncKey, Span), Vec<&'i CallSite>>,
    gaps: Mutex<SiteGaps>,
}

/// The gaps of each call site (by its address) for an effect ([`MustExplainer::site_gaps`]).
type SiteGaps = FxHashMap<(usize, ExecEffectKind), Arc<[MustGap]>>;

impl<'i> MustExplainer<'i> {
    pub fn new(index: &'i ProjectIndex) -> Self {
        let mut sites: FxHashMap<(&Path, &FuncKey, Span), Vec<&CallSite>> = FxHashMap::default();
        for (path, file) in &index.files {
            for site in &file.call_sites {
                sites
                    .entry((path.as_path(), &site.caller, site.span))
                    .or_default()
                    .push(site);
            }
        }
        Self {
            index,
            sites,
            gaps: Mutex::default(),
        }
    }

    /// The call site a chain's hop stands for: the call of its callee its caller makes there.
    pub fn site_of(&self, hop: &CallHop) -> Option<&'i CallSite> {
        let calls = |site: &&CallSite| match &site.target {
            CallTarget::Layer2 { symbol, .. } => *symbol == hop.callee,
            CallTarget::Project(callees) => callees.iter().any(|bc| bc.callee.fqn() == hop.callee),
        };
        self.sites
            .get(&(hop.path.as_path(), &hop.caller, hop.span))?
            .iter()
            .copied()
            .find(calls)
    }

    /// The gaps of [`site_must_steps`] at `site` for `e`, each told once.
    fn site_gaps(&self, path: &Path, site: &CallSite, e: ExecEffectKind) -> Arc<[MustGap]> {
        // The index is borrowed for the explainer's life, so a site's address names it.
        let key = (std::ptr::from_ref(site) as usize, e);
        let kept = self
            .gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        kept.unwrap_or_else(|| {
            let mut gaps = Vec::new();
            site_must_steps(self.index, path, site, e, &mut |gap| {
                gaps.push(gap);
                ControlFlow::Continue(())
            });
            let gaps: Arc<[MustGap]> = gaps.into();
            self.gaps
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, Arc::clone(&gaps));
            gaps
        })
    }

    /// Why the call at `site` (in `path`) has not been established to have run `e` whenever it
    /// returns, along `chain`, the chain a report shows from it: the gaps of each call on the
    /// chain, the first one's from [`site_must_steps`] and the others' also from their callers'
    /// returns ([`CallSite::made_on_every_return`]). The walk goes down while the function the
    /// chain enters has not run `e` whenever it returns, and that function's own gap gives way
    /// to the gaps found below it. Empty when the call has the fact.
    pub fn gaps_along(
        &self,
        path: &Path,
        site: &CallSite,
        e: ExecEffectKind,
        chain: &[CallHop],
    ) -> Vec<HopGap> {
        let mut out: Vec<HopGap> = Vec::new();
        // Per hop, the gap of the function the chain enters there, which the gaps below replace.
        let mut entered_gaps: Vec<(usize, usize)> = Vec::new();
        let mut at = Some((path, site));
        for hop in 0..chain.len() {
            let Some((path, site)) = at.take() else {
                break;
            };
            if hop > 0 && !site.made_on_every_return(e) {
                out.push(HopGap {
                    hop,
                    gap: MustGap::NotOnEveryReturn,
                });
            }
            let entered = chain.get(hop + 1).map(|h| &h.caller);
            for gap in self.site_gaps(path, site, e).iter() {
                if matches!(gap, MustGap::WithoutTheFact(k) if Some(k) == entered) {
                    entered_gaps.push((hop, out.len()));
                }
                out.push(HopGap {
                    hop,
                    gap: gap.clone(),
                });
            }
            let Some(next) = chain.get(hop + 1) else {
                break;
            };
            let entered_has_it = self
                .index
                .summary(&next.caller)
                .and_then(|c| c.must_exec.as_deref()?.chain(e))
                .is_some();
            if !entered_has_it {
                at = self.site_of(next).map(|s| (next.path.as_path(), s));
            }
        }
        let deepest = out.last().map_or(0, |g| g.hop);
        let replaced: FxHashSet<usize> = entered_gaps
            .into_iter()
            .filter(|&(hop, _)| deepest > hop)
            .map(|(_, i)| i)
            .collect();
        // A function is marked as resting on the environment's declarations when a callee is
        // ([`EffectSummary::environment_types`]): the deepest hop names the call that uses them.
        let unlocked_at = (out.iter())
            .filter(|g| g.gap == MustGap::UnlockedLibraryType)
            .map(|g| g.hop)
            .max();
        out.into_iter()
            .enumerate()
            .filter(|(i, g)| {
                !replaced.contains(i)
                    && (g.gap != MustGap::UnlockedLibraryType || Some(g.hop) == unlocked_at)
            })
            .map(|(_, g)| g)
            .collect()
    }
}

/// What a call has run whenever it returns ([`site_must_chain`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SiteMust {
    /// The shortest chain from the call to the effect: the call's own hop, then the hops of the
    /// callee's kept chain, shared with its summary.
    pub chain: SharedChain,
    /// Per implementation that returns normally, the call that has the effect at the end of its
    /// chain, where that call is (each call once).
    pub witnesses: SharedChain,
    /// The tests of the caller's parameters the targets' facts need
    /// ([`crate::MustExec::given`]); none for [`site_must_chain`], whose fact holds whatever the
    /// caller is passed.
    pub needs: crate::ParamTests,
}

impl SiteMust {
    /// The functions called with the effect at the end of the chains, each once.
    pub fn sinks(&self) -> BTreeSet<&str> {
        self.witnesses.iter().map(|h| h.callee.as_str()).collect()
    }

    /// What a report claims the call runs: each of [`Self::sinks`].
    pub fn target(&self) -> String {
        self.sinks().into_iter().collect::<Vec<_>>().join(", ")
    }

    /// The related locations of a report: the shortest chain, then each witness off it.
    pub fn related(&self) -> Vec<CallHop> {
        let off_chain = self.witnesses.iter().filter(|w| !self.chain.contains(w));
        self.chain
            .iter()
            .chain(off_chain)
            .map(|h| CallHop::clone(h))
            .collect()
    }
}

/// Takes from [`EffectSummary::returns_self_attrs`] of a cached property the attributes its
/// `self` calls whose results it discards read, when such a call writes an attribute that
/// reaches the cached value: one the getter reads itself or through a call reaching the value
/// (the attributes it returns included), so the call may have derived it from what it reads.
fn drop_attrs_read_by_discarded_calls<'s>(
    index: &'s ProjectIndex,
    self_calls: &[(&'s CallSite, &'s EffectSummary)],
    local: &'s EffectSummary,
    s: &mut EffectSummary,
) {
    let mut reaching: BTreeSet<&str> = local
        .reads_self_attrs
        .iter()
        .map(|r| r.attr.as_str())
        .collect();
    // `(reads, writes)` of each callee of a discarded `self` call.
    let mut discarded: Vec<(BTreeSet<&str>, BTreeSet<&str>)> = Vec::new();
    for &(site, callee) in self_calls {
        // What runs in the getter's body (a generator method's body does not run at the
        // call), as for the edge itself (`transfer`).
        let delivered = delivery(|k| index.summary(k), site, callee)
            .filter(|d| d.into == Facts::Body)
            .and_then(|d| callee.facts(d.from));
        let Some(facts) = delivered.filter(|_| callee.owner_class_qualname.is_some()) else {
            continue;
        };
        let reads = facts.reads_self_attrs.iter().map(|r| r.attr.as_str());
        if site.result_discarded {
            let writes = facts.mutates_self_attrs.iter().map(|w| w.attr.as_str());
            discarded.push((reads.collect(), writes.collect()));
        } else {
            reaching.extend(reads);
        }
    }
    let mut dropped: BTreeSet<&str> = BTreeSet::new();
    loop {
        let (reach, inert): (Vec<_>, Vec<_>) = std::mem::take(&mut discarded)
            .into_iter()
            .partition(|(_, writes)| !writes.is_disjoint(&reaching));
        discarded = inert;
        if reach.is_empty() {
            break;
        }
        for (reads, _) in reach {
            reaching.extend(reads.iter().copied());
            dropped.extend(reads);
        }
    }
    s.returns_self_attrs
        .retain(|a| !dropped.contains(a.as_str()));
}

/// Takes from [`EffectSummary::returns_self_attrs`] of a cached property each attribute whose
/// object it hands to constructions ([`EffectSummary::self_attrs_held_by_constructions`])
/// unless each construction of those classes in its body runs only project `__init__` methods,
/// each holding ([`EffectSummary::holds_params`]) every parameter the call binds the attribute's
/// object to. The `__init__` may be one a subclass inherits: its `holds_params` checks the store
/// on every class the instance may be, so a subclass binding a hook or descriptor under the
/// attribute's name clears it.
fn keep_attrs_constructions_hold(
    index: &ProjectIndex,
    sites: &[(PathBuf, usize)],
    local: &EffectSummary,
    s: &mut EffectSummary,
) {
    s.self_attrs_held_by_constructions.clear();
    let held_by = |attr: &str, site: &CallSite| {
        let callees = site.project_callees();
        !callees.is_empty()
            && callees.iter().all(|bc| {
                index.summary(&bc.callee).is_some_and(|init| {
                    let mut bound = (bc.params.iter().enumerate())
                        .filter(|(_, arg)| arg.rare().self_attr.as_deref() == Some(attr))
                        .map(|(p, _)| p)
                        .peekable();
                    bc.callee.qualname.ends_with(".__init__")
                        && bound.peek().is_some()
                        && bound.all(|p| p < 64 && init.holds_params & (1u64 << p) != 0)
                })
            })
    };
    // The constructions of each class, gathered once: a generated getter may construct many.
    let mut made: FxHashMap<&String, Vec<&CallSite>> = FxHashMap::default();
    for site in sites
        .iter()
        .map(|(path, i)| &index.files[path].call_sites[*i])
    {
        if let Some(class) = &site.constructs {
            made.entry(class).or_default().push(site);
        }
    }
    for (attr, classes) in &local.self_attrs_held_by_constructions {
        let holds = classes.iter().all(|class| {
            (made.get(class)).is_some_and(|sites| sites.iter().all(|site| held_by(attr, site)))
        });
        if !holds {
            s.returns_self_attrs.remove(attr);
        }
    }
}

/// Resolves the construction conditions of a function's local facts (`construction`) against
/// the final summaries of its callees. A callee of the SCC being computed has no final
/// `returns_new` yet, so a condition on one fails: the fixpoint stays monotone.
struct Resolver<'i> {
    index: &'i ProjectIndex,
    in_scc: &'i dyn Fn(&FuncKey) -> bool,
}

impl Resolver<'_> {
    /// Whether `cond` holds (for `own`, the new object must own its containers): the least kind
    /// of the objects its project functions return, and the tests of the function's inputs
    /// under which a store, its own or one of those functions', may have kept the object
    /// (`None` when one may keep it whatever the function is passed). A test of the state of an
    /// input of `filled` ([`Self::filled`]) the stores carry decides nothing; one holding at a
    /// store's call still rules out what it contradicts, since the fill may have come later.
    fn holds(&self, cond: &NewCond, own: bool, filled: u64) -> Option<(NewKind, MayGiven)> {
        let mut kind = NewKind::Own;
        let mut kept = MayGiven::default();
        for from in cond.returns() {
            let k = &from.callee;
            if (self.in_scc)(k) {
                return None;
            }
            let (r, stored) = (self.index.summary(k)?.returns_new).at_call(from.empty_params)?;
            if own && r == NewKind::Copy {
                return None;
            }
            kind = kind.min(r);
            kept.join(&given_at_call(stored, &from.at));
        }
        for keep in cond.keeps() {
            let given = match &keep.by {
                KeptBy::Callee(k, p) => self.index.summary(k)?.retained_given(*p),
                KeptBy::Store => MayGiven::given(Vec::new()),
                // A callee of the SCC has no final `returns_new` yet: its result may hold itself.
                KeptBy::ReadBack(k) if (self.in_scc)(k) => MayGiven::given(Vec::new()),
                KeptBy::ReadBack(k) if self.index.summary(k)?.returns_new.linked() => {
                    MayGiven::given(Vec::new())
                }
                KeptBy::ReadBack(_) => MayGiven::default(),
                // The holder is new at that call: it may have been kept where its function
                // stores it, and the value with it where the link into it ran too. Otherwise
                // it is old.
                KeptBy::Holder(from) if !(self.in_scc)(&from.callee) => {
                    let summary = self.index.summary(&from.callee)?;
                    if let Some((_, stored)) = summary.returns_new.at_call(from.empty_params) {
                        let mut at = from.at.clone();
                        at.known.extend(keep.at.known.iter().cloned());
                        kept.join(&given_at_call(stored, &at));
                        continue;
                    }
                    MayGiven::given(Vec::new())
                }
                KeptBy::Holder(_) => MayGiven::given(Vec::new()),
                // Only a change in place of that attribute's value carries it
                // (`Recorder::answer`), until a callee handed the object rebinds the attribute.
                KeptBy::Part(_) => MayGiven::given(Vec::new()),
                KeptBy::PartUntil(attr, handed) => {
                    let rebinds = handed.iter().any(|(callee, p)| {
                        !(self.in_scc)(callee)
                            && (self.index.summary(callee))
                                .is_some_and(|facts| facts.rebinds_param_attr(*p, attr))
                    });
                    if rebinds {
                        MayGiven::default()
                    } else {
                        MayGiven::given(Vec::new())
                    }
                }
            };
            kept.join(&given_at_call(&given, &keep.at));
        }
        let kept = guards::without_state_tests(&kept, filled);
        (!kept.always()).then_some((kind, kept))
    }

    /// The inputs of the function that may have been filled before the point `cond` answers for
    /// (of `param`, when it asks about a parameter): a test of their state there is not one of
    /// what the caller passes (`validate(child, errors)` before `if errors:`). The answer names
    /// the hand-overs: of the parameter asked about in its keeps, a callee changing it in place;
    /// of the others in its prior stores ([`Prior`]), such a callee, or a store keeping it where
    /// other code may fill it (`self.errors = errors`), also outright or past the stores a prior
    /// names.
    fn filled(&self, cond: &NewCond, param: Option<u8>) -> u64 {
        let filling =
            |keep: &Keep| matches!(&keep.by, KeptBy::Callee(callee, at) if self.fills(callee, *at));
        let own = (param.filter(|_| cond.keeps().iter().any(filling)))
            .map_or(0, |p| 1u64.checked_shl(u32::from(p)).unwrap_or(0));
        let others = cond.prior().map_or(0, |prior| {
            let kept = |keep: &Keep| keep.by == KeptBy::Store || filling(keep);
            (prior.tested.iter().filter(|(_, keep)| kept(keep)))
                .fold(prior.stored, |mask, (params, _)| mask | params)
        });
        own | others
    }

    /// Whether the project function `callee` may change in place what its parameter `p` holds,
    /// or keeps it whatever it is passed, where other code may (`Validator(errors)` storing
    /// `self.errors`): one of the call cycle being computed may.
    fn fills(&self, callee: &FuncKey, p: u8) -> bool {
        (self.in_scc)(callee)
            || (self.index.summary(callee)).is_none_or(|facts| {
                facts.changes_param(p, &ParamChange::Itself) || facts.retained_given(p).always()
            })
    }

    /// Whether `cond` holds whatever the function is passed, for the parameter `param` it asks
    /// about, if any.
    fn holds_always(&self, cond: &NewCond, own: bool, param: Option<u8>) -> bool {
        let filled = self.filled(cond, param);
        self.holds(cond, own, filled)
            .is_some_and(|(_, kept)| kept.never())
    }

    /// The construction, in the caller, of a write a callee makes to the object bound to its
    /// parameter, given that argument (`own`: an in-place change).
    fn through_arg(&self, arg: Option<&ArgOrigin>, own: bool) -> Construction {
        match arg.map(|o| &o.new_object) {
            Some(NewArg::New { kind, cond })
                if !(own && *kind == NewKind::Copy) && self.holds_always(cond, own, None) =>
            {
                Construction::Yes
            }
            Some(NewArg::Param { param, cond }) if self.holds_always(cond, own, Some(*param)) => {
                Construction::Param {
                    param: *param,
                    own,
                    cond: NewCond::default(),
                }
            }
            _ => Construction::No,
        }
    }

    /// The parameters already retained at a write or a forwarding call. Resolve a
    /// handover against the callee first, keeping the tests that the next call can decide,
    /// but those of the state of the inputs `filled` ([`Self::filled`]).
    fn prior(&self, cond: &NewCond, call: Option<(&CallSite, &BoundCallee)>, filled: u64) -> Prior {
        let Some(prior) = cond.prior() else {
            return Prior::default();
        };
        let mut out = Prior {
            stored: prior.stored,
            ..Prior::default()
        };
        // At a call, `filled` are the caller's inputs filled before it: the callee's tests of
        // them, and the caller's holding there, decide nothing. Among the function's own stores,
        // which may come before the fill, the tests holding at a store still decide.
        let at_call = call.map(|(site, bc)| {
            guards::opened(&CallTests::of_call(&bc.params, &site.guards), filled).into_owned()
        });
        for (params, keep) in &prior.tested {
            let single = NewCond::new(Vec::new(), vec![keep.clone()]);
            let Some((_, given)) = self.holds(&single, false, 0) else {
                out.stored |= params;
                continue;
            };
            let given = match &at_call {
                Some(at) => given_at_call(&given, at),
                None => guards::without_state_tests(&given, filled),
            };
            for tests in given.alternatives() {
                if tests.is_empty() {
                    out.stored |= params;
                } else {
                    out.store(
                        *params,
                        &Keep {
                            by: KeptBy::Store,
                            at: CallTests {
                                args: Vec::new(),
                                known: tests.clone(),
                            },
                        },
                    );
                }
            }
        }
        out
    }

    /// Judge each write with the stores that precede it. Only a route through the
    /// boundary carries earlier stores back up the calls forwarding a parameter.
    fn through_param(
        &self,
        (site, bc): (&CallSite, &BoundCallee),
        param: u8,
        own: bool,
        before: &NewCond,
        forward: bool,
    ) -> Construction {
        let arg = bc.params.get(usize::from(param));
        let mut answer = self.through_arg(arg, own);
        let (cond, asked) = match arg.map(|o| &o.new_object) {
            Some(NewArg::New { cond, .. }) => (cond, None),
            Some(NewArg::Param { param, cond }) => (cond, Some(*param)),
            _ => return answer,
        };
        // An input of the caller filled before the call: the callee's tests of it there, in
        // the caller's terms, decide nothing.
        let filled = self.filled(cond, asked);
        let prior = self.prior(before, Some((site, bc)), filled);
        // A relay can pass one parameter twice. A guarded store through either
        // argument then follows that parameter itself until a caller decides the guard.
        let aliases =
            cond.prior().map_or(0, |p| p.aliases) | 1u64.checked_shl(u32::from(param)).unwrap_or(0);
        if prior.stored & aliases != 0 {
            return Construction::No;
        }
        if forward && let Construction::Param { cond: next, .. } = &mut answer {
            let mut stores = self.prior(cond, None, filled);
            stores.stored |= bound_params(prior.stored, bc);
            for (params, keep) in prior.tested {
                stores.store(bound_params(params, bc), &keep);
            }
            *next = NewCond::default().with_prior(stores);
        } else if prior.tested.iter().any(|(mask, _)| mask & aliases != 0) {
            return Construction::No;
        }
        answer
    }

    /// The final fact of `func` ([`crate::fresh::FreshReturns::resolved`]): its local fact when
    /// each project function it names returns a new container of the same kind on every return
    /// (by its final fact, outside the SCC being computed).
    fn resolve_fresh_return(&self, func: &FuncKey) -> Option<FreshReturn> {
        let file = &self.index.files[&self.index.func_files[func]];
        let local = file.opt_in_tables.as_ref()?.fresh_returns.local.get(func)?;
        let mut fact = FreshReturn {
            calls: Vec::new(),
            ..*local
        };
        local
            .calls
            .iter()
            .all(|k| {
                let callee = self.index.fresh_return(k).filter(|_| !(self.in_scc)(k));
                fact.join_callee(callee)
            })
            .then_some(fact)
    }

    /// A local construction with its conditions resolved (`None`: it has none to resolve). The
    /// stores that may have kept a parameter's object before the write under tests of the
    /// function's inputs (`if register: KEPT.append(child)`) stay with the write as stores of
    /// that parameter under those tests, which each call decides
    /// ([`Self::through_param`]): a call passing `register=False` hands over an object nothing
    /// kept.
    fn resolved(&self, construction: &Construction) -> Option<Construction> {
        Some(match construction {
            Construction::Pending { cond, own } if self.holds_always(cond, *own, None) => {
                Construction::Yes
            }
            Construction::Param { param, own, cond } if !cond.is_empty() => {
                let filled = self.filled(cond, Some(*param));
                let Some((_, kept)) = self.holds(cond, *own, filled) else {
                    return Some(Construction::No);
                };
                let mut prior = self.prior(cond, None, filled);
                let bit = 1u64.checked_shl(u32::from(*param)).unwrap_or(0);
                for tests in kept.alternatives() {
                    let keep = Keep {
                        by: KeptBy::Store,
                        at: CallTests {
                            args: Vec::new(),
                            known: tests.clone(),
                        },
                    };
                    prior.store(bit, &keep);
                }
                Construction::Param {
                    param: *param,
                    own: *own,
                    cond: NewCond::default().with_prior(prior),
                }
            }
            Construction::Pending { .. } => Construction::No,
            _ => return None,
        })
    }

    /// Resolve the conditions of the function's own writes and of its returned object.
    fn resolve_own(&self, s: &mut EffectSummary) {
        let pending: Vec<(TypedFieldWriteSite, Construction)> = (s.typed_field_write_sites.iter())
            .filter_map(|t| Some((t.clone(), self.resolved(&t.construction)?)))
            .collect();
        let unresolved: Vec<(UnresolvedWriteSite, Construction)> = (s.unresolved_write_sites)
            .iter()
            .filter_map(|t| Some((t.clone(), self.resolved(&t.construction)?)))
            .collect();
        for (mut t, construction) in unresolved {
            s.unresolved_write_sites.remove(&t);
            t.construction = construction;
            s.unresolved_write_sites.insert(t);
        }
        for (mut t, construction) in pending {
            s.typed_field_write_sites.remove(&t);
            t.construction = construction;
            s.typed_field_write_sites.insert(t);
        }
        if let ReturnsNew::New {
            kind,
            cond,
            elements_of,
            kept,
            linked,
        } = &s.returns_new
            && !cond.is_empty()
        {
            s.returns_new = match self.holds(cond, false, 0) {
                Some((k, stored)) => {
                    let mut kept = kept.clone();
                    kept.join(&stored);
                    // `holds` found every function the result comes from outside the SCC.
                    let summary = |f: &NewFrom| self.index.summary(&f.callee);
                    let through_callee = (cond.returns().iter())
                        .any(|f| summary(f).is_some_and(|c| c.returns_new.linked()));
                    ReturnsNew::New {
                        kind: (*kind).min(k),
                        cond: NewCond::default(),
                        elements_of: *elements_of,
                        kept,
                        linked: *linked || through_callee,
                    }
                }
                None => ReturnsNew::No,
            };
        }
    }
}

/// `MUT202` return flow across one call whose result the caller may return: a callee whose
/// result is shared (an `@lru_cache` function, a declared producer, or a function that returns
/// one's value) makes the caller return a shared value too.
fn return_flow_edge(
    s: &mut EffectSummary,
    contracts: Option<&dyn crate::Contracts>,
    caller: &FuncKey,
    site: &CallSite,
    bc: &BoundCallee,
    callee: &EffectSummary,
    path: &Path,
) {
    if site.returned.is_none() && site.returned_flows.is_none() || !runs_at_call(callee, site) {
        return;
    }
    let fqn = bc.callee.fqn();
    let hop = Arc::new(CallHop {
        caller: caller.clone(),
        callee: fqn.clone(),
        span: site.span,
        path: path.to_path_buf(),
    });
    // The callee's returned value, its chains starting below the call (`relabel` adds the call).
    let declared = || contracts.and_then(|c| c.readonly_producer(&fqn, &bc.callee.qualname));
    let (produced, items) = readonly::call_result(Some(callee), &fqn, declared);
    if produced.is_none() && items.is_none() {
        return;
    }
    // What the callee returns under tests of its parameters is returned here under the tests
    // they come to at the call and the tests of the exits returning it.
    let at = CallTests::of_call(&bc.params, &site.guards);
    let exit_tests = s.exit_tests.take();
    let relabel = |r: &ProtectedReturn, exits: u64| {
        let mut r = r.at_call(|when| returned_given(when, &at, exit_tests.as_deref(), exits))?;
        for origin in r.origins_mut() {
            origin.chain.insert(0, hop.clone());
        }
        Some(r)
    };
    let whole = (site.returned).map(|step| readonly::ItemFlow {
        read: readonly::Projection::NONE,
        into: readonly::ItemPath::ROOT,
        step,
        exits: 0,
    });
    let flows = (site.returned_flows.as_deref()).map_or(whole.as_slice(), Vec::as_slice);
    for flow in flows {
        let (root, into) = (&mut s.returns_protected, &mut s.returned_items);
        let relabel = |r: &ProtectedReturn| relabel(r, flow.exits);
        readonly::returned_into(root, into, produced.as_ref(), items, *flow, &relabel);
    }
    s.exit_tests = exit_tests;
}

/// `MUT112` return flow: what the project calls whose results the function may return
/// (`EffectSummary::return_origins`) return, with the arguments bound to the parameters each
/// callee returns in their place, through the calls whose results those arguments may be in
/// turn, and through the phis the function's origin walks met (`ReturnOrigins::nodes`).
/// `sites` are the function's call sites.
///
/// Each call result and each phi is resolved once: what it is of its own (for a call, what its
/// callees return of their own and of the arguments' known origins), joined with what the call
/// results and phis it depends on resolve to, to a fixpoint over those dependencies (a loop makes
/// a call or a phi depend on itself). The fixpoint only joins, and each change adds a kind or a
/// parameter to one value, so it ends after a bounded number of changes per value.
fn returned_results(index: &ProjectIndex, sites: &[(PathBuf, usize)], s: &mut EffectSummary) {
    let Some(facts) = s.return_origins.as_deref_mut() else {
        return;
    };
    let at: FxHashMap<Span, &CallSite> = sites
        .iter()
        .map(|(path, i)| &index.files[path].call_sites[*i])
        .filter(|site| site.role == SiteRole::Call && site.runner == Runner::Caller)
        .filter(|site| !site.project_callees().is_empty())
        .map(|site| (site.span, site))
        .collect();
    // The calls and phis, by position: what each resolves to so far, and what it depends on,
    // each with whether it reaches it as an element.
    let mut index_of: FxHashMap<Resolved, usize> = FxHashMap::default();
    let mut value: Vec<Origins> = Vec::new();
    let mut needs: Vec<Vec<(Resolved, bool)>> = Vec::new();
    let mut pending: Vec<Resolved> = std::iter::once(&facts.returned)
        .chain(facts.ways.iter().map(|w| &w.origins))
        .flat_map(|local| {
            (local.results.iter().map(|r| Resolved::Call(r.span)))
                .chain(local.nodes.iter().map(|n| Resolved::Node(*n)))
        })
        .collect();
    while let Some(item) = pending.pop() {
        if index_of.contains_key(&item) {
            continue;
        }
        let mut own = Origins::default();
        let mut deps: Vec<(Resolved, bool)> = Vec::new();
        // The dependencies of origins an argument or a phi has, reached as an element or not.
        let depend = |local: &LocalOrigins, element: bool, deps: &mut Vec<(Resolved, bool)>| {
            deps.extend(
                local
                    .results
                    .iter()
                    .map(|r| (Resolved::Call(r.span), element || r.element)),
            );
            deps.extend(local.nodes.iter().map(|n| (Resolved::Node(*n), element)));
        };
        match item {
            Resolved::Call(span) => {
                let callees = at.get(&span).into_iter().flat_map(|site| {
                    site.project_callees()
                        .iter()
                        .filter_map(move |bc| Some((site, bc, index.summary(&bc.callee)?)))
                        .filter(|(site, _, callee)| runs_at_call(callee, site))
                });
                for (site, bc, callee) in callees {
                    let returned = callee.return_origin_facts().at_call(site, bc);
                    own.join(Origins {
                        params: 0,
                        elements: 0,
                        ..returned
                    });
                    for (j, arg) in bc.params.iter().enumerate().take(64) {
                        let (itself, element) = (
                            returned.params & (1u64 << j) != 0,
                            returned.elements & (1u64 << j) != 0,
                        );
                        let Some(local) =
                            arg.rare().origins.as_deref().filter(|_| itself || element)
                        else {
                            continue;
                        };
                        if itself {
                            own.join(local.known);
                            depend(local, false, &mut deps);
                        }
                        if element {
                            own.join(local.known.element());
                            depend(local, true, &mut deps);
                        }
                    }
                }
            }
            Resolved::Node(n) => {
                let local = &facts.nodes[n as usize];
                own.join(local.known);
                depend(local, false, &mut deps);
            }
        }
        pending.extend(deps.iter().map(|(dep, _)| *dep));
        index_of.insert(item, value.len());
        value.push(own);
        needs.push(deps);
    }
    // What each value's resolution reaches, with whether as an element.
    let mut users: Vec<Vec<(usize, bool)>> = vec![Vec::new(); value.len()];
    for (user, deps) in needs.iter().enumerate() {
        for (dep, element) in deps
            .iter()
            .filter_map(|(dep, e)| Some((*index_of.get(dep)?, *e)))
        {
            users[dep].push((user, element));
        }
    }
    let mut work: Vec<usize> = (0..value.len()).collect();
    while let Some(dep) = work.pop() {
        for &(user, element) in &users[dep] {
            let add = if element {
                value[dep].element()
            } else {
                value[dep]
            };
            let before = value[user];
            value[user].join(add);
            if value[user] != before {
                work.push(user);
            }
        }
    }
    // What the calls and phis a returned value may be resolve to.
    let resolved = |local: &LocalOrigins| {
        let mut out = Origins::default();
        let items = (local
            .results
            .iter()
            .map(|r| (Resolved::Call(r.span), r.element)))
        .chain(local.nodes.iter().map(|n| (Resolved::Node(*n), false)));
        for (item, element) in items {
            let v = value[index_of[&item]];
            out.join(if element { v.element() } else { v });
        }
        out
    };
    let returned = resolved(&facts.returned);
    facts.returned.known.join(returned);
    // Held state a call or phi brings is kept where heki does not see.
    if returned.held {
        facts.returned.held_in = None;
    }
    for way in &mut facts.ways {
        let returned = resolved(&way.origins);
        way.origins.known.join(returned);
    }
}

/// A value [`returned_results`] resolves: a project call's result (by its span) or a phi (by its
/// position in `ReturnOrigins::nodes`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Resolved {
    Call(Span),
    Node(u32),
}

/// One call of a project callee: the call site, the callee it binds, its summary, and the
/// facts of it the site runs.
#[derive(Clone, Copy)]
struct Edge<'e> {
    site: &'e CallSite,
    bc: &'e BoundCallee,
    callee: &'e EffectSummary,
    facts: &'e EffectSummary,
    /// The caller's drops ([`drops_through_calls`]).
    drops: &'e [CallDrop],
}

/// Transfer the facts of one resolved callee across one call site into the caller: the facts
/// the site runs ([`delivery`]), into the caller's body or into what iterating the caller's
/// result runs. The caller's local summary is `local`. Returns the
/// caller's parameters the callee consumes at the call (`MUT106`, a must-fact the caller
/// takes only when every candidate of the call consumes them).
#[allow(clippy::too_many_arguments)]
fn apply_edge(
    index: &ProjectIndex,
    s: &mut EffectSummary,
    local: &EffectSummary,
    caller: &FuncKey,
    site: &CallSite,
    bc: &BoundCallee,
    callee: &EffectSummary,
    path: &Path,
    resolver: &Resolver<'_>,
    drops: &[CallDrop],
) -> u64 {
    keep_bound(s, site, bc, callee);
    let Some(d) = delivery(|k| index.summary(k), site, callee) else {
        return 0;
    };
    let Some(facts) = callee.facts(d.from) else {
        return 0;
    };
    let lead = lead_hops(site, path, &bc.callee, d.via);
    let rewrite = rewrites(callee, d.from);
    // Single-pass consumption (`MUT106`): a callee iterating its parameter k to exhaustion
    // consumes the caller's parameter passed as argument k when the callee's body runs at the
    // call, provided every call receiving that parameter runs on each normal path of the caller.
    let consumed = if d.from == Facts::Body && d.into == Facts::Body {
        caller_params(facts.consumes_params, bc)
    } else {
        0
    };
    let target = match d.into {
        Facts::Body => s,
        Facts::Result => s.iterated.get_or_insert_with(Box::default),
    };
    let here = constructs_at_call(&d, callee, site).then_some(resolver);
    let edge = Edge {
        site,
        bc,
        callee,
        facts,
        drops,
    };
    transfer(index, target, local, &edge, &lead, rewrite);
    target.join_removes_kept(facts.removes_kept());
    if index.typed_writes == crate::TypedWrites::Propagated
        && !site.passes_copies()
        && (!facts.typed_field_write_sites.is_empty() || !facts.mutated_param_paths.is_empty())
    {
        // The functions the chains gain at this call: the callee, and the one iterating it.
        let contexts = index.contracts.as_deref().map_or(0, |c| {
            let overriding = |k: &FuncKey| {
                (index.summary(k).and_then(|s| s.override_roles.as_deref()))
                    .map_or(0, |roles| roles.writer_contexts)
            };
            std::iter::once(&bc.callee)
                .chain(d.via)
                .fold(0, |acc, k| acc | c.writer_contexts(k) | overriding(k))
        });
        transfer_typed_writes(
            index,
            target,
            caller,
            (site, path),
            bc,
            callee,
            facts,
            &lead,
            rewrite,
            here,
            contexts,
        );
    }
    consumed
}

/// Add the closure cells the callee's `facts` change to `t` (of the caller whose local summary
/// is `local`), except the caller's own variables whose change stays inside its call: one the
/// callee rebinds, or one the caller binds only to new containers.
fn add_cell_changes(
    t: &mut EffectSummary,
    local: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
    facts: &EffectSummary,
) {
    let leaving: Vec<&CellChange> = facts
        .changes_cells()
        .iter()
        .filter(|cell| {
            let own = cell.owner == site.caller.qualname
                && bc.callee.module == site.caller.module
                && (cell.rebinds || local.new_cells().contains(&cell.name));
            !own
        })
        .collect();
    if !leaving.is_empty() {
        t.change_shared_state(|f| f.cells.extend(leaving.into_iter().cloned()));
    }
}

/// The shared state the caller (whose local summary is `local`) hands to the callee `bc` at
/// `site` as an argument the callee changes (`changes`: by the callee's parameter).
fn handed_changes<'l>(
    local: &'l EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
    changes: impl Fn(u8) -> bool,
) -> impl Iterator<Item = &'l SharedState> {
    let ci = site
        .project_callees()
        .iter()
        .position(|b| std::ptr::eq(b, bc))
        .expect("an edge's callee is one of its call site's callees");
    (local.handed_at(site.span, ci))
        .filter(move |h| changes(h.param))
        .map(|h| &h.state)
}

/// Add to `t` the shared state the caller (whose local summary is `local`) hands to the callee
/// `bc` at `site` when the callee's `facts` change that argument (`helper(CACHE)`, a method of a
/// module-level object changing `self`).
fn add_handed_changes(
    t: &mut EffectSummary,
    local: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
    facts: &EffectSummary,
) {
    if local.shared_state.is_none() {
        return;
    }
    let changed: Vec<&SharedState> =
        handed_changes(local, site, bc, |j| facts.changes_argument(j)).collect();
    if changed.is_empty() {
        return;
    }
    t.change_shared_state(|f| {
        for state in changed {
            match state {
                SharedState::Global(_) => f.globals = true,
                SharedState::Cell(cell) => f.cells.push(cell.clone()),
            }
        }
    });
}

/// Add the facts of `edge` to `t`, a summary of the caller whose local summary is `local`;
/// `lead` and `rewrite` build each chain ([`extend_chain`]).
fn transfer(
    index: &ProjectIndex,
    t: &mut EffectSummary,
    local: &EffectSummary,
    edge: &Edge<'_>,
    lead: &[Arc<CallHop>],
    rewrite: bool,
) {
    let Edge {
        site,
        bc,
        callee,
        facts,
        drops,
    } = *edge;
    // The binding the callee's tests read: `bc` itself stays the site's callee.
    let tested = guards::tested_binding(bc, facts);
    let origin = |k: usize| bc.params.get(k);

    // A recursion raises on the stack it runs on: a worker thread's is not the caller's.
    if facts.call_cycle.is_some() && site.runner != Runner::Worker {
        let fact = WayFact::CallCycle;
        let arrival = plain_arrival(facts, callee, fact, site, bc);
        let had = t.call_cycle.is_some();
        match arrival {
            Arrival::Never => {}
            Arrival::Always(()) => t.clear_provided(fact),
            Arrival::Provided(_) => {
                t.add_provided_fact(fact, had, &arrival.needs(), |w| w.call_cycle = true);
            }
        }
        if !matches!(arrival, Arrival::Never) {
            t.call_cycle = t.call_cycle.max(Some(CallCycle::Reaches));
        }
    }

    // a. Offload wrappers: a callee offloading its parameter k offloads the caller's
    //    parameter p when argument k is p. The offloaded callable is never called here,
    //    so its blocking effects never reach the caller.
    t.offloads_blocking_params |= caller_params(facts.offloads_blocking_params, bc);

    // b. Execution effects, with the shortest chain to each. An effect whose guard the call
    //    decides against does not run here; the others take the call's guards and the
    //    callee's undecided tests of caller inputs (except of an attribute the caller assigns
    //    itself). The effects only implementations of classes the arguments cannot be reach do
    //    not run ([`arrival`]).
    for e in facts
        .direct_exec_effects
        .iter()
        .chain(&facts.transitive_exec_effects)
    {
        // Work run on a worker thread does not block the caller's thread.
        if site.hides(*e) {
            continue;
        }
        let arrival = arrival(facts, callee, *e, site, bc);
        let Some(tail) = arrival.tail() else {
            continue;
        };
        let handed = index.handed_call(site);
        let Some(mut through) = guards::through_call(
            site,
            &tested,
            facts.exec_guards.get(e),
            handed.map(|(by, call)| (&by.helper, &call.guards)),
            &index.param_capacities,
            drops,
            guards::ResetLoops::default(),
        ) else {
            continue;
        };
        through.guards.retain_inputs(|g| {
            g.subject.attr.as_ref().is_none_or(|a| {
                !local
                    .mutated_param_paths
                    .get(&g.subject.param)
                    .is_some_and(|paths| paths.contains(a))
            })
        });
        let new = t.transitive_exec_effects.insert(*e);
        let had = !new || t.direct_exec_effects.contains(e);
        guards::add_occurrence(&mut t.exec_guards, *e, had, &through.guards);
        match add_provided_effect(t, *e, had, &arrival, lead, rewrite) {
            KeptChain::Kept => {}
            kept => {
                if matches!(kept, KeptChain::Replaced) {
                    t.exec_chains.remove(e);
                    t.forget_ways(*e);
                }
                for w in witness::ways_at_call(facts, *e, site, bc, tail) {
                    let chain = extend_chain(lead, w.tail, rewrite);
                    t.add_way(*e, w.needs, w.cleanup, chain, false);
                }
            }
        }
    }

    // A worker in another process changes copies of the arguments and module state of its own:
    // only what it runs reaches the caller.
    if site.passes_copies() {
        return;
    }

    // Shared state that outlives the call.
    if facts.changes_globals() && !t.changes_globals() {
        t.change_shared_state(|f| f.globals = true);
    }
    add_cell_changes(t, local, site, bc, facts);
    add_handed_changes(t, local, site, bc, facts);

    // c. Mutation & state effects.
    if site.recv_is_self && callee.owner_class_qualname.is_some() {
        // A `self` method or property reading an attribute reads it for more than its object;
        // one whose result is discarded is decided with the others (`recompute`).
        if !t.returns_self_attrs.is_empty() && !site.result_discarded {
            t.returns_self_attrs
                .retain(|a| !facts.reads_self_attrs.iter().any(|r| r.attr == *a));
        }
        // An `__init__` holding a parameter's object stops holding it where a `self` method or
        // property it calls may replace an attribute the `__init__` itself stores, or reads one
        // and keeps something: it writes an attribute of `self` or its result is used
        // (`self._refresh()` storing `dict(self._d)`, `self._snapshot = self._copy()`). So does
        // one handing `self` to code that changes it or that heki does not follow, which may
        // read anything first. One that only reads (`self._validate()`) or stores attributes the
        // `__init__` does not (`self._setup()`) leaves the object held.
        if t.holds_params != 0 {
            let stored = |a: &str| local.mutates_self_attrs.iter().any(|w| w.attr == a);
            let direct = |a: &str| facts.mutates_self_attrs.iter().any(|w| w.attr == a);
            let through_self = (facts.mutated_param_paths.get(&0).into_iter().flatten())
                .map(|path| path.split(['.', '[']).next().unwrap_or_default());
            let handed = facts.escapes_params & 1 != 0
                || through_self.clone().any(|a| a.is_empty() || !direct(a));
            let replaces = (facts.mutates_self_attrs.iter()).any(|w| stored(&w.attr))
                || through_self.into_iter().any(stored);
            let reads = facts.reads_self_attrs.iter().any(|r| stored(&r.attr));
            let keeps = !facts.mutates_self_attrs.is_empty() || !site.result_discarded;
            if handed || replaces || (reads && keeps) {
                t.holds_params = 0;
            }
        }
        let caught = local
            .caught_self_calls
            .as_deref()
            .is_some_and(|calls| calls.contains(&bc.callee));
        t.add_self_reads(facts, caught);
        t.mutates_self_attrs
            .extend(facts.mutates_self_attrs.iter().cloned());
        t.invalidates_cached
            .extend(caller_entry_names(&facts.invalidates_cached, bc));
    }
    let changes = iterations::call_changes(site, bc, callee, facts);
    if !changes.is_empty() {
        iterations::merge_changes(
            &mut t.iteration_facts_mut().changes_self_containers,
            changes,
        );
    }
    // A callee parameter bound to a caller parameter itself changes that parameter's container.
    let param_changes: Vec<(u8, iterations::ContainerChange)> = facts
        .iteration_facts()
        .changes_param_containers
        .iter()
        .filter_map(|(&i, &change)| match origin(usize::from(i))?.param {
            Some((p, None)) => Some((p, change)),
            _ => None,
        })
        .collect();
    if !param_changes.is_empty() {
        iterations::merge_changes(
            &mut t.iteration_facts_mut().changes_param_containers,
            param_changes,
        );
    }
    // A slot of a callee parameter bound to a caller parameter is that parameter's slot.
    for (&i, slots) in &facts.inplace_param_slots {
        if let Some(ArgOrigin {
            param: Some((p, None)),
            ..
        }) = origin(usize::from(i))
        {
            t.inplace_param_slots
                .entry(*p)
                .or_default()
                .extend(slots.iter().cloned());
        }
    }
    // A change the callee makes only through subclasses' implementations arrives where the call
    // can run them ([`arrival_of`]).
    let conditional = facts.provided.is_some() || site.provider(bc).is_some();
    for (&i, paths) in &facts.mutated_param_paths {
        let Some(o) = origin(usize::from(i)) else {
            continue;
        };
        if !conditional {
            add_param_changes(t, o, i, paths, callee, facts);
            continue;
        }
        for (needs, paths) in param_change_arrivals(facts, callee, i, paths, site, bc) {
            if needs.is_empty() {
                add_param_changes(t, o, i, &paths, callee, facts);
            } else {
                add_provided_param_changes(t, o, i, &paths, callee, facts, &needs);
            }
        }
    }
    // Whatever ways the changes arrive by, and whether or not the callee records a path of
    // them ([`EffectSummary::indexed_element_params`]).
    let indexed = facts.indexed_element_params;
    let changed = (0..64u8).filter(|i| indexed >> i & 1 == 1);
    for i in changed.chain(facts.mutated_param_paths.keys().copied()) {
        if let Some(o) = origin(usize::from(i)) {
            let indexed = !facts.changes_only_iterated_elements(i);
            let elements = (facts.changed_param_attrs.get(&i))
                .is_some_and(|attrs| attrs.contains(crate::ELEMENTS_PATH));
            t.indexed_element_params |= indexed_at_call(o, indexed, elements);
        }
    }
    t.escapes_params |= caller_params(facts.escapes_params, bc);
    // Returning the callee's reallocation of its argument reallocates the caller's parameter.
    if site.returned.is_some() {
        t.reallocates_params |= caller_params(facts.reallocates_params, bc);
    }
    // A generator passed to a callee that iterates it runs there.
    t.iterates_params |= caller_params(facts.iterates_params, bc);

    // d. The locks the callee takes on the caller's thread or task, in the caller's names,
    //    behind the tests of state on every path to the call too; and the names it may bind.
    if let Some(callee) = facts.locks.as_deref() {
        for (lock, acq) in &callee.acquires {
            if let Some((lock, mut acq)) = crate::locks::through_call(
                site,
                &tested,
                lock,
                acq,
                lead,
                rewrite,
                &local.mutated_param_paths,
                &index.param_capacities,
            ) {
                if let Some(tests) = &site.state_tests {
                    crate::locks::add_owner_tests(&mut acq, &lock, tests);
                }
                crate::locks::add_acquisition(&mut t.lock_facts_mut().acquires, lock, acq);
            }
        }
        let rebinds: Vec<_> = (callee.rebinds.iter())
            .filter_map(|name| name.through(bc))
            .collect();
        if !rebinds.is_empty() {
            t.lock_facts_mut().rebinds.extend(rebinds);
        }
        let given: Vec<_> = (callee.gives_back.iter())
            .filter_map(|name| name.through(bc))
            .collect();
        if !given.is_empty() {
            let facts = t.lock_facts_mut();
            for name in &given {
                if let Some(acq) = facts.acquires.get_mut(name) {
                    acq.on_every_return = false;
                }
            }
            facts.gives_back.extend(given);
        }
    }

    // e. The objects the callee uses one operation at a time, in the caller's names.
    for (obj, u) in facts.exclusive_uses() {
        if let Some((obj, u)) = crate::one_at_a_time::through_call(site, bc, obj, u, lead, rewrite)
        {
            crate::one_at_a_time::add_use(t.exclusive_uses_mut(), obj, u);
        }
    }
}

/// Add to `t` the changes a callee makes of its parameter `i` at `paths`, bound to the argument
/// `o`: the changes of the caller's parameters, slots, and `self` attributes it is.
fn add_param_changes(
    t: &mut EffectSummary,
    o: &ArgOrigin,
    i: u8,
    paths: &BTreeSet<String>,
    callee: &EffectSummary,
    facts: &EffectSummary,
) {
    // A callee changing its argument in place changes the slot `p.a` / `p["k"]` it is.
    if paths.contains("")
        && let Some((p, slot)) = &o.rare().param_slot
    {
        t.inplace_param_slots
            .entry(*p)
            .or_default()
            .insert(slot.clone());
    }
    let memos = facts.memo_param_paths.as_deref().and_then(|m| m.get(&i));
    let memo = |path: &String| memos.is_some_and(|m| m.contains(path));
    match &o.param {
        Some((p, None)) => {
            for path in paths {
                t.note_keyed_param_change(*p, path.clone(), memo(path), facts.store_keys(i));
            }
            if let Some(attrs) = facts.changed_param_attrs.get(&i) {
                t.changed_param_attrs
                    .entry(*p)
                    .or_default()
                    .extend(attrs.iter().cloned());
            }
        }
        // The callee's parameter is the caller's `p.attr`: any change of it changes the
        // object that attribute holds, which fills a memo when the callee only fills one or
        // when the attribute itself is named as a memo (`self._cache.set(k, v)`).
        Some((p, Some(attr))) => {
            let into_memo = matches!(&o.rare().param_slot, Some((q, Slot::Attr(a)))
                if q == p && a == attr && cache_flow::is_memo_name(a));
            t.note_param_change(*p, attr.clone(), into_memo || paths.iter().all(memo));
            t.changed_param_attrs
                .entry(*p)
                .or_default()
                .insert(attr.clone());
        }
        None => {}
    }
    t.entry_change_params |= entry_changes_at_call(o, i, paths, callee, facts);
    // The callee's parameter is an object the caller's parameter holds as an item or an
    // element, or one below it: any change of it is a change below that parameter.
    for (p, path) in &o.rare().param_elements {
        t.note_param_change(*p, path.clone(), paths.iter().all(memo));
        t.changed_param_attrs
            .entry(*p)
            .or_default()
            .insert(path.clone());
    }
    // A shallow copy of the caller's parameter shares exactly the objects below its top
    // level with it.
    let below = facts.changed_param_attrs.get(&i);
    if let (Some((p, copied)), Some(attrs)) = (copy_shares(o, below.is_some()), below) {
        for attr in attrs {
            let path = copied.clone().unwrap_or_else(|| attr.clone());
            t.note_param_change(*p, path.clone(), memo(attr));
            t.changed_param_attrs.entry(*p).or_default().insert(path);
        }
    }
    if let Some(attr) = &o.rare().self_attr {
        t.mutates_self_attrs.insert(AttrKeyPath {
            attr: attr.clone(),
            const_key: None,
        });
    }
}

/// The caller's parameters (bit `p`) a change the callee makes below its parameter bound to the
/// argument `o` is an [`EffectSummary::indexed_element_params`] change of. Whatever the change,
/// those the argument is reached from as an item ([`ArgOrigin::indexed_params`]). With
/// `indexed` (the callee reached the object it changes other than by iterating its parameter),
/// also those an item of the argument is ([`ArgOrigin::indexed_item_params`]) and those the
/// argument may be (a captured one too). With `elements` alone (the callee changes the elements
/// it iterates), those an element of the argument is, unless the argument is a parameter or a
/// shallow copy of one: then the callee's loop is one over it.
fn indexed_at_call(o: &ArgOrigin, indexed: bool, elements: bool) -> u64 {
    let bit = |p: &u8| 1u64.checked_shl(u32::from(*p)).unwrap_or(0);
    let own = match (&o.param, &o.rare().param_copy) {
        (Some((p, None)), _) | (_, Some((p, None))) => bit(p) | o.may_params,
        _ => o.may_params,
    };
    let items = match (indexed, elements) {
        (true, _) => o.indexed_item_params | own,
        (false, true) if own == 0 => o.indexed_item_params,
        (false, _) => 0,
    };
    o.indexed_params | items
}

/// [`add_param_changes`] of changes that arrive only under each set of `needs`: the merged
/// facts take them, and the ways of `needs` the changes of the caller's parameters they are,
/// unless the caller makes those whatever its parameters are.
fn add_provided_param_changes(
    t: &mut EffectSummary,
    o: &ArgOrigin,
    i: u8,
    paths: &BTreeSet<String>,
    callee: &EffectSummary,
    facts: &EffectSummary,
    needs: &[Vec<Need>],
) {
    let mut brought = EffectSummary::default();
    add_param_changes(&mut brought, o, i, paths, callee, facts);
    let had: Vec<(u8, String, bool)> = (brought.mutated_param_paths.into_iter())
        .flat_map(|(p, paths)| paths.into_iter().map(move |path| (p, path)))
        .map(|(p, path)| {
            let had = (t.mutated_param_paths.get(&p)).is_some_and(|kept| kept.contains(&path));
            (p, path, had)
        })
        .collect();
    // Taken whatever the parameters are, the changes would clear the ways that bring them.
    let ways = t.provided.take();
    add_param_changes(t, o, i, paths, callee, facts);
    t.provided = ways;
    for (p, path, had) in had {
        t.add_provided_fact(WayFact::ParamPath(p, &path), had, needs, |w| {
            w.mutated_param_paths
                .entry(p)
                .or_default()
                .insert(path.clone());
        });
    }
}

/// The paths at which the callee whose call-time facts are `facts` changes its parameter `i`
/// (`paths`), grouped by how they arrive at the caller through `bc` at `site` ([`arrival_of`]):
/// each group with the sets of needs it arrives under, none for a group that arrives whatever
/// the caller's parameters are. Paths that do not arrive are left out.
fn param_change_arrivals(
    facts: &EffectSummary,
    callee: &EffectSummary,
    i: u8,
    paths: &BTreeSet<String>,
    site: &CallSite,
    bc: &BoundCallee,
) -> BTreeMap<Vec<Vec<Need>>, BTreeSet<String>> {
    let mut groups: BTreeMap<Vec<Vec<Need>>, BTreeSet<String>> = BTreeMap::new();
    for path in paths {
        let arrival = plain_arrival(facts, callee, WayFact::ParamPath(i, path), site, bc);
        if !matches!(arrival, Arrival::Never) {
            groups
                .entry(arrival.needs())
                .or_default()
                .insert(path.clone());
        }
    }
    groups
}

/// The typed writes a call hands its caller: an `IndirectHelper` site for each typed field or
/// instance the callee changes without seeing its type, the callee's write facts, and (from a
/// private callee, or for what iterating the callee's result runs) its write sites. `here`
/// resolves the construction of the writes of facts that run during the call (`None`: they
/// construct nothing).
#[allow(clippy::too_many_arguments)]
fn transfer_typed_writes(
    index: &ProjectIndex,
    t: &mut EffectSummary,
    caller: &FuncKey,
    (site, path): (&CallSite, &Path),
    bc: &BoundCallee,
    callee: &EffectSummary,
    facts: &EffectSummary,
    lead: &[Arc<CallHop>],
    rewrite: bool,
    here: Option<&Resolver<'_>>,
    contexts: u64,
) {
    for w in indirect_writes(index, site, bc, callee, facts, lead) {
        // A new object the caller hands over and the helper does not keep is under
        // construction: its attributes and its items, which the argument itself holds.
        let construction = match (w.through, here) {
            (Through::Instance | Through::Items, Some(r))
                if !may_keep_at_call(facts, w.param, site, bc) =>
            {
                r.through_arg(Some(w.origin), true)
            }
            _ => Construction::No,
        };
        let via_chain = w.via_chain(lead);
        let written = TypedFieldWriteSite {
            class_qualname: w.class.to_owned(),
            attr: w.attr.to_owned(),
            kind: w.kind,
            place: Place::new(path, site.span),
            obj_params: w.obj_params,
            fresh: w.origin.fresh,
            key: None,
            construction,
            // The caller's own write gains no function of a chain.
            contexts: if via_chain.is_empty() { 0 } else { contexts },
            via_chain,
            through_protocol: false,
            key_from: EntryKey::Written,
            passed: false,
        };
        // A helper storing the items of constant keys writes those entries, as a store of the
        // caller's own under each key does.
        match w.keys {
            Some(keys) => {
                for key in keys {
                    let key = key.clone();
                    insert_site(
                        t,
                        caller,
                        TypedFieldWriteSite {
                            key,
                            ..written.clone()
                        },
                    );
                }
            }
            None => insert_site(t, caller, written),
        }
    }
    // A callee's site, as the caller keeps it.
    let copy = |w: &TypedFieldWriteSite| TypedFieldWriteSite {
        via_chain: extend_chain(lead, &w.via_chain, rewrite),
        obj_params: bound_params(w.obj_params, bc),
        // A write to the callee's own new object stays construction; one to its parameter is
        // construction when the call hands it a new object.
        construction: match (&w.construction, here) {
            (Construction::Yes, Some(_)) => Construction::Yes,
            (Construction::Param { param, own, cond }, Some(r)) => {
                r.through_param((site, bc), *param, *own, cond, false)
            }
            _ => Construction::No,
        },
        contexts: w.contexts | contexts,
        ..w.clone()
    };
    // An item write keyed by a parameter of the callee writes the entry the call passes: the
    // caller keeps it with that key, whether the callee hands its sites to its callers or not.
    for w in &facts.typed_field_write_sites {
        if let EntryKey::Param(p) = w.key_from {
            let (key, key_from) = bc.passed_key(p);
            let site = TypedFieldWriteSite {
                key,
                key_from,
                passed: true,
                ..copy(w)
            };
            insert_site(t, caller, site);
        }
    }
    // Typed writes: every callee's facts reach the caller, on the caller's objects. A private
    // callee hands its write sites to its callers too, a public one reports its own; what
    // iterating a plain function's result runs (`rewrite`) runs nowhere in the function, so its
    // sites go to whoever iterates.
    for w in &facts.typed_field_writes {
        let (obj_params, fresh) = w.in_caller(caller, t, bc);
        if fresh == w.fresh && obj_params == w.obj_params {
            if !t.typed_field_writes.contains(w) {
                t.typed_field_writes.insert(w.clone());
            }
        } else {
            t.typed_field_writes.insert(TypedFieldWrite {
                fresh,
                obj_params,
                ..w.clone()
            });
        }
    }
    if !rewrite && !crate::delegates_to_callers(&bc.callee.qualname) {
        return;
    }
    for w in &facts.typed_field_write_sites {
        // A copy passed a key the callee's parameter holds is passed one again above; the
        // callee's own write keyed so writes the container, in the caller's terms.
        let key_from = match w.key_from {
            EntryKey::Param(_) if w.passed => continue,
            EntryKey::Param(_) => EntryKey::Written,
            from => from,
        };
        insert_site(
            t,
            caller,
            TypedFieldWriteSite {
                key_from,
                ..copy(w)
            },
        );
    }
}

/// What an arrival of an effect does to the chain `EffectSummary::exec_chains` keeps for it:
/// that chain runs whatever the caller's parameters are when any chain does, so an argument of
/// any class sees a path it runs.
enum KeptChain {
    /// The first chain that runs whatever the parameters are replaces one through a subclass's
    /// implementation.
    Replaced,
    /// The better of the two ([`EffectSummary::add_way`]).
    Shorter,
    /// A chain through a subclass's implementation leaves one that runs whatever the parameters
    /// are.
    Kept,
}

/// How a fact of a callee reaches the caller at one call ([`arrival_of`]).
#[derive(Clone, PartialEq)]
pub(crate) enum Arrival<T> {
    /// It does not: only implementations of classes the arguments cannot be reach it.
    Never,
    /// Whatever the caller's parameters are, by this of the callee (its chain to an execution
    /// effect).
    Always(T),
    /// Only when parameters of the caller are instances of classes: each way's parameters and
    /// classes ([`crate::ProvidedWay::needs`]), with what the callee brings it by.
    Provided(Vec<(Vec<Need>, T)>),
}

impl<'f> Arrival<&'f [Arc<CallHop>]> {
    /// The callee's shortest chain to the effect, `None` when it does not arrive.
    pub(crate) fn tail(&self) -> Option<&'f [Arc<CallHop>]> {
        match self {
            Self::Never => None,
            Self::Always(tail) => Some(tail),
            Self::Provided(ways) => ways.iter().map(|(_, c)| *c).min_by_key(|c| c.len()),
        }
    }
}

impl<T> Arrival<T> {
    /// The sets of needs it arrives under, empty when it arrives whatever the caller's
    /// parameters are.
    fn needs(&self) -> Vec<Vec<Need>> {
        match self {
            Self::Provided(ways) => ways.iter().map(|(needs, _)| needs.clone()).collect(),
            Self::Never | Self::Always(_) => Vec::new(),
        }
    }
}

/// How the execution effect `e` that `facts` (of `callee`, or of iterating its result) reach
/// arrives at the caller through `bc` at `site` ([`arrival_of`]).
pub(crate) fn arrival<'f>(
    facts: &'f EffectSummary,
    callee: &EffectSummary,
    e: ExecEffectKind,
    site: &CallSite,
    bc: &BoundCallee,
) -> Arrival<&'f [Arc<CallHop>]> {
    let unconditional =
        (!facts.only_provided(WayFact::Exec(e))).then(|| witness::chosen(facts, e, site, bc));
    let ways = facts
        .provided_effect(e)
        .map(|(needs, chain)| (needs, chain.as_slice()));
    arrival_of(
        unconditional,
        ways,
        |a, b| a.len() < b.len(),
        callee,
        site,
        bc,
    )
}

/// How `fact`, which `facts` (of `callee`, or of iterating its result) hold, arrives at the
/// caller through `bc` at `site`, for a fact that keeps nothing per way ([`arrival_of`]).
fn plain_arrival(
    facts: &EffectSummary,
    callee: &EffectSummary,
    fact: WayFact<'_>,
    site: &CallSite,
    bc: &BoundCallee,
) -> Arrival<()> {
    let unconditional = (!facts.only_provided(fact)).then_some(());
    let ways = (facts.provided_ways().iter())
        .filter(|w| w.holds(fact))
        .map(|w| (w.needs.as_slice(), ()));
    arrival_of(unconditional, ways, |(), ()| false, callee, site, bc)
}

/// The parts of `facts` (of `callee`, or of iterating its result) that hold a call cycle and
/// arrive at the caller through `bc` at `site` (`EFF114`), each with what it holds and the needs
/// it arrives under ([`part_needs_at`]): the part `facts` hold whatever the callee's parameters
/// are (`None`), then each way by its index in [`EffectSummary::provided_ways`].
pub fn call_cycle_parts(
    facts: &EffectSummary,
    callee: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
) -> Vec<(Option<usize>, CallCycle, Vec<Need>)> {
    let Some(cycle) = facts.call_cycle else {
        return Vec::new();
    };
    let on = cycle == CallCycle::On;
    let own_on = on && !facts.on_call_cycle_only_provided();
    let own = (own_on || !facts.only_provided(WayFact::CallCycle))
        .then_some((None, own_on, None))
        .into_iter();
    let ways = (facts.provided_ways().iter().enumerate())
        .filter(|(_, w)| w.call_cycle || w.on_call_cycle)
        .map(|(i, w)| (Some(i), w.on_call_cycle, Some(w.needs.as_slice())));
    own.chain(ways)
        .filter_map(|(part, on, needs)| {
            let level = if on {
                CallCycle::On
            } else {
                CallCycle::Reaches
            };
            Some((part, level, part_needs_at(needs, callee, site, bc)?))
        })
        .collect()
}

/// The needs, in the caller's terms, under which a part of a callee's facts arrives through `bc`
/// at `site`, as a way of the caller records it ([`arrival_of`]): `None` when the call cannot
/// take it, empty when it arrives whatever the caller's parameters are. `needs` is the way's,
/// `None` for the part the callee has whatever its parameters are.
fn part_needs_at(
    needs: Option<&[Need]>,
    callee: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
) -> Option<Vec<Need>> {
    let mut out = match needs {
        Some(needs) => needs_at_call(needs, bound_receiver(site, callee), bc, &site.guards)?,
        None => Vec::new(),
    };
    out.extend(site.provider(bc));
    out.sort();
    out.dedup();
    Some(out)
}

/// The class of the receiver `site` binds to the callee's `self`, when it binds one.
fn bound_receiver<'s>(site: &'s CallSite, callee: &EffectSummary) -> Option<&'s ClassLine> {
    site.receiver()
        .filter(|_| site.binds_recv && callee.binds_self())
}

/// Whether the change of the callee's parameter `p` at `path` that `facts` (of `callee`, or of
/// iterating its result) hold arrives at the caller through `bc` at `site`.
pub fn param_change_at(
    facts: &EffectSummary,
    callee: &EffectSummary,
    p: u8,
    path: &str,
    site: &CallSite,
    bc: &BoundCallee,
) -> bool {
    facts
        .mutated_param_paths
        .get(&p)
        .is_some_and(|paths| paths.contains(path))
        && !matches!(
            plain_arrival(facts, callee, WayFact::ParamPath(p, path), site, bc),
            Arrival::Never
        )
}

/// How a fact of a callee arrives at the caller through `bc` at `site`
/// ([`crate::EffectSummary::provided`]): the callee has it whatever its parameters are by
/// `unconditional`, or only through the `ways` holding it, each with what it brings the fact
/// by (`shorter` picks the better of two). A way runs when every implementation it needs may run
/// ([`needs_at_call`]). A callee that is itself a subclass's override of a call on a parameter
/// of the caller runs only when that parameter is an instance of the subclass, so each of its
/// ways needs that too.
pub(crate) fn arrival_of<'w, T: Copy>(
    unconditional: Option<T>,
    ways: impl IntoIterator<Item = (&'w [Need], T)>,
    shorter: impl Fn(&T, &T) -> bool,
    callee: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
) -> Arrival<T> {
    let own = site.provider(bc);
    // What runs whatever the callee's parameters are runs at the call when the callee runs.
    let runs_with_callee = |by| match &own {
        Some(need) => Arrival::Provided(vec![(vec![need.clone()], by)]),
        None => Arrival::Always(by),
    };
    if let Some(by) = unconditional {
        return runs_with_callee(by);
    }
    let receiver = bound_receiver(site, callee);
    let mut always: Option<T> = None;
    let mut forwarded = Vec::new();
    for (needs, by) in ways {
        let Some(mut needs) = needs_at_call(needs, receiver, bc, &site.guards) else {
            continue;
        };
        if needs.is_empty() {
            if always.is_none_or(|kept| shorter(&by, &kept)) {
                always = Some(by);
            }
            continue;
        }
        needs.extend(own.iter().cloned());
        needs.sort();
        needs.dedup();
        forwarded.push((needs, by));
    }
    match always {
        Some(by) => runs_with_callee(by),
        None if forwarded.is_empty() => Arrival::Never,
        None => Arrival::Provided(forwarded),
    }
}

/// The needs of a way of the callee needing `needs` at the call binding `bc`, in the caller's
/// terms: `None` when the call cannot take the way, empty when it takes it whatever the caller's
/// parameters are. An implementation a subclass `P` provides for the callee's parameter `k` runs
/// when the argument bound to `k` may be a `P`: not when it is an instance of exactly a class
/// without `P` on its MRO (a subclass inheriting `P`'s implementation has `P` on its MRO), nor,
/// for the receiver of a call binding it to `self` (of class `receiver`), when the receiver's
/// class and `P` derive not one from the other; when it is a parameter of the caller as itself,
/// the caller's callers decide. For a parameter typed with a union ([`Need::of_union`]), an
/// argument the caller types with a class unrelated to `P`, neither deriving from the other (a
/// method's `self`, an annotated parameter: [`crate::ArgBinding::param_class`], also as a test
/// on the path to the call narrows it, another value: [`crate::ArgOrigin::class`]), is an
/// instance of another class of the union, as a receiver of such a class is. A protocol types it
/// with no such class: a class implementing the protocol need not derive from it.
pub(crate) fn needs_at_call(
    needs: &[Need],
    receiver: Option<&ClassLine>,
    bc: &BoundCallee,
    known: &[InputGuard],
) -> Option<Vec<Need>> {
    let mut out: Vec<Need> = Vec::new();
    for need in needs {
        let arg = bc.params.get(usize::from(need.param));
        if let Some(field) = need.field.as_deref() {
            // What the argument's construction bound there decides; a parameter of the caller as
            // itself leaves it to the caller's callers. A field of a field is not followed: the
            // way runs.
            let held = arg.and_then(|a| a.rare().held.iter().find(|h| &*h.attr == field));
            if let Some(held) = held {
                if !held.classes.iter().any(|c| need.provider.related(c)) {
                    return None;
                }
            } else if let Some(&(param, None)) = arg.and_then(|a| a.param.as_ref()) {
                out.push(Need {
                    param,
                    field: Some(field.into()),
                    provider: Arc::clone(&need.provider),
                    of_union: need.of_union,
                });
            }
            continue;
        }
        if let Some(exact) = arg.filter(|a| a.exact).and_then(|a| a.class.as_deref()) {
            if !exact.derives_from(&need.provider) {
                return None;
            }
        } else if (need.param == 0 && receiver.is_some_and(|r| !need.provider.related(r)))
            || (arg.filter(|_| need.of_union))
                .and_then(|a| {
                    a.class
                        .as_deref()
                        .or(a.binding.as_ref()?.param_class.as_deref())
                })
                .is_some_and(|typed| !need.provider.related(typed) && !typed.has_protocol_base())
        {
            return None;
        } else if let Some((param, field)) = arg.and_then(|a| a.param.as_ref()) {
            let tested = field.is_none() && instance_tested(*param, known);
            out.push(Need {
                param: *param,
                field: field.as_deref().map(Box::from),
                provider: Arc::clone(&need.provider),
                of_union: need.of_union && !tested,
            });
        }
    }
    Some(out)
}

/// Whether a true `isinstance` test of the caller's parameter `param` itself holds whenever the
/// call runs (`known`: [`CallSite::guards`]). The caller's callers then pass a value of the
/// class its annotation names, which the test may find an instance of a class of the union
/// unrelated to it ([`crate::ArgBinding::param_class`]): a way such a parameter forwards needs the
/// argument to be no instance of exactly a class without the provider, not of the union.
fn instance_tested(param: u8, known: &[InputGuard]) -> bool {
    known.iter().any(|g| {
        g.holds
            && g.subject.param == param
            && g.subject.attr.is_none()
            && matches!(g.test, GuardTest::IsInstance(_))
    })
}

/// Record in `t` whether effect `e`, arriving as `arrival` (the caller `had` it already), runs
/// only when parameters of the caller are instances of some classes
/// (`EffectSummary::provided`): an arrival that runs whatever the parameters are clears those
/// ways. Past [`PROVIDED_LIMIT`] ways, or a way past [`PROVIDED_CHAIN_LIMIT`] calls, the effect
/// is taken to run whatever they are. Returns how the arrival's chain joins the kept one.
fn add_provided_effect(
    t: &mut EffectSummary,
    e: ExecEffectKind,
    had: bool,
    arrival: &Arrival<&[Arc<CallHop>]>,
    lead: &[Arc<CallHop>],
    rewrite: bool,
) -> KeptChain {
    let fact = WayFact::Exec(e);
    let only_provided = t.only_provided(fact);
    let ways = match arrival {
        Arrival::Provided(ways) if !(had && !only_provided) => ways,
        // Already reached whatever the parameters are.
        Arrival::Provided(_) => return KeptChain::Kept,
        Arrival::Never | Arrival::Always(_) => {
            t.clear_provided(fact);
            return if only_provided {
                KeptChain::Replaced
            } else {
                KeptChain::Shorter
            };
        }
    };
    for (needs, tail) in ways {
        let c = extend_chain(lead, tail, rewrite);
        let way = t.provided_way_mut(needs);
        match way.exec_effects.get_mut(&e) {
            Some(kept) if kept.len() <= c.len() => {}
            Some(kept) => *kept = c,
            None => {
                way.exec_effects.insert(e, c);
            }
        }
    }
    let (count, longest) =
        (t.provided_effect(e)).fold((0, 0), |(n, m), (_, chain)| (n + 1, m.max(chain.len())));
    if count > PROVIDED_LIMIT || longest > PROVIDED_CHAIN_LIMIT {
        t.clear_provided(fact);
    }
    KeptChain::Shorter
}

/// How a callee writes a typed field it does not know through an argument ([`IndirectWrite`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Through {
    /// `helper(obj.attr)` changing the value in place (`items.append(x)`).
    Field,
    /// `helper(obj)` writing attributes of a parameter the helper does not type.
    Instance,
    /// `helper(imports)` changing the items of the instance of a project class holding items it
    /// is handed, also one an attribute holds (`helper(obj.imports)`).
    Items,
}

/// A typed field write a call makes through one of its arguments, which the callee cannot tie
/// to a class itself.
pub(crate) struct IndirectWrite<'a> {
    /// The callee parameter the argument is bound to (below 64).
    pub param: u8,
    pub origin: &'a ArgOrigin,
    pub through: Through,
    pub class: &'a str,
    pub attr: &'a str,
    /// The caller parameters the written object may be, as itself (for [`Through::Field`] the
    /// object holding the attribute: `p` when the argument is `p.attr`).
    pub obj_params: u64,
    /// [`WriteKind::IndirectHelper`] (or [`WriteKind::IndirectItemMut`] when the callee changes
    /// only entries of the value), a write through the callee reached by the `lead` hops; or
    /// [`WriteKind::ContainerMut`] (or [`WriteKind::ItemMut`]) when the call is made on the
    /// field's value and the callee changes that receiver in place: the caller's own change at
    /// the call, with no hops, as a builtin container's changing method makes it.
    pub kind: WriteKind,
    /// What the callee's changes of the value itself store or remove
    /// ([`EffectSummary::param_store_keys`]): the write changes the entries of those keys
    /// (`None`: entries heki cannot tell).
    pub keys: Option<&'a BTreeSet<Option<String>>>,
}

impl IndirectWrite<'_> {
    /// The calls down to the write: `lead` for a write through the callee, none for the
    /// caller's own.
    pub fn via_chain(&self, lead: &[Arc<CallHop>]) -> SharedChain {
        if self.kind.through_helper() {
            lead.to_vec()
        } else {
            Vec::new()
        }
    }
}

/// Whether `facts` of `bc`'s callee, run at `site`, change in place the receiver the call is
/// made on: a call of an instance method on an existing object (no constructor, class method,
/// or static method, which bind no such receiver to their first parameter) whose `self` the
/// method changes itself (`mutated_param_paths` path `""`), in its body, through its helpers,
/// or through `super()`. The method's summary is the second source, beside the catalog of
/// builtin container methods, of what changes its receiver in place.
pub(crate) fn changes_receiver(
    index: &ProjectIndex,
    site: &CallSite,
    bc: &BoundCallee,
    facts: &EffectSummary,
) -> bool {
    facts
        .mutated_param_paths
        .get(&0)
        .is_some_and(|paths| paths.contains(""))
        && binds_existing_receiver(index, site, bc)
}

/// Whether `bc`'s callee, called at `site`, is an instance method bound to a receiver that
/// exists before the call: no constructor, class method, or static method, which bind no such
/// receiver to their first parameter.
fn binds_existing_receiver(index: &ProjectIndex, site: &CallSite, bc: &BoundCallee) -> bool {
    site.binds_recv
        && site.constructs.is_none()
        && index
            .function_decl(&bc.callee)
            .is_some_and(|d| d.is_method && !d.is_staticmethod && !d.is_classmethod)
}

/// The typed field writes `callee` (bound by `bc`, with the facts `facts` that run at `site`
/// with the `lead` hops) makes through the arguments, which the caller's argument binding ties
/// to a class: the one home of that decision for the ownership rules and `MUT208`. A write the
/// callee records itself, on the same object, is its own: it reports or hands over that one.
pub(crate) fn indirect_writes<'a>(
    index: &ProjectIndex,
    site: &CallSite,
    bc: &'a BoundCallee,
    callee: &EffectSummary,
    facts: &'a EffectSummary,
    lead: &[Arc<CallHop>],
) -> Vec<IndirectWrite<'a>> {
    let mut out = Vec::new();
    for (&param, paths) in &facts.mutated_param_paths {
        let Some(origin) = bc.params.get(usize::from(param)).filter(|_| param < 64) else {
            continue;
        };
        // A change of the value itself, and one of the entries it holds as part of it
        // (`box["k"].add(v)`, through an alias of the entry or the calls it is handed to;
        // `EffectSummary::entry_change_params`), each its own write: a helper may leave one to
        // an allowed callee and make the other itself. A helper writing the value's own
        // attributes writes those, as `obj.attr.x = v` does.
        for (class, attr, obj_params) in origin.fields() {
            let through = if attr == crate::ITEMS_ATTR {
                Through::Items
            } else {
                Through::Field
            };
            // The method's body runs at the call itself (no function iterating its generator
            // in between).
            let at_call = param == 0 && lead.len() == 1 && binds_existing_receiver(index, site, bc);
            let kinds = [
                (
                    paths.contains(""),
                    WriteKind::ContainerMut,
                    WriteKind::IndirectHelper,
                    facts.store_keys(param),
                ),
                (
                    facts.entry_change_params >> param & 1 != 0,
                    WriteKind::ItemMut,
                    WriteKind::IndirectItemMut,
                    None,
                ),
            ];
            for (changed, own, through_helper, keys) in kinds {
                if changed {
                    out.push(IndirectWrite {
                        param,
                        origin,
                        through,
                        class,
                        attr,
                        obj_params,
                        kind: if at_call { own } else { through_helper },
                        keys,
                    });
                }
            }
        }
        for class in callee.untyped_param_classes(param, origin) {
            out.extend(
                paths
                    .iter()
                    .filter(|p| !p.is_empty() && *p != crate::ELEMENTS_PATH)
                    .map(|attr| IndirectWrite {
                        param,
                        origin,
                        through: Through::Instance,
                        class,
                        attr,
                        obj_params: origin.may_params,
                        kind: WriteKind::IndirectHelper,
                        keys: None,
                    }),
            );
        }
    }
    out.retain(|w| !records_write(bc, facts, w));
    out
}

/// The caller parameters whose entries a callee changes as part of the container
/// ([`EffectSummary::entry_change_params`]) through its parameter `i`, bound to the argument
/// `o` and changed at `paths`: the caller's parameter, or a shallow copy of it, whose entries
/// the callee so changes; and the parameters an entry of which the argument is
/// ([`RareOrigin::param_entries`]), when the callee changes the argument in place, so changes an
/// entry of it, or writes an attribute of it that neither the callee nor the caller ties to a
/// project class. `callee` types the parameters; `facts` run at the call.
pub(crate) fn entry_changes_at_call(
    o: &ArgOrigin,
    i: u8,
    paths: &BTreeSet<String>,
    callee: &EffectSummary,
    facts: &EffectSummary,
) -> u64 {
    let bit = |p: u8| 1u64.checked_shl(u32::from(p)).unwrap_or(0);
    let changes_entries = facts.entry_change_params & bit(i) != 0;
    let mut mask = 0;
    if changes_entries {
        for (p, attr) in [&o.param, &o.rare().param_copy].into_iter().flatten() {
            if attr.is_none() {
                mask |= bit(*p);
            }
        }
    }
    if o.rare().param_entries != 0 {
        let untied_attr = callee.typed_params & bit(i) == 0
            && o.instance_classes().next().is_none()
            && paths
                .iter()
                .any(|path| !path.is_empty() && path != crate::ELEMENTS_PATH);
        if changes_entries || paths.contains("") || untied_attr {
            mask |= o.rare().param_entries;
        }
    }
    mask
}

/// Whether the callee records `w` among its own typed writes: one of the same field on an
/// object that may be the same caller parameter. Without a parameter to compare (the object is
/// none of the caller's parameters), any write of the field counts.
fn records_write(bc: &BoundCallee, facts: &EffectSummary, w: &IndirectWrite<'_>) -> bool {
    if w.obj_params == 0 {
        return facts
            .typed_field_writes
            .iter()
            .any(|own| own.class_qualname == w.class && own.attr == w.attr);
    }
    facts.typed_field_write_sites.iter().any(|own| {
        own.class_qualname == w.class
            && own.attr == w.attr
            && bound_params(own.obj_params, bc) & w.obj_params != 0
    })
}

/// The caller parameters the objects bound to the callee parameters in `mask` may be.
/// Keep in `s` the caller's parameters the call keeps: those bound to a parameter the callee
/// keeps, under the tests the call leaves to the caller ([`EffectSummary::retained_given`]), and
/// those it hands a generator or a coroutine created without running, which keeps every
/// argument; in either case where the call runs.
fn keep_bound(s: &mut EffectSummary, site: &CallSite, bc: &BoundCallee, callee: &EffectSummary) {
    let runs = runs_at_call(callee, site);
    let kept = if runs {
        callee.retains_params
    } else {
        u64::MAX
    };
    if (callee.retains_given.is_none() || !runs) && site.guards.is_empty() {
        s.keep_params(bound_params(kept, bc), &MayGiven::given(Vec::new()));
        return;
    }
    let at = CallTests::of_call(&bc.params, &site.guards);
    for (p, o) in (bc.params.iter().enumerate().take(64)).filter(|(p, _)| kept & (1u64 << p) != 0) {
        let given = match u8::try_from(p) {
            Ok(p) if runs => callee.retained_given(p),
            _ => MayGiven::given(Vec::new()),
        };
        s.keep_params(o.may_params, &given_at_call(&given, &at));
    }
}

/// Whether the callee whose facts are `facts` may keep, at the call `site`, the object bound to
/// its parameter `p`.
fn may_keep_at_call(facts: &EffectSummary, p: u8, site: &CallSite, bc: &BoundCallee) -> bool {
    let given = facts.retained_given(p);
    !given.never() && !given_at_call(&given, &CallTests::of_call(&bc.params, &site.guards)).never()
}

pub(crate) fn bound_params(mask: u64, bc: &BoundCallee) -> u64 {
    if mask == 0 {
        return 0;
    }
    bc.params
        .iter()
        .take(64)
        .enumerate()
        .filter(|(k, _)| mask & (1u64 << k) != 0)
        .fold(0, |acc, (_, o)| acc | o.may_params)
}

/// Whether the facts `d` a call delivers of `callee` can construct the objects the call hands
/// over: only facts that run during the call, in the caller's body, can.
fn constructs_at_call(d: &Delivery<'_>, callee: &EffectSummary, site: &CallSite) -> bool {
    d.from == Facts::Body && d.into == Facts::Body && runs_at_call(callee, site)
}

/// [`ProjectIndex::construction_at_call`] from the final summaries.
pub(crate) fn construction_at_call(
    index: &ProjectIndex,
    (site, bc, d): (&CallSite, &BoundCallee, &Delivery<'_>),
    param: u8,
    own: bool,
    prior: &NewCond,
) -> Construction {
    let runs_here = (index.summary(&bc.callee)).is_some_and(|c| constructs_at_call(d, c, site));
    if !runs_here {
        return Construction::No;
    }
    let resolver = Resolver {
        index,
        in_scc: &|_| false,
    };
    resolver.through_param((site, bc), param, own, prior, true)
}

/// Whether a call runs the callee's body: calling a generator function only creates the
/// generator, calling one `contextmanager` decorates only creates a context manager, and
/// calling an `async def` without awaiting or driving it only creates a coroutine. Its body
/// runs later: where the generator is iterated, where the caller enters the manager (counted at
/// the call, [`CallSite::enters_result`]), or on the event loop, where the coroutine's own
/// boundary reports it.
pub(crate) fn runs_at_call(callee: &EffectSummary, site: &CallSite) -> bool {
    !callee.is_generator
        && (!callee.makes_context_manager || site.enters_result)
        && (!callee.is_async || site.is_awaited || site.drives_coroutine_manually)
}

/// [`ProjectIndex::changes_in_body`] with the summaries `summary_of` gives.
pub(crate) fn changes_in_body<'i>(
    summary_of: impl Fn(&FuncKey) -> Option<&'i EffectSummary>,
    site: &CallSite,
    callee: &'i EffectSummary,
) -> Option<&'i EffectSummary> {
    if site.passes_copies() {
        return None;
    }
    let d = delivery(summary_of, site, callee)?;
    callee.facts(d.from).filter(|_| d.into == Facts::Body)
}

/// [`ProjectIndex::delivery`] with the summaries `summary_of` gives (the current finals during
/// propagation).
pub(crate) fn delivery<'s, 'i>(
    summary_of: impl Fn(&FuncKey) -> Option<&'i EffectSummary>,
    site: &'s CallSite,
    callee: &EffectSummary,
) -> Option<Delivery<'s>> {
    let result = |into| {
        Some(Delivery {
            from: Facts::Result,
            into,
            via: None,
        })
    };
    match &site.role {
        SiteRole::Call => runs_at_call(callee, site).then_some(Delivery {
            from: Facts::Body,
            into: Facts::Body,
            via: None,
        }),
        SiteRole::Iterate => result(Facts::Body),
        SiteRole::Return => result(Facts::Result),
        SiteRole::Through {
            via,
            iterated,
            returned,
        } => {
            callee.facts(Facts::Result)?;
            // The first candidate that iterates the parameter: its body runs at its call, or
            // iterating its result runs what iterates the parameter.
            let (p, _) = via.iter().find(|(p, k)| {
                let facts = summary_of(p).and_then(|ps| {
                    if *iterated {
                        ps.facts(Facts::Result)
                    } else {
                        runs_at_call(ps, site).then_some(ps)
                    }
                });
                facts.is_some_and(|f| *k < 64 && f.iterates_params & (1u64 << k) != 0)
            })?;
            Some(Delivery {
                from: Facts::Result,
                into: if *returned {
                    Facts::Result
                } else {
                    Facts::Body
                },
                via: Some(p),
            })
        }
    }
}

/// The hop from the site's caller to `callee`, at the site.
pub(crate) fn site_hop(site: &CallSite, path: &Path, callee: String) -> CallHop {
    CallHop {
        caller: site.caller.clone(),
        callee,
        span: site.span,
        path: path.to_path_buf(),
    }
}

/// The hops a delivery adds in front of the callee's chains: the site's caller calls the
/// callee, or (`via`) calls the project function that iterates the callee's result inside its
/// own body. [`CallHop::relocated_after`] tells the second hop of the latter.
pub(crate) fn lead_hops(
    site: &CallSite,
    path: &Path,
    callee: &FuncKey,
    via: Option<&FuncKey>,
) -> SharedChain {
    match via {
        None => vec![Arc::new(site_hop(site, path, callee.fqn()))],
        Some(p) => vec![
            Arc::new(site_hop(site, path, p.fqn())),
            Arc::new(CallHop {
                caller: p.clone(),
                callee: callee.fqn(),
                span: site.span,
                path: path.to_path_buf(),
            }),
        ],
    }
}

/// Whether the callee's chains start with a hop of its own to replace: a plain function's
/// `iterated` facts begin where it returned the generator, but the generator runs where its
/// result is iterated, called from there and not from the function that returned it.
pub(crate) fn rewrites(callee: &EffectSummary, from: Facts) -> bool {
    from == Facts::Result && !callee.is_generator
}

/// `lead` followed by `chain`. With `rewrite`, the last lead hop reaches the callee of the
/// chain's first hop directly, which it replaces.
pub(crate) fn extend_chain(
    lead: &[Arc<CallHop>],
    chain: &[Arc<CallHop>],
    rewrite: bool,
) -> SharedChain {
    let mut out = Vec::with_capacity(lead.len() + chain.len());
    out.extend_from_slice(lead);
    match chain.split_first() {
        Some((first, rest)) if rewrite => {
            if let Some(last) = out.last_mut()
                && last.callee != first.callee
            {
                Arc::make_mut(last).callee.clone_from(&first.callee);
            }
            out.extend_from_slice(rest);
        }
        _ => out.extend_from_slice(chain),
    }
    out
}

fn bits(mask: u64) -> impl Iterator<Item = usize> {
    (0..64).filter(move |k| mask & (1u64 << k) != 0)
}

/// The caller's parameters passed as themselves for the callee parameters in `mask` (the
/// callee's offloaded or escaping parameters become the caller's).
fn caller_params(mask: u64, bc: &BoundCallee) -> u64 {
    let mut out = 0;
    for k in bits(mask) {
        if let Some(ArgOrigin {
            param: Some((p, None)),
            ..
        }) = bc.params.get(k)
        {
            out |= 1u64 << p;
        }
    }
    out
}

/// Function holding the original write of `site` (`None` = the summary owner itself).
fn site_origin(site: &TypedFieldWriteSite) -> Option<&str> {
    site.via_chain.last().map(|h| h.callee.as_str())
}

/// Insert a typed write site, keeping one (shortest) chain per original write and written
/// object (`obj_params`).
fn insert_site(s: &mut EffectSummary, owner: &FuncKey, site: TypedFieldWriteSite) {
    let origin = site_origin(&site);
    if origin.is_some_and(|o| is_fqn_of(o, owner)) {
        // The owner's own write coming back around a cycle.
        return;
    }
    // Sites order by `(class, attr, kind, place, via_chain, ...)`: the ones sharing
    // the first four fields form one range, starting at the empty chain.
    let first = TypedFieldWriteSite {
        class_qualname: site.class_qualname.clone(),
        attr: site.attr.clone(),
        kind: site.kind,
        place: site.place.clone(),
        via_chain: Vec::new(),
        obj_params: 0,
        fresh: false,
        key: None,
        construction: Construction::No,
        contexts: 0,
        through_protocol: false,
        key_from: EntryKey::Written,
        passed: false,
    };
    let existing = s
        .typed_field_write_sites
        .range(first..)
        .take_while(|t| {
            t.class_qualname == site.class_qualname
                && t.attr == site.attr
                && t.kind == site.kind
                && t.place == site.place
        })
        .find(|t| {
            t.obj_params == site.obj_params
                && t.key == site.key
                && t.key_from == site.key_from
                && t.passed == site.passed
                && t.contexts == site.contexts
                && site_origin(t) == origin
        })
        .cloned();
    let mut site = site;
    if let Some(existing) = existing {
        // One chain stands for every chain of the write: it constructs its object only when
        // each of them does.
        let construction = if existing.construction == site.construction {
            site.construction.clone()
        } else {
            Construction::No
        };
        if existing.via_chain.len() <= site.via_chain.len() {
            if existing.construction != construction {
                s.typed_field_write_sites.remove(&existing);
                s.typed_field_write_sites.insert(TypedFieldWriteSite {
                    construction,
                    ..existing
                });
            }
            return;
        }
        s.typed_field_write_sites.remove(&existing);
        site.construction = construction;
    }
    s.typed_field_write_sites.insert(site);
}

/// `name == owner.fqn()`, without building the fqn.
fn is_fqn_of(name: &str, owner: &FuncKey) -> bool {
    name.strip_prefix(owner.module.as_str())
        .and_then(|rest| rest.strip_prefix('.'))
        == Some(owner.qualname.as_str())
}

/// A private function name (`_name`, not a dunder) by its qualname's last component.
pub(crate) fn is_private_name(qualname: &str) -> bool {
    let name = qualname.rsplit('.').next().unwrap_or(qualname);
    name.starts_with('_') && !(name.starts_with("__") && name.ends_with("__"))
}

/// Whether a decorator of `decorators` is a route (`@app.get(...)`), on any branch of a
/// conditional one: a framework may call the function.
fn has_route_decorator(decorators: &[String]) -> bool {
    decorators.iter().any(|d| {
        heki_ast::Branches::Any.hold(d, |name, _, _| {
            (name.rsplit_once('.')).is_some_and(|(_, last)| ROUTE_DECORATORS.contains(&last))
        })
    })
}

/// Section 2.7 `sync_driven_only`: a private `async def` without route decorators whose every
/// project caller is a sync function driving the coroutine by hand. Returns changed functions.
/// [`recompute_sync_driven`] for `candidates` only: the functions whose incoming call sites,
/// `async`-ness, or decorators may have changed (an edited file's functions and the callees of
/// its old and new call sites).
pub(crate) fn recompute_sync_driven_for(
    index: &mut ProjectIndex,
    candidates: &FxHashSet<FuncKey>,
) -> Vec<FuncKey> {
    // The files defining a caller of a candidate, each read once: a function called from
    // thousands of functions of one module would otherwise have that module's sites read once
    // per caller.
    let files: FxHashSet<&PathBuf> = (candidates.iter())
        .filter_map(|func| index.reverse_call_graph.get(func))
        .flatten()
        .filter_map(|caller| index.func_files.get(caller))
        .collect();
    // Per candidate a call reaches: whether every such call is one a sync function makes
    // driving the coroutine by hand. The calls a caller makes are those of the file defining it.
    let mut incoming: FxHashMap<&FuncKey, bool> = FxHashMap::default();
    for path in files {
        // Only calls drive a coroutine: the other sites of a call's result are no calls.
        let calls = (index.files.get(path).into_iter())
            .flat_map(|file| &file.call_sites)
            .filter(|site| site.role == SiteRole::Call)
            .filter(|site| index.func_files.get(&site.caller) == Some(path));
        for site in calls {
            let caller_async = index.summary(&site.caller).is_some_and(|c| c.is_async);
            let ok = !caller_async && !site.is_awaited && site.drives_coroutine_manually;
            let called = site.project_callees().iter().map(|bc| &bc.callee);
            for callee in called.filter(|callee| candidates.contains(*callee)) {
                *incoming.entry(callee).or_insert(true) &= ok;
            }
        }
    }
    let mut wanted: Vec<(FuncKey, bool)> = Vec::new();
    for func in candidates {
        let Some(s) = index.summary(func) else {
            continue;
        };
        let want = s.is_async
            && is_private_name(&func.qualname)
            && !has_route_decorator(&s.decorators)
            && incoming.get(func).copied().unwrap_or(false);
        wanted.push((func.clone(), want));
    }
    let mut changed = Vec::new();
    for (func, want) in wanted {
        if let Some(path) = index.func_files.get(&func).cloned()
            && let Some(s) = index
                .files
                .get_mut(&path)
                .and_then(|f| f.functions.get_mut(&func))
            && s.sync_driven_only != want
        {
            Arc::make_mut(s).sync_driven_only = want;
            changed.push(func);
        }
    }
    changed.sort();
    changed
}

pub(crate) fn recompute_sync_driven(index: &mut ProjectIndex) -> Vec<FuncKey> {
    let mut incoming: FxHashMap<FuncKey, bool> = FxHashMap::default();
    for file in index.files.values() {
        for site in file.call_sites.iter().filter(|s| s.role == SiteRole::Call) {
            let caller_async = index.summary(&site.caller).is_some_and(|s| s.is_async);
            let ok = !caller_async && !site.is_awaited && site.drives_coroutine_manually;
            for bc in site.project_callees() {
                let all = incoming.entry(bc.callee.clone()).or_insert(true);
                *all &= ok;
            }
        }
    }
    let mut changed = Vec::new();
    for file in index.files.values_mut() {
        for (func, s) in &mut file.functions {
            let want = s.is_async
                && is_private_name(&func.qualname)
                && !has_route_decorator(&s.decorators)
                && incoming.get(func).copied().unwrap_or(false);
            if s.sync_driven_only != want {
                Arc::make_mut(s).sync_driven_only = want;
                changed.push(func.clone());
            }
        }
    }
    changed.sort();
    changed
}
