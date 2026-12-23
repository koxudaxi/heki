//! Text report summaries, rule-page footers, and 1-line `invalid-syntax` collapsing for
//! `heki check`.

use crate::check::{log_line, shown_path};
use crate::color::print_part;
use crate::{CheckArgs, OutputFormat};
use heki_ast::text::Sources;
use heki_diagnostics::{
    Cell, Certainty, Diagnostic, NoticeKind, RunNotice, Stylesheet, path_text, render, render_json,
};
use heki_env::problem::INVALID_SYNTAX;
use heki_env::{HekiConfig, Severity};
use heki_rules::project::FileError;
use heki_rules::recommend;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

/// Print `diags` and `notices` in the output format of `args`, `diags` with the contracts of
/// `cfg`. A `--watch` prints one result after another: each as one line of JSON.
pub(crate) fn print_reports(
    args: &CheckArgs,
    diags: &[Diagnostic],
    notices: &[RunNotice],
    styles: &Stylesheet,
    sources: &dyn Sources,
    cfg: &HekiConfig,
) {
    use heki_diagnostics::OutputFormat as Format;
    let format = match args.output_format {
        OutputFormat::Json => {
            let contracts = |d: &Diagnostic| heki_rules::contracts_of(cfg, d);
            return print!("{}", render_json(diags, sources, &contracts, args.watch));
        }
        OutputFormat::Full => Format::Full,
        OutputFormat::Concise => Format::Concise,
        OutputFormat::Github => Format::Github,
        OutputFormat::Sarif => Format::Sarif,
    };
    print!("{}", render(diags, notices, format, styles, sources));
}

/// Show individual `invalid-syntax` diagnostics in text output up to this many files of one
/// severity; above this threshold, collapse them into a single summary line unless
/// `--show-parse-errors` is passed.
pub(crate) const MAX_INDIVIDUAL_SYNTAX_ERRORS: usize = 5;

/// Summary of the `invalid-syntax` reports of one severity collapsed out of text output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollapsedSyntax {
    severity: Severity,
    pub(crate) count: usize,
    pub(crate) examples: Vec<String>,
    /// Whether these reports fail the run.
    pub(crate) fails_run: bool,
}

impl CollapsedSyntax {
    /// The `invalid-syntax` reports of `severity` in `diags`, when they are of more than
    /// [`MAX_INDIVIDUAL_SYNTAX_ERRORS`] files.
    fn of(diags: &[Diagnostic], severity: Severity, fail_on: Severity) -> Option<Self> {
        let of_severity = |d: &&Diagnostic| d.rule_code == INVALID_SYNTAX && d.severity == severity;
        let reports: Vec<&Diagnostic> = diags.iter().filter(of_severity).collect();
        (reports.len() > MAX_INDIVIDUAL_SYNTAX_ERRORS).then(|| Self {
            severity,
            count: reports.len(),
            examples: (reports.iter().take(recommend::MAX_EXAMPLES))
                .map(|d| path_text(&d.path))
                .collect(),
            fails_run: reports.iter().any(|d| d.fails_run(fail_on)),
        })
    }
}

/// Filter `invalid-syntax` reports out of `diags` when rendering text output with more than
/// [`MAX_INDIVIDUAL_SYNTAX_ERRORS`] syntax-error files of one severity and `show_parse_errors` is
/// false. The severities are counted apart: a broken application file, an error, is not lost
/// among the broken files of the tests, which are warnings.
pub(crate) fn collapse_syntax_errors(
    diags: &[Diagnostic],
    text: bool,
    show_parse_errors: bool,
    fail_on: Severity,
) -> (Cow<'_, [Diagnostic]>, Vec<CollapsedSyntax>) {
    if !text || show_parse_errors {
        return (Cow::Borrowed(diags), Vec::new());
    }
    let collapsed: Vec<CollapsedSyntax> = ([Severity::Error, Severity::Warning].into_iter())
        .filter_map(|severity| CollapsedSyntax::of(diags, severity, fail_on))
        .collect();
    if collapsed.is_empty() {
        return (Cow::Borrowed(diags), collapsed);
    }
    let kept = |d: &&Diagnostic| {
        d.rule_code != INVALID_SYNTAX || collapsed.iter().all(|c| c.severity != d.severity)
    };
    let kept = diags.iter().filter(kept).cloned().collect();
    (Cow::Owned(kept), collapsed)
}

/// Concise 1-line note printed on stderr when `invalid-syntax` reports were collapsed.
pub(crate) fn collapsed_syntax_note(collapsed: &CollapsedSyntax) -> String {
    let mut listed: Vec<String> = collapsed
        .examples
        .iter()
        .map(|p| format!("`{p}`"))
        .collect();
    listed.push("...".to_owned());
    let failing = if collapsed.fails_run {
        " and fail the run"
    } else {
        ""
    };
    format!(
        "{} file(s) do not parse{failing} ({}): fix them, or leave them out with `extend-exclude`. `--show-parse-errors` lists each.",
        collapsed.count,
        listed.join(", ")
    )
}

