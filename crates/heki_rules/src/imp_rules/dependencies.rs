//! `IMP302`: a distribution the project declares only in extras, loaded while a base module (a
//! top-level package, or a module a script entry point names) loads. Each import is reported
//! where it is written, with the chain of imports from the module whose load runs it. What
//! loading a module loads comes from `heki_effect::imports` ([`ImportGraph::loaded_from`]), and
//! which distributions provide a module and how the project declares them from
//! [`Distributions::declared_only`]. The rule reports heuristic while "Not installed otherwise"
//! ([`premises::of_rule`]) is open: heki reads no lock file, so it knows only the part of what
//! installing the dependencies installs that the catalog lists.

use super::{chosen_cut, cut_help, hop_text, when_text};
use crate::{CheckContext, ModuleUnit, ProjectLayout, RuleConfigError, RuleSelection, premises};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord};
use heki_effect::ProjectIndex;
use heki_effect::code_kind::{CodeKind, names_import_package};
use heki_effect::imports::{
    DeclaredOnly, Distributions, ImportGraph, ImportHop, ModuleRef, Timing,
};
use heki_effect::resolver::ProjectDecls;
use heki_env::HekiConfig;
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;
use std::cell::{LazyCell, OnceCell, RefCell};
use std::path::PathBuf;

const CODE: &str = "IMP302";

/// One import of a distribution declared only in extras, and the module whose load runs it.
struct Finding {
    /// The module of the import, and the import's index among its sites.
    module: u32,
    site: usize,
    /// The module the import loads, outside the project.
    imported: String,
    declared: DeclaredOnly,
    /// The module whose load runs the import: `module` itself, or the start of `chain`.
    start: u32,
    /// The imports from `start` to `module`.
    chain: Vec<ImportHop>,
}

/// The kind of code of each project module of a graph, decided on first use: only a project
/// importing a distribution the rule judges needs them.
struct Kinds<'k> {
    of: &'k dyn Fn(u32) -> CodeKind,
    count: u32,
    kinds: OnceCell<Vec<CodeKind>>,
}

impl<'k> Kinds<'k> {
    fn new(graph: &ImportGraph<'_>, of: &'k dyn Fn(u32) -> CodeKind) -> Self {
        Self {
            of,
            count: graph.module_count(),
            kinds: OnceCell::new(),
        }
    }

    /// By module id.
    fn all(&self) -> &[CodeKind] {
        self.kinds
            .get_or_init(|| (0..self.count).map(self.of).collect())
    }
}

