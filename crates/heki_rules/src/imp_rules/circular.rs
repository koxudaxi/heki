//! `IMP102` circular imports that fail: each `from M import name` that raises `ImportError`
//! when a module of its import cycle is the first of the cycle imported, reported once with the
//! modules whose import does that. The statements and their chains come from
//! `heki_effect::imports` ([`ImportGraph::circular_failures`]). A report is exact when its
//! runs do nothing at their imports but plain steps ([`CircularFailure::not_plain`]: premise
//! "Plain run"), the name comes from no package (premise "Not a submodule"), heki's name of
//! every module it involves is the one a run gives it (in a distribution, package code, named as
//! an installation names it: premise "Installed names"; in an application, a module the
//! project's own absolute imports name: premise "Spelled names"), and no code of those modules,
//! nor of a module it may import, loads modules in ways the graph does not follow (premise "No
//! dynamic loading").

use super::{chosen_cut, cut_help, hop_text};
use crate::premises::{self, OpenCause};
use crate::project::modules::shared_names;
use crate::{CheckContext, RuleConfigError};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord};
use heki_effect::code_kind::is_test_module;
use heki_effect::imports::{CircularFailure, ImportGraph, ModuleRef, Timing};
use heki_effect::resolver::Distribution;
use rustc_hash::{FxHashMap, FxHashSet};

/// The most entry modules a message names; past it, it counts the others.
const NAMED_ENTRIES: usize = 3;

/// What the reports of failing imports read of the import graph of the whole project.
struct Circular {
    /// By import cycle group of the failures, the sites one search over the group finds on every
    /// cycle of it ([`ImportGraph::loading_group_cuts`]).
    cuts: FxHashMap<u32, FxHashSet<(u32, usize)>>,
    /// By module id, the cause that leaves heki's name of the module open ([`open_names`]).
    names: Vec<Option<&'static OpenCause>>,
    /// Whether code of the modules whose names are fixed may load modules dynamically.
    dynamic: bool,
    /// The modules whose name a file of another source root has too.
    shared: FxHashSet<u32>,
}

impl Circular {
    fn of(
        cx: &CheckContext<'_>,
        graph: &ImportGraph<'_>,
        failures: &[CircularFailure],
        shared: FxHashSet<u32>,
    ) -> Self {
        let groups = graph.loading_groups();
        let mut cuts = FxHashMap::default();
        for failure in failures {
            cuts.entry(failure.group).or_insert_with(|| {
                let budget = graph.budget("import_cuts");
                let found = graph.loading_group_cuts(&groups[failure.group as usize], &budget);
                found.open_means(Vec::new()).into_iter().collect()
            });
        }
        let names = open_names(cx, graph);
        let fixed: Vec<bool> = names.iter().map(Option::is_none).collect();
        let dynamic = super::package_loads_dynamically(graph, &fixed);
        Self {
            cuts,
            names,
            dynamic,
            shared,
        }
    }

    /// The premises `failure` leaves open, each with the module it is open in where one module
    /// says it: "Plain run" when a module of its runs may do more than plain steps; "Not a
    /// submodule" when the name comes from a package; "Installed names" or "Spelled names" unless
    /// heki's name of every module it involves ([`CircularFailure::involved`]) is fixed; "No
    /// dynamic loading" when code of the modules whose names are fixed may load modules
    /// dynamically.
    fn open(
        &self,
        failure: &CircularFailure,
        cx: &CheckContext<'_>,
        graph: &ImportGraph<'_>,
    ) -> Vec<(&'static OpenCause, Option<u32>)> {
        let mut open = Vec::new();
        if let Some(m) = failure.not_plain {
            let shared = self.shared.contains(&m);
            let shared = shared.then_some(&premises::SHARED_MODULE_NAME);
            open.push((shared.unwrap_or(&premises::RUN_NOT_PLAIN), Some(m)));
        }
        let from = graph.name(ModuleRef::Project(failure.from));
        if cx.decls.module(from).is_some_and(|m| m.is_package) {
            open.push((&premises::MAY_BE_DIRECTORY, None));
        }
        for cause in [
            &premises::NOT_INSTALLED_NAMES,
            &premises::NOT_SPELLED,
            &premises::TEST_MODULE,
        ] {
            if (failure.involved.iter()).any(|&m| self.names[m as usize] == Some(cause)) {
                open.push((cause, None));
            }
        }
        if self.dynamic {
            open.push((&premises::MAY_LOAD_DYNAMICALLY, None));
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

/// `IMP102` (over the whole index): each `from` import that fails when a module of its import
/// cycle is imported first.
pub(crate) fn imp102(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled("IMP102") {
        return Ok(());
    }
    let graph = super::graphs::judged_graph(cx);
    let layout = cx.layout.expect("the rules run with the project's layout");
    let files = (cx.index.files().values()).map(|file| (&*file.path, &*file.module_name));
    let shared = shared_names(layout, &Vec::from_iter(files)).into_keys();
    let shared = shared.filter_map(|name| graph.module(name)).collect();
    let failures = graph.circular_failures(cx.decls, &shared, &graph.budget("import_failures"));
    if failures.is_empty() {
        return Ok(());
    }
    let circular = Circular::of(cx, &graph, &failures, shared);
    for failure in &failures {
        report(cx, &graph, &circular, failure, out);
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
    graph: &ImportGraph<'_>,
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
    if let Some(d) = cx.emit_in(
        out,
        "IMP102",
        graph.path(failure.module),
        site.span,
        &site.qualname,
        format!("{from}.{name}"),
        message,
        Some(help),
        &[],
    ) {
        d.related = related;
        let open = circular.open(failure, cx, graph);
        let tier = premises::tier("IMP102", open.is_empty());
        d.certainty = tier.at_most(d.certainty);
        if cx.open_premises && tier == Certainty::Heuristic {
            d.open_records = (open.into_iter())
                .map(|(cause, m)| cause.open_at(None, m.map(|m| module(m).to_owned())))
                .map(OpenRecord::from)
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
