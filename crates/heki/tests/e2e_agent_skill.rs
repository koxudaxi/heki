//! The Agent Skill in `skills/heki/` against the binary and the documentation: its frontmatter
//! follows the Agent Skills format, its body stays within a byte budget, every command and option
//! it and the Coding Agents page name exists, its tables of output fields are the page's, and the
//! skill, the page, and the Claude Code marketplace point at each other. The page's Stop hook
//! script hands a failing run and a run that could not check back to the agent once.

mod common;
#[path = "agent_skill/rules_from_prose.rs"]
mod rules_from_prose;

use common::{Project, heki_command, heki_exe, repo_file, repo_root};
use std::collections::BTreeMap;
use std::path::Path;

const SKILL_DIR: &str = "skills/heki";
const PAGE: &str = "docs/coding-agents.md";
const SITE: &str = "https://heki.koxudaxi.dev/";

/// Every file of the skill, relative to the repository root, with `/` separators.
fn skill_files() -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            let rel = format!("{rel}/{name}");
            if path.is_dir() {
                walk(&path, &rel, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(&repo_root().join(SKILL_DIR), SKILL_DIR, &mut out);
    out.sort();
    out
}

/// The frontmatter and the body of `SKILL.md`.
fn skill() -> (String, String) {
    let text = repo_file(&format!("{SKILL_DIR}/SKILL.md"));
    let rest = text
        .strip_prefix("---\n")
        .expect("SKILL.md starts with its frontmatter");
    let (front, body) = rest.split_once("\n---\n").expect("the frontmatter ends");
    (front.to_owned(), body.to_owned())
}

#[test]
fn the_skill_follows_the_agent_skills_format() {
    let (front, body) = skill();
    let lines: Vec<&str> = front.lines().collect();
    // The name is the directory's: lowercase letters, digits, and hyphens.
    assert!(lines.contains(&"name: heki"), "{front}");
    assert_eq!(Path::new(SKILL_DIR).file_name().unwrap(), "heki");
    assert!(lines.contains(&"license: MIT"), "{front}");
    assert!(
        front.contains("\nmetadata:\n  status: experimental"),
        "{front}"
    );
    // A folded description: the indented lines below `description: >`, 1 to 1024 characters.
    let start = lines.iter().position(|l| *l == "description: >").unwrap();
    let description: Vec<&str> = lines[start + 1..]
        .iter()
        .take_while(|l| l.starts_with("  "))
        .map(|l| l.trim())
        .collect();
    let description = description.join(" ");
    assert!(
        (1..=1024).contains(&description.chars().count()),
        "{description}"
    );
    // heki is the check at the end of a change: one whole-project run, no step while editing.
    assert!(
        description.contains("run `heki check` once at the project root and fix what makes it"),
        "{description}"
    );
    assert!(!description.contains("--touched"), "{description}");
    // The check reads the text output, which marks the heuristic reports.
    assert!(!description.contains("--output-format"), "{description}");
    // Every top-level key is one the format defines.
    for line in lines.iter().filter(|l| !l.starts_with(' ')) {
        let key = line.split(':').next().unwrap();
        assert!(
            [
                "name",
                "description",
                "license",
                "compatibility",
                "metadata",
                "allowed-tools"
            ]
            .contains(&key),
            "{line}"
        );
    }
    // An agent reads the body each time the skill runs: it holds what a finished change needs, and
    // the rest is in `references/`.
    assert!(body.len() <= 2_300, "{} bytes", body.len());
}

/// The commands of `text`: each inline code span, and each line of a fenced block.
fn code_segments(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            out.push(line.trim().to_owned());
        } else {
            out.extend(line.split('`').skip(1).step_by(2).map(str::to_owned));
        }
    }
    out
}

/// `(command, option)` for each `--option` of a `heki` command in `segment`: `heki` is its first
/// word, or follows `$`, `uvx`, or `run` (`uv run heki`); the command is the words before the
/// first option (`skill install`, or `check src`, whose `--help` is `check`'s), `""` for an option
/// of `heki` itself. A pipe or `&&` ends the command.
fn named_options(segment: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = segment.split_whitespace().collect();
    let Some(at) = words
        .iter()
        .enumerate()
        .position(|(i, w)| *w == "heki" && (i == 0 || ["$", "uvx", "run"].contains(&words[i - 1])))
    else {
        return Vec::new();
    };
    let rest = &words[at + 1..];
    let command = rest
        .iter()
        .take_while(|w| !w.starts_with('-') && !["|", "&&", ";"].contains(w))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    rest.iter()
        .take_while(|w| !["|", "&&", ";"].contains(w))
        .filter(|w| w.starts_with("--") && w.len() > 2)
        .map(|w| {
            let option = w.trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
            (command.to_owned(), option.to_owned())
        })
        .collect()
}

