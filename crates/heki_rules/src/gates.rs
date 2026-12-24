//! What the contracts of a report add to it once the reports of a project are final: whether it
//! fails the run whatever its tier and severity ([`Diagnostic::fails_run`]: a contract with
//! `fail = true`, or a rule `lint.fail` names), whether a baseline may hold it
//! ([`Diagnostic::baseline_never`]), and where the configuration defines its
//! contracts ([`Diagnostic::contract_locations`]).

use crate::contracts::contract_table_of_rule;
use crate::{CheckContext, find_rule};
use heki_diagnostics::{
    BaselineKey, Certainty, ContractLocation, Diagnostic, EntryContract, Reached, ReportContract,
    Tally,
};
use heki_effect::code_kind::is_test_module;
use heki_env::{BaselineMode, DefinedAt, HekiConfig};
use std::collections::{BTreeMap, BTreeSet};

/// What a contract says about its reports besides what they are: `fail = true`, and
/// `baseline = "never"`.
#[derive(Clone, Copy)]
struct Stance {
    fails: bool,
    never_baselined: bool,
}

/// The [`Stance`] of each contract of `kind`, by place in the kind's array.
fn stances_of(config: &HekiConfig, kind: &str) -> Vec<Stance> {
    fn of<R>(
        rules: &[R],
        fail: impl Fn(&R) -> Option<bool>,
        baseline: impl Fn(&R) -> Option<BaselineMode>,
    ) -> Vec<Stance> {
        (rules.iter())
            .map(|r| Stance {
                fails: fail(r).unwrap_or(true),
                never_baselined: baseline(r) == Some(BaselineMode::Never),
            })
            .collect()
    }
    match kind {
        "write-owners" => of(&config.write_owners, |r| r.fail, |r| r.baseline),
        "read-owners" => of(&config.read_owners, |r| r.fail, |r| r.baseline),
        "call-owners" => of(&config.call_owners, |r| r.fail, |r| r.baseline),
        "effect-boundaries" => of(&config.effect_boundaries, |r| r.fail, |r| r.baseline),
        "invalidation" => of(&config.invalidation, |r| r.fail, |r| r.baseline),
        "import-boundaries" => of(&config.import_boundaries, |r| r.fail, |r| r.baseline),
        "walk-mirrors" => of(&config.walk_mirrors, |r| r.fail, |r| r.baseline),
        _ => of(&config.readonly_returns, |r| r.fail, |r| r.baseline),
    }
}

/// `name` of the contract at `index` of `kind`.
pub(crate) fn name_of<'c>(config: &'c HekiConfig, kind: &str, index: usize) -> Option<&'c str> {
    let name = match kind {
        "write-owners" => &config.write_owners.get(index)?.name,
        "read-owners" => &config.read_owners.get(index)?.name,
        "call-owners" => &config.call_owners.get(index)?.name,
        "effect-boundaries" => &config.effect_boundaries.get(index)?.name,
        "invalidation" => &config.invalidation.get(index)?.name,
        "import-boundaries" => &config.import_boundaries.get(index)?.name,
        "walk-mirrors" => &config.walk_mirrors.get(index)?.name,
        _ => &config.readonly_returns.get(index)?.name,
    };
    Some(name)
}

/// The contracts of `config` as it is written: the kind of each, its place among those of the
/// kind, and its name, the one it writes or the one heki derives for it.
pub fn contract_names(config: &HekiConfig) -> impl Iterator<Item = (&'static str, usize, &str)> {
    let config = config.as_written();
    (HekiConfig::CONTRACT_KEYS.iter())
        .flat_map(move |&kind| (0..).map_while(move |i| Some((kind, i, name_of(config, kind, i)?))))
}

/// The contracts of `d`, of `kind`, by position: of those a table with names gives, the first, also
/// for a report of the whole table.
pub(crate) fn tables_of(config: &HekiConfig, kind: &str, d: &Diagnostic) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(d.contracts.len());
    for c in d.contracts.iter().map(|&c| c as usize) {
        let of_table = config.sources.of_one_table(kind, c);
        if !out.iter().any(|seen| of_table.contains(seen)) {
            let own = Some(c).filter(|c| of_table.contains(c));
            out.push(own.unwrap_or(of_table.start));
        }
    }
    out
}

