//! The takeaways the text of `heki recommend` starts with: at most one line of each kind, each
//! repeating what a part further down says, with the command or the setting that acts on it
//! (docs/recommend.md, "The takeaways"). They are chosen from the report's own fields, so they add
//! no claim; a kind with nothing behind it has no line.

use super::blind_spots;
use super::contracts::{Confidence, ContractAdvice, ContractKind, MAX_BLOCKS_SHOWN};
use super::rules;
use super::{ISSUES_URL, RecommendReport};
use crate::Consequence;
use heki_diagnostics::Stylesheet;
use std::fmt::Write as _;

/// The reasons an annotation removes: the parameter has none, or it says `Any` or `object`.
const ANNOTATION_REASONS: [&str; 2] = ["unannotated-parameter", "any-value"];

/// The takeaways, in the order the text prints them, unnumbered: what is found in the code of the
/// project first (a bug to fix or a rule to turn on, the types to apply, the reports of more
/// rules, a rule the code follows), then what heki cannot see, on one line.
pub(super) fn lines(report: &RecommendReport, styles: &Stylesheet) -> Vec<String> {
    (safety_win(report, styles).into_iter())
        .chain(types(report, styles))
        .chain(more_rules(report, styles))
        .chain(wall(&report.contracts))
        .chain(blind_spot(report))
        .collect()
}

/// The rule the block enables with the most exact reports of a bug here.
fn best_rule(report: &RecommendReport) -> Option<&rules::RuleAdvice> {
    (report.rules.iter().enumerate())
        .filter(|(_, r)| r.in_block && r.exact > 0 && r.consequence == Consequence::Bug)
        .min_by_key(|(i, r)| (std::cmp::Reverse(r.exact), *i))
        .map(|(_, r)| r)
}

/// When no rule the block enables finds a bug heki is sure of ([`safety_win`]): the reports the
/// rules of "Rules to turn on" add, by rule, with the command that shows them. With a baseline the
/// command shows only the regressions among them, and the line says so.
fn more_rules(report: &RecommendReport, styles: &Stylesheet) -> Option<String> {
    if best_rule(report).is_some() {
        return None;
    }
    let shown = rules::shown_by_check(&report.rules, &report.analyzed)?;
    let by_rule = (shown.counts.iter())
        .map(|(code, n)| format!("{} {n}", styles.rule_code(code)))
        .collect::<Vec<_>>()
        .join(", ");
    let (regressions, which) = match shown.regressions {
        Some(n) => (format!(", {n} regression(s) among them"), "the regressions"),
        None => (String::new(), "them"),
    };
    Some(format!(
        "See what {} more rule(s) find here: {} report(s) not shown now ({by_rule}){regressions}. \
         {} shows {which} (Rules to turn on)",
        shown.counts.len(),
        shown.reports,
        styles.command(&shown.command)
    ))
}

/// The rule the block enables with the most exact reports here, with the command showing them;
/// without one, the exact report of a bug shown now that names the fewest other places.
fn safety_win(report: &RecommendReport, styles: &Stylesheet) -> Option<String> {
    if let Some(rule) = best_rule(report) {
        let regressions = match &rule.baseline {
            Some(split) => format!(", {} regression(s) among its reports", split.regressions),
            None => String::new(),
        };
        return Some(format!(
            "Turn on {}: it finds {} bug(s) here that heki is sure of{regressions}. {} shows \
             them (Rules to turn on)",
            styles.rule_code(&rule.code),
            rule.exact,
            styles.command(rules::check_command(&report.analyzed, &[&rule.code]))
        ));
    }
    let shown = report.reports_now.easiest_exact.as_ref()?;
    // A report at module level is in no function.
    let function = (Some(shown.function.as_str()).filter(|f| !f.is_empty()))
        .map(|f| format!(" in {f}"))
        .unwrap_or_default();
    let which = match shown.among {
        1 => format!("the only one here, through {} place(s)", shown.places),
        n => format!(
            "of the {n} here the one through the fewest places ({})",
            shown.places
        ),
    };
    Some(format!(
        "Fix the bug heki is sure of at {}{function} ({}), {which}. {} shows it (Reports now)",
        styles.path_line(&shown.path, shown.line),
        styles.rule_code(&shown.code),
        styles.command(rules::check_command(&report.analyzed, &[]))
    ))
}

