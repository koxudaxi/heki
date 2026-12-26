//! What loading some project modules loads while they load ([`ImportGraph::loaded_from`]).

use super::{ImportGraph, ImportHop, cuts};
use heki_ir::walk::{Answer, Budget, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;

impl ImportGraph<'_> {
    /// The project modules that loading any of the project modules `starts` loads while it
    /// loads, through imports a missing module below them fails along with their module
    /// unannounced ([`super::ImportSite::fails_unannounced`]) of the modules `enters` takes: breadth
    /// first, so that each module is reached by a shortest chain of [`Self::hops`] from the
    /// start nearest to it. One walk from all the starts, linear in the modules and sites and
    /// unmetered: each module is visited once.
    pub fn loaded_from(
        &self,
        starts: impl IntoIterator<Item = u32>,
        enters: impl Fn(u32) -> bool,
    ) -> LoadedFrom {
        let starts: Vec<u32> = starts.into_iter().collect();
        let is_start: FxHashSet<u32> = starts.iter().copied().collect();
        let mut into: FxHashMap<u32, ImportHop> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        reach_breadth_first::<_, ()>(
            &Budget::unmetered("import_dependencies"),
            starts,
            |m, next| {
                let hops = self.loading_hops(m, &enters).into_iter();
                for hop in hops.filter(|hop| !is_start.contains(&hop.to)) {
                    if let Entry::Vacant(entry) = into.entry(hop.to) {
                        entry.insert(hop);
                        next.push(hop.to);
                    }
                }
            },
            |m| {
                order.push(m);
                Visit::Expand
            },
        )
        .open_means(None);
        LoadedFrom { order, into }
    }

    /// The hops [`Self::loaded_from`] takes from the project module `m`: of its imports a missing
    /// module below them fails along with `m` unannounced, into the modules `enters` takes.
    fn loading_hops(&self, m: u32, enters: &impl Fn(u32) -> bool) -> Vec<ImportHop> {
        let sites = self.sites(m).into_iter().flatten().enumerate();
        (sites.filter(|(_, (site, _))| site.fails_unannounced()))
            .flat_map(|(j, _)| self.hops(m, j))
            .filter(|hop| enters(hop.to))
            .collect()
    }

    /// The hops of `chain`, a chain [`Self::loaded_from`] finds from one of `starts` (with the
    /// same `enters`), whose site carries every chain from `starts` to the module it ends at
    /// ([`cuts::path_cuts`]), by index into `chain`.
    pub fn loaded_from_cuts(
        &self,
        budget: &Budget,
        starts: impl IntoIterator<Item = u32>,
        enters: impl Fn(u32) -> bool,
        chain: &[ImportHop],
    ) -> Answer<Vec<usize>> {
        let steps: Vec<cuts::ChainStep<u32>> = chain
            .iter()
            .map(|hop| (hop.from, hop.site, hop.to))
            .collect();
        cuts::path_cuts(budget, starts, &steps, |m, out| {
            out.extend((self.loading_hops(m, &enters).into_iter()).map(|hop| (hop.site, hop.to)));
        })
    }
}

/// What loading some project modules loads while they load ([`ImportGraph::loaded_from`]).
pub struct LoadedFrom {
    /// The starts, then the modules reached, in the order of their distance from the starts.
    pub order: Vec<u32>,
    /// The hop into each module reached that is no start.
    into: FxHashMap<u32, ImportHop>,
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
