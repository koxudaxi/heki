//! `heki baseline summary`: what a Ratchet baseline allows, counted per rule and per contract
//! from the file alone, without an analysis.

use crate::check::shown_text;
use crate::{BaselineSummaryArgs, ReportFormat};
use anyhow::Result;
use heki_diagnostics::{BaselineVersion, Cell, EntryContract, RatchetBaseline, Stylesheet, Tally};
use heki_env::{Docs, Problem};
use heki_rules::project::ProjectOptions;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

/// The version of the object; it changes when a field is added, removed or changes meaning (a closed schema breaks a reader otherwise).
const SUMMARY_VERSION: u32 = 2;

/// What `heki baseline summary --output-format json` prints.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(crate) struct BaselineSummary {
    /// The version of this object: 2.
    #[schemars(extend("const" = 2))]
    version: u32,
    /// The baseline file, as reports print paths.
    baseline: String,
    /// The `version` of the baseline file: 3 or later.
    baseline_version: u32,
    /// The heki release that wrote the file; left out when the file does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    /// Every entry of the file.
    total: Count,
    /// The entries of each rule, sorted by code.
    rules: Vec<RuleCount>,
    /// The entries of each contract, sorted by kind, then the contracts by name, those without
    /// a name by position, then the entries of any contract of the kind, and last the entries
    /// of the kind that name no contract. An entry of several contracts counts in each.
    contracts: Vec<ContractCount>,
}

/// What a set of entries allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Count {
    /// How many entries.
    entries: u64,
    /// The violation sites they allow.
    sites: u64,
    /// The sites of `sites` recorded as exact reports.
    exact: u64,
    /// The sites of `sites` recorded as heuristic reports.
    heuristic: u64,
}

impl Count {
    /// Count the entry that allows `allowed`.
    fn record(&mut self, allowed: Tally) {
        self.entries += 1;
        self.sites += u64::from(allowed.count);
        self.exact += u64::from(allowed.exact());
        self.heuristic += u64::from(allowed.count - allowed.exact());
    }
}

impl std::iter::Sum for Count {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), |a, b| Self {
            entries: a.entries + b.entries,
            sites: a.sites + b.sites,
            exact: a.exact + b.exact,
            heuristic: a.heuristic + b.heuristic,
        })
    }
}

/// The entries of one rule.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct RuleCount {
    /// The code of the rule (`MUT204`).
    rule_code: String,
    /// The configuration table of the contracts the rule reports for (`call-owners`), as
    /// `heki rule --output-format json` gives it; none for the other rules.
    contract_kind: Option<&'static str>,
    #[serde(flatten)]
    count: Count,
}

/// The entries of one contract, of the entries of a kind that may be of any of its contracts,
/// or of the entries of a kind that name no contract.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct ContractCount {
    /// The configuration table of the contract (`call-owners`).
    kind: &'static str,
    /// The `name` of the contract; left out for a contract without one, and for the entries
    /// that name no contract.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// The position of a contract without a `name` in the array of its kind, from 1; left out
    /// for the others, and for the entries that name no contract.
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<u32>,
    /// `true` for the entries whose target is `*` (a name computed at run time, or a module
    /// heki cannot name), which may be of any contract of the kind and name none. Left out for
    /// the other rows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    any_contract: bool,
    #[serde(flatten)]
    count: Count,
    /// The entries of the contract of each rule, sorted by code.
    rules: Vec<RuleCount>,
}

/// A contract row of a kind: a contract the entries name, then the entries of any contract
/// ([`heki_diagnostics::BaselineKey::of_any_contract`]), then the entries that name none (an
/// entry of a file before version 7, or one a run kept from such a file).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Row {
    Contract(EntryContract),
    AnyContract,
    NoneNamed,
}

