//! The reports the contracts' `exempt-decorators` hid, for `heki check --report-suppressed`, and
//! the exempting decorators that hid none (`lint.report-unused-suppressions`). A report is hidden
//! when the contracts make it with every `exempt-decorators` emptied and not with them: the
//! difference of two runs over the same files, so it holds whatever path the exemption took (an
//! exempt function, a helper only exempt functions run, an exempt callee of an effect boundary,
//! an exempt writer the summaries propagate).

use crate::contracts::contract_table_of_rule;
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::exempt_marks::ExemptMark;
use heki_effect::{FuncKey, ProjectIndex};
use heki_env::HekiConfig;
use heki_ir::walk::{self, Answer, Budget, Visit};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A decorator an `exempt-decorators` entry lists, where it is written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DecoratorAt {
    pub path: PathBuf,
    pub span: Span,
    /// The object the decorator is bound to (`pytest.mark.allow_fail`).
    pub decorator: String,
}

/// What the `exempt-decorators` of a run hid.
#[derive(Debug, Default)]
pub struct Exempted {
    /// Each report a decorator hid, with the decorator it is put down to: the nearest one the
    /// report's function carries, or one a function carries whose exemption reaches it.
    pub hidden: Vec<(Diagnostic, DecoratorAt)>,
    /// The exempting decorators that hid no report, by file and position; empty when the walks
    /// past their budget cannot tell.
    pub unused: Vec<DecoratorAt>,
}

/// The function a report is in, as the index keys it.
fn function_of(index: &ProjectIndex, d: &Diagnostic) -> Option<FuncKey> {
    let module = &index.files.get(d.path.as_path())?.module_name;
    let qualname = if d.qualname.is_empty() {
        "<module>"
    } else {
        &d.qualname
    };
    Some(FuncKey {
        module: module.clone(),
        qualname: qualname.to_owned(),
    })
}

/// `key` and the functions whose bodies define it, nearest first.
fn with_enclosing(key: &FuncKey) -> impl Iterator<Item = FuncKey> + '_ {
    let nested = key.qualname.rmatch_indices(".<locals>.").map(|(at, _)| at);
    std::iter::once(key.clone()).chain(nested.map(|at| FuncKey {
        module: key.module.clone(),
        qualname: key.qualname[..at].to_owned(),
    }))
}

/// Whether an exemption reaches the reports of `code` from below: an effect boundary reports at
/// its scope function the effects of the callees it reaches, so an exempt callee hides a
/// report of a function above it; every other contract reports in the exempt function or in a
/// helper it runs.
fn exempt_from_below(code: &str) -> bool {
    code == "EFF201"
}

/// The reports of `bare` (the contract reports of a run with every `exempt-decorators` emptied)
/// that `real` (the same run with them) does not have, each put down to an exempting decorator
/// of `index` (the real run's), and, with `unused`, the exempting decorators that hid none.
pub(crate) fn exempted<'i>(
    config: &HekiConfig,
    index: &'i ProjectIndex,
    real: &[Diagnostic],
    bare: Vec<Diagnostic>,
    unused: bool,
) -> Exempted {
    let key = |d: &Diagnostic| {
        let (code, path) = (d.rule_code.clone(), d.path.clone());
        (
            code,
            path,
            d.line,
            d.column,
            d.target.clone(),
            d.qualname.clone(),
        )
    };
    let mut left: FxHashMap<_, usize> = FxHashMap::default();
    for d in real {
        *left.entry(key(d)).or_default() += 1;
    }
    let hidden: Vec<Diagnostic> = (bare.into_iter())
        .filter(|d| contract_table_of_rule(&d.rule_code).is_some())
        .filter(|d| match left.get_mut(&key(d)) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .collect();
    let entries: Vec<_> = heki_env::exempt_decorators(config)
        .map(|(_, _, e)| e)
        .collect();
    let exempts = |m: &ExemptMark| {
        (entries.iter()).any(|e| e.name == m.decorator && (m.states_reason || !e.requires_reason()))
    };
    // The exempting decorators each function carries, nearest first.
    let mut carried: FxHashMap<&FuncKey, Vec<DecoratorAt>> = FxHashMap::default();
    for file in index.files.values() {
        for (func, marks) in file.exempt_marks() {
            let at = (marks.iter().filter(|m| exempts(m))).map(|m| DecoratorAt {
                path: file.path.clone(),
                span: m.span,
                decorator: m.decorator.clone(),
            });
            let at: Vec<DecoratorAt> = at.collect();
            if !at.is_empty() {
                carried.insert(func, at);
            }
        }
    }
    let graph = Graph {
        index,
        callees: callees(index),
    };
    let units = index.reverse_call_graph.len() + graph.callees.len();
    let budget = Budget::of_graph("exempt_decorators", units);
    let first: Option<DecoratorAt> = (carried.values().flatten()).min().cloned();
    // The nearest exempting decorator above each function (it runs inside the function carrying
    // it) and below it (an effect boundary's scope function reaches the one carrying it).
    let above = nearest_carrier(&graph, &carried, true, &budget);
    let below = nearest_carrier(&graph, &carried, false, &budget);
    let mut out = Exempted::default();
    for d in &hidden {
        let func = function_of(index, d);
        let own = (func.iter().flat_map(with_enclosing))
            .find_map(|k| carried.get(&k).and_then(|at| at.first().cloned()));
        let nearest = if exempt_from_below(&d.rule_code) {
            &below
        } else {
            &above
        };
        let reached = || nearest.get(func.as_ref()?).cloned();
        let at = own.or_else(reached).or_else(|| first.clone());
        if let Some(at) = at {
            out.hidden.push((d.clone(), at));
        }
    }
    if unused {
        out.unused = unused_decorators(&graph, &hidden, &carried, &budget);
    }
    out
}

/// The nearest function carrying an exempting decorator (`carried`) to each function, by its
/// first decorator: one walk from all of them at once, down to the functions they run
/// (`downward`) or up to those running them. Past the budget the walk's functions keep what it
/// found, and the others have none.
fn nearest_carrier<'i>(
    graph: &Graph<'i>,
    carried: &FxHashMap<&'i FuncKey, Vec<DecoratorAt>>,
    downward: bool,
    budget: &Budget,
) -> FxHashMap<&'i FuncKey, DecoratorAt> {
    let mut starts: Vec<&'i FuncKey> = carried.keys().copied().collect();
    starts.sort();
    let nearest = std::cell::RefCell::new(
        (starts.iter())
            .map(|k| (*k, carried[k][0].clone()))
            .collect::<FxHashMap<_, _>>(),
    );
    // A function is first listed by the nearest function visited before it.
    let next = |k: &'i FuncKey, out: &mut Vec<&'i FuncKey>| {
        graph.next(downward, k, out);
        let mut nearest = nearest.borrow_mut();
        let Some(at) = nearest.get(k).cloned() else {
            return;
        };
        for w in out.iter() {
            nearest.entry(w).or_insert_with(|| at.clone());
        }
    };
    let _ = walk::reach_breadth_first(budget, starts, next, |_| Visit::<()>::Expand);
    nearest.into_inner()
}

