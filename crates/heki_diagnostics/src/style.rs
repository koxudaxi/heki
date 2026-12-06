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

    /// `text` in the style of a report's severity: a count of errors or of warnings.
    pub fn severe<T: fmt::Display>(&self, severity: Severity, text: T) -> impl fmt::Display {
        paint(self.severity(severity), text)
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

    /// The count part of a summary line: `1 error(s), 2 warning(s)`, each in the color of its
    /// severity, a severity without reports left out.
    pub fn severity_counts(&self, errors: usize, warnings: usize) -> String {
        [(Severity::Error, errors), (Severity::Warning, warnings)]
            .into_iter()
            .filter(|&(_, n)| n > 0)
            .map(|(severity, n)| {
                let text = format!("{n} {}(s)", severity.word());
                paint(self.severity(severity), text).to_string()
            })
            .collect::<Vec<_>>()
            .join(", ")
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

/// The kind of a cell of [`Stylesheet::rows`], which decides its style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Plain,
    RuleCode,
    /// A command or a page beside the cell a row is about.
    Dim,
    /// The title of a column.
    Heading,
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
