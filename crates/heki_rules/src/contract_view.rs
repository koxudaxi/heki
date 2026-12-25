//! `heki inspect --contracts`: every contract of the configuration with the entries of its
//! allowing keys, counted by what they name, and the entries that allowed no access in a run
//! over the whole project, that name nothing, or whose code another entry of their list names
//! too, the old violations of each contract a Ratchet baseline records, and the value each key
//! of a `<kind>-defaults` table gives the tables that leave it out.

mod coverage;
pub(crate) mod sites;
pub use crate::gates::reported_contracts;
pub use sites::{ContractSites, allowing_nobody};

use crate::allowance_uses::{AllowanceUses, Allowing, Contract, contracts};
use crate::imp_rules::layers::Layers;
use crate::mut_rules::{FunctionMatcher, Overrides};
use crate::patterns::ProjectModules;
use crate::project::ProjectEnv;
use crate::selection::RuleSelection;
use crate::unmatched::{UnmatchedEntry, matched_definitions};
use crate::{CheckContext, RuleConfigError, contract_table_of_rule, has_glob_syntax};
use heki_diagnostics::{
    BaselineVersion, Cell, EntryContract, RatchetBaseline, ReportContract, Stylesheet,
    WrittenContract,
};
use heki_effect::{FuncKey, ProjectDecls, ProjectIndex};
use heki_env::{
    AttributeEntry, ClassEntry, EntryPlace, FunctionEntry, HekiConfig, ImportBoundaryRule,
    ImportExclusion, TESTS,
};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

/// The version of [`ContractsReport`], which changes when a field is removed or changes meaning.
pub const CONTRACTS_VERSION: u32 = 1;

/// The modules in no layer a report names.
const MAX_NAMED_MODULES: usize = 3;

/// The contracts the text table shows, those with the most allowing entries first.
const MAX_TABLE_ROWS: usize = 20;

/// The entries the text lists under one contract.
const MAX_LISTED_ENTRIES: usize = 10;

/// The rows of "Modules named one function at a time", and the functions of one module a list
/// must name one at a time to be among them.
const MAX_MODULE_ROWS: usize = 5;
const MIN_NAMED_OF_MODULE: u64 = 3;

/// What `heki inspect --contracts --output-format json` prints.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractsReport {
    /// The version of this object: 1.
    #[schemars(extend("const" = 1))]
    pub version: u32,
    /// The main configuration file, relative to the project root when it is below it. None when
    /// the project has none.
    pub config: Option<String>,
    /// Whether the run analyzed every Python file of the project. Only such a run judges which
    /// entries allow nothing and which another entry covers, and which name nothing unless
    /// `unmatched-contract-entries` is set.
    pub whole_project: bool,
    /// The Ratchet baseline the run reads (`--baseline`, or `baseline` of the configuration);
    /// none without one.
    pub baseline: Option<BaselineFile>,
    /// The counts of every contract.
    pub total: Total,
    /// Every contract table, by kind (`write-owners`, `read-owners`, `call-owners`,
    /// `import-boundaries`, `invalidation`, `effect-boundaries`, `readonly-returns`), then in
    /// configuration order.
    pub contracts: Vec<ContractReport>,
    /// Every `<kind>-defaults` table, by kind as `contracts`, then in file order.
    pub defaults: Vec<DefaultsReport>,
}

/// A `<kind>-defaults` table: the keys it sets, whose values the tables of its kind that leave a
/// key out take. A table takes a key from its own file's defaults table first, then from the main
/// file's.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct DefaultsReport {
    /// The kind of its tables (`call-owners`).
    pub kind: &'static str,
    /// Where it is defined.
    pub at: Option<EntryPlace>,
    /// The tables of the kind it is for: those of its file, and for the main file's table every
    /// table of the kind.
    pub tables: u64,
    /// Each key it sets, by name.
    pub keys: Vec<DefaultKey>,
}

/// A key of a `<kind>-defaults` table, with the values of the tables that take it from there when
/// they leave it out.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct DefaultKey {
    /// The key (`subclasses`).
    pub key: String,
    /// Its value, as JSON.
    pub value: serde_json::Value,
    /// The tables of the kind that take the key from this table when they leave it out.
    pub tables: u64,
    /// Of those, the tables whose value is this one, left out or written.
    pub take: u64,
    /// The other values those tables set, each with the number of tables setting it, the most
    /// first.
    pub others: Vec<OtherValue>,
}

/// A value of a key that tables set in place of their defaults table's.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OtherValue {
    /// The value, as JSON.
    pub value: serde_json::Value,
    /// The tables setting it.
    pub tables: u64,
}

/// The Ratchet baseline a run reads.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BaselineFile {
    /// The file, as reports print paths.
    pub path: String,
    /// Its `version`. Only version 7 and later name the contracts of entries, which
    /// `baseline_sites` counts.
    pub version: u32,
}

/// The counts of every contract.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Total {
    /// The contract tables.
    pub tables: u64,
    #[serde(flatten)]
    pub counts: Counts,
}

/// The entries of the allowing keys of contracts, counted. A count of judged entries is none
/// when no contract it sums is judged. A total sums the contracts judged.
#[derive(Debug, Default, Clone, Copy, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Counts {
    /// The entries of the allowing keys (`allowed-writers`, `allowed-readers`,
    /// `allowed-callers`, `allowed-protocols`, `allow-imports`, the `exclude` of an import
    /// boundary, `allow-calls`, `allow-writes`, `allow-reads`), with groups, included files, and
    /// defaults tables written out.
    pub allowing: u64,
    /// The entries naming a module or a package (`pkg.*`).
    pub modules: u64,
    /// The entries naming one function, method, class, or attribute.
    pub named: u64,
    /// The other entries: globs (`Store.*`) and tables.
    pub patterns: u64,
    /// The entries that allowed no access in the run, as `unused-allowances` judges them. None
    /// in a run over part of the project, and for a contract whose rule does not run.
    pub allow_nothing: Option<u64>,
    /// The entries that name nothing in the analyzed files, as `unmatched-contract-entries`
    /// judges them. None in a run over part of the project without that key, and for a contract
    /// whose rules do not run.
    pub name_nothing: Option<u64>,
    /// The entries of a list of the code an access is judged in (`allowed-writers`,
    /// `allowed-readers`, `allowed-callers`) whose every function, class body, and module body
    /// another entry of the same list names. None in a run over part of the project, and for a
    /// contract without such a list (`allow-calls` also names functions outside the project).
    pub covered: Option<u64>,
    /// The definitions the contract guards or judges in the analyzed files: the attributes, items,
    /// and module names the `targets` of `write-owners` and `read-owners` name, the functions and
    /// classes those of `call-owners` name, under the name of a subclass or of a module importing
    /// them too (each with the names outside the project the files use), and the modules whose
    /// imports an import boundary judges. None in a run over part of the project, for a contract
    /// whose rules do not run, and for the other kinds.
    pub matched_definitions: Option<u64>,
    /// The places heki tied to the contract and judged, allowed ones too: the writes, reads, and
    /// calls of its targets, the import statements it came to a verdict on, the calls and the
    /// changes it reports of what a `readonly-returns` producer returns, and in the code an effect
    /// boundary reaches the calls of project functions and of those heki knows an effect of, with
    /// the calls, writes, and reads the boundary names. A write constructing its object that
    /// `fresh-objects` allows, a class's own initialization, and an import of a module the project
    /// does not have by a contract that forbids none are not counted, nor is a place in a file
    /// whose per-file ignores name the rule. None in a run over part of the project, and for a
    /// contract whose rule (`MUT201`, `MUT202`, `MUT203`, `MUT204`, `MUT208`, `EFF201`, `IMP201`)
    /// does not run.
    pub checked_sites: Option<u64>,
    /// The places that may be of the contract, where heki cannot tell the type of the object, or
    /// the module an import loads, with `reach` also further along the chain, or what an effect
    /// boundary cannot judge: those of code the contract does not allow, whatever its `unresolved`
    /// says. None in a run over part of the project, for a contract whose rule (`MUT205`,
    /// `MUT206`, `MUT207`, `IMP202`, `EFF201`) does not run, and for `invalidation` and
    /// `readonly-returns`.
    pub unresolved_sites: Option<u64>,
    /// The checked places the contract reports, those of the baseline too, without those a comment
    /// suppresses. None as `checked_sites`.
    pub violations: Option<u64>,
    /// The violation sites of the contract that the baseline records. None without a baseline,
    /// or with one before version 7.
    pub baseline_sites: Option<u64>,
}

