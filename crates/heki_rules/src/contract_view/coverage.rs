//! What each contract checked, in the text of `heki inspect --contracts`: the definitions it
//! guards, the places heki tied to it, those it could not tie, and those that break it.

use super::{ContractReport, Counts, counted_table, judged, label, place_suffix};
use heki_diagnostics::Stylesheet;
use std::cmp::Reverse;
use std::fmt::Write as _;

/// The contracts the text lists that checked nothing.
const MAX_LISTED: usize = 10;

/// What the columns of the table count.
const LEGEND: [&str; 5] = [
    "Definitions: what the contract guards or judges in the analyzed files.",
    "Checked: the places heki tied to the contract and judged, allowed ones too.",
    "Unresolved: places that may be of the contract, where heki cannot tell the type of the object, the function called, or the module.",
    "Violations: the checked places the contract reports now, those of the baseline too.",
    "Baseline sites: the old violations of the contract that the baseline records.",
];

/// Whether the run gives one of the numbers of the table.
fn is_counted(c: &Counts) -> bool {
    c.checked_sites.is_some() || c.unresolved_sites.is_some() || c.baseline_sites.is_some()
}

/// The table of what each contract checked, those that checked nothing first, then those with the
/// largest share of places heki could not tie; what its columns count, and why each contract
/// that checked nothing did.
pub(super) fn coverage(out: &mut String, styles: &Stylesheet, contracts: &[ContractReport]) {
    if !contracts.iter().any(|c| is_counted(&c.counts)) {
        return;
    }
    let mut shown: Vec<&ContractReport> = contracts.iter().collect();
    shown.sort_by_key(|c| {
        let c = &c.counts;
        let (checked, open) = (c.checked_sites, c.unresolved_sites.unwrap_or_default());
        let of_all = (open * 1000).checked_div(open + checked.unwrap_or_default());
        (checked.is_none(), checked != Some(0), Reverse(of_all))
    });
    let titles = [
        "Definitions",
        "Checked",
        "Unresolved",
        "Violations",
        "Baseline sites",
    ];
    out.push('\n');
    counted_table(out, styles, &titles, &shown, |c| {
        vec![
            judged(c.matched_definitions),
            judged(c.checked_sites),
            judged(c.unresolved_sites),
            judged(c.violations),
            judged(c.baseline_sites),
        ]
    });
    out.push('\n');
    for line in LEGEND {
        let _ = writeln!(out, "{}", styles.dim(line));
    }
    let nothing: Vec<&ContractReport> = (shown.into_iter())
        .filter(|c| c.counts.checked_sites == Some(0))
        .collect();
    if nothing.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        styles.heading("Contracts that checked nothing:")
    );
    for contract in nothing.iter().take(MAX_LISTED) {
        let (kind, name) = label(contract);
        let at = place_suffix(contract);
        let _ = writeln!(out, "  {kind} {name}{at}: {}", why_nothing(contract));
    }
    let more = nothing.len().saturating_sub(MAX_LISTED);
    if more > 0 {
        let _ = writeln!(
            out,
            "  ... and {more} more: `checked_sites` is 0 in `--output-format json`"
        );
    }
}

/// Why `contract` checked nothing.
fn why_nothing(contract: &ContractReport) -> String {
    let (kind, counts) = (contract.kind, &contract.counts);
    let open = counts.unresolved_sites.unwrap_or_default();
    if open > 0 {
        return match kind {
            "import-boundaries" => format!("{open} import(s) load a module heki cannot name"),
            "effect-boundaries" => {
                format!("heki cannot judge {open} place(s) in the code its scopes reach")
            }
            _ => format!("{open} place(s) are on objects of unknown type"),
        };
    }
    let of_run = |what| format!("{what}, with the rules and the per-file ignores of this run");
    match (kind, counts.matched_definitions == Some(0)) {
        ("import-boundaries", true) => "it judges no module of the analyzed files".to_owned(),
        (_, true) => "its targets name nothing in the analyzed files".to_owned(),
        ("import-boundaries", _) => of_run("the modules it judges have no checked import"),
        ("effect-boundaries", _) => of_run("the code its scopes reach makes no call heki knows"),
        ("readonly-returns", _) => of_run("no checked code calls its producers"),
        _ => of_run("no checked place uses the targets"),
    }
}
