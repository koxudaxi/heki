//! The Stop hook `heki init --hook claude-code` writes, the one of "A Stop hook for Claude Code" in
//! `docs/coding-agents.md`: a script, and its entry in the settings of the project.

use super::{Plan, TextFile, read_text, workflow};
use crate::check::shown_path;
use crate::since::git_output;
use anyhow::Result;
use heki_env::{Docs, Problem};
use heki_rules::recommend::option_arg;
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::path::Path;

const SCRIPT_FILE: &str = ".claude/hooks/heki-stop.sh";
const SETTINGS_FILE: &str = ".claude/settings.json";
/// Settings that hold the entry alone, each line indented by two spaces a level.
const SETTINGS: &str = include_str!("../../templates/settings.json");

/// Adds the script to `plan`, and its entry to the settings, which keep everything they hold.
pub(super) fn add(plan: &mut Plan, force: bool) -> Result<()> {
    let base = default_branch(&plan.root);
    if base.is_none() {
        plan.notes.push("The Stop hook checks the whole project: this clone knows no default branch of `origin` to compare with. Once it does, `heki init --force --hook claude-code` writes a hook that shows only what a change adds.".to_owned());
    }
    let (_, folder) = workflow::repository(&plan.root);
    if !folder.is_empty() {
        plan.notes.push(format!("Claude Code reads the settings of the folder it is started in: start it in {folder} for the Stop hook to run."));
    }
    // The baseline needs no option: `--locked-config` reads the one `base` has.
    let arguments = base.map_or_else(
        || "check".to_owned(),
        |base| format!("check {} --locked-config", option_arg("--since", &base)),
    );
    let script = include_str!("../../templates/heki-stop.sh")
        .replace("{version}", env!("CARGO_PKG_VERSION"))
        .replace("{arguments}", &arguments);
    let path = plan.root.join(SCRIPT_FILE);
    plan.script = Some(path.clone());
    plan.add_file(path, script, force)?;
    let path = plan.root.join(SETTINGS_FILE);
    if !path.exists() {
        return plan.add_file(path, SETTINGS.to_owned(), force);
    }
    let old = read_text(&path)?;
    match with_entry(&old) {
        Ok(None) => plan.kept.push((path, "registers the Stop hook already")),
        Ok(Some(new)) => plan.texts.push(TextFile {
            path,
            old: Some(old),
            new,
        }),
        Err(error) => plan.problems.push(unregistered(&path, &error)),
    }
    Ok(())
}

/// The default branch of `origin` as this clone knows it (`origin/main`): the one the remote
/// names, else its `main` or `master`.
fn default_branch(root: &Path) -> Option<String> {
    // Git lists the refs by name, `HEAD` first, which alone stands for another ref.
    let args = [
        "for-each-ref",
        "--count=1",
        "--format=%(symref:short) %(refname:short)",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
    ];
    let refs = String::from_utf8(git_output(root, &args).ok()?.stdout).ok()?;
    refs.split_whitespace().next().map(str::to_owned)
}

/// The lines of [`SETTINGS`] that go into an object or a list `level` levels deep in it.
fn entry(level: usize) -> Vec<&'static str> {
    let lines: Vec<&str> = SETTINGS.lines().collect();
    lines[level..lines.len() - level].to_vec()
}

/// The settings `text` with the entry at the end of the innermost of `hooks.Stop`, `hooks` and
/// the file that is there, `None` when it holds the entry. The entry goes into the text, with the
/// indentation of the file: the rest stays as people laid it out.
fn with_entry(text: &str) -> serde_json::Result<Option<String>> {
    let (mut around, mut level) = (text.trim(), 1);
    for key in ["hooks", "Stop"] {
        let members: BTreeMap<String, &RawValue> = serde_json::from_str(around)?;
        let Some(value) = members.get(key) else { break };
        (around, level) = (value.get(), level + 1);
    }
    if level == 3 {
        serde_json::from_str::<Vec<&RawValue>>(around)?;
        if around.contains(SCRIPT_FILE) {
            return Ok(None);
        }
    }
    // `around` is a slice of `text`, from its opening bracket to its closing one.
    let start = around.as_ptr().addr() - text.as_ptr().addr();
    let (before, after) = text.split_at(start + around.len() - 1);
    let indentation = |line: &str| line[..line.len() - line.trim_start().len()].to_owned();
    let outer = indentation(before.rsplit('\n').next().unwrap_or_default());
    let unit = (text.lines().map(indentation))
        .find(|spaces| !spaces.is_empty())
        .unwrap_or_else(|| "  ".to_owned());
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut new = before.trim_end().to_owned();
    if new.len() > start + 1 {
        new.push(',');
    }
    for line in entry(level) {
        let inner = unit.repeat(indentation(line).len() / 2 + 1 - level);
        new.extend([newline, &outer, &inner, line.trim_start()]);
    }
    new.extend([newline, &outer, after]);
    Ok(Some(new))
}

/// The settings at `path` cannot take the entry, and stay as they are.
fn unregistered(path: &Path, error: &serde_json::Error) -> Problem {
    let why = if error.is_data() {
        "`hooks` is no object with a `Stop` list, as Claude Code reads it".to_owned()
    } else {
        format!("the file is not valid JSON ({error})")
    };
    let entry: Vec<&str> = entry(3).iter().map(|line| line.trim_start()).collect();
    Problem::new(format!("the Stop hook is not registered: {why}"))
        .at_file(&shown_path(path))
        .help(format!("repair the file and run `heki init --hook claude-code` again, or add this to the `Stop` list of its `hooks`: {}", entry.join(" ")))
        .docs(Docs::StopHook)
}
