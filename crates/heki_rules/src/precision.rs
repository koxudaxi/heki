//! The published precision of the rules (docs/precision.md): the certification of each exact
//! rule, and the latest measurement of each measured rule, in the order the tables list them.
//!
//! - `heki rule --output-format json` prints a rule's certification and measurement with it.
//! - `scripts/build_docs.py` writes the two tables of docs/precision.md from these lists (through
//!   the hidden `heki dump-precision`) and copies each rule's measurement into its page; it fails
//!   when an exact rule has no certification free of false claims.

use schemars::JsonSchema;
use serde::{Serialize, Serializer};

/// The certification of an exact rule (docs/precision.md, "How a rule becomes exact").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Certification {
    /// The code of the certified rule.
    pub rule: &'static str,
    /// The release that certified it.
    pub release: &'static str,
    /// Every report on the development corpus, checked by hand.
    pub census: Checked,
    /// Every report of one run on the frozen holdout corpus.
    pub holdout: Checked,
    /// The real bugs it found (docs/precision.md, "Rare failures"), for a rule with fewer than 10
    /// exact reports in its census and holdout run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub real_bugs: Option<u32>,
}

/// Reports checked by hand, the false claims found among them, and the harm of the right ones
/// where the run classed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Checked {
    /// The reports checked.
    pub reports: u32,
    /// The reports found wrong about the code.
    pub false_claims: u32,
    /// The right reports by class; left out when the run did not class them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harm: Option<Harm>,
}

/// The right reports of a run by class (docs/precision.md): confirmed, plausible, and benign, and
/// those the run left without a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Harm {
    /// Reports whose problem is real and observable from the code.
    pub confirmed: u32,
    /// Reports that are right, of code that does harm at realistic sizes.
    pub plausible: u32,
    /// Reports that are right, of code that is deliberate or harmless at realistic sizes.
    pub benign: u32,
    /// Right reports the run left without a class.
    pub unclassified: u32,
}

/// A sample of a rule's reports, each given one class (docs/precision.md): the problem is real
/// and observable (confirmed), right with harm at realistic sizes (plausible), right but
/// deliberate or harmless (benign), or wrong about the code (false).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    pub rule: &'static str,
    /// The round of the measurement protocol.
    pub round: u32,
    /// The date of the build the round measured.
    pub date: &'static str,
    /// The classes of the whole sample, the added reports included.
    pub confirmed: u32,
    pub plausible: u32,
    pub benign: u32,
    pub false_claims: u32,
    /// The reports the build gives that the build of the sample did not, when they are judged
    /// apart and the shares weigh them by their part of the reports.
    pub added: Option<Added>,
}

/// The reports a build adds to the population a sample was drawn from, and the sample judged of
/// them (docs/precision.md, "Measurements of heuristic reports").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Added {
    /// The classes of the added reports judged, counted in the classes of the measurement.
    pub confirmed: u32,
    pub plausible: u32,
    pub benign: u32,
    pub false_claims: u32,
    /// The reports of the sampled population that the build still gives.
    pub surviving: u32,
    /// The reports the build adds to it.
    pub new: u32,
}

/// A part of the reports that one sample stands for: the sampled reports still given, or the
/// added ones.
struct Stratum {
    /// The reports of the part that were judged.
    sample: u32,
    right: u32,
    /// The judged reports whose code does real harm.
    harm: u32,
    /// The reports of the part in the population.
    reports: u32,
}

impl Stratum {
    /// The 95% Wilson score interval of the share right in the sample of the part, as fractions.
    fn wilson(&self) -> [f64; 2] {
        let n = f64::from(self.sample);
        let share = f64::from(self.right) / n;
        let z2 = Z_95 * Z_95;
        let denominator = 1.0 + z2 / n;
        let center = (share + z2 / (2.0 * n)) / denominator;
        let half = Z_95 * (share * (1.0 - share) / n + z2 / (4.0 * n * n)).sqrt() / denominator;
        [center - half, center + half]
    }
}

/// The quantile of the standard normal distribution for a two-sided 95% interval.
const Z_95: f64 = 1.96;

impl Measurement {
    pub fn sample(&self) -> u32 {
        self.right() + self.false_claims
    }

    /// The sampled reports that are right about the code: confirmed, plausible, and benign.
    fn right(&self) -> u32 {
        self.confirmed + self.plausible + self.benign
    }