/// The contracts of `config` the report `d` is of ([`Diagnostic::contracts`]).
pub fn contracts_of(config: &HekiConfig, d: &Diagnostic) -> Vec<ReportContract> {
    let Some(kind) = contract_table_of_rule(&d.rule_code) else {
        return Vec::new();
    };
    let names = (tables_of(config, kind, d).into_iter())
        .map(|c| name_of(config, kind, c).unwrap_or_default().to_owned());
    names.map(|name| ReportContract { kind, name }).collect()
}

/// [`contracts_of`] a report as a baseline entry names them: by `name`.
pub fn entry_contracts(config: &HekiConfig) -> impl Fn(&Diagnostic) -> Vec<EntryContract> + '_ {
    move |d| {
        (contracts_of(config, d).into_iter())
            .map(|c| EntryContract::Name(c.name))
            .collect()
    }
}

/// The targets an entry of an older baseline has now, where the configuration names them
/// another way:
///
/// - An `EFF201` entry of an effect boundary without `name`: such a boundary had an empty name,
///   which started its targets (`:reads:pkg.LIMIT`), and the loaders name it now
///   ([`HekiConfig::derived_names`]). The positions the entry names in its contracts say which
///   boundaries it stood for, as one entry held the reports of every such boundary forbidding
///   the same, whatever their names are now (two boundaries that get one derived name need a
///   `name`). Without positions it is the one boundary without a name.
/// - An entry of a contract target written `pkg.*:NAME`, which is a table of module names now
///   ([`crate::unmatched::namespace_name_table`]).
pub fn renamed_entry_targets(
    config: &HekiConfig,
) -> impl Fn(&BaselineKey, Option<&BTreeSet<EntryContract>>) -> Vec<String> + '_ {
    let config = config.as_written();
    move |key, contracts| {
        if key.rule_code != "EFF201" {
            let table = crate::unmatched::namespace_name_table(&key.target);
            return table.into_iter().collect();
        }
        if !key.target.starts_with(':') {
            return Vec::new();
        }
        let unnamed: Vec<usize> = (config.derived_names.iter())
            .filter(|(kind, _)| *kind == "effect-boundaries")
            .map(|&(_, i)| i)
            .collect();
        let mut positions = Vec::new();
        for contract in contracts.into_iter().flatten() {
            if let EntryContract::Position(position) = contract {
                positions.push(position.get() as usize - 1);
            }
        }
        if positions.is_empty()
            && let [only] = unnamed[..]
        {
            positions.push(only);
        }
        (positions.into_iter())
            .filter_map(|index| config.effect_boundaries.get(index))
            .map(|boundary| format!("{}{}", boundary.name, key.target))
            .collect()
    }
}

/// One report per access, rule, and what it is of: of reports at one place of one rule that
/// stand for the same target, or for a contract report the same members, effect, or modules
/// ([`Diagnostic::reached`]), whatever contracts of a kind find them and however the
/// configuration spells them, the first is kept and stands for the contracts of all. Of the
/// reports left at a place, each member counts its sites once, under the first report of its
/// function reaching it, so a site found by contracts that report it apart counts once. A
/// `MUT201`, `MUT203`, or `MUT204` report counts the sites every contract finds at its place
/// ([`crate::mut_rules::MergedReports`]), so the most sites one of them gives a member are all
/// of them. What each contract finds by itself stays apart ([`Reached::found`]).
/// `diags` are sorted ([`heki_diagnostics::sort_diagnostics`]): the reports of one place and
/// rule are next to each other.
pub(crate) fn fold_reports(diags: &mut Vec<Diagnostic>) {
    let same_place = |a: &Diagnostic, b: &Diagnostic| {
        a.path == b.path && a.span.start == b.span.start && a.rule_code == b.rule_code
    };
    let mut out: Vec<Diagnostic> = Vec::with_capacity(diags.len());
    // Where the reports of the current place start in `out`.
    let mut start = 0;
    for mut d in diags.drain(..) {
        for r in &mut d.reached {
            let own = Tally::of(std::mem::take(&mut r.own), d.certainty);
            r.found = d.contracts.iter().map(|&of| (of, own)).collect();
        }
        if out.last().is_some_and(|last| !same_place(last, &d)) {
            count_reached_once(&mut out[start..]);
            start = out.len();
        }
        match out[start..]
            .iter_mut()
            .find(|k| k.span == d.span && same_of(k, &d))
        {
            Some(kept) => stand_for(kept, d),
            None => out.push(d),
        }
    }
    count_reached_once(&mut out[start..]);
    *diags = out;
}

