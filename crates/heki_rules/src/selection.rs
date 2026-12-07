//! Rule selection (docs/configuration.md, Ruff precedence).
//!
//! - Default: every `CORE_RULES` entry that runs without being named
//!   ([`RuleMeta::runs_unnamed`]): the exact `Default` rules and the `Contract` rules, with
//!   `lint.measured-heuristic` (on unless set to `false`) the measured rules
//!   ([`RuleMeta::measured_default`]), and with `lint.heuristic` the heuristic `Default` rules too.
//! - A `Preview` rule runs only with `lint.preview`, then as a `Default` rule does. Without it,
//!   a `select` or `extend-select` selector that would select one and selects nothing else has
//!   no effect, and the run warns about it, as Ruff does.
//! - `select` (CLI over config) replaces the default set (an empty `select` in the
//!   configuration selects no rule); `extend-select` adds; `ignore` and
//!   `per-file-ignores` remove.
//! - A selector is a code (`EFF105`), a slug (`async-blocking-fs`), or a code prefix
//!   (`EFF`, `MUT2`, `ALL`). A prefix enables only the rules that run without being named: opt-in
//!   rules such as `EFF105`, and heuristic rules without `lint.heuristic`, need their exact code
//!   or slug. `ignore` prefixes cover every matching rule.
//! - An exact rule whose single reports can be heuristic (an `OPT` report whose rewrite is not
//!   proven) shows those reports only where a heuristic rule would run: with `lint.heuristic`,
//!   when its code or slug is selected, or for a contract rule.
//! - `--include-size-dependent` selects the rules whose size-dependent rewrites it applies, as if
//!   `extend-select` named them.

use crate::{CORE_RULES, Certainty, RuleMeta, find_rule};
use heki_diagnostics::Diagnostic;
use heki_env::glob::FileSelector;
use heki_env::{Docs, Explain, LintConfig, Problem, Setting, flags};
use std::collections::BTreeSet;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SelectionError {
    /// A selector that names no rule, in the list `origin` (`--select`, `lint.ignore`,
    /// `lint.per-file-ignores`, `lint.severity`).
    #[error("unknown rule selector `{selector}` in `{origin}`")]
    UnknownRule {
        selector: String,
        origin: &'static str,
    },
    #[error("invalid glob `{pattern}` in `lint.per-file-ignores`: {cause}")]
    Glob {
        pattern: String,
        cause: heki_env::glob::Error,
    },
}

impl Explain for SelectionError {
    fn explain(&self) -> Problem {
        let problem = Problem::new(self.to_string()).docs(Docs::Lint);
        match self {
            Self::UnknownRule { selector, origin } => {
                let setting = match *origin {
                    "lint.severity" => Some(Setting {
                        table: "lint.severity".to_owned(),
                        key: Some(selector.clone()),
                        ..Setting::default()
                    }),
                    "lint.per-file-ignores" => Some(Setting {
                        table: "lint.per-file-ignores".to_owned(),
                        value: Some(selector.clone()),
                        ..Setting::default()
                    }),
                    lint if lint.starts_with("lint.") => {
                        Some(Setting::of_context(lint, Some(selector)))
                    }
                    _ => None,
                };
                let problem = unknown_rule(problem, selector, true);
                match setting {
                    Some(setting) => problem.setting(setting),
                    None => problem,
                }
            }
            Self::Glob { pattern, .. } => problem
                .help("a key of `per-file-ignores` is a glob of project-relative paths, as `\"tests/**\"`")
                .setting(Setting {
                    table: "lint.per-file-ignores".to_owned(),
                    key: Some(pattern.clone()),
                    ..Setting::default()
                }),
        }
    }
}

/// `problem` about `selector`, a word that names no rule, with the rules it might have meant;
/// `prefixes`: whether a prefix (`EFF`, `ALL`) would do. A selector with digits is a misspelled
/// code, so only codes are offered for it.
pub fn unknown_rule(problem: Problem, selector: &str, prefixes: bool) -> Problem {
    let code_like = selector.chars().any(|c| c.is_ascii_digit());
    let families: BTreeSet<&str> = CORE_RULES
        .iter()
        .map(|r| r.code.trim_end_matches(|c: char| c.is_ascii_digit()))
        .chain(["ALL"])
        .filter(|_| prefixes && !code_like)
        .collect();
    let names = CORE_RULES
        .iter()
        .flat_map(|r| [r.code, r.slug])
        .chain(families.iter().copied());
    let mut candidates: Vec<String> = Vec::new();
    let word = selector.trim().to_lowercase();
    // `nearest` is as loose as `clap`; a rule name is offered only for a small typo (`NOPE1` is
    // not a misspelled `OPT101`): one edit for a prefix, two for a code or a slug.
    let close = |name: &&str| {
        let allowed = if name.len() > 3 { 2 } else { 1 };
        strsim::damerau_levenshtein(&word, &name.to_lowercase()) <= allowed
    };
    for name in heki_env::problem::nearest(&word, names)
        .into_iter()
        .filter(close)
    {
        let code = find_rule(name).map_or(name, |r| r.code);
        if !candidates.iter().any(|c| c == code) {
            candidates.push(code.to_owned());
        }
    }
    let mut problem = problem;
    if let Some(first) = candidates.first() {
        let named = find_rule(first).map_or_else(
            || format!("`{first}`"),
            |r| format!("`{}` ({})", r.code, r.slug),
        );
        problem = problem.help(format!("did you mean {named}?"));
    }
    let what = if prefixes {
        "a selector is a rule code (`EFF101`), a rule name (`async-blocking-call`), or a code prefix (`EFF`, `ALL`)"
    } else {
        "a rule is named by its code (`EFF101`) or its name (`async-blocking-call`)"
    };
    problem.candidates = candidates;
    problem
        .help(what)
        .help("`heki rule --all` lists every rule, with its code and name")
}