/// One contract table.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractReport {
    /// The contract's kind, the table it is written in (`write-owners`).
    pub kind: &'static str,
    /// Its `name`, or the name heki gives a contract without one.
    pub name: String,
    /// Where its table is defined.
    pub at: Option<EntryPlace>,
    /// Its `message`, the help of its reports. Left out when unset, as the three below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Its `rationale`: why it exists and what may change it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    /// Its `owner`: whom to ask about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Its `test-message`, the help of its reports in test code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_message: Option<String>,
    #[serde(flatten)]
    pub counts: Counts,
    /// The names its patterns hold (`domain` of `{domain}`), in order. Left out, as `instances`, of
    /// a table without one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// The contracts it stands for, one for each value of its names, sorted by them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<Vec<InstanceReport>>,
    /// Each entry of its allowing keys, by key, each key's entries in list order.
    pub entries: Vec<EntryReport>,
    /// The modules whose functions and methods its list of code names one at a time (`named`
    /// entries), the most first.
    pub named_by_module: Vec<ModuleNamed>,
    /// The layers of an import boundary with `layers`, the top one first. Left out of the others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LayerReport>,
    /// The entries of an import boundary with `independent`, in their order. Left out of the
    /// others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub independent: Vec<LayerReport>,
    /// The modules of the project in none of `layers` or `independent`, which the contract does
    /// not judge. Left out when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_no_layer: Option<InNoLayer>,
}

/// One contract of a table with names.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct InstanceReport {
    /// The value of each name.
    pub values: BTreeMap<String, String>,
}

/// A layer or independent entry of an import boundary.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct LayerReport {
    /// The entry of `layers` or `independent`: a pattern, or a table in its inline form.
    pub entry: String,
    /// The modules of the project it names.
    pub modules: u64,
}

/// The modules that no layer, or no independent entry, names.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct InNoLayer {
    /// How many modules.
    pub modules: u64,
    /// The first of them by name, at most three.
    pub examples: Vec<String>,
}

/// One entry of an allowing key.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EntryReport {
    /// The key holding it (`allowed-writers`).
    pub key: &'static str,
    /// The entry as written out of its group: a pattern, or a table in its inline form.
    pub entry: String,
    /// Where the entry is written: its table, or the group it comes from, with the group's
    /// reason.
    pub at: Option<EntryPlace>,
    /// What it is counted as: `module`, `named`, or `pattern`.
    pub granularity: Granularity,
    /// Whether it allowed an access in the run, as `unused-allowances` judges it. None when the
    /// run does not judge its contract.
    pub used: Option<bool>,
    /// False when it names nothing in the analyzed files, as `unmatched-contract-entries` judges
    /// it (an entry naming code outside the project by its full name is not judged, and is
    /// true). None when the run does not judge its contract.
    pub matches: Option<bool>,
    /// The entry of the same list that names everything it names. Left out when none does,
    /// and when the run does not judge it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
    /// For an entry of a list of code that names a package of the project by its dotted name and
    /// allows nothing: the glob naming the package and the modules below it (`pkg.*`). The entry
    /// names only the code of the package's `__init__.py`. Left out otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_glob: Option<String>,
}

/// What an allowing entry names, as the counts `modules`, `named`, and `patterns` count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Granularity {
    /// A module or a package (`pkg.*`).
    Module,
    /// One function, method, class, or attribute.
    Named,
    /// Another glob, or a table.
    Pattern,
}

impl Granularity {
    fn word(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Named => "named",
            Self::Pattern => "pattern",
        }
    }
}

/// The functions and methods of one module a list of code names one at a time.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ModuleNamed {
    /// The module, by its dotted name.
    pub module: String,
    /// The functions and methods of the module that `named` entries of the list name.
    pub named: u64,
    /// The functions and methods the module defines (not those nested in a function).
    pub functions: u64,
}

/// What a run found about the entries of the contracts, besides what the configuration and
/// the analysis say.
pub struct Judged<'r> {
    /// The marks the rules made, in a run over the whole project that judges them
    /// ([`AllowanceUses::of_every_contract`]).
    pub uses: Option<&'r AllowanceUses>,
    /// The places the contracts checked, in a run over the whole project.
    pub sites: Option<&'r ContractSites>,
    /// The entries that name nothing, in a run that judges them.
    pub unmatched: Option<&'r [UnmatchedEntry]>,
    /// Whether the run analyzed every Python file of the project.
    pub whole_project: bool,
    /// The baseline, with its path as reports print paths.
    pub baseline: Option<(String, &'r RatchetBaseline)>,
    /// The main configuration file, as reports print paths.
    pub config_file: Option<String>,
}

