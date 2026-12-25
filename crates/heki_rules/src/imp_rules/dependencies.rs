//! `IMP302`: a distribution the project declares only in extras, loaded while a base module (a
//! top-level package, or a module a script entry point names) loads. Each import is reported
//! where it is written, with the chain of imports from the module whose load runs it. What
//! loading a module loads comes from `heki_effect::imports` ([`ImportGraph::loaded_from`]), and
//! which distributions provide a module and how the project declares them from
//! [`Distributions::declared_only`], from the project's `uv.lock` when it has one
//! ([`HekiConfig::read_uv_lock`]). A report is heuristic while a premise ([`premises::of_rule`])
//! is open: heki does not know all that installing the package installs, only the load of a command
//! runs the import, the build may leave a module on the way out, an import before it may fail
//! first, or code of the package loads modules dynamically.

use super::{chosen_cut, cut_help, hop_text, when_text};
use crate::{CheckContext, ProjectLayout, RuleSelection, premises};
use heki_diagnostics::{Diagnostic, OpenRecord};
use heki_effect::ProjectIndex;
use heki_effect::code_kind::{CodeKind, names_import_package};
use heki_effect::imports::{
    DeclaredOnly, Distributions, FirstFailure, ImportGraph, ImportHop, ModuleRef, Target, Timing,
    Unsettled,
};
use heki_effect::resolver::{Distribution, ProjectDecls};
use heki_env::HekiConfig;
use heki_ir::walk::{Answer, Budget};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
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
    /// `start` is a base module only as a command's (the second of [`starts`]).
    command: bool,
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
    let [own, commands] = starts(graph, config, kinds);
    let packaged = |m: u32| kinds[m as usize] == CodeKind::Package;
    // First through package code only: a chain an installation has, where there is one.
    let loads = [
        graph.loaded_from(own.iter().copied(), packaged),
        graph.loaded_from(own, enters(kinds)),
        graph.loaded_from(commands, enters(kinds)),
    ];
    let reached = (loads.iter().zip([false, false, true]))
        .flat_map(|(loaded, command)| loaded.order.iter().map(move |&m| (m, loaded, command)));
    let mut out = Vec::new();
    for (m, loaded, command) in reached {
        // Taken: the chain of a command is no news where the package's own load runs the import.
        let Some(sites) = candidates.remove(&m) else {
            continue;
        };
        let chain = loaded.chain(m);
        let start = chain.first().map_or(m, |hop| hop.from);
        for (site, e) in sites {
            out.push(Finding {
                module: m,
                site,
                imported: graph.name(e).to_owned(),
                declared: only[&e]
                    .clone()
                    .expect("a candidate's distributions are declared"),
                start,
                chain: chain.clone(),
                command,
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

/// The base modules, whose load the rule judges, `kinds` by module id: what `import` of the
/// installed package or one of its commands loads first. The first are the top-level package
/// modules, where one an entry point names, or that holds a module one names, counts only when it
/// is the project's import package ([`names_import_package`]). The others are the modules the
/// script entry points name ([`heki_env::EntryPoint::is_script`]) and the packages holding them,
/// which load first: a command may be one of an extra, which `pyproject.toml` does not say. A
/// plugin entry point's module is no base module: its host loads it, and installs what the plugin
/// needs. The packages holding a module load first whether heki has its file or not. A package
/// module nothing of these loads is the user's own import (an integration, a test helper).
fn starts(graph: &ImportGraph<'_>, config: &HekiConfig, kinds: &[CodeKind]) -> [Vec<u32>; 2] {
    let package = |m: u32| kinds[m as usize] == CodeKind::Package;
    let points = || (config.declared.iter()).flat_map(|d| &d.entry_points);
    let named = |name: &str| {
        let holds = |module: &str| module.split('.').next() == Some(name);
        points().any(|p| p.module == name || p.is_script() && holds(&p.module))
    };
    let own: Vec<u32> = (0..graph.module_count())
        .filter(|&m| {
            let name = graph.name(ModuleRef::Project(m));
            let top_level = !name.contains('.') && package(m);
            top_level && (!named(name) || names_import_package(config, name))
        })
        .collect();
    let commands: BTreeSet<u32> = (points().filter(|point| point.is_script()))
        .flat_map(|point| {
            let dots = point.module.match_indices('.').map(|(dot, _)| dot);
            (dots.chain([point.module.len()])).filter_map(|end| graph.module(&point.module[..end]))
        })
        .filter(|m| own.binary_search(m).is_err())
        .collect();
    [own, commands.into_iter().collect()]
}

/// `IMP302`: the imports of distributions declared only in extras that a base module's load
/// runs, in the checked modules.
pub(crate) fn imp302(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.selection.is_enabled(CODE) || cx.units.is_empty() {
        return;
    }
    let graph = super::project_graph(cx);
    let Some(declared) = Distributions::of(cx.config, cx.kb, graph.loose_names()) else {
        return;
    };
    let kind = |m: u32| cx.code_kind(graph.path(m), graph.name(ModuleRef::Project(m)));
    let kinds = Kinds::new(&graph, &kind);
    let found = findings(&graph, cx.config, &declared, &kinds);
    if found.is_empty() {
        return;
    }
    let judged = Judged {
        starts: starts(&graph, cx.config, kinds.all()).concat(),
        declared: &declared,
        kinds: kinds.all(),
        unread_build: (cx.layout)
            .is_some_and(|l| matches!(l.modules.distribution, Distribution::Unread(_))),
        cuts: RefCell::default(),
        budget: graph.budget("import_first_failure"),
        first_failures: RefCell::default(),
        dynamic: OnceCell::new(),
    };
    for finding in found {
        report(cx, &graph, &judged, &finding, out);
    }
}

/// The base modules ([`starts`]), the kind of code of each module, and what several findings share.
struct Judged<'k> {
    starts: Vec<u32>,
    declared: &'k Distributions<'k>,
    kinds: &'k [CodeKind],
    /// The build may ship other modules than heki takes for package code.
    unread_build: bool,
    /// The help naming a cut ([`cut`]) of each module with findings, which share its chain.
    cuts: RefCell<FxHashMap<u32, Option<String>>>,
    budget: Budget,
    /// Per base module, the first import that may end its load ([`Self::fails_first`]).
    first_failures: RefCell<FxHashMap<u32, FirstFailure>>,
    /// Code of the package may load modules dynamically.
    dynamic: OnceCell<bool>,
}

impl Judged<'_> {
    /// Whether the build ships the base module of `finding` and each module its chain enters.
    fn is_shipped(&self, finding: &Finding) -> bool {
        let entered = finding.chain.iter().map(|hop| hop.to);
        let mut modules = entered.chain([finding.start]);
        !self.unread_build && modules.all(|m| self.kinds[m as usize] == CodeKind::Package)
    }

    /// Whether no import that may run before the one of `finding`, as its base module loads, may
    /// fail there: one of a distribution the installation lacks, or of a project module that is
    /// no package code or that the project's files lack.
    fn fails_first(&self, graph: &ImportGraph<'_>, finding: &Finding) -> bool {
        let fails = |m: u32, j: usize| {
            let target = &graph.sites(m).expect("a site of the module")[j].1;
            let packaged = |hop: ImportHop| self.kinds[hop.to as usize] == CodeKind::Package;
            match target.certain() {
                Some(e @ ModuleRef::External(_)) => {
                    !self.declared.not_installed(graph.name(e)).is_empty()
                }
                Some(ModuleRef::Project(_)) => !graph.hops(m, j).into_iter().all(packaged),
                None => matches!(target, Target::Missing(_)),
            }
        };
        let start = finding.start;
        let holders = graph.parents(ModuleRef::Project(start)).into_iter();
        let loaded = holders.filter_map(ModuleRef::project).chain([start]);
        let first = *(self.first_failures.borrow_mut().entry(start))
            .or_insert_with(|| graph.first_failure(&self.budget, loaded, fails));
        first == Answer::Known(Some((finding.module, finding.site)))
    }

    /// The causes that leave premises of the claim of `finding` open, in the order of the premises.
    fn open(
        &self,
        cx: &CheckContext<'_>,
        graph: &ImportGraph<'_>,
        finding: &Finding,
    ) -> Vec<&'static premises::OpenCause> {
        let mut open = Vec::new();
        if finding.command {
            open.push(&premises::OF_A_COMMAND);
        }
        if !self.is_shipped(finding) {
            open.push(&premises::MAY_NOT_SHIP);
        } else if !self.fails_first(graph, finding) {
            open.push(&premises::EARLIER_FAILURE);
        }
        open.extend(finding.declared.open.map(|open| match open {
            Unsettled::NoLock => &premises::NO_LOCK,
            Unsettled::OtherBuild => &premises::OTHER_BUILD,
        }));
        let loads_dynamically = || {
            let packaged = super::package_modules(cx, graph);
            super::package_loads_dynamically(graph, &packaged)
        };
        if (open.is_empty() || cx.open_premises) && *self.dynamic.get_or_init(loads_dynamically) {
            open.push(&premises::MAY_LOAD_DYNAMICALLY);
        }
        open
    }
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
    let starts = judged.starts.iter().copied();
    let cuts = graph
        .loaded_from_cuts(&budget, starts, enters(judged.kinds), &finding.chain)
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
    graph: &ImportGraph<'_>,
    judged: &Judged<'_>,
    finding: &Finding,
    out: &mut Vec<Diagnostic>,
) {
    let Some(unit) = cx.unit(graph.path(finding.module)) else {
        return;
    };
    let (site, _) = &graph.sites(finding.module).expect("a finding is at a site")[finding.site];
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
    if judged.declared.follow_the_lock() {
        message.push_str(
            ", and an installation without extras has no such distribution, as `uv.lock` resolves",
        );
    }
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
        let open = judged.open(cx, graph, finding);
        d.certainty = premises::tier(CODE, open.is_empty()).at_most(d.certainty);
        if cx.open_premises {
            let records = open.iter().map(|cause| cause.open_at(None, None));
            d.open_records = records.map(OpenRecord::from).collect();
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
    let graph = ImportGraph::build(index.files.values(), decls);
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