/// The selection options of the command line, over the configuration (`--select`,
/// `--extend-select`, `--ignore`, `--heuristic` / `--no-heuristic`, `--preview` / `--no-preview`,
/// `--measured-heuristic` / `--no-measured-heuristic`, `--include-size-dependent`).
#[derive(Debug, Clone, Default)]
pub struct Selectors {
    pub select: Vec<String>,
    pub extend_select: Vec<String>,
    pub ignore: Vec<String>,
    /// `None`: `lint.heuristic` decides.
    pub heuristic: Option<bool>,
    /// `None`: `lint.preview` decides.
    pub preview: Option<bool>,
    /// `None`: `lint.measured-heuristic` decides.
    pub measured: Option<bool>,
    /// `--include-size-dependent`: the rules with a size-dependent rewrite
    /// ([`RuleMeta::size_dependent_fix`]) run as if `extend-select` named them, since applying
    /// their rewrites is what the option asks for.
    pub size_dependent_rewrites: bool,
}

#[derive(Debug, Clone)]
pub struct RuleSelection {
    enabled: BTreeSet<&'static str>,
    per_file: Vec<(FileSelector, BTreeSet<&'static str>)>,
    /// The rules `lint.heuristic` would add to `enabled`.
    heuristic_off: BTreeSet<&'static str>,
    /// The enabled rules whose heuristic reports are withheld: exact rules that run without
    /// being named while `lint.heuristic` is off.
    exact_reports_only: BTreeSet<&'static str>,
    /// `lint.heuristic`, the command line's over the configuration's.
    heuristic: bool,
    /// `lint.preview`, the command line's over the configuration's.
    preview: bool,
    /// `lint.measured-heuristic`, the command line's over the configuration's.
    measured: bool,
    /// The rules `ignore` names (by code, slug, or prefix).
    ignored: BTreeSet<&'static str>,
    /// The rules `lint.fail` names (by code, slug, or prefix): their reports fail the run.
    fail: BTreeSet<&'static str>,
    /// The selectors of `select` / `extend-select` that select no rule only because
    /// `lint.preview` is off.
    needs_preview: Vec<String>,
}

/// The selectors a run applies: the command line's `select` over the configuration's (`None`:
/// the default rules), and the `extend-select` and `ignore` lists of both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveSelectors {
    pub select: Option<Vec<String>>,
    pub extend_select: Vec<String>,
    pub ignore: Vec<String>,
}

impl EffectiveSelectors {
    pub fn of(lint: &LintConfig, cli: &Selectors) -> Self {
        let (select, [config, cli_extend]) = selecting(lint, cli);
        Self {
            select: select.map(|(s, _)| s.to_vec()),
            extend_select: [config.0, cli_extend.0].concat(),
            ignore: [lint.ignore.as_slice(), &cli.ignore].concat(),
        }
    }
}

/// The rule of `rules` a code or slug names.
fn named(rules: &'static [RuleMeta], selector: &str) -> Option<&'static RuleMeta> {
    let s = selector.trim();
    rules
        .iter()
        .find(|r| r.code.eq_ignore_ascii_case(s) || r.slug.eq_ignore_ascii_case(s))
}

/// Which of the rules its selectors name a list takes.
#[derive(Debug, Clone, Copy)]
enum Takes {
    /// Every rule: `ignore`, `per-file-ignores`, `fail`.
    Any,
    /// The rules that run, with these values of `lint.heuristic`, `lint.preview`, and
    /// `lint.measured-heuristic`: `select` and `extend-select`.
    Running {
        heuristic: bool,
        preview: bool,
        measured: bool,
    },
}

impl Takes {
    /// Whether the list takes `rule` when a selector names its code or slug.
    fn named(self, rule: &RuleMeta) -> bool {
        match self {
            Self::Any => true,
            Self::Running { preview, .. } => rule.runs_named(preview),
        }
    }

    /// Whether the list takes `rule` when a prefix or `ALL` matches it.
    fn matched(self, rule: &RuleMeta) -> bool {
        match self {
            Self::Any => true,
            Self::Running {
                heuristic,
                preview,
                measured,
            } => rule.runs_unnamed(heuristic, preview, measured),
        }
    }
}

/// The rules of `rules` a selector names that the list `takes`: a code or slug names its rule,
/// and a prefix or `ALL` the matching rules. `None` when it names no rule.
fn resolve(
    rules: &'static [RuleMeta],
    selector: &str,
    takes: Takes,
) -> Option<Vec<&'static RuleMeta>> {
    let s = selector.trim();
    if let Some(r) = named(rules, s) {
        return Some([r].into_iter().filter(|r| takes.named(r)).collect());
    }
    let all = s.eq_ignore_ascii_case("ALL");
    let matching: Vec<&RuleMeta> = rules
        .iter()
        .filter(|r| all || r.code.len() > s.len() && r.code[..s.len()].eq_ignore_ascii_case(s))
        .collect();
    if s.is_empty() || matching.is_empty() {
        return None;
    }
    Some(matching.into_iter().filter(|r| takes.matched(r)).collect())
}

