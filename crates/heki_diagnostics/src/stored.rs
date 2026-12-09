//! Diagnostics as the cache of `heki check` keeps them: every field a step after the analysis
//! reads (the baseline keys, the folding of root causes, what fails the run), and the paths as the
//! analysis wrote them. The output formats print another view of the same values.
//!
//! As a `with` module, it serializes and deserializes a `Vec<Diagnostic>`.

use super::{
    AllowedExample, Certainty, Consequence, ContractEntry, ContractLocation, Diagnostic, FoldKey,
    OpenRecord, ReadAccess, RelatedLocation, Severity, Span, TextEdit, UnresolvedCall,
    UnresolvedRead, UnresolvedSite, UnresolvedWrite,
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
    #[serde(with = "tagged_sites")]
    unresolved_sites: Vec<UnresolvedSite>,
    fold_key: Option<FoldKey>,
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

/// The sites a report stands for, tagged by their kind ([`StoredSite`]).
mod tagged_sites {
    use super::{StoredSite as Tagged, UnresolvedSite};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        sites: &[UnresolvedSite],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let tagged: Vec<Tagged> = (sites.iter().cloned())
            .map(|site| match site {
                UnresolvedSite::Call(c) => Tagged::Call(c),
                UnresolvedSite::Read(r) => Tagged::Read(r),
                UnresolvedSite::Write(w) => Tagged::Write(w),
            })
            .collect();
        tagged.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<UnresolvedSite>, D::Error> {
        let tagged = Vec::<Tagged>::deserialize(deserializer)?;
        Ok((tagged.into_iter())
            .map(|site| match site {
                Tagged::Call(c) => UnresolvedSite::Call(c),
                Tagged::Read(r) => UnresolvedSite::Read(r),
                Tagged::Write(w) => UnresolvedSite::Write(w),
            })
            .collect())
    }
}

/// An unresolved site as the cache keeps it: tagged by its kind, with its span, which the
/// output leaves out. The output writes sites untagged, which a trace of the cache's layout
/// cannot follow (`deserialize_any`).
#[derive(Serialize, Deserialize)]
pub enum StoredSite {
    Call(#[serde(with = "StoredCall")] UnresolvedCall),
    Read(#[serde(with = "StoredRead")] UnresolvedRead),
    Write(#[serde(with = "StoredWrite")] UnresolvedWrite),
}

/// Every field of [`UnresolvedCall`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "UnresolvedCall")]
struct StoredCall {
    path: PathBuf,
    line: u32,
    column: u32,
    function: String,
    callee: Option<String>,
    reason: String,
    parameter: Option<String>,
    span: Span,
}

/// Every field of [`UnresolvedRead`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "UnresolvedRead")]
struct StoredRead {
    path: PathBuf,
    line: u32,
    column: u32,
    function: String,
    attribute: Option<String>,
    kind: String,
    access: ReadAccess,
    span: Span,
}

/// Every field of [`UnresolvedWrite`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "UnresolvedWrite")]
struct StoredWrite {
    path: PathBuf,
    line: u32,
    column: u32,
    function: String,
    attribute: Option<String>,
    kind: String,
    span: Span,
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

/// [`serialize`] of the diagnostics `diags` points to.
///
/// # Errors
///
/// The serializer's.
pub fn serialize_refs<S: Serializer>(
    diags: &[&Diagnostic],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(diags.iter().map(|d| Kept(d)))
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
