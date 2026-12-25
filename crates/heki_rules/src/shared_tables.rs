//! What the checks of one state of the index read of all of it.

use crate::eff_rules::MainBlocks;
use crate::mut_rules::IndexedMethods;
use crate::sites::SharedSites;
use crate::{CheckContext, RuleSelection};
use heki_effect::task_scopes::HandedOn;
use heki_effect::{ProjectDecls, ProjectIndex};
use heki_env::HekiConfig;
use std::borrow::Cow;

/// The tables over every file that the checks of one state of the index read
/// ([`crate::CheckExtras::tables`]): built once for them, not once per check.
pub struct SharedTables<'a> {
    /// When a contract is declared, or a rule reading `methods` is selected.
    pub(crate) sites: Option<SharedSites<'a>>,
    /// When a rule reading them is selected ([`IndexedMethods::RULES`]).
    pub(crate) methods: Option<IndexedMethods<'a>>,
    /// When `EFF119` is selected.
    pub(crate) hand_ons: Option<HandedOn<'a>>,
    /// When `EFF121` is selected.
    pub(crate) main_blocks: Option<MainBlocks>,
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
            main_blocks: (selection.is_enabled("EFF121")).then(|| MainBlocks::of(index)),
        }
    }
}

impl<'a> CheckContext<'a> {
    /// The references handing project functions on, by function: those the checks of this state
    /// share, else found for this check.
    pub(crate) fn hand_ons(&self) -> Cow<'a, HandedOn<'a>> {
        let shared = self.tables.and_then(|tables| tables.hand_ons.as_ref());
        shared.map_or_else(|| Cow::Owned(self.index.hand_ons()), Cow::Borrowed)
    }
}
