//! `lint.inline-suppressions`: the allow tables compiled once from the configuration, and the
//! judgment of each inline suppression comment, heki's and the other tools', in the scope of the
//! code it silences.

use crate::find_rule;
use crate::mut_rules::FunctionMatcher;
use crate::project::{
    FunctionLines, INLINE_SUPPRESSION, ParsedFile, SuppressionReport, is_suppression_report,
};
use crate::selection::{RuleSelection, SelectionError};
use crate::selector::FunctionSelector;
use heki_ast::{LineIndex, Span};
use heki_diagnostics::{
    BaselineKey, Diagnostic, DirectiveForm, InlineIgnores, Reach, Suppression, SuppressionForm,
    tool_code_keys,
};
use heki_effect::{FuncKey, ProjectDecls};
use heki_env::problem::suppression_settings;
use heki_env::{FunctionEntry, FunctionTable, LintConfig, SuppressionTool, ToolGroup, ToolSet};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// The key an error of a `scopes` entry names.
const SCOPES: &str = "`scopes` of `lint.inline-suppressions.allow`";

/// The qualname of a module body: where a file-level directive is judged.
const MODULE: &str = "<module>";

/// What one suppression suppressed.
#[derive(Clone, Default)]
pub(crate) struct Suppressed {
    /// The rules it suppressed reports of.
    pub(crate) rules: FxHashSet<String>,
    /// Whether the run would show one of those reports.
    hides_shown: bool,
}

impl Suppressed {
    pub(crate) fn add(&mut self, d: &Diagnostic, selection: &RuleSelection) {
        self.rules.insert(d.rule_code.clone());
        self.hides_shown |= selection.shows(d);
    }
}

/// The bare `# noqa` comments that are reported only for what they hide
/// ([`InlinePolicy::directives`]), for counts under another selection than the one of the run
/// that found them: by file and the start of the comment.
#[derive(Default)]
pub(crate) struct BareNoqas(FxHashMap<PathBuf, FxHashMap<u32, BareNoqa>>);

#[derive(Default)]
pub(crate) struct BareNoqa {
    /// Whether the current selection shows a report it hides, and so reports the comment.
    pub(crate) reported_now: bool,
    /// The rules it hides reports of.
    pub(crate) hides: FxHashSet<String>,
}

impl BareNoqas {
    /// The comments of `files` that hide `hidden`, under the selection `current`.
    pub(crate) fn of<'d>(
        files: &[ParsedFile],
        hidden: impl IntoIterator<Item = &'d Diagnostic>,
        current: &RuleSelection,
    ) -> Self {
        let mut out = Self::default();
        if !current.inline_policy().bare_noqa_follows_the_hidden() {
            return out;
        }
        let mut of_file: FxHashMap<&Path, Vec<&Diagnostic>> = FxHashMap::default();
        for d in hidden {
            of_file.entry(&d.path).or_default().push(d);
        }
        for file in files {
            let Some(hidden) = of_file.get(file.path.as_path()) else {
                continue;
            };
            let ign = InlineIgnores::from_comments(&file.source, &file.comments, |word| {
                find_rule(word).is_some()
            });
            for d in hidden {
                for i in ign.suppressing(d.line, &d.rule_code, &d.rule_slug) {
                    let s = &ign.suppressions()[i];
                    if s.is_bare_noqa() {
                        let comments = out.0.entry(file.path.clone()).or_default();
                        let comment = comments.entry(s.span.start).or_default();
                        comment.reported_now |= current.shows(d);
                        comment.hides.insert(d.rule_code.clone());
                    }
                }
            }
        }
        out
    }

    /// The comment `d` is on, when `d` is a report on one of these.
    pub(crate) fn of_report(&self, d: &Diagnostic) -> Option<&BareNoqa> {
        if d.rule_code != INLINE_SUPPRESSION {
            return None;
        }
        self.0.get(&d.path)?.get(&d.span.start)
    }
}

/// What `lint.inline-suppressions` denies, compiled: the tools whose comments are reported, and
/// the allow tables.
#[derive(Debug, Clone, Default)]
pub struct InlinePolicy {
    denied: ToolSet,
    message: Option<String>,
    allow: Vec<Allowance>,
}