#[test]
fn every_command_and_option_the_skill_and_the_page_name_exists() {
    let p = Project::new("skill_options");
    let mut help: BTreeMap<String, String> = BTreeMap::new();
    let mut checked = 0;
    for file in skill_files().into_iter().chain([PAGE.to_owned()]) {
        for segment in code_segments(&repo_file(&file)) {
            for (command, option) in named_options(&segment) {
                let text = help.entry(command.clone()).or_insert_with(|| {
                    let args: Vec<&str> = command.split_whitespace().chain(["--help"]).collect();
                    let (code, out, err) = p.heki(&args);
                    assert_eq!(code, 0, "{file}: `heki {command}` is no command: {err}");
                    out
                });
                assert!(
                    text.contains(&format!("{option} ")) || text.contains(&format!("{option}\n")),
                    "{file}: `heki {command}` has no option `{option}` (in `{segment}`)"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 20, "{checked}");
    assert!(help.contains_key("check") && help.contains_key("skill install"));
}

/// The rows of the first table after `marker` in `text`.
fn table_after(text: &str, marker: &str) -> Vec<String> {
    let start = text.find(marker).unwrap_or_else(|| panic!("no `{marker}`"));
    text[start..]
        .lines()
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .map(str::to_owned)
        .collect()
}

/// The skill says what the fields answer, and leaves their description to the page and the schema.
#[test]
fn every_output_field_the_skill_names_is_in_a_table_of_the_page() {
    let page = repo_file(PAGE);
    let output = repo_file(&format!("{SKILL_DIR}/references/output.md"));
    assert!(!output.contains("\n|"), "{output}");
    for (heading, marker, least) in [
        (
            "## `heki check --output-format json`",
            "Each diagnostic has:",
            8,
        ),
        (
            "## `heki inspect <function> --output-format json`",
            "## What a function does: `heki inspect`",
            10,
        ),
    ] {
        let table = table_after(&page, marker).join("\n");
        let (_, section) = output.split_once(heading).unwrap();
        let section = section.split("\n## ").next().unwrap();
        let is_name = |c: char| c.is_ascii_lowercase() || c == '_';
        let fields: Vec<&str> = (section.split('`').skip(1).step_by(2))
            .filter(|span| span.chars().all(is_name))
            .collect();
        assert!(fields.len() >= least, "{heading}: {fields:?}");
        for field in fields {
            assert!(table.contains(&format!("`{field}`")), "{heading}: {field}");
        }
    }
}

/// The heading anchors of a Markdown page, as the site writes them.
fn anchors(page: &str) -> Vec<String> {
    page.lines()
        .filter_map(|l| l.strip_prefix('#'))
        .map(|heading| {
            let words: String = heading
                .trim_start_matches('#')
                .trim()
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                .collect();
            words.split_whitespace().collect::<Vec<_>>().join("-")
        })
        .collect()
}

/// Every link target of a Markdown text: `[text](target)` and `<https://...>`.
fn link_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, _) in text.match_indices("](") {
        let rest = &text[i + 2..];
        out.push(rest[..rest.find(')').unwrap()].to_owned());
    }
    for (i, _) in text.match_indices("<https://") {
        let rest = &text[i + 1..];
        out.push(rest[..rest.find('>').unwrap()].to_owned());
    }
    out
}

#[test]
fn the_skill_the_page_and_the_marketplace_point_at_each_other() {
    let page = repo_file(PAGE);
    assert!(
        page.contains("https://github.com/koxudaxi/heki/tree/main/skills/heki"),
        "the page links the skill"
    );
    for anchor in link_targets(&page)
        .iter()
        .filter_map(|t| t.strip_prefix('#'))
    {
        assert!(
            anchors(&page).iter().any(|a| a == anchor),
            "{PAGE}: #{anchor}"
        );
    }

    // The skill links the page, and its links lead to files of the skill or pages of the site.
    let (_, body) = skill();
    assert!(
        body.contains(&format!("{SITE}coding-agents/")),
        "the skill links the page"
    );
    for file in skill_files() {
        let dir = Path::new(&file).parent().unwrap();
        for target in link_targets(&repo_file(&file)) {
            if let Some(path) = target.strip_prefix(SITE) {
                let (page_path, anchor) = path.split_once('#').unwrap_or((path, ""));
                // `coding-agents/` is `coding-agents.md`, `llms.txt` itself.
                let doc = page_path
                    .strip_suffix('/')
                    .map_or_else(|| page_path.to_owned(), |name| format!("{name}.md"));
                let text = repo_file(&format!("docs/{doc}"));
                assert!(
                    anchor.is_empty() || anchors(&text).iter().any(|a| a == anchor),
                    "{file}: {target}"
                );
            } else if !target.starts_with("https://") {
                assert!(
                    repo_root().join(dir).join(&target).is_file(),
                    "{file}: {target}"
                );
            }
        }
    }

    // The Claude Code marketplace installs this directory as the plugin `heki`.
    let marketplace: serde_json::Value =
        serde_json::from_str(&repo_file(".claude-plugin/marketplace.json")).unwrap();
    assert_eq!(marketplace["name"], "heki");
    let plugins = marketplace["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 1);
    assert_eq!(
        (&plugins[0]["name"], &plugins[0]["source"]),
        (
            &serde_json::json!("heki"),
            &serde_json::json!(format!("./{SKILL_DIR}"))
        )
    );
}

/// The protocol for drafting contracts and the upkeep pass are installed with the skill, linked
/// from `SKILL.md`, and say what keeps agent-drafted contracts valid and what the pass may edit.
#[test]
fn the_contracts_and_upkeep_references_are_linked_and_installed() {
    let (_, body) = skill();
    assert!(
        body.contains("[references/contracts.md](references/contracts.md)"),
        "{body}"
    );
    let reference = repo_file(&format!("{SKILL_DIR}/references/contracts.md"));
    for words in [
        "Keep contracts thin",
        "`MUT103` snapshots",
        "`heki recommend --all`",
        "`heki inspect --imports",
        "fail-on = \"warning\"",
        "--update-baseline",
        "Never add an old or undesired writer",
        "`heki inspect --contracts`: a contract with 0 under Checked and Unresolved guards nothing",
        "A second file\n   would switch the first one off",
        "Break each rule once",
        "Never weaken a wall silently",
    ] {
        assert!(reference.contains(words), "{words}");
    }
    let p = Project::new("skill_contracts_reference");
    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "codex"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        p.read(".agents/skills/heki/references/contracts.md"),
        reference
    );

    assert!(
        body.contains("[references/maintain.md](references/maintain.md), only when a person asks"),
        "{body}"
    );
    let upkeep = repo_file(&format!("{SKILL_DIR}/references/maintain.md"));
    assert!(
        upkeep.contains("\nRun this pass only when a person asks"),
        "{upkeep}"
    );
    for words in [
        "Never edit a Python file",
        "`unmatched-contract-entries`",
        "`unused-allowances = \"warning\"`",
        "heki check --update-baseline",
        "Never delete the baseline",
        "heki check --report-suppressed",
        "- `clean`:",
        "- `changed`:",
        "- `blocked`:",
    ] {
        assert!(upkeep.contains(words), "{words}");
    }
    assert_eq!(p.read(".agents/skills/heki/references/maintain.md"), upkeep);
}

/// Every file below `dir`, relative to it, with its bytes.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            let rel = if rel.is_empty() {
                name.to_owned()
            } else {
                format!("{rel}/{name}")
            };
            if path.is_dir() {
                walk(&path, &rel, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

/// `heki skill install` writes the skill of `skills/heki/`, all of it, where the agent reads
/// skills, and replaces an installed one only when asked.
#[test]
fn the_installer_writes_the_repository_skill_where_the_agent_reads_it() {
    let p = Project::new("skill_install");
    let source = tree(&repo_root().join(SKILL_DIR));
    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "claude-code"]);
    assert_eq!(code, 0, "{stderr}");
    let installed = p.dir.join(".claude/skills/heki");
    // Paths are written with `/` on every platform, as in reports.
    let shown = ".claude/skills/heki";
    assert_eq!(
        stderr,
        format!("Installed the heki Agent Skill (experimental) at {shown}\n")
    );
    assert_eq!(tree(&installed), source);
    // `--color always`: the verb and the path in bold.
    let (code, _, colored) = p.heki(&["skill", "install", "--agent", "codex", "--color", "always"]);
    assert_eq!(code, 0, "{colored}");
    let (bold, reset) = (common::esc::BOLD, common::esc::RESET);
    assert_eq!(
        colored,
        format!(
            "{bold}Installed{reset} the heki Agent Skill (experimental) at {bold}.agents/skills/heki{reset}\n"
        )
    );

    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "claude-code"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!(
            "error: {shown}: the skill is already installed\n  = help: pass `--overwrite` to replace it with the skill of this heki\n  = docs: https://heki.koxudaxi.dev/coding-agents/#install-the-skill\n"
        )
    );
    std::fs::write(installed.join("SKILL.md"), "edited").unwrap();
    std::fs::write(installed.join("extra.md"), "mine").unwrap();
    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "claude-code", "--overwrite"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(tree(&installed), source);
    // Nothing of the staging is left next to the skill.
    let left: Vec<_> = std::fs::read_dir(p.dir.join(".claude/skills"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["heki"]);

    // Codex, for every project: under the home directory.
    let home = p.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let out = common::heki_command()
        .args(["skill", "install", "--agent", "codex", "--scope", "user"])
        .current_dir(&p.dir)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(tree(&home.join(".agents/skills/heki")), source);
}