    /// The parts of the reports the sample stands for: all of them, or the sampled reports still
    /// given and the added ones, each with the share of its reports in the population.
    fn strata(&self) -> Vec<Stratum> {
        let whole = Stratum {
            sample: self.sample(),
            right: self.right(),
            harm: self.confirmed + self.plausible,
            reports: 1,
        };
        let Some(added) = self.added else {
            return vec![whole];
        };
        let added_right = added.confirmed + added.plausible + added.benign;
        let added_sample = added_right + added.false_claims;
        vec![
            Stratum {
                sample: whole.sample - added_sample,
                right: whole.right - added_right,
                harm: whole.harm - added.confirmed - added.plausible,
                reports: added.surviving,
            },
            Stratum {
                sample: added_sample,
                right: added_right,
                harm: added.confirmed + added.plausible,
                reports: added.new,
            },
        ]
    }

    /// The share of the reports a count of each part stands for, in percent: the share of the
    /// part, weighted by the reports of the part. With one part it is the share of the sample.
    /// The sum is exact, so the rounding is the nearest whole percent, half up.
    fn weighted_percent(&self, count: fn(&Stratum) -> u32) -> u32 {
        let (numerator, denominator) = self.weighted_share(count);
        u32::try_from((100 * numerator + denominator / 2) / denominator)
            .expect("a share of at most 100%")
    }

    /// The share as the exact fraction `numerator / denominator`.
    fn weighted_share(&self, count: fn(&Stratum) -> u32) -> (u128, u128) {
        let strata = self.strata();
        let common: u128 = strata.iter().map(|s| u128::from(s.sample)).product();
        let reports: u128 = strata.iter().map(|s| u128::from(s.reports)).sum();
        let numerator = strata
            .iter()
            .map(|s| u128::from(count(s)) * u128::from(s.reports) * common / u128::from(s.sample))
            .sum();
        (numerator, common * reports)
    }

    /// The share of the reports right about the code, in percent. With added reports it is the
    /// share of each part weighted by the reports of the part, not the share of the sample.
    pub fn right_percent(&self) -> u32 {
        self.weighted_percent(|s| s.right)
    }

    /// The 95% interval of [`Self::right_percent`], in whole percents: the Wilson score interval
    /// of the sample. With added reports, the Wilson interval of each part, weighted by the
    /// reports of the part. Its half-width is the sum of the weighted half-widths, never less than
    /// the root of the sum of their squares that the standard error of the weighted share gives,
    /// so it covers at least as often as 95%.
    pub fn interval_percent(&self) -> [u32; 2] {
        let strata = self.strata();
        let reports: f64 = strata.iter().map(|s| f64::from(s.reports)).sum();
        let bound = |side: usize| {
            let weighted = |s: &Stratum| f64::from(s.reports) * s.wilson()[side];
            strata.iter().map(weighted).sum::<f64>() / reports
        };
        // Both bounds lie in 0..=1, so the rounded percents fit.
        let whole = |bound: f64| (bound * 100.0).round() as u32;
        [whole(bound(0)), whole(bound(1))]
    }

    /// The share of the reports whose code does real harm (confirmed and plausible), in percent,
    /// weighted as [`Self::right_percent`] is.
    pub fn real_harm_percent(&self) -> u32 {
        self.weighted_percent(|s| s.harm)
    }

    /// Whether the share of real harm, exactly, is below `percent`.
    pub fn real_harm_below(&self, percent: u32) -> bool {
        let (numerator, denominator) = self.weighted_share(|s| s.harm);
        100 * numerator < u128::from(percent) * denominator
    }

    /// The counts with the shares derived from them, as the tables print them.
    pub fn published(&self) -> PublishedMeasurement {
        PublishedMeasurement {
            rule: self.rule.to_owned(),
            round: self.round,
            date: self.date.to_owned(),
            sample: self.sample(),
            confirmed: self.confirmed,
            plausible: self.plausible,
            benign: self.benign,
            false_claims: self.false_claims,
            right_percent: self.right_percent(),
            interval_percent: self.interval_percent(),
            real_harm_percent: self.real_harm_percent(),
        }
    }
}

