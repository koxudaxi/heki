//! Which contract of one side is which of the other: of the base of a `--since` diff and the run,
//! or of a baseline and the configuration. A contract is its kind and name, and a report counts
//! for each contract it is of by itself: one the base had under one is no old report of another.

use heki_diagnostics::{BaselineKey, Diagnostic, RatchetBaseline, ReportContract, Tally};
use heki_env::HekiConfig;
use heki_rules::project::is_suppression_report;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Contracts, each with whether heki derived its name from the entries of the contract.
pub(crate) type Named = BTreeSet<(ReportContract, bool)>;

/// The contracts `cfg` declares: a table that holds names is one.
pub(crate) fn named(cfg: &HekiConfig) -> Named {
    let cfg = cfg.as_written();
    heki_rules::contract_names(cfg)
        .map(|(kind, index, name)| {
            let name = name.to_owned();
            let derived = cfg.derived_names.contains(&(kind, index));
            (ReportContract { kind, name }, derived)
        })
        .collect()
}

/// The contract of `now` that each of `then` is: the one of its kind and name, by `renamed` where
/// no contract has a derived name as it is. A derived name ends with the count of the entries
/// after the first, which one more entry changes: without that count, a name stands for a
/// contract only when one is left on each side.
pub(crate) fn paired(
    then: &Named,
    now: &Named,
    renamed: &dyn Fn(&str) -> String,
) -> BTreeMap<ReportContract, ReportContract> {
    let there: BTreeSet<&ReportContract> = now.iter().map(|(contract, _)| contract).collect();
    let uncounted = |of: &ReportContract| {
        let first = of.name.rsplit_once(" +").map(|(first, _)| first);
        (of.kind, first.unwrap_or(&of.name).to_owned())
    };
    let mut pairs = BTreeMap::new();
    let mut left: BTreeMap<_, [Vec<&ReportContract>; 2]> = BTreeMap::new();
    for (old, derived) in then {
        let mut called = old.clone();
        if *derived && !there.contains(old) {
            called.name = renamed(&old.name);
        }
        if there.contains(&called) {
            pairs.insert(old.clone(), called);
        } else if *derived {
            left.entry(uncounted(&called)).or_default()[0].push(old);
        }
    }
    let found: BTreeSet<ReportContract> = pairs.values().cloned().collect();
    for (new, _) in (now.iter()).filter(|(new, derived)| *derived && !found.contains(new)) {
        left.entry(uncounted(new)).or_default()[1].push(new);
    }
    for [old, new] in left.into_values() {
        if let ([old], [new]) = (&old[..], &new[..]) {
            pairs.insert((*old).clone(), (*new).clone());
        }
    }
    pairs
}

/// The contracts of `now` that `then` does not have.
pub(super) fn added(then: &HekiConfig, now: &HekiConfig) -> BTreeSet<ReportContract> {
    let now = named(now);
    let pairs = paired(&named(then), &now, &str::to_owned);
    let known: BTreeSet<&ReportContract> = pairs.values().collect();
    let contracts = now.iter().map(|(contract, _)| contract);
    let new = contracts.filter(|contract| !known.contains(contract));
    new.cloned().collect()
}

/// A contract that reports are of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Which {
    pub(super) table: ReportContract,
    /// Of the tables of a kind with one name, which.
    ordinal: usize,
    /// Those of the names the table holds, `None` for the whole table and for values the other
    /// side does not have.
    values: Option<Vec<String>>,
}

