//! Prototype of `heki inspect --states`: a join over the index of the attributes and module
//! globals that functions change after construction and test in branch conditions. Not a
//! stable interface: it exists to measure the design on a corpus.

use crate::project::{Indexed, rel_posix};
use heki_effect::state_facts::{StateFacts, StateSubject, StoredValue};
use heki_effect::{
    Construction, EffectSummary, FuncKey, ProjectDecls, delegates_to_callers, initializes_own_self,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Serialize, Default)]
pub struct Timing {
    pub index_ms: u128,
    pub total_ms: u128,
}

#[derive(Serialize)]
pub struct StatesReport {
    pub version: &'static str,
    pub query: String,
    pub complete: bool,
    pub files: usize,
    pub timing: Timing,
    pub join_ms: u128,
    pub counters: Counters,
    pub owners: Vec<OwnerReport>,
}

#[derive(Serialize, Default)]
pub struct Counters {
    /// Variables with any write (attributes of a class family, module globals).
    pub written: usize,
    /// Why the others are left out, by reason.
    pub left_out: BTreeMap<&'static str, usize>,
    pub state_variables: usize,
    pub state_attributes: usize,
    pub state_globals: usize,
    pub lazy_with_reset: usize,
    /// `numeric_cursor`, `discrete_flag`, `other` among the state variables.
    pub state_kinds: BTreeMap<&'static str, usize>,
    /// The same among the members of the `tested` clusters, and of the `tested_or_written`
    /// clusters.
    pub cluster_member_kinds_tested: BTreeMap<&'static str, usize>,
    pub cluster_member_kinds_tested_or_written: BTreeMap<&'static str, usize>,
    /// State variables with a transition write a single-file direct pass misses.
    pub cross_function_states: usize,
    pub clusters_tested: usize,
    pub clusters_tested_or_written: usize,
    /// `tested_or_written` clusters that no `tested` cluster equals.
    pub clusters_only_through_written: usize,
    pub clusters_tested_cross_function: usize,
    pub clusters_tested_or_written_cross_function: usize,
    /// Clusters with fewer than two members left once the writes a single-file direct pass
    /// misses are dropped.
    pub clusters_tested_need_cross_function: usize,
    pub clusters_tested_or_written_need_cross_function: usize,
    pub singles_tested: usize,
    pub singles_tested_or_written: usize,
    pub owners_with_cluster_tested: usize,
    pub owners_with_cluster_tested_or_written: usize,
    pub edges_tested_together: usize,
    pub edges_written_together_body: usize,
    pub edges_written_together_private_helper: usize,
    /// Branches past the test cap (their co-tests unknown), over the analyzed functions.
    pub open_blocks: u64,
    /// Rebinding writes whose stored value and lazy flag were not found in the local facts.
    pub writes_unmatched: usize,
}

#[derive(Serialize)]
pub struct OwnerReport {
    pub owner: Owner,
    pub clusters_tested: Vec<Cluster>,
    pub clusters_tested_or_written: Vec<Cluster>,
    pub singles_tested: Vec<String>,
    pub singles_tested_or_written: Vec<String>,
    pub states: Vec<StateReport>,
    pub left_out: Vec<LeftOut>,
}

#[derive(Serialize, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Owner {
    /// `class` (a class family, named by its root project class) or `module`.
    pub kind: &'static str,
    pub name: String,
}

#[derive(Serialize)]
pub struct Cluster {
    pub id: String,
    pub states: Vec<String>,
    pub tested_together: Vec<Evidence>,
    pub written_together: Vec<Evidence>,
    pub cross_function: bool,
    pub needs_cross_function: bool,
    /// For `tested_or_written`: no `tested` cluster equals this one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub only_through_written: bool,
}

#[derive(Serialize, Clone)]
pub struct Evidence {
    pub states: [String; 2],
    pub function: String,
    pub path: String,
    pub line: u32,
    /// `written_together`: `body` (both written in the function's own body) or
    /// `private_helper` (one through a private helper the function calls).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<&'static str>,
}

