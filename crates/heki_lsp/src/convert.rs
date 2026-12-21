//! heki diagnostics → LSP diagnostics and code actions (docs/lsp.md).
//!
//! - `Diagnostic.message` → the LSP message, with ` [heuristic]` after it for a heuristic rule
//!   (`data.certainty` says it for every rule), and the rule's page as `codeDescription`;
//!   `Diagnostic.related` →
//!   `DiagnosticRelatedInformation` (every call-chain hop), then each of
//!   `Diagnostic.contract_locations` (where the configuration defines its contracts), then
//!   `Diagnostic.help` as one more entry at the diagnostic's own range (`help: ...`), as
//!   rust-analyzer shows a `help:` child.
//! - `Diagnostic.fix` of `safe` + `unconditional` rules → preferred `quickfix`; an unsafe fix
//!   (`MUT118`) → `quickfix` that is not preferred; size-dependent `OPT` suggestions →
//!   `refactor.rewrite.heki`; a fix whose result would not parse is withheld.
//! - Every diagnostic → a `quickfix` appending `# heki: ignore[CODE]` to its line, unless no
//!   comment fits there (the line ends inside a string or with a `\` continuation), or the
//!   configuration may deny the comment it writes there (`lint.inline-suppressions`).

use heki_ast::{LineIndex, Span};
use heki_diagnostics::{Diagnostic, fix_python_source};
use heki_env::{LintConfig, Severity};
use heki_rules::inline_policy::allows_heki_ignore_everywhere;
use heki_rules::project::is_suppression_report;
use heki_rules::{FileText, RunTexts, find_rule, fixes_unconditionally};
use std::collections::HashMap;
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeDescription, DiagnosticRelatedInformation, DiagnosticSeverity,
    DocumentChanges, Location, NumberOrString, OneOf, OptionalVersionedTextDocumentIdentifier,
    Position, Range, TextDocumentEdit, TextEdit, Url, WorkspaceEdit,
};

/// Code action kind of size-dependent `OPT` rewrites.
pub const REWRITE_KIND: &str = "refactor.rewrite.heki";

/// The kinds of the code actions the server offers.
pub const OFFERED_KINDS: [CodeActionKind; 2] =
    [CodeActionKind::QUICKFIX, CodeActionKind::new(REWRITE_KIND)];

/// The kinds of code actions a request asks for (`CodeActionContext::only`). Kinds form a
/// hierarchy: `refactor` asks for `refactor.rewrite.heki` too, the empty kind for every kind.
/// A request that names no kinds asks for all of them.
pub struct RequestedKinds<'k>(pub Option<&'k [CodeActionKind]>);