/// An allow table: its scopes compiled as the `allowed-*` entries of a contract.
#[derive(Debug, Clone)]
struct Allowance {
    tools: ToolSet,
    scopes: Option<Vec<Scope>>,
    /// For each tool of `tools`, the codes the table lists. `None`: any codes.
    codes: Option<HashMap<SuppressionTool, ListedCodes>>,
}

/// The codes an allow table lists, read as codes of one tool.
#[derive(Debug, Clone)]
struct ListedCodes {
    /// Each code as the table writes it, with its keys ([`code_keys`]).
    written: Vec<(String, Vec<Cow<'static, str>>)>,
    /// The keys of them all.
    keys: HashSet<Cow<'static, str>>,
}

impl ListedCodes {
    fn of(tool: SuppressionTool, codes: &[String]) -> Self {
        let written: Vec<_> = (codes.iter())
            .map(|c| (c.clone(), code_keys(tool, c)))
            .collect();
        let keys = (written.iter())
            .flat_map(|(_, keys)| keys.iter().cloned())
            .collect();
        Self { written, keys }
    }
}

/// A `scopes` entry of an allow table, compiled: a pattern, or a function table, which holds the
/// code nested in what it selects as a pattern does.
#[derive(Debug, Clone)]
enum Scope {
    Pattern(Box<FunctionMatcher>),
    Table(Arc<FunctionSelector>),
}

/// The declarations a function table of `scopes` is judged with: none, as its keys
/// (`modules`, `names`, `exclude`) read the qualified name alone ([`Scope::new`]).
static NO_DECLARATIONS: LazyLock<ProjectDecls> = LazyLock::new(ProjectDecls::default);

impl Scope {
    /// The entry compiled. The comments of a file are judged without the declarations of the
    /// project, so a table that selects by them (`subclasses-of`, `decorated-with`, `methods`)
    /// is an error.
    fn new(entry: &FunctionEntry) -> Result<Self, SelectionError> {
        let error = |message: String| SelectionError::InlineScope {
            pattern: entry.text().to_owned(),
            message,
            table: matches!(entry, FunctionEntry::Table(_)),
        };
        match entry {
            FunctionEntry::Pattern(pattern) => FunctionMatcher::place(pattern, SCOPES)
                .map(|m| Self::Pattern(Box::new(m)))
                .map_err(|e| error(e.to_string())),
            FunctionEntry::Table(table) => {
                if selects_by_declarations(table) {
                    return Err(error(format!(
                        "a table in the `scopes` of `lint.inline-suppressions.allow` takes `modules`, `names`, and `exclude`, not `subclasses-of`, `decorated-with`, `methods`, or `<tests>`, as the comments of a file are judged without the declarations of the project: `{}`",
                        entry.text()
                    )));
                }
                let selector =
                    FunctionSelector::new(table, SCOPES).map_err(|e| error(e.to_string()))?;
                Ok(Self::Table(Arc::new(selector.covering_nested())))
            }
        }
    }

