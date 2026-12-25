//! What loading project modules loads, and where that load may end: the modules reached with the
//! chain into each ([`LoadedFrom`]), and the first import that may fail
//! ([`ImportGraph::first_failure`]).

use super::{ImportFailure, ImportGraph, ImportHop, ImportSite, Timing};
use heki_ir::walk::{Answer, Budget, Visit, reach};
use rustc_hash::FxHashMap;

/// What loading some project modules loads while they load ([`ImportGraph::loaded_from`]).
pub struct LoadedFrom {
    /// The starts, then the modules reached, in the order of their distance from the starts.
    pub order: Vec<u32>,
    /// The hop into each module reached that is no start.
    pub(super) into: FxHashMap<u32, ImportHop>,
}

impl LoadedFrom {
    /// The hops from the start nearest to the module `m` reached into it, in order: none for a
    /// start.
    pub fn chain(&self, m: u32) -> Vec<ImportHop> {
        let mut hops = Vec::new();
        let mut at = m;
        while let Some(&hop) = self.into.get(&at) {
            hops.push(hop);
            at = hop.from;
        }
        hops.reverse();
        hops
    }
}

/// A module and the index of one of its import sites ([`ImportGraph::first_failure`]).
pub type FirstFailure = Answer<Option<(u32, usize)>>;

impl ImportSite {
    /// Whether a missing module below the site may end the load of its module: it may run then, also
    /// on a branch, and no handler lets the module body go on.
    fn may_fail_its_module(&self) -> bool {
        matches!(self.timing, Answer::Open | Answer::Known(Timing::Body))
            && !self.handles(ImportFailure::MissingModule)
    }
}

impl ImportGraph<'_> {
    /// The first import that may end the load of the last of `starts`, project modules Python loads
    /// one after the other, by its module and its index among that module's sites: the imports
    /// that may run in it are taken in the order Python runs them, and `fails` says which ones may
    /// find no module. A failure that a handler takes ends no load. Open once `budget` is spent.
    pub fn first_failure(
        &self,
        budget: &Budget,
        starts: impl IntoIterator<Item = u32>,
        fails: impl Fn(u32, usize) -> bool,
    ) -> FirstFailure {
        // A module, or, with an index, one of its sites.
        type Step = (u32, Option<usize>);
        let starts = starts.into_iter().map(|m| (m, None));
        reach(
            budget,
            starts,
            |(m, site): Step, next| match site {
                Some(j) => next.extend(self.hops(m, j).into_iter().map(|hop| (hop.to, None))),
                None => next.extend(
                    (self.sites(m).into_iter().flatten().enumerate())
                        .filter(|(_, (site, _))| site.may_fail_its_module())
                        .map(|(j, _)| (m, Some(j))),
                ),
            },
            |(m, site)| match site {
                Some(j) if fails(m, j) => Visit::Stop((m, j)),
                _ => Visit::Expand,
            },
        )
    }
}
