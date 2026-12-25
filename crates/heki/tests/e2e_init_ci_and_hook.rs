//! `heki init --ci github`, `--hook claude-code` and `--agent` through the binary: the workflow
//! and the Stop hook are those of the documentation, a file that is there keeps what a person put
//! into it, and the script `heki init` wrote hands a failing run back to the agent once.

mod common;

use common::{Project, fresh_dir, heki_command, heki_exe, output, page_block};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

const WORKFLOW: &str = ".github/workflows/heki.yml";
const SCRIPT: &str = ".claude/hooks/heki-stop.sh";
const SETTINGS: &str = ".claude/settings.json";
const HOOK_SECTION: &str = "### A Stop hook for Claude Code";
/// The files `--ci github --hook claude-code` writes.
const BOTH: [&str; 4] = ["--ci", "github", "--hook", "claude-code"];
/// The entry of the hook in the settings.
const ENTRY: &str = r#"{ "hooks": [ { "type": "command", "command": "\"${CLAUDE_PROJECT_DIR}\"/.claude/hooks/heki-stop.sh" } ] }"#;
const NO_BRANCH: &str = "The Stop hook checks the whole project: this clone knows no default branch of `origin` to compare with.";

/// Every file below `dir` outside `.git` with its bytes, by its path relative to `dir`.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = format!("{rel}{}", path.file_name().unwrap().to_str().unwrap());
            if rel == ".git" {
                continue;
            } else if path.is_dir() {
                walk(&path, &format!("{rel}/"), out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

fn git(dir: &Path, args: &[&str]) {
    let (code, _, stderr) = output(
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(dir),
    );
    assert_eq!(code, 0, "git {args:?}: {stderr}");
}

/// Commits what `dir` holds, and lets `origin/main` name the commit.
fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "change"]);
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
}

/// A project in a clone whose `origin` has the branch `main`.
fn cloned(name: &str) -> Project {
    let p = Project::new(name);
    git(&p.dir, &["init", "-q", "-b", "main"]);
    commit(&p.dir);
    p
}

/// `heki init <args>` in `p`, which succeeds: its summary.
fn init(p: &Project, args: &[&str]) -> String {
    let (code, stdout, stderr) = p.heki(&[&["init"][..], args].concat());
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    stderr
}

fn page_script() -> String {
    page_block("docs/coding-agents.md", HOOK_SECTION, "sh")
}

fn page_settings() -> String {
    page_block("docs/coding-agents.md", HOOK_SECTION, "json")
}

/// The workflow the page shows in the tab `tab`.
fn page_workflow(tab: &str) -> String {
    page_block("docs/adoption.md", &format!("=== \"{tab}\""), "yaml")
}

/// A project gets the workflow and the hook the documentation shows, and a second run nothing.
#[test]
fn the_files_are_those_of_the_documentation() {
    let p = cloned("init_checks_new");
    let summary = init(&p, &[&["--yes", "--no-recommend"], &BOTH[..]].concat());
    assert!(
        summary.starts_with(&format!(
            "Created heki.toml\nCreated {SCRIPT}\nCreated {SETTINGS}\nCreated {WORKFLOW}\n\nGive heki.toml, .claude/ and .github/workflows/ an owner in CODEOWNERS (.github/CODEOWNERS), so that a maintainer reviews every change to them.\n"
        )),
        "{summary}"
    );
    assert_eq!(p.read(WORKFLOW), page_workflow("GitHub Action"));
    assert_eq!(p.read(SCRIPT), page_script());
    assert_eq!(p.read(SETTINGS), page_settings());
    // The hook is a finish line for an agent, which a suppression comment must not pass.
    assert!(
        p.read("heki.toml")
            .contains("inline-suppressions = { deny = \"all\" }"),
        "{}",
        p.read("heki.toml")
    );

    let before = files(&p.dir);
    let summary = init(&p, &BOTH);
    assert!(
        summary.starts_with(&format!(
            "heki.toml stays as it is\n{SCRIPT} is up to date\n{SETTINGS} registers the Stop hook already\n{WORKFLOW} is up to date\n\nGive "
        )),
        "{summary}"
    );
    assert_eq!(files(&p.dir), before);
}

/// The workflow checks the whole project too once a baseline holds the old reports.
#[test]
fn a_baseline_adds_the_check_of_the_whole_project() {
    let blocking = "import time\n\nasync def handler():\n    time.sleep(1)\n";
    let p = cloned("init_checks_baseline");
    p.write("app.py", blocking);
    let summary = init(&p, &["--yes", "--no-recommend", "--ci", "github"]);
    assert!(
        summary.starts_with(&format!(
            "Created heki.toml\nCreated heki-baseline.toml (1 entries, 1 diagnostic(s))\nCreated {WORKFLOW}\n"
        )),
        "{summary}"
    );
    assert_eq!(p.read(WORKFLOW), page_workflow("With a baseline"));
    // `--ci` alone sets up no agent.
    assert!(!p.dir.join(".claude").exists());

    // The baseline a configuration names already counts as well, wherever it is written.
    let p = cloned("init_checks_baseline_there");
    let table = "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"old.toml\"\n";
    p.write("pyproject.toml", table);
    let summary = init(&p, &["--ci", "github"]);
    assert!(
        summary.starts_with(&format!(
            "Created {WORKFLOW}\npyproject.toml stays as it is\n\n"
        )),
        "{summary}"
    );
    assert_eq!(p.read(WORKFLOW), page_workflow("With a baseline"));
    assert_eq!(p.read("pyproject.toml"), table);
}

