//! How many places each contract of a run checked (`heki inspect --contracts`): those heki tied
//! to it, those it could not tie, and those the contract reports.
//!
//! No rule counts apart from its reports. A place is one an owner contract reports when it allows
//! nobody, also where the report of a setter answers for it, one an `invalidation` contract reports
//! when nothing announces it either, and one heki cannot tie is one a contract reports with
//! `unresolved = "report"`: the rules run again with the contracts changed so, and note the sites
//! each report stands for. An import boundary notes each import as it comes to a verdict on it
//! ([`JudgedImports`]), an effect boundary the calls it searches, and `readonly-returns` the calls
//! of a producer.
//!
//! The contracts of a table with a name count as the table: a place two of them check is one.

use crate::allowance_uses::{AllowanceUses, contracts};
use crate::imp_rules::{UnjudgedImporters, unjudged_importers};
use crate::mut_rules::SiteId;
use crate::project::{Facts, IndexFacts, Indexed};
use crate::{CheckContext, RuleConfigError, contract_table_of_rule};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::ProjectIndex;
use heki_env::{ConfigSources, HekiConfig};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The rules reporting the places of each kind counted, with those reporting what heki cannot
/// tie to its contracts, where a rule does: `EFF201` reports both.
const RULES: [(&str, Option<&str>); 7] = [
    ("MUT201", Some("MUT205")),
    ("MUT203", Some("MUT206")),
    ("MUT204", Some("MUT207")),
    ("IMP201", Some("IMP202")),
    ("EFF201", Some("EFF201")),
    ("MUT208", None),
    ("MUT202", None),
];

/// The places noted without a report, by rule, table, and whether heki cannot tell what they do.
type NotedPlaces = FxHashMap<(&'static str, u32, bool), FxHashSet<SiteId>>;

/// The sites the reports of a run stand for, by report, and what each `import-boundaries` table
/// judged, by its position among those written.
#[derive(Debug, Default)]
pub(crate) struct SiteNotes {
    reports: Mutex<Vec<Noted>>,
    places: Mutex<NotedPlaces>,
    imports: Mutex<FxHashMap<usize, JudgedImports>>,
}

/// What an `import-boundaries` table judged, by the number of each module in the import graph.
#[derive(Debug, Default)]
pub(crate) struct JudgedImports {
    pub importers: FxHashSet<u32>,
    /// The imports of the importers it came to a verdict on.
    pub checked: FxHashSet<(u32, Span)>,
    /// Those that may load a module it does not allow.
    pub unresolved: FxHashSet<(u32, Span)>,
}

/// The sites one report stands for, with the tables whose contracts report them.
#[derive(Debug)]
struct Noted {
    rule: String,
    path: PathBuf,
    span: Span,
    tables: Vec<u32>,
    sites: Arc<BTreeSet<SiteId>>,
}

impl SiteNotes {
    /// Note `noted`.
    fn add(&self, noted: Noted) {
        let mut all = self.reports.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(noted);
    }

    /// Add to what `table` of the import boundaries judged.
    pub(crate) fn with_imports(&self, table: usize, add: impl FnOnce(&mut JudgedImports)) {
        let mut all = self.imports.lock().unwrap_or_else(PoisonError::into_inner);
        add(all.entry(table).or_default());
    }

    /// A number of what each import boundary judged, under `rule`.
    fn imports(&self, rule: &str, number: impl Fn(&JudgedImports) -> usize) -> Counted {
        let all = self.imports.lock().unwrap_or_else(PoisonError::into_inner);
        (all.iter())
            .map(|(&table, judged)| ((rule.to_owned(), table as u32), number(judged) as u64))
            .collect()
    }

    /// The number of distinct sites of the reports `counts` takes, by rule and table, with the
    /// places noted without one that are `open` or not (`None`: neither).
    fn by_table(&self, counts: impl Fn(&Noted) -> bool, open: Option<bool>) -> Counted {
        let all = self.reports.lock().unwrap_or_else(PoisonError::into_inner);
        let places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let mut sites: FxHashMap<(&str, u32), FxHashSet<&SiteId>> = FxHashMap::default();
        // The reports standing for one set of sites share it.
        let mut counted = FxHashSet::default();
        for noted in all.iter().filter(|n| counts(n)) {
            for &table in &noted.tables {
                let key = (noted.rule.as_str(), table);
                if counted.insert((key, Arc::as_ptr(&noted.sites))) {
                    sites.entry(key).or_default().extend(&*noted.sites);
                }
            }
        }
        for (&(rule, table, _), noted) in places.iter().filter(|(k, _)| Some(k.2) == open) {
            sites.entry((rule, table)).or_default().extend(noted);
        }
        (sites.into_iter())
            .map(|((rule, table), sites)| ((rule.to_owned(), table), sites.len() as u64))
            .collect()
    }
}

/// A number of each table, by a rule of its kind and its position among those written.
type Counted = FxHashMap<(String, u32), u64>;

/// The tables whose contracts `d` names.
fn tables<'d>(sources: &'d ConfigSources, d: &'d Diagnostic) -> impl Iterator<Item = u32> + 'd {
    let kind = contract_table_of_rule(&d.rule_code).unwrap_or_default();
    (d.contracts.iter()).map(move |&contract| sources.written(kind, contract as usize) as u32)
}

/// The notes of the reports one rule makes, where the run counts sites.
pub(crate) struct Noting<'n> {
    notes: &'n SiteNotes,
    sources: &'n ConfigSources,
    /// The sites noted so far, by the number the rule gives equal ones.
    sets: FxHashMap<usize, Arc<BTreeSet<SiteId>>>,
}

