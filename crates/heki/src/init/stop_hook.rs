//! The Stop hook `heki init --hook claude-code` writes, the one of "A Stop hook for Claude Code" in
//! `docs/coding-agents.md`: a script, and its entry in the settings of the project.

use super::{Plan, TextFile, read_text, workflow};
use crate::check::{shown_bytes, shown_path, shown_text};
use crate::since::git_output;
use anyhow::Result;
use heki_diagnostics::{Stylesheet, unified_diff};
use heki_env::{Docs, Problem};
use heki_rules::recommend::option_arg;
use serde_json::value::{RawValue, Value};
use std::collections::BTreeMap;
use std::iter;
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
    let root = plan.root.clone();
    let (script_path, path) = (
        plan.place(&root, SCRIPT_FILE)?,
        plan.place(&root, SETTINGS_FILE)?,
    );
    plan.script = Some(script_path.clone());
    plan.add_file(script_path, script, force)?;
    if !path.exists() {
        return plan.add_file(path, SETTINGS.to_owned(), force);
    }
    let old = read_text(&path)?;
    match with_entry(&old, &root) {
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

/// The diff of the script `f`, with the header `git apply` takes the permission to run it from,
/// which is all of it when the text stays.
pub(super) fn script_diff(f: &TextFile, styles: &Stylesheet) -> Vec<u8> {
    let old = f.old.as_deref().unwrap_or_default();
    let diff = unified_diff(&shown_bytes(&f.path), old, &f.new, styles);
    if heki_ast::may_run(&f.path) {
        return diff;
    }
    let (modes, replaced) = match f.old {
        Some(_) => ("old mode 100644\nnew mode 100755\n", 0),
        None => ("new file mode 100755\n--- /dev/null\n", 1),
    };
    let name = shown_text(&f.path);
    let header = format!("diff --git a/{name} b/{name}\n{modes}");
    let lines = diff.split_inclusive(|byte| *byte == b'\n').skip(replaced);
    let parts: Vec<&[u8]> = iter::once(header.as_bytes()).chain(lines).collect();
    parts.concat()
}

/// The default branch of `origin` as this clone knows it (`origin/main`): the one the remote
/// names, else its `main` or `master`.
fn default_branch(root: &Path) -> Option<String> {
    let names = ["HEAD", "main", "master"].map(|name| format!("refs/remotes/origin/{name}"));
    let format =
        "--format=%(refname) %(if)%(symref)%(then)%(symref:short)%(else)%(refname:short)%(end)";
    let args = ["for-each-ref", format, &names[0], &names[1], &names[2]];
    let refs = String::from_utf8(git_output(root, &args).ok()?.stdout).ok()?;
    // Git lists the refs by name, `HEAD` first, and those below each name too (`origin/main/x`).
    let mut found = refs.lines().filter_map(|line| line.split_once(' '));
    let (_, branch) = found.find(|(name, _)| names.iter().any(|exact| exact == name))?;
    Some(branch.to_owned())
}

/// The lines of [`SETTINGS`] that go into an object or a list `level` levels deep in it.
fn entry(level: usize) -> Vec<&'static str> {
    let lines: Vec<&str> = SETTINGS.lines().collect();
    lines[level..lines.len() - level].to_vec()
}

/// Whether a word of the shell command `command` is the script of the project at `root`, where
/// Claude Code is started, and not the one of another folder.
fn names_script(command: &str, root: &Path) -> bool {
    let own = ["", ".", "$CLAUDE_PROJECT_DIR", "${CLAUDE_PROJECT_DIR}"].map(Path::new);
    // Paths are compared by their parts, among which a `.` or a second slash is none.
    let is_in = |folder: &Path, text| folder.join(SCRIPT_FILE) == Path::new(text);
    let bare = command.replace(['"', '\''], "");
    let mut words = bare.split(|c: char| c.is_whitespace() || ";&|()".contains(c));
    // The path of the project may hold a space, in quotes.
    command.split(['"', '\'']).any(|text| is_in(root, text))
        || words.any(|word| is_in(root, word) || own.iter().any(|folder| is_in(folder, word)))
}

/// The settings `text` with the entry at the end of the innermost of `hooks.Stop`, `hooks` and
/// the file that is there, `None` when it holds the entry. The entry goes into the text, with the
/// indentation of the file: the rest stays as people laid it out.
fn with_entry(text: &str, root: &Path) -> serde_json::Result<Option<String>> {
    let (mut around, mut level) = (text.trim(), 1);
    for key in ["hooks", "Stop"] {
        let members: BTreeMap<String, &RawValue> = serde_json::from_str(around)?;
        let Some(value) = members.get(key) else { break };
        (around, level) = (value.get(), level + 1);
    }
    if level == 3 {
        let groups: Vec<Value> = serde_json::from_str(around)?;
        let hooks = groups
            .iter()
            .filter_map(|it| it["hooks"].as_array())
            .flatten();
        let mut commands = hooks.filter_map(|hook| hook["command"].as_str());
        if commands.any(|command| names_script(command, root)) {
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
