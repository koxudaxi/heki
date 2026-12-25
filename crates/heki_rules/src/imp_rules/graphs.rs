//! The import graphs the rules of a check read, over what one state of the index and the
//! declarations gives every graph: a check of one file builds none of it again.

use super::shared_walk::ContractWalks;
use super::{ImportContracts, Run, walks_imports};
use crate::{CheckContext, SummarySnapshot};
use heki_effect::DeclKeys;
use heki_effect::imports::{ImportGraph, ImportTargets, Named, ProjectModules};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

/// The rules without a contract that always read the import graph of the whole project.
pub(crate) const GRAPH_RULES: [&str; 4] = ["IMP101", "IMP102", "IMP104", "IMP302"];

/// What the import graphs of one state share ([`crate::ProjectShared`]).
#[derive(Default)]
pub(crate) struct ImportTables {
    /// The project's modules (read from the index alone).
    modules: OnceLock<ProjectModules>,
    /// The targets of the whole project's imports, with what resolving them read of the
    /// declarations in a kept state.
    targets: OnceLock<(Targets, Arc<DeclKeys>)>,
    /// The walks of the `reach` contracts, with what they read of the declarations in a kept
    /// state besides the targets. None when a contract is invalid: each check says so.
    walks: OnceLock<(Option<ContractWalks>, Arc<DeclKeys>)>,
    /// The names any module of the project may put a module under (read from the index alone).
    placed_anywhere: OnceLock<BTreeSet<Named>>,
}

/// What the imports of the whole project load.
struct Targets {
    /// Among the modules the analyzed files define.
    analyzed: ImportTargets,
    /// With the modules left out ([`ImportGraph::left_out_targets`]), where a contract walks
    /// imports that name one.
    judged: Option<ImportTargets>,
}

impl ImportTables {
    /// Whether the targets of `before` and of this state differ (not when either was never
    /// resolved: no rule over the import graph ran).
    pub(crate) fn targets_differ_from(&self, before: &Self) -> bool {
        matches!(
            (self.targets.get(), before.targets.get()),
            (Some((now, _)), Some((then, _))) if now.analyzed != then.analyzed
        )
    }
}

fn modules<'a>(cx: &CheckContext<'a>) -> &'a ProjectModules {
    (cx.shared_tables().imports.modules).get_or_init(|| ProjectModules::of(cx.index))
}

fn targets<'a>(cx: &CheckContext<'a>) -> &'a (Targets, Arc<DeclKeys>) {
    (cx.shared_tables().imports.targets)
        .get()
        .expect("the targets are resolved before a rule over the import graph runs")
}

/// The import graph of the whole project, its targets resolved once per state of the index and
/// the declarations ([`crate::ProjectShared`]): a check reads no declarations for it, and the
/// language server compares the targets instead.
pub(crate) fn project_graph<'a>(cx: &CheckContext<'a>) -> ImportGraph<'a> {
    ImportGraph::with_targets(cx.index, modules(cx), &targets(cx).0.analyzed)
}

/// The import graph the contracts walk: [`project_graph`] with the modules left out. Heki knows
/// neither a file nor an import of these, so only a rule that has contracts can ask for them.
pub(super) fn judged_graph<'a>(cx: &CheckContext<'a>, _: &ImportContracts<'_>) -> ImportGraph<'a> {
    let Targets { analyzed, judged } = &targets(cx).0;
    ImportGraph::with_targets(cx.index, modules(cx), judged.as_ref().unwrap_or(analyzed))
}

/// `graph` as [`judged_graph`] has its imports.
pub(super) fn with_left_out<'a>(
    graph: ImportGraph<'a>,
    cx: &CheckContext<'_>,
    _: &ImportContracts<'_>,
) -> ImportGraph<'a> {
    graph.with_left_out(cx.decls)
}

/// What resolving the targets of [`judged_graph`] read of the declarations.
pub(super) fn judged_graph_reads(cx: &CheckContext<'_>) -> Arc<DeclKeys> {
    Arc::clone(&targets(cx).1)
}

/// The import graph with the statements of the checked modules only: a check reads the declarations
/// their imports name, and no others.
pub(super) fn checked_graph<'a>(cx: &CheckContext<'a>) -> ImportGraph<'a> {
    let checked = cx.units.iter().map(|u| u.input.module_name.as_str());
    ImportGraph::resolving(cx.index, Cow::Borrowed(modules(cx)), cx.decls, checked)
}

/// Resolve the targets of the whole project's imports, and walk them for the `reach` contracts,
/// before the rules run when a rule over their graph will take them ([`crate::ProjectShared`]):
/// no check then reads what resolving them reads. `kept`: the checks of the state record what
/// they read, and an `import-boundaries` contract walking imports takes what resolving and
/// walking them read as the check's own.
pub(crate) fn prepare_import_targets(
    cx: &CheckContext<'_>,
    snapshot: Option<&SummarySnapshot>,
    kept: bool,
) {
    let walks = walks_imports(cx.config, cx.selection);
    if walks
        || GRAPH_RULES.iter().any(|code| cx.selection.is_enabled(code))
        || crate::snapshot::compares_interface(cx.selection, snapshot)
    {
        (cx.shared_tables().imports.targets).get_or_init(|| {
            crate::recorded(cx.decls, kept, || {
                let graph = ImportGraph::over(cx.index, Cow::Borrowed(modules(cx)), cx.decls);
                let judged = walks.then(|| graph.left_out_targets(cx.decls)).flatten();
                let analyzed = graph.into_targets();
                Targets { analyzed, judged }
            })
        });
    }
    if walks {
        (cx.shared_tables().imports.walks)
            .get_or_init(|| crate::recorded(cx.decls, kept, || walked(cx)));
    }
}

/// The walks of the `reach` contracts, which mark no allowance: the walks that do are of the
/// checks ([`super::allowances`]).
fn walked(cx: &CheckContext<'_>) -> Option<ContractWalks> {
    let contracts = ImportContracts::new(cx.config, None, Some(cx.decls)).ok()?;
    let mut run = Run {
        cx,
        contracts: &contracts,
        graph: &judged_graph(cx, &contracts),
        out: &mut Vec::new(),
    };
    Some(ContractWalks::of(&mut run, true))
}

/// The walks of the `reach` contracts, with what they read of the declarations.
pub(super) fn contract_walks<'a>(cx: &CheckContext<'a>) -> (&'a ContractWalks, Arc<DeclKeys>) {
    let (walks, reads) = (cx.shared_tables().imports.walks)
        .get()
        .expect("the walks are made before a rule over them runs");
    let walks = (walks.as_ref()).expect("a check of invalid contracts ends before its walks");
    (walks, Arc::clone(reads))
}

/// Every name under which some module of the project may put a module the project has no file of
/// ([`heki_effect::imports::ModuleImports::modules_placed`]), whatever loads it: where none of
/// them may be a gone module, [`super::modules_placed`] need not walk the import graph.
pub(crate) fn placed_anywhere<'a>(cx: &CheckContext<'a>) -> &'a BTreeSet<Named> {
    (cx.shared_tables().imports.placed_anywhere).get_or_init(|| {
        let facts = cx.index.files.values().filter_map(|f| f.imports());
        facts.flat_map(|i| &i.modules_placed).cloned().collect()
    })
}