#[test]
fn the_installer_leaves_what_is_not_a_skill_directory() {
    let p = Project::new("skill_install_errors");
    p.write(".agents/skills/heki", "a file");
    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "codex", "--overwrite"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "error: .agents/skills/heki: a file or a link is where the skill goes\n  = help: remove it, or install the skill with the other `--scope`\n"
        ),
        "{stderr}"
    );
    assert_eq!(p.read(".agents/skills/heki"), "a file");
    // The skills directory cannot be made: `.claude` is a file.
    p.write(".claude", "a file");
    let (code, _, stderr) = p.heki(&["skill", "install", "--agent", "claude-code"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: .claude/skills/heki: cannot write the skill: "),
        "{stderr}"
    );
}

/// `--help` links the documentation and says the exit codes, examples, and the output for
/// programs; `-h` stays short.
#[test]
fn the_long_help_links_the_documentation() {
    let p = Project::new("long_help");
    let (_, long, _) = p.heki(&["--help"]);
    for line in [
        "  Documentation    https://heki.koxudaxi.dev/",
        "  llms.txt         https://heki.koxudaxi.dev/llms.txt",
        "  Agent Skill      https://heki.koxudaxi.dev/coding-agents/#agent-skill-experimental",
        "Exit codes:",
        "  heki check --output-format json",
    ] {
        assert!(long.contains(&format!("{line}\n")), "{line}: {long}");
    }
    let (_, short, _) = p.heki(&["-h"]);
    assert!(!short.contains("Exit codes:"), "{short}");
    for (command, reference) in [
        ("check", "heki-check"),
        ("server", "heki-server"),
        ("rule", "heki-rule"),
        ("snapshot", "heki-snapshot"),
        ("assumptions", "heki-assumptions"),
        ("inspect", "heki-inspect"),
        ("recommend", "heki-recommend"),
        ("init", "heki-init"),
        ("skill install", "heki-skill-install"),
        ("version", "heki-version"),
    ] {
        let args: Vec<&str> = command.split(' ').chain(["--help"]).collect();
        let (code, help, _) = p.heki(&args);
        assert_eq!(code, 0);
        let line =
            format!("  This command     https://heki.koxudaxi.dev/cli-reference/#{reference}\n");
        assert!(help.contains(&line), "{command}: {help}");
        assert!(help.contains("\nExit codes:\n  0  "), "{command}: {help}");
    }
}