/// A measurement as published: the classes of the sampled reports, and the shares derived
/// from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PublishedMeasurement {
    /// The code of the measured rule.
    pub rule: String,
    /// The round of the measurement protocol.
    pub round: u32,
    /// The date of the build the round measured.
    pub date: String,
    /// The reports sampled.
    pub sample: u32,
    /// Reports whose problem is real and observable from the code.
    pub confirmed: u32,
    /// Reports that are right, of code that does harm at realistic sizes.
    pub plausible: u32,
    /// Reports that are right, of code that is deliberate or harmless at realistic sizes.
    pub benign: u32,
    /// Reports that are wrong about the code.
    pub false_claims: u32,
    /// The share right about the code (confirmed, plausible, and benign), in percent.
    pub right_percent: u32,
    /// The 95% Wilson score interval of `right_percent`.
    pub interval_percent: [u32; 2],
    /// The share of real harm (confirmed and plausible), in percent.
    pub real_harm_percent: u32,
}

impl Serialize for Measurement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.published().serialize(serializer)
    }
}

/// Every certified rule, in the order the table lists them: the release that certified it, and
/// its census and holdout run as reports and false claims (docs/precision.md says what each run
/// counted).
const CERTIFIED: &[(&str, &str, [u32; 2], [u32; 2])] = &[
    ("OPT101", "0.2.0", [7, 0], [2, 0]),
    ("OPT102", "0.2.0", [1, 0], [0, 0]),
    ("OPT103", "0.2.0", [128, 0], [188, 0]),
    ("OPT110", "0.2.0", [8, 0], [0, 0]),
    ("OPT111", "0.2.0", [7, 0], [7, 0]),
    ("OPT120", "0.2.0", [70, 0], [33, 0]),
    ("OPT121", "0.2.0", [12, 0], [5, 0]),
    ("OPT130", "0.2.0", [1, 0], [0, 0]),
    ("OPT113", "0.2.0", [8, 0], [6, 0]),
    ("EFF101", "0.2.0", [287, 0], [152, 0]),
    ("EFF103", "0.2.0", [103, 0], [122, 0]),
    ("DATA101", "0.2.0", [6, 0], [0, 0]),
    ("MUT110", "0.2.0", [5, 0], [2, 0]),
    ("MUT114", "0.2.0", [5, 0], [5, 0]),
    ("MUT101", "0.2.4", [26, 0], [1, 0]),
    ("MUT111", "0.2.4", [60, 0], [2, 0]),
    ("MUT119", "0.2.5", [23, 0], [2, 0]),
    ("EFF109", "0.10.0", [6, 0], [1, 0]),
    ("EFF116", "0.10.0", [10, 0], [0, 0]),
    ("EFF105", "0.12.0", [1289, 0], [1514, 0]),
    ("EFF102", "0.12.0", [54, 0], [30, 0]),
];

/// The harm of the exact reports of a certification's census and holdout run, for the rules whose
/// runs classed it: confirmed, plausible, benign, and not classed, of the census and of the
/// holdout run.
const CERTIFIED_HARM: &[(&str, [u32; 4], [u32; 4])] = &[
    ("OPT101", [0, 0, 6, 1], [0, 0, 2, 0]),
    ("OPT102", [0, 0, 1, 0], [0, 0, 0, 0]),
    ("OPT103", [0, 0, 124, 4], [0, 0, 188, 0]),
    ("OPT110", [0, 0, 7, 1], [0, 0, 0, 0]),
    ("OPT111", [0, 0, 7, 0], [0, 0, 7, 0]),
    ("OPT120", [0, 2, 52, 16], [0, 1, 32, 0]),
    ("OPT121", [0, 0, 10, 2], [0, 0, 5, 0]),
    ("OPT130", [0, 0, 1, 0], [0, 0, 0, 0]),
    ("OPT113", [0, 2, 6, 0], [0, 0, 6, 0]),
    ("EFF109", [3, 3, 0, 0], [1, 0, 0, 0]),
    ("EFF116", [1, 4, 5, 0], [0, 0, 0, 0]),
    ("EFF105", [43, 419, 809, 18], [48, 493, 973, 0]),
    ("EFF102", [1, 14, 39, 0], [5, 16, 9, 0]),
];

/// The select-only heuristic rules whose claim has premise rows ([`crate::premises::of_rule`])
/// and whose certification is still to run: each report records its open premises, and every
/// report stays heuristic until the rule is certified and promoted.
pub const AWAITING_CERTIFICATION: &[&str] = &[
    "EFF119", "DATA102", "DATA103", "DATA104", "MUT121", "IMP105", "IMP106",
];

/// The real bugs a rule with fewer than 10 exact reports found, as the number of bugs two
/// reviewers class as confirmed (docs/precision.md, "Rare failures").
const REAL_BUGS: &[(&str, u32)] = &[("EFF109", 7)];

