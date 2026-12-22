//! `heki init` through the binary: the files it writes from the options and from the answers, the
//! files it leaves, and that `heki check` reads what it wrote.

mod common;

use common::{Project, fresh_dir, heki_command, repo_file, repo_root, wait_or_hang};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::Stdio;

/// An exact `EFF101` error: `heki check` fails on it.
const BLOCKING: &str = "import time\n\nasync def handler():\n    time.sleep(1)\n";
const DOCS: &str = "https://heki.koxudaxi.dev/getting-started/#set-up-a-repository-heki-init";
const HEADER: &str = "# heki settings: https://heki.koxudaxi.dev/configuration/\n";
const LINT_SECTION: &str = "\n[lint]\n# To also audit other tools' suppressions (e.g. # noqa: E501, # type: ignore), replace with:\n# inline-suppressions = { deny = \"all\" }\ninline-suppressions = \"report\"\n";
const PYPROJECT_LINT_SECTION: &str = "\n[tool.heki.lint]\n# To also audit other tools' suppressions (e.g. # noqa: E501, # type: ignore), replace with:\n# inline-suppressions = { deny = \"all\" }\ninline-suppressions = \"report\"\n";
const NEXT: &str = "\nNext: `heki check`, and `heki recommend` for what else fits the project.\n";
/// The help line of a question left open without a terminal, unless `--skill` or `--agents-md`
/// is given: the command a coding agent's shell sets heki up with.
const AGENT_HELP: &str = "  = help: in a coding agent's shell, run `heki init --yes --agents-md \
    --skill claude-code` (`--skill codex` for Codex): the default answers set up no agent\n";
/// What the summary says of the report of [`BLOCKING`] in `app.py` that a new baseline records,
/// after the line of the baseline and a blank line.
const RECORDED_BLOCKING: &str = "heki-baseline.toml records 1 report(s), which heki check no \
    longer shows:\napp.py:4:5: EFF101 [error] `handler` runs the waiting call `time.sleep` on the \
    event loop\n`heki check --no-baseline` shows them.\n";
/// The last line of the comment above the keys `heki recommend` proposes.
const PROPOSED_END: &str = "`heki recommend` shows the evidence of each.\n";
const BEGIN: &str = "<!-- heki:begin -->";
const END: &str = "<!-- heki:end -->";

