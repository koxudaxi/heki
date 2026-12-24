//! What the code of a contract report reaches, with the sites that reach it.

use super::Tally;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A member, effect, or module that the code of a contract report reaches, with the violation
/// sites of the report that reach it: what a version 8 Ratchet baseline keys the report by
/// ([`super::baseline_keys`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    /// What the code reaches, named by the code, never by the configuration: the member written,
    /// read, or called, the effect, or the module imported.
    pub name: String,
    /// The sites of the report that reach it, and of a `MUT201`, `MUT203`, or `MUT204` report
    /// those every contract finds at its place. A site counts under one report of its rule at
    /// its place: 0 where another report there counts it.
    pub sites: u32,
    /// Those of them that the contract of the report itself finds, until `found` has them: the
    /// cache keeps the reports of a judgment over the whole index as they are before that.
    pub own: u32,
    /// The sites each contract finds by itself, by its place in the configuration.
    pub found: BTreeMap<u32, Tally>,
}

impl Reached {
    /// `name` with the `sites` that reach it, `own` of them found by the contract of the report.
    pub fn new(name: String, sites: u32, own: u32) -> Self {
        Self {
            name,
            sites,
            own,
            found: BTreeMap::new(),
        }
    }

    /// Take the sites of `other`, the same name in another report of the place, where it has more.
    pub fn join(&mut self, other: &Self) {
        self.sites = self.sites.max(other.sites);
        for (contract, sites) in &other.found {
            let found = self.found.entry(*contract).or_default();
            *found = (*found).max(*sites);
        }
    }
}
