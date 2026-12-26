//! What loading some project modules loads while they load ([`ImportGraph::loaded_from`]), up to
//! where the project itself ends the load as a distribution is missing ([`ImportGraph::refusals`]).

use super::circular::always_loads;
use super::{ImportGraph, ImportHop, ModuleRef, Target, Timing, cuts};
use heki_ir::walk::{Answer, Budget, Closure, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;
use std::rc::Rc;

/// A site, and the length of the name of a project module its import loads: a package holding the
/// module loads before it.
type Place = (usize, usize);

/// The place after every import.
pub const LOADED: Place = (usize::MAX, 0);

/// Whether the load of the project module `m` ends before `place`.
pub fn ends_before(refusals: &[Place], m: u32, place: Place) -> bool {
    refusals.get(m as usize).is_some_and(|end| *end < place)
}

impl ImportGraph<'_> {
    /// The project modules that loading any of the project modules `starts` loads while it
    /// loads, through imports a missing module below them fails along with their module
    /// unannounced ([`super::ImportSite::fails_unannounced`]) of the modules `enters` takes, up
    /// to where `refusals` end a load: breadth first, so that each module is reached by a shortest
    /// chain of [`Self::hops`] from the start nearest to it. One walk from all the starts, linear
    /// in the modules and sites and unmetered: each module is visited once.
    pub fn loaded_from(
        &self,
        starts: impl IntoIterator<Item = u32>,
        enters: impl Fn(u32) -> bool,
        refusals: &[Place],
    ) -> LoadedFrom {
        // The packages holding a start load before it.
        let runs = |m: &u32| {
            let packages = self.parents(ModuleRef::Project(*m)).into_iter();
            !(packages.filter_map(ModuleRef::project)).any(|p| ends_before(refusals, p, LOADED))
        };
        let starts: Vec<u32> = starts.into_iter().filter(runs).collect();
        let is_start: FxHashSet<u32> = starts.iter().copied().collect();
        let mut into: FxHashMap<u32, ImportHop> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        reach_breadth_first::<_, ()>(
            &Budget::unmetered("import_dependencies"),
            starts,
            |m, next| {
                let hops = self.loading_hops(m, &enters).into_iter();
                let ended = |hop: &ImportHop| ends_before(refusals, m, self.place(hop));
                for hop in hops.filter(|hop| !is_start.contains(&hop.to) && !ended(hop)) {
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

    pub fn place(&self, hop: &ImportHop) -> Place {
        (hop.site, self.name(ModuleRef::Project(hop.to)).len())
    }

    /// By project module, the first place where its load may end, and the first where it surely
    /// ends, in an installation without the modules of the imports `lacks` takes: at an import
    /// whose handler ends it ([`super::ImportSite::raised_again`]), or [`LOADED`]. Empty: all.
    pub fn refusals(&self, budget: &Budget, lacks: impl Fn(&Target) -> bool) -> [Vec<Place>; 2] {
        let mut sites = (0..self.module_count()).flat_map(|m| self.sites(m).into_iter().flatten());
        if !sites.any(|(site, target)| site.raised_again && lacks(target)) {
            return Default::default();
        }
        [false, true].map(|surely| {
            // In order, what the imports of a module get to: a project module, or none, the end.
            let steps = |m: u32| {
                let mut steps = Vec::new();
                for (j, (site, target)) in self.sites(m).into_iter().flatten().enumerate() {
                    let (always, hops) = (always_loads(site, target), self.hops(m, j));
                    let checking = site.timing == Answer::Known(Timing::TypeChecking);
                    let runs = always || !surely && !checking;
                    // What a module of the project imports below the handler is not followed.
                    if runs && !(surely && !hops.is_empty()) && site.raised_again && lacks(target) {
                        steps.push(((j, 0), None));
                    }
                    if runs && !(surely && site.handled.is_some()) {
                        steps.extend((hops.iter()).map(|hop| (self.place(hop), Some(hop.to))));
                    }
                }
                steps
            };
            let closure = Closure::new();
            let next = |to: Option<u32>, out: &mut Vec<_>| {
                out.extend(to.into_iter().flat_map(steps).map(|(_, to)| to));
            };
            let ends = |to: Option<u32>| {
                (closure.ask(budget, to, |to| to.is_none(), next)).open_means(Rc::new(!surely))
            };
            let first = |m: u32| {
                let whole = ends(Some(m));
                // A module of an import cycle may be loading, and not at its end yet.
                let ended = |ends: Rc<bool>| *ends && !(surely && Rc::ptr_eq(&ends, &whole));
                let step = steps(m).into_iter().find(|(_, to)| ended(ends(*to)));
                step.map_or(LOADED, |(place, _)| place)
            };
            (0..self.module_count()).map(first).collect()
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
