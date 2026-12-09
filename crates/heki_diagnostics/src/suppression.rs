//! Inline suppressions (`# heki: ignore[...]`, `# noqa: ...`): the reports they suppress, and the
//! edit that takes codes out of one.

mod directives;
mod tool_codes;

pub use directives::{Directive, DirectiveForm, Reach, tool_directives};
pub use tool_codes::tool_code_keys;

use crate::TextEdit;
use heki_ast::{LineIndex, Span};
use std::collections::BTreeMap;
use std::ops::Range;

/// How a suppression is spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressionForm {
    /// `# heki: ignore[...]`.
    Heki,
    /// `# noqa: ...`, which Ruff and flake8 read too: the codes that are not heki's are theirs.
    Noqa,
}

impl SuppressionForm {
    /// The suppression of this form naming `codes` (none: the bare form).
    pub fn spelled(self, codes: &[&str]) -> String {
        let list = codes.join(", ");
        match (self, codes.is_empty()) {
            (Self::Heki, true) => "# heki: ignore".to_owned(),
            (Self::Heki, false) => format!("# heki: ignore[{list}]"),
            (Self::Noqa, true) => "# noqa".to_owned(),
            (Self::Noqa, false) => format!("# noqa: {list}"),
        }
    }
}

/// One suppression of a comment. A comment may hold several (`# type: ignore  # noqa: EFF101`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    pub form: SuppressionForm,
    /// The 1-based line it applies to.
    pub line: u32,
    /// From its `#` to the end of its text.
    pub span: Span,
    /// The rules it names, as written; empty for the bare forms, which suppress every rule.
    pub codes: Vec<String>,
    /// The comment that holds it.
    comment: Span,
    /// From the first of `codes` to the last in the source.
    list: Span,
}

/// Parse inline suppressions (`# heki: ignore`, `# heki: ignore[EFF101, async-blocking-call]`,
/// and `# noqa` / `# noqa: EFF101` compatibility) from one comment directive.
/// `Some(empty)` suppresses every rule: only the bare forms do. A bracketed list without its
/// closing `]` or without a rule (`# heki: ignore[`, `# heki: ignore[]`) suppresses nothing.
/// `names_a_rule` says which words of a `# noqa:` list are rule names (see [`parse_directive`]).
pub fn parse_inline_ignores(
    comment: &str,
    names_a_rule: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    parse_directive(comment, &names_a_rule)
        .map(|(_, codes, _)| codes.into_iter().map(str::to_owned).collect())
}

/// The form, the codes, and the byte range of the code list in `part` of one directive.
///
/// `noqa` is read as Ruff reads it (see [`noqa_tail`]): `# noqa because ...` is bare, and
/// `# noqa : F401` names `F401`. A `# noqa:` list ends at the first word that is not `*`, a code
/// as Ruff reads one (uppercase letters, then digits, also several written together), or a rule
/// name (`names_a_rule`, which Ruff does not read). The words after it are a note
/// (`# noqa: F401 re-export`) and belong to no list. A malformed code makes no directive
/// ([`noqa_list`]).
fn parse_directive<'a>(
    part: &'a str,
    names_a_rule: &impl Fn(&str) -> bool,
) -> Option<(SuppressionForm, Vec<&'a str>, Range<usize>)> {
    let offset = |s: &str| s.as_ptr() as usize - part.as_ptr() as usize;
    let trimmed = part.trim_start_matches('#').trim();
    if let Some(rest) = trimmed.strip_prefix("heki:") {
        let after = rest.trim().strip_prefix("ignore")?.trim();
        if after.is_empty() {
            return Some((SuppressionForm::Heki, Vec::new(), 0..0));
        }
        let (inner, _) = after.strip_prefix('[')?.split_once(']')?;
        let items = codes_in(inner, |c| c == ',');
        let list = offset(items.first()?)..offset(items.last()?) + items.last()?.len();
        return Some((SuppressionForm::Heki, items, list));
    }
    let NoqaTail::List(list) = noqa_tail(trimmed)? else {
        return Some((SuppressionForm::Noqa, Vec::new(), 0..0));
    };
    let items = noqa_list(list, |word| word == "*" || names_a_rule(word))?;
    let list = offset(items.first()?)..offset(items.last()?) + items.last()?.len();
    Some((SuppressionForm::Noqa, items, list))
}

