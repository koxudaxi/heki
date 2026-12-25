//! What `--record-contract` lets a baseline update add: the violations a contract has when a
//! project takes it in. Later ones are new, and the ratchet refuses them as it refuses any other.

use super::Analyzed;
use crate::CheckArgs;
use crate::since::contracts::{Named, listed, named, paired};
use heki_diagnostics::{
    BaselineKey, Diagnostic, EntryContract, RatchetBaseline, Regression, ReportContract, Tally,
};
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

/// The report keys an update may add, with the contracts of their reports.
pub(super) type NamedKeys = BTreeMap<BaselineKey, BTreeSet<String>>;

/// The keys of `baseline` ([`RatchetBaseline::keys_of`]) whose every report of `diags` is one
/// `--record-contract` records: of contracts it names and no other, which the baseline has no
/// entry of yet, or, with `--since`, that the ref had under them.
pub(super) fn named_keys(
    analyzed: &Analyzed,
    baseline: &RatchetBaseline,
    diags: &[Diagnostic],
    args: &CheckArgs,
) -> NamedKeys {
    if args.record_contract.is_empty() {
        return NamedKeys::new();
    }
    let project = &analyzed.project;
    let (key_path, cfg) = (project.baseline_key(), &project.env.cfg);
    // Without a report to record, nothing asks what the ref had.
    let had = LazyCell::new(|| {
        let since = analyzed.since.as_ref().filter(|_| args.since.is_some());
        since.map(|since| since.had(diags, analyzed.run(args), args.output_format))
    });
    let known = known_contracts(analyzed, baseline, args);
    let records =
        |of: &ReportContract| args.record_contract.contains(&of.name) && !known.contains(of);
    let mut named: BTreeMap<BaselineKey, Option<BTreeSet<String>>> = BTreeMap::new();
    for (at, d) in diags.iter().enumerate() {
        let contracts = heki_rules::contracts_of(cfg, d);
        let recorded = !contracts.is_empty()
            && contracts.iter().all(|of| records(&of.contract))
            && had.as_ref().is_none_or(|had| had[at]);
        for (key, _) in baseline.keys_of(d, key_path(&d.path)) {
            let of_key = named.entry(key).or_insert_with(|| Some(BTreeSet::new()));
            match of_key {
                Some(names) if recorded => {
                    names.extend(contracts.iter().map(|of| of.contract.name.clone()));
                }
                _ => *of_key = None,
            }
        }
    }
    (named.into_iter())
        .filter_map(|(key, contracts)| Some((key, contracts?)))
        .collect()
}

/// The contracts `--record-contract` names that `baseline` may have entries of, which only
/// `--since` tells from new ones: an entry that names none may be of any of its kind.
fn known_contracts(
    analyzed: &Analyzed,
    baseline: &RatchetBaseline,
    args: &CheckArgs,
) -> BTreeSet<ReportContract> {
    if args.since.is_some() {
        return BTreeSet::new();
    }
    let (mut recorded, mut of_any) = (Named::new(), BTreeSet::new());
    let unnamed = BTreeSet::from([EntryContract::Position(NonZeroU32::MIN)]);
    for key in baseline.counts.keys() {
        let Some(kind) = heki_rules::contract_table_of_rule(&key.rule_code) else {
            continue;
        };
        for contract in baseline.contracts.get(key).unwrap_or(&unnamed) {
            match contract.clone() {
                EntryContract::Name(name) => recorded.insert((ReportContract { kind, name }, true)),
                EntryContract::Position(_) => of_any.insert(kind),
            };
        }
    }
    let contracts = named(&analyzed.project.env.cfg);
    let pairs = paired(&recorded, &contracts, &str::to_owned);
    let known: BTreeSet<&ReportContract> = pairs.values().collect();
    (contracts.iter().map(|(contract, _)| contract))
        .filter(|of| args.record_contract.contains(&of.name))
        .filter(|of| of_any.contains(of.kind) || known.contains(of))
        .cloned()
        .collect()
}

/// What to do about an update refused because entries grew.
pub(super) fn refusal_help(
    analyzed: &Analyzed,
    baseline: Option<&RatchetBaseline>,
    args: &CheckArgs,
) -> String {
    if let Some(git_ref) = &args.since {
        return format!(
            "with `--since {git_ref}`, `--record-contract` records only what `{git_ref}` has already: fix the regressions reported above"
        );
    }
    let known = baseline.map(|b| (known_contracts(analyzed, b, args), b.version));
    let Some((known, version)) = known.filter(|(known, _)| !known.is_empty()) else {
        return "a Ratchet baseline only shrinks: fix the regressions reported above. A maintainer who accepts a change records a renamed function or moved file with `heki check --update-baseline --accept-moves`, and the old violations of a new contract with `heki check --update-baseline --record-contract <name>`".to_owned();
    };
    let unnamed = if version.names_contracts() {
        String::new()
    } else {
        format!(
            ". An entry of a version {} file may be of any contract of its rule: `heki baseline upgrade` writes which",
            version.number()
        )
    };
    format!(
        "the baseline has entries that are or may be of {} already, so `--record-contract` adds none: fix the new ones. To record those `<ref>` has, add `--since <ref>`{unnamed}",
        listed(known.iter().map(|contract| &contract.name))
    )
}

/// A line for each entry of `written` that takes one of `regressions` that `named` lets the update
/// take. `entries` has its key where the file writes another ([`RatchetBaseline::entries_of`]).
pub(super) fn recorded_lines(
    regressions: &[Regression],
    named: &NamedKeys,
    written: &RatchetBaseline,
    entries: &BTreeMap<BaselineKey, BaselineKey>,
) -> Vec<String> {
    let noun = written.version.unit().noun();
    let allowed = regressions.iter().map(|taken| (&taken.key, taken.allowed));
    let mut allowed: BTreeMap<&BaselineKey, Tally> = allowed.collect();
    (written.counts.iter())
        .filter_map(|(key, found)| {
            let of = (entries.get(key).filter(|_| !allowed.contains_key(key))).unwrap_or(key);
            // The entries written for one share what it allowed.
            let (contracts, allowed) = (listed(named.get(of)?), allowed.get_mut(of)?);
            let sites = found.count.saturating_sub(allowed.count);
            let exact = found.exact().saturating_sub(allowed.exact());
            *allowed = allowed.beyond(*found);
            // An entry with room for heuristic sites has none for an exact one.
            let grown = match sites {
                0 if exact == 0 => return None,
                0 => format!("{exact} exact {noun}"),
                _ if exact > sites => format!("{sites} {noun}, {exact} exact"),
                _ => format!("{sites} {noun}"),
            };
            Some(format!("recorded: {key} ({grown}) of {contracts}"))
        })
        .collect()
}
