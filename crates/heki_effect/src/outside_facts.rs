//! What a function's own body changes and calls outside its call, where the summaries of its
//! callers hold only that something changes: an effect boundary names these at a scope function
//! any number of calls above.

use crate::blind_spots::Blind;
use crate::{FileSummary, FuncKey, SharedStateFacts};

/// The facts of one function's body, without positions, for the language server to compare
/// before and after an edit ([`FileSummary::outside_facts`]). Its calls are compared apart, in
/// the same order.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OutsideFacts {
    /// What it changes, hands on, and gives back, each call by its place among those that hand
    /// something on.
    state: Option<SharedStateFacts>,
    blind: Vec<Blind>,
}

impl FileSummary {
    /// [`OutsideFacts`] of each function that has any.
    pub fn outside_facts(&self) -> impl Iterator<Item = (&FuncKey, OutsideFacts)> {
        let facts = move |(func, summary): (_, &std::sync::Arc<crate::EffectSummary>)| {
            let mut state = summary.shared_state.as_deref().cloned();
            state
                .iter_mut()
                .for_each(SharedStateFacts::without_locations);
            let blind = self.blind_calls_of(func).iter().map(|c| c.blind.clone());
            let facts = OutsideFacts {
                state,
                blind: blind.collect(),
            };
            (func, facts)
        };
        (self.local_functions.iter())
            .map(facts)
            .filter(|(_, facts)| *facts != OutsideFacts::default())
    }
}
