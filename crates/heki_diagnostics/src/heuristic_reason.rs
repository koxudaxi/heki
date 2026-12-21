//! One-line open-premise summary printed for heuristic reports in full text output.

use crate::style::paint;
use crate::{Certainty, Diagnostic, OpenRecord, Stylesheet};
use std::borrow::Cow;
use std::fmt::Write as _;

/// Populate `heuristic_reason` from `open_records` for `d` and any nested diagnostics held in
/// `takes_report_of` so cached full-text output matches cold output even if suppression restores a
/// nested heuristic report.
pub(crate) fn fill(d: &mut Diagnostic) {
    if d.certainty == Certainty::Heuristic && d.heuristic_reason.is_none() {
        d.heuristic_reason = summary(&d.open_records);
    }
    for inner in &mut d.takes_report_of {
        fill(inner);
    }
}

/// Write the `= why heuristic:` line for a heuristic report with open records, if any.
pub(crate) fn write_line(out: &mut String, d: &Diagnostic, styles: &Stylesheet) {
    if d.certainty != Certainty::Heuristic {
        return;
    }
    let why = d
        .heuristic_reason
        .as_deref()
        .map(Cow::Borrowed)
        .or_else(|| summary(&d.open_records).map(Cow::Owned));
    if let Some(why) = why {
        let equals = paint(styles.gutter, '=');
        let _ = writeln!(
            out,
            "  {equals} {}: {why}",
            paint(styles.related, "why heuristic")
        );
    }
}

/// A crisp one-line summary of the open premises or conditions explaining why a heuristic report
/// is not exact; `None` when no open records are present.
pub fn summary(records: &[OpenRecord]) -> Option<String> {
    if records.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::with_capacity(records.len());
    for r in records {
        let (label, cause, detail) = match r {
            OpenRecord::Premise(p) => (p.premise, p.cause, p.detail.as_deref()),
            OpenRecord::Condition(c) => (c.condition, c.cause, c.detail.as_deref()),
        };
        let words = cause.replace('-', " ");
        let item = match detail {
            Some(d) => format!("{label} ({words}: {d})"),
            None => format!("{label} ({words})"),
        };
        if !parts.contains(&item) {
            parts.push(item);
        }
    }
    Some(parts.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, OpenCondition, OpenPremise};

    #[test]
    fn formats_and_deduplicates_open_premises_and_conditions() {
        assert_eq!(summary(&[]), None);
        let records = vec![
            OpenRecord::Premise(OpenPremise {
                premise: "Every return",
                cause: "not-made-on-every-return",
                at: None,
                detail: None,
            }),
            OpenRecord::Premise(OpenPremise {
                premise: "Every return",
                cause: "not-made-on-every-return",
                at: None,
                detail: None,
            }),
            OpenRecord::Premise(OpenPremise {
                premise: "Every implementation",
                cause: "decorated",
                at: None,
                detail: Some("`pkg.f`".to_owned()),
            }),
            OpenRecord::Condition(OpenCondition {
                axis: Axis::Profitability,
                condition: "Trip count open",
                cause: "fixed-by-the-code",
                at: None,
                detail: None,
            }),
        ];
        assert_eq!(
            summary(&records).as_deref(),
            Some(
                "Every return (not made on every return); \
                 Every implementation (decorated: `pkg.f`); \
                 Trip count open (fixed by the code)"
            )
        );

        let mut d = Diagnostic {
            path: std::path::PathBuf::from("a.py"),
            line: 1,
            column: 1,
            span: crate::Span { start: 0, end: 0 },
            qualname: "f".into(),
            rule_code: "EFF101".into(),
            rule_slug: "async-blocking-call".into(),
            target: "time.sleep".into(),
            severity: crate::Severity::Warning,
            certainty: Certainty::Exact,
            consequence: None,
            message: "msg".into(),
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
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        };
        let styles = Stylesheet::plain();
        let mut out = String::new();
        write_line(&mut out, &d, &styles);
        assert!(out.is_empty());

        d.certainty = Certainty::Heuristic;
        write_line(&mut out, &d, &styles);
        assert!(out.is_empty());

        d.open_records = records;
        write_line(&mut out, &d, &styles);
        assert!(out.contains("= why heuristic: Every return (not made on every return)"));

        out.clear();
        let mut outer = d.clone();
        outer.certainty = Certainty::Exact;
        outer.open_records.clear();
        outer.heuristic_reason = None;
        outer.takes_report_of = vec![d.clone()];
        outer.fill_heuristic_reason();
        assert_eq!(outer.heuristic_reason, None);
        let nested = &mut outer.takes_report_of[0];
        nested.open_records.clear();
        write_line(&mut out, nested, &styles);
        assert!(out.contains("= why heuristic: Every return (not made on every return)"));
    }
}
