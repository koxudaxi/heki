//! The colors of the text output (`full`, `concise`, and `--diff`): Ruff's, from the styles of its
//! diagnostic renderer.

use anstyle::{AnsiColor, Style};
use heki_env::Severity;
use std::fmt;

/// The style of each part of the text output. Every style of [`Stylesheet::plain`] is empty and
/// writes nothing, so its output is the text alone.
#[derive(Debug, Clone, Copy)]
pub struct Stylesheet {
    pub(crate) path: Style,
    /// The `:` after a path, its line, and its column.
    pub(crate) separator: Style,
    pub(crate) rule_code: Style,
    pub(crate) error: Style,
    pub(crate) warning: Style,
    /// The line numbers and the `|` and `=` of a source frame.
    pub(crate) gutter: Style,
    pub(crate) related: Style,
    pub(crate) help: Style,
    /// Removed lines of a diff and its `---` file.
    pub(crate) deletion: Style,
    /// Added lines of a diff and its `+++` file.
    pub(crate) insertion: Style,
    /// The title of a part of a summary or a report (`heki recommend`'s sections).
    pub(crate) heading: Style,
    /// What a reader may skip: a note, and the command and page beside a rule code.
    pub(crate) dim: Style,
}

impl Stylesheet {
    pub const fn plain() -> Self {
        let none = Style::new();
        Self {
            path: none,
            separator: none,
            rule_code: none,
            error: none,
            warning: none,
            gutter: none,
            related: none,
            help: none,
            deletion: none,
            insertion: none,
            heading: none,
            dim: none,
        }
    }

    /// Ruff's colors: a related location takes the style Ruff gives a sub-diagnostic's `info`.
    pub const fn styled() -> Self {
        let bright_blue = AnsiColor::BrightBlue.on_default().bold();
        Self {
            path: Style::new().bold(),
            separator: AnsiColor::Cyan.on_default(),
            rule_code: AnsiColor::Red.on_default().bold(),
            error: AnsiColor::BrightRed.on_default().bold(),
            warning: AnsiColor::Yellow.on_default().bold(),
            gutter: bright_blue,
            related: bright_blue,
            help: AnsiColor::BrightCyan.on_default().bold(),
            deletion: AnsiColor::Red.on_default(),
            insertion: AnsiColor::Green.on_default(),
            heading: Style::new().bold(),
            dim: Style::new().dimmed(),
        }
    }

    /// The style of a report's severity and of its caret.
    pub(crate) const fn severity(&self, severity: Severity) -> Style {
        match severity {
            Severity::Error => self.error,
            Severity::Warning => self.warning,
        }
    }

    /// Whether every style is empty, as in [`Stylesheet::plain`].
    pub fn is_plain(&self) -> bool {
        [
            self.path,
            self.separator,
            self.rule_code,
            self.error,
            self.warning,
            self.gutter,
            self.related,
            self.help,
            self.deletion,
            self.insertion,
            self.heading,
            self.dim,
        ]
        .iter()
        .all(|s| s.is_plain())
    }

    /// `text` as a title: a section of `heki recommend`, the count line of a summary.
    pub fn heading<T: fmt::Display>(&self, text: T) -> impl fmt::Display {
        paint(self.heading, text)
    }

    /// `text` as a rule code is in a report.
    pub fn rule_code<T: fmt::Display>(&self, text: T) -> impl fmt::Display {
        paint(self.rule_code, text)
    }

    /// `text` as what to do next, in the style of a report's `help`: a command to run.
    pub fn command<T: fmt::Display>(&self, text: T) -> impl fmt::Display {
        paint(self.help, text)
    }

    /// `text` as a number in the gutter of a source frame: the number of a numbered line.
    pub fn number<T: fmt::Display>(&self, text: T) -> impl fmt::Display {
        paint(self.gutter, text)
    }

    /// `text` dimmed, as a note a reader may skip.
    pub fn dim<T: fmt::Display>(&self, text: T) -> impl fmt::Display {
        paint(self.dim, text)
    }

    /// The count part of a summary line: `1 error(s)`, `2 warning(s)`, joined by `sep`, each in
    /// the color of its severity, a severity without reports left out.
    pub fn severity_counts(&self, errors: usize, warnings: usize, sep: &str) -> String {
        [(Severity::Error, errors), (Severity::Warning, warnings)]
            .into_iter()
            .filter(|&(_, n)| n > 0)
            .map(|(severity, n)| {
                let text = format!("{n} {}(s)", severity.word());
                paint(self.severity(severity), text).to_string()
            })
            .collect::<Vec<_>>()
            .join(sep)
    }