    /// Whether the scope holds the comments of the function `key`: it names `key` or what it is
    /// nested in.
    fn holds_comments_of(&self, key: &FuncKey) -> bool {
        match self {
            Self::Pattern(m) => m.encloses(key),
            Self::Table(selector) => selector.selects(&NO_DECLARATIONS, key),
        }
    }
}

/// Whether the `scopes` entry `entry` of an allow table holds the comments of some of `code`, as
/// the policy reads it: what it names, or code nested in that. An entry that does not compile
/// holds none: the policy's own error names it.
pub(crate) fn scope_holds_any(entry: &FunctionEntry, code: &[&FuncKey]) -> bool {
    Scope::new(entry).is_ok_and(|scope| code.iter().any(|key| scope.holds_comments_of(key)))
}

/// Whether `table`, or a table of its `exclude` at any depth, selects by the declarations of
/// the project: `subclasses-of`, `decorated-with`, `methods`, or `<tests>` (the modules the
/// project's files and pytest settings make test modules).
fn selects_by_declarations(table: &FunctionTable) -> bool {
    table.tests
        || !table.subclasses_of.is_empty()
        || !table.decorated_with.is_empty()
        || table.methods.is_some()
        || (table.exclude.iter()).any(|e| match e {
            FunctionEntry::Pattern(_) => false,
            FunctionEntry::Table(t) => selects_by_declarations(t),
        })
}

impl InlinePolicy {
    /// The policy of `lint`. A `scopes` entry that does not compile is an error.
    pub fn compile(lint: &LintConfig) -> Result<Self, SelectionError> {
        let Some(table) = lint.inline_suppression_table() else {
            return Ok(Self::default());
        };
        let mut allow = Vec::with_capacity(table.allow.len());
        for entry in &table.allow {
            let scopes = (entry.scopes.iter().flatten())
                .map(Scope::new)
                .collect::<Result<Vec<_>, _>>()?;
            let tools = ToolSet::of(&entry.tools);
            let codes = entry.codes.as_ref().map(|codes| {
                (tools.iter())
                    .map(|tool| (tool, ListedCodes::of(tool, codes)))
                    .collect()
            });
            allow.push(Allowance {
                tools,
                scopes: entry.scopes.is_some().then_some(scopes),
                codes,
            });
        }
        Ok(Self {
            denied: table.denied(),
            message: table.message,
            allow,
        })
    }

    /// Whether some comment is reported: `deny` covers a tool.
    pub fn denies_any(&self) -> bool {
        !self.denied.is_empty()
    }

    /// Whether a bare `# noqa` is reported only where it hides a report the run shows: the policy
    /// denies the comments heki obeys, and leaves the linters' part of it alone.
    fn bare_noqa_follows_the_hidden(&self) -> bool {
        self.denied.contains(SuppressionTool::Heki) && !self.denied.contains(SuppressionTool::Noqa)
    }

    /// Whether the baseline entry `key` is of a bare `# noqa` reported only for what it hides.
    pub(crate) fn follows_the_hidden(&self, key: &BaselineKey) -> bool {
        self.bare_noqa_follows_the_hidden()
            && key.rule_code == INLINE_SUPPRESSION
            && key.target == "# noqa"
    }

    /// The `inline-suppression` reports on the comments of `file` (whose suppressions as heki
    /// reads them are `ign`, with what each `suppressed`, and whose lines are `lines`): one per
    /// directive that makes a claim the policy denies where it is, at its `#`, in the scope it is
    /// judged in.
    pub(crate) fn reports(
        &self,
        file: &ParsedFile,
        ign: &InlineIgnores,
        suppressed: &[Suppressed],
        lines: &LineIndex,
    ) -> Vec<(SuppressionReport, Span, String)> {
        let directives = self.directives(file, ign, suppressed);
        if directives.is_empty() {
            return Vec::new();
        }
        let judged: Vec<u32> = directives.iter().map(|d| d.judged_line).collect();
        let scopes = FunctionLines::of(&file.ir, lines).innermost_each(&judged);
        let defs = Definitions::new(self, file, lines);
        let mut out = Vec::new();
        for (d, scope) in directives.iter().zip(scopes) {
            let qualname = if d.reach == Reach::File {
                MODULE
            } else {
                scope
            };
            let key = FuncKey {
                module: file.module_name.clone(),
                qualname: qualname.to_owned(),
            };
            // A range in a module body reaches the definitions below it, up to the comment or
            // the end of the block that ends it: a scope holds them too.
            let range = (d.reach == Reach::Range && qualname == MODULE).then_some((d.line, d.end));
            let at = At {
                key: &key,
                range,
                defs: &defs,
            };
            let denied: Vec<&Claim<'_>> = (d.claims.iter())
                .filter(|c| self.denied.contains(c.tool) && !self.allows(c, &at))
                .collect();
            if denied.is_empty() {
                continue;
            }
            let report = self.report(d, &denied, &at);
            out.push((report, d.span, qualname.to_owned()));
        }
        out
    }