impl RequestedKinds<'_> {
    pub fn contains(&self, kind: &CodeActionKind) -> bool {
        let kind = kind.as_str();
        self.0.is_none_or(|only| {
            only.iter().map(CodeActionKind::as_str).any(|asked| {
                asked.is_empty()
                    || kind
                        .strip_prefix(asked)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
        })
    }

    /// Whether the request asks for any kind the server offers.
    pub fn any_offered(&self) -> bool {
        OFFERED_KINDS.iter().any(|kind| self.contains(kind))
    }
}

/// Byte offset → LSP position (0-based line, UTF-16 character).
pub fn position(text: &str, lines: &LineIndex, offset: u32) -> Position {
    let offset = (offset as usize).min(text.len());
    let offset = (0..=offset)
        .rev()
        .find(|&o| text.is_char_boundary(o))
        .unwrap_or(0);
    let line = lines.line(offset as u32);
    let line_start = lines.line_start(line).unwrap_or(0) as usize;
    Position {
        line: line - 1,
        character: text[line_start..offset].encode_utf16().count() as u32,
    }
}

pub fn range(text: &str, lines: &LineIndex, span: Span) -> Range {
    Range {
        start: position(text, lines, span.start),
        end: position(text, lines, span.end),
    }
}

fn severity(s: Severity) -> DiagnosticSeverity {
    match s {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
    }
}

/// Byte column `column` (1-based) of 1-based `line` → LSP position, in `text` when the file has
/// one; the character is the byte column without it.
fn line_position(text: Option<&str>, line: u32, column: u32) -> Position {
    let before = |l: &str| {
        l.get(..(column as usize).saturating_sub(1))
            .map(str::to_owned)
    };
    let shown = text.and_then(|t| t.lines().nth(line.saturating_sub(1) as usize));
    let character = shown
        .and_then(before)
        .map_or(column.saturating_sub(1), |b| {
            u32::try_from(b.encode_utf16().count()).unwrap_or(u32::MAX)
        });
    Position {
        line: line.saturating_sub(1),
        character,
    }
}

/// Convert one diagnostic of the document `own`. `texts` gives the texts of other files (related
/// call-chain hops, the configuration).
pub fn diagnostic(
    d: &Diagnostic,
    own: &FileText,
    texts: &RunTexts<'_>,
) -> tower_lsp::lsp_types::Diagnostic {
    let own_range = range(&own.text, &own.lines, d.span);
    let help = d.help.as_ref().and_then(|help| {
        Some(DiagnosticRelatedInformation {
            location: Location {
                uri: Url::from_file_path(&d.path).ok()?,
                range: own_range,
            },
            message: format!("help: {}", help.as_str()),
        })
    });
    let related: Vec<DiagnosticRelatedInformation> = d
        .related
        .iter()
        .filter_map(|r| {
            let uri = Url::from_file_path(&r.path).ok()?;
            let other = texts.get(&r.path)?;
            Some(DiagnosticRelatedInformation {
                location: Location {
                    uri,
                    range: range(&other.text, &other.lines, r.span),
                },
                message: r.message.as_str().to_owned(),
            })
        })
        .chain(d.contract_locations.iter().filter_map(|c| {
            let uri = Url::from_file_path(&c.path).ok()?;
            let file = texts.get(&c.path);
            let at = line_position(file.as_ref().map(|f| f.text.as_str()), c.line, c.column);
            Some(DiagnosticRelatedInformation {
                location: Location {
                    uri,
                    range: Range { start: at, end: at },
                },
                message: c.message.clone(),
            })
        }))
        .chain(help)
        .collect();
    let page = find_rule(&d.rule_code).and_then(|r| Url::parse(&r.page_url()).ok());
    tower_lsp::lsp_types::Diagnostic {
        range: own_range,
        severity: Some(severity(d.severity)),
        code: Some(NumberOrString::String(d.rule_code.clone())),
        code_description: page.map(|href| CodeDescription { href }),
        source: Some("heki".into()),
        message: match d.certainty.label() {
            Some(label) => format!("{} [{label}]", d.message.as_str()),
            None => d.message.as_str().to_owned(),
        },
        related_information: (!related.is_empty()).then_some(related),
        data: Some(serde_json::json!({ "certainty": d.certainty })),
        ..Default::default()
    }
}

fn touches(a: &Range, b: &Range) -> bool {
    let le = |x: &Position, y: &Position| (x.line, x.character) <= (y.line, y.character);
    le(&a.start, &b.end) && le(&b.start, &a.end)
}

/// The diagnostics whose range touches `request`; only these are converted for a code action.
pub fn touching<'d>(
    text: &str,
    lines: &LineIndex,
    diags: &'d [Diagnostic],
    request: &Range,
) -> Vec<&'d Diagnostic> {
    diags
        .iter()
        .filter(|d| touches(&range(text, lines, d.span), request))
        .collect()
}

/// Where `# heki: ignore[CODE]` goes to suppress a diagnostic on 1-based `line`: the end of the
/// line, when a comment fits there (`ParsedModule::takes_comment_at`). `None` when it does not:
/// the line ends inside a string or with a `\` continuation, or the text does not parse. A
/// suppression applies to its own line only, so no other place would do.
fn suppression_point(
    text: &str,
    lines: &LineIndex,
    parsed: Option<&heki_ast::ParsedModule>,
    line: u32,
) -> Option<Position> {
    let start = lines.line_start(line)?;
    let line_text = lines.line_text(text, line)?;
    let end = start + u32::try_from(line_text.len()).ok()?;
    parsed?.takes_comment_at(text, end).then(|| Position {
        line: line - 1,
        character: line_text.encode_utf16().count() as u32,
    })
}

/// The document code actions edit: its URI and, for a client applying versioned edits, the
/// version the edits were computed on (the client rejects them for any other).
pub struct EditTarget<'u> {
    pub uri: &'u Url,
    pub version: Option<i32>,
}