/// What follows the word `noqa` of a `# noqa` or `# ruff: noqa` comment.
pub(crate) enum NoqaTail<'a> {
    /// Nothing, or a note after a blank (`# noqa because ...`): the directive names no code.
    Bare,
    /// The text after the colon, which blanks may come before (`# noqa : F401`).
    List(&'a str),
}

/// The tail of `text` when it starts with `noqa` in any case, as Ruff's lexer reads it: after
/// blanks or none, a colon starts a list, and otherwise the word ends at a blank or at the end of
/// the comment. `None` for another word (`noqanote`, `noqa;`), which Ruff rejects.
pub(crate) fn noqa_tail(text: &str) -> Option<NoqaTail<'_>> {
    let word = text.get(..4).filter(|w| w.eq_ignore_ascii_case("noqa"))?;
    let rest = &text[word.len()..];
    let after = rest.trim_start();
    if let Some(list) = after.strip_prefix(':') {
        return Some(NoqaTail::List(list));
    }
    (after.len() < rest.len() || rest.is_empty()).then_some(NoqaTail::Bare)
}

/// The words of a `# noqa:` list after its colon, up to the first word that is neither a code as
/// Ruff reads one nor one `also` takes: the words after it are a note. `None` when Ruff rejects
/// the comment: the first word that is no code opens as one does (uppercase letters, then a digit:
/// `F401abc`, `F401F`, `F401;`), and Ruff then applies none of the codes before it either.
pub(crate) fn noqa_list(list: &str, also: impl Fn(&str) -> bool) -> Option<Vec<&str>> {
    let words = codes_in(list, |c| c == ',' || c.is_whitespace());
    let opens_as_code = |word: &str| {
        let digits = word.trim_start_matches(|c: char| c.is_ascii_uppercase());
        digits.len() < word.len() && digits.starts_with(|c: char| c.is_ascii_digit())
    };
    if (words.iter().find(|word| !is_ruff_code(word))).is_some_and(|word| opens_as_code(word)) {
        return None;
    }
    Some(
        (words.into_iter())
            .take_while(|word| is_ruff_code(word) || also(word))
            .collect(),
    )
}

/// The codes of a list separated by `sep`: slices of `list`.
fn codes_in(list: &str, sep: impl Fn(char) -> bool) -> Vec<&str> {
    list.split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether `word` is a code as Ruff reads one in a `# noqa:` list: uppercase letters, then digits,
/// or several such codes written together (`F401F841`, which Ruff reads as two with a warning).
fn is_ruff_code(word: &str) -> bool {
    let mut rest = word;
    while !rest.is_empty() {
        let digits = rest.trim_start_matches(|c: char| c.is_ascii_uppercase());
        let after = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() == rest.len() || after.len() == digits.len() {
            return false;
        }
        rest = after;
    }
    !word.is_empty()
}

/// The codes of `word` as Ruff reads them: each of several codes written together on its own
/// (`F401F841` is `F401` and `F841`), and any other word as it is.
pub fn ruff_code_parts(word: &str) -> impl Iterator<Item = &str> {
    let joined = is_ruff_code(word);
    let mut rest = if joined { word } else { "" };
    let whole = (!joined).then_some(word);
    whole.into_iter().chain(std::iter::from_fn(move || {
        let letters = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_uppercase())
                .len();
        let digits = rest[letters..].len()
            - rest[letters..]
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .len();
        let (code, tail) = rest.split_at(letters + digits);
        rest = tail;
        (!code.is_empty()).then_some(code)
    }))
}

/// Whether a code of a suppression names the rule (`code` or `slug`, case-insensitive). `*`
/// names every rule.
fn names(item: &str, code: &str, slug: &str) -> bool {
    item == "*" || item.eq_ignore_ascii_case(code) || item.eq_ignore_ascii_case(slug)
}

/// The suppressions of one file, by line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineIgnores {
    suppressions: Vec<Suppression>,
    by_line: BTreeMap<u32, Vec<usize>>,
}