#[derive(Serialize)]
pub struct StateReport {
    pub name: String,
    pub kind: &'static str,
    pub state_kind: &'static str,
    pub writers: Vec<Writer>,
    pub construction_writers: Vec<String>,
    pub tests: Vec<Place>,
    pub writes_in_tests: usize,
    pub lazy_with_reset: bool,
    pub cross_function: bool,
}

#[derive(Serialize, Clone)]
pub struct Writer {
    pub function: String,
    pub how: &'static str,
    pub path: String,
    pub line: u32,
    pub value: &'static str,
    /// The private helpers the write goes through, outermost first.
    pub chain: Vec<String>,
    /// The writer is not a method of the owner's family (another function or module).
    pub outside_owner: bool,
}

#[derive(Serialize, Clone)]
pub struct Place {
    pub function: String,
    pub path: String,
    pub line: u32,
}

#[derive(Serialize)]
pub struct LeftOut {
    pub name: String,
    pub why: &'static str,
}

/// One rebinding write after construction of a variable.
struct Transition {
    function: FuncKey,
    how: &'static str,
    path: String,
    line: u32,
    value: StoredValue,
    lazy: bool,
    chain: Vec<String>,
    /// The object, as parameters of `function` (attributes; 0 for globals).
    obj: u64,
    outside_owner: bool,
}

#[derive(Default)]
struct Var {
    any_write: bool,
    non_construction: bool,
    non_construction_outside_tests: bool,
    in_place: usize,
    transitions: Vec<Transition>,
    construction_writers: BTreeSet<String>,
    writes_in_tests: usize,
    tests: Vec<Place>,
    lazy_tests: usize,
}

type Key = (Owner, String);

/// Files and lines of the index.
struct Lines<'i> {
    indexed: &'i Indexed,
    by_path: FxHashMap<&'i Path, (&'i str, heki_ast::LineIndex)>,
}

impl<'i> Lines<'i> {
    fn new(indexed: &'i Indexed) -> Self {
        let by_path = (indexed.project.files.iter())
            .map(|f| {
                let lines = heki_ast::LineIndex::from_source(&f.source);
                (f.path.as_path(), (f.rel.as_str(), lines))
            })
            .collect();
        Self { indexed, by_path }
    }

    fn rel(&self, path: &Path) -> String {
        self.by_path.get(path).map_or_else(
            || rel_posix(path, &self.indexed.project.env.root),
            |(rel, _)| (*rel).to_owned(),
        )
    }

    fn line(&self, path: &Path, offset: u32) -> u32 {
        self.by_path.get(path).map_or(0, |(_, l)| l.line(offset))
    }
}