/// The block that, failing the run, guards the most code an edit can cross it from: of the
/// blocks the report shows by default, one ready to enable as it is before the others
/// ([`ContractAdvice::ready`]), then the most other
/// modules reading its targets, using their classes, or calling into its scopes, then the fewest
/// targets.
fn wall(contracts: &[ContractAdvice]) -> Option<String> {
    let mut shown_by_default = Vec::new();
    for kind in [
        ContractKind::WriteOwners,
        ContractKind::ReadOwners,
        ContractKind::CallOwners,
        ContractKind::EffectBoundaries,
        ContractKind::ImportBoundaries,
    ] {
        let of_kind = contracts.iter().filter(|c| c.kind == kind);
        shown_by_default.extend(of_kind.take(MAX_BLOCKS_SHOWN));
    }
    let block = (shown_by_default.into_iter().enumerate())
        .min_by_key(|(i, c)| {
            (
                !c.ready,
                std::cmp::Reverse(c.evidence.audience.count),
                c.targets.len(),
                *i,
            )
        })
        .map(|(_, c)| c)?;
    let target = match block.targets.len() {
        1 => block.targets[0].clone(),
        n => format!("{} and {} more", block.targets[0], n - 1),
    };
    // A class pattern names every attribute of the class.
    let them = if block.targets.len() > 1 || target.ends_with('*') {
        "them"
    } else {
        "it"
    };
    let audience = block.evidence.audience.count;
    let (crossing, failure) = match block.kind {
        ContractKind::WriteOwners => (
            format!("{audience} other module(s) read {target}, where an edit could write {them}"),
            "such a write".to_owned(),
        ),
        ContractKind::ReadOwners => (
            format!(
                "{audience} other module(s) use the class of {target}, where an edit could read \
                 {them}"
            ),
            "such a read".to_owned(),
        ),
        ContractKind::CallOwners => (
            format!(
                "{audience} other module(s) use the class of {target}, where an edit could call \
                 {them}"
            ),
            "such a call".to_owned(),
        ),
        ContractKind::EffectBoundaries => {
            let (what, one) = super::walls::kept_out(&block.entry);
            let mut scopes = format!(
                "{} function(s) of {target} reach no {what} heki sees",
                block.evidence.functions.count
            );
            if audience > 0 {
                let _ = write!(scopes, ", called from {audience} other module(s)");
            }
            (scopes, format!("an edit that makes one reach {one}"))
        }
        ContractKind::ImportBoundaries => {
            let excluded_pairs = block
                .entry
                .get("exclude")
                .and_then(|v| v.as_array())
                .map_or(0, |arr| arr.iter().filter(|e| e.is_object()).count());
            let boundary = if excluded_pairs > 0 {
                format!(
                    "{} module(s) of {target} keep a downward import boundary from {audience} \
                     upper-layer module(s) ({excluded_pairs} excluded reverse-edge import(s))",
                    block.evidence.modules.count
                )
            } else {
                format!(
                    "{} module(s) of {target} keep a clean downward import boundary from \
                     {audience} upper-layer module(s)",
                    block.evidence.modules.count
                )
            };
            (boundary, "an upward import crossing that layer".to_owned())
        }
    };
    let name = (block.entry.get("name").and_then(|v| v.as_str())).unwrap_or_default();
    let confidence = match block.confidence {
        Confidence::High => "high",
        Confidence::Medium => "medium",
    };
    Some(format!(
        "Keep a rule the code follows today: {crossing}. The contract \"{name}\" \
         ({confidence} confidence, in the keys at the end) makes heki check fail on {failure} \
         (Rules the code already follows)"
    ))
}