/// Every file below `dir` with its bytes, by its path relative to `dir`.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = format!("{rel}{}", path.file_name().unwrap().to_str().unwrap());
            if path.is_dir() {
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

/// `heki init <args>` in `p`, with `answers` on the standard input, read as from a terminal.
fn answered(p: &Project, args: &[&str], answers: &str) -> (i32, String, String) {
    let mut child = heki_command()
        .arg("init")
        .args(args)
        .current_dir(&p.dir)
        .env("HEKI_INIT_TERMINAL", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Closed once written: a question past the answers reads the end of the input.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// Applies `patch`, the diff of a dry run, to the files of `p` with `git apply`.
fn apply(p: &Project, patch: &str) {
    // `core.autocrlf` is off so the patch's bytes are written as they are: the Windows runner's git
    // turns it on, which wrote the preview's new files with CRLF where `heki init` writes LF.
    let mut child = std::process::Command::new("git")
        .args(["-c", "core.autocrlf=false", "apply", "-"])
        .current_dir(&p.dir)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success(), "{patch}");
}

/// The project of `tests/sample_service`, on which `heki recommend` proposes contracts and an
/// exact type suggestion.
fn sample_service(name: &str) -> Project {
    let p = Project::new(name);
    let source = repo_root().join("tests/sample_service");
    for (rel, bytes) in files(&source) {
        p.write(&rel, &String::from_utf8(bytes).unwrap());
    }
    p
}

#[test]
fn yes_writes_the_configuration_and_a_baseline_of_the_reports_now() {
    let p = Project::new("init_yes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n",
    );
    p.write("app.py", BLOCKING);
    assert_eq!(p.heki(&["check"]).0, 1);
    let (code, stdout, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert_eq!(
        p.read("heki.toml"),
        format!(
            "{HEADER}target-version = \"py312\"  # the oldest Python that `requires-python` allows\nbaseline = \"heki-baseline.toml\"\n{LINT_SECTION}"
        )
    );
    assert_eq!(
        stderr,
        format!(
            "Created heki.toml\nCreated heki-baseline.toml (1 entries, 1 diagnostic(s))\n\n{RECORDED_BLOCKING}\nGive heki.toml and heki-baseline.toml an owner in CODEOWNERS (.github/CODEOWNERS), so that a maintainer reviews every change to them.\n{NEXT}"
        )
    );
    // The baseline is the one `heki check --update-baseline` writes, and the reports it records
    // no longer fail the run.
    let baseline = p.read("heki-baseline.toml");
    std::fs::remove_file(p.dir.join("heki-baseline.toml")).unwrap();
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    assert_eq!(p.read("heki-baseline.toml"), baseline);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");

    // A second run finds the configuration and changes nothing.
    let before = files(&p.dir);
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!(
            "error: heki.toml: the project has a heki configuration already\n  = help: pass `--force` to replace it with the one `heki init` writes, or add the keys `heki recommend` lists to it by hand\n  = docs: {DOCS}\n"
        )
    );
    assert_eq!(files(&p.dir), before);

    // A wall added afterwards reports what already crosses it. The baseline `heki init` wrote
    // refuses those new findings, so the adoption steps delete it before recording it again.
    let config = p.read("heki.toml");
    p.write(
        "heki.toml",
        &format!(
            "{config}\n[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.*\"]\n\
             forbid = [\"blocking\"]\nfail = true\n"
        ),
    );
    let (code, _, stderr) = p.heki(&["check", "--update-baseline"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(p.read("heki-baseline.toml"), baseline);
    std::fs::remove_file(p.dir.join("heki-baseline.toml")).unwrap();
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

/// A coding agent's shell has no terminal: `heki init` stops at its first question and names
/// `--yes`. `--yes` records the reports `heki check` makes now in the baseline, and the summary
/// lists them once, those that fail a run first, ten of them and a count of the rest, with the
/// command that shows them all: `heki check --no-baseline`.
#[test]
fn the_reports_a_new_baseline_records_are_listed_once() {
    let p = Project::new("init_recorded_listed");
    // Eleven exact warnings (a generator function called as a statement), then an exact error
    // in the order of the reports.
    let unrun = "def numbers():\n    yield 1\n\n\ndef run():\n    numbers()\n";
    for n in 0..11 {
        p.write(&format!("a{n:02}.py"), unrun);
    }
    p.write("z.py", BLOCKING);
    let (code, _, stderr) = p.heki(&["init", "--no-recommend"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with(
            "error: `heki init` needs an answer, and the standard input is not a terminal: "
        ) && stderr.contains(
            "\n  = help: pass `--yes` to take the default answers, or answer this question with "
        ) && stderr.contains(AGENT_HELP),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    let warnings: String = (0..9)
        .map(|n| {
            format!(
                "a{n:02}.py:6:5: EFF116 [warning] the call of `numbers` is a statement, and \
                 `numbers` is a generator function: calling it only creates a generator, so the \
                 body does not run\n"
            )
        })
        .collect();
    assert!(
        stderr.starts_with(&format!(
            "Created heki.toml\nCreated heki-baseline.toml (12 entries, 12 diagnostic(s))\n\n\
             heki-baseline.toml records 12 report(s), which heki check no longer shows:\n\
             z.py:4:5: EFF101 [error] `handler` runs the waiting call `time.sleep` on the event \
             loop\n{warnings}and 2 more.\n`heki check --no-baseline` shows them.\n\n"
        )),
        "{stderr}"
    );
    // The run after it passes and counts them, and `--no-baseline` shows them all and fails on
    // the error.
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.ends_with(": no reports besides the 12 recorded in heki-baseline.toml.\n"),
        "{stderr}"
    );
    let all = ["check", "--no-baseline", "--output-format", "concise"];
    let (code, stdout, _) = p.heki(&all);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(stdout.lines().count(), 12, "{stdout}");
    // One cache for both runs: the baseline left out is part of the key.
    let cache = fresh_dir("init_recorded_listed_cache");
    let cached = |args: &[&str]| {
        common::output(
            heki_command()
                .args(args)
                .current_dir(&p.dir)
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", &cache),
        )
    };
    assert_eq!(cached(&["check", "--output-format", "concise"]).0, 0);
    let (code, uncached, _) = cached(&all);
    assert_eq!((code, uncached), (1, stdout));
    // It leaves every baseline out, so it takes none and records none.
    for other in [
        &["--baseline", "heki-baseline.toml"][..],
        &["--update-baseline"],
        &["--watch"],
    ] {
        let (code, _, stderr) = p.heki(&[&["check", "--no-baseline"][..], other].concat());
        assert_eq!(code, 2, "{other:?}");
        assert!(
            stderr.starts_with("error: the argument '--no-baseline' cannot be used with"),
            "{stderr}"
        );
    }
}

/// A legacy API retired after `heki init` wrote a baseline: the calls of it the code has today
/// are new findings, which the baseline refuses, so the adoption steps delete it before
/// recording it again.
#[test]
fn a_contract_added_after_init_is_recorded_once_the_baseline_is_deleted() {
    let p = Project::new("init_then_contract");
    p.write("app.py", BLOCKING)
        .write("legacy.py", "def fetch_user():\n    return None\n")
        .write(
            "users.py",
            "from legacy import fetch_user\n\n\ndef load():\n    return fetch_user()\n",
        );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    let baseline = p.read("heki-baseline.toml");
    let config = p.read("heki.toml");
    p.write(
        "heki.toml",
        &format!(
            "{config}\n[[call-owners]]\ntargets = [\"legacy.fetch_user\"]\nallowed-callers = []\n\
             message = \"call users.get_user instead\"\nfail = true\n"
        ),
    );
    let (code, _, stderr) = p.heki(&["check", "--update-baseline"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(p.read("heki-baseline.toml"), baseline);
    std::fs::remove_file(p.dir.join("heki-baseline.toml")).unwrap();
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    // A new call fails the run.
    p.write(
        "users.py",
        "from legacy import fetch_user\n\n\ndef load():\n    return fetch_user()\n\n\n\
         def reload():\n    return fetch_user()\n",
    );
    assert_eq!(p.heki(&["check"]).0, 1);
}

#[test]
fn the_proposed_keys_are_commented_out_and_hold_once_uncommented() {
    let p = sample_service("init_recommend");
    let before = p.heki(&["check"]);
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    // Fine-grained ownership contracts are omitted from `heki.toml` by default; `heki recommend`
    // is pointed to in the summary instead.
    assert_eq!(
        text,
        format!(
            "{HEADER}target-version = \"py311\"  # the oldest Python that `requires-python` allows\n{LINT_SECTION}"
        )
    );
    assert!(!text.contains("write-owners"), "{text}");
    for line in [
        "heki recommend found 1 fine-grained ownership candidate(s): run `heki recommend` to inspect them.\n",
        "heki recommend found 1 exact type suggestion group(s): `heki recommend --focus types --diff | git apply` adds the annotations (heki init changes no Python file).\n",
    ] {
        assert!(stderr.contains(line), "{line}: {stderr}");
    }
    // `heki check` reports what it reported before. heki is set up in the project now, so the
    // run no longer points to `heki recommend`.
    let recommend = "Next: `heki recommend` lists the rules worth turning on here and the \
                     parameter types the code already keeps.\n";
    let (code, stdout, stderr) = before;
    assert!(stderr.ends_with(recommend), "{stderr}");
    let stderr = stderr.replace(recommend, "");
    assert_eq!(p.heki(&["check"]), (code, stdout, stderr));

    // A coarse `effect-boundaries` candidate is written commented out by default, and holds once
    // uncommented.
    let q = backend_project("init_recommend_coarse_commented");
    let (code, _, stderr) = q.heki(&["init", "--yes", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let text = q.read("heki.toml");
    assert!(text.contains("\n# [[effect-boundaries]]\n"), "{text}");
    assert!(
        stderr.contains(
            "heki.toml holds the keys heki recommend proposes, commented out: review them (`heki recommend` shows the evidence of each) and remove the `#` of those you keep.\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "heki recommend found 1 contract(s) the code keeps with high confidence (1 effect-boundaries), with `src = [\"backend\"]`, the source roots they are named under. Keeping them is the maintainers' decision: `heki init --force --contracts high` writes them enabled.\n"
        ),
        "{stderr}"
    );
    let uncommented: String = text
        .lines()
        .map(|line| {
            if line.starts_with("# src = ")
                || line.starts_with("# [[")
                || line.starts_with("# name = ")
                || line.starts_with("# scopes = ")
                || line.starts_with("# forbid = ")
                || line.starts_with("# message = ")
            {
                format!("{}\n", &line[2..])
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    q.write("heki.toml", &uncommented);
    let (code, stdout, stderr) = q.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("EFF101"), "{stdout}");
}

#[test]
fn a_dry_run_writes_nothing() {
    let p = Project::new("init_dry_run");
    p.write("app.py", BLOCKING);
    p.write("AGENTS.md", "# Agents\n");
    p.write(".github/CODEOWNERS", "* @team\n");
    let before = files(&p.dir);
    let (code, stdout, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--dry-run",
        "--skill",
        "codex",
        "--agents-md",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(files(&p.dir), before);
    assert!(
        stdout.starts_with(&format!(
            "--- a/heki.toml\n+++ b/heki.toml\n@@ -0,0 +1,7 @@\n+{HEADER}"
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("--- a/AGENTS.md\n+++ b/AGENTS.md\n")
            && stdout.contains(&format!(" # Agents\n+\n+{BEGIN}\n")),
        "{stdout}"
    );
    assert_eq!(
        stderr,
        format!(
            "Would create heki.toml\nWould create heki-baseline.toml (1 entries, 1 diagnostic(s))\nWould update AGENTS.md\nWould install the heki Agent Skill (experimental) at .agents/skills/heki\n\n{}\nAdd heki.toml and heki-baseline.toml to .github/CODEOWNERS, so that a maintainer reviews every change to them.\n{NEXT}",
            RECORDED_BLOCKING
                .replace("records", "would record")
                .replace("no longer shows", "would no longer show")
        )
    );
}

/// `heki init --color always`: the verbs and the paths of the files in bold, the commands of the
/// notes and the next step in bright cyan, the dry run's diff colored as `heki check --diff`; the
/// text is the plain one.
#[test]
fn the_summary_and_the_dry_run_are_colored_with_the_stylesheet() {
    use common::esc::{BOLD, COMMAND, ERROR, RESET, RULE_CODE};
    let p = Project::new("init_color");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n",
    );
    p.write("app.py", BLOCKING);
    for dry_run in [true, false] {
        let args = ["init", "--yes", "--no-recommend"];
        let args = if dry_run {
            [&args[..], &["--dry-run"]].concat()
        } else {
            args.to_vec()
        };
        let (_, plain_out, plain) = p.heki(&args);
        let (code, out, colored) = p.heki(&[&args[..], &["--color", "always", "--force"]].concat());
        assert_eq!(code, 0, "{colored}");
        let verb = if dry_run { "Would create" } else { "Updated" };
        assert!(
            colored.starts_with(&format!("{BOLD}{verb}{RESET} {BOLD}heki.toml{RESET}\n")),
            "{colored}"
        );
        assert!(
            colored.ends_with(&format!(
                "\n\n{BOLD}Next:{RESET} {COMMAND}`heki check`{RESET}, and {COMMAND}`heki recommend`{RESET} for what else fits the project.\n"
            )),
            "{colored}"
        );
        // The reports the baseline records are reports, styled as `heki check` styles them.
        assert!(
            colored.contains(&format!(
                " {RULE_CODE}EFF101{RESET} [{ERROR}error{RESET}] `handler` runs"
            )) && colored.contains(&format!(
                "\n{COMMAND}`heki check --no-baseline`{RESET} shows them.\n"
            )),
            "{colored}"
        );
        if dry_run {
            assert_eq!(common::uncolored(&colored), plain);
            assert!(out.contains("\x1b[32m+target-version"), "{out}");
            assert_eq!(common::uncolored(&out), plain_out);
        }
    }
}

#[test]
fn a_dry_run_patch_applied_gives_a_project_that_checks_clean() {
    let p = Project::new("init_dry_run_patch");
    p.write("app.py", BLOCKING);
    let (code, patch, stderr) =
        p.heki(&["init", "--yes", "--no-recommend", "--baseline", "--dry-run"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(patch.contains("+++ b/heki-baseline.toml\n"), "{patch}");
    assert!(!p.dir.join("heki-baseline.toml").exists());
    apply(&p, &patch);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_dry_run_without_a_baseline_shows_only_the_configuration() {
    let p = Project::new("init_dry_run_no_baseline");
    p.write("app.py", BLOCKING);
    let (code, stdout, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--no-baseline",
        "--dry-run",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("+++ b/heki.toml\n"), "{stdout}");
    assert!(!stdout.contains("heki-baseline.toml"), "{stdout}");
}

#[test]
fn a_dry_run_diffs_a_replaced_baseline_against_the_file() {
    let p = Project::new("init_dry_run_replaced_baseline");
    p.write("app.py", BLOCKING);
    p.write("heki-baseline.toml", "# old baseline\n");
    let (code, patch, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--baseline",
        "--force",
        "--dry-run",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        patch.contains("--- a/heki-baseline.toml\n+++ b/heki-baseline.toml\n")
            && patch.contains("-# old baseline\n"),
        "{patch}"
    );
}

#[test]
fn an_existing_configuration_is_replaced_only_with_force() {
    let p = Project::new("init_existing");
    p.write("heki.toml", "[lint]\nselect = [\"EFF\"]\n");
    p.write(".heki.toml", "[lint]\nselect = [\"MUT\"]\n");
    let before = files(&p.dir);
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: heki.toml: the project has a heki configuration already\n"),
        "{stderr}"
    );
    // A `[tool.heki]` table would be read after `heki.toml`: refused even with `--force`.
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--config", "pyproject.toml"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        "error: heki.toml: heki reads heki.toml before pyproject.toml, so a [tool.heki] table would not be read\n  = help: write the configuration to heki.toml (`--config heki.toml`), or remove heki.toml first\n  = docs: https://heki.koxudaxi.dev/configuration/#where-heki-finds-the-configuration\n"
    );
    assert_eq!(files(&p.dir), before);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    // Without `requires-python`, the default target version stays the default.
    assert_eq!(p.read("heki.toml"), format!("{HEADER}{LINT_SECTION}"));
    assert!(
        stderr.starts_with(
            "Updated heki.toml\n\nnote: heki reads heki.toml first, so .heki.toml is no longer read: remove it\n"
        ),
        "{stderr}"
    );
}

#[test]
fn the_pyproject_table_is_added_or_written_in_place_of_the_old_one() {
    // Added after the rest of the file.
    let p = Project::new("init_pyproject_add");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--config",
        "pyproject.toml",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        p.read("pyproject.toml"),
        format!("[project]\nname = \"t\"\n\n{HEADER}[tool.heki]\n{PYPROJECT_LINT_SECTION}")
    );
    assert!(stderr.starts_with("Updated pyproject.toml\n"), "{stderr}");
    assert_eq!(p.heki(&["check"]).0, 0);

    let p = Project::new("init_pyproject");
    let text = "# The project.\n[project]\nname = \"t\"\nrequires-python = \">=3.13\"\n\n[tool.heki]\nbaseline = \"old.toml\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n\n[tool.ruff]\nline-length = 100  # kept\n";
    p.write("pyproject.toml", text);
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: pyproject.toml: the project has a heki configuration already\n"),
        "{stderr}"
    );
    assert_eq!(p.read("pyproject.toml"), text);
    // The default answer keeps the configuration in the file that holds it.
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        p.read("pyproject.toml"),
        format!(
            "# The project.\n[project]\nname = \"t\"\nrequires-python = \">=3.13\"\n\n[tool.ruff]\nline-length = 100  # kept\n\n{HEADER}[tool.heki]\ntarget-version = \"py313\"  # the oldest Python that `requires-python` allows\n{PYPROJECT_LINT_SECTION}"
        )
    );
    // Forced replacement removes the previous `[tool.heki.lint]` comment block instead of
    // leaving duplicate copies attached to `[tool.ruff]`.
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--no-recommend",
        "--config",
        "pyproject.toml",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let replaced = p.read("pyproject.toml");
    assert_eq!(
        replaced.matches("To also audit other tools").count(),
        1,
        "{replaced}"
    );
    assert_eq!(
        replaced
            .matches("inline-suppressions = { deny = \"all\" }")
            .count(),
        1,
        "{replaced}"
    );
    assert!(!p.dir.join("heki.toml").exists());
    // `heki.toml` is read first: the table stays, and is no longer read.
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--no-recommend",
        "--config",
        "heki.toml",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with("Created heki.toml\n\nnote: heki reads heki.toml first, so the [tool.heki] table of pyproject.toml is no longer read: remove it\n"),
        "{stderr}"
    );
}

#[test]
fn a_question_left_open_without_a_terminal_fails_at_once() {
    let p = Project::new("init_no_terminal");
    // A pipe nobody writes to: a read would wait for ever.
    let mut child = heki_command()
        .arg("init")
        .current_dir(&p.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take();
    let status = wait_or_hang(&mut child, "heki init");
    drop(stdin);
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(status.code(), Some(2), "{stderr}");
    assert_eq!(
        stderr,
        format!(
            "error: `heki init` needs an answer, and the standard input is not a terminal: Write the configuration to heki.toml (n: the [tool.heki] table of pyproject.toml)?\n  = help: pass `--yes` to take the default answers, or answer this question with `--config`\n{AGENT_HELP}  = docs: {DOCS}\n"
        )
    );
    assert_eq!(files(&p.dir).len(), 1);
    // Options that answer every question need no terminal.
    let (code, _, stderr) = p.heki(&[
        "init",
        "--config",
        "heki.toml",
        "--no-recommend",
        "--no-baseline",
        "--skill",
        "codex",
    ]);
    assert_eq!(code, 0, "{stderr}");
    // The command the help names sets up the agent without a terminal.
    let agent = [
        "init",
        "--yes",
        "--agents-md",
        "--skill",
        "claude-code",
        "--force",
    ];
    let (code, _, stderr) = p.heki(&agent);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("\nCreated AGENTS.md\nInstalled the heki Agent Skill (experimental) at .claude/skills/heki\n"),
        "{stderr}"
    );
}

#[test]
fn the_baseline_question_is_asked_only_when_heki_check_reports_something() {
    let p = Project::new("init_no_reports");
    p.write("app.py", "def f():\n    return 1\n");
    let (code, _, stderr) = answered(&p, &["--no-recommend"], "\n\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with("heki init in .: Enter takes the answer in capitals.\nWrite the configuration to heki.toml (n: the [tool.heki] table of pyproject.toml)? [Y/n] Set up coding agents (the Agent Skill, AGENTS.md)? [y/N] Created heki.toml\n"),
        "{stderr}"
    );
    assert!(!p.dir.join("heki-baseline.toml").exists());
    assert_eq!(p.read("heki.toml"), format!("{HEADER}{LINT_SECTION}"));
    // Without a `pyproject.toml`, the configuration goes into `heki.toml` unasked.
    let p = Project {
        dir: fresh_dir("init_no_pyproject"),
    };
    p.write("app.py", "def f():\n    return 1\n");
    let (code, _, stderr) = answered(&p, &["--no-recommend"], "\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with("heki init in .: Enter takes the answer in capitals.\nSet up coding agents (the Agent Skill, AGENTS.md)? [y/N] Created heki.toml\n"),
        "{stderr}"
    );
}

#[test]
fn the_answers_choose_what_is_written() {
    let p = Project::new("init_answers");
    p.write("app.py", BLOCKING);
    std::fs::create_dir_all(p.dir.join(".claude")).unwrap();
    // The table of `pyproject.toml` (after an answer that is neither), the baseline by default,
    // the agents: the skill for Claude Code by default (`.claude/` is there), not for Codex, and
    // a new `AGENTS.md`. The keys `heki recommend` proposes are no question.
    let (code, stdout, stderr) = answered(&p, &["--no-recommend"], "maybe\nn\n\nY\n\n\nyes\n");
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    let prompts = [
        "heki init in .: Enter takes the answer in capitals.\n",
        "Write the configuration to heki.toml (n: the [tool.heki] table of pyproject.toml)? [Y/n] Answer y or n.\n",
        "Write the configuration to heki.toml (n: the [tool.heki] table of pyproject.toml)? [Y/n] ",
        "heki check reports 1 diagnostic(s) now: record them in a Ratchet baseline, heki-baseline.toml? [Y/n] ",
        "Set up coding agents (the Agent Skill, AGENTS.md)? [y/N] ",
        "Install the heki Agent Skill for Claude Code in .claude/skills/heki? [Y/n] ",
        "Install the heki Agent Skill for Codex in .agents/skills/heki? [y/N] ",
        "Create AGENTS.md with a heki section? [y/N] ",
        "Updated pyproject.toml\nCreated heki-baseline.toml (1 entries, 1 diagnostic(s))\nCreated AGENTS.md\nInstalled the heki Agent Skill (experimental) at .claude/skills/heki\n",
    ]
    .concat();
    assert!(stderr.starts_with(&prompts), "{stderr}");
    assert_eq!(
        p.read("pyproject.toml"),
        format!(
            "[project]\nname = \"t\"\n\n{HEADER}[tool.heki]\nbaseline = \"heki-baseline.toml\"\n{PYPROJECT_LINT_SECTION}"
        )
    );
    assert_eq!(
        p.read(".claude/skills/heki/SKILL.md"),
        repo_file("skills/heki/SKILL.md")
    );
    assert!(!p.dir.join(".agents").exists());
    let agents = p.read("AGENTS.md");
    assert!(
        agents.starts_with(&format!("{BEGIN}\n## heki\n")) && agents.ends_with(&format!("{END}\n")),
        "{agents}"
    );
    assert_eq!(p.heki(&["check"]).0, 0);

    // The input ends before the questions do: nothing is written.
    let p = Project::new("init_answers_end");
    let before = files(&p.dir);
    let (code, _, stderr) = answered(&p, &[], "\n");
    assert_eq!(code, 2);
    assert!(
        stderr.ends_with(&format!(
            "error: the input ended before an answer: nothing was written\n  = help: answer each question, or pass `--yes` to take the default answers\n  = docs: {DOCS}\n"
        )),
        "{stderr}"
    );
    assert_eq!(files(&p.dir), before);
}

#[test]
fn the_agents_section_is_written_once() {
    let p = Project::new("init_agents_md");
    p.write("AGENTS.md", "# Rules\n\nBe nice.\n");
    // It reads `AGENTS.md`: the section is not written twice into the agent's instructions.
    p.write("CLAUDE.md", "@AGENTS.md\n");
    let init = |extra: &[&str]| {
        let mut args = vec!["init", "--yes", "--no-recommend", "--agents-md"];
        args.extend_from_slice(extra);
        p.heki(&args)
    };
    let (code, _, stderr) = init(&[]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("AGENTS.md");
    assert!(
        written.starts_with(&format!("# Rules\n\nBe nice.\n\n{BEGIN}\n## heki\n"))
            && written.ends_with(&format!("{END}\n")),
        "{written}"
    );
    assert_eq!(p.read("CLAUDE.md"), "@AGENTS.md\n");
    assert!(stderr.contains("\nUpdated AGENTS.md\n"), "{stderr}");
    // The maintainer edits the section and writes on after it: a run leaves it as it is.
    let edited = written.replace("- A report that names", "- A report naming") + "\n## After\n";
    p.write("AGENTS.md", &edited);
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let (code, _, stderr) = init(&[]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("AGENTS.md"), edited);
    let kept = "AGENTS.md has the heki section already (`--force` writes it again)\n";
    assert!(stderr.contains(kept), "{stderr}");
    // `--force` writes the section again in its place.
    let (code, _, stderr) = init(&["--force"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("AGENTS.md"), format!("{written}\n## After\n"));
    assert!(stderr.contains("\nUpdated AGENTS.md\n"), "{stderr}");
    let (code, _, stderr) = init(&["--force"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains(kept), "{stderr}");
    assert_eq!(p.read("AGENTS.md").matches(BEGIN).count(), 1);
    // A section without its last line is not replaced.
    p.write("AGENTS.md", &format!("{BEGIN}\nmine\n"));
    let (code, _, stderr) = init(&["--force"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!(
            "error: AGENTS.md: the heki section has no line `{END}` after `{BEGIN}`\n  = help: add `{END}` where the section ends, or remove the section\n  = docs: {DOCS}\n"
        )
    );
    // An instruction file that is not text stops the run.
    std::fs::write(p.dir.join("AGENTS.md"), b"\xff\xfe").unwrap();
    let (code, _, stderr) = init(&["--force"]);
    assert_eq!(code, 2);
    assert!(stderr.starts_with("error: "), "{stderr}");
}

#[test]
fn the_section_goes_where_the_agents_read_it() {
    // Only `CLAUDE.md`: no `AGENTS.md` is made.
    let p = Project::new("init_claude_md");
    p.write("app.py", "x = 1\n");
    p.write("CLAUDE.md", "Notes.");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--agents-md"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("CLAUDE.md")
            .starts_with(&format!("Notes.\n\n{BEGIN}\n")),
        "{}",
        p.read("CLAUDE.md")
    );
    assert!(!p.dir.join("AGENTS.md").exists());
    assert!(
        stderr.contains("\nheki recommend proposed no keys.\n"),
        "{stderr}"
    );
    // Neither file: a new `AGENTS.md` of the section alone.
    let p = Project::new("init_new_agents_md");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--agents-md"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("AGENTS.md");
    assert!(
        text.starts_with(&format!("{BEGIN}\n## heki\n")) && text.ends_with(&format!("{END}\n")),
        "{text}"
    );
    // `--yes` alone sets up no agent.
    let p = Project::new("init_no_agents");
    p.write("AGENTS.md", "# Agents\n");
    assert_eq!(p.heki(&["init", "--yes", "--no-recommend"]).0, 0);
    assert_eq!(p.read("AGENTS.md"), "# Agents\n");
    assert!(!p.dir.join(".claude").exists() && !p.dir.join(".agents").exists());
}

#[test]
fn the_skill_is_installed_for_each_agent_named() {
    let p = Project::new("init_skills");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--skill",
        "claude-code",
        "--skill",
        "codex",
        "--skill",
        "codex",
    ]);
    assert_eq!(code, 0, "{stderr}");
    for dir in [".claude/skills/heki", ".agents/skills/heki"] {
        for file in ["SKILL.md", "references/adopt.md"] {
            assert_eq!(
                p.read(&format!("{dir}/{file}")),
                repo_file(&format!("skills/heki/{file}"))
            );
        }
        let line = format!("Installed the heki Agent Skill (experimental) at {dir}\n");
        assert!(stderr.contains(&line), "{stderr}");
    }
    assert_eq!(stderr.matches("Installed").count(), 2, "{stderr}");
    // An installed skill is replaced only with `--force`: nothing is written before the refusal.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--skill", "codex"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        "error: .agents/skills/heki: the skill is already installed\n  = help: pass `--force` to replace it with the skill of this heki\n  = docs: https://heki.koxudaxi.dev/coding-agents/#install-the-skill\n"
    );
    assert!(!p.dir.join("heki.toml").exists());
    p.write(".agents/skills/heki/SKILL.md", "edited");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--skill",
        "codex",
        "--force",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        p.read(".agents/skills/heki/SKILL.md"),
        repo_file("skills/heki/SKILL.md")
    );

    // A file where the skill goes stays, even with `--force`.
    let p = Project::new("init_skill_taken");
    p.write(".claude/skills/heki", "a file");
    let args = ["init", "--yes", "--no-recommend", "--force", "--skill"];
    let (code, _, stderr) = p.heki(&[&args[..], &["claude-code"][..]].concat());
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "error: .claude/skills/heki: a file or a link is where the skill goes\n  = help: remove it\n"
        ),
        "{stderr}"
    );
    assert_eq!(p.read(".claude/skills/heki"), "a file");
    // The skills directory cannot be made: `.agents` is a file.
    p.write(".agents", "a file");
    let (code, _, stderr) = p.heki(&[&args[..], &["codex"][..]].concat());
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: .agents/skills/heki: cannot write the skill: "),
        "{stderr}"
    );
}

#[test]
fn files_that_cannot_be_parsed_stay_checked_and_are_listed_to_repair_by_default() {
    let p = Project::new("init_syntax_error_default");
    p.write("app.py", BLOCKING);
    p.write("broken.py", "def (:\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(!config.contains("extend-exclude"), "{config}");
    assert!(p.dir.join("heki-baseline.toml").exists());
    assert!(
        stderr.contains("1 file(s) cannot be parsed or decoded and stay checked: repair them, or run `heki init --force --exclude-unparseable` to exclude them: broken.py\n"),
        "{stderr}"
    );
    // The baseline records its report, so `heki check` passes, and it is checked once it is
    // repaired; a module that breaks later is a new report.
    assert!(
        p.read("heki-baseline.toml")
            .contains("{ rule_code = \"invalid-syntax\", path = \"broken.py\", target = \"\" }"),
        "{}",
        p.read("heki-baseline.toml")
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    p.write("broken.py", "x = 1\n")
        .write("later.py", "def (:\n");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.starts_with("later.py:1:5: invalid-syntax [error] "),
        "{stdout}"
    );
}

#[test]
fn the_question_about_files_that_cannot_be_parsed_is_answered_or_needs_an_option() {
    let p = Project::new("init_unparseable_question");
    p.write("app.py", BLOCKING);
    p.write("broken.py", "def (:\n");
    let args = [
        "--config",
        "heki.toml",
        "--no-recommend",
        "--baseline",
        "--agents-md",
    ];
    // Without a terminal the question stops the run and names the option that answers it.
    let (code, _, stderr) = p.heki(&[&["init"][..], &args].concat());
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("1 file(s) cannot be parsed or decoded: exclude them from the checks (`extend-exclude`) instead of repairing them?\n  = help: pass `--yes` to take the default answers, or answer this question with `--exclude-unparseable`\n"),
        "{stderr}"
    );
    assert!(!p.dir.join("heki.toml").exists());
    // No: the file stays checked and is listed to repair.
    let (code, _, stderr) = answered(&p, &args, "n\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(!p.read("heki.toml").contains("extend-exclude"));
    assert!(stderr.contains("stay checked"), "{stderr}");
    // Yes: it goes to `extend-exclude`.
    let p = Project::new("init_unparseable_question_yes");
    p.write("app.py", BLOCKING);
    p.write("broken.py", "def (:\n");
    let (code, _, stderr) = answered(&p, &args, "y\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki.toml").contains("extend-exclude"));
}

#[test]
fn the_repair_list_shows_the_file_names_and_only_the_exclusion_is_escaped() {
    let p = Project::new("init_repair_names");
    p.write("app.py", BLOCKING);
    p.write("data/a[1].py", "def (:\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("to exclude them: data/a[1].py\n"),
        "{stderr}"
    );
    assert!(!p.read("heki.toml").contains("extend-exclude"));
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--no-recommend",
        "--exclude-unparseable",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("heki.toml")
            .contains("extend-exclude = [\"./data/a[[]1[]].py\"]"),
        "{}",
        p.read("heki.toml")
    );
    assert!(
        stderr.contains("(`extend-exclude`): data/a[1].py\n"),
        "{stderr}"
    );
}

#[test]
fn files_that_cannot_be_parsed_are_found_without_recommend_and_baseline() {
    let p = Project::new("init_unparseable_no_analysis");
    p.write("app.py", "x = 1\n");
    p.write("broken.py", "def (:\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("1 file(s) cannot be parsed or decoded and stay checked: repair them, or run `heki init --force --exclude-unparseable` to exclude them: broken.py\n"),
        "{stderr}"
    );
    assert!(!p.read("heki.toml").contains("extend-exclude"));
    assert!(!p.dir.join("heki-baseline.toml").exists());

    // The exclusion is offered as well: without a terminal the question needs an answer.
    let p = Project::new("init_unparseable_no_analysis_question");
    p.write("app.py", "x = 1\n");
    p.write("broken.py", "def (:\n");
    let args = [
        "--config",
        "heki.toml",
        "--no-recommend",
        "--no-baseline",
        "--agents-md",
    ];
    let (code, _, stderr) = p.heki(&[&["init"][..], &args].concat());
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("1 file(s) cannot be parsed or decoded: exclude them from the checks"),
        "{stderr}"
    );
    assert!(!p.dir.join("heki.toml").exists());
    let (code, _, stderr) = answered(&p, &args, "y\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("heki.toml")
            .contains("extend-exclude = [\"./broken.py\"]")
    );
    assert!(!p.dir.join("heki-baseline.toml").exists());
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_fails_init_without_recommend_and_baseline() {
    use std::os::unix::fs::PermissionsExt as _;
    let p = Project::new("init_unreadable_no_analysis");
    p.write("app.py", "x = 1\n");
    p.write("locked.py", "x = 1\n");
    let locked = p.dir.join("locked.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--no-baseline"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("error: locked.py"), "{stderr}");
    assert!(p.dir.join("heki.toml").exists());
}

#[test]
fn exclude_unparseable_works_without_recommend_and_baseline() {
    let p = Project::new("init_exclude_only");
    p.write("app.py", "x = 1\n");
    p.write("broken.py", "def (:\n");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--no-baseline",
        "--exclude-unparseable",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.contains("extend-exclude = [\"./broken.py\"]"),
        "{config}"
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn files_that_cannot_be_analyzed_are_excluded_and_the_baseline_is_written() {
    let p = Project::new("init_syntax_error");
    p.write("app.py", BLOCKING);
    p.write("broken.py", "def (:\n");
    p.write("data/a[1].py", "class A:\n    def f(self\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--exclude-unparseable"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.contains(
            "baseline = \"heki-baseline.toml\"\n# files that cannot be parsed or decoded\nextend-exclude = [\"./broken.py\", \"./data/a[[]1[]].py\"]\n"
        ),
        "{config}"
    );
    assert!(p.dir.join("heki-baseline.toml").exists());
    assert!(
        stderr.contains(
            "heki.toml excludes 2 file(s) that cannot be parsed or decoded (`extend-exclude`): broken.py, data/a[1].py\n"
        ),
        "{stderr}"
    );
    // The configuration holds: `heki check` finds the baseline's reports and no file error.
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("syntax error"), "{stderr}");
}

#[test]
fn a_root_file_that_does_not_parse_leaves_the_same_name_below_checked() {
    let p = Project::new("init_root_exclude");
    p.write("app.py", "def (:\n");
    p.write("pkg/__init__.py", "");
    p.write("pkg/app.py", BLOCKING);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--exclude-unparseable"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("heki.toml")
            .contains("extend-exclude = [\"./app.py\"]")
    );
    // `pkg/app.py` is still analyzed: its reports are in the baseline, and `app.py` is no error.
    assert!(p.read("heki-baseline.toml").contains("pkg/app.py"));
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("syntax error"), "{stderr}");
}

/// As in Ruff: `./app.py` is anchored to the project root, `/app.py` is an absolute path that no
/// project file has, and `app.py` matches at any depth.
#[test]
fn a_leading_dot_slash_anchors_an_exclude_pattern_and_a_leading_slash_is_absolute() {
    for (pattern, checked) in [
        ("./app.py", vec!["pkg/app.py"]),
        ("/app.py", vec!["app.py", "pkg/app.py"]),
        ("app.py", vec![]),
    ] {
        let p = Project::new("init_exclude_forms");
        p.write("app.py", "def (:\n");
        p.write("pkg/__init__.py", "");
        p.write("pkg/app.py", "def (:\n");
        p.write("heki.toml", &format!("extend-exclude = [\"{pattern}\"]\n"));
        let (_, stdout, stderr) = p.heki(&["check"]);
        for file in ["app.py", "pkg/app.py"] {
            let seen = stdout
                .lines()
                .any(|l| l.starts_with(&format!("{file}:1:5: invalid-syntax ")));
            assert_eq!(
                seen,
                checked.contains(&file),
                "{pattern} {file}: {stdout}{stderr}"
            );
        }
    }
}

#[test]
fn the_baseline_is_of_the_project_without_the_files_that_do_not_parse() {
    let p = Project::new("init_baseline_after_exclusion");
    // While `time.py` is analyzed, `time` is the project's module and `time.sleep` blocks nothing
    // known; left out, it is the standard library's.
    p.write("time.py", "def (:\n");
    p.write("app.py", BLOCKING);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--exclude-unparseable"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki-baseline.toml").contains("EFF101"));
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_backslash_in_the_name_of_a_file_that_does_not_parse_is_escaped() {
    let p = Project::new("init_backslash_exclude");
    p.write("app.py", BLOCKING);
    p.write("a\\b.py", "def (:\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--exclude-unparseable"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki.toml").contains("extend-exclude"));
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_file_that_does_not_decode_is_excluded_like_one_that_does_not_parse() {
    let p = Project::new("init_undecodable");
    p.write("a.py", "x = 1\n").write("bad.py", "def f(:\n");
    std::fs::write(p.dir.join("b.py"), b"x = '\xff'\n").unwrap();
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--exclude-unparseable"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.contains("extend-exclude = [\"./b.py\", \"./bad.py\"]"),
        "{config}"
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        !stderr.contains("could not be parsed or decoded"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_not_excluded_though_an_undecodable_one_is_and_keeps_the_exit_code()
{
    use std::os::unix::fs::PermissionsExt as _;
    let p = Project::new("init_unreadable");
    p.write("app.py", BLOCKING);
    p.write("latin.py", "");
    std::fs::write(p.dir.join("latin.py"), b"x = '\xe9'\n").unwrap();
    p.write("locked.py", "x = 1\n");
    let locked = p.dir.join("locked.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--no-recommend",
        "--baseline",
        "--exclude-unparseable",
    ]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{stderr}");
    // The undecodable file is excluded; the locked one is only reported.
    let config = p.read("heki.toml");
    assert!(
        config.contains("extend-exclude = [\"./latin.py\"]"),
        "{config}"
    );
    assert!(stderr.contains("baseline"), "{stderr}");
}

#[test]
fn fixture_data_folders_are_no_proposed_source_roots() {
    let p = Project::new("init_fixture_data_src");
    p.write("pkg/__init__.py", "");
    p.write("tests/test_a.py", "import pkg\n");
    p.write("tests/data/expected/main/__init__.py", "x = 1\n");
    p.write("tests/data/expected/main/x.py", "x = 1\n");
    p.write(
        "tests/data/input/proj/app.py",
        "import sub.mod\nimport main.x\n",
    );
    p.write("tests/data/input/proj/sub/mod.py", "v = 1\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        !p.read("heki.toml").contains("src"),
        "{}",
        p.read("heki.toml")
    );
}

#[test]
fn a_data_subpackage_of_the_real_package_stays_in_src() {
    let p = Project::new("init_data_subpackage_lib");
    p.write("lib/app/__init__.py", "");
    p.write("lib/app/data/__init__.py", "ROWS = []\n");
    p.write("lib/app/main.py", "from app.data import ROWS\n");
    p.write("tests/test_a.py", "import app.main\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    assert!(text.contains("src = [\"lib\"]"), "{text}");
}

/// The section is the three lines "Architecture rules with agents" in `docs/coding-agents.md`
/// gives, word for word: what a finished change needs, with no rule and no step of the work.
#[test]
fn the_instruction_section_is_the_policy_of_the_page() {
    let p = Project::new("init_section_general");
    p.write("app.py", BLOCKING);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--agents-md"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("AGENTS.md");
    let section = (text.split_once(&format!("{BEGIN}\n## heki\n")))
        .and_then(|(_, rest)| rest.split_once(END))
        .map(|(section, _)| section)
        .unwrap_or_else(|| panic!("{text}"));
    let page = repo_file("docs/coding-agents.md");
    let (_, after) = (page.split_once("\n## Architecture rules with agents\n")).unwrap();
    let policy: Vec<&str> = (after.lines())
        .skip_while(|line| !line.starts_with('>'))
        .take_while(|line| line.starts_with('>'))
        .map(|line| line.trim_start_matches('>'))
        .collect();
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(words(section), words(&policy.join("\n")));
    for absent in [
        "--touched",
        "batching",
        "test",
        "EFF",
        "MUT",
        "OPT",
        "IMP",
        "DATA",
    ] {
        assert!(!section.contains(absent), "{absent}: {section}");
    }
}

#[test]
fn a_baseline_there_is_replaced_only_with_force() {
    let p = Project::new("init_baseline_there");
    p.write("app.py", BLOCKING);
    p.write("heki-baseline.toml", "old");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!(
            "error: heki-baseline.toml: the file is there already\n  = help: pass `--force` to replace it\n  = docs: {DOCS}\n"
        )
    );
    assert!(!p.dir.join("heki.toml").exists());
    assert_eq!(p.read("heki-baseline.toml"), "old");
    p.write(
        ".github/CODEOWNERS",
        "/heki.toml @team\n/heki-baseline.toml @team\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--baseline", "--no-recommend", "--force"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stderr,
        format!(
            "Created heki.toml\nUpdated heki-baseline.toml (1 entries, 1 diagnostic(s))\n\n{RECORDED_BLOCKING}\n.github/CODEOWNERS gives heki.toml and heki-baseline.toml an owner.\n{NEXT}"
        )
    );
    assert_eq!(p.heki(&["check"]).0, 0);
}

#[test]
fn files_that_cannot_be_read_or_written_stop_the_run() {
    // A directory where the configuration goes.
    let p = Project::new("init_unwritable");
    std::fs::create_dir_all(p.dir.join("heki.toml")).unwrap();
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: heki.toml: cannot write the file: "),
        "{stderr}"
    );
    // A directory where the baseline goes: the configuration that names it is not written.
    let p = Project::new("init_unwritable_baseline");
    p.write("app.py", BLOCKING);
    std::fs::create_dir_all(p.dir.join("heki-baseline.toml")).unwrap();
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--force"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: heki-baseline.toml: cannot write the file: "),
        "{stderr}"
    );
    assert!(!p.dir.join("heki.toml").exists());
    // A `pyproject.toml` that is not TOML, or not text, stops the run before any question.
    let p = Project::new("init_bad_pyproject");
    p.write("pyproject.toml", "[project\n");
    let (code, _, stderr) = p.heki(&["init"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: pyproject.toml: cannot read the TOML: "),
        "{stderr}"
    );
    std::fs::write(p.dir.join("pyproject.toml"), b"\xff\xfe").unwrap();
    let (code, _, stderr) = p.heki(&["init"]);
    assert_eq!(code, 2);
    assert!(stderr.starts_with("error: pyproject.toml: "), "{stderr}");
    assert_eq!(files(&p.dir).len(), 1);
}

#[test]
fn each_question_needs_an_answer_or_an_option() {
    let p = Project::new("init_open_questions");
    p.write("app.py", BLOCKING);
    let open = |args: &[&str]| {
        let (code, _, stderr) = p.heki(&[&["init", "--config", "heki.toml"][..], args].concat());
        assert_eq!(code, 2, "{stderr}");
        stderr
    };
    assert_eq!(
        open(&["--no-recommend"]),
        format!(
            "error: `heki init` needs an answer, and the standard input is not a terminal: heki check reports 1 diagnostic(s) now: record them in a Ratchet baseline, heki-baseline.toml?\n  = help: pass `--yes` to take the default answers, or answer this question with `--baseline` or `--no-baseline`\n{AGENT_HELP}  = docs: {DOCS}\n"
        )
    );
    assert_eq!(
        open(&["--no-recommend", "--no-baseline"]),
        format!(
            "error: `heki init` needs an answer, and the standard input is not a terminal: Set up coding agents (the Agent Skill, AGENTS.md)?\n  = help: pass `--yes` to take the default answers, or answer this question with `--skill` and `--agents-md`\n{AGENT_HELP}  = docs: {DOCS}\n"
        )
    );
    assert_eq!(files(&p.dir).len(), 2);

    // The instruction files the project has take the section, by default.
    let p = Project::new("init_open_sections");
    p.write("AGENTS.md", "# Agents\n");
    p.write("CLAUDE.md", "# Claude\n");
    let (code, _, stderr) = answered(&p, &["--no-recommend"], "\ny\nn\nn\n\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Codex in .agents/skills/heki? [Y/n] Add a heki section to AGENTS.md and CLAUDE.md? [Y/n] Created heki.toml\nUpdated AGENTS.md\nUpdated CLAUDE.md\n"),
        "{stderr}"
    );
    for file in ["AGENTS.md", "CLAUDE.md"] {
        assert_eq!(p.read(file).matches(BEGIN).count(), 1);
    }
}

#[test]
fn a_module_heki_sees_none_of_gets_no_proposed_wall() {
    let p = Project::new("init_wall_basis");
    // The first function of each module is a coroutine: a wall against blocking calls is proposed
    // only around code an event loop runs.
    let three = |call: &str| -> String {
        ["a", "b", "c"]
            .iter()
            .map(|f| {
                let def = if *f == "a" { "async def" } else { "def" };
                format!("{def} {f}(x):\n    return {call}\n\n\n")
            })
            .collect()
    };
    p.write("app/__init__.py", "")
        .write("app/pure.py", &three("x + 1"))
        .write(
            "app/facade.py",
            &format!("import fastnative\n\n\n{}", three("fastnative.run(x)")),
        );
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    // Each function of `app.facade` calls a library name heki has no catalog entry for: the
    // commented keys propose no wall around it, only around the module heki sees whole.
    assert!(text.contains("app.pure"), "{text}");
    assert!(!text.contains("app.facade"), "{text}");
}

/// The console block of `doc` that runs `heki init` and prints what it asks and writes: the
/// options of its command line, and its lines without the indentation of the list item that may
/// hold it.
fn init_transcript(doc: &str) -> (Vec<String>, Vec<String>) {
    let lines: Vec<&str> = doc.lines().collect();
    let command = (0..lines.len())
        .find(|&i| {
            lines[i].trim_start().starts_with("$ ")
                && lines[i].contains(" heki init")
                && lines
                    .get(i + 1)
                    .is_some_and(|next| !next.trim_start().starts_with('$'))
        })
        .expect("the heki init command of the transcript");
    let indent = &lines[command][..lines[command].len() - lines[command].trim_start().len()];
    let (_, options) = lines[command].split_once(" heki init").unwrap();
    let options = options.split_whitespace().map(str::to_owned).collect();
    let printed = lines[command + 1..]
        .iter()
        .take_while(|line| line.trim_start() != "```")
        .map(|line| line.strip_prefix(indent).unwrap_or(line).to_string())
        .collect();
    (options, printed)
}

/// Counts in a line, so that a transcript of three reports matches a project with one.
fn without_counts(line: &str) -> String {
    line.chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect()
}

#[test]
fn the_transcript_of_the_page_is_what_heki_init_prints() {
    let (options, transcript) = init_transcript(&repo_file("docs/getting-started.md"));
    assert_eq!(options, ["--contracts", "high"]);
    // Every line is a prompt or a line of the summary, as heki prints them.
    let p = sample_service("init_transcript");
    p.write("handler.py", BLOCKING);
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let (code, _, stderr) = answered(&p, &options, "\n\n\n");
    assert_eq!(code, 0, "{stderr}");
    let printed = without_counts(&stderr);
    for line in &transcript {
        assert!(printed.contains(&without_counts(line)), "{line}: {stderr}");
    }
}

/// The comment on `target-version` says where the value comes from: the oldest Python that
/// `requires-python` allows, or the oldest heki supports when it allows older ones too, or the
/// nearest when it allows none heki supports.
#[test]
fn the_target_version_comment_says_where_the_value_comes_from() {
    for (requires, line) in [
        (
            ">=3.12",
            "target-version = \"py312\"  # the oldest Python that `requires-python` allows\n",
        ),
        (
            ">=3.10",
            "target-version = \"py311\"  # the oldest Python heki supports that `requires-python` allows (it starts at 3.10)\n",
        ),
        (
            "<3.12",
            "target-version = \"py311\"  # the oldest Python heki supports that `requires-python` allows\n",
        ),
        (
            ">=3.16",
            "target-version = \"py315\"  # `requires-python` allows no Python heki supports (3.11 to 3.15): the nearest one\n",
        ),
    ] {
        let p = Project {
            dir: fresh_dir("init_target_version_comment"),
        };
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"demo\"\nversion = \"0.1.0\"\nrequires-python = \"{requires}\"\n"),
        )
        .write("demo/__init__.py", "def f(x: int) -> int:\n    return x\n");
        let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
        assert_eq!(code, 0, "{stderr}");
        let config = p.read("heki.toml");
        assert!(config.contains(line), "{requires}: {config}");
    }
}

/// A rule that runs by default is named in `extend-select` only for its heuristic reports, and
/// the comment says so: the line does not read as turning the rule on.
#[test]
fn a_default_rule_named_for_its_heuristic_reports_is_said_to_be_on_already() {
    let p = Project::new("init_heuristic_of_default_rule");
    p.write("app/__init__.py", "")
        .write(
            "app/net.py",
            "import time\n\n\ndef wait(seconds: float) -> None:\n    time.sleep(seconds)\n\n\ndef maybe_wait(flag: bool) -> None:\n    if flag:\n        wait(1.0)\n",
        )
        .write(
            "app/api.py",
            "from app.net import maybe_wait\n\n\nasync def a(flag: bool) -> None:\n    maybe_wait(flag)\n",
        );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--config", "heki.toml"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.contains(
            "# extend-select = [\"EFF101\"]  # adds the heuristic reports of EFF101 (on already)\n"
        ),
        "{config}"
    );
}