    /// The directives of `file` that make a claim for a tool the policy denies, with their
    /// claims: heki's reading of `# heki: ignore` and `# noqa`, and, when the policy denies
    /// another tool, the other tools' comments. A bare `# noqa` is mostly written for a linter:
    /// where the policy leaves the linters' part of it alone, it is heki's only when it hides a
    /// report the run would show.
    fn directives<'a>(
        &self,
        file: &ParsedFile,
        ign: &'a InlineIgnores,
        suppressed: &[Suppressed],
    ) -> Vec<Judged<'a>> {
        let only_hiding = self.bare_noqa_follows_the_hidden();
        let mut out: Vec<Judged<'a>> = (ign.suppressions().iter().zip(suppressed))
            .filter(|(s, by)| !only_hiding || !s.is_bare_noqa() || by.hides_shown)
            .map(|(s, _)| heki_read(s))
            .collect();
        if self.denied.iter().any(|t| t != SuppressionTool::Heki) {
            let tools =
                heki_diagnostics::tool_directives(&file.source, &file.comments, &file.blocks);
            out.extend(tools.into_iter().map(|d| Judged {
                span: d.span,
                line: d.line,
                judged_line: d.judged_line,
                end: d.end_line,
                reach: d.reach,
                spelling: Spelling::Tool(d.form),
                claims: vec![Claim {
                    tool: d.tool(),
                    codes: d.codes.into_iter().map(Cow::Owned).collect(),
                }],
                target: d.target,
            }));
        }
        out.retain(|d| d.claims.iter().any(|c| self.denied.contains(c.tool)));
        out
    }

    /// The allow tables whose tools cover `tool` and whose scopes hold the place `at`.
    fn holding<'s>(
        &'s self,
        tool: SuppressionTool,
        at: &'s At<'_>,
    ) -> impl Iterator<Item = &'s Allowance> {
        (self.allow.iter().enumerate())
            .filter(move |(i, a)| a.tools.contains(tool) && a.holds(*i, at))
            .map(|(_, a)| a)
    }

    /// Whether the allow tables allow `claim` at `at`: a bare claim by a table without `codes`,
    /// one that names codes when the tables together allow each key of them ([`code_keys`]), so
    /// that `C0114`, `C0115`, and `C0116` allow pylint's `missing-docstring`, which is all three.
    fn allows(&self, claim: &Claim<'_>, at: &At<'_>) -> bool {
        if claim.codes.is_empty() {
            return self.holding(claim.tool, at).any(|a| a.codes.is_none());
        }
        (claim.codes.iter())
            .flat_map(|code| code_keys(claim.tool, code))
            .all(|key| {
                self.holding(claim.tool, at)
                    .any(|a| a.allows_key(claim.tool, &key))
            })
    }

    /// The report on `d`, whose claims `denied` the policy denies at `at`.
    fn report(&self, d: &Judged<'_>, denied: &[&Claim<'_>], at: &At<'_>) -> SuppressionReport {
        let mut groups: Vec<ToolGroup> = denied.iter().map(|c| c.tool.group()).collect();
        groups.sort_unstable();
        groups.dedup();
        let mut help = self
            .message
            .clone()
            .unwrap_or_else(|| default_help(&groups).to_owned());
        if let [claim] = denied
            && let Some(only) = self.only_allowed(claim, d.spelling, at)
        {
            help = match &self.message {
                Some(message) => format!("{message} ({only})"),
                None => only,
            };
        }
        SuppressionReport {
            code: INLINE_SUPPRESSION,
            setting: suppression_settings::INLINE,
            message: message(&d.target, &groups, d.reach),
            target: d.target.clone(),
            help,
            fix: None,
        }
    }

    /// What the help says when the tables allow `claim`'s tool at `at` with other codes only:
    /// the codes they allow, written as the tool reads them, and the comment that names them.
    /// None for a comment that names no code (`# pragma: no cover`), which no code allows.
    fn only_allowed(&self, claim: &Claim<'_>, spelling: Spelling, at: &At<'_>) -> Option<String> {
        let mut codes: Vec<Cow<'_, str>> = Vec::new();
        let mut seen = HashSet::new();
        // `*` makes a comment bare, which no list allows: it is no code to offer.
        for (code, keys) in self
            .holding(claim.tool, at)
            .filter_map(|a| a.codes.as_ref()?.get(&claim.tool))
            .flat_map(|listed| &listed.written)
            .filter(|(code, _)| code != "*")
        {
            if seen.insert(keys) {
                codes.push(written(claim.tool, code));
            }
        }
        if codes.is_empty() {
            return None;
        }
        let codes: Vec<&str> = codes.iter().map(AsRef::as_ref).collect();
        let example = spelling.with(&codes)?;
        let listed: Vec<String> = codes.iter().map(|c| format!("`{c}`")).collect();
        let are = if codes.len() == 1 { "is" } else { "are" };
        Some(format!(
            "here only {} {are} allowed: `{example}`",
            listed.join(", ")
        ))
    }
}