/// The rules the selectors of the list `origin` name.
fn codes(
    rules: &'static [RuleMeta],
    (selectors, origin): SelectorList<'_>,
    takes: Takes,
) -> Result<BTreeSet<&'static str>, SelectionError> {
    let mut out = BTreeSet::new();
    for s in selectors {
        let taken = resolve(rules, s, takes).ok_or_else(|| SelectionError::UnknownRule {
            selector: s.clone(),
            origin,
        })?;
        out.extend(taken.into_iter().map(|r| r.code));
    }
    Ok(out)
}

/// A list of selectors and where it is written (`--select`, `lint.select`).
type SelectorList<'s> = (&'s [String], &'static str);

/// The effective `select` (the command line's over the configuration's; `None`: the default
/// set) and the `extend-select` lists.
fn selecting<'s>(
    lint: &'s LintConfig,
    cli: &'s Selectors,
) -> (Option<SelectorList<'s>>, [SelectorList<'s>; 2]) {
    let select = if cli.select.is_empty() {
        lint.select.as_deref().map(|s| (s, "lint.select"))
    } else {
        Some((cli.select.as_slice(), "--select"))
    };
    (
        select,
        [
            (&lint.extend_select, "lint.extend-select"),
            (&cli.extend_select, "--extend-select"),
        ],
    )
}

/// The enabled rules of `rules` before `ignore`, with the list `takes` for `select` and
/// `extend-select`.
fn enabled_before_ignore(
    rules: &'static [RuleMeta],
    lint: &LintConfig,
    cli: &Selectors,
    takes: Takes,
) -> Result<BTreeSet<&'static str>, SelectionError> {
    let (select, extend) = selecting(lint, cli);
    let mut enabled: BTreeSet<&'static str> = match select {
        None => rules
            .iter()
            .filter(|r| takes.matched(r))
            .map(|r| r.code)
            .collect(),
        Some(select) => codes(rules, select, takes)?,
    };
    for list in extend {
        enabled.extend(codes(rules, list, takes)?);
    }
    enabled.extend(size_dependent_rules(rules, cli, takes));
    Ok(enabled)
}

/// The rules `select` / `extend-select` name by their code or slug, and those
/// `--include-size-dependent` names.
fn named_rules(
    rules: &'static [RuleMeta],
    lint: &LintConfig,
    cli: &Selectors,
) -> BTreeSet<&'static str> {
    let (select, extend) = selecting(lint, cli);
    select
        .into_iter()
        .chain(extend)
        .flat_map(|(list, _)| list)
        .filter_map(|s| named(rules, s).map(|r| r.code))
        .chain(size_dependent_rules(rules, cli, Takes::Any))
        .collect()
}

/// The rules `--include-size-dependent` selects ([`Selectors::size_dependent_rewrites`]) as if
/// `extend-select` named them, of those the list `takes`.
fn size_dependent_rules(
    rules: &'static [RuleMeta],
    cli: &Selectors,
    takes: Takes,
) -> impl Iterator<Item = &'static str> {
    rules
        .iter()
        .filter(move |r| cli.size_dependent_rewrites && r.size_dependent_fix && takes.named(r))
        .map(|r| r.code)
}

/// The selectors of `select` / `extend-select` that select no rule of `rules` with `takes` and
/// some with `lint.preview` on.
fn needing_preview(
    rules: &'static [RuleMeta],
    lint: &LintConfig,
    cli: &Selectors,
    takes: Takes,
    heuristic: bool,
    measured: bool,
) -> Vec<String> {
    let with_preview = Takes::Running {
        heuristic,
        preview: true,
        measured,
    };
    let selects = |s: &str, takes| resolve(rules, s, takes).is_some_and(|r| !r.is_empty());
    let (select, extend) = selecting(lint, cli);
    select
        .into_iter()
        .chain(extend)
        .flat_map(|(list, _)| list)
        .filter(|s| !selects(s, takes) && selects(s, with_preview))
        .cloned()
        .collect()
}