/// The imports in `graph` the rule judges: each import that runs whenever its module loads,
/// whose failure leaves the module unannounced
/// ([`heki_effect::imports::ImportSite::fails_unannounced`]), of a module outside the project
/// whose distributions `declared` says are declared only in extras, reported once the load of a
/// base module ([`starts`]) runs the import. Development code stops the walk: an installed
/// package does not have it, so its imports never run there (`IMP104` reports the import of it).
fn findings(
    graph: &ImportGraph<'_>,
    config: &HekiConfig,
    declared: &Distributions<'_>,
    kinds: &Kinds<'_>,
) -> Vec<Finding> {
    // Per module outside the project, how its distributions are declared.
    let mut only: FxHashMap<ModuleRef, Option<DeclaredOnly>> = FxHashMap::default();
    let mut judged: Vec<(u32, usize, ModuleRef)> = Vec::new();
    for m in 0..graph.module_count() {
        for (j, (site, target)) in graph.sites(m).into_iter().flatten().enumerate() {
            let Some(e @ ModuleRef::External(_)) = target.certain() else {
                continue;
            };
            if !site.fails_unannounced() {
                continue;
            }
            let found = only
                .entry(e)
                .or_insert_with(|| declared.declared_only(graph.name(e)));
            if found.is_some() {
                judged.push((m, j, e));
            }
        }
    }
    // Per module, its first import of each set of distributions: the module loads them there,
    // and its other imports of them (the names of one `from` statement, other modules of the
    // same distribution) say no more.
    let mut candidates: FxHashMap<u32, Vec<(usize, ModuleRef)>> = FxHashMap::default();
    for (m, j, e) in judged {
        let sites = candidates.entry(m).or_default();
        if !sites.iter().any(|(_, seen)| only[seen] == only[&e]) {
            sites.push((j, e));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let kinds = kinds.all();
    let loaded = graph.loaded_from(starts(graph, config, kinds), enters(kinds));
    let mut out = Vec::new();
    for &m in &loaded.order {
        let Some(sites) = candidates.get(&m) else {
            continue;
        };
        let chain = loaded.chain(m);
        let start = chain.first().map_or(m, |hop| hop.from);
        for &(site, e) in sites {
            out.push(Finding {
                module: m,
                site,
                imported: graph.name(e).to_owned(),
                declared: only[&e]
                    .clone()
                    .expect("a candidate's distributions are declared"),
                start,
                chain: chain.clone(),
            });
        }
    }
    out
}

/// Whether the walk of what a module's load loads enters the module `m`, `kinds` by module id:
/// development code is no part of the installed package.
fn enters(kinds: &[CodeKind]) -> impl Fn(u32) -> bool + '_ {
    |m| kinds[m as usize] != CodeKind::Development
}

/// The base modules, whose load the rule judges, ascending: what `import` of the installed
/// package or one of its commands loads first. These are the top-level package modules and the
/// modules the script entry points name ([`heki_env::EntryPoint::is_script`]), with the packages holding
/// them, which load first. A plugin entry point's module, and a top-level module a plugin entry
/// point names that is not the project's import package ([`names_import_package`]), is loaded
/// by its host, which installs what the plugin needs. A package module nothing of these loads
/// is the user's own import (an integration, a test helper). `kinds` by module id.
fn starts(graph: &ImportGraph<'_>, config: &HekiConfig, kinds: &[CodeKind]) -> Vec<u32> {
    let package = |m: u32| kinds[m as usize] == CodeKind::Package;
    let points = || (config.declared.iter()).flat_map(|d| &d.entry_points);
    let plugin = |name: &str| points().any(|point| point.module == name && !point.is_script());
    let top_level = (0..graph.module_count()).filter(|&m| {
        let name = graph.name(ModuleRef::Project(m));
        !name.contains('.') && package(m) && (!plugin(name) || names_import_package(config, name))
    });
    let scripts = (points().filter(|point| point.is_script()))
        .filter_map(|point| graph.module(&point.module))
        .flat_map(|m| {
            let parents = graph.parents(ModuleRef::Project(m));
            (parents.into_iter().filter_map(ModuleRef::project)).chain([m])
        });
    let mut out: Vec<u32> = top_level.chain(scripts).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// What `IMP302` finds in the import graph of the whole project, whichever files are checked: the
/// checks of one state share it ([`super::ImportTables`]).
#[derive(Default)]
pub(super) struct Extras {
    /// Each finding, with the file of its import.
    findings: Vec<(Finding, PathBuf)>,
    /// The base modules ([`starts`]).
    starts: Vec<u32>,
    /// The kind of code of each module, by module id.
    kinds: Vec<CodeKind>,
}

impl Extras {
    fn of(cx: &CheckContext<'_>) -> Self {
        let graph = super::project_graph(cx);
        let Some(declared) = Distributions::of(cx.config, cx.kb, graph.loose_names()) else {
            return Self::default();
        };
        let kind = |m: u32| cx.code_kind(graph.path(m), graph.name(ModuleRef::Project(m)));
        let kinds = Kinds::new(&graph, &kind);
        let found = findings(&graph, cx.config, &declared, &kinds);
        if found.is_empty() {
            return Self::default();
        }
        let placed = |finding: Finding| {
            let path = graph.path(finding.module).to_path_buf();
            (finding, path)
        };
        Self {
            findings: found.into_iter().map(placed).collect(),
            starts: starts(&graph, cx.config, kinds.all()),
            kinds: kinds.all().to_vec(),
        }
    }
}

/// `IMP302`: the imports of distributions declared only in extras that a base module's load
/// runs, in the checked modules.
pub(crate) fn imp302(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled(CODE) || cx.units.is_empty() {
        return Ok(());
    }
    let extras = (cx.shared_tables().imports.extras).get(cx.decls, || Extras::of(cx));
    let graph = LazyCell::new(|| super::project_graph(cx));
    let judged = Judged {
        extras,
        cuts: RefCell::default(),
    };
    for (finding, path) in &extras.findings {
        if let Some(unit) = cx.unit(path) {
            report(cx, (&graph, unit), &judged, finding, out);
        }
    }
    Ok(())
}

/// The findings, and the help naming a cut ([`cut`]) of each checked module with some, which share
/// its chain.
struct Judged<'k> {
    extras: &'k Extras,
    cuts: RefCell<FxHashMap<u32, Option<String>>>,
}

/// The help naming the import on every chain from the base modules to the module of
/// `finding`, when one search finds it ([`ImportGraph::loaded_from_cuts`]): the last such
/// import of the chain, the one nearest the reported import. None for a finding in a base
/// module, which only its own import loads.
fn cut(
    cx: &CheckContext<'_>,
    graph: &ImportGraph<'_>,
    judged: &Judged<'_>,
    finding: &Finding,
) -> Option<String> {
    if finding.chain.is_empty() {
        return None;
    }
    let budget = graph.budget("import_cuts");
    let (starts, kinds) = (judged.extras.starts.iter().copied(), &judged.extras.kinds);
    let cuts = graph
        .loaded_from_cuts(&budget, starts, enters(kinds), &finding.chain)
        .open_means(Vec::new());
    let sites: Vec<(u32, usize)> = (cuts.iter().rev())
        .map(|&i| (finding.chain[i].from, finding.chain[i].site))
        .collect();
    let reported = (finding.module, finding.site);
    let chosen = chosen_cut(cx, graph, &sites, None, |t| t == Timing::Body)?;
    let module = graph.name(ModuleRef::Project(finding.module));
    let what = format!(
        "chain of imports from a top-level package or an entry point's module to `{module}`"
    );
    Some(cut_help(graph, chosen, reported, &what))
}

/// `` `a` `` , `` `a` and `b` ``, `` `a`, `b`, and `c` ``.
fn listed(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, [first])) => format!("{first} and {last}"),
        Some((last, rest)) => format!("{}, and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// How the report says where the project declares the distributions of `declared`: "`redis`,
/// which provides it, only in the extra `redis`".
fn declared_text(declared: &DeclaredOnly) -> String {
    let names: Vec<&str> = (declared.distributions.iter())
        .map(|(d, _)| d.as_str())
        .collect();
    let mut places: Vec<&str> = (declared.distributions.iter())
        .flat_map(|(_, places)| places.iter().map(String::as_str))
        .collect();
    places.sort_unstable();
    places.dedup();
    let provides = if names.len() == 1 {
        "which provides it"
    } else {
        "which may provide it"
    };
    let place = if places.len() == 1 {
        "the extra"
    } else {
        "the extras"
    };
    format!(
        "{}, {provides}, only in {place} {}",
        listed(&names),
        listed(&places)
    )
}

/// The report of `finding` at its import, with the imports from the module whose load runs it
/// as related locations.
fn report(
    cx: &CheckContext<'_>,
    (graph, unit): (&ImportGraph<'_>, &ModuleUnit<'_>),
    judged: &Judged<'_>,
    finding: &Finding,
    out: &mut Vec<Diagnostic>,
) {
    let sites = graph.sites(finding.module).expect("a finding is at a site");
    let (site, _) = sites.at(finding.site);
    let name = |m: u32| graph.name(ModuleRef::Project(m));
    let (module, start) = (name(finding.module), name(finding.start));
    let imported = &finding.imported;
    let declared = declared_text(&finding.declared);
    let names: Vec<&str> = (finding.declared.distributions.iter())
        .map(|(d, _)| d.as_str())
        .collect();
    let mut message = format!(
        "`{}` imports `{imported}`{}",
        site.qualname,
        when_text(site, Some(module))
    );
    if finding.start != finding.module {
        message.push_str(&format!(", which importing `{start}` loads"));
    }
    let needs = if names.len() == 1 {
        "it"
    } else {
        "one of them"
    };
    message.push_str(&format!(
        ", and the project declares {declared}: `import {start}` needs {needs}"
    ));
    let help = format!(
        "import `{imported}` only inside the functions that use it, where a handler of its \
         `ImportError` can name the extra to install, or declare {} in `[project] dependencies`",
        listed(&names)
    );
    let cut = (judged.cuts.borrow_mut().entry(finding.module))
        .or_insert_with(|| cut(cx, graph, judged, finding))
        .clone();
    let help = cut.unwrap_or(help);
    let related = (finding.chain.iter())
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
        CODE,
        unit,
        site.span,
        &site.qualname,
        names.join("|"),
        message,
        Some(help),
        &[],
    ) {
        d.related = related;
        let tier = premises::tier(CODE, false);
        d.certainty = tier.at_most(d.certainty);
        if cx.open_premises && tier == Certainty::Heuristic {
            d.open_records = vec![OpenRecord::from(premises::NO_LOCK.open_at(None, None))];
        }
    }
}

