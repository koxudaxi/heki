//! Diagnostics as the cache of `heki check` keeps them: every field a step after the analysis
//! reads (the baseline keys, the folding of root causes, what fails the run), and the paths as the
//! analysis wrote them. The output formats print another view of the same values.
//!
//! As a `with` module, it serializes and deserializes a `Vec<Diagnostic>`.

use super::{
    AllowedExample, Certainty, Consequence, ContractEntry, ContractLocation, Diagnostic, FoldKey,
    OpenRecord, Reached, ReadAccess, RelatedLocation, Severity, Span, TextEdit, UnresolvedCall,
    UnresolvedRead, UnresolvedSite, UnresolvedWrite,
};
use heki_ast::text::{KeyText, Text, stored as text};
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
    #[serde(with = "text::key")]
    target: KeyText,
    severity: Severity,
    certainty: Certainty,
    consequence: Option<Consequence>,
    #[serde(with = "text")]
    message: Text,
    #[serde(with = "text::option")]
    help: Option<Text>,
    #[serde(with = "text::option")]
    evidence: Option<Text>,
    #[serde(with = "text::option")]
    blocker: Option<Text>,
    #[serde(with = "kept_related")]
    related: Vec<RelatedLocation>,
    contract_locations: Vec<ContractLocation>,
    #[serde(with = "kept_fix")]
    fix: Option<Vec<TextEdit>>,
    sites: u32,
    #[serde(with = "tagged_sites")]
    unresolved_sites: Vec<UnresolvedSite>,
    fold_key: Option<FoldKey>,
    // What the rules record while they run (the open premises of a heuristic report, the entries
    // an access matched), for `heki recommend` and the end of a check, which no kept report
    // reaches: `heuristic_reason` keeps what the text of the report shows of the premises.
    #[serde(skip)]
    open_records: Vec<OpenRecord>,
    heuristic_reason: Option<String>,
    contracts: Vec<u32>,
    #[serde(skip)]
    contract_entries: Vec<ContractEntry>,
    allowed_examples: Vec<AllowedExample>,
    group: bool,
    key_target: Option<String>,
    key_module: Option<String>,
    reached: Vec<Reached>,
    key_qualname: Option<String>,
    folded: Vec<(String, u32)>,
    fails_run_by_config: bool,
    baseline_never: bool,
}

/// Whether the cache keeps the same of the reports of a file in two states: it may have given
/// back those of one, which are then without what no kept report has ([`Whole`]).
pub fn kept_alike(now: Option<&Vec<Diagnostic>>, then: Option<&Vec<Diagnostic>>) -> bool {
    let kept = |report: &Diagnostic| Diagnostic {
        open_records: Vec::new(),
        contract_entries: Vec::new(),
        ..report.clone()
    };
    let all = |reports: &Vec<Diagnostic>| reports.iter().map(kept).collect::<Vec<_>>();
    now == then || now.map(all) == then.map(all)
}

/// The related locations of a report, their messages as the cache keeps texts.
mod kept_related {
    use super::{RelatedLocation, StoredRelated};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct KeptRelated(#[serde(with = "StoredRelated")] RelatedLocation);

    pub fn serialize<S: Serializer>(
        related: &[RelatedLocation],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let kept: Vec<KeptRelated> = related.iter().cloned().map(KeptRelated).collect();
        kept.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<RelatedLocation>, D::Error> {
        let kept = Vec::<KeptRelated>::deserialize(deserializer)?;
        Ok(kept.into_iter().map(|k| k.0).collect())
    }
}

/// Every field of [`RelatedLocation`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "RelatedLocation")]
struct StoredRelated {
    path: PathBuf,
    line: u32,
    column: u32,
    span: Span,
    #[serde(with = "text")]
    message: Text,
}

/// The edits of a report's fix, their replacements as the cache keeps texts.
mod kept_fix {
    use super::{StoredEdit, TextEdit};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct KeptEdit(#[serde(with = "StoredEdit")] TextEdit);

    pub fn serialize<S: Serializer>(
        fix: &Option<Vec<TextEdit>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let kept: Option<Vec<KeptEdit>> =
            (fix.as_ref()).map(|edits| edits.iter().cloned().map(KeptEdit).collect());
        kept.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<TextEdit>>, D::Error> {
        let kept = Option::<Vec<KeptEdit>>::deserialize(deserializer)?;
        Ok(kept.map(|edits| edits.into_iter().map(|k| k.0).collect()))
    }
}

/// Every field of [`TextEdit`].
#[derive(Serialize, Deserialize)]
#[serde(remote = "TextEdit")]
struct StoredEdit {
    span: Span,
    #[serde(with = "text")]
    replacement: Text,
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

// The three site types below name `serialize_with` on their last field. It changes nothing (it
// is `Serialize::serialize`), but a remote derive whose fields have no attribute of ours maps
// its generated `serialize` to no source line, and serde 1.0.230 stopped hiding that function
// from coverage as derived code, so the derive line counted as unreached.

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
    #[serde(serialize_with = "Serialize::serialize")]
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
    #[serde(serialize_with = "Serialize::serialize")]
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
    #[serde(serialize_with = "Serialize::serialize")]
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
