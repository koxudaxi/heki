//! The `full` text format.

use crate::sources::line_of;
use crate::style::paint;
use crate::{Diagnostic, Stylesheet, heuristic_reason, path_text, severity_label, write_excerpt};
use heki_ast::Span;
use heki_ast::text::Sources;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

pub(crate) fn render_full(
    diags: &[Diagnostic],
    styles: &Stylesheet,
    sources: &dyn Sources,
) -> String {
    let mut out = String::new();
    for entry in entries(diags) {
        write_entry(&mut out, &entry, styles, sources);
    }
    out
}

/// What the reports of one entry have in common: their file and span, and each related location
/// as it is printed.
type Shown<'d> = (&'d Path, Span, Vec<(&'d Path, u32, u32, &'d str)>);

fn shown(d: &Diagnostic) -> Shown<'_> {
    let related = (d.related.iter())
        .map(|r| (r.path.as_path(), r.line, r.column, r.message.as_str()))
        .collect();
    (&d.path, d.span, related)
}

/// The reports of each printed entry, in report order. A contract forbids what a default rule
/// may report too, at the same place and through the same calls: the reports of such a place
/// are one entry. Every other report is an entry of its own.
fn entries(diags: &[Diagnostic]) -> Vec<Vec<&Diagnostic>> {
    let mut of_contracts: BTreeMap<Shown<'_>, Option<usize>> = (diags.iter())
        .filter(|d| !d.contracts.is_empty())
        .map(|d| (shown(d), None))
        .collect();
    let mut entries: Vec<Vec<&Diagnostic>> = Vec::with_capacity(diags.len());
    for d in diags {
        if let Some(entry) = of_contracts.get_mut(&shown(d)) {
            if let Some(entry) = *entry {
                entries[entry].push(d);
                continue;
            }
            *entry = Some(entries.len());
        }
        entries.push(vec![d]);
    }
    entries
}

/// The heading line of each report and what they have in common once. In an entry of several
/// reports, what one of them says of its own stands under its heading.
fn write_entry(
    out: &mut String,
    entry: &[&Diagnostic],
    styles: &Stylesheet,
    sources: &dyn Sources,
) {
    let equals = paint(styles.gutter, '=');
    let write_help = |out: &mut String, d: &Diagnostic| {
        if let Some(help) = &d.help {
            let _ = writeln!(
                out,
                "  {equals} {}: {}",
                paint(styles.help, "help"),
                help.as_str()
            );
        }
    };
    let alone = entry.len() == 1;
    for d in entry {
        // A report of no rule (`invalid-syntax`) has a name only.
        let slug = (d.rule_slug != d.rule_code).then(|| format!(" ({})", d.rule_slug));
        let _ = writeln!(
            out,
            "{} {}{} {} {}",
            styles.location(&path_text(&d.path), d.line, d.column),
            paint(styles.rule_code, &d.rule_code),
            slug.unwrap_or_default(),
            severity_label(d, styles),
            d.message.as_str()
        );
        if !alone {
            heuristic_reason::write_line(out, d, styles);
            write_help(out, d);
        }
    }
    let first = entry[0];
    if let Some(text) = line_of(sources, &first.path, first.line) {
        let severity = styles.severity(first.severity);
        write_excerpt(out, styles, severity, &text, first.line, first.column);
    }
    if alone {
        heuristic_reason::write_line(out, first, styles);
    }
    for r in &first.related {
        let _ = writeln!(
            out,
            "  {equals} {}: {} {}",
            paint(styles.related, "related"),
            styles.location(&path_text(&r.path), r.line, r.column),
            r.message.as_str()
        );
    }
    if alone {
        write_help(out, first);
    }
    out.push('\n');
}
