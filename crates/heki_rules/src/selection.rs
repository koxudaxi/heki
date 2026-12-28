//! Rule selection (docs/configuration.md, Ruff precedence).
//!
//! - Default: every `CORE_RULES` entry that runs without a selection
//!   ([`RuleMeta::runs_unnamed`]): the `Default` rules, which are exact, and the `Contract`
//!   rules.
//! - `select` (CLI over config) replaces the default set (an empty `select` in the
//!   configuration selects no rule); `extend-select` adds; `ignore` and
//!   `per-file-ignores` remove.
//! - The `Contract` rules run whatever `select` says, as they report only for the contracts the
//!   configuration declares: only `ignore` and `per-file-ignores` turn them off.
//! - A selector is a code (`EFF105`), a slug (`async-blocking-fs`), or a code prefix
//!   (`EFF`, `MUT2`, `ALL`). A prefix enables every matching rule that is not experimental: an
//!   experimental rule needs its exact code or slug, and the run warns about a prefix that
//!   matches no other rule. `ignore` prefixes cover every matching rule.
//! - Heuristic reports show only with `lint.heuristic` or when the code or slug of their rule is
//!   selected. A contract rule shows every report.
//! - `lint.unfixable` names rules (as `ignore` does, prefixes covering every matching rule)
//!   whose fixes `--fix` and `--diff` leave out: their reports are still shown.

use crate::experimental::experimental_rule;
use crate::inline_policy::InlinePolicy;
use crate::severity::names_invalid_syntax;
use crate::unchecked::ContractsRun;
use crate::{Activation, CORE_RULES, Certainty, RuleMeta, find_rule, removed_rule};
use heki_diagnostics::{BaselineKey, Diagnostic};
use heki_env::glob::FileSelector;
use heki_env::{Docs, Explain, HekiConfig, LintConfig, Problem, Setting};
use std::collections::{BTreeMap, BTreeSet};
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

