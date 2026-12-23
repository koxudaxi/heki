//! The reports a run withholds, compared with the entries of a baseline.

use crate::{
    BaselineKey, CountUnit, Diagnostic, RatchetBaseline, RatchetComparison, Tally, baseline_keys,
};
use std::collections::BTreeMap;
use std::path::Path;

type Counts = BTreeMap<BaselineKey, Tally>;

/// What the entries of a baseline allow of the reports a run withholds
/// ([`RatchetBaseline::held_back`]). It never exceeds an entry, and a report no entry allows is
/// not part of it.
#[derive(Default)]
pub struct HeldBack {
    /// By the entry the reports match.
    matched: Counts,
    /// By the key a rewrite gives them, each with the entry it comes from.
    written: BTreeMap<BaselineKey, (BaselineKey, Tally)>,
}

impl HeldBack {
    /// Add the withheld reports to `counts`, the counts a rewrite records, and the entries they
    /// come from to `entries` ([`RatchetBaseline::entries_of`]).
    pub fn record(
        self,
        counts: &mut BTreeMap<BaselineKey, Tally>,
        entries: &mut BTreeMap<BaselineKey, BaselineKey>,
    ) {
        for (key, (entry, tally)) in self.written {
            add(counts, &key, tally);
            entries.entry(key).or_insert(entry);
        }
    }
}

fn add(counts: &mut Counts, key: &BaselineKey, tally: Tally) {
    let sum = counts.entry(key.clone()).or_default();
    *sum = *sum + tally;
}

fn heuristic(count: u32) -> Tally {
    Tally {
        count,
        heuristic: count,
    }
}

fn sum(mut counts: Counts, more: &Counts) -> Counts {
    for (key, &tally) in more {
        add(&mut counts, key, tally);
    }
    counts
}

impl RatchetBaseline {
    /// What the entries allow of `withheld`, the reports a run withholds, beside `current`, the
    /// counts of the reports it shows ([`Self::counts_of`]): those come first.
    pub fn held_back(
        &self,
        current: &BTreeMap<BaselineKey, Tally>,
        withheld: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
    ) -> HeldBack {
        let mut held = HeldBack::default();
        let mut room = self.left_to_own_code(current);
        for (key, left) in &mut room {
            let found = current.get(*key).copied().unwrap_or_default();
            left.count = left.count.saturating_sub(found.count);
        }
        let written = self.version.rewritten_keys();
        // Only the reports of contracts have another number of keys in another format, and no
        // run withholds those.
        for d in withheld {
            let own = self.keys_of(d, key_path(&d.path));
            let written = baseline_keys(d, key_path(&d.path), written);
            for ((entry, sites), (key, _)) in own.into_iter().zip(written) {
                let Some(left) = room.get_mut(&entry) else {
                    continue;
                };
                let (taken, recorded) = match self.version.unit() {
                    CountUnit::Sites => (sites.min(left.count), sites.min(left.count)),
                    CountUnit::Diagnostics => (left.count.min(1), sites),
                };
                if taken == 0 {
                    continue;
                }
                left.count -= taken;
                add(&mut held.matched, &entry, heuristic(taken));
                let of_key = held.written.entry(key).or_insert((entry, Tally::default()));
                of_key.1 = of_key.1 + heuristic(recorded);
            }
        }
        held
    }

    /// [`Self::compare`] for a run that withholds reports: an entry they match (`held`) allows no
    /// more than those and `current` together, and none of them is a regression.
    pub fn compare_beside(
        &self,
        current: &BTreeMap<BaselineKey, Tally>,
        held: &HeldBack,
    ) -> RatchetComparison {
        RatchetComparison {
            regressions: self.regressions(current),
            stale_entries: self.stale_entries(&sum(current.clone(), &held.matched)),
        }
    }

    /// The reports of `withheld` that a run showing them would report beside `shown`: those of
    /// the keys that all of them together take past their entries.
    pub fn past_entries(
        &self,
        shown: &[Diagnostic],
        withheld: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
    ) -> Vec<Diagnostic> {
        if withheld.is_empty() {
            return Vec::new();
        }
        let together = sum(
            self.counts_of(shown, key_path),
            &self.counts_of(withheld, key_path),
        );
        let mut past = withheld.to_vec();
        self.keep_regressed(&mut past, key_path, &self.regressions(&together));
        past
    }
}
