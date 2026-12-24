//! The one ownership contract `heki init --contracts high` enables beside the import walls: the
//! public state one module changes and most of the program reads. More of them are a list nobody
//! reviews, which `heki recommend --all` shows.

use super::{Block, Candidate, Kept, Section};
use std::cmp::Reverse;

/// The other modules that read a field at least: with fewer it is no state the program shares.
const MIN_READERS: usize = 2;
/// The functions of a module other than the class's own that write a field at least: a single
/// one may be a caller setting an option, not the owner of the state.
const MIN_FOREIGN_WRITERS: usize = 2;

impl Section {
    /// The place among [`Self::proposed`] of the table on the state field: of the ready
    /// `write-owners` blocks on state one module owns, the one most modules read, the first by
    /// name among equals.
    pub(in crate::recommend) fn state_field(&self) -> Option<usize> {
        (self.blocks.iter().enumerate())
            .filter(|(_, block)| block.state_readers.is_some() && block.ready())
            .min_by_key(|(_, block)| (Reverse(block.state_readers), &block.shown))
            .map(|(place, _)| place)
    }
}

/// The block of `members`, as `block_of` makes it. A ready one on shared state may be enabled as it
/// is, so its fields that are none get a block of their own.
pub(super) fn blocks_of(
    members: Vec<Kept<'_>>,
    block_of: impl Fn(&[Kept<'_>]) -> Block,
) -> Vec<Block> {
    let whole = block_of(&members);
    if !whole.ready() || whole.state_readers.is_none() {
        return vec![whole];
    }
    let is_state = |k: &Kept<'_>| k.candidate.state_readers().is_some();
    let (state, others): (Vec<_>, Vec<_>) = members.into_iter().partition(is_state);
    if others.is_empty() {
        return vec![whole];
    }
    let mut parts = vec![block_of(&state), block_of(&others)];
    // The pattern of a class would name its fields in the other part too.
    parts.iter_mut().for_each(|part| part.classes.clear());
    parts
}

impl Candidate {
    /// How many other modules read the state field the candidate guards. `None` when it is no
    /// state the program shares: a private field is its module's, what only the construction of
    /// its object sets is data, and one function of another module that sets a field owns no state.
    pub(super) fn state_readers(&self) -> Option<usize> {
        let (_, field, _) = self.attribute.as_ref()?;
        let mut modules = self.seen.modules.iter();
        let (Some(owner), None) = (modules.next(), modules.next()) else {
            return None;
        };
        let least_writers = if *owner == self.module {
            1
        } else {
            MIN_FOREIGN_WRITERS
        };
        let is_changed = self.seen.functions.len() >= least_writers;
        let readers = self.seen.audience.len();
        (!field.starts_with('_') && is_changed && readers >= MIN_READERS).then_some(readers)
    }
}