impl Allowance {
    /// Whether the scopes of this table, the `i`th, hold the place `at` (no `scopes`:
    /// everywhere): its scope, and for a range, every definition it reaches.
    fn holds(&self, i: usize, at: &At<'_>) -> bool {
        let Some(scopes) = &self.scopes else {
            return true;
        };
        scopes.iter().any(|m| m.holds_comments_of(at.key))
            && (at.range).is_none_or(|(from, to)| at.defs.all_held(i, from, to))
    }

    /// Whether this table, which covers `tool`, allows what a code of it with the key `key`
    /// stands for.
    fn allows_key(&self, tool: SuppressionTool, key: &str) -> bool {
        (self.codes.as_ref()).is_none_or(|codes| {
            codes
                .get(&tool)
                .is_some_and(|listed| listed.keys.contains(key))
        })
    }
}

/// The keys of what `code` of `tool` stands for: a heki rule by its code or its name, without
/// case, and another tool's code as [`tool_code_keys`] keys it.
fn code_keys(tool: SuppressionTool, code: &str) -> Vec<Cow<'static, str>> {
    match tool {
        SuppressionTool::Heki => vec![Cow::Owned(
            find_rule(code)
                .map_or(code, |r| r.code)
                .to_ascii_lowercase(),
        )],
        _ => tool_code_keys(tool, code),
    }
}

/// `code` as its tool reads it in a comment, for a comment the help offers: Ruff's codes and
/// bandit's test ids in upper case, bandit's test names and the type checkers' error codes in
/// lower case (mypy's with `-` for `_`), and the others as the allow table writes them. bandit
/// matches a test name with its case, and its tests are named in lower case: a name it does not
/// match leaves the comment bare.
fn written(tool: SuppressionTool, code: &str) -> Cow<'_, str> {
    let bandit_id = || {
        let digits = code.get(1..).unwrap_or_default();
        code.starts_with(['b', 'B'])
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
    };
    match tool {
        SuppressionTool::Noqa | SuppressionTool::Ruff => Cow::Owned(code.to_ascii_uppercase()),
        SuppressionTool::Bandit if bandit_id() => Cow::Owned(code.to_ascii_uppercase()),
        SuppressionTool::Mypy => Cow::Owned(code.replace('_', "-").to_ascii_lowercase()),
        SuppressionTool::Bandit
        | SuppressionTool::TypeIgnore
        | SuppressionTool::Ty
        | SuppressionTool::Pyrefly => Cow::Owned(code.to_ascii_lowercase()),
        _ => Cow::Borrowed(code),
    }
}

/// Where a directive is judged: its scope, and for a range in a module body the line it starts
/// at and the line it ends before ([`heki_diagnostics::Directive::end_line`], none: the end of
/// the file).
struct At<'a> {
    key: &'a FuncKey,
    range: Option<(u32, Option<u32>)>,
    defs: &'a Definitions<'a>,
}

/// The definitions of a file a range in its module body may reach, read on the first range an
/// allow table with `scopes` judges, and for each such table, how many of the first of them its
/// scopes hold. A range is then judged by two lookups, whatever the number of definitions.
struct Definitions<'a> {
    policy: &'a InlinePolicy,
    file: &'a ParsedFile,
    lines: &'a LineIndex,
    /// The first line and the key of each function and class, in the order of their lines.
    keys: OnceCell<Vec<(u32, FuncKey)>>,
    /// For each allow table, by its index: how many of the first `n` of `keys` its scopes hold.
    held: Vec<OnceCell<Vec<u32>>>,
}