    /// `rows` as aligned lines: each column as wide as its widest cell, two spaces between
    /// columns, a column no row fills left out, a count right-aligned, and no padding after a
    /// row's last cell.
    pub fn rows(&self, rows: &[Vec<(Cell, String)>]) -> Vec<String> {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|c| {
                (rows.iter().filter_map(|r| r.get(c)))
                    .map(|(_, text)| text.chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        (rows.iter())
            .map(|row| {
                let cells: Vec<String> = (row.iter().zip(&widths).enumerate())
                    .filter(|(_, (_, width))| **width > 0)
                    .map(|(i, ((cell, text), &width))| {
                        let pad = " ".repeat(width - text.chars().count());
                        let painted = self.cell(*cell, text);
                        match cell {
                            Cell::Count => format!("{pad}{painted}"),
                            _ if i + 1 == row.len() => painted,
                            _ => format!("{painted}{pad}"),
                        }
                    })
                    .collect();
                cells.join("  ")
            })
            .collect()
    }

    /// `text` in the style of a cell of kind `cell`.
    fn cell(&self, cell: Cell, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let style = match cell {
            Cell::Plain | Cell::Count => Style::new(),
            Cell::RuleCode => self.rule_code,
            Cell::Severity(severity) => self.severity(severity),
            Cell::Dim => self.dim,
            Cell::Heading => self.heading,
            Cell::Location => {
                // `path:line:column`, `path:line` or a path: the path may hold a `:` itself.
                let mut parts = text.rsplitn(3, ':').collect::<Vec<_>>();
                parts.reverse();
                let numeric = |s: &&&str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                let numbers = parts.iter().skip(1).rev().take_while(numeric).count();
                let split = parts.len() - numbers;
                let separator = paint(self.separator, ':').to_string();
                let path = paint(self.path, parts[..split].join(":")).to_string();
                let tail: String = (parts[split..].iter())
                    .map(|n| format!("{separator}{n}"))
                    .collect();
                return format!("{path}{tail}");
            }
        };
        paint(style, text).to_string()
    }

    /// `text` with each span between backticks (`` `heki check` ``, `` `--force` ``) in the style of
    /// [`Stylesheet::command`], the backticks kept: a line that names what to run or pass.
    pub fn code_spans(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut parts = text.split('`');
        out.push_str(parts.next().unwrap_or_default());
        let mut parts = parts.peekable();
        while let Some(code) = parts.next() {
            match parts.next() {
                Some(rest) => {
                    out.push_str(&paint(self.help, format_args!("`{code}`")).to_string());
                    out.push_str(rest);
                }
                // An unpaired backtick and the text after it stay as they are.
                None => {
                    out.push('`');
                    out.push_str(code);
                }
            }
        }
        out
    }

    /// A Markdown text (a rule's page, a section of the changelog) with each heading line in
    /// the style of [`Stylesheet::heading`]; a line in a fenced code block is no heading.
    pub fn markdown(&self, text: &str) -> String {
        let mut fenced = false;
        let lines = text.split_inclusive('\n').map(|line| {
            if line.starts_with("```") {
                fenced = !fenced;
            }
            if fenced || !line.starts_with('#') {
                return line.to_owned();
            }
            let body = line.trim_end_matches('\n');
            format!("{}{}", paint(self.heading, body), &line[body.len()..])
        });
        lines.collect()
    }

    /// The styles `--help` takes from this stylesheet: its section titles as a heading, the
    /// commands and options as a command to run, the placeholders in the cyan of a location's
    /// `:`, an error and a rejected value in the colors of the severities, a link dimmed.
    pub const fn help_palette(&self) -> HelpPalette {
        HelpPalette {
            header: self.heading,
            literal: self.help,
            placeholder: self.separator,
            link: self.dim,
            error: self.error,
            invalid: self.warning,
        }
    }

    /// `path` as a report's location writes it.
    pub fn path_text<T: fmt::Display>(&self, path: T) -> impl fmt::Display {
        paint(self.path, path)
    }

    /// `path:line`, as a report's location without its column.
    pub fn path_line<'a>(&self, path: &'a str, line: u32) -> impl fmt::Display + 'a {
        let (path_style, separator) = (self.path, paint(self.separator, ':'));
        fmt::from_fn(move |f| write!(f, "{}{separator}{line}", paint(path_style, path)))
    }