/// The exempting decorators (`carried`, by the functions carrying them) no function of
/// `hidden` relates to: a decorator can hide a report only in a function carrying it, in a scope
/// nested in one, or in a function one runs (for an effect boundary, a function running one).
/// One walk from the reports' functions finds every function they relate to; past the budget
/// nothing is unused.
fn unused_decorators<'i>(
    graph: &Graph<'i>,
    hidden: &[Diagnostic],
    carried: &FxHashMap<&'i FuncKey, Vec<DecoratorAt>>,
    budget: &Budget,
) -> Vec<DecoratorAt> {
    let index = graph.index;
    let mut related: FxHashSet<FuncKey> = FxHashSet::default();
    for below in [false, true] {
        let starts: Vec<&FuncKey> = (hidden.iter())
            .filter(|d| exempt_from_below(&d.rule_code) == below)
            .filter_map(|d| function_of(index, d))
            .filter_map(|f| {
                related.extend(with_enclosing(&f));
                graph.node(&f)
            })
            .collect();
        let next = |k, out: &mut Vec<_>| graph.next(below, k, out);
        let reached = walk::reach(budget, starts, next, |k: &FuncKey| {
            related.extend(with_enclosing(k));
            Visit::<()>::Expand
        });
        if reached == Answer::Open {
            return Vec::new();
        }
    }
    let mut all: BTreeMap<&DecoratorAt, bool> = BTreeMap::new();
    for (func, at) in carried {
        let used = related.contains(*func);
        for a in at {
            *all.entry(a).or_default() |= used;
        }
    }
    (all.into_iter())
        .filter(|(_, used)| !used)
        .map(|(a, _)| a.clone())
        .collect()
}

/// The project call graph both ways.
struct Graph<'i> {
    index: &'i ProjectIndex,
    callees: FxHashMap<&'i FuncKey, Vec<&'i FuncKey>>,
}

impl<'i> Graph<'i> {
    /// `func` as a node of the call graph: a function with project callers or callees.
    fn node(&self, func: &FuncKey) -> Option<&'i FuncKey> {
        let up = self
            .index
            .reverse_call_graph
            .get_key_value(func)
            .map(|(k, _)| k);
        up.or_else(|| self.callees.get_key_value(func).map(|(k, _)| *k))
    }

    /// The functions one call from `k`: its callees (`below`) or its callers.
    fn next(&self, below: bool, k: &'i FuncKey, out: &mut Vec<&'i FuncKey>) {
        if below {
            out.extend(self.callees.get(k).into_iter().flatten().copied());
        } else {
            out.extend(self.index.reverse_call_graph.get(k).into_iter().flatten());
        }
    }
}

/// The project callees of each function, from the reverse call graph.
fn callees(index: &ProjectIndex) -> FxHashMap<&FuncKey, Vec<&FuncKey>> {
    let mut out: FxHashMap<&FuncKey, Vec<&FuncKey>> = FxHashMap::default();
    for (callee, callers) in &index.reverse_call_graph {
        for caller in callers {
            out.entry(caller).or_default().push(callee);
        }
    }
    for list in out.values_mut() {
        list.sort();
    }
    out
}