impl RuleSelection {
    /// Resolve the effective rule set from `[tool.heki.lint]` and the command line. Every
    /// selector, and every rule `lint.severity` names, must name a rule.
    pub fn resolve(lint: &LintConfig, cli: &Selectors) -> Result<Self, SelectionError> {
        Self::resolve_in(CORE_RULES, lint, cli)
    }

    /// [`Self::resolve`] over the rule table `rules`.
    fn resolve_in(
        rules: &'static [RuleMeta],
        lint: &LintConfig,
        cli: &Selectors,
    ) -> Result<Self, SelectionError> {
        let heuristic = cli.heuristic.or(lint.heuristic).unwrap_or(false);
        let preview = cli.preview.or(lint.preview).unwrap_or(false);
        let measured =
            (cli.measured.or(lint.measured_heuristic)).unwrap_or(flags::MEASURED_HEURISTIC);
        let takes = Takes::Running {
            heuristic,
            preview,
            measured,
        };
        let mut enabled = enabled_before_ignore(rules, lint, cli, takes)?;
        let ignored = codes(rules, (&lint.ignore, "lint.ignore"), Takes::Any)?
            .into_iter()
            .chain(codes(rules, (&cli.ignore, "--ignore"), Takes::Any)?)
            .collect::<BTreeSet<_>>();
        enabled.retain(|code| !ignored.contains(code));
        let heuristic_off = if heuristic {
            BTreeSet::new()
        } else {
            let with_heuristic = Takes::Running {
                heuristic: true,
                preview,
                measured,
            };
            enabled_before_ignore(rules, lint, cli, with_heuristic)?
                .into_iter()
                .filter(|code| !enabled.contains(code) && !ignored.contains(code))
                .collect()
        };
        let named_codes = named_rules(rules, lint, cli);
        let exact_reports_only = enabled
            .iter()
            .copied()
            .filter(|code| {
                named(rules, code).is_some_and(|r| {
                    !r.shows_heuristic_reports(named_codes.contains(code), heuristic, measured)
                })
            })
            .collect();
        let mut per_file = Vec::new();
        for (pattern, rules_of) in &lint.per_file_ignores {
            let glob = FileSelector::new(pattern).map_err(|cause| SelectionError::Glob {
                pattern: pattern.clone(),
                cause,
            })?;
            per_file.push((
                glob,
                codes(rules, (rules_of, "lint.per-file-ignores"), Takes::Any)?,
            ));
        }
        if let Some(key) = lint.severity.keys().find(|k| named(rules, k).is_none()) {
            return Err(SelectionError::UnknownRule {
                selector: key.clone(),
                origin: "lint.severity",
            });
        }
        let fail = codes(rules, (&lint.fail, "lint.fail"), Takes::Any)?;
        Ok(Self {
            needs_preview: needing_preview(rules, lint, cli, takes, heuristic, measured),
            enabled,
            per_file,
            heuristic_off,
            exact_reports_only,
            heuristic,
            preview,
            measured,
            ignored,
            fail,
        })
    }

    /// What the run warns about its selection: each selector of `select` / `extend-select` that
    /// has no effect because `lint.preview` is off.
    pub fn warnings(&self) -> Vec<String> {
        self.needs_preview
            .iter()
            .map(|s| {
                format!(
                    "Selection `{s}` has no effect because preview is not enabled; enable it with \
                     `--preview` or `lint.preview = true`"
                )
            })
            .collect()
    }

    /// Whether the heuristic rules run as the exact ones do (`lint.heuristic`).
    pub fn heuristic(&self) -> bool {
        self.heuristic
    }

    /// Whether the preview rules run (`lint.preview`).
    pub fn preview(&self) -> bool {
        self.preview
    }

    /// Whether the measured rules run by default (`lint.measured-heuristic`).
    pub fn measured(&self) -> bool {
        self.measured
    }

    /// Whether `lint.fail` names the rule `code`.
    pub fn fails_run(&self, code: &str) -> bool {
        self.fail.contains(code)
    }

    pub fn is_enabled(&self, code: &str) -> bool {
        self.enabled.contains(code)
    }

    /// `is_enabled` minus `per-file-ignores` matching the project-relative POSIX `rel_path`.
    pub fn is_enabled_for(&self, code: &str, rel_path: &str) -> bool {
        self.is_enabled(code)
            && !self
                .per_file
                .iter()
                .any(|(g, rules)| rules.contains(code) && g.is_match(rel_path))
    }