impl<'n> Noting<'n> {
    pub(crate) fn of(cx: &CheckContext<'n>) -> Option<Self> {
        Some(Self {
            notes: cx.allowance_uses?.site_notes()?,
            sources: &cx.config.sources,
            sets: FxHashMap::default(),
        })
    }

    /// Note that `d` stands for `sites`, which the rule numbers `set`. They are `apart` where the
    /// index links their function to another file, which has its own sites at their places.
    pub(crate) fn note_sites_of(
        &mut self,
        (set, apart): (usize, bool),
        d: &Diagnostic,
        sites: impl FnOnce() -> BTreeSet<SiteId>,
    ) {
        if apart {
            let here = |(by, at)| (format!("{}:{by}", d.path.display()), at);
            return self.note_report(d, Arc::new(sites().into_iter().map(here).collect()));
        }
        let sites = self.sets.entry(set).or_insert_with(|| Arc::new(sites()));
        let sites = Arc::clone(sites);
        self.note_report(d, sites);
    }

    /// Note that `d` stands for `sites`.
    pub(crate) fn note_report(&self, d: &Diagnostic, sites: Arc<BTreeSet<SiteId>>) {
        self.notes.add(Noted {
            rule: d.rule_code.clone(),
            path: d.path.clone(),
            span: d.span,
            tables: tables(self.sources, d).collect(),
            sites,
        });
    }

    /// Note the places `sites` that `rule` judges for its contract at `contract`, whatever it
    /// reports, or, when `open`, those it cannot judge.
    pub(crate) fn note_places(
        &self,
        (rule, contract): (&'static str, usize),
        open: bool,
        sites: impl IntoIterator<Item = SiteId>,
    ) {
        let kind = contract_table_of_rule(rule).unwrap_or_default();
        let table = self.sources.written(kind, contract) as u32;
        let mut all = (self.notes.places.lock()).unwrap_or_else(PoisonError::into_inner);
        all.entry((rule, table, open)).or_default().extend(sites);
    }
}

/// How many places a contract checked. None for a number no rule of the run gives.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Places {
    /// Those heki tied to the contract and judged.
    pub checked: Option<u64>,
    /// Those that may be of the contract, which heki cannot tell.
    pub unresolved: Option<u64>,
    /// Those the contract reports.
    pub violations: Option<u64>,
    /// The modules whose imports an import boundary judges.
    pub importers: Option<u64>,
}