/// The exact type suggestions, with the command that applies them: an edit of the code, never
/// part of the block, so the line is the way to it.
fn types(report: &RecommendReport, styles: &Stylesheet) -> Option<String> {
    let (exact, _) = report.suggestions.totals();
    (exact > 0).then(|| {
        let recommend = rules::analysis_command(&report.analyzed, "recommend");
        let apply = styles.command(format!("{recommend} --focus types --diff | git apply"));
        format!(
            "Mark {exact} group(s) of parameters the code never changes as read-only \
             (`Sequence`, `Mapping`), so that a type checker keeps them so: {apply} (Read-only \
             parameters)"
        )
    })
}

/// The line on the largest part of "Code heki cannot see into" that a setting, a catalog row, or an
/// annotation removes: a source root the block adds before the other parts, of the others the one
/// with the most calls, in the order the section lists them on a tie.
fn blind_spot(report: &RecommendReport) -> Option<String> {
    let section = &report.blind_spots;
    if let Some(line) = source_root(report) {
        return Some(line);
    }
    let t = &section.totals;
    let ecosystem = match report.table_prefix.as_str() {
        "" => "[[ecosystem]]".to_owned(),
        prefix => format!("[[{prefix}.ecosystem]]"),
    };
    let mut parts: Vec<(usize, String)> = Vec::new();
    if let Some(name) = blind_spots::first_uncatalogued(section) {
        parts.push((
            t.uncatalogued.calls,
            format!(
                "Tell heki what {} library name(s) do, such as {name}: heki knows nothing of \
                 them and takes their {} call(s) to do nothing. An {ecosystem} entry for a name \
                 whose effects you know fixes that",
                t.uncatalogued_symbols, t.uncatalogued.calls
            ),
        ));
    }
    if let Some(name) = blind_spots::first_catalog_may_miss(section) {
        let calls = section
            .catalog_may_miss
            .iter()
            .map(|s| s.counts.calls)
            .sum();
        parts.push((
            calls,
            format!(
                "Check {} name(s) heki does not know in packages it covers, such as {name} \
                 ({calls} call(s)): if they wait or send a database query, report them at \
                 {ISSUES_URL} so that heki learns them",
                section.catalog_may_miss.len()
            ),
        ));
    }
    let annotated: usize = ANNOTATION_REASONS
        .iter()
        .filter_map(|r| t.unresolved_by_reason.get(*r))
        .sum();
    if annotated > 0 {
        parts.push((
            annotated,
            format!(
                "Annotate the parameters behind {annotated} call(s) heki cannot follow: they \
                 have no annotation, or say `Any` or `object`. Naming the class lets heki check \
                 what the calls do"
            ),
        ));
    }
    let (_, part) = (parts.into_iter().enumerate())
        .filter(|(_, (calls, _))| *calls > 0)
        .min_by_key(|(i, (calls, _))| (std::cmp::Reverse(*calls), *i))
        .map(|(_, part)| part)?;
    Some(format!("{part} (Code heki cannot see into)"))
}

/// The source roots the block adds, and the `src` key that adds them.
fn source_root(report: &RecommendReport) -> Option<String> {
    let src = (report.config_toml.lines()).find(|l| l.starts_with("src = "))?;
    let roots: Vec<&blind_spots::SourceRoot> = (report.blind_spots.source_roots.iter())
        .filter(|r| r.in_block)
        .collect();
    let imports: usize = roots.iter().map(|r| r.imports).sum();
    let directories: Vec<&str> = roots.iter().map(|r| r.directory.as_str()).collect();
    Some(format!(
        "Add {src} (in the keys at the end): {imports} import(s) name files below {}, which heki \
         does not take for a source root. Then run heki recommend again, as it renames modules \
         (Code heki cannot see into)",
        directories.join(", ")
    ))
}
