use super::*;
use crate::CORE_RULES;

#[test]
fn every_exact_rule_has_premises_and_every_premise_a_rule() {
    for rule in CORE_RULES {
        let exact = rule.certainty == Certainty::Exact;
        // An experimental rule, or a select-only rule built heuristic first, decides the tier
        // of the claim it awaits its certification for (docs/precision.md): its reports stay
        // heuristic until then.
        let awaiting = crate::experimental::experimental_rule(rule.code).is_some()
            || crate::precision::AWAITING_CERTIFICATION.contains(&rule.code);
        let premises = !of_rule(rule.code).is_empty();
        assert!(
            exact <= premises && premises <= (exact || awaiting),
            "{}",
            rule.code
        );
    }
    for premise in ALL {
        assert!(
            CORE_RULES
                .iter()
                .any(|r| of_rule(r.code).iter().any(|p| p.name == premise.name)),
            "{} belongs to no rule",
            premise.name
        );
    }
}

#[test]
fn premise_names_are_unique() {
    for (i, a) in ALL.iter().enumerate() {
        for b in &ALL[i + 1..] {
            assert_ne!(a.name, b.name);
        }
    }
}

#[test]
fn every_cause_belongs_to_a_premise_of_the_table_once_and_is_kebab_case() {
    for (i, c) in CAUSES.iter().enumerate() {
        assert!(
            ALL.contains(&c.premise),
            "{} belongs to no premise of the table",
            c.id
        );
        assert!(
            !c.id.is_empty()
                && !c.id.starts_with('-')
                && !c.id.ends_with('-')
                && !c.id.contains("--")
                && c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-'),
            "{} is not kebab-case",
            c.id
        );
        for d in &CAUSES[i + 1..] {
            assert!(
                c.premise.name != d.premise.name || c.id != d.id,
                "{}: {} twice",
                c.premise.name,
                c.id
            );
        }
        assert_eq!(cause(c.premise.name, c.id), Some(*c));
    }
}

#[test]
fn a_condition_is_no_premise_and_its_causes_are_unique_kebab_case() {
    let keys: std::collections::BTreeSet<(&str, &str)> = CONDITION_CAUSES
        .iter()
        .map(|c| (c.condition.name, c.id))
        .collect();
    assert_eq!(keys.len(), CONDITION_CAUSES.len(), "a cause twice");
    for c in CONDITION_CAUSES {
        assert!(
            ALL.iter().all(|p| p.name != c.condition.name),
            "{} is a premise row",
            c.condition.name
        );
        assert!(
            c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-')
                && !c.id.starts_with('-')
                && !c.id.ends_with('-'),
            "{} is not kebab-case",
            c.id
        );
        assert_eq!(condition_cause(c.condition.name, c.id), Some(*c));
    }
}

#[test]
fn each_cause_of_origin_has_one_of_trip_count_open_with_its_closer() {
    let origin: Vec<&OpenCause> = CAUSES
        .iter()
        .copied()
        .filter(|c| *c.premise == ORIGIN)
        .collect();
    assert_eq!(origin.len(), TRIP_COUNT_ORIGIN_CAUSES.len());
    for o in origin {
        let c = trip_count_cause(o);
        assert_eq!((c.id, c.closer), (o.id, o.closer), "{}", o.id);
        assert_eq!(*c.condition, TRIP_COUNT_OPEN);
        assert!(CONDITION_CAUSES.contains(&c), "{}", o.id);
    }
}

#[test]
fn the_causes_follow_the_order_of_their_premises() {
    let position = |c: &OpenCause| ALL.iter().position(|p| *p == c.premise);
    assert!(CAUSES.windows(2).all(|w| position(w[0]) <= position(w[1])));
}

#[test]
fn every_obligation_kind_has_one_cause_of_the_rewrite_premise() {
    use ObligationKind as K;
    // Exhaustive: a new obligation kind does not compile here until it has its row.
    let row = |kind: ObligationKind| match kind {
        K::A1HazardFree => 0,
        K::AnalysisConverged => 1,
        K::ExactType => 2,
        K::Unique => 3,
        K::ExclusiveAccessAtWrite => 4,
        K::EvalOrderPreserved => 5,
        K::ExceptionStateSafe => 6,
        K::DictUnpackLeading => 7,
        K::SetOrderUnobserved => 8,
        K::ValueLoopInvariant => 9,
        K::ZeroTripExceptionSafe => 10,
        K::HashConsistentProbe => 11,
        K::NoIntermediateReads => 12,
        K::OnlyPairedAppends => 13,
        K::DequeEquivalentOps => 14,
        K::SideEffectFree => 15,
    };
    assert_eq!(OBLIGATION_CAUSES.len(), 16);
    for (i, (kind, cause)) in OBLIGATION_CAUSES.iter().enumerate() {
        assert_eq!(row(*kind), i, "{kind}");
        assert_eq!(cause.premise, &REWRITE_PROVEN_SAFE, "{kind}");
        assert_eq!(obligation_cause(*kind), *cause);
        assert!(CAUSES.contains(cause), "{kind}");
    }
}