/// The latest measurement of each measured rule, in the order the table lists them: the round,
/// the date of the build it measured, and the sampled reports as confirmed, plausible, benign,
/// and false (docs/precision.md says how the reviewers of each round classed them). The sample of
/// a rule with added reports (`ADDED`) counts them too.
const MEASURED: &[(&str, u32, &str, [u32; 4])] = &[
    ("DATA101", 5, "2026-12-04", [14, 6, 22, 8]),
    ("EFF101", 5, "2026-12-04", [15, 15, 22, 8]),
    ("EFF102", 5, "2026-12-04", [8, 11, 17, 13]),
    ("EFF103", 5, "2026-12-04", [8, 12, 29, 11]),
    ("EFF105", 5, "2026-12-04", [12, 8, 24, 6]),
    ("EFF106", 5, "2026-12-04", [4, 7, 27, 12]),
    ("EFF107", 5, "2026-12-04", [5, 1, 4, 3]),
    ("EFF112", 5, "2026-12-04", [15, 2, 13, 14]),
    ("EFF114", 5, "2026-12-04", [3, 1, 15, 28]),
    ("EFF117", 5, "2026-12-04", [9, 9, 3, 15]),
    ("EFF118", 5, "2026-12-04", [3, 5, 2, 1]),
    ("IMP101", 5, "2026-12-04", [14, 4, 31, 1]),
    ("MUT101", 5, "2026-12-04", [7, 3, 35, 5]),
    ("MUT106", 5, "2026-12-04", [4, 0, 9, 2]),
    ("MUT107", 5, "2026-12-04", [10, 8, 31, 1]),
    ("MUT108", 5, "2026-12-04", [1, 0, 48, 1]),
    ("MUT110", 5, "2026-12-04", [0, 0, 5, 0]),
    ("MUT111", 5, "2026-12-04", [4, 1, 22, 23]),
    ("MUT112", 5, "2026-12-04", [9, 3, 17, 18]),
    ("MUT114", 5, "2026-12-04", [4, 0, 38, 8]),
    ("MUT115", 5, "2026-12-04", [5, 1, 19, 7]),
    ("OPT101", 5, "2026-12-04", [0, 0, 1, 0]),
    ("OPT102", 5, "2026-12-04", [2, 1, 1, 0]),
    ("OPT103", 5, "2026-12-04", [4, 14, 32, 0]),
    ("OPT110", 5, "2026-12-04", [1, 15, 34, 0]),
    ("OPT111", 5, "2026-12-04", [2, 17, 31, 0]),
    ("OPT112", 5, "2026-12-04", [9, 13, 20, 8]),
    ("OPT113", 5, "2026-12-04", [7, 13, 21, 9]),
    ("OPT120", 5, "2026-12-04", [1, 19, 26, 4]),
    ("OPT121", 5, "2026-12-04", [2, 6, 42, 0]),
    ("OPT130", 5, "2026-12-04", [3, 10, 15, 0]),
];

/// The rules whose measurement judged the reports the build added since the round-4 sample, as
/// the classes of the added reports judged and the reports of the sampled population the build
/// still gives and the reports it adds.
const ADDED: &[(&str, [u32; 4], [u32; 2])] = &[
    ("EFF101", [0, 10, 0, 0], [900, 265]),
    ("EFF103", [0, 2, 7, 1], [1761, 109]),
];

/// Every certification, in the order the table lists them.
pub fn certifications() -> impl Iterator<Item = Certification> {
    CERTIFIED.iter().map(|&(rule, release, census, holdout)| {
        let harm = CERTIFIED_HARM.iter().find(|(code, ..)| *code == rule);
        let classed = |[confirmed, plausible, benign, unclassified]: [u32; 4]| Harm {
            confirmed,
            plausible,
            benign,
            unclassified,
        };
        let checked = |[reports, false_claims]: [u32; 2], harm: Option<[u32; 4]>| Checked {
            reports,
            false_claims,
            harm: harm.map(classed),
        };
        Certification {
            rule,
            release,
            census: checked(census, harm.map(|h| h.1)),
            holdout: checked(holdout, harm.map(|h| h.2)),
            real_bugs: REAL_BUGS
                .iter()
                .find(|(code, _)| *code == rule)
                .map(|&(_, bugs)| bugs),
        }
    })
}