    /// The heuristic rules that are off only because `lint.heuristic` is: the selectors would
    /// enable them with it, and `ignore` does not name them.
    pub fn heuristic_off(&self) -> &BTreeSet<&'static str> {
        &self.heuristic_off
    }

    /// Whether `ignore` (of the configuration or the command line) names the rule `code`.
    pub fn is_ignored(&self, code: &str) -> bool {
        self.ignored.contains(code)
    }

    /// Whether the enabled rule `code` shows only its exact reports ([`Self::withhold_heuristic`]).
    pub fn withholds_heuristic(&self, code: &str) -> bool {
        self.exact_reports_only.contains(code)
    }

    /// Remove the heuristic reports of the rules that show only their exact ones, and count
    /// them as output would show them, folded ([`crate::FoldedCount`]). Callers apply it after
    /// inline suppressions and before baselines, fixes, and folding, so that those see what is
    /// shown and the count is what `lint.heuristic` would add.
    pub fn withhold_heuristic(&self, diags: &mut Vec<Diagnostic>) -> crate::FoldedCount {
        crate::FoldedCount::of(&self.take_heuristic(diags))
    }

    /// [`Self::withhold_heuristic`], returning the reports it removed.
    pub fn take_heuristic(&self, diags: &mut Vec<Diagnostic>) -> Vec<Diagnostic> {
        let (withheld, shown) = std::mem::take(diags)
            .into_iter()
            .partition(|d| self.withholds(d));
        *diags = shown;
        withheld
    }

    /// Whether the selection withholds the report `d`: a heuristic report of an exact rule.
    pub fn withholds(&self, d: &Diagnostic) -> bool {
        d.certainty != Certainty::Exact && self.exact_reports_only.contains(d.rule_code.as_str())
    }
}

/// The line a text output ends with when a run withholds heuristic reports of the rules that ran
/// (`lint.heuristic` is off): their count by rule code, as output would show them, and how to see
/// them (as Ruff says how to apply the fixes it holds back). `--heuristic` also runs the
/// `rules_off` heuristic rules, whose reports were never computed, so they are only counted.
/// Nothing withheld, no line: the rules that are off alone are no report the run held back.
pub fn heuristic_hint(rules_off: usize, withheld: &crate::FoldedCount) -> Option<String> {
    let by_rule = withheld.by_rule();
    let reports: usize = by_rule.values().sum();
    if reports == 0 {
        return None;
    }
    let rules = (by_rule.iter())
        .map(|(code, n)| format!("{code} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let also = match rules_off {
        0 => String::new(),
        n => format!(" and runs {n} more heuristic rule(s)"),
    };
    Some(format!(
        "Not shown: {reports} heuristic report(s) ({rules}), which may be wrong about the code. \
         `--heuristic` shows them{also}."
    ))
}

/// The plain words for what the rules of `family` look for, in the line saying what a run
/// checked ([`checked_line`]).
fn family_words(family: crate::RuleFamily) -> &'static str {
    match family {
        crate::RuleFamily::Mut => "changes to objects other code holds",
        crate::RuleFamily::Eff => "blocking calls and other side effects",
        crate::RuleFamily::Data => "slow pandas and NumPy building",
        crate::RuleFamily::Opt => "slow code in loops",
        crate::RuleFamily::Imp => "imports",
    }
}

/// The line after "All checks passed": the `functions` of the files analyzed, and the `rules`
/// that ran by their families in plain words, with `contracts` when the configuration declares
/// some (the contract rules report only for those, so they are not counted among the rules).
pub fn checked_line(functions: usize, rules: &[&crate::RuleMeta], contracts: bool) -> String {
    let mut families: Vec<crate::RuleFamily> = Vec::new();
    for family in [
        crate::RuleFamily::Mut,
        crate::RuleFamily::Eff,
        crate::RuleFamily::Data,
        crate::RuleFamily::Opt,
        crate::RuleFamily::Imp,
    ] {
        if rules.iter().any(|r| r.family == family) {
            families.push(family);
        }
    }
    let mut words: Vec<&str> = families.into_iter().map(family_words).collect();
    let contracts = if contracts {
        " and the declared contracts"
    } else {
        ""
    };
    match words.len() {
        0 => format!("Checked {functions} function(s) with no rule{contracts}."),
        _ => {
            let last = words.pop().unwrap_or_default();
            let list = match words.len() {
                0 => last.to_owned(),
                1 => format!("{} and {last}", words[0]),
                _ => format!("{}, and {last}", words.join(", ")),
            };
            format!(
                "Checked {functions} function(s) with {} rule(s){contracts} for {list}.",
                rules.len()
            )
        }
    }
}

/// The note for the `count` reports a run shows (`which` names them) that `heki check` does not
/// fail on at `fail-on = "error"`: warnings, and heuristic reports, which count as warnings.
/// `heki check` ends a text run with it, and `heki recommend` lists it among its notes.
pub fn not_failing_note(count: usize, which: &str) -> String {
    format!(
        "heki check does not fail on {count} {which}: warnings and heuristic reports. \
         `fail-on = \"warning\"` in the lint settings makes them fail it."
    )
}