impl<'a> Definitions<'a> {
    fn new(policy: &'a InlinePolicy, file: &'a ParsedFile, lines: &'a LineIndex) -> Self {
        Self {
            policy,
            file,
            lines,
            keys: OnceCell::new(),
            held: policy.allow.iter().map(|_| OnceCell::new()).collect(),
        }
    }

    fn keys(&self) -> &[(u32, FuncKey)] {
        self.keys.get_or_init(|| {
            let mut keys: Vec<(u32, FuncKey)> = (self.file.ir.functions.iter())
                .filter(|f| !f.is_module_body)
                .map(|f| {
                    let key = FuncKey {
                        module: self.file.module_name.clone(),
                        qualname: heki_effect::func_qualname(f).to_owned(),
                    };
                    (self.lines.line(f.span.start), key)
                })
                .collect();
            keys.sort_by_key(|(line, _)| *line);
            keys
        })
    }

    /// Whether the scopes of allow table `i` hold every definition that starts below line
    /// `from` and above line `to` (none: the end of the file).
    fn all_held(&self, i: usize, from: u32, to: Option<u32>) -> bool {
        let keys = self.keys();
        let start = keys.partition_point(|(line, _)| *line <= from);
        let end = to.map_or(keys.len(), |to| {
            keys.partition_point(|(line, _)| *line < to)
        });
        if start >= end {
            return true;
        }
        let held = self.held[i].get_or_init(|| {
            let scopes = self.policy.allow[i].scopes.as_deref().unwrap_or_default();
            let mut counts = Vec::with_capacity(keys.len() + 1);
            counts.push(0);
            for (_, key) in keys {
                let last = counts.last().copied().unwrap_or_default();
                counts.push(last + u32::from(scopes.iter().any(|m| m.holds_comments_of(key))));
            }
            counts
        });
        held[end] - held[start] == u32::try_from(end - start).unwrap_or(u32::MAX)
    }
}

/// A directive and the claims it makes, one for each tool it speaks for.
struct Judged<'a> {
    span: Span,
    line: u32,
    judged_line: u32,
    /// For a range, the line it ends before.
    end: Option<u32>,
    reach: Reach,
    spelling: Spelling,
    claims: Vec<Claim<'a>>,
    target: String,
}

/// What a directive claims for one tool: the codes it silences of it (none: every code).
struct Claim<'a> {
    tool: SuppressionTool,
    codes: Vec<Cow<'a, str>>,
}

/// How a directive is written, for the comment the help offers in its place.
#[derive(Debug, Clone, Copy)]
enum Spelling {
    Heki(SuppressionForm),
    Tool(DirectiveForm),
}

impl Spelling {
    /// The directive written this way with `codes`.
    fn with(self, codes: &[&str]) -> Option<String> {
        match self {
            Self::Heki(form) => Some(form.spelled(codes)),
            Self::Tool(form) => form.spelled(codes),
        }
    }
}

/// The claims of a suppression as heki reads it. A `# noqa` speaks for heki and for the linters
/// that read it: heki's claim is a bare one or the codes that name heki rules (`*` is bare for
/// heki), and the linters' the codes left.
fn heki_read(s: &Suppression) -> Judged<'_> {
    let codes = || s.codes.iter().map(|c| Cow::Borrowed(c.as_str()));
    let names_heki_rule = |c: &str| c == "*" || find_rule(c).is_some();
    let claims = match s.form {
        // `*` names every rule: the claim is bare.
        SuppressionForm::Heki => vec![Claim {
            tool: SuppressionTool::Heki,
            codes: if s.codes.iter().any(|c| c == "*") {
                Vec::new()
            } else {
                codes().collect()
            },
        }],
        SuppressionForm::Noqa => {
            let mut claims = Vec::new();
            if s.codes.iter().any(|c| names_heki_rule(c)) || s.codes.is_empty() {
                let bare = s.codes.is_empty() || s.codes.iter().any(|c| c == "*");
                claims.push(Claim {
                    tool: SuppressionTool::Heki,
                    codes: if bare {
                        Vec::new()
                    } else {
                        codes().filter(|c| names_heki_rule(c)).collect()
                    },
                });
            }
            // The linters' codes as Ruff reads them, each of several written together on its own.
            let others: Vec<_> = (s.codes.iter())
                .filter(|c| !names_heki_rule(c))
                .flat_map(|c| heki_diagnostics::ruff_code_parts(c))
                .map(Cow::Borrowed)
                .collect();
            if s.codes.is_empty() || !others.is_empty() {
                claims.push(Claim {
                    tool: SuppressionTool::Noqa,
                    codes: others,
                });
            }
            claims
        }
    };
    Judged {
        span: s.span,
        line: s.line,
        judged_line: s.line,
        end: None,
        reach: Reach::Line,
        spelling: Spelling::Heki(s.form),
        claims,
        target: s.directive(),
    }
}

