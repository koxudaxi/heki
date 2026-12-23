//! The Markdown pages `heki rule CODE` prints: the short one, and with `--full` the whole
//! documentation of the rule.

use heki_rules::experimental::{EXPERIMENTAL_POLICY, experimental_rule};
use heki_rules::{Activation, RuleMeta, contract_table_of_rule};

/// What ends a code block.
const FENCE: &str = "\n```";

/// The rule's whole page in `ruff rule`'s layout, with a heuristic rule's note and an
/// experimental rule's note before its documentation.
pub(crate) fn full(rule: &RuleMeta) -> String {
    let heuristic = rule.heuristic_note().map(|n| format!("{n}\n\n"));
    let experimental = experimental_rule(rule.code).map(|f| {
        format!(
            "This rule is experimental. {} {EXPERIMENTAL_POLICY}\n\n",
            f.reason
        )
    });
    format!(
        "{}{}{}{}",
        heading(rule),
        heuristic.unwrap_or_default(),
        experimental.unwrap_or_default(),
        rule.doc
    )
}

/// What a reader of one report needs: what it states, one example with its repair, and whether
/// a fix is applied.
pub(crate) fn short(rule: &RuleMeta) -> String {
    let example = section(rule.doc, "Example");
    let (wrong, right) = example.split_once("Use instead:").unwrap_or((example, ""));
    let mut parts = vec![
        status(rule),
        first_paragraph(rule.doc, "What a report states").to_owned(),
        format!("Example:\n\n{}", through_last_block(wrong)),
    ];
    parts.extend(code_blocks(right).map(|blocks| format!("Use instead:\n\n{blocks}")));
    let fix = first_paragraph(rule.doc, "Fix safety");
    if !fix.is_empty() {
        parts.push(fix.to_owned());
    }
    parts.push(format!(
        "The whole page, with exclusions, options and limits: `heki rule {} --full`",
        rule.code
    ));
    format!("{}{}\n", heading(rule), parts.join("\n\n"))
}

fn heading(rule: &RuleMeta) -> String {
    format!("# {} ({})\n\n{}\n\n", rule.slug, rule.code, rule.summary)
}

/// When the rule runs, and the tier and severity of its reports.
fn status(rule: &RuleMeta) -> String {
    let runs = match (rule.activation, contract_table_of_rule(rule.code)) {
        (Activation::Default, _) => "Runs by default".to_owned(),
        (_, Some(kind)) => format!("Runs when the configuration declares `{kind}`"),
        (_, None) => format!(
            "Runs when selected, for example with `--extend-select {}`",
            rule.code
        ),
    };
    let experimental = experimental_rule(rule.code).map_or("", |_| " Experimental.");
    format!(
        "{runs}. Tier: {}. Severity: {}.{experimental}",
        rule.certainty.word(),
        rule.severity_by_default().word()
    )
}

/// The first paragraph of the section `heading` of the rule page `doc`.
pub(crate) fn first_paragraph<'a>(doc: &'a str, heading: &str) -> &'a str {
    let section = section(doc, heading);
    section
        .split_once("\n\n")
        .map_or(section, |(first, _)| first)
}

/// The text of the section `heading` of the rule page `doc`, empty when it has none.
fn section<'a>(doc: &'a str, heading: &str) -> &'a str {
    let after = doc.split_once(&format!("\n## {heading}\n"));
    let rest = after.map_or("", |(_, rest)| rest);
    let section = rest
        .split_once("\n## ")
        .map_or(rest, |(section, _)| section);
    section.trim()
}

/// `text` up to the end of its last fenced code block: the configuration or the code before an
/// edit that a report needs comes first, and the reported code last.
fn through_last_block(text: &str) -> &str {
    text.rfind(FENCE)
        .map_or(text, |at| &text[..at + FENCE.len()])
}

/// The first fenced code block of `text` with those that follow it without a line of prose
/// between: a repair can change several files.
fn code_blocks(text: &str) -> Option<&str> {
    let start = text.find("```")?;
    let mut end = start;
    loop {
        end += text[end..].find(FENCE)? + FENCE.len();
        let next = text[end..].trim_start();
        if !next.starts_with("```") {
            return Some(&text[start..end]);
        }
        end = text.len() - next.len();
    }
}