/// A configuration outlives the files that go beside it, also with `--force`, unless an option on
/// the configuration asks for a new one.
#[test]
fn a_configuration_there_stays() {
    let p = cloned("init_checks_configured");
    let config = "# Ours.\n[lint]\nselect = [\"EFF\"]\n";
    p.write("heki.toml", config);
    // No question, though nothing says `--yes` and the run has no terminal.
    init(&p, &BOTH);
    p.write(SCRIPT, "#!/bin/sh\nexit 0\n");
    p.write(WORKFLOW, "name: ours\n");
    init(&p, &[&["--force"], &BOTH[..]].concat());
    assert_eq!(p.read("heki.toml"), config);
    assert_eq!(p.read(WORKFLOW), page_workflow("GitHub Action"));
    assert_eq!(p.read(SCRIPT), page_script());

    for option in [
        &["--contracts", "commented"][..],
        &["--config", "heki.toml"],
        &["--recommend"],
        &["--baseline"],
        &["--exclude-unparseable"],
    ] {
        let args = [&["init", "--yes", "--ci", "github"], option].concat();
        let (code, _, stderr) = p.heki(&args);
        assert_eq!(code, 2, "{option:?}: {stderr}");
        assert!(
            stderr.starts_with("error: heki.toml: the project has a heki configuration already\n")
                && stderr.contains("\n  = help: `heki init --ci github` and `heki init --hook claude-code` alone leave it as it is\n"),
            "{stderr}"
        );
        assert_eq!(p.read("heki.toml"), config);
    }
    let args = ["--yes", "--force", "--ci", "github", "--config"];
    let summary = init(&p, &[&args[..], &["heki.toml"]].concat());
    assert!(summary.starts_with("Updated heki.toml\n"), "{summary}");

    // One heki cannot read says why.
    p.write("heki.toml", "baseline = 1\n");
    let (code, _, stderr) = p.heki(&["init", "--ci", "github"]);
    assert_eq!(code, 2);
    assert!(stderr.starts_with("error: heki.toml:1:"), "{stderr}");
}

/// A workflow or a script that differs is replaced only with `--force`, and the run that refuses
/// writes nothing.
#[test]
fn a_file_that_differs_is_replaced_only_with_force() {
    for (rel, options) in [(WORKFLOW, &BOTH[..2]), (SCRIPT, &BOTH[2..])] {
        let p = cloned("init_checks_differs");
        p.write(rel, "ours\n");
        let before = files(&p.dir);
        let args = [&["init", "--yes", "--no-recommend"], options].concat();
        let (code, _, stderr) = p.heki(&args);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.starts_with(&format!(
                "error: {rel}: the file is there already\n  = help: pass `--force` to replace it\n"
            )),
            "{stderr}"
        );
        assert_eq!(files(&p.dir), before);
        // The difference, before it is written.
        let (code, patch, stderr) = p.heki(&[&args[..], &["--force", "--dry-run"]].concat());
        assert_eq!(code, 0, "{stderr}");
        assert!(patch.contains(&format!("+++ b/{rel}\n")), "{patch}");
        assert!(patch.contains("\n-ours\n"), "{patch}");
        assert!(
            stderr.contains(&format!("\nWould update {rel}\n")),
            "{stderr}"
        );
        assert_eq!(files(&p.dir), before);
        let summary = init(&p, &[&args[1..], &["--force"]].concat());
        assert!(summary.contains(&format!("\nUpdated {rel}\n")), "{summary}");
        assert_ne!(p.read(rel), "ours\n");
        // Git checked the file out with the line endings of Windows: the same text for GitHub, and
        // for a shell a script whose first line names no program.
        let written = p.read(rel);
        p.write(rel, &written.replace('\n', "\r\n"));
        let before = files(&p.dir);
        if rel == SCRIPT {
            let (code, _, stderr) = p.heki(&[&["init"], options].concat());
            assert_eq!(code, 2, "{stderr}");
            assert_eq!(files(&p.dir), before);
            init(&p, &[options, &["--force"]].concat());
            assert_eq!(p.read(rel), written);
            continue;
        }
        let summary = init(&p, options);
        assert!(
            summary.contains(&format!("\n{rel} is up to date\n")),
            "{summary}"
        );
        assert_eq!(files(&p.dir), before);
    }
}

