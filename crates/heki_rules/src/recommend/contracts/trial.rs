//! The contract trial of the candidates: its configuration, its rules, and the candidates whose
//! table `heki check` would refuse.

use super::{ContractKind, Entry, Generated};
use crate::unmatched::UnmatchedEntry;
use heki_env::HekiConfig;
use std::collections::BTreeSet;

/// `cfg` with every candidate declared after its own contracts, the ownership contracts with
/// `unresolved = "unique"`: the configuration of the contract trial.
pub(in crate::recommend) fn trial_config(cfg: &HekiConfig, generated: &Generated) -> HekiConfig {
    let mut trial = cfg.as_written().clone();
    for candidate in &generated.candidates {
        let mut entry = candidate.entry.clone();
        entry.set_unresolved(true);
        entry.declare_in(&mut trial);
    }
    trial
}

/// The rules the contract trial runs: those of the kinds it declares candidates of.
pub(in crate::recommend) fn trial_rules(generated: &Generated) -> Vec<&'static str> {
    let kinds: BTreeSet<ContractKind> = generated
        .candidates
        .iter()
        .map(|c| c.entry.kind())
        .collect();
    kinds
        .into_iter()
        .flat_map(|k| std::iter::once(k.rule()).chain(k.strict_rule()))
        .collect()
}

impl Generated {
    /// Leave out the boundaries with one of the entries `refused`, which `heki check` refuses in
    /// the trial that declared them; what each such entry names, for a note. A block may name the
    /// targets of an ownership candidate by a class pattern, so its entries are no reason yet.
    pub(in crate::recommend) fn leave_out(&mut self, refused: &[UnmatchedEntry]) -> Vec<String> {
        let mut why: BTreeSet<String> = BTreeSet::new();
        self.candidates.retain(|candidate| {
            let Entry::Boundary(rule) = &candidate.entry else {
                return true;
            };
            let kind = ContractKind::EffectBoundaries.key();
            let of_rule = |e: &&UnmatchedEntry| e.kind == kind && e.contracts.contains(&rule.name);
            let entry = refused.iter().find(of_rule);
            why.extend(entry.map(UnmatchedEntry::message));
            entry.is_none()
        });
        why.into_iter().collect()
    }
}