/// The last line of a text run, with the number of file errors it reports and whether an error
/// it printed above fails it; `touched` is the number of analyzed files `--touched` names, and
/// `since` is `(git_ref, changed_file_count)` when `--since` is active.
#[allow(clippy::too_many_arguments)]
pub(crate) fn summary(
    diags: &[Diagnostic],
    errors: usize,
    failed: bool,
    (files, unparsed): (usize, usize),
    baseline: Option<(&Path, usize)>,
    touched: Option<usize>,
    since: Option<(&str, usize)>,
    checked_rules: &str,
    styles: &Stylesheet,
) {
    let what = if baseline.is_some() && since.is_none() {
        "Ratchet regression(s)"
    } else {
        "diagnostic(s)"
    };
    let found = diags.len();
    let count = |severity| diags.iter().filter(|d| d.severity == severity).count();
    let (error_count, warning_count) = (count(Severity::Error), count(Severity::Warning));
    let heuristic = (diags.iter())
        .filter(|d| d.certainty == Certainty::Heuristic)
        .count();
    let heuristic = match heuristic {
        0 => String::new(),
        n => format!(" ({n} heuristic)"),
    };
    let checked = files + unparsed;
    let scope = if let Some((git_ref, changed)) = since {
        format!("in changes since {git_ref} ({changed} changed file(s), {files} file(s) analyzed)")
    } else {
        match touched.filter(|_| baseline.is_none()) {
            None => format!("in {checked} file(s)"),
            Some(touched) => format!("for {touched} touched file(s) ({files} file(s) analyzed)"),
        }
    };
    let line = match (found, errors, failed, touched, since) {
        (0, 0, false, None, Some((git_ref, changed))) => format!(
            "No new reports in changes since {git_ref} ({changed} changed file(s), {files} file(s) analyzed)."
        ),
        (0, 0, false, None, None) => match baseline {
            Some((path, held)) if held > 0 => format!(
                "{checked_rules}: no reports besides the {held} recorded in {}.",
                shown_path(path).display()
            ),
            _ => format!("{checked_rules}: no reports."),
        },
        // Only warnings: the line says what was checked, as a run with no report does.
        (_, 0, false, None, None) if baseline.is_none() && error_count == 0 => {
            format!("{checked_rules}: no errors, {warning_count} warning(s){heuristic}.")
        }
        (0, 0, false, Some(_), None) if baseline.is_some() => {
            format!("No Ratchet regressions {scope}.")
        }
        (0, 0, false, Some(touched), None) => format!(
            "No reports in or through {touched} touched file(s) ({files} file(s) analyzed)."
        ),
        (0, 0, true, _, _) => format!("Found 0 {what} {scope}; the errors above fail the run."),
        (0, errors, failed, _, _) => {
            let notices = if failed {
                ", and the errors above fail the run"
            } else {
                ""
            };
            format!("Found 0 {what} {scope}; {errors} file(s) could not be analyzed{notices}.")
        }
        (found, errors, _, _, _) => {
            let unanalyzed = match errors {
                0 => String::new(),
                n => format!("; {n} file(s) could not be analyzed"),
            };
            let line = match baseline.filter(|_| since.is_none()) {
                Some(_) => format!(
                    "{} {}{heuristic}{unanalyzed}.",
                    styles.heading(format!("Found {found} {what} {scope}:")),
                    styles.severity_counts(error_count, warning_count, ", "),
                ),
                None => format!(
                    "{} {} {scope}{heuristic}{unanalyzed}.",
                    styles.heading("Found"),
                    styles.severity_counts(error_count, warning_count, " and "),
                ),
            };
            eprintln!("{line}");
            return;
        }
    };
    eprintln!("{}", styles.heading(line));
}

/// The note of a run over touched files without a baseline that leaves out `not_shown` reports
/// failing it at its `fail-on`, in every format.
pub(crate) fn not_shown_note(not_shown: usize, fmt: OutputFormat) {
    if not_shown > 0 {
        log_line(
            fmt,
            &format!(
                "note: {not_shown} report(s) that would fail the run are not shown, as they do not touch the touched files; run `heki check` without `--touched` to see them"
            ),
        );
    }
}

/// Add to `diags`, in report order, the reports of the files of `errors` that do not parse or
/// decode ([`FileError::diagnostic`]): a baseline then records them, and they fail the run as
/// their severity says.
pub(crate) fn add_file_reports(diags: &mut Vec<Diagnostic>, errors: &[FileError]) {
    for report in errors.iter().filter_map(FileError::diagnostic) {
        let at = diags.partition_point(|d| d.sort_key() <= report.sort_key());
        diags.insert(at, report);
    }
}