/// The Stop hook script of the page, run as Claude Code runs it from a subdirectory. It runs
/// `heki`, or `uvx heki` without one, and without both it says that nothing was checked. A run that
/// fails or that could not check (exit code 1 or 2) goes back to the agent with heki's output,
/// once. A clean run and a hook that is already continuing let the turn end.
#[cfg(unix)]
#[test]
fn the_stop_hook_hands_a_failing_or_broken_run_back_once() {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    let page = repo_file(PAGE);
    let after = page
        .split_once("### A Stop hook for Claude Code")
        .unwrap()
        .1;
    let script = after.split_once("```sh\n").unwrap().1;
    let script = script.split_once("```").unwrap().0;
    let p = Project::new("stop_hook");
    p.write(".claude/hooks/heki-stop.sh", script)
        .write("a.py", "names = list({}).sort()\n")
        .write("sub/b.py", "y = 2\n")
        .write(".gitignore", "/bin/\n");
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let out = Command::new("git")
            .args(identity)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let bin = p.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // The path of the hook holds these alone: a system directory may have a `uvx` of its own.
    let path = std::env::var_os("PATH").unwrap();
    for tool in ["sh", "cat", "git"] {
        let mut places = std::env::split_paths(&path).map(|dir| dir.join(tool));
        let found = places.find(|file| file.is_file()).unwrap();
        std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
    }
    let hook = |input: &str| -> (i32, String) {
        let mut sh = Command::new("sh");
        for (key, value) in heki_command().get_envs() {
            match value {
                Some(value) => sh.env(key, value),
                None => sh.env_remove(key),
            };
        }
        let mut child = (sh.arg(p.dir.join(".claude/hooks/heki-stop.sh")))
            .current_dir(p.dir.join("sub"))
            .env("CLAUDE_PROJECT_DIR", &p.dir)
            .env("HEKI_EXE", heki_exe())
            .env("PATH", &bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let code = out.status.code().unwrap();
        // With a blank stdout, Claude Code takes `No such file` in stderr for a missing script.
        assert_eq!(code == 2, !out.stdout.is_empty(), "{out:?}");
        (code, String::from_utf8(out.stderr).unwrap())
    };
    let stop = r#"{"hook_event_name": "Stop", "stop_hook_active": false}"#;
    let again = r#"{"hook_event_name": "Stop", "stop_hook_active": true}"#;
    // Neither `heki` nor `uvx` on the path: Claude Code shows the message, and the turn ends.
    let nothing = "heki checked nothing: neither heki nor uvx is on the path\n";
    assert_eq!(hook(stop), (1, nothing.to_owned()));
    // `uvx heki` first, then an installed `heki`: the report `main` has lets the turn end, and one
    // the change adds goes back (exit code 1).
    for command in ["uvx", "heki"] {
        if command == "uvx" {
            let uvx = "#!/bin/sh\nshift\nexec \"${HEKI_EXE}\" \"$@\"\n";
            p.write("bin/uvx", uvx);
            std::fs::set_permissions(bin.join("uvx"), PermissionsExt::from_mode(0o755)).unwrap();
        } else {
            std::fs::remove_file(bin.join("uvx")).unwrap();
            std::os::unix::fs::symlink(heki_exe(), bin.join("heki")).unwrap();
        }
        p.write("sub/b.py", "y = 2\n");
        assert_eq!(hook(stop), (0, String::new()), "{command}");
        p.write(
            "sub/b.py",
            "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
        );
        let (code, stderr) = hook(stop);
        assert_eq!(code, 2, "{command}: {stderr}");
        assert!(
            stderr.contains("sub/b.py:5:5: EFF101") && !stderr.contains("MUT119"),
            "{command}: {stderr}"
        );
        assert_eq!(hook(again), (0, String::new()), "{command}");
    }
    // Settings the agent loosens do not count.
    let ignores = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"EFF101\"]\n";
    p.write("pyproject.toml", ignores);
    let (code, stderr) = hook(stop);
    assert!(
        code == 2 && stderr.contains("sub/b.py:5:5: EFF101"),
        "{stderr}"
    );
    // Settings of `main` heki cannot read (exit code 2).
    p.write("pyproject.toml", &ignores.replace("EFF101", "EFF999"));
    git(&["add", "pyproject.toml"]);
    git(&["commit", "-q", "-m", "ignore an unknown rule"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let (code, stderr) = hook(stop);
    assert!(
        code == 2 && stderr.contains("unknown rule selector `EFF999`"),
        "{stderr}"
    );
    assert_eq!(hook(again), (0, String::new()));
}
