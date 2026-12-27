//! What the checks of one state of the index read of all of it.

use crate::eff_rules::LeftSearches;
use crate::mut_rules::{ContractClasses, IndexedMethods, SentinelTests};
use crate::outside_names::TopLevelModules;
use crate::selector::TableSelections;
use crate::sites::SharedSites;
use crate::{CheckContext, RuleSelection};
use heki_effect::task_scopes::HandedOn;
use heki_effect::{DeclKeys, ProjectDecls, ProjectIndex};
use heki_env::HekiConfig;
use heki_ir::walk::ReadLog;
use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

/// The tables over every file that the checks of one state of the index read
/// ([`crate::CheckExtras::tables`]): built once for them, not once per check.
pub struct SharedTables<'a> {
    /// When a contract is declared, or a rule reading `methods` is selected.
    pub(crate) sites: Option<SharedSites<'a>>,
    /// When a rule reading them is selected ([`IndexedMethods::RULES`]).
    pub(crate) methods: Option<IndexedMethods<'a>>,
    /// When `EFF119` is selected.
    pub(crate) hand_ons: Option<HandedOn<'a>>,
    /// The number of the project's resolved call edges, which budgets the searches past the
    /// allowances of effect boundaries.
    pub(crate) call_edges: OnceLock<usize>,
    /// The project's sentinel tests, which `MUT118` reads for a file with a deep copy.
    pub(crate) sentinel_tests: OnceLock<SentinelTests>,
    /// The searches of those the checks leave, when they are the checks of every file of a run.
    /// It makes them once, with one budget over its files ([`crate::eff_rules::judge_left`]), and
    /// so the walks that mark allowances ([`crate::imp_rules::mark_left_walks`]).
    pub(crate) left: Option<LeftSearches>,
}

impl<'a> SharedTables<'a> {
    pub fn of(
        index: &'a ProjectIndex,
        decls: &ProjectDecls,
        config: &HekiConfig,
        selection: &RuleSelection,
    ) -> Self {
        let families = (IndexedMethods::RULES.iter()).any(|rule| selection.is_enabled(rule));
        let sites = families || config.declares_contracts();
        Self {
            sites: sites.then(|| SharedSites::new(index)),
            methods: families.then(|| IndexedMethods::of(index, decls)),
            hand_ons: (selection.is_enabled("EFF119")).then(|| index.hand_ons()),
            call_edges: OnceLock::new(),
            sentinel_tests: OnceLock::new(),
            left: None,
        }
    }
}

/// What the names in the entries of the contracts are compared with, of one state of the index.
#[derive(Default)]
pub(crate) struct NameTables {
    /// The project classes every contract's class patterns are matched against.
    pub(crate) classes: OnceLock<Arc<ContractClasses>>,
    pub(crate) top_level: OnceLock<Arc<TopLevelModules>>,
}

/// What a context keeps for itself.
#[derive(Default)]
pub(crate) struct OwnTables {
    pub(crate) selections: TableSelections,
    /// Used where no state is shared ([`CheckContext::name_tables`]).
    names: NameTables,
}

impl CheckContext<'_> {
    /// The tables of the shared state ([`crate::ProjectShared`]), or this context's own.
    pub(crate) fn name_tables(&self) -> &NameTables {
        (self.shared).map_or(&self.own.names, |shared| &shared.names)
    }
}

/// An answer over the whole index that the checks of one state share ([`crate::ProjectShared`]):
/// the first check that needs it finds it, and each check taking it counts what finding it read
/// of the declarations as its own. Finding it starts no parallel work: a thread waiting for its
/// tasks may take a check that waits for the same answer.
pub(crate) struct OncePerState<T>(OnceLock<(T, Arc<DeclKeys>)>);

impl<T> Default for OncePerState<T> {
    fn default() -> Self {
        Self(OnceLock::new())
    }
}

impl<T> OncePerState<T> {
    pub(crate) fn get(&self, decls: &ProjectDecls, find: impl FnOnce() -> T) -> &T {
        let (found, reads) = (self.0).get_or_init(|| crate::recorded(decls, true, find));
        ReadLog::replay(decls, Arc::clone(reads));
        found
    }
}

impl<'a> CheckContext<'a> {
    /// Where a check leaves what the run it is part of judges once ([`SharedTables::left`]).
    pub(crate) fn left_to_run(&self) -> Option<&'a LeftSearches> {
        self.tables.and_then(|tables| tables.left.as_ref())
    }

    /// The references handing project functions on, by function: those the checks of this state
    /// share, else found for this check.
    pub(crate) fn hand_ons(&self) -> Cow<'a, HandedOn<'a>> {
        let shared = self.tables.and_then(|tables| tables.hand_ons.as_ref());
        shared.map_or_else(|| Cow::Owned(self.index.hand_ons()), Cow::Borrowed)
    }
}