/// `heki init` writes into the project alone: a file it would write through a link to another
/// place stops the run before it writes anything, and is named with that place.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_project_is_not_written_through() {
    let link = |to: &Path, at: &Path| {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, at).unwrap();
    };
    // The place linked, the file `heki init` would write through it, and whether it is a folder.
    for (at, file, is_folder) in [
        (SETTINGS, SETTINGS, false),
        (SCRIPT, SCRIPT, false),
        (WORKFLOW, WORKFLOW, false),
        (".claude/hooks", SCRIPT, true),
        (".claude", SCRIPT, true),
        (".github/workflows", WORKFLOW, true),
        (".github", WORKFLOW, true),
    ] {
        let outside = fresh_dir("init_checks_outside").canonicalize().unwrap();
        let target = if is_folder {
            outside.clone()
        } else {
            outside.join("shared")
        };
        // Settings there take the entry without `--force`, so only the link can stop the run.
        std::fs::write(outside.join("shared"), "{}\n").unwrap();
        let p = cloned("init_checks_links");
        link(&target, &p.dir.join(at));
        for options in [&[][..], &["--force"], &["--dry-run"]] {
            let args = [&["init", "--yes", "--no-recommend"], &BOTH[..], options].concat();
            let (code, _, stderr) = p.heki(&args);
            assert_eq!(code, 2, "{at}: {stderr}");
            assert_eq!(
                stderr,
                format!(
                    "error: {file}: the link {at} leads to {}, where `heki init` does not write\n  = help: put a file or a folder of its own in place of the link\n  = docs: https://heki.koxudaxi.dev/getting-started/#set-up-a-repository-heki-init\n",
                    target.display()
                )
            );
            assert!(!p.dir.join("heki.toml").exists());
            assert_eq!(files(&outside).len(), 1, "{at}");
            assert_eq!(
                std::fs::read_to_string(outside.join("shared")).unwrap(),
                "{}\n"
            );
        }
    }

    // A link to nothing: the file may be meant for the place it names.
    let p = cloned("init_checks_dangling");
    link(Path::new("missing.json"), &p.dir.join(SETTINGS));
    let (code, _, stderr) = p.heki(&["init", "--yes", "--hook", "claude-code"]);
    assert!(
        code == 2 && stderr.contains("the link .claude/settings.json leads to missing.json, where"),
        "{stderr}"
    );

    // A link that stays in the project is written through and stays a link.
    let p = cloned("init_checks_links_inside");
    p.write("shared/settings.json", "{}\n");
    p.write("heki.toml", "");
    link(Path::new("shared"), &p.dir.join(".claude"));
    init(&p, &BOTH[2..]);
    assert!(p.dir.join(".claude").is_symlink());
    assert_eq!(p.read("shared/settings.json"), page_settings());
    assert_eq!(p.read("shared/hooks/heki-stop.sh"), page_script());

    // The workflow of a monorepo folder may be anywhere in the repository, and nowhere else.
    let top = cloned("init_checks_links_monorepo");
    top.write("ci/keep", "").write("api/heki.toml", "");
    link(Path::new("ci"), &top.dir.join(".github"));
    let api = Project {
        dir: top.dir.join("api"),
    };
    init(&api, &BOTH[..2]);
    assert!(top.dir.join("ci/workflows/heki.yml").is_file());
    link(&top.dir.join("ci"), &api.dir.join(".claude"));
    let (code, _, stderr) = api.heki(&["init", "--hook", "claude-code"]);
    assert!(
        code == 2 && stderr.contains("the link .claude leads to "),
        "{stderr}"
    );
}

/// The script can be run before Claude Code is told to run it, so a write that fails later leaves
/// a hook that works. The permissions people gave the script stay.
#[cfg(unix)]
#[test]
fn the_script_can_be_run_once_it_is_registered() {
    use std::os::unix::fs::PermissionsExt;
    let p = cloned("init_checks_executable");
    let script = p.dir.join(SCRIPT);
    let mode = || script.metadata().unwrap().permissions().mode() & 0o777;
    let change = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&script, mode).unwrap();
    };
    p.write("heki.toml", "").write(".github", "a file");
    let (code, _, stderr) = p.heki(&[&["init"], &BOTH[..]].concat());
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with(&format!("error: {WORKFLOW}: cannot write the file: ")),
        "{stderr}"
    );
    assert!(p.dir.join(SETTINGS).exists());
    assert_eq!(mode(), 0o755);

    let hook = |options: &[&str], result: &str| {
        let summary = init(&p, &[&BOTH[2..], options].concat());
        assert!(summary.contains(result), "{summary}");
    };
    let kept = format!("{SCRIPT} is up to date\n");
    let updated = format!("Updated {SCRIPT}\n");
    for (before, options, result, after) in [
        // It can be run already.
        (0o700, &[][..], &kept, 0o700),
        (0o744, &["--force"], &kept, 0o744),
        // It cannot: whoever may read it may run it, and nobody else.
        (0o600, &[], &updated, 0o700),
        (0o640, &[], &updated, 0o750),
    ] {
        change(before);
        hook(options, result);
        assert_eq!(mode(), after, "{before:o}");
    }
    p.write(SCRIPT, "ours\n");
    change(0o700);
    hook(&["--force"], &updated);
    assert_eq!(mode(), 0o700);
}

