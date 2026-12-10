//! The inline suppression comments of other tools (linters, type checkers, coverage), read from
//! the comment tokens of a file as each tool's documented grammar reads them. A form any of the
//! tools reading a spelling takes is a directive. heki's own reading of `# heki: ignore` and
//! `# noqa` is [`super::InlineIgnores`].

use super::NoqaTail;
use super::tool_codes::{is_bandit_test, is_pylint_line_message, tool_code_keys};
use heki_ast::{LineIndex, ModuleBlock, Span};
use heki_env::SuppressionTool;
use std::borrow::Cow;
use std::collections::HashMap;

/// How far a directive reaches from its comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Its own line.
    Line,
    /// The next line that holds code.
    NextLine,
    /// The lines below it to the end of its block, the definitions among them included.
    Range,
    /// The whole file.
    File,
}

/// The spelling of a directive, which decides its tool, its reach, and how the same directive
/// is written with other codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectiveForm {
    RuffNoqa,
    RuffIgnore,
    RuffDisable,
    RuffFileIgnore,
    Flake8Noqa,
    PylintDisable,
    PylintDisableNext,
    PylintDisableMsg,
    PylintSkipFile,
    PylintDisableAll,
    Nosec,
    TypeIgnore,
    MypyIgnoreErrors,
    MypyDisableErrorCode,
    /// A `# mypy:` flag that relaxes checking (`allow-untyped-defs`), its name the code.
    MypyFlag,
    PyrightIgnore,
    PyrightBasic,
    PyrightStandard,
    /// A `# pyright:` rule set below `error` (`reportPrivateUsage=false`), its name the code.
    PyrightRule,
    TyIgnore,
    PyreflyIgnore,
    PyreflyIgnoreErrors,
    PragmaNoCover,
    PragmaNoBranch,
}

impl DirectiveForm {
    pub const fn tool(self) -> SuppressionTool {
        match self {
            Self::RuffNoqa | Self::RuffIgnore | Self::RuffDisable | Self::RuffFileIgnore => {
                SuppressionTool::Ruff
            }
            Self::Flake8Noqa => SuppressionTool::Flake8,
            Self::PylintDisable
            | Self::PylintDisableNext
            | Self::PylintDisableMsg
            | Self::PylintSkipFile
            | Self::PylintDisableAll => SuppressionTool::Pylint,
            Self::Nosec => SuppressionTool::Bandit,
            Self::TypeIgnore => SuppressionTool::TypeIgnore,
            Self::MypyIgnoreErrors | Self::MypyDisableErrorCode | Self::MypyFlag => {
                SuppressionTool::Mypy
            }
            Self::PyrightIgnore
            | Self::PyrightBasic
            | Self::PyrightStandard
            | Self::PyrightRule => SuppressionTool::Pyright,
            Self::TyIgnore => SuppressionTool::Ty,
            Self::PyreflyIgnore | Self::PyreflyIgnoreErrors => SuppressionTool::Pyrefly,
            Self::PragmaNoCover | Self::PragmaNoBranch => SuppressionTool::Coverage,
        }
    }

    /// The directive of this kind naming `codes` (none: the bare form), as a report shows it;
    /// `None` for a kind that names no code.
    pub fn spelled(self, codes: &[&str]) -> Option<String> {
        let list = codes.join(", ");
        let bare = codes.is_empty();
        let text = match self {
            Self::RuffNoqa if bare => "# ruff: noqa".to_owned(),
            Self::RuffNoqa => format!("# ruff: noqa: {list}"),
            Self::RuffIgnore => format!("# ruff: ignore[{list}]"),
            Self::RuffDisable => format!("# ruff: disable[{list}]"),
            Self::RuffFileIgnore => format!("# ruff: file-ignore[{list}]"),
            Self::Flake8Noqa | Self::PragmaNoCover | Self::PragmaNoBranch => return None,
            Self::PylintSkipFile if bare => "# pylint: skip-file".to_owned(),
            Self::PylintDisableAll if bare => "# pylint: disable-all".to_owned(),
            Self::PylintDisable if bare => "# pylint: disable=all".to_owned(),
            Self::PylintDisable | Self::PylintSkipFile | Self::PylintDisableAll => {
                format!("# pylint: disable={list}")
            }
            Self::PylintDisableNext if bare => "# pylint: disable-next=all".to_owned(),
            Self::PylintDisableNext => format!("# pylint: disable-next={list}"),
            Self::PylintDisableMsg if bare => "# pylint: disable-msg=all".to_owned(),
            Self::PylintDisableMsg => format!("# pylint: disable-msg={list}"),
            Self::Nosec if bare => "# nosec".to_owned(),
            Self::Nosec => format!("# nosec {list}"),
            Self::TypeIgnore if bare => "# type: ignore".to_owned(),
            Self::TypeIgnore => format!("# type: ignore[{list}]"),
            Self::MypyIgnoreErrors | Self::MypyDisableErrorCode | Self::MypyFlag if bare => {
                "# mypy: ignore-errors".to_owned()
            }
            Self::MypyIgnoreErrors | Self::MypyDisableErrorCode | Self::MypyFlag => {
                mypy_comment(codes)
            }
            Self::PyrightIgnore if bare => "# pyright: ignore".to_owned(),
            Self::PyrightIgnore => format!("# pyright: ignore[{list}]"),
            Self::PyrightBasic if bare => "# pyright: basic".to_owned(),
            Self::PyrightStandard if bare => "# pyright: standard".to_owned(),
            Self::PyrightBasic | Self::PyrightStandard | Self::PyrightRule => {
                let settings: Vec<String> = codes.iter().map(|c| format!("{c}=false")).collect();
                format!("# pyright: {}", settings.join(", "))
            }
            Self::TyIgnore if bare => "# ty: ignore".to_owned(),
            Self::TyIgnore => format!("# ty: ignore[{list}]"),
            Self::PyreflyIgnore if bare => "# pyrefly: ignore".to_owned(),
            Self::PyreflyIgnore => format!("# pyrefly: ignore[{list}]"),
            Self::PyreflyIgnoreErrors if bare => "# pyrefly: ignore-errors".to_owned(),
            Self::PyreflyIgnoreErrors => format!("# pyrefly: ignore-errors[{list}]"),
        };
        Some(text)
    }

    /// How far the directive reaches, written at `place`, naming no code when `bare`.
    fn reach(self, place: Place, bare: bool) -> Reach {
        let own_line = place.own_line;
        match self {
            // pylint skips the whole file for `disable=all`, wherever it is written.
            Self::PylintDisable if bare => Reach::File,
            Self::RuffNoqa
            | Self::RuffFileIgnore
            | Self::Flake8Noqa
            | Self::PylintSkipFile
            | Self::PylintDisableAll
            | Self::MypyIgnoreErrors
            | Self::MypyDisableErrorCode
            | Self::MypyFlag
            | Self::PyrightBasic
            | Self::PyrightStandard
            | Self::PyrightRule
            | Self::PyreflyIgnoreErrors => Reach::File,
            // On a line of its own before the first statement, a type checker's ignore
            // comment silences the whole file.
            Self::TypeIgnore | Self::TyIgnore if own_line && place.before_code => Reach::File,
            Self::RuffDisable => Reach::Range,
            Self::PylintDisableNext => Reach::NextLine,
            Self::RuffIgnore | Self::PyreflyIgnore if own_line => Reach::NextLine,
            Self::PylintDisable | Self::PylintDisableMsg if own_line => Reach::Range,
            _ => Reach::Line,
        }
    }
}

/// One directive of another tool: the codes it names, as its tool reads them (none: the bare
/// form, which silences every code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    pub form: DirectiveForm,
    pub reach: Reach,
    pub codes: Vec<String>,
    /// From its `#` to the end of its text.
    pub span: Span,
    /// The 1-based line of its comment.
    pub line: u32,
    /// The line whose code it silences: for [`Reach::NextLine`], the line below it for pylint,
    /// which reads the line after the comment whatever it holds, and the next line that holds
    /// code for the other tools. Its own line for the other reaches.
    pub judged_line: u32,
    /// For a [`Reach::Range`], the line it ends before (`None`: the end of the file, its own line:
    /// it takes no line). A Ruff range ends at the `enable` with the same codes and indentation.
    /// A pylint range ends where its last message ends: at the `enable` at its indentation that
    /// turns the message back on, or earlier where the innermost block of the module body holding
    /// the comment ends it ([`heki_ast::ParsedModule::module_blocks`]). A message about lines
    /// ends with the innermost node of Python's `ast` (a statement, an expression, an `except`
    /// clause, a `case`), so `line-too-long` in an `if` branch reaches the `else`. A message about
    /// nodes ends where pylint ends the part of the node holding the comment (an `if` branch, the
    /// `else` of a loop). A comment below the last statement of a block is not in it.
    pub end_line: Option<u32>,
    /// The directive in a normal spelling, the same whatever the blanks and case it is written
    /// with.
    pub target: String,
}

impl Directive {
    pub fn tool(&self) -> SuppressionTool {
        self.form.tool()
    }
}

/// Where a part of a comment is: what the placement rules of the file-level forms read.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// The comment is the first text on its line.
    own_line: bool,
    /// The comment starts the line, in its first column.
    first_column: bool,
    /// The part is the first of its comment (no `#` before it in the comment).
    starts_comment: bool,
    /// No line above the comment holds code (a docstring is code).
    before_code: bool,
}

/// A directive as read from the text of one part of a comment.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    form: DirectiveForm,
    codes: Vec<String>,
    /// The normal spelling when it is not [`DirectiveForm::spelled`] of the codes.
    target: Option<String>,
}

impl Found {
    fn new(form: DirectiveForm, codes: Vec<String>) -> Self {
        Self {
            form,
            codes,
            target: None,
        }
    }
}

