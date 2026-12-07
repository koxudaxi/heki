//! Diagnostics as the cache of `heki check` keeps them: every field a step after the analysis
//! reads (the baseline keys, the folding of root causes, what fails the run), and the paths as the
//! analysis wrote them. The output formats print another view of the same values.
//!
//! As a `with` module, it serializes and deserializes a `Vec<Diagnostic>`.

use super::{
    AllowedExample, Certainty, Consequence, ContractEntry, ContractLocation, Diagnostic, OpenRecord,
    RelatedLocation, Severity, Span, TextEdit, UnresolvedSite,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::PathBuf;

/// Every field of [`Diagnostic`]: a field added there fails to build until it is added here.
#[derive(Serialize, Deserialize)]
#[serde(remote = "Diagnostic")]
struct Whole {
    path: PathBuf,
    line: u32,
    column: u32,
    span: Span,
    qualname: String,
    rule_code: String,
    rule_slug: String,
    target: String,
    severity: Severity,
    certainty: Certainty,
    consequence: Option<Consequence>,
    message: String,
    help: Option<String>,
    evidence: Option<String>,
    blocker: Option<String>,
    related: Vec<RelatedLocation>,
    contract_locations: Vec<ContractLocation>,
    fix: Option<Vec<TextEdit>>,
    sites: u32,
    unresolved_sites: Vec<UnresolvedSite>,
    fold_key: Option<String>,
    // What the rules record while they run (the open premises of a heuristic report, the entries
    // an access matched): read by the rules and by `heki recommend`, never after `heki check`'s
    // analysis.
    #[serde(skip)]
    open_records: Vec<OpenRecord>,
    contracts: Vec<u32>,
    #[serde(skip)]
    contract_entries: Vec<ContractEntry>,
    allowed_examples: Vec<AllowedExample>,
    group: bool,
    key_target: Option<String>,
    key_module: Option<String>,
    fails_run_by_config: bool,
    baseline_never: bool,
}

struct Kept<'d>(&'d Diagnostic);

impl Serialize for Kept<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Whole::serialize(self.0, serializer)
    }
}

struct Restored(Diagnostic);

impl<'de> Deserialize<'de> for Restored {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Whole::deserialize(deserializer).map(Self)
    }
}

/// `diags` in the cache's form.
///
/// # Errors
///
/// The serializer's.
pub fn serialize<S: Serializer>(diags: &[Diagnostic], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(diags.iter().map(Kept))
}

/// The diagnostics [`serialize`] wrote.
///
/// # Errors
///
/// The deserializer's, for a value [`serialize`] did not write.
pub fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Diagnostic>, D::Error> {
    let restored = Vec::<Restored>::deserialize(deserializer)?;
    Ok(restored.into_iter().map(|r| r.0).collect())
}
