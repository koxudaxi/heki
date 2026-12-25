//! `IMP102` circular imports that fail: each `from M import name` that raises `ImportError`
//! when a module of its import cycle is the first of the cycle imported, reported once with the
//! modules whose import does that. The statements and their chains come from
//! `heki_effect::imports` ([`ImportGraph::circular_failures`]). A report is exact when its
//! failure does not rest on a module the project's files lack loading nothing (premise "Nothing
//! else loads the cycle"), heki's name of every module it involves is the one a run gives it
//! (in a distribution, package code, named as an installation names it: premise "Installed
//! names"; in an application, a module the project's own absolute imports name: premise
//! "Spelled names"), and no code of those modules, nor of a module it may import, loads
//! modules in ways the graph does not follow (premise "No dynamic loading").

use super::{chosen_cut, cut_help, hop_text};
use crate::premises::{self, OpenCause};
use crate::{CheckContext, ModuleUnit, RuleConfigError};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord};
use heki_effect::ProjectIndex;
use heki_effect::code_kind::is_test_module;
use heki_effect::imports::{CircularFailure, ImportGraph, ModuleRef, Timing};
use heki_effect::resolver::{Distribution, ProjectDecls};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::LazyCell;
use std::path::PathBuf;

/// The most entry modules a message names; past it, it counts the others.
const NAMED_ENTRIES: usize = 3;

/// The failing imports of the project `index` and `decls` describe.
fn failures(graph: &ImportGraph<'_>, decls: &ProjectDecls) -> Vec<CircularFailure> {
    graph.circular_failures(decls, &graph.budget("import_failures"))
}

/// What `IMP102` finds in the import graph of the whole project, whichever files are checked: the
/// checks of one state share it ([`super::ImportTables`]).
pub(super) struct Circular {
    /// Each failing import, with the file of its statement.
    failures: Vec<(CircularFailure, PathBuf)>,
    /// By import cycle group of the failures, the sites one search over the group finds on every
    /// cycle of it ([`ImportGraph::loading_group_cuts`]).
    cuts: FxHashMap<u32, FxHashSet<(u32, usize)>>,
    /// By module id, the cause that leaves heki's name of the module open ([`open_names`]).
    names: Vec<Option<&'static OpenCause>>,
    /// Whether code of the modules whose names are fixed may load modules dynamically.
    dynamic: bool,
}

impl Circular {
    fn of(cx: &CheckContext<'_>) -> Self {
        let graph = super::project_graph(cx);
        let failures = failures(&graph, cx.decls);
        if failures.is_empty() {
            return Self {
                failures: Vec::new(),
                cuts: FxHashMap::default(),
                names: Vec::new(),
                dynamic: false,
            };
        }
        let groups = graph.loading_groups();
        let mut cuts = FxHashMap::default();
        for failure in &failures {
            cuts.entry(failure.group).or_insert_with(|| {
                let budget = graph.budget("import_cuts");
                let found = graph.loading_group_cuts(&groups[failure.group as usize], &budget);
                found.open_means(Vec::new()).into_iter().collect()
            });
        }
        let names = open_names(cx, &graph);
        let fixed: Vec<bool> = names.iter().map(Option::is_none).collect();
        let dynamic = super::package_loads_dynamically(&graph, &fixed);
        let placed = |failure: CircularFailure| {
            let path = graph.path(failure.module).to_path_buf();
            (failure, path)
        };
        Self {
            failures: failures.into_iter().map(placed).collect(),
            cuts,
            names,
            dynamic,
        }
    }