/// Every measurement, in the order the table lists them.
pub fn measurements() -> impl Iterator<Item = Measurement> {
    MEASURED.iter().map(
        |&(rule, round, date, [confirmed, plausible, benign, false_claims])| Measurement {
            rule,
            round,
            date,
            confirmed,
            plausible,
            benign,
            false_claims,
            added: ADDED.iter().find(|(code, ..)| *code == rule).map(
                |&(_, [confirmed, plausible, benign, false_claims], [surviving, new])| Added {
                    confirmed,
                    plausible,
                    benign,
                    false_claims,
                    surviving,
                    new,
                },
            ),
        },
    )
}

/// The least sample of a measurement that can show a rule's heuristic reports by default.
pub const SHOWN_BY_DEFAULT_MIN_SAMPLE: u32 = 25;

/// The least share right about the code, in percent, of a measurement that shows a rule's
/// heuristic reports by default.
pub const SHOWN_BY_DEFAULT_MIN_RIGHT_PERCENT: u32 = 95;

/// The least share of real harm, in percent, of a measurement that shows a rule's heuristic
/// reports by default: a rule whose reports are right but almost never do harm is not shown.
pub const SHOWN_BY_DEFAULT_MIN_REAL_HARM_PERCENT: u32 = 10;

impl Measurement {
    /// Whether the measurement shows the rule's heuristic reports by default
    /// (docs/precision.md, "Measured heuristic rules"): a sample of at least
    /// [`SHOWN_BY_DEFAULT_MIN_SAMPLE`] reports, of which at least
    /// [`SHOWN_BY_DEFAULT_MIN_RIGHT_PERCENT`] are right about the code, compared on the exact
    /// share, not on the rounded percent, and whose real harm is not below
    /// [`SHOWN_BY_DEFAULT_MIN_REAL_HARM_PERCENT`].
    pub fn shows_by_default(&self) -> bool {
        let (right, all) = self.weighted_share(|s| s.right);
        self.sample() >= SHOWN_BY_DEFAULT_MIN_SAMPLE
            && 100 * right >= u128::from(SHOWN_BY_DEFAULT_MIN_RIGHT_PERCENT) * all
            && !self.real_harm_below(SHOWN_BY_DEFAULT_MIN_REAL_HARM_PERCENT)
    }
}

/// Whether the latest measurement of the rule `code` shows its heuristic reports by default
/// ([`Measurement::shows_by_default`]); `false` for a rule that was not measured.
pub fn shown_by_default(code: &str) -> bool {
    measurement(code).is_some_and(|m| m.shows_by_default())
}

/// The certification of the rule `code`, if it is certified.
pub fn certification(code: &str) -> Option<Certification> {
    certifications().find(|c| c.rule == code)
}