impl InlineIgnores {
    /// Build from the file's comment token spans (`heki_ast::ParsedModule::comment_spans`), so
    /// a `#` inside a string literal is never read as a comment. One comment may carry several
    /// directives (`# type: ignore  # heki: ignore[EFF101]`). `names_a_rule` says which words of
    /// a `# noqa:` list are rule names.
    pub fn from_comments(
        source: &str,
        comments: &[Span],
        names_a_rule: impl Fn(&str) -> bool,
    ) -> Self {
        let index = LineIndex::from_source(source);
        let mut out = Self::default();
        for &comment in comments {
            let Some(text) = source.get(comment.start as usize..comment.end as usize) else {
                continue;
            };
            let line = index.line(comment.start);
            let hashes: Vec<usize> = text.match_indices('#').map(|(i, _)| i).collect();
            for (n, &hash) in hashes.iter().enumerate() {
                let part = &text[hash + 1..hashes.get(n + 1).copied().unwrap_or(text.len())];
                let Some((form, codes, list)) = parse_directive(part, &names_a_rule) else {
                    continue;
                };
                let at = |i: usize| comment.start + u32::try_from(hash + 1 + i).unwrap_or(0);
                out.by_line
                    .entry(line)
                    .or_default()
                    .push(out.suppressions.len());
                out.suppressions.push(Suppression {
                    form,
                    line,
                    span: Span {
                        start: at(0) - 1,
                        end: at(part.trim_end().len()),
                    },
                    codes: codes.into_iter().map(str::to_owned).collect(),
                    comment,
                    list: Span {
                        start: at(list.start),
                        end: at(list.end),
                    },
                });
            }
        }
        out
    }

    pub fn suppressions(&self) -> &[Suppression] {
        &self.suppressions
    }

    /// The suppressions (indices into [`Self::suppressions`]) on `line` that suppress the rule
    /// (`code` or `slug`, case-insensitive).
    pub fn suppressing<'a>(
        &'a self,
        line: u32,
        code: &'a str,
        slug: &'a str,
    ) -> impl Iterator<Item = usize> + 'a {
        self.by_line
            .get(&line)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&i| self.suppressions[i].suppresses(code, slug))
    }

    /// True when `line` suppresses the rule (`code` or `slug`, case-insensitive).
    pub fn is_suppressed(&self, line: u32, code: &str, slug: &str) -> bool {
        self.suppressing(line, code, slug).next().is_some()
    }
}

impl Suppression {
    /// Whether it suppresses the rule (`code` or `slug`, case-insensitive) on its line.
    pub fn suppresses(&self, code: &str, slug: &str) -> bool {
        self.codes.is_empty() || self.codes.iter().any(|item| names(item, code, slug))
    }

    /// The directive with its codes as it reads them (`# heki: ignore[EFF101]`, `# noqa`,
    /// `# noqa: F401, EFF101`), without the note after a `# noqa:` list.
    pub fn directive(&self) -> String {
        let codes: Vec<&str> = self.codes.iter().map(String::as_str).collect();
        self.form.spelled(&codes)
    }

    /// The edit that leaves the codes at `unused` (indices into `codes`) out: the list without
    /// them, or, when none is left, the whole suppression with the blanks before it, and its line
    /// when the comment is alone on it (see [`Self::line_removal`]).
    pub fn without(&self, source: &str, unused: &[usize]) -> TextEdit {
        let kept: Vec<&str> = (0..self.codes.len())
            .filter(|i| !unused.contains(i))
            .map(|i| self.codes[i].as_str())
            .collect();
        if !kept.is_empty() {
            return TextEdit {
                span: self.list,
                replacement: kept.join(", ").into(),
            };
        }
        let bytes = source.as_bytes();
        let blanks_before = |mut at: usize, floor: usize| {
            while at > floor && matches!(bytes[at - 1], b' ' | b'\t') {
                at -= 1;
            }
            at
        };
        let (comment, own) = (self.comment, self.span);
        let (start, end) = (own.start as usize, own.end as usize);
        let rest = source.get(end..comment.end as usize).unwrap_or_default();
        let (removed, replacement) = if own.start > comment.start {
            (blanks_before(start, comment.start as usize)..end, "")
        } else if let Some(next) = rest.find('#') {
            // Another directive or note follows in the comment, and keeps its place.
            (start..end + next, "")
        } else {
            let line_start = (0..start)
                .rev()
                .find(|&i| heki_ast::ends_line(bytes, i))
                .map_or(0, |i| i + 1);
            let from = blanks_before(start, line_start);
            if from == line_start {
                self.line_removal(source, line_start)
            } else {
                (from..comment.end as usize, "")
            }
        };
        let span = |r: Range<usize>| Span {
            start: u32::try_from(r.start).unwrap_or(own.start),
            end: u32::try_from(r.end).unwrap_or(own.end),
        };
        TextEdit {
            span: span(removed),
            replacement: replacement.into(),
        }
    }

