//! The text `heki recommend` prints by default: one screen with the rules to turn on, the walls
//! between packages, the read-only parameters, and the keys that go with them
//! (docs/recommend.md, "What it prints"). Every line repeats fields of the report, so the screen
//! adds no claim; `--all` prints the sections with the evidence.

use super::commands::{check_command, recommend_command};
use super::import_walls::{ImportWalls, WallForm};
use super::rules::{self, RuleAdvice};
use super::{RecommendReport, left_out_files, render_keys, types};
use heki_diagnostics::{Cell, Stylesheet};
use std::fmt::Write as _;

/// The most rules the screen lists; the others are counted.
const MAX_RULES: usize = 5;

/// The most groups of read-only parameters the screen lists.
const MAX_GROUPS: usize = 3;

pub(super) fn render(out: &mut String, report: &RecommendReport, styles: &Stylesheet) {
    let recommend = recommend_command(&report.analyzed);
    let all = format!("{recommend} --all");
    if let Some(files) = left_out_files(&report.analyzed.left_out) {
        let _ = writeln!(
            out,
            "  Note: {files}, so the walls and the parameters hold for the analyzed files only"
        );
    }
    render_rules(out, report, &all, styles);
    if let Some(walls) = &report.import_walls {
        render_walls(out, walls, &all, styles);
    }
    render_parameters(out, &report.suggestions, &recommend, styles);
    if !report.short_keys.is_empty() {
        render_keys(out, report, &report.short_keys, styles);
    }
    // The blocks not shown were neither verified nor compared with the others: their number is
    // not known.
    let contracts = match (
        report.contracts.len(),
        report.contracts_not_shown.is_empty(),
    ) {
        (0, true) => String::new(),
        (n, true) => format!("{n} contract(s) on who may write or call what, "),
        (_, false) => "every contract on who may write or call what, ".to_owned(),
    };
    let _ = writeln!(
        out,
        "\n{} shows the evidence, {contracts}and the code heki cannot see into.",
        styles.command(all)
    );
}

fn render_parameters(
    out: &mut String,
    suggestions: &types::Section,
    recommend: &str,
    styles: &Stylesheet,
) {
    let (exact, _) = suggestions.totals();
    let narrowed = suggestions.narrowed_out.line();
    if exact == 0 && narrowed.is_none() {
        return;
    }
    let _ = writeln!(out, "\n{}", styles.heading("Read-only parameters"));
    if exact > 0 {
        let apply = styles.command(format!("{recommend} --focus types --diff | git apply"));
        let _ = writeln!(
            out,
            "  {exact} group(s) of parameters the code never changes: {apply}"
        );
    }
    let rows: Vec<Vec<(Cell, String)>> = (suggestions.groups.iter().take(MAX_GROUPS))
        .filter_map(types::cells)
        .map(|[place, parameter, change, _]| {
            vec![
                (Cell::Location, place),
                (Cell::Plain, parameter),
                (Cell::Plain, change),
            ]
        })
        .collect();
    for row in styles.rows(&rows) {
        let _ = writeln!(out, "    {row}");
    }
    if let Some(line) = narrowed {
        let _ = writeln!(out, "{line}");
    }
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
        out.push_str("  None: no rule to recommend with these settings\n");
    } else {
        shown_by_check(out, report, &listed, styles);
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

/// The commands that show the reports of the rules `listed`. The rules of the block are counted
/// with the block applied, whose `src` resolves imports no command line can.
fn shown_by_check(
    out: &mut String,
    report: &RecommendReport,
    listed: &[&RuleAdvice],
    styles: &Stylesheet,
) {
    let adds_src = report.config.contains_key("src");
    let (with_keys, now): (Vec<&RuleAdvice>, Vec<&RuleAdvice>) =
        listed.iter().partition(|r| adds_src && r.in_block);
    let codes = |rules: &[&RuleAdvice]| rules.iter().map(|r| r.code.clone()).collect::<Vec<_>>();
    // A run with a baseline prints the regressions alone.
    let shown = match report.reports_now.baseline {
        Some(_) => "the regressions among them",
        None => "them",
    };
    if !with_keys.is_empty() {
        let _ = writeln!(
            out,
            "  {} counted with the keys below added: {} then shows {shown}",
            codes(&with_keys).join(", "),
            styles.command(check_command(&report.analyzed, &[]))
        );
    }
    if !now.is_empty() {
        let named = codes(&now);
        let command = check_command(&report.analyzed, &[&named.join(",")]);
        let _ = writeln!(out, "  {} shows {shown}", styles.command(command));
    }
}

fn render_walls(out: &mut String, walls: &ImportWalls, all: &str, styles: &Stylesheet) {
    let _ = writeln!(out, "\n{}", styles.heading("Walls between packages"));
    if let Some(line) = walls.converted_line(all) {
        let _ = writeln!(out, "  {line}");
    }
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
    for wall in (walls.walls.iter()).filter(|wall| wall.form != WallForm::Converted) {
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
        } else if let Some(why) = wall.not_seen() {
            let _ = writeln!(out, "    {why}");
        }
    }
}
