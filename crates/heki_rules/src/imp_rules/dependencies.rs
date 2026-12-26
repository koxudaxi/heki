//! `IMP302`: a distribution the project declares only in extras, loaded while a base module (a
//! top-level package, or a module a script entry point names) loads. Each import is reported
//! where it is written, with the chain of imports from the module whose load runs it. What
//! loading a module loads comes from `heki_effect::imports` ([`ImportGraph::loaded_from`]), and
//! which distributions provide a module and how the project declares them from
//! [`Distributions::declared_only`], from the project's `uv.lock` when it has one
//! ([`HekiConfig::read_uv_lock`]). A report is heuristic while a premise ([`premises::of_rule`])
//! is open: heki does not know all that installing the package installs, only the load of a command
//! runs the import, the build may leave a module on the way out, or code of the package changes what
//! an import finds.

use super::graphs::{FoundByFile, by_file};
use super::{chosen_cut, cut_help, hop_text, when_text};
use crate::{CheckContext, ModuleUnit, ProjectLayout, RuleConfigError, RuleSelection, premises};
use heki_diagnostics::{Diagnostic, OpenRecord};
use heki_effect::ProjectIndex;
use heki_effect::code_kind::{CodeKind, names_import_package};
use heki_effect::imports::{
    DeclaredOnly, Distributions, ImportGraph, ImportHop, ModuleRef, Timing, Unsettled,
};
use heki_effect::resolver::{Distribution, ProjectDecls};
use heki_env::HekiConfig;
use heki_ir::walk::Answer;
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;
use std::cell::{LazyCell, OnceCell, RefCell};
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
    /// The load of `start` may meet another import of the extra behind a handler.
    maybe_refused: bool,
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
    // Per module, the imports in its body behind a handler that may take a missing module, each
    // with an extra of what it may import.
    let mut guarded: FxHashMap<u32, Vec<(&str, usize)>> = FxHashMap::default();
    for m in 0..graph.module_count() {
        for (j, (site, target)) in graph.sites(m).into_iter().flatten().enumerate() {
            let in_a_body = site.timing.open_means(Timing::Body) == Timing::Body;
            if in_a_body && (site.handled.is_some() || site.raised_again || site.answered) {
                let extras = declared.extras_of(graph, target).into_iter();
                (guarded.entry(m).or_default()).extend(extras.map(|extra| (extra, j)));
            }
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
        let of = |e: &ModuleRef| only[e].as_ref().map(|declared| &declared.distributions);
        if !sites.iter().any(|(_, seen)| of(seen) == of(&e)) {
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
    // Per base module, by extra, the `guarded` imports its load may meet, in any order: the project
    // may end the load at one with a message of its own.
    let budget = graph.budget("import_refusals");
    let meets = |start: u32| {
        let name = graph.name(ModuleRef::Project(start));
        let holding = (name.match_indices('.')).filter_map(|(dot, _)| graph.module(&name[..dot]));
        let mut met: FxHashMap<&str, Vec<(u32, usize)>> = FxHashMap::default();
        let spent = graph.any_run(holding.chain([start]), false, &budget, |m| {
            let imports = guarded.get(&m).map_or(&[][..], Vec::as_slice);
            for &(extra, site) in imports {
                met.entry(extra).or_default().push((m, site));
            }
            !budget.take(1 + imports.len())
        });
        (spent == Answer::Known(false)).then_some(met)
    };
    let mut met = FxHashMap::default();
    let mut out = Vec::new();
    for (m, loaded, command) in reached {
        // Taken: the chain of a command is no news where the package's own load runs the import.
        let Some(sites) = candidates.remove(&m) else {
            continue;
        };
        let chain = loaded.chain(m);
        let start = chain.first().map_or(m, |hop| hop.from);
        let met = met.entry(start).or_insert_with(|| meets(start));
        for (site, e) in sites {
            let found = only[&e]
                .clone()
                .expect("a candidate's distributions are declared");
            let mut extras = found.distributions.iter().flat_map(|(_, extras)| extras);
            let maybe_refused = met.as_ref().is_none_or(|met| {
                let met = |extra: &String| met.get(extra.as_str()).into_iter().flatten();
                extras.any(|extra| met(extra).any(|at| *at != (m, site)))
            });
            out.push(Finding {
                module: m,
                site,
                imported: graph.name(e).to_owned(),
                declared: found,
                start,
                chain: chain.clone(),
                command,
                maybe_refused,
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

/// What `IMP302` finds in the import graph of the whole project, whichever files are checked, and
/// what several findings share: the checks of one state share it ([`super::ImportTables`]).
#[derive(Default)]
pub(super) struct Extras {
    /// The findings, by the file of their imports.
    findings: FoundByFile<Finding>,
    /// The base modules ([`starts`]).
    starts: Vec<u32>,
    /// The kind of code of each module, by module id.
    kinds: Vec<CodeKind>,
    /// The project's `uv.lock` says what an installation has.
    follows_the_lock: bool,
    /// The build may ship other modules than heki takes for package code.
    unread_build: bool,
    /// Code an installation has may change what the import finds.
    change_finds: bool,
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
        Self {
            findings: by_file(&graph, found, |finding| finding.module),
            starts: starts(&graph, cx.config, kinds.all()).concat(),
            follows_the_lock: declared.follow_the_lock(),
            unread_build: (cx.layout)
                .is_some_and(|l| matches!(l.modules.distribution, Distribution::Unread(_))),
            change_finds: graph.may_change_finds(enters(kinds.all())),
            kinds: kinds.all().to_vec(),
        }
    }

    /// Whether the build ships the base module of `finding` and each module its chain enters.
    fn is_shipped(&self, finding: &Finding) -> bool {
        let entered = finding.chain.iter().map(|hop| hop.to);
        let mut modules = entered.chain([finding.start]);
        !self.unread_build && modules.all(|m| self.kinds[m as usize] == CodeKind::Package)
    }

    /// The causes that leave premises of the claim of `finding` open, in the order of the premises.
    fn open(&self, finding: &Finding) -> Vec<&'static premises::OpenCause> {
        let mut open = Vec::new();
        if finding.command {
            open.push(&premises::OF_A_COMMAND);
        }
        if !self.is_shipped(finding) {
            open.push(&premises::MAY_NOT_SHIP);
        }
        if finding.maybe_refused {
            open.push(&premises::MAY_REFUSE_BEFORE);
        }
        open.extend(finding.declared.open.map(|open| match open {
            Unsettled::NoLock => &premises::NO_LOCK,
            Unsettled::OtherBuild => &premises::OTHER_BUILD,
        }));
        if self.change_finds {
            open.push(&premises::MAY_CHANGE_IMPORTS);
        }
        open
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
    for unit in cx.units {
        for finding in extras.findings.list(&unit.input.path).unwrap_or_default() {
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
    if judged.extras.follows_the_lock {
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
        let open = judged.extras.open(finding);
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