    /// The edit that takes away the line from `line_start`, which holds only this suppression's
    /// comment: the line with its break, or only its text where the break must stay.
    ///
    /// CPython reads physical lines in two places a removed break would change. After a line
    /// that ends with `\`, the break ends the statement the comment ended; without it the next
    /// line joins that statement (`x = 1 \`, the comment, `+ 2` would compute 3, not 1). And an
    /// encoding declaration is read from the first two lines only, so taking one of them away
    /// can move a declaration below into them. The check reads text only: a comment that ends
    /// with `\` keeps the next break too, which leaves the same program.
    fn line_removal(&self, source: &str, line_start: usize) -> (Range<usize>, &'static str) {
        let bytes = source.as_bytes();
        let text_end = (self.comment.end as usize..bytes.len())
            .find(|&i| matches!(bytes[i], b'\r' | b'\n'))
            .unwrap_or(bytes.len());
        let before = &source[..line_start];
        let continued_break = ["\r\n", "\n", "\r"].into_iter().find(|brk| {
            before
                .strip_suffix(brk)
                .is_some_and(|line| line.ends_with('\\'))
        });
        if continued_break.is_none() && self.line > 2 {
            let line_end = (text_end..bytes.len())
                .find(|&i| heki_ast::ends_line(bytes, i))
                .map_or(bytes.len(), |i| i + 1);
            return (line_start..line_end, "");
        }
        // The last line of the file has no break of its own; after `\` it gets one, since `\`
        // right before the end of the file does not parse.
        let ends_file = text_end == bytes.len();
        let replacement = continued_break.filter(|_| ends_file).unwrap_or_default();
        (line_start..text_end, replacement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule names these tests use, as the rule table would answer.
    fn names_a_rule(word: &str) -> bool {
        ["async-blocking-call", "write-owner-violation"]
            .iter()
            .any(|name| word.eq_ignore_ascii_case(name))
    }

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

    #[test]
    fn leaving_codes_out_keeps_the_others_and_the_rest_of_the_comment() {
        for (src, unused, fixed) in [
            ("x = 1  # heki: ignore[EFF101]\n", &[0][..], "x = 1\n"),
            (
                "x = 1  # heki: ignore[EFF101 , MUT201]\n",
                &[0],
                "x = 1  # heki: ignore[MUT201]\n",
            ),
            (
                "x = 1  # noqa: EFF101, F401\n",
                &[0],
                "x = 1  # noqa: F401\n",
            ),
            ("x = 1  # NOQA:EFF101 F401\n", &[0], "x = 1  # NOQA:F401\n"),
            (
                "x = 1  # type: ignore  # heki: ignore[EFF101]\n",
                &[0],
                "x = 1  # type: ignore\n",
            ),
            (
                "x = 1  # heki: ignore[EFF101]  # type: ignore\n",
                &[0],
                "x = 1  # type: ignore\n",
            ),
            (
                "x = 1  # heki: ignore[EFF101] slow on purpose\n",
                &[0],
                "x = 1\n",
            ),
            (
                "a = 1\nb = 2\n    # noqa: EFF101\nc = 3\n",
                &[0],
                "a = 1\nb = 2\nc = 3\n",
            ),
            ("x = 1  # heki: ignore[EFF101]", &[0], "x = 1"),
            ("x = 1 # heki: ignore[EFF101]\r\n", &[0], "x = 1\r\n"),
            (
                "x = 1  # noqa: F401, EFF101 kept for side effects\n",
                &[1],
                "x = 1  # noqa: F401 kept for side effects\n",
            ),
            (
                "x = 1  # noqa: EFF101, F401 re-export\n",
                &[0],
                "x = 1  # noqa: F401 re-export\n",
            ),
            (
                "x = 1  # noqa: F401 EFF101 E501,because\n",
                &[1],
                "x = 1  # noqa: F401, E501,because\n",
            ),
            (
                "x = 1  # noqa: async-blocking-call, F401 kept\n",
                &[0],
                "x = 1  # noqa: F401 kept\n",
            ),
            (
                "x = 1  # noqa: EFF101 kept for side effects\n",
                &[0],
                "x = 1\n",
            ),
            (
                "x = 1  # noqa: EFF101 kept  # type: ignore\n",
                &[0],
                "x = 1  # type: ignore\n",
            ),
            (
                "x = 1  # type: ignore  # noqa:EFF101,because\n",
                &[0],
                "x = 1  # type: ignore\n",
            ),
            (
                "x = 1  # noqa : EFF101, F401 kept\n",
                &[0],
                "x = 1  # noqa : F401 kept\n",
            ),
            (
                "x = 1  # NOQA\t:EFF101 kept  # type: ignore\n",
                &[0],
                "x = 1  # type: ignore\n",
            ),
        ] {
            let ignores = InlineIgnores::from_comments(src, &comments(src), names_a_rule);
            assert_eq!(ignores.suppressions().len(), 1, "{src:?}");
            let edit = ignores.suppressions()[0].without(src, unused);
            let mut out = src.to_owned();
            out.replace_range(
                edit.span.start as usize..edit.span.end as usize,
                &edit.replacement,
            );
            assert_eq!(out, fixed, "{src:?}");
        }
    }

    #[test]
    fn a_comment_line_keeps_its_break_after_a_continued_line_and_on_the_first_two_lines() {
        for (src, fixed) in [
            (
                "x = 1 \\\n# heki: ignore[EFF101]\n+ 2\n",
                "x = 1 \\\n\n+ 2\n",
            ),
            (
                "x = 1 \\\r\n    # heki: ignore[EFF101]\r\n+ 2\r\n",
                "x = 1 \\\r\n\r\n+ 2\r\n",
            ),
            ("x = 1 \\\n# heki: ignore[EFF101]\n", "x = 1 \\\n\n"),
            ("x = 1 \\\n# heki: ignore[EFF101]", "x = 1 \\\n\n"),
            ("x = 1 \\\r\n# heki: ignore[EFF101]", "x = 1 \\\r\n\r\n"),
            (
                "x = 1 \\\n\n# heki: ignore[EFF101]\n+ 2\n",
                "x = 1 \\\n\n+ 2\n",
            ),
            ("# heki: ignore[EFF101]\nx = 1\n", "\nx = 1\n"),
            ("#\n# heki: ignore[EFF101]\nx = 1\n", "#\n\nx = 1\n"),
            ("# heki: ignore[EFF101]", ""),
        ] {
            let ignores = InlineIgnores::from_comments(src, &comments(src), names_a_rule);
            let edit = ignores.suppressions()[0].without(src, &[0]);
            let mut out = src.to_owned();
            out.replace_range(
                edit.span.start as usize..edit.span.end as usize,
                &edit.replacement,
            );
            assert_eq!(out, fixed, "{src:?}");
        }
    }

    #[test]
    fn codes_written_together_are_read_one_by_one() {
        for (word, parts) in [
            ("F401", &["F401"][..]),
            ("F401F841", &["F401", "F841"]),
            ("PLR0913E501", &["PLR0913", "E501"]),
            ("async-blocking-call", &["async-blocking-call"]),
            ("F401f", &["F401f"]),
            ("*", &["*"]),
        ] {
            assert_eq!(ruff_code_parts(word).collect::<Vec<_>>(), parts, "{word}");
        }
    }

    #[test]
    fn a_comment_may_hold_suppressions_of_both_forms() {
        let src = "x = 1  # heki: ignore[EFF101]  # noqa: F401, MUT201\n";
        let ignores = InlineIgnores::from_comments(src, &comments(src), names_a_rule);
        let forms: Vec<_> = ignores
            .suppressions()
            .iter()
            .map(|s| (s.form, s.codes.join(",")))
            .collect();
        assert_eq!(
            forms,
            [
                (SuppressionForm::Heki, "EFF101".to_owned()),
                (SuppressionForm::Noqa, "F401,MUT201".to_owned())
            ]
        );
        let at: Vec<usize> = ignores
            .suppressing(1, "MUT201", "write-owner-violation")
            .collect();
        assert_eq!(at, [1]);
    }
}
