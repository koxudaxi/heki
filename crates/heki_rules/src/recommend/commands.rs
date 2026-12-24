//! The commands the text of `heki recommend` names. Each carries the paths and options of the
//! run, so that it gives what the text says of it.

use super::Analyzed;
use std::borrow::Cow;

/// The options whose value, the next word, is a path or a glob and may start with a `-`.
const VALUE_OPTIONS: [&str; 5] = [
    "--config",
    "--baseline",
    "--snapshot",
    "--python",
    "--only-path",
];

/// The `heki check` command that analyzes and selects as the run did, with `codes` named in
/// `extend-select` when there are any.
pub(super) fn check_command(analyzed: &Analyzed, codes: &[&str]) -> String {
    let mut command = command("check", analyzed, &analyzed.check_options);
    if !codes.is_empty() {
        command.push_str(" --extend-select ");
        command.push_str(&codes.join(","));
    }
    command
}

/// The `heki recommend` command of the run, without the options that choose what it prints
/// (`--all`, `--focus`, `--diff`).
pub fn recommend_command(analyzed: &Analyzed) -> String {
    let options = analyzed.check_options.iter().chain(&analyzed.narrowing);
    command("recommend", analyzed, options)
}

fn command<'a>(
    subcommand: &str,
    analyzed: &Analyzed,
    options: impl IntoIterator<Item = &'a String>,
) -> String {
    let mut command = format!("heki {subcommand}");
    if analyzed.check_paths != ["."] {
        for word in &analyzed.check_paths {
            command.push(' ');
            command.push_str(&command_word(word));
        }
    }
    let mut options = options.into_iter();
    while let Some(word) = options.next() {
        command.push(' ');
        if VALUE_OPTIONS.contains(&word.as_str())
            && let Some(value) = options.next()
        {
            command.push_str(&option_arg(word, value));
        } else {
            command.push_str(&command_word(word));
        }
    }
    command
}

/// A `--flag` and shell-quoted `value`, using `=` when `value` begins with `-` so Clap does not
/// parse it as another option.
pub(super) fn option_arg(flag: &str, value: &str) -> String {
    let quoted = command_word(value);
    if value.starts_with('-') {
        format!("{flag}={quoted}")
    } else {
        format!("{flag} {quoted}")
    }
}

/// `word` as one word of a POSIX shell command: quoted unless it holds only characters no shell
/// reads specially.
fn command_word(word: &str) -> Cow<'_, str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%=,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\\''")).into()
    }
}