/// The directives of the tools other than heki in the comments of `source`, at the comment
/// token spans `comments` (`heki_ast::ParsedModule::comment_spans`): text in a string or a
/// docstring is never read. A comment is split at each `#`, and each part is read alone, as
/// [`super::InlineIgnores::from_comments`] reads heki's. `blocks` are the blocks of the module
/// body (`heki_ast::ParsedModule::module_blocks`), where pylint's ranges end.
pub fn tool_directives(source: &str, comments: &[Span], blocks: &[ModuleBlock]) -> Vec<Directive> {
    let index = LineIndex::from_source(source);
    let code = CodeLines::of(source, &index, comments);
    let mut out = Vec::new();
    // The ranges opened and the comments that end ranges, in the order of the file.
    let mut events = Vec::new();
    let texts =
        (comments.iter()).filter_map(|&c| Some((c, source.get(c.start as usize..c.end as usize)?)));
    for (comment, text) in texts {
        let line = index.line(comment.start);
        let line_start = index.line_start(line).unwrap_or(0);
        let before = source
            .get(line_start as usize..comment.start as usize)
            .unwrap_or_default();
        let place = Place {
            own_line: before.trim().is_empty(),
            first_column: before.is_empty(),
            starts_comment: true,
            before_code: line < code.first,
        };
        let hashes: Vec<usize> = text.match_indices('#').map(|(i, _)| i).collect();
        for (n, &hash) in hashes.iter().enumerate() {
            let part = &text[hash + 1..hashes.get(n + 1).copied().unwrap_or(text.len())];
            let place = Place {
                starts_comment: n == 0,
                ..place
            };
            let start = comment.start + u32::try_from(hash).unwrap_or(0);
            let span = Span {
                start,
                end: start + 1 + u32::try_from(part.trim_end().len()).unwrap_or(0),
            };
            let mut ends = Vec::new();
            let found = read_part(part, place, &mut ends);
            // The comments that end ranges are kept among the directives in the order of the
            // pragma, as pylint applies its actions in order.
            let mut ends = ends.into_iter().peekable();
            for (n, found) in found.into_iter().enumerate() {
                drain_ends(
                    &mut ends,
                    n,
                    place.own_line.then_some((line, before)),
                    &mut events,
                );
                let reach = found.form.reach(place, found.codes.is_empty());
                let codes: Vec<&str> = found.codes.iter().map(String::as_str).collect();
                let target = found
                    .target
                    .or_else(|| found.form.spelled(&codes))
                    .unwrap_or_else(|| pragma_text(found.form));
                let judged_line = match reach {
                    Reach::NextLine if found.form == DirectiveForm::PylintDisableNext => {
                        index.line_start(line + 1).map_or(line, |_| line + 1)
                    }
                    Reach::NextLine => code.next_after(line),
                    _ => line,
                };
                if reach == Reach::Range {
                    events.push(RangeEvent::Open(out.len(), before));
                }
                out.push(Directive {
                    form: found.form,
                    reach,
                    span,
                    line,
                    judged_line,
                    end_line: None,
                    target,
                    codes: found.codes,
                });
            }
            drain_ends(
                &mut ends,
                usize::MAX,
                place.own_line.then_some((line, before)),
                &mut events,
            );
        }
    }
    let back_on = close_ranges(&mut out, events);
    end_pylint_ranges_at_blocks(&mut out, &back_on, &index, blocks);
    out
}

/// End each pylint range of `out` where its last message ends ([`Directive::end_line`]): its
/// messages of each scope at the line they are back on at (`back_on`, from [`close_ranges`]), or
/// when it comes first, after the line the innermost of `blocks` holding the comment reaches to
/// for the messages about nodes, and after the innermost node among them for the messages about
/// lines. `blocks` are sorted by their start, each nested in another or apart from it. A block
/// holds the lines after the one it starts on, up to the one it ends on. `out` is in the order of
/// the file, so one sweep pairs the ranges with the blocks.
fn end_pylint_ranges_at_blocks(
    out: &mut [Directive],
    back_on: &[[u32; 2]],
    index: &LineIndex,
    blocks: &[ModuleBlock],
) {
    /// The lines of a block: the line it starts on, the line it ends on, whether it is a node,
    /// and the line a range of a message about nodes reaches to from it.
    struct Lines {
        from: u32,
        to: u32,
        node: bool,
        reach: u32,
    }
    let mut blocks = (blocks.iter())
        .map(|b| Lines {
            from: index.line(b.span.start),
            to: index.line(b.span.end),
            node: b.node,
            reach: index.line(b.reach),
        })
        .peekable();
    // The blocks that may hold the line of the range at hand, each holding the next.
    let mut open: Vec<Lines> = Vec::new();
    let ranges = (out.iter_mut().zip(back_on))
        .filter(|(d, _)| d.reach == Reach::Range && d.tool() == SuppressionTool::Pylint);
    for (d, back_on) in ranges {
        while let Some(block) = blocks.next_if(|b| b.from < d.line) {
            while open.last().is_some_and(|b| b.to <= block.from) {
                open.pop();
            }
            open.push(block);
        }
        while open.last().is_some_and(|b| b.to < d.line) {
            open.pop();
        }
        // The parts of a statement are right below it, two deep in a `try`, so the search
        // looks at three blocks at most.
        let node = (open.iter().rev().find(|b| b.node)).map_or(u32::MAX, |b| b.to + 1);
        let block = open.last().map_or(u32::MAX, |b| b.reach + 1);
        let end = (back_on[LINES].min(node)).max(back_on[NODES].min(block));
        d.end_line = (end != u32::MAX).then_some(end.max(d.line));
    }
}

/// The scopes of pylint's messages, as indexes: the messages about lines
/// ([`is_pylint_line_message`]), and those about nodes.
const LINES: usize = 0;
const NODES: usize = 1;

fn scope_of(key: &str) -> usize {
    if is_pylint_line_message(key) {
        LINES
    } else {
        NODES
    }
}

/// Move the comments of `ends` that come before directive `n` of a pragma to `events`. They end
/// ranges only in a comment on a line of its own (`at`: its line and indentation).
fn drain_ends<'s>(
    ends: &mut std::iter::Peekable<std::vec::IntoIter<(usize, RangeEnd)>>,
    n: usize,
    at: Option<(u32, &'s str)>,
    events: &mut Vec<RangeEvent<'s>>,
) {
    while let Some((_, end)) = ends.next_if(|(pos, _)| *pos <= n) {
        if let Some((line, before)) = at {
            events.push(RangeEvent::End(line, before, end));
        }
    }
}

/// A comment that ends ranges: Ruff's `enable[...]` with its codes, or the messages a pylint
/// `enable=` turns back on.
#[derive(Debug, PartialEq, Eq)]
enum RangeEnd {
    Ruff(Vec<String>),
    Pylint(Vec<String>),
}

