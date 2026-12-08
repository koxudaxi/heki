//! `lint.inline-suppressions`: the allow tables compiled once from the configuration, and the
//! judgment of each inline suppression comment, heki's and the other tools', in the scope of the
//! code it silences.

use crate::find_rule;
use crate::mut_rules::{FunctionMatcher, Overrides};
use crate::project::{FunctionLines, ParsedFile, SuppressionReport};
use crate::selection::SelectionError;
use heki_ast::{LineIndex, Span};
use heki_diagnostics::{DirectiveForm, InlineIgnores, Reach, Suppression, SuppressionForm};
use heki_effect::FuncKey;
use heki_env::problem::suppression_settings;
use heki_env::{LintConfig, SuppressionTool, ToolGroup, ToolSet};
use std::borrow::Cow;

/// The key an error of a `scopes` entry names.
const SCOPES: &str = "`scopes` of `lint.inline-suppressions.allow`";

/// The qualname of a module body: where a file-level directive is judged.
const MODULE: &str = "<module>";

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
    scopes: Option<Vec<FunctionMatcher>>,
    codes: Option<Vec<String>>,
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
                .map(|pattern| {
                    FunctionMatcher::place(pattern, SCOPES, Overrides::Off, true).map_err(|e| {
                        SelectionError::InlineScope {
                            pattern: pattern.clone(),
                            message: e.to_string(),
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            allow.push(Allowance {
                tools: ToolSet::of(&entry.tools),
                scopes: entry.scopes.is_some().then_some(scopes),
                codes: entry.codes.clone(),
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

    /// The `inline-suppression` reports on the comments of `file` (whose suppressions as heki
    /// reads them are `ign`, and whose lines are `lines`): one per directive that makes a claim
    /// the policy denies where it is, at its `#`, in the scope it is judged in.
    pub(crate) fn reports(
        &self,
        file: &ParsedFile,
        ign: &InlineIgnores,
        lines: &LineIndex,
    ) -> Vec<(SuppressionReport, Span, String)> {
        let functions = std::cell::LazyCell::new(|| FunctionLines::of(&file.ir, lines));
        let mut out = Vec::new();
        for d in self.directives(file, ign) {
            let qualname = match d.reach {
                Reach::File => MODULE,
                _ => functions.innermost(d.judged_line),
            };
            let key = FuncKey {
                module: file.module_name.clone(),
                qualname: qualname.to_owned(),
            };
            // A range in a module body reaches the definitions below it: a scope holds them too.
            let below = if d.reach == Reach::Range && qualname == MODULE {
                defined_below(file, lines, d.line)
            } else {
                Vec::new()
            };
            let denied: Vec<&Claim<'_>> = (d.claims.iter())
                .filter(|c| self.denied.contains(c.tool) && !self.allows(c, &key, &below))
                .collect();
            if denied.is_empty() {
                continue;
            }
            let report = self.report(&d, &denied, &key, &below);
            out.push((report, d.span, qualname.to_owned()));
        }
        out
    }

    /// The directives of `file` and their claims: heki's reading of `# heki: ignore` and
    /// `# noqa`, and, when the policy denies another tool, the other tools' comments.
    fn directives<'a>(&self, file: &ParsedFile, ign: &'a InlineIgnores) -> Vec<Judged<'a>> {
        let mut out: Vec<Judged<'a>> = ign.suppressions().iter().map(heki_read).collect();
        if !self.denied.iter().any(|t| t != SuppressionTool::Heki) {
            return out;
        }
        for d in heki_diagnostics::tool_directives(&file.source, &file.comments) {
            out.push(Judged {
                span: d.span,
                line: d.line,
                judged_line: d.judged_line,
                reach: d.reach,
                spelling: Spelling::Tool(d.form),
                claims: vec![Claim {
                    tool: d.tool(),
                    codes: d.codes.into_iter().map(Cow::Owned).collect(),
                }],
                target: d.target,
            });
        }
        out
    }

    /// The allow tables whose tools cover `tool` and whose scopes hold `key` (and `below`).
    fn holding<'s>(
        &'s self,
        tool: SuppressionTool,
        key: &'s FuncKey,
        below: &'s [FuncKey],
    ) -> impl Iterator<Item = &'s Allowance> {
        (self.allow.iter()).filter(move |a| a.tools.contains(tool) && a.holds(key, below))
    }

    /// Whether the allow tables allow `claim` at `key`: a bare claim by a table without `codes`,
    /// one that names codes when the tables together allow each of them.
    fn allows(&self, claim: &Claim<'_>, key: &FuncKey, below: &[FuncKey]) -> bool {
        if claim.codes.is_empty() {
            return self
                .holding(claim.tool, key, below)
                .any(|a| a.codes.is_none());
        }
        claim.codes.iter().all(|code| {
            self.holding(claim.tool, key, below)
                .any(|a| a.allows_code(claim.tool, code))
        })
    }

    /// The report on `d`, whose claims `denied` the policy denies at `key`.
    fn report(
        &self,
        d: &Judged<'_>,
        denied: &[&Claim<'_>],
        key: &FuncKey,
        below: &[FuncKey],
    ) -> SuppressionReport {
        let mut groups: Vec<ToolGroup> = denied.iter().map(|c| c.tool.group()).collect();
        groups.sort_unstable();
        groups.dedup();
        let mut help = self
            .message
            .clone()
            .unwrap_or_else(|| default_help(&groups).to_owned());
        if let [claim] = denied
            && let Some(only) = self.only_allowed(claim, d.spelling, key, below)
        {
            help = match &self.message {
                Some(message) => format!("{message} ({only})"),
                None => only,
            };
        }
        SuppressionReport {
            code: crate::project::INLINE_SUPPRESSION,
            setting: suppression_settings::INLINE,
            message: message(&d.target, &groups, d.reach == Reach::File),
            target: d.target.clone(),
            help,
            fix: None,
        }
    }

    /// What the help says when the tables allow `claim`'s tool at `key` with other codes only:
    /// the codes they allow, and the comment that names them.
    fn only_allowed(
        &self,
        claim: &Claim<'_>,
        spelling: Spelling,
        key: &FuncKey,
        below: &[FuncKey],
    ) -> Option<String> {
        let mut codes: Vec<&str> = Vec::new();
        for code in self
            .holding(claim.tool, key, below)
            .flat_map(|a| a.codes.iter().flatten())
        {
            if !codes.iter().any(|c| same_code(claim.tool, c, code)) {
                codes.push(code);
            }
        }
        if codes.is_empty() {
            return None;
        }
        let listed: Vec<String> = codes.iter().map(|c| format!("`{c}`")).collect();
        let are = if codes.len() == 1 { "is" } else { "are" };
        let only = format!("here only {} {are} allowed", listed.join(", "));
        Some(match spelling.with(&codes) {
            Some(example) => format!("{only}: `{example}`"),
            None => only,
        })
    }
}

impl Allowance {
    /// Whether the scopes hold `key` and each of `below` (no `scopes`: everywhere).
    fn holds(&self, key: &FuncKey, below: &[FuncKey]) -> bool {
        let Some(scopes) = &self.scopes else {
            return true;
        };
        let held = |k: &FuncKey| scopes.iter().any(|m| m.encloses(k));
        held(key) && below.iter().all(held)
    }

    fn allows_code(&self, tool: SuppressionTool, code: &str) -> bool {
        (self.codes.as_ref()).is_none_or(|codes| codes.iter().any(|c| same_code(tool, c, code)))
    }
}

/// Whether `a` and `b` name the same code of `tool`: without case, a heki rule by its code or
/// its name, and a mypy name with `_` for `-`.
fn same_code(tool: SuppressionTool, a: &str, b: &str) -> bool {
    match tool {
        SuppressionTool::Heki => match (find_rule(a), find_rule(b)) {
            (Some(a), Some(b)) => a.code == b.code,
            _ => a.eq_ignore_ascii_case(b),
        },
        SuppressionTool::Mypy => a
            .replace('_', "-")
            .eq_ignore_ascii_case(&b.replace('_', "-")),
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// The functions and classes of `file` that start below `line`, by their keys.
fn defined_below(file: &ParsedFile, lines: &LineIndex, line: u32) -> Vec<FuncKey> {
    (file.ir.functions.iter())
        .filter(|f| !f.is_module_body && lines.line(f.span.start) > line)
        .map(|f| FuncKey {
            module: file.module_name.clone(),
            qualname: heki_effect::func_qualname(f).to_owned(),
        })
        .collect()
}

/// A directive and the claims it makes, one for each tool it speaks for.
struct Judged<'a> {
    span: Span,
    line: u32,
    judged_line: u32,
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
    HekiIgnore,
    Noqa,
    Tool(DirectiveForm),
}

impl Spelling {
    /// The directive written this way with `codes`.
    fn with(self, codes: &[&str]) -> Option<String> {
        match self {
            Self::HekiIgnore => Some(format!("# heki: ignore[{}]", codes.join(", "))),
            Self::Noqa => DirectiveForm::NoqaWithNote.spelled(codes),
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
    let (spelling, claims) = match s.form {
        SuppressionForm::Heki => (
            Spelling::HekiIgnore,
            vec![Claim {
                tool: SuppressionTool::Heki,
                codes: codes().collect(),
            }],
        ),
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
            let others: Vec<_> = codes().filter(|c| !names_heki_rule(c)).collect();
            if s.codes.is_empty() || !others.is_empty() {
                claims.push(Claim {
                    tool: SuppressionTool::Noqa,
                    codes: others,
                });
            }
            (Spelling::Noqa, claims)
        }
    };
    Judged {
        span: s.span,
        line: s.line,
        judged_line: s.line,
        reach: Reach::Line,
        spelling,
        claims,
        target: s.directive(),
    }
}

/// What the directives of a group silence, in the order a message names them.
const SILENCED: [(ToolGroup, &str); 3] = [
    (ToolGroup::Heki, "heki rules"),
    (ToolGroup::Linters, "linter reports"),
    (ToolGroup::TypeCheckers, "type checker errors"),
];

/// What a denied directive silences, by the groups of its denied claims, inline or (`file`) in
/// the whole file.
fn message(target: &str, groups: &[ToolGroup], file: bool) -> String {
    if groups == [ToolGroup::Coverage] {
        return format!("`{target}` excludes code from coverage");
    }
    let nouns: Vec<&str> = (SILENCED.iter())
        .filter(|(g, _)| groups.contains(g))
        .map(|(_, noun)| *noun)
        .collect();
    let place = if file { "in the whole file" } else { "inline" };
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
            "move the exception to the baseline: remove the comment and run `heki check --update-baseline`"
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
                    codes
                        .iter()
                        .any(|c| same_code(SuppressionTool::Heki, c, code))
                })
        })
}