/// Whether the report `d` is on a suppression comment that heki obeys, so one that can hide a
/// report of a rule: `# heki: ignore`, a bare `# noqa`, or a `# noqa:` list naming a heki rule.
pub fn is_on_heki_comment(d: &Diagnostic) -> bool {
    if d.rule_code != INLINE_SUPPRESSION {
        return is_suppression_report(&d.rule_code);
    }
    let directive = Span {
        start: 0,
        end: u32::try_from(d.target.len()).unwrap_or(0),
    };
    let names_a_rule = |word: &str| find_rule(word).is_some();
    let read = InlineIgnores::from_comments(&d.target, &[directive], names_a_rule);
    let mut claims = (read.suppressions().iter()).flat_map(|s| heki_read(s).claims);
    claims.any(|c| c.tool == SuppressionTool::Heki)
}

/// What the directives of a group silence, in the order a message names them.
const SILENCED: [(ToolGroup, &str); 3] = [
    (ToolGroup::Heki, "heki rules"),
    (ToolGroup::Linters, "linter reports"),
    (ToolGroup::TypeCheckers, "type checker errors"),
];

/// What a denied directive silences, by the groups of its denied claims, and how far it reaches.
fn message(target: &str, groups: &[ToolGroup], reach: Reach) -> String {
    if groups == [ToolGroup::Coverage] {
        return format!("`{target}` excludes code from coverage");
    }
    let nouns: Vec<&str> = (SILENCED.iter())
        .filter(|(g, _)| groups.contains(g))
        .map(|(_, noun)| *noun)
        .collect();
    let place = match reach {
        Reach::File => "in the whole file",
        Reach::Range => "on the lines below it",
        Reach::Line | Reach::NextLine => "inline",
    };
    format!("`{target}` suppresses {} {place}", nouns.join(" and "))
}

/// The help of a report on a directive whose denied claims are of `groups`.
fn default_help(groups: &[ToolGroup]) -> &'static str {
    match groups.first() {
        Some(ToolGroup::Linters) => {
            "fix what the linter reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        }
        Some(ToolGroup::TypeCheckers) => {
            "fix the type error, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        }
        Some(ToolGroup::Coverage) => {
            "test the code, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        }
        Some(ToolGroup::Heki) | None => {
            "fix what heki reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        }
    }
}

/// Whether the configuration `lint` allows a `# heki: ignore[CODE]` comment naming `code`
/// wherever it is written: heki's comments are not denied, or an allow table without `scopes`
/// allows them with that code. The language server offers to write one only then.
pub fn allows_heki_ignore_everywhere(lint: &LintConfig, code: &str) -> bool {
    let Some(table) = lint.inline_suppression_table() else {
        return true;
    };
    !table.denied().contains(SuppressionTool::Heki)
        || table.allow.iter().any(|a| {
            a.scopes.is_none()
                && ToolSet::of(&a.tools).contains(SuppressionTool::Heki)
                && (a.codes.as_ref()).is_none_or(|codes| {
                    let keys = code_keys(SuppressionTool::Heki, code);
                    codes
                        .iter()
                        .any(|c| code_keys(SuppressionTool::Heki, c) == keys)
                })
        })
}