/// A slow analysis shows a spinner on stderr for a person watching a terminal, erased before
/// anything else is printed; a run whose stderr is no terminal (a script, CI) prints only the
/// summary.
#[test]
fn the_analyses_show_a_spinner_only_on_a_terminal() {
    let p = Project::new("init_progress");
    p.write("app.py", BLOCKING).write("lib.py", "x = 1\n");
    let out = heki_command()
        .args(["init", "--yes", "--config", "heki.toml"])
        .current_dir(&p.dir)
        .env("HEKI_PROGRESS_NOW", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.starts_with("\r⠋ Analyzing 2 files\x1b[K")
            && stderr.contains("\r⠋ Analyzing 2 files for heki recommend\x1b[K"),
        "{stderr:?}"
    );
    assert!(
        stderr.contains("\r\x1b[2KCreated heki.toml\n"),
        "{stderr:?}"
    );
    let q = Project::new("init_progress_piped");
    q.write("app.py", BLOCKING).write("lib.py", "x = 1\n");
    let (code, _, stderr) = q.heki(&["init", "--yes", "--config", "heki.toml"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.starts_with("Created heki.toml\n"), "{stderr:?}");
    assert!(!stderr.contains('\x1b'), "{stderr:?}");
}

/// The comment above the contracts `--contracts high` writes enabled.
const ENABLED: &str = "\
# The contracts the code keeps with high confidence, enabled: a change that breaks one fails
# heki check, and the report's help is the contract's `message`. Each is a
# decision once you keep it, so move it in a reviewed change. A test that needs the state a
# contract keeps to its owners reads it through their functions, or a person adds the test module
# to the contract's allowed list. `heki recommend` shows the evidence of each.
";

/// The contract of `tests/sample_service`, kept with high confidence, as `heki init` writes it
/// enabled, in a file whose tables are named with `prefix`.
fn order_writers(prefix: &str) -> String {
    format!(
        "[[{prefix}write-owners]]\nname = \"Order.* writers\"\ntargets = [\"app.models.Order.*\"]\n\
         allowed-writers = [\"app.store\"]\nmessage = \"only the functions of `app.store` \
         and methods through their own receiver change these attributes after their object is \
         constructed: change them there, or ask a maintainer to change this contract\"\n\
         own-receiver = \"allow\"  # with app.models.Order.*, a method writing its own attributes \
         through self stays allowed\n"
    )
}

/// The summary line of a run that enables the contract of `tests/sample_service`.
const ENABLES_ORDER: &str = "heki.toml enables the 1 contract(s) the code keeps with high confidence (1 write-owners), and heki check fails on a change that breaks one. Look over them before you commit heki.toml.\n";

/// A write of `Order.items` outside `app.store`, the owner of the contract of
/// `tests/sample_service`.
const ORDER_RESET: &str =
    "from app.models import Order\n\n\ndef reset(order: Order) -> None:\n    order.items = []\n";

/// `heki check` of `p` as concise lines, and its exit code.
fn concise(p: &Project) -> (i32, String) {
    let (code, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    (code, stdout)
}

#[test]
fn high_writes_the_ready_contracts_enabled_and_heki_check_keeps_them() {
    let p = sample_service("init_contracts_high");
    p.write("handler.py", BLOCKING);
    let (code, stdout, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    // `sample_service` has only a fine-grained `write-owners` candidate: `--contracts high`
    // omits it and leaves `heki.toml` lean with `[lint] inline-suppressions = "report"`.
    assert_eq!(
        p.read("heki.toml"),
        format!(
            "{HEADER}target-version = \"py311\"  # the oldest Python that `requires-python` allows\n\
             baseline = \"heki-baseline.toml\"\n{LINT_SECTION}"
        )
    );
    assert!(
        stderr.contains(
            "`--contracts high` enables no contract: heki recommend found no `effect-boundaries` contract the code keeps with high confidence.\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "heki recommend found 1 fine-grained ownership candidate(s): run `heki recommend` to inspect them.\n"
        ),
        "{stderr}"
    );
    assert_eq!(concise(&p), (0, String::new()));

    // `--contracts all` is the explicit opt-in escape hatch that enables every ready contract
    // across all four kinds, including `write-owners`.
    let (code, stdout, stderr) = p.heki(&["init", "--yes", "--force", "--contracts", "all"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert_eq!(
        p.read("heki.toml"),
        format!(
            "{HEADER}target-version = \"py311\"  # the oldest Python that `requires-python` allows\n\
             baseline = \"heki-baseline.toml\"\n{LINT_SECTION}\n{ENABLED}{}",
            order_writers("")
        )
    );
    assert!(stderr.contains(ENABLES_ORDER), "{stderr}");
    assert!(!stderr.contains("commented out"), "{stderr}");
    // The baseline holds what heki check reports now, and the contract reports nothing.
    assert_eq!(concise(&p), (0, String::new()));
    // A change crossing it fails the run, with the table's message as the help.
    p.write("app/agent_edit.py", ORDER_RESET);
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("app/agent_edit.py:5:5: MUT201 [error, heuristic] `reset` writes `app.models.Order.items`"),
        "{stdout}"
    );
    let (_, stdout, _) = p.heki(&["check", "--output-format", "json"]);
    let reports: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    assert!(
        reports[0]["help"].as_str().unwrap().starts_with(
            "only the functions of `app.store` and methods through their own receiver change \
             these attributes after their object is constructed: change them there, or ask a \
             maintainer to change this contract; "
        ),
        "{stdout}"
    );
}

#[test]
fn yes_takes_the_default_answer_and_leaves_the_contracts_commented_out() {
    let p = backend_project("init_contracts_default");
    let dry_run = |args: &[&str]| {
        let (code, stdout, stderr) = p.heki(&[&["init", "--yes", "--dry-run"][..], args].concat());
        assert_eq!(code, 0, "{stderr}");
        (stdout, stderr)
    };
    let (default, stderr) = dry_run(&[]);
    assert_eq!(
        dry_run(&["--contracts", "commented"]),
        (default.clone(), stderr.clone())
    );
    assert!(default.contains("+# [[effect-boundaries]]\n"), "{default}");
    assert!(!default.contains("\n+[[effect-boundaries]]\n"), "{default}");
    // Nothing is written, so the option alone writes them enabled.
    assert!(
        stderr.contains("Keeping them is the maintainers' decision: `heki init --contracts high` writes them enabled.\n"),
        "{stderr}"
    );
    // Run twice with `heki check` and `heki recommend` between them, it prints the same bytes.
    let high = dry_run(&["--contracts", "high"]);
    assert!(high.0.contains("\n+[[effect-boundaries]]\n"), "{}", high.0);
    assert_eq!(p.heki(&["check"]).0, 0);
    assert_eq!(p.heki(&["recommend"]).0, 0);
    assert_eq!(dry_run(&["--contracts", "high"]), high);
    // The preview of `--contracts commented`, which the skill shows when the user wants no wall
    // enabled, is what the command then writes.
    let before = files(&p.dir);
    apply(&p, &default);
    let previewed = files(&p.dir);
    assert_ne!(previewed, before);
    for written in previewed.keys().filter(|f| !before.contains_key(*f)) {
        std::fs::remove_file(p.dir.join(written)).unwrap();
    }
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "commented"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(files(&p.dir), previewed);
}

#[test]
fn the_contracts_question_needs_an_answer_or_an_option_without_a_terminal() {
    let p = backend_project("init_contracts_open");
    let others = [
        "init",
        "--config",
        "heki.toml",
        "--no-baseline",
        "--agents-md",
    ];
    // Every other question has its option: the last one is left open, and nothing is written.
    let before = files(&p.dir);
    let (code, _, stderr) = p.heki(&others);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(
        stderr,
        format!(
            "error: `heki init` needs an answer, and the standard input is not a terminal: Enable the 1 contract(s) the code keeps with high confidence (1 effect-boundaries), with `src = [\"backend\"]`, the source roots they are named under, so that heki check fails on a change that breaks one?\n  = help: pass `--yes` to take the default answers, or answer this question with `--contracts high` or `--contracts commented`\n  = docs: {DOCS}\n"
        )
    );
    assert_eq!(files(&p.dir), before);
    let (code, _, stderr) = p.heki(&[&others[..], &["--contracts", "commented"]].concat());
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki.toml").contains("\n# [[effect-boundaries]]\n"));
}

#[test]
fn a_terminal_is_asked_last_and_only_when_a_contract_can_be_enabled() {
    let p = backend_project("init_contracts_asked");
    let others = ["--config", "heki.toml", "--no-baseline", "--agents-md"];
    let question = "Enable the 1 contract(s) the code keeps with high confidence (1 effect-boundaries), with `src = [\"backend\"]`, the source roots they are named under, so that heki check fails on a change that breaks one? [y/N] ";
    // The input ends before an answer: nothing is written.
    let before = files(&p.dir);
    let (code, _, stderr) = answered(&p, &others, "");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "heki init in .: Enter takes the answer in capitals.\n{question}error: the input ended before an answer: nothing was written\n"
        )),
        "{stderr}"
    );
    assert_eq!(files(&p.dir), before);
    // Enter keeps them commented out.
    let (code, _, stderr) = answered(&p, &others, "\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains(question), "{stderr}");
    assert!(p.read("heki.toml").contains("\n# [[effect-boundaries]]\n"));
    // `y` enables them.
    let (code, _, stderr) = answered(&p, &[&others[..], &["--force"]].concat(), "y\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(&format!("{question}Updated heki.toml\n")),
        "{stderr}"
    );
    assert!(
        p.read("heki.toml")
            .ends_with(&format!("\n{ENABLED}{PRICING_BOUNDARY}"))
    );
    assert_eq!(concise(&p).0, 1);

    // No coarse contract on `sample_service` (only a medium-confidence `write-owners`): no
    // question is asked, and `--contracts high` enables nothing.
    let q = sample_service("init_contracts_medium");
    q.write("app/admin.py", "def reset(o) -> None:\n    o.items = []\n");
    let (code, _, stderr) = answered(&q, &others, "");
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("Enable the"), "{stderr}");
    let (code, _, stderr) =
        q.heki(&[&["init", "--force", "--contracts", "high"][..], &others[..]].concat());
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("\n`--contracts high` enables no contract: heki recommend found no `effect-boundaries` contract the code keeps with high confidence.\n"),
        "{stderr}"
    );
    let text = q.read("heki.toml");
    assert!(
        !text.contains("write-owners") && !text.contains(ENABLED),
        "{text}"
    );

    // A project with zero contracts of any kind prints the plain "found none" message.
    let empty = Project::new("init_contracts_none");
    empty.write("app.py", "def f() -> int:\n    return 1\n");
    let (code, _, stderr) = empty.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("\n`--contracts high` enables no contract: heki recommend found none the code keeps with high confidence.\n"),
        "{stderr}"
    );
}