/// The places each contract table of a run checked, by its kind and its position among those
/// written of the kind.
#[derive(Debug, Default)]
pub struct ContractSites {
    counted: FxHashMap<(&'static str, usize), Places>,
    /// The numbers of a table no rule noted a place of, by kind.
    none_noted: FxHashMap<&'static str, Places>,
}

impl ContractSites {
    pub fn of(&self, (kind, table): (&'static str, usize)) -> Places {
        let counted = self.counted.get(&(kind, table));
        (counted.or_else(|| self.none_noted.get(kind)).copied()).unwrap_or_default()
    }

    /// Write each of `counts` into the number of the table that `of` picks, where the rules of the
    /// run give it.
    fn write(&mut self, counts: Counted, of: impl Fn(&mut Places) -> &mut Option<u64>) {
        for ((rule, table), count) in counts {
            let kind = contract_table_of_rule(&rule).expect("a contract rule noted the sites");
            let none = self.none_noted[kind];
            let places = (self.counted.entry((kind, table as usize))).or_insert(none);
            if let Some(number) = of(places) {
                *number = count;
            }
        }
    }
}

/// `config` with contracts that allow nobody, and judge whom they judge: such an owner contract
/// reports every place it checks, and an `invalidation` contract without an invalidator does. An
/// effect boundary keeps its `allow-calls`, which its search does not enter.
pub fn allowing_nobody(config: &HekiConfig) -> HekiConfig {
    let mut config = config.clone();
    for r in &mut config.write_owners {
        r.allowed_writers.clear();
        r.forbidden_writers.clear();
        r.allowed_protocols.clear();
        (r.own_receiver, r.guarded_by) = (None, None);
    }
    for r in &mut config.read_owners {
        r.allowed_readers.clear();
        r.forbidden_readers.clear();
        r.allowed_protocols.clear();
        (r.own_receiver, r.guarded_by) = (None, None);
    }
    for r in &mut config.call_owners {
        r.allowed_callers.clear();
        r.forbidden_callers.clear();
        r.allowed_protocols.clear();
        r.own_receiver = None;
    }
    for r in &mut config.effect_boundaries {
        r.allow_writes.clear();
        r.allow_reads.clear();
    }
    for r in &mut config.invalidation {
        r.invalidators.clear();
        r.allowed_writers.clear();
    }
    config
}

/// `config` with contracts that report every place heki cannot tie to them.
pub(crate) fn reporting_unresolved(config: &HekiConfig) -> HekiConfig {
    let mut config = config.clone();
    let writes = config.write_owners.iter_mut().map(|r| &mut r.unresolved);
    let reads = config.read_owners.iter_mut().map(|r| &mut r.unresolved);
    let calls = config.call_owners.iter_mut().map(|r| &mut r.unresolved);
    let imports = (config.import_boundaries.iter_mut()).map(|r| &mut r.unresolved);
    let effects = (config.effect_boundaries.iter_mut()).map(|r| &mut r.unresolved);
    for unresolved in (writes.chain(reads).chain(calls)).chain(imports.chain(effects)) {
        *unresolved = Some("report".to_owned());
    }
    config
}

impl Indexed {
    /// The places the contracts checked in a run over the whole project, whose index holds what
    /// the rules read of them ([`crate::project::Facts::Contracts`]). The run marks the entries of
    /// every contract.
    pub fn contract_sites(&mut self) -> Result<ContractSites, RuleConfigError> {
        let config = &self.project.env.cfg;
        self.allowance_uses = Some(AllowanceUses::of_every_contract(config, &self.selection));
        let mut out = ContractSites::default();
        for (tied, untied) in RULES {
            let kind = contract_table_of_rule(tied).expect("a contract rule");
            let runs = |rule: &str| self.selection.is_enabled(rule).then_some(0);
            let none = Places {
                checked: runs(tied),
                unresolved: untied.and_then(runs),
                violations: runs(tied),
                importers: (runs(tied).or(untied.and_then(runs))).filter(|_| tied == "IMP201"),
            };
            out.none_noted.insert(kind, none);
        }
        if contracts(config).is_empty() {
            return Ok(out);
        }
        let (reported, _) = self.diagnose()?;
        out.write(self.reported_sites(&reported), |p| &mut p.violations);
        let notes = self.allowance_uses.as_ref().and_then(|u| u.site_notes());
        let notes = notes.expect("a run that counts places notes them");
        let judged = |number: fn(&JudgedImports) -> usize| notes.imports("IMP201", number);
        out.write(judged(|j| j.importers.len()), |p| &mut p.importers);
        out.write(judged(|j| j.checked.len()), |p| &mut p.checked);
        let nobody = allowing_nobody(config);
        let tied = ["MUT201", "MUT203", "MUT204", "EFF201", "MUT202"];
        let tied = self.noted((&nobody, &self.index), &tied, false)?;
        out.write(tied, |p| &mut p.checked);
        if !config.invalidation.is_empty() && self.selection.is_enabled("MUT208") {
            // The summaries hold which writes are announced.
            let (kb, selection) = (&self.project.env.kb, self.selection.only(&["MUT208"]));
            let facts = IndexFacts::of(Facts::Check, &nobody, kb, &selection, None)?;
            let index = self.project.index(facts);
            let writes = self.noted((&nobody, &index), &["MUT208"], false)?;
            out.write(writes, |p| &mut p.checked);
        }
        let untied: Vec<&str> = RULES.iter().filter_map(|(_, untied)| *untied).collect();
        let reporting = reporting_unresolved(config);
        let untied = self.noted((&reporting, &self.index), &untied, true)?;
        out.write(untied, |p| &mut p.unresolved);
        Ok(out)
    }

