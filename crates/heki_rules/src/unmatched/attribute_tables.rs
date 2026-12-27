//! What the parts of an attribute table do besides naming members the classes have.

use crate::mut_rules::{ContractTarget, dict_key};
use crate::selector::{ATTRIBUTES, Part};
use heki_effect::UnresolvedWriteSite;
use heki_env::glob::AnyGlob;
use heki_env::{HekiConfig, WriteOwnerRule};
use rustc_hash::FxHashSet;

/// The alternatives of the brace groups of an `attributes` glob, as written (their first form).
/// Each names members by itself, as a scope's alternatives do ([`unmatched_names`]): one naming
/// none is a misspelt name the others hide.
pub(super) fn alternatives(glob: Option<&str>, names_some: impl Fn(&AnyGlob) -> bool) -> Vec<Part> {
    let listed = glob
        .and_then(heki_env::glob::alternatives)
        .filter(|listed| listed.len() > 1);
    let names_some = |form: &String| AnyGlob::new(form).is_ok_and(|glob| names_some(&glob));
    (listed.into_iter().flatten().enumerate())
        .map(|(position, mut forms)| Part {
            at: (ATTRIBUTES, position),
            used: forms.iter().any(names_some),
            text: forms.swap_remove(0),
        })
        .collect()
}

/// The constant `__dict__` keys the code writes on objects of unknown class where a `write-owners`
/// contract reports them: the globs of a table name them though no class may have them
/// ([`ContractTarget::gains`]). Contracts of every kind share a table, so the keys count for each.
#[derive(Default)]
pub(super) struct NewKeys<'a> {
    keys: FxHashSet<&'a str>,
    are_reported: bool,
}

impl<'a> NewKeys<'a> {
    pub(super) fn of(config: &HekiConfig) -> Self {
        let reports = |r: &WriteOwnerRule| r.unresolved.as_deref() == Some("report");
        Self {
            are_reported: config.write_owners.iter().any(reports),
            ..Self::default()
        }
    }

    pub(super) fn add(&mut self, w: &'a UnresolvedWriteSite) {
        self.keys.extend(dict_key(w).filter(|_| self.are_reported));
    }

    /// Whether one of `targets` takes one of the keys `takes` says it does.
    pub(super) fn any(
        &self,
        targets: &[ContractTarget],
        takes: impl Fn(&ContractTarget, &str) -> bool,
    ) -> bool {
        (targets.iter()).any(|target| self.keys.iter().any(|key| takes(target, key)))
    }
}