/// The report of `query` (`*`, a dotted name, or a prefix ending in `.*`); `None` when it
/// names no module or class of the project.
pub fn states_report(indexed: &Indexed, query: &str) -> Option<StatesReport> {
    let started = std::time::Instant::now();
    let index = &indexed.index;
    let decls: ProjectDecls = index.project_decls();
    let lines = Lines::new(indexed);
    let matches = |name: &str| -> bool {
        if query == "*" {
            return true;
        }
        if let Some(prefix) = query.strip_suffix(".*") {
            return name == prefix || name.starts_with(&format!("{prefix}."));
        }
        name == query || name.starts_with(&format!("{query}."))
    };
    if !index
        .files
        .values()
        .any(|f| matches(&f.module_name) || query.starts_with(&format!("{}.", f.module_name)))
    {
        return None;
    }
    let mut family_root: FxHashMap<String, String> = FxHashMap::default();
    let mut root_of = |class: &str| -> String {
        family_root
            .entry(class.to_owned())
            .or_insert_with(|| {
                decls
                    .ancestors_of(class)
                    .last()
                    .cloned()
                    .unwrap_or_else(|| decls.canonical(class))
            })
            .clone()
    };
    let owner_of = |subject: &StateSubject, root_of: &mut dyn FnMut(&str) -> String| match subject {
        StateSubject::Attr { class, attr, .. } => (
            Owner {
                kind: "class",
                name: root_of(class),
            },
            attr.clone(),
        ),
        StateSubject::Global(fqn) => {
            let (module, name) = fqn.rsplit_once('.').unwrap_or(("", fqn));
            (
                Owner {
                    kind: "module",
                    name: module.to_owned(),
                },
                name.to_owned(),
            )
        }
    };

    // The local facts by function, and every summary.
    let mut local: FxHashMap<&FuncKey, (&Path, &StateFacts)> = FxHashMap::default();
    let mut functions: Vec<(&FuncKey, &EffectSummary, &Path)> = Vec::new();
    let mut open_blocks = 0u64;
    for file in index.files.values() {
        for (key, facts) in file.state_facts() {
            open_blocks += u64::from(facts.open_blocks);
            local.insert(key, (file.path.as_path(), facts));
        }
        for (key, s) in &file.functions {
            functions.push((key, s, file.path.as_path()));
        }
    }
    functions.sort_by(|a, b| a.0.cmp(b.0));
    let by_fqn: FxHashMap<String, &FuncKey> =
        functions.iter().map(|(k, ..)| (k.fqn(), *k)).collect();
    let is_test = |key: &FuncKey, path: &Path| {
        heki_effect::code_kind::is_test_code(&key.qualname, &lines.rel(path))
    };
    // The written values and lazy flags of every function's own writes, by span.
    let own_write = |performer: &FuncKey, span: heki_ast::Span, attr: &str| {
        let (_, facts) = local.get(performer)?;
        facts.writes.iter().find(|w| {
            w.span == span && matches!(&w.subject, StateSubject::Attr { attr: a, .. } if a == attr)
        })
    };
    let delegates = |key: &FuncKey| {
        delegates_to_callers(&key.qualname)
            && index
                .reverse_call_graph
                .get(key)
                .is_some_and(|c| !c.is_empty())
    };
    let in_family = |key: &FuncKey, owner: &Owner, root_of: &mut dyn FnMut(&str) -> String| {
        let Some((class, _)) = key
            .fqn()
            .rsplit_once('.')
            .map(|(c, m)| (c.to_owned(), m.to_owned()))
        else {
            return false;
        };
        decls.is_project_class(&class) && root_of(&class) == owner.name
    };

    let mut vars: BTreeMap<Key, Var> = BTreeMap::new();
    let mut unmatched = 0usize;
    // Attributes: the typed write sites, the function's own and its private helpers'.
    for &(key, s, path) in &functions {
        if delegates(key) {
            continue;
        }
        let test_code = is_test(key, path);
        for site in &s.typed_field_write_sites {
            if site.passed {
                continue;
            }
            let subject = StateSubject::Attr {
                class: site.class_qualname.clone(),
                attr: site.attr.clone(),
                obj: 0,
            };
            let (owner, name) = owner_of(&subject, &mut root_of);
            let construction = site.construction == Construction::Yes
                || site.fresh
                || initializes_own_self(key, s, site.obj_params);
            let outside_owner = !in_family(key, &owner, &mut root_of);
            let var = vars.entry((owner, name)).or_default();
            var.any_write = true;
            if construction {
                var.construction_writers.insert(key.fqn());
                continue;
            }
            var.non_construction = true;
            if test_code {
                var.writes_in_tests += 1;
                continue;
            }
            var.non_construction_outside_tests = true;
            if !site.kind.rebinds() {
                var.in_place += 1;
                continue;
            }
            let performer = match site.via_chain.last() {
                Some(hop) => by_fqn.get(&hop.callee).copied(),
                None => Some(key),
            };
            let own = performer.and_then(|p| own_write(p, site.span, &site.attr));
            if own.is_none() {
                unmatched += 1;
            }
            let file = performer.and_then(|p| index.file_of(p)).unwrap_or(path);
            var.transitions.push(Transition {
                function: key.clone(),
                how: site.kind.as_str(),
                path: lines.rel(file),
                line: lines.line(file, site.span.start),
                value: own.map_or(StoredValue::Other, |w| w.value),
                lazy: own.is_some_and(|w| w.lazy),
                chain: site.via_chain.iter().map(|h| h.callee.clone()).collect(),
                obj: site.obj_params,
                outside_owner: outside_owner || !site.via_chain.is_empty(),
            });
        }
    }
    // Globals: the functions' own rebinding writes.
    for (&key, &(path, facts)) in &local {
        if delegates(key) {
            continue;
        }
        let test_code = is_test(key, path);
        for w in &facts.writes {
            if !matches!(w.subject, StateSubject::Global(_)) {
                continue;
            }
            let (owner, name) = owner_of(&w.subject, &mut root_of);
            if decls.is_project_class(&owner.name) {
                continue;
            }
            let outside_owner = key.module != owner.name;
            let var = vars.entry((owner, name)).or_default();
            var.any_write = true;
            var.non_construction = true;
            if test_code {
                var.writes_in_tests += 1;
                continue;
            }
            var.non_construction_outside_tests = true;
            var.transitions.push(Transition {
                function: key.clone(),
                how: "global",
                path: lines.rel(path),
                line: lines.line(path, w.span.start),
                value: w.value,
                lazy: w.lazy,
                chain: Vec::new(),
                obj: 0,
                outside_owner,
            });
        }
    }
    // Tests, and the co-tests of each function.
    let mut tested_pairs: BTreeMap<Owner, Vec<(String, String, Place)>> = BTreeMap::new();
    let mut local_sorted: Vec<_> = local.iter().collect();
    local_sorted.sort_by(|a, b| a.0.cmp(b.0));
    for &(&key, &(path, facts)) in &local_sorted {
        if is_test(key, path) {
            continue;
        }
        let rel = lines.rel(path);
        let mut owners = Vec::with_capacity(facts.tests.len());
        for t in &facts.tests {
            let (owner, name) = owner_of(&t.subject, &mut root_of);
            let place = Place {
                function: key.fqn(),
                path: rel.clone(),
                line: lines.line(path, t.span.start),
            };
            if let Some(var) = vars.get_mut(&(owner.clone(), name.clone())) {
                if t.lazy {
                    var.lazy_tests += 1;
                } else {
                    var.tests.push(place);
                }
            }
            let obj = match &t.subject {
                StateSubject::Attr { obj, .. } => Some(*obj),
                StateSubject::Global(_) => None,
            };
            owners.push((owner, name, obj));
        }
        for set in &facts.together {
            let last = set.iter().max().copied().unwrap_or(0);
            let line = facts
                .tests
                .get(usize::from(last))
                .map_or(0, |t| lines.line(path, t.span.start));
            for (i, &a) in set.iter().enumerate() {
                for &b in &set[i + 1..] {
                    let (oa, na, xa) = &owners[usize::from(a)];
                    let (ob, nb, xb) = &owners[usize::from(b)];
                    if oa != ob || xa != xb || na == nb {
                        continue;
                    }
                    let (x, y) = if na < nb { (na, nb) } else { (nb, na) };
                    tested_pairs.entry(oa.clone()).or_default().push((
                        x.clone(),
                        y.clone(),
                        Place {
                            function: key.fqn(),
                            path: rel.clone(),
                            line,
                        },
                    ));
                }
            }
        }
    }

    // Classify.
    let mut counters = Counters {
        open_blocks,
        writes_unmatched: unmatched,
        ..Counters::default()
    };
    let mut by_owner: BTreeMap<Owner, Vec<(String, &Var, &'static str)>> = BTreeMap::new();
    for ((owner, name), var) in &vars {
        if !var.any_write {
            continue;
        }
        counters.written += 1;
        let non_lazy = var.transitions.iter().any(|t| !t.lazy);
        let why = if !var.non_construction {
            Some("no_write_after_construction")
        } else if !var.non_construction_outside_tests {
            Some("written_only_in_tests")
        } else if var.transitions.is_empty() {
            Some("in_place_only")
        } else if !non_lazy {
            Some("lazy_init")
        } else if var.tests.is_empty() && var.lazy_tests == 0 {
            Some("not_tested")
        } else {
            None
        };
        match why {
            Some(why) => {
                *counters.left_out.entry(why).or_default() += 1;
                if matches(&owner.name) {
                    by_owner
                        .entry(owner.clone())
                        .or_default()
                        .push((name.clone(), var, why));
                }
            }
            None => {
                counters.state_variables += 1;
                if owner.kind == "class" {
                    counters.state_attributes += 1;
                } else {
                    counters.state_globals += 1;
                }
                *counters.state_kinds.entry(state_kind(var)).or_default() += 1;
                counters.lazy_with_reset += usize::from(var.transitions.iter().any(|t| t.lazy));
                counters.cross_function_states += usize::from(cross_function(var));
                if matches(&owner.name) {
                    by_owner
                        .entry(owner.clone())
                        .or_default()
                        .push((name.clone(), var, ""));
                }
            }
        }
    }

    let mut owners = Vec::new();
    for (owner, entries) in by_owner {
        let states: BTreeMap<&str, &Var> = (entries.iter())
            .filter(|(_, _, why)| why.is_empty())
            .map(|(n, v, _)| (n.as_str(), *v))
            .collect();
        let left_out: Vec<LeftOut> = (entries.iter())
            .filter(|(_, _, why)| !why.is_empty())
            .map(|(n, _, why)| LeftOut {
                name: n.clone(),
                why,
            })
            .collect();
        if states.is_empty() {
            if query != "*" {
                owners.push(OwnerReport {
                    owner,
                    clusters_tested: Vec::new(),
                    clusters_tested_or_written: Vec::new(),
                    singles_tested: Vec::new(),
                    singles_tested_or_written: Vec::new(),
                    states: Vec::new(),
                    left_out,
                });
            }
            continue;
        }
        // Tested together.
        let mut tested: BTreeMap<(String, String), Vec<Place>> = BTreeMap::new();
        for (a, b, place) in tested_pairs.remove(&owner).unwrap_or_default() {
            if states.contains_key(a.as_str()) && states.contains_key(b.as_str()) {
                tested.entry((a, b)).or_default().push(place);
            }
        }
        // Written together: one function's non-lazy transitions on one object.
        let mut written: BTreeMap<(String, String), Vec<(Place, &'static str)>> = BTreeMap::new();
        let mut per_fn: BTreeMap<(String, u64), Vec<(&str, &Transition)>> = BTreeMap::new();
        for (name, var) in &states {
            for t in var.transitions.iter().filter(|t| !t.lazy) {
                per_fn
                    .entry((t.function.fqn(), t.obj))
                    .or_default()
                    .push((name, t));
            }
        }
        for ((function, _), ws) in &per_fn {
            for (i, (a, ta)) in ws.iter().enumerate() {
                for (b, tb) in &ws[i + 1..] {
                    if a == b {
                        continue;
                    }
                    let (x, y) = if a < b { (a, b) } else { (b, a) };
                    let via = if ta.chain.is_empty() && tb.chain.is_empty() {
                        "body"
                    } else {
                        "private_helper"
                    };
                    let place = Place {
                        function: function.clone(),
                        path: ta.path.clone(),
                        line: ta.line,
                    };
                    let slot = written
                        .entry(((*x).to_owned(), (*y).to_owned()))
                        .or_default();
                    if !slot
                        .iter()
                        .any(|(p, v)| p.function == place.function && *v == via)
                    {
                        slot.push((place, via));
                    }
                }
            }
        }
        counters.edges_tested_together += tested.len();
        for ws in written.values() {
            if ws.iter().any(|(_, v)| *v == "body") {
                counters.edges_written_together_body += 1;
            } else {
                counters.edges_written_together_private_helper += 1;
            }
        }
        let names: Vec<&str> = states.keys().copied().collect();
        let components = |edges: &[(&str, &str)]| -> Vec<Vec<String>> {
            let mut parent: BTreeMap<&str, &str> = names.iter().map(|n| (*n, *n)).collect();
            fn find<'a>(p: &mut BTreeMap<&'a str, &'a str>, mut x: &'a str) -> &'a str {
                while p[x] != x {
                    let up = p[p[x]];
                    p.insert(x, up);
                    x = up;
                }
                x
            }
            for (a, b) in edges {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent.insert(ra.max(rb), ra.min(rb));
                }
            }
            let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for n in &names {
                let r = find(&mut parent, n);
                groups.entry(r).or_default().push((*n).to_owned());
            }
            groups.into_values().filter(|g| g.len() >= 2).collect()
        };
        let tested_edges: Vec<(&str, &str)> = tested
            .keys()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let mut all_edges = tested_edges.clone();
        all_edges.extend(written.keys().map(|(a, b)| (a.as_str(), b.as_str())));
        let groups_t = components(&tested_edges);
        let groups_tw = components(&all_edges);
        let cluster = |members: &Vec<String>, only_written: bool| -> Cluster {
            let in_it =
                |a: &str, b: &str| members.iter().any(|m| m == a) && members.iter().any(|m| m == b);
            let tested_together = (tested.iter())
                .filter(|((a, b), _)| in_it(a, b))
                .flat_map(|((a, b), places)| {
                    places.iter().take(3).map(|p| Evidence {
                        states: [a.clone(), b.clone()],
                        function: p.function.clone(),
                        path: p.path.clone(),
                        line: p.line,
                        via: None,
                    })
                })
                .collect();
            let written_together = (written.iter())
                .filter(|((a, b), _)| in_it(a, b))
                .flat_map(|((a, b), places)| {
                    places.iter().take(3).map(|(p, via)| Evidence {
                        states: [a.clone(), b.clone()],
                        function: p.function.clone(),
                        path: p.path.clone(),
                        line: p.line,
                        via: Some(*via),
                    })
                })
                .collect();
            let cross = members.iter().any(|m| cross_function(states[m.as_str()]));
            let direct = (members.iter())
                .filter(|m| {
                    (states[m.as_str()].transitions.iter()).any(|t| !t.lazy && !t.outside_owner)
                })
                .count();
            Cluster {
                id: format!("{}:{}", owner.name, members.join("+")),
                states: members.clone(),
                tested_together,
                written_together,
                cross_function: cross,
                needs_cross_function: direct < 2,
                only_through_written: only_written,
            }
        };
        let clusters_tested: Vec<Cluster> = groups_t.iter().map(|g| cluster(g, false)).collect();
        let clusters_tested_or_written: Vec<Cluster> = (groups_tw.iter())
            .map(|g| cluster(g, !groups_t.contains(g)))
            .collect();
        let singles = |groups: &[Vec<String>]| -> Vec<String> {
            (states.iter())
                .filter(|(n, _)| !groups.iter().flatten().any(|m| m == *n))
                .filter(|(_, v)| {
                    let writers: FxHashSet<String> =
                        v.transitions.iter().map(|t| t.function.fqn()).collect();
                    writers.len() >= 2
                })
                .map(|(n, _)| (*n).to_owned())
                .collect()
        };
        let singles_tested = singles(&groups_t);
        let singles_tested_or_written = singles(&groups_tw);
        for (list, members) in [
            (&mut counters.cluster_member_kinds_tested, &groups_t),
            (
                &mut counters.cluster_member_kinds_tested_or_written,
                &groups_tw,
            ),
        ] {
            for m in members.iter().flatten() {
                *list.entry(state_kind(states[m.as_str()])).or_default() += 1;
            }
        }
        counters.clusters_tested += clusters_tested.len();
        counters.clusters_tested_or_written += clusters_tested_or_written.len();
        counters.clusters_only_through_written += clusters_tested_or_written
            .iter()
            .filter(|c| c.only_through_written)
            .count();
        counters.clusters_tested_cross_function +=
            clusters_tested.iter().filter(|c| c.cross_function).count();
        counters.clusters_tested_or_written_cross_function += clusters_tested_or_written
            .iter()
            .filter(|c| c.cross_function)
            .count();
        counters.clusters_tested_need_cross_function += clusters_tested
            .iter()
            .filter(|c| c.needs_cross_function)
            .count();
        counters.clusters_tested_or_written_need_cross_function += (clusters_tested_or_written
            .iter())
        .filter(|c| c.needs_cross_function)
        .count();
        counters.singles_tested += singles_tested.len();
        counters.singles_tested_or_written += singles_tested_or_written.len();
        counters.owners_with_cluster_tested += usize::from(!clusters_tested.is_empty());
        counters.owners_with_cluster_tested_or_written +=
            usize::from(!clusters_tested_or_written.is_empty());
        let in_some_cluster: FxHashSet<&str> =
            groups_tw.iter().flatten().map(String::as_str).collect();
        let shown = |n: &str| query != "*" || in_some_cluster.contains(n);
        let state_reports = (states.iter())
            .filter(|(n, _)| shown(n) || singles_tested_or_written.iter().any(|s| s == *n))
            .map(|(n, v)| StateReport {
                name: (*n).to_owned(),
                kind: if owner.kind == "class" {
                    "attribute"
                } else {
                    "global"
                },
                state_kind: state_kind(v),
                writers: (v.transitions.iter())
                    .take(8)
                    .map(|t| Writer {
                        function: t.function.fqn(),
                        how: t.how,
                        path: t.path.clone(),
                        line: t.line,
                        value: match t.value {
                            StoredValue::Augmented => "augmented",
                            StoredValue::Constant => "constant",
                            StoredValue::Other => "other",
                        },
                        chain: t.chain.clone(),
                        outside_owner: t.outside_owner,
                    })
                    .collect(),
                construction_writers: v.construction_writers.iter().take(4).cloned().collect(),
                tests: v.tests.iter().take(8).cloned().collect(),
                writes_in_tests: v.writes_in_tests,
                lazy_with_reset: v.transitions.iter().any(|t| t.lazy),
                cross_function: cross_function(v),
            })
            .collect();
        if query == "*"
            && clusters_tested_or_written.is_empty()
            && singles_tested_or_written.is_empty()
        {
            continue;
        }
        owners.push(OwnerReport {
            owner,
            clusters_tested,
            clusters_tested_or_written,
            singles_tested,
            singles_tested_or_written,
            states: state_reports,
            left_out: if query == "*" { Vec::new() } else { left_out },
        });
    }
    Some(StatesReport {
        version: "inspect-states-prototype",
        query: query.to_owned(),
        complete: indexed.project.errors.is_empty(),
        files: index.files.len(),
        timing: Timing::default(),
        join_ms: started.elapsed().as_millis(),
        counters,
        owners,
    })
}

/// `numeric_cursor`: every non-lazy transition an augmented assignment with a number;
/// `discrete_flag`: every one a constant; `other`.
fn state_kind(var: &Var) -> &'static str {
    let values = || var.transitions.iter().filter(|t| !t.lazy).map(|t| t.value);
    if values().all(|v| v == StoredValue::Augmented) {
        "numeric_cursor"
    } else if values().all(|v| v == StoredValue::Constant) {
        "discrete_flag"
    } else {
        "other"
    }
}

/// A transition write a single-file direct pass misses: through a helper, or by a function
/// outside the owner.
fn cross_function(var: &Var) -> bool {
    var.transitions.iter().any(|t| !t.lazy && t.outside_owner)
}
