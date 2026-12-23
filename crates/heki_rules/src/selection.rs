//! Rule selection (docs/configuration.md, Ruff precedence).
//!
//! - Default: every `CORE_RULES` entry that runs without being named
//!   ([`RuleMeta::runs_unnamed`]): the `Default` rules, which are exact, and the `Contract`
//!   rules.
//! - `select` (CLI over config) replaces the default set (an empty `select` in the
//!   configuration selects no rule); `extend-select` adds; `ignore` and
//!   `per-file-ignores` remove.
//! - A selector is a code (`EFF105`), a slug (`async-blocking-fs`), or a code prefix
//!   (`EFF`, `MUT2`, `ALL`). A prefix enables only the rules that run without being named: the
//!   opt-in rules, such as `EFF105`, need their exact code or slug, and the run warns about a
//!   prefix that leaves out every opt-in rule it matches and selects no default rule, and about
//!   `ALL`. A code or slug selects its rule whatever its activation. `ignore` prefixes cover
//!   every matching rule.
//! - An exact rule whose single reports can be heuristic (an `OPT` report whose rewrite is not
//!   proven) shows those reports only with `lint.heuristic` or when its code or slug is
//!   selected.
//! - `lint.unfixable` names rules (as `ignore` does, prefixes covering every matching rule)
//!   whose fixes `--fix` and `--diff` leave out: their reports are still shown.

use crate::inline_policy::InlinePolicy;
use crate::severity::names_invalid_syntax;
use crate::{Activation, CORE_RULES, Certainty, RuleMeta, find_rule, removed_rule};
use heki_diagnostics::Diagnostic;
use heki_env::glob::FileSelector;
use heki_env::{Docs, Explain, HekiConfig, LintConfig, Problem, Setting};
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
    /// A `scopes` entry of an allow table of `lint.inline-suppressions` that does not compile:
    /// a pattern, or a function table (`table`), which the error points at by its key.
    #[error("{message}")]
    InlineScope {
        pattern: String,
        message: String,
        table: bool,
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
            Self::InlineScope { pattern, table, .. } => problem
                .help("write a scope as a contract's `allowed-*` entries name places: a module (`\"app.legacy\"`), a class or a function (`\"app.io.load_untyped\"`), or a function table of `modules`, `names`, and `exclude`")
                .docs(Docs::InlineSuppressions)
                .setting(Setting {
                    table: "lint.inline-suppressions.allow".to_owned(),
                    key: Some("scopes".to_owned()),
                    value: (!table).then(|| pattern.clone()),
                    ..Setting::default()
                }),
        }
    }
}