/// A sentence on the whole run, which does not fail it.
pub(crate) fn warning_at_no_file(message: String) -> RunNotice {
    RunNotice {
        kind: NoticeKind::Execution,
        level: Severity::Warning,
        path: None,
        position: None,
        message,
    }
}

/// The notes a text run ends with; `passed` when it shows nothing.
pub(crate) fn closing_lines(notes: [Option<String>; 3], passed: bool) {
    let lines = notes.into_iter().flatten();
    // A run that shows nothing prints at most three lines: no blank line sets the notes apart
    // from reports.
    if passed {
        lines.for_each(|line| eprintln!("{line}"));
    } else {
        print_part(lines);
    }
}

/// After the summary of the full text format: where each reported rule is explained, one aligned
/// row per rule: its code, its name, the `heki rule` command, and its page.
pub(crate) fn rule_pages(diags: &[Diagnostic], styles: &Stylesheet) {
    let rules: BTreeMap<&str, &str> = diags
        .iter()
        .map(|d| (d.rule_code.as_str(), d.rule_slug.as_str()))
        .collect();
    let rows: Vec<Vec<(Cell, String)>> = (rules.into_iter())
        .map(|(code, slug)| {
            // A report of no rule (`invalid-syntax`, the reports on suppression comments) has no
            // `heki rule` page: its name, if it has one besides its code, and the page only.
            let name = if code == slug { "" } else { slug };
            let command = match heki_rules::find_rule(code) {
                Some(_) => format!("heki rule {code}"),
                None => String::new(),
            };
            vec![
                (Cell::RuleCode, code.to_owned()),
                (Cell::Plain, name.to_owned()),
                (Cell::Dim, command),
                (Cell::Dim, heki_env::problem::rule_page(slug)),
            ]
        })
        .collect();
    print_part(styles.rows(&rows));
}

/// After the summary of a text format: the reports it shows that do not fail the run at `fail_on`
/// ([`heki_rules::not_failing_note`]); `baseline` when the reports shown are Ratchet regressions.
pub(crate) fn not_failing_hint(
    diags: &[Diagnostic],
    fail_on: Severity,
    baseline: bool,
) -> Option<String> {
    let passing = diags.iter().filter(|d| !d.fails_run(fail_on)).count();
    (fail_on == Severity::Error && passing > 0).then(|| {
        let which = if baseline {
            "regression(s)"
        } else {
            "report(s) shown now"
        };
        heki_rules::not_failing_note(passing, which)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_ast::Span;
    use std::path::PathBuf;

    fn diag(path: &str, code: &str) -> Diagnostic {
        Diagnostic {
            path: PathBuf::from(path),
            line: 1,
            column: 1,
            span: Span { start: 0, end: 1 },
            qualname: "<module>".to_owned(),
            rule_code: code.to_owned(),
            rule_slug: code.to_owned(),
            target: Default::default(),
            severity: Severity::Error,
            certainty: Certainty::Exact,
            consequence: None,
            message: Default::default(),
            help: None,
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            heuristic_reason: None,
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
        }
    }

    #[test]
    fn collapses_only_when_text_and_above_threshold() {
        let mut diags: Vec<Diagnostic> = (1..=6)
            .map(|i| diag(&format!("tests/bad{i}.py"), INVALID_SYNTAX))
            .collect();
        diags.push(diag("app.py", "EFF101"));

        let (kept, collapsed) = collapse_syntax_errors(&diags, true, false, Severity::Error);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].rule_code, "EFF101");
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].count, 6);
        assert_eq!(
            collapsed_syntax_note(&collapsed[0]),
            "6 file(s) do not parse and fail the run (`tests/bad1.py`, `tests/bad2.py`, `tests/bad3.py`, ...): fix them, or leave them out with `extend-exclude`. `--show-parse-errors` lists each."
        );

        let mut warnings = diags.clone();
        for d in &mut warnings {
            d.severity = Severity::Warning;
        }
        let (_, passing) = collapse_syntax_errors(&warnings, true, false, Severity::Error);
        assert_eq!(
            collapsed_syntax_note(&passing[0]),
            "6 file(s) do not parse (`tests/bad1.py`, `tests/bad2.py`, `tests/bad3.py`, ...): fix them, or leave them out with `extend-exclude`. `--show-parse-errors` lists each."
        );

        let (shown, none) = collapse_syntax_errors(&diags, true, true, Severity::Error);
        assert_eq!(shown.len(), 7);
        assert!(none.is_empty());

        let (json_kept, none) = collapse_syntax_errors(&diags, false, false, Severity::Error);
        assert_eq!(json_kept.len(), 7);
        assert!(none.is_empty());

        let small: Vec<Diagnostic> = diags[..5].to_vec();
        let (small_kept, none) = collapse_syntax_errors(&small, true, false, Severity::Error);
        assert_eq!(small_kept.len(), 5);
        assert!(none.is_empty());
    }
}