impl Selectors {
    /// Whether the command line chooses the rules to run (`--select`, `--extend-select`).
    pub fn chosen(&self) -> bool {
        !self.select.is_empty() || !self.extend_select.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct RuleSelection {
    enabled: BTreeSet<&'static str>,
    /// The rules `select` / `extend-select` name by their code or slug.
    named: BTreeSet<&'static str>,
    per_file: Vec<(FileSelector, BTreeSet<&'static str>)>,
    /// The enabled rules whose heuristic reports are withheld: those of no contract that run
    /// without being named while `lint.heuristic` is off.
    exact_reports_only: BTreeSet<&'static str>,
    /// `lint.heuristic`, the command line's over the configuration's; `None` where neither sets it.
    heuristic: Option<bool>,
    /// The rules `ignore` names (by code, slug, or prefix), each with the first selector that
    /// does.
    ignored: BTreeMap<&'static str, IgnoredBy>,
    /// The rules `lint.fail` names (by code, slug, or prefix): their reports fail the run.
    fail: BTreeSet<&'static str>,
    /// The rules `lint.unfixable` names (by code, slug, or prefix): `--fix` and `--diff` apply
    /// none of their fixes.
    unfixable: BTreeSet<&'static str>,
    /// The prefixes of `select` / `extend-select` that select no rule ([`selects_no_rule`]).
    selects_no_rule: Vec<String>,
    /// The inline suppression comments `lint.inline-suppressions` reports.
    inline: InlinePolicy,
    /// Whether the command line leaves out reports that the configuration alone shows.
    narrowed: bool,
    /// Whether an exact report fails the run also when its rule's default severity is `warning`:
    /// `heki check --since` shows only what a change adds.
    pub fail_on_exact: bool,
}

/// What turns a rule off in every file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredBy {
    /// The selector as written (`MUT2`).
    pub selector: String,
    /// The list that holds it: `lint.ignore` or `--ignore`.
    pub origin: &'static str,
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
    /// A named rule, and of the rules a prefix or `ALL` matches those that are not experimental
    /// and those of a contract, which report only once it is declared: `select` and
    /// `extend-select`.
    Running,
}

impl Takes {
    /// Whether the list takes `rule` when a prefix or `ALL` matches it.
    fn matched(self, rule: &RuleMeta) -> bool {
        match self {
            Self::Any => true,
            Self::Running => rule.runs_unnamed() || experimental_rule(rule.code).is_none(),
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

/// The enabled rules of `rules` before `ignore`.
fn enabled_before_ignore(
    rules: &'static [RuleMeta],
    lint: &LintConfig,
    cli: &Selectors,
) -> Result<BTreeSet<&'static str>, SelectionError> {
    let (select, extend) = selecting(lint, cli);
    let mut enabled: BTreeSet<&'static str> = match select {
        None => rules
            .iter()
            .filter(|r| r.runs_unnamed())
            .map(|r| r.code)
            .collect(),
        Some(select) => codes(rules, select, Takes::Running)?,
    };
    for list in extend {
        enabled.extend(codes(rules, list, Takes::Running)?);
    }
    Ok(enabled)
}

/// The rules `ignore` of the configuration and of the command line name.
fn ignored_rules(
    rules: &'static [RuleMeta],
    lint: &LintConfig,
    cli: &Selectors,
) -> Result<BTreeMap<&'static str, IgnoredBy>, SelectionError> {
    let mut ignored = BTreeMap::new();
    for (selectors, origin) in [(&lint.ignore, "lint.ignore"), (&cli.ignore, "--ignore")] {
        for selector in selectors {
            for code in codes(rules, (std::slice::from_ref(selector), origin), Takes::Any)? {
                ignored.entry(code).or_insert_with(|| IgnoredBy {
                    selector: selector.clone(),
                    origin,
                });
            }
        }
    }
    Ok(ignored)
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

/// The selectors of `select` / `extend-select` that select no rule: prefixes that match
/// experimental rules alone (`IMP3`).
fn selects_no_rule(rules: &'static [RuleMeta], lint: &LintConfig, cli: &Selectors) -> Vec<String> {
    let (select, extend) = selecting(lint, cli);
    select
        .into_iter()
        .chain(extend)
        .flat_map(|(list, _)| list)
        .filter(|s| resolve(rules, s, Takes::Running).is_some_and(|taken| taken.is_empty()))
        .cloned()
        .collect()
}

impl RuleSelection {
    /// Resolve the effective rule set from `[tool.heki.lint]` and the command line. Every
    /// selector, and every name in `lint.severity`, must name a rule; `lint.severity` and
    /// `lint.fail` also take `invalid-syntax`.
    pub fn resolve(lint: &LintConfig, cli: &Selectors) -> Result<Self, SelectionError> {
        let mut selection = Self::resolve_in(CORE_RULES, lint, cli)?;
        if !cli.select.is_empty() || !cli.ignore.is_empty() || cli.heuristic == Some(false) {
            // What the command line replaces may be a selector that names no rule.
            let configured = Self::resolve_in(CORE_RULES, lint, &Selectors::default());
            selection.narrowed = configured.map_or(true, |c| selection.leaves_out_of(&c));
        }
        Ok(selection)
    }

    /// Whether this selection leaves out reports that `other` shows.
    fn leaves_out_of(&self, other: &Self) -> bool {
        !other.enabled.is_subset(&self.enabled)
            || (self.exact_reports_only.intersection(&other.enabled))
                .any(|code| !other.withholds_heuristic(code))
    }

    /// Exactly the rules `codes`, given by their codes so that no heuristic report of theirs is
    /// withheld, with the `per-file-ignores` of `lint`: what a trial run needs, where a rule of
    /// the project's contracts runs only when it is among `codes`.
    pub fn of_codes(lint: &LintConfig, codes: Vec<String>) -> Result<Self, SelectionError> {
        let lint = LintConfig {
            select: Some(Vec::new()),
            extend_select: Vec::new(),
            ignore: Vec::new(),
            ..lint.clone()
        };
        let selectors = Selectors {
            select: codes,
            heuristic: Some(true),
            ..Selectors::default()
        };
        let mut selection = Self::resolve(&lint, &selectors)?;
        selection.enabled.clone_from(&selection.named);
        Ok(selection)
    }

    /// [`Self::resolve`] over the rule table `rules`.
    fn resolve_in(
        rules: &'static [RuleMeta],
        lint: &LintConfig,
        cli: &Selectors,
    ) -> Result<Self, SelectionError> {
        let heuristic = cli.heuristic.or(lint.heuristic);
        let mut enabled = enabled_before_ignore(rules, lint, cli)?;
        let of_contracts = rules
            .iter()
            .filter(|r| r.activation == Activation::Contract);
        enabled.extend(of_contracts.map(|r| r.code));
        let ignored = ignored_rules(rules, lint, cli)?;
        enabled.retain(|code| !ignored.contains_key(code));
        let named_codes = named_rules(rules, lint, cli);
        let exact_reports_only = enabled
            .iter()
            .copied()
            .filter(|code| {
                named(rules, code).is_some_and(|r| {
                    !r.shows_heuristic_reports(named_codes.contains(code), heuristic == Some(true))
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
            selects_no_rule: selects_no_rule(rules, lint, cli),
            enabled,
            named: named_codes,
            per_file,
            exact_reports_only,
            heuristic,
            ignored,
            fail,
            unfixable,
            narrowed: false,
            fail_on_exact: false,
        })
    }

    /// This selection with those of its rules that `codes` names alone.
    pub(crate) fn only(&self, codes: &[&str]) -> Self {
        let mut out = self.clone();
        out.enabled.retain(|code| codes.contains(code));
        out
    }

    /// What `lint.inline-suppressions` reports.
    pub fn inline_policy(&self) -> &InlinePolicy {
        &self.inline
    }

    /// What the run warns about its selection: each prefix of `select` / `extend-select` that
    /// selects no rule ([`selects_no_rule`]).
    pub fn warnings(&self) -> Vec<String> {
        let warning = |s: &String| {
            format!(
                "Selection `{s}` selects no rule: the rules it matches are experimental. Name one \
                 by its code or name to run it (`heki rule --all` lists them)"
            )
        };
        self.selects_no_rule.iter().map(warning).collect()
    }

    /// Whether the rule `code` runs and `select` or `extend-select` names it by its code or slug,
    /// where a prefix or `ALL` only matches it.
    pub fn names(&self, code: &str) -> bool {
        self.is_enabled(code) && self.named.contains(code)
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

    /// Whether a rule runs whose rewrites trust the names of `builtins`.
    pub fn trusts_builtins(&self) -> bool {
        (heki_soundness::OptRule::ALL.iter()).any(|rule| self.is_enabled(rule.code()))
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
        self.ignored.contains_key(code)
    }

    /// The `ignore` selector that names the rule `code`.
    pub fn ignored_by(&self, code: &str) -> Option<&IgnoredBy> {
        self.ignored.get(code)
    }

    /// Whether `per-file-ignores` names the enabled rule `code` for some files.
    pub fn is_ignored_in_files(&self, code: &str) -> bool {
        self.is_enabled(code) && self.per_file.iter().any(|(_, rules)| rules.contains(code))
    }

    /// Whether the enabled rule `code` shows only its exact reports ([`Self::withhold_heuristic`]).
    pub fn withholds_heuristic(&self, code: &str) -> bool {
        self.exact_reports_only.contains(code)
    }

    /// Whether `--heuristic` / `lint.heuristic = true` is active for this run.
    pub fn heuristic_enabled(&self) -> bool {
        self.heuristic == Some(true)
    }

    /// Whether a run says how many heuristic reports it withholds ([`Self::heuristic_hint`]): not
    /// when the configuration or the command line sets `lint.heuristic`, as leaving them out is
    /// then a choice.
    pub fn counts_withheld(&self) -> bool {
        self.heuristic.is_none()
    }

    /// The line a text output ends with when a run withholds heuristic reports of the rules that
    /// ran: how many, as output would show them, and the option that lists them, named as a
    /// description, not as a command: a first run would take a command for its next step, while a
    /// report whose premises heki could not establish may be wrong about the code. No line when
    /// nothing is `withheld` (the heuristic rules that are off alone are no report the run held
    /// back) or the run does not count them ([`Self::counts_withheld`]). With the option, a run
    /// over the changes `since` a git ref lists only what the ref did not have.
    pub fn heuristic_hint(
        &self,
        withheld: &crate::FoldedCount,
        since: Option<&str>,
    ) -> Option<String> {
        let reports: usize = withheld.by_rule().values().sum();
        let listed = since.map_or("them".into(), |at| format!("those `{at}` did not have"));
        (reports > 0 && self.counts_withheld()).then(|| {
            format!(
                "Not shown: {reports} heuristic report(s), which may be wrong about the code \
                 (`--heuristic` lists {listed})."
            )
        })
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

    /// Whether a run shows the report `d`: its rule runs, and the report is not withheld.
    pub(crate) fn shows(&self, d: &Diagnostic) -> bool {
        self.is_enabled(&d.rule_code) && !self.withholds(d)
    }

    /// Whether a run can judge the baseline entry `key`, when the rule of it runs. A bare
    /// `# noqa` may be reported only for what it hides, and its entry does not name the rules: a
    /// run whose command line leaves some out knows nothing of it.
    pub(crate) fn judges(&self, key: &BaselineKey) -> bool {
        !self.narrowed || !self.inline.follows_the_hidden(key)
    }

    /// Whether the selection withholds the report `d`: a heuristic one of a rule nothing names.
    pub fn withholds(&self, d: &Diagnostic) -> bool {
        d.certainty != Certainty::Exact && self.exact_reports_only.contains(d.rule_code.as_str())
    }
}

/// Whether a run that shows nothing ends with what to run next ([`next_step`]): when nobody has
/// set heki up in the project, which has no heki configuration (`cfg` is
/// [`HekiConfig::configured`] when it has one) and is run without a `baseline`.
pub fn shows_next_steps(cfg: &HekiConfig, baseline: bool) -> bool {
    !cfg.configured && !baseline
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
/// `contracts` the run checked (the contract rules report only for those, so they are not counted
/// among the rules).
pub fn checked_line(
    files: usize,
    functions: usize,
    rules: &[&crate::RuleMeta],
    contracts: &ContractsRun,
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
    let contracts = contracts.words();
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
/// what to do next is `heki recommend`'s question, after the opt-in rules for a run whose command
/// line has not `chosen` rules ([`Selectors::chosen`]). It says nothing of what they would report:
/// running them for a count would make every first run half as long again.
pub fn next_step(chosen: bool) -> &'static str {
    if chosen {
        "Next: `heki recommend` lists the rules worth turning on here and the parameter types the \
         code already keeps."
    } else {
        "Next: `heki check --select ALL` also runs the opt-in rules. `heki recommend` lists the \
         ones worth turning on here and the parameter types the code already keeps."
    }
}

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
        let default = sel(&lint, &[], &[], &[]);
        for code in ["EFF101", "MUT119", "MUT201", "OPT101", "OPT102", "DATA101"] {
            assert!(default.is_enabled(code), "{code}");
        }
        // An opt-in rule runs when its prefix, `ALL`, its code or its slug is selected.
        for code in ["EFF105", "MUT103", "OPT103", "OPT113"] {
            assert!(!default.is_enabled(code), "{code}");
            let family = code.trim_end_matches(|c: char| c.is_ascii_digit());
            for selector in [
                family,
                &code[..4],
                "ALL",
                code,
                find_rule(code).unwrap().slug,
            ] {
                let selected = sel(&lint, &[], &[selector], &[]);
                assert!(selected.is_enabled(code), "{code} by {selector}");
            }
        }
        // `select` replaces the default rules and leaves those of the declared contracts on.
        for select in [&["EFF"][..], &["OPT101"]] {
            let selected = sel(&lint, select, &[], &[]);
            assert!(selected.is_enabled("MUT201") && !selected.is_enabled("MUT119"));
        }
        assert!(!sel(&lint, &["EFF"], &[], &["MUT2"]).is_enabled("MUT201"));

        let ign = sel(&lint, &["ALL"], &[], &["MUT", "async-blocking-fs"]);
        assert!(!ign.is_enabled("MUT101") && !ign.is_enabled("EFF105") && ign.is_enabled("EFF101"));
        assert!(ign.is_ignored("MUT101") && ign.is_ignored("EFF105") && !ign.is_ignored("EFF101"));
    }

    #[test]
    fn all_selects_every_rule_but_the_experimental_ones_of_no_contract() {
        for lint in [LintConfig::default(), with_heuristic()] {
            let default = sel(&lint, &[], &[], &[]);
            let all = sel(&lint, &["ALL"], &[], &[]);
            for r in CORE_RULES {
                assert_eq!(default.is_enabled(r.code), r.runs_unnamed(), "{}", r.code);
                let contract = r.activation == Activation::Contract;
                let taken = contract || experimental_rule(r.code).is_none();
                assert_eq!(all.is_enabled(r.code), taken, "{}", r.code);
                assert!(!all.names(r.code), "{}", r.code);
                for name in [r.code, r.slug] {
                    let named = sel(&lint, &[], &[name], &[]);
                    assert!(named.is_enabled(r.code) && named.names(r.code), "{name}");
                    assert!(!named.withholds_heuristic(r.code), "{name}");
                }
            }
        }
    }

    #[test]
    fn a_prefix_withholds_the_heuristic_reports_a_code_shows() {
        // A heuristic opt-in rule, an exact one whose unproven rewrites are heuristic reports,
        // and a default rule.
        for code in ["MUT107", "OPT103", "EFF101"] {
            for selector in [&code[..3], "ALL"] {
                let plain = sel(&LintConfig::default(), &[selector], &[], &[]);
                assert!(plain.withholds_heuristic(code), "{code} by {selector}");
                let shown = sel(&with_heuristic(), &[selector], &[], &[]);
                assert!(!shown.withholds_heuristic(code), "{code} by {selector}");
            }
        }
        // A contract rule shows every report: declaring the contract asks for them.
        assert!(!sel(&LintConfig::default(), &["MUT"], &[], &[]).withholds_heuristic("MUT201"));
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
            named: BTreeSet::from(["OPT111"]),
            per_file: Vec::new(),
            exact_reports_only: BTreeSet::from(["OPT110"]),
            heuristic: None,
            ignored: BTreeMap::new(),
            fail: BTreeSet::new(),
            unfixable: BTreeSet::new(),
            selects_no_rule: Vec::new(),
            inline: InlinePolicy::default(),
            narrowed: false,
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
        let selection = sel(&LintConfig::default(), &[], &[], &[]);
        assert!(selection.counts_withheld());
        let withheld = crate::FoldedCount::default();
        assert_eq!(selection.heuristic_hint(&withheld, None), None);
    }

    #[test]
    fn the_checked_line_names_the_families_of_the_rules() {
        let rules = |codes: &[&str]| -> Vec<&'static crate::RuleMeta> {
            codes.iter().map(|c| crate::find_rule(c).unwrap()).collect()
        };
        let run = |declared, off, except_files| ContractsRun {
            declared,
            off,
            except_files,
            ..ContractsRun::default()
        };
        let (none, both) = (ContractsRun::default(), run(2, 0, false));
        for (codes, contracts, line) in [
            (
                &[][..],
                both,
                "Checked 2 file(s) (5 function(s)) with no rule and the declared contracts",
            ),
            (
                &[],
                run(2, 1, true),
                "Checked 2 file(s) (5 function(s)) with no rule and 1 of the 2 declared contracts \
                 (except where `lint.per-file-ignores` says)",
            ),
            (
                &[],
                run(2, 2, false),
                "Checked 2 file(s) (5 function(s)) with no rule",
            ),
            (
                &["EFF101"],
                none,
                "Checked 2 file(s) (5 function(s)) with 1 rule(s) for blocking calls and other \
                 side effects",
            ),
            (
                &["OPT101", "EFF101"],
                both,
                "Checked 2 file(s) (5 function(s)) with 2 rule(s) and the declared contracts for \
                 blocking calls and other side effects and slow code in loops",
            ),
            (
                &["IMP101", "OPT101", "DATA101", "EFF101", "MUT110"],
                none,
                "Checked 2 file(s) (5 function(s)) with 5 rule(s) for changes to objects other code \
                 holds, blocking calls and other side effects, slow pandas and NumPy building, \
                 slow code in loops, and imports",
            ),
        ] {
            assert_eq!(checked_line(2, 5, &rules(codes), &contracts), line);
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
        assert!(cfg_only.is_enabled("MUT119") && !cfg_only.is_enabled("EFF101"));
        assert!(cfg_only.is_enabled("EFF105"));
        let cli = sel(&lint, &["EFF"], &[], &[]);
        assert!(cli.is_enabled("EFF101") && !cli.is_enabled("MUT119"));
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
    fn a_prefix_of_experimental_rules_alone_warns() {
        let plain = LintConfig::default();
        let imp = sel(&plain, &["IMP3"], &["ALL"], &[]);
        assert!(!imp.is_enabled("IMP302") && imp.is_enabled("EFF101"));
        assert_eq!(
            imp.warnings(),
            [
                "Selection `IMP3` selects no rule: the rules it matches are experimental. Name one \
              by its code or name to run it (`heki rule --all` lists them)"
            ]
        );
        // `ALL`, other prefixes, a code, a name, and `ignore` do not warn.
        for (select, ignore) in [
            (&["ALL"][..], &[][..]),
            (&["EFF"], &[]),
            (&["MUT2"], &[]),
            (&["IMP302", "import-cycle"], &[]),
            (&[], &["IMP3"]),
        ] {
            let warnings = sel(&plain, select, &[], ignore).warnings();
            assert_eq!(warnings, [""; 0], "{select:?}");
        }
    }
}
