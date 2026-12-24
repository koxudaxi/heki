//! How many places each contract of a run checked (`heki inspect --contracts`): those heki tied
//! to it, those it could not tie, and those the contract reports.
//!
//! No rule counts apart from its reports. A place is one an owner contract reports when it allows
//! nobody, and one heki cannot tie is one it reports with `unresolved = "report"`: the rules run
//! again with the contracts changed so, and note the sites each report stands for. An import
//! boundary notes each import as it comes to a verdict on it ([`JudgedImports`]).
//!
//! The contracts of a table with a name count as the table: a place two of them check is one.

use crate::allowance_uses::AllowanceUses;
use crate::imp_rules::{UnjudgedImporters, unjudged_importers};
use crate::mut_rules::SiteId;
use crate::project::Indexed;
use crate::{CheckContext, RuleConfigError, contract_table_of_rule};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_env::{ConfigSources, HekiConfig};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The rules reporting the places of each kind counted, with those reporting what heki cannot
/// tie to its contracts.
const RULES: [(&str, &str); 4] = [
    ("MUT201", "MUT205"),
    ("MUT203", "MUT206"),
    ("MUT204", "MUT207"),
    ("IMP201", "IMP202"),
];

/// The sites the reports of a run stand for, by report, and what each `import-boundaries` table
/// judged, by its position among those written.
#[derive(Debug, Default)]
pub(crate) struct SiteNotes {
    reports: Mutex<Vec<Noted>>,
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

    /// The number of distinct sites of the reports `counts` takes, by rule and table.
    fn by_table(&self, counts: impl Fn(&Noted) -> bool) -> Counted {
        let all = self.reports.lock().unwrap_or_else(PoisonError::into_inner);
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

    /// Note that `d` stands for `sites`, which the rule numbers `set`.
    pub(crate) fn note_sites_of(
        &mut self,
        set: usize,
        d: &Diagnostic,
        sites: impl FnOnce() -> BTreeSet<SiteId>,
    ) {
        let sites = self.sets.entry(set).or_insert_with(|| Arc::new(sites()));
        self.notes.add(Noted {
            rule: d.rule_code.clone(),
            path: d.path.clone(),
            span: d.span,
            tables: tables(self.sources, d).collect(),
            sites: Arc::clone(sites),
        });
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
    pub(crate) fn of(&self, (kind, table): (&'static str, usize)) -> Places {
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

/// `config` with owner contracts that allow nobody, and judge whom they judge: such a contract
/// reports every place it checks.
fn allowing_nobody(config: &HekiConfig) -> HekiConfig {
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
    config
}

/// `config` with contracts that report every place heki cannot tie to them.
pub(crate) fn reporting_unresolved(config: &HekiConfig) -> HekiConfig {
    let mut config = config.clone();
    let writes = config.write_owners.iter_mut().map(|r| &mut r.unresolved);
    let reads = config.read_owners.iter_mut().map(|r| &mut r.unresolved);
    let calls = config.call_owners.iter_mut().map(|r| &mut r.unresolved);
    let imports = (config.import_boundaries.iter_mut()).map(|r| &mut r.unresolved);
    for unresolved in writes.chain(reads).chain(calls).chain(imports) {
        *unresolved = Some("report".to_owned());
    }
    config
}

impl Indexed {
    /// The places the contracts checked in a run over the whole project, whose index holds what
    /// the rules read of them ([`crate::project::Facts::Contracts`]). The run marks in
    /// `allowance_uses`, those of [`AllowanceUses::of_every_contract`].
    pub fn contract_sites(&self) -> Result<ContractSites, RuleConfigError> {
        let config = &self.project.env.cfg;
        let mut out = ContractSites::default();
        for (tied, untied) in RULES {
            let kind = contract_table_of_rule(tied).expect("a contract rule");
            let runs = |rule: &str| self.selection.is_enabled(rule).then_some(0);
            let none = Places {
                checked: runs(tied),
                unresolved: runs(untied),
                violations: runs(tied),
                importers: (runs(tied).or(runs(untied))).filter(|_| tied == "IMP201"),
            };
            out.none_noted.insert(kind, none);
        }
        let counted = !(config.write_owners.is_empty()
            && config.read_owners.is_empty()
            && config.call_owners.is_empty()
            && config.import_boundaries.is_empty());
        if !counted {
            if (self.allowance_uses.as_ref()).is_some_and(AllowanceUses::has_entries) {
                self.diagnose()?;
            }
            return Ok(out);
        }
        let (reported, _) = self.diagnose()?;
        out.write(self.reported_sites(&reported), |p| &mut p.violations);
        if let Some(notes) = self.allowance_uses.as_ref().and_then(|u| u.site_notes()) {
            let judged = |number: fn(&JudgedImports) -> usize| notes.imports("IMP201", number);
            out.write(judged(|j| j.importers.len()), |p| &mut p.importers);
            out.write(judged(|j| j.checked.len()), |p| &mut p.checked);
        }
        let tied = self.noted(&allowing_nobody(config), &["MUT201", "MUT203", "MUT204"])?;
        out.write(tied, |p| &mut p.checked);
        let untied = RULES.map(|(_, untied)| untied);
        let untied = self.noted(&reporting_unresolved(config), &untied)?;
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
            notes.by_table(|n| left.contains(&(n.rule.as_str(), n.path.as_path(), n.span)))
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

    /// The sites the reports of those of `rules` this run selects stand for, with the contracts
    /// of `config`.
    fn noted(&self, config: &HekiConfig, rules: &[&str]) -> Result<Counted, RuleConfigError> {
        let uses = AllowanceUses::noting_sites();
        let run = (config, &self.selection.only(rules));
        let units = self.project.units();
        self.reports_with(run, &self.index, (Some(&uses), None), &units, false)?;
        let notes = uses.site_notes().expect("the run notes its sites");
        let mut out = notes.by_table(|_| true);
        out.extend(notes.imports("IMP202", |j| j.unresolved.len()));
        Ok(out)
    }
}
