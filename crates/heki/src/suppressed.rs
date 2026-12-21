//! `heki check --report-suppressed`: the reports that inline suppressions hid, as a JSON file.

use crate::check::Touched;
use crate::failure;
use anyhow::Result;
use heki_ast::LineIndex;
use heki_diagnostics::{BaselineKey, BaselineVersion, SuppressionForm, baseline_keys};
use heki_rules::project::{Hidden, HiddenBy, ProjectFile, ProjectSources};
use rustc_hash::{FxHashMap, FxHashSet};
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
    /// sorted by file, function, code, target, and position.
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
    let mut shown_keys = Vec::new();
    let mut covered: FxHashSet<(BaselineKey, &Path, u32)> = FxHashSet::default();
    for h in hidden.iter().filter(|h| Touched::shows(touched, &h.report)) {
        let d = &h.report;
        let Some((file, lines)) = files.get(d.path.as_path()) else {
            continue;
        };
        let keys = baseline_keys(d, file.rel.clone(), BaselineVersion::default());
        for (key, sites) in &keys {
            if *sites > 0 {
                covered.insert((key.clone(), d.path.as_path(), d.span.start));
            }
        }
        shown_keys.push((h, file, lines, keys));
    }

    // `count_reached_once` assigns a shared member's sites to the first overlapping report at a
    // place and sets `r.sites = 0` on the others before `Touched::shows` filters reports. Only
    // when a shown report has an uncovered 0-site key do we inspect hidden reports at those exact
    // places to recover its positive site count, keeping the common path allocation-free.
    let mut missing_places: FxHashSet<(&Path, u32)> = FxHashSet::default();
    let mut missing_keys: FxHashSet<(BaselineKey, &Path, u32)> = FxHashSet::default();
    for (h, _, _, keys) in &shown_keys {
        let d = &h.report;
        for (key, raw_sites) in keys {
            if *raw_sites == 0 {
                let place = (key.clone(), d.path.as_path(), d.span.start);
                if !covered.contains(&place) {
                    missing_places.insert((d.path.as_path(), d.span.start));
                    missing_keys.insert(place);
                }
            }
        }
    }

    let mut known_sites: FxHashMap<(BaselineKey, &Path, u32), u32> = FxHashMap::default();
    if !missing_keys.is_empty() {
        for h in hidden {
            let d = &h.report;
            if !missing_places.contains(&(d.path.as_path(), d.span.start)) {
                continue;
            }
            let Some((file, _)) = files.get(d.path.as_path()) else {
                continue;
            };
            for (key, sites) in baseline_keys(d, file.rel.clone(), BaselineVersion::default()) {
                if sites > 0 {
                    let place = (key, d.path.as_path(), d.span.start);
                    if missing_keys.contains(&place) {
                        let slot = known_sites.entry(place).or_default();
                        *slot = (*slot).max(sites);
                    }
                }
            }
        }
    }

    let mut suppressed: Vec<Entry> = Vec::new();
    for (h, file, lines, keys) in shown_keys {
        let d = &h.report;
        let HiddenBy::Comment(s) = &h.by;
        let (line, column) = lines.line_col(s.span.start);
        for (key, raw_sites) in keys {
            let sites = if raw_sites > 0 {
                raw_sites
            } else {
                let place = (key.clone(), d.path.as_path(), d.span.start);
                if !covered.insert(place.clone()) {
                    continue;
                }
                known_sites
                    .get(&place)
                    .copied()
                    .unwrap_or_else(|| d.sites.max(1))
            };
            suppressed.push(Entry {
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
            });
        }
    }
    suppressed.sort_by(|a, b| {
        (
            (&a.file, &a.function, &a.code, &a.target),
            (a.line, a.column),
            (
                &a.directive.file,
                a.directive.line,
                a.directive.column,
                a.directive.kind,
            ),
            (&a.key, a.sites),
        )
            .cmp(&(
                (&b.file, &b.function, &b.code, &b.target),
                (b.line, b.column),
                (
                    &b.directive.file,
                    b.directive.line,
                    b.directive.column,
                    b.directive.kind,
                ),
                (&b.key, b.sites),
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