    /// The premises `failure` leaves open: "Nothing else loads the cycle" when it rests on a
    /// module the project's files lack loading nothing; "Installed names" or "Spelled names"
    /// unless heki's name of every module it involves (its statement's, the one paused, its
    /// entries, and those of its chain) is fixed; "No dynamic loading" when code of the modules
    /// whose names are fixed may load modules dynamically.
    fn open(&self, failure: &CircularFailure) -> Vec<&'static OpenCause> {
        let involved: FxHashSet<u32> = [failure.module, failure.from]
            .into_iter()
            .chain(failure.entries.iter().copied())
            .chain(failure.chain.iter().flat_map(|hop| [hop.from, hop.to]))
            .collect();
        let mut open = Vec::new();
        if failure.rests_on_unseen {
            open.push(&premises::UNSEEN_MODULE);
        }
        for cause in [
            &premises::NOT_INSTALLED_NAMES,
            &premises::NOT_SPELLED,
            &premises::TEST_MODULE,
        ] {
            if (involved.iter()).any(|&m| self.names[m as usize] == Some(cause)) {
                open.push(cause);
            }
        }
        if self.dynamic {
            open.push(&premises::MAY_LOAD_DYNAMICALLY);
        }
        open
    }
}

/// By module id of `graph`, the cause that leaves heki's name of the module open, `None` when the
/// name is the one a run gives it. In a project whose packaging metadata says it is a
/// distribution, that is package code of a build heki reads ("Installed names"). In an
/// application, a module that is no test module and that the project's own absolute imports
/// name ("Spelled names").
fn open_names(cx: &CheckContext<'_>, graph: &ImportGraph<'_>) -> Vec<Option<&'static OpenCause>> {
    let layout = cx.layout.expect("the rules run with the project's layout");
    if layout.modules.distribution != Distribution::Undeclared {
        let unread = matches!(layout.modules.distribution, Distribution::Unread(_));
        return (super::package_modules(cx, graph).into_iter())
            .map(|packaged| (unread || !packaged).then_some(&premises::NOT_INSTALLED_NAMES))
            .collect();
    }
    let rel = |m: u32| cx.rel_path(graph.path(m));
    let spelled = graph.spelled_names(rel);
    (0..graph.module_count())
        .map(|m| {
            if is_test_module(&rel(m), &cx.config.test_files) {
                Some(&premises::TEST_MODULE)
            } else {
                (!spelled[m as usize]).then_some(&premises::NOT_SPELLED)
            }
        })
        .collect()
}

/// `IMP102`: each `from` import that fails when a module of its import cycle is imported first,
/// when its module is checked.
pub(crate) fn imp102(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled("IMP102") || cx.units.is_empty() {
        return Ok(());
    }
    let circular = (cx.shared_tables().imports.circular).get(cx.decls, || Circular::of(cx));
    let graph = LazyCell::new(|| super::project_graph(cx));
    for (failure, path) in &circular.failures {
        if let Some(unit) = cx.unit(path) {
            report(cx, (&graph, unit), circular, failure, out);
        }
    }
    Ok(())
}

/// The modules `entries` names, as a message lists them: `a`, `a` or `b`, `a`, `b`, or `c`, or
/// the first [`NAMED_ENTRIES`] and how many others.
fn entries_text(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.as_slice() {
        [one] => one.clone(),
        [a, b] => format!("{a} or {b}"),
        _ if quoted.len() <= NAMED_ENTRIES => {
            let (last, first) = quoted.split_last().expect("several");
            format!("{}, or {last}", first.join(", "))
        }
        _ => {
            let others = quoted.len() - NAMED_ENTRIES;
            let more = if others == 1 { "module" } else { "modules" };
            format!(
                "{}, or {others} other {more}",
                quoted[..NAMED_ENTRIES].join(", ")
            )
        }
    }
}

