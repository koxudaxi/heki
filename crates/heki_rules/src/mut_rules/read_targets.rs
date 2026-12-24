//! The targets of the `read-owners` contracts by class (`MUT203`).

use super::ReadOwnerRule;
use heki_effect::{Asker, ProjectDecls, TypedFieldReadSite};
use rustc_hash::FxHashMap;

/// The targets of every `read-owners` contract, `(contract, target)`, by the classes of their
/// families: a typed read looks up the targets of its class instead of trying each.
pub(super) struct ReadTargets {
    by_class: FxHashMap<String, Vec<(usize, usize)>>,
    count: usize,
}

impl ReadTargets {
    pub(super) fn new(rules: &[ReadOwnerRule<'_>]) -> Self {
        let mut by_class: FxHashMap<String, Vec<(usize, usize)>> = FxHashMap::default();
        let mut count = 0;
        for (c, rule) in rules.iter().enumerate() {
            for (k, target) in rule.targets.iter().enumerate() {
                for class in &target.classes {
                    by_class.entry(class.clone()).or_default().push((c, k));
                }
            }
            count += rule.targets.len();
        }
        Self { by_class, count }
    }

    /// The targets `read` reads ([`ContractTarget::matches_read`]), ascending.
    pub(super) fn read_by(
        &self,
        rules: &[ReadOwnerRule<'_>],
        decls: &ProjectDecls,
        asker: Asker,
        read: &TypedFieldReadSite,
    ) -> Vec<(usize, usize)> {
        let (class, attr) = (read.class_qualname.as_str(), read.attr.as_str());
        let named: Vec<(usize, usize)> = (self.by_class.get(class).into_iter().flatten())
            .copied()
            .filter(|&(c, k)| rules[c].targets[k].matches(class, attr))
            .collect();
        // A read through a protocol reads the targets whose families hold every class
        // implementing it, so each target is tried. The protocol test is a declarations' read
        // the language server records, made as `matches_read` makes it: only when a target is
        // not named by the class.
        let through_protocol = named.len() < self.count
            && (!read.class_object || read.implementer_class)
            && decls.protocol_declares(class, attr);
        if !through_protocol {
            return named;
        }
        let through = std::cell::OnceCell::from(true);
        (rules.iter().enumerate())
            .flat_map(|(c, rule)| (0..rule.targets.len()).map(move |k| (c, k)))
            .filter(|&(c, k)| {
                rules[c].targets[k].matches_read_through(decls, asker, read, &through)
            })
            .collect()
    }
}
