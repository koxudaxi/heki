//! End-to-end tests for `heki check --since <ref>`, `[tool.ruff]` exclude inheritance, and
//! 1-line `invalid-syntax` burst summaries through the real binary.

mod common;

use std::path::PathBuf;
use std::process::Command;

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = common::fresh_dir(&format!("since_{name}"));
        std::fs::write(dir.join("pyproject.toml"), "[project]\nname = \"t\"\n").unwrap();
        Self { dir }
    }

    fn init_git(&self) -> &Self {
        self.git(&["init", "-b", "main"]);
        self
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&self.dir)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit_all(&self, msg: &str) -> &Self {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", msg]);
        self
    }

    fn write(&self, rel: &str, text: &str) -> &Self {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self
    }

    fn check(&self, args: &[&str]) -> (i32, String, String) {
        self.run_check(args, false)
    }

    fn check_cached(&self, args: &[&str]) -> (i32, String, String) {
        self.run_check(args, true)
    }

    fn run_check(&self, args: &[&str], cached: bool) -> (i32, String, String) {
        let mut cmd = common::heki_command();
        cmd.arg("check").args(args).current_dir(&self.dir);
        for var in ["FORCE_COLOR", "CLICOLOR_FORCE", "NO_COLOR", "CLICOLOR"] {
            cmd.env_remove(var);
        }
        if cached {
            cmd.env_remove("HEKI_NO_CACHE");
            cmd.env("HEKI_CACHE_TRACE", "1");
        }
        let out = cmd.output().expect("run heki");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

#[test]
fn since_reports_added_lines_and_ignores_untouched_legacy_violations() {
    let r = Repo::new("added_vs_legacy");
    r.init_git()
        .write(
            "app/legacy.py",
            "import time\n\nasync def old_handler():\n    time.sleep(1)\n",
        )
        .write(
            "app/service.py",
            "import time\n\nasync def existing_bug():\n    time.sleep(1)\n\nasync def clean():\n    return 1\n",
        )
        .commit_all("initial");

    // Clean diff: no Python changes at all.
    let (code, stdout, stderr) = r.check(&["--since", "HEAD"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains("No changed Python files since HEAD."),
        "{stderr}"
    );

    // Clean diff in JSON prints an empty array.
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(stdout.trim(), "[]");

    // Add a new blocking function in `app/service.py`; `legacy.py` and `existing_bug` stay silent.
    r.write(
        "app/service.py",
        "import time\n\nasync def existing_bug():\n    time.sleep(1)\n\nasync def clean():\n    return 1\n\nasync def new_handler():\n    time.sleep(2)\n",
    );
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/service.py:10:5: EFF101"), "{stdout}");
    assert!(!stdout.contains("app/legacy.py"), "{stdout}");
    assert!(!stdout.contains("app/service.py:4:"), "{stdout}");
    assert!(
        stderr.contains("in changes since HEAD (1 changed file(s)"),
        "{stderr}"
    );
}

#[test]
fn since_preserves_cross_file_soundness_for_changed_callees() {
    let r = Repo::new("cross_file");
    r.init_git()
        .write("pkg/__init__.py", "")
        .write(
            "pkg/util.py",
            "import time\n\ndef helper():\n    return 1\n",
        )
        .write(
            "pkg/api.py",
            "from pkg.util import helper\n\nasync def endpoint():\n    return helper()\n",
        )
        .commit_all("initial");

    // Only `pkg/util.py` changes; `pkg/api.py` is untouched, yet its call chain reaches the new sleep.
    r.write(
        "pkg/util.py",
        "import time\n\ndef helper():\n    time.sleep(1)\n    return 1\n",
    );
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("pkg/api.py:4:12: EFF101"), "{stdout}");
}

#[test]
fn since_blocks_new_inline_suppressions_on_diff_lines_while_legacy_stay_clean() {
    let r = Repo::new("inline_suppressions");
    r.init_git()
        .write(
            "app/legacy.py",
            "x = 1  # type: ignore\ny = 2  # noqa: F401\n",
        )
        .write(
            "app/work.py",
            "def f(a):\n    old = a  # type: ignore\n    return old\n",
        )
        .commit_all("initial");

    // Adding a harmless line in `f` must not flag the legacy `# type: ignore` on line 2.
    r.write(
        "app/work.py",
        "def f(a):\n    old = a  # type: ignore\n    extra = 1\n    return old + extra\n",
    );
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");

    // Adding `# type: ignore`, `# noqa: F401`, and `# heki: ignore[EFF101]` on diff lines fails.
    r.write(
        "app/work.py",
        "import time\n\ndef f(a):\n    old = a  # type: ignore\n    added_type = a  # type: ignore\n    added_noqa = 1  # noqa: F401\n    return old\n\nasync def g():\n    time.sleep(1)  # heki: ignore[EFF101]\n",
    );
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/work.py:5:21: inline-suppression"),
        "{stdout}"
    );
    assert!(
        stdout.contains("app/work.py:6:21: inline-suppression"),
        "{stdout}"
    );
    assert!(
        stdout.contains("app/work.py:10:20: inline-suppression"),
        "{stdout}"
    );
    // Legacy suppressions in both `legacy.py` and untouched line 4 of `work.py` are not reported.
    assert!(!stdout.contains("app/legacy.py"), "{stdout}");
    assert!(!stdout.contains("app/work.py:4:"), "{stdout}");

    // Explicit `lint.inline-suppressions = "allow"` opts out of blocking suppressions.
    r.write("heki.toml", "[lint]\ninline-suppressions = \"allow\"\n");
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn since_checks_untracked_files_and_supports_fix_and_diff_and_baseline() {
    let r = Repo::new("untracked_and_fix");
    r.init_git()
        .write(
            "app/legacy.py",
            "x = 1  # type: ignore\n\ndef slow_old(items):\n    out = []\n    for i in items:\n        out = out + [i]\n    return out\n",
        )
        .commit_all("initial");

    // Record a baseline for legacy without inline-suppressions enabled. `OPT101` is opt-in:
    // every run names it.
    let (code, _, stderr) = r.check(&[
        "--extend-select",
        "OPT101",
        "--baseline",
        "heki-baseline.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{stderr}");
    r.write("heki.toml", "baseline = \"heki-baseline.toml\"\n")
        .commit_all("add baseline");

    // Untracked file with both a fixable OPT101 and a new `# type: ignore`.
    r.write(
        "app/new_file.py",
        "def slow_new(items):\n    out = []\n    for i in items:\n        out = out + [i]\n    return out\n\nz = 1  # type: ignore\n",
    );
    let (code, stdout, stderr) = r.check(&[
        "--extend-select",
        "OPT101",
        "--since",
        "HEAD",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/new_file.py:7:8: inline-suppression"),
        "{stdout}"
    );
    assert!(!stdout.contains("app/legacy.py"), "{stdout}");
    assert!(!stderr.contains("baseline entry"), "{stderr}");

    // `--diff` under `--since` only rewrites the new file, never `app/legacy.py`.
    let (code, stdout, stderr) =
        r.check(&["--extend-select", "OPT101", "--since", "HEAD", "--diff"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/new_file.py"), "{stdout}");
    assert!(!stdout.contains("app/legacy.py"), "{stdout}");

    // `--fix` under `--since` rewrites only `app/new_file.py`.
    let (code, _, stderr) = r.check(&["--extend-select", "OPT101", "--since", "HEAD", "--fix"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        std::fs::read_to_string(r.dir.join("app/new_file.py"))
            .unwrap()
            .contains("out.append(i)")
    );
    assert!(
        std::fs::read_to_string(r.dir.join("app/legacy.py"))
            .unwrap()
            .contains("out = out + [i]")
    );
}

#[test]
fn since_reports_clean_exit_2_errors_for_invalid_git_state_and_args() {
    // Outside a git repository.
    let non_git = Repo::new("no_git");
    non_git.write("app.py", "x = 1\n");
    let (code, _, stderr) = non_git.check(&["--since", "HEAD"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("git repository"), "{stderr}");

    // Unknown git ref.
    let r = Repo::new("bad_ref");
    r.init_git().write("app.py", "x = 1\n").commit_all("init");
    let (code, _, stderr) = r.check(&["--since", "refs/heads/does-not-exist"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("unknown git ref"), "{stderr}");

    // Flag-like git ref is rejected cleanly.
    let (code, _, stderr) = r.check(&["--since=--cached"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("invalid git ref"), "{stderr}");

    // Passing a single file path with `--since` exits with code 2.
    let (code, _, stderr) = r.check(&["app.py", "--since", "HEAD"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("`--since` checks directories"), "{stderr}");
}

#[test]
fn inherits_tool_ruff_excludes_from_pyproject_unless_heki_overrides_exclude() {
    let r = Repo::new("ruff_excludes");
    // Trailing-slash `[tool.ruff]` excludes anchor at the project root (not nested components).
    r.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.ruff]\nexclude = [\"tests/functional/\", \"generated/\"]\n",
    )
    .write("app/ok.py", "def f():\n    return 1\n")
    .write("tests/functional/broken.py", "def bad(:\n")
    .write("generated/broken.py", "x = = 1\n")
    .write("pkg/generated/nested.py", "def bad_nested(:\n");

    let (code, stdout, stderr) = r.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("pkg/generated/nested.py:1:16: invalid-syntax"),
        "{stdout}"
    );
    assert!(!stdout.contains("tests/functional/broken.py"), "{stdout}");
    assert!(!stdout.contains("generated/broken.py"), "{stdout}");

    // Removing the nested broken file leaves the repo clean.
    std::fs::remove_file(r.dir.join("pkg/generated/nested.py")).unwrap();
    let (code, stdout, stderr) = r.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");

    // Explicit `[tool.heki] exclude` overrides `[tool.ruff]` excludes.
    r.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.ruff]\nexclude = [\"tests/functional/\"]\n\n[tool.heki]\nexclude = [\"generated\"]\n",
    );
    let (code, stdout, stderr) = r.check(&["--output-format", "concise"]);
    // A broken file in test code is a warning.
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("tests/functional/broken.py:1:9: invalid-syntax"),
        "{stdout}"
    );
    assert!(!stdout.contains("generated/broken.py"), "{stdout}");
}

#[test]
fn collapses_large_invalid_syntax_bursts_in_text_while_preserving_show_and_json() {
    let r = Repo::new("syntax_collapse");
    r.write(
        "app/api.py",
        "import time\n\nasync def endpoint():\n    time.sleep(1)\n",
    );
    for i in 1..=7 {
        r.write(&format!("fixtures/bad_{i}.py"), "def broken(:\n");
    }

    // Default text output collapses the 7 syntax errors into 1 stderr line while showing EFF101.
    let (code, stdout, stderr) = r.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/api.py:4:5: EFF101"), "{stdout}");
    assert!(!stdout.contains("invalid-syntax"), "{stdout}");
    assert!(
        stderr.contains("Skipped 7 file(s) with syntax errors (`fixtures/bad_1.py`, `fixtures/bad_2.py`, `fixtures/bad_3.py`, ...); pass `--show-parse-errors`"),
        "{stderr}"
    );

    // `--show-parse-errors` expands every individual `invalid-syntax` diagnostic.
    let (code, stdout, stderr) = r.check(&["--output-format", "concise", "--show-parse-errors"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(stdout.matches("invalid-syntax").count(), 7, "{stdout}");
    assert!(
        !stderr.contains("Skipped 7 file(s) with syntax errors"),
        "{stderr}"
    );

    // JSON and SARIF preserve every individual `invalid-syntax` entry.
    let (code, stdout, stderr) = r.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let items: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let syntax_count = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["rule_code"] == "invalid-syntax")
        .count();
    assert_eq!(syntax_count, 7, "{stdout}");
}

#[test]
fn since_handles_touched_function_headers_syntax_errors_cache_and_tree_refs() {
    let r = Repo::new("edge_cases");
    r.init_git()
        .write(
            "app/service.py",
            "import time\n\ndef handler():\n    time.sleep(1)\n",
        )
        .write("fixtures/bad1.py", "def (:\n")
        .write("fixtures/bad2.py", "def (:\n")
        .write("fixtures/bad3.py", "def (:\n")
        .write("fixtures/bad4.py", "def (:\n")
        .commit_all("initial");

    // Changing only `def handler():` -> `async def handler():` leaves `time.sleep(1)` untouched,
    // yet `handler` is a touched function so EFF101 is reported; the 4 unchanged syntax errors are
    // summarized in a note and do not fail the run.
    r.write(
        "app/service.py",
        "import time\n\nasync def handler():\n    time.sleep(1)\n",
    );
    // First cached run populates the cache; second identical run hits the cache cleanly.
    let (code, stdout, stderr) = r.check_cached(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/service.py:4:5: EFF101"), "{stdout}");
    assert!(!stdout.contains("invalid-syntax"), "{stdout}");
    assert!(
        stderr.contains("4 unchanged file(s) could not be analyzed:") && stderr.contains("..."),
        "{stderr}"
    );

    let (code, stdout, stderr) = r.check_cached(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/service.py:4:5: EFF101"), "{stdout}");
    assert!(stderr.contains("heki cache: hit"), "{stderr}");

    // Editing a changed file triggers warm incremental restore and reports `invalid-syntax`.
    r.write("app/service.py", "async def broken(:\n");
    let (code, stdout, stderr) = r.check_cached(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/service.py:1:18: invalid-syntax"),
        "{stdout}"
    );
    assert!(!stdout.contains("fixtures/bad1.py"), "{stdout}");

    // Empty tree SHA (`git hash-object -t tree /dev/null`) resolves via the tree-ref path.
    r.write("app/service.py", "def ok():\n    return 1\n");
    let empty_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let (code, stdout, stderr) = r.check(&["--since", empty_tree, "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("fixtures/bad1.py"), "{stdout}");
}

#[test]
fn since_handles_spaces_deletions_interhunk_binary_and_multiline_fix_remap() {
    let r = Repo::new("codex_regressions");
    r.init_git()
        .write("has spaces/mod.py", "x = 1\n")
        .write(
            "app/delete_only.py",
            "import time\n\nasync def f(flag):\n    return 0\n    time.sleep(1)\n",
        )
        .write(
            "app/interhunk.py",
            "a = 1\nlegacy = 2  # type: ignore\nc = 3\n",
        )
        .write("app/remap.py", "def f(items):\n    return items\n\nx = 1\n")
        .write("app/triple_plus.py", "a = 1\nb = 2\nc = 3\nd = 4\n")
        .commit_all("initial");

    // Empty diff still validates configuration errors (exit code 2).
    let (code, _, stderr) = r.check(&["--since", "HEAD", "--config", "missing.toml"]);
    assert_eq!(code, 2, "{stderr}");

    // 1. Tracked file with spaces in its path is detected.
    r.write("has spaces/mod.py", "x = 1  # type: ignore\n");
    // 2. Deletion-only change removing early `return` exposes EFF101.
    r.write(
        "app/delete_only.py",
        "import time\n\nasync def f(flag):\n    time.sleep(1)\n",
    );
    // 3. `diff.interHunkContext = 3` must not flag untouched line 2 between edits on lines 1 and 3.
    r.git(&["config", "diff.interHunkContext", "3"]);
    r.write(
        "app/interhunk.py",
        "a = 10\nlegacy = 2  # type: ignore\nc = 30\n",
    );
    // 4. Added `++ value` line (`+++ value` in diff) must not drop subsequent hunks.
    r.write(
        "app/triple_plus.py",
        "a = 1\nb = ++ 2\nc = 3\nd = 4  # type: ignore\n",
    );
    // 5. Staged NUL-byte Python file (classified binary by git) is still reported as invalid-syntax.
    std::fs::write(r.dir.join("app/zero_byte.py"), b"x = 1\0\n").unwrap();
    r.git(&["add", "app/zero_byte.py"]);

    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("has spaces/mod.py:1:8: inline-suppression"),
        "{stdout}"
    );
    assert!(
        stdout.contains("app/delete_only.py:4:5: EFF101"),
        "{stdout}"
    );
    assert!(!stdout.contains("app/interhunk.py"), "{stdout}");
    assert!(
        stdout.contains("app/triple_plus.py:4:8: inline-suppression"),
        "{stdout}"
    );
    assert!(stdout.contains("app/zero_byte.py:1:"), "{stdout}");

    // 6. Multiline OPT101 fix (the rule is opt-in: the run names it) shifting line numbers still
    // reports a newly added `# type: ignore` and never rewrites an untouched following function
    // that shifts onto the old edited line.
    let r2 = Repo::new("multiline_fix_remap");
    r2.init_git()
        .write(
            "app/m.py",
            "def f(items):\n    out = []\n    for i in items:\n        out = out + [\n            i\n        ]\n    return out\n\ndef untouched(items):\n    xs = []\n    for j in items:\n        xs = xs + [j]\n    return xs\n",
        )
        .commit_all("initial");
    // Edit only inside `f`'s multiline list concat and add a suppression below it.
    r2.write(
        "app/m.py",
        "def f(items):\n    out = []\n    for i in items:\n        out = out + [\n            i + 1\n        ]\n    z = 1  # type: ignore\n    return out\n\ndef untouched(items):\n    xs = []\n    for j in items:\n        xs = xs + [j]\n    return xs\n",
    );
    let (code, stdout, stderr) = r2.check(&[
        "--since",
        "HEAD",
        "--fix",
        "--extend-select",
        "OPT101",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("inline-suppression"), "{stdout}");
    let after = std::fs::read_to_string(r2.dir.join("app/m.py")).unwrap();
    assert!(after.contains("out.append(i + 1)"), "{after}");
    assert!(after.contains("xs = xs + [j]"), "{after}");

    // 7. External diff drivers are bypassed (`--no-ext-diff`) and broken contracts fail even on an
    // empty Python diff.
    let r3 = Repo::new("ext_diff_and_contracts");
    r3.init_git()
        .write("app/a.py", "x = 1\n")
        .commit_all("initial");
    r3.git(&["config", "diff.external", "true"]);
    r3.write("app/a.py", "x = 1  # noqa: F401\n");
    let (code, stdout, stderr) = r3.check(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("inline-suppression"), "{stdout}");

    // Revert Python file so diff is empty, then introduce an invalid `forbid` token in pyproject.
    r3.write("app/a.py", "x = 1\n").write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"app.*\"]\nforbid = [\"blockng\"]\n",
    );
    let (code, _, stderr) = r3.check(&["--since", "HEAD"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("blockng"), "{stderr}");

    // 8. Deleting a following function never selects an untouched preceding function.
    let r4 = Repo::new("deletion_after_fn");
    r4.init_git()
        .write(
            "app/p.py",
            "def untouched(items):\n    xs = []\n    for i in items:\n        xs = xs + [i]\n    return xs\n\ndef gone():\n    return 1\n",
        )
        .commit_all("initial");
    r4.write(
        "app/p.py",
        "def untouched(items):\n    xs = []\n    for i in items:\n        xs = xs + [i]\n    return xs\n",
    );
    let (code, stdout, stderr) = r4.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[cfg(unix)]
#[test]
fn since_does_not_apply_symlink_diffs_to_unchanged_targets() {
    let r = Repo::new("symlink_target");
    r.init_git()
        .write(
            "app/legacy.py",
            "def slow(items):\n    xs = []\n    for i in items:\n        xs = xs + [i]\n    return xs\n",
        )
        .commit_all("initial");
    std::os::unix::fs::symlink(r.dir.join("app/legacy.py"), r.dir.join("app/link.py")).unwrap();
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}