/// The report of the contracts of `env`'s configuration over `index` (whose declarations are
/// `decls`), with what `judged` found.
pub fn contracts_report(
    env: &ProjectEnv,
    (index, decls): (&ProjectIndex, &ProjectDecls),
    selection: &RuleSelection,
    judged: &Judged<'_>,
) -> Result<ContractsReport, RuleConfigError> {
    let config = &env.cfg;
    let (kb, soundness) = (&env.kb, &env.soundness_kb);
    let cx = CheckContext::of_declarations(config, kb, soundness, index, decls, selection);
    let code = ProjectCode::new(&cx);
    let unmatched = judged.unmatched.map(unmatched_names);
    let (written, made) = (config.as_written(), contracts(config));
    let all = contracts(written);
    let definitions = (judged.sites.map(|_| matched_definitions(&cx))).transpose()?;
    let sites = judged
        .baseline
        .as_ref()
        .and_then(|(_, b)| baseline_sites(b, &all));
    let mut report = Vec::with_capacity(all.len());
    let mut enclosed = Enclosed::default();
    for contract in &all {
        let kind = contract.kind.kind;
        let range = config.sources.made_of(kind, contract.index);
        let mut of_table: Vec<&Contract<'_>> = (made.iter())
            .filter(|c| c.kind.kind == kind && range.contains(&c.index))
            .collect();
        // A table that stands for no contract names no code.
        let names_none = of_table.is_empty();
        of_table.extend(names_none.then_some(contract));
        let place = contract.place(written);
        // A kind without allowing keys (`readonly-returns`) has nothing to judge.
        let has_keys = !contract.kind.keys.is_empty();
        let names_judged =
            has_keys && crate::unchecked::runs(written, kind, contract.index, selection);
        let unmatched = unmatched.as_ref().filter(|_| names_judged);
        // An `allow-calls` entry also names functions outside the project, which heki does not
        // list: whether another entry covers it is not known.
        let callees = kind == "effect-boundaries";
        let lists_code = (contract.lists.iter()).any(|l| matches!(l, Allowing::Code(..)));
        // A run over the whole project judges every contract whose rule runs, as
        // [`AllowanceUses::of_every_contract`] does.
        let columns = Columns {
            allow_nothing: has_keys
                && judged.whole_project
                && selection.is_enabled(contract.kind.rule),
            name_nothing: unmatched.is_some(),
            covered: lists_code && judged.whole_project && !callees,
        };
        let mut lists = Vec::new();
        for own in of_table {
            let own_lists = own.lists.iter().zip(&contract.lists);
            for (&key, (&list, as_written)) in contract.kind.keys.iter().zip(own_lists) {
                let uses = (judged.uses.filter(|_| !names_none))
                    .and_then(|u| u.uses_of(kind, own.index, key));
                let code_list = match list {
                    Allowing::Code(entries, _) if names_none => {
                        Some(vec![Vec::new(); entries.len()])
                    }
                    Allowing::Code(entries, context) => {
                        Some(enclosed.of(&cx, &code, (entries, context), kind)?)
                    }
                    _ => None,
                };
                let texts = list.texts().into_iter().zip(as_written.texts());
                let entries: Vec<EntryReport> = (texts.enumerate())
                    .map(|(position, (text, written))| {
                        let used = uses.as_ref().and_then(|u| u.get(position).copied());
                        EntryReport {
                            key,
                            entry: written.to_owned(),
                            at: place.entry(contract, key, position),
                            granularity: granularity(&code, list, position, code_list.as_deref()),
                            used,
                            matches: unmatched
                                .map(|u| !u.contains(&(kind, key, written, contract.name))),
                            covered_by: None,
                            package_glob: (code_list.as_ref())
                                .filter(|_| used == Some(false))
                                .and_then(|named| package_glob(&code, text, &named[position]))
                                .map(|_| format!("{written}.*")),
                        }
                    })
                    .collect();
                lists.push((entries, code_list));
            }
        }
        let table = (kind, contract.index);
        let mut contract_report =
            contract_report(contract, (place, lists), &code, (columns, sites.as_ref()));
        let said = |key: fn(&dyn heki_env::Contract) -> Option<&str>| {
            (written.contract(kind, contract.index).and_then(key)).map(str::to_owned)
        };
        contract_report.message = said(|c| c.message());
        contract_report.rationale = said(|c| c.rationale());
        contract_report.owner = said(|c| c.owner());
        contract_report.test_message = said(|c| c.test_message());
        let places = (judged.sites.map(|s| s.of(table))).unwrap_or_default();
        contract_report.counts = Counts {
            matched_definitions: (definitions.as_ref())
                .and_then(|d| d.get(&table).copied())
                .or(places.importers),
            checked_sites: places.checked,
            unresolved_sites: places.unresolved,
            violations: places.violations,
            ..contract_report.counts
        };
        contract_report.names = config.sources.names(kind, contract.index).to_vec();
        let values = range
            .clone()
            .map(|c| config.sources.values(kind, c).iter().cloned());
        let values = values.map(|values| InstanceReport {
            values: values.collect(),
        });
        contract_report.instances = (!contract_report.names.is_empty()).then(|| values.collect());
        if kind == "import-boundaries" {
            let written = &written.import_boundaries[contract.index];
            count_layers(&mut contract_report, written, (config, range), index)?;
        }
        report.push(contract_report);
    }
    // An entry of the baseline naming several contracts counts once in all.
    let total = Total {
        tables: report.len() as u64,
        counts: Counts {
            baseline_sites: sites.as_ref().map(|s| s.total),
            ..sum(report.iter().map(|c| c.counts))
        },
    };
    Ok(ContractsReport {
        version: CONTRACTS_VERSION,
        config: judged.config_file.clone(),
        whole_project: judged.whole_project,
        baseline: (judged.baseline.as_ref()).map(|(path, b)| BaselineFile {
            path: path.clone(),
            version: b.version.number(),
        }),
        total,
        contracts: report,
        defaults: defaults_report(written),
    })
}

/// Write into `report` the modules of `index` that each layer or independent entry of the table
/// `written` names in one of `contracts`, those of `config` it stands for, and those none does.
fn count_layers(
    report: &mut ContractReport,
    written: &ImportBoundaryRule,
    (config, contracts): (&HekiConfig, Range<usize>),
    index: &ProjectIndex,
) -> Result<(), RuleConfigError> {
    let Some((_, entries)) = written.apart() else {
        return Ok(());
    };
    let mut counted: Vec<LayerReport> = (entries.iter())
        .map(|layer| LayerReport {
            entry: layer.text().to_owned(),
            modules: 0,
        })
        .collect();
    let layers = contracts
        .filter_map(|contract| Layers::of(config, contract).transpose())
        .collect::<Result<Vec<_>, _>>()?;
    let mut outside = Vec::new();
    for module in ProjectModules::of(index).names() {
        let holding: BTreeSet<usize> = (layers.iter())
            .flat_map(|l| l.holding(module).into_iter().map(|(layer, _)| layer))
            .collect();
        if holding.is_empty() {
            outside.push(module.clone());
        }
        (holding.iter()).for_each(|&layer| counted[layer].modules += 1);
    }
    if written.layers.is_some() {
        report.layers = counted;
    } else {
        report.independent = counted;
    }
    report.in_no_layer = (!outside.is_empty()).then(|| InNoLayer {
        modules: outside.len() as u64,
        examples: outside.into_iter().take(MAX_NAMED_MODULES).collect(),
    });
    Ok(())
}

/// The glob naming the package and the modules below it (`pkg.*`), for an entry of a list of
/// code that names a package of the project with modules below it by its dotted name, when the
/// code it names (`named`) is all in the package's `__init__.py`: the entry names only that code.
fn package_glob(code: &ProjectCode<'_>, text: &str, named: &[u32]) -> Option<String> {
    let in_init = (named.iter()).all(|&at| code.keys[at as usize].module == text);
    (in_init && !has_glob_syntax(text) && code.packages.contains(text)).then(|| format!("{text}.*"))
}

/// The file of the table `i` of `kind` in `sources`, `None` for a table without a place.
fn file_of<'s>(sources: &'s heki_env::ConfigSources, kind: &str, i: usize) -> Option<&'s Path> {
    Some(sources.contract(kind, i)?.path.as_path())
}

