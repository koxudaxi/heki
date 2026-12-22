//! `heki check --output-format-json-schema TARGET`: the JSON Schema of one JSON format heki
//! writes, as `docs/schemas/` publishes it (`scripts/build_docs.py` writes the files from here).
//!
//! Every schema is derived from the types that serialize the format. A format that has no
//! `version` field has the version in its name: a change that breaks a reader makes a new schema
//! with the next number and keeps the old one.

use crate::inspect::{Entry, InspectError};
use crate::{AssumptionRecord, JsonSchemaTarget, RemovedRecord, RuleRecord};
use heki_diagnostics::{BaselineVersion, WrittenDiagnostic};
use heki_env::published_schema;
use heki_rules::contract_view::ContractsReport;
use heki_rules::import_view::ImportsReport;
use heki_rules::snapshot::SummarySnapshot;
use schemars::JsonSchema;
use serde_json::Value;

/// `heki rule` prints one rule, or an array of every rule, or with `--removed` an array of the
/// rule codes heki no longer has.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum RuleOutput {
    One(Box<RuleRecord>),
    All(Vec<RuleRecord>),
    Removed(Vec<RemovedRecord>),
}

/// `heki inspect` prints one report or error, or with `-` an array of them.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum InspectOutput {
    One(Entry),
    Each(Vec<Entry>),
}

/// `heki inspect --imports` prints a report, or the error of a name that names no module.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum ImportsOutput {
    Report(ImportsReport),
    Error(InspectError),
}

/// The schema of `target`, pretty printed.
pub(crate) fn json_schema(target: JsonSchemaTarget) -> String {
    use JsonSchemaTarget as T;
    let schema: Value = match target {
        T::GeneratePrompt => return include_str!("generate_prompt.schema.json").to_owned(),
        T::Check1 => {
            published_schema::<Vec<WrittenDiagnostic>>("check-1", "heki check --output-format json")
        }
        T::ReportSuppressed1 => crate::suppressed::schema(),
        T::SummarySnapshot2 => published_schema::<SummarySnapshot>(
            "summary-snapshot-2",
            "heki snapshot, the summary snapshot file",
        ),
        T::Baseline1 => heki_diagnostics::baseline_schema(BaselineVersion::V1),
        T::Baseline2 => heki_diagnostics::baseline_schema(BaselineVersion::V2),
        T::Baseline3 => heki_diagnostics::baseline_schema(BaselineVersion::V3),
        T::Baseline4 => heki_diagnostics::baseline_schema(BaselineVersion::V4),
        T::Baseline5 => heki_diagnostics::baseline_schema(BaselineVersion::V5),
        T::Baseline6 => heki_diagnostics::baseline_schema(BaselineVersion::V6),
        T::Baseline7 => heki_diagnostics::baseline_schema(BaselineVersion::V7),
        T::Baseline8 => heki_diagnostics::baseline_schema(BaselineVersion::V8),
        T::BaselineUpgrade1 => published_schema::<heki_diagnostics::BaselineUpgrade>(
            "baseline-upgrade-1",
            "heki baseline upgrade --output-format json",
        ),
        T::BaselineSummary2 => crate::baseline::schema(),
        T::Inspect1 => {
            published_schema::<InspectOutput>("inspect-1", "heki inspect --output-format json")
        }
        T::InspectImports1 => published_schema::<ImportsOutput>(
            "inspect-imports-1",
            "heki inspect --imports --output-format json",
        ),
        T::InspectContracts1 => published_schema::<ContractsReport>(
            "inspect-contracts-1",
            "heki inspect --contracts --output-format json",
        ),
        T::Rule3 => published_schema::<RuleOutput>("rule-3", "heki rule --output-format json"),
        T::Assumptions1 => {
            published_schema::<Vec<AssumptionRecord>>("assumptions-1", "heki assumptions --json")
        }
        T::Error1 => published_schema::<crate::failure::ErrorOutput>(
            "error-1",
            "What a failed command writes with --output-format json",
        ),
        T::Config1 => heki_env::config_schema("config-1", "heki.toml and [tool.heki]"),
    };
    let mut text = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    text.push('\n');
    text
}
