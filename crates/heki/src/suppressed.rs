//! `heki check --report-suppressed`: the reports that inline suppressions hid, as a JSON file.

use crate::check::Touched;
use crate::failure;
use anyhow::Result;
use heki_ast::LineIndex;
use heki_diagnostics::{BaselineKey, BaselineVersion, SuppressionForm, baseline_keys};
use heki_rules::project::{Hidden, HiddenBy, ProjectFile, ProjectSources};
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Serialize;
use std::path::Path;

/// The version of the document; it changes only when a field is removed or changes meaning.
const SCHEMA_VERSION: u32 = 1;

/// The file `heki check --report-suppressed` writes.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Document {
    /// The version of the file: 1.
    #[schemars(extend("const" = 1))]
    schema_version: u32,
    /// The reports the inline suppressions hid, one entry for each Ratchet baseline key a
    /// report counts sites under (a contract report reaching several members has one for each),
    /// sorted by baseline key, sites, report position, and directive position.
    suppressed: Vec<Entry>,
}

/// The JSON Schema of the file, as `docs/schemas/report-suppressed-1.json` publishes it.
pub(crate) fn schema() -> serde_json::Value {
    heki_env::published_schema::<Document>("report-suppressed-1", "heki check --report-suppressed")
}

/// One report an inline suppression hid.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Entry {
    /// The Ratchet baseline key the report is counted under.
    key: BaselineKey,
    /// The number of violation sites the hidden report counts under `key`.
    sites: u32,
    /// The code of the rule whose report was hidden.
    code: String,
    /// Relative to the project root, with forward slashes (display position of the hidden report,
    /// even when `key.path` is empty for a group rule).
    file: String,
    /// The qualified name of the function of the report's Ratchet baseline key: the function the
    /// report is in, or the cached property of a `MUT101` or `MUT111` report. None for a group
    /// rule or when empty.
    function: Option<String>,
    /// The target of the report's Ratchet baseline key, which the baseline counts it under: for
    /// a contract report, what its code reaches, as the baseline names it.
    target: String,
    /// The line of the hidden report.
    line: u32,
    /// The byte column of the hidden report.
    column: u32,
    /// The suppression that hid it.
    directive: Directive,
}

/// The suppression that hid a report.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Directive {
    /// `heki-ignore` (names rules), `heki-ignore-bare`, `noqa-code` (names rules), or
    /// `noqa-bare`.
    #[schemars(extend("enum" = ["heki-ignore", "heki-ignore-bare", "noqa-code", "noqa-bare"]))]
    kind: &'static str,
    /// The file of the comment, relative to the project root, with forward slashes.
    file: String,
    /// The line of the comment.
    line: u32,
    /// The byte column of the comment.
    column: u32,
}

fn kind(form: SuppressionForm, names_rules: bool) -> &'static str {
    match (form, names_rules) {
        (SuppressionForm::Heki, true) => "heki-ignore",
        (SuppressionForm::Heki, false) => "heki-ignore-bare",
        (SuppressionForm::Noqa, true) => "noqa-code",
        (SuppressionForm::Noqa, false) => "noqa-bare",
    }
}

/// The document of the reports `hidden` in `project`: those a run with `touched` shows, as the
/// run's output covers them. A baseline changes nothing in it: it counts reports, and a hidden
/// report is none.
fn document(
    hidden: &[Hidden],
    project: &ProjectSources<()>,
    touched: Option<&Touched>,
) -> Document {
    let files: FxHashMap<&Path, (&ProjectFile<()>, LineIndex)> = project
        .files
        .iter()
        .map(|f| (f.path.as_path(), (f, LineIndex::from_source(&f.source))))
        .collect();
    let mut suppressed: Vec<Entry> = hidden
        .iter()
        .filter(|h| Touched::shows(touched, &h.report))
        .filter_map(|h| {
            let d = &h.report;
            let (file, lines) = files.get(d.path.as_path())?;
            let keys = baseline_keys(d, file.rel.clone(), BaselineVersion::default());
            let HiddenBy::Comment(s) = &h.by;
            let (line, column) = lines.line_col(s.span.start);
            let entries = (keys.into_iter())
                .filter(|&(_, sites)| sites > 0)
                .map(|(key, sites)| Entry {
                    code: key.rule_code.clone(),
                    file: file.rel.clone(),
                    function: Some(key.qualname.clone()).filter(|q| !q.is_empty()),
                    target: key.target.clone(),
                    key,
                    sites,
                    line: d.line,
                    column: d.column,
                    directive: Directive {
                        kind: kind(s.form, !s.codes.is_empty()),
                        file: file.rel.clone(),
                        line,
                        column,
                    },
                })
                .collect::<Vec<Entry>>();
            Some(entries)
        })
        .flatten()
        .collect();
    suppressed.sort_by(|a, b| {
        (
            (&a.key, a.sites),
            (&a.file, a.line, a.column),
            (
                &a.directive.file,
                a.directive.line,
                a.directive.column,
                a.directive.kind,
            ),
        )
            .cmp(&(
                (&b.key, b.sites),
                (&b.file, b.line, b.column),
                (
                    &b.directive.file,
                    b.directive.line,
                    b.directive.column,
                    b.directive.kind,
                ),
            ))
    });
    Document {
        schema_version: SCHEMA_VERSION,
        suppressed,
    }
}

/// Write the document of `hidden` to `path`.
pub(crate) fn write(
    path: &Path,
    hidden: &[Hidden],
    project: &ProjectSources<()>,
    touched: Option<&Touched>,
) -> Result<()> {
    let text = serde_json::to_string_pretty(&document(hidden, project, touched))? + "\n";
    heki_ast::write_atomically(path, text.as_bytes()).map_err(|e| failure::unwritable(path, &e))?;
    Ok(())
}