/// Each `<kind>-defaults` table of `config` with the keys it writes, and for each key the values
/// of the tables taking the key from it when they leave it out: those of its file, and for the
/// main file's table those of the other files whose own defaults table does not write the key.
/// The folded tables hold the value each takes, so a table's value is the one it holds.
fn defaults_report(config: &HekiConfig) -> Vec<DefaultsReport> {
    let defaults = config.defaults_tables();
    let written_keys = config.defaults_written();
    let included = &config.sources.included;
    // A table without a place is one of the main file.
    let is_main = |file: Option<&Path>| file.is_none_or(|f| !included.iter().any(|i| i == f));
    let mut out = Vec::new();
    let kinds = HekiConfig::CONTRACT_KEYS.iter();
    for ((&kind, tables), written) in kinds
        .zip(tables_by_kind(config))
        .zip(tables_by_kind(&defaults))
    {
        let table_files: Vec<Option<&Path>> = (0..tables.len())
            .map(|t| file_of(&config.sources, kind, t))
            .collect();
        let defaults_files: Vec<Option<&Path>> = (0..written.len())
            .map(|d| file_of(&defaults.sources, kind, d))
            .collect();
        // The keys each defaults table writes, also with the value a table without them holds.
        let raw = written_keys.get(kind).and_then(toml::Value::as_array);
        let raw = (raw.into_iter().flatten()).filter_map(toml::Value::as_table);
        let set: Vec<Vec<(&String, &serde_json::Value)>> = (written.iter().zip(raw))
            .map(|(d, raw)| d.iter().filter(|&(k, _)| raw.contains_key(k)).collect())
            .collect();
        for (d, keys) in set.iter().enumerate() {
            let own = defaults_files[d];
            let main = is_main(own);
            // A table of another file whose own defaults table sets `key` takes it from there.
            let set_in_file_of = |t: usize, key: &str| {
                (0..set.len()).any(|other| {
                    !is_main(defaults_files[other])
                        && defaults_files[other] == table_files[t]
                        && set[other].iter().any(|(k, _)| *k == key)
                })
            };
            let takes_here = |t: usize, key: &str| {
                if main {
                    !set_in_file_of(t, key)
                } else {
                    table_files[t] == own
                }
            };
            let keys = (keys.iter())
                .map(|&(key, value)| {
                    let mut others: Vec<OtherValue> = Vec::new();
                    // Each other value by its JSON text, at its place in `others`.
                    let mut other_at: FxHashMap<String, usize> = FxHashMap::default();
                    let (mut taking, mut take) = (0, 0);
                    for (t, table) in tables.iter().enumerate() {
                        if !takes_here(t, key) {
                            continue;
                        }
                        taking += 1;
                        let theirs = table.get(key).unwrap_or(&serde_json::Value::Null);
                        if theirs == value {
                            take += 1;
                            continue;
                        }
                        let at = *other_at.entry(theirs.to_string()).or_insert_with(|| {
                            others.push(OtherValue {
                                value: theirs.clone(),
                                tables: 0,
                            });
                            others.len() - 1
                        });
                        others[at].tables += 1;
                    }
                    others.sort_by_key(|o| Reverse(o.tables));
                    DefaultKey {
                        key: key.clone(),
                        value: value.clone(),
                        tables: taking,
                        take,
                        others,
                    }
                })
                .collect();
            out.push(DefaultsReport {
                kind,
                at: defaults
                    .sources
                    .contract(kind, d)
                    .map(|at| at.place.clone()),
                tables: (0..tables.len())
                    .filter(|&t| main || table_files[t] == own)
                    .count() as u64,
                keys,
            });
        }
    }
    out
}

/// The tables of a contract kind as JSON objects.
type JsonTables = Vec<serde_json::Map<String, serde_json::Value>>;

/// The tables of each contract kind of `config`, in [`HekiConfig::CONTRACT_KEYS`] order.
fn tables_by_kind(config: &HekiConfig) -> [JsonTables; 8] {
    fn object<T: Serialize>(table: &T) -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_value(serde_json::json!(table)).expect("a contract table is an object")
    }
    fn of<T: Serialize>(tables: &[T]) -> JsonTables {
        tables.iter().map(object).collect()
    }
    [
        of(&config.write_owners),
        of(&config.read_owners),
        of(&config.call_owners),
        of(&config.effect_boundaries),
        of(&config.readonly_returns),
        of(&config.invalidation),
        of(&config.import_boundaries),
        of(&config.walk_mirrors),
    ]
}

/// Where a contract and its entries are defined.
struct Places<'c> {
    sources: &'c heki_env::ConfigSources,
    table: Option<EntryPlace>,
}

impl Contract<'_> {
    fn place<'c>(&self, config: &'c heki_env::HekiConfig) -> Places<'c> {
        let sources = &config.sources;
        let table = sources.contract(self.kind.kind, self.index);
        Places {
            sources,
            table: table.map(|t| t.place.clone()),
        }
    }
}

impl Places<'_> {
    fn entry(&self, contract: &Contract<'_>, key: &str, position: usize) -> Option<EntryPlace> {
        let at = (self.sources).entry_at(contract.kind.kind, contract.index, key, position);
        at.map(|(_, at)| at.place.clone())
    }
}

/// The entries of one allowing key, and for a list of code what each names
/// ([`Enclosed::of`]).
type KeyEntries = (Vec<EntryReport>, Option<Vec<Vec<u32>>>);

/// Which counts of judged entries a run gives for a contract.
#[derive(Clone, Copy)]
struct Columns {
    allow_nothing: bool,
    name_nothing: bool,
    covered: bool,
}

/// The report of `contract`, from the entries of each of its allowing keys with what each
/// entry of a list of code names (`lists`), key by key: of a contract of a table with names,
/// then those of the table's other contracts, which are one with its own.
fn contract_report(
    contract: &Contract<'_>,
    (place, lists): (Places<'_>, Vec<KeyEntries>),
    code: &ProjectCode<'_>,
    (columns, sites): (Columns, Option<&BaselineSites>),
) -> ContractReport {
    let mut named_by_module: BTreeMap<&str, FxHashSet<u32>> = BTreeMap::new();
    let mut keys: Vec<KeyEntries> = Vec::new();
    for (at, (list, code_list)) in lists.into_iter().enumerate() {
        let one_at_a_time = (list.iter().zip(code_list.iter().flatten()))
            .filter(|(e, _)| e.granularity == Granularity::Named)
            .filter_map(|(_, named)| code.single_function(named));
        for function in one_at_a_time {
            let module = code.keys[function as usize].module.as_str();
            named_by_module.entry(module).or_default().insert(function);
        }
        let (made, key) = (at / contract.kind.keys.len(), at % contract.kind.keys.len());
        match keys.get_mut(key) {
            Some(of_table) => {
                add_entries(of_table, (list, code_list), (made * code.keys.len()) as u32);
            }
            None => keys.push((list, code_list)),
        }
    }
    let mut entries = Vec::new();
    for (mut list, code_list) in keys {
        if let Some(mut named) = code_list.filter(|_| columns.covered) {
            // `<tests>` also chooses the calls the contract is judged by, which no other entry
            // does for it.
            for (tests, _) in named
                .iter_mut()
                .zip(&list)
                .filter(|(_, e)| e.entry == TESTS)
            {
                tests.clear();
            }
            for (covered, by) in covered(&named) {
                list[covered].covered_by = Some(list[by].entry.clone());
            }
        }
        entries.extend(list);
    }
    let mut named_by_module: Vec<ModuleNamed> = (named_by_module.into_iter())
        .map(|(module, named)| ModuleNamed {
            module: module.to_owned(),
            named: named.len() as u64,
            functions: code.functions_of(module),
        })
        .collect();
    named_by_module.sort_by_key(|m| Reverse(m.named));
    let count = |flagged: &dyn Fn(&EntryReport) -> bool| {
        entries.iter().filter(|e| flagged(e)).count() as u64
    };
    let judged = |judged: bool, flagged: fn(&EntryReport) -> bool| judged.then(|| count(&flagged));
    let counts = Counts {
        allowing: entries.len() as u64,
        modules: count(&|e| e.granularity == Granularity::Module),
        named: count(&|e| e.granularity == Granularity::Named),
        patterns: count(&|e| e.granularity == Granularity::Pattern),
        allow_nothing: judged(columns.allow_nothing, |e| e.used == Some(false)),
        name_nothing: judged(columns.name_nothing, |e| e.matches == Some(false)),
        covered: judged(columns.covered, |e| e.covered_by.is_some()),
        baseline_sites: sites.map(|s| {
            let key = (contract.kind.kind, contract.index);
            s.by_contract.get(&key).copied().unwrap_or_default()
        }),
        ..Counts::default()
    };
    ContractReport {
        kind: contract.kind.kind,
        name: contract.name.to_owned(),
        at: place.table,
        message: None,
        rationale: None,
        owner: None,
        test_message: None,
        counts,
        names: Vec::new(),
        instances: None,
        entries,
        named_by_module,
        layers: Vec::new(),
        independent: Vec::new(),
        in_no_layer: None,
    }
}

/// Add to the entries of a key `more`, the same entries with another value of the names of their
/// table: each is a module when it is one for a value. The code of that value is numbered from
/// `first`, apart from the others': an entry covers another when it does for every value.
fn add_entries((entries, code): &mut KeyEntries, (more, more_code): KeyEntries, first: u32) {
    for (entry, more) in entries.iter_mut().zip(more) {
        if more.granularity == Granularity::Module {
            entry.granularity = Granularity::Module;
        }
        entry.package_glob = entry.package_glob.take().or(more.package_glob);
    }
    for (code, more) in (code.iter_mut().flatten()).zip(more_code.into_iter().flatten()) {
        code.extend(more.into_iter().map(|at| first + at));
    }
}

/// The counts of `contracts` added up: a count of judged entries over the contracts that judge
/// it, none when none does. The baseline sites are left out.
fn sum(contracts: impl Iterator<Item = Counts>) -> Counts {
    let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    };
    contracts.fold(Counts::default(), |a, b| Counts {
        allowing: a.allowing + b.allowing,
        modules: a.modules + b.modules,
        named: a.named + b.named,
        patterns: a.patterns + b.patterns,
        allow_nothing: add(a.allow_nothing, b.allow_nothing),
        name_nothing: add(a.name_nothing, b.name_nothing),
        covered: add(a.covered, b.covered),
        matched_definitions: add(a.matched_definitions, b.matched_definitions),
        checked_sites: add(a.checked_sites, b.checked_sites),
        unresolved_sites: add(a.unresolved_sites, b.unresolved_sites),
        violations: add(a.violations, b.violations),
        baseline_sites: None,
    })
}