    /// `path:line:column:`, as every text output starts a location.
    pub(crate) fn location<'a>(
        &self,
        path: &'a str,
        line: u32,
        column: u32,
    ) -> impl fmt::Display + 'a {
        let (path_style, separator) = (self.path, paint(self.separator, ':'));
        fmt::from_fn(move |f| {
            write!(
                f,
                "{}{separator}{line}{separator}{column}{separator}",
                paint(path_style, path)
            )
        })
    }
}

/// The styles of the parts of `--help` (`Stylesheet::help_palette`), which the command line
/// parser takes.
#[derive(Debug, Clone, Copy)]
pub struct HelpPalette {
    /// The section titles (`Usage:`, `Options:`) and the usage line.
    pub header: Style,
    /// A command, an option, a value that is valid.
    pub literal: Style,
    /// A placeholder (`<PATHS>`, `WHEN`).
    pub placeholder: Style,
    /// The page of the documentation a help names.
    pub link: Style,
    /// The `error:` of a wrong command line.
    pub error: Style,
    /// The value a wrong command line gives.
    pub invalid: Style,
}

/// The kind of a cell of [`Stylesheet::rows`], which decides its style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Plain,
    /// The title of a column, in the first row.
    Heading,
    RuleCode,
    /// A severity word, in the color of a report's severity.
    Severity(Severity),
    /// A command or a page beside the cell a row is about.
    Dim,
    /// A number, right-aligned.
    Count,
    /// `path:line:column` (or `path:line`) as a report's location writes it, without the last
    /// `:`.
    Location,
}

/// `text` between the code of `style` and its reset; the text alone when `style` is empty.
pub(crate) fn paint<T: fmt::Display>(style: Style, text: T) -> impl fmt::Display {
    fmt::from_fn(move |f| write!(f, "{style}{text}{style:#}"))
}

/// Terminal columns a character takes: none for combining marks and zero-width characters,
/// two for East Asian wide and fullwidth characters and emoji, else one.
pub(crate) fn display_width(c: char) -> usize {
    const ZERO: &[(u32, u32)] = &[
        (0x0300, 0x036F),
        (0x0483, 0x0489),
        (0x0591, 0x05BD),
        (0x0610, 0x061A),
        (0x064B, 0x065F),
        (0x1AB0, 0x1AFF),
        (0x1DC0, 0x1DFF),
        (0x200B, 0x200F),
        (0x20D0, 0x20FF),
        (0xFE00, 0xFE0F),
        (0xFE20, 0xFE2F),
    ];
    const WIDE: &[(u32, u32)] = &[
        (0x1100, 0x115F),
        (0x2E80, 0x303E),
        (0x3041, 0x33FF),
        (0x3400, 0x4DBF),
        (0x4E00, 0x9FFF),
        (0xA000, 0xA4CF),
        (0xAC00, 0xD7A3),
        (0xF900, 0xFAFF),
        (0xFE30, 0xFE4F),
        (0xFF00, 0xFF60),
        (0xFFE0, 0xFFE6),
        (0x1F300, 0x1F64F),
        (0x1F900, 0x1F9FF),
        (0x20000, 0x2FFFD),
        (0x30000, 0x3FFFD),
    ];
    let within = |ranges: &[(u32, u32)]| {
        ranges
            .iter()
            .any(|&(lo, hi)| (lo..=hi).contains(&(c as u32)))
    };
    if within(ZERO) {
        0
    } else if within(WIDE) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::Stylesheet;

    const COMMAND: &str = "\x1b[1m\x1b[96m";
    const BOLD: &str = "\x1b[1m";
    const RESET: &str = "\x1b[0m";

    #[test]
    fn code_spans_paints_each_pair_and_keeps_an_unpaired_backtick() {
        let styled = Stylesheet::styled();
        assert_eq!(
            styled.code_spans("run `heki check` on a`b.py"),
            format!("run {COMMAND}`heki check`{RESET} on a`b.py")
        );
        assert_eq!(styled.code_spans("no code"), "no code");
        let plain = Stylesheet::plain();
        for text in ["run `heki check` on a`b.py", "`a` and `b`", "`"] {
            assert_eq!(plain.code_spans(text), text);
        }
    }

    #[test]
    fn markdown_bolds_the_headings_outside_fenced_code() {
        let text = "# Title\n\ntext\n```python\n# a comment\n```\n## Next\nend";
        assert_eq!(
            Stylesheet::styled().markdown(text),
            format!(
                "{BOLD}# Title{RESET}\n\ntext\n```python\n# a comment\n```\n{BOLD}## Next{RESET}\nend"
            )
        );
        assert_eq!(Stylesheet::plain().markdown(text), text);
    }
}