/// The contracts of a configuration, by kind and place.
pub(super) type Contracts = BTreeMap<(&'static str, u32), Which>;

/// The tables of `cfg` by kind and place, each with which it is of those that have its name.
pub(super) fn numbered(
    cfg: &HekiConfig,
) -> impl Iterator<Item = ((&'static str, usize), (ReportContract, usize))> {
    let mut named = BTreeMap::new();
    heki_rules::contract_names(cfg).map(move |(kind, table, name)| {
        let ordinal = named.entry((kind, name)).or_insert(0);
        *ordinal += 1;
        let name = name.to_owned();
        ((kind, table), (ReportContract { kind, name }, *ordinal))
    })
}

/// Each contract that the tables of `cfg` stand for.
pub(super) fn each(cfg: &HekiConfig) -> Contracts {
    let mut out = Contracts::new();
    for ((kind, table), (contract, ordinal)) in numbered(cfg) {
        let which = |values| Which {
            table: contract.clone(),
            ordinal,
            values,
        };
        for place in cfg.sources.made_of(kind, table) {
            let whole = cfg.sources.whole(kind, place);
            out.insert((kind, whole as u32), which(None));
            let values = cfg.sources.values(kind, place).iter();
            let values = values.map(|(_, value)| value.clone()).collect();
            out.insert((kind, place as u32), which(Some(values)));
        }
    }
    out
}

/// The contracts of `then` whose table is one of `now` by `pairs`, under its name there, and those
/// of `now`. The values of a table that one side lacks count as one contract: a package may have
/// another name on the other side, and the keys of its reports tell which it is.
pub(super) fn compared(
    then: &HekiConfig,
    now: &HekiConfig,
    pairs: &BTreeMap<ReportContract, ReportContract>,
) -> [Contracts; 2] {
    let mut then = each(then);
    then.retain(|_, which| {
        let now = pairs.get(&which.table);
        now.map(|now| which.table.clone_from(now)).is_some()
    });
    let mut sides = [then, each(now)];
    let [then, now] = (sides.each_ref()).map(|side| BTreeSet::from_iter(side.values().cloned()));
    for (side, other) in sides.iter_mut().zip([now, then]) {
        for which in side.values_mut().filter(|which| !other.contains(*which)) {
            which.values = None;
        }
    }
    sides
}

/// What one contract finds by itself, by its keys: the sites, and its reports.
type Found = (ByKey<Tally>, ByKey<Vec<usize>>);
type ByKey<T> = BTreeMap<BaselineKey, T>;

/// What each of `contracts` finds in `diags`, whatever others find there, and the reports of none
/// under `None`, by the keys they have in the baseline `keyed_by` gives for each.
pub(super) fn by_contract<'d, 'b>(
    contracts: &Contracts,
    diags: impl Iterator<Item = (usize, &'d Diagnostic)>,
    keyed_by: impl Fn(&Option<Which>) -> &'b RatchetBaseline,
    key_path: &dyn Fn(&Path) -> String,
) -> BTreeMap<Option<Which>, Found> {
    let mut out = BTreeMap::<_, Found>::new();
    for (at, d) in diags {
        let kind = heki_rules::contract_table_of_rule(&d.rule_code).unwrap_or_default();
        let mut of_each: BTreeMap<Option<&Which>, Vec<u32>> = BTreeMap::new();
        if d.contracts.is_empty() {
            of_each.insert(None, Vec::new());
        }
        for &place in &d.contracts {
            if let Some(which) = contracts.get(&(kind, place)) {
                of_each.entry(Some(which)).or_default().push(place);
            }
        }
        for (contract, places) in of_each {
            let contract = contract.cloned();
            let baseline = keyed_by(&contract);
            let by_member = baseline.version.keys_by_code();
            let keys = baseline.keys_of(d, key_path(&d.path));
            let (counts, reports) = out.entry(contract).or_default();
            for (nth, (mut key, sites)) in keys.into_iter().enumerate() {
                let reached = (d.reached.get(nth)).filter(|r| by_member && !r.found.is_empty());
                let all = Some(Tally::of(sites, d.certainty));
                // `None`: only other contracts of the report find this member.
                let own = reached.map_or(all, |reached| {
                    let found = places.iter().filter_map(|of| reached.found.get(of));
                    found.max().copied()
                });
                let Some(own) = own else { continue };
                // The message of a report on a suppression comment says how far the comment reaches.
                if is_suppression_report(&d.rule_code) {
                    key.target = d.message.to_string();
                }
                let count = counts.entry(key.clone()).or_default();
                *count = *count + own;
                reports.entry(key).or_default().push(at);
            }
        }
    }
    out
}

/// `cfg` with the contracts of `of`, or with none.
pub(super) fn with_contracts(cfg: HekiConfig, of: Option<&HekiConfig>) -> HekiConfig {
    let of = of.cloned().unwrap_or_default();
    HekiConfig {
        write_owners: of.write_owners,
        read_owners: of.read_owners,
        call_owners: of.call_owners,
        effect_boundaries: of.effect_boundaries,
        readonly_returns: of.readonly_returns,
        invalidation: of.invalidation,
        import_boundaries: of.import_boundaries,
        walk_mirrors: of.walk_mirrors,
        sources: of.sources,
        derived_names: of.derived_names,
        ..cfg
    }
}

/// `names` as a message lists them.
pub(crate) fn listed<'n>(names: impl IntoIterator<Item = &'n String>) -> String {
    let names: Vec<String> = names.into_iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}
