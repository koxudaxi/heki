//! The array `heki check --output-format json` writes (the format check-1).

use crate::sources::end_of;
use crate::{Diagnostic, RelatedLocation, RunNotice, Stylesheet};
use heki_ast::text::Sources;
use heki_env::contract_label;
use serde::Serialize;

/// A contract a report is of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ReportContract {
    /// The kind of the contract: the key of its tables in the configuration (`write-owners`).
    pub kind: &'static str,
    /// The `name` of the contract, or the one heki derives for a contract without it.
    pub name: String,
}

/// A contract a report is of, with what its table tells a reader of the report.
#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ReportContract", deny_unknown_fields)]
pub struct WrittenContract<'c> {
    #[serde(flatten)]
    pub contract: ReportContract,
    /// Why the contract exists and what may change it, as its `rationale` says. Left out when
    /// unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<&'c str>,
    /// Whom to ask about it, as its `owner` says. Left out when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<&'c str>,
}

impl WrittenContract<'_> {
    /// The lines of the text output on those of `contracts` that say whom to ask or why they
    /// exist: each contract with its owner, and below it the reason.
    pub fn notes(contracts: &[Self], styles: &Stylesheet) -> Vec<String> {
        let mut out = Vec::new();
        let said = |c: &&Self| c.rationale.is_some() || c.owner.is_some();
        for contract in contracts.iter().filter(said) {
            let ReportContract { kind, name } = &contract.contract;
            let title = styles.heading(format!("{kind} {}", contract_label(name)));
            let owner = (contract.owner).map_or_else(String::new, |o| format!("  owner: {o}"));
            out.push(format!("{title}{owner}"));
            for (at, line) in contract
                .rationale
                .iter()
                .flat_map(|r| r.lines())
                .enumerate()
            {
                let label = if at == 0 { "why:" } else { "" };
                out.push(format!("  {label:4} {line}").trim_end().to_owned());
            }
        }
        out
    }
}

/// A place a report is about: a hop of its call chain, a definition.
#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RelatedLocation", deny_unknown_fields)]
struct WrittenRelated<'d> {
    #[serde(flatten)]
    location: &'d RelatedLocation,
    /// The 1-based line where `span` ends.
    end_line: u32,
    /// The 1-based byte column after the last byte of `span`.
    end_column: u32,
}

/// A report of `heki check`.
#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Diagnostic", deny_unknown_fields)]
pub struct WrittenDiagnostic<'d> {
    #[serde(flatten)]
    report: &'d Diagnostic,
    /// The 1-based line where `span` ends.
    end_line: u32,
    /// The 1-based byte column after the last byte of `span`.
    end_column: u32,
    /// The other places the report is about: the hops of a call chain, a definition.
    related: Vec<WrittenRelated<'d>>,
    /// The contracts a contract report is of, which `contract_locations` points at. Written to
    /// JSON only when not empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    contracts: Vec<WrittenContract<'d>>,
}

/// `diags` as a JSON array ([`json_text`]), then the `notices` that fail the run
/// ([`RunNotice::report`]).
pub fn render_json<'c>(
    diags: &[Diagnostic],
    notices: &[RunNotice],
    sources: &dyn Sources,
    contracts_of: &dyn Fn(&Diagnostic) -> Vec<WrittenContract<'c>>,
    on_one_line: bool,
) -> String {
    let failing: Vec<Diagnostic> = notices.iter().filter_map(RunNotice::report).collect();
    let written = diags.iter().chain(&failing).map(|d| {
        let related = d.related.iter().map(|r| {
            let (end_line, end_column) = end_of(sources, &r.path, r.span, (r.line, r.column));
            WrittenRelated {
                location: r,
                end_line,
                end_column,
            }
        });
        let (end_line, end_column) = end_of(sources, &d.path, d.span, (d.line, d.column));
        WrittenDiagnostic {
            report: d,
            end_line,
            end_column,
            related: related.collect(),
            contracts: contracts_of(d),
        }
    });
    json_text(&written.collect::<Vec<_>>(), on_one_line)
}

/// `value` as `heki check` writes it: indented, or with `on_one_line` as one line of JSON Lines.
pub fn json_text(value: &impl Serialize, on_one_line: bool) -> String {
    let text = if on_one_line {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    };
    // Reports and errors hold strings, numbers, and paths, which are written lossily.
    text.expect("reports serialize") + "\n"
}