impl EditTarget<'_> {
    fn edit(&self, edits: Vec<TextEdit>) -> WorkspaceEdit {
        match self.version {
            Some(version) => WorkspaceEdit {
                document_changes: Some(DocumentChanges::Edits(vec![TextDocumentEdit {
                    text_document: OptionalVersionedTextDocumentIdentifier {
                        uri: self.uri.clone(),
                        version: Some(version),
                    },
                    edits: edits.into_iter().map(OneOf::Left).collect(),
                }])),
                ..Default::default()
            },
            None => WorkspaceEdit {
                changes: Some(HashMap::from([(self.uri.clone(), edits)])),
                ..Default::default()
            },
        }
    }
}

/// Whether the client may apply `fix` to `text` as it is: its edits apply and the result
/// parses, as `heki check --fix` requires of a pass (`fix_python_source`). A fix that would
/// leave the file invalid Python is a heki bug; its action is withheld.
fn applies_cleanly(text: &str, fix: &[heki_diagnostics::TextEdit]) -> bool {
    let pass = fix_python_source("", text, &[fix]);
    pass.refused.is_none() && !pass.applied.is_empty()
}

/// Code actions of the `kinds` the request asks for, for `diags`, the diagnostics of the
/// document touching the requested range (`touching`). `lsp_diag` converts a diagnostic an
/// action is offered for. `lint` is the configuration of the document's project.
pub fn code_actions(
    target: &EditTarget<'_>,
    text: &str,
    lines: &LineIndex,
    diags: &[&Diagnostic],
    lsp_diag: &dyn Fn(&Diagnostic) -> tower_lsp::lsp_types::Diagnostic,
    lint: &LintConfig,
    kinds: &RequestedKinds<'_>,
) -> Vec<CodeAction> {
    let mut out = Vec::new();
    // A report on a suppression comment is not itself suppressed: its setting turns it off.
    // Where `inline-suppressions` may deny it, the comment the action writes could be a report.
    let offered = |d: &Diagnostic| {
        !is_suppression_report(&d.rule_code) && allows_heki_ignore_everywhere(lint, &d.rule_code)
    };
    let suppressions =
        kinds.contains(&CodeActionKind::QUICKFIX) && diags.iter().any(|d| offered(d));
    let parsed = suppressions
        .then(|| heki_ast::parse_module(text).ok())
        .flatten();
    for d in diags {
        let ld = std::cell::OnceCell::new();
        let ld = || ld.get_or_init(|| lsp_diag(d)).clone();
        let on_suppression = is_suppression_report(&d.rule_code);
        let unconditional = fixes_unconditionally(d);
        let unsafe_fix = !unconditional && find_rule(&d.rule_code).is_some_and(|r| r.unsafe_fix);
        let fix_kind = if unconditional || unsafe_fix {
            CodeActionKind::QUICKFIX
        } else {
            CodeActionKind::new(REWRITE_KIND)
        };
        // Checking that a fix applies parses the document: only for a kind that was asked for.
        let fix = (d.fix.as_ref())
            .filter(|_| kinds.contains(&fix_kind))
            .filter(|fix| applies_cleanly(text, fix));
        if let Some(fix) = fix {
            let edits = fix
                .iter()
                .map(|e| TextEdit {
                    range: range(text, lines, e.span),
                    new_text: e.replacement.as_str().to_owned(),
                })
                .collect();
            out.push(CodeAction {
                title: if on_suppression {
                    // `remove the suppression`, `remove `EFF101` from the suppression`.
                    let help = d.help.as_deref().unwrap_or_default();
                    let mut title = help.to_owned();
                    title[..1.min(help.len())].make_ascii_uppercase();
                    title
                } else if unconditional {
                    format!("Apply the safe {} fix", d.rule_code)
                } else if unsafe_fix {
                    format!("Apply the unsafe {} fix", d.rule_code)
                } else {
                    format!(
                        "Apply the proven-safe {} rewrite (size-dependent)",
                        d.rule_code
                    )
                },
                kind: Some(fix_kind),
                diagnostics: Some(vec![ld()]),
                edit: Some(target.edit(edits)),
                is_preferred: Some(unconditional),
                ..Default::default()
            });
        }
        if !suppressions || !offered(d) {
            continue;
        }
        let Some(at) = suppression_point(text, lines, parsed.as_ref(), d.line) else {
            continue;
        };
        out.push(CodeAction {
            title: format!(
                "Suppress {} with `# heki: ignore[{}]`",
                d.rule_code, d.rule_code
            ),
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![ld()]),
            edit: Some(target.edit(vec![TextEdit {
                range: Range { start: at, end: at },
                new_text: format!("  # heki: ignore[{}]", d.rule_code),
            }])),
            ..Default::default()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16_units() {
        let text = "a = 1\nb = \"£😀\" + c\n";
        let c = text.find("c\n").unwrap() as u32;
        assert_eq!(
            position(text, &LineIndex::from_source(text), c),
            Position {
                line: 1,
                character: 12
            }
        );
        // An offset inside a multi-byte character snaps back to its start.
        let e = text.find('£').unwrap() as u32 + 1;
        let lines = LineIndex::from_source(text);
        assert_eq!(position(text, &lines, e).character, 5);
        assert_eq!(position(text, &lines, 10_000).line, 2);
    }

    #[test]
    fn fixes_whose_result_would_not_parse_are_withheld() {
        let text =
            "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n";
        let at = |s: &str| u32::try_from(text.find(s).unwrap()).unwrap();
        let span = Span {
            start: at("x = x"),
            end: at("x = x") + 11,
        };
        let diag = |replacement: &str| Diagnostic {
            path: "a.py".into(),
            line: 4,
            column: 9,
            span,
            qualname: "f".into(),
            rule_code: "OPT101".into(),
            rule_slug: "loop-list-concat".into(),
            target: "x".into(),
            severity: Severity::Error,
            certainty: heki_diagnostics::Certainty::Exact,
            consequence: None,
            message: "m".into(),
            help: None,
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix: Some(vec![heki_diagnostics::TextEdit {
                span,
                replacement: replacement.into(),
            }]),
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
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        };
        let uri = Url::parse("file:///a.py").unwrap();
        let target = EditTarget {
            uri: &uri,
            version: None,
        };
        let actions = |d: &Diagnostic| {
            let own = FileText {
                text: text.to_owned(),
                lines: LineIndex::from_source(text),
            };
            let run = RunTexts::new(&|_: &std::path::Path| None);
            let titles: Vec<String> = code_actions(
                &target,
                text,
                &own.lines,
                &[d],
                &|d| diagnostic(d, &own, &run),
                &LintConfig::default(),
                &RequestedKinds(None),
            )
            .into_iter()
            .map(|a| a.title)
            .collect();
            titles
        };
        assert_eq!(
            actions(&diag("x.append(i)")),
            [
                "Apply the safe OPT101 fix",
                "Suppress OPT101 with `# heki: ignore[OPT101]`"
            ]
        );
        // Only the suppression is left for a fix that would break the file.
        assert_eq!(
            actions(&diag("x.append(i")),
            ["Suppress OPT101 with `# heki: ignore[OPT101]`"]
        );
    }

    #[test]
    fn requested_kinds_follow_the_kind_hierarchy() {
        let rewrite = CodeActionKind::new(REWRITE_KIND);
        let asks = |only: &[&'static str], kind: &CodeActionKind| {
            let only: Vec<_> = only.iter().map(|k| CodeActionKind::new(k)).collect();
            RequestedKinds(Some(&only)).contains(kind)
        };
        assert!(RequestedKinds(None).contains(&rewrite));
        assert!(asks(&["refactor"], &rewrite));
        assert!(asks(&["refactor.rewrite"], &rewrite));
        assert!(asks(&[REWRITE_KIND], &rewrite));
        assert!(asks(&[""], &rewrite));
        assert!(asks(&["source", "quickfix"], &CodeActionKind::QUICKFIX));
        assert!(!asks(&["refactor.rew"], &rewrite));
        assert!(!asks(&["refactor.rewrite.heki.inner"], &rewrite));
        assert!(!asks(&["quickfix"], &rewrite));
        assert!(!asks(&[], &CodeActionKind::QUICKFIX));
        assert!(!RequestedKinds(Some(&[CodeActionKind::SOURCE])).any_offered());
        assert!(RequestedKinds(Some(&[CodeActionKind::REFACTOR])).any_offered());
    }

    #[test]
    fn positions_count_cr_and_crlf_line_breaks() {
        let text = "a\rb\r\nc";
        let lines = LineIndex::from_source(text);
        let at = |c: char| position(text, &lines, text.find(c).unwrap() as u32);
        assert_eq!(
            [at('a'), at('b'), at('c')].map(|p| (p.line, p.character)),
            [(0, 0), (1, 0), (2, 0)]
        );
    }
}