/// The hook is registered when a command of the `Stop` list runs the script, however JSON writes
/// it, and not when the text only looks like it.
#[test]
fn a_stop_hook_is_found_by_the_command_it_runs() {
    let p = cloned("init_checks_registered");
    p.write("heki.toml", "");
    let settings = |command: &str| {
        let hook = format!("{{ \"type\": \"command\", \"command\": {command} }}");
        format!("{{ \"hooks\": {{ \"Stop\": [{{ \"hooks\": [{hook}] }}] }} }}\n")
    };
    for command in [
        r#""\"${CLAUDE_PROJECT_DIR}\"/.claude/hooks/heki-stop.sh""#,
        r#""\"${CLAUDE_PROJECT_DIR}\"\/.claude\/hooks\/heki-stop.sh""#,
        r#""sh '.claude/hooks/heki-stop.s\u0068'""#,
        r#""cd \"$CLAUDE_PROJECT_DIR\"&&.claude/hooks/heki-stop.sh;true""#,
    ] {
        let old = settings(command);
        assert_eq!(registered(&p, &old), old);
    }
    for command in [
        r#""\"${CLAUDE_PROJECT_DIR}\"/.claude/hooks/heki-stop.sh.local""#,
        r#""\"${CLAUDE_PROJECT_DIR}\"/old.claude/hooks/heki-stop.sh""#,
        r#""", "statusMessage": ".claude/hooks/heki-stop.sh""#,
        "1",
    ] {
        let new = registered(&p, &settings(command));
        assert_eq!(
            new.matches("\"/.claude/hooks/heki-stop.sh\"").count(),
            1,
            "{new}"
        );
        assert_eq!(registered(&p, &new), new);
    }
    // Entries that hold no hooks are no reason to stop.
    for stop in ["[1]", "[{}]", "[{ \"hooks\": 1 }]"] {
        let new = registered(&p, &format!("{{ \"hooks\": {{ \"Stop\": {stop} }} }}"));
        assert!(new.contains(SCRIPT), "{new}");
    }
}

/// The patch of a dry run holds every file, and writes none.
#[test]
fn a_dry_run_shows_the_files_and_writes_none() {
    let p = cloned("init_checks_dry_run");
    p.write(SETTINGS, "{\n  \"model\": \"opus\"\n}\n");
    let before = files(&p.dir);
    let args = [&["init", "--yes", "--no-recommend"], &BOTH[..]].concat();
    let (code, patch, stderr) = p.heki(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "Would create heki.toml\nWould create {SCRIPT}\nWould update {SETTINGS}\nWould create {WORKFLOW}\n"
        )),
        "{stderr}"
    );
    assert_eq!(files(&p.dir), before);
    p.write("init.patch", &patch);
    git(&p.dir, &["apply", "init.patch"]);
    std::fs::remove_file(p.dir.join("init.patch")).unwrap();
    let patched = files(&p.dir);
    #[cfg(unix)]
    assert!(can_run(&p.dir.join(SCRIPT)));
    for rel in ["heki.toml", SCRIPT, WORKFLOW] {
        std::fs::remove_file(p.dir.join(rel)).unwrap();
    }
    p.write(SETTINGS, "{\n  \"model\": \"opus\"\n}\n");
    init(&p, &args[1..]);
    assert_eq!(files(&p.dir), patched);
}

#[cfg(unix)]
fn can_run(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    file.metadata().unwrap().permissions().mode() & 0o100 != 0
}

/// The patch lets the script be run where it was not, and says nothing of the mode where it was.
#[cfg(unix)]
#[test]
fn the_patch_of_a_dry_run_makes_the_script_executable() {
    use std::os::unix::fs::PermissionsExt;
    let p = cloned("init_checks_patched_script");
    let args = [
        &["init", "--yes", "--no-recommend", "--force", "--dry-run"],
        &BOTH[..],
    ]
    .concat();
    for (old, mode, has_modes) in [("ours\n", 0o600, true), ("ours\n", 0o700, false)] {
        p.write(SCRIPT, old);
        std::fs::set_permissions(p.dir.join(SCRIPT), PermissionsExt::from_mode(mode)).unwrap();
        let (code, patch, stderr) = p.heki(&args);
        assert_eq!(code, 0, "{stderr}");
        let modes = "\nold mode 100644\nnew mode 100755\n";
        assert_eq!(patch.contains(modes), has_modes, "{patch}");
        let applied = fresh_dir("init_checks_applied");
        std::fs::create_dir_all(applied.join(".claude/hooks")).unwrap();
        std::fs::copy(p.dir.join(SCRIPT), applied.join(SCRIPT)).unwrap();
        std::fs::write(applied.join("init.patch"), &patch).unwrap();
        git(&applied, &["apply", "init.patch"]);
        assert!(can_run(&applied.join(SCRIPT)), "{patch}");
        assert_eq!(
            std::fs::read_to_string(applied.join(SCRIPT)).unwrap(),
            page_script()
        );
        assert!(applied.join(WORKFLOW).exists());
    }
    // The text is right and only the permission is missing: the summary names the script, and the
    // patch of the other files stays one Git can read.
    init(
        &p,
        &BOTH[2..]
            .iter()
            .copied()
            .chain(["--force", "--yes"])
            .collect::<Vec<_>>(),
    );
    std::fs::set_permissions(p.dir.join(SCRIPT), PermissionsExt::from_mode(0o600)).unwrap();
    let (code, patch, stderr) = p.heki(&[&["init", "--dry-run"], &BOTH[..]].concat());
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with(&format!("Would update {SCRIPT}\n")),
        "{stderr}"
    );
    assert!(patch.starts_with(&format!("--- a/{WORKFLOW}\n")), "{patch}");
}