/// The entries that name nothing, by kind, key, entry, and contract name. An entry of which only
/// a part names nothing (some names of a `{...}` group, an `exclude` entry of a table) still
/// names something.
fn unmatched_names(unmatched: &[UnmatchedEntry]) -> FxHashSet<(&str, &str, &str, &str)> {
    let mut out = FxHashSet::default();
    for u in unmatched.iter().filter(|u| !u.names_something) {
        for contract in &u.contracts {
            out.insert((
                u.kind.as_str(),
                u.key.as_str(),
                u.entry.as_str(),
                contract.as_str(),
            ));
        }
    }
    out
}

/// The violation sites a baseline records, by contract (kind and position among those of its
/// kind), and in all: an entry naming several contracts counts in each, and once in all.
struct BaselineSites {
    by_contract: FxHashMap<(&'static str, usize), u64>,
    total: u64,
}

/// The sites of `baseline` by contract of `contracts`. None for a baseline before version 7,
/// whose entries name no contract.
fn baseline_sites(baseline: &RatchetBaseline, contracts: &[Contract<'_>]) -> Option<BaselineSites> {
    if baseline.version < BaselineVersion::V7 {
        return None;
    }
    let mut by_contract: FxHashMap<(&'static str, usize), u64> = FxHashMap::default();
    let mut total = 0;
    for (key, allowed) in &baseline.counts {
        let named = baseline.contracts.get(key).into_iter().flatten();
        let Some(kind) = contract_table_of_rule(&key.rule_code) else {
            continue;
        };
        let tables: FxHashSet<(&'static str, usize)> = named
            .flat_map(|named| {
                (contracts.iter())
                    .filter(move |c| c.kind.kind == kind && c.is_named(named))
                    .map(|c| (c.kind.kind, c.index))
            })
            .collect();
        let sites = u64::from(allowed.count);
        if !tables.is_empty() {
            total += sites;
        }
        for table in tables {
            *by_contract.entry(table).or_default() += sites;
        }
    }
    Some(BaselineSites { by_contract, total })
}

impl Contract<'_> {
    /// Whether a baseline entry naming `named` is of this contract: by its name, or, as an older
    /// heki named a contract without one, by its position among those of its kind.
    fn is_named(&self, named: &EntryContract) -> bool {
        match named {
            EntryContract::Name(name) => name == self.name,
            EntryContract::Position(position) => position.get() as usize == self.index + 1,
        }
    }
}

/// The entries of a list each of whose functions, class bodies, and module bodies another entry
/// of the list names (`named` holds the code of each entry, ascending), each with that entry
/// (by positions in the list): the first in the list that no other entry covers. Of entries
/// naming the same code, all but the first are covered. An entry naming no code of the project
/// is not covered.
fn covered(named: &[Vec<u32>]) -> Vec<(usize, usize)> {
    // Only the entries naming the first piece of an entry's code may name all of it.
    let mut naming: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for (position, code) in named.iter().enumerate() {
        for &piece in code {
            naming.entry(piece).or_default().push(position);
        }
    }
    let holds = |outer: &[u32], inner: &[u32]| inner.iter().all(|c| outer.binary_search(c).is_ok());
    let by: Vec<Vec<usize>> = (named.iter().enumerate())
        .map(|(at, code)| {
            let others = code.first().and_then(|first| naming.get(first));
            (others.into_iter().flatten().copied())
                .filter(|&other| other != at && holds(&named[other], code))
                .collect()
        })
        .collect();
    let is_covered: Vec<bool> = (by.iter().enumerate())
        .map(|(at, by)| {
            (by.iter()).any(|&other| other < at || named[other].len() > named[at].len())
        })
        .collect();
    (0..named.len())
        .filter(|&at| is_covered[at])
        .filter_map(|at| Some((at, by[at].iter().copied().find(|&o| !is_covered[o])?)))
        .collect()
}

/// What an entry is counted as. A table and a glob other than a trailing `.*` are patterns. A
/// name of a module or package, with or without `.*`, is a module. So is an import entry naming
/// no project module, unless what holds its last name is a project module, whose name it then
/// is. Another name is named, and with a trailing `.*` it is named only when it names a
/// function or method of a list of code (`f.*` names what `f` names).
fn granularity(
    code: &ProjectCode<'_>,
    list: Allowing<'_>,
    position: usize,
    named: Option<&[Vec<u32>]>,
) -> Granularity {
    let text = match list {
        Allowing::Code(entries, _) => match &entries[position] {
            FunctionEntry::Pattern(text) => text.as_str(),
            FunctionEntry::Table(_) => return Granularity::Pattern,
        },
        Allowing::Classes(entries) => match &entries[position] {
            ClassEntry::Pattern(text) => text.as_str(),
            ClassEntry::Table(_) => return Granularity::Pattern,
        },
        Allowing::Imports(entries) => return code.import_granularity(&entries[position]),
        Allowing::Exclusions(entries) => match &entries[position] {
            ImportExclusion::Importers(text) => return code.import_granularity(text),
            ImportExclusion::Pair(_) => return Granularity::Pattern,
        },
        // An item key names one item of an attribute: `Class.attr["key"]`.
        Allowing::Names(entries) => match &entries[position] {
            AttributeEntry::Pattern(text) => {
                text.split_once("[\"").map_or(text.as_str(), |(n, _)| n)
            }
            AttributeEntry::Table(_) | AttributeEntry::Names(_) => return Granularity::Pattern,
        },
    };
    let (base, star) = text.strip_suffix(".*").map_or((text, false), |b| (b, true));
    if has_glob_syntax(base) {
        return Granularity::Pattern;
    }
    if code.modules.contains(base) {
        return Granularity::Module;
    }
    let names_one_function = || {
        let named = named.map(|n| n[position].as_slice()).unwrap_or_default();
        let function = code.single_function(named);
        function.is_some_and(|f| code.is_named_by(f, base))
    };
    if !star || names_one_function() {
        Granularity::Named
    } else {
        Granularity::Pattern
    }
}

/// The project's code a list of code names: its functions, lambdas, class bodies, and module
/// bodies, numbered, with the modules and packages.
struct ProjectCode<'a> {
    keys: Vec<&'a FuncKey>,
    class_bodies: FxHashSet<u32>,
    /// The code by each name among the dotted names of its module and of its qualname, spelled
    /// either way ([`crate::qualname_spellings`]).
    by_name: FxHashMap<String, Vec<u32>>,
    /// Every module, and every package along their names.
    modules: FxHashSet<&'a str>,
    /// The packages, read from an `__init__.py`, with a module below them.
    packages: FxHashSet<&'a str>,
    /// The functions and methods of each module ([`Self::is_function`]).
    functions: FxHashMap<&'a str, u64>,
}

impl<'a> ProjectCode<'a> {
    fn new(cx: &CheckContext<'a>) -> Self {
        let mut keys = cx.code_keys();
        keys.sort_unstable();
        keys.dedup();
        let class_bodies: FxHashSet<&FuncKey> = (cx.index.files().values())
            .flat_map(|f| f.class_owners().iter().map(|c| &c.class))
            .collect();
        let mut by_name: FxHashMap<String, Vec<u32>> = FxHashMap::default();
        let mut bodies = FxHashSet::default();
        for (at, key) in keys.iter().enumerate() {
            let at = at as u32;
            if class_bodies.contains(key) {
                bodies.insert(at);
            }
            let mut names: Vec<&str> = key.module.split('.').collect();
            let spellings: Vec<_> = crate::qualname_spellings(&key.qualname).collect();
            names.extend(spellings.iter().flat_map(|q| q.split('.')));
            names.sort_unstable();
            names.dedup();
            for name in names {
                by_name.entry(name.to_owned()).or_default().push(at);
            }
        }
        let mut modules = FxHashSet::default();
        let mut above = FxHashSet::default();
        let mut inits = FxHashSet::default();
        for file in cx.index.files().values() {
            let module = file.module_name.as_str();
            modules.insert(module);
            above.extend(module.match_indices('.').map(|(at, _)| &module[..at]));
            if file.path.file_stem().is_some_and(|stem| stem == "__init__") {
                inits.insert(module);
            }
        }
        let packages = (above.iter().copied())
            .filter(|p| inits.contains(p))
            .collect();
        modules.extend(above);
        let mut code = Self {
            keys,
            class_bodies: bodies,
            by_name,
            modules,
            packages,
            functions: FxHashMap::default(),
        };
        for at in 0..code.keys.len() as u32 {
            if code.is_function(at) {
                *code
                    .functions
                    .entry(&code.keys[at as usize].module)
                    .or_default() += 1;
            }
        }
        code
    }

    /// Whether the code at `at` is a function or method a module defines: no class body, module
    /// body, lambda, or function nested in a function.
    fn is_function(&self, at: u32) -> bool {
        let key = self.keys[at as usize];
        !self.class_bodies.contains(&at) && !key.qualname.contains('<')
    }

    fn functions_of(&self, module: &str) -> u64 {
        self.functions.get(module).copied().unwrap_or_default()
    }

    /// The one function or method of `named` (code by number, ascending) that holds the rest of
    /// it, when there is one.
    fn single_function(&self, named: &[u32]) -> Option<u32> {
        let mut outer = named.iter().copied().filter(|&at| {
            let key = self.keys[at as usize];
            !named.iter().any(|&other| {
                let holder = self.keys[other as usize];
                holder.module == key.module && nested_in(&holder.qualname, &key.qualname)
            })
        });
        let function = outer.next()?;
        (outer.next().is_none() && self.is_function(function)).then_some(function)
    }

    /// Whether the function at `at` is the one `name` names by its fqn or a dotted suffix of it.
    fn is_named_by(&self, at: u32, name: &str) -> bool {
        let fqn = self.keys[at as usize].fqn();
        fqn == name
            || fqn
                .strip_suffix(name)
                .is_some_and(|head| head.ends_with('.'))
    }

    /// What an import entry is counted as ([`granularity`]).
    fn import_granularity(&self, text: &str) -> Granularity {
        let (base, star) = text.strip_suffix(".*").map_or((text, false), |b| (b, true));
        if has_glob_syntax(base) {
            return Granularity::Pattern;
        }
        let holder = base.rsplit_once('.').map(|(holder, _)| holder);
        let names_a_name = !star
            && !self.modules.contains(base)
            && holder.is_some_and(|h| self.modules.contains(h));
        if names_a_name {
            Granularity::Named
        } else {
            Granularity::Module
        }
    }

    /// The code an entry names (by number, ascending), as `names` reads it. Every piece of code
    /// the entry names holds each of `literal` among the dotted names of its module and
    /// qualname, so only the code holding the rarest of them is tried.
    fn named_by(&self, literal: &[&str], names: impl Fn(&FuncKey) -> bool) -> Vec<u32> {
        let all: Vec<u32>;
        let rarest = (literal.iter())
            .map(|name| self.by_name.get(*name).map_or(&[][..], Vec::as_slice))
            .min_by_key(|code| code.len());
        let candidates = match rarest {
            Some(code) => code,
            None => {
                all = (0..self.keys.len() as u32).collect();
                &all
            }
        };
        (candidates.iter().copied())
            .filter(|&at| names(self.keys[at as usize]))
            .collect()
    }
}

/// Whether `inner` is a qualname nested in `outer`: a method of the class `outer`, or code in
/// the function `outer` (`outer.<locals>.inner`).
fn nested_in(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('.'))
}

/// What each entry of a list of code names, by list and entry text: a list repeated in many
/// contracts (a group, a defaults table) is matched once.
#[derive(Default)]
struct Enclosed {
    by_entry: FxHashMap<(&'static str, String), Vec<u32>>,
}

impl Enclosed {
    /// The code each of `entries` (a list of a contract of `kind`, read under `context`) names,
    /// as the contract's rule reads the list: an owner contract's allowed functions as its allowance names the code an
    /// access is judged in ([`FunctionMatcher::names_code`]), an effect boundary's `allow-calls`
    /// as it names a callee ([`FunctionMatcher::encloses`]).
    fn of(
        &mut self,
        cx: &CheckContext<'_>,
        code: &ProjectCode<'_>,
        (entries, context): (&[FunctionEntry], &'static str),
        kind: &str,
    ) -> Result<Vec<Vec<u32>>, RuleConfigError> {
        let callees = kind == "effect-boundaries";
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let cache_key = (context, entry.text().to_owned());
            if let Some(named) = self.by_entry.get(&cache_key) {
                out.push(named.clone());
                continue;
            }
            let matcher = FunctionMatcher::entry(entry, context, Overrides::Project(cx), true)?;
            let literal = literal_names(entry);
            let named = if callees {
                code.named_by(&literal, |k| matcher.encloses(k))
            } else {
                code.named_by(&literal, |k| matcher.names_code(k))
            };
            self.by_entry.insert(cache_key, named.clone());
            out.push(named);
        }
        Ok(out)
    }
}

/// The names every piece of code `entry` names holds among the dotted names of its module and
/// qualname: the names of a pattern without glob syntax (`pkg`, `store`, and `Store` of
/// `pkg.store.Store.*`), each of which the pattern matches as a whole name. No name for a
/// table, nor for a pattern with an escape or a group of characters or names.
fn literal_names(entry: &FunctionEntry) -> Vec<&str> {
    let FunctionEntry::Pattern(text) = entry else {
        return Vec::new();
    };
    if text.contains(['\\', '[', '{']) {
        return Vec::new();
    }
    (text.split(['.', ':']))
        .filter(|name| !name.is_empty() && !has_glob_syntax(name))
        .collect()
}

/// The text of `report`: its totals, a table of the contracts with the most allowing entries,
/// what the columns count, the entries of each that allow nothing, name nothing, or are covered,
/// the modules lists name one function at a time, and the defaults tables.
pub fn render_contracts_text(report: &ContractsReport, styles: &Stylesheet) -> String {
    let mut out = String::new();
    let Counts {
        allowing,
        modules,
        named,
        patterns,
        ..
    } = report.total.counts;
    let config = report.config.as_deref().unwrap_or("the configuration");
    let over = if report.whole_project {
        "the whole project"
    } else {
        "part of the project"
    };
    let _ = writeln!(
        out,
        "{}",
        styles.heading(format_args!(
            "Contracts of {config}: {} table(s), {allowing} allowing entry(ies) ({modules} module(s), {named} named, {patterns} pattern(s)), judged over {over}",
            report.total.tables
        ))
    );
    coverage::coverage(&mut out, styles, &report.contracts);
    let mut shown: Vec<&ContractReport> = report.contracts.iter().collect();
    shown.sort_by_key(|c| Reverse(c.counts.allowing));
    if !shown.is_empty() {
        out.push('\n');
        contracts_table(&mut out, styles, &shown);
        out.push('\n');
        for line in LEGEND {
            let _ = writeln!(out, "{}", styles.dim(line));
        }
    }
    shown.truncate(MAX_TABLE_ROWS);
    let said: Vec<WrittenContract<'_>> = shown.iter().map(|c| c.said()).collect();
    for (at, line) in WrittenContract::notes(&said, styles)
        .into_iter()
        .enumerate()
    {
        out.push_str(if at == 0 { "\n" } else { "" });
        let _ = writeln!(out, "{line}");
    }
    for contract in shown {
        listed_entries(&mut out, styles, contract);
    }
    values_listed(&mut out, &report.contracts);
    layers_listed(&mut out, styles, &report.contracts);
    modules_named(&mut out, styles, &report.contracts);
    defaults_tables(&mut out, styles, &report.defaults);
    out
}

/// What the columns of the table count.
const LEGEND: [&str; 7] = [
    "Allowing: the entries of the allowing keys, groups, included files, and defaults written out.",
    "Modules: a module or package (`pkg.*`). Named: one function, method, class, or attribute.",
    "Patterns: other globs (`Store.*`) and tables.",
    "Allow nothing: allowed no access in this run, as `unused-allowances` judges.",
    "Name nothing: names nothing in the analyzed files, as `unmatched-contract-entries` judges.",
    "Covered: another entry of the same list of code names everything it names, so heki reports the same without it.",
    "Allow nothing, Name nothing, and Covered overlap (a covered entry may allow nothing too): they do not add up.",
];

impl ContractReport {
    /// The contract with whom to ask about it and why it exists.
    fn said(&self) -> WrittenContract<'_> {
        WrittenContract {
            contract: ReportContract {
                kind: self.kind,
                name: self.name.clone(),
            },
            rationale: self.rationale.as_deref(),
            owner: self.owner.as_deref(),
        }
    }
}

/// The contract a row or a listed entry is of: its kind and name.
fn label(contract: &ContractReport) -> (String, String) {
    (
        contract.kind.to_owned(),
        heki_env::contract_label(&contract.name),
    )
}

/// Where the table of `contract` is written, in brackets after its name.
fn place_suffix(contract: &ContractReport) -> String {
    (contract.at.as_ref()).map_or_else(String::new, |at| format!(" ({}:{})", at.file, at.line))
}

/// A judged number, `-` for one the run does not give.
fn judged(count: Option<u64>) -> String {
    count.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// The table of what the entries of `contracts` name and allow, with a title row.
fn contracts_table(out: &mut String, styles: &Stylesheet, contracts: &[&ContractReport]) {
    let titles = [
        "Allowing",
        "Modules",
        "Named",
        "Patterns",
        "Allow nothing",
        "Name nothing",
        "Covered",
    ];
    counted_table(out, styles, &titles, contracts, |c| {
        vec![
            c.allowing.to_string(),
            c.modules.to_string(),
            c.named.to_string(),
            c.patterns.to_string(),
            judged(c.allow_nothing),
            judged(c.name_nothing),
            judged(c.covered),
        ]
    });
}

/// A table of the first [`MAX_TABLE_ROWS`] of `contracts` under `titles`, with the numbers `of`
/// each, and how many it leaves out.
fn counted_table(
    out: &mut String,
    styles: &Stylesheet,
    titles: &[&str],
    contracts: &[&ContractReport],
    of: impl Fn(&Counts) -> Vec<String>,
) {
    let heading = ["Contract", ""].iter().chain(titles);
    let mut rows: Vec<Vec<(Cell, String)>> =
        vec![heading.map(|&t| (Cell::Heading, t.to_owned())).collect()];
    for contract in contracts.iter().take(MAX_TABLE_ROWS) {
        let (kind, name) = label(contract);
        let mut row = vec![(Cell::Plain, kind), (Cell::Plain, name)];
        row.extend((of(&contract.counts).into_iter()).map(|n| (Cell::Count, n)));
        rows.push(row);
    }
    for line in styles.rows(&rows) {
        let _ = writeln!(out, "{line}");
    }
    let hidden = contracts.len().saturating_sub(MAX_TABLE_ROWS);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "... and {hidden} more contract(s): `--output-format json` lists every contract"
        );
    }
}