/// `problem` about `selector`, a word that names no rule, with the rules it might have meant;
/// `prefixes`: whether a prefix (`EFF`, `ALL`) would do. A selector with digits is a misspelled
/// code, so only codes are offered for it. A rule heki removed gets what became of it instead.
pub fn unknown_rule(problem: Problem, selector: &str, prefixes: bool) -> Problem {
    let (help, candidates) = match removed_rule(selector.trim()) {
        Some(removed) => (
            Some(removed.note()),
            removed.now().into_iter().map(str::to_owned).collect(),
        ),
        None => nearest_rules(selector, prefixes),
    };
    let mut problem = problem;
    if let Some(help) = help {
        problem = problem.help(help);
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

/// The "did you mean" line for `selector` and the rules it names, the closest first.
fn nearest_rules(selector: &str, prefixes: bool) -> (Option<String>, Vec<String>) {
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
    let help = candidates.first().map(|first| {
        let named = find_rule(first).map_or_else(
            || format!("`{first}`"),
            |r| format!("`{}` ({})", r.code, r.slug),
        );
        format!("did you mean {named}?")
    });
    (help, candidates)
}

/// The selection options of the command line, over the configuration (`--select`,
/// `--extend-select`, `--ignore`, `--heuristic` / `--no-heuristic`).
#[derive(Debug, Clone, Default)]
pub struct Selectors {
    pub select: Vec<String>,
    pub extend_select: Vec<String>,
    pub ignore: Vec<String>,
    /// `None`: `lint.heuristic` decides.
    pub heuristic: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct RuleSelection {
    enabled: BTreeSet<&'static str>,
    per_file: Vec<(FileSelector, BTreeSet<&'static str>)>,
    /// The enabled rules whose heuristic reports are withheld: exact rules that run without
    /// being named while `lint.heuristic` is off.
    exact_reports_only: BTreeSet<&'static str>,
    /// `lint.heuristic`, the command line's over the configuration's.
    heuristic: bool,
    /// The rules `ignore` names (by code, slug, or prefix).
    ignored: BTreeSet<&'static str>,
    /// The rules `lint.fail` names (by code, slug, or prefix): their reports fail the run.
    fail: BTreeSet<&'static str>,
    /// The rules `lint.unfixable` names (by code, slug, or prefix): `--fix` and `--diff` apply
    /// none of their fixes.
    unfixable: BTreeSet<&'static str>,
    /// The prefixes and `ALL` of `select` / `extend-select` that leave out opt-in rules they
    /// match ([`unnamed_opt_in`]).
    leaves_out_opt_in: Vec<String>,
    /// The inline suppression comments `lint.inline-suppressions` reports.
    inline: InlinePolicy,
    /// Whether an exact report fails the run also when its rule's default severity is `warning`:
    /// `heki check --since` shows only what a change adds.
    pub fail_on_exact: bool,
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
    /// Every rule: `ignore`, `per-file-ignores`, `fail`, `unfixable`.
    Any,
    /// A named rule whatever its activation, and of the rules a prefix or `ALL` matches those
    /// that run without being named: `select` and `extend-select`.
    Running,
}

impl Takes {
    /// Whether the list takes `rule` when a prefix or `ALL` matches it.
    const fn matched(self, rule: &RuleMeta) -> bool {
        match self {
            Self::Any => true,
            Self::Running => rule.runs_unnamed(),
        }
    }
}

/// The rules of `rules` a prefix or `ALL` matches. `None` when the selector is no prefix of a
/// rule's code.
fn matching(rules: &'static [RuleMeta], selector: &str) -> Option<Vec<&'static RuleMeta>> {
    let all = selector.eq_ignore_ascii_case("ALL");
    let matching: Vec<&RuleMeta> = rules
        .iter()
        .filter(|r| {
            all || r.code.len() > selector.len()
                && r.code[..selector.len()].eq_ignore_ascii_case(selector)
        })
        .collect();
    if selector.is_empty() || matching.is_empty() {
        return None;
    }
    Some(matching)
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
        return Some(vec![r]);
    }
    let matching = matching(rules, s)?;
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
    Ok(enabled)
}

/// The rules `select` / `extend-select` name by their code or slug.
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
        .collect()
}

/// The selectors of `select` / `extend-select` that leave out opt-in rules they match, where
/// that is likely not what was meant: `ALL`, which selects what no `select` selects, and a
/// prefix that matches opt-in rules and no default rule (`IMP3`).
fn unnamed_opt_in(rules: &'static [RuleMeta], lint: &LintConfig, cli: &Selectors) -> Vec<String> {
    let (select, extend) = selecting(lint, cli);
    select
        .into_iter()
        .chain(extend)
        .flat_map(|(list, _)| list)
        .filter(|s| {
            let s = s.trim();
            let Some(matching) = matching(rules, s).filter(|_| named(rules, s).is_none()) else {
                return false;
            };
            let has = |activation| matching.iter().any(|r| r.activation == activation);
            s.eq_ignore_ascii_case("ALL") || has(Activation::OptIn) && !has(Activation::Default)
        })
        .cloned()
        .collect()
}

impl RuleSelection {
    /// Resolve the effective rule set from `[tool.heki.lint]` and the command line. Every
    /// selector, and every name in `lint.severity`, must name a rule; `lint.severity` and
    /// `lint.fail` also take `invalid-syntax`.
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
        let mut enabled = enabled_before_ignore(rules, lint, cli, Takes::Running)?;
        let ignored = codes(rules, (&lint.ignore, "lint.ignore"), Takes::Any)?
            .into_iter()
            .chain(codes(rules, (&cli.ignore, "--ignore"), Takes::Any)?)
            .collect::<BTreeSet<_>>();
        enabled.retain(|code| !ignored.contains(code));
        let named_codes = named_rules(rules, lint, cli);
        let exact_reports_only = enabled
            .iter()
            .copied()
            .filter(|code| {
                named(rules, code).is_some_and(|r| {
                    !r.shows_heuristic_reports(named_codes.contains(code), heuristic)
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
        let unknown = |k: &&String| named(rules, k).is_none() && !names_invalid_syntax(k);
        if let Some(key) = lint.severity.keys().find(unknown) {
            return Err(SelectionError::UnknownRule {
                selector: key.clone(),
                origin: "lint.severity",
            });
        }
        // `invalid-syntax` is no rule: its severity reads the list itself.
        let mut fail = lint.fail.clone();
        fail.retain(|name| !names_invalid_syntax(name));
        let fail = codes(rules, (&fail, "lint.fail"), Takes::Any)?;
        let unfixable = codes(rules, (&lint.unfixable, "lint.unfixable"), Takes::Any)?;
        Ok(Self {
            inline: InlinePolicy::compile(lint)?,
            leaves_out_opt_in: unnamed_opt_in(rules, lint, cli),
            enabled,
            per_file,
            exact_reports_only,
            heuristic,
            ignored,
            fail,
            unfixable,
            fail_on_exact: false,
        })
    }

    /// What `lint.inline-suppressions` reports.
    pub fn inline_policy(&self) -> &InlinePolicy {
        &self.inline
    }

    /// What the run warns about its selection: each `ALL` and prefix of `select` /
    /// `extend-select` that leaves out the opt-in rules it matches ([`unnamed_opt_in`]).
    pub fn warnings(&self) -> Vec<String> {
        self.leaves_out_opt_in
            .iter()
            .map(|s| {
                let selects = if s.trim().eq_ignore_ascii_case("ALL") {
                    "selects the default rules, as no `select` does".to_owned()
                } else {
                    format!(
                        "selects no default rule: `{}` and other prefixes select only the \
                         default rules and the contract rules",
                        s.trim()
                    )
                };
                format!(
                    "Selection `{s}` {selects}. Name an opt-in rule by its code or name to run \
                     it (`heki rule --all` lists them)"
                )
            })
            .collect()
    }

    /// Whether the heuristic reports of the rules that run unnamed are shown
    /// (`lint.heuristic`).
    pub fn heuristic(&self) -> bool {
        self.heuristic
    }

    /// Whether `lint.unfixable` names the rule `code`: `--fix` and `--diff` leave its fixes out.
    pub fn is_unfixable(&self, code: &str) -> bool {
        self.unfixable.contains(code)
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

    /// Whether `ignore` (of the configuration or the command line) names the rule `code`.
    pub fn is_ignored(&self, code: &str) -> bool {
        self.ignored.contains(code)
    }

    /// Whether the enabled rule `code` shows only its exact reports ([`Self::withhold_heuristic`]).
    pub fn withholds_heuristic(&self, code: &str) -> bool {
        self.exact_reports_only.contains(code)
    }

    /// Whether `--heuristic` / `lint.heuristic = true` is active for this run.
    pub fn heuristic_enabled(&self) -> bool {
        self.heuristic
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

/// Whether a run ends with the lines that point past what it shows ([`heuristic_hint`],
/// [`RECOMMEND_HINT`]): when nobody has set heki up in the project, which has no heki
/// configuration (`cfg` is [`HekiConfig::configured`] when it has one) and is run without a
/// `baseline`. Once the maintainers have configured heki, what a run shows is their choice, and
/// `heki recommend` counts what it leaves out.
pub fn shows_next_steps(cfg: &HekiConfig, baseline: bool) -> bool {
    !cfg.configured && !baseline
}

/// The line a text output ends with when a run withholds heuristic reports of the rules that ran
/// (`lint.heuristic` is off): how many, as output would show them, and the option that lists them,
/// named as a description, not as a command: a first run would take a command for its next step,
/// while a report whose premises heki could not establish may be wrong about the code. Nothing
/// withheld, no line: the heuristic
/// rules that are off alone are no report the run held back. Only a run [`shows_next_steps`] of
/// the project configured by `cfg`, run with a `baseline` or without, has it. With the option, a
/// run over the changes `since` a git ref lists only what the ref did not have.
pub fn heuristic_hint(
    withheld: &crate::FoldedCount,
    cfg: &HekiConfig,
    baseline: bool,
    since: Option<&str>,
) -> Option<String> {
    let reports: usize = withheld.by_rule().values().sum();
    let listed = since.map_or("them".into(), |at| format!("those `{at}` did not have"));
    (reports > 0 && shows_next_steps(cfg, baseline)).then(|| {
        format!(
            "Not shown: {reports} heuristic report(s), which may be wrong about the code \
             (`--heuristic` lists {listed})."
        )
    })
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

/// What a run checked, as the first line of a text run that shows no report starts: the `files`
/// and `functions` analyzed, and the `rules` that ran by their families in plain words, with
/// `contracts` when the configuration declares some (the contract rules report only for those,
/// so they are not counted among the rules).
pub fn checked_line(
    files: usize,
    functions: usize,
    rules: &[&crate::RuleMeta],
    contracts: bool,
) -> String {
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
    let checked = format!("Checked {files} file(s) ({functions} function(s))");
    match words.len() {
        0 => format!("{checked} with no rule{contracts}"),
        _ => {
            let last = words.pop().unwrap_or_default();
            let list = match words.len() {
                0 => last.to_owned(),
                1 => format!("{} and {last}", words[0]),
                _ => format!("{}, and {last}", words.join(", ")),
            };
            format!(
                "{checked} with {} rule(s){contracts} for {list}",
                rules.len()
            )
        }
    }
}

/// The note for the `count` reports a run shows (`which` names them) that `heki check` does not
/// fail on at `fail-on = "error"`: warnings. `heki check` ends a text run with it, and
/// `heki recommend` lists it among its notes.
pub fn not_failing_note(count: usize, which: &str) -> String {
    format!(
        "heki check does not fail on {count} {which}: warnings. \
         `fail-on = \"warning\"` in the lint settings makes them fail it."
    )
}

/// The line a text run ends with when it shows nothing on a whole project that [`shows_next_steps`]:
/// what to do next is `heki recommend`'s question.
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
        assert!(d.is_enabled("EFF101") && d.is_enabled("MUT201") && d.is_enabled("MUT119"));
        assert!(!d.is_enabled("EFF105") && !d.is_enabled("MUT103"));
        // The rules for slow code are opt-in: no prefix selects them, their code does.
        for code in ["OPT101", "OPT102", "OPT113", "DATA101"] {
            let family = code.trim_end_matches(|c: char| c.is_ascii_digit());
            for unnamed in [&[][..], &[family], &["ALL"]] {
                assert!(!sel(&lint, unnamed, &[], &[]).is_enabled(code), "{code}");
            }
            assert!(sel(&lint, &[], &[code], &[]).is_enabled(code), "{code}");
        }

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
    fn heuristic_rules_run_only_when_named() {
        let plain = LintConfig::default();
        // The default set is the rules that run without being named, with `lint.heuristic` too.
        for lint in [plain.clone(), with_heuristic()] {
            let all = sel(&lint, &[], &[], &[]);
            for r in CORE_RULES {
                assert_eq!(all.is_enabled(r.code), r.runs_unnamed(), "{}", r.code);
            }
        }
        // A heuristic rule that is no contract's runs neither by default nor for a prefix or
        // `ALL`, whatever `lint.heuristic` says. Its code or name selects it.
        for code in ["MUT118", "EFF117", "EFF118", "OPT112"] {
            let rule = find_rule(code).unwrap();
            assert_eq!(rule.activation, Activation::OptIn, "{code}");
            for lint in [plain.clone(), with_heuristic()] {
                for prefix in [&code[..3], "ALL"] {
                    assert!(!sel(&lint, &[prefix], &[], &[]).is_enabled(code), "{code}");
                }
            }
            for named in [code, rule.slug] {
                let s = sel(&plain, &[], &[named], &[]);
                assert!(
                    s.is_enabled(code) && !s.withholds_heuristic(code),
                    "{named}"
                );
            }
        }
        assert!(sel(&plain, &["MUT"], &[], &[]).is_enabled("MUT201"));
    }

    #[test]
    fn opt_in_rules_run_only_when_named_and_then_show_their_heuristic_reports() {
        let plain = LintConfig::default();
        // A heuristic opt-in rule and an exact one whose unproven rewrites are heuristic reports.
        for code in ["MUT107", "OPT103"] {
            assert!(!sel(&plain, &[], &[], &[]).is_enabled(code), "{code}");
            assert!(!sel(&plain, &["ALL"], &[], &[]).is_enabled(code), "{code}");
            let prefix = sel(&with_heuristic(), &[&code[..3]], &[], &[]);
            assert!(!prefix.is_enabled(code), "{code}");
            let named = sel(&plain, &[], &[code], &[]);
            assert!(
                named.is_enabled(code) && !named.withholds_heuristic(code),
                "{code}"
            );
        }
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
            target: Default::default(),
            severity: heki_env::Severity::Warning,
            certainty,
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
        };
        let selection = RuleSelection {
            enabled: BTreeSet::from(["OPT110", "OPT111"]),
            per_file: Vec::new(),
            exact_reports_only: BTreeSet::from(["OPT110"]),
            heuristic: false,
            ignored: BTreeSet::new(),
            fail: BTreeSet::new(),
            unfixable: BTreeSet::new(),
            leaves_out_opt_in: Vec::new(),
            inline: InlinePolicy::default(),
            fail_on_exact: false,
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
        assert_eq!(
            heuristic_hint(
                &crate::FoldedCount::default(),
                &HekiConfig::default(),
                false,
                None
            ),
            None
        );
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
                "Checked 2 file(s) (5 function(s)) with no rule and the declared contracts",
            ),
            (
                &["EFF101"],
                false,
                "Checked 2 file(s) (5 function(s)) with 1 rule(s) for blocking calls and other \
                 side effects",
            ),
            (
                &["OPT101", "EFF101"],
                true,
                "Checked 2 file(s) (5 function(s)) with 2 rule(s) and the declared contracts for \
                 blocking calls and other side effects and slow code in loops",
            ),
            (
                &["IMP101", "OPT101", "DATA101", "EFF101", "MUT110"],
                false,
                "Checked 2 file(s) (5 function(s)) with 5 rule(s) for changes to objects other code \
                 holds, blocking calls and other side effects, slow pandas and NumPy building, \
                 slow code in loops, and imports",
            ),
        ] {
            assert_eq!(checked_line(2, 5, &rules(codes), contracts), line);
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
        let cli = sel(&lint, &["EFF"], &[], &[]);
        assert!(cli.is_enabled("EFF101") && !cli.is_enabled("MUT201"));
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

    #[test]
    fn unfixable_takes_selectors_as_ignore_does() {
        // A prefix covers the opt-in rules too, a name its rule, and an unknown selector is an
        // error naming the key.
        for (selectors, unfixable) in [
            (&["OPT12"][..], &["OPT120", "OPT121"][..]),
            (&["list-front-pop"], &["OPT120"]),
            (&[], &[]),
        ] {
            let lint = LintConfig {
                unfixable: selectors.iter().map(|s| (*s).into()).collect(),
                ..LintConfig::default()
            };
            let s = sel(&lint, &[], &[], &[]);
            for code in ["OPT101", "OPT110", "OPT120", "OPT121", "MUT118"] {
                assert_eq!(
                    s.is_unfixable(code),
                    unfixable.contains(&code),
                    "{selectors:?} {code}"
                );
            }
        }
        let lint = LintConfig {
            unfixable: vec!["NOPE1".into()],
            ..LintConfig::default()
        };
        let err = RuleSelection::resolve(&lint, &Selectors::default());
        assert!(
            matches!(err, Err(SelectionError::UnknownRule { selector, origin: "lint.unfixable" }) if selector == "NOPE1")
        );
    }

    #[test]
    fn a_prefix_that_leaves_out_opt_in_rules_and_selects_no_default_rule_warns() {
        let plain = LintConfig::default();
        let hint = |s: &str| {
            format!(
                "Selection `{s}` selects no default rule: `{s}` and other prefixes select only \
                 the default rules and the contract rules. Name an opt-in rule by its code or \
                 name to run it (`heki rule --all` lists them)"
            )
        };
        let all = "Selection `ALL` selects the default rules, as no `select` does. Name an \
                   opt-in rule by its code or name to run it (`heki rule --all` lists them)";
        // `IMP3` matches opt-in rules only; `ALL` selects the default set.
        let imp = sel(&plain, &["IMP3"], &["ALL"], &[]);
        assert!(!imp.is_enabled("IMP302") && !imp.is_enabled("IMP107") && imp.is_enabled("EFF101"));
        assert_eq!(imp.warnings(), [hint("IMP3"), all.to_owned()]);
        assert_eq!(sel(&plain, &[], &["all"], &[]).warnings().len(), 1);
        // A prefix that selects a default rule, one that matches no opt-in rule (`MUT2`, the
        // contract rules), a code, a name, and `ignore` do not warn.
        for (select, ignore) in [
            (&["EFF"][..], &[][..]),
            (&["MUT2"], &[]),
            (&["IMP101", "import-cycle"], &[]),
            (&[], &["IMP"]),
        ] {
            assert!(
                sel(&plain, select, &[], ignore).warnings().is_empty(),
                "{select:?}"
            );
        }
    }
}