/// What `heki init --hook claude-code` makes of the settings `old`.
fn registered(p: &Project, old: &str) -> String {
    p.write(SETTINGS, old);
    init(p, &BOTH[2..]);
    p.read(SETTINGS)
}

/// The entry goes to the end of the list, the object or the file that is there, in the layout of
/// the file, and every byte that was there stays.
#[test]
fn the_settings_keep_what_they_hold() {
    let p = cloned("init_checks_settings");
    p.write("heki.toml", "");
    let entry: serde_json::Value = serde_json::from_str(ENTRY).unwrap();
    let other =
        r#"{ "matcher": "", "hooks": [{ "type": "command", "command": "say \"done\" ]}" }] }"#;
    for old in [
        "{}".to_owned(),
        "{\n}\n".to_owned(),
        "{\"z\":1,\"a\":[1,2]}".to_owned(),
        "{\n    \"z\": 1.50,\n    \"a\": { \"b\": \"\\u00e9 \\/\" }\n}\n".to_owned(),
        "{\n\t\"hooks\": {}\n}".to_owned(),
        format!(
            "{{\n  \"hooks\": {{\n    \"PreToolUse\": [{other}]\n  }},\n  \"model\": \"opus\"\n}}\n"
        ),
        "{ \"hooks\": { \"Stop\": [] } }\n".to_owned(),
        format!(
            "{{\r\n  \"hooks\": {{\r\n    \"Stop\": [{other}],\r\n    \"Setup\": []\r\n  }}\r\n}}\r\n"
        ),
        format!(
            "{{\n  \"hooks\": {{\n    \"Stop\": [\n      {other},\n      {other}\n    ]\n  }}\n}}\n"
        ),
    ] {
        let new = registered(&p, &old);
        let mut expected: serde_json::Value = serde_json::from_str(&old).unwrap();
        let settings = expected.as_object_mut().unwrap();
        let hooks = settings.entry("hooks").or_insert(serde_json::json!({}));
        let stop = hooks.as_object_mut().unwrap();
        let stop = stop.entry("Stop").or_insert(serde_json::json!([]));
        stop.as_array_mut().unwrap().push(entry.clone());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&new).unwrap(),
            expected,
            "{new}"
        );
        // The text is the old one with one piece put into it.
        let same = (old.bytes().zip(new.bytes()))
            .take_while(|(old, new)| old == new)
            .count();
        let words = |text: &str| text.split_whitespace().collect::<String>();
        assert!(
            words(&new).ends_with(&words(old[same..].trim_start())),
            "{old}\n{new}"
        );
        assert_eq!(new.contains("\r\n"), old.contains("\r\n"), "{new}");
        assert_eq!(
            new.matches('\n').count() > new.matches("\r\n").count(),
            !old.contains("\r\n")
        );
        // A second run finds the entry.
        let summary = init(&p, &BOTH[2..]);
        assert!(
            summary.contains(&format!("\n{SETTINGS} registers the Stop hook already\n")),
            "{summary}"
        );
        assert_eq!(p.read(SETTINGS), new);
    }
}

#[test]
fn the_entry_takes_the_layout_around_it() {
    let p = cloned("init_checks_layout");
    p.write("heki.toml", "");
    let command = r#""command": "\"${CLAUDE_PROJECT_DIR}\"/.claude/hooks/heki-stop.sh""#;
    // Four spaces, a key before and after.
    let old = "{\n    \"hooks\": {\n        \"Setup\": []\n    },\n    \"model\": \"opus\"\n}\n";
    assert_eq!(
        registered(&p, old),
        format!(
            "{{\n    \"hooks\": {{\n        \"Setup\": [],\n        \"Stop\": [\n            {{\n                \"hooks\": [\n                    {{\n                        \"type\": \"command\",\n                        {command}\n                    }}\n                ]\n            }}\n        ]\n    }},\n    \"model\": \"opus\"\n}}\n"
        )
    );
    // Tabs, and a list written on one line.
    let old = "{\n\t\"hooks\": {\n\t\t\"Stop\": [{ \"hooks\": [] }]\n\t}\n}";
    assert_eq!(
        registered(&p, old),
        format!(
            "{{\n\t\"hooks\": {{\n\t\t\"Stop\": [{{ \"hooks\": [] }},\n\t\t\t{{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"type\": \"command\",\n\t\t\t\t\t\t{command}\n\t\t\t\t\t}}\n\t\t\t\t]\n\t\t\t}}\n\t\t]\n\t}}\n}}"
        )
    );
    // An empty object becomes the settings of the documentation.
    assert_eq!(registered(&p, "{}\n"), page_settings());
}