    /// The importers that a run of [`Self::contract_sites`] left: the one that counts what heki
    /// cannot resolve takes the steps of the other and more, so it leaves those the other left.
    pub fn uncounted_importers(&self) -> Result<Vec<UnjudgedImporters>, RuleConfigError> {
        let (index, decls, selection) = (&self.index, &self.decls, &self.selection);
        let env = &self.project.env;
        let (kb, soundness) = (&env.kb, &env.soundness_kb);
        let reporting = (selection.is_enabled("IMP202")).then(|| reporting_unresolved(&env.cfg));
        let config = reporting.as_ref().unwrap_or(&env.cfg);
        let cx = CheckContext::of_declarations(config, kb, soundness, index, decls, selection);
        unjudged_importers(&cx)
    }

    /// The sites of the reports `reported`, which a run noting them made and no comment
    /// suppresses. A report of an import is one site.
    fn reported_sites(&self, reported: &[Diagnostic]) -> Counted {
        let left: FxHashSet<(&str, &Path, Span)> = (reported.iter())
            .map(|d| (d.rule_code.as_str(), d.path.as_path(), d.span))
            .collect();
        let notes = self.allowance_uses.as_ref().and_then(|u| u.site_notes());
        let mut out = notes.map_or_else(FxHashMap::default, |notes| {
            let of = |n: &Noted| left.contains(&(n.rule.as_str(), n.path.as_path(), n.span));
            notes.by_table(of, None)
        });
        let sources = &self.project.env.cfg.sources;
        let imports = reported.iter().filter(|d| d.rule_code == "IMP201");
        let broken: FxHashSet<(u32, &Path, Span)> = imports
            .flat_map(|d| tables(sources, d).map(|table| (table, d.path.as_path(), d.span)))
            .collect();
        for (table, ..) in broken {
            *out.entry(("IMP201".to_owned(), table)).or_default() += 1;
        }
        out.retain(|(rule, _), _| RULES.iter().any(|(tied, _)| tied == rule));
        out
    }

    /// The sites those of `rules` this run selects note over `index` with the contracts of
    /// `config`: the ones they judge, or, when `open`, the ones heki cannot tie to a contract.
    fn noted(
        &self,
        (config, index): (&HekiConfig, &ProjectIndex),
        rules: &[&str],
        open: bool,
    ) -> Result<Counted, RuleConfigError> {
        let uses = AllowanceUses::noting_sites();
        let run = (config, &self.selection.only(rules));
        let units = self.project.units();
        self.reports_with(run, index, (Some(&uses), None), &units, false)?;
        let notes = uses.site_notes().expect("the run notes its sites");
        // `EFF201` notes what it cannot judge apart from its reports.
        let mut out = notes.by_table(|n| !(open && n.rule == "EFF201"), Some(open));
        out.extend(notes.imports("IMP202", |j| j.unresolved.len()));
        Ok(out)
    }
}