/// The report of `failure` at its import, with the hops of its first entry's load as related
/// locations.
fn report(
    cx: &CheckContext<'_>,
    (graph, unit): (&ImportGraph<'_>, &ModuleUnit<'_>),
    circular: &Circular,
    failure: &CircularFailure,
    out: &mut Vec<Diagnostic>,
) {
    let sites = graph.sites(failure.module).expect("a failure is at a site");
    let (site, _) = sites.at(failure.site);
    let name = &failure.name;
    let module = |m: u32| graph.name(ModuleRef::Project(m));
    let from = module(failure.from);
    let paused = (failure.chain.iter())
        .find(|hop| hop.from == failure.from)
        .expect("the chain leaves the module the name comes from");
    let sites = graph.sites(failure.from).expect("a chain steps from sites");
    let (_, paused_target) = sites.at(paused.site);
    let paused_at = graph.name(
        paused_target
            .certain()
            .expect("a hop's site loads a module"),
    );
    let entries: Vec<&str> = failure.entries.iter().map(|&m| module(m)).collect();
    let message = format!(
        "`{}` imports `{name}` from `{from}` while `{from}` is still loading, at its import of \
         `{paused_at}`, and has not bound it: importing {} while no module of the import cycle \
         has loaded raises `ImportError` here",
        site.qualname,
        entries_text(&entries),
    );
    let help = cut(cx, graph, &circular.cuts[&failure.group], failure).unwrap_or_else(|| {
        format!(
            "import `{name}` inside the function that uses it, import the module `{from}` and \
             read `{from}.{name}` where it is used, or bind `{name}` in `{from}` before it \
             imports `{paused_at}`"
        )
    });
    let related = (failure.chain.iter())
        .map(|hop| {
            let (site, message) = hop_text(
                graph,
                hop.from,
                hop.site,
                ModuleRef::Project(hop.to),
                hop.parent,
            );
            cx.related_at(graph.path(hop.from), site.span, message)
        })
        .collect();
    if let Some(d) = cx.emit(
        out,
        "IMP102",
        unit,
        site.span,
        &site.qualname,
        format!("{from}.{name}"),
        message,
        Some(help),
        &[],
    ) {
        d.related = related;
        let open = circular.open(failure);
        let tier = premises::tier("IMP102", open.is_empty());
        d.certainty = tier.at_most(d.certainty);
        if cx.open_premises && tier == Certainty::Heuristic {
            d.open_records = (open.iter())
                .map(|cause| OpenRecord::from(cause.open_at(None, None)))
                .collect();
        }
    }
}

/// The help naming the import on every import cycle of `failure`'s group, `cuts` the sites one
/// search over the group finds there ([`ImportGraph::loading_group_cuts`]): the failing import,
/// or the first other on the failure's cycle from the import `from` is paused at. Both changes
/// take it out of the imports that run while a module loads.
fn cut(
    cx: &CheckContext<'_>,
    graph: &ImportGraph<'_>,
    cuts: &FxHashSet<(u32, usize)>,
    failure: &CircularFailure,
) -> Option<String> {
    if cuts.is_empty() {
        return None;
    }
    let sites: Vec<(u32, usize)> = (failure.cycle().iter())
        .map(|hop| (hop.from, hop.site))
        .filter(|site| cuts.contains(site))
        .collect();
    let reported = (failure.module, failure.site);
    let chosen = chosen_cut(cx, graph, &sites, Some(reported), |t| t == Timing::Body)?;
    Some(cut_help(
        graph,
        chosen,
        reported,
        "import cycle of these modules",
    ))
}

/// The files `IMP102` reports in: the file of each failing import. A change to which these are,
/// or to any file's imports, changes the reports of the files before and after it (the language
/// server re-checks them).
pub fn circular_failure_files(index: &ProjectIndex, decls: &ProjectDecls) -> Vec<PathBuf> {
    let graph = ImportGraph::build(index, decls);
    let mut files: Vec<PathBuf> = (failures(&graph, decls).iter())
        .map(|failure| graph.path(failure.module).to_path_buf())
        .collect();
    files.sort();
    files.dedup();
    files
}

#[cfg(test)]
mod tests {
    use super::entries_text;

    #[test]
    fn entry_modules_as_a_message_names_them() {
        for (names, text) in [
            (&["a"][..], "`a`"),
            (&["a", "b"][..], "`a` or `b`"),
            (&["a", "b", "c"][..], "`a`, `b`, or `c`"),
            (
                &["a", "b", "c", "d"][..],
                "`a`, `b`, `c`, or 1 other module",
            ),
            (
                &["a", "b", "c", "d", "e"][..],
                "`a`, `b`, `c`, or 2 other modules",
            ),
        ] {
            assert_eq!(entries_text(names), text, "{names:?}");
        }
    }
}