/// Settings that are no JSON, or whose hooks have another shape, stay as they are: the run writes
/// the rest and says what to add.
#[test]
fn settings_that_cannot_take_the_entry_are_left_alone() {
    let p = cloned("init_checks_broken_settings");
    p.write("heki.toml", "");
    let shape = "`hooks` is no object with a `Stop` list, as Claude Code reads it";
    for (old, why) in [
        (
            "{\n  // a comment\n  \"model\": \"opus\"\n}\n",
            "the file is not valid JSON (key must be a string at line 2 column 3)",
        ),
        (
            "",
            "the file is not valid JSON (EOF while parsing a value at line 1 column 0)",
        ),
        ("[]\n", shape),
        ("{ \"hooks\": [] }\n", shape),
        ("{ \"hooks\": { \"Stop\": {} } }\n", shape),
        ("{ \"hooks\": null }\n", shape),
    ] {
        p.write(SETTINGS, old);
        let (code, _, stderr) = p.heki(&["init", "--force", "--hook", "claude-code"]);
        assert_eq!(code, 2, "{old}: {stderr}");
        assert!(
            stderr.ends_with(&format!(
                "error: {SETTINGS}: the Stop hook is not registered: {why}\n  = help: repair the file and run `heki init --hook claude-code` again, or add this to the `Stop` list of its `hooks`: {ENTRY}\n  = docs: https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code\n"
            )),
            "{stderr}"
        );
        assert_eq!(p.read(SETTINGS), old);
        assert_eq!(p.read(SCRIPT), page_script());
    }
    // Text heki cannot read stops the run before it writes anything.
    std::fs::write(p.dir.join(SETTINGS), b"\xff\xfe").unwrap();
    std::fs::remove_file(p.dir.join(SCRIPT)).unwrap();
    let (code, _, stderr) = p.heki(&["init", "--hook", "claude-code"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(&format!("error: {SETTINGS}")),
        "{stderr}"
    );
    assert!(!p.dir.join(SCRIPT).exists());
    // `.claude` is a file.
    let p = cloned("init_checks_unwritable");
    p.write("heki.toml", "").write(".claude", "a file");
    let (code, _, stderr) = p.heki(&["init", "--hook", "claude-code"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(&format!("error: {SCRIPT}: cannot write the file: ")),
        "{stderr}"
    );
}

/// The second line of the script `heki init` writes in `p`, and its summary.
fn arguments(p: &Project) -> (String, String) {
    let summary = init(p, &["--force", "--hook", "claude-code"]);
    let line = p.read(SCRIPT).lines().nth(1).unwrap().to_owned();
    (line, summary)
}

/// The hook compares with the default branch of `origin`, as far as the clone knows it.
#[test]
fn the_hook_compares_with_the_default_branch() {
    // No repository at all, then one without a remote.
    let p = Project::new("init_checks_branches");
    p.write("heki.toml", "");
    let (line, summary) = arguments(&p);
    assert_eq!(line, "set -- check");
    assert!(summary.contains(NO_BRANCH), "{summary}");
    git(&p.dir, &["init", "-q", "-b", "main"]);
    git(&p.dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    assert_eq!(arguments(&p).0, "set -- check");

    let origin = |branch: &str| format!("refs/remotes/origin/{branch}");
    git(&p.dir, &["update-ref", &origin("feature"), "HEAD"]);
    assert_eq!(arguments(&p).0, "set -- check");
    git(&p.dir, &["update-ref", &origin("master"), "HEAD"]);
    let compares = |with: &str| format!("set -- check --since {with} --locked-config");
    assert_eq!(arguments(&p).0, compares("origin/master"));
    // A branch below `main` is another branch.
    let below = origin("main/test");
    git(&p.dir, &["update-ref", &below, "HEAD"]);
    assert_eq!(arguments(&p).0, compares("origin/master"));
    git(&p.dir, &["update-ref", "-d", &below]);
    git(&p.dir, &["update-ref", &origin("main"), "HEAD"]);
    let (line, summary) = arguments(&p);
    assert_eq!(line, compares("origin/main"));
    assert!(!summary.contains(NO_BRANCH), "{summary}");
    // The remote says which branch is its default one. A name no shell may run is quoted.
    for (branch, written) in [
        ("release/2.x", "origin/release/2.x"),
        ("$(id)", "'origin/$(id)'"),
    ] {
        git(&p.dir, &["update-ref", &origin(branch), "HEAD"]);
        git(&p.dir, &["symbolic-ref", &origin("HEAD"), &origin(branch)]);
        assert_eq!(arguments(&p).0, compares(written));
    }
}

/// Without a repository the workflow goes into the project, where the repository will be.
#[test]
fn a_project_without_a_repository_gets_both() {
    let p = Project::new("init_checks_no_repository");
    let summary = init(&p, &[&["--yes", "--no-recommend"], &BOTH[..]].concat());
    assert!(
        summary.contains(&format!("\nCreated {WORKFLOW}\n\n{NO_BRANCH} Once it does, `heki init --force --hook claude-code` writes a hook that shows only what a change adds.\n")),
        "{summary}"
    );
    assert_eq!(p.read(WORKFLOW), page_workflow("GitHub Action"));
}

/// GitHub reads workflows at the top of the repository, Claude Code the settings of the folder it
/// is started in.
#[test]
fn a_folder_of_a_monorepo_gets_its_workflow_at_the_top() {
    let top = cloned("init_checks_monorepo");
    // Without its quotes, a YAML value ends before the ` #`.
    top.write(
        "services/api #1/pyproject.toml",
        "[project]\nname = \"api\"\n",
    );
    top.write("services/api #1/heki.toml", "");
    let api = Project {
        dir: top.dir.join("services/api #1"),
    };
    let summary = init(&api, &BOTH);
    // A path outside the working directory is written in full, as in every report.
    assert!(
        summary.starts_with(&format!("Created {SCRIPT}\nCreated {SETTINGS}\nCreated "))
            && summary.contains(&format!("/{WORKFLOW}\nheki.toml stays as it is\n"))
            && summary.contains("\nClaude Code reads the settings of the folder it is started in: start it in services/api #1 for the Stop hook to run.\n"),
        "{summary}"
    );
    // GitHub reads the code owners at the top, where the files have the path from there.
    let owned = "services/api #1/heki.toml, services/api #1/.claude/ and .github/workflows/";
    assert!(
        summary.contains(&format!("\nGive {owned} an owner in CODEOWNERS")),
        "{summary}"
    );
    api.write("CODEOWNERS", "heki.toml .claude/ .github/workflows/ @api\n");
    assert!(init(&api, &BOTH).contains(&format!("\nGive {owned} an owner")));
    top.write(
        ".github/CODEOWNERS",
        "/services/ @team\n/.github/workflows/ @team\n",
    );
    let summary = init(&api, &BOTH);
    assert!(
        summary.contains("\nAdd services/api #1/heki.toml and services/api #1/.claude/ to "),
        "{summary}"
    );
    assert_eq!(api.read(SETTINGS), page_settings());
    assert!(!api.dir.join(".github").exists() && !top.dir.join(".claude").exists());
    let folder = "          working-directory: \"services/api #1\"\n";
    assert_eq!(
        top.read(WORKFLOW),
        page_workflow("GitHub Action") + "        with:\n" + folder
    );

    api.write("heki.toml", "baseline = \"heki-baseline.toml\"\n");
    init(&api, &["--force", "--ci", "github"]);
    let step = "   # what the pull request adds\n";
    assert_eq!(
        top.read(WORKFLOW),
        page_workflow("With a baseline")
            .replace(step, &format!("{step}        with:\n{folder}"))
            .replace(
                "          since: none\n",
                &format!("{folder}          since: none\n")
            )
    );
}

/// `--agent` sets up a project without a question, and adds what is missing to one that is set up.
#[test]
fn agent_sets_up_everything_at_once() {
    let p = cloned("init_checks_agent");
    p.write("app/__init__.py", "");
    p.write("app/core.py", "def total(xs):\n    return sum(xs)\n");
    let summary = init(&p, &["--agent"]);
    assert!(
        summary.starts_with(&format!(
            "Created heki.toml\nCreated AGENTS.md\nCreated {SCRIPT}\nCreated {SETTINGS}\nCreated {WORKFLOW}\nInstalled the heki Agent Skill (experimental) at .claude/skills/heki\n"
        )),
        "{summary}"
    );
    // The contracts it asks for: the summary says that the code keeps none.
    assert!(summary.contains("\nNo wall is enabled: "), "{summary}");
    let before = files(&p.dir);
    for args in [&["--agent"][..], &["--agent", "claude-code"]] {
        let summary = init(&p, args);
        assert!(
            summary.starts_with(&format!(
                "heki.toml stays as it is\n.claude/skills/heki is up to date\nAGENTS.md has the heki section already (`--force` writes it again)\n{SCRIPT} is up to date\n{SETTINGS} registers the Stop hook already\n{WORKFLOW} is up to date\n"
            )),
            "{summary}"
        );
        assert_eq!(files(&p.dir), before);
    }

    // Codex reads no Stop hook of Claude Code, unless one is asked for. The options given are kept.
    let codex = |name: &str, options: &[&str]| {
        let p = cloned(name);
        p.write("app.py", "x = 1  # type: ignore\n");
        init(&p, &[&["--agent", "codex"], options].concat());
        let has = |rel: &str| p.dir.join(rel).exists();
        assert!(has(".agents/skills/heki/SKILL.md") && has("AGENTS.md") && has(WORKFLOW));
        assert!(!has(".claude/skills"));
        (has(SCRIPT), has("heki-baseline.toml"))
    };
    assert_eq!(codex("init_checks_codex", &[]), (false, true));
    let options = ["--hook", "claude-code", "--no-baseline", "--no-recommend"];
    assert_eq!(codex("init_checks_codex_hook", &options), (true, false));
}

/// On a terminal the hook is asked for with the skill of Claude Code, and the workflow in a
/// repository that has `.github`.
#[test]
fn a_terminal_is_asked_for_the_hook_and_the_workflow() {
    let asked = |p: &Project, args: &[&str], answers: &str| {
        let mut child = heki_command()
            .args(["init", "--no-recommend", "--config", "heki.toml"])
            .args(args)
            .current_dir(&p.dir)
            .env("HEKI_INIT_TERMINAL", "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(answers.as_bytes()).unwrap();
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        stderr
    };
    let workflow = "Check pull requests with a workflow (.github/workflows/heki.yml)? [y/N] ";
    let hook = "Run heki check when Claude Code ends its turn (a Stop hook in .claude/settings.json)? [Y/n] ";
    let p = cloned("init_checks_asked");
    p.write(".github/dependabot.yml", "version: 2\n");
    // The workflow, agents, the skill for Claude Code, none for Codex, no section, the hook.
    let stderr = asked(&p, &[], "y\ny\ny\n\n\n\n");
    assert!(
        stderr.contains(&format!("{workflow}Set up coding agents"))
            && stderr.contains(&format!("{hook}Created heki.toml\n")),
        "{stderr}"
    );
    assert!(p.dir.join(WORKFLOW).exists() && p.dir.join(SETTINGS).exists());
    // A workflow that is there, and options, answer the questions.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let stderr = asked(&p, &["--agents-md"], "");
    assert!(!stderr.contains('?'), "{stderr}");
    // The default answers leave the workflow out, and so does a run without a terminal.
    let p = cloned("init_checks_not_asked");
    p.write(".github/dependabot.yml", "version: 2\n");
    init(
        &p,
        &["--config", "heki.toml", "--no-recommend", "--agents-md"],
    );
    assert!(!p.dir.join(WORKFLOW).exists());
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let stderr = asked(&p, &["--skill", "claude-code"], "\n");
    assert!(
        stderr.contains(workflow) && !stderr.contains(hook),
        "{stderr}"
    );
    assert!(!p.dir.join(WORKFLOW).exists() && !p.dir.join(SCRIPT).exists());
}

/// The script `heki init` writes, run as Claude Code runs it from a subdirectory. It runs `heki`,
/// or `uvx heki` without one, and without both it says that nothing was checked. A run that fails
/// or that could not check (exit code 1 or 2) goes back to the agent with heki's output, once. A
/// clean run and a hook that is already continuing let the turn end.
#[cfg(unix)]
#[test]
fn the_stop_hook_hands_a_failing_or_broken_run_back_once() {
    use std::os::unix::fs::PermissionsExt;
    let p = cloned("stop_hook");
    p.write("a.py", "names = list({}).sort()\n")
        .write("sub/b.py", "y = 2\n")
        .write(".gitignore", "/bin/\n");
    let mode = |mode| std::fs::Permissions::from_mode(mode);
    // One saved by hand without `chmod +x` can be run after it too.
    for _ in 0..2 {
        init(
            &p,
            &[
                "--yes",
                "--no-recommend",
                "--no-baseline",
                "--hook",
                "claude-code",
            ],
        );
        let script = p.dir.join(SCRIPT);
        let permissions = script.metadata().unwrap().permissions();
        assert_eq!(permissions.mode() & 0o777, 0o755);
        std::fs::set_permissions(script, mode(0o644)).unwrap();
    }
    init(&p, &["--hook", "claude-code"]);
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    commit(&p.dir);
    let bin = p.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // The path of the hook holds these alone: a system directory may have a `uvx` of its own.
    let path = std::env::var_os("PATH").unwrap();
    for tool in ["sh", "cat", "git"] {
        let mut places = std::env::split_paths(&path).map(|dir| dir.join(tool));
        let found = places.find(|file| file.is_file()).unwrap();
        std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
    }
    let settings: serde_json::Value = serde_json::from_str(&p.read(SETTINGS)).unwrap();
    let command = &settings["hooks"]["Stop"][0]["hooks"][0]["command"];
    let command = command.as_str().unwrap().to_owned();
    let hook = |input: &str| -> (i32, String) {
        let mut sh = Command::new("sh");
        for (key, value) in heki_command().get_envs() {
            match value {
                Some(value) => sh.env(key, value),
                None => sh.env_remove(key),
            };
        }
        let mut child = (sh.args(["-c", &command]))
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
            std::fs::set_permissions(bin.join("uvx"), mode(0o755)).unwrap();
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
    // A report the baseline of `main` holds lets the turn end, though the change moved it.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    assert_eq!(p.heki(&["init", "--yes", "--no-recommend"]).0, 0);
    p.write("sub/b.py", "y = 2\n");
    commit(&p.dir);
    p.write(
        "sub/b.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    assert_eq!(hook(stop), (0, String::new()));
    // Settings of `main` heki cannot read (exit code 2).
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    p.write("pyproject.toml", &ignores.replace("EFF101", "EFF999"));
    commit(&p.dir);
    let (code, stderr) = hook(stop);
    assert!(
        code == 2 && stderr.contains("unknown rule selector `EFF999`"),
        "{stderr}"
    );
    assert_eq!(hook(again), (0, String::new()));
}

/// The project below the temporary folder that no `pyproject.toml` marks is a project too.
#[test]
fn a_folder_without_a_manifest_gets_both() {
    let p = Project {
        dir: fresh_dir("init_checks_bare"),
    };
    init(&p, &[&["--yes", "--no-recommend"], &BOTH[..]].concat());
    assert!(p.dir.join(WORKFLOW).exists() && p.dir.join(SCRIPT).exists());
}