/// The entries of `contract` that allow nothing, name nothing, or are covered, under its title,
/// each at its place, with what it is counted as.
fn listed_entries(out: &mut String, styles: &Stylesheet, contract: &ContractReport) {
    let flagged: Vec<(&EntryReport, Vec<String>)> = (contract.entries.iter())
        .map(|e| (e, flags(e)))
        .filter(|(_, flags)| !flags.is_empty())
        .collect();
    if flagged.is_empty() {
        return;
    }
    let (kind, name) = label(contract);
    let at = place_suffix(contract);
    let _ = writeln!(
        out,
        "\n{}",
        styles.heading(format_args!("{kind} {name}{at}:"))
    );
    let rows: Vec<Vec<(Cell, String)>> = (flagged.iter().take(MAX_LISTED_ENTRIES))
        .map(|(entry, flags)| {
            let place = (entry.at.as_ref())
                .map_or_else(String::new, |at| format!("{}:{}", at.file, at.line));
            let group = (entry.at.as_ref())
                .and_then(|at| {
                    Some(format!(
                        ", group `{}`{}",
                        at.group.as_ref()?,
                        at.reason_suffix()
                    ))
                })
                .unwrap_or_default();
            let text = format!(
                "`{}` ({}{group}): {}",
                entry.entry,
                entry.granularity.word(),
                flags.join(", ")
            );
            vec![(Cell::Location, place), (Cell::Plain, text)]
        })
        .collect();
    for line in styles.rows(&rows) {
        let _ = writeln!(out, "  {line}");
    }
    let more = flagged.len().saturating_sub(MAX_LISTED_ENTRIES);
    if more > 0 {
        let _ = writeln!(
            out,
            "  ... and {more} more: `--output-format json` lists every entry"
        );
    }
}