/// The latest measurement of the rule `code`, if it was measured.
pub fn measurement(code: &str) -> Option<Measurement> {
    measurements().find(|m| m.rule == code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_rule;

    #[test]
    fn the_classed_harm_counts_every_right_report_of_its_run() {
        for (code, ..) in CERTIFIED_HARM {
            let c = certification(code).unwrap_or_else(|| panic!("{code}: not certified"));
            for run in [c.census, c.holdout] {
                let h = run.harm.unwrap();
                let classed = h.confirmed + h.plausible + h.benign + h.unclassified;
                assert_eq!(classed, run.reports - run.false_claims, "{code}");
            }
        }
    }

    #[test]
    fn every_entry_names_a_rule_once() {
        let certified: Vec<&str> = certifications().map(|c| c.rule).collect();
        let measured: Vec<&str> = measurements().map(|m| m.rule).collect();
        for list in [&certified, &measured] {
            for (i, code) in list.iter().enumerate() {
                assert!(find_rule(code).is_some(), "{code}");
                assert!(!list[i + 1..].contains(code), "{code} twice");
            }
        }
    }

    fn sampled(classes: [u32; 4]) -> Measurement {
        let [confirmed, plausible, benign, false_claims] = classes;
        Measurement {
            rule: "X",
            round: 5,
            date: "2026-12-04",
            confirmed,
            plausible,
            benign,
            false_claims,
            added: None,
        }
    }

    #[test]
    fn shares_are_rounded_and_the_interval_is_wilsons() {
        for (classes, right, interval, harm) in [
            ([3, 13, 25, 9], 82, [69, 90], 32),
            ([0, 3, 17, 8], 71, [53, 85], 11),
            ([0, 0, 4, 0], 100, [51, 100], 0),
            ([0, 1, 3, 2], 67, [30, 90], 17),
            ([0, 2, 27, 1], 97, [83, 99], 7),
        ] {
            let m = sampled(classes);
            assert_eq!(m.right_percent(), right, "{classes:?}");
            assert_eq!(m.interval_percent(), interval, "{classes:?}");
            assert_eq!(m.real_harm_percent(), harm, "{classes:?}");
        }
        // 3 of 28 is 10.7%, not below 10%; 2 of 20 is exactly 10%, not below either.
        assert!(!sampled([0, 3, 17, 8]).real_harm_below(10));
        assert!(!sampled([0, 2, 18, 0]).real_harm_below(10));
        assert!(sampled([1, 1, 37, 11]).real_harm_below(10));
    }

    #[test]
    fn a_measurement_shows_by_default_at_95_percent_right_in_25_reports() {
        for (classes, shows) in [
            ([3, 0, 22, 0], true),
            ([3, 0, 21, 0], false),
            // Right, but with real harm below 10 %.
            ([0, 0, 25, 0], false),
            ([2, 0, 23, 0], false),
            ([1, 2, 92, 5], false),
            ([6, 4, 85, 5], true),
            // 94 of 99 rounds to 95%, but is below it.
            ([10, 0, 84, 5], false),
            ([10, 8, 31, 1], true),
            ([1, 19, 26, 4], false),
        ] {
            assert_eq!(sampled(classes).shows_by_default(), shows, "{classes:?}");
        }
        // With added reports the weighted share decides, not the share of the sample.
        let with_added =
            |kept: [u32; 4], [right, wrong]: [u32; 2], [surviving, new]: [u32; 2]| Measurement {
                // Half of the right added reports do real harm, so the harm bar holds.
                added: Some(Added {
                    confirmed: right / 2,
                    plausible: 0,
                    benign: right - right / 2,
                    false_claims: wrong,
                    surviving,
                    new,
                }),
                ..sampled([
                    kept[0] + right / 2,
                    kept[1],
                    kept[2] + right - right / 2,
                    kept[3] + wrong,
                ])
            };
        assert!(with_added([10, 0, 35, 5], [10, 0], [100, 900]).shows_by_default());
        assert!(!with_added([10, 0, 40, 0], [5, 5], [100, 900]).shows_by_default());
        assert!(shown_by_default("MUT107") && !shown_by_default("MUT110"));
        assert!(!shown_by_default("NOPE"));
    }

    /// 50 sampled reports of 900 still given, 42 of them right and 20 of real harm, and 10
    /// added reports of 265, all right and plausible.
    fn weighted() -> Measurement {
        Measurement {
            added: Some(Added {
                confirmed: 0,
                plausible: 10,
                benign: 0,
                false_claims: 0,
                surviving: 900,
                new: 265,
            }),
            ..sampled([15, 15, 22, 8])
        }
    }

    #[test]
    fn added_reports_weigh_their_share_of_the_reports() {
        let m = weighted();
        assert_eq!(m.sample(), 60);
        // (42 / 50 * 900 + 10 / 10 * 265) / 1165 is 87.6%, and the sample alone would give 87%.
        assert_eq!(m.right_percent(), 88);
        // (20 / 50 * 900 + 10 / 10 * 265) / 1165 is 53.6%.
        assert_eq!(m.real_harm_percent(), 54);
        assert!(!m.real_harm_below(53) && m.real_harm_below(54));
        // Wilson 71.5-91.7% for 42 of 50 and 72.3-100% for 10 of 10, weighted 900 to 265.
        assert_eq!(m.interval_percent(), [72, 94]);
    }

    #[test]
    fn a_part_without_added_reports_is_the_whole_sample() {
        let counted = Measurement {
            added: Some(Added {
                confirmed: 0,
                plausible: 0,
                benign: 0,
                false_claims: 1,
                surviving: 99,
                new: 0,
            }),
            ..sampled([3, 13, 25, 9])
        };
        let plain = sampled([3, 13, 25, 8]);
        assert_eq!(counted.right_percent(), plain.right_percent());
        assert_eq!(counted.interval_percent(), plain.interval_percent());
        assert_eq!(counted.real_harm_percent(), plain.real_harm_percent());
    }

    #[test]
    fn the_added_reports_judged_are_part_of_the_sample() {
        for (code, ..) in ADDED {
            let m = measurement(code).expect(code);
            let added = m.added.unwrap();
            assert!(added.confirmed <= m.confirmed, "{code}");
            assert!(added.plausible <= m.plausible, "{code}");
            assert!(added.benign <= m.benign, "{code}");
            assert!(added.false_claims <= m.false_claims, "{code}");
        }
    }
}