#[test]
fn every_ready_contract_is_enabled_and_the_commented_ones_are_the_first_three_of_a_kind() {
    let p = Project::new("init_contracts_past_the_cap");
    p.write("app/__init__.py", "");
    let mut uses = String::new();
    // Each meter's attribute has a name no other class has, so each class gets its pattern.
    for name in ["A", "B", "C", "D"] {
        let module = name.to_lowercase();
        p.write(
            &format!("app/meter_{module}.py"),
            &format!(
                "class Meter{name}:\n    def __init__(self) -> None:\n        self._{module}_ticks = 0\n\n\
                 \x20   def ticks(self) -> int:\n        return self._{module}_ticks\n"
            ),
        );
        let _ = writeln!(uses, "from app.meter_{module} import Meter{name}");
    }
    for function in ["first", "second"] {
        p.write(
            &format!("app/{function}.py"),
            &format!(
                "{uses}\n\ndef {function}() -> int:\n    return MeterA().ticks() + MeterB().ticks() + \
                 MeterC().ticks() + MeterD().ticks()\n"
            ),
        );
    }
    // Under the default coarse preset, fine-grained `read-owners` are omitted and the user is
    // pointed to `heki recommend`.
    let (code, _, stderr) = answered(
        &p,
        &["--config", "heki.toml", "--no-baseline", "--agents-md"],
        "",
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("Enable the"), "{stderr}");
    assert!(
        stderr.contains(
            "heki recommend found 4 fine-grained ownership candidate(s): run `heki recommend` to inspect them.\n"
        ),
        "{stderr}"
    );
    assert!(!p.read("heki.toml").contains("read-owners"));

    // With `--contracts all`, every ready contract across all four kinds is enabled.
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--contracts", "all"]);
    assert_eq!(code, 0, "{stderr}");
    let enabled = p.read("heki.toml");
    let names: Vec<&str> = (enabled.lines())
        .filter_map(|line| line.strip_prefix("name = "))
        .collect();
    assert_eq!(
        names,
        [
            "\"MeterA._[!_]* readers\"",
            "\"MeterB._[!_]* readers\"",
            "\"MeterC._[!_]* readers\"",
            "\"MeterD._[!_]* readers\""
        ],
        "{enabled}"
    );
    assert!(!enabled.contains("\n# [["), "{enabled}");
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn a_dry_run_with_the_contracts_enabled_applies_to_a_project_that_checks_clean() {
    let p = backend_project("init_contracts_dry_run");
    let (code, patch, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--dry-run"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "heki.toml enables the 1 contract(s) the code keeps with high confidence (1 effect-boundaries)"
        ),
        "{stderr}"
    );
    assert!(
        patch.contains("+++ b/heki-baseline.toml\n")
            && patch.contains("\n+[[effect-boundaries]]\n"),
        "{patch}"
    );
    apply(&p, &patch);
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn the_pyproject_table_takes_the_contracts_enabled() {
    let p = sample_service("init_contracts_pyproject");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--config",
        "pyproject.toml",
        "--contracts",
        "all",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("pyproject.toml");
    assert!(
        text.ends_with(&format!("[tool.heki]\ntarget-version = \"py311\"  # the oldest Python that `requires-python` allows\n{PYPROJECT_LINT_SECTION}\n{ENABLED}{}", order_writers("tool.heki."))),
        "{text}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/agent_edit.py", ORDER_RESET);
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("MUT201 [error, heuristic]"), "{stdout}");
}