/// The files `IMP302`, when `selection` selects it, reports in: the file of each import it
/// reports. A change to which these are, or to any file's imports, changes the
/// reports of the files before and after it (the language server re-checks them).
pub fn dependency_report_files(
    selection: &RuleSelection,
    config: &HekiConfig,
    kb: &EffectiveEcosystemKb,
    layout: ProjectLayout<'_>,
    index: &ProjectIndex,
    decls: &ProjectDecls,
) -> Vec<PathBuf> {
    if !selection.is_enabled(CODE) {
        return Vec::new();
    }
    let graph = ImportGraph::build(index, decls);
    let Some(declared) = Distributions::of(config, kb, graph.loose_names()) else {
        return Vec::new();
    };
    let kind = |m: u32| {
        let module = graph.name(ModuleRef::Project(m));
        layout.code_kind(graph.path(m), module, config, decls)
    };
    let kinds = Kinds::new(&graph, &kind);
    let mut files: Vec<PathBuf> = (findings(&graph, config, &declared, &kinds).into_iter())
        .map(|finding| graph.path(finding.module).to_path_buf())
        .collect();
    files.sort();
    files.dedup();
    files
}

#[cfg(test)]
mod tests {
    use super::listed;

    #[test]
    fn names_as_a_message_lists_them() {
        for (names, text) in [
            (&[][..], ""),
            (&["a"][..], "`a`"),
            (&["a", "b"][..], "`a` and `b`"),
            (&["a", "b", "c"][..], "`a`, `b`, and `c`"),
        ] {
            assert_eq!(listed(names), text, "{names:?}");
        }
    }
}
