//! `IMP101` import cycles: every group of the project's modules that import each other through
//! the imports of the timing classes `imports.cycle-edges` names, reported once at the import
//! closing a shortest cycle of the group. The groups and their cycles come from
//! `heki_effect::imports` ([`ImportGraph::cycle_groups`]).

use super::{chosen_cut, cut_help, hop_text, when_text};
use crate::{CheckContext, ModuleUnit, RuleConfigError};
use heki_diagnostics::Diagnostic;
use heki_effect::ProjectIndex;
use heki_effect::imports::{CycleGroup, ImportGraph, ImportSite, ModuleRef, Timing};
use heki_effect::resolver::ProjectDecls;
use heki_env::{HekiConfig, modes};
use heki_ir::walk::Answer;
use std::cell::OnceCell;
use std::path::PathBuf;

/// The timing classes of the imports `IMP101` follows (`imports.cycle-edges`): by default the
/// imports that run while a module loads.
fn cycle_edges(config: &HekiConfig) -> Result<Vec<Timing>, RuleConfigError> {
    let given =
        (config.imports.cycle_edges.as_deref()).map(|names| names.iter().map(String::as_str));
    let names: Vec<&str> = given.map_or_else(|| modes::CYCLE_EDGES.to_vec(), Iterator::collect);
    (names.into_iter())
        .map(|name| {
            (Timing::ALL.into_iter())
                .find(|t| t.as_str() == name)
                .ok_or_else(|| RuleConfigError::UnknownValue {
                    table: "imports",
                    key: "cycle-edges",
                    value: name.to_owned(),
                    expected: "`body`, `lazy`, `function`, or `type-checking`",
                    values: &Timing::NAMES,
                })
        })
        .collect()
}

/// Whether `IMP101` follows `site` under the timing classes `edges`: an import whose timing heki
/// cannot tell is no edge.
fn counted(edges: &[Timing], site: &ImportSite) -> bool {
    matches!(site.timing, Answer::Known(t) if edges.contains(&t))
}

/// The cycle groups of `graph` through the imports of the timing classes `edges`.
fn groups(graph: &ImportGraph<'_>, edges: &[Timing]) -> Vec<CycleGroup> {
    graph.cycle_groups(|site| counted(edges, site))
}

/// The cycle groups of the whole project's import graph, each with the file of the module whose
/// import closes its cycle: found once per state of the index from its shared targets
/// ([`crate::ProjectShared`]), which no check records.
pub(crate) type ClosedCycles = Vec<(CycleGroup, PathBuf)>;

/// `IMP101`: each group of modules importing each other, at the import closing its cycle when
/// that import's module is checked.
pub(crate) fn imp101(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    let edges = cycle_edges(cx.config)?;
    if !cx.selection.is_enabled("IMP101") || cx.units.is_empty() {
        return Ok(());
    }
    let cycles = (cx.shared_tables().cycle_groups).get_or_init(|| {
        let graph = super::project_graph(cx);
        let closing = |group: &CycleGroup| {
            let (closing, _) = group.cycle.split_last().expect("a cycle has hops");
            graph.path(closing.from).to_path_buf()
        };
        let groups = groups(&graph, &edges).into_iter();
        groups
            .map(|group| {
                let path = closing(&group);
                (group, path)
            })
            .collect()
    });
    // The graph names the modules and sites of a report: a check where no cycle closes needs none.
    let graph = OnceCell::new();
    for (group, unit) in (cycles.iter()).filter_map(|(group, path)| Some((group, cx.unit(path)?))) {
        let graph = graph.get_or_init(|| super::project_graph(cx));
        report(cx, (graph, unit), &edges, group, out);
    }
    Ok(())
}

/// The report of `group` at the last hop of its cycle, which closes it.
fn report(
    cx: &CheckContext<'_>,
    (graph, unit): (&ImportGraph<'_>, &ModuleUnit<'_>),
    edges: &[Timing],
    group: &CycleGroup,
    out: &mut Vec<Diagnostic>,
) {
    let (members, cycle) = (&group.members, &group.cycle);
    let (closing, steps) = cycle.split_last().expect("a cycle has hops");
    let sites = graph.sites(closing.from).expect("a cycle steps from sites");
    let (site, target) = sites.at(closing.site);
    let name = |m: u32| graph.name(ModuleRef::Project(m));
    let imported = graph.name(target.certain().expect("a hop's site loads a module"));
    let when = when_text(site, Some(name(closing.from)));
    let first = if closing.parent {
        format!(", which loads its package `{}` first and", name(closing.to))
    } else {
        ", which".to_owned()
    };
    let path: Vec<String> = (cycle.iter())
        .map(|hop| format!("`{}`", name(hop.from)))
        .chain([format!("`{}`", name(closing.to))])
        .collect();
    let mut message = format!(
        "`{}` imports `{imported}`{when}{first} closes the import cycle {}",
        site.qualname,
        path.join(" -> ")
    );
    if members.len() > cycle.len() {
        message.push_str(&format!(
            ", one of the cycles of {} modules that import each other",
            members.len()
        ));
    }
    let target = (members.iter())
        .map(|&m| name(m))
        .collect::<Vec<_>>()
        .join(", ");
    let help = cut(cx, graph, edges, group).unwrap_or_else(|| {
        "break the cycle at one of its imports: move what the modules share into a module none \
         of them imports, or import the name only where it is used"
            .to_owned()
    });
    let related = (steps.iter())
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
        "IMP101",
        unit,
        site.span,
        &site.qualname,
        target,
        message,
        Some(help),
        &[],
    ) {
        d.related = related;
    }
}

/// The help naming the import on every cycle of `group`, when one search over the group finds
/// it ([`ImportGraph::cycle_cuts`]): the import closing the reported cycle, or the first other
/// on it in the order of the cycle.
fn cut(
    cx: &CheckContext<'_>,
    graph: &ImportGraph<'_>,
    edges: &[Timing],
    group: &CycleGroup,
) -> Option<String> {
    let budget = graph.budget("import_cuts");
    let cuts = graph
        .cycle_cuts(
            &group.members,
            &group.cycle,
            |site| counted(edges, site),
            &budget,
        )
        .open_means(Vec::new());
    let sites: Vec<(u32, usize)> = (cuts.iter())
        .map(|&k| (group.cycle[k].from, group.cycle[k].site))
        .collect();
    let closing = group.cycle.last().expect("a cycle has hops");
    let reported = (closing.from, closing.site);
    let chosen = chosen_cut(cx, graph, &sites, Some(reported), |t| edges.contains(&t))?;
    Some(cut_help(
        graph,
        chosen,
        reported,
        "import cycle of these modules",
    ))
}

/// The files `IMP101` reports in under `config`: the file of the import closing the cycle of
/// each group. A change to which these are, or to any file's imports, changes the reports of
/// the files before and after it (the language server re-checks them).
pub fn import_cycle_files(
    config: &HekiConfig,
    index: &ProjectIndex,
    decls: &ProjectDecls,
) -> Result<Vec<PathBuf>, RuleConfigError> {
    let edges = cycle_edges(config)?;
    let graph = ImportGraph::build(index, decls);
    let mut files: Vec<PathBuf> = (groups(&graph, &edges).iter())
        .filter_map(|group| group.cycle.last())
        .map(|closing| graph.path(closing.from).to_path_buf())
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}