#[test]
fn the_option_needs_recommend_and_an_existing_configuration_needs_force() {
    let p = sample_service("init_contracts_refused");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend", "--contracts", "high"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with(
            "error: the argument '--no-recommend' cannot be used with '--contracts <WHICH>'\n"
        ),
        "{stderr}"
    );
    p.write("heki.toml", "[lint]\nselect = [\"EFF\"]\n");
    let before = files(&p.dir);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "all"]);
    assert_eq!(code, 2);
    assert!(
        stderr.starts_with("error: heki.toml: the project has a heki configuration already\n"),
        "{stderr}"
    );
    assert_eq!(files(&p.dir), before);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--contracts", "all"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki.toml").ends_with(&order_writers("")));
}

#[test]
fn a_contract_short_of_high_confidence_stays_commented_out_beside_one_enabled() {
    // A report the trial finds under an inline suppression may be a crossing: the contract is of
    // medium confidence. It stays commented out above the contract of high confidence enabled
    // beside it, and the summary says where the other keys are.
    let p = sample_service("init_contracts_suppressed");
    p.write("app/util.py", "def push(xs: list[str], x: str) -> None:\n    xs.append(x)\n")
        .write(
            "app/admin.py",
            "from app.models import Order\nfrom app.util import push\n\n\n\
             def sneak(order: Order) -> None:\n    push(order.items, \"x\")  # heki: ignore[MUT201]\n",
        )
        .write(
            "app/meter.py",
            "class Meter:\n    def __init__(self) -> None:\n        self._ticks = 0\n\n\
             \x20   def ticks(self) -> int:\n        return self._ticks\n",
        );
    for function in ["first", "second"] {
        p.write(
            &format!("app/{function}.py"),
            &format!(
                "from app.meter import Meter\n\n\ndef {function}() -> int:\n    return Meter().ticks()\n"
            ),
        );
    }
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "all"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    let (commented, enabled) = text.split_once(ENABLED).expect(&text);
    assert!(
        commented.contains("\n# [[write-owners]]\n# name = \"Order.* writers\"\n"),
        "{text}"
    );
    assert!(
        enabled.starts_with("[[read-owners]]\nname = \"Meter._[!_]* readers\"\n"),
        "{text}"
    );
    assert!(!enabled.contains("write-owners"), "{text}");
    assert!(
        stderr.contains("\nheki.toml enables the 1 contract(s) the code keeps with high confidence (1 read-owners), and heki check fails on a change that breaks one. Look over them before you commit heki.toml.\nheki.toml holds the other keys heki recommend proposes, commented out: review them (`heki recommend` shows the evidence of each) and remove the `#` of those you keep.\n"),
        "{stderr}"
    );
    assert_eq!(concise(&p), (0, String::new()));
}

/// The files of a project whose modules below `backend` import each other as from a source root
/// there: `heki recommend` proposes `src = ["backend"]` and names its contract of high confidence,
/// on `pricing`, under it. `heki check` without `src` sees no import of `config.env`.
fn backend_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "backend/config/env.py",
        "import time\n\n\ndef load():\n    time.sleep(1)\n    return {}\n",
    )
    .write(
        "backend/main.py",
        "from config.env import load\n\n\nasync def handler():\n    return load()\n",
    )
    .write(
        "backend/pricing.py",
        "def price_0() -> int:\n    return 0\n\n\ndef price_1() -> int:\n    return 1\n\n\n\
         def price_2() -> int:\n    return 2\n\n\nasync def serve() -> int:\n    return price_0()\n",
    );
    p
}

/// The source roots `heki init` writes with the contract of [`backend_project`] enabled.
const BACKEND_SRC: &str = "\n# The source roots `heki recommend` proposes: the modules below them are named as the imports\n\
     # of the project name them, and the contracts enabled below use those names.\n\
     src = [\"backend\"]\n";

/// The contract of [`backend_project`] as `heki init` writes it enabled.
const PRICING_BOUNDARY: &str = "[[effect-boundaries]]\nname = \"pricing without blocking calls\"\n\
     scopes = [\"pricing\"]\nforbid = [\"blocking\"]\nmessage = \"no function here reaches a \
     blocking call: await an async client or move the call out of these modules, or ask a \
     maintainer to change this contract\"\n";