/// What the text says of `entry`: that it names nothing, allows nothing, or which entry covers it.
fn flags(entry: &EntryReport) -> Vec<String> {
    let mut out = Vec::new();
    if entry.matches == Some(false) {
        out.push("names nothing".to_owned());
    }
    if entry.used == Some(false) {
        out.push("allows nothing".to_owned());
    }
    if let Some(glob) = &entry.package_glob {
        out.push(format!(
            "names only the code of the package's `__init__.py`: `{glob}` names the package and the modules below it"
        ));
    }
    if let Some(by) = &entry.covered_by {
        out.push(format!("covered by `{by}`"));
    }
    out
}

/// The first values that each contract with names stands for, and how many there are.
fn values_listed(out: &mut String, contracts: &[ContractReport]) {
    let named = (contracts.iter()).filter_map(|c| Some((c, c.instances.as_ref()?)));
    for (contract, instances) in named {
        let one = |instance: &InstanceReport| {
            let values = contract.names.iter().map(|n| &*instance.values[n]);
            match &values.collect::<Vec<_>>()[..] {
                [value] => (*value).to_owned(),
                values => format!("[{}]", values.join(", ")),
            }
        };
        let mut shown: Vec<String> = instances.iter().take(MAX_NAMED_MODULES).map(one).collect();
        match instances.len() {
            0 => shown.push("no value in the analyzed files".to_owned()),
            n if n > shown.len() => shown.push(format!("... and {} more", n - shown.len())),
            _ => {}
        }
        let ((kind, name), names) = (label(contract), contract.names.join("`, `"));
        let (count, shown) = (instances.len(), shown.join(", "));
        let line = format!("{kind} {name}, for each `{names}` ({count}): {shown}");
        let _ = writeln!(out, "\n{line}");
    }
}