/// A range opened (the index of its directive) or a comment that ends ranges (its line), with
/// the blanks the comment is indented by.
enum RangeEvent<'s> {
    Open(usize, &'s str),
    End(u32, &'s str, RangeEnd),
}

/// The end of each Ruff range of `out` ([`Directive::end_line`]), from `events` in the order of
/// the file, and for each pylint range, the line its messages of each scope ([`LINES`],
/// [`NODES`]) are all back on at: `u32::MAX` while one stays off to the end of the file, `0` for
/// a scope it names no message of. Ruff pairs a `disable` with the next `enable` that has the
/// same indentation and the same codes, the inner pair first. pylint turns a message of a range
/// back on with an `enable` at its indentation (or, with `all`, every message), by any name it
/// takes for it ([`tool_code_keys`]). Each opened message is looked at once, so the work grows
/// with the comments.
fn close_ranges(out: &mut [Directive], events: Vec<RangeEvent<'_>>) -> Vec<[u32; 2]> {
    let mut ruff: HashMap<(&str, Vec<String>), Vec<usize>> = HashMap::new();
    let mut by_indent: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_message: HashMap<(&str, Cow<'static, str>), Vec<usize>> = HashMap::new();
    // The messages of each pylint range still turned off, by scope.
    let mut left = vec![[0_usize; 2]; out.len()];
    let mut back_on = vec![[0_u32; 2]; out.len()];
    for event in events {
        match event {
            RangeEvent::Open(i, indent) if out[i].form == DirectiveForm::RuffDisable => {
                ruff.entry((indent, out[i].codes.clone()))
                    .or_default()
                    .push(i);
            }
            RangeEvent::Open(i, indent) => {
                let mut codes: Vec<Cow<'static, str>> = (out[i].codes.iter())
                    .flat_map(|c| tool_code_keys(SuppressionTool::Pylint, c))
                    .collect();
                codes.sort_unstable();
                codes.dedup();
                for code in &codes {
                    left[i][scope_of(code)] += 1;
                }
                // A range naming no message turns every message off, of both scopes.
                for scope in [LINES, NODES] {
                    if codes.is_empty() || left[i][scope] > 0 {
                        back_on[i][scope] = u32::MAX;
                    }
                }
                by_indent.entry(indent).or_default().push(i);
                for code in codes {
                    by_message.entry((indent, code)).or_default().push(i);
                }
            }
            RangeEvent::End(line, indent, RangeEnd::Ruff(codes)) => {
                if let Some(i) = ruff.get_mut(&(indent, codes)).and_then(Vec::pop) {
                    out[i].end_line = Some(line);
                }
            }
            RangeEvent::End(line, indent, RangeEnd::Pylint(messages)) => {
                // Only the first `enable` that turns a scope's last message back on ends it.
                let mut end = |at: &mut u32| {
                    if *at == u32::MAX {
                        *at = line;
                    }
                };
                if messages.iter().any(|m| m.eq_ignore_ascii_case("all")) {
                    for i in by_indent.remove(indent).unwrap_or_default() {
                        back_on[i].iter_mut().for_each(&mut end);
                    }
                    continue;
                }
                let keys =
                    (messages.iter()).flat_map(|m| tool_code_keys(SuppressionTool::Pylint, m));
                for key in keys {
                    let scope = scope_of(&key);
                    for i in by_message.remove(&(indent, key)).unwrap_or_default() {
                        left[i][scope] -= 1;
                        if left[i][scope] == 0 {
                            end(&mut back_on[i][scope]);
                        }
                    }
                }
            }
        }
    }
    back_on
}

/// The normal spelling of a form that names no code.
fn pragma_text(form: DirectiveForm) -> String {
    match form {
        DirectiveForm::PragmaNoBranch => "# pragma: no branch",
        DirectiveForm::Flake8Noqa => "# flake8: noqa",
        _ => "# pragma: no cover",
    }
    .to_owned()
}

/// The lines of a file that hold code: not blank, and not starting with a comment.
struct CodeLines {
    /// The 1-based numbers of the lines that hold code, in order.
    lines: Vec<u32>,
    /// The first of them (past the last line when there is none).
    first: u32,
}

impl CodeLines {
    fn of(source: &str, index: &LineIndex, comments: &[Span]) -> Self {
        let mut lines = Vec::new();
        let mut line = 1;
        while let Some(start) = index.line_start(line) {
            let text = index.line_text(source, line).unwrap_or_default();
            let blank = text.len() - text.trim_start().len();
            let first = start + u32::try_from(blank).unwrap_or(0);
            // The comment spans are in the order of the source.
            let comment = comments.binary_search_by_key(&first, |c| c.start).is_ok();
            if blank < text.len() && !comment {
                lines.push(line);
            }
            line += 1;
        }
        let first = lines.first().copied().unwrap_or(line);
        Self { lines, first }
    }

    /// The first line below `line` that holds code, or `line` itself when none does.
    fn next_after(&self, line: u32) -> u32 {
        let i = self.lines.partition_point(|l| *l <= line);
        self.lines.get(i).copied().unwrap_or(line)
    }
}

/// The directives in `part`, the text after one `#` of a comment up to the next `#`, and in
/// `ends` the comments in it that end ranges.
fn read_part(part: &str, place: Place, ends: &mut Vec<(usize, RangeEnd)>) -> Vec<Found> {
    let mut out = leading(part, place, ends);
    // pylint finds `pylint:` anywhere in the part, in the note after another tool's directive
    // too (`# type: ignore  pylint: disable=...`): both are read.
    let mut later = Vec::new();
    let found = pylint(part, &mut later);
    let n = out.len();
    ends.extend(later.into_iter().map(|(at, end)| (n + at, end)));
    out.extend(found);
    out
}

/// The directives `part` starts with, and in `ends` a Ruff `enable` it is.
fn leading(part: &str, place: Place, ends: &mut Vec<(usize, RangeEnd)>) -> Vec<Found> {
    let text = part.trim_start();
    let one = |found: Option<Found>| found.into_iter().collect();
    if let Some(rest) = tool_colon(text, "ruff") {
        return one(ruff(rest, place, ends));
    }
    if let Some(rest) = text.strip_prefix("mypy:") {
        // mypy reads `# mypy: ` written exactly so at the start of a line.
        let exact = place.first_column && place.starts_comment && part.starts_with(" mypy: ");
        return if exact { mypy(rest) } else { Vec::new() };
    }
    if let Some(rest) = text.strip_prefix("pyright:") {
        return pyright(rest.trim_start(), place);
    }
    if let Some(rest) = text.strip_prefix("pyrefly:") {
        return one(pyrefly(rest.trim_start(), place));
    }
    if let Some(rest) = tool_colon(text, "type") {
        return one(ignore_list(rest).map(|codes| Found::new(DirectiveForm::TypeIgnore, codes)));
    }
    if let Some(rest) = tool_colon(text, "ty") {
        return one(ignore_list(rest).map(|codes| Found::new(DirectiveForm::TyIgnore, codes)));
    }
    one(flake8(text, place)
        .or_else(|| nosec(text))
        .or_else(|| pragma(text)))
}

/// The text after `tool`, blanks, a colon and blanks (`type : ignore`).
fn tool_colon<'a>(text: &'a str, tool: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(tool)?.trim_start().strip_prefix(':')?;
    Some(rest.trim_start())
}

/// The codes of `ignore`, `ignore[...]`, or `ignore` and a note: bare unless a list follows.
/// `None` when `text` is not `ignore` as a word, or its list is not closed.
fn ignore_list(text: &str) -> Option<Vec<String>> {
    let rest = text.strip_prefix("ignore")?;
    match rest.chars().next() {
        None => Some(Vec::new()),
        Some('[') => bracket_list(rest),
        Some(c) if c.is_whitespace() => Some(Vec::new()),
        Some(_) => None,
    }
}

/// The codes of a bracketed list at the start of `text` (`[a, b]`); `None` without its `]`.
fn bracket_list(text: &str) -> Option<Vec<String>> {
    let (inner, _) = text.trim_start().strip_prefix('[')?.split_once(']')?;
    Some(words(inner, |c| c == ','))
}

/// The non-empty words of `text` separated by `sep`, trimmed.
fn words(text: &str, sep: impl Fn(char) -> bool) -> Vec<String> {
    text.split(sep)
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The codes of a `noqa:` list as Ruff reads them ([`super::noqa_list`]), each of several codes
/// written together (`F401F841`) on its own: none when Ruff rejects the list.
fn ruff_codes(list: &str) -> Vec<String> {
    (super::noqa_list(list, |_| false)
        .unwrap_or_default()
        .into_iter())
    .flat_map(super::ruff_code_parts)
    .map(str::to_owned)
    .collect()
}

/// `# ruff: ...` after the colon, and in `ends` an `enable[...]` on a line of its own.
fn ruff(text: &str, place: Place, ends: &mut Vec<(usize, RangeEnd)>) -> Option<Found> {
    if let Some(rest) = text.strip_prefix("enable") {
        let codes = bracket_list(rest).filter(|codes| !codes.is_empty())?;
        ends.push((0, RangeEnd::Ruff(codes)));
        return None;
    }
    if let Some(tail) = super::noqa_tail(text) {
        // A file-level `noqa` counts only on a line of its own.
        if !(place.own_line && place.starts_comment) {
            return None;
        }
        let codes = match tail {
            NoqaTail::Bare => Vec::new(),
            NoqaTail::List(list) => Some(ruff_codes(list)).filter(|codes| !codes.is_empty())?,
        };
        return Some(Found::new(DirectiveForm::RuffNoqa, codes));
    }
    let (form, rest) = [
        ("ignore", DirectiveForm::RuffIgnore),
        ("disable", DirectiveForm::RuffDisable),
        ("file-ignore", DirectiveForm::RuffFileIgnore),
    ]
    .into_iter()
    .find_map(|(word, form)| Some((form, text.strip_prefix(word)?)))?;
    // Ruff reads a range or a file-level comment only on a line of its own.
    if form != DirectiveForm::RuffIgnore && !place.own_line {
        return None;
    }
    let codes = bracket_list(rest).filter(|codes| !codes.is_empty())?;
    Some(Found::new(form, codes))
}

/// `# flake8: noqa` (or `flake8=noqa`, any case) on a line of its own: flake8 skips the file,
/// whatever codes follow.
fn flake8(text: &str, place: Place) -> Option<Found> {
    let rest = text.get(..6).filter(|w| w.eq_ignore_ascii_case("flake8"))?;
    let rest = text[rest.len()..].trim_start();
    let rest = rest.strip_prefix([':', '='])?.trim_start();
    rest.get(..4).filter(|w| w.eq_ignore_ascii_case("noqa"))?;
    (place.own_line && place.starts_comment)
        .then(|| Found::new(DirectiveForm::Flake8Noqa, Vec::new()))
}

/// The directives of a `pylint:` pragma, which may follow other text of the part
/// (`# note pylint: disable=x`): one for each action that turns messages off, and in `ends`
/// the messages each `enable` turns back on.
fn pylint(part: &str, ends: &mut Vec<(usize, RangeEnd)>) -> Vec<Found> {
    let at = part.match_indices("pylint:").map(|(i, _)| i).find(|&i| {
        part[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    });
    let Some(at) = at else {
        return Vec::new();
    };
    let pragma = part[at + "pylint:".len()..]
        .split(';')
        .next()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (keyword, messages) in pylint_actions(pragma) {
        let codes: Vec<String> = messages.iter().map(|m| (*m).to_owned()).collect();
        let form = match keyword {
            "skip-file" => DirectiveForm::PylintSkipFile,
            "disable-all" => DirectiveForm::PylintDisableAll,
            "disable" => DirectiveForm::PylintDisable,
            "disable-next" => DirectiveForm::PylintDisableNext,
            "disable-msg" => DirectiveForm::PylintDisableMsg,
            _ => {
                ends.push((out.len(), RangeEnd::Pylint(codes)));
                continue;
            }
        };
        // `all` turns every message off: the bare form.
        let file = matches!(
            form,
            DirectiveForm::PylintSkipFile | DirectiveForm::PylintDisableAll
        );
        let bare = file || codes.iter().any(|c| c.eq_ignore_ascii_case("all"));
        out.push(Found::new(form, if bare { Vec::new() } else { codes }));
        // pylint stops reading the file at a pragma that skips it.
        if bare && (file || form == DirectiveForm::PylintDisable) {
            break;
        }
    }
    out
}

/// The keywords of a pylint pragma, longer ones first, as pylint's pragma parser tries them.
const PYLINT_KEYWORDS: [&str; 7] = [
    "disable-next",
    "disable-msg",
    "disable-all",
    "enable-msg",
    "skip-file",
    "disable",
    "enable",
];

/// The keywords that take messages after a `=`.
const PYLINT_MESSAGE_KEYWORDS: [&str; 5] = [
    "disable-next",
    "disable-msg",
    "enable-msg",
    "disable",
    "enable",
];

/// A token of a pylint pragma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PylintToken<'a> {
    Keyword(&'a str),
    Message(&'a str),
    Assign,
}

/// The tokens of a pylint pragma as pylint's pragma parser finds them: a keyword as a whole
/// word, a message (two or more letters, digits, `-` or `_`, or one of the letters `CREIWF`
/// with digits), a `=`, and nothing for the other characters.
fn pylint_tokens(pragma: &str) -> Vec<PylintToken<'_>> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let message = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(c) = pragma[i..].chars().next() {
        let rest = &pragma[i..];
        let after_word = pragma[..i].chars().next_back().is_some_and(word);
        let keyword = PYLINT_KEYWORDS
            .into_iter()
            .find(|k| !after_word && rest.starts_with(k) && !rest[k.len()..].starts_with(word));
        let run = rest.find(|c: char| !message(c)).unwrap_or(rest.len());
        let (token, len) = match keyword {
            Some(k) => (Some(PylintToken::Keyword(k)), k.len()),
            None if run >= 2 => (Some(PylintToken::Message(&rest[..run])), run),
            None if c == '=' => (Some(PylintToken::Assign), 1),
            None if run == 1 && "CREIWF".contains(c) => (Some(PylintToken::Message(&rest[..1])), 1),
            None => (None, c.len_utf8()),
        };
        out.extend(token);
        i += len;
    }
    out
}

/// The actions of a pylint pragma (`enable=a disable=b, c`), each keyword with the messages
/// after it, as pylint's pragma parser reads them. It stops at the first token pylint rejects
/// (a `=` out of place, a keyword without its `=` or its messages) and keeps the actions
/// before it, which pylint applies.
fn pylint_actions(pragma: &str) -> Vec<(&str, Vec<&str>)> {
    /// Add `action` to `out`: false when it is a keyword that takes messages and has none.
    fn done<'a>(
        out: &mut Vec<(&'a str, Vec<&'a str>)>,
        action: Option<(&'a str, Vec<&'a str>)>,
    ) -> bool {
        match action {
            Some((k, m)) if m.is_empty() && PYLINT_MESSAGE_KEYWORDS.contains(&k) => false,
            Some(action) => {
                out.push(action);
                true
            }
            None => true,
        }
    }
    let takes_messages = |k: &str| PYLINT_MESSAGE_KEYWORDS.contains(&k);
    let mut out = Vec::new();
    let mut action: Option<(&str, Vec<&str>)> = None;
    let mut assignment_required = false;
    for token in pylint_tokens(pragma) {
        match token {
            PylintToken::Assign if assignment_required => assignment_required = false,
            PylintToken::Assign => return out,
            _ if assignment_required => return out,
            PylintToken::Keyword(k) => {
                if !done(&mut out, action.take()) {
                    return out;
                }
                assignment_required = takes_messages(k);
                action = Some((k, Vec::new()));
            }
            PylintToken::Message(m) => {
                if let Some((_, messages)) = &mut action {
                    messages.push(m);
                }
            }
        }
    }
    done(&mut out, action);
    out
}

/// `# nosec`, with the tests it names. bandit reads the text after `nosec` and a `:` as runs of
/// words joined by single commas (`B101,B602`), each word letters, digits, and `_`, where `B` and
/// digits end one (`B101x` is `B101` and `x`). Of each run it keeps the last word when that names
/// a test, by its id or its name, and drops the other words, a note among them: `# nosec B101
/// this is intentional` names `B101`, and a comment of which it keeps no test is bare. heki claims
/// every test of the runs, the earlier words of a run included, and takes any id for a test, as a
/// plugin or a later release of bandit may have it.
fn nosec(text: &str) -> Option<Found> {
    let rest = text.strip_prefix("nosec")?;
    if rest.starts_with(|c: char| !(c == ':' || c.is_whitespace())) {
        return None;
    }
    let runs = bandit_runs(rest.strip_prefix(':').unwrap_or(rest));
    let kept = (runs.iter()).any(|run| run.last().is_some_and(|word| is_bandit_test(word)));
    let codes = (runs.iter().flatten())
        .filter(|word| kept && is_bandit_test(word))
        .map(|word| (*word).to_owned())
        .collect();
    Some(Found::new(DirectiveForm::Nosec, codes))
}

/// The runs of words of a `# nosec` comment, as bandit's pattern finds them ([`nosec`]).
fn bandit_runs(text: &str) -> Vec<Vec<&str>> {
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut runs = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(in_word) {
        rest = &rest[start..];
        let mut run = Vec::new();
        while rest.starts_with(in_word) {
            let after = &rest[1..];
            let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let len = if rest.starts_with(['B', 'b']) && digits > 0 {
                1 + digits
            } else {
                rest.find(|c: char| !in_word(c)).unwrap_or(rest.len())
            };
            run.push(&rest[..len]);
            rest = &rest[len..];
            rest = rest.strip_prefix(',').unwrap_or(rest);
        }
        runs.push(run);
    }
    runs
}

/// The settings of a `# mypy: ` line that relax checking: one directive each.
fn mypy(text: &str) -> Vec<Found> {
    settings(text)
        .filter_map(|(name, value)| mypy_setting(name, value))
        .collect()
}

/// The `name` or `name=value` settings of a comma-separated list, with commas inside quotes
/// kept in their value (`disable-error-code="a, b"`).
fn settings(text: &str) -> impl Iterator<Item = (&str, Option<&str>)> {
    let mut parts = Vec::new();
    let (mut start, mut quote) = (0, None);
    for (i, c) in text.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (c, Some(q)) if c == q => quote = None,
            (',', None) => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().filter_map(|setting| {
        let (name, value) = match setting.split_once('=') {
            Some((name, value)) => (name, Some(value.trim().trim_matches(['"', '\'']))),
            None => (setting, None),
        };
        let name = name.trim();
        (!name.is_empty()).then_some((name, value))
    })
}

/// The mypy flags that relax checking, with `-` between words.
const MYPY_RELAXING_FLAGS: &[&str] = &[
    "allow-untyped-defs",
    "allow-incomplete-defs",
    "allow-untyped-calls",
    "allow-untyped-decorators",
    "allow-any-generics",
    "allow-subclassing-any",
    "implicit-optional",
    "implicit-reexport",
    "ignore-missing-imports",
    "no-strict-optional",
    "no-check-untyped-defs",
    "no-warn-return-any",
    "no-warn-unused-ignores",
];

/// The `# mypy:` comment that sets `codes`, each as the setting it names: a flag of
/// [`MYPY_RELAXING_FLAGS`] by its name, `follow-imports` to `silent` (mypy's documentation
/// advises against `skip`), and the other codes, error codes, in one `disable-error-code`.
fn mypy_comment(codes: &[&str]) -> String {
    let mut settings = Vec::new();
    let mut errors = Vec::new();
    for code in codes {
        let name = code.replace('_', "-");
        if name == "follow-imports" {
            settings.push("follow-imports=silent".to_owned());
        } else if MYPY_RELAXING_FLAGS.contains(&name.as_str()) {
            settings.push(name);
        } else {
            errors.push(*code);
        }
    }
    if !errors.is_empty() {
        settings.push(format!("disable-error-code=\"{}\"", errors.join(", ")));
    }
    format!("# mypy: {}", settings.join(", "))
}

/// The directive of one inline mypy setting. mypy takes `_` for `-` in a name, and a boolean
/// option inverted by `no-` or set to false.
fn mypy_setting(name: &str, value: Option<&str>) -> Option<Found> {
    let name = name.replace('_', "-");
    match name.as_str() {
        "ignore-errors" if mypy_bool(value) == Some(true) => {
            Some(Found::new(DirectiveForm::MypyIgnoreErrors, Vec::new()))
        }
        "disable-error-code" => {
            let codes = words(value?, |c| c == ',');
            (!codes.is_empty()).then(|| Found::new(DirectiveForm::MypyDisableErrorCode, codes))
        }
        "follow-imports" => {
            let value = value?.to_ascii_lowercase();
            matches!(value.as_str(), "skip" | "silent").then(|| Found {
                form: DirectiveForm::MypyFlag,
                codes: vec![name.clone()],
                target: Some(format!("# mypy: follow-imports={value}")),
            })
        }
        _ => {
            let flag = mypy_flag(&name, mypy_bool(value)?);
            MYPY_RELAXING_FLAGS
                .contains(&flag.as_str())
                .then(|| Found::new(DirectiveForm::MypyFlag, vec![flag]))
        }
    }
}

/// The value of a boolean inline mypy setting, read as mypy reads it with configparser's
/// `getboolean`: true for the name alone and for `1`, `yes`, `true`, and `on`, false for `0`,
/// `no`, `false`, and `off`, in any case. `None` for another value, which mypy refuses.
fn mypy_bool(value: Option<&str>) -> Option<bool> {
    let Some(value) = value else {
        return Some(true);
    };
    match value.to_ascii_lowercase().as_str() {
        "1" | "yes" | "true" | "on" => Some(true),
        "0" | "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

/// The spelling in [`MYPY_RELAXING_FLAGS`] of the setting `name` set to `on`. mypy reads
/// `no-x` as `x` inverted and `allow-x` as `disallow-x` inverted, so each setting has several
/// spellings. Each is turned into the option and its value first, and a value that turns the
/// option's check off is spelled `allow-x` for a `disallow-x` option and `no-x` for the others.
fn mypy_flag(name: &str, on: bool) -> String {
    let (option, on) = if let Some(option) = name.strip_prefix("no-") {
        (option.to_owned(), !on)
    } else if let Some(rest) = name.strip_prefix("allow-") {
        (format!("disallow-{rest}"), !on)
    } else {
        (name.to_owned(), on)
    };
    match (on, option.strip_prefix("disallow-")) {
        (false, Some(rest)) => format!("allow-{rest}"),
        (false, None) => format!("no-{option}"),
        (true, _) => option,
    }
}

/// `# pyright: ...` after the colon: `ignore` on a line, or, in a comment that starts with it,
/// the file's settings that relax checking (one directive each).
fn pyright(text: &str, place: Place) -> Vec<Found> {
    if let Some(codes) = ignore_list(text) {
        return vec![Found::new(DirectiveForm::PyrightIgnore, codes)];
    }
    if !place.starts_comment {
        return Vec::new();
    }
    settings(text)
        .filter_map(|(name, value)| match (name, value) {
            ("basic", None) => Some(Found::new(DirectiveForm::PyrightBasic, Vec::new())),
            ("standard", None) => Some(Found::new(DirectiveForm::PyrightStandard, Vec::new())),
            (rule, Some(value)) if rule.starts_with("report") => {
                let raises = ["true", "error"].contains(&value.to_ascii_lowercase().as_str());
                (!raises).then(|| Found {
                    form: DirectiveForm::PyrightRule,
                    codes: vec![rule.to_owned()],
                    target: Some(format!("# pyright: {rule}={value}")),
                })
            }
            _ => None,
        })
        .collect()
}

/// `# pyrefly: ...` after the colon: `ignore` on a line, `ignore-errors` before any code.
fn pyrefly(text: &str, place: Place) -> Option<Found> {
    if let Some(rest) = text.strip_prefix("ignore-errors") {
        if !(place.own_line && place.before_code) {
            return None;
        }
        let codes = ignore_list(&format!("ignore{rest}"))?;
        return Some(Found::new(DirectiveForm::PyreflyIgnoreErrors, codes));
    }
    ignore_list(text).map(|codes| Found::new(DirectiveForm::PyreflyIgnore, codes))
}

/// `text` after `word` written in lower or in upper case.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let upper = word.to_ascii_uppercase();
    text.strip_prefix(word)
        .or_else(|| text.strip_prefix(upper.as_str()))
}

/// coverage's default exclusion pragmas: `pragma` or `PRAGMA`, an optional `:` or blank, then
/// `no cover` or `no branch`, each word in lower or upper case.
fn pragma(text: &str) -> Option<Found> {
    let rest = after_word(text, "pragma")?;
    let rest = rest
        .strip_prefix(|c: char| c == ':' || c.is_whitespace())
        .unwrap_or(rest)
        .trim_start();
    let rest = after_word(rest, "no")?.trim_start();
    if after_word(rest, "cover").is_some() {
        return Some(Found::new(DirectiveForm::PragmaNoCover, Vec::new()));
    }
    after_word(rest, "branch").map(|_| Found::new(DirectiveForm::PragmaNoBranch, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Reach::{File, Line, NextLine, Range};

    /// The comment spans of `src` as the tokenizer gives them, for sources whose `#` all start
    /// comments.
    fn comments(src: &str) -> Vec<Span> {
        let mut out = Vec::new();
        let mut offset = 0;
        for line in src.split_inclusive('\n') {
            if let Some(hash) = line.find('#') {
                let end = line.trim_end_matches(['\n', '\r']).len();
                out.push(Span {
                    start: u32::try_from(offset + hash).unwrap(),
                    end: u32::try_from(offset + end).unwrap(),
                });
            }
            offset += line.len();
        }
        out
    }

    fn read(src: &str) -> Vec<(u32, String, Reach, u32)> {
        tool_directives(src, &comments(src), &[])
            .into_iter()
            .map(|d| (d.line, d.target, d.reach, d.judged_line))
            .collect()
    }

    /// `(line, target, reach, judged line)` of a directive.
    type Read<'a> = (u32, &'a str, Reach, u32);

    #[test]
    fn each_tool_s_spellings_are_read_with_their_reach() {
        let cases: &[(&str, &[Read])] = &[
            (
                "x = 1  # ruff: ignore[E501]\n",
                &[(1, "# ruff: ignore[E501]", Line, 1)],
            ),
            (
                "x = 1\n# ruff: ignore[E501,F401]\n\n# note\ny = 2\n",
                &[(2, "# ruff: ignore[E501, F401]", NextLine, 5)],
            ),
            ("# ruff: noqa\nx = 1\n", &[(1, "# ruff: noqa", File, 1)]),
            (
                "#ruff:noqa:F401,E501\n",
                &[(1, "# ruff: noqa: F401, E501", File, 1)],
            ),
            ("# ruff: noqa because\n", &[(1, "# ruff: noqa", File, 1)]),
            ("# ruff : NOQA\n", &[(1, "# ruff: noqa", File, 1)]),
            (
                "# ruff: Noqa  : F401 kept\n",
                &[(1, "# ruff: noqa: F401", File, 1)],
            ),
            (
                "# ruff :disable[E501]\n",
                &[(1, "# ruff: disable[E501]", Range, 1)],
            ),
            (
                "# ruff: disable[E501]\n",
                &[(1, "# ruff: disable[E501]", Range, 1)],
            ),
            (
                "# ruff: file-ignore[F401]\n",
                &[(1, "# ruff: file-ignore[F401]", File, 1)],
            ),
            ("# flake8: noqa\n", &[(1, "# flake8: noqa", File, 1)]),
            ("#FLAKE8 = NOQA: E501\n", &[(1, "# flake8: noqa", File, 1)]),
            (
                "import os  # pylint: disable=unused-import, W0611\n",
                &[(1, "# pylint: disable=unused-import, W0611", Line, 1)],
            ),
            (
                "def f():\n    # pylint: disable = W0611 enable=W0612\n    pass\n",
                &[(2, "# pylint: disable=W0611", Range, 2)],
            ),
            (
                "# pylint: disable-next=too-many-locals\ndef f():\n    pass\n",
                &[(1, "# pylint: disable-next=too-many-locals", NextLine, 2)],
            ),
            (
                "x = 1  # pylint: disable-msg=W0611; enable=W0612\n",
                &[(1, "# pylint: disable-msg=W0611", Line, 1)],
            ),
            (
                "def f():\n    x = 1  # pylint: disable=all\n",
                &[(2, "# pylint: disable=all", File, 2)],
            ),
            (
                "x = 1  # pylint: disable=unused-import, all  disable=W0611\n",
                &[(1, "# pylint: disable=all", File, 1)],
            ),
            (
                "# pylint: enable=unused-variable disable=unused-import\n",
                &[(1, "# pylint: disable=unused-import", Range, 1)],
            ),
            (
                "x = 1  # pylint: disable-next=ab disable-msg=bc disable=C (noisy)\n",
                &[
                    (1, "# pylint: disable-next=ab", NextLine, 2),
                    (1, "# pylint: disable-msg=bc", Line, 1),
                    (1, "# pylint: disable=C, noisy", Line, 1),
                ],
            ),
            (
                "x = 1  # pylint: W0611 disable=ab enable\n",
                &[(1, "# pylint: disable=ab", Line, 1)],
            ),
            (
                "x = f()  # type: ignore  pylint: enable=unused-import\n",
                &[(1, "# type: ignore", Line, 1)],
            ),
            (
                "x = f()  # type: ignore[misc] pylint: disable=W0611\n",
                &[
                    (1, "# type: ignore[misc]", Line, 1),
                    (1, "# pylint: disable=W0611", Line, 1),
                ],
            ),
            (
                "# pylint: disable-next=ab\n\ndef f():\n    pass\n",
                &[(1, "# pylint: disable-next=ab", NextLine, 2)],
            ),
            (
                "# ruff: noqa: F401, Fx1\n",
                &[(1, "# ruff: noqa: F401", File, 1)],
            ),
            (
                "# ruff: noqa: F401F841\n",
                &[(1, "# ruff: noqa: F401, F841", File, 1)],
            ),
            (
                "x = 1  # noqa pylint: disable=W0611\n",
                &[(1, "# pylint: disable=W0611", Line, 1)],
            ),
            (
                "x = 1  # kept pylint: skip-file\n",
                &[(1, "# pylint: skip-file", File, 1)],
            ),
            (
                "# pylint: disable-all\n",
                &[(1, "# pylint: disable-all", File, 1)],
            ),
            ("x = 1  # nosec\n", &[(1, "# nosec", Line, 1)]),
            (
                "x = 1  #nosec B602, B607\n",
                &[(1, "# nosec B602, B607", Line, 1)],
            ),
            (
                "x = 1  # nosec: assert_used Reason\n",
                &[(1, "# nosec assert_used", Line, 1)],
            ),
            (
                "x = 1  # nosec B101: Reason\n",
                &[(1, "# nosec B101", Line, 1)],
            ),
            (
                "x = 1  # nosec B101. B102, - assert is fine\n",
                &[(1, "# nosec B101, B102", Line, 1)],
            ),
            // The words that name no test are a note, and a comment that keeps no test is bare:
            // a run joined by commas keeps its last word only, and an id is read with its case.
            (
                "x = 1  # nosec B101 this is intentional\n",
                &[(1, "# nosec B101", Line, 1)],
            ),
            (
                "x = 1  # nosec B101 eval, B950\n",
                &[(1, "# nosec B101, eval, B950", Line, 1)],
            ),
            (
                "x = 1  # nosec this is intentional\n",
                &[(1, "# nosec", Line, 1)],
            ),
            (
                "x = 1  # nosec B101,because it is\n",
                &[(1, "# nosec", Line, 1)],
            ),
            ("x = 1  # nosec B101x\n", &[(1, "# nosec", Line, 1)]),
            ("x = 1  # nosec b101\n", &[(1, "# nosec", Line, 1)]),
            ("x = 1  # nosec: Reason\n", &[(1, "# nosec", Line, 1)]),
            (
                "x = f()  # type: ignore\n",
                &[(1, "# type: ignore", Line, 1)],
            ),
            (
                "x = f()  #type:ignore[misc]\n",
                &[(1, "# type: ignore[misc]", Line, 1)],
            ),
            (
                "x = f()  # noqa  # type : ignore[attr-defined, misc]\n",
                &[(1, "# type: ignore[attr-defined, misc]", Line, 1)],
            ),
            (
                "x = f()  # type: ignore because\n",
                &[(1, "# type: ignore", Line, 1)],
            ),
            ("# type: ignore\nx = 1\n", &[(1, "# type: ignore", File, 1)]),
            (
                "\"\"\"Doc.\"\"\"\n# type: ignore\nx = 1\n",
                &[(2, "# type: ignore", Line, 2)],
            ),
            (
                "# mypy: ignore-errors\n",
                &[(1, "# mypy: ignore-errors", File, 1)],
            ),
            (
                "# mypy: disable-error-code=\"import-untyped, misc\"\n",
                &[(
                    1,
                    "# mypy: disable-error-code=\"import-untyped, misc\"",
                    File,
                    1,
                )],
            ),
            (
                "# mypy: allow-untyped-defs, ignore_missing_imports=True, strict-optional=False\n",
                &[
                    (1, "# mypy: allow-untyped-defs", File, 1),
                    (1, "# mypy: ignore-missing-imports", File, 1),
                    (1, "# mypy: no-strict-optional", File, 1),
                ],
            ),
            (
                "# mypy: follow-imports=Skip\n",
                &[(1, "# mypy: follow-imports=skip", File, 1)],
            ),
            // mypy reads a boolean value as configparser does.
            (
                "# mypy: ignore-errors=yes\n",
                &[(1, "# mypy: ignore-errors", File, 1)],
            ),
            (
                "# mypy: ignore_errors=On, allow-untyped-calls=1, disallow-any-generics=OFF, warn-return-any=no, strict-optional=0\n",
                &[
                    (1, "# mypy: ignore-errors", File, 1),
                    (1, "# mypy: allow-untyped-calls", File, 1),
                    (1, "# mypy: allow-any-generics", File, 1),
                    (1, "# mypy: no-warn-return-any", File, 1),
                    (1, "# mypy: no-strict-optional", File, 1),
                ],
            ),
            (
                "x = f()  # pyright: ignore\n",
                &[(1, "# pyright: ignore", Line, 1)],
            ),
            (
                "x = f()  # pyright: ignore[reportPrivateUsage]\n",
                &[(1, "# pyright: ignore[reportPrivateUsage]", Line, 1)],
            ),
            (
                "# pyright: basic, reportX=warning, reportY=true, reportZ=error, standard\n",
                &[
                    (1, "# pyright: basic", File, 1),
                    (1, "# pyright: reportX=warning", File, 1),
                    (1, "# pyright: standard", File, 1),
                ],
            ),
            (
                "x = f()  # ty: ignore[a, b]\n",
                &[(1, "# ty: ignore[a, b]", Line, 1)],
            ),
            (
                "# ty : ignore[unresolved-import]\nx = 1\n",
                &[(1, "# ty: ignore[unresolved-import]", File, 1)],
            ),
            ("x = f()  # ty: ignore\n", &[(1, "# ty: ignore", Line, 1)]),
            (
                "x = f()  # pyrefly: ignore\n",
                &[(1, "# pyrefly: ignore", Line, 1)],
            ),
            (
                "x = 1\n# pyrefly:ignore[bad-assignment]\ny = 2\n",
                &[(2, "# pyrefly: ignore[bad-assignment]", NextLine, 3)],
            ),
            (
                "# pyrefly: ignore-errors\nx = 1\n",
                &[(1, "# pyrefly: ignore-errors", File, 1)],
            ),
            (
                "# pyrefly: ignore-errors[x]\n",
                &[(1, "# pyrefly: ignore-errors[x]", File, 1)],
            ),
            (
                "x = 1  # pragma: no cover\n",
                &[(1, "# pragma: no cover", Line, 1)],
            ),
            (
                "x = 1  #pragma:nocover\n",
                &[(1, "# pragma: no cover", Line, 1)],
            ),
            (
                "x = 1  # pragma no cover\n",
                &[(1, "# pragma: no cover", Line, 1)],
            ),
            (
                "x = 1  # PRAGMA: NO COVER\n",
                &[(1, "# pragma: no cover", Line, 1)],
            ),
            (
                "if x:  # pragma: no branch\n    y = 1\n",
                &[(1, "# pragma: no branch", Line, 1)],
            ),
            (
                "x = 1\n# pylint: disable-next=ab",
                &[(2, "# pylint: disable-next=ab", NextLine, 2)],
            ),
        ];
        for (src, expected) in cases {
            let expected: Vec<_> = (expected.iter())
                .map(|(l, t, r, j)| (*l, (*t).to_owned(), *r, *j))
                .collect();
            assert_eq!(read(src), expected, "{src:?}");
        }
    }

    #[test]
    fn other_comments_and_misplaced_ones_are_no_directive() {
        for src in [
            "x = 1  # noqa\n",
            "x = 1  # noqa: E501\n",
            "x = 1  # noqa because it is long\n",
            "x = 1  #  NOQA  :F401F841, E501 because\n",
            "x = 1  # noqa:\n",
            "x = 1  # noqa :\n",
            "x = 1  # noqa : because\n",
            "x = 1  # noqa : e501\n",
            "x = 1  # noqanote\n",
            "x = 1  # ruff: noqa\n",
            "# ruff: noqanote\n",
            "# ruff: noqa: lower\n",
            // Ruff rejects a list with a malformed code.
            "# ruff: noqa: F401abc\n",
            "# ruff: noqa: F401, E501x\n",
            "# ruff: noqa;\n",
            "# ruff : noqa :\n",
            "x = 1  # ruff: disable[E501]\n",
            "x = 1  # ruff: file-ignore[E501]\n",
            "# ruff: enable[E501]\n",
            "# ruff: ignore[]\n",
            "# ruff: ignore[E501\n",
            "# ruff: isort: skip\n",
            "# Ruff: noqa\n",
            "x = 1  # flake8: noqa\n",
            "# flake8 noqa\n",
            "# flake8: skip\n",
            "# pylint: enable=W0611\n",
            "# pylint: enable=W0611 enable-msg=W0612\n",
            "# mypylint: disable=W0611\n",
            "# pylint: disable=\n",
            "# pylint: disable\n",
            "# pylint: disable W0611\n",
            "# pylint: disable-next=a\n",
            "# pylint: disable==W0611\n",
            "# pylint: skip-file=x\n",
            "# pylint: = W0611\n",
            "# pylint: disable= skip-file\n",
            "x = 1  # nosecurity\n",
            "x = 1  # NOSEC\n",
            "x: int = 1  # type: int\n",
            "x = 1  # type: ignored\n",
            "x = 1  # type: ignore[misc\n",
            "# mypy: follow-imports=normal\n",
            "# mypy: disallow-untyped-defs\n",
            "# mypy: ignore-errors=False\n",
            "# mypy: ignore-errors=off\n",
            "# mypy: ignore-errors=maybe\n",
            "# mypy: allow-untyped-defs=0\n",
            "# mypy: no-check-untyped-defs=false\n",
            "# mypy: disable-error-code=\n",
            "# mypy: allow-untyped-defs=sometimes\n",
            "    # mypy: ignore-errors\n",
            "#mypy: ignore-errors\n",
            "x = 1  # mypy: ignore-errors\n",
            "# pyright: strict\n",
            "# pyright: strictListInference=false\n",
            "x = 1  # note  # pyright: basic\n",
            "x = 1  # tyx: ignore\n",
            "x = 1\n# pyrefly: ignore-errors\n",
            "x = 1  # Pragma: no cover\n",
            "x = 1  # pragma: no\n",
            "x = 1  # pragma: nope\n",
            "x = 1  # fmt: off\n",
            "x = 1  # isort: skip\n",
        ] {
            assert_eq!(read(src), [], "{src:?}");
        }
    }

    /// `(line, end line)` of a range.
    type Ended = (u32, Option<u32>);

    /// The ranges of `src`.
    fn ranges(src: &str) -> Vec<Ended> {
        let blocks =
            heki_ast::parse_module(src).map_or_else(|_| Vec::new(), |m| m.module_blocks(src));
        tool_directives(src, &comments(src), &blocks)
            .into_iter()
            .filter(|d| d.reach == Range)
            .map(|d| (d.line, d.end_line))
            .collect()
    }

    #[test]
    fn a_range_ends_at_the_comment_that_turns_its_codes_back_on() {
        let cases: &[(&str, &[Ended])] = &[
            (
                "# ruff: disable[E501]\nx = 1\n# ruff: enable[E501]\n",
                &[(1, Some(3))],
            ),
            // Ruff pairs a `disable` with an `enable` of the same codes in the same order.
            (
                "# ruff: disable[E501,F401]\n#ruff:enable[E501, F401]\n",
                &[(1, Some(2))],
            ),
            (
                "# ruff: disable[E501, F401]\n# ruff: enable[F401, E501]\n# ruff: enable[E501]\n",
                &[(1, None)],
            ),
            (
                "# ruff: disable[E501]\n# ruff: disable[E501]\n# ruff: enable[E501]\n# ruff: enable[E501]\n",
                &[(1, Some(4)), (2, Some(3))],
            ),
            // Only an `enable` on a line of its own at the same indentation ends a range.
            (
                "# ruff: disable[E501]\nif x:\n    # ruff: enable[E501]\n    y = 1  # ruff: enable[E501]\n",
                &[(1, None)],
            ),
            // An `enable` turns a message back on by any name pylint takes for it: its id or
            // symbol, an old name, its category, or its checker.
            (
                "# pylint: disable=unused-import,W0611\n# pylint: enable=unused-import\n",
                &[(1, Some(2))],
            ),
            (
                "# pylint: disable=unused-import,unused-variable\n# pylint: enable=W0611\nx = 1\n# pylint: enable=w0612\n",
                &[(1, Some(4))],
            ),
            (
                "# pylint: disable=missing-docstring\n# pylint: enable=C0114,C0115\n# pylint: enable=missing-function-docstring\n",
                &[(1, Some(3))],
            ),
            (
                "# pylint: disable=unused-import\n# pylint: enable=W0612\n# pylint: enable=W\n",
                &[(1, Some(3))],
            ),
            (
                "# pylint: disable=W0611\n# pylint: enable=Variables\n",
                &[(1, Some(2))],
            ),
            (
                "# pylint: disable=W\n# pylint: enable=unused-import\n# pylint: enable=W\n",
                &[(1, Some(3))],
            ),
            (
                "# pylint: disable=ab, bc\nx = 1  # pylint: enable=ab, bc\n    # pylint: enable=ab, bc\n# pylint: enable=all\n",
                &[(1, Some(4))],
            ),
            (
                "# pylint: disable-msg=all\n# pylint: enable=ab\n# pylint: enable-msg=all\n",
                &[(1, Some(3))],
            ),
            ("# pylint: disable=ab\n# ruff: enable[ab]\n", &[(1, None)]),
        ];
        for (src, expected) in cases {
            assert_eq!(ranges(src), *expected, "{src:?}");
        }
    }

    #[test]
    fn a_pylint_range_ends_with_the_block_it_is_written_in() {
        let cases: &[(&str, &[Ended])] = &[
            (
                "try:\n    # pylint: disable=import-error\n    import a\nexcept ImportError:\n    a = None\n\n\ndef f():\n    pass\n",
                &[(2, Some(4))],
            ),
            (
                "if x:\n    # pylint: disable=ab\n    y = 1\nelse:\n    # pylint: disable=ab\n    y = 2\nz = 3\n",
                &[(2, Some(4)), (5, Some(7))],
            ),
            // The innermost block holding the comment, an `else` of a loop after its body.
            (
                "for a in b:\n    if a:\n        pass\n    # pylint: disable=ab\n    c = 1\nelse:\n    # pylint: disable=ab\n    d = 1\ne = 1\n",
                &[(4, Some(6)), (7, Some(9))],
            ),
            (
                "with a:\n    # pylint: disable=ab\n    b = 1\nmatch c:\n    case 1:\n        # pylint: disable=ab\n        d = 1\n    case _:\n        pass\n",
                &[(2, Some(4)), (6, Some(8))],
            ),
            // A comment between two clauses is in their statement.
            (
                "if x:\n    y = 1\n# pylint: disable=ab\nelse:\n    y = 2\nz = 3\n",
                &[(3, Some(6))],
            ),
            // An `enable` in the block ends it first. A range in the module body's own
            // statements, and a Ruff range, run on.
            (
                "if x:\n    # pylint: disable=ab\n    # pylint: enable=ab\n    y = 1\n# pylint: disable=ab\n# ruff: disable[E501]\nif z:\n    pass\n",
                &[(2, Some(3)), (5, None), (6, None)],
            ),
            // A comment below the last statement of a block is in the statement or the module
            // body holding the block.
            (
                "if x:\n    y = 1\n    # pylint: disable=ab\n\n\ndef f():\n    pass\n",
                &[(3, None)],
            ),
            (
                "if x:\n    if y:\n        z = 1\n        # pylint: disable=ab\nelse:\n    z = 2\nw = 3\n",
                &[(4, Some(7))],
            ),
        ];
        for (src, expected) in cases {
            assert_eq!(ranges(src), *expected, "{src:?}");
        }
    }

    #[test]
    fn a_pylint_message_about_lines_ends_with_the_node_holding_the_comment() {
        let cases: &[(&str, &[Ended])] = &[
            // The statement, its `else` included, for a message about lines. A name stands for
            // the messages it names: a category, a checker, an old name.
            (
                "if x:\n    # pylint: disable=line-too-long\n    y = 1\nelse:\n    y = 2\nz = 3\n",
                &[(2, Some(6))],
            ),
            (
                "if x:\n    # pylint: disable=C\n    y = 1\nelif z:\n    # pylint: disable=format\n    y = 2\nelse:\n    # pylint: disable=C0301\n    y = 3\nz = 3\n",
                &[(2, Some(10)), (5, Some(10)), (8, Some(10))],
            ),
            // An `except` clause and a `case` are nodes, a `try` body and a loop body are not.
            (
                "try:\n    # pylint: disable=line-too-long\n    a = 1\nexcept A:\n    # pylint: disable=line-too-long\n    a = 2\nexcept B:\n    a = 3\nfinally:\n    a = 4\nb = 1\n",
                &[(2, Some(11)), (5, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        # pylint: disable=line-too-long\n        b = 1\n    case _:\n        b = 2\nfor c in d:\n    if c:\n        # pylint: disable=line-too-long\n        pass\n    e = 1\nelse:\n    e = 2\n",
                &[(3, Some(5)), (9, Some(11))],
            ),
            // With a message about nodes, the one reaching further ends it: an `enable` of the
            // message about lines in the branch leaves the other's end.
            (
                "if x:\n    # pylint: disable=line-too-long,import-error\n    y = 1\nelse:\n    y = 2\nz = 3\n",
                &[(2, Some(6))],
            ),
            (
                "if x:\n    # pylint: disable=line-too-long,import-error\n    # pylint: enable=line-too-long\n    y = 1\nelse:\n    y = 2\n",
                &[(2, Some(5))],
            ),
            (
                "if x:\n    # pylint: disable=line-too-long,import-error\n    # pylint: enable=import-error\n    y = 1\nelse:\n    y = 2\nz = 3\n",
                &[(2, Some(7))],
            ),
            (
                "if x:\n    # pylint: disable=line-too-long,import-error\n    # pylint: enable=all\n    y = 1\nelse:\n    y = 2\n",
                &[(2, Some(3))],
            ),
        ];
        for (src, expected) in cases {
            assert_eq!(ranges(src), *expected, "{src:?}");
        }
    }

    /// Where pylint 4.1.5 ends a range opened in each shape, for a message about nodes
    /// (`import-error`) and one about lines (`line-too-long`): the end is the line after the last
    /// line it turns the message off on, the comment's own line when it turns it off on none.
    #[test]
    fn a_pylint_range_ends_where_pylint_ends_the_part_of_the_node_holding_it() {
        let cases: &[(&str, &[Ended])] = &[
            // Inside a node spanning lines: an expression or a statement, also in a header.
            (
                "__all__ = [\n    # pylint: disable=import-error\n    \"load\",\n]\ndef load(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "__all__ = [\n    # pylint: disable=line-too-long\n    \"load\",\n]\ndef load(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "x = call(\n    [\n        # pylint: disable=import-error\n        1,\n    ],\n    lambda: 2,\n)\ndef load(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "x = call(\n    [\n        # pylint: disable=line-too-long\n        1,\n    ],\n    lambda: 2,\n)\ndef load(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "setup(\n    # pylint: disable=import-error\n    name=\"x\",\n)\ndef load(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "setup(\n    # pylint: disable=line-too-long\n    name=\"x\",\n)\ndef load(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "x = f(\n    k=[\n        # pylint: disable=import-error\n        1,\n    ],\n    j=lambda: 1,\n)\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "x = f(\n    k=[\n        # pylint: disable=line-too-long\n        1,\n    ],\n    j=lambda: 1,\n)\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "from x import (\n    # pylint: disable=import-error\n    a,\n    b,\n)\ndef h(): pass\n",
                &[(2, Some(6))],
            ),
            (
                "from x import (\n    # pylint: disable=line-too-long\n    a,\n    b,\n)\ndef h(): pass\n",
                &[(2, Some(6))],
            ),
            (
                "x = dict(\n    a=1,\n    # pylint: disable=import-error\n    b=2,\n)\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "x = dict(\n    a=1,\n    # pylint: disable=line-too-long\n    b=2,\n)\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "if (a or\n    # pylint: disable=import-error\n    b):\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(4))],
            ),
            (
                "if (a or\n    # pylint: disable=line-too-long\n    b):\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(4))],
            ),
            (
                "for x in [\n    # pylint: disable=import-error\n    1,\n]:\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "for x in [\n    # pylint: disable=line-too-long\n    1,\n]:\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(5))],
            ),
            (
                "if a:\n    d = {\n        # pylint: disable=import-error\n        \"k\": 1,\n    }\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "if a:\n    d = {\n        # pylint: disable=line-too-long\n        \"k\": 1,\n    }\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "x = [\n    a\n    for a in b\n    # pylint: disable=import-error\n    if a\n]\ndef h(): pass\n",
                &[(4, Some(6))],
            ),
            (
                "x = [\n    a\n    for a in b\n    # pylint: disable=line-too-long\n    if a\n]\ndef h(): pass\n",
                &[(4, Some(6))],
            ),
            // In a header with no node on its line: the body, or the `with` and its items.
            (
                "if (\n    # pylint: disable=import-error\n    a\n):\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(2, Some(6))],
            ),
            (
                "if (\n    # pylint: disable=line-too-long\n    a\n):\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(2, Some(8))],
            ),
            (
                "with (\n    # pylint: disable=import-error\n    open(a) as f,\n):\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(6))],
            ),
            (
                "with (\n    # pylint: disable=line-too-long\n    open(a) as f,\n):\n    def f(): pass\ndef h(): pass\n",
                &[(2, Some(6))],
            ),
            (
                "with (\n    open(a)\n    # pylint: disable=import-error\n    as f,\n    open(b) as g,\n):\n    def k(): pass\ndef h(): pass\n",
                &[(3, Some(8))],
            ),
            (
                "with (\n    open(a)\n    # pylint: disable=line-too-long\n    as f,\n    open(b) as g,\n):\n    def k(): pass\ndef h(): pass\n",
                &[(3, Some(8))],
            ),
            // A `case` is one block: pylint looks at nothing inside it.
            (
                "match a:\n    case [\n        # pylint: disable=import-error\n        1,\n    ]:\n        def f(): pass\n    case _:\n        def g(): pass\ndef h(): pass\n",
                &[(3, Some(7))],
            ),
            (
                "match a:\n    case [\n        # pylint: disable=line-too-long\n        1,\n    ]:\n        def f(): pass\n    case _:\n        def g(): pass\ndef h(): pass\n",
                &[(3, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        if b:\n            # pylint: disable=import-error\n            x = 1\n        def f(): pass\n    case 2:\n        def g(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        if b:\n            # pylint: disable=line-too-long\n            x = 1\n        def f(): pass\n    case 2:\n        def g(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        pass\n    # pylint: disable=import-error\n    case 2:\n        def f(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        pass\n    # pylint: disable=line-too-long\n    case 2:\n        def f(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "match a:\n    case 1:\n        x = 1\n        # pylint: disable=import-error\n        def f(): pass\n    case 2:\n        def g(): pass\ndef h(): pass\n",
                &[(4, Some(6))],
            ),
            (
                "match a:\n    case 1:\n        x = 1\n        # pylint: disable=line-too-long\n        def f(): pass\n    case 2:\n        def g(): pass\ndef h(): pass\n",
                &[(4, Some(6))],
            ),
            // After the body of a branch, the `else` up to its end.
            (
                "if a:\n    x = 1\n    # pylint: disable=import-error\nelse:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "if a:\n    x = 1\n    # pylint: disable=line-too-long\nelse:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "if a:\n    pass\nelif b:\n    pass\nelse:\n    x = 1\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(7, Some(9))],
            ),
            (
                "if a:\n    pass\nelif b:\n    pass\nelse:\n    x = 1\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(7, Some(9))],
            ),
            (
                "while a:\n    x = 1\n    # pylint: disable=import-error\nelse:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "while a:\n    x = 1\n    # pylint: disable=line-too-long\nelse:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            // An `else` opening with a compound statement: above it, that statement or its body, and
            // below it, no line.
            (
                "if a:\n    x = 1\n    # pylint: disable=import-error\nelif b:\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "if a:\n    x = 1\n    # pylint: disable=line-too-long\nelif b:\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(3, Some(8))],
            ),
            (
                "if a:\n    pass\nelse:\n    # pylint: disable=import-error\n    try:\n        def f(): pass\n    except E:\n        def g(): pass\n    def k(): pass\ndef h(): pass\n",
                &[(4, Some(9))],
            ),
            (
                "if a:\n    pass\nelse:\n    # pylint: disable=line-too-long\n    try:\n        def f(): pass\n    except E:\n        def g(): pass\n    def k(): pass\ndef h(): pass\n",
                &[(4, Some(10))],
            ),
            (
                "if a:\n    pass\nelse:\n    # pylint: disable=import-error\n    for i in b:\n        def f(): pass\n    else:\n        def g(): pass\n    def k(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "if a:\n    pass\nelse:\n    # pylint: disable=line-too-long\n    for i in b:\n        def f(): pass\n    else:\n        def g(): pass\n    def k(): pass\ndef h(): pass\n",
                &[(4, Some(10))],
            ),
            (
                "if a:\n    pass\nelse:\n    try:\n        pass\n    except E:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(8))],
            ),
            (
                "if a:\n    pass\nelse:\n    try:\n        pass\n    except E:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(10))],
            ),
            (
                "if a:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(6))],
            ),
            (
                "if a:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(8))],
            ),
            (
                "if a:\n    pass\nelse:\n    for i in b:\n        pass\n    else:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(8))],
            ),
            (
                "if a:\n    pass\nelse:\n    for i in b:\n        pass\n    else:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(10))],
            ),
            (
                "for i in a:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(6))],
            ),
            (
                "for i in a:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(8))],
            ),
            (
                "try:\n    pass\nexcept E:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(8))],
            ),
            (
                "try:\n    pass\nexcept E:\n    pass\nelse:\n    if b:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(10))],
            ),
            (
                "while a:\n    pass\nelse:\n    try:\n        pass\n    finally:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(8))],
            ),
            (
                "while a:\n    pass\nelse:\n    try:\n        pass\n    finally:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(8, Some(10))],
            ),
            (
                "if a:\n    pass\nelse:\n    try:\n        pass\n    except E:\n        pass\n    else:\n        pass\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(10, Some(10))],
            ),
            (
                "if a:\n    pass\nelse:\n    try:\n        pass\n    except E:\n        pass\n    else:\n        pass\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(10, Some(12))],
            ),
            // After the body of a `try` with no `else`, outside its `except` clauses: no line.
            (
                "try:\n    import foo\n    # pylint: disable=import-error\nexcept ImportError:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(3))],
            ),
            (
                "try:\n    import foo\n    # pylint: disable=line-too-long\nexcept ImportError:\n    def f(): pass\ndef h(): pass\n",
                &[(3, Some(6))],
            ),
            (
                "try:\n    import foo\n    # pylint: disable=import-error\nexcept ImportError:\n    def f(): pass\nelse:\n    def g(): pass\nfinally:\n    def k(): pass\ndef h(): pass\n",
                &[(3, Some(8))],
            ),
            (
                "try:\n    import foo\n    # pylint: disable=line-too-long\nexcept ImportError:\n    def f(): pass\nelse:\n    def g(): pass\nfinally:\n    def k(): pass\ndef h(): pass\n",
                &[(3, Some(10))],
            ),
            (
                "try:\n    pass\nexcept A:\n    pass\n# pylint: disable=import-error\nexcept B:\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(5))],
            ),
            (
                "try:\n    pass\nexcept A:\n    pass\n# pylint: disable=line-too-long\nexcept B:\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(8))],
            ),
            (
                "try:\n    pass\nexcept A:\n    pass\n# pylint: disable=import-error\nexcept B:\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(5, Some(10))],
            ),
            (
                "try:\n    pass\nexcept A:\n    pass\n# pylint: disable=line-too-long\nexcept B:\n    def f(): pass\nelse:\n    def g(): pass\ndef h(): pass\n",
                &[(5, Some(10))],
            ),
            (
                "try:\n    pass\nexcept A:\n    x = 1\n    # pylint: disable=import-error\n    def f(): pass\nexcept B:\n    def g(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nexcept A:\n    x = 1\n    # pylint: disable=line-too-long\n    def f(): pass\nexcept B:\n    def g(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nexcept E:\n    if b:\n        # pylint: disable=import-error\n        x = 1\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nexcept E:\n    if b:\n        # pylint: disable=line-too-long\n        x = 1\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nexcept E:\n    pass\nelse:\n    x = 1\n    # pylint: disable=import-error\n    def f(): pass\nfinally:\n    def g(): pass\ndef h(): pass\n",
                &[(7, Some(9))],
            ),
            (
                "try:\n    pass\nexcept E:\n    pass\nelse:\n    x = 1\n    # pylint: disable=line-too-long\n    def f(): pass\nfinally:\n    def g(): pass\ndef h(): pass\n",
                &[(7, Some(11))],
            ),
            // In a `finally`: right above its first statement, that statement, and higher up, no line.
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=import-error\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(4, Some(6))],
            ),
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=line-too-long\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(4, Some(7))],
            ),
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=import-error\n\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(4, Some(4))],
            ),
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=line-too-long\n\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(4, Some(8))],
            ),
            (
                "try:\n    pass\nfinally:\n    import json\n    # pylint: disable=import-error\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nfinally:\n    import json\n    # pylint: disable=line-too-long\n    def f(): pass\ndef h(): pass\n",
                &[(5, Some(7))],
            ),
            (
                "try:\n    pass\nexcept* E:\n    pass\nfinally:\n    # pylint: disable=import-error\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(8))],
            ),
            (
                "try:\n    pass\nexcept* E:\n    pass\nfinally:\n    # pylint: disable=line-too-long\n    import json\n    def f(): pass\ndef h(): pass\n",
                &[(6, Some(9))],
            ),
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=import-error\n    @dec\n    def f(): pass\n    def g(): pass\ndef h(): pass\n",
                &[(4, Some(4))],
            ),
            (
                "try:\n    pass\nfinally:\n    # pylint: disable=line-too-long\n    @dec\n    def f(): pass\n    def g(): pass\ndef h(): pass\n",
                &[(4, Some(8))],
            ),
            // In the module body, to the end of the file.
            (
                "x = 1\n# pylint: disable=import-error\ndef f(): pass\n",
                &[(2, None)],
            ),
            (
                "x = 1\n# pylint: disable=line-too-long\ndef f(): pass\n",
                &[(2, None)],
            ),
        ];
        for (src, expected) in cases {
            assert_eq!(ranges(src), *expected, "{src:?}");
        }
    }

    #[test]
    fn a_form_spells_other_codes_and_the_codeless_forms_none() {
        let cases = [
            (DirectiveForm::RuffNoqa, "# ruff: noqa: E501"),
            (DirectiveForm::PylintSkipFile, "# pylint: disable=E501"),
            (
                DirectiveForm::PylintDisableMsg,
                "# pylint: disable-msg=E501",
            ),
            (
                DirectiveForm::MypyIgnoreErrors,
                "# mypy: disable-error-code=\"E501\"",
            ),
            (
                DirectiveForm::MypyFlag,
                "# mypy: disable-error-code=\"E501\"",
            ),
            (DirectiveForm::PyrightBasic, "# pyright: E501=false"),
            (
                DirectiveForm::PyreflyIgnoreErrors,
                "# pyrefly: ignore-errors[E501]",
            ),
        ];
        for (form, spelled) in cases {
            assert_eq!(
                form.spelled(&["E501"]).as_deref(),
                Some(spelled),
                "{form:?}"
            );
        }
        for form in [DirectiveForm::Flake8Noqa, DirectiveForm::PragmaNoCover] {
            assert_eq!(form.spelled(&["E501"]), None, "{form:?}");
        }
        // A mypy comment sets each code as the setting it names, one that takes a value with it.
        let mixed = [
            "allow-untyped-defs",
            "follow_imports",
            "import-untyped",
            "misc",
        ];
        assert_eq!(
            DirectiveForm::MypyFlag.spelled(&mixed).as_deref(),
            Some(
                "# mypy: allow-untyped-defs, follow-imports=silent, disable-error-code=\"import-untyped, misc\""
            )
        );
        for (form, spelled) in [
            (
                DirectiveForm::PylintDisableNext,
                "# pylint: disable-next=all",
            ),
            (DirectiveForm::PylintDisableMsg, "# pylint: disable-msg=all"),
        ] {
            assert_eq!(form.spelled(&[]).as_deref(), Some(spelled), "{form:?}");
        }
    }
}
