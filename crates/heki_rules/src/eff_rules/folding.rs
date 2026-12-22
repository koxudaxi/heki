//! Root-cause grouping: output shows many reports that share one cause as one report with a count.

use heki_diagnostics::{Certainty, Diagnostic, FoldKey};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

/// Reports sharing one root cause are folded into the first beyond this many.
pub const ROOT_CAUSE_GROUP_THRESHOLD: usize = 10;

/// Root-Cause Grouping of output: when more than [`ROOT_CAUSE_GROUP_THRESHOLD`] of `diags`
/// share a rule, a certainty, a severity, and a [`Diagnostic::fold_key`], only the first (by
/// path and position) stays, with the count of the others in its message. Run on the reports
/// that are shown, after suppressions and baselines: each report is a site of its own for both.
/// The exact and the heuristic reports of a rule state different claims, so they never share a
/// group, and a warning (a report in test code) never stands for errors, which fail the run.
pub fn fold_root_causes(diags: &mut Vec<Diagnostic>) {
    let mut groups: BTreeMap<(&str, [&str; 2], &FoldKey), Vec<usize>> = BTreeMap::new();
    for (i, d) in diags.iter().enumerate() {
        if let Some(group) = fold_group(d) {
            groups.entry(group).or_default().push(i);
        }
    }
    let mut folded: FxHashMap<usize, usize> = FxHashMap::default();
    let mut dropped: FxHashSet<usize> = FxHashSet::default();
    for members in groups
        .into_values()
        .filter(|m| m.len() > ROOT_CAUSE_GROUP_THRESHOLD)
    {
        let first = *members
            .iter()
            .min_by_key(|&&i| (&diags[i].path, diags[i].span, &diags[i].qualname))
            .expect("a group has members");
        folded.insert(first, members.len() - 1);
        dropped.extend(members.into_iter().filter(|&i| i != first));
    }
    for (&i, &more) in &folded {
        let d = &mut diags[i];
        // An exact report's group shares the call each of its reports claims.
        let more = if d.rule_code == "EFF101" && d.certainty == Certainty::Exact {
            format!(
                " (+{more} more async call sites that always run `{}`)",
                d.target.as_str()
            )
        } else if d.rule_code == "MUT111" {
            format!(" (+{more} more functions reading it after the same writes)")
        } else if matches!(&*d.rule_code, "EFF102" | "EFF103") {
            format!(
                " (+{more} more calls in loops that reach `{}` in the same function)",
                d.target.as_str()
            )
        } else {
            format!(" (+{more} more async call sites reaching the same blocking root cause)")
        };
        d.message.push_str(&more);
    }
    *diags = std::mem::take(diags)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dropped.contains(i))
        .map(|(_, d)| d)
        .collect();
}

/// The group output may fold `d` into ([`fold_root_causes`]): its rule, its certainty and its
/// severity, and its [`Diagnostic::fold_key`].
fn fold_group(d: &Diagnostic) -> Option<(&str, [&'static str; 2], &FoldKey)> {
    let key = d.fold_key.as_ref()?;
    Some((&d.rule_code, [d.certainty.word(), d.severity.word()], key))
}

/// Reports counted as output shows them once [`fold_root_causes`] folds them: a group of more
/// than [`ROOT_CAUSE_GROUP_THRESHOLD`] counts once. The counts of parts of the reports (the
/// files of a watch) add up ([`Self::add`]) before they are folded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldedCount {
    /// The reports of no group, by rule code.
    single: BTreeMap<String, usize>,
    groups: BTreeMap<(String, [&'static str; 2], FoldKey), usize>,
}

impl FoldedCount {
    pub fn of<'d>(reports: impl IntoIterator<Item = &'d Diagnostic>) -> Self {
        let mut count = Self::default();
        for d in reports {
            match fold_group(d) {
                Some((rule, tier, key)) => {
                    let group = (rule.to_owned(), tier, key.clone());
                    *count.groups.entry(group).or_default() += 1;
                }
                None => *count.single.entry(d.rule_code.clone()).or_default() += 1,
            }
        }
        count
    }

    pub fn add(&mut self, other: &Self) {
        for (rule, n) in &other.single {
            *self.single.entry(rule.clone()).or_default() += n;
        }
        for (group, n) in &other.groups {
            *self.groups.entry(group.clone()).or_default() += n;
        }
    }

    /// How many reports output shows.
    pub fn shown(&self) -> usize {
        self.by_rule().values().sum()
    }

    /// How many reports of each rule output shows, by rule code.
    pub fn by_rule(&self) -> BTreeMap<&str, usize> {
        let folded = |n: usize| if n > ROOT_CAUSE_GROUP_THRESHOLD { 1 } else { n };
        let mut counts: BTreeMap<&str, usize> = (self.single.iter())
            .map(|(rule, &n)| (rule.as_str(), n))
            .collect();
        for ((rule, _, _), &n) in &self.groups {
            *counts.entry(rule.as_str()).or_default() += folded(n);
        }
        counts
    }
}