/// Whether two reports of one place and rule stand for the same: the same target, or for
/// contract reports the same members, effect, or modules ([`Diagnostic::reached`]).
fn same_of(a: &Diagnostic, b: &Diagnostic) -> bool {
    let same_names = || (a.reached.iter().map(|r| &r.name)).eq(b.reached.iter().map(|r| &r.name));
    a.target == b.target || (!a.reached.is_empty() && same_names())
}

/// Let `kept` stand for the contracts of `other` too, which it replaces: the entry of a contract
/// both stand for is the kept report's, and it reaches what either reaches, each member with the
/// sites of the one that gives it more. A report of no contract adds nothing. The report names
/// each contract as broken, so it is exact only when it is for all of them.
fn stand_for(kept: &mut Diagnostic, mut other: Diagnostic) {
    let mut reached: BTreeMap<String, Reached> = BTreeMap::new();
    for r in kept.reached.drain(..).chain(other.reached) {
        reached.entry(r.name.clone()).or_default().join(&r);
    }
    kept.reached = (reached.into_iter())
        .map(|(name, r)| Reached { name, ..r })
        .collect();
    // A target two folded reports name counts as one report of it did, with the sites of the
    // one that gives it more.
    let folded = std::iter::once((other.target.to_string(), other.sites)).chain(other.folded);
    for (target, sites) in folded {
        match kept.folded.iter_mut().find(|(t, _)| *t == target) {
            Some((_, most)) => *most = (*most).max(sites),
            None if kept.target != target.as_str() => kept.folded.push((target, sites)),
            None => {}
        }
    }
    if !other.contracts.is_empty() && other.certainty != kept.certainty {
        kept.certainty = Certainty::Heuristic;
        kept.open_records.append(&mut other.open_records);
    }
    kept.contracts.append(&mut other.contracts);
    kept.contracts.sort_unstable();
    kept.contracts.dedup();
    let entries: Vec<u32> = kept.contract_entries.iter().map(|e| e.contract).collect();
    let added = other.contract_entries.into_iter();
    (kept.contract_entries).extend(added.filter(|e| !entries.contains(&e.contract)));
    kept.contract_entries.sort_unstable_by_key(|e| e.contract);
}

/// Count each member the reports of one place reach once per function, and once for each
/// contract: the first report reaching it counts the most sites any of them gives it, the others
/// none.
fn count_reached_once(reports: &mut [Diagnostic]) {
    if reports.len() < 2 {
        return;
    }
    let mut most: BTreeMap<(String, String), Reached> = BTreeMap::new();
    for d in reports.iter() {
        for r in &d.reached {
            let most = most.entry((d.qualname.clone(), r.name.clone()));
            most.or_default().join(r);
        }
    }
    for d in reports.iter_mut() {
        for r in &mut d.reached {
            // The first report reaching the member takes its count, which leaves none for the
            // others.
            let most = (most.entry((d.qualname.clone(), r.name.clone()))).or_default();
            r.sites = std::mem::take(&mut most.sites);
            for (contract, sites) in &mut r.found {
                *sites = most.found.remove(contract).unwrap_or_default();
            }
        }
    }
}

