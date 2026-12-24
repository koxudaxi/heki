//! The text `heki recommend` prints by default: one screen with the rules to turn on, the walls
//! between packages, the read-only parameters, and the keys that go with them
//! (docs/recommend.md, "What it prints"). Every line repeats fields of the report, so the screen
//! adds no claim; `--all` prints the sections with the evidence.

use super::import_walls::ImportWalls;
use super::rules::{self, RuleAdvice};
use super::{RecommendReport, render_keys, types};
use heki_diagnostics::Stylesheet;
use std::fmt::Write as _;

/// The most rules the screen lists; the others are counted.
const MAX_RULES: usize = 5;

/// The most groups of read-only parameters the screen lists.
const MAX_GROUPS: usize = 3;

pub(super) fn render(out: &mut String, report: &RecommendReport, styles: &Stylesheet) {
    let recommend = rules::analysis_command(&report.analyzed, "recommend");
    let all = format!("{recommend} --all");
    render_rules(out, report, &all, styles);
    if let Some(walls) = &report.import_walls {
        render_walls(out, walls, &all, styles);
    }
    let (exact, _) = report.suggestions.totals();
    if exact > 0 {
        let apply = styles.command(format!("{recommend} --focus types --diff | git apply"));
        let _ = writeln!(out, "\n{}", styles.heading("Read-only parameters"));
        let _ = writeln!(
            out,
            "  {exact} group(s) of parameters the code never changes: {apply}"
        );
        for [place, parameter, change, _] in
            (report.suggestions.groups.iter().take(MAX_GROUPS)).filter_map(types::cells)
        {
            let _ = writeln!(out, "    {place}  {parameter}  {change}");
        }
    }
    if !report.short_keys.is_empty() {
        render_keys(out, report, &report.short_keys, styles);
    }
    let shown = report.contracts.len();
    let not_shown: usize = report.contracts_not_shown.iter().map(|n| n.blocks).sum();
    let contracts = match shown + not_shown {
        0 => String::new(),
        n => format!("{n} contract(s) on who may write, read or call what, "),
    };
    let _ = writeln!(
        out,
        "\n{} shows the evidence, {contracts}and the code heki cannot see into.",
        styles.command(all)
    );
}

/// The rules the block enables, and the others with an exact report, bugs first.
fn render_rules(out: &mut String, report: &RecommendReport, all: &str, styles: &Stylesheet) {
    let _ = writeln!(out, "\n{}", styles.heading("Rules to turn on"));
    let (mut listed, mut others): (Vec<&RuleAdvice>, Vec<&RuleAdvice>) =
        (report.rules.iter().filter(|r| r.can_be_shown()))
            .partition(|r| !r.experimental && (r.in_block || r.exact > 0));
    // The variants go from a bug to slower code.
    listed.sort_by_key(|r| r.consequence as u8);
    others.extend(listed.drain(listed.len().min(MAX_RULES)..));
    for r in &listed {
        let regressions = (r.baseline.as_ref())
            .map(|split| format!(", {} regression(s)", split.regressions))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "  {} {:>4} report(s), {:>3} exact{regressions}  {:<9}  {}",
            styles.rule_code(format_args!("{:<7}", r.code)),
            r.reports.unwrap_or_default(),
            r.exact,
            rules::word(r.consequence),
            r.slug
        );
    }
    if listed.is_empty() {
        out.push_str("  None: no rule that is off finds a report here that heki is sure of\n");
    } else {
        let codes: Vec<&str> = listed.iter().map(|r| r.code.as_str()).collect();
        // A run with a baseline prints the regressions alone.
        let shown = match report.reports_now.baseline {
            Some(_) => "the regressions among them",
            None => "them",
        };
        let _ = writeln!(
            out,
            "  {} shows {shown}",
            styles.command(rules::check_command(&report.analyzed, &codes))
        );
    }
    if !others.is_empty() {
        let _ = writeln!(
            out,
            "  {} more rule(s) have reports here: {}",
            others.len(),
            styles.command(all)
        );
    }
}

fn render_walls(out: &mut String, walls: &ImportWalls, all: &str, styles: &Stylesheet) {
    let _ = writeln!(out, "\n{}", styles.heading("Walls between packages"));
    if let Some(none) = walls.none_found() {
        let _ = writeln!(out, "  None: {none}");
    } else if walls.walls.is_empty() {
        let _ = match walls.rejected.len() {
            0 => writeln!(
                out,
                "  None to add: the configuration declares {} already",
                walls.declared
            ),
            n => writeln!(
                out,
                "  None to add: {n} rejected, {} says why",
                styles.command(all)
            ),
        };
    }
    for wall in &walls.walls {
        let _ = writeln!(out, "  {}", wall.keeps);
        if let [first, rest @ ..] = wall.crossings.as_slice() {
            let more = match rest.len() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            let _ = writeln!(
                out,
                "    {} import(s) cross it: {}{more}",
                wall.crossings.len(),
                styles.path_line(&first.path, first.line)
            );
        }
    }
}