/// The line a text run ends with when it shows nothing on a whole project without contracts: what
/// to do next is `heki recommend`'s question.
pub const RECOMMEND_HINT: &str = "Next: `heki recommend` lists the rules worth turning on here \
    and the parameter types the code already keeps.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Activation, Certainty};
    use std::collections::BTreeMap;

    fn sel(lint: &LintConfig, select: &[&str], extend: &[&str], ignore: &[&str]) -> RuleSelection {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let cli = Selectors {
            select: v(select),
            extend_select: v(extend),
            ignore: v(ignore),
            heuristic: None,
            preview: None,
            measured: None,
            size_dependent_rewrites: false,
        };
        RuleSelection::resolve(lint, &cli).unwrap()
    }

    fn with_heuristic() -> LintConfig {
        LintConfig {
            heuristic: Some(true),
            ..LintConfig::default()
        }
    }

    #[test]
    fn defaults_prefixes_opt_in_and_ignores() {
        let lint = with_heuristic();
        let d = sel(&lint, &[], &[], &[]);
        assert!(d.is_enabled("EFF101") && d.is_enabled("MUT201") && d.is_enabled("DATA101"));
        assert!(!d.is_enabled("EFF105") && !d.is_enabled("MUT103"));

        // A prefix never turns on opt-in rules; an exact code or slug does.
        let eff = sel(&lint, &["EFF"], &[], &[]);
        assert!(eff.is_enabled("EFF101") && !eff.is_enabled("EFF105") && !eff.is_enabled("MUT201"));
        assert!(sel(&lint, &[], &["EFF105"], &[]).is_enabled("EFF105"));
        assert!(sel(&lint, &["async-blocking-fs"], &[], &[]).is_enabled("EFF105"));

        let ign = sel(&lint, &[], &[], &["MUT", "loop-db-query"]);
        assert!(!ign.is_enabled("MUT101") && !ign.is_enabled("EFF103") && ign.is_enabled("EFF101"));
        assert!(ign.is_ignored("MUT101") && ign.is_ignored("EFF103") && !ign.is_ignored("EFF101"));
    }

    #[test]
    fn heuristic_rules_run_by_name_or_with_lint_heuristic() {
        let plain = LintConfig::default();
        // With `lint.heuristic`, the default set is every rule that is not opt-in, and the
        // measured rules.
        let all = sel(&with_heuristic(), &[], &[], &[]);
        for r in CORE_RULES {
            assert_eq!(
                all.is_enabled(r.code),
                r.activation != Activation::OptIn || r.measured_default(),
                "{}",
                r.code
            );
        }
        assert!(all.heuristic_off().is_empty());
        let heuristic = CORE_RULES
            .iter()
            .find(|r| r.activation == Activation::Default && r.certainty == Certainty::Heuristic)
            .expect("a heuristic rule that is on by default once exact");
        let h = heuristic.code;
        // Without it, a heuristic rule is off by default and for a prefix or `ALL`; a contract
        // rule still runs.
        let default = sel(&plain, &[], &[], &[]);
        assert!(!default.is_enabled(h) && default.is_enabled("MUT201"));
        assert!(default.heuristic_off().contains(h));
        for prefix in [&h[..3], "ALL"] {
            let s = sel(&plain, &[prefix], &[], &[]);
            assert!(
                !s.is_enabled(h) && s.heuristic_off().contains(h),
                "{prefix}"
            );
        }
        assert!(sel(&plain, &["MUT"], &[], &[]).is_enabled("MUT201"));
        // Its code or name selects it whatever `lint.heuristic` says.
        for named in [h, heuristic.slug] {
            let s = sel(&plain, &[], &[named], &[]);
            assert!(s.is_enabled(h) && !s.heuristic_off().contains(h), "{named}");
        }
        // An ignored rule is not counted as off for being heuristic.
        assert!(!sel(&plain, &[], &[], &[h]).heuristic_off().contains(h));
        // The command line wins over the configuration, both ways.
        let cli = |heuristic| Selectors {
            heuristic: Some(heuristic),
            ..Selectors::default()
        };
        assert!(
            RuleSelection::resolve(&plain, &cli(true))
                .unwrap()
                .is_enabled(h)
        );
        let off = RuleSelection::resolve(&with_heuristic(), &cli(false)).unwrap();
        assert!(!off.is_enabled(h) && off.heuristic_off().contains(h));
    }

    #[test]
    fn measured_rules_run_by_default_unless_lint_measured_heuristic_is_false() {
        let plain = LintConfig::default();
        let off = LintConfig {
            measured_heuristic: Some(false),
            ..LintConfig::default()
        };
        let default = sel(&plain, &[], &[], &[]);
        // On by default, and for a prefix or `ALL`; `select` replaces the default set.
        assert!(default.measured() && default.is_enabled("MUT107") && default.is_enabled("OPT103"));
        assert!(!default.is_enabled("IMP101") && !default.withholds_heuristic("OPT103"));
        assert!(!default.heuristic_off().contains("MUT107"));
        assert!(sel(&plain, &["MUT"], &[], &[]).is_enabled("MUT107"));
        // A prefix leaves a rule out whose measured real harm is below the bar.
        assert!(!sel(&plain, &["MUT"], &[], &[]).is_enabled("MUT108"));
        assert!(sel(&plain, &["ALL"], &[], &[]).is_enabled("OPT130"));
        assert!(!sel(&plain, &["EFF101"], &[], &[]).is_enabled("MUT107"));
        assert!(!sel(&plain, &[], &[], &["OPT1"]).is_enabled("OPT110"));
        // Off: opt-in again, and `lint.heuristic` does not turn them on.
        let none = sel(&off, &[], &[], &[]);
        assert!(!none.measured() && !none.is_enabled("MUT107") && !none.is_enabled("OPT103"));
        assert!(!sel(&off, &["MUT"], &[], &[]).is_enabled("MUT107"));
        assert!(sel(&off, &[], &["MUT107"], &[]).is_enabled("MUT107"));
        let heuristic_only = LintConfig {
            heuristic: Some(true),
            ..off.clone()
        };
        assert!(!sel(&heuristic_only, &[], &[], &[]).is_enabled("MUT107"));
        // The command line wins over the configuration, both ways.
        let cli = |measured| Selectors {
            measured: Some(measured),
            ..Selectors::default()
        };
        assert!(
            RuleSelection::resolve(&off, &cli(true))
                .unwrap()
                .is_enabled("MUT107")
        );
        assert!(
            !RuleSelection::resolve(&plain, &cli(false))
                .unwrap()
                .is_enabled("MUT107")
        );
    }

    #[test]
    fn heuristic_reports_of_exact_rules_are_withheld_and_counted() {
        let report = |code: &str, certainty| Diagnostic {
            path: "a.py".into(),
            line: 1,
            column: 1,
            span: heki_ast::Span { start: 0, end: 1 },
            qualname: "f".into(),
            rule_code: code.into(),
            rule_slug: String::new(),
            target: String::new(),
            severity: heki_env::Severity::Warning,
            certainty,
            message: String::new(),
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
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            fails_run_by_config: false,
            baseline_never: false,
        };
        let selection = RuleSelection {
            enabled: BTreeSet::from(["OPT110", "OPT111"]),
            per_file: Vec::new(),
            heuristic_off: BTreeSet::new(),
            exact_reports_only: BTreeSet::from(["OPT110"]),
            heuristic: false,
            preview: false,
            measured: true,
            ignored: BTreeSet::new(),
            fail: BTreeSet::new(),
            needs_preview: Vec::new(),
        };
        let mut diags = vec![
            report("OPT110", Certainty::Exact),
            report("OPT110", Certainty::Heuristic),
            report("OPT111", Certainty::Heuristic),
        ];
        assert!(
            selection.withholds_heuristic("OPT110") && !selection.withholds_heuristic("OPT111")
        );
        assert_eq!(selection.withhold_heuristic(&mut diags).shown(), 1);
        let left: Vec<_> = diags
            .iter()
            .map(|d| (d.rule_code.as_str(), d.certainty))
            .collect();
        assert_eq!(
            left,
            [
                ("OPT110", Certainty::Exact),
                ("OPT111", Certainty::Heuristic)
            ]
        );
    }

    #[test]
    fn nothing_withheld_is_no_line() {
        assert_eq!(heuristic_hint(4, &crate::FoldedCount::default()), None);
    }

    #[test]
    fn the_checked_line_names_the_families_of_the_rules() {
        let rules = |codes: &[&str]| -> Vec<&'static crate::RuleMeta> {
            codes.iter().map(|c| crate::find_rule(c).unwrap()).collect()
        };
        for (codes, contracts, line) in [
            (
                &[][..],
                true,
                "Checked 5 function(s) with no rule and the declared contracts.",
            ),
            (
                &["EFF101"],
                false,
                "Checked 5 function(s) with 1 rule(s) for blocking calls and other side effects.",
            ),
            (
                &["OPT101", "EFF101"],
                true,
                "Checked 5 function(s) with 2 rule(s) and the declared contracts for blocking calls \
                 and other side effects and slow code in loops.",
            ),
            (
                &["IMP101", "OPT101", "DATA101", "EFF101", "MUT110"],
                false,
                "Checked 5 function(s) with 5 rule(s) for changes to objects other code holds, \
                 blocking calls and other side effects, slow pandas and NumPy building, slow code \
                 in loops, and imports.",
            ),
        ] {
            assert_eq!(checked_line(5, &rules(codes), contracts), line);
        }
    }

    #[test]
    fn cli_select_overrides_config_select() {
        let lint = LintConfig {
            select: Some(vec!["MUT".into()]),
            extend_select: vec!["EFF105".into()],
            ..with_heuristic()
        };
        let cfg_only = sel(&lint, &[], &[], &[]);
        assert!(cfg_only.is_enabled("MUT201") && !cfg_only.is_enabled("EFF101"));
        assert!(cfg_only.is_enabled("EFF105"));
        let cli = sel(&lint, &["DATA"], &[], &[]);
        assert!(cli.is_enabled("DATA101") && !cli.is_enabled("MUT201"));
    }

    #[test]
    fn per_file_ignores_and_unknown_rules() {
        let lint = LintConfig {
            per_file_ignores: BTreeMap::from([("tests/**".into(), vec!["EFF".into()])]),
            ..with_heuristic()
        };
        let s = sel(&lint, &[], &[], &[]);
        assert!(!s.is_enabled_for("EFF101", "tests/test_api.py"));
        assert!(s.is_enabled_for("EFF101", "src/pkg/api.py"));
        assert!(s.is_enabled_for("MUT201", "tests/test_api.py"));

        let unknown = Selectors {
            select: vec!["NOPE1".into()],
            ..Selectors::default()
        };
        let err = RuleSelection::resolve(&LintConfig::default(), &unknown);
        assert!(
            matches!(err, Err(SelectionError::UnknownRule { selector, origin: "--select" }) if selector == "NOPE1")
        );
        let empty = Selectors {
            ignore: vec![String::new()],
            ..Selectors::default()
        };
        assert!(RuleSelection::resolve(&LintConfig::default(), &empty).is_err());
    }

    /// The rule table with `EFF102` (exact, on by default) and `OPT110` (a size-dependent
    /// rewrite) as preview rules.
    fn with_preview_rules() -> &'static [RuleMeta] {
        let preview = |r: &RuleMeta| RuleMeta {
            activation: Activation::Preview,
            ..*r
        };
        let rules: Vec<RuleMeta> = CORE_RULES
            .iter()
            .map(|r| match r.code {
                "EFF102" | "OPT110" => preview(r),
                _ => *r,
            })
            .collect();
        rules.leak()
    }

    #[test]
    fn a_preview_rule_runs_only_with_lint_preview() {
        let rules = with_preview_rules();
        let base = find_rule("EFF102").unwrap();
        assert!(
            base.runs_unnamed(false, false, true)
                && find_rule("OPT110").unwrap().size_dependent_fix
        );
        let run = |lint: &LintConfig, cli: Selectors| {
            RuleSelection::resolve_in(rules, lint, &cli).unwrap()
        };
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let cli = |select: &[&str], extend: &[&str], preview| Selectors {
            select: v(select),
            extend_select: v(extend),
            preview,
            ..Selectors::default()
        };
        let plain = LintConfig::default();
        let on = LintConfig {
            preview: Some(true),
            ..LintConfig::default()
        };
        let shapes: [(&[&str], &[&str]); 6] = [
            (&[], &[]),
            (&["EFF"], &[]),
            (&["ALL"], &[]),
            (&["EFF102"], &[]),
            (&[], &["EFF102"]),
            (&["EFF101"], &[base.slug]),
        ];
        for (select, extend) in shapes {
            // Without `lint.preview` it runs neither by default, for a prefix or `ALL`, nor by
            // its code or name; with it, as a default rule does.
            let off = run(&plain, cli(select, extend, None));
            assert!(!off.is_enabled("EFF102"), "{select:?} {extend:?}");
            let with = run(&on, cli(select, extend, None));
            assert!(
                with.is_enabled("EFF102") && with.warnings().is_empty(),
                "{select:?} {extend:?}"
            );
        }
        // A selector that would select only preview rules has no effect, and the run says so; a
        // prefix that also selects stable rules does not warn, and neither does `ignore`.
        let named = run(&plain, cli(&["EFF101", "EFF102"], &[base.slug], None));
        assert!(named.is_enabled("EFF101") && !named.is_enabled("EFF102"));
        let warning = |s: &str| {
            format!(
                "Selection `{s}` has no effect because preview is not enabled; enable it with \
                 `--preview` or `lint.preview = true`"
            )
        };
        assert_eq!(named.warnings(), [warning("EFF102"), warning(base.slug)]);
        assert!(run(&plain, cli(&["EFF"], &[], None)).warnings().is_empty());
        let ignored = run(
            &plain,
            Selectors {
                ignore: v(&["EFF102"]),
                ..Selectors::default()
            },
        );
        assert!(ignored.is_ignored("EFF102") && ignored.warnings().is_empty());
        // The command line wins over the configuration, both ways.
        assert!(!run(&on, cli(&[], &[], Some(false))).is_enabled("EFF102"));
        assert!(run(&plain, cli(&[], &[], Some(true))).is_enabled("EFF102"));
        // `--include-size-dependent` selects a preview rule's rewrite only with `lint.preview`.
        let size_dependent = |lint: &LintConfig| {
            run(
                lint,
                Selectors {
                    size_dependent_rewrites: true,
                    ..Selectors::default()
                },
            )
            .is_enabled("OPT110")
        };
        assert!(!size_dependent(&plain) && size_dependent(&on));
    }
}