/// Mark the reports that fail the run by the configuration or that a baseline never holds, give
/// each contract report the places of its contracts, and set the final severity of each report
/// ([`crate::RuleMeta::report_severity`]). Run once the reports of a project and their tiers are
/// final: a report standing for several contracts fails the run, or stays out of a baseline,
/// when one of them says so, and points at each.
pub(crate) fn add_contract_facts(cx: &CheckContext<'_>, diags: &mut [Diagnostic]) {
    let (config, selection) = (cx.config, cx.selection);
    let kinds = HekiConfig::CONTRACT_KEYS;
    // The stance of each contract of each kind, by place in the kind's array; none for a kind
    // whose contracts all keep the defaults.
    let stances: Vec<Option<Vec<Stance>>> = (kinds.iter())
        .map(|kind| {
            Some(stances_of(config, kind))
                .filter(|s| s.iter().any(|s| s.fails || s.never_baselined))
        })
        .collect();
    for d in diags {
        d.fails_run_by_config = selection.fails_run(&d.rule_code);
        if let Some(kind) = contract_table_of_rule(&d.rule_code) {
            add_contract_stances(config, kind, &stances, d);
        }
        // A report no rule makes (a suppression comment) keeps the severity it was made with.
        if let Some(rule) = find_rule(&d.rule_code) {
            let fails = d.fails_run_by_config;
            let in_test_code = is_test_module(&cx.rel_path(&d.path), &config.test_files);
            let fail_on_exact = selection.fail_on_exact;
            d.severity =
                rule.report_severity(config, d.certainty, fails, in_test_code, fail_on_exact);
        }
    }
}

/// The facts the contracts of `kind` give the report `d` of a contract rule: whether one fails
/// the run or keeps it out of a baseline, and where they are defined.
fn add_contract_stances(
    config: &HekiConfig,
    kind: &str,
    stances: &[Option<Vec<Stance>>],
    d: &mut Diagnostic,
) {
    let k = (HekiConfig::CONTRACT_KEYS.iter())
        .position(|c| *c == kind)
        .expect("a contract kind");
    if let Some(stances) = &stances[k] {
        let of = tables_of(config, kind, d).into_iter();
        let of: Vec<Stance> = of.filter_map(|c| stances.get(c).copied()).collect();
        d.fails_run_by_config |= of.iter().any(|s| s.fails);
        d.baseline_never = of.iter().any(|s| s.never_baselined);
    }
    d.contract_locations = contract_locations(config, kind, d);
}

/// Where the configuration defines the contracts of `d`, of `kind`: each contract, then the
/// entry of its lists the access matched ([`Diagnostic::contract_entries`]), or else the one
/// whose text is the report's target, when one is.
fn contract_locations(config: &HekiConfig, kind: &str, d: &Diagnostic) -> Vec<ContractLocation> {
    let sources = &config.sources;
    let mut out = Vec::new();
    for c in tables_of(config, kind, d) {
        let Some(table) = sources.contract(kind, c) else {
            continue;
        };
        let name = name_of(config, kind, c).unwrap_or_default();
        let label = format!("{kind} contract {}", heki_env::contract_label(name));
        out.push(location(table, label));
        let matched = (d.contract_entries.iter())
            .find(|e| e.contract as usize == c)
            .map(|e| {
                let at = sources.entry_at(kind, c, e.key, e.position as usize);
                at.map(|(text, at)| (e.key, text, at))
            });
        let entry = matched.unwrap_or_else(|| sources.entry_named(kind, c, &d.target));
        if let Some((key, text, at)) = entry {
            let group = (at.place.group.as_ref())
                .map_or_else(String::new, |g| format!(" from group `{g}`"));
            let reason = at.place.reason_suffix();
            let message = format!("`{key}` entry `{text}`{group}{reason}");
            out.push(location(at, message));
        }
    }
    out
}

fn location(at: &DefinedAt, message: String) -> ContractLocation {
    ContractLocation {
        path: at.path.clone(),
        line: at.place.line,
        column: at.column,
        message,
    }
}
