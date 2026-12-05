//! When heki colors its text output: `--color` (`heki check`, `heki recommend`, and the other
//! commands that print text for a person) as Ruff decides it, for stdout and for the summary heki
//! writes to stderr, how the summary is laid out, and the styles of `--help`. The styles themselves
//! are [`Stylesheet`]'s, one set for every command (docs/development.md, Text
//! output).

use crate::ColorChoice;
use heki_diagnostics::Stylesheet;
use std::io::IsTerminal;

/// The styles of what a command prints to stdout.
pub(crate) fn stdout_styles(choice: ColorChoice) -> Stylesheet {
    styles(choice, std::io::stdout().is_terminal())
}

/// The styles of the summary a command writes to stderr after its output.
pub(crate) fn stderr_styles(choice: ColorChoice) -> Stylesheet {
    styles(choice, std::io::stderr().is_terminal())
}

/// Colored when Ruff colors: `--color always` and `never` decide alone. Otherwise
/// `FORCE_COLOR` (not empty) and `CLICOLOR_FORCE` (not `0`) turn color on, then `NO_COLOR` (set
/// to anything) and `CLICOLOR=0` turn it off, and the stream is colored when it is a terminal.
fn styles(choice: ColorChoice, terminal: bool) -> Stylesheet {
    let var = std::env::var_os;
    let colored = match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            var("FORCE_COLOR").is_some_and(|v| !v.is_empty())
                || var("CLICOLOR_FORCE").is_some_and(|v| v != "0")
                || (var("NO_COLOR").is_none()
                    && var("CLICOLOR").is_none_or(|v| v != "0")
                    && terminal)
        }
    };
    if !colored {
        return Stylesheet::plain();
    }
    // A Windows console shows escape codes as text until virtual terminal processing is on. As
    // in Ruff, a stream that is not a console (color forced into a file or a pipe) is colored
    // although it cannot be switched on.
    let _ = anstyle_query::windows::enable_ansi_colors();
    Stylesheet::styled()
}

/// The styles of `--help` and of a wrong command line, from the stylesheet (cargo and uv
/// color their help in the same way). The parser colors them as `--color auto` decides, from
/// stdout for the help and stderr for an error, so a pipe and `NO_COLOR` get the text alone.
pub(crate) const fn help_styles() -> clap::builder::Styles {
    let palette = Stylesheet::styled().help_palette();
    clap::builder::Styles::styled()
        .header(palette.header)
        .usage(palette.header)
        .literal(palette.literal)
        .placeholder(palette.placeholder)
        .error(palette.error)
        .valid(palette.literal)
        .invalid(palette.invalid)
}

/// One part of the summary of a text run, after a blank line: nothing when it has no line.
pub(crate) fn print_part(lines: impl IntoIterator<Item = String>) {
    let mut lines = lines.into_iter().peekable();
    if lines.peek().is_some() {
        eprintln!();
    }
    for line in lines {
        eprintln!("{line}");
    }
}