#[test]
fn high_enables_the_proposed_src_with_the_contracts_and_the_baseline_is_read_with_it() {
    // A report `heki check` shows now, and one it shows only once `src` resolves `config.env`.
    let p = backend_project("init_contracts_src");
    p.write(
        "backend/jobs.py",
        "import time\n\n\nasync def wait() -> None:\n    time.sleep(1)\n",
    );
    assert_eq!(concise(&p).0, 1);
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        p.read("heki.toml"),
        format!(
            "{HEADER}baseline = \"heki-baseline.toml\"\n{BACKEND_SRC}{LINT_SECTION}\n{ENABLED}{PRICING_BOUNDARY}"
        )
    );
    // The baseline holds both: it is of the configuration written, `src` included.
    assert!(
        stderr.starts_with(
            "Created heki.toml\nCreated heki-baseline.toml (2 entries, 2 diagnostic(s))\n\n\
             heki-baseline.toml records 2 report(s), which heki check no longer shows:\n\
             backend/jobs.py:5:5: EFF101 [error] `wait` runs the waiting call `time.sleep` on the \
             event loop\nbackend/main.py:5:12: EFF101 [error] `config.env.load` always runs the \
             waiting call `time.sleep` on the event loop (1 call down, on every path)\n\
             `heki check --no-baseline` shows them.\n\n\
             heki.toml enables the 1 contract(s) the code keeps with high confidence (1 \
             effect-boundaries), and heki check fails on a change that breaks \
             one. It sets `src = [\"backend\"]` too, the source roots they are named under. Look \
             over them before you commit heki.toml.\n"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("commented out"), "{stderr}");
    assert_eq!(concise(&p), (0, String::new()));
    // A function of `pricing` that reaches the blocking call through the import `src` resolves
    // fails the run.
    p.write(
        "backend/pricing.py",
        "from config.env import load\n\n\ndef price_3() -> dict:\n    return load()\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("EFF201 [error, heuristic] `price_3` reaches sleep"),
        "{stdout}"
    );
}

#[test]
fn src_stays_commented_out_with_the_contracts_unless_they_are_enabled() {
    let p = backend_project("init_contracts_src_asked");
    let others = ["--config", "heki.toml", "--agents-md"];
    // The question shows `src`, and No leaves it commented out with the contract.
    let (code, _, stderr) = answered(&p, &[&others[..], &["--no-baseline"]].concat(), "\n");
    assert_eq!(code, 0, "{stderr}");
    let question = "Enable the 1 contract(s) the code keeps with high confidence (1 effect-boundaries), with `src = [\"backend\"]`, the source roots they are named under, so that heki check fails on a change that breaks one? [y/N] ";
    assert!(stderr.contains(question), "{stderr}");
    let text = p.read("heki.toml");
    assert!(
        text.contains("\n# src = [\"backend\"]\n\n# [[effect-boundaries]]\n")
            && !text.contains(ENABLED),
        "{text}"
    );
    assert!(
        stderr.contains("\nheki recommend found 1 contract(s) the code keeps with high confidence (1 effect-boundaries), with `src = [\"backend\"]`, the source roots they are named under. Keeping them is the maintainers' decision: `heki init --force --contracts high` writes them enabled.\n"),
        "{stderr}"
    );
    // Without `src`, `heki check` reports nothing, so the baseline question waits for the answer
    // that sets it, and comes after it.
    let force = [&["--force"][..], &others[..]].concat();
    let (code, _, stderr) = answered(&p, &force, "y\n");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.ends_with(&format!(
            "{question}heki check reports 1 diagnostic(s) now: record them in a Ratchet baseline, heki-baseline.toml? [Y/n] error: the input ended before an answer: nothing was written\n  = help: answer each question, or pass `--yes` to take the default answers\n  = docs: {DOCS}\n"
        )),
        "{stderr}"
    );
    // Without a terminal, it needs an answer like the others.
    let high = [&["init"][..], &force, &["--contracts", "high"]].concat();
    let (code, _, stderr) = p.heki(&high);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("needs an answer, and the standard input is not a terminal: heki check reports 1 diagnostic(s) now: record them in a Ratchet baseline, heki-baseline.toml?\n"),
        "{stderr}"
    );
    let (code, _, stderr) = answered(&p, &force, "y\n\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Created heki-baseline.toml (1 entries, 1 diagnostic(s))\n"),
        "{stderr}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    // `--no-baseline` writes `src` with the contract and records nothing.
    let (code, _, stderr) = p.heki(&[&high[..], &["--no-baseline"]].concat());
    assert_eq!(code, 0, "{stderr}");
    let without_baseline =
        format!("{HEADER}{BACKEND_SRC}{LINT_SECTION}\n{ENABLED}{PRICING_BOUNDARY}");
    assert_eq!(p.read("heki.toml"), without_baseline);
    assert!(!stderr.contains("heki-baseline.toml"), "{stderr}");
    // Nor is there a baseline when `heki check` reports nothing with `src` either.
    p.write(
        "backend/main.py",
        "from config.env import load\n\n\ndef handler():\n    return load()\n",
    );
    let (code, _, stderr) = p.heki(&[&high[..], &["--yes"]].concat());
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("heki.toml"), without_baseline);
    assert!(!stderr.contains("heki-baseline.toml"), "{stderr}");
    assert_eq!(concise(&p), (0, String::new()));
}