/// The layers of each contract that has some, the top one first, or its independent entries, with
/// the number of modules each names, and the modules in none.
fn layers_listed(out: &mut String, styles: &Stylesheet, contracts: &[ContractReport]) {
    for contract in contracts {
        let (kind, name) = label(contract);
        let (entries, heading, none) = if contract.layers.is_empty() {
            let heading = format!("Independent entries of {kind} {name}:");
            (&contract.independent, heading, "entry")
        } else {
            let heading = format!("Layers of {kind} {name}, the top one first:");
            (&contract.layers, heading, "layer")
        };
        if entries.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{}", styles.heading(heading));
        for entry in entries {
            let _ = writeln!(out, "  `{}`: {} module(s)", entry.entry, entry.modules);
        }
        if let Some(outside) = &contract.in_no_layer {
            let mut named: Vec<String> =
                outside.examples.iter().map(|m| format!("`{m}`")).collect();
            if outside.modules as usize > named.len() {
                named.push("...".to_owned());
            }
            let _ = writeln!(
                out,
                "  in no {none}, not judged: {} module(s) ({})",
                outside.modules,
                named.join(", ")
            );
        }
    }
}

/// The lists that name the most functions and methods of one module one at a time, at least
/// [`MIN_NAMED_OF_MODULE`] of them.
fn modules_named(out: &mut String, styles: &Stylesheet, contracts: &[ContractReport]) {
    let mut rows: Vec<(&ContractReport, &ModuleNamed)> = (contracts.iter())
        .flat_map(|c| c.named_by_module.iter().map(move |m| (c, m)))
        .filter(|(_, m)| m.named >= MIN_NAMED_OF_MODULE)
        .collect();
    if rows.is_empty() {
        return;
    }
    rows.sort_by_key(|(_, m)| Reverse(m.named));
    let _ = writeln!(
        out,
        "\n{}",
        styles.heading("Modules named one function at a time:")
    );
    for (contract, m) in rows.iter().take(MAX_MODULE_ROWS) {
        let (kind, name) = label(contract);
        let _ = writeln!(
            out,
            "  {kind} {name}: {} of the {} functions of `{}`",
            m.named, m.functions, m.module
        );
    }
    let more = rows.len().saturating_sub(MAX_MODULE_ROWS);
    if more > 0 {
        let _ = writeln!(
            out,
            "  ... and {more} more: `--output-format json` lists them in `named_by_module`"
        );
    }
}

/// Each defaults table with the value of each key it sets and how many of the tables taking the
/// key from it set another, then the keys most of those tables set another value for.
fn defaults_tables(out: &mut String, styles: &Stylesheet, defaults: &[DefaultsReport]) {
    if defaults.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        styles
            .heading("Defaults tables (a table that leaves a key out takes its value from here):")
    );
    let mut most_set_another = Vec::new();
    for table in defaults {
        let at = (table.at.as_ref())
            .map_or_else(String::new, |at| format!(" ({}:{})", at.file, at.line));
        let _ = writeln!(
            out,
            "  {}-defaults{at}, for {} {} table(s):",
            table.kind, table.tables, table.kind
        );
        let rows: Vec<Vec<(Cell, String)>> = (table.keys.iter())
            .map(|k| {
                if k.take * 2 < k.tables {
                    most_set_another.push(format!("{}-defaults `{}`{at}", table.kind, k.key));
                }
                let setting = format!("{} = {}", k.key, shown_value(&k.value));
                vec![(Cell::Plain, setting), (Cell::Plain, taken(k))]
            })
            .collect();
        for line in styles.rows(&rows) {
            let _ = writeln!(out, "    {line}");
        }
    }
    if !most_set_another.is_empty() {
        let _ = writeln!(
            out,
            "  Keys most of their tables set another value for: {}.",
            most_set_another.join(", ")
        );
    }
}

/// How many tables take the value of `key` and which others they set: `1 of 3 take it, 2 set
/// true`.
fn taken(key: &DefaultKey) -> String {
    let mut text = format!("{} of {} take it", key.take, key.tables);
    for other in key.others.iter().take(2) {
        let _ = write!(text, ", {} set {}", other.tables, shown_value(&other.value));
    }
    let more: u64 = key.others.iter().skip(2).map(|o| o.tables).sum();
    if more > 0 {
        let _ = write!(text, ", {more} set other value(s)");
    }
    text
}

/// A value of a key as TOML writes it, a list of more than three entries by its length.
fn shown_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Array(items) if items.len() > 3 => {
            format!("a list of {} entries", items.len())
        }
        value => toml::Value::try_from(value).map_or_else(|_| value.to_string(), |v| v.to_string()),
    }
}