/// The summary of `baseline`, read from `path`.
fn summarize(path: &str, baseline: &RatchetBaseline) -> BaselineSummary {
    let mut total = Count::default();
    let mut rules: BTreeMap<&str, Count> = BTreeMap::new();
    let mut contracts: BTreeMap<(&'static str, Row), BTreeMap<&str, Count>> = BTreeMap::new();
    for (key, &allowed) in &baseline.counts {
        total.record(allowed);
        rules.entry(&key.rule_code).or_default().record(allowed);
        let rows: Vec<Row> = match baseline.contracts.get(key) {
            _ if key.of_any_contract() => vec![Row::AnyContract],
            Some(named) => named.iter().cloned().map(Row::Contract).collect(),
            None => vec![Row::NoneNamed],
        };
        let kind = heki_rules::contract_table_of_rule(&key.rule_code);
        for (kind, row) in (kind.into_iter()).flat_map(|k| rows.iter().map(move |r| (k, r))) {
            let of_rule = contracts.entry((kind, row.clone())).or_default();
            of_rule.entry(&key.rule_code).or_default().record(allowed);
        }
    }
    let rule_rows = |rows: BTreeMap<&str, Count>| -> Vec<RuleCount> {
        (rows.into_iter())
            .map(|(code, count)| RuleCount {
                rule_code: code.to_owned(),
                contract_kind: heki_rules::contract_table_of_rule(code),
                count,
            })
            .collect()
    };
    let contracts = (contracts.into_iter())
        .map(|((kind, row), of_rule)| {
            let (name, position) = match &row {
                Row::Contract(EntryContract::Name(name)) => (Some(name.clone()), None),
                Row::Contract(EntryContract::Position(position)) => (None, Some(position.get())),
                Row::AnyContract | Row::NoneNamed => (None, None),
            };
            ContractCount {
                kind,
                name,
                position,
                any_contract: row == Row::AnyContract,
                count: of_rule.values().copied().sum(),
                rules: rule_rows(of_rule),
            }
        })
        .collect();
    BaselineSummary {
        version: SUMMARY_VERSION,
        baseline: path.to_owned(),
        baseline_version: baseline.version.number(),
        written_by: baseline.written_by.map(|writer| writer.to_string()),
        total,
        rules: rule_rows(rules),
        contracts,
    }
}

/// The JSON Schema of the object, as `docs/schemas/baseline-summary-2.json` publishes it.
pub(crate) fn schema() -> serde_json::Value {
    heki_env::published_schema::<BaselineSummary>(
        "baseline-summary-2",
        "heki baseline summary --output-format json",
    )
}

/// The baseline the command reads: BASELINE, else `baseline` of the configuration.
fn baseline_file(args: &BaselineSummaryArgs) -> Result<PathBuf> {
    if let Some(path) = &args.baseline {
        return Ok(path.clone());
    }
    let options = ProjectOptions {
        config: args.config.as_deref(),
        ..ProjectOptions::default()
    };
    let (root, _, cfg) = options.settings()?;
    let Some(path) = cfg.baseline.map(|b| root.join(b)) else {
        return Err(Problem::new("no baseline to summarize")
            .help("name the file, as in `heki baseline summary heki-baseline.toml`, or set `baseline` in the configuration")
            .docs(Docs::Baselines)
            .into());
    };
    Ok(path)
}

pub(crate) fn run(args: &BaselineSummaryArgs) -> Result<ExitCode> {
    let path = baseline_file(args)?;
    let baseline = heki_rules::load_baseline(&path)?;
    let shown = shown_text(&path);
    if !baseline.version.records_heuristic() {
        return Err(Problem::new(format!(
            "baseline `{shown}` has version {}, which does not record how many sites are heuristic",
            baseline.version.number()
        ))
        .help(format!(
            "rewrite it once with `heki baseline upgrade`, which writes version {}",
            BaselineVersion::default().number()
        ))
        .at_file(&path)
        .docs(Docs::Baselines)
        .into());
    }
    let summary = summarize(&shown, &baseline);
    match args.output_format {
        ReportFormat::Json => println!("{}", serde_json::to_string_pretty(&summary)?),
        ReportFormat::Text => print!(
            "{}",
            text(&summary, &crate::color::stdout_styles(args.color.color))
        ),
    }
    let unnamed: u64 = (summary.contracts.iter())
        .filter(|c| c.name.is_none() && c.position.is_none() && !c.any_contract)
        .map(|c| c.count.entries)
        .sum();
    if unnamed > 0 {
        // `--update-baseline` keeps the table layout of a file before version 5.
        let names_them = if baseline.version < BaselineVersion::V5 {
            format!(
                "`heki baseline upgrade` rewrites the file as version {}, which names them",
                BaselineVersion::default().number()
            )
        } else {
            "`heki check --update-baseline` over the whole project names them".to_owned()
        };
        crate::color::print_part([format!(
            "note: {unnamed} entry(ies) of contract rules name no contract: {names_them}"
        )]);
    }
    Ok(ExitCode::SUCCESS)
}

/// The text output: the totals as a title, then a table of the rules and one of the contracts,
/// each after a blank line.
fn text(summary: &BaselineSummary, styles: &Stylesheet) -> String {
    let writer = (summary.written_by.as_ref())
        .map_or_else(String::new, |w| format!(", written by heki {w}"));
    let Count {
        entries,
        sites,
        exact,
        heuristic,
    } = summary.total;
    let mut out = format!(
        "{}\n",
        styles.heading(format_args!(
            "Ratchet baseline {} (version {}{writer}): {entries} entry(ies), {sites} site(s), {exact} exact, {heuristic} heuristic",
            summary.baseline, summary.baseline_version
        ))
    );
    let rules: Vec<[(Cell, String); 2]> = (summary.rules.iter())
        .map(|r| {
            let name = heki_rules::find_rule(&r.rule_code).map_or("", |rule| rule.slug);
            [
                (Cell::RuleCode, r.rule_code.clone()),
                (Cell::Plain, name.to_owned()),
            ]
        })
        .collect();
    let contracts: Vec<[(Cell, String); 2]> = (summary.contracts.iter())
        .map(|c| {
            let name = match (&c.name, c.position) {
                (Some(name), _) => format!("`{name}`"),
                (None, Some(position)) => format!("at position {position}"),
                (None, None) if c.any_contract => "any contract".to_owned(),
                (None, None) => "no contract named".to_owned(),
            };
            [(Cell::Plain, c.kind.to_owned()), (Cell::Plain, name)]
        })
        .collect();
    let counts = |c: &Count| {
        [c.entries, c.sites, c.exact, c.heuristic].map(|n| (Cell::Count, n.to_string()))
    };
    let rule_counts = summary.rules.iter().map(|r| counts(&r.count));
    let contract_counts = summary.contracts.iter().map(|c| counts(&c.count));
    // The two tables share their columns: the label of each is as wide as the widest of both.
    let label = |first: &str, rows: &[[(Cell, String); 2]]| {
        let first_column = (rows.iter().map(|[(_, a), _]| a.len())).chain([first.len()]);
        let first_column = first_column.max().unwrap_or_default();
        let second = rows
            .iter()
            .map(|[_, (_, b)]| b.len())
            .max()
            .unwrap_or_default();
        (first_column, second)
    };
    let widths = [label("Rule", &rules), label("Contract", &contracts)];
    let width = widths
        .iter()
        .map(|(a, b)| a + 2 + b)
        .max()
        .unwrap_or_default();
    let pad = |(first, _): (usize, usize)| width - first - 2;
    table(
        &mut out,
        styles,
        ("Rule", pad(widths[0])),
        rules.into_iter().zip(rule_counts),
    );
    let contract_rows = contracts.into_iter().zip(contract_counts);
    table(
        &mut out,
        styles,
        ("Contract", pad(widths[1])),
        contract_rows,
    );
    out
}

/// A table of `rows` under the heading `first`, after a blank line: the label in two columns,
/// the second at least `second` wide, then the counts; nothing without rows.
fn table(
    out: &mut String,
    styles: &Stylesheet,
    (first, second): (&str, usize),
    rows: impl Iterator<Item = ([(Cell, String); 2], [(Cell, String); 4])>,
) {
    let mut table: Vec<Vec<(Cell, String)>> = vec![
        [
            first,
            &" ".repeat(second),
            "Entries",
            "Sites",
            "Exact",
            "Heuristic",
        ]
        .map(|title| (Cell::Heading, title.to_owned()))
        .to_vec(),
    ];
    table.extend(rows.map(|(label, counts)| label.into_iter().chain(counts).collect()));
    if table.len() == 1 {
        return;
    }
    out.push('\n');
    for line in styles.rows(&table) {
        out.push_str(&line);
        out.push('\n');
    }
}