/// `heki recommend` proposes `src = ["backend"]` for the imports below `backend`, and the
/// contract of high confidence is on `pricing` at the project root, whose name `src` leaves as it
/// is: the contract is enabled alone, `src` stays commented out with the other keys, and no line
/// says it is set.
#[test]
fn high_leaves_src_commented_out_when_no_enabled_contract_needs_it() {
    let p = backend_project("init_contracts_src_unneeded");
    let pricing = p.read("backend/pricing.py");
    std::fs::remove_file(p.dir.join("backend/pricing.py")).unwrap();
    p.write("pricing.py", &pricing)
        .write("handler.py", BLOCKING);
    let (code, _, stderr) = answered(&p, &["--config", "heki.toml", "--agents-md"], "\n\n");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("[Y/n] Enable the 1 contract(s) the code keeps with high confidence (1 effect-boundaries), so that heki check fails on a change that breaks one? [y/N] "),
        "{stderr}"
    );
    assert!(
        stderr.contains("\nheki recommend found 1 contract(s) the code keeps with high confidence (1 effect-boundaries). Keeping them"),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    assert!(
        text.starts_with(&format!("{HEADER}baseline = \"heki-baseline.toml\"\n\n"))
            && text.ends_with(&format!(
                "{PROPOSED_END}# src = [\"backend\"]\n{LINT_SECTION}\n{ENABLED}{PRICING_BOUNDARY}"
            )),
        "{text}"
    );
    assert!(
        stderr.contains(
            "\nheki.toml enables the 1 contract(s) the code keeps with high confidence (1 \
             effect-boundaries), and heki check fails on a change that breaks \
             one. Look over them before you commit heki.toml.\nheki.toml holds the other keys \
             heki recommend proposes, commented out"
        ),
        "{stderr}"
    );
    // The baseline is of the configuration written, without `src`.
    assert!(
        stderr.contains("\nUpdated heki-baseline.toml (1 entries, 1 diagnostic(s))\n"),
        "{stderr}"
    );
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn preexisting_heki_ignore_is_recorded_in_baseline_and_new_one_fails() {
    let p = Project::new("init_inline_suppressions");
    p.write(
        "app.py",
        "import time\n\nasync def handler() -> None:\n    time.sleep(1)  # heki: ignore[EFF101]\n\nx = 1  # noqa: E501\ny: int = \"a\"  # type: ignore[assignment]\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-recommend"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains(LINT_SECTION), "{config}");
    // Baseline records the pre-existing `# heki: ignore` so `heki check` passes immediately, while
    // `# noqa` and `# type: ignore` are not flagged under `"report"`.
    let baseline = p.read("heki-baseline.toml");
    assert!(baseline.contains("inline-suppression"), "{baseline}");
    assert!(!baseline.contains("noqa"), "{baseline}");
    assert!(!baseline.contains("type: ignore"), "{baseline}");
    assert_eq!(concise(&p), (0, String::new()));
    // A new `# heki: ignore` comment fails immediately.
    p.write(
        "app.py",
        "import time\n\nasync def handler() -> None:\n    time.sleep(1)  # heki: ignore[EFF101]\n\nasync def other() -> None:\n    time.sleep(1)  # heki: ignore[EFF101]\n\nx = 1  # noqa: E501\ny: int = \"a\"  # type: ignore[assignment]\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("inline-suppression"), "{stdout}");
    // Following the comment to replace the active line with `{ deny = "all" }` parses cleanly and
    // audits other tools' suppressions too.
    let replaced = config.replace(
        "# To also audit other tools' suppressions (e.g. # noqa: E501, # type: ignore), replace with:\n# inline-suppressions = { deny = \"all\" }\ninline-suppressions = \"report\"\n",
        "inline-suppressions = { deny = \"all\" }\n",
    );
    assert_ne!(replaced, config);
    p.write("heki.toml", &replaced);
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("# noqa: E501"), "{stdout}");
    assert!(stdout.contains("# type: ignore[assignment]"), "{stdout}");
}

#[test]
fn coarse_preset_keeps_only_effect_boundaries_up_to_three_and_omits_ownership_tables() {
    let p = Project::new("init_coarse_cap");
    // `alpha` stays free of blocking calls (reads env), `beta` stays free of env reads (sleeps
    // synchronously), and `models`/`store` form a high-confidence `write-owners` candidate.
    p.write("alpha/__init__.py", "");
    p.write(
        "alpha/mod.py",
        "import os\n\n\ndef f0() -> str:\n    return os.environ.get(\"A\", \"\")\n\n\n\
         def f1() -> int:\n    return 1\n\n\ndef f2() -> int:\n    return 2\n\n\n\
         async def serve() -> str:\n    return f0()\n",
    );
    p.write("beta/__init__.py", "");
    p.write(
        "beta/mod.py",
        "import time\n\n\ndef g0() -> None:\n    time.sleep(0)\n\n\n\
         def g1() -> int:\n    return 1\n\n\ndef g2() -> int:\n    return 2\n",
    );
    p.write("app/__init__.py", "");
    p.write(
        "app/models.py",
        "class Order:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n        self.tags: list[str] = []\n",
    );
    p.write(
        "app/store.py",
        "from app.models import Order\n\n\ndef add(o: Order, x: str) -> None:\n    o.items.append(x)\n    o.tags.append(x)\n",
    );
    p.write(
        "app/view.py",
        "from app.models import Order\n\n\ndef count(o: Order) -> int:\n    return len(o.items) + len(o.tags)\n",
    );
    p.write(
        "app/report.py",
        "from app.models import Order\n\n\ndef first(o: Order) -> str:\n    return o.items[0] + o.tags[0]\n",
    );

    // Commented (default) keeps only coarse `effect-boundaries` (at most 3) and omits
    // fine-grained ownership tables while counting merged candidates (2 attributes, 1 block).
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let commented = p.read("heki.toml");
    let commented_count = commented.matches("\n# [[effect-boundaries]]\n").count();
    assert!((1..=3).contains(&commented_count), "{commented}");
    assert!(
        !commented.contains("\n[[effect-boundaries]]\n"),
        "{commented}"
    );
    assert!(!commented.contains("write-owners"), "{commented}");
    assert!(
        stderr.contains(
            "heki recommend found 2 fine-grained ownership candidate(s): run `heki recommend` to inspect them."
        ),
        "{stderr}"
    );

    // High enables only coarse `effect-boundaries` (at most 3) and omits ownership tables.
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--no-baseline",
        "--contracts",
        "high",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let high = p.read("heki.toml");
    let high_count = high.matches("\n[[effect-boundaries]]\n").count();
    assert!((1..=3).contains(&high_count), "{high}");
    assert!(!high.contains("write-owners"), "{high}");
    assert!(
        stderr
            .contains("fine-grained ownership candidate(s): run `heki recommend` to inspect them."),
        "{stderr}"
    );

    // `--contracts all` enables both coarse boundaries and fine-grained ownership tables.
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--no-baseline",
        "--contracts",
        "all",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let all = p.read("heki.toml");
    assert!(all.contains("\n[[effect-boundaries]]\n"), "{all}");
    assert!(all.contains("\n[[write-owners]]\n"), "{all}");
    assert!(
        !stderr.contains("fine-grained ownership candidate(s)"),
        "{stderr}"
    );
}

#[test]
fn table_scoped_effect_boundary_keeps_required_src() {
    let p = Project::new("init_table_scope_src");
    let source = repo_root().join("tests/sample_service");
    for (rel, bytes) in files(&source) {
        if rel.starts_with("app/") {
            p.write(
                &format!("backend/{rel}"),
                &String::from_utf8(bytes).unwrap(),
            );
        } else {
            p.write(&rel, &String::from_utf8(bytes).unwrap());
        }
    }
    p.write(
        "backend/pricing.py",
        "import os\n\n_ = os.environ.get(\"X\")\n\n\ndef price_0() -> int:\n    return 0\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert!(
        config.contains("scopes = [{ modules = [\"pricing\"], exclude = [\"pricing.<module>\"] }]"),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn omitted_ownership_candidates_note_when_baseline_may_block_src() {
    let p = Project::new("init_baseline_consistent_recommend");
    let source = repo_root().join("tests/sample_service");
    for (rel, bytes) in files(&source) {
        if rel.starts_with("app/") {
            p.write(
                &format!("backend/{rel}"),
                &String::from_utf8(bytes).unwrap(),
            );
        } else {
            p.write(&rel, &String::from_utf8(bytes).unwrap());
        }
    }
    p.write(
        "backend/other/users.py",
        "from functools import cache\n\n\n@cache\ndef base_headers(key: str) -> dict[str, str]:\n    return {key: \"v\"}\n\n\n\
         def use() -> None:\n    h = base_headers(\"k\")\n    h[\"x\"] = \"1\"\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{stderr}");
    let baseline = p.read("heki-baseline.toml");
    assert!(
        baseline.contains("backend.other.users.base_headers"),
        "{baseline}"
    );
    assert!(
        stderr.contains("comment out the `baseline` line in heki.toml temporarily"),
        "{stderr}"
    );
    let config = p.read("heki.toml");
    p.write(
        "heki.toml",
        &config.replace("baseline = \"heki-baseline.toml\"\n", ""),
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(
        rec["contracts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] != "effect-boundaries"),
        "{stdout}"
    );
}

#[test]
fn provisional_baseline_does_not_block_required_src_on_contracts_high() {
    let p = backend_project("init_src_not_blocked_by_provisional_baseline");
    p.write(
        "backend/users.py",
        "from functools import cache\n\n\n@cache\ndef base_headers(key: str) -> dict[str, str]:\n    return {key: \"v\"}\n\n\n\
         def use() -> None:\n    h = base_headers(\"k\")\n    h[\"x\"] = \"1\"\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert_eq!(concise(&p), (0, String::new()));
    // The boundary catches a blocking call introduced through `config.env.load`.
    p.write(
        "backend/pricing.py",
        "from config.env import load\n\n\ndef price_3() -> dict:\n    return load()\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("EFF201"), "{stdout}");
}

#[test]
fn table_module_selector_matches_complete_module_names_only() {
    let p = Project::new("init_module_selector_whole_match");
    p.write("app/config/env.py", "X = 1\n");
    p.write("backend/config/mod.py", "X = 1\n");
    p.write(
        "backend/main.py",
        "from config.mod import X\n\n\ndef run() -> int:\n    return X\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"env\"\nscopes = [{ modules = [\"*.config.env\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn boundary_calling_into_src_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_boundary_call_dep_src");
    let source = repo_root().join("tests/sample_service");
    for (rel, bytes) in files(&source) {
        if rel.starts_with("app/") {
            p.write(
                &format!("backend/{rel}"),
                &String::from_utf8(bytes).unwrap(),
            );
        } else {
            p.write(&rel, &String::from_utf8(bytes).unwrap());
        }
    }
    p.write(
        "backend/app/store.py",
        &format!(
            "{}\n\ndef item_count() -> int:\n    return 0\n",
            p.read("backend/app/store.py")
        ),
    );
    p.write(
        "pricing.py",
        "from app.store import item_count\n\n\ndef price_0() -> int:\n    return item_count()\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> int:\n    return item_count()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert_eq!(concise(&p), (0, String::new()));
    // Adding a blocking call inside `item_count` is caught by both `EFF201` and `EFF101`.
    p.write(
        "backend/app/store.py",
        &format!(
            "import time\n{}",
            p.read("backend/app/store.py").replace(
                "def item_count() -> int:\n    return 0\n",
                "def item_count() -> int:\n    time.sleep(1)\n    return 0\n",
            )
        ),
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("EFF201 [error, heuristic] `price_0` reaches sleep"),
        "{stdout}"
    );
    assert!(
        stdout.contains("EFF201 [error, heuristic] `serve` reaches sleep"),
        "{stdout}"
    );
}

#[test]
fn boundary_reexport_call_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_boundary_reexport_src");
    p.write("shared.py", "def count() -> int:\n    return 0\n");
    p.write("backend/app/__init__.py", "");
    p.write("backend/app/store.py", "from shared import count\n");
    p.write(
        "pricing.py",
        "from app.store import count\n\n\ndef price_0() -> int:\n    return count()\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> int:\n    return count()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    p.write(
        "shared.py",
        "import time\n\n\ndef count() -> int:\n    time.sleep(1)\n    return 0\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("EFF201"), "{stdout}");
}

#[test]
fn method_selector_ignores_free_functions_for_source_roots() {
    let p = Project::new("init_method_selector_src");
    p.write(
        "app.py",
        "class C:\n    def run(self) -> int:\n        return 1\n",
    );
    p.write("backend/helper.py", "def run() -> int:\n    return 1\n");
    p.write(
        "backend/main.py",
        "from helper import run\n\n\ndef use() -> int:\n    return run()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"methods\"\nscopes = [{ modules = [\"app\", \"backend.helper\"], methods = \"run\" }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn unrelated_same_name_function_in_backend_does_not_enable_src() {
    let p = backend_project("init_zero_hop_unrelated_name");
    let pricing = p.read("backend/pricing.py");
    std::fs::remove_file(p.dir.join("backend/pricing.py")).unwrap();
    p.write("pricing.py", &pricing);
    p.write(
        "backend/main.py",
        &format!(
            "{}\n\ndef pricing() -> int:\n    return 0\n",
            p.read("backend/main.py")
        ),
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    assert!(text.contains("\n# src = [\"backend\"]\n"), "{text}");
}

#[test]
fn exclusion_in_table_selector_keeps_required_src() {
    let p = Project::new("init_table_exclusion_src");
    let source = repo_root().join("tests/sample_service");
    for (rel, bytes) in files(&source) {
        if rel.starts_with("app/") {
            p.write(
                &format!("backend/{rel}"),
                &String::from_utf8(bytes).unwrap(),
            );
        } else {
            p.write(&rel, &String::from_utf8(bytes).unwrap());
        }
    }
    p.write("backend/prices/__init__.py", "");
    p.write(
        "backend/prices/pricing.py",
        "def p0() -> int:\n    return 0\n\n\ndef p1() -> int:\n    return 1\n\n\n\
         def p2() -> int:\n    return 2\n\n\nasync def serve() -> int:\n    return p0()\n",
    );
    p.write(
        "backend/prices/settings.py",
        "import time\n\ntime.sleep(1)\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert!(config.contains("prices.settings.<module>"), "{config}");
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn namespace_reexport_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_namespace_reexport_src");
    p.write("shared.py", "def count() -> int:\n    return 0\n");
    p.write("backend/app/store.py", "from shared import count\n");
    p.write(
        "pricing.py",
        "import app.store\n\n\ndef price_0() -> int:\n    return app.store.count()\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> int:\n    return app.store.count()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    p.write(
        "shared.py",
        "import time\n\n\ndef count() -> int:\n    time.sleep(1)\n    return 0\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("EFF201"), "{stdout}");
}

#[test]
fn nested_exclude_in_table_selector_allows_source_root() {
    let p = Project::new("init_nested_exclude_src");
    p.write(
        "app.py",
        "class C:\n    def run(self) -> int:\n        return 1\n",
    );
    p.write(
        "backend/helper.py",
        "class C:\n    def run(self) -> int:\n        return 1\n",
    );
    p.write(
        "backend/main.py",
        "from helper import C\n\n\ndef use() -> int:\n    return C().run()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"nested\"\nscopes = [{ modules = [\"app\", \"backend.helper\"], names = [\"*.run\"], exclude = [\"C\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn unrelated_import_in_sibling_function_does_not_enable_src() {
    let p = backend_project("init_unrelated_sibling_import");
    let pricing = p.read("backend/pricing.py");
    std::fs::remove_file(p.dir.join("backend/pricing.py")).unwrap();
    p.write("helper.py", "from config.env import load\n\n\ndef count() -> int:\n    return 0\n\n\ndef bootstrap() -> dict:\n    return load()\n");
    p.write(
        "pricing.py",
        &format!(
            "from helper import count\n\n{}",
            pricing.replace("return 0", "return count()")
        ),
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    assert!(text.contains("\n# src = [\"backend\"]\n"), "{text}");
}

#[test]
fn invalid_module_glob_without_opening_char_is_rejected() {
    let p = Project::new("init_invalid_module_glob");
    p.write("app.py", "def f() -> int:\n    return 1\n");
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"bad\"\nscopes = [{ modules = [\"app\", \"bad}\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn importlib_of_project_module_under_src_keeps_required_src() {
    let p = Project::new("init_importlib_env_src");
    p.write("backend/model.py", "X = 1\n");
    p.write(
        "backend/main.py",
        "import os\nfrom model import X\n\n\ndef val() -> int:\n    return X + len(os.environ)\n",
    );
    p.write(
        "pricing.py",
        "import importlib\n\n\ndef p0() -> object:\n    return importlib.import_module(\"model\")\n\n\n\
         def p1() -> int:\n    return 1\n\n\ndef p2() -> int:\n    return 2\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert!(config.contains("reads-environment"), "{config}");
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn unrelated_annotation_trial_does_not_enable_unneeded_src() {
    let p = backend_project("init_annotation_trial_src");
    let pricing = p.read("backend/pricing.py");
    std::fs::remove_file(p.dir.join("backend/pricing.py")).unwrap();
    p.write("pricing.py", &pricing);
    p.write(
        "report.py",
        "def total(prices: list[float]) -> float:\n    return sum(prices)\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--no-baseline", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("heki.toml");
    assert!(text.contains("\n# src = [\"backend\"]\n"), "{text}");
}

#[test]
fn library_reexport_and_duplicate_site_keep_required_src() {
    // Library re-export through `backend/app/store.py`.
    let p = Project::new("init_library_reexport_src");
    p.write("backend/app/__init__.py", "");
    p.write("backend/app/store.py", "from math import ceil as count\n");
    p.write(
        "pricing.py",
        "from app.store import count\n\n\ndef price_0() -> int:\n    return count(1.2)\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> int:\n    return count(1.2)\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("heki.toml").contains("\nsrc = [\"backend\"]\n"));

    // Duplicate call to `shared.count` directly and via re-export in the same function.
    let q = Project::new("init_duplicate_site_src");
    q.write("shared.py", "def count() -> int:\n    return 0\n");
    q.write("backend/app/__init__.py", "");
    q.write("backend/app/store.py", "from shared import count\n");
    q.write(
        "pricing.py",
        "import shared\nfrom app.store import count\n\n\ndef price_0() -> int:\n    return shared.count() + count()\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> int:\n    return shared.count()\n",
    );
    let (code, _, stderr) = q.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(q.read("heki.toml").contains("\nsrc = [\"backend\"]\n"));
}

#[test]
fn exclusion_outside_positive_scope_allows_source_root() {
    let p = Project::new("init_exclusion_outside_scope");
    p.write("app/mod.py", "X = 1\n");
    p.write("backend/helper.py", "X = 1\n");
    p.write(
        "backend/main.py",
        "from helper import X\n\n\ndef use() -> int:\n    return X\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"scoped\"\nscopes = [{ modules = [\"app.*\"], exclude = [\"*.helper\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn table_selector_is_compared_as_a_whole_for_source_roots() {
    let p = Project::new("init_table_selector_whole_compare");
    p.write("backend/helper.py", "def other() -> int:\n    return 1\n");
    p.write(
        "backend/main.py",
        "from helper import other\n\n\ndef run() -> int:\n    return other()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"either\"\nscopes = [{ modules = [\"backend.helper\", \"helper\"] }]\nforbid = [\"blocking\"]\n\n\
         [[effect-boundaries]]\nname = \"filtered\"\nscopes = [{ modules = [\"backend.helper\"], names = [\"only_here\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn recommend_counts_enabled_inline_suppression_audit() {
    let p = Project::new("init_recommend_counts_inline_suppression");
    p.write("app.py", "x = 1\n");
    let (code, _, stderr) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{stderr}");
    p.write("app.py", "x = 1  # noqa\n");
    assert_eq!(concise(&p).0, 1);
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(rec["reports_now"]["shown"], 1, "{stdout}");
    assert_eq!(rec["reports_now"]["failing"], 1, "{stdout}");
}

#[test]
fn forced_pyproject_update_removes_stale_commented_contracts() {
    let p = sample_service("init_pyproject_stale_comments");
    p.write("app/admin.py", "def reset(o) -> None:\n    o.items = []\n");
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--config",
        "pyproject.toml",
        "--contracts",
        "all",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("pyproject.toml")
            .contains("# [[tool.heki.write-owners]]"),
        "{}",
        p.read("pyproject.toml")
    );
    let (code, _, stderr) = p.heki(&[
        "init",
        "--yes",
        "--force",
        "--config",
        "pyproject.toml",
        "--contracts",
        "high",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let after = p.read("pyproject.toml");
    assert!(!after.contains("write-owners"), "{after}");
}

#[test]
fn recommend_compares_callee_fingerprints_with_matching_facts() {
    let p = Project::new("init_recommend_facts_parity");
    p.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    p.write(
        "backend/main.py",
        "from helper import value\n\n\ndef run() -> int:\n    return value()\n",
    );
    p.write(
        "pricing.py",
        "import os\n\n\ndef loc_0() -> str:\n    return os.getenv(\"LOCATION\", \"\")\n\n\n\
         def loc_1() -> int:\n    return 1\n\n\ndef loc_2() -> int:\n    return 2\n\n\n\
         async def serve() -> str:\n    return loc_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("[[effect-boundaries]]"), "{config}");
    assert!(config.contains("# src = [\"backend\"]"), "{config}");
}

#[test]
fn renamed_module_importlib_change_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_renamed_importlib_src");
    p.write("app/app/models.py", "VALUE = 1\n");
    p.write(
        "app/pricing.py",
        "import importlib\n\n\ndef price_0() -> object:\n    return importlib.import_module(\"app.models\")\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve() -> object:\n    return importlib.import_module(\"app.models\")\n",
    );
    p.write("app/other.py", "from app.models import VALUE\n");
    p.write("app/admin.py", "def reset(o) -> None:\n    o.items = []\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"app\"]\n"), "{config}");
    assert_eq!(concise(&p).0, 0);
}

#[test]
fn selector_class_and_decorator_lists_are_compared_as_whole_predicates() {
    // Both old and new spellings cover Base.run.
    let p = Project::new("init_selector_subclasses_both");
    p.write(
        "backend/base.py",
        "class Base:\n    def run(self) -> int:\n        return 1\n",
    );
    p.write(
        "backend/main.py",
        "from base import Base\n\n\nclass Impl(Base):\n    def run(self) -> int:\n        return 2\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"both\"\nscopes = [{ subclasses-of = [\"backend.base.Base\", \"base.Base\"], methods = \"run\" }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");

    // Only the old spelling is listed, so src = ["backend"] would drop Base.run.
    let q = Project::new("init_selector_subclasses_old_only");
    q.write(
        "backend/base.py",
        "class Base:\n    def run(self) -> int:\n        return 1\n",
    );
    q.write(
        "backend/main.py",
        "from base import Base\n\n\ndef go(b: Base) -> int:\n    return b.run()\n",
    );
    q.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"old_only\"\nscopes = [{ subclasses-of = [\"backend.base.Base\"], methods = \"run\" }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = q.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(rec["config"].get("src").is_none(), "{stdout}");

    // Both old and new decorator spellings cover @mark.
    let d = Project::new("init_selector_decorated_both");
    d.write("backend/dec.py", "def mark(f):\n    return f\n");
    d.write(
        "backend/main.py",
        "from dec import mark\n\n\n@mark\ndef work() -> int:\n    return 1\n",
    );
    d.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"dec_both\"\nscopes = [{ decorated-with = [\"backend.dec.mark\", \"dec.mark\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = d.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");

    // Relative import of a decorator re-export keeps resolving to shared.mark.
    let r = Project::new("init_selector_decorated_relative");
    r.write("shared.py", "def mark(f):\n    return f\n");
    r.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    r.write("backend/pkg/__init__.py", "");
    r.write("backend/pkg/dec.py", "from shared import mark\n");
    r.write(
        "backend/pkg/user.py",
        "from helper import value\nfrom .dec import mark\n\n\n@mark\ndef work() -> int:\n    return value()\n",
    );
    r.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"dec_rel\"\nscopes = [{ decorated-with = [\"shared.mark\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = r.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");

    // Only the old decorator spelling is listed while main.py imports backend.dec.mark.
    let e = Project::new("init_selector_decorated_old_only");
    e.write("backend/dec.py", "def mark(f):\n    return f\n");
    e.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    e.write(
        "backend/main.py",
        "from backend.dec import mark\nfrom helper import value\n\n\n@mark\ndef work() -> int:\n    return value()\n",
    );
    e.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"dec_old_only\"\nscopes = [{ decorated-with = [\"backend.dec.mark\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = e.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(rec["config"].get("src").is_none(), "{stdout}");
}

#[test]
fn methods_and_tests_selectors_use_trial_declarations() {
    let p = Project::new("init_methods_only_selector_src");
    p.write(
        "backend/helper.py",
        "class C:\n    def run(self) -> int:\n        return 1\n",
    );
    p.write(
        "backend/main.py",
        "from helper import C\n\n\ndef go() -> int:\n    return C().run()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"methods\"\nscopes = [{ methods = \"run\" }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");

    let t = Project::new("init_tests_selector_src");
    t.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    t.write(
        "backend/tests/test_a.py",
        "from helper import value\n\n\ndef test_ok() -> None:\n    assert value() == 1\n",
    );
    t.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"tests_only\"\nscopes = [\"<tests>\"]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = t.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn partial_path_recommend_includes_left_out_decorator_reexport() {
    let p = Project::new("init_partial_path_left_out_dec");
    p.write("shared.py", "def mark(f):\n    return f\n");
    p.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    p.write("backend/pkg/__init__.py", "");
    p.write("backend/pkg/dec.py", "from shared import mark\n");
    p.write("backend/pkg/sub/__init__.py", "");
    p.write(
        "backend/pkg/sub/user.py",
        "from helper import value\nfrom ..dec import mark\n\n\n@mark\ndef work() -> int:\n    return value()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"dec\"\nscopes = [{ decorated-with = [\"backend.pkg.dec.mark\", \"shared.mark\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&[
        "recommend",
        "backend/pkg/sub",
        "backend/helper.py",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn uniterated_generator_call_does_not_force_src_on_contracts_high() {
    let p = Project::new("init_uniterated_gen_no_src");
    p.write("backend/app/__init__.py", "");
    p.write(
        "backend/app/store.py",
        "def count() -> int:\n    return 0\n",
    );
    p.write(
        "helpers.py",
        "from app.store import count\n\n\ndef gen():\n    yield count()\n",
    );
    p.write(
        "pricing.py",
        "from helpers import gen\n\n\ndef price_0():\n    return gen()\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve():\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("[[effect-boundaries]]"), "{config}");
    assert!(config.contains("# src = [\"backend\"]"), "{config}");
    assert_eq!(concise(&p).0, 0);
}

#[test]
fn class_body_importlib_change_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_class_body_importlib_src");
    p.write("backend/models.py", "VALUE = 1\n");
    p.write(
        "backend/main.py",
        "from models import VALUE\n\n\ndef read() -> int:\n    return VALUE\n",
    );
    p.write(
        "pricing.py",
        "import importlib\nimport os\n\nX = os.getenv(\"MODE\", \"\")\n\n\n\
         class A:\n    model = importlib.import_module(\"models\")\n\n\n\
         def price_0() -> int:\n    return 0\n\n\ndef price_1() -> int:\n    return 1\n\n\n\
         def price_2() -> int:\n    return 2\n\n\nasync def serve() -> int:\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(concise(&p).0, 0, "{}", p.read("heki.toml"));
}

#[test]
fn unstarted_worker_call_does_not_force_src_on_contracts_high() {
    let p = Project::new("init_unstarted_worker_no_src");
    p.write("backend/app/__init__.py", "");
    p.write(
        "backend/app/store.py",
        "def count() -> int:\n    return 0\n",
    );
    p.write(
        "helpers.py",
        "from app.store import count\n\n\ndef touch() -> int:\n    return count()\n",
    );
    p.write(
        "pricing.py",
        "import asyncio\nfrom helpers import touch\n\n\n\
         def price_0():\n    return asyncio.to_thread(touch)\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve():\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("[[effect-boundaries]]"), "{config}");
    assert!(config.contains("# src = [\"backend\"]"), "{config}");
    assert_eq!(concise(&p).0, 0);
}

#[test]
fn local_methodless_class_does_not_block_source_root_selector() {
    let p = Project::new("init_local_methodless_class_selector");
    p.write("app.py", "VALUE = 1\n");
    p.write("backend/helper.py", "def value() -> int:\n    return 1\n");
    p.write(
        "backend/main.py",
        "from helper import value\n\n\ndef make() -> int:\n    class TempConfig:\n        pass\n    return value()\n",
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"configs\"\nscopes = [{ modules = [\"backend.*\", \"app\"], names = [\"*Config\"] }]\nforbid = [\"blocking\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let src = rec["config"]["src"]
        .as_array()
        .map(|xs| xs.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>());
    assert_eq!(src, Some(vec!["backend"]), "{stdout}");
}

#[test]
fn transitive_class_body_call_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_transitive_class_body_src");
    p.write("backend/models.py", "VALUE = 1\n");
    p.write(
        "backend/main.py",
        "from models import VALUE\n\n\ndef read() -> int:\n    return VALUE\n",
    );
    p.write(
        "helper.py",
        "import importlib\n\n\ndef fetch() -> object:\n    return importlib.import_module(\"models\")\n",
    );
    p.write(
        "pricing.py",
        "import os\nfrom helper import fetch\n\nX = os.getenv(\"MODE\", \"\")\n\n\n\
         class A:\n    model = fetch()\n\n\n\
         def price_0() -> int:\n    return 0\n\n\ndef price_1() -> int:\n    return 1\n\n\n\
         def price_2() -> int:\n    return 2\n\n\nasync def serve() -> int:\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(concise(&p).0, 0, "{}", p.read("heki.toml"));
}

#[test]
fn local_class_ownership_target_blocks_source_root() {
    let p = Project::new("init_local_class_ownership_target");
    p.write(
        "backend/helper.py",
        "def make() -> int:\n    class TempConfig:\n        x = 1\n    return TempConfig.x\n",
    );
    p.write(
        "backend/main.py",
        "from helper import make\n\n\ndef run() -> int:\n    return make()\n",
    );
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"cfg\"\ntargets = [\"backend.helper.make.<locals>.TempConfig.x\"]\nallowed-writers = [\"backend.helper.make\"]\n",
    );
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let rec: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(rec["config"].get("src").is_none(), "{stdout}");
}

#[test]
fn direct_unstarted_worker_does_not_force_src_on_contracts_high() {
    let p = Project::new("init_direct_unstarted_worker_no_src");
    p.write("backend/app/__init__.py", "");
    p.write(
        "backend/app/store.py",
        "def count() -> int:\n    return 0\n",
    );
    p.write(
        "pricing.py",
        "import asyncio\nfrom app.store import count\n\n\n\
         def price_0():\n    return asyncio.to_thread(count)\n\n\n\
         def price_1() -> int:\n    return 1\n\n\ndef price_2() -> int:\n    return 2\n\n\n\
         async def serve():\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("[[effect-boundaries]]"), "{config}");
    assert!(config.contains("# src = [\"backend\"]"), "{config}");
    assert_eq!(concise(&p).0, 0);
}

#[test]
fn class_body_generator_factory_keeps_required_src_on_contracts_high() {
    let p = Project::new("init_class_body_gen_factory_src");
    p.write("backend/models.py", "VALUE = 1\n");
    p.write(
        "backend/main.py",
        "from models import VALUE\n\n\ndef read() -> int:\n    return VALUE\n",
    );
    p.write(
        "helper.py",
        "import importlib\n\n\ndef gen():\n    yield importlib.import_module(\"models\")\n\n\n\
         def fetch():\n    return gen()\n",
    );
    p.write(
        "pricing.py",
        "import os\nfrom helper import fetch\n\nX = os.getenv(\"MODE\", \"\")\n\n\n\
         class A:\n    model = list(fetch())\n\n\n\
         def price_0() -> int:\n    return 0\n\n\ndef price_1() -> int:\n    return 1\n\n\n\
         def price_2() -> int:\n    return 2\n\n\nasync def serve() -> int:\n    return price_0()\n",
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(concise(&p).0, 0, "{}", p.read("heki.toml"));
}

#[test]
fn init_contracts_high_enables_ready_effect_and_import_boundaries_with_third_party_calls() {
    let p = Project::new("init_real_walls_third_party");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/domain/__init__.py", "")
        .write(
            "app/domain/models.py",
            "import stripe\n\n\ndef price(x: int) -> int:\n    return x * 2\n\n\n\
             def tax(x: int) -> int:\n    return x // 10\n\n\n\
             def bill(x: int) -> None:\n    stripe.Charge.create(amount=x)\n",
        )
        .write("app/db/__init__.py", "")
        .write(
            "app/db/repo.py",
            "import sqlite3\nfrom app.domain.models import price\n\n\n\
             def load(c: sqlite3.Connection) -> int:\n    c.execute(\"SELECT 1\")\n    return price(1)\n\n\n\
             def save(c: sqlite3.Connection) -> None:\n    c.execute(\"INSERT INTO t VALUES (1)\")\n",
        )
        .write("app/net/__init__.py", "")
        .write(
            "app/net/client.py",
            "import requests\nfrom app.domain.models import tax\n\n\n\
             def fetch(url: str) -> int:\n    requests.get(url, timeout=5)\n    return tax(100)\n",
        )
        .write("app/web/__init__.py", "")
        .write(
            "app/web/views.py",
            "from app.db.repo import load\nfrom app.domain.models import price\nfrom app.net.client import fetch\n\n\n\
             def home() -> int:\n    return price(1) + fetch(\"https://example.com\")\n",
        );

    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    let effect_count = config.matches("\n[[effect-boundaries]]\n").count();
    let import_count = config.matches("\n[[import-boundaries]]\n").count();
    assert!(
        effect_count >= 1,
        "expected ready effect-boundaries:\n{config}"
    );
    assert!(
        import_count >= 1,
        "expected ready import-boundaries:\n{config}"
    );
    assert!(
        effect_count + import_count <= 3,
        "coarse preset must cap total walls at 3:\n{config}"
    );
    // Clean check right after `heki init --contracts high`.
    assert_eq!(concise(&p), (0, String::new()), "{config}");

    // Crossing the enabled import layer fails `heki check` with an exact `IMP201`.
    p.write(
        "app/domain/models.py",
        "import stripe\nfrom app.web.views import home\n\n\n\
         def price(x: int) -> int:\n    return x * 2 + home()\n",
    );
    let (code, out, err) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.contains("IMP201 [error]"), "{out}\n{err}");
    assert!(!out.contains("IMP201 [error, heuristic]"), "{out}\n{err}");
}

#[test]
fn init_coarse_ready_selection_matches_announced_count_when_medium_import_boundary_exists() {
    let p = Project::new("init_coarse_ready_count_parity");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        // Three clean concentrated effect walls (db, net, fs) -> 3 ready effect-boundaries.
        .write("app/db/__init__.py", "")
        .write(
            "app/db/repo.py",
            "import sqlite3\n\n\ndef q(c: sqlite3.Connection) -> None:\n    c.execute(\"SELECT 1\")\n",
        )
        .write("app/net/__init__.py", "")
        .write(
            "app/net/client.py",
            "import requests\n\n\ndef fetch() -> None:\n    requests.get(\"https://example.com\", timeout=1)\n",
        )
        .write("app/fs/__init__.py", "")
        .write(
            "app/fs/io.py",
            "from pathlib import Path\n\n\ndef read() -> str:\n    return Path(\"x\").read_text()\n",
        )
        // Near-clean import cycle (4 forward web->core, 1 reverse core.legacy->web.a) -> 1 MEDIUM
        // import-boundaries candidate.
        .write("app/core/__init__.py", "")
        .write(
            "app/core/models.py",
            "def a(x: int) -> int:\n    return x + 1\n\n\n\
             def b(x: int) -> int:\n    return x + 2\n\n\n\
             def c(x: int) -> int:\n    return x + 3\n",
        )
        .write(
            "app/core/legacy.py",
            "from app.web.a import helper\n\n\ndef old() -> int:\n    return helper()\n",
        )
        .write("app/web/__init__.py", "")
        .write(
            "app/web/a.py",
            "from app.core.models import a\n\n\ndef helper() -> int:\n    return a(1)\n",
        )
        .write(
            "app/web/b.py",
            "from app.core.models import b\n\n\ndef run_b() -> int:\n    return b(2)\n",
        )
        .write(
            "app/web/c.py",
            "from app.core.models import c\n\n\ndef run_c() -> int:\n    return c(3)\n",
        )
        .write(
            "app/web/d.py",
            "from app.core.models import a\n\n\ndef run_d() -> int:\n    return a(4)\n",
        );

    let (code, _stdout, stderr) =
        p.heki(&["init", "--yes", "--contracts", "high", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    let enabled_effects = config.matches("\n[[effect-boundaries]]\n").count();
    let enabled_imports = config.matches("\n[[import-boundaries]]\n").count();
    assert!(
        stderr.contains("enables the 3 contract(s)"),
        "expected 3 enabled contracts in summary:\n{stderr}\n{config}"
    );
    assert_eq!(
        enabled_effects + enabled_imports,
        3,
        "enabled tables in heki.toml must match summary count:\n{stderr}\n{config}"
    );
    assert_eq!(concise(&p), (0, String::new()), "{config}");

    // `--contracts none` writes non-ready import boundaries commented out as well.
    let p_none = Project::new("init_coarse_none_commented_medium_import");
    p_none
        .write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write(
            "app/core/models.py",
            "def a(x: int) -> int:\n    return x + 1\n\n\n\
             def b(x: int) -> int:\n    return x + 2\n",
        )
        .write(
            "app/core/legacy.py",
            "import sqlite3\nfrom app.web.a import helper\n\n\n\
             def old(c: sqlite3.Connection) -> int:\n    c.execute(\"SELECT 1\")\n    return helper()\n",
        )
        .write("app/db/__init__.py", "")
        .write(
            "app/db/repo.py",
            "import sqlite3\n\n\n\
             def q1(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q2(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q3(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q4(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q5(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q6(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q7(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q8(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n\
             def q9(c: sqlite3.Connection) -> None: c.execute(\"SELECT 1\")\n",
        )
        .write("app/web/__init__.py", "")
        .write(
            "app/web/a.py",
            "from app.core.models import a\n\n\ndef helper() -> int:\n    return a(1)\n",
        )
        .write(
            "app/web/b.py",
            "from app.core.models import b\n\n\ndef run_b() -> int:\n    return b(2)\n",
        )
        .write(
            "app/web/c.py",
            "from app.core.models import a\n\n\ndef run_c() -> int:\n    return a(3)\n",
        );
    let (code, _, stderr) =
        p_none.heki(&["init", "--yes", "--contracts", "commented", "--no-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let none_cfg = p_none.read("heki.toml");
    assert!(
        none_cfg.contains("# [[effect-boundaries]]")
            && none_cfg.contains("# [[import-boundaries]]"),
        "expected commented medium effect and import boundaries:\n{none_cfg}"
    );
}
